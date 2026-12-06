//! 全局快捷键。
//!
//! ⚠️ 为什么不用 Electron v1 那套 `globalShortcut.register`：
//!   Tauri 没有对应的东西，而 macOS 上「注册全局快捷键」还得另要一份权限。
//!   我们本来就有一条全局键盘流（Windows 的 WH_KEYBOARD_LL、
//!   macOS 的 CGEventTap），**在流里判组合键**就够了 ——
//!   零新增权限，macOS 上只需要用户已经给过的「输入监控」。
//!
//! 键名词表跟 input.rs 是同一套（`KeyA`..`KeyZ` / `Digit0`..`Digit9` /
//! `F1`..`F12` / `Space` / `Enter` / `ArrowLeft` …），
//! 所以这个文件只做一件事：把「用户写的字符串」翻译成「词表里的名字」。
//!
//! 规格串长这样：`Ctrl+Alt+S`。
//!   - 修饰键：`Ctrl` / `Alt` / `Shift` / `Meta`（macOS 上就是 Command）。
//!   - 触发键：字母、数字、F1–F12，或者具名的键（`Space` / `Enter` / `Left` …）。
//!   - 留空（或写 `none`）= 禁用这个快捷键。
//!
//! ⚠️ 修饰键要**刚好**对上：规格写 `Ctrl+Alt+S`，用户又按了 Shift，
//!    就不触发。多按一个键就误触发，比不触发更烦人。

use std::sync::{Arc, Mutex};

/// 「打开设置」这个动作的默认快捷键。
pub const DEFAULT_OPEN_SETTINGS: &str = "Ctrl+Alt+S";
/// 「显示 / 隐藏小猫」这个动作的默认快捷键。
pub const DEFAULT_TOGGLE_PET: &str = "Ctrl+Alt+H";
/// 「暂停监听并隐藏小猫」这个动作的默认快捷键（防反作弊）。
pub const DEFAULT_TOGGLE_PAUSE: &str = "Ctrl+Alt+P";

/// 一个快捷键。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hotkey {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub meta: bool,
    /// 触发键 —— 我们自己的键名词表里的名字（`KeyS` / `Digit1` / `F5` …）。
    pub key: &'static str,
}

/// 当前按着的修饰键。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub meta: bool,
}

impl Modifiers {
    /// 按下 / 松开一个键之后，把修饰键状态更新一下。
    ///
    /// 只给 **Windows** 和 **Linux** 用 —— 那两边的事件里没有
    /// 「当前修饰键」的现成信息，得自己跟踪
    /// （Windows 的 `WH_KEYBOARD_LL` 和 Linux 的 XRecord
    /// 都是系统级录制，keydown / keyup 都收得到）。
    ///
    /// macOS 直接读事件自带的 flags，不用这个。
    #[cfg_attr(
        not(any(target_os = "windows", target_os = "macos", target_os = "linux")),
        allow(dead_code)
    )]
    pub fn apply(&mut self, code: &str, down: bool) {
        match code {
            "ShiftLeft" | "ShiftRight" => self.shift = down,
            "ControlLeft" | "ControlRight" => self.ctrl = down,
            "AltLeft" | "AltRight" => self.alt = down,
            "MetaLeft" | "MetaRight" => self.meta = down,
            _ => {}
        }
    }
}

/// 快捷键能触发的动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// 打开设置窗口。
    OpenSettings,
    /// 显示 / 隐藏小猫。
    TogglePet,
    /// 暂停 / 恢复「监听 + 显示」（防反作弊）。
    TogglePause,
}

/// 当前生效的三个快捷键。
#[derive(Debug, Clone, Default)]
pub struct HotkeySet {
    pub open_settings: Option<Hotkey>,
    pub toggle_pet: Option<Hotkey>,
    pub toggle_pause: Option<Hotkey>,
}

impl HotkeySet {
    /// 从配置里的三个字符串建出来。
    ///
    /// ⚠️ 写坏了的那一个**只是它自己**退回默认（另两个照样生效）——
    ///    跟 sanitize.rs 的护栏一个脾气：一个字段坏，不带倒别的字段。
    pub fn from_config(open: &str, toggle: &str, pause: &str) -> Self {
        Self {
            open_settings: parse_or(open, DEFAULT_OPEN_SETTINGS),
            toggle_pet: parse_or(toggle, DEFAULT_TOGGLE_PET),
            toggle_pause: parse_or(pause, DEFAULT_TOGGLE_PAUSE),
        }
    }
}

