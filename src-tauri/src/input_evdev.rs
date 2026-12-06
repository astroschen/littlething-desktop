//! Linux 上的全局键鼠 —— Wayland 那条路：直接读 `/dev/input/event*`（evdev）。
//!
//! ## 为什么要有这个文件
//!
//! `input_linux.rs` 走的是 X11 的 **XRecord**。XRecord 在 Wayland 底下**只能看见
//! XWayland 那一半**（浏览器、Electron 之类的 X11 客户端），原生 Wayland 应用里按的键
//! 它一个字都听不见 —— 半聋比全聋更坑人，所以那边对 Wayland 是「如实说不支持」。
//!
//! 要在 Wayland 上真做，没有别的路子：**读 `/dev/input/event*`**。它是内核给所有
//! 输入设备的事件流，跟显示服务器是谁一点关系都没有。
//!
//! ## 代价（必须如实告诉用户）
//!
//! `/dev/input/event*` 默认是 `root:input`、`0660`。所以用户得把自己加进 `input` 组：
//!
//! ```text
//! sudo usermod -aG input $USER
//! ```
//!
//! **然后必须退出登录再回来** —— 用户组是登录那一刻定的，不重新登录不生效。
//! 这就是 `permission_hint()` 存在的意义：设备在、但读不了的时候，把这句话原样给用户看。
//!
//! ## ⚠️ 绝对不能 `EVIOCGRAB`
//!
//! evdev 有一条「独占抓取」的 ioctl。**我们不用**。一抓，别的程序（包括用户自己的
//! 键盘布局切换、输入法、截图工具）就收不到事件了，用户的键盘会直接废掉一半。
//! 我们只是**只读旁观**（`O_RDONLY`），并且**只用 sysfs 里的位图判断设备类型**，
//! 连一个 ioctl 都不发 —— 所以这个文件**不依赖 libc**，纯 `std`。
//!
//! ## 为什么不直接 `ioctl(EVIOCGBIT)` 拿能力位图
//!
//! 那要 `extern "C" { fn ioctl(...) }` —— 一个变参函数，签名得靠人肉对齐，
//! 而且在 Windows 上编不了（本地就没法跑单测了）。
//! `/sys/class/input/eventN/device/capabilities/{key,rel,abs}` 里就是同一份位图的文本版，
//! 读文件就行，**任何平台都能编、都能测**。
//!
//! ## 锁屏时闭嘴
//!
//! 锁屏的时候键盘上敲的是**解锁密码**。所以我们读得到的事件在锁屏期间**一律丢掉**，
//! 一个都不往前端发 —— 猫不会因为你输密码而转头，键盘浮窗也不会把你的密码显示出来。
//! 判据是 systemd-logind 的 `/run/systemd/sessions/*`（细节见 `session_locked()`）。

#![allow(dead_code)]

use std::fs::{self, File};
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Mutex;
use std::time::{Duration, Instant};

// ============================ 事件类型 ============================

/// 录到的事件。
///
/// ⚠️ **必须跟 `input_linux::Event` 一模一样**（变体名、字段名、字段类型都算）——
///    `input.rs` 里是同一套发前端的逻辑（快捷键判定、`pet:global-key`、
///    `pet:global-mouse`），两个后端要能互换。
///    真要改的话，两边一起改。
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Event {
    Key { down: bool, code: &'static str },
    Button { down: bool, button: &'static str },
    /// **绝对**屏幕坐标（跟 X11 那边一样是根坐标 = 物理像素）。
    ///
    /// evdev 给的是**相对**位移，这里累加成绝对位置再发 —— 前端要的是绝对位置。
    Move { x: i32, y: i32 },
}

// ---- evdev 的常量（`linux/input-event-codes.h`）----

/// 帧结束（`SYN_REPORT` / `SYN_DROPPED`）。
const EV_SYN: u16 = 0x00;
/// 按键 / 鼠标按键。
const EV_KEY: u16 = 0x01;
/// 相对位移（鼠标）。
const EV_REL: u16 = 0x02;
/// 绝对坐标（触摸屏 / 触控板 / 数位板）—— 我们不碰。
const EV_ABS: u16 = 0x03;

const REL_X: u16 = 0x00;
const REL_Y: u16 = 0x01;
const REL_HWHEEL: u16 = 0x06;
const REL_WHEEL: u16 = 0x08;

const ABS_X: u16 = 0x00;
const ABS_Y: u16 = 0x01;

const BTN_LEFT: u16 = 0x110;
const BTN_RIGHT: u16 = 0x111;
const BTN_MIDDLE: u16 = 0x112;

/// Enter（回车）—— 判断「这设备是不是键盘」时用。
const KEY_ENTER: usize = 28;
/// 「字母区」：evdev 30..=44。
///
/// ⚠️ 这段其实**不全是字母**（39 分号、40 引号、41 反引号、42 左 Shift、43 反斜杠），
///    但拿它当「有键盘字母区」的探针够用了 —— 电源键、翻盖开关、音频插孔检测
///    这类设备一个都不会落进来。真键盘这一段至少中 6 个。
const KEY_LETTER_FIRST: usize = 30;
const KEY_LETTER_LAST: usize = 44;

/// 一个 `input_event` 有多长。
///
/// ⚠️ 64 位上是 **24** 字节（`timeval` 两个 8 字节 + 2 + 2 + 4），
///    32 位上是 16 字节（`timeval` 两个 4 字节）。
///    写死 24 的话在 32 位机器上会**每个事件都错位**，而且是那种
///    「按键变成乱码」而不是「读不到」的坑 —— 所以按目标位宽算。
#[cfg(target_pointer_width = "64")]
pub const EVENT_LEN: usize = 24;
#[cfg(not(target_pointer_width = "64"))]
pub const EVENT_LEN: usize = 16;

/// `timeval` 占了多少字节 —— 后面的字段全靠它算偏移。
const TIME_LEN: usize = EVENT_LEN - 8;

/// 设备名里出现这些词就整个跳过。
///
/// 触控板 / 触摸屏 / 数位板 / 加速度计 / 摇杆给的坐标语义跟鼠标不一样
/// （绝对坐标、或者根本不是屏幕坐标），拿它们当鼠标算出来的位置会乱飞。
/// 就算不跳过，它们也过不了下面 `classify()` 的位图检查 —— 这层是双保险。
const SKIP_NAME_WORDS: [&str; 14] = [
    "touchpad",
    "trackpad",
    "touchscreen",
    "touch screen",
    "accelerometer",
    "tablet",
    "digital pen",
    "stylus",
    "joystick",
    "gamepad",
    "lid switch",
    "sleep button",
    "power button",
    "video bus",
];

// ============================ 键名表 ============================

/// 数字行：evdev 2..=11 → Digit1..Digit9、Digit0。
const DIGIT_ROW: [&str; 10] = [
    "Digit1", "Digit2", "Digit3", "Digit4", "Digit5", "Digit6", "Digit7", "Digit8", "Digit9",
    "Digit0",
];
/// 上排：evdev 16..=25 → Q W E R T Y U I O P。
const ROW_TOP: [&str; 10] = [
    "KeyQ", "KeyW", "KeyE", "KeyR", "KeyT", "KeyY", "KeyU", "KeyI", "KeyO", "KeyP",
];
/// 中排：evdev 30..=38 → A S D F G H J K L。
const ROW_HOME: [&str; 9] = [
    "KeyA", "KeyS", "KeyD", "KeyF", "KeyG", "KeyH", "KeyJ", "KeyK", "KeyL",
];
/// 下排：evdev 44..=50 → Z X C V B N M。
const ROW_BOTTOM: [&str; 7] = ["KeyZ", "KeyX", "KeyC", "KeyV", "KeyB", "KeyN", "KeyM"];
/// F1–F10（evdev 59..=68）。
const F_KEYS: [&str; 10] = ["F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10"];

/// evdev 编号 → 我们自己的键名。
///
/// ⚠️ **必须跟 `input_linux::key_name_from_evdev` 一字不差** ——
///    前端那套键盘浮窗是按 Windows / macOS 的键名画的，两边对不上就白做。
///    `input_linux.rs` 的单测里有一条交叉检查专门盯这个。
pub fn key_name_from_evdev(code: u16) -> Option<&'static str> {
    Some(match code {
        1 => "Escape",
        2..=11 => DIGIT_ROW[(code - 2) as usize],
        12 => "Minus",
        13 => "Equal",
        14 => "Backspace",
        15 => "Tab",
        16..=25 => ROW_TOP[(code - 16) as usize],
        26 => "BracketLeft",
        27 => "BracketRight",
        28 => "Enter",
        29 => "ControlLeft",
        30..=38 => ROW_HOME[(code - 30) as usize],
        39 => "Semicolon",
        40 => "Quote",
        41 => "Backquote",
        42 => "ShiftLeft",
        43 => "Backslash",
        44..=50 => ROW_BOTTOM[(code - 44) as usize],
        51 => "Comma",
        52 => "Period",
        53 => "Slash",
        54 => "ShiftRight",
        56 => "AltLeft",
        57 => "Space",
        58 => "CapsLock",
        59..=68 => F_KEYS[(code - 59) as usize],
        69 => "NumLock",
        70 => "ScrollLock",
        87 => "F11",
        88 => "F12",
        97 => "ControlRight",
        99 => "PrintScreen",
        100 => "AltRight",
        102 => "Home",
        103 => "ArrowUp",
        104 => "PageUp",
        105 => "ArrowLeft",
        106 => "ArrowRight",
        107 => "End",
        108 => "ArrowDown",
        109 => "PageDown",
        110 => "Insert",
        111 => "Delete",
        119 => "Pause",
        125 => "MetaLeft",
        126 => "MetaRight",
        _ => return None,
    })
}

// ============================ 解析 input_event ============================

/// 一条还没翻译的 `input_event`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawEvent {
    pub kind: u16,
    pub code: u16,
    pub value: i32,
}

