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

/// macOS 键盘修饰键重映射的一条规则。
///
/// 场景：Mac 上接了一块 Windows 键盘，Command / Control 的位置是反的。
/// 规则说「把某块键盘上的某个物理修饰键当成另一个修饰键」。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RemapRule {
    /// 哪块键盘：`all` = 所有键盘；否则是 macOS 事件里报的键盘类型号（37/38/39/40…）。
    pub device: String,
    /// 物理上按下的键：LeftCommand / RightCommand / LeftControl / RightControl /
    /// LeftOption / RightOption / LeftShift / RightShift / CapsLock。
    pub from: String,
    /// 当成哪个修饰键：Meta / Control / Alt / Shift / CapsLock / None（按了不算修饰键）。
    pub to: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    /// 界面语言：`auto`（跟随系统）| zh | zh-TW | en | ja | ko | es | fr | de | ru。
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
    /// 全局快捷键：暂停监听并隐藏小猫（防反作弊）。空串 = 禁用。
    pub hotkey_toggle_pause: String,
    pub position: Option<Position>,
    pub skin_ui: String,
    /// 键盘配列：`65` / `98` / `108`（默认 65，跟旧版一模一样）。
    pub keyboard_layout: String,
    /// 键盘朝向：`cat`（面向猫 —— 猫敲着顺手）/ `viewer`（面向观众）。
    pub keyboard_facing: String,
    /// 帧率上限：`auto`（平时 60、闲置 30、深度闲置 15）/ `60` / `30`。
    pub fps_cap: String,
    /// 全屏（看视频 / 玩游戏）时自动把猫藏起来。
    pub fullscreen_yield: bool,
    /// 穿透锁定：整个窗口穿透，按住 Alt / Option 才临时接鼠标。
    pub click_through_lock: bool,
    /// 前台是带反作弊的游戏时，自动暂停监听并隐藏小猫。
    pub pause_on_anticheat: bool,
    /// 开机自启时以管理员身份运行（Windows，免 UAC）。
    pub autostart_admin: bool,
    /// 多显示器绑定：`free`（自由摆放）/ `primary`（主显示器）/ 显示器序号（从 0 起）。
    pub monitor: String,
    /// MCP server 总开关（让 AI 主动读改小叽）。
    pub mcp_enabled: bool,
    /// macOS：键盘修饰键重映射规则（每块键盘一条）。
    pub mac_remap: Vec<RemapRule>,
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
            hotkey_toggle_pause: crate::hotkey::DEFAULT_TOGGLE_PAUSE.to_string(),
            position: None,
            skin_ui: "glass".to_string(),
            keyboard_layout: "65".to_string(),
            keyboard_facing: "cat".to_string(),
            fps_cap: "auto".to_string(),
            fullscreen_yield: false,
            click_through_lock: false,
            pause_on_anticheat: false,
            autostart_admin: false,
            monitor: "free".to_string(),
            mcp_enabled: false,
            mac_remap: Vec::new(),
            desk_cap: "#fbfbf3".to_string(),
            desk_tray: "#22231f".to_string(),
            desk_mouse: "#fbfbf3".to_string(),
        }
    }
}

/// 配置里能存的界面语言。
///
/// `auto` = 跟随系统（前端按 `navigator.language` 解析；后端先用自己的探测，
/// 前端起来之后再把解析结果报回来覆盖 —— 见 `set_ui_language`）。
pub const LANGUAGES: [&str; 10] = ["auto", "zh", "zh-TW", "en", "ja", "ko", "es", "fr", "de", "ru"];

/// 真正有文案的九种语言（`auto` 解析完会落到其中之一）。
pub const CONCRETE_LANGUAGES: [&str; 9] = ["zh", "zh-TW", "en", "ja", "ko", "es", "fr", "de", "ru"];

/// 界面实际在用的语言 —— 前端起来之后报一次（见 `ui_report_language`）。
///
/// ⚠️ 只有一个「当前值」，不区分窗口：所有窗口跑的是同一份配置，
///    解析出来的语言必然一致。
static UI_LANGUAGE: std::sync::Mutex<Option<&'static str>> = std::sync::Mutex::new(None);

/// 前端把它解析出来的语言报给后端（`auto` 时后端才认得准）。
pub fn set_ui_language(lang: &str) {
    // 从常量表里取回那个 `&'static str` —— 不能把调用者借来的 `&str` 存进全局。
    let resolved = CONCRETE_LANGUAGES
        .iter()
        .find(|l| **l == lang)
        .copied()
        .unwrap_or("en");
    if let Ok(mut slot) = UI_LANGUAGE.lock() {
        *slot = Some(resolved);
    }
}

