//! 前台探测：全屏 / 游戏 / CAD / 反作弊。
//!
//! 每秒跑一次，回答三个问题：
//!
//!   1. 前台窗口是不是**全屏**（看视频、玩游戏）→ 小猫自动退让（藏起来）；
//!   2. 前台是不是**游戏或 CAD** → 帧率自动降到 30（用户正忙着，猫别抢资源）；
//!   3. 前台是不是**带内核反作弊的游戏** → 暂停监听并隐藏（别被反作弊当成外挂）。
//!
//! ## 为什么单独一个模块
//!
//! 这三件事的共同点是「得知道**别人**在干什么」—— 桌面宠物自己看不见前台，
//! 而现有那些线程（60Hz 穿透 / 250ms 保密 / 1.2s 耳机）都只关心光标和焦点控件。
//! 探针本身很轻（一次窗口查询 + 一次进程名查询），1Hz 完全够。
//!
//! ## 拿不到就如实说不知道
//!
//! 任何一个平台探测失败（没权限、没有 X 服务器、Wayland 下没法查）都返回
//! `None` / 全 false，**上层按「不干预」处理** —— 宁可猫多待一会，也别乱藏。
//!
//! ## 纯逻辑与平台代码分开
//!
//! [`decide`] 是纯函数（上一轮状态 + 这一轮探测 + 用户的开关 → 动作），
//! 平台相关的只有 [`probe`] 和 [`alt_held`]，所以决策逻辑能在这台机器上单测。

use serde::Serialize;
use std::time::Duration;
#[cfg(target_os = "windows")]
use std::time::Instant;
#[cfg(target_os = "windows")]
use tauri::Manager;

// ==================== 数据 ====================

/// 这一轮探测到的前台情况。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Foreground {
    /// 前台进程名（不含路径；Windows 上是小写文件名，macOS 上是应用名）。
    /// 认不出 = 空串。
    pub name: String,
    /// 前台窗口铺满了整块屏幕（不是「最大化」—— 最大化还留着任务栏）。
    pub fullscreen: bool,
    /// 前台是带内核反作弊的游戏（或反作弊程序自己抢了前台）。
    pub blocked: bool,
    /// 建议降帧：游戏全屏，或前台是 CAD。
    pub throttle: bool,
}

/// 用户打开的那两个开关。
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Targets {
    /// 全屏时自动退让。
    pub fullscreen_yield: bool,
    /// 前台是反作弊游戏时自动暂停监听并隐藏。
    pub pause_on_anticheat: bool,
}

/// 这一轮该做什么。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    /// 什么都不做。
    None,
    /// 把猫藏起来。
    Hide,
    /// 把猫放回来（上一轮是我们藏的）。
    Show,
    /// 帧率降到 30。
    Throttle,
}

/// 决策：上一轮「是不是我们把猫藏起来的」+ 这一轮探测 + 开关 → 动作。
///
/// 顺序是有讲究的：
///   1. 反作弊优先于一切 —— 宁可多藏一会儿，也不能在反作弊游戏里露头；
///   2. 其次是全屏退让；
///   3. 「放回来」只在**上一轮是我们藏的**时才做 —— 用户自己用快捷键藏起来的猫，
///      我们没资格替他叫醒；
///   4. 降帧是「不藏、但省电」的那一档。
pub fn decide(prev_hidden: bool, fg: &Foreground, t: &Targets) -> Effect {
    if t.pause_on_anticheat && fg.blocked {
        return Effect::Hide;
    }
    if t.fullscreen_yield && fg.fullscreen {
        return Effect::Hide;
    }
    if prev_hidden {
        return Effect::Show;
    }
    if fg.throttle {
        return Effect::Throttle;
    }
    Effect::None
}

// ==================== 名单 ====================

/// 带内核反作弊的游戏 / 反作弊程序自己（Windows 进程名，小写）。
///
/// ⚠️ 只看**前台**是不是这些 —— 反作弊服务（vgc.exe、bedaisy.exe…）装完就常驻，
///    按「进程在不在」判的话，装了游戏的用户开机就会被我们暂停监听，冤。
const PROTECTED_GAMES: &[&str] = &[
    "valorant.exe",
    "deltaforce.exe",
    "naraka bladepoint.exe",
    "tslgame.exe", // 绝地求生
    "pubg.exe",
    "r5apex.exe", // Apex 英雄（Easy Anti-Cheat）
    "apex_legends.exe",
    "fortniteclient-win64-shipping.exe",
    "vgc.exe",
    "vgtray.exe",
    "bedaisy.exe", // BattlEye
    "easyanticheat.exe",
    "easyanticheat_launcher.exe",
    "ace-service.exe", // 腾讯 ACE
    "anticheatexpert.exe",
    "xigncode.exe",
    "gameguard.des",
    "npggnt.des",
    "mhyprot.exe", // 米哈游
    "mhyprot2.exe",
];

