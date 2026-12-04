use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use tauri::{AppHandle, Manager};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Position {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    pub language: String,
    pub coat: String,
    pub skin_id: String,
    pub show_keyboard: bool,
    pub show_mouse: bool,
    pub left_mouse: bool,
    pub auto_demo: bool,
    pub global_keys: bool,
    pub global_mouse: bool,
    pub mouse_jitter: bool,
    pub mouse_jitter_amount: f64,
    pub sleep_minutes: f64,
    pub opacity: f64,
    pub scale: f64,
    pub always_on_top: bool,
    pub auto_launch: bool,
    pub allow_drag: bool,
    pub secret_mode: bool,
    pub headphone_mode: bool,
    /// 播放音频/视频时小猫周围飘音符 —— **不管有没有插耳机**。
    ///
    /// ⚠️ 跟 `headphone_mode` 是两件事，别混：
    ///   - `headphone_mode`：插了耳机 → 猫戴上耳机 → 飘**歌词**；
    ///   - `float_notes`：机器在出声 → 飘**音符**。
    /// 猫戴不戴耳机只由 `headphone_mode` + 设备决定，
    /// 音符照飘不误 —— 没插耳机时就是「一只没戴耳机、在听歌的猫」。
    pub float_notes: bool,
    pub debug: bool,
    /// 全局快捷键：打开设置窗口。空串 = 禁用。
    ///
    /// ⚠️ 存的是「规格串」（`Ctrl+Alt+S`），不是拆成四个字段 ——
    ///    拆开存的话，用户改一个键就要改四个字段，
    ///    而且「只按了其中两个」这种半截状态没法表达。
    pub hotkey_open_settings: String,
    /// 全局快捷键：显示 / 隐藏小猫。空串 = 禁用。
    pub hotkey_toggle_pet: String,
    pub position: Option<Position>,
    pub skin_ui: String,
    // 桌具配色：键帽、键托、鼠标身。
    //
    // ⚠️ 这三个是**全局**设置，不跟着皮肤走 —— 桌子是桌子，猫是猫，
    //   换一件毛色不该把用户的桌子也换掉。
    // 默认值就是原来那套硬编码色（米白键帽 + 近黑键托），一个像素都不变。
    pub desk_cap: String,
    pub desk_tray: String,
    pub desk_mouse: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            language: "zh".to_string(),
            coat: "jiba".to_string(),
            skin_id: String::new(),
            show_keyboard: true,
            show_mouse: true,
            left_mouse: false,
            auto_demo: false,
            global_keys: true,
            global_mouse: true,
            mouse_jitter: false,
            mouse_jitter_amount: 0.5,
            sleep_minutes: 2.0,
            opacity: 1.0,
            scale: 1.0,
            always_on_top: true,
            auto_launch: false,
            allow_drag: true,
            secret_mode: true,
            headphone_mode: true,
            float_notes: true,
            debug: false,
            hotkey_open_settings: crate::hotkey::DEFAULT_OPEN_SETTINGS.to_string(),
            hotkey_toggle_pet: crate::hotkey::DEFAULT_TOGGLE_PET.to_string(),
            position: None,
            skin_ui: "glass".to_string(),
            desk_cap: "#fbfbf3".to_string(),
            desk_tray: "#22231f".to_string(),
            desk_mouse: "#fbfbf3".to_string(),
        }
    }
}

pub fn tr(lang: &str, key: &str) -> &'static str {
    let en = lang == "en";
    match key {
        "settingsTitle" => if en { "LittleThing · Settings" } else { "小叽 · 设置" },
        "demoTitle" => if en { "LittleThing · Demo" } else { "小叽 · 演示" },
        "skinEditorTitle" => if en { "LittleThing · Custom Skin" } else { "小叽 · 自定义皮肤" },
        "trayTip" => if en { "LittleThing · Desktop Pet" } else { "小叽 · 桌宠" },
        "togglePet" => if en { "Show / Hide LittleThing" } else { "显示 / 隐藏 小叽" },
        "settings" => if en { "Settings…" } else { "设置…" },
        "resetPosition" => if en { "Bring Window On Screen" } else { "窗口回到屏幕内" },
        "checkUpdate" => if en { "Check for Updates…" } else { "检查更新…" },
        "quit" => if en { "Quit" } else { "退出" },
        _ => "",
    }
}

pub fn data_dir(app: &AppHandle) -> PathBuf {
    app.path()
        .app_data_dir()
        .unwrap_or_else(|_| std::env::temp_dir().join("littlething-cat-desktop"))
}

pub fn config_file(app: &AppHandle) -> PathBuf {
    data_dir(app).join("pet-config.json")
}

