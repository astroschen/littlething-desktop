//! 配置护栏：把任意来源的配置收拾成一份能安全用的 `Config`。
//!
//! # 为什么 Rust 这边要自己写一份
//!
//! `serde` 直接反序列化是「全有或全无」——配置里**任何一个**字段类型不对
//! （老版本留下的字符串透明度、手改坏的位置、从网页版抄过来的脏值），
//! 整份配置就都读不出来，用户所有设置一起回默认值。
//!
//! 这里改成**逐字段取值 + 逐字段兜底**：一个字段坏，只坏那一个字段。
//!
//! # 为什么不是 serde 的自定义 deserialize
//!
//! serde 的 `deserialize_with` 是「这个字段怎么读」，而护栏要管的是
//! 「字段类型不对时退到什么值」——这在 serde 里没有统一的位置，
//! 26 个字段各写一个 deserializer 反而更乱。这里手工构造，值都看得见。
//!
//! # 语义从哪来
//!
//! 逐条对齐 Electron 版主进程里的 `sanitizeConfig`（`main.js`）。
//! 换壳子不该让用户丢设置，所以两边的行为必须一致 ——
//! 那份源码在 git 历史 `beb7d22` 里，迁移时按它对齐的。
//! 现在这里是这套逻辑的唯一实现。
//!
//! ⚠️ 已知的一处细微差异：`to_number` 对 `"0x10"` 这类十六进制字符串
//!   不解析（JS 的 `Number()` 会解析成 16）。配置里不会出现这种值，
//!   真出现了退回兜底值也安全。

use serde_json::{Map, Value};

use crate::config::{Config, Position, RemapRule, LANGUAGES};

// ---------------------------------------------------------------------------
// 基础转换（toInt / toNumber / toBool）
// ---------------------------------------------------------------------------

/// JS `Number()` 语义：字符串能转成**有限**数就算数。
///
/// 认得 `"0.25"`、`" 42 "`、`"1e3"`；不认得 `""`、`"abc"`、`"Infinity"`。
fn to_number(value: Option<&Value>, fallback: f64) -> f64 {
    match value {
        Some(Value::Number(n)) => n.as_f64().filter(|v| v.is_finite()).unwrap_or(fallback),
        Some(Value::String(s)) => {
            let t = s.trim();
            if t.is_empty() {
                return fallback;
            }
            t.parse::<f64>().ok().filter(|v| v.is_finite()).unwrap_or(fallback)
        }
        _ => fallback,
    }
}

/// JS `Math.round()` 语义：`.5` 往 **+∞** 方向（`-3.5` → `-3`）。
///
/// ⚠️ Rust 的 `f64::round()` 是「远离零」（`-3.5` → `-4`），语义相反。
///    坐标取整用错了会让窗口往反方向偏半个像素，所以这里自己写。
fn js_round(v: f64) -> f64 {
    (v + 0.5).floor()
}

/// 坐标取整：收成有限整数（JS `toInt`）。
fn to_int(value: Option<&Value>) -> Option<f64> {
    let n = to_number(value, f64::NAN);
    if n.is_finite() {
        Some(js_round(n))
    } else {
        None
    }
}

/// 布尔值（JS `toBool`）。
///
/// ⚠️ 字符串必须认得出「假」——单纯 `!!"false"` 是 true，
///    会把「关掉保密模式」变成「开着」。这种**反向**的静默错误比崩溃更难查。
fn to_bool(value: Option<&Value>, fallback: bool) -> bool {
    match value {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().map(|v| v != 0.0).unwrap_or(fallback),
        Some(Value::String(s)) => {
            let t = s.trim().to_ascii_lowercase();
            match t.as_str() {
                "" => fallback,
                "false" | "0" | "no" | "off" | "null" | "undefined" => false,
                "true" | "1" | "yes" | "on" => true,
                _ => fallback,
            }
        }
        // null / 对象 / 数组 → 走兜底。JS 里 `typeof null === "object"`，
        // 同样落到兜底分支。
        _ => fallback,
    }
}