/// 游戏（Windows 进程名，小写）—— 只在**全屏**时才算「该降帧」。
const GAMES: &[&str] = &[
    "valorant.exe",
    "csgo.exe",
    "cs2.exe",
    "dota2.exe",
    "league of legends.exe",
    "leagueclient.exe",
    "overwatch.exe",
    "genshinimpact.exe",
    "yuanshen.exe",
    "wutheringwaves.exe",
    "starrail.exe",
    "zenlesszonezero.exe",
    "deltaforce.exe",
    "cod.exe",
    "modernwarfare.exe",
    "battlefield.exe",
    "bf2042.exe",
    "tslgame.exe",
    "pubg.exe",
    "r5apex.exe",
    "apex_legends.exe",
    "fortniteclient-win64-shipping.exe",
    "naraka bladepoint.exe",
    "gta5.exe",
    "rdr2.exe",
    "cyberpunk2077.exe",
    "eldenring.exe",
    "witcher3.exe",
    "minecraft.exe",
    "javaw.exe",
    "ffxiv_dx11.exe",
    "wow.exe",
    "dnf.exe",
    "tarisland.exe",
    "zhuxian.exe",
    "steam.exe",
];

/// CAD / 三维软件（Windows 进程名，小写）—— 这类软件不吃满 GPU 但吃满 CPU，
/// 而且用户一画就是几个钟头，猫没必要一直 60 帧陪着。
const CAD: &[&str] = &[
    "acad.exe", // AutoCAD
    "revit.exe",
    "sldworks.exe", // SOLIDWORKS
    "blender.exe",
    "bricscad.exe",
    "zwcad.exe",
    "gstarcad.exe",
    "tarch.exe", // 天正
    "3dsmax.exe",
    "maya.exe",
    "rhino.exe",
    "sketchup.exe",
    "proe.exe",
    "ugraf.exe",
    "catia.exe",
    // Linux（/proc/<pid>/comm 里没有扩展名）
    "freecad",
    "librecad",
    "openscad",
    "kicad",
    "solvespace",
];

/// macOS：应用名（大小写不敏感的「包含」匹配）。
const MAC_CAD: &[&str] = &[
    "autocad",
    "revit",
    "solidworks",
    "blender",
    "bricscad",
    "3ds max",
    "maya",
    "rhino",
    "sketchup",
    "archicad",
    "vectorworks",
];

const MAC_GAMES: &[&str] = &[
    "league of legends",
    "dota 2",
    "counter-strike",
    "minecraft",
    "world of warcraft",
    "starcraft",
    "diablo",
    "the sims",
    "civilization",
    "baldur's gate",
    "elden ring",
    "steam helper",
];

fn in_list(name: &str, list: &[&str]) -> bool {
    let lower = name.to_lowercase();
    // Linux 的 /proc/<pid>/comm 没有 .exe 后缀 —— 两种写法都认。
    list.iter()
        .any(|item| lower == *item || lower == item.trim_end_matches(".exe"))
}

fn contains_any(name: &str, list: &[&str]) -> bool {
    let lower = name.to_lowercase();
    list.iter().any(|item| lower.contains(item))
}

/// 把「进程名 + 是否全屏」归类成 [`Foreground`]（纯函数，好测）。
pub fn classify(name: &str, fullscreen: bool) -> Foreground {
    let blocked = in_list(name, PROTECTED_GAMES);
    let is_game = in_list(name, GAMES);
    let is_cad = in_list(name, CAD);
    Foreground {
        name: name.to_string(),
        fullscreen,
        blocked,
        throttle: (is_game && fullscreen) || is_cad,
    }
}

/// 前台进程是不是 CAD / 三维软件（纯函数）。
///
/// 键盘钩子自愈（`hook_guard`）和保密模式的 UIA 跳过表都用它。
pub fn is_cad(name: &str) -> bool {
    in_list(name, CAD)
}

