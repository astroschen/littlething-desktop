use serde::Serialize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InputStatus {
    pub platform: &'static str,
    pub backend: &'static str,
    pub running: bool,
    pub supported: bool,
    pub needs_permission: bool,
    pub reason: String,
    pub display_server: &'static str,
    pub want_keyboard: bool,
    pub want_mouse: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyPayload {
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub code: &'static str,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MousePayload {
    #[serde(rename = "type")]
    pub kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub button: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub x: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub y: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub local_x: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub local_y: Option<f64>,
}

pub struct InputController {
    stop_flag: Option<Arc<AtomicBool>>,
    #[cfg(target_os = "windows")]
    thread_id: Option<u32>,
    #[cfg(target_os = "macos")]
    run_loop: Option<usize>,
    want_keyboard: bool,
    want_mouse: bool,
}

impl InputController {
    pub fn new() -> Self {
        Self {
            stop_flag: None,
            #[cfg(target_os = "windows")]
            thread_id: None,
            #[cfg(target_os = "macos")]
            run_loop: None,
            want_keyboard: false,
            want_mouse: false,
        }
    }

    pub fn is_running(&self) -> bool {
        self.stop_flag
            .as_ref()
            .map(|f| !f.load(Ordering::Relaxed))
            .unwrap_or(false)
    }

    pub fn is_trusted(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            return macos::is_trusted();
        }
        #[cfg(not(target_os = "macos"))]
        {
            true
        }
    }

    pub fn status(&self) -> InputStatus {
        #[cfg(target_os = "macos")]
        {
            let trusted = macos::is_trusted();
            return InputStatus {
                platform: "darwin",
                backend: "cgeventtap",
                running: self.is_running() && trusted,
                supported: true,
                needs_permission: !trusted,
                reason: if trusted {
                    String::new()
                } else {
                    "需要「辅助功能」授权才能读取全局键鼠".to_string()
                },
                display_server: "",
                want_keyboard: self.want_keyboard,
                want_mouse: self.want_mouse,
            };
        }
        #[cfg(target_os = "windows")]
        {
            return InputStatus {
                platform: "win32",
                backend: "win32-ll-hook",
                running: self.is_running(),
                supported: true,
                needs_permission: false,
                reason: String::new(),
                display_server: "",
                want_keyboard: self.want_keyboard,
                want_mouse: self.want_mouse,
            };
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        {
            InputStatus {
                platform: std::env::consts::OS,
                backend: "none",
                running: false,
                supported: false,
                needs_permission: false,
                reason: "Unsupported platform".to_string(),
                display_server: "",
                want_keyboard: self.want_keyboard,
                want_mouse: self.want_mouse,
            }
        }
    }

    pub fn stop(&mut self) {
        if let Some(flag) = self.stop_flag.take() {
            flag.store(true, Ordering::Relaxed);
        }
        #[cfg(target_os = "windows")]
        if let Some(tid) = self.thread_id.take() {
            win32::stop_thread(tid);
        }
        #[cfg(target_os = "macos")]
        if let Some(rl) = self.run_loop.take() {
            macos::stop_run_loop(rl);
        }
        self.want_keyboard = false;
        self.want_mouse = false;
    }

    pub fn start(&mut self, app: AppHandle, want_keyboard: bool, want_mouse: bool) {
        self.stop();
        if !want_keyboard && !want_mouse {
            return;
        }
        self.want_keyboard = want_keyboard;
        self.want_mouse = want_mouse;
        let flag = Arc::new(AtomicBool::new(false));
        self.stop_flag = Some(flag.clone());

        #[cfg(target_os = "macos")]
        {
            if !macos::is_trusted() {
                self.stop_flag = None;
                self.run_loop = None;
                return;
            }
            let rl = macos::start(app, flag, want_keyboard, want_mouse);
            if rl.is_none() {
                self.stop_flag = None;
            }
            self.run_loop = rl;
        }
        #[cfg(target_os = "windows")]
        {
            let tid = win32::start(app, flag, want_keyboard, want_mouse);
            self.thread_id = tid;
        }
    }
}

pub fn get_cursor_pos() -> Option<(f64, f64)> {
    #[cfg(target_os = "macos")]
    {
        return macos::cursor_pos();
    }
    #[cfg(target_os = "windows")]
    {
        return win32::cursor_pos();
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        None
    }
}

pub fn prompt_permission_if_needed() {
    #[cfg(target_os = "macos")]
    {
        if !macos::is_trusted() {
            macos::prompt_accessibility();
        }
    }
}

pub fn open_permission_settings() {
    #[cfg(target_os = "macos")]
    {
        macos::prompt_accessibility();
        let _ = std::process::Command::new("open")
            .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")
            .spawn();
    }
}

pub fn emit_mouse_move(app: &AppHandle, x: f64, y: f64) {
    if let Some(win) = app.get_webview_window("pet") {
        let mut local_x = x;
        let mut local_y = y;
        if let (Ok(pos), Ok(scale)) = (win.outer_position(), win.scale_factor()) {
            #[cfg(target_os = "macos")]
            let (wx, wy) = (pos.x as f64 / scale, pos.y as f64 / scale);
            #[cfg(not(target_os = "macos"))]
            let (wx, wy) = (pos.x as f64 / scale, pos.y as f64 / scale);
            #[cfg(target_os = "macos")]
            {
                local_x = x - wx;
                local_y = y - wy;
            }
            #[cfg(not(target_os = "macos"))]
            {
                local_x = (x / scale) - wx;
                local_y = (y / scale) - wy;
            }
        }
        let _ = app.emit(
            "pet:global-mouse",
            MousePayload {
                kind: "mousemove",
                button: None,
                x: Some(x),
                y: Some(y),
                local_x: Some(local_x),
                local_y: Some(local_y),
            },
        );
    }
}

// ============================ macOS ============================
#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use std::collections::HashMap;
    use std::ffi::c_void;
    use std::sync::mpsc;
    use std::time::Instant;

    #[repr(C)]
    #[derive(Copy, Clone)]
    pub struct CGPoint {
        pub x: f64,
        pub y: f64,
    }

    type CFTypeRef = *const c_void;
    type CFRunLoopRef = *mut c_void;
    type CFRunLoopSourceRef = *mut c_void;
    type CFMachPortRef = *mut c_void;
    type CGEventRef = *mut c_void;
    type CGEventTapProxy = *mut c_void;

    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn AXIsProcessTrusted() -> bool;
        fn AXIsProcessTrustedWithOptions(options: CFTypeRef) -> bool;
        static kAXTrustedCheckOptionPrompt: CFTypeRef;
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGEventCreate(source: CFTypeRef) -> CGEventRef;
        fn CGEventGetLocation(event: CGEventRef) -> CGPoint;
        fn CGEventGetIntegerValueField(event: CGEventRef, field: u32) -> i64;
        fn CGEventGetFlags(event: CGEventRef) -> u64;
        fn CGEventTapCreate(
            tap: u32,
            place: u32,
            options: u32,
            events_of_interest: u64,
            callback: extern "C" fn(CGEventTapProxy, u32, CGEventRef, *mut c_void) -> CGEventRef,
            user_info: *mut c_void,
        ) -> CFMachPortRef;
        fn CGEventTapEnable(tap: CFMachPortRef, enable: bool);
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        static kCFRunLoopCommonModes: CFTypeRef;
        static kCFBooleanTrue: CFTypeRef;
        static kCFTypeDictionaryKeyCallBacks: c_void;
        static kCFTypeDictionaryValueCallBacks: c_void;
        fn CFDictionaryCreate(
            allocator: CFTypeRef,
            keys: *const CFTypeRef,
            values: *const CFTypeRef,
            num_values: isize,
            key_callbacks: *const c_void,
            value_callbacks: *const c_void,
        ) -> CFTypeRef;
        fn CFRelease(cf: CFTypeRef);
        fn CFMachPortCreateRunLoopSource(
            allocator: CFTypeRef,
            port: CFMachPortRef,
            order: isize,
        ) -> CFRunLoopSourceRef;
        fn CFRunLoopGetCurrent() -> CFRunLoopRef;
        fn CFRunLoopAddSource(rl: CFRunLoopRef, source: CFRunLoopSourceRef, mode: CFTypeRef);
        fn CFRunLoopRun();
        fn CFRunLoopStop(rl: CFRunLoopRef);
    }

    const K_CG_EVENT_KEY_CODE: u32 = 9;
    const K_CG_EVENT_LEFT_MOUSE_DOWN: u32 = 1;
    const K_CG_EVENT_LEFT_MOUSE_UP: u32 = 2;
    const K_CG_EVENT_RIGHT_MOUSE_DOWN: u32 = 3;
    const K_CG_EVENT_RIGHT_MOUSE_UP: u32 = 4;
    const K_CG_EVENT_MOUSE_MOVED: u32 = 5;
    const K_CG_EVENT_LEFT_MOUSE_DRAGGED: u32 = 6;
    const K_CG_EVENT_RIGHT_MOUSE_DRAGGED: u32 = 7;
    const K_CG_EVENT_KEY_DOWN: u32 = 10;
    const K_CG_EVENT_KEY_UP: u32 = 11;
    const K_CG_EVENT_FLAGS_CHANGED: u32 = 12;
    const K_CG_EVENT_OTHER_MOUSE_DOWN: u32 = 25;
    const K_CG_EVENT_OTHER_MOUSE_UP: u32 = 26;
    const K_CG_EVENT_OTHER_MOUSE_DRAGGED: u32 = 27;
    const K_CG_EVENT_TAP_DISABLED_BY_TIMEOUT: u32 = 0xFFFFFFFE;

    pub fn is_trusted() -> bool {
        unsafe { AXIsProcessTrusted() }
    }

    pub fn prompt_accessibility() {
        unsafe {
            let keys = [kAXTrustedCheckOptionPrompt];
            let values = [kCFBooleanTrue];
            let dict = CFDictionaryCreate(
                std::ptr::null(),
                keys.as_ptr(),
                values.as_ptr(),
                1,
                &kCFTypeDictionaryKeyCallBacks,
                &kCFTypeDictionaryValueCallBacks,
            );
            if !dict.is_null() {
                let _ = AXIsProcessTrustedWithOptions(dict);
                CFRelease(dict);
            }
        }
    }

    pub fn cursor_pos() -> Option<(f64, f64)> {
        unsafe {
            let ev = CGEventCreate(std::ptr::null());
            if ev.is_null() {
                return None;
            }
            let pt = CGEventGetLocation(ev);
            CFRelease(ev as CFTypeRef);
            Some((pt.x, pt.y))
        }
    }

    pub fn stop_run_loop(rl: usize) {
        if rl != 0 {
            unsafe {
                CFRunLoopStop(rl as CFRunLoopRef);
            }
        }
    }

    struct TapContext {
        app: AppHandle,
        stop_flag: Arc<AtomicBool>,
        want_keyboard: bool,
        want_mouse: bool,
        tap: CFMachPortRef,
        last_move: Instant,
        pressed: HashMap<&'static str, Instant>,
        last_flags: u64,
    }

    extern "C" fn tap_callback(
        _proxy: CGEventTapProxy,
        event_type: u32,
        event: CGEventRef,
        user_info: *mut c_void,
    ) -> CGEventRef {
        if user_info.is_null() {
            return event;
        }
        let ctx = unsafe { &mut *(user_info as *mut TapContext) };
        if ctx.stop_flag.load(Ordering::Relaxed) {
            return event;
        }
        if event_type == K_CG_EVENT_TAP_DISABLED_BY_TIMEOUT {
            if !ctx.tap.is_null() {
                unsafe { CGEventTapEnable(ctx.tap, true) };
            }
            return event;
        }

        match event_type {
            K_CG_EVENT_KEY_DOWN | K_CG_EVENT_KEY_UP if ctx.want_keyboard => {
                let keycode = unsafe { CGEventGetIntegerValueField(event, K_CG_EVENT_KEY_CODE) } as u16;
                if let Some(code) = mac_keycode_to_code(keycode) {
                    let is_down = event_type == K_CG_EVENT_KEY_DOWN;
                    let now = Instant::now();
                    if is_down {
                        let skip = ctx
                            .pressed
                            .get(code)
                            .map(|t| now.duration_since(*t).as_millis() < 2000)
                            .unwrap_or(false);
                        if !skip {
                            ctx.pressed.insert(code, now);
                            let _ = ctx.app.emit("pet:global-key", KeyPayload { kind: "down", code });
                        }
                    } else {
                        ctx.pressed.remove(code);
                        let _ = ctx.app.emit("pet:global-key", KeyPayload { kind: "up", code });
                    }
                }
            }
            K_CG_EVENT_FLAGS_CHANGED if ctx.want_keyboard => {
                let flags = unsafe { CGEventGetFlags(event) };
                let prev = ctx.last_flags;
                ctx.last_flags = flags;
                let checks: &[(u64, &'static str)] = &[
                    (0x0002_0000, "ShiftLeft"),
                    (0x0004_0000, "ControlLeft"),
                    (0x0008_0000, "AltLeft"),
                    (0x0010_0000, "MetaLeft"),
                ];
                for &(mask, code) in checks {
                    let was = (prev & mask) != 0;
                    let now_on = (flags & mask) != 0;
                    if was != now_on {
                        let _ = ctx.app.emit(
                            "pet:global-key",
                            KeyPayload {
                                kind: if now_on { "down" } else { "up" },
                                code,
                            },
                        );
                    }
                }
            }
            K_CG_EVENT_MOUSE_MOVED
            | K_CG_EVENT_LEFT_MOUSE_DRAGGED
            | K_CG_EVENT_RIGHT_MOUSE_DRAGGED
            | K_CG_EVENT_OTHER_MOUSE_DRAGGED
                if ctx.want_mouse =>
            {
                let now = Instant::now();
                if now.duration_since(ctx.last_move).as_millis() >= 16 {
                    ctx.last_move = now;
                    let pt = unsafe { CGEventGetLocation(event) };
                    emit_mouse_move(&ctx.app, pt.x, pt.y);
                }
            }
            K_CG_EVENT_LEFT_MOUSE_DOWN
            | K_CG_EVENT_LEFT_MOUSE_UP
            | K_CG_EVENT_RIGHT_MOUSE_DOWN
            | K_CG_EVENT_RIGHT_MOUSE_UP
            | K_CG_EVENT_OTHER_MOUSE_DOWN
            | K_CG_EVENT_OTHER_MOUSE_UP
                if ctx.want_mouse =>
            {
                let (kind, button) = match event_type {
                    K_CG_EVENT_LEFT_MOUSE_DOWN => ("mousedown", "left"),
                    K_CG_EVENT_LEFT_MOUSE_UP => ("mouseup", "left"),
                    K_CG_EVENT_RIGHT_MOUSE_DOWN => ("mousedown", "right"),
                    K_CG_EVENT_RIGHT_MOUSE_UP => ("mouseup", "right"),
                    K_CG_EVENT_OTHER_MOUSE_DOWN => ("mousedown", "middle"),
                    _ => ("mouseup", "middle"),
                };
                let _ = ctx.app.emit(
                    "pet:global-mouse",
                    MousePayload {
                        kind,
                        button: Some(button),
                        x: None,
                        y: None,
                        local_x: None,
                        local_y: None,
                    },
                );
            }
            _ => {}
        }
        event
    }

    pub fn start(
        app: AppHandle,
        stop_flag: Arc<AtomicBool>,
        want_keyboard: bool,
        want_mouse: bool,
    ) -> Option<usize> {
        let (tx, rx) = mpsc::channel::<usize>();
        std::thread::spawn(move || unsafe {
            let mut mask: u64 = 0;
            if want_keyboard {
                mask |= (1 << K_CG_EVENT_KEY_DOWN)
                    | (1 << K_CG_EVENT_KEY_UP)
                    | (1 << K_CG_EVENT_FLAGS_CHANGED);
            }
            if want_mouse {
                mask |= (1 << K_CG_EVENT_LEFT_MOUSE_DOWN)
                    | (1 << K_CG_EVENT_LEFT_MOUSE_UP)
                    | (1 << K_CG_EVENT_RIGHT_MOUSE_DOWN)
                    | (1 << K_CG_EVENT_RIGHT_MOUSE_UP)
                    | (1 << K_CG_EVENT_MOUSE_MOVED)
                    | (1 << K_CG_EVENT_LEFT_MOUSE_DRAGGED)
                    | (1 << K_CG_EVENT_RIGHT_MOUSE_DRAGGED)
                    | (1 << K_CG_EVENT_OTHER_MOUSE_DOWN)
                    | (1 << K_CG_EVENT_OTHER_MOUSE_UP)
                    | (1 << K_CG_EVENT_OTHER_MOUSE_DRAGGED);
            }

            let ctx = Box::into_raw(Box::new(TapContext {
                app,
                stop_flag,
                want_keyboard,
                want_mouse,
                tap: std::ptr::null_mut(),
                last_move: Instant::now(),
                pressed: HashMap::new(),
                last_flags: 0,
            }));

            // Use kCGSessionEventTap (1) so Accessibility permission alone suffices
            let mut tap = CGEventTapCreate(1, 0, 1, mask, tap_callback, ctx as *mut c_void);
            if tap.is_null() {
                tap = CGEventTapCreate(0, 0, 1, mask, tap_callback, ctx as *mut c_void);
            }
            crate::config::debug_log(&format!(
                "macos tap start: trusted={} tap_ok={}",
                is_trusted(),
                !tap.is_null()
            ));
            if tap.is_null() {
                (*ctx).stop_flag.store(true, Ordering::Relaxed);
                let _ = tx.send(0);
                let _ = Box::from_raw(ctx);
                return;
            }
            (*ctx).tap = tap;
            let src = CFMachPortCreateRunLoopSource(std::ptr::null(), tap, 0);
            let rl = CFRunLoopGetCurrent();
            CFRunLoopAddSource(rl, src, kCFRunLoopCommonModes);
            CGEventTapEnable(tap, true);
            let _ = tx.send(rl as usize);
            CFRunLoopRun();

            CGEventTapEnable(tap, false);
            CFRelease(src as CFTypeRef);
            CFRelease(tap as CFTypeRef);
            let _ = Box::from_raw(ctx);
        });
        rx.recv().ok().filter(|&v| v != 0)
    }

    fn mac_keycode_to_code(kc: u16) -> Option<&'static str> {
        match kc {
            0x00 => Some("KeyA"), 0x01 => Some("KeyS"), 0x02 => Some("KeyD"), 0x03 => Some("KeyF"),
            0x04 => Some("KeyH"), 0x05 => Some("KeyG"), 0x06 => Some("KeyZ"), 0x07 => Some("KeyX"),
            0x08 => Some("KeyC"), 0x09 => Some("KeyV"), 0x0B => Some("KeyB"), 0x0C => Some("KeyQ"),
            0x0D => Some("KeyW"), 0x0E => Some("KeyE"), 0x0F => Some("KeyR"), 0x10 => Some("KeyY"),
            0x11 => Some("KeyT"), 0x12 => Some("Digit1"), 0x13 => Some("Digit2"), 0x14 => Some("Digit3"),
            0x15 => Some("Digit4"), 0x16 => Some("Digit6"), 0x17 => Some("Digit5"), 0x18 => Some("Equal"),
            0x19 => Some("Digit9"), 0x1A => Some("Digit7"), 0x1B => Some("Minus"), 0x1C => Some("Digit8"),
            0x1D => Some("Digit0"), 0x1E => Some("BracketRight"), 0x1F => Some("KeyO"), 0x20 => Some("KeyU"),
            0x21 => Some("BracketLeft"), 0x22 => Some("KeyI"), 0x23 => Some("KeyP"), 0x24 => Some("Enter"),
            0x25 => Some("KeyL"), 0x26 => Some("KeyJ"), 0x27 => Some("Quote"), 0x28 => Some("KeyK"),
            0x29 => Some("Semicolon"), 0x2A => Some("Backslash"), 0x2B => Some("Comma"), 0x2C => Some("Slash"),
            0x2D => Some("KeyN"), 0x2E => Some("KeyM"), 0x2F => Some("Period"), 0x30 => Some("Tab"),
            0x31 => Some("Space"), 0x32 => Some("Backquote"), 0x33 => Some("Backspace"), 0x35 => Some("Escape"),
            0x36 => Some("MetaRight"), 0x37 => Some("MetaLeft"), 0x38 => Some("ShiftLeft"),
            0x39 => Some("CapsLock"), 0x3A => Some("AltLeft"), 0x3B => Some("ControlLeft"),
            0x3C => Some("ShiftRight"), 0x3D => Some("AltRight"), 0x3E => Some("ControlRight"),
            0x73 => Some("Home"), 0x74 => Some("PageUp"), 0x75 => Some("Delete"),
            0x77 => Some("End"), 0x79 => Some("PageDown"),
            0x7B => Some("ArrowLeft"), 0x7C => Some("ArrowRight"), 0x7D => Some("ArrowDown"), 0x7E => Some("ArrowUp"),
            0x7A => Some("F1"), 0x78 => Some("F2"), 0x63 => Some("F3"), 0x76 => Some("F4"),
            0x60 => Some("F5"), 0x61 => Some("F6"), 0x62 => Some("F7"), 0x64 => Some("F8"),
            0x65 => Some("F9"), 0x6D => Some("F10"), 0x67 => Some("F11"), 0x6F => Some("F12"),
            _ => None,
        }
    }
}

