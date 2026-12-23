//! 选卡引擎：GUI 和命令行共用同一套流程。
//!
//! 与 MBB 原版的行为对齐，但把所有固定 `sleep` 换成"变化侦测 + 稳定帧直接读"。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

use crate::assets;
use crate::bubble::Bubble;
use crate::consts::{MATCH_THRESHOLD, WINDOW_KEY};
use crate::input::{self, Injector};
use crate::maa::{self, Controller, Image, Maa};
use crate::ocr::{self, Resource, Tasker, EP_CPU, EP_WEBGPU};
use crate::picker;
use crate::queue::QueueItem;
use crate::score::score;
use crate::win;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Info,
    Step,
    Ok,
    Warn,
    Err,
}

pub enum Msg {
    Log(Level, String),
    /// 当前轮次 / 总轮数 / 目标卡
    Progress(usize, usize, String),
    /// 当前阶段，用于 GUI 状态条
    Phase(Phase),
    /// 第 i 轮（0 起）已经「看到目标卡」多少次。GUI 记下来，
    /// 停止后点「继续」时从这个数接着算，不用从 0 重来。
    Seen(usize, u32),
    Done(Result<(), String>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Idle,
    /// 正在预热显卡（首次推理要编译着色器，可能好几秒）
    WarmingUp,
    WaitingScreen,
    Reading,
    MovingFocus,
    Confirming,
    WaitingNext,
    Rerolling,
    Done,
}

pub struct Config {
    /// 每轮：卡名 + 第几次出现才选（1 = 见到就选）
    pub queue: Vec<QueueItem>,
    /// 从队列的第几轮开始（0 起）。出错后「继续」用它从当前轮接着跑。
    pub start_index: usize,
    /// 继续时，`start_index` 这一轮之前已经「看到目标卡」多少次。
    /// 停止前刷过一次就记 1，点继续接着算，不从 0 重来。新开一轮时填 0。
    pub resume_seen: u32,
    /// false = 空跑，只识别不按键
    pub go: bool,
    pub max_reroll: u32,
    pub use_interception: bool,
    /// 键盘 还是 虚拟手柄
    pub input: input::InputMode,
    /// true = 尝试让显卡分担 OCR 计算。失败会自动回退 CPU，不影响选卡。
    pub gpu_accel: bool,
}

/// 跑完整个队列。`emit` 会在工作线程里被调用，GUI 用它更新界面。
pub fn run(cfg: Config, emit: impl Fn(Msg) + Send + 'static, stop: Arc<AtomicBool>) {
    let result = run_inner(&cfg, &emit, &stop, None);
    emit(Msg::Done(result));
}

/// 用一个已经预热好的引擎跑队列。
///
/// 启动预热的关键：引擎（含编译好的着色器状态）不能跨线程传递（`Tasker` 是裸指针），
/// 所以预热和执行必须发生在**同一个线程**里。GUI 的做法是开一条常驻线程：
/// 先 `Engine::build` 预热，然后把引擎留在原地等开始信号，收到就直接跑。
/// 引擎跑完不销毁，下次点「开始」还能接着用（依旧是热的）。
pub fn run_with(
    cfg: Config,
    engine: &Engine,
    emit: impl Fn(Msg) + Send + 'static,
    stop: Arc<AtomicBool>,
) {
    let result = run_inner(&cfg, &emit, &stop, Some(engine));
    emit(Msg::Done(result));
}

/// 建好的引擎：OCR 后端 + 执行器。
///
/// 单独拎出来是为了支持「启动时预热」：GUI 在程序打开时就建好并预热，用户点「开始」
/// 直接拿这套用，不用重新编译着色器。实测复用已预热的引擎，首次读卡只要 34ms；
/// 而销毁重建后首次仍需 ~1.5s（驱动缓存只帮一半）。
pub struct Engine {
    pub maa: Arc<Maa>,
    /// 必须先于 `res` 声明：字段按声明顺序 drop，Tasker 里记着 Resource 的裸指针，
    /// 反过来会先销毁 Resource、留下悬空句柄（v1.4 初版就栽在这里）。
    pub tasker: Tasker,
    /// 模型和推理后端都挂在这上面，**必须活到 Tasker 用完**。
    /// 之前它只是 build 的局部变量，返回时被销毁，点开始就闪退。
    pub res: Resource,
    /// 实际生效的推理后端。EP_CPU 表示没有用显卡。
    pub backend: i32,
}

impl Engine {
    /// 加载模型、设定后端，并（如果开了加速）完成预热。
    pub fn build(gpu_accel: bool, emit: &impl Fn(Msg)) -> Result<Self, String> {
        let log = |lv: Level, s: String| emit(Msg::Log(lv, s));

        let maa_dir = assets::maa_bin()?;
        let model_dir = assets::ocr_model()?;

        log(Level::Info, "加载 OCR 模型 ...".into());
        let maa = Arc::new(Maa::load(&maa_dir).map_err(|e| e.to_string())?);
        let mut res = Resource::new(maa.clone()).map_err(|e| e.to_string())?;

        // 硬件加速必须在 post_ocr_model 之前设好：模型一旦加载，推理后端就定死了，
        // 之后再调 set_inference 不会生效。这里是唯一能改后端的位置。
        //
        // 两条回退路径都要走通，否则「开了加速反而跑不起来」：
        //   1. set_inference 被拒绝（显卡/驱动不支持）
        //   2. set_inference 通过，但模型在 GPU 上加载失败（显存不足、驱动崩溃等）
        // 第 2 种更隐蔽，必须真的重来一次纯 CPU 加载。
        let mut backend = EP_CPU;
        if gpu_accel {
            if res.set_inference(EP_WEBGPU, -1) {
                match res.post_ocr_model(&model_dir) {
                    Ok(()) => backend = EP_WEBGPU,
                    Err(e) => {
                        log(
                            Level::Warn,
                            format!("GPU 加载模型失败（{e}），已回退 CPU 识别"),
                        );
                        // 后端已绑定，只能换一个干净的 Resource 重新加载
                        drop(res);
                        res = Resource::new(maa.clone()).map_err(|e| e.to_string())?;
                        res.post_ocr_model(&model_dir).map_err(|e| e.to_string())?;
                    }
                }
            } else {
                log(
                    Level::Warn,
                    "硬件加速不可用（显卡或驱动不支持），已回退 CPU 识别".into(),
                );
                res.post_ocr_model(&model_dir).map_err(|e| e.to_string())?;
            }
        } else {
            res.post_ocr_model(&model_dir).map_err(|e| e.to_string())?;
        }

        let tasker = Tasker::new(maa.clone()).map_err(|e| e.to_string())?;
        tasker.bind_resource(&res).map_err(|e| e.to_string())?;

        // GPU 预热：先用一张合成图空跑一次，把冷启动成本提前消化掉。
        //
        // WebGPU 首次推理要编译着色器（空载 ~0.9s，高负载实测 3~6s），比 CPU 的 ~0.3s
        // 贵得多。如果等到真读卡时才付这笔账，很可能撞上 3000ms 的画面等待超时，表现成
        // 「开了硬件加速反而读不到卡」。
        //
        // 顺带把它当成后端探针：Maa 没有「读回当前后端」的接口，而 set_inference 对无效
        // 值也可能返回成功（内部只打一条 ERR，运行时静默退回 CPU）。真 GPU 的首次推理
        // 必然要几百 ms，若这里只有几十 ms，就说明实际仍在 CPU 上 —— 如实告诉用户。
        if backend != EP_CPU {
            emit(Msg::Phase(Phase::WarmingUp));
            log(
                Level::Info,
                "正在预热显卡（首次较慢，之后就好了）...".into(),
            );

            let probe = Image {
                width: 320,
                height: 96,
                channels: 3,
                data: vec![128u8; 320 * 96 * 3],
            };
            let t0 = Instant::now();
            let _ = tasker.ocr_roi_ex(&probe, (0.0, 0.0, 1.0, 1.0), true);
            let warm_ms = t0.elapsed().as_secs_f64() * 1000.0;
            if warm_ms < 150.0 {
                log(
                    Level::Warn,
                    format!(
                        "GPU 预热仅 {warm_ms:.0}ms，显卡可能未被启用，本次实际用 CPU 识别（不影响选卡）"
                    ),
                );
            } else {
                log(Level::Info, format!("GPU 预热完成 {warm_ms:.0}ms"));
            }
        }

        // Maa 没有提供「读回当前推理后端」的接口，而 set_inference 对无效值也可能返回成功
        // （只在内部打一条 ERR，运行时静默退回 CPU）。所以这里说的是「已请求」而不是
        // 「正在使用」，真正的证据是上面那行预热耗时。
        log(
            Level::Info,
            match backend {
                EP_CPU => "OCR 推理后端: CPU".to_string(),
                _ => format!(
                    "OCR 推理后端: {}（已请求负载，另有预热耗时见上一行）",
                    ocr::ep_name(backend)
                ),
            },
        );

        Ok(Self {
            maa,
            tasker,
            res,
            backend,
        })
    }
}

fn run_inner(
    cfg: &Config,
    emit: &impl Fn(Msg),
    stop: &Arc<AtomicBool>,
    prebuilt: Option<&Engine>,
) -> Result<(), String> {
    let log = |lv: Level, s: String| emit(Msg::Log(lv, s));
    let stopped = || stop.load(Ordering::SeqCst);

    // 有预热好的就复用（省掉几秒编译），否则现建
    let own: Option<Engine>;
    let eng: &Engine = match prebuilt {
        Some(e) => e,
        None => {
            own = Some(Engine::build(cfg.gpu_accel, emit)?);
            own.as_ref().expect("刚赋值")
        }
    };
    let maa = eng.maa.clone();
    let tasker = &eng.tasker;
    let backend = eng.backend;
    let _ = backend;

    let win = win::find(WINDOW_KEY).ok_or("没找到游戏窗口（标题含 Feed The Cups）")?;
    let ctrl = Controller::create(
        maa.clone(),
        win.hwnd,
        maa::screencap::DXGI_DESKTOP_DUP_WINDOW,
        maa::input::INTERCEPTION,
    )
    .map_err(|e| e.to_string())?;
    ctrl.connect().map_err(|e| e.to_string())?;
    ctrl.set_screenshot_long_side(1920);

    let tpl = Bubble::load("focus_template.png");
    if tpl.is_none() {
        log(Level::Warn, "没找到 focus_template.png，焦点判定退回 OCR（会慢一些）".into());
    }

    // 实体手柄会改变游戏的输入模式，也决定虚拟手柄能不能拿到 1P，先探一下
    match crate::xinput::describe() {
        None => log(Level::Info, "未检测到实体手柄".into()),
        Some(d) => log(
            Level::Info,
            format!("检测到实体手柄: {d}（杯杯倒满只认 1P）"),
        ),
    }

    // 决定实际用哪种输入。用户选「手柄」时，如果条件不满足就自动回退到键盘，
    // 而不是硬报错让程序停在那——手柄方案在多数机器上本来就跑不起来。
    let mut mode = cfg.input;
    if mode == input::InputMode::Gamepad {
        let mut reason: Option<String> = None;
        // 1. 实体手柄占着 1P → 虚拟手柄只能拿到 2P+，游戏只认 1P，白搭
        if let Some(p) = crate::xinput::scan().into_iter().find(|p| p.slot == 0) {
            reason = Some(format!(
                "实体手柄正占着 1P{}，虚拟手柄会被排到 2P 以后，游戏只认 1P",
                if p.active { "（而且它正在发输入）" } else { "" }
            ));
        }
        // 2. 没有管理员权限 → ViGEmBus 打不开。先试试能不能连上，连不上就回退。
        if reason.is_none() {
            if let Err(e) = input::try_gamepad(maa.clone(), win.hwnd, 60) {
                reason = Some(e);
            }
        }
        if let Some(r) = reason {
            log(
                Level::Warn,
                format!("手柄模式不可用（{r}），已自动改用键盘"),
            );
            mode = input::InputMode::Keyboard;
        }
    }
    if mode == input::InputMode::Keyboard {
        if let Some(p) = crate::xinput::scan().into_iter().find(|p| p.active) {
            log(
                Level::Warn,
                format!(
                    "{}P 上有手柄正在发输入，游戏可能锁在手柄模式导致键盘无效；\
                     按不动就关掉手柄再试",
                    p.slot + 1
                ),
            );
        }
    }

    if cfg.go {
        win::force_foreground(win.hwnd);
        std::thread::sleep(std::time::Duration::from_millis(300));
    }

    let inj: Option<Box<dyn Injector>> = if cfg.go {
        let i = input::build_mode(
            mode,
            maa.clone(),
            win.hwnd,
            cfg.use_interception,
            60,
        )?;
        log(Level::Info, format!("输入方式: {}", i.name()));
        Some(i)
    } else {
        None
    };

    let _ = picker::settle_and_read(&ctrl, tasker, tpl.as_ref(), 3000);

    let total = cfg.queue.len();
    if cfg.start_index >= total {
        return Err("队列里没有可继续的轮次".into());
    }
    // 实验开关：复用确认后的变化帧，省一次截图；默认开启，设 YBB_FRAME_REUSE=0 可回退
    let frame_reuse = std::env::var("YBB_FRAME_REUSE")
        .map(|v| v != "0")
        .unwrap_or(true);
    let mut seed: Option<Image> = None;
    let t_all = Instant::now();

    for (i, item) in cfg.queue.iter().enumerate().skip(cfg.start_index) {
        if stopped() {
            return Err("已停止".into());
        }
        let target = &item.name;
        // 设定第几次出现才选。0 = 输入写错了（写了 0），拦下来别让它无限跳过
        let need = item.pick_on;
        if need == 0 {
            return Err(format!(
                "「{target}」写的出现次数是 0，次数要写 1 或更大的整数（比如 {target}2 表示第 2 次出现才选）"
            ));
        }
        emit(Msg::Progress(i + 1, total, item.label()));
        let t_round = Instant::now();
        let mut t_look = 0.0f64;
        let mut t_move = 0.0f64;
        let mut rerolls = 0u32;
        // 「已经成功跳过重抽几次」= 已经刷过几次。第一轮从头算；继续时用停止前
        // 记下的数接着算 —— 停止前刷过一次就算刷过一次，不从 0 重来。
        // 只有重抽真的成功（画面变了）才记数：币不够 / 画面没变不算刷过。
        let mut seen: u32 = if i == cfg.start_index {
            cfg.resume_seen
        } else {
            0
        };
        if seen >= need {
            // 正常不会到这里（停止时最多刚好刷够、还没到「再见到就选」那一步）。
            // 真的撞上了就当作已经刷够：下一眼看到目标卡直接选，别再多跳一次。
            seen = need.saturating_sub(1);
        }

        let mut pending: Option<picker::Look> = None;
        let picked = loop {
            if stopped() {
                return Err("已停止".into());
            }
            let look = match pending.take() {
                Some(l) => {
                    // 重抽后已经重新识别过，直接复用，别再读一遍
                    t_look += l.settle_ms;
                    l
                }
                None => {
                    let t_l = Instant::now();
                    let Some(l) = picker::settle_and_read_seeded(
                        &ctrl,
                        tasker,
                        tpl.as_ref(),
                        3000,
                        seed.take(),
                    ) else {
                        return Err("等不到稳定的选卡画面".into());
                    };
                    t_look += t_l.elapsed().as_secs_f64() * 1000.0;
                    l
                }
            };

            let shown = look
                .cards
                .iter()
                .map(|c| format!("[{}]", c.name))
                .collect::<Vec<_>>()
                .join(" ");
            if look.auto_layout {
                log(Level::Info, "  使用自动布局识别（特殊界面）".into());
            }

            let mut best: Option<(usize, f64)> = None;
            for (k, c) in look.cards.iter().enumerate() {
                if c.is_empty() {
                    continue;
                }
                let s = score(target, &c.name);
                if best.map(|(_, bs)| s > bs).unwrap_or(true) {
                    best = Some((k, s));
                }
            }

            // 这一眼是「看到目标卡」还是「没看到」。
            // 只有匹配过阈值才算看到一次：认错字/分数不够时仍按「当前没有」处理，
            // 免得把识别噪音当成出现次数白白消耗掉。
            let mut skip_once = false;
            // 特殊界面（恶魔能力等）没法按重抽：等用户手选，画面变了再继续
            let mut wait_manual = false;
            match best {
                Some((idx, s)) if s >= MATCH_THRESHOLD => {
                    // 这一眼是第几次出现：按「已经成功刷过几次」+1 算。
                    // 不在这里直接加 seen —— 要等重抽真的成功（画面变了）才算刷过一次，
                    // 否则币不够停在原地，点「继续」会把它当成第二次出现直接选走。
                    let nth = seen + 1;
                    if nth < need {
                        // 还没到设定的次数：记下这一眼，重抽刷新，下次再出现才选
                        if look.auto_layout {
                            log(
                                Level::Warn,
                                format!(
                                    "  {shown} → 第{}张 分数 {:.2}；第 {} 次出现，设定第 {} 次才选（特殊界面没法重抽）—— 请手动选择，选完自动继续",
                                    idx + 1, s, nth, need
                                ),
                            );
                            wait_manual = true;
                        } else {
                            log(
                                Level::Step,
                                format!(
                                    "  {shown} → 第{}张 分数 {:.2}；第 {} 次出现（设定第 {} 次才选）→ 跳过重抽",
                                    idx + 1,
                                    s,
                                    nth,
                                    need
                                ),
                            );
                            skip_once = true;
                        }
                    } else {
                        log(
                            Level::Step,
                            format!(
                                "  {shown} → 第{}张 分数 {:.2}（重抽 {} 次）",
                                idx + 1,
                                s,
                                rerolls
                            ),
                        );
                        // 读不到焦点就停下：绝不能假设"焦点在第1张"，
                        // 那会按错格数、把卡选错。宁可报错让人看一眼。
                        let Some(f) = look.focus else {
                            return Err(
                                "读不到焦点：卡上既没有「选择」气泡，也没认出焦点位置。\
                                 游戏可能在键盘 UI 模式下不显示气泡 —— 用手柄按一下方向键让它切回手柄 UI，或告诉我加边框识别"
                                    .into(),
                            );
                        };
                        break (idx, f, look.cards.clone(), look.auto_layout);
                    }
                }
                _ => {
                    if seen > 0 && need > 1 {
                        log(
                            Level::Step,
                            format!(
                                "  当前没有 {target:?}  {shown}（第 {} 次出现才选，已跳过 {} 次）",
                                need, seen
                            ),
                        );
                    } else {
                        log(Level::Step, format!("  当前没有 {target:?}  {shown}"));
                    }
                    // 特殊界面（如恶魔能力）：队列里没有同名目标时，
                    // 不按重抽（可能花杯币），暂停等用户手选，画面变了自动继续。
                    if look.auto_layout {
                        log(
                            Level::Warn,
                            "  检测到特殊界面，队列里没有同名目标；请在游戏里手动选择，选完自动继续"
                                .into(),
                        );
                        wait_manual = true;
                    }
                }
            }
            if wait_manual {
                let baseline = look.frame;
                if !picker::wait_screen_change(&ctrl, &baseline, 3.0, 300_000) {
                    return Err("等待手动选择超时（5 分钟）".into());
                }
                continue;
            }

            // 走到这里 = 需要按重抽：画面没有目标卡，或者目标卡还没到设定的出现次数
            if rerolls >= cfg.max_reroll {
                if skip_once {
                    return Err(format!(
                        "「{target}」设定第 {need} 次出现才选，但第 {} 次出现后重抽次数已用完（上限 {} 次），停止；\
                         把「设置 → 最大重抽」调大，或者去掉卡名后面的数字",
                        seen + 1, cfg.max_reroll
                    ));
                }
                return Err(format!("「{target}」重抽 {} 次仍未出现，停止", rerolls));
            }
            let Some(inj) = &inj else {
                log(
                    Level::Warn,
                    if skip_once {
                        "  （空跑：本应跳过重抽）".into()
                    } else {
                        "  （空跑：本应重抽）".into()
                    },
                );
                break (0, 0, look.cards.clone(), look.auto_layout);
            };
            let t_rr = Instant::now();
            inj.tap(input::Key::Reroll).map_err(|e| e.to_string())?;
            // 重抽后直接进入「稳定 + 必须不同于重抽前」的识别，
            // 不再单独 wait_changed：动画没开始时会一直等，不会把旧画面当新画面。
            let baseline = look.frame;
            match picker::settle_after_change(
                &ctrl,
                tasker,
                tpl.as_ref(),
                &baseline,
                3500,
            ) {
                Ok(l) => {
                    log(
                        Level::Info,
                        format!(
                            "  重抽生效，重新识别用了 {:.0}ms",
                            t_rr.elapsed().as_secs_f64() * 1000.0
                        ),
                    );
                    rerolls += 1;
                    // 这一次是「跳过重抽」：重抽真的生效了才记一次，
                    // 让「继续」能从正确的次数接着算
                    if skip_once {
                        seen += 1;
                        emit(Msg::Seen(i, seen));
                    }
                    pending = Some(l);
                }
                Err(picker::SettleFail::NoChange) => {
                    return Err("重抽后画面没变化（可能杯币不足）".into());
                }
                Err(picker::SettleFail::Timeout) => {
                    log(
                        Level::Warn,
                        "  重抽后等稳定超时，延长等待再试一次（系统可能负载较高）"
                            .into(),
                    );
                    match picker::settle_after_change(
                        &ctrl,
                        tasker,
                        tpl.as_ref(),
                        &baseline,
                        7000,
                    ) {
                        Ok(l) => {
                            log(
                                Level::Info,
                                format!(
                                    "  重抽生效，重新识别用了 {:.0}ms",
                                    t_rr.elapsed().as_secs_f64() * 1000.0
                                ),
                            );
                            rerolls += 1;
                            if skip_once {
                                seen += 1;
                                emit(Msg::Seen(i, seen));
                            }
                            pending = Some(l);
                        }
                        Err(picker::SettleFail::NoChange) => {
                            return Err("重抽后画面没变化（可能杯币不足）".into());
                        }
                        Err(picker::SettleFail::Timeout) => {
                            return Err("重抽后等不到稳定画面".into());
                        }
                    }
                }
            }
        };

        let (target_idx, mut focus, snapshot, auto_layout) = picked;

        if let Some(inj) = &inj {
            let mut guard = 0;
            while focus != target_idx && guard < 5 {
                guard += 1;
                let key = if target_idx > focus {
                    input::Key::Right
                } else {
                    input::Key::Left
                };
                if !win::is_foreground(win.hwnd) {
                    win::force_foreground(win.hwnd);
                    std::thread::sleep(std::time::Duration::from_millis(120));
                }
                let prev = focus;
                let t_mv = Instant::now();
                inj.tap(key).map_err(|e| e.to_string())?;
                let next = if auto_layout {
                    picker::wait_focus_change_global(
                        &ctrl,
                        tasker,
                        &snapshot,
                        tpl.as_ref(),
                        prev,
                        1500,
                    )
                } else {
                    picker::wait_focus_change(
                        &ctrl,
                        tasker,
                        &snapshot,
                        tpl.as_ref(),
                        prev,
                        1500,
                    )
                };
                match next {
                    Some(f) => {
                        focus = f;
                        t_move += t_mv.elapsed().as_secs_f64() * 1000.0;
                        log(
                            Level::Info,
                            format!("  焦点到第{}张，用了 {:.0}ms", focus + 1, t_mv.elapsed().as_secs_f64() * 1000.0),
                        );
                    }
                    None => {
                        log(Level::Warn, "  焦点没动，再试一次".into());
                        if guard >= 5 {
                            return Err(format!("焦点没能移到第{}张", target_idx + 1));
                        }
                    }
                }
            }
            if focus != target_idx {
                return Err(format!("焦点没能移到第{}张", target_idx + 1));
            }
            if !win::is_foreground(win.hwnd) {
                win::force_foreground(win.hwnd);
            }
            inj.tap(input::Key::Confirm).map_err(|e| e.to_string())?;
        }

        if i + 1 < total {
            let band = crate::fingerprint::name_band(&picker::name_rois_abs(
                &ctrl.screencap().map_err(|e| e.to_string())?,
            ));
            let changed = picker::wait_changed(&ctrl, band, 1.0, 3500);
            let changed_ok = changed.is_some();
            if frame_reuse {
                // 把变化帧留给下一轮判稳，省一次截图
                seed = changed;
            } else {
                seed = None;
            }
            log(
                Level::Ok,
                format!(
                    "  {} 本轮 {:.2}s（看 {:.0}ms / 推 {:.0}ms）",
                    if changed_ok { "已选中" } else { "画面未变" },
                    t_round.elapsed().as_secs_f64(),
                    t_look,
                    t_move
                ),
            );
        } else {
            log(
                Level::Ok,
                format!(
                    "  最后一张，收工  本轮 {:.2}s（看 {:.0}ms / 推 {:.0}ms）",
                    t_round.elapsed().as_secs_f64(),
                    t_look,
                    t_move
                ),
            );
        }
    }

    log(
        Level::Ok,
        format!("全部 {total} 轮完成，总耗时 {:.1}s", t_all.elapsed().as_secs_f64()),
    );
    Ok(())
}