/// 窗口矩形是不是铺满了显示器（留 2px 容差，挡住阴影 / 隐形边框）。
pub fn is_fullscreen_rect(
    win: (i32, i32, i32, i32),
    mon: (i32, i32, i32, i32),
    tolerance: i32,
) -> bool {
    let (wl, wt, wr, wb) = win;
    let (ml, mt, mr, mb) = mon;
    wr - wl > 0
        && wb - wt > 0
        && wl <= ml + tolerance
        && wt <= mt + tolerance
        && wr >= mr - tolerance
        && wb >= mb - tolerance
}

// ==================== 探测 ====================

/// 探一次前台。失败（没窗口 / 查不到 / 平台不支持）返回 `None`。
pub fn probe() -> Option<Foreground> {
    #[cfg(target_os = "windows")]
    {
        windows_impl::probe()
    }
    #[cfg(target_os = "macos")]
    {
        macos_impl::probe()
    }
    #[cfg(target_os = "linux")]
    {
        linux_impl::probe()
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        None
    }
}

/// Alt（macOS 上是 Option）现在是不是按着 —— 穿透锁定时靠它临时解锁。
pub fn alt_held() -> bool {
    #[cfg(target_os = "windows")]
    {
        windows_impl::alt_held()
    }
    #[cfg(target_os = "macos")]
    {
        macos_impl::alt_held()
    }
    #[cfg(target_os = "linux")]
    {
        linux_impl::alt_held()
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        false
    }
}

// ==================== 后台线程 ====================

/// 起一条 1Hz 的探测线程。
///
/// 线程只负责「探测 → 决策 → 通知主进程」，真正的隐藏 / 暂停 / 降帧都在
/// `crate` 里（`refresh_pet_visibility` / `set_paused`），这里不直接碰窗口。
pub fn start(app: &tauri::AppHandle) {
    let app = app.clone();
    std::thread::spawn(move || {
        let mut hidden_by_us = false;
        let mut auto_paused = false;
        let mut throttling = false;
        let mut last_report: Option<(bool, bool, bool, bool)> = None;
        #[cfg(target_os = "windows")]
        let mut rehook_guard = crate::hook_guard::CadKeyboardRehookGuard::default();
        loop {
            std::thread::sleep(Duration::from_millis(1000));
            let targets = crate::power_targets(&app);
            let fg = probe();

            // 键盘钩子自愈（Windows）：CAD 在前台时，按 `hook_guard` 的判断重装键盘钩子 ——
            // 后装的钩子排在小叽前面、不调 CallNextHookEx 的话，小叽一个键也收不到。
            #[cfg(target_os = "windows")]
            {
                if app
                    .state::<crate::AppState>()
                    .paused
                    .load(std::sync::atomic::Ordering::Relaxed)
                {
                    rehook_guard.on_paused();
                } else if crate::input::kb_hook_ready() {
                    let (pid, hwnd) = windows_impl::foreground_identity();
                    let cad = fg.as_ref().map(|f| is_cad(&f.name)).unwrap_or(false);
                    let allow_confirm = !windows_impl::foreground_is_dialog();
                    if rehook_guard.evaluate(
                        cad,
                        pid,
                        hwnd,
                        crate::input::last_typing_tick(),
                        allow_confirm,
                        Instant::now(),
                    ) {
                        crate::input::request_kb_rehook();
                    }
                }
            }

            let Some(fg) = fg else {
                continue;
            };

            // 反作弊：暂停监听并隐藏（比「只藏起来」更彻底 —— 钩子也拆掉）。
            if targets.pause_on_anticheat {
                if fg.blocked && !auto_paused {
                    auto_paused = true;
                    crate::set_paused(&app, true);
                } else if !fg.blocked && auto_paused {
                    auto_paused = false;
                    crate::set_paused(&app, false);
                }
            } else if auto_paused {
                // 用户把开关关了：别把人一直晾在暂停里。
                auto_paused = false;
                crate::set_paused(&app, false);
            }

            let effect = decide(hidden_by_us, &fg, &targets);
            match effect {
                Effect::Hide => {
                    if !hidden_by_us {
                        hidden_by_us = true;
                        crate::set_yielded(&app, true);
                    }
                }
                Effect::Show => {
                    hidden_by_us = false;
                    crate::set_yielded(&app, false);
                }
                Effect::Throttle | Effect::None => {}
            }
            let want_throttle = matches!(effect, Effect::Throttle);
            if want_throttle != throttling {
                throttling = want_throttle;
            }

            // 只在「有变化」时广播 —— 前台进程名会一直变，没必要每秒推一次。
            let report = (fg.fullscreen, fg.blocked, throttling, hidden_by_us);
            if last_report != Some(report) {
                last_report = Some(report);
                crate::debug_log(&format!(
                    "power: fg={} fullscreen={} blocked={} throttle={} hidden={}",
                    fg.name, fg.fullscreen, fg.blocked, throttling, hidden_by_us
                ));
                let _ = tauri::Emitter::emit(
                    &app,
                    "pet:power",
                    serde_json::json!({
                        "name": fg.name,
                        "fullscreen": fg.fullscreen,
                        "blocked": fg.blocked,
                        "throttle": throttling,
                        "hidden": hidden_by_us,
                    }),
                );
            }
        }
    });
}

