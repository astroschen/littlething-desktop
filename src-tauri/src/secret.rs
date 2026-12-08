use crate::input::get_cursor_pos;
use crate::power::Foreground;

#[cfg(target_os = "linux")]
#[path = "secret_linux.rs"]
mod secret_linux;

pub struct SecretProbeResult {
    pub is_password: bool,
    pub cursor_x: f64,
}

// ==================== UIA 跳过表（Windows） ====================
//
// 保密模式每 250ms 探一次「焦点是不是密码框」。原生探测（读 `ES_PASSWORD` 样式）几乎零成本，
// 但它认不出网页里的密码框 —— 那得问 UIA，而问一次要 `CoCreateInstance` + `GetFocusedElement`，
// 是**跨进程**调用：轻则让对方掉一下帧，重则让对方的界面卡死
// （KuroCat 的 #118：Word 2010 打字时状态栏被外部 UIA 探测冻住）。
// 所以前台是下面这些进程时干脆不问 UIA —— 原生探测照常跑，零成本的那部分不受影响。

/// 焦点在这些类名的控件上 = 焦点在**网页内容**里（Chromium 内核的浏览器 / WebView、UWP 应用）。
///
/// 这类控件原生探测给不出结论（`ES_PASSWORD` 看不见 DOM 里的密码框），只有 UIA 认得 ——
/// 所以**不管前台是什么进程都不能跳**（游戏启动器里的网页登录框、Office 365 的登录弹窗都靠它）。
const WEB_FOCUS_CLASSES: &[&str] = &["Chrome_WidgetWin_1", "ApplicationFrameWindow"];

/// 名单里的进程在前台时不问 UIA（进程名小写）。
///
/// - Office：Word 2010 等版本打字时会被外部 UIA 探测冻住状态栏（KuroCat #118）。
/// - 绘画 / 剪辑 / Adobe：单线程 UI 循环，被探测时笔触会顿一下。
/// - CAD 的辅助进程。
const UIA_SKIP_EXES: &[&str] = &[
    // Office
    "winword.exe",
    "excel.exe",
    "powerpnt.exe",
    // 绘画 / 剪辑 / Adobe
    "photoshop.exe",
    "illustrator.exe",
    "clipstudiopaint.exe",
    "sai.exe",
    "sai2.exe",
    "krita.exe",
    "cubismeditor.exe",
    "afterfx.exe",
    "premiere pro.exe",
    "adobe premiere pro.exe",
    // CAD 的辅助进程
    "layout.exe",
    "accoreconsole.exe",
    "adsso.exe",
    "aclauncher.exe",
    "catstart.exe",
    "creoagent.exe",
];

/// 该不该跳过 UIA 探测（纯函数，好测）。
///
/// 顺序有讲究：**先**看焦点是不是网页内容（是 → 不跳），**再**看前台进程
/// （带反作弊的游戏 / 全屏游戏 / CAD / 名单里的 app → 跳）。
/// 认不出前台是谁（`None`）就保守一点：不跳。
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub fn should_skip_uia(fg: Option<&Foreground>, focused_class: Option<&str>) -> bool {
    if let Some(cls) = focused_class {
        if WEB_FOCUS_CLASSES
            .iter()
            .any(|c| c.eq_ignore_ascii_case(cls))
        {
            return false;
        }
    }
    let Some(fg) = fg else {
        return false;
    };
    // `blocked` = 带内核反作弊的游戏 / 反作弊程序自己；`throttle` = 全屏游戏或 CAD。
    // 窗口化的游戏启动器（steam 之类）两个都不是 —— 登录框就在里面，不能跳。
    fg.blocked
        || fg.throttle
        || UIA_SKIP_EXES
            .iter()
            .any(|exe| exe.eq_ignore_ascii_case(&fg.name))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fg(name: &str, fullscreen: bool) -> Foreground {
        crate::power::classify(name, fullscreen)
    }

    #[test]
    fn web_content_is_never_skipped() {
        for cls in WEB_FOCUS_CLASSES {
            // 就算前台是 Office / 全屏游戏，焦点在网页内容上也不能跳。
            assert!(!should_skip_uia(Some(&fg("winword.exe", false)), Some(cls)));
            assert!(!should_skip_uia(Some(&fg("cs2.exe", true)), Some(cls)));
        }
        // 类名大小写不认。
        assert!(!should_skip_uia(
            Some(&fg("winword.exe", false)),
            Some("chrome_widgetwin_1")
        ));
    }

    #[test]
    fn office_and_design_apps_are_skipped() {
        for exe in [
            "winword.exe",
            "excel.exe",
            "powerpnt.exe",
            "photoshop.exe",
            "krita.exe",
            "creoagent.exe",
        ] {
            assert!(
                should_skip_uia(Some(&fg(exe, false)), Some("OpusApp")),
                "{exe} 在前台时该跳过 UIA"
            );
        }
        // 名单外的普通程序照常问。
        assert!(!should_skip_uia(Some(&fg("notepad.exe", false)), Some("Edit")));
        assert!(!should_skip_uia(Some(&fg("chrome.exe", false)), Some("Edit")));
    }

    #[test]
    fn games_anticheat_and_cad_are_skipped_but_windowed_launchers_are_not() {
        assert!(should_skip_uia(Some(&fg("cs2.exe", true)), Some("SDL_app"))); // 全屏游戏
        assert!(should_skip_uia(
            Some(&fg("valorant.exe", false)),
            Some("UnrealWindow")
        )); // 带反作弊（哪怕没全屏）
        assert!(should_skip_uia(
            Some(&fg("acad.exe", false)),
            Some("Afx:00000000")
        )); // CAD
        // 窗口化的游戏启动器不该跳 —— 登录框就在里面。
        assert!(!should_skip_uia(Some(&fg("steam.exe", false)), Some("SDL_app")));
        // 窗口化的游戏本体也不算（没全屏）。
        assert!(!should_skip_uia(Some(&fg("minecraft.exe", false)), Some("Edit")));
    }

    #[test]
    fn unknown_foreground_is_not_skipped() {
        assert!(!should_skip_uia(None, None));
        assert!(!should_skip_uia(None, Some("Edit")));
    }
}