/// 把任意 locale 串（`zh-CN` / `zh_TW` / `ja` / `pt-BR`…）收成九种语言之一。
pub fn match_locale(raw: &str) -> &'static str {
    let lower = raw.trim().to_ascii_lowercase().replace('_', "-");
    if lower.starts_with("zh") {
        // 繁体只看后缀：台湾 / 香港 / 澳门。
        if lower.ends_with("-tw") || lower.ends_with("-hk") || lower.ends_with("-mo") || lower.ends_with("-hant") {
            return "zh-TW";
        }
        return "zh";
    }
    let head = lower.split('-').next().unwrap_or("");
    match head {
        "en" => "en",
        "ja" => "ja",
        "ko" => "ko",
        "es" => "es",
        "fr" => "fr",
        "de" => "de",
        "ru" => "ru",
        _ => "en",
    }
}

/// 后端自己探一次系统语言（前端还没报上来时用）。
///
/// 只在 `auto` 下走到这里。探测不到就当英文 ——
/// 认不出的系统语言总比乱猜一种强。
pub fn detect_system_language() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::Globalization::GetUserDefaultLocaleName;
        let mut buf = [0u16; 85];
        // 失败（返回 0）时缓冲区保持全零，下面的 match_locale 会落到 "en"。
        let len = unsafe { GetUserDefaultLocaleName(&mut buf) } as usize;
        if len > 0 && len <= buf.len() {
            let text = String::from_utf16_lossy(&buf[..len.saturating_sub(1)]);
            return match_locale(&text);
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        // macOS 的 GUI 进程也会带上 LANG / LC_ALL（由登录会话按地区设置）。
        for key in ["LC_ALL", "LC_MESSAGES", "LANG", "LANGUAGE"] {
            if let Ok(v) = std::env::var(key) {
                let first = v.split(':').next().unwrap_or("").split('.').next().unwrap_or("");
                if !first.is_empty() && first != "C" && first != "POSIX" {
                    return match_locale(first);
                }
            }
        }
    }
    "en"
}

/// 配置里的语言码 → 实际有文案的九种之一。
pub fn resolve_language(lang: &str) -> &'static str {
    if let Some(v) = CONCRETE_LANGUAGES.iter().find(|l| **l == lang).copied() {
        return v;
    }
    if let Ok(slot) = UI_LANGUAGE.lock() {
        if let Some(v) = *slot {
            return v;
        }
    }
    detect_system_language()
}