// ==================== Windows ====================

#[cfg(target_os = "windows")]
mod windows_impl {
    use super::{classify, is_fullscreen_rect, Foreground};
    use windows::Win32::Foundation::{CloseHandle, HWND};
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    };
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_MENU};
    use windows::Win32::UI::Shell::{
        SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetClassNameW, GetForegroundWindow, GetWindowRect, GetWindowThreadProcessId,
    };

    fn process_name(pid: u32) -> Option<String> {
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
            let mut buf = [0u16; 520];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(
                handle,
                Default::default(),
                windows::core::PWSTR(buf.as_mut_ptr()),
                &mut len,
            );
            let _ = CloseHandle(handle);
            ok.ok()?;
            let path = String::from_utf16_lossy(&buf[..len as usize]);
            let name = path.rsplit(['\\', '/']).next().unwrap_or("").to_string();
            if name.is_empty() {
                None
            } else {
                Some(name.to_lowercase())
            }
        }
    }

    pub fn probe() -> Option<Foreground> {
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd == HWND::default() {
                return None;
            }
            let mut pid = 0u32;
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
            // 我们自己的窗口永远不算 —— 演示窗口开全屏了也不该把桌宠藏起来。
            if pid == 0 || pid == std::process::id() {
                return None;
            }
            let name = process_name(pid).unwrap_or_default();

            let mut rc = windows::Win32::Foundation::RECT::default();
            let _ = GetWindowRect(hwnd, &mut rc);
            let mut fullscreen = false;
            let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(hmon, &mut mi).as_bool() {
                fullscreen = is_fullscreen_rect(
                    (rc.left, rc.top, rc.right, rc.bottom),
                    (
                        mi.rcMonitor.left,
                        mi.rcMonitor.top,
                        mi.rcMonitor.right,
                        mi.rcMonitor.bottom,
                    ),
                    2,
                );
            }
            // 独占全屏（老式 D3D 全屏）窗口矩形可能查不准，问一下系统。
            if !fullscreen {
                // windows 0.58 里这个函数直接返回状态值，没有出参。
                if let Ok(state) = SHQueryUserNotificationState() {
                    if state == QUNS_RUNNING_D3D_FULL_SCREEN {
                        fullscreen = true;
                    }
                }
            }
            Some(classify(&name, fullscreen))
        }
    }

    pub fn alt_held() -> bool {
        // 两个 Alt 键都是 VK_MENU；最高位 = 现在按着。
        unsafe { (GetAsyncKeyState(VK_MENU.0 as i32) as u16) & 0x8000 != 0 }
    }

    /// 前台窗口的（进程 id，窗口句柄）。没有前台窗口 = (0, 0)。
    pub fn foreground_identity() -> (u32, isize) {
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd == HWND::default() {
                return (0, 0);
            }
            let mut pid = 0u32;
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
            (pid, hwnd.0 as isize)
        }
    }

    /// 前台窗口是不是 Win32 标准对话框（`#32770`：打开 / 保存 / 提示框）。
    pub fn foreground_is_dialog() -> bool {
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd == HWND::default() {
                return false;
            }
            let mut buf = [0u16; 32];
            let len = GetClassNameW(hwnd, &mut buf);
            len > 0 && String::from_utf16_lossy(&buf[..len as usize]) == "#32770"
        }
    }
}

// ==================== macOS ====================

