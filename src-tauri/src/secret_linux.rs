//! Linux 上的密码框探测（**只管 X11**）。
//!
//! ## 这文件在干嘛
//!
//! 猫有个「保密模式」：你光标进了密码框，它就把头扭开不看。
//! `secret.rs` 里 Windows 走 UIA、macOS 走辅助功能 API，Linux 这边一直空着。
//! 这里补上 X11 那一份。
//!
//! ## 怎么判断「这是个密码框」
//!
//! ⚠️ **X11 底下没有「控件是不是密码框」这种 API**。X11 只有窗口，没有控件 —
//!    浏览器里那个 `<input type=password>` 对 X 服务器来说跟整个浏览器窗口是同一个东西。
//!    所以这里只能看**窗口的类名和标题**，是纯启发式：
//!
//! - 窗口管理器把 `_NET_ACTIVE_WINDOW` 挂在根窗口上 → 当前前台窗口；
//! - 拿它的 `WM_CLASS`（应用名 + 类名）和 `_NET_WM_NAME` / `WM_NAME`（标题）；
//! - 类名或标题里出现 `password` / `密码` / `口令` 这类词 → 当成密码框。
//!
//! 代价是**会误报也会漏报**：标题里带「密码管理器」的窗口会让猫扭头，
//! 而一个叫「登录」的小程序它就认不出来。这跟 Windows / macOS 那两边的
//! 真实控件探测不是一个档次 —— 前端文案别把 Linux 说成跟它们一样。
//!
//! ## 什么时候返回 `None`
//!
//! - 没有 `DISPLAY`（纯 Wayland 会话）—— **不猜**。Wayland 没有等价物：
//!   `xdg-desktop-portal` 不提供「当前窗口是什么」，任何「探测」都是瞎蒙；
//! - `libX11.so.6` 不在，或者需要的函数缺一个；
//! - 连不上 X 服务器；
//! - 不知道前台窗口是谁（`_NET_ACTIVE_WINDOW` 没设、`XGetInputFocus` 也没给出真窗口）。
//!
//! ## 为什么自己 `dlopen` 一份，不复用 `input_linux.rs` 的 `X11Api`
//!
//! 1. **Xlib 的连接不能跨线程用**。`input_linux` 那条 XRecord 连接建在读线程里，
//!    它的 `Display*` 换条线程用是未定义行为。这里是另一条线程（`secret.rs` 每次探测时），
//!    必须自己 `XOpenDisplay` 一条新连接。
//! 2. 那样这个文件就能**单独 `rustc --test`**（`dlopen` 用 `cfg` 圈在 Linux 里），
//!    纯函数部分（关键词匹配、属性解码）在任何平台上都能测。
//!
//! ⚠️ 整条路径**只读属性**（`XGetWindowProperty` / `XGetClassHint` / `XQueryPointer` /
//!    `XQueryTree`）。一个事件都不订阅、一个窗口都不改 —— 不然会跟别的程序抢。

#![allow(dead_code)]

use std::ffi::{c_char, c_int, c_long, c_uchar, c_uint, c_ulong, c_void, CStr};
use std::sync::OnceLock;

// ---- Xlib 的基本类型（只用到这几个）----

type Display = c_void;
type Window = c_ulong;
type Atom = c_ulong;

/// `XClassHint` —— `WM_CLASS` 解出来就是这两个字符串。
#[repr(C)]
struct XClassHint {
    res_name: *mut c_char,
    res_class: *mut c_char,
}

/// `XErrorHandler` —— `XSetErrorHandler` 收发的那个函数指针。
///
/// `Option<fn>` 正好占一个指针位，`None` 就是 `NULL`（= 装回默认处理器）。
type XErrorHandler = unsafe extern "C" fn(*mut Display, *mut c_void) -> c_int;

/// `XGetWindowProperty` 的返回。
struct Property {
    format: c_int,
    data: Vec<u8>,
}

