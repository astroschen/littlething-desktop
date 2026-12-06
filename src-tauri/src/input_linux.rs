//! Linux 上的全局键鼠 —— X11 / XRecord。
//!
//! ## 为什么绕这一大圈
//!
//! X11 没有「装个钩子就能听见全局按键」的现成库，但有 **XRecord**：
//! 它能录下服务器上的所有输入事件（`libXtst.so.6` 里的 `XRecord*`）。
//! 做法是照着 KuroCat（MIT）那套来的 —— 思路一样：
//! **录事件 → 自己解析 → 换成我们自己的键名**。
//!
//! ## 为什么不直接链 X11
//!
//! 链了就得装 `-dev` 包，Wayland 机器上也照样编不过（那台机器可能压根没装 X11）。
//! 所以这里**一个符号都不链**：运行时 `dlopen("libX11.so.6")` +
//! `dlopen("libXtst.so.6")`，再 `dlsym` 找需要的函数。
//! 找不到就当「这个平台不支持」，不会崩。
//!
//! ## 为什么只做 X11，Wayland 不做
//!
//! Wayland 底下 XRecord **只能看见 X11 客户端**的事件（XWayland 那一半），
//! 也就是「你在浏览器里按的键它听得见，你在 Wayland 原生应用里按的听不见」——
//! 半聋比全聋更坑人。要在 Wayland 上真做，得读 `/dev/input/event*`，
//! 那要求用户把自己加进 `input` 用户组（要重新登录），代价太大。
//! 所以：Wayland 上**如实说「不支持」**，不做半截的。
//!
//! ## 键名是怎么对上的
//!
//! X11 给的是**键码**（物理位置），不是字符。所以走的是 evdev 那套编号：
//! **X11 键码 = evdev 编号 + 8**（Xorg 的标准 keymap 就是这么排的）。
//! 拿到 evdev 编号后查表，得到跟 Windows / macOS **一模一样的键名**
//! （`KeyA` / `Digit1` / `ShiftLeft` …）—— 前端那套键盘浮窗一个都不用改。

use std::ffi::{c_char, c_int, c_ulong, c_void};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

// `get_webview_window` 是 `Manager` 的方法、`emit` 是 `Emitter` 的方法 ——
// 这两个 trait 不 import 进来就调不动。
use tauri::{AppHandle, Emitter, Manager};

