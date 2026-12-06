//! macOS：每块键盘的修饰键重映射（**纯逻辑**，不碰任何 FFI）。
//!
//! 场景：Mac 上接了一块 Windows 键盘 —— Command 和 Control 的位置是反的，
//! 用户想「把左下角那颗键当 Command 用」。
//!
//! ⚠️ 我们只**读**事件（CGEventTap 是 listen-only），改不了系统行为。
//!    所以这里的「重映射」只影响**小叽自己怎么理解**这些键：
//!      - 全局快捷键的组合判定（`Ctrl+Alt+S` 里的 Ctrl 到底是谁）；
//!      - 键盘浮窗上哪颗键亮起来。
//!    别的程序里那颗键还是原来的样子 —— 想要系统级的效果得装 Karabiner。
//!
//! 为什么不直接信事件自带的 flags：
//!    flags 只说「Command 家族有键按着」，分不出是左还是右、是物理 Command
//!    还是被系统换过的。要做映射就得自己跟踪**每一颗物理修饰键**的按下 / 松开。
//!    为了不引入「Ctrl 卡在按下」的老毛病（keyup 收不到），
//!    `Mapper::flags` 对没跟踪到的家族仍然听事件 flags 的（见那里的注释）。

use crate::config::RemapRule;

/// 物理上的修饰键（macOS 虚拟键码）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phys {
    LeftControl,
    RightControl,
    LeftShift,
    RightShift,
    LeftOption,
    RightOption,
    LeftCommand,
    RightCommand,
    CapsLock,
}

/// 修饰键家族 —— 一个家族一颗 flags 位。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    Control,
    Shift,
    Alt,
    Meta,
    Caps,
}

/// 重映射的目标。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Meta,
    Control,
    Alt,
    Shift,
    CapsLock,
    /// 按了不算任何修饰键（也不会在浮窗上亮）。
    None,
}

pub const FLAG_CONTROL: u64 = 0x0004_0000;
pub const FLAG_SHIFT: u64 = 0x0002_0000;
pub const FLAG_ALT: u64 = 0x0008_0000;
pub const FLAG_META: u64 = 0x0010_0000;

/// 事件 flags 低位里「具体是哪一颗」的设备位（IOLLEvent 的那套）。
pub const DEV_LCONTROL: u64 = 0x0000_0001;
pub const DEV_LSHIFT: u64 = 0x0000_0002;
pub const DEV_RSHIFT: u64 = 0x0000_0004;
pub const DEV_LCOMMAND: u64 = 0x0000_0008;
pub const DEV_RCOMMAND: u64 = 0x0000_0010;
pub const DEV_LOPTION: u64 = 0x0000_0020;
pub const DEV_ROPTION: u64 = 0x0000_0040;
pub const DEV_RCONTROL: u64 = 0x0000_2000;

/// 所有物理修饰键，顺序固定（`Mapper::down` 的下标）。
pub const ALL: [Phys; 9] = [
    Phys::LeftControl,
    Phys::RightControl,
    Phys::LeftShift,
    Phys::RightShift,
    Phys::LeftOption,
    Phys::RightOption,
    Phys::LeftCommand,
    Phys::RightCommand,
    Phys::CapsLock,
];

impl Phys {
    pub fn index(self) -> usize {
        ALL.iter().position(|p| *p == self).unwrap_or(0)
    }