/// 字符串（JS `String(value || fallback)`）。
///
/// JS 的 `||` 对 `""` / `0` / `false` 都当「没有」——
/// 所以 `coat: 0` 会退回默认值，而不是变成字符串 `"0"`。
fn to_string_or(value: Option<&Value>, fallback: &str) -> String {
    match value {
        Some(Value::String(s)) => {
            if s.is_empty() {
                fallback.to_string()
            } else {
                s.clone()
            }
        }
        Some(Value::Number(n)) => {
            let f = n.as_f64().unwrap_or(0.0);
            if f == 0.0 {
                fallback.to_string()
            } else {
                n.to_string()
            }
        }
        Some(Value::Bool(b)) => {
            if *b {
                "true".to_string()
            } else {
                fallback.to_string()
            }
        }
        _ => fallback.to_string(),
    }
}

/// 颜色：只认 `#rgb` / `#rrggbb`（JS `toHexColor`）。
///
/// 别的（`"red"`、`"rgb(1,2,3)"`、null、手改配置写坏的）一律退回默认值 ——
/// 一个坏颜色会让前端的 `THREE.Color.set()` 抛异常，把整只猫带走。
///
/// `#rgb` 会展开成 `#rrggbb`（three.js 两种都吃，统一成 6 位更省心）。
pub fn hex_color(value: Option<&str>, fallback: &str) -> String {
    let s = match value {
        Some(s) => s.trim().to_ascii_lowercase(),
        None => return fallback.to_string(),
    };
    let body = match s.strip_prefix('#') {
        Some(b) => b,
        None => return fallback.to_string(),
    };
    let chars: Vec<char> = body.chars().collect();
    if !chars.iter().all(|c| c.is_ascii_hexdigit()) {
        return fallback.to_string();
    }
    match chars.len() {
        6 => s,
        3 => format!(
            "#{}{}{}{}{}{}",
            chars[0], chars[0], chars[1], chars[1], chars[2], chars[2]
        ),
        _ => fallback.to_string(),
    }
}

fn to_hex_color(value: Option<&Value>, fallback: &str) -> String {
    hex_color(value.and_then(|v| v.as_str()), fallback)
}

/// 快捷键字段的护栏。
///
/// 三种输入，三种结果：
///   - 字段不存在 → 用默认值；
///   - 空串 / `none` / `off` → 禁用（存成空串）；
///   - 写得乱七八糟 → 退回默认值。
///
/// ⚠️ 为什么不「写坏了就禁用」：用户明明写的是 `Ctrl+Alt+S`，
///    结果因为少写一个 `+` 就**什么都不触发** —— 他会以为功能坏了，
///    而不是「我写错了」。退回默认值至少还有反应，
///    而且设置页当场就会拦下来（那边问的就是这个函数用的同一套规则）。
fn to_hotkey(value: Option<&Value>, fallback: &str) -> String {
    match value.and_then(|v| v.as_str()) {
        None => fallback.to_string(),
        Some(raw) => match crate::hotkey::parse(raw) {
            // 明确禁用。
            Ok(None) => String::new(),
            Ok(Some(h)) => crate::hotkey::canonical(&h),
            // 写坏了 → 退回默认值。
            Err(_) => fallback.to_string(),
        },
    }
}

/// 透明度：`0..1`（JS `clampOpacity`）。
///
/// 兜底是 **1**（完全可见），不是 0 —— 透明度坏了最多是「不透明」，
/// 全透明的话猫直接看不见，用户会以为程序挂了。
fn clamp_opacity(value: Option<&Value>) -> f64 {
    let n = to_number(value, 1.0);
    n.clamp(0.0, 1.0)
}

/// 缩放：正数，上限 3 倍（JS `clampScale`）。
///
/// 这个倍数是**整体缩放**：窗口按它变大，画面（猫 + 键盘 + 鼠标 + 桌子）
/// 也同比变大 —— 渲染那边不用动，窗口一大，画布跟着大，同一片世界
/// 塞进更多像素，构图一点不变。
fn clamp_scale(value: Option<&Value>) -> f64 {
    let n = to_number(value, 1.0);
    if n <= 0.0 {
        return 1.0;
    }
    n.min(3.0)
}

/// 保存的位置：必须是整数对，否则拿到坏坐标启动时就会跑偏（JS `normalizePosition`）。
fn normalize_position(value: Option<&Value>) -> Option<Position> {
    let obj = value?.as_object()?;
    let x = to_int(obj.get("x"))?;
    let y = to_int(obj.get("y"))?;
    Some(Position { x, y })
}