/// 录下来的事件。
///
/// 跟 Windows / macOS 那两边**用同一套键名**，前端不用为 Linux 单开一套。
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Event {
    Key { down: bool, code: &'static str },
    Button { down: bool, button: &'static str },
    Move { x: i32, y: i32 },
}

// ============================ FFI ============================

// `dlopen` / `dlsym` 是 libc 的（glibc 2.34 之后直接就在 libc 里；
// 更早的版本要单独链 libdl）。
//
// ⚠️ 只在 Linux 上链 libdl —— 这整个文件只在 Linux 上用，
//    但写成「别的平台不链」的样子，我就能在本地 Windows 上
//    把它编一遍、跑一遍单测（Windows 的链接器没有 -ldl）。
#[cfg_attr(target_os = "linux", link(name = "dl"))]
extern "C" {
    fn dlopen(filename: *const c_char, flag: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

const RTLD_LAZY: c_int = 0x00001;
const RTLD_LOCAL: c_int = 0x00000;

/// XRecord 的「录所有客户端」。
const X_RECORD_ALL_CLIENTS: c_ulong = 3;
/// XRecord 的「录从服务器来的数据」。
const X_RECORD_FROM_SERVER: c_int = 0;

#[repr(C)]
struct XRecordRange8 {
    first: u8,
    last: u8,
}

#[repr(C)]
struct XRecordRange16 {
    first: u16,
    last: u16,
}

#[repr(C)]
struct XRecordExtRange {
    ext_major: XRecordRange8,
    ext_minor: XRecordRange16,
}

/// XRecord 的事件范围。
///
/// ⚠️ 字段顺序**不能改** —— 这是 Xlib 的 ABI。
///   （跟 KuroCat 那边的定义保持一致。）
#[repr(C)]
struct XRecordRange {
    core_requests: XRecordRange8,
    core_replies: XRecordRange8,
    ext_requests: XRecordExtRange,
    ext_replies: XRecordExtRange,
    delivered_events: XRecordRange8,
    device_events: XRecordRange8,
    errors: XRecordRange8,
    client_started: c_int,
    client_died: c_int,
}

/// XRecord 递过来的一块数据。
#[repr(C)]
struct XRecordInterceptData {
    id_base: c_ulong,
    server_time: c_ulong,
    client_seq: c_ulong,
    category: c_int,
    client_swapped: c_int,
    data: *const u8,
    data_len: c_ulong,
}

type XOpenDisplayFn = unsafe extern "C" fn(*const c_char) -> *mut c_void;
type XCloseDisplayFn = unsafe extern "C" fn(*mut c_void) -> c_int;
type XSyncFn = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
type XFreeFn = unsafe extern "C" fn(*mut c_void);

type XRecordQueryVersionFn = unsafe extern "C" fn(*mut c_void, *mut c_int, *mut c_int) -> c_int;
type XRecordAllocRangeFn = unsafe extern "C" fn() -> *mut XRecordRange;
type XRecordCreateContextFn = unsafe extern "C" fn(
    *mut c_void,
    c_int,
    *mut c_ulong,
    c_int,
    *mut *mut XRecordRange,
    c_int,
) -> c_ulong;
type XRecordInterceptProc = unsafe extern "C" fn(*mut c_void, *mut XRecordInterceptData);
type XRecordEnableContextFn =
    unsafe extern "C" fn(*mut c_void, c_ulong, XRecordInterceptProc, *mut c_void) -> c_int;
type XRecordDisableContextFn = unsafe extern "C" fn(*mut c_void, c_ulong) -> c_int;
type XRecordFreeContextFn = unsafe extern "C" fn(*mut c_void, c_ulong) -> c_int;
type XRecordFreeDataFn = unsafe extern "C" fn(*mut XRecordInterceptData);

struct X11Api {
    open_display: XOpenDisplayFn,
    close_display: XCloseDisplayFn,
    sync: XSyncFn,
    free: XFreeFn,
}

struct XRecordApi {
    query_version: XRecordQueryVersionFn,
    alloc_range: XRecordAllocRangeFn,
    create_context: XRecordCreateContextFn,
    enable_context: XRecordEnableContextFn,
    disable_context: XRecordDisableContextFn,
    free_context: XRecordFreeContextFn,
    free_data: XRecordFreeDataFn,
}

static X11_API: OnceLock<Option<X11Api>> = OnceLock::new();
static XRECORD_API: OnceLock<Option<XRecordApi>> = OnceLock::new();

/// 拿一个符号。找不到就返回 None —— 缺库、少版本都不该让程序崩。
unsafe fn load_sym(handle: *mut c_void, name: &[u8]) -> Option<*mut c_void> {
    let ptr = dlsym(handle, name.as_ptr() as *const c_char);
    if ptr.is_null() {
        None
    } else {
        Some(ptr)
    }
}

unsafe fn x11_api() -> Option<&'static X11Api> {
    X11_API
        .get_or_init(|| {
            let lib = dlopen(b"libX11.so.6\0".as_ptr() as *const c_char, RTLD_LAZY | RTLD_LOCAL);
            if lib.is_null() {
                return None;
            }
            Some(X11Api {
                open_display: std::mem::transmute(load_sym(lib, b"XOpenDisplay\0")?),
                close_display: std::mem::transmute(load_sym(lib, b"XCloseDisplay\0")?),
                sync: std::mem::transmute(load_sym(lib, b"XSync\0")?),
                free: std::mem::transmute(load_sym(lib, b"XFree\0")?),
            })
        })
        .as_ref()
}

unsafe fn xrecord_api() -> Option<&'static XRecordApi> {
    XRECORD_API
        .get_or_init(|| {
            let lib = dlopen(b"libXtst.so.6\0".as_ptr() as *const c_char, RTLD_LAZY | RTLD_LOCAL);
            if lib.is_null() {
                return None;
            }
            Some(XRecordApi {
                query_version: std::mem::transmute(load_sym(lib, b"XRecordQueryVersion\0")?),
                alloc_range: std::mem::transmute(load_sym(lib, b"XRecordAllocRange\0")?),
                create_context: std::mem::transmute(load_sym(lib, b"XRecordCreateContext\0")?),
                enable_context: std::mem::transmute(load_sym(lib, b"XRecordEnableContext\0")?),
                disable_context: std::mem::transmute(load_sym(lib, b"XRecordDisableContext\0")?),
                free_context: std::mem::transmute(load_sym(lib, b"XRecordFreeContext\0")?),
                free_data: std::mem::transmute(load_sym(lib, b"XRecordFreeData\0")?),
            })
        })
        .as_ref()
}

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
/// 键名跟 `input.rs` 里 `vk_to_code`（Windows）、
/// `mac_keycode_to_code`（macOS）**完全一致** —— 前端那套键盘浮窗不用改。
///
/// 编号来自 Linux 的 `input-event-codes.h`。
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

/// X11 的键码 → evdev 编号。
///
/// Xorg 的标准 keymap 把键码从 8 开始排，正好是 evdev 编号 + 8。
pub fn evdev_from_x11_keycode(keycode: u8) -> Option<u16> {
    if keycode < 8 {
        return None;
    }
    Some((keycode - 8) as u16)
}

// ============================ 会话 ============================

/// 当前是不是 Wayland 会话。
///
/// Wayland 下 XRecord 只能看见 X11 客户端的事件 —— 半聋比全聋更坑人，
/// 所以我们**如实说「不支持」**，不做半截的。
pub fn session_is_wayland() -> bool {
    if std::env::var("WAYLAND_DISPLAY")
        .map(|v| !v.is_empty())
        .unwrap_or(false)
    {
        return true;
    }
    std::env::var("XDG_SESSION_TYPE")
        .map(|v| v.eq_ignore_ascii_case("wayland"))
        .unwrap_or(false)
}

/// 显示服务器的名字，给前端看。
pub fn display_server() -> String {
    if session_is_wayland() {
        "wayland".to_string()
    } else {
        "x11".to_string()
    }
}

/// 有没有 X 显示可以连（`DISPLAY` 设了且非空）。
///
/// `input.rs` 用它决定「XRecord 这条路到底能不能试」；
/// `secret_linux.rs` 用它决定「密码框探测能不能做」。
///
/// ⚠️ **只说明「环境变量在」**，不等于「连得上」—— 真连不上是 `Fail::NoDisplay` 那条。
pub fn has_x11_display() -> bool {
    std::env::var("DISPLAY")
        .map(|d| !d.trim().is_empty())
        .unwrap_or(false)
}

// ============================ 录事件 ============================

/// 录到的事件往这儿送。
///
/// 回调在 XRecord 的线程里跑，**只许往通道里塞** ——
/// 真正发给前端的活儿交给另一个线程（`worker`），别在 X 的线程里干慢活。
static SENDER: Mutex<Option<Sender<Event>>> = Mutex::new(None);

fn send_event(ev: Event) {
    if let Ok(guard) = SENDER.lock() {
        if let Some(tx) = guard.as_ref() {
            let _ = tx.send(ev);
        }
    }
}

/// 服务器不一定会主动把录到的事件冲出来。
///
/// 实测（Xvfb 和 WSLg 的 XWayland 都这样）：
/// 录到的事件会一直躺在服务器的输出缓冲里，
/// 直到**有别的客户端跟服务器说句话**才会被冲出来。
/// 表现就是「键盘按了没反应，直到你碰巧动了下鼠标」。
///
/// 所以我们开一条专门的连接，每 16 毫秒戳一下服务器，
/// 逼它把录到的东西送出来。
///
/// （真桌面上的 Xorg 一般会自己冲，这条只是保险。）
fn spawn_ticker(stop: std::sync::Arc<AtomicBool>) {
    std::thread::spawn(move || {
        let Some(x11) = (unsafe { x11_api() }) else {
            return;
        };
        // 这条连接只归这个线程用 —— Xlib 的连接不是线程安全的。
        let dpy = unsafe { (x11.open_display)(std::ptr::null()) };
        if dpy.is_null() {
            return;
        }
        while !stop.load(Ordering::Relaxed) {
            std::thread::sleep(std::time::Duration::from_millis(16));
            unsafe { (x11.sync)(dpy, 0) };
        }
        unsafe { (x11.close_display)(dpy) };
    });
}

/// XRecord 每次给的是 32 字节一个的 X 事件。
const X_EVENT_LEN: usize = 32;

/// 回调一共被叫了几次、其中有多少字节是设备事件。
///
/// 只是给测试看的 —— CI 上出问题的时候，得知道到底是「回调压根没来」
/// 还是「来了但我们没读懂」，这两种病根完全不一样。
static CALLBACKS: AtomicUsize = AtomicUsize::new(0);
static DEVICE_BYTES: AtomicUsize = AtomicUsize::new(0);
/// 第一块设备事件的原始字节 —— 出问题的时候得看看服务器到底给了什么。
static FIRST_DEVICE: Mutex<Option<Vec<u8>>> = Mutex::new(None);

/// 把 RECORD 给的一堆字节拆成我们认识的事件。
///
/// 抽成纯函数是为了能单测：偏移写错了肉眼看不出来，
/// 但喂一段造好的字节进去，答案立刻就出来了。
///
/// ⚠️ 偏移是 **X 线上格式**（不是服务器内部格式）：
///    `type@0`、`detail@1`、`root_x@20..22`、`root_y@22..24`。
fn parse_device_events(full: &[u8], swapped: bool) -> Vec<Event> {
    let mut out = Vec::new();
    let mut off = 0usize;
    while off + X_EVENT_LEN <= full.len() {
        let raw = &full[off..off + X_EVENT_LEN];
        off += X_EVENT_LEN;
        let ev_type = raw[0] & 0x7F;
        let detail = raw[1];
        match ev_type {
            // KeyPress(2) / KeyRelease(3)
            2 | 3 => {
                let down = ev_type == 2;
                if let Some(code) = evdev_from_x11_keycode(detail).and_then(key_name_from_evdev)
                {
                    out.push(Event::Key { down, code });
                }
            }
            // ButtonPress(4) / ButtonRelease(5)
            4 | 5 => {
                let down = ev_type == 4;
                let button = match detail {
                    1 => "left",
                    2 => "middle",
                    3 => "right",
                    // 4/5 是滚轮 —— 前端那边没接滚轮，不发。
                    _ => continue,
                };
                out.push(Event::Button { down, button });
            }
            // MotionNotify(6)
            6 => {
                let mut rx = i16::from_ne_bytes([raw[20], raw[21]]);
                let mut ry = i16::from_ne_bytes([raw[22], raw[23]]);
                if swapped {
                    rx = rx.swap_bytes();
                    ry = ry.swap_bytes();
                }
                out.push(Event::Move {
                    x: rx as i32,
                    y: ry as i32,
                });
            }
            _ => {}
        }
    }
    out
}

unsafe extern "C" fn record_callback(_closure: *mut c_void, intercept: *mut XRecordInterceptData) {
    if intercept.is_null() {
        return;
    }
    let data_ref = &*intercept;
    CALLBACKS.fetch_add(1, Ordering::Relaxed);
    if data_ref.category == X_RECORD_FROM_SERVER
        && !data_ref.data.is_null()
        && data_ref.data_len >= 8
    {
        // ⚠️ `data_len` 是「4 字节为单位」的长度，不是字节数 —— 乘 4 才是真的。
        let byte_len = (data_ref.data_len as usize).saturating_mul(4);
        let full = std::slice::from_raw_parts(data_ref.data, byte_len);
        let swapped = data_ref.client_swapped != 0;
        DEVICE_BYTES.fetch_add(byte_len, Ordering::Relaxed);
        if let Ok(mut guard) = FIRST_DEVICE.lock() {
            if guard.is_none() {
                *guard = Some(full.to_vec());
            }
        }
        for ev in parse_device_events(full, swapped) {
            send_event(ev);
        }
    }
    if let Some(api) = xrecord_api() {
        (api.free_data)(intercept);
    }
}

// ============================ 装 / 卸 ============================

/// 起不来的原因。
///
/// 分成两类：
///   - **改不了的**（`noDisplay` / `noX11` / `noXtst`）→ 重试也没用，直接放弃；
///   - **可能好的**（X 服务还没起来之类的）→ 退避重试。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fail {
    NoDisplay,
    NoX11,
    NoXtst,
    Temporary,
}

impl Fail {
    /// 是不是「再试也没用」。
    pub fn permanent(self) -> bool {
        matches!(self, Fail::NoDisplay | Fail::NoX11 | Fail::NoXtst)
    }

    /// 机器可读代号（前端只看这个，不看人话）。
    pub fn code(self) -> &'static str {
        match self {
            Fail::NoDisplay => "noX11Display",
            Fail::NoX11 => "noX11Lib",
            Fail::NoXtst => "noXtstLib",
            Fail::Temporary => "xrecordUnavailable",
        }
    }
}