    /// macOS 虚拟键码 → 物理修饰键。
    pub fn from_keycode(kc: u16) -> Option<Phys> {
        Some(match kc {
            59 => Phys::LeftControl,
            62 => Phys::RightControl,
            56 => Phys::LeftShift,
            60 => Phys::RightShift,
            58 => Phys::LeftOption,
            61 => Phys::RightOption,
            54 => Phys::LeftCommand,
            55 => Phys::RightCommand,
            57 => Phys::CapsLock,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Phys::LeftControl => "LeftControl",
            Phys::RightControl => "RightControl",
            Phys::LeftShift => "LeftShift",
            Phys::RightShift => "RightShift",
            Phys::LeftOption => "LeftOption",
            Phys::RightOption => "RightOption",
            Phys::LeftCommand => "LeftCommand",
            Phys::RightCommand => "RightCommand",
            Phys::CapsLock => "CapsLock",
        }
    }

    pub fn from_name(s: &str) -> Option<Phys> {
        ALL.iter().copied().find(|p| p.name() == s)
    }

    pub fn family(self) -> Family {
        match self {
            Phys::LeftControl | Phys::RightControl => Family::Control,
            Phys::LeftShift | Phys::RightShift => Family::Shift,
            Phys::LeftOption | Phys::RightOption => Family::Alt,
            Phys::LeftCommand | Phys::RightCommand => Family::Meta,
            Phys::CapsLock => Family::Caps,
        }
    }

    pub fn is_left(self) -> bool {
        matches!(
            self,
            Phys::LeftControl | Phys::LeftShift | Phys::LeftOption | Phys::LeftCommand
        )
    }

    /// 事件 flags 里对应「这一颗」的设备位。
    pub fn device_bit(self) -> u64 {
        match self {
            Phys::LeftControl => DEV_LCONTROL,
            Phys::RightControl => DEV_RCONTROL,
            Phys::LeftShift => DEV_LSHIFT,
            Phys::RightShift => DEV_RSHIFT,
            Phys::LeftOption => DEV_LOPTION,
            Phys::RightOption => DEV_ROPTION,
            Phys::LeftCommand => DEV_LCOMMAND,
            Phys::RightCommand => DEV_RCOMMAND,
            Phys::CapsLock => 0,
        }
    }
}

impl Family {
    pub fn flag(self) -> u64 {
        match self {
            Family::Control => FLAG_CONTROL,
            Family::Shift => FLAG_SHIFT,
            Family::Alt => FLAG_ALT,
            Family::Meta => FLAG_META,
            Family::Caps => 0,
        }
    }
}

impl Target {
    pub fn from_name(s: &str) -> Option<Target> {
        Some(match s {
            "Meta" => Target::Meta,
            "Control" => Target::Control,
            "Alt" => Target::Alt,
            "Shift" => Target::Shift,
            "CapsLock" => Target::CapsLock,
            "None" => Target::None,
            _ => return None,
        })
    }

    pub fn family(self) -> Option<Family> {
        Some(match self {
            Target::Meta => Family::Meta,
            Target::Control => Family::Control,
            Target::Alt => Family::Alt,
            Target::Shift => Family::Shift,
            Target::CapsLock => Family::Caps,
            Target::None => return None,
        })
    }

    /// 浮窗上的键码（跟 cat.ts 的键名一致）。左右各一颗。
    pub fn code(self, left: bool) -> Option<&'static str> {
        Some(match (self, left) {
            (Target::Meta, true) => "MetaLeft",
            (Target::Meta, false) => "MetaRight",
            (Target::Control, true) => "ControlLeft",
            (Target::Control, false) => "ControlRight",
            (Target::Alt, true) => "AltLeft",
            (Target::Alt, false) => "AltRight",
            (Target::Shift, true) => "ShiftLeft",
            (Target::Shift, false) => "ShiftRight",
            (Target::CapsLock, _) => "CapsLock",
            (Target::None, _) => return None,
        })
    }
}

/// 按着哪些物理修饰键 + 怎么映射。
pub struct Mapper {
    rules: Vec<RemapRule>,
    down: [bool; 9],
    /// 每颗键按下时是哪块键盘 —— 规则可能只对某块键盘生效。
    dev: [i64; 9],
}

impl Default for Mapper {
    fn default() -> Self {
        Self::new()
    }
}

impl Mapper {
    pub fn new() -> Self {
        Self {
            rules: Vec::new(),
            down: [false; 9],
            dev: [-1; 9],
        }
    }

    pub fn set_rules(&mut self, rules: Vec<RemapRule>) {
        self.rules = rules;
    }

    /// 有没有规则。没规则时**什么都不用自己跟踪**（走事件自带的 flags，
    /// 也就不会引入「卡键」的风险）。
    pub fn is_active(&self) -> bool {
        !self.rules.is_empty()
    }