const RTLD_LAZY: c_int = 1;
const RTLD_LOCAL: c_int = 0;
/// `XGetWindowProperty` / `XGetClassHint` 成功时的返回值（`Success`）。
const SUCCESS: c_int = 0;
/// `AnyPropertyType` —— 不挑类型，拿到什么算什么。
const ANY_PROPERTY_TYPE: Atom = 0;
/// 一次要多少个 `long`。够放 4KB 的标题，够用了。
const PROP_LONGS: c_long = 1024;
/// 往上找几层父窗口。
///
/// 有些窗口管理器（还有 GTK / Qt 的无边框窗口）把标题挂在**父窗口**上，
/// 前台窗口自己反而是空的。往上走几层能兜住这种情况，
/// 走太多层又会把「终端模拟器」这种八竿子打不着的祖窗口的标题也算进来。
const MAX_ANCESTOR_HOPS: usize = 4;

/// 密码框的关键词（都转成小写再比）。
///
/// ⚠️ 这是一张**启发式**清单，不是白名单 —— 命中就是「当密码框处理」。
///    宁可多扭头（顶多猫不看屏幕）也别少扭头（密码被猫盯着）。
const PASSWORD_WORDS: [&str; 18] = [
    "password",
    "passwd",
    "passphrase",
    "pass phrase",
    "passwort",
    "mot de passe",
    "contraseña",
    "пароль",
    "pin code",
    "pincode",
    "secret key",
    "密码",
    "口令",
    "登录密码",
    "解锁密码",
    "输入密码",
    "パスワード",
    "비밀번호",
];

/// 我们自己的窗口（桌宠 / 设置 / 皮肤编辑器）—— 这些永远不算密码框。
const OWN_WORDS: [&str; 4] = [
    "littlething",
    "little thing",
    "com.littlething",
    "小叽",
];

// ============================ dlopen / dlsym ============================