/// 枚举型字符串：只认白名单里的值。
///
/// 不认的（手改坏的、别的版本写的、拼错的）一律退回默认 ——
/// 这类字段下游都是直接 `match` 的，喂个没见过的值进去只会悄悄走错分支。
fn to_enum(value: Option<&Value>, allowed: &[&str], fallback: &str) -> String {
    match value.and_then(|v| v.as_str()) {
        Some(s) if allowed.contains(&s) => s.to_string(),
        _ => fallback.to_string(),
    }
}

/// 键盘配列：七种（100 / 95 / 80 / 75 / 70 / 65 / 60）。
///
/// 旧版的名字换算成新的："108" → "100"（全尺寸），"98" → "95"（980 / 1800）。
/// 用户升级后配置里还写着老名字，不换算的话会悄悄掉回默认。
fn to_layout(value: Option<&Value>, fallback: &str) -> String {
    const ALLOWED: &[&str] = &["100", "95", "80", "75", "70", "65", "60"];
    match value.and_then(|v| v.as_str()) {
        Some("108") => "100".to_string(),
        Some("98") => "95".to_string(),
        _ => to_enum(value, ALLOWED, fallback),
    }
}

/// 多显示器绑定：`free` / `primary` / 显示器序号（0 起，上限 99）。
///
/// 序号写成数字也认（`"monitor": 1` 和 `"monitor": "1"` 等价）。
fn to_monitor(value: Option<&Value>, fallback: &str) -> String {
    match value {
        Some(Value::String(s)) if s == "free" || s == "primary" => s.clone(),
        Some(Value::String(s))
            if !s.is_empty() && s.len() <= 2 && s.chars().all(|c| c.is_ascii_digit()) =>
        {
            s.clone()
        }
        Some(Value::Number(n)) => match n.as_u64() {
            Some(i) if i <= 99 => i.to_string(),
            _ => fallback.to_string(),
        },
        _ => fallback.to_string(),
    }
}

/// macOS 修饰键重映射：能认的物理键。
pub const REMAP_FROM: [&str; 9] = [
    "LeftCommand",
    "RightCommand",
    "LeftControl",
    "RightControl",
    "LeftOption",
    "RightOption",
    "LeftShift",
    "RightShift",
    "CapsLock",
];

/// macOS 修饰键重映射：能映射成的逻辑键（`None` = 按了当没按）。
pub const REMAP_TO: [&str; 6] = ["Meta", "Control", "Alt", "Shift", "CapsLock", "None"];

/// 重映射规则列表：一条认不出的规则只丢它自己。
///
/// 同一块键盘的同一个物理键只保留最后一条（后写的覆盖先写的），
/// 上限 32 条 —— 配置是手改的，不设上限等于让一个数组把渲染卡住。
fn to_remap_rules(value: Option<&Value>) -> Vec<RemapRule> {
    let Some(list) = value.and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let mut out: Vec<RemapRule> = Vec::new();
    for item in list.iter().take(32) {
        let Some(obj) = item.as_object() else { continue };
        let from = obj.get("from").and_then(|v| v.as_str()).unwrap_or("");
        let to = obj.get("to").and_then(|v| v.as_str()).unwrap_or("");
        if !REMAP_FROM.contains(&from) || !REMAP_TO.contains(&to) {
            continue;
        }
        let device = match obj.get("device").and_then(|v| v.as_str()) {
            Some(d)
                if d == "all"
                    || (!d.is_empty() && d.len() <= 4 && d.chars().all(|c| c.is_ascii_digit())) =>
            {
                d.to_string()
            }
            _ => "all".to_string(),
        };
        out.retain(|r| !(r.device == device && r.from == from));
        out.push(RemapRule {
            device,
            from: from.to_string(),
            to: to.to_string(),
        });
    }
    out
}

// ---------------------------------------------------------------------------
// 主入口
// ---------------------------------------------------------------------------