/// 全局快捷键的共享状态。
///
/// 为什么要 `Arc<Mutex<…>>`：
///   1. 输入线程（hook / tap 回调）要读它来判组合键；
///   2. 用户在设置页改了快捷键后，**不用重启 hook** —— 主线程换个内容就行。
///
/// ⚠️ 锁只用来读写这么点东西，持有时间是微秒级。
///    千万别在**持锁的时候**去干会阻塞的事（建窗口、等线程…）。
#[derive(Clone)]
pub struct Shared {
    inner: Arc<Mutex<State>>,
}

#[derive(Debug, Default)]
struct State {
    set: HotkeySet,
    /// 已经触发过的触发键 —— 用来挡住「按住不放」时系统重复发下来的 keydown。
    fired: Option<&'static str>,
}

impl Shared {
    pub fn new(set: HotkeySet) -> Self {
        Self {
            inner: Arc::new(Mutex::new(State {
                set,
                fired: None,
            })),
        }
    }

    /// 主线程用：用户改了设置，换掉生效的快捷键。
    pub fn replace(&self, set: HotkeySet) {
        let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        st.set = set;
        st.fired = None;
    }

    /// 现在有没有生效的快捷键。
    ///
    /// 用来决定「要不要把键盘钩子装上」——
    /// 用户只想用快捷键、不想看键盘浮窗时，钩子也得装，
    /// 否则快捷键永远是死的。
    ///
    /// ⚠️ 只在有全局键盘流的平台上有用（Windows / macOS / Linux-X11）——
    ///    别的平台编译不到这个函数。
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    pub fn any_enabled(&self) -> bool {
        let st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        st.set.open_settings.is_some()
            || st.set.toggle_pet.is_some()
            || st.set.toggle_pause.is_some()
    }

    /// 输入线程用：判一次键。
    ///
    /// `is_down` 为 false（松键）时只负责清掉「已触发」标记，不触发动作。
    pub fn match_key(
        &self,
        code: &'static str,
        mods: Modifiers,
        is_down: bool,
    ) -> Option<Action> {
        let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if !is_down {
            if st.fired == Some(code) {
                st.fired = None;
            }
            return None;
        }
        // 按住不放时系统会重复发 keydown —— 只认第一次。
        if st.fired == Some(code) {
            return None;
        }
        // 修饰键自己按下去不触发任何动作。
        if is_modifier(code) {
            return None;
        }
        let action = if st
            .set
            .open_settings
            .as_ref()
            .is_some_and(|h| h.matches(code, mods))
        {
            Some(Action::OpenSettings)
        } else if st
            .set
            .toggle_pet
            .as_ref()
            .is_some_and(|h| h.matches(code, mods))
        {
            Some(Action::TogglePet)
        } else if st
            .set
            .toggle_pause
            .as_ref()
            .is_some_and(|h| h.matches(code, mods))
        {
            Some(Action::TogglePause)
        } else {
            None
        };
        if action.is_some() {
            st.fired = Some(code);
        }
        action
    }
}

impl Hotkey {
    /// 这个快捷键是不是被这一次按键命中了？
    ///
    /// ⚠️ 修饰键要**刚好**对上 —— 规格写 `Ctrl+Alt+S`，用户又按了 Shift，
    ///    就不算命中。
    pub fn matches(&self, code: &str, mods: Modifiers) -> bool {
        self.key == code
            && self.ctrl == mods.ctrl
            && self.alt == mods.alt
            && self.shift == mods.shift
            && self.meta == mods.meta
    }
}

/// 快捷键写坏了 —— 具体坏在哪儿。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParseError {
    /// 认不出来：键名不对、修饰键拼错、给了两个触发键…
    Bad,
    /// 键名是认得出来的，但没带修饰键。
    ///
    /// 分开报是为了给用户一句有用的话：
    /// 「这个写法认不出来」他不知道该改什么，
    /// 「得带 Ctrl / Alt / Shift / Meta」他立刻知道。
    NeedsModifier,
}