#[cfg(target_os = "linux")]
#[link(name = "dl")]
extern "C" {
    fn dlopen(filename: *const c_char, flag: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

/// 我们要用到的 Xlib 函数。
///
/// ⚠️ 一个符号对不上就整份 `None` —— 少一个函数就意味着要退化成「猜」，
///    而这里**不猜**：拿不到就老实返回 `None`，保密模式不开。
struct Api {
    open_display: unsafe extern "C" fn(*const c_char) -> *mut Display,
    close_display: unsafe extern "C" fn(*mut Display) -> c_int,
    default_root_window: unsafe extern "C" fn(*mut Display) -> Window,
    intern_atom: unsafe extern "C" fn(*mut Display, *const c_char, c_int) -> Atom,
    get_window_property: unsafe extern "C" fn(
        *mut Display,
        Window,
        Atom,
        c_long,
        c_long,
        c_int,
        Atom,
        *mut Atom,
        *mut c_int,
        *mut c_ulong,
        *mut c_ulong,
        *mut *mut c_uchar,
    ) -> c_int,
    get_input_focus: unsafe extern "C" fn(*mut Display, *mut Window, *mut c_int) -> c_int,
    query_tree: unsafe extern "C" fn(
        *mut Display,
        Window,
        *mut Window,
        *mut Window,
        *mut *mut Window,
        *mut c_uint,
    ) -> c_int,
    get_class_hint: unsafe extern "C" fn(*mut Display, Window, *mut XClassHint) -> c_int,
    query_pointer: unsafe extern "C" fn(
        *mut Display,
        Window,
        *mut Window,
        *mut Window,
        *mut c_int,
        *mut c_int,
        *mut c_int,
        *mut c_int,
        *mut c_uint,
    ) -> c_int,
    free: unsafe extern "C" fn(*mut c_void) -> c_int,
    set_error_handler: unsafe extern "C" fn(Option<XErrorHandler>) -> Option<XErrorHandler>,
}

#[cfg(target_os = "linux")]
unsafe fn load_sym(handle: *mut c_void, name: &[u8]) -> Option<*mut c_void> {
    // `name` 必须以 NUL 结尾 —— 调用方一律用 `concat!(.., "\0")` 造。
    let p = dlsym(handle, name.as_ptr() as *const c_char);
    if p.is_null() {
        None
    } else {
        Some(p)
    }
}

/// `dlsym` 拿出来的 `void*` 变成函数指针。
// 非 Linux 上没人用它（`load_api` 那半边被 cfg 掉了）。
#[allow(unused_macros)]
macro_rules! sym {
    ($handle:expr, $name:literal, $ty:ty) => {{
        let p = load_sym($handle, concat!($name, "\0").as_bytes())?;
        std::mem::transmute::<*mut c_void, $ty>(p)
    }};
}

#[cfg(target_os = "linux")]
fn load_api() -> Option<Api> {
    unsafe {
        let handle = dlopen(b"libX11.so.6\0".as_ptr() as *const c_char, RTLD_LAZY | RTLD_LOCAL);
        if handle.is_null() {
            return None;
        }
        Some(Api {
            open_display: sym!(handle, "XOpenDisplay", unsafe extern "C" fn(
                *const c_char
            ) -> *mut Display),
            close_display: sym!(handle, "XCloseDisplay", unsafe extern "C" fn(
                *mut Display
            ) -> c_int),
            default_root_window: sym!(handle, "XDefaultRootWindow", unsafe extern "C" fn(
                *mut Display
            ) -> Window),
            intern_atom: sym!(handle, "XInternAtom", unsafe extern "C" fn(
                *mut Display,
                *const c_char,
                c_int,
            ) -> Atom),
            get_window_property: sym!(handle, "XGetWindowProperty", unsafe extern "C" fn(
                *mut Display,
                Window,
                Atom,
                c_long,
                c_long,
                c_int,
                Atom,
                *mut Atom,
                *mut c_int,
                *mut c_ulong,
                *mut c_ulong,
                *mut *mut c_uchar,
            ) -> c_int),
            get_input_focus: sym!(handle, "XGetInputFocus", unsafe extern "C" fn(
                *mut Display,
                *mut Window,
                *mut c_int,
            ) -> c_int),
            query_tree: sym!(handle, "XQueryTree", unsafe extern "C" fn(
                *mut Display,
                Window,
                *mut Window,
                *mut Window,
                *mut *mut Window,
                *mut c_uint,
            ) -> c_int),
            get_class_hint: sym!(handle, "XGetClassHint", unsafe extern "C" fn(
                *mut Display,
                Window,
                *mut XClassHint,
            ) -> c_int),
            query_pointer: sym!(handle, "XQueryPointer", unsafe extern "C" fn(
                *mut Display,
                Window,
                *mut Window,
                *mut Window,
                *mut c_int,
                *mut c_int,
                *mut c_int,
                *mut c_int,
                *mut c_uint,
            ) -> c_int),
            free: sym!(handle, "XFree", unsafe extern "C" fn(*mut c_void) -> c_int),
            set_error_handler: sym!(handle, "XSetErrorHandler", unsafe extern "C" fn(
                Option<XErrorHandler>
            ) -> Option<XErrorHandler>),
        })
    }
}

/// 非 Linux 上没有 X11 这回事 —— 整条路直接是 `None`。
///
/// 这样做是为了让这个文件在 Windows / macOS 上也能单独 `rustc --test`，
/// 把关键词匹配那几块纯逻辑测掉（那些才是容易写错的地方）。
#[cfg(not(target_os = "linux"))]
fn load_api() -> Option<Api> {
    None
}

fn api() -> Option<&'static Api> {
    static API: OnceLock<Option<Api>> = OnceLock::new();
    API.get_or_init(load_api).as_ref()
}

// ============================ 纯函数：判断 ============================

/// 这段文字（窗口类名 / 标题）看着像不像密码框。
///
/// 大小写不敏感；中文不受大小写影响。
pub fn looks_like_password(text: &str) -> bool {
    let lower = text.to_lowercase();
    PASSWORD_WORDS.iter().any(|w| lower.contains(w))
}

/// 是不是我们自己的窗口。
///
/// ⚠️ 自己的窗口**必须**先判掉 —— 不然「小叽 · 设置」里那个「密码」相关的
///    字符串（或者将来皮肤编辑器里的什么）会让猫对着自己扭头。
pub fn is_own_window(text: &str) -> bool {
    let lower = text.to_lowercase();
    OWN_WORDS.iter().any(|w| lower.contains(w))
}

/// X11 的 8 位属性（`_NET_WM_NAME` / `WM_NAME` / `WM_CLASS`）→ 字符串。
///
/// ⚠️ `WM_NAME` 严格来说是 Latin-1 / `COMPOUND_TEXT`，不是 UTF-8；
///    用 `from_utf8_lossy` 转 —— 非 ASCII 的部分会变成替换字符，
///    但我们关心的那些关键词全是 ASCII / UTF-8，丢不了。
///    （真要严谨该用 `XmbTextPropertyToTextList`，那又要一串函数指针，
///     而且不同 Xlib 版本行为不一致 —— 不值当。）
pub fn text_from_bytes(bytes: &[u8]) -> String {
    // 结尾可能带一个 NUL，也可能不带。
    let end = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).trim().to_string()
}

