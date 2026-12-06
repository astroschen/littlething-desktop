use crate::input::get_cursor_pos;

#[cfg(target_os = "linux")]
#[path = "secret_linux.rs"]
mod secret_linux;

pub struct SecretProbeResult {
    pub is_password: bool,
    pub cursor_x: f64,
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
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
    };
    use windows::core::VARIANT;
    use windows::Win32::UI::Accessibility::{
        CUIAutomation, IUIAutomation, UIA_IsPasswordPropertyId,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetClassNameW, GetForegroundWindow, GetGUIThreadInfo, GetWindowLongW,
        GetWindowThreadProcessId, GUITHREADINFO, GWL_STYLE,
    };

    const ES_PASSWORD: i32 = 0x0020;

    fn probe_native() -> Option<bool> {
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
            if cls == "Chrome_WidgetWin_1" || cls == "ApplicationFrameWindow" {
                return None;
            }
            let style = GetWindowLongW(gti.hwndFocus, GWL_STYLE);
            if cls == "Edit"
                || cls == "TEdit"
                || cls == "RICHEDIT50W"
                || cls.to_ascii_lowercase().contains("edit")
            {
                Some((style & ES_PASSWORD) != 0)
            } else {
                Some(false)
            }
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
        if let Some(native) = probe_native() {
            return native;
        }
        probe_uia()
    }
}