    /// 某块键盘上的某颗物理键 → 当成什么。
    ///
    /// 精确指定了键盘（`device` 是数字）的规则优先于 `all`。
    pub fn target(&self, phys: Phys, device: i64) -> Target {
        let name = phys.name();
        let exact = self
            .rules
            .iter()
            .rev()
            .find(|r| r.from == name && r.device.parse::<i64>().ok() == Some(device));
        let rule = exact.or_else(|| {
            self.rules
                .iter()
                .rev()
                .find(|r| r.from == name && r.device == "all")
        });
        match rule.and_then(|r| Target::from_name(&r.to)) {
            Some(t) => t,
            None => match phys.family() {
                Family::Control => Target::Control,
                Family::Shift => Target::Shift,
                Family::Alt => Target::Alt,
                Family::Meta => Target::Meta,
                Family::Caps => Target::CapsLock,
            },
        }
    }

    /// 某颗物理修饰键现在是不是按着（`tracked` = 我们自己记的状态）。
    pub fn is_down(&self, phys: Phys) -> bool {
        self.down[phys.index()]
    }

    /// FLAGS_CHANGED 事件里，这颗键是「按下」还是「松开」。
    ///
    /// 先看设备位（能分清左右）；设备位没给、但家族位在、而我们又没记着它按着
    /// → 当按下（有些键盘不给设备位）。
    pub fn transition(&self, phys: Phys, event_flags: u64) -> bool {
        if phys == Phys::CapsLock {
            // CapsLock 每次按键是**翻转**，分不出按下 / 松开。
            return !self.is_down(phys);
        }
        let bit = phys.device_bit();
        if event_flags & bit != 0 {
            return true;
        }
        let family_on = event_flags & phys.family().flag() != 0;
        family_on && !self.is_down(phys)
    }