/// `_NET_ACTIVE_WINDOW` 的第一个窗口（format 32）。
///
/// ⚠️ format 32 的属性，Xlib 是按 **`long` 数组**返回的，
///    而 `long` 的宽度跟平台走（LP64 上 8 字节）。别按 4 字节读 ——
///    那样在 64 位上会读到「低 4 字节是窗口号、高 4 字节是垃圾」。
pub fn first_window(format: c_int, data: &[u8]) -> Option<Window> {
    if format != 32 {
        return None;
    }
    let n = std::mem::size_of::<c_long>();
    if data.len() < n {
        return None;
    }
    let mut raw = [0u8; std::mem::size_of::<c_long>()];
    raw.copy_from_slice(&data[..n]);
    Some(c_long::from_ne_bytes(raw) as Window)
}

/// 有没有 X 显示可以连。
///
/// `DISPLAY` 空 / 没设 → 纯 Wayland 会话（或者压根没图形界面）→ **不猜**。
pub fn has_x_display() -> bool {
    match std::env::var("DISPLAY") {
        Ok(v) => !v.trim().is_empty(),
        Err(_) => false,
    }
}

// ============================ Xlib 那部分 ============================

unsafe fn cstr_to_string(p: *const c_char) -> String {
    if p.is_null() {
        return String::new();
    }
    CStr::from_ptr(p).to_string_lossy().into_owned()
}

/// 读一个窗口属性。
///
/// ⚠️ `XGetWindowProperty` 返回的缓冲区**必须 `XFree`** —— 就算 `status != Success`
///    也可能是非空指针，所以两条路都得释放。漏一次就是一次内存泄漏，
///    而这个函数是「光标一动就调一次」的频率。
unsafe fn get_property(api: &Api, dpy: *mut Display, w: Window, name: &[u8]) -> Option<Property> {
    let atom = (api.intern_atom)(dpy, name.as_ptr() as *const c_char, 0);
    if atom == 0 {
        return None;
    }
    let mut actual_type: Atom = 0;
    let mut actual_format: c_int = 0;
    let mut nitems: c_ulong = 0;
    let mut after: c_ulong = 0;
    let mut data: *mut c_uchar = std::ptr::null_mut();
    let status = (api.get_window_property)(
        dpy,
        w,
        atom,
        0,
        PROP_LONGS,
        0, // delete = False：⚠️ 千万别设成 True，那会把别人的属性删掉
        ANY_PROPERTY_TYPE,
        &mut actual_type,
        &mut actual_format,
        &mut nitems,
        &mut after,
        &mut data,
    );
    if data.is_null() {
        return None;
    }
    let unit = match actual_format {
        8 => 1usize,
        16 => 2,
        32 => std::mem::size_of::<c_long>(),
        _ => 1,
    };
    let len = (nitems as usize).saturating_mul(unit);
    let bytes = if status == SUCCESS && len > 0 {
        std::slice::from_raw_parts(data, len).to_vec()
    } else {
        Vec::new()
    };
    (api.free)(data as *mut c_void);
    if bytes.is_empty() {
        return None;
    }
    Some(Property {
        format: actual_format,
        data: bytes,
    })
}