/// 把一坨字节拆成 `input_event`。
///
/// 抽成纯函数是为了能单测：偏移写错了肉眼看不出来，
/// 喂一段造好的 24 字节进去，答案立刻就出来了 —— 而且**哪台机器都能跑**
/// （Windows 上也能 `rustc --test`）。
///
/// ⚠️ 尾巴上不够一个 `input_event` 的字节直接丢掉（内核一次 `read` 总是整条给的，
///    但保险起见别越界读）。
pub fn parse_events(buf: &[u8]) -> Vec<RawEvent> {
    let mut out = Vec::new();
    let mut off = 0usize;
    while off + EVENT_LEN <= buf.len() {
        let rec = &buf[off..off + EVENT_LEN];
        off += EVENT_LEN;
        let kind = u16::from_ne_bytes([rec[TIME_LEN], rec[TIME_LEN + 1]]);
        let code = u16::from_ne_bytes([rec[TIME_LEN + 2], rec[TIME_LEN + 3]]);
        let value = i32::from_ne_bytes([
            rec[TIME_LEN + 4],
            rec[TIME_LEN + 5],
            rec[TIME_LEN + 6],
            rec[TIME_LEN + 7],
        ]);
        out.push(RawEvent { kind, code, value });
    }
    out
}

/// 把 evdev 的原始事件翻译成我们的 `Event`，同时**跟踪光标的绝对位置**。
///
/// evdev 的鼠标是**相对**位移（`REL_X` / `REL_Y`，单位是「计数」而不是像素，
/// 而且每一帧结束才发一条 `SYN_REPORT`）。前端要的是绝对屏幕坐标，
/// 所以这里自己累加 + 夹在屏幕范围内。
///
/// 起点是屏幕中心（`screen_size()` 给的大小）—— evdev 压根不知道光标在哪，
/// 我们只能从「中间」开始猜。真实使用时这个偏差在一两次移动之内就被修正了
/// （猫只要「大概朝那边看」就行，不需要像素级精确）。
pub struct Translator {
    /// 屏幕宽高（光标夹在这里面）。
    pub width: i32,
    pub height: i32,
    /// 当前绝对位置。
    pub x: i32,
    pub y: i32,
    dx: i32,
    dy: i32,
    dirty: bool,
}

impl Translator {
    pub fn new(width: i32, height: i32) -> Translator {
        let w = width.max(1);
        let h = height.max(1);
        Translator {
            width: w,
            height: h,
            x: w / 2,
            y: h / 2,
            dx: 0,
            dy: 0,
            dirty: false,
        }
    }

    /// 喂一条原始事件进来。
    ///
    /// 鼠标位移要等到 `SYN_REPORT`（`flush()`）才吐出来 —— 中间那些 `REL_X`/`REL_Y`
    /// 只是攒着，不然同一个物理动作会发一堆 `Move` 出去。
    pub fn feed(&mut self, raw: RawEvent) -> Option<Event> {
        match raw.kind {
            EV_KEY => {
                // value：0 = 松开，1 = 按下，2 = 自动重复（长按）。
                //
                // ⚠️ 自动重复**直接丢**。X11 那边靠 `worker` 里的 2 秒去重兜底，
                //    这边干脆不发 —— 按住一个键只该出一个「按下」。
                let down = match raw.value {
                    1 => true,
                    0 => false,
                    _ => return None,
                };
                if let Some(code) = key_name_from_evdev(raw.code) {
                    return Some(Event::Key { down, code });
                }
                // 鼠标按键跟键盘键在同一个事件类型里，靠编号区分。
                let button = match raw.code {
                    BTN_LEFT => "left",
                    BTN_RIGHT => "right",
                    BTN_MIDDLE => "middle",
                    // 侧键 / 滚轮按键：前端不接，丢掉。
                    _ => return None,
                };
                Some(Event::Button { down, button })
            }
            EV_REL => {
                match raw.code {
                    REL_X => {
                        self.dx = self.dx.saturating_add(raw.value);
                        self.dirty = true;
                    }
                    REL_Y => {
                        self.dy = self.dy.saturating_add(raw.value);
                        self.dirty = true;
                    }
                    // 滚轮：前端没接滚轮（X11 那边也只发 1/2/3 三个键）。
                    REL_WHEEL | REL_HWHEEL => {}
                    _ => {}
                }
                None
            }
            // 帧结束 —— 把攒着的位移变成一条 `Move`。
            //
            // `SYN_DROPPED`（缓冲区满了）也走这里：丢的那部分我们补不回来，
            // 但至少别把状态卡住。
            EV_SYN => self.flush(),
            // 绝对坐标（触摸屏 / 触控板）、LED、开关之类：一律不认。
            _ => None,
        }
    }

