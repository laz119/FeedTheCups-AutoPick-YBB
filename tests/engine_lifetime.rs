// 回归测试：Engine::build 返回后，Tasker 仍然必须能用。
//
// 背景（v1.4 初版闪退）：Engine 里原先没有存 Resource，build 返回时它被 drop，
// MaaResourceDestroy 销毁了资源；Tasker 内部只记着裸指针，点「开始」第一次 OCR
// 就访问悬空句柄 → 整个界面立刻闪退（日志停在「输入方式: interception」）。
//
// 这个测试专门覆盖那一步：拿到 Engine 后**再**做一次 OCR。如果资源没活到这时，
// 进程会在这里崩掉 / 返回错误。
//
// 用法：cargo test --test engine_lifetime -- --nocapture

use ybb::engine::{Engine, Msg};
use ybb::maa::Image;

#[test]
fn engine_tasker_still_works_after_build_returns() {
    // 没有资产的机器（CI 之类）跳过，不误报
    if ybb::assets::maa_bin().is_err() || ybb::assets::ocr_model().is_err() {
        eprintln!("skip: 找不到 Maa/模型资产（请在 YBB 目录下跑）");
        return;
    }

    let emit = |_m: Msg| {};
    let eng = match Engine::build(false, &emit) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("skip: 模型加载失败: {e}");
            return;
        }
    };

    // build 已经返回。Resource 此时必须还活在 Engine 里。
    let probe = Image {
        width: 160,
        height: 48,
        channels: 3,
        data: vec![128u8; 160 * 48 * 3],
    };
    let hits = eng.tasker.ocr_roi_ex(&probe, (0.0, 0.0, 1.0, 1.0), true);
    assert!(
        hits.is_ok(),
        "build 返回后 Tasker 仍应可用（说明 Resource 还活着），实际: {:?}",
        hits.err()
    );

    // 再确认一下字段顺序：Engine 被 drop 时先销毁 Tasker 再销毁 Resource，
    // 不能反过来（否则 Tasker 会在销毁前被 Resource 的析构破坏）。
    // 这里只要正常走完 drop 不崩即可。
    drop(eng);
}