pub fn probe_password_field() -> Option<SecretProbeResult> {
    #[cfg(target_os = "macos")]
    {
        let cursor_x = get_cursor_pos().map(|(x, _)| x).unwrap_or(0.0);
        let is_pw = macos::is_focused_secure_field();
        return Some(SecretProbeResult {
            is_password: is_pw,
            cursor_x,
        });
    }
    #[cfg(target_os = "windows")]
    {
        let cursor_x = get_cursor_pos().map(|(x, _)| x).unwrap_or(0.0);
        let is_pw = win32::is_focused_password_field();
        return Some(SecretProbeResult {
            is_password: is_pw,
            cursor_x,
        });
    }
    // Linux：只有 X11 有办法（`secret_linux` 里说明了为什么 Wayland 只能返回 None）。
    // `secret_linux::probe()` 自己用 `XQueryPointer` 也能给出指针位置，
    // 但 `get_cursor_pos()` 优先 —— 它跟的是**正在跑的那个输入后端**（XRecord 或 evdev），
    // 两边一致的时候用它，将来后端换实现也不用改这里。
    #[cfg(target_os = "linux")]
    {
        let (is_pw, probe_x) = secret_linux::probe()?;
        let cursor_x = get_cursor_pos().map(|(x, _)| x).unwrap_or(probe_x);
        return Some(SecretProbeResult {
            is_password: is_pw,
            cursor_x,
        });
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        None
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use std::ffi::c_void;

    type CFTypeRef = *const c_void;
    type CFStringRef = *const c_void;
    type AXUIElementRef = *mut c_void;

    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn AXIsProcessTrusted() -> bool;
        fn AXUIElementCreateSystemWide() -> AXUIElementRef;
        fn AXUIElementCopyAttributeValue(
            element: AXUIElementRef,
            attribute: CFStringRef,
            value: *mut CFTypeRef,
        ) -> i32;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFRelease(cf: CFTypeRef);
        fn CFStringCreateWithCString(
            alloc: CFTypeRef,
            c_str: *const i8,
            encoding: u32,
        ) -> CFStringRef;
        fn CFStringGetCString(
            the_string: CFStringRef,
            buffer: *mut i8,
            buffer_size: isize,
            encoding: u32,
        ) -> bool;
        fn CFGetTypeID(cf: CFTypeRef) -> usize;
        fn CFStringGetTypeID() -> usize;
    }

    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

    unsafe fn cf_str(s: &[u8]) -> CFStringRef {
        CFStringCreateWithCString(std::ptr::null(), s.as_ptr() as *const i8, K_CF_STRING_ENCODING_UTF8)
    }

    unsafe fn read_ax_string(el: AXUIElementRef, attr_cstr: &[u8]) -> Option<String> {
        let attr = cf_str(attr_cstr);
        if attr.is_null() {
            return None;
        }
        let mut val: CFTypeRef = std::ptr::null();
        let err = AXUIElementCopyAttributeValue(el, attr, &mut val);
        CFRelease(attr);
        if err != 0 || val.is_null() {
            return None;
        }
        let res = if CFGetTypeID(val) == CFStringGetTypeID() {
            let mut buf = [0i8; 128];
            if CFStringGetCString(val, buf.as_mut_ptr(), buf.len() as isize, K_CF_STRING_ENCODING_UTF8) {
                let cstr = std::ffi::CStr::from_ptr(buf.as_ptr());
                cstr.to_str().ok().map(|s| s.to_string())
            } else {
                None
            }
        } else {
            None
        };
        CFRelease(val);
        res
    }

    pub fn is_focused_secure_field() -> bool {
        unsafe {
            if !AXIsProcessTrusted() {
                return false;
            }
            let sys = AXUIElementCreateSystemWide();
            if sys.is_null() {
                return false;
            }
            let attr = cf_str(b"AXFocusedUIElement\0");
            let mut focused: CFTypeRef = std::ptr::null();
            let err = AXUIElementCopyAttributeValue(sys, attr, &mut focused);
            CFRelease(attr);
            CFRelease(sys as CFTypeRef);
            if err != 0 || focused.is_null() {
                return false;
            }
            let role = read_ax_string(focused as AXUIElementRef, b"AXRole\0").unwrap_or_default();
            let subrole = read_ax_string(focused as AXUIElementRef, b"AXSubrole\0").unwrap_or_default();
            CFRelease(focused);
            role == "AXSecureTextField" || subrole == "AXSecureTextField"
        }
    }
}