/// 把一份任意 JSON 收拾成 `Config`。
///
/// **所有**配置入口都必须走这里：
/// - 读配置文件（`config.rs` 的 `load_config`）
/// - 设置页保存（`main.rs` 的 `apply_config`）
/// - 旧目录迁移
///
/// 少走一处，就少一处「一个字段坏 → 整份设置丢」的路。
pub fn sanitize_config(raw: &Value) -> Config {
    let d = Config::default();
    let empty = Map::new();
    let obj = raw.as_object().unwrap_or(&empty);
    let f = |key: &str| obj.get(key);

    Config {
        language: to_enum(f("language"), &LANGUAGES, &d.language),
        coat: to_string_or(f("coat"), &d.coat),
        skin_id: to_string_or(f("skinId"), ""),
        show_keyboard: to_bool(f("showKeyboard"), d.show_keyboard),
        show_mouse: to_bool(f("showMouse"), d.show_mouse),
        left_mouse: to_bool(f("leftMouse"), d.left_mouse),
        auto_demo: to_bool(f("autoDemo"), d.auto_demo),
        global_keys: to_bool(f("globalKeys"), d.global_keys),
        global_mouse: to_bool(f("globalMouse"), d.global_mouse),
        mouse_jitter: to_bool(f("mouseJitter"), d.mouse_jitter),
        mouse_jitter_amount: clamp_opacity(f("mouseJitterAmount")),
        sleep_minutes: to_number(f("sleepMinutes"), d.sleep_minutes).max(0.0),
        opacity: clamp_opacity(f("opacity")),
        scale: clamp_scale(f("scale")),
        always_on_top: to_bool(f("alwaysOnTop"), d.always_on_top),
        auto_launch: to_bool(f("autoLaunch"), d.auto_launch),
        allow_drag: to_bool(f("allowDrag"), d.allow_drag),
        secret_mode: to_bool(f("secretMode"), d.secret_mode),
        headphone_mode: to_bool(f("headphoneMode"), d.headphone_mode),
        float_notes: to_bool(f("floatNotes"), d.float_notes),
        debug: to_bool(f("debug"), d.debug),
        // 三个全局快捷键。写坏了退回默认（护栏见 to_hotkey 的注释）。
        hotkey_open_settings: to_hotkey(f("hotkeyOpenSettings"), &d.hotkey_open_settings),
        hotkey_toggle_pet: to_hotkey(f("hotkeyTogglePet"), &d.hotkey_toggle_pet),
        hotkey_toggle_pause: to_hotkey(f("hotkeyTogglePause"), &d.hotkey_toggle_pause),
        position: normalize_position(f("position")),
        skin_ui: to_enum(f("skinUi"), &["glass", "doodle"], &d.skin_ui),
        keyboard_layout: to_layout(f("keyboardLayout"), &d.keyboard_layout),
        keyboard_facing: to_enum(f("keyboardFacing"), &["cat", "viewer"], &d.keyboard_facing),
        fps_cap: to_enum(f("fpsCap"), &["auto", "60", "30"], &d.fps_cap),
        fullscreen_yield: to_bool(f("fullscreenYield"), d.fullscreen_yield),
        click_through_lock: to_bool(f("clickThroughLock"), d.click_through_lock),
        pause_on_anticheat: to_bool(f("pauseOnAnticheat"), d.pause_on_anticheat),
        autostart_admin: to_bool(f("autostartAdmin"), d.autostart_admin),
        monitor: to_monitor(f("monitor"), &d.monitor),
        mcp_enabled: to_bool(f("mcpEnabled"), d.mcp_enabled),
        mac_remap: to_remap_rules(f("macRemap")),
        // 桌具的三个颜色：坏值一律退回默认，别让一个手滑写坏的配置带走整只猫。
        desk_cap: to_hex_color(f("deskCap"), &d.desk_cap),
        desk_tray: to_hex_color(f("deskTray"), &d.desk_tray),
        desk_mouse: to_hex_color(f("deskMouse"), &d.desk_mouse),
    }
}

/// 在现有配置上打一个补丁（设置页保存用）。
///
/// 合并**之后**再过一遍护栏 —— 补丁里的坏字段只会自己退回兜底值，
/// 不会把没改的字段一起带走。
pub fn merge_config(base: &Config, patch: &Value) -> Config {
    let mut merged = serde_json::to_value(base).unwrap_or(Value::Null);
    if let (Some(obj), Some(patch_obj)) = (merged.as_object_mut(), patch.as_object()) {
        for (k, v) in patch_obj {
            obj.insert(k.clone(), v.clone());
        }
    }
    sanitize_config(&merged)
}

