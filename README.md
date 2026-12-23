<div align="center">

# 🥤 Feed The Cups 自动选卡（YBB）

《杯杯倒满》(Feed The Cups) 地铁模式自动选卡工具 · Windows 桌面程序 · Rust + egui

**选一张卡不到 1 秒，比手动快 3 倍** · 绿色免安装 · 支持自动重抽

[中文](README.md) · [English](README.en.md) · [下载](#download) · [License](LICENSE)

</div>

---

## 简介

按预设队列自动识别当前三张卡、移动焦点、确认，支持自动重抽。用画面侦测代替固定等待，动画一结束立刻继续，所以快。

## 特点

- **快**：正常选一张卡约 0.4 秒
  - 目标在焦点位约 0.4 秒（直接确认）
  - 推 1 格约 0.4 秒
  - 推 2 格约 0.5 秒
  - 空跑看卡约 0.1 秒
- **准**：卡名评分严格匹配，不会把「球」当成「气球」；焦点 OCR 优先，不误判
- **稳**：翻牌动画旧帧自动检测并重读；识别异常自动按 S 清介绍面板；单实例锁
- **绿色**：不写注册表、不装运行库，整个目录可随便挪
- **安全**：读不到焦点直接停下，不会瞎按导致选错卡
- **控次数**：卡名后面写数字表示「第几次出现才选」——`完美一天2` 表示第 1 次出现跳过重抽、第 2 次出现才选；不写数字就是见到就选

## 运行要求

- Windows 10 / 11 x64
- 游戏切成**窗口**或**无边框窗口**（独占全屏截不到画面）
- 首次使用需安装 [Interception](https://github.com/oblitum/Interception) 键盘驱动，装完重启（驱动已经打包进 releases，直接阅读下一节即可，无需单独下载）

<a id="download"></a>

## 直接使用(运行这三步即可使用)

到 [Releases](../../releases) 下载 `YBB-v1.X-win64.zip`，解压后：

1. 双击 `安装Interception.bat`（UAC 点「是」），重启电脑
2. 双击 `YBB.exe`，贴入队列，点「开始」


<img width="225" height="225" alt="image" src="https://github.com/user-attachments/assets/b649fc03-936c-4d15-bca0-f7358c1ef6e5" />

## 未签名提示

本程序没有购买数字签名证书，Windows 可能显示「未知发布者」或 SmartScreen 提示（`Windows 已保护你的电脑`）。这是未签名程序的正常提示，不是病毒告警。

- 首次运行若出现，点「更多信息」→「仍要运行」；
- 只从本仓库的 Releases 下载，并核对 SHA-256；
- 不需要关闭 Defender 或 SmartScreen；
- 安装驱动时会单独弹 UAC，那是驱动安装器需要管理员权限，和主程序无关。



## 从源码构建（非开发不需要这些）

除 Rust 工具链外还需要 MinGW（`windres` 用来嵌 exe 图标）。

```bash
cd rs
cargo build --release
```

产物在 `target/release/`：`YBB.exe`（图形界面）、`ybb-cli.exe`（命令行）。

> 如果源码路径含中文或空格，MinGW 的 gcc 在链接阶段会读不了路径。这时在
> `rs/.cargo/config.toml` 里设一个纯 ASCII 的 target 目录即可：
>
> ```toml
> [build]
> target-dir = "D:/rust-target"
> ```

**注意**：仓库里不含运行时依赖，构建产物需要配套以下文件才能运行：

| 路径 | 内容 |
|---|---|
| `_internal/maa/bin/` | [MaaFramework](https://github.com/MaaXYZ/MaaFramework) 的 DLL（截图、OCR 推理） |
| `model/ocr/` | PP-OCR 模型 |
| `interception.dll` | 键盘注入库，可从 Interception 发布包取 |
| `focus_template.png` | 焦点气泡模板 |

这些都可以从 Releases 里的发行包直接复制。

默认按相对路径查找：当前目录、可执行文件所在目录、逐级父目录。
如果想把资源放在别处，设环境变量 `YBB_ROOT` 指向资源根目录即可。

## 命令行

```
ybb-cli.exe selftest                   环境自检
ybb-cli.exe run [队列] --go            按队列选卡
ybb-cli.exe dry                        只识别不按键
ybb-cli.exe probe                      截图方式体检
ybb-cli.exe parse "卡片串"              验证分隔符
ybb-cli.exe focus <png>                读卡名 + 判焦点
ybb-cli.exe grab <目录> [帧数] [间隔]   连拍
ybb-cli.exe windows                    列出可见窗口
ybb-cli.exe --version                  版本与作者
ybb-cli.exe --license                  打印 MIT 许可证全文
```

队列分隔符支持 `→` `👉` 换行 空格 逗号。

## 结构

```
rs/
├─ build.rs              嵌 exe 图标
├─ assets/               ico/png 图标与生成脚本
└─ src/
   ├─ gui.rs             图形界面（egui）
   ├─ engine.rs          选卡主流程
   ├─ picker.rs          认卡 / 判焦点 / 判稳
   ├─ bubble.rs          焦点气泡模板匹配
   ├─ fingerprint.rs     卡名指纹（实验性，当前未启用）
   ├─ input.rs           键盘注入（Interception / SendInput）+ 手柄
   ├─ vigem.rs           虚拟 Xbox360 手柄
   ├─ xinput.rs          实体手柄探测
   ├─ maa.rs / ocr.rs    MaaFramework 绑定与 OCR
   ├─ win.rs             窗口查找与前置
   ├─ assets.rs          资源目录定位
   ├─ queue.rs           队列解析
   └─ score.rs           卡名相似度
```

## 第三方组件

- [MaaFramework](https://github.com/MaaXYZ/MaaFramework) — 截图与 OCR 推理（LGPL-3.0）
- [Interception](https://github.com/oblitum/Interception) — 驱动级键盘注入（LGPL-3.0）
- [ViGEmBus / ViGEmClient](https://github.com/nefarius/ViGEmBus) — 虚拟手柄（BSD-3-Clause）
- [egui / eframe](https://github.com/emilk/egui) — 图形界面（MIT / Apache-2.0）
- PP-OCR 模型 — 文字识别

发行包里的第三方二进制遵循各自许可证，请勿单独再分发。

## 免责声明

仅供个人学习与自动化技术研究。使用本工具产生的一切后果（包括但不限于游戏内损失、账号风险）由使用者自行承担。

## 开源协议

MIT。版权所有 © 2026 歪歪子 <1443423104@qq.com>。可自由使用、复制、修改、二次分发，但须保留版权声明。详见 [LICENSE](LICENSE)。

---

**作者**：歪歪子 · 1443423104@qq.com
**English**: [README.en.md](README.en.md)