    /// 把攒着的相对位移落实成一条 `Move`。
    pub fn flush(&mut self) -> Option<Event> {
        if !self.dirty {
            return None;
        }
        self.dirty = false;
        self.x = clamp(self.x.saturating_add(self.dx), 0, self.width - 1);
        self.y = clamp(self.y.saturating_add(self.dy), 0, self.height - 1);
        self.dx = 0;
        self.dy = 0;
        Some(Event::Move {
            x: self.x,
            y: self.y,
        })
    }
}

fn clamp(v: i32, lo: i32, hi: i32) -> i32 {
    if v < lo {
        lo
    } else if v > hi {
        hi
    } else {
        v
    }
}

// ============================ sysfs 位图 ============================

/// 一份「能力位图」。
///
/// sysfs 里 `/sys/class/input/eventN/device/capabilities/key` 长这样：
///
/// ```text
/// 402000000 3803078f800d001 feffffffffff fffffffffffffffe
/// ```
///
/// ⚠️ **字是从高位往低位打印的，而且开头那些全 0 的字会被内核省掉** ——
///    所以「最后打印的那个字」才是 0 号字（最低的那 64 位）。
///    按从左到右当低位读的话，整张位图会整个错位 192 位，
///    结果是「所有设备都既不是键盘也不是鼠标」。
///
/// ⚠️ 一个字的宽度是 `unsigned long` = 目标机器的指针位宽，
///    所以这里用 `usize::BITS`，不能在编译期写死 64。
pub fn parse_bitmap(text: &str) -> Vec<u64> {
    let words: Vec<u64> = text
        .split_whitespace()
        .filter_map(|w| u64::from_str_radix(w.trim(), 16).ok())
        .collect();
    if words.is_empty() {
        return Vec::new();
    }
    // 反过来放 —— 打印顺序是高字在前。
    let mut out = vec![0u64; words.len()];
    for (i, w) in words.iter().rev().enumerate() {
        out[i] = *w;
    }
    out
}

/// 位图里第 `bit` 位是不是 1。
pub fn bitmap_has(words: &[u64], bit: usize) -> bool {
    let word_bits = usize::BITS as usize;
    let i = bit / word_bits;
    if i >= words.len() {
        return false;
    }
    (words[i] >> (bit % word_bits)) & 1 == 1
}

fn read_bitmap_file(path: &Path) -> Vec<u64> {
    match fs::read_to_string(path) {
        Ok(text) => parse_bitmap(&text),
        // 文件不存在 = 这个设备没这种能力（比如纯鼠标没有 `capabilities/key`）。
        Err(_) => Vec::new(),
    }
}

fn read_hex_u16(path: &Path) -> Option<u16> {
    let text = fs::read_to_string(path).ok()?;
    u16::from_str_radix(text.trim(), 16).ok()
}

/// 一个输入设备的「能力」。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Caps {
    pub key: Vec<u64>,
    pub rel: Vec<u64>,
    pub abs: Vec<u64>,
}

impl Caps {
    /// 读 `<eventN>/device/capabilities/{key,rel,abs}`。
    pub fn read(device_dir: &Path) -> Caps {
        let cap = device_dir.join("capabilities");
        Caps {
            key: read_bitmap_file(&cap.join("key")),
            rel: read_bitmap_file(&cap.join("rel")),
            abs: read_bitmap_file(&cap.join("abs")),
        }
    }

    pub fn has_key(&self, code: usize) -> bool {
        bitmap_has(&self.key, code)
    }

    pub fn has_rel(&self, code: usize) -> bool {
        bitmap_has(&self.rel, code)
    }

    pub fn has_abs(&self, code: usize) -> bool {
        bitmap_has(&self.abs, code)
    }
}

/// 设备分类结果。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Class {
    pub keyboard: bool,
    pub mouse: bool,
    /// 被跳过的话，为什么（给日志看的，不是给用户看的）。
    pub skipped: &'static str,
}

/// 拿名字 + 能力位图判断「这设备是键盘吗、是鼠标吗」。
///
/// 纯函数 —— 单测喂合成位图就能验，不需要真设备。
///
/// ⚠️ 三个都 false 的话，这个设备**根本不去打开**。
pub fn classify(name: &str, caps: &Caps) -> Class {
    let lower = name.to_ascii_lowercase();
    for word in SKIP_NAME_WORDS {
        if lower.contains(word) {
            return Class {
                keyboard: false,
                mouse: false,
                skipped: "name",
            };
        }
    }
    // 有绝对 X/Y 的设备（触摸屏 / 触控板 / 数位板）不是鼠标 ——
    // 就算它同时也报 REL_X/REL_Y（有些触控板会），坐标语义也不一样。
    if caps.has_abs(ABS_X as usize) && caps.has_abs(ABS_Y as usize) {
        return Class {
            keyboard: false,
            mouse: false,
            skipped: "absolute",
        };
    }

    // 键盘：字母区中了 6 个以上；或者有回车 + 至少一个字母
    // （后者给那些奇形怪状的小键盘 / 宏键盘留条路）。
    let letters = (KEY_LETTER_FIRST..=KEY_LETTER_LAST)
        .filter(|c| caps.has_key(*c))
        .count();
    let has_enter = caps.has_key(KEY_ENTER);
    let keyboard = letters >= 6 || (has_enter && letters >= 1);

    // 鼠标：相对 X 和相对 Y 都有。
    let mouse = caps.has_rel(REL_X as usize) && caps.has_rel(REL_Y as usize);

    Class {
        keyboard,
        mouse,
        skipped: "",
    }
}

// ============================ 设备枚举 ============================

/// 一个在 sysfs 里找到的输入设备。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    /// `event3` 这种名字。
    pub event: String,
    /// `/dev/input/event3`。
    pub dev_path: PathBuf,
    /// `/sys/class/input/event3/device`。
    pub device_dir: PathBuf,
    pub name: String,
    pub bustype: Option<u16>,
    pub vendor: Option<u16>,
    pub product: Option<u16>,
    pub class: Class,
}

/// 一句话描述，给日志看的。
pub fn describe(info: &DeviceInfo) -> String {
    format!(
        "{} 「{}」 键盘={} 鼠标={}{}",
        info.event,
        info.name,
        info.class.keyboard,
        info.class.mouse,
        if info.class.skipped.is_empty() {
            String::new()
        } else {
            format!("（跳过：{}）", info.class.skipped)
        }
    )
}

const SYSFS_INPUT: &str = "/sys/class/input";

fn is_event_name(name: &str) -> bool {
    match name.strip_prefix("event") {
        Some(rest) => !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()),
        None => false,
    }
}