    /// 记下「这颗物理键现在按着 / 松开了」。
    /// 返回映射之后要在浮窗上亮 / 灭的键码（`None` = 这颗键不显示）。
    pub fn update(&mut self, phys: Phys, down: bool, device: i64) -> Option<&'static str> {
        let idx = phys.index();
        if self.down[idx] == down {
            return None;
        }
        self.down[idx] = down;
        self.dev[idx] = device;
        self.target(phys, device).code(phys.is_left())
    }

    /// 映射之后的 flags —— 快捷键判定用它。
    ///
    /// ⚠️ 兜底那一条很重要：某颗键的 keydown 我们没看到（比如 tap 是中途才建起来的，
    ///    或者 keyup 丢了），事件 flags 说那个家族按着、而我们一颗都没记着，
    ///    就**信事件的**。否则会出现「按什么键都像多按了个 Ctrl」。
    pub fn flags(&self, event_flags: u64) -> u64 {
        if !self.is_active() {
            return event_flags;
        }
        let mut out = 0u64;
        for family in [Family::Control, Family::Shift, Family::Alt, Family::Meta] {
            let bit = family.flag();
            let tracked_target = ALL.iter().any(|p| {
                self.down[p.index()]
                    && self
                        .target(*p, self.dev[p.index()])
                        .family()
                        .map(|f| f == family)
                        .unwrap_or(false)
            });
            let tracked_source = ALL
                .iter()
                .any(|p| self.down[p.index()] && p.family() == family);
            if tracked_target || (event_flags & bit != 0 && !tracked_source) {
                out |= bit;
            }
        }
        out
    }

    /// 全部松开（tap 被系统关掉 / 重连之后，状态可能已经不可信）。
    pub fn reset(&mut self) {
        self.down = [false; 9];
        self.dev = [-1; 9];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(device: &str, from: &str, to: &str) -> RemapRule {
        RemapRule {
            device: device.to_string(),
            from: from.to_string(),
            to: to.to_string(),
        }
    }

    #[test]
    fn keycodes_map_to_the_right_physical_keys() {
        assert_eq!(Phys::from_keycode(54), Some(Phys::LeftCommand));
        assert_eq!(Phys::from_keycode(55), Some(Phys::RightCommand));
        assert_eq!(Phys::from_keycode(59), Some(Phys::LeftControl));
        assert_eq!(Phys::from_keycode(62), Some(Phys::RightControl));
        assert_eq!(Phys::from_keycode(58), Some(Phys::LeftOption));
        assert_eq!(Phys::from_keycode(61), Some(Phys::RightOption));
        assert_eq!(Phys::from_keycode(56), Some(Phys::LeftShift));
        assert_eq!(Phys::from_keycode(60), Some(Phys::RightShift));
        assert_eq!(Phys::from_keycode(57), Some(Phys::CapsLock));
        assert_eq!(Phys::from_keycode(0), None);
    }

    #[test]
    fn without_rules_the_event_flags_pass_through() {
        let m = Mapper::new();
        assert!(!m.is_active());
        assert_eq!(m.flags(FLAG_META | FLAG_SHIFT), FLAG_META | FLAG_SHIFT);
    }

    #[test]
    fn left_command_can_become_control() {
        let mut m = Mapper::new();
        m.set_rules(vec![rule("all", "LeftCommand", "Control")]);
        // 物理左 Command 按下：系统 flags 说 Meta，我们说 Control。
        let ev = FLAG_META | DEV_LCOMMAND;
        assert!(m.transition(Phys::LeftCommand, ev));
        assert_eq!(m.update(Phys::LeftCommand, true, 37), Some("ControlLeft"));
        assert_eq!(m.flags(ev), FLAG_CONTROL);
        // 再按一下（状态没变）不该重复发。
        assert_eq!(m.update(Phys::LeftCommand, true, 37), None);
        // 松开。
        assert_eq!(m.update(Phys::LeftCommand, false, 37), Some("ControlLeft"));
        assert_eq!(m.flags(0), 0);
    }

    #[test]
    fn a_key_mapped_to_none_shows_nothing() {
        let mut m = Mapper::new();
        m.set_rules(vec![rule("all", "CapsLock", "None")]);
        assert_eq!(m.update(Phys::CapsLock, true, 37), None);
        assert_eq!(m.flags(0), 0);
    }

    #[test]
    fn device_specific_rule_beats_the_all_rule() {
        let mut m = Mapper::new();
        m.set_rules(vec![
            rule("all", "LeftOption", "Meta"),
            rule("39", "LeftOption", "Control"),
        ]);
        assert_eq!(m.target(Phys::LeftOption, 39), Target::Control);
        assert_eq!(m.target(Phys::LeftOption, 37), Target::Meta);
    }

    #[test]
    fn an_unseen_keydown_still_counts() {
        let mut m = Mapper::new();
        m.set_rules(vec![rule("all", "LeftCommand", "Control")]);
        // 我们一颗键都没记着，但事件说 Shift 按着 → 信它。
        assert_eq!(m.flags(FLAG_SHIFT), FLAG_SHIFT);
    }

    #[test]
    fn the_other_side_of_the_same_family_does_not_leak() {
        let mut m = Mapper::new();
        m.set_rules(vec![rule("all", "LeftCommand", "Control")]);
        m.update(Phys::RightCommand, true, 37);
        // 右 Command 没被映射 → 还是 Meta。
        assert_eq!(m.flags(FLAG_META | DEV_RCOMMAND), FLAG_META);
    }

    #[test]
    fn transition_falls_back_to_the_family_bit() {
        let m = Mapper::new();
        // 没给设备位，但家族位在，而我们又没记着它按着 → 算按下。
        assert!(m.transition(Phys::LeftShift, FLAG_SHIFT));
        // 家族位和设备位都没有 → 松开。
        assert!(!m.transition(Phys::LeftShift, 0));
        // 家族位在但设备位没有、而我们记着它按着 → 松开（另一侧还按着）。
        let mut m2 = Mapper::new();
        m2.set_rules(vec![rule("all", "LeftShift", "Shift")]);
        m2.update(Phys::LeftShift, true, 37);
        assert!(!m2.transition(Phys::LeftShift, FLAG_SHIFT | DEV_RSHIFT));
    }

    #[test]
    fn caps_lock_toggles() {
        let mut m = Mapper::new();
        m.set_rules(vec![rule("all", "LeftCommand", "Control")]);
        assert!(m.transition(Phys::CapsLock, 0));
        m.update(Phys::CapsLock, true, 37);
        assert!(!m.transition(Phys::CapsLock, 0));
        m.update(Phys::CapsLock, false, 37);
        assert!(m.transition(Phys::CapsLock, 0));
    }

    #[test]
    fn names_round_trip() {
        for p in ALL {
            assert_eq!(Phys::from_name(p.name()), Some(p));
        }
        assert_eq!(Phys::from_name("nope"), None);
    }
}