/// 解析一个快捷键字段。
///
/// - `Ok(None)` = 明确禁用（空串 / `none` / `off`）
/// - `Err(e)` = 写坏了 —— 调用方应该退回默认值
pub fn parse(raw: &str) -> Result<Option<Hotkey>, ParseError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if matches!(
        trimmed.to_ascii_lowercase().as_str(),
        "none" | "off" | "disabled"
    ) {
        return Ok(None);
    }
    let mut ctrl = false;
    let mut alt = false;
    let mut shift = false;
    let mut meta = false;
    let mut key: Option<&'static str> = None;
    for part in trimmed.split('+') {
        let token = part.trim();
        if token.is_empty() {
            return Err(ParseError::Bad);
        }
        match token.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => ctrl = true,
            "alt" | "option" | "opt" => alt = true,
            "shift" => shift = true,
            "cmd" | "command" | "meta" | "super" | "win" => meta = true,
            _ => {
                // 两个触发键 —— 写错了。
                if key.is_some() {
                    return Err(ParseError::Bad);
                }
                key = Some(key_name(token).ok_or(ParseError::Bad)?);
            }
        }
    }
    let key = key.ok_or(ParseError::Bad)?;
    // 没有修饰键的快捷键太危险：随手按一下就把设置窗口弹出来。
    // 只放行 F1–F12 / Pause / ScrollLock 这种「几乎没人拿来干正事」的键。
    if !(ctrl || alt || shift || meta) && !is_bare_safe(key) {
        return Err(ParseError::NeedsModifier);
    }
    Ok(Some(Hotkey {
        ctrl,
        alt,
        shift,
        meta,
        key,
    }))
}

/// 带兜底的解析：写坏了就退回 `fallback`。
///
/// sanitize.rs 用它，`HotkeySet::from_config` 也用它 —— 同一套判定，
/// 不会出现「配置里存的是坏的、运行时却当成另一种意思」。
pub fn parse_or(raw: &str, fallback: &str) -> Option<Hotkey> {
    match parse(raw) {
        Ok(v) => v,
        Err(_) => parse(fallback).unwrap_or(None),
    }
}

/// 把快捷键写回规范串（给设置页显示、给配置文件存）。
pub fn canonical(h: &Hotkey) -> String {
    let mut parts: Vec<&str> = Vec::new();
    if h.ctrl {
        parts.push("Ctrl");
    }
    if h.alt {
        parts.push("Alt");
    }
    if h.shift {
        parts.push("Shift");
    }
    if h.meta {
        parts.push("Meta");
    }
    parts.push(display_key(h.key));
    parts.join("+")
}

/// 键名 → 显示用的名字（`KeyS` → `S`，`Digit1` → `1`）。
pub fn display_key(key: &str) -> &str {
    if let Some(rest) = key.strip_prefix("Key") {
        if rest.len() == 1 {
            return rest;
        }
    }
    if let Some(rest) = key.strip_prefix("Digit") {
        if rest.len() == 1 {
            return rest;
        }
    }
    key
}

/// 这个键是不是修饰键？（修饰键自己按下去不触发动作）
pub fn is_modifier(code: &str) -> bool {
    matches!(
        code,
        "ShiftLeft"
            | "ShiftRight"
            | "ControlLeft"
            | "ControlRight"
            | "AltLeft"
            | "AltRight"
            | "MetaLeft"
            | "MetaRight"
    )
}

/// 单独按（不带修饰键）也允许的键。
fn is_bare_safe(key: &str) -> bool {
    matches!(key, "Pause" | "ScrollLock") || F_KEYS.contains(&key)
}

const LETTERS: [&str; 26] = [
    "KeyA", "KeyB", "KeyC", "KeyD", "KeyE", "KeyF", "KeyG", "KeyH", "KeyI", "KeyJ", "KeyK", "KeyL",
    "KeyM", "KeyN", "KeyO", "KeyP", "KeyQ", "KeyR", "KeyS", "KeyT", "KeyU", "KeyV", "KeyW", "KeyX",
    "KeyY", "KeyZ",
];

const DIGITS: [&str; 10] = [
    "Digit0", "Digit1", "Digit2", "Digit3", "Digit4", "Digit5", "Digit6", "Digit7", "Digit8",
    "Digit9",
];

const F_KEYS: [&str; 12] = [
    "F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12",
];