/// 列出 `/sys/class/input/event*`，连能力一起读出来。
///
/// sysfs 不在（极少见）就返回空 —— 那时候我们没法判断设备类型，
/// 宁可不做也不乱读（万一读到什么不该读的东西）。
pub fn list_devices() -> Vec<DeviceInfo> {
    let root = Path::new(SYSFS_INPUT);
    let Ok(rd) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut names: Vec<String> = rd
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| is_event_name(n))
        .collect();
    // `event10` 排在 `event2` 前面（字典序），排一下日志好看点，不影响功能。
    names.sort_by_key(|n| n.strip_prefix("event").and_then(|r| r.parse::<u32>().ok()).unwrap_or(0));

    let mut out = Vec::new();
    for event in names {
        let device_dir = root.join(&event).join("device");
        let name = fs::read_to_string(device_dir.join("name"))
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        let caps = Caps::read(&device_dir);
        let id = device_dir.join("id");
        out.push(DeviceInfo {
            dev_path: Path::new("/dev/input").join(&event),
            event,
            class: classify(&name, &caps),
            name,
            bustype: read_hex_u16(&id.join("bustype")),
            vendor: read_hex_u16(&id.join("vendor")),
            product: read_hex_u16(&id.join("product")),
            device_dir,
        });
    }
    out
}

/// `O_NONBLOCK`（Linux 上各架构都是 `0o4000`）。
///
/// ⚠️ 非阻塞是**必须的**：`stop()` 要能叫醒读线程。阻塞读的话线程会卡在 `read` 里，
///    `join` 永远等不到 —— 而且我们没法安全地从另一条线程把它的 fd 关掉
///    （那是 UB，还不一定叫得醒）。
const O_NONBLOCK: i32 = 0o4000;

/// 只读、非阻塞地打开一个设备。
///
/// ⚠️ **只用 `O_RDONLY`**。绝对不用 `EVIOCGRAB`（那会把事件从别的程序手里抢走）。
fn open_readonly_nonblock(path: &Path) -> std::io::Result<File> {
    let mut opts = fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(O_NONBLOCK);
    }
    opts.open(path)
}

// ============================ 屏幕大小 ============================

/// 解析一行模式字符串（`1920x1080`、`1920x1080i` 都认）。
pub fn parse_mode(line: &str) -> Option<(i32, i32)> {
    let line = line.trim();
    let (w, h) = line.split_once(['x', 'X'])?;
    let w: i32 = w.trim().parse().ok()?;
    // 后面可能跟着 `i`（隔行）之类的小尾巴，只取开头的数字。
    let digits: String = h.trim().chars().take_while(|c| c.is_ascii_digit()).collect();
    let h: i32 = digits.parse().ok()?;
    if w <= 0 || h <= 0 {
        return None;
    }
    Some((w, h))
}

/// 从一堆模式里挑面积最大的那个。
pub fn largest_mode(text: &str) -> Option<(i32, i32)> {
    let mut best: Option<(i32, i32)> = None;
    for line in text.lines() {
        let Some(mode) = parse_mode(line) else {
            continue;
        };
        let area = mode.0 as i64 * mode.1 as i64;
        let better = match best {
            None => true,
            Some(b) => area > b.0 as i64 * b.1 as i64,
        };
        if better {
            best = Some(mode);
        }
    }
    best
}

/// 扫 `/sys/class/drm/` 找最大的模式。
///
/// DRM 的 `modes` 文件在连接器目录（`card0-DP-1/modes`）上；有的内核在
/// 卡目录（`card0/modes`）上也放一份 —— 两处都看。
fn drm_largest_mode() -> Option<(i32, i32)> {
    let root = Path::new("/sys/class/drm");
    let rd = fs::read_dir(root).ok()?;
    let mut best: Option<(i32, i32)> = None;
    let mut consider = |path: PathBuf| {
        if let Ok(text) = fs::read_to_string(&path) {
            if let Some(mode) = largest_mode(&text) {
                let area = mode.0 as i64 * mode.1 as i64;
                let better = match best {
                    None => true,
                    Some(b) => area > b.0 as i64 * b.1 as i64,
                };
                if better {
                    best = Some(mode);
                }
            }
        }
    };
    for entry in rd.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        consider(dir.join("modes"));
        if let Ok(sub) = fs::read_dir(&dir) {
            for s in sub.flatten() {
                consider(s.path().join("modes"));
            }
        }
    }
    best
}

/// 兜底：framebuffer 的虚拟尺寸（`1920,1080`）。
fn fb0_size() -> Option<(i32, i32)> {
    let text = fs::read_to_string("/sys/class/graphics/fb0/virtual_size").ok()?;
    let (w, h) = text.trim().split_once(',')?;
    let w: i32 = w.trim().parse().ok()?;
    let h: i32 = h.trim().parse().ok()?;
    if w > 0 && h > 0 {
        Some((w, h))
    } else {
        None
    }
}

/// 屏幕大小 —— 光标的绝对位置得夹在这个范围内。
///
/// ⚠️ 只影响「光标从哪儿开始猜」和「夹到哪儿为止」，不是精确的屏幕布局：
///    多屏的时候我们只认最大的那个模式。
pub fn screen_size() -> (i32, i32) {
    drm_largest_mode()
        .or_else(fb0_size)
        // 一个都没有（比如容器里）—— 给个常见的默认值，总比 0x0 全夹死强。
        .unwrap_or((1920, 1080))
}

// ============================ 锁屏 ============================

/// `/run/systemd/sessions/<id>` 里我们关心的那几项。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SessionInfo {
    pub uid: Option<u32>,
    pub active: bool,
    pub locked: bool,
    /// `TYPE=`（`wayland` / `x11` / `tty` / `mir`…），小写；没有就是空串。
    pub kind: String,
}

/// 解析一个 logind 会话文件。
///
/// 文件是 `KEY=VALUE` 一行一条，开头有一行 `# This is private data. Do not parse.`
/// —— 我们只看自己认识的四个键。
///
/// ⚠️ **`LOCKED_HINT` 只有较新的 systemd 才写**。老版本的文件里没这一行，
///    那就是「拿不到锁屏状态」—— `locked` 保持 false，等价于「没锁」。
///    也就是说：**老 systemd 上锁屏期间我们不会闭嘴**。
///    这是如实的行为，不是 bug：logind 的会话文件本来就不保证有这一项。
pub fn parse_session_file(text: &str) -> SessionInfo {
    let mut info = SessionInfo::default();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "UID" => info.uid = value.parse().ok(),
            "ACTIVE" => info.active = truthy(value),
            "LOCKED_HINT" => info.locked = truthy(value),
            "TYPE" => info.kind = value.to_ascii_lowercase(),
            _ => {}
        }
    }
    info
}

fn truthy(v: &str) -> bool {
    matches!(v, "1" | "yes" | "true" | "on" | "YES" | "TRUE" | "ON")
}

/// 当前进程的真实 UID（读 `/proc/self/status` 的 `Uid:` 行）。
///
/// 不走 libc 的 `getuid()` —— 这个文件不依赖 libc，而且能在任何平台上测。
fn current_uid() -> Option<u32> {
    let text = fs::read_to_string("/proc/self/status").ok()?;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("Uid:") {
            return rest.split_whitespace().next()?.parse().ok();
        }
    }
    None
}