/// 窗口标题：先 `_NET_WM_NAME`（UTF-8），再退 `WM_NAME`。
unsafe fn window_title(api: &Api, dpy: *mut Display, w: Window) -> Option<String> {
    for name in [&b"_NET_WM_NAME\0"[..], &b"WM_NAME\0"[..]] {
        if let Some(prop) = get_property(api, dpy, w, name) {
            if prop.format == 8 {
                let text = text_from_bytes(&prop.data);
                if !text.is_empty() {
                    return Some(text);
                }
            }
        }
    }
    None
}

/// 窗口的 `WM_CLASS`（应用名 + 类名）。
unsafe fn class_hint(api: &Api, dpy: *mut Display, w: Window) -> Option<(String, String)> {
    let mut hint = XClassHint {
        res_name: std::ptr::null_mut(),
        res_class: std::ptr::null_mut(),
    };
    // ⚠️ `XGetClassHint` 返回的是 `Status`：**非 0 才算成功** ——
    //    跟 `XGetWindowProperty` 那边的 `Success`(=0) 正好相反，别照抄。
    if (api.get_class_hint)(dpy, w, &mut hint) == 0 {
        return None;
    }
    let name = cstr_to_string(hint.res_name);
    let class = cstr_to_string(hint.res_class);
    if !hint.res_name.is_null() {
        (api.free)(hint.res_name as *mut c_void);
    }
    if !hint.res_class.is_null() {
        (api.free)(hint.res_class as *mut c_void);
    }
    Some((name, class))
}

/// 当前前台窗口。
///
/// `_NET_ACTIVE_WINDOW`（EWMH，窗口管理器都会设）优先；
/// 没有窗口管理器（裸 X / 最小化环境）就退到 `XGetInputFocus`。
///
/// ⚠️ `XGetInputFocus` 的返回值里 **`PointerRoot`(1) 和 `None`(0) 不是窗口** ——
///    1 的意思是「焦点跟着指针走」，把它当窗口去 `XGetWindowProperty` 会读到根窗口的东西，
///    结果是「整个桌面上任何一个窗口都像密码框」。
unsafe fn active_window(api: &Api, dpy: *mut Display, root: Window) -> Option<Window> {
    if let Some(prop) = get_property(api, dpy, root, b"_NET_ACTIVE_WINDOW\0") {
        if let Some(w) = first_window(prop.format, &prop.data) {
            if w != 0 {
                return Some(w);
            }
        }
    }
    let mut focus: Window = 0;
    let mut revert: c_int = 0;
    (api.get_input_focus)(dpy, &mut focus, &mut revert);
    if focus == 0 || focus == 1 {
        return None;
    }
    Some(focus)
}

/// 根坐标下的指针 X。
unsafe fn pointer_x(api: &Api, dpy: *mut Display, root: Window) -> f64 {
    let mut root_ret: Window = 0;
    let mut child_ret: Window = 0;
    let mut root_x: c_int = 0;
    let mut root_y: c_int = 0;
    let mut win_x: c_int = 0;
    let mut win_y: c_int = 0;
    let mut mask: c_uint = 0;
    let ok = (api.query_pointer)(
        dpy,
        root,
        &mut root_ret,
        &mut child_ret,
        &mut root_x,
        &mut root_y,
        &mut win_x,
        &mut win_y,
        &mut mask,
    );
    if ok != 0 {
        root_x as f64
    } else {
        0.0
    }
}

/// 前台窗口（连同几层祖先）的类名 / 标题里有没有密码框的影子。
///
/// 返回 `None` = 什么都读不到（连前台窗口是谁都不知道），**不猜**。
unsafe fn classify_active_window(api: &Api, dpy: *mut Display, root: Window) -> Option<bool> {
    let active = active_window(api, dpy, root)?;
    let mut texts: Vec<String> = Vec::new();
    let mut w = active;
    for _ in 0..=MAX_ANCESTOR_HOPS {
        if let Some((name, class)) = class_hint(api, dpy, w) {
            if !name.is_empty() {
                texts.push(name);
            }
            if !class.is_empty() {
                texts.push(class);
            }
        }
        if let Some(title) = window_title(api, dpy, w) {
            texts.push(title);
        }
        // 往上走一层。
        let mut root_ret: Window = 0;
        let mut parent: Window = 0;
        let mut children: *mut Window = std::ptr::null_mut();
        let mut nchildren: c_uint = 0;
        (api.query_tree)(
            dpy,
            w,
            &mut root_ret,
            &mut parent,
            &mut children,
            &mut nchildren,
        );
        if !children.is_null() {
            (api.free)(children as *mut c_void);
        }
        // 到根了 / 父窗口是自己（不该发生，但防一手死循环）→ 停。
        if parent == 0 || parent == root_ret || parent == w {
            break;
        }
        w = parent;
    }

    if texts.is_empty() {
        // 一个字都没读到 —— 不知道前台是什么，不猜。
        return None;
    }
    // ⚠️ 自己的窗口先判掉，别让猫对着自己的设置窗口扭头。
    if texts.iter().any(|t| is_own_window(t)) {
        return Some(false);
    }
    Some(texts.iter().any(|t| looks_like_password(t)))
}