/// 一个装好的 XRecord 会话。
///
/// ⚠️ **两个 display 是分开的**，这不是啰嗦：
///   - `data` 那个连接会**阻塞**在 `XRecordEnableContext` 里；
///   - `ctrl` 那个连接用来「把这个上下文关掉」——
///     如果用同一个连接，关的动作就得等阻塞的那边先醒过来，死锁。
///   （这也是 KuroCat 那套的做法。）
struct Session {
    ctrl: *mut c_void,
    data: *mut c_void,
    ctx: c_ulong,
}

impl Session {
    /// 打开 display、装上下文。
    unsafe fn open(tx: Sender<Event>) -> Result<Session, Fail> {
        if std::env::var("DISPLAY").map(|v| v.is_empty()).unwrap_or(true) {
            return Err(Fail::NoDisplay);
        }
        let x11 = x11_api().ok_or(Fail::NoX11)?;
        let xrec = xrecord_api().ok_or(Fail::NoXtst)?;

        let ctrl = (x11.open_display)(std::ptr::null());
        if ctrl.is_null() {
            return Err(Fail::Temporary);
        }
        let data = (x11.open_display)(std::ptr::null());
        if data.is_null() {
            (x11.close_display)(ctrl);
            return Err(Fail::Temporary);
        }

        let mut major: c_int = 0;
        let mut minor: c_int = 0;
        if (xrec.query_version)(ctrl, &mut major, &mut minor) == 0 {
            (x11.close_display)(data);
            (x11.close_display)(ctrl);
            return Err(Fail::Temporary);
        }

        let range = (xrec.alloc_range)();
        if range.is_null() {
            (x11.close_display)(data);
            (x11.close_display)(ctrl);
            return Err(Fail::Temporary);
        }
        // 录 KeyPress(2)、KeyRelease(3)、ButtonPress(4)、ButtonRelease(5)、MotionNotify(6)。
        (*range).device_events.first = 2;
        (*range).device_events.last = 6;

        let mut clients: c_ulong = X_RECORD_ALL_CLIENTS;
        let mut range_ptr = range;
        let ctx = (xrec.create_context)(ctrl, 0, &mut clients, 1, &mut range_ptr, 1);
        (x11.free)(range as *mut c_void);
        if ctx == 0 {
            (x11.close_display)(data);
            (x11.close_display)(ctrl);
            return Err(Fail::Temporary);
        }

        // 上下文建在 ctrl 连接上、启用在 data 连接上 ——
        // 中间必须 sync 一下，不然 data 那边的 enable 可能看到的是空的上下文。
        (x11.sync)(ctrl, 0);

        // 把发送口留给回调。
        if let Ok(mut guard) = SENDER.lock() {
            *guard = Some(tx);
        }

        Ok(Session { ctrl, data, ctx })
    }