const LOGIND_SESSIONS: &str = "/run/systemd/sessions";

/// 会话是不是锁着的。
///
/// - `Some(true)` → 锁了，**所有事件都丢掉**；
/// - `Some(false)` → 没锁；
/// - `None` → **不知道**：没装 systemd-logind（`/run/systemd/sessions` 不在），
///   或者找不到属于我们的那个会话。这种情况**照常工作** ——
///   不能因为「查不到」就把用户的键鼠全掐了。
///
/// 挑哪个会话：UID 是我们的 + `ACTIVE=1`；`TYPE` 有值的话必须是 `wayland`/`x11`
/// （`tty` 那种会话里没有图形界面，锁不锁跟猫没关系）。
///
/// ⚠️ 会话文件名是纯数字（`1`、`2`、`_3`？—— 只认纯数字），
///    同目录下还有 `*.ref`（fifo）和 `*.lock`，别把那些当会话文件读。
pub fn session_locked() -> Option<bool> {
    let rd = fs::read_dir(LOGIND_SESSIONS).ok()?;
    let uid = current_uid();
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let Ok(text) = fs::read_to_string(entry.path()) else {
            continue;
        };
        let info = parse_session_file(&text);
        if let Some(u) = uid {
            if info.uid != Some(u) {
                continue;
            }
        }
        if !info.active {
            continue;
        }
        if !info.kind.is_empty() && info.kind != "wayland" && info.kind != "x11" {
            continue;
        }
        return Some(info.locked);
    }
    None
}

// ============================ 权限提示 ============================

/// 用户要敲的那条命令（前端可以原样显示）。
pub const INPUT_GROUP_HINT: &str =
    "sudo usermod -aG input $USER\n然后退出登录、重新登录一次（input 组要重新登录才生效）";

/// 设备在、但我们读不了 → 把该敲的命令给用户。
///
/// 只在**真的需要**的时候返回 `Some`：有一个能读就返回 `None`。
pub fn permission_hint() -> Option<String> {
    let rd = match fs::read_dir("/dev/input") {
        Ok(rd) => rd,
        // 目录都读不了 —— 那也算「设备在、读不了」。
        Err(e) if e.kind() == ErrorKind::PermissionDenied => {
            return Some(INPUT_GROUP_HINT.to_string())
        }
        Err(_) => return None,
    };
    let mut exists = false;
    let mut denied = false;
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !is_event_name(&name) {
            continue;
        }
        exists = true;
        match open_readonly_nonblock(&entry.path()) {
            // 有一个能读就够了 —— 不需要再问用户要权限。
            Ok(_) => return None,
            Err(e) if e.kind() == ErrorKind::PermissionDenied => denied = true,
            Err(_) => {}
        }
    }
    if exists && denied {
        Some(INPUT_GROUP_HINT.to_string())
    } else {
        None
    }
}

// ============================ 光标位置 ============================

static LAST_X: AtomicI32 = AtomicI32::new(0);
static LAST_Y: AtomicI32 = AtomicI32::new(0);
static HAS_CURSOR: AtomicBool = AtomicBool::new(false);

/// 最后一次跟踪到的光标位置（绝对屏幕坐标）。
///
/// `None` = 还没起来过。
pub fn cursor_pos() -> Option<(f64, f64)> {
    if HAS_CURSOR.load(Ordering::Relaxed) {
        Some((
            LAST_X.load(Ordering::Relaxed) as f64,
            LAST_Y.load(Ordering::Relaxed) as f64,
        ))
    } else {
        None
    }
}

fn note_cursor(x: i32, y: i32) {
    LAST_X.store(x, Ordering::Relaxed);
    LAST_Y.store(y, Ordering::Relaxed);
    HAS_CURSOR.store(true, Ordering::Relaxed);
}

// ============================ 装 / 卸 ============================

/// 起来之后的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EvdevStart {
    /// 至少打开了一个键盘设备。
    pub keyboard_ok: bool,
    /// 至少打开了一个鼠标设备。
    pub mouse_ok: bool,
    /// 机器可读代号（`""` = 没失败）。前端只看这个，不看人话。
    ///
    /// - `needInputGroup`：`/dev/input/event*` 在，但读不了 → 让用户
    ///   `usermod -aG input` + 重新登录（文案见 `permission_hint()`）；
    /// - `noInputDevice`：一个键盘 / 鼠标设备都没找到；
    /// - `openFailed`：设备找到了，但打开失败（不是权限问题）；
    /// - `noSysfs`：`/sys/class/input` 读不了，没法判断设备类型。
    pub reason: &'static str,
}

struct OpenDevice {
    event: String,
    file: File,
    /// 读出错（比如设备被拔了）→ 下一轮把它扔掉。
    dead: bool,
}

static STOP: AtomicBool = AtomicBool::new(false);
static THREAD: Mutex<Option<std::thread::JoinHandle<()>>> = Mutex::new(None);

/// 把某个设备读到的字节翻成事件发出去。
///
/// 光标位置也只在这里更新 —— 锁屏期间我们**不发也不更新**，
/// 免得 `cursor_pos()` 在锁屏时还在跟着解锁密码的按键动。
fn publish(tx: &Sender<Event>, ev: Event) {
    if let Event::Move { x, y } = ev {
        note_cursor(x, y);
    }
    let _ = tx.send(ev);
}

/// 打开还没打开过的设备（热插拔用）。
///
/// ⚠️ 已打开的设备**不会重复开** —— 两个 fd 读同一个设备会把事件读两遍，
///    前端会看到「按一下键出两个按下」。
fn open_new_devices(opened: &mut Vec<OpenDevice>, report: &mut ScanReport) {
    for info in list_devices() {
        if !info.class.keyboard && !info.class.mouse {
            continue;
        }
        if opened.iter().any(|d| d.event == info.event) {
            continue;
        }
        match open_readonly_nonblock(&info.dev_path) {
            Ok(file) => {
                report.matched += 1;
                if info.class.keyboard {
                    report.keyboard_ok = true;
                }
                if info.class.mouse {
                    report.mouse_ok = true;
                }
                opened.push(OpenDevice {
                    event: info.event,
                    file,
                    dead: false,
                });
            }
            Err(e) if e.kind() == ErrorKind::PermissionDenied => report.denied += 1,
            Err(_) => report.failed += 1,
        }
    }
}

#[derive(Debug, Default, Clone, Copy)]
struct ScanReport {
    matched: usize,
    denied: usize,
    failed: usize,
    keyboard_ok: bool,
    mouse_ok: bool,
}

impl ScanReport {
    fn reason(&self, sysfs_ok: bool) -> &'static str {
        if self.keyboard_ok || self.mouse_ok {
            ""
        } else if self.denied > 0 {
            "needInputGroup"
        } else if self.matched > 0 || self.failed > 0 {
            "openFailed"
        } else if !sysfs_ok {
            "noSysfs"
        } else {
            "noInputDevice"
        }
    }
}