/// 后端自己那几条文案（窗口标题 / 托盘提示 / 右键菜单）。
///
/// 九种语言各一份；不认的语言一律走英文。
pub fn tr(lang: &str, key: &str) -> &'static str {
    let lang = resolve_language(lang);
    // 顺序：简中、繁中、英、日、韩、西、法、德、俄。
    let pick = |zh: &'static str,
                tw: &'static str,
                en: &'static str,
                ja: &'static str,
                ko: &'static str,
                es: &'static str,
                fr: &'static str,
                de: &'static str,
                ru: &'static str|
     -> &'static str {
        match lang {
            "zh" => zh,
            "zh-TW" => tw,
            "ja" => ja,
            "ko" => ko,
            "es" => es,
            "fr" => fr,
            "de" => de,
            "ru" => ru,
            _ => en,
        }
    };
    match key {
        "settingsTitle" => pick("小叽 · 设置", "小叽 · 設定", "LittleThing · Settings", "小叽 · 設定", "小叽 · 설정", "LittleThing · Ajustes", "LittleThing · Réglages", "LittleThing · Einstellungen", "LittleThing · Настройки"),
        "demoTitle" => pick("小叽 · 演示", "小叽 · 展示", "LittleThing · Demo", "小叽 · デモ", "小叽 · 데모", "LittleThing · Demo", "LittleThing · Démo", "LittleThing · Demo", "LittleThing · Демо"),
        "skinEditorTitle" => pick("小叽 · 自定义皮肤", "小叽 · 自訂皮膚", "LittleThing · Custom Skin", "小叽 · カスタムスキン", "小叽 · 커스텀 스킨", "LittleThing · Skin personalizado", "LittleThing · Skin personnalisé", "LittleThing · Eigenes Fell", "LittleThing · Свой окрас"),
        "trayTip" => pick("小叽 · 桌宠", "小叽 · 桌面寵物", "LittleThing · Desktop Pet", "小叽 · デスクトップペット", "小叽 · 데스크톱 펫", "LittleThing · Mascota de escritorio", "LittleThing · Mascotte de bureau", "LittleThing · Desktop-Haustier", "LittleThing · Питомец рабочего стола"),
        "hidePet" => pick("隐藏小叽（照常监听）", "隱藏小叽（照常監聽）", "Hide LittleThing (keep listening)", "小叽を非表示（監視は継続）", "小叽 숨기기(감시 계속)", "Ocultar LittleThing (seguir escuchando)", "Masquer LittleThing (écoute maintenue)", "LittleThing ausblenden (hört weiter zu)", "Скрыть LittleThing (продолжать слушать)"),
        "showPet" => pick("显示小叽", "顯示小叽", "Show LittleThing", "小叽を表示", "小叽 표시", "Mostrar LittleThing", "Afficher LittleThing", "LittleThing anzeigen", "Показать LittleThing"),
        "menuInbox" => pick("还需要你（{n}）", "還需要你（{n}）", "Still needs you ({n})", "あなたが必要（{n}）", "당신이 필요해요({n})", "Aún te necesita ({n})", "A encore besoin de vous ({n})", "Braucht dich noch ({n})", "Всё ещё ждёт вас ({n})"),
        "settings" => pick("设置…", "設定…", "Settings…", "設定…", "설정…", "Ajustes…", "Réglagages…", "Einstellungen…", "Настройки…"),
        "resetPosition" => pick("窗口回到屏幕内", "視窗回到螢幕內", "Bring Window On Screen", "ウィンドウを画面内に戻す", "창을 화면 안으로", "Traer la ventana a la pantalla", "Ramener la fenêtre à l'écran", "Fenster zurück auf den Bildschirm", "Вернуть окно на экран"),
        "checkUpdate" => pick("检查更新…", "檢查更新…", "Check for Updates…", "更新を確認…", "업데이트 확인…", "Buscar actualizaciones…", "Rechercher des mises à jour…", "Nach Updates suchen…", "Проверить обновления…"),
        "pauseListening" => pick("暂停监听并隐藏（防反作弊）", "暫停監聽並隱藏（防反作弊）", "Pause listening & hide (anti-cheat)", "監視を一時停止して隠す（チート対策）", "감시 일시정지 및 숨기기(안티치트)", "Pausar escucha y ocultar (antitrampas)", "Suspendre l'écoute et masquer (anti-triche)", "Überwachung pausieren und ausblenden (Anti-Cheat)", "Приостановить слежение и скрыть (античит)"),
        "resumeListening" => pick("恢复监听并显示小叽", "恢復監聽並顯示小叽", "Resume listening & show LittleThing", "監視を再開して小叽を表示", "감시 재개 및 小叽 표시", "Reanudar escucha y mostrar LittleThing", "Reprendre l'écoute et afficher LittleThing", "Überwachung fortsetzen und LittleThing anzeigen", "Возобновить слежение и показать LittleThing"),
        "relaunchAdmin" => pick("以管理员身份重启", "以系統管理員身分重新啟動", "Relaunch as Administrator", "管理者として再起動", "관리자 권한으로 다시 시작", "Reiniciar como administrador", "Relancer en administrateur", "Als Administrator neu starten", "Перезапустить от имени администратора"),
        "quit" => pick("退出", "結束", "Quit", "終了", "종료", "Salir", "Quitter", "Beenden", "Выход"),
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

#[cfg(test)]
mod tests {
    use super::*;

    /// 窗口标题 / 托盘提示 / 右键菜单用到的每个 key，在九种语言里都得有字。
    ///
    /// `tr` 认不出的 key 返回空串 —— 菜单项会变成一行空白，用户只看到「点了没反应」。
    /// 以后加了菜单项忘了补翻译，这个测试会红。
    #[test]
    fn menu_keys_have_text_in_every_language() {
        const KEYS: [&str; 13] = [
            "settingsTitle",
            "demoTitle",
            "skinEditorTitle",
            "trayTip",
            "hidePet",
            "showPet",
            "settings",
            "resetPosition",
            "checkUpdate",
            "pauseListening",
            "resumeListening",
            "relaunchAdmin",
            "quit",
        ];
        for key in KEYS {
            for lang in CONCRETE_LANGUAGES {
                let text = tr(lang, key);
                assert!(!text.is_empty(), "tr({:?}, {:?}) is empty", lang, key);
            }
        }
    }

    /// 认不出的语言码要落到九种之一，不能把界面弄成空的。
    #[test]
    fn unknown_language_falls_back_to_a_real_language() {
        for raw in ["", "xx", "klingon", "auto", "zh-Hans", "pt-BR"] {
            let lang = resolve_language(raw);
            assert!(CONCRETE_LANGUAGES.contains(&lang), "{:?} -> {:?}", raw, lang);
        }
    }
}