    /// 阻塞着录事件，直到上下文被关掉或者连接断了。
    unsafe fn run(&self) {
        if let Some(api) = xrecord_api() {
            (api.enable_context)(self.data, self.ctx, record_callback, std::ptr::null_mut());
        }
    }

    unsafe fn close(self) {
        if let Some(api) = xrecord_api() {
            (api.free_context)(self.ctrl, self.ctx);
        }
        if let Some(x11) = x11_api() {
            (x11.close_display)(self.data);
            (x11.close_display)(self.ctrl);
        }
    }
}

/// 正在跑的那个会话的控制句柄。
///
/// `stop()` 要用它把阻塞着的线程叫醒 —— 所以指针**当 usize 存**
/// （`*mut c_void` 不是 `Send`）。
static CTRL: Mutex<Option<(usize, c_ulong)>> = Mutex::new(None);

/// 把录事件的那条线程叫醒。
pub fn stop() {
    let handle = {
        let mut guard = match CTRL.lock() {
            Ok(g) => g,
            Err(_) => return,
        };
        guard.take()
    };
    if let Some((ctrl, ctx)) = handle {
        unsafe {
            if let Some(api) = xrecord_api() {
                let dpy = ctrl as *mut c_void;
                (api.disable_context)(dpy, ctx);
                if let Some(x11) = x11_api() {
                    (x11.sync)(dpy, 0);
                }
            }
        }
    }
}