// ============================ 对外 ============================

/// 探测期间装的错误处理器守卫。
///
/// ⚠️ **Xlib 的默认错误处理器遇到协议错误会直接 `exit(1)`** —— 整个进程没了。
///    这儿真有这个风险：我们刚从 `_NET_ACTIVE_WINDOW` 读到一个窗口号，
///    下一毫秒那个窗口就被销毁了，再去读它的属性就是 `BadWindow`；
///    桌宠会「一闪就没了」，用户只会觉得程序崩了。
///    所以探测期间换成「吞掉」的，完事把原来的装回去。
///
/// ⚠️ 装回去放在 `Drop` 里 —— `probe()` 中间有 `?` 提前返回，
///    漏一次就等于永久改掉了全局处理器。
///
/// ⚠️ 错误处理器是**进程全局**的：`input_linux` 那条 XRecord 线程在探测的几十微秒里
///    要是正好撞上协议错误，也会被一起吞掉 —— 那本来是致命错误，
///    吞掉只意味着「这次没录到」，比整个 app 退出好。
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
struct ErrorHandlerGuard {
    api: &'static Api,
    previous: Option<XErrorHandler>,
}

#[cfg(target_os = "linux")]
unsafe extern "C" fn swallow_x_error(_dpy: *mut Display, _ev: *mut c_void) -> c_int {
    0
}

#[cfg(target_os = "linux")]
impl ErrorHandlerGuard {
    fn install(api: &'static Api) -> Self {
        // SAFETY: 只是换一个全局函数指针 —— Xlib 允许随时换。
        let previous = unsafe { (api.set_error_handler)(Some(swallow_x_error)) };
        ErrorHandlerGuard { api, previous }
    }
}

#[cfg(target_os = "linux")]
impl Drop for ErrorHandlerGuard {
    fn drop(&mut self) {
        // SAFETY: 把刚才换下来的那个装回去。
        let _ = unsafe { (self.api.set_error_handler)(self.previous) };
    }
}

/// 非 Linux 上 `probe()` 一开头就返回了，守卫只是个占位。
#[cfg(not(target_os = "linux"))]
impl ErrorHandlerGuard {
    fn install(api: &'static Api) -> Self {
        ErrorHandlerGuard {
            api,
            previous: None,
        }
    }
}

/// 探测「现在光标是不是在密码框里」。
///
/// 返回 `(is_password, cursor_x)`；**`None` = 探测不了**（没 X 显示 / 缺库 /
/// 不知道前台窗口是谁），调用方应当当成「不是密码框」，别当成「是」。
///
/// ⚠️ 每次调用都 `XOpenDisplay` + `XCloseDisplay` 一条自己的连接 ——
///    不复用 `input_linux` 那条（Xlib 的连接不能跨线程）。
///    这是一次性的短连接，不订阅任何事件，开销就是几十微秒。
pub fn probe() -> Option<(bool, f64)> {
    if !has_x_display() {
        return None;
    }
    let api = api()?;
    let _guard = ErrorHandlerGuard::install(api);
    unsafe {
        let dpy = (api.open_display)(std::ptr::null());
        if dpy.is_null() {
            return None;
        }
        let root = (api.default_root_window)(dpy);
        let cursor_x = pointer_x(api, dpy, root);
        let verdict = classify_active_window(api, dpy, root);
        (api.close_display)(dpy);
        verdict.map(|is_password| (is_password, cursor_x))
    }
}