#[cfg(target_os = "macos")]
mod macos_impl {
    use super::{contains_any, Foreground, MAC_CAD, MAC_GAMES};
    use std::ffi::{c_char, c_int, c_long, c_void};

    type CFTypeRef = *const c_void;
    type CFArrayRef = *const c_void;
    type CFDictionaryRef = *const c_void;
    type CFStringRef = *const c_void;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct CGPoint {
        x: f64,
        y: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct CGSize {
        width: f64,
        height: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct CGRect {
        origin: CGPoint,
        size: CGSize,
    }

    const K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY: u32 = 1;
    const K_CG_WINDOW_LIST_EXCLUDE_DESKTOP_ELEMENTS: u32 = 4;
    const K_CG_NULL_WINDOW_ID: u32 = 0;
    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
    const K_CF_NUMBER_DOUBLE_TYPE: u32 = 13;
    const K_CG_HID_EVENT_TAP: u32 = 0;
    const K_VK_OPTION: u16 = 58;

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGWindowListCopyWindowInfo(option: u32, relative_to: u32) -> CFArrayRef;
        fn CGDisplayBounds(display: u32) -> CGRect;
        fn CGMainDisplayID() -> u32;
        fn CGEventSourceKeyState(state_id: u32, key: u16) -> bool;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFRelease(cf: CFTypeRef);
        fn CFArrayGetCount(array: CFArrayRef) -> c_long;
        fn CFArrayGetValueAtIndex(array: CFArrayRef, idx: c_long) -> *const c_void;
        fn CFDictionaryGetValue(dict: CFDictionaryRef, key: CFStringRef) -> *const c_void;
        fn CFNumberGetValue(number: *const c_void, the_type: u32, value: *mut c_void) -> bool;
        fn CFStringGetCString(
            string: CFStringRef,
            buffer: *mut c_char,
            size: c_long,
            encoding: u32,
        ) -> bool;
        fn CFStringCreateWithBytes(
            alloc: *const c_void,
            bytes: *const u8,
            len: c_long,
            encoding: u32,
            is_external: bool,
        ) -> CFStringRef;
    }

    unsafe fn cf_str(s: &str) -> CFStringRef {
        CFStringCreateWithBytes(
            std::ptr::null(),
            s.as_ptr(),
            s.len() as c_long,
            K_CF_STRING_ENCODING_UTF8,
            false,
        )
    }

    unsafe fn dict_string(dict: CFDictionaryRef, key: &str) -> Option<String> {
        let k = cf_str(key);
        if k.is_null() {
            return None;
        }
        let v = CFDictionaryGetValue(dict, k);
        CFRelease(k);
        if v.is_null() {
            return None;
        }
        let mut buf = [0 as c_char; 256];
        if CFStringGetCString(v, buf.as_mut_ptr(), buf.len() as c_long, K_CF_STRING_ENCODING_UTF8) {
            Some(
                std::ffi::CStr::from_ptr(buf.as_ptr())
                    .to_string_lossy()
                    .into_owned(),
            )
        } else {
            None
        }
    }

    unsafe fn dict_i64(dict: CFDictionaryRef, key: &str) -> Option<i64> {
        let k = cf_str(key);
        if k.is_null() {
            return None;
        }
        let v = CFDictionaryGetValue(dict, k);
        CFRelease(k);
        if v.is_null() {
            return None;
        }
        let mut out = 0f64;
        if CFNumberGetValue(v, K_CF_NUMBER_DOUBLE_TYPE, &mut out as *mut f64 as *mut c_void) {
            Some(out as i64)
        } else {
            None
        }
    }

    unsafe fn dict_rect(dict: CFDictionaryRef, key: &str) -> Option<CGRect> {
        let k = cf_str(key);
        if k.is_null() {
            return None;
        }
        let v = CFDictionaryGetValue(dict, k);
        CFRelease(k);
        if v.is_null() {
            return None;
        }
        let x = dict_i64(v, "X")? as f64;
        let y = dict_i64(v, "Y")? as f64;
        let w = dict_i64(v, "Width")? as f64;
        let h = dict_i64(v, "Height")? as f64;
        Some(CGRect {
            origin: CGPoint { x, y },
            size: CGSize { width: w, height: h },
        })
    }

    pub fn probe() -> Option<Foreground> {
        unsafe {
            let list = CGWindowListCopyWindowInfo(
                K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY | K_CG_WINDOW_LIST_EXCLUDE_DESKTOP_ELEMENTS,
                K_CG_NULL_WINDOW_ID,
            );
            if list.is_null() {
                return None;
            }
            let me = std::process::id() as i64;
            let count = CFArrayGetCount(list);
            let mut found: Option<(String, CGRect)> = None;
            let mut i = 0;
            while i < count {
                let dict = CFArrayGetValueAtIndex(list, i) as CFDictionaryRef;
                i += 1;
                if dict.is_null() {
                    continue;
                }
                // 只看普通层（layer 0）—— 菜单栏、Dock、我们的置顶猫都在别的层。
                if dict_i64(dict, "kCGWindowLayer").unwrap_or(-1) != 0 {
                    continue;
                }
                if dict_i64(dict, "kCGWindowOwnerPID").unwrap_or(0) == me {
                    continue;
                }
                let Some(bounds) = dict_rect(dict, "kCGWindowBounds") else {
                    continue;
                };
                if bounds.size.width <= 0.0 || bounds.size.height <= 0.0 {
                    continue;
                }
                let name = dict_string(dict, "kCGWindowOwnerName").unwrap_or_default();
                found = Some((name, bounds));
                break;
            }
            CFRelease(list);
            let (name, bounds) = found?;

            let screen = CGDisplayBounds(CGMainDisplayID());
            let tolerance = 2.0;
            let fullscreen = bounds.size.width > 0.0
                && bounds.origin.x <= screen.origin.x + tolerance
                && bounds.origin.y <= screen.origin.y + tolerance
                && bounds.origin.x + bounds.size.width
                    >= screen.origin.x + screen.size.width - tolerance
                && bounds.origin.y + bounds.size.height
                    >= screen.origin.y + screen.size.height - tolerance;

            let is_cad = contains_any(&name, MAC_CAD);
            let is_game = contains_any(&name, MAC_GAMES);
            Some(Foreground {
                name,
                fullscreen,
                // macOS 上没有带内核反作弊的 FPS —— 这条永远不触发。
                blocked: false,
                throttle: (is_game && fullscreen) || is_cad,
            })
        }
    }

    pub fn alt_held() -> bool {
        unsafe { CGEventSourceKeyState(K_CG_HID_EVENT_TAP, K_VK_OPTION) }
    }
}

// ==================== Linux ====================

#[cfg(target_os = "linux")]
mod linux_impl {
    use super::{classify, Foreground};
    use std::ffi::{c_char, c_int, c_long, c_uchar, c_uint, c_ulong, c_void};
    use std::sync::OnceLock;