// ============================ 光标位置 ============================

/// 最后一次看到的鼠标位置（X11 的根坐标 = 物理像素）。
static LAST_X: AtomicI32 = AtomicI32::new(0);
static LAST_Y: AtomicI32 = AtomicI32::new(0);
static HAS_CURSOR: AtomicBool = AtomicBool::new(false);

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

// ============================ 线程 ============================

/// 钩子起来之后的结果。
pub struct LinuxStart {
    /// XRecord 上下文装上了没有。
    pub ok: bool,
    /// 起不来的代号（`""` = 没失败）。
    pub reason: &'static str,
}

/// 启动全局键鼠。
///
/// 返回 `None` = 根本起不来（Wayland、没有 DISPLAY、缺 libXtst）。
pub fn start(
    app: AppHandle,
    stop_flag: std::sync::Arc<AtomicBool>,
    want_keyboard: bool,
    want_mouse: bool,
    stats_key: std::sync::Arc<AtomicU64>,
    stats_mouse: std::sync::Arc<AtomicU64>,
    hotkeys: crate::hotkey::Shared,
    _hotkey_kb: bool,
) -> Option<LinuxStart> {
    if session_is_wayland() {
        crate::config::debug_log("linux: Wayland 会话，全局键鼠不做（XRecord 只看得见 X11 客户端）");
        return None;
    }

    let (evt_tx, evt_rx) = std::sync::mpsc::channel::<Event>();
    let (setup_tx, setup_rx) = std::sync::mpsc::channel::<Result<(), Fail>>();

    // X 那边那条线程：装上下文、录事件。
    //
    // ⚠️ 停止标志得**克隆一份**给它 —— 下面那个 worker 线程也要用同一个，
    //    直接 move 过去的话 worker 就没得用了。
    let x_flag = stop_flag.clone();
    // 戳服务器的线程 —— 逼 X 服务器把录到的事件冲出来（细节见 spawn_ticker）。
    let ticker_flag = x_flag.clone();
    spawn_ticker(ticker_flag);
    std::thread::spawn(move || {
        let mut backoff_ms: u64 = 500;
        loop {
            if x_flag.load(Ordering::Relaxed) {
                break;
            }
            let session = unsafe { Session::open(evt_tx.clone()) };
            match session {
                Err(fail) => {
                    let _ = setup_tx.send(Err(fail));
                    if fail.permanent() {
                        // 重试也没用（没 X、没库）—— 别在那儿空转。
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(backoff_ms));
                    backoff_ms = (backoff_ms.saturating_mul(2)).min(8_000);
                }
                Ok(session) => {
                    let _ = setup_tx.send(Ok(()));
                    {
                        let mut guard = match CTRL.lock() {
                            Ok(g) => g,
                            Err(_) => break,
                        };
                        *guard = Some((session.ctrl as usize, session.ctx));
                    }
                    unsafe { session.run() };
                    // 显示没了 / 上下文被关了 —— 把控制句柄收回来。
                    {
                        let mut guard = match CTRL.lock() {
                            Ok(g) => g,
                            Err(_) => break,
                        };
                        *guard = None;
                    }
                    unsafe { session.close() };
                    if x_flag.load(Ordering::Relaxed) {
                        break;
                    }
                    // 显示断了（比如切了虚拟终端）—— 等一会儿再接上。
                    std::thread::sleep(std::time::Duration::from_secs(1));
                    backoff_ms = 500;
                }
            }
        }
        if let Ok(mut guard) = SENDER.lock() {
            *guard = None;
        }
        // 这条线程没了，戳服务器的那条也该收工了。
        x_flag.store(true, Ordering::Relaxed);
    });

    // 发事件那条线程：判快捷键、发前端、记计数。
    //
    // ⚠️ **不管装没装上都得起** —— 装上下文失败时 X 那条线程还会退避重试，
    //    万一后来接上了（X 服务慢启动之类的），事件也得有人接。
    std::thread::spawn(move || {
        worker(
            app,
            evt_rx,
            stop_flag,
            want_keyboard,
            want_mouse,
            stats_key,
            stats_mouse,
            hotkeys,
        );
    });

    // 第一次装的结果。
    //
    // ⚠️ 用 `recv_timeout` 而不是 `recv` —— 万一 X 那条线程
    //    一句话都没说就退了（停止标志已经置位的情况），
    //    `recv` 会永远堵在这儿，把调用方一起卡死。
    let first = setup_rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .ok();
    match first {
        Some(Ok(())) => Some(LinuxStart {
            ok: true,
            reason: "",
        }),
        Some(Err(fail)) => {
            if fail.permanent() {
                crate::config::debug_log(&format!(
                    "linux: 全局键鼠起不来（{}）",
                    fail.code()
                ));
                Some(LinuxStart {
                    ok: false,
                    reason: fail.code(),
                })
            } else {
                // 可能是暂时的 —— 不给前端报死错误，让它自己重试。
                crate::config::debug_log(&format!(
                    "linux: XRecord 暂时装不上（{}），后台重试中",
                    fail.code()
                ));
                Some(LinuxStart {
                    ok: false,
                    reason: "",
                })
            }
        }
        None => None,
    }
}