// ---------------------------------------------------------------------------
// 测试
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // -- 基础转换 ----------------------------------------------------------

    #[test]
    fn to_int_rounds_like_js() {
        assert_eq!(to_int(Some(&json!(1657.5))), Some(1658.0));
        // JS 的 Math.round 是「往 +∞ 靠」，Rust 的 f64::round 是「远离零」
        assert_eq!(to_int(Some(&json!(-3.5))), Some(-3.0));
        assert_eq!(to_int(Some(&json!(0))), Some(0.0));
        assert_eq!(to_int(Some(&json!("1657"))), Some(1657.0));
        assert_eq!(to_int(Some(&json!("  42 "))), Some(42.0));
        assert_eq!(to_int(Some(&json!("abc"))), None);
        assert_eq!(to_int(Some(&json!(""))), None);
        assert_eq!(to_int(Some(&Value::Null)), None);
        assert_eq!(to_int(Some(&json!({}))), None);
    }

    #[test]
    fn to_number_keeps_decimals() {
        assert_eq!(to_number(Some(&json!(0.5)), 1.0), 0.5);
        assert_eq!(to_number(Some(&json!("0.25")), 1.0), 0.25);
        assert_eq!(to_number(Some(&json!("x")), 1.0), 1.0);
        assert_eq!(to_number(Some(&json!("")), 1.0), 1.0);
        assert_eq!(to_number(Some(&Value::Null), 1.0), 1.0);
    }

    #[test]
    fn to_bool_knows_that_false_is_false() {
        assert!(to_bool(Some(&json!("yes")), false));
        assert!(!to_bool(Some(&json!("no")), true));
        assert!(!to_bool(Some(&json!("false")), true));
        assert!(!to_bool(Some(&json!("off")), true));
        assert!(!to_bool(Some(&json!(0)), true));
        assert!(to_bool(Some(&json!(1)), false));
        assert!(to_bool(Some(&json!(true)), false));
        // 空串 / 认不出的字符串 → 兜底
        assert!(to_bool(Some(&json!("")), true));
        assert!(to_bool(Some(&json!("maybe")), true));
        // null → 兜底（不是 false）
        assert!(to_bool(Some(&Value::Null), true));
    }

    #[test]
    fn hex_color_only_takes_hash_colors() {
        assert_eq!(to_hex_color(Some(&json!("#fbfbf3")), "#000000"), "#fbfbf3");
        assert_eq!(to_hex_color(Some(&json!("#ABC")), "#000000"), "#aabbcc");
        assert_eq!(to_hex_color(Some(&json!("red")), "#000000"), "#000000");
        assert_eq!(to_hex_color(Some(&json!("#12345")), "#000000"), "#000000");
        assert_eq!(to_hex_color(Some(&Value::Null), "#000000"), "#000000");
    }

    // -- 范围 --------------------------------------------------------------

    #[test]
    fn opacity_is_clamped() {
        assert_eq!(clamp_opacity(Some(&json!(0.5))), 0.5);
        assert_eq!(clamp_opacity(Some(&json!(2))), 1.0);
        assert_eq!(clamp_opacity(Some(&json!(-1))), 0.0);
        assert_eq!(clamp_opacity(Some(&json!("x"))), 1.0);
    }

    #[test]
    fn scale_is_positive_and_capped() {
        assert_eq!(clamp_scale(Some(&json!(1.5))), 1.5);
        assert_eq!(clamp_scale(Some(&json!(0))), 1.0);
        assert_eq!(clamp_scale(Some(&json!(-2))), 1.0);
        assert_eq!(clamp_scale(Some(&json!(99))), 3.0);
    }

    #[test]
    fn position_must_be_an_integer_pair() {
        let p = normalize_position(Some(&json!({ "x": 10.5, "y": 20.5 }))).unwrap();
        assert_eq!((p.x, p.y), (11.0, 21.0));
        assert!(normalize_position(Some(&Value::Null)).is_none());
        assert!(normalize_position(Some(&json!("x"))).is_none());
        assert!(normalize_position(Some(&json!({}))).is_none());
        assert!(normalize_position(Some(&json!({ "x": "bad", "y": 1 }))).is_none());
    }

    // -- 整体行为 ----------------------------------------------------------

    #[test]
    fn dirty_config_keeps_its_good_fields() {
        // 用户机器上那种「脏配置」：字符串透明度 + 小数位置
        let cfg = sanitize_config(&json!({
            "opacity": "0.85", "scale": "1.5", "alwaysOnTop": "yes",
            "position": { "x": 100.25, "y": 1657.5 },
            "skinUi": "doodle", "language": "zh", "allowDrag": true
        }));
        assert_eq!(cfg.opacity, 0.85);
        assert_eq!(cfg.scale, 1.5);
        assert!(cfg.always_on_top);
        let pos = cfg.position.unwrap();
        assert_eq!((pos.x, pos.y), (100.0, 1658.0));
        assert_eq!(cfg.skin_ui, "doodle");
    }

    #[test]
    fn junk_config_falls_back_per_field() {
        let cfg = sanitize_config(&json!({
            "opacity": "x", "scale": "abc", "alwaysOnTop": null,
            "position": "nonsense", "skinUi": "weird", "language": "xx",
            "globalKeys": "yes", "globalMouse": 0, "secretMode": "no",
            "sleepMinutes": "x", "mouseJitterAmount": 5, "coat": 123
        }));
        assert_eq!(cfg.opacity, 1.0);
        assert_eq!(cfg.scale, 1.0);
        // null 表示「值丢了/坏了」，此时回落到默认值，而不是当成 false
        // —— 否则「置顶」会被静默关掉。
        assert!(cfg.always_on_top);
        assert!(cfg.position.is_none());
        assert_eq!(cfg.skin_ui, "glass");
        assert_eq!(cfg.language, "zh");
        assert!(cfg.global_keys);
        assert!(!cfg.global_mouse);
        assert!(!cfg.secret_mode);
        assert_eq!(cfg.sleep_minutes, 2.0);
        assert_eq!(cfg.mouse_jitter_amount, 1.0);
        assert_eq!(cfg.coat, "123");
    }

    #[test]
    fn one_bad_field_does_not_take_the_others_down() {
        // ⚠️ 这是这套护栏存在的全部理由：
        // 旧实现（serde 直接反序列化）会因为 opacity 类型不对，
        // 把**整份**配置都丢掉，用户所有设置一起回默认值。
        let cfg = sanitize_config(&json!({
            "opacity": "0.85",
            "globalKeys": false,
            "skinId": "my-cat",
            "scale": 1.25
        }));
        assert_eq!(cfg.opacity, 0.85);
        assert!(!cfg.global_keys);
        assert_eq!(cfg.skin_id, "my-cat");
        assert_eq!(cfg.scale, 1.25);
    }

    #[test]
    fn missing_fields_use_defaults() {
        let cfg = sanitize_config(&json!({}));
        assert_eq!(cfg.opacity, 1.0);
        assert_eq!(cfg.scale, 1.0);
        assert_eq!(cfg.language, "zh");
        assert_eq!(cfg.skin_ui, "glass");
        assert_eq!(cfg.desk_cap, "#fbfbf3");
        assert_eq!(cfg.desk_tray, "#22231f");
        assert!(cfg.position.is_none());
    }

    #[test]
    fn non_object_input_does_not_panic() {
        for raw in [json!(null), json!("abc"), json!(42), json!([])] {
            let cfg = sanitize_config(&raw);
            assert_eq!(cfg.opacity, 1.0);
            assert_eq!(cfg.scale, 1.0);
        }
    }

    #[test]
    fn merge_keeps_untouched_fields() {
        let base = sanitize_config(&json!({
            "opacity": 0.5, "globalKeys": true, "skinId": "keep-me"
        }));
        let merged = merge_config(&base, &json!({ "scale": 1.5 }));
        assert_eq!(merged.opacity, 0.5);
        assert_eq!(merged.skin_id, "keep-me");
        assert_eq!(merged.scale, 1.5);
    }

    #[test]
    fn merge_survives_a_bad_patch() {
        let base = sanitize_config(&json!({ "opacity": 0.5, "skinId": "keep-me" }));
        let merged = merge_config(&base, &json!({ "opacity": "坏值" }));
        assert_eq!(merged.opacity, 1.0); // 坏字段自己退回兜底
        assert_eq!(merged.skin_id, "keep-me"); // 没被牵连
    }

    #[test]
    fn merge_ignores_a_non_object_patch() {
        let base = sanitize_config(&json!({ "opacity": 0.5 }));
        let merged = merge_config(&base, &json!("not a patch"));
        assert_eq!(merged.opacity, 0.5);
    }

    // -- 新增的枚举字段 ----------------------------------------------------

    #[test]
    fn keyboard_layout_takes_seven_and_maps_legacy_names() {
        // 七种配列都原样认。
        for id in ["100", "95", "80", "75", "70", "65", "60"] {
            let cfg = sanitize_config(&json!({ "keyboardLayout": id }));
            assert_eq!(cfg.keyboard_layout, id);
        }
        // 旧版的名字换算成新的，不掉回默认。
        assert_eq!(sanitize_config(&json!({ "keyboardLayout": "98" })).keyboard_layout, "95");
        assert_eq!(sanitize_config(&json!({ "keyboardLayout": "108" })).keyboard_layout, "100");
        // 认不出的退回默认。
        assert_eq!(sanitize_config(&json!({ "keyboardLayout": "87" })).keyboard_layout, "65");
        assert_eq!(sanitize_config(&json!({})).keyboard_layout, "65");
    }

    #[test]
    fn enum_fields_only_take_whitelisted_values() {
        let cfg = sanitize_config(&json!({
            "keyboardLayout": "75", "keyboardFacing": "viewer", "fpsCap": "30",
            "language": "ja", "monitor": "2", "mcpEnabled": true
        }));
        assert_eq!(cfg.keyboard_layout, "75");
        assert_eq!(cfg.keyboard_facing, "viewer");
        assert_eq!(cfg.fps_cap, "30");
        assert_eq!(cfg.language, "ja");
        assert_eq!(cfg.monitor, "2");
        assert!(cfg.mcp_enabled);

        // 认不出的值退回默认 —— 一个都没见过的值不该悄悄生效。
        let bad = sanitize_config(&json!({
            "keyboardLayout": "87", "keyboardFacing": "sideways", "fpsCap": 144,
            "language": "xx", "monitor": "left", "mcpEnabled": "off"
        }));
        assert_eq!(bad.keyboard_layout, "65");
        assert_eq!(bad.keyboard_facing, "cat");
        assert_eq!(bad.fps_cap, "auto");
        assert_eq!(bad.language, "zh");
        assert_eq!(bad.monitor, "free");
        assert!(!bad.mcp_enabled);

        // 显示器序号写成数字也认。
        assert_eq!(sanitize_config(&json!({ "monitor": 1 })).monitor, "1");
        // 布尔新开关的默认值。
        let d = sanitize_config(&json!({}));
        assert!(!d.fullscreen_yield);
        assert!(!d.click_through_lock);
        assert!(!d.pause_on_anticheat);
        assert!(!d.autostart_admin);
    }

    #[test]
    fn remap_rules_drop_only_the_bad_ones() {
        let cfg = sanitize_config(&json!({
            "macRemap": [
                { "device": "all", "from": "LeftCommand", "to": "Control" },
                { "device": "all", "from": "Nonsense", "to": "Control" },
                { "device": "all", "from": "LeftControl", "to": "Hyper" },
                { "from": "RightOption", "to": "None" },
                // 同一块键盘的同一个键后写的覆盖先写的。
                { "device": "38", "from": "LeftCommand", "to": "Alt" }
            ]
        }));
        assert_eq!(cfg.mac_remap.len(), 3);
        assert_eq!(cfg.mac_remap[0].from, "LeftCommand");
        assert_eq!(cfg.mac_remap[0].to, "Control");
        // 设备没写 → 当成所有键盘。
        assert_eq!(cfg.mac_remap[1].from, "RightOption");
        assert_eq!(cfg.mac_remap[1].device, "all");
        assert_eq!(cfg.mac_remap[2].device, "38");
        assert_eq!(cfg.mac_remap[2].to, "Alt");

        // 不是数组 / 是空数组 → 空规则。
        assert!(sanitize_config(&json!({ "macRemap": "nope" })).mac_remap.is_empty());
        assert!(sanitize_config(&json!({ "macRemap": [] })).mac_remap.is_empty());
    }
}