    type Display = c_void;
    type XOpenDisplayFn = unsafe extern "C" fn(*const c_char) -> *mut Display;
    type XCloseDisplayFn = unsafe extern "C" fn(*mut Display) -> c_int;
    type XDefaultRootWindowFn = unsafe extern "C" fn(*mut Display) -> c_ulong;
    type XInternAtomFn = unsafe extern "C" fn(*mut Display, *const c_char, c_int) -> c_ulong;
    type XFreeFn = unsafe extern "C" fn(*mut c_void) -> c_int;
    type XQueryPointerFn = unsafe extern "C" fn(
        *mut Display,
        c_ulong,
        *mut c_ulong,
        *mut c_ulong,
        *mut c_int,
        *mut c_int,
        *mut c_int,
        *mut c_int,
        *mut c_uint,
    ) -> c_int;
    type XGetWindowPropertyFn = unsafe extern "C" fn(
        *mut Display,
        c_ulong,
        c_ulong,
        c_long,
        c_long,
        c_int,
        c_ulong,
        *mut c_ulong,
        *mut c_int,
        *mut c_ulong,
        *mut c_ulong,
        *mut *mut c_uchar,
    ) -> c_int;

    struct Api {
        open: XOpenDisplayFn,
        close: XCloseDisplayFn,
        root: XDefaultRootWindowFn,
        atom: XInternAtomFn,
        free: XFreeFn,
        query_pointer: XQueryPointerFn,
        get_prop: XGetWindowPropertyFn,
    }

    static API: OnceLock<Option<Api>> = OnceLock::new();