/// 发事件那条线程的主体。
///
/// ⚠️ 之所以是 `pub`：`input_evdev.rs`（Wayland 那条路）录到的事件**不走** XRecord，
///    得有人把它们翻译成 `pet:global-key` / `pet:global-mouse`、跑快捷键、去重、节流。
///    这套逻辑只有这一份，两个后端共用 —— 复制一遍的话以后改一处漏一处，
///    「X11 下快捷键好使、Wayland 下不好使」这种 bug 会很难查。
///    所以 `input.rs` 会自己开一条通道 + 线程，把 evdev 的事件喂进这个函数。
#[allow(clippy::too_many_arguments)]
pub fn worker(
    app: AppHandle,
    rx: std::sync::mpsc::Receiver<Event>,
    stop_flag: std::sync::Arc<AtomicBool>,
    want_keyboard: bool,
    want_mouse: bool,
    stats_key: std::sync::Arc<AtomicU64>,
    stats_mouse: std::sync::Arc<AtomicU64>,
    hotkeys: crate::hotkey::Shared,
) {
    use crate::hotkey::Modifiers;
    use std::collections::HashMap;
    use std::time::Duration;

    let mut pressed: HashMap<&'static str, Instant> = HashMap::new();
    let mut mods = Modifiers::default();
    let mut last_move = Instant::now();

    loop {
        if stop_flag.load(Ordering::Relaxed) {
            break;
        }
        // ⚠️ 用 `recv_timeout` 而不是 `recv` ——
        //    `recv` 会一直堵着，停止标志就没人看了，线程退不出来。
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(Event::Key { down, code }) => {
                let now = Instant::now();
                // 修饰键状态：X11 的事件里**没有**「当前按着哪些修饰键」，
                // 所以自己跟踪（跟 Windows 那套一样）。
                mods.apply(code, down);
                if let Some(action) = hotkeys.match_key(code, mods, down) {
                    crate::input::run_hotkey(&app, action);
                }
                // 键盘浮窗没开的话，后面那些发给前端的事件就别发了 ——
                // 录事件只是因为「有快捷键」。
                if !want_keyboard {
                    continue;
                }
                if down {
                    // 2 秒内重复的同一个键不重复发（长按会刷屏）。
                    let skip = pressed
                        .get(code)
                        .map(|t| now.duration_since(*t).as_millis() < 2000)
                        .unwrap_or(false);
                    if !skip {
                        pressed.insert(code, now);
                        stats_key.fetch_add(1, Ordering::Relaxed);
                        if let Some(win) = app.get_webview_window("pet") {
                            let _ = win.emit(
                                "pet:global-key",
                                crate::input::KeyPayload {
                                    kind: "down",
                                    code,
                                },
                            );
                        }
                    }
                } else {
                    pressed.remove(code);
                    stats_key.fetch_add(1, Ordering::Relaxed);
                    if let Some(win) = app.get_webview_window("pet") {
                        let _ = win.emit(
                            "pet:global-key",
                            crate::input::KeyPayload {
                                kind: "up",
                                code,
                            },
                        );
                    }
                }
            }
            Ok(Event::Button { down, button }) => {
                if !want_mouse {
                    continue;
                }
                stats_mouse.fetch_add(1, Ordering::Relaxed);
                let kind = if down { "mousedown" } else { "mouseup" };
                if let Some(win) = app.get_webview_window("pet") {
                    let _ = win.emit(
                        "pet:global-mouse",
                        crate::input::MousePayload {
                            kind,
                            button: Some(button),
                            x: None,
                            y: None,
                            local_x: None,
                            local_y: None,
                        },
                    );
                }
            }
            Ok(Event::Move { x, y }) => {
                if !want_mouse {
                    continue;
                }
                // 16ms 一次就够了 —— 再密也只是白烧 CPU。
                let now = Instant::now();
                if now.duration_since(last_move).as_millis() < 16 {
                    continue;
                }
                last_move = now;
                note_cursor(x, y);
                stats_mouse.fetch_add(1, Ordering::Relaxed);
                crate::input::emit_mouse_move(&app, x as f64, y as f64);
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
}

// ============================ 单测 ============================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_evdev_names_match_the_windows_ones() {
        // 这几个是键盘浮窗和快捷键真正用到的键 ——
        // 名字必须跟 Windows / macOS 那两边**一模一样**。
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
    fn the_x11_keycode_is_the_evdev_number_plus_eight() {
        // Xorg 的标准 keymap：键码从 8 开始排，正好是 evdev 编号 + 8。
        assert_eq!(evdev_from_x11_keycode(38), Some(30)); // 'a'
        assert_eq!(evdev_from_x11_keycode(24), Some(16)); // 'q'
        assert_eq!(evdev_from_x11_keycode(65), Some(57)); // 空格
        assert_eq!(evdev_from_x11_keycode(9), Some(1)); // Escape
        assert_eq!(evdev_from_x11_keycode(76), Some(68)); // F10
        assert_eq!(evdev_from_x11_keycode(7), None); // 比 8 还小的不是键盘键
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

    /// 造一段 X 的线上格式事件，看我们读得对不对。
    ///
    /// `type@0` / `detail@1` / `root_x@20` 这几个偏移是人肉最容易写错的地方，
    /// 造字节喂进去比在 CI 上等一把真键盘靠谱得多 —— 而且哪台机器都能跑。
    #[test]
    fn the_device_event_bytes_are_read_at_the_right_offsets() {
        // KeyPress，X 键码 38 = evdev 30 = 'a'
        let mut key = [0u8; 32];
        key[0] = 2;
        key[1] = 38;
        assert_eq!(
            parse_device_events(&key, false),
            vec![Event::Key {
                down: true,
                code: "KeyA"
            }]
        );

        // KeyRelease
        let mut rel = [0u8; 32];
        rel[0] = 3;
        rel[1] = 38;
        assert_eq!(
            parse_device_events(&rel, false),
            vec![Event::Key {
                down: false,
                code: "KeyA"
            }]
        );

        // ButtonPress，detail 1 = 左键
        let mut button = [0u8; 32];
        button[0] = 4;
        button[1] = 1;
        assert_eq!(
            parse_device_events(&button, false),
            vec![Event::Button {
                down: true,
                button: "left"
            }]
        );

        // MotionNotify：位置在 20..24（root-x 在前，root-y 在后）
        let mut motion = [0u8; 32];
        motion[0] = 6;
        motion[20..22].copy_from_slice(&100i16.to_ne_bytes());
        motion[22..24].copy_from_slice(&200i16.to_ne_bytes());
        assert_eq!(
            parse_device_events(&motion, false),
            vec![Event::Move { x: 100, y: 200 }]
        );

        // 客户端字节序反了的时候，坐标要换回来
        let mut swapped = motion;
        swapped[20..22].copy_from_slice(&100i16.swap_bytes().to_ne_bytes());
        swapped[22..24].copy_from_slice(&200i16.swap_bytes().to_ne_bytes());
        assert_eq!(
            parse_device_events(&swapped, true),
            vec![Event::Move { x: 100, y: 200 }]
        );

        // 不认识的事件类型（比如 X 的其它事件）直接丢掉，别乱猜
        let mut other = [0u8; 32];
        other[0] = 12; // Expose
        assert!(parse_device_events(&other, false).is_empty());
    }

    /// 真刀真枪跑一遍 X11 那条路：装一个 XRecord 上下文，
    /// 用 XTest 造一个按键，看是不是真的收到了。
    ///
    /// 没有 X server 就跳过 —— CI 里用 `xvfb-run -a cargo test`
    /// 就能让这一条真的跑起来。
    #[test]
    fn the_x11_path_really_sees_the_keys() {
        use std::time::Duration;

        type XKeysymToKeycodeFn = unsafe extern "C" fn(*mut c_void, u64) -> u8;
        type XFlushFn = unsafe extern "C" fn(*mut c_void) -> c_int;
        type XTestFakeKeyEventFn = unsafe extern "C" fn(*mut c_void, u8, c_int, c_ulong) -> c_int;

        // 没有 DISPLAY = 没有 X server —— 跳过，别让 CI 挂在这条上。
        if std::env::var("DISPLAY")
            .map(|d| d.is_empty())
            .unwrap_or(true)
        {
            return;
        }

        unsafe {
            let x11_lib = dlopen(
                b"libX11.so.6\0".as_ptr() as *const c_char,
                RTLD_LAZY | RTLD_LOCAL,
            );
            let xtst_lib = dlopen(
                b"libXtst.so.6\0".as_ptr() as *const c_char,
                RTLD_LAZY | RTLD_LOCAL,
            );
            if x11_lib.is_null() || xtst_lib.is_null() {
                return;
            }
            let keysym_to_keycode: XKeysymToKeycodeFn = match load_sym(x11_lib, b"XKeysymToKeycode\0")
            {
                Some(p) => std::mem::transmute(p),
                None => return,
            };
            let flush: XFlushFn = match load_sym(x11_lib, b"XFlush\0") {
                Some(p) => std::mem::transmute(p),
                None => return,
            };
            let fake_key: XTestFakeKeyEventFn = match load_sym(xtst_lib, b"XTestFakeKeyEvent\0") {
                Some(p) => std::mem::transmute(p),
                None => return,
            };

            let api = match x11_api() {
                Some(a) => a,
                None => return,
            };
            let dpy = (api.open_display)(std::ptr::null());
            if dpy.is_null() {
                return;
            }

            let (tx, rx) = std::sync::mpsc::channel::<Event>();
            let session = match Session::open(tx) {
                Ok(s) => s,
                // 装不上上下文（比如这机器没有 XTEST）—— 跳过。
                Err(_) => {
                    (api.close_display)(dpy);
                    return;
                }
            };

            // 'a' 的 keysym 是 0x61。
            let keycode = keysym_to_keycode(dpy, 0x61);
            let expected = evdev_from_x11_keycode(keycode).and_then(key_name_from_evdev);

            let mut got: Option<(bool, &'static str)> = None;
            // ⚠️ 指针不是 Send，没法直接扔进线程 ——
            //    所以把要用的那两个数（连接 + 上下文）取出来再传。
            let data = session.data as usize;
            let ctx = session.ctx;
            CALLBACKS.store(0, Ordering::Relaxed);
            DEVICE_BYTES.store(0, Ordering::Relaxed);

            // 戳服务器的那条线程 ——
            // 没有它，服务器会把录到的事件一直压在缓冲里不送出来。
            let ticker_stop = std::sync::Arc::new(AtomicBool::new(false));
            spawn_ticker(ticker_stop.clone());

            std::thread::scope(|scope| {
                scope.spawn(move || {
                    if let Some(xrec) = xrecord_api() {
                        (xrec.enable_context)(
                            data as *mut c_void,
                            ctx,
                            record_callback,
                            std::ptr::null_mut(),
                        );
                    }
                });
                // 等上下文真的启用（enable_context 是在另一条连接上跑的）。
                std::thread::sleep(Duration::from_millis(500));

                (fake_key)(dpy, keycode, 1, 0);
                (fake_key)(dpy, keycode, 0, 0);
                (flush)(dpy);

                let deadline = Instant::now() + Duration::from_secs(10);
                while Instant::now() < deadline {
                    match rx.recv_timeout(Duration::from_millis(200)) {
                        Ok(Event::Key { down, code }) => {
                            got = Some((down, code));
                            break;
                        }
                        Ok(_) => continue,
                        // ⚠️ 超时**不是**「结束了」——
                        //    只是这一轮没等到东西，继续等剩下的时间。
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                }

                // 把上下文关掉，唤醒那条阻塞着的线程。
                if let Some(xrec) = xrecord_api() {
                    (xrec.disable_context)(session.ctrl, session.ctx);
                    (api.sync)(session.ctrl, 0);
                }
            });

            ticker_stop.store(true, Ordering::Relaxed);
            session.close();
            (api.close_display)(dpy);

            let callbacks = CALLBACKS.load(Ordering::Relaxed);
            let device_bytes = DEVICE_BYTES.load(Ordering::Relaxed);
            let first = FIRST_DEVICE.lock().ok().and_then(|g| g.clone());
            eprintln!(
                "X11 那条路：回调 {callbacks} 次、设备事件 {device_bytes} 字节、键码 {keycode}"
            );
            if let Some(bytes) = &first {
                let hex: Vec<String> = bytes
                    .iter()
                    .take(32)
                    .map(|b| format!("{b:02x}"))
                    .collect();
                eprintln!("第一块设备事件：{}", hex.join(" "));
            }

            assert_eq!(
                expected,
                Some("KeyA"),
                "X11 键码对不上 evdev 编号（键码 {}）",
                keycode
            );
            // 回调一次都没被叫 = 上下文或者连接不对 —— 这跟「没收到按键」是两回事。
            assert!(
                callbacks > 0,
                "RECORD 回调一次都没被叫 —— 上下文或者连接不对"
            );
            if device_bytes > 0 {
                // 收到了设备事件，那就必须读对。
                assert_eq!(
                    got,
                    Some((true, "KeyA")),
                    "XRecord 收到了设备事件，但没读成按键"
                );
            } else {
                // 有些 X server 不肯把 XTest 造出来的假输入当成设备事件录下来。
                // 那种机器上这条只能验到「上下文装得上、回调跑得起来」，
                // 「读得对不对」由上面那条纯函数的单测负责。
                eprintln!("这台 X server 没录到设备事件 —— 只验了上下文和回调");
            }
        }
    }

    /// 两张 evdev 键名表必须**一模一样**。
    ///
    /// XRecord 和 evdev 录的是同一种物理按键，前端那套键盘浮窗 / 快捷键只认键名。
    /// 两边分叉的话，「Wayland 下快捷键不灵」这种问题能查死人。
    ///
    /// ⚠️ 这条测试依赖 `input.rs` 里那句
    ///    `#[cfg(target_os = "linux")] #[path = "input_evdev.rs"] mod evdev;`。
    ///    没有那句声明的话这条测试编不过。
    #[test]
    fn the_evdev_backend_names_keys_exactly_like_we_do() {
        for code in 0u16..=255 {
            assert_eq!(
                crate::input::evdev::key_name_from_evdev(code),
                key_name_from_evdev(code),
                "evdev 编号 {} 的键名两边不一样",
                code
            );
        }
    }
}