// ============================ 单测 ============================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_words_match_whatever_the_case() {
        assert!(looks_like_password("Enter your password"));
        assert!(looks_like_password("PASSWORD"));
        assert!(looks_like_password("Password"));
        assert!(looks_like_password("passwd"));
        assert!(looks_like_password("Passphrase"));
        assert!(looks_like_password("sudo password for jtar"));
        assert!(looks_like_password("输入密码"));
        assert!(looks_like_password("登录密码"));
        assert!(looks_like_password("口令"));
        assert!(looks_like_password("解锁密码"));
        assert!(looks_like_password("パスワード"));
    }

    #[test]
    fn ordinary_windows_are_not_password_fields() {
        // ⚠️ 这几条是「误报」的边界：词里带了 pass / word 的一部分，但不该中。
        assert!(!looks_like_password("Visual Studio Code"));
        assert!(!looks_like_password("Firefox"));
        assert!(!looks_like_password("word — 未命名文档"));
        assert!(!looks_like_password("compass"));
        assert!(!looks_like_password("terminal"));
        assert!(!looks_like_password(""));
    }

    #[test]
    fn our_own_windows_are_recognised() {
        assert!(is_own_window("littlething"));
        assert!(is_own_window("LittleThing"));
        assert!(is_own_window("com.littlething.cat"));
        assert!(is_own_window("小叽 · 设置"));
        assert!(!is_own_window("Firefox"));
        assert!(!is_own_window(""));
    }

    #[test]
    fn our_own_windows_win_over_the_password_words() {
        // 自己的窗口里出现「密码」字样也不能让猫扭头 ——
        // 这条是 `classify_active_window` 里「先判自己」那条顺序的契约。
        let texts = vec!["小叽 · 设置".to_string(), "密码".to_string()];
        let own = texts.iter().any(|t| is_own_window(t));
        assert!(own);
    }

    #[test]
    fn eight_bit_properties_decode_to_text() {
        assert_eq!(text_from_bytes(b"hello"), "hello");
        // 结尾带 NUL（X11 的字符串属性经常这样）。
        assert_eq!(text_from_bytes(b"hello\0"), "hello");
        assert_eq!(text_from_bytes(b"hello\0junk"), "hello");
        assert_eq!(text_from_bytes("  密码  \0".as_bytes()), "密码");
        assert_eq!(text_from_bytes(b""), "");
        // 非 UTF-8（WM_NAME 是 Latin-1）不该崩。
        assert_eq!(text_from_bytes(b"caf\xe9"), "caf\u{fffd}");
    }

    #[test]
    fn a_format_32_property_holds_one_long() {
        // `_NET_ACTIVE_WINDOW` 是 format 32，按 long 数组返回。
        let id: c_long = 0x0123_4567;
        let mut data = id.to_ne_bytes().to_vec();
        data.extend_from_slice(&[0xff; 8]); // 后面的项不该被读进去
        assert_eq!(first_window(32, &data), Some(id as Window));
        // 不是 32 位格式（8 位 / 16 位）不该被当成窗口号。
        assert_eq!(first_window(8, &data), None);
        assert_eq!(first_window(16, &data), None);
        // 长度不够也别越界读。
        assert_eq!(first_window(32, &[1, 2, 3]), None);
        assert_eq!(first_window(32, &[]), None);
    }

    #[test]
    fn no_display_means_no_guessing() {
        // 这台机器上没有 DISPLAY → probe() 必须老老实实返回 None。
        if std::env::var_os("DISPLAY").is_some() {
            return; // 碰巧有 X11，这条测不了（也不该硬断言）
        }
        assert!(!has_x_display());
        assert_eq!(probe(), None);
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn there_is_no_x11_backend_off_linux() {
        // 非 Linux 上整条路是关的（dlopen 那块被 cfg 圈掉了）——
        // 就算有 DISPLAY 也探测不了。
        assert!(api().is_none());
        assert_eq!(probe(), None);
    }
}