/// 读事件那条线程的主体。
///
/// 一条线程轮所有设备（`O_NONBLOCK` + 16ms 睡一觉），不是每个设备一条线程：
/// 设备数通常就两三个，轮询比 `poll(2)` 省事（`poll` 得 `extern "C"` 一个 libc 函数，
/// 而且是变参对齐的老坑），而且 `stop()` 只要看一个标志位。
fn reader_loop(tx: Sender<Event>, mut devices: Vec<OpenDevice>) {
    let (w, h) = screen_size();
    let mut tr = Translator::new(w, h);
    let mut buf = [0u8; EVENT_LEN * 64];
    let mut last_scan = Instant::now();
    // 锁屏状态最多 500ms 查一次 —— 那是读文件，别每 16ms 都读一遍。
    let mut lock_checked: Option<Instant> = None;
    let mut locked: Option<bool> = None;

    while !STOP.load(Ordering::Relaxed) {
        // 热插拔：每 2 秒扫一遍有没有新设备。
        if last_scan.elapsed() >= Duration::from_secs(2) {
            last_scan = Instant::now();
            let mut report = ScanReport::default();
            open_new_devices(&mut devices, &mut report);
        }

        let fresh = match lock_checked {
            Some(t) => t.elapsed() >= Duration::from_millis(500),
            None => true,
        };
        if fresh {
            lock_checked = Some(Instant::now());
            locked = session_locked();
        }
        let mute = locked == Some(true);

        let mut got_anything = false;
        for dev in devices.iter_mut() {
            // ⚠️ 一个设备一轮最多读 64 次 —— 免得某个设备疯狂吐事件的时候，
            //    其它设备（鼠标）被饿死。
            for _ in 0..64 {
                if STOP.load(Ordering::Relaxed) {
                    break;
                }
                match dev.file.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        got_anything = true;
                        for raw in parse_events(&buf[..n]) {
                            if let Some(ev) = tr.feed(raw) {
                                if !mute {
                                    publish(&tx, ev);
                                }
                            }
                        }
                        // 一帧读完了，攒着的位移该落实了。
                        if let Some(ev) = tr.flush() {
                            if !mute {
                                publish(&tx, ev);
                            }
                        }
                    }
                    // 没数据 —— 这台设备这一轮读完了。
                    Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                    Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                    // 别的错（设备拔了、fd 坏了）—— 这台设备不要了。
                    Err(_) => {
                        dev.dead = true;
                        break;
                    }
                }
            }
        }
        devices.retain(|d| !d.dead);

        // 有数据就接着读，没数据才睡 —— 既不烧 CPU 也不丢帧。
        if !got_anything {
            std::thread::sleep(Duration::from_millis(16));
        }
    }
}

/// 启动全局键鼠（Wayland / evdev 那条路）。
///
/// **不阻塞**：设备扫完、线程起来就返回。
///
/// ⚠️ 返回值里的 `reason` 是给前端看的机器可读代号。
///    `needInputGroup` 的文案由 `permission_hint()` 给。
pub fn start(tx: Sender<Event>) -> EvdevStart {
    // 幂等：先把上一次收掉。
    stop();
    STOP.store(false, Ordering::Relaxed);

    let sysfs_ok = fs::read_dir(SYSFS_INPUT).is_ok();
    let mut devices: Vec<OpenDevice> = Vec::new();
    let mut report = ScanReport::default();
    open_new_devices(&mut devices, &mut report);

    // 光标从屏幕中心开始（evdev 不知道光标在哪）。
    let (w, h) = screen_size();
    note_cursor(w / 2, h / 2);

    let result = EvdevStart {
        keyboard_ok: report.keyboard_ok,
        mouse_ok: report.mouse_ok,
        reason: report.reason(sysfs_ok),
    };

    // ⚠️ 就算一个设备都没打开，线程也照起 —— 用户插上鼠标 / 键盘之后
    //    热插拔那一轮会把它接上。
    let handle = std::thread::spawn(move || reader_loop(tx, devices));
    if let Ok(mut guard) = THREAD.lock() {
        *guard = Some(handle);
    }
    result
}

/// 停掉。
///
/// 幂等：没起过 / 已经停过都只是把标志位置一下，`join` 一个 `None`。
pub fn stop() {
    STOP.store(true, Ordering::Relaxed);
    let handle = THREAD.lock().ok().and_then(|mut g| g.take());
    if let Some(h) = handle {
        // 读线程最多睡 16ms 就醒 —— 不会卡在这儿。
        let _ = h.join();
    }
}

/// 有没有起来过（给 `input.rs` 判断「该不该报 evdev 的状态」用）。
pub fn is_started() -> bool {
    THREAD.lock().map(|g| g.is_some()).unwrap_or(false)
}

/// 设备清单，给日志用（`input.rs` 打 `debug_log` 的时候带上，好查「为什么没起来」）。
pub fn describe_devices() -> Vec<String> {
    list_devices().iter().map(describe).collect()
}

// ============================ 单测 ============================

#[cfg(test)]
mod tests {
    use super::*;

    /// 造一条 `input_event`（`timeval` 全 0，后面 8 字节才是我们关心的）。
    fn record(kind: u16, code: u16, value: i32) -> Vec<u8> {
        let mut rec = vec![0u8; EVENT_LEN];
        rec[TIME_LEN..TIME_LEN + 2].copy_from_slice(&kind.to_ne_bytes());
        rec[TIME_LEN + 2..TIME_LEN + 4].copy_from_slice(&code.to_ne_bytes());
        rec[TIME_LEN + 4..TIME_LEN + 8].copy_from_slice(&value.to_ne_bytes());
        rec
    }

    fn pack(recs: &[Vec<u8>]) -> Vec<u8> {
        recs.iter().flatten().copied().collect()
    }

    /// 把若干位做成一份位图（`parse_bitmap` 的输出格式：0 号字在 0 下标）。
    fn bits(list: &[usize]) -> Vec<u64> {
        let word_bits = usize::BITS as usize;
        let max = list.iter().copied().max().unwrap_or(0);
        let mut out = vec![0u64; max / word_bits + 1];
        for b in list {
            out[b / word_bits] |= 1u64 << (b % word_bits);
        }
        out
    }

    // ---------- 键名表 ----------