    fn api() -> Option<&'static Api> {
        API.get_or_init(|| unsafe {
            let handle = libc_dlopen(b"libX11.so.6\0".as_ptr());
            if handle.is_null() {
                return None;
            }
            macro_rules! sym {
                ($name:literal, $ty:ty) => {{
                    let p = libc_dlsym(handle, concat!($name, "\0").as_ptr() as *const c_char);
                    if p.is_null() {
                        return None;
                    }
                    std::mem::transmute::<*mut c_void, $ty>(p)
                }};
            }
            Some(Api {
                open: sym!("XOpenDisplay", XOpenDisplayFn),
                close: sym!("XCloseDisplay", XCloseDisplayFn),
                root: sym!("XDefaultRootWindow", XDefaultRootWindowFn),
                atom: sym!("XInternAtom", XInternAtomFn),
                free: sym!("XFree", XFreeFn),
                query_pointer: sym!("XQueryPointer", XQueryPointerFn),
                get_prop: sym!("XGetWindowProperty", XGetWindowPropertyFn),
            })
        })
        .as_ref()
    }

    // 不引入 libc crate —— 就用这两个符号（libdl 在 glibc 2.34+ 已并进 libc 本身）。
    extern "C" {
        #[link_name = "dlopen"]
        fn libc_dlopen(filename: *const u8) -> *mut c_void;
        #[link_name = "dlsym"]
        fn libc_dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    }

    const XA_CARDINAL: c_ulong = 6;
    const XA_WINDOW: c_ulong = 33;
    const XA_ATOM: c_ulong = 4;
    const MOD1_MASK: c_uint = 8; // Alt

    struct Prop {
        actual_type: c_ulong,
        format: c_int,
        items: Vec<c_long>,
    }

    unsafe fn window_prop(
        api: &Api,
        dpy: *mut Display,
        win: c_ulong,
        name: &std::ffi::CStr,
    ) -> Option<Prop> {
        let atom = (api.atom)(dpy, name.as_ptr(), 0);
        let mut actual_type: c_ulong = 0;
        let mut format: c_int = 0;
        let mut nitems: c_ulong = 0;
        let mut after: c_ulong = 0;
        let mut data: *mut c_uchar = std::ptr::null_mut();
        let rc = (api.get_prop)(
            dpy,
            win,
            atom,
            0,
            4096,
            0,
            0, // AnyPropertyType
            &mut actual_type,
            &mut format,
            &mut nitems,
            &mut after,
            &mut data,
        );
        if rc != 0 || data.is_null() {
            if !data.is_null() {
                (api.free)(data as *mut c_void);
            }
            return None;
        }
        let mut items = Vec::new();
        if format == 32 {
            let slice = std::slice::from_raw_parts(data as *const c_long, nitems as usize);
            items.extend_from_slice(slice);
        }
        (api.free)(data as *mut c_void);
        Some(Prop {
            actual_type,
            format,
            items,
        })
    }

    pub fn probe() -> Option<Foreground> {
        let api = api()?;
        unsafe {
            let dpy = (api.open)(std::ptr::null());
            if dpy.is_null() {
                // Wayland 会话下多半没有 X 服务器 —— 如实说不知道。
                return None;
            }
            let root = (api.root)(dpy);
            let active = window_prop(api, dpy, root, c"_NET_ACTIVE_WINDOW");
            // X11 的属性值按 long 读出来（x86_64 上是 i64），窗口号却是无符号的 XID。
            let win: c_ulong = match active {
                Some(p) if p.actual_type == XA_WINDOW && p.format == 32 => {
                    p.items.first().copied().unwrap_or(0) as c_ulong
                }
                _ => 0,
            };
            let mut name = String::new();
            let mut fullscreen = false;
            if win != 0 {
                if let Some(pid) = window_prop(api, dpy, win, c"_NET_WM_PID") {
                    if pid.actual_type == XA_CARDINAL && pid.format == 32 {
                        let pid = pid.items.first().copied().unwrap_or(0) as u32;
                        if pid == std::process::id() {
                            (api.close)(dpy);
                            return None; // 我们自己的窗口
                        }
                        if let Ok(comm) = std::fs::read_to_string(format!("/proc/{}/comm", pid)) {
                            name = comm.trim().to_string();
                        }
                    }
                }
                if let Some(states) = window_prop(api, dpy, win, c"_NET_WM_STATE") {
                    if states.actual_type == XA_ATOM && states.format == 32 {
                        let want = (api.atom)(dpy, c"_NET_WM_STATE_FULLSCREEN".as_ptr(), 0);
                        fullscreen = states.items.iter().any(|a| *a as c_ulong == want);
                    }
                }
            }
            (api.close)(dpy);
            Some(classify(&name, fullscreen))
        }
    }