pub fn skins_file(app: &AppHandle) -> PathBuf {
    data_dir(app).join("custom-skins.json")
}

/// 老版本的数据目录名（跟新目录平级）。
///
/// v1.0.5 ~ v1.0.9 用的标识符是 `com.workbuddy.littlething.cat`。
/// 标识符就是数据目录的名字，换了它目录也跟着换 ——
/// 老用户的设置和自定义皮肤在这里找，找到就搬到新目录。
const LEGACY_IDENTIFIER_DIRS: [&str; 1] = ["com.workbuddy.littlething.cat"];

/// 老版本的数据目录，按优先级：先换标识符之前的那个，再是 Electron 时代的 `*-cat-desktop`。
fn legacy_dirs(app: &AppHandle) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Some(root) = data_dir(app).parent().map(|p| p.to_path_buf()) else {
        return out;
    };
    for name in LEGACY_IDENTIFIER_DIRS {
        let dir = root.join(name);
        if dir.is_dir() {
            out.push(dir);
        }
    }
    let current_name = data_dir(app)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_string();
    if let Ok(entries) = fs::read_dir(&root) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name == current_name || !name.ends_with("-cat-desktop") {
                continue;
            }
            out.push(entry.path());
        }
    }
    out
}

pub fn load_config(app: &AppHandle) -> Config {
    let path = config_file(app);
    if let Ok(text) = fs::read_to_string(&path) {
        if let Some(cfg) = parse_config(&text) {
            return cfg;
        }
    }
    // 新目录里没有能用的配置 —— 去老目录找（换标识符之前的、Electron 时代的），
    // 找到就按新格式存一份到新目录。
    for legacy in legacy_dirs(app) {
        if let Ok(text) = fs::read_to_string(legacy.join("pet-config.json")) {
            if let Some(cfg) = parse_config(&text) {
                save_config(app, &cfg);
                return cfg;
            }
        }
    }
    Config::default()
}

/// 读一份配置文本，逐字段过护栏。
///
/// ⚠️ 故意**不**用 `serde_json::from_str::<Config>`：
///   那是「全有或全无」——一个字段类型不对（比如老版本留下的
///   `opacity: "0.85"`），整份配置都读不出来，用户所有设置一起丢。
///   护栏版是一个字段坏、只坏那一个字段。
fn parse_config(text: &str) -> Option<Config> {
    let raw: serde_json::Value = serde_json::from_str(text).ok()?;
    Some(crate::sanitize::sanitize_config(&raw))
}

pub fn save_config(app: &AppHandle, cfg: &Config) {
    let path = config_file(app);
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    if let Ok(json) = serde_json::to_string_pretty(cfg) {
        let _ = fs::write(path, json);
    }
}

pub fn read_skins(app: &AppHandle) -> String {
    if let Ok(text) = fs::read_to_string(skins_file(app)) {
        return text;
    }
    // 新目录里还没有皮肤文件：老目录里有就搬过来（只搬一次）。
    for legacy in legacy_dirs(app) {
        if let Ok(text) = fs::read_to_string(legacy.join("custom-skins.json")) {
            if !text.trim().is_empty() {
                write_skins(app, &text);
            }
            return text;
        }
    }
    String::new()
}

pub fn write_skins(app: &AppHandle, text: &str) -> bool {
    let path = skins_file(app);
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    fs::write(path, text).is_ok()
}

pub fn get_worn_skin(app: &AppHandle, skin_id: &str) -> serde_json::Value {
    if skin_id.is_empty() {
        return serde_json::Value::Null;
    }
    let raw = read_skins(app);
    if raw.is_empty() {
        return serde_json::Value::Null;
    }
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) {
        if let Some(list) = val.get("skins").and_then(|v| v.as_array()) {
            for s in list {
                if s.get("id").and_then(|v| v.as_str()) == Some(skin_id) {
                    return s.clone();
                }
            }
        }
    }
    serde_json::Value::Null
}

pub fn debug_log(message: &str) {
    use std::io::Write;
    let path = std::env::temp_dir().join("littlething-pet-debug.log");
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{}", message);
    }
    // macOS 上 temp_dir 是 `/var/folders/…/T/` —— 用户根本找不着，
    // 出了事要让他把日志发出来就难了。
    // 所以在 `~/Library/Logs/LittleThing/` 再留一份（能找到的固定位置）。
    #[cfg(target_os = "macos")]
    {
        if let Ok(home) = std::env::var("HOME") {
            let dir = std::path::Path::new(&home).join("Library").join("Logs").join("LittleThing");
            if fs::create_dir_all(&dir).is_ok() {
                let path = dir.join("littlething-pet-debug.log");
                if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(path) {
                    let _ = writeln!(f, "{}", message);
                }
            }
        }
    }
}