    #[test]
    fn the_evdev_names_match_the_windows_ones() {
        // 这几个是键盘浮窗和快捷键真正用到的键 ——
        // 名字必须跟 Windows / macOS / X11 那三边**一模一样**。
        assert_eq!(key_name_from_evdev(30), Some("KeyA"));
        assert_eq!(key_name_from_evdev(48), Some("KeyB"));
        assert_eq!(key_name_from_evdev(16), Some("KeyQ"));
        assert_eq!(key_name_from_evdev(2), Some("Digit1"));
        assert_eq!(key_name_from_evdev(11), Some("Digit0"));
        assert_eq!(key_name_from_evdev(57), Some("Space"));
        assert_eq!(key_name_from_evdev(42), Some("ShiftLeft"));
        assert_eq!(key_name_from_evdev(54), Some("ShiftRight"));
        assert_eq!(key_name_from_evdev(29), Some("ControlLeft"));
        assert_eq!(key_name_from_evdev(97), Some("ControlRight"));
        assert_eq!(key_name_from_evdev(56), Some("AltLeft"));
        assert_eq!(key_name_from_evdev(100), Some("AltRight"));
        assert_eq!(key_name_from_evdev(125), Some("MetaLeft"));
        assert_eq!(key_name_from_evdev(59), Some("F1"));
        assert_eq!(key_name_from_evdev(87), Some("F11"));
        assert_eq!(key_name_from_evdev(88), Some("F12"));
        assert_eq!(key_name_from_evdev(103), Some("ArrowUp"));
        assert_eq!(key_name_from_evdev(105), Some("ArrowLeft"));
        assert_eq!(key_name_from_evdev(108), Some("ArrowDown"));
        assert_eq!(key_name_from_evdev(106), Some("ArrowRight"));
        assert_eq!(key_name_from_evdev(1), Some("Escape"));
        assert_eq!(key_name_from_evdev(28), Some("Enter"));
        assert_eq!(key_name_from_evdev(15), Some("Tab"));
        assert_eq!(key_name_from_evdev(14), Some("Backspace"));
        assert_eq!(key_name_from_evdev(111), Some("Delete"));
        assert_eq!(key_name_from_evdev(119), Some("Pause"));
        assert_eq!(key_name_from_evdev(70), Some("ScrollLock"));
    }

    #[test]
    fn every_key_we_can_name_is_unique() {
        // 两个不同的 evdev 编号不能撞成同一个键名 ——
        // 撞了的话快捷键匹配会认错键。
        let mut seen: Vec<&'static str> = Vec::new();
        for code in 1u16..=140 {
            if let Some(name) = key_name_from_evdev(code) {
                assert!(!seen.contains(&name), "键名重复：{}", name);
                seen.push(name);
            }
        }
    }

    #[test]
    fn the_mouse_buttons_are_not_mistaken_for_keys() {
        // 鼠标按键的编号（0x110 起）不能被当成键盘键 ——
        // 不然点一下左键会冒出一个「按键」。
        assert_eq!(key_name_from_evdev(BTN_LEFT), None);
        assert_eq!(key_name_from_evdev(BTN_RIGHT), None);
        assert_eq!(key_name_from_evdev(BTN_MIDDLE), None);
    }

    // ---------- input_event 解析 ----------

    #[test]
    fn the_input_event_bytes_are_read_at_the_right_offsets() {
        let buf = pack(&[
            record(EV_KEY, 30, 1),  // 'a' 按下
            record(EV_KEY, 30, 0),  // 'a' 松开
            record(EV_REL, REL_X, 7),
            record(EV_REL, REL_Y, -3),
            record(EV_SYN, 0, 0),
        ]);
        assert_eq!(
            parse_events(&buf),
            vec![
                RawEvent {
                    kind: EV_KEY,
                    code: 30,
                    value: 1
                },
                RawEvent {
                    kind: EV_KEY,
                    code: 30,
                    value: 0
                },
                RawEvent {
                    kind: EV_REL,
                    code: REL_X,
                    value: 7
                },
                RawEvent {
                    kind: EV_REL,
                    code: REL_Y,
                    value: -3
                },
                RawEvent {
                    kind: EV_SYN,
                    code: 0,
                    value: 0
                },
            ]
        );
    }

    #[test]
    fn a_half_record_at_the_end_is_dropped() {
        // 尾巴上不够一个 input_event 的字节不能越界读，也不该「猜」出一个事件。
        let mut buf = record(EV_KEY, 30, 1);
        buf.extend_from_slice(&[0u8; EVENT_LEN - 1]);
        assert_eq!(parse_events(&buf).len(), 1);
        assert!(parse_events(&[]).is_empty());
    }

    // ---------- 翻译 ----------

    #[test]
    fn keys_and_buttons_come_out_with_our_own_names() {
        let mut tr = Translator::new(1920, 1080);
        assert_eq!(
            tr.feed(RawEvent {
                kind: EV_KEY,
                code: 30,
                value: 1
            }),
            Some(Event::Key {
                down: true,
                code: "KeyA"
            })
        );
        assert_eq!(
            tr.feed(RawEvent {
                kind: EV_KEY,
                code: 30,
                value: 0
            }),
            Some(Event::Key {
                down: false,
                code: "KeyA"
            })
        );
        assert_eq!(
            tr.feed(RawEvent {
                kind: EV_KEY,
                code: BTN_LEFT,
                value: 1
            }),
            Some(Event::Button {
                down: true,
                button: "left"
            })
        );
        assert_eq!(
            tr.feed(RawEvent {
                kind: EV_KEY,
                code: BTN_RIGHT,
                value: 0
            }),
            Some(Event::Button {
                down: false,
                button: "right"
            })
        );
        assert_eq!(
            tr.feed(RawEvent {
                kind: EV_KEY,
                code: BTN_MIDDLE,
                value: 1
            }),
            Some(Event::Button {
                down: true,
                button: "middle"
            })
        );
    }

    #[test]
    fn auto_repeat_is_dropped() {
        // 长按出来的 value=2 不能当成第二次「按下」——
        // 按住一个键只该出一个按下。
        let mut tr = Translator::new(1920, 1080);
        assert_eq!(
            tr.feed(RawEvent {
                kind: EV_KEY,
                code: 30,
                value: 2
            }),
            None
        );
    }

    #[test]
    fn mouse_motion_accumulates_and_lands_on_syn() {
        let mut tr = Translator::new(1920, 1080);
        assert_eq!(tr.x, 960);
        assert_eq!(tr.y, 540);
        // REL_X / REL_Y 自己不发事件，只是攒着。
        assert_eq!(
            tr.feed(RawEvent {
                kind: EV_REL,
                code: REL_X,
                value: 10
            }),
            None
        );
        assert_eq!(
            tr.feed(RawEvent {
                kind: EV_REL,
                code: REL_Y,
                value: -5
            }),
            None
        );
        // 帧结束才吐一条 Move。
        assert_eq!(
            tr.feed(RawEvent {
                kind: EV_SYN,
                code: 0,
                value: 0
            }),
            Some(Event::Move { x: 970, y: 535 })
        );
        // 下一帧没动就不该再发。
        assert_eq!(
            tr.feed(RawEvent {
                kind: EV_SYN,
                code: 0,
                value: 0
            }),
            None
        );
    }

    #[test]
    fn the_cursor_stays_on_screen() {
        let mut tr = Translator::new(1920, 1080);
        tr.feed(RawEvent {
            kind: EV_REL,
            code: REL_X,
            value: 100_000,
        });
        tr.feed(RawEvent {
            kind: EV_REL,
            code: REL_Y,
            value: -100_000,
        });
        assert_eq!(
            tr.flush(),
            Some(Event::Move { x: 1919, y: 0 }),
            "光标得夹在屏幕里面，不然前端算出来的方向是反的"
        );
    }