/// 用户写的键名 → 我们的键名词表。
fn key_name(token: &str) -> Option<&'static str> {
    let lower = token.to_ascii_lowercase();
    if token.chars().count() == 1 {
        let ch = token.chars().next()?;
        if ch.is_ascii_alphabetic() {
            let idx = (ch.to_ascii_uppercase() as usize) - ('A' as usize);
            return Some(LETTERS[idx]);
        }
        if ch.is_ascii_digit() {
            let idx = (ch as usize) - ('0' as usize);
            return Some(DIGITS[idx]);
        }
    }
    if let Some(n) = f_key(&lower) {
        return Some(n);
    }
    match lower.as_str() {
        "space" => Some("Space"),
        "enter" | "return" => Some("Enter"),
        "esc" | "escape" => Some("Escape"),
        "tab" => Some("Tab"),
        "backspace" | "bksp" => Some("Backspace"),
        "delete" | "del" => Some("Delete"),
        "insert" | "ins" => Some("Insert"),
        "home" => Some("Home"),
        "end" => Some("End"),
        "pageup" | "pgup" => Some("PageUp"),
        "pagedown" | "pgdn" => Some("PageDown"),
        "up" | "arrowup" => Some("ArrowUp"),
        "down" | "arrowdown" => Some("ArrowDown"),
        "left" | "arrowleft" => Some("ArrowLeft"),
        "right" | "arrowright" => Some("ArrowRight"),
        "pause" | "break" => Some("Pause"),
        "capslock" | "caps" => Some("CapsLock"),
        "scrolllock" | "scroll" => Some("ScrollLock"),
        "numlock" | "num" => Some("NumLock"),
        "printscreen" | "prtsc" | "print" => Some("PrintScreen"),
        "`" | "backquote" | "grave" => Some("Backquote"),
        "-" | "minus" | "hyphen" => Some("Minus"),
        "=" | "equal" | "equals" => Some("Equal"),
        "[" | "bracketleft" => Some("BracketLeft"),
        "]" | "bracketright" => Some("BracketRight"),
        "\\" | "backslash" => Some("Backslash"),
        ";" | "semicolon" => Some("Semicolon"),
        "'" | "quote" | "apostrophe" => Some("Quote"),
        "," | "comma" => Some("Comma"),
        "." | "period" | "dot" => Some("Period"),
        "/" | "slash" => Some("Slash"),
        _ => None,
    }
}