#[cfg(target_os = "windows")]
mod win32 {
    use super::{should_skip_uia, WEB_FOCUS_CLASSES};
    use windows::core::VARIANT;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Accessibility::{
        CUIAutomation, IUIAutomation, UIA_IsPasswordPropertyId,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetClassNameW, GetForegroundWindow, GetGUIThreadInfo, GetWindowLongW,
        GetWindowThreadProcessId, GUITHREADINFO, GWL_STYLE,
    };

    const ES_PASSWORD: i32 = 0x0020;

    /// 当前有键盘焦点的控件：（句柄，类名）。
    /// 拿不到（没有前台窗口 / 查不到焦点 / 类名读不出来）就是 `None`。
    fn focused_control() -> Option<(HWND, String)> {
        unsafe {
            let fg = GetForegroundWindow();
            if fg.0.is_null() {
                return None;
            }
            let tid = GetWindowThreadProcessId(fg, None);
            if tid == 0 {
                return None;
            }
            let mut gti = GUITHREADINFO {
                cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
                ..Default::default()
            };
            if GetGUIThreadInfo(tid, &mut gti).is_err() || gti.hwndFocus.0.is_null() {
                return None;
            }
            let mut buf = [0u16; 64];
            let len = GetClassNameW(gti.hwndFocus, &mut buf);
            if len <= 0 {
                return None;
            }
            let cls = String::from_utf16_lossy(&buf[..len as usize]);
            Some((gti.hwndFocus, cls))
        }
    }

    /// 原生探测（零 IPC）：（结论，焦点控件的类名）。
    ///
    /// 结论 `Some(_)` = 原生探测说了算；`None` = 它给不出结论（焦点在网页内容里，
    /// 或者根本查不到焦点），该问 UIA —— 类名就是给「要不要问 UIA」做判断用的。
    fn probe_native() -> (Option<bool>, Option<String>) {
        let Some((hwnd, cls)) = focused_control() else {
            return (None, None);
        };
        if WEB_FOCUS_CLASSES
            .iter()
            .any(|c| c.eq_ignore_ascii_case(&cls))
        {
            return (None, Some(cls));
        }
        let style = unsafe { GetWindowLongW(hwnd, GWL_STYLE) };
        if cls == "Edit"
            || cls == "TEdit"
            || cls == "RICHEDIT50W"
            || cls.to_ascii_lowercase().contains("edit")
        {
            (Some((style & ES_PASSWORD) != 0), Some(cls))
        } else {
            (Some(false), Some(cls))
        }
    }

    fn probe_uia() -> bool {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let uia: Result<IUIAutomation, _> =
                CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER);
            let Ok(uia) = uia else { return false };
            let Ok(el) = uia.GetFocusedElement() else {
                return false;
            };
            let var: VARIANT = match el.GetCurrentPropertyValue(UIA_IsPasswordPropertyId) {
                Ok(v) => v,
                Err(_) => return false,
            };
            bool::try_from(&var).unwrap_or(false)
        }
    }

    pub fn is_focused_password_field() -> bool {
        let (native, focused_class) = probe_native();
        if let Some(native) = native {
            return native;
        }
        // 原生探测给不出结论 —— 该问 UIA 了，但先看看值不值得问。
        if should_skip_uia(crate::power::probe().as_ref(), focused_class.as_deref()) {
            return false;
        }
        probe_uia()
    }
}