// ============================ Windows ============================
#[cfg(target_os = "windows")]
mod win32 {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::sync::mpsc;
    use std::time::Instant;
    use windows::Win32::Foundation::{LPARAM, LRESULT, POINT, WPARAM};
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, GetCursorPos, GetMessageW, PostThreadMessageW, SetWindowsHookExW,
        UnhookWindowsHookEx, HC_ACTION, KBDLLHOOKSTRUCT, MSG, MSLLHOOKSTRUCT, WH_KEYBOARD_LL,
        WH_MOUSE_LL, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN,
        WM_MBUTTONUP, WM_MOUSEMOVE, WM_QUIT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SYSKEYDOWN,
        WM_SYSKEYUP, WM_XBUTTONDOWN, WM_XBUTTONUP,
    };

    struct HookState {
        app: AppHandle,
        last_move: Instant,
        pressed: HashMap<&'static str, Instant>,
    }

    thread_local! {
        static HOOK_STATE: RefCell<Option<HookState>> = const { RefCell::new(None) };
    }

    pub fn cursor_pos() -> Option<(f64, f64)> {
        let mut pt = POINT::default();
        if unsafe { GetCursorPos(&mut pt) }.is_ok() {
            Some((pt.x as f64, pt.y as f64))
        } else {
            None
        }
    }

    pub fn stop_thread(tid: u32) {
        unsafe {
            let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
        }
    }

    unsafe extern "system" fn kb_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code == HC_ACTION as i32 {
            let kb = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
            let msg = wparam.0 as u32;
            let is_down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
            let is_up = msg == WM_KEYUP || msg == WM_SYSKEYUP;
            if (is_down || is_up) {
                if let Some(key_code) = vk_to_code(kb.vkCode, kb.scanCode, kb.flags.0) {
                    HOOK_STATE.with(|cell| {
                        if let Some(st) = cell.borrow_mut().as_mut() {
                            let now = Instant::now();
                            if is_down {
                                let skip = st
                                    .pressed
                                    .get(key_code)
                                    .map(|t| now.duration_since(*t).as_millis() < 2000)
                                    .unwrap_or(false);
                                if !skip {
                                    st.pressed.insert(key_code, now);
                                    if let Some(win) = st.app.get_webview_window("pet") {
                                        let _ = win.emit(
                                            "pet:global-key",
                                            KeyPayload {
                                                kind: "down",
                                                code: key_code,
                                            },
                                        );
                                    }
                                }
                            } else {
                                st.pressed.remove(key_code);
                                if let Some(win) = st.app.get_webview_window("pet") {
                                    let _ = win.emit(
                                        "pet:global-key",
                                        KeyPayload {
                                            kind: "up",
                                            code: key_code,
                                        },
                                    );
                                }
                            }
                        }
                    });
                }
            }
        }
        CallNextHookEx(None, code, wparam, lparam)
    }

    unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code == HC_ACTION as i32 {
            let ms = &*(lparam.0 as *const MSLLHOOKSTRUCT);
            let msg = wparam.0 as u32;
            HOOK_STATE.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    if msg == WM_MOUSEMOVE {
                        let now = Instant::now();
                        if now.duration_since(st.last_move).as_millis() >= 16 {
                            st.last_move = now;
                            emit_mouse_move(&st.app, ms.pt.x as f64, ms.pt.y as f64);
                        }
                    } else {
                        let btn = match msg {
                            WM_LBUTTONDOWN | WM_LBUTTONUP => Some("left"),
                            WM_RBUTTONDOWN | WM_RBUTTONUP => Some("right"),
                            WM_MBUTTONDOWN | WM_MBUTTONUP => Some("middle"),
                            WM_XBUTTONDOWN | WM_XBUTTONUP => {
                                let hi = (ms.mouseData >> 16) & 0xFFFF;
                                if hi == 1 {
                                    Some("extra1")
                                } else if hi == 2 {
                                    Some("extra2")
                                } else {
                                    None
                                }
                            }
                            _ => None,
                        };
                        if let Some(button) = btn {
                            let kind = if msg == WM_LBUTTONDOWN
                                || msg == WM_RBUTTONDOWN
                                || msg == WM_MBUTTONDOWN
                                || msg == WM_XBUTTONDOWN
                            {
                                "mousedown"
                            } else {
                                "mouseup"
                            };
                            if let Some(win) = st.app.get_webview_window("pet") {
                                let _ = win.emit(
                                    "pet:global-mouse",
                                    MousePayload {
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
                    }
                }
            });
        }
        CallNextHookEx(None, code, wparam, lparam)
    }

    pub fn start(
        app: AppHandle,
        stop_flag: Arc<AtomicBool>,
        want_keyboard: bool,
        want_mouse: bool,
    ) -> Option<u32> {
        let (tx, rx) = mpsc::channel::<u32>();
        std::thread::spawn(move || unsafe {
            let tid = GetCurrentThreadId();
            HOOK_STATE.with(|cell| {
                *cell.borrow_mut() = Some(HookState {
                    app,
                    last_move: Instant::now(),
                    pressed: HashMap::new(),
                });
            });
            let h_kb = if want_keyboard {
                SetWindowsHookExW(WH_KEYBOARD_LL, Some(kb_proc), None, 0).ok()
            } else {
                None
            };
            let h_ms = if want_mouse {
                SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), None, 0).ok()
            } else {
                None
            };
            let _ = tx.send(tid);
            let mut msg = MSG::default();
            while !stop_flag.load(Ordering::Relaxed) && GetMessageW(&mut msg, None, 0, 0).as_bool()
            {
            }
            if let Some(h) = h_kb {
                let _ = UnhookWindowsHookEx(h);
            }
            if let Some(h) = h_ms {
                let _ = UnhookWindowsHookEx(h);
            }
            HOOK_STATE.with(|cell| {
                *cell.borrow_mut() = None;
            });
        });
        rx.recv().ok()
    }

    fn vk_to_code(vk: u32, scan: u32, flags: u32) -> Option<&'static str> {
        let extended = (flags & 0x01) != 0;
        match vk {
            0x10 => Some(if scan == 0x36 { "ShiftRight" } else { "ShiftLeft" }),
            0x11 => Some(if extended { "ControlRight" } else { "ControlLeft" }),
            0x12 => Some(if extended { "AltRight" } else { "AltLeft" }),
            0x08 => Some("Backspace"), 0x09 => Some("Tab"), 0x0D => Some("Enter"),
            0x13 => Some("Pause"), 0x14 => Some("CapsLock"), 0x1B => Some("Escape"),
            0x20 => Some("Space"), 0x21 => Some("PageUp"), 0x22 => Some("PageDown"),
            0x23 => Some("End"), 0x24 => Some("Home"), 0x25 => Some("ArrowLeft"),
            0x26 => Some("ArrowUp"), 0x27 => Some("ArrowRight"), 0x28 => Some("ArrowDown"),
            0x2C => Some("PrintScreen"), 0x2D => Some("Insert"), 0x2E => Some("Delete"),
            0x5B => Some("MetaLeft"), 0x5C => Some("MetaRight"),
            0x90 => Some("NumLock"), 0x91 => Some("ScrollLock"),
            0xA0 => Some("ShiftLeft"), 0xA1 => Some("ShiftRight"),
            0xA2 => Some("ControlLeft"), 0xA3 => Some("ControlRight"),
            0xA4 => Some("AltLeft"), 0xA5 => Some("AltRight"),
            0xBA => Some("Semicolon"), 0xBB => Some("Equal"), 0xBC => Some("Comma"),
            0xBD => Some("Minus"), 0xBE => Some("Period"), 0xBF => Some("Slash"),
            0xC0 => Some("Backquote"), 0xDB => Some("BracketLeft"), 0xDC => Some("Backslash"),
            0xDD => Some("BracketRight"), 0xDE => Some("Quote"), 0xDF => Some("IntlBackslash"),
            0x41 => Some("KeyA"), 0x42 => Some("KeyB"), 0x43 => Some("KeyC"), 0x44 => Some("KeyD"),
            0x45 => Some("KeyE"), 0x46 => Some("KeyF"), 0x47 => Some("KeyG"), 0x48 => Some("KeyH"),
            0x49 => Some("KeyI"), 0x4A => Some("KeyJ"), 0x4B => Some("KeyK"), 0x4C => Some("KeyL"),
            0x4D => Some("KeyM"), 0x4E => Some("KeyN"), 0x4F => Some("KeyO"), 0x50 => Some("KeyP"),
            0x51 => Some("KeyQ"), 0x52 => Some("KeyR"), 0x53 => Some("KeyS"), 0x54 => Some("KeyT"),
            0x55 => Some("KeyU"), 0x56 => Some("KeyV"), 0x57 => Some("KeyW"), 0x58 => Some("KeyX"),
            0x59 => Some("KeyY"), 0x5A => Some("KeyZ"),
            0x30 => Some("Digit0"), 0x31 => Some("Digit1"), 0x32 => Some("Digit2"), 0x33 => Some("Digit3"),
            0x34 => Some("Digit4"), 0x35 => Some("Digit5"), 0x36 => Some("Digit6"), 0x37 => Some("Digit7"),
            0x38 => Some("Digit8"), 0x39 => Some("Digit9"),
            0x70 => Some("F1"), 0x71 => Some("F2"), 0x72 => Some("F3"), 0x73 => Some("F4"),
            0x74 => Some("F5"), 0x75 => Some("F6"), 0x76 => Some("F7"), 0x77 => Some("F8"),
            0x78 => Some("F9"), 0x79 => Some("F10"), 0x7A => Some("F11"), 0x7B => Some("F12"),
            _ => None,
        }
    }
}