    #[test]
    fn the_wheel_and_absolute_axes_are_ignored() {
        let mut tr = Translator::new(1920, 1080);
        for raw in [
            RawEvent {
                kind: EV_REL,
                code: REL_WHEEL,
                value: 1,
            },
            RawEvent {
                kind: EV_REL,
                code: REL_HWHEEL,
                value: 1,
            },
            RawEvent {
                kind: EV_ABS,
                code: ABS_X,
                value: 500,
            },
            // 键盘上没有名字的键（比如小键盘的 KP_1）也不该发出去。
            RawEvent {
                kind: EV_KEY,
                code: 79,
                value: 1,
            },
        ] {
            assert_eq!(tr.feed(raw), None, "不该认这条：{:?}", raw);
        }
        assert_eq!(tr.flush(), None);
    }

    // ---------- 位图 / 分类 ----------

    #[test]
    fn the_sysfs_bitmap_words_are_printed_high_first() {
        // 真机上一块标准键盘的 `capabilities/key`：
        // 4 个字，最右边那个才是最低 64 位。
        let words = parse_bitmap("402000000 3803078f800d001 feffffffffff fffffffffffffffe");
        assert_eq!(words.len(), 4);
        assert!(!bitmap_has(&words, 0), "KEY_RESERVED 是 0");
        assert!(bitmap_has(&words, 1), "KEY_ESC");
        assert!(bitmap_has(&words, 30), "KEY_A");
        assert!(bitmap_has(&words, 28), "KEY_ENTER");
        assert!(bitmap_has(&words, 226), "最高那个字里的第 34 位");
        assert!(!bitmap_has(&words, 217 + 1_000), "越界就是 0");
    }

    #[test]
    fn a_single_word_bitmap_is_the_low_one() {
        // 鼠标的 `capabilities/rel` 只有一个字：`3` = REL_X | REL_Y。
        let words = parse_bitmap("3\n");
        assert_eq!(words.len(), 1);
        assert!(bitmap_has(&words, 0));
        assert!(bitmap_has(&words, 1));
        assert!(!bitmap_has(&words, 8));
        // 空文件 = 没这种能力。
        assert!(parse_bitmap("").is_empty());
    }

    #[test]
    fn a_keyboard_and_a_mouse_are_told_apart() {
        let kb_keys: Vec<usize> = (2..=88).collect();
        let kb = Caps {
            key: bits(&kb_keys),
            rel: Vec::new(),
            abs: Vec::new(),
        };
        let c = classify("AT Translated Set 2 keyboard", &kb);
        assert!(c.keyboard);
        assert!(!c.mouse);
        assert_eq!(c.skipped, "");

        let mouse = Caps {
            key: bits(&[BTN_LEFT as usize, BTN_RIGHT as usize, BTN_MIDDLE as usize]),
            rel: bits(&[0, 1, 8]),
            abs: Vec::new(),
        };
        let c = classify("Logitech USB Optical Mouse", &mouse);
        assert!(c.mouse);
        assert!(!c.keyboard);
    }

    #[test]
    fn touchpads_tablets_and_buttons_are_not_mice_or_keyboards() {
        let rel = bits(&[0, 1]);
        let abs = bits(&[0, 1]);

        // 触控板：名字里就有 touchpad，双保险。
        let pad = Caps {
            key: Vec::new(),
            rel: rel.clone(),
            abs: abs.clone(),
        };
        let c = classify("SynPS/2 Synaptics TouchPad", &pad);
        assert!(!c.keyboard && !c.mouse);
        assert_eq!(c.skipped, "name");

        // 数位板 / 触摸屏：名字里没有那些词，但有绝对 X/Y —— 靠位图拦住。
        // （名字里带 touchscreen / tablet 的前面就被拦下了，不走这条。）
        let touch = Caps {
            key: Vec::new(),
            rel: rel.clone(),
            abs: abs.clone(),
        };
        let c = classify("Generic Absolute Pointer", &touch);
        assert!(!c.keyboard && !c.mouse);
        assert_eq!(c.skipped, "absolute");

        // 电源键 / 翻盖开关：只有一个键，不是键盘。
        let power = Caps {
            key: bits(&[116]),
            rel: Vec::new(),
            abs: Vec::new(),
        };
        let c = classify("Power Button", &power);
        assert!(!c.keyboard && !c.mouse);

        // 加速度计：靠名字跳过。
        let accel = Caps {
            key: Vec::new(),
            rel: rel.clone(),
            abs: Vec::new(),
        };
        let c = classify("Accelerometer", &accel);
        assert!(!c.keyboard && !c.mouse);
    }

    #[test]
    fn a_letterless_keypad_is_not_a_keyboard() {
        // 纯数字小键盘：有 KP_ENTER（96），但没有字母也没有 Enter（28）。
        let pad = Caps {
            key: bits(&[79, 80, 81, 96, 82, 83]),
            rel: Vec::new(),
            abs: Vec::new(),
        };
        assert!(!classify("Numeric keypad", &pad).keyboard);
    }

    // ---------- 屏幕大小 ----------

    #[test]
    fn the_biggest_mode_wins() {
        assert_eq!(
            largest_mode("1920x1080\n1600x900\n2560x1440\n"),
            Some((2560, 1440))
        );
        // 隔行模式的尾巴不能把高解析错。
        assert_eq!(largest_mode("1920x1080i\n"), Some((1920, 1080)));
        assert_eq!(largest_mode("garbage\n\n"), None);
        assert_eq!(parse_mode("  1024 x 768  "), Some((1024, 768)));
        assert_eq!(parse_mode("0x0"), None);
    }

    // ---------- logind ----------

    #[test]
    fn a_logind_session_file_is_read_correctly() {
        let text = "\
# This is private data. Do not parse.
UID=1000
USER=jtar
ACTIVE=1
STATE=active
REMOTE=0
TYPE=wayland
CLASS=user
SEAT=seat0
LOCKED_HINT=1
";
        let info = parse_session_file(text);
        assert_eq!(info.uid, Some(1000));
        assert!(info.active);
        assert!(info.locked);
        assert_eq!(info.kind, "wayland");

        let text = text.replace("LOCKED_HINT=1", "LOCKED_HINT=0");
        let info = parse_session_file(&text);
        assert!(!info.locked, "LOCKED_HINT=0 是没锁");
    }

    #[test]
    fn an_inactive_session_is_not_active() {
        let info = parse_session_file("UID=1000\nACTIVE=0\nTYPE=x11\n");
        assert!(!info.active);
        assert_eq!(info.kind, "x11");
        assert!(!info.locked);
    }

    #[test]
    fn an_old_session_file_without_locked_hint_reads_as_unlocked() {
        // 老 systemd 的会话文件里没有 LOCKED_HINT ——
        // 我们如实当成「没锁」（而不是当成「锁了」把键鼠全掐掉）。
        let info = parse_session_file("UID=1000\nACTIVE=1\nTYPE=x11\n");
        assert!(!info.locked);
    }

    // ---------- 停止 ----------

    #[test]
    fn stop_is_idempotent() {
        // 没起过也调得动，第二次调也只是再置一次标志位。
        stop();
        stop();
    }

    #[test]
    fn permission_hint_is_none_when_nothing_is_wrong() {
        // 这台机器（Windows / 没有 /dev/input）上不该凭空报「去加 input 组」。
        if !Path::new("/dev/input").exists() {
            assert_eq!(permission_hint(), None);
        }
    }
}
