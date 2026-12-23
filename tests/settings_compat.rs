// 临时验证：v1.3 的 settings.json（无 gpu_accel）能否被 v1.4 正确读取
// 用法：cargo test --test settings_compat -- --nocapture
#[derive(serde::Serialize, serde::Deserialize)]
struct Settings {
    #[serde(default = "default_max_reroll")]
    max_reroll: u32,
    #[serde(default)]
    preload_model: bool,
    #[serde(default)]
    skip_driver_prompt: bool,
    #[serde(default = "default_true")]
    beep_enabled: bool,
    #[serde(default = "default_beep_volume")]
    beep_volume: u8,
    #[serde(default = "default_true")]
    gpu_accel: bool,
}

fn default_true() -> bool {
    true
}
fn default_beep_volume() -> u8 {
    90
}
fn default_max_reroll() -> u32 {
    12
}

#[test]
fn v13_settings_still_loads() {
    // v1.3 实际写出的文件长这样，没有 gpu_accel
    let old = r#"{
  "max_reroll": 12,
  "preload_model": false,
  "skip_driver_prompt": false,
  "beep_enabled": true,
  "beep_volume": 83
}"#;

    let s: Settings = serde_json::from_str(old).expect("v1.3 配置必须能被 v1.4 解析，否则会被误判为损坏并备份");
    assert_eq!(s.max_reroll, 12);
    assert_eq!(s.beep_volume, 83, "用户音量必须保留");
    assert!(s.gpu_accel, "v1.4 新默认：缺失字段时硬件加速默认开启");

    // 新字段存在时也要正确读取
    let new = r#"{"max_reroll":5,"preload_model":false,"skip_driver_prompt":true,
      "beep_enabled":false,"beep_volume":60,"gpu_accel":true}"#;
    let s: Settings = serde_json::from_str(new).expect("v1.4 配置解析失败");
    assert!(s.gpu_accel, "用户开了加速要能读回来");
    assert_eq!(s.beep_volume, 60);

    // 显式关掉也要尊重用户选择
    let off = r#"{"max_reroll":5,"preload_model":false,"skip_driver_prompt":true,
      "beep_enabled":false,"beep_volume":60,"gpu_accel":false}"#;
    let s: Settings = serde_json::from_str(off).expect("v1.4 配置解析失败");
    assert!(!s.gpu_accel, "用户手动关了就得是关");

    // 完全空的配置也不能崩
    let s: Settings = serde_json::from_str("{}").expect("空配置应能用 serde 默认值填充");
    assert!(s.gpu_accel, "v1.4 默认开启硬件加速");
    assert_eq!(s.max_reroll, 12, "缺字段应取默认 12，而不是解析失败");
}