/// `f1`..`f12` → `F1`..`F12`。
fn f_key(lower: &str) -> Option<&'static str> {
    let rest = lower.strip_prefix('f')?;
    if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n: u32 = rest.parse().ok()?;
    if !(1..=12).contains(&n) {
        return None;
    }
    Some(F_KEYS[(n - 1) as usize])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(raw: &str) -> Hotkey {
        parse(raw).unwrap().unwrap()
    }

    #[test]
    fn parses_the_defaults() {
        let k = h("Ctrl+Alt+S");
        assert!(k.ctrl && k.alt && !k.shift && !k.meta);
        assert_eq!(k.key, "KeyS");
        let k = h(DEFAULT_TOGGLE_PET);
        assert_eq!(k.key, "KeyH");
    }

    #[test]
    fn parses_all_the_key_flavours() {
        assert_eq!(h("Ctrl+A").key, "KeyA");
        assert_eq!(h("Ctrl+1").key, "Digit1");
        assert_eq!(h("F5").key, "F5");
        assert_eq!(h("Ctrl+F12").key, "F12");
        assert_eq!(h("Ctrl+Space").key, "Space");
        assert_eq!(h("Ctrl+Enter").key, "Enter");
        assert_eq!(h("Ctrl+Left").key, "ArrowLeft");
        assert_eq!(h("Ctrl+`").key, "Backquote");
        assert_eq!(h("Ctrl+/").key, "Slash");
    }

    #[test]
    fn accepts_modifier_aliases() {
        let a = h("Cmd+Shift+K");
        assert!(a.meta && a.shift && !a.ctrl && !a.alt);
        let b = h("Control+Option+X");
        assert!(b.ctrl && b.alt);
    }

    #[test]
    fn empty_means_disabled() {
        assert_eq!(parse("").unwrap(), None);
        assert_eq!(parse("   ").unwrap(), None);
        assert_eq!(parse("none").unwrap(), None);
        assert_eq!(parse("OFF").unwrap(), None);
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse("Ctrl+").is_err());
        assert!(parse("Ctrl+Alt").is_err());
        assert!(parse("Ctrl+S+X").is_err());
        assert!(parse("Ctrl+NotAKey").is_err());
        assert!(parse("F13").is_err());
        // 「认不出来」和「得带修饰键」要分开报 ——
        // 设置页要给用户一句能照着改的话。
        assert_eq!(parse("Ctrl+NotAKey"), Err(ParseError::Bad));
        assert_eq!(parse("Ctrl+S+X"), Err(ParseError::Bad));
    }

    #[test]
    fn rejects_a_bare_key() {
        // 单独按一下就把设置窗口弹出来 —— 太危险。
        assert!(parse("S").is_err());
        assert!(parse("Space").is_err());
        // 但 F 键和 Pause 这类「没人拿来干正事」的键放行。
        assert!(parse("F5").is_ok());
        assert!(parse("Pause").is_ok());
        // 键名是认得出来的，只是少了修饰键 —— 报这个错，
        // 别报「认不出来」，用户会以为自己写错了键名。
        assert_eq!(parse("S"), Err(ParseError::NeedsModifier));
        assert_eq!(parse("Space"), Err(ParseError::NeedsModifier));
    }

    #[test]
    fn canonical_round_trips() {
        assert_eq!(canonical(&h("Ctrl+Alt+S")), "Ctrl+Alt+S");
        // 规范串的顺序固定：Ctrl → Alt → Shift → Meta。
        // 设置页显示的就是这个规范串（后端给的），
        // 两边不一致的话，用户在设置页看到的是一种写法，
        // 存进去的却是另一种。
        assert_eq!(canonical(&h("cmd+shift+k")), "Shift+Meta+K");
        assert_eq!(canonical(&h("Ctrl+1")), "Ctrl+1");
    }

    #[test]
    fn matches_only_on_the_exact_chord() {
        let k = h("Ctrl+Alt+S");
        let mods = Modifiers {
            ctrl: true,
            alt: true,
            shift: false,
            meta: false,
        };
        assert!(k.matches("KeyS", mods));
        // 多按了一个 Shift —— 不触发。
        assert!(!k.matches(
            "KeyS",
            Modifiers {
                ctrl: true,
                alt: true,
                shift: true,
                meta: false
            }
        ));
        // 少按了 Alt —— 不触发。
        assert!(!k.matches(
            "KeyS",
            Modifiers {
                ctrl: true,
                alt: false,
                shift: false,
                meta: false
            }
        ));
        assert!(!k.matches("KeyD", mods));
    }

    #[test]
    fn matcher_fires_once_per_press() {
        let set = HotkeySet {
            open_settings: Some(h("Ctrl+Alt+S")),
            toggle_pet: Some(h("Ctrl+Alt+H")),
            toggle_pause: Some(h("Ctrl+Alt+P")),
        };
        let shared = Shared::new(set);
        let mods = Modifiers {
            ctrl: true,
            alt: true,
            shift: false,
            meta: false,
        };
        assert_eq!(
            shared.match_key("KeyS", mods, true),
            Some(Action::OpenSettings)
        );
        // 按住不放 —— 不重复触发。
        assert_eq!(shared.match_key("KeyS", mods, true), None);
        // 松开再按 —— 又触发。
        assert_eq!(shared.match_key("KeyS", mods, false), None);
        assert_eq!(
            shared.match_key("KeyS", mods, true),
            Some(Action::OpenSettings)
        );
        assert_eq!(shared.match_key("KeyH", mods, true), Some(Action::TogglePet));
        assert_eq!(
            shared.match_key("KeyP", mods, true),
            Some(Action::TogglePause)
        );
        // 修饰键自己按下去不触发。
        assert_eq!(shared.match_key("ControlLeft", mods, true), None);
    }

    #[test]
    fn replacing_the_set_takes_effect_right_away() {
        let shared = Shared::new(HotkeySet::default());
        let mods = Modifiers {
            ctrl: true,
            alt: true,
            shift: false,
            meta: false,
        };
        assert_eq!(shared.match_key("KeyS", mods, true), None);
        shared.replace(HotkeySet {
            open_settings: Some(h("Ctrl+Alt+S")),
            toggle_pet: None,
            toggle_pause: None,
        });
        assert_eq!(
            shared.match_key("KeyS", mods, true),
            Some(Action::OpenSettings)
        );
    }

    #[test]
    fn a_broken_value_only_hurts_itself() {
        let set = HotkeySet::from_config("Ctrl+Alt+S", "乱写的", "");
        assert!(set.open_settings.is_some());
        // 坏的那一个退回默认值，另一个不受影响。
        assert_eq!(set.toggle_pet.unwrap().key, "KeyH");
        // 第三个是「明确禁用」—— 空串不该被当成写坏了。
        assert!(set.toggle_pause.is_none());
    }
}