    pub fn alt_held() -> bool {
        let Some(api) = api() else { return false };
        unsafe {
            let dpy = (api.open)(std::ptr::null());
            if dpy.is_null() {
                return false;
            }
            let root = (api.root)(dpy);
            let (mut r, mut c): (c_ulong, c_ulong) = (0, 0);
            let (mut rx, mut ry, mut wx, mut wy): (c_int, c_int, c_int, c_int) = (0, 0, 0, 0);
            let mut mask: c_uint = 0;
            let ok = (api.query_pointer)(
                dpy, root, &mut r, &mut c, &mut rx, &mut ry, &mut wx, &mut wy, &mut mask,
            );
            (api.close)(dpy);
            ok != 0 && mask & MOD1_MASK != 0
        }
    }
}

// ==================== 测试 ====================

#[cfg(test)]
mod tests {
    use super::*;

    fn t(yield_on: bool, anti: bool) -> Targets {
        Targets {
            fullscreen_yield: yield_on,
            pause_on_anticheat: anti,
        }
    }

    #[test]
    fn fullscreen_hides_only_when_the_switch_is_on() {
        let fg = Foreground {
            name: "vlc.exe".into(),
            fullscreen: true,
            ..Default::default()
        };
        assert_eq!(decide(false, &fg, &t(true, false)), Effect::Hide);
        assert_eq!(decide(false, &fg, &t(false, false)), Effect::None);
    }

    #[test]
    fn leaving_fullscreen_brings_the_cat_back_only_if_we_hid_it() {
        let fg = Foreground::default();
        assert_eq!(decide(true, &fg, &t(true, false)), Effect::Show);
        assert_eq!(decide(false, &fg, &t(true, false)), Effect::None);
    }

    #[test]
    fn anti_cheat_wins_over_everything() {
        let fg = Foreground {
            name: "valorant.exe".into(),
            fullscreen: false,
            blocked: true,
            ..Default::default()
        };
        // 即使没开全屏退让，反作弊开关也会把它藏起来……
        assert_eq!(decide(true, &fg, &t(false, true)), Effect::Hide);
        // ……而且优先级高于「放回来」。
        assert_eq!(decide(false, &fg, &t(true, true)), Effect::Hide);
        // 开关关着就什么都不做。
        assert_eq!(decide(false, &fg, &t(true, false)), Effect::None);
    }

    #[test]
    fn games_throttle_only_when_fullscreen_and_cad_always() {
        let game = classify("cs2.exe", false);
        assert!(!game.throttle);
        assert!(!game.blocked);
        let game_fs = classify("CS2.EXE", true);
        assert!(game_fs.throttle);
        let cad = classify("acad.exe", false);
        assert!(cad.throttle);
        assert_eq!(decide(false, &cad, &t(false, false)), Effect::Throttle);
        assert_eq!(decide(false, &game, &t(false, false)), Effect::None);
    }

    #[test]
    fn anti_cheat_names_are_recognised() {
        assert!(classify("Valorant.exe", true).blocked);
        assert!(classify("vgc.exe", false).blocked);
        assert!(classify("bedaisy.exe", false).blocked);
        // 反作弊没开的时候，名单本身不触发任何东西。
        assert!(!classify("notepad.exe", true).blocked);
    }

    #[test]
    fn fullscreen_rect_needs_to_cover_the_whole_monitor() {
        let mon = (0, 0, 1920, 1080);
        assert!(is_fullscreen_rect((0, 0, 1920, 1080), mon, 2));
        // 最大化：下面留着任务栏（40px）→ 不算全屏。
        assert!(!is_fullscreen_rect((0, 0, 1920, 1040), mon, 2));
        // 窗口比屏幕小一圈 → 不算。
        assert!(!is_fullscreen_rect((100, 100, 1800, 1000), mon, 2));
        // 带隐形边框的窗口会超出屏幕一点点 → 仍然算全屏。
        assert!(is_fullscreen_rect((-8, -8, 1928, 1088), mon, 2));
        // 空的矩形不算。
        assert!(!is_fullscreen_rect((10, 10, 10, 10), mon, 2));
    }
}
