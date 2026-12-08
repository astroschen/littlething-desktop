use serde::Serialize;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;
use tauri::{AppHandle, Emitter, Manager};

use crate::hotkey::{HotkeySet, Shared};
// `Action` 只有那几个有全局键盘流的平台用得到（Windows / macOS / Linux-X11）——
// 别的平台留着会报「未使用的 import」。
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
use crate::hotkey::Action;
// `Modifiers` 是「修饰键状态」那套结构 —— Windows 那边自己跟踪，
// macOS 那边从事件自带的 flags 里换算，Linux 那边也从事件里换算，三边都要用。
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
use crate::hotkey::Modifiers;

// Linux 的全局键鼠（X11 / XRecord）—— 单独一个文件，那边全是 X11 的细节。
#[cfg(target_os = "linux")]
#[path = "input_linux.rs"]
mod linux;
#[cfg(target_os = "linux")]
#[path = "input_evdev.rs"]
mod evdev;

/// 触发一个快捷键动作。
///
/// ⚠️ **必须丢给一条短命线程去做**，不能在 hook / tap 回调里直接做：
///   - Windows 的低级键盘钩子有超时（LowLevelHooksTimeout，默认 300ms），
///     回调里干慢活会被系统直接摘掉钩子；
///   - macOS 的 tap 同理，超时会被系统禁用（`kCGEventTapDisabledByTimeout`）；
///   - 「打开设置窗口」要建 WebView2 —— 那玩意儿更慢。
///
/// 所以回调里只负责**判定**，动作交给别的线程。
///
/// ⚠️ 只有有全局键盘流的平台用得上（Windows / macOS / Linux-X11）——
///    别的平台编译不到这个函数。
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn run_hotkey(app: &AppHandle, action: Action) {
    // ⚠️ 设置窗口开着而且有焦点的时候**不触发**。
    //
    //    那两个快捷键框就在设置窗口里，用户很可能正在敲
    //    「Ctrl+Alt+S」来试 —— 敲到最后一个字母就把设置窗口弹一遍、
    //    或者把猫藏起来，看着像出 bug。
    //
    //    判定放在**匹配成功之后**：只有真按中了才问一次焦点，
    //    不是每个按键都问。
    if let Some(win) = app.get_webview_window("settings") {
        if win.is_focused().unwrap_or(false) {
            return;
        }
    }
    let app = app.clone();
    std::thread::spawn(move || match action {
        Action::OpenSettings => crate::create_settings_window(&app),
        Action::TogglePet => crate::toggle_pet(&app),
        Action::TogglePause => crate::toggle_pause(&app),
    });
}

// ---- 键盘钩子自愈（Windows）：给 `power.rs` 的三个入口 ----
// 状态机在 `hook_guard`，拆装钩子的动作在下面的 `win32` 模块里。

/// 键盘钩子现在装没装好。
#[cfg(target_os = "windows")]
pub fn kb_hook_ready() -> bool {
    win32::kb_hook_ready()
}

/// 「收到过几个打字键」的计数（0 = 从没收到过）。
#[cfg(target_os = "windows")]
pub fn last_typing_tick() -> u32 {
    win32::last_typing_tick()
}

/// 请钩子线程把键盘钩子拆掉再装一遍（回到钩子链的最前面）。
#[cfg(target_os = "windows")]
pub fn request_kb_rehook() {
    win32::request_kb_rehook()
}

/// 后端收到的事件计数。
///
/// 用来分辨两种完全不同的故障：
///   - 计数全是 0 → 钩子压根没起来（没授权 / 建 tap 失败）；
///   - 只有 mouse 在涨 → 钩子起来了，是**键盘那一路**被系统拦了
///     （macOS 上就是「输入监控」没授权）。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InputStats {
    pub key: u64,
    pub mouse: u64,
}

/// 平台能力探测结果。
///
/// ⚠️ **字段名和形状是前端契约的一部分** ——
///    前端 settings.js 的 inputStatusState() 读的是 `st.capability.xxx`，
///    形状对不上时它读到 undefined，于是「需要授权」「后端启动失败」
///    这些提示**一个都不会显示** —— 用户根本不知道自己少了什么权限。
///    （这套形状最早是从 Electron 版主进程抄过来的，源码在 git 历史 `beb7d22`。）
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InputCapability {
    pub platform: String,
    pub backend: String,
    pub supported: bool,
    pub reason: String,
    pub needs_permission: bool,
    pub display_server: String,
    /// 要哪一种系统授权才管用。
    ///
    ///   "inputMonitoring" → macOS「输入监控」（监听键盘事件要它）
    ///   "accessibility"   → macOS「辅助功能」（读别的 app 的 UI / 改事件）
    ///
    /// 前端拿它决定提示文案 —— 两个壳子对权限的叫法不一样，
    /// 写死一句话会有一半是错的。
    #[serde(skip_serializing_if = "String::is_empty")]
    pub permission: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InputStatus {
    pub running: bool,
    pub backend: String,
    pub last_error: String,
    pub degraded: bool,
    pub want_keyboard: bool,
    pub want_mouse: bool,
    pub stats: InputStats,
    pub capability: InputCapability,
}

impl InputStatus {
    /// 只比较「会影响用户可见提示」的那部分（统计数字每次按键都在涨，不算）。
    pub fn same_hint(&self, other: &InputStatus) -> bool {
        self.running == other.running
            && self.degraded == other.degraded
            && self.last_error == other.last_error
            && self.capability.needs_permission == other.capability.needs_permission
            && self.capability.reason == other.capability.reason
            // ⚠️ `permission` 也要比 —— 它一变，设置页显示的文案就换一套
            //    （「输入监控」↔「辅助功能」），不推的话前端还拿着旧的。
            && self.capability.permission == other.capability.permission
    }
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
    /// 出错时的**机器可读代号**（不是给人看的句子）。
    ///
    /// ⚠️ 别在这里写中文 —— 这个字段会被前端原样显示出来，
    ///    英文界面下就是一段看不懂的中文。
    ///    代号 → 文案的映射放在 frontend/settings.js 的 i18n 表里。
    last_error: String,
    /// 键盘那一路是不是被系统挡住了？
    ///
    /// macOS 上「建 tap 时键盘那一半被拒、退回去只装鼠标」就会置位。
    /// 不置位的话状态会显示「一切正常」，而键盘其实还是死的 ——
    /// 正是这个 bug 最坑的地方。
    keyboard_blocked: bool,
    /// 键盘那一半没装上，是因为**缺哪个授权**？（机器可读代号）
    ///
    /// 空 = 不是授权问题（或者还没查出来）。
    /// 有值 = `needInputMonitoring`（缺「输入监控」）或
    /// `needAccessibilityForKeyboard`（缺「辅助功能」，tap 建不起来）。
    /// 有了它，设置页能直接告诉用户「去开哪个开关」，
    /// 而不是笼统地说一句「键盘被挡住了」。
    keyboard_blocked_reason: String,
    /// 这次 hook 是什么时候起来的（用来给「热机时间」留个底）。
    started_at: Option<Instant>,
    stats_key: Arc<AtomicU64>,
    stats_mouse: Arc<AtomicU64>,
    /// 「输入监控」是**这次运行中途**才拿到授权的吗？
    ///
    /// macOS 上有个坑：授权是运行途中才加上的话，光重建 tap 不一定够 ——
    /// 系统可能要求把 app 重启一遍才把键盘事件放行。
    /// 记下授权的时刻，就能把「授权了但还是收不到键」和
    /// 「启动之前就授过权的（正常的）」区分开：
    /// 只有前者才值得提示用户「重启一次试试」。
    granted_at: Option<Instant>,
    /// 上次推给前端的状态。用来判断「影响提示的那部分」有没有变。
    last_status: Option<InputStatus>,
    /// 当前生效的全局快捷键。
    ///
    /// ⚠️ 用 `Shared`（内部是 `Arc<Mutex<…>>`）而不是每次去读配置：
    ///   输入线程判组合键时不能去锁 `AppState.config` ——
    ///   那是主线程的锁，锁竞争会把输入线程卡住。
    ///   用户改了快捷键时调 `set_hotkeys` 换内容即可，**不用重启 hook**。
    hotkeys: Shared,
    /// macOS：每块键盘的修饰键重映射（共享给 tap 线程，不用重启 tap）。
    #[cfg(target_os = "macos")]
    remap: Arc<std::sync::Mutex<crate::mac_remap::Mapper>>,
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
            last_error: String::new(),
            keyboard_blocked: false,
            keyboard_blocked_reason: String::new(),
            started_at: None,
            stats_key: Arc::new(AtomicU64::new(0)),
            stats_mouse: Arc::new(AtomicU64::new(0)),
            granted_at: None,
            last_status: None,
            hotkeys: Shared::new(HotkeySet::from_config(
                crate::hotkey::DEFAULT_OPEN_SETTINGS,
                crate::hotkey::DEFAULT_TOGGLE_PET,
                crate::hotkey::DEFAULT_TOGGLE_PAUSE,
            )),
            #[cfg(target_os = "macos")]
            remap: Arc::new(std::sync::Mutex::new(crate::mac_remap::Mapper::new())),
        }
    }

    /// 换掉 macOS 的修饰键重映射规则（用户改了设置时调）。
    ///
    /// 不用重启 tap —— 回调每次都读这份共享状态。规则一变就把「按着哪些键」
    /// 清空：旧规则下按着的键在新规则下算哪颗已经说不清了。
    #[cfg(target_os = "macos")]
    pub fn set_remap(&mut self, rules: Vec<crate::config::RemapRule>) {
        if let Ok(mut m) = self.remap.lock() {
            m.reset();
            m.set_rules(rules);
        }
    }

    /// 换掉生效的全局快捷键（用户改了设置时调）。
    ///
    /// 不用重启 hook —— 输入线程每次判键都读的是这份共享状态。
    pub fn set_hotkeys(&mut self, set: HotkeySet) {
        self.hotkeys.replace(set);
    }

    /// 「输入监控」刚刚才拿到授权（运行中途翻的）。
    ///
    /// 由 main.rs 那个 250ms 的循环在发现「上一拍没权限、这一拍有了」时调用。
    pub fn note_permission_granted(&mut self) {
        if self.granted_at.is_none() {
            self.granted_at = Some(Instant::now());
        }
    }

    pub fn is_running(&self) -> bool {
        self.stop_flag
            .as_ref()
            .map(|f| !f.load(Ordering::Relaxed))
            .unwrap_or(false)
    }

    /// 后端「有可能」正常工作吗？
    ///
    /// macOS 上这指的是「输入监控」授权（监听键盘事件要它）。
    /// 拿不到也不拦着建 tap —— 鼠标事件不需要任何授权，
    /// 总不能让一个键盘权限把鼠标跟随一起拖下水。
    pub fn has_permission(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            return macos::can_listen();
        }
        #[cfg(not(target_os = "macos"))]
        {
            true
        }
    }

    /// 光标位置要不要靠轮询拿？（main.rs 的 16ms 那个循环）
    ///
    /// - **macOS：永远要。**
    ///   光标位置用 `CGEventGetLocation` 拿，**不需要任何授权**；
    ///   而 tap 的鼠标事件要「辅助功能」—— 没给就一条都送不来。
    ///   ⚠️ v1.0.6 就是在这翻的车：轮询被写成「钩子没跑起来才跑」，
    ///   去掉「辅助功能」建 tap 的门槛之后 tap 一定能建 → 轮询被关掉 →
    ///   鼠标跟随整个死掉（而 tap 又一条事件都送不来）。
    ///   现在 macOS 上的分工是：
    ///   **位置 = 轮询（零权限）／鼠标按键 = tap（要辅助功能）／键盘 = tap（要输入监控）**。
    /// - **Windows：钩子正常跑的时候不用轮询**（钩子更快更准），
    ///   钩子没装上时才用轮询兜底。
    pub fn cursor_polling_needed(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            true
        }
        #[cfg(not(target_os = "macos"))]
        {
            !self.is_running()
        }
    }

    /// 记一笔「鼠标动了一下」。
    ///
    /// macOS 上光标位置是**轮询**拿的（不在 tap 里），所以计数要在这儿补 ——
    /// 不然状态里的 mouse 永远是 0，「键盘是不是被挡住了」那条判断就永远不成立。
    pub fn note_mouse_move(&self) {
        self.stats_mouse.fetch_add(1, Ordering::Relaxed);
    }

    /// 当前状态（给前端看的）。
    pub fn status(&self) -> InputStatus {
        let stats = InputStats {
            key: self.stats_key.load(Ordering::Relaxed),
            mouse: self.stats_mouse.load(Ordering::Relaxed),
        };
        // 「键盘这一路是不是被挡住了？」
        //
        // 三个来源：
        //   1. 建 tap 时键盘那一半被拒 → macos::start 直接告诉我们（keyboard_blocked）；
        //   2. 授权是**运行中途**才拿到的（granted_at 有值），但一个键都没收到
        //      → macOS 上这种情况多半要退出并重开一次小叽才放行；
        //   3. 授权早就有了、tap 也重建了，还是一个键都没收到 → 也是被挡住了。
        //
        // 第 2、3 条都要求「鼠标那边已经有事件」（说明监听器真的通着），
        // 并给几秒热机时间 —— 否则用户刚打开设置还没按过一个键就被误报。
        let hot_enough = self
            .started_at
            .map(|t| t.elapsed().as_secs() >= 3)
            .unwrap_or(false);
        let no_keys_yet = self.want_keyboard && stats.mouse > 0 && stats.key == 0;
        let keyboard_blocked = self.keyboard_blocked || (no_keys_yet && hot_enough);
        // 「授权刚拿到，但一个键都还没收到」—— 单独一个代号，
        // 因为处置办法不一样：要的是**重启一次小叽**，不是再去授权一遍。
        let silent_after_grant = self
            .granted_at
            .map(|t| t.elapsed().as_secs() >= 5)
            .unwrap_or(false)
            && no_keys_yet
            && hot_enough;
        // ⚠️ last_error 里放的是**机器可读代号**，不是给人看的句子 ——
        //    它会被前端原样显示，英文界面下冒一段中文没法看。
        //    代号 → 文案的映射在 frontend/settings.js 的 i18n 表里。
        let mut last_error = self.last_error.clone();
        if last_error.is_empty() {
            if silent_after_grant {
                last_error = "keyboardSilent".to_string();
            } else if keyboard_blocked {
                // 「鼠标在动、键一直没来」—— 说清楚是键盘这一路哑了，
                // 别让状态显示成「一切正常」。
                last_error = "keyboardBlocked".to_string();
            }
        }
        #[cfg(target_os = "macos")]
        {
            let listen_ok = macos::can_listen();
            let trusted = macos::is_trusted();
            // ⚠️ 快捷键也要键盘事件 ——
            //    只设了快捷键、没开键盘浮窗的用户，同样需要「输入监控」，
            //    不然快捷键按出来什么也不会发生，还以为功能坏了。
            let need_kb_events = self.want_keyboard || self.hotkeys.any_enabled();
            // ⚠️ 「输入监控」和「辅助功能」是**两件事**：
            //   输入监控 → 读全局键盘（监听 CGEventTap 的按键事件）
            //   辅助功能 → 读别的 app 的 UI（保密模式探测密码框）
            // 老代码只认辅助功能，于是「没给辅助功能 → 整个 tap 都不建 →
            // 键盘当然没反应」。现在按各自的用途分开判断。
            // ⚠️ reason 里放的是**机器可读代号**，不是给人看的句子。
            //    这个字段会流到前端，英文界面下出现一段中文没法看。
            //    代号 → 文案的映射在 frontend/settings.js 的 i18n 表里。
            let mut codes: Vec<&str> = Vec::new();
            if !listen_ok && need_kb_events {
                if macos::listen_permission_kind() == "inputMonitoring" {
                    codes.push("needInputMonitoring");
                } else {
                    // 10.15 之前没有「输入监控」，那时监听键盘靠的是辅助功能。
                    codes.push("needAccessibilityForKeyboard");
                }
            }
            if !trusted {
                codes.push("needAccessibility");
            }
            // 建 tap 时发现「输入监控」已经有了、但 tap 还是建不起来 ——
            // 那多半是「辅助功能」这道坎没过。把它也报上去。
            if self.keyboard_blocked_reason == "needAccessibilityForKeyboard" {
                codes.push("needAccessibilityForKeyboard");
            }
            let reason = codes.join(",");
            // ⚠️ 「输入监控」和「辅助功能」是两件事，缺哪个要说哪个。
            //    `permission` 决定设置页显示哪套文案 ——
            //    报错了会让用户去开一个用不上的开关。
            let permission = if self.keyboard_blocked_reason == "needAccessibilityForKeyboard" {
                "accessibility".to_string()
            } else {
                macos::listen_permission_kind().to_string()
            };
            return InputStatus {
                running: self.is_running(),
                backend: "cgeventtap".to_string(),
                last_error: last_error.clone(),
                degraded: keyboard_blocked
                    || silent_after_grant
                    || (!listen_ok && need_kb_events),
                want_keyboard: self.want_keyboard,
                want_mouse: self.want_mouse,
                stats,
                capability: InputCapability {
                    platform: "darwin".to_string(),
                    backend: "cgeventtap".to_string(),
                    supported: true,
                    reason,
                    // ⚠️ 只在**真的要读键盘**的时候才要授权。
                    //    只开鼠标跟随的用户不该被催着去开「输入监控」。
                    //
                    //    「有快捷键」也算要读键盘 —— 快捷键按的就是键盘事件。
                    needs_permission: need_kb_events
                        && (!listen_ok || !self.keyboard_blocked_reason.is_empty()),
                    display_server: String::new(),
                    permission,
                },
            };
        }
        #[cfg(target_os = "windows")]
        {
            return InputStatus {
                running: self.is_running(),
                backend: "win32-ll-hook".to_string(),
                last_error: last_error.clone(),
                degraded: keyboard_blocked || silent_after_grant,
                want_keyboard: self.want_keyboard,
                want_mouse: self.want_mouse,
                stats,
                capability: InputCapability {
                    platform: "win32".to_string(),
                    backend: "win32-ll-hook".to_string(),
                    supported: true,
                    reason: String::new(),
                    needs_permission: false,
                    display_server: String::new(),
                    permission: String::new(),
                },
            };
        }
        #[cfg(target_os = "linux")]
        {
            // X11 有 XRecord，能录全局输入；Wayland 录不全（只能看见 X11 客户端），
            // 所以**如实说「不支持」**，别让用户以为是自己装错了。
            let server = linux::display_server();
            let x11 = server == "x11" && linux::has_x11_display();
            if x11 {
                return InputStatus {
                    running: self.is_running(),
                    backend: "xrecord".to_string(),
                    last_error: last_error.clone(),
                    degraded: false,
                    want_keyboard: self.want_keyboard,
                    want_mouse: self.want_mouse,
                    stats,
                    capability: InputCapability {
                        platform: "linux".to_string(),
                        backend: "xrecord".to_string(),
                        supported: true,
                        reason: String::new(),
                        // Linux 上没有「输入监控」那一说 —— X11 的 XRecord 不需要授权。
                        needs_permission: false,
                        display_server: server,
                        permission: String::new(),
                    },
                };
            }
            // Wayland（或者压根没有 X 显示）→ 换一条路：直接读 /dev/input/event*。
            let started = evdev::is_started();
            let running = self.is_running() && started;
            return InputStatus {
                running,
                backend: if started { "evdev" } else { "none" }.to_string(),
                last_error: last_error.clone(),
                degraded: false,
                want_keyboard: self.want_keyboard,
                want_mouse: self.want_mouse,
                stats,
                capability: InputCapability {
                    platform: "linux".to_string(),
                    backend: if started { "evdev" } else { "none" }.to_string(),
                    supported: true,
                    reason: if running {
                        String::new()
                    } else if !last_error.is_empty() {
                        last_error.clone()
                    } else {
                        "evdevNotStarted".to_string()
                    },
                    // evdev 要用户把自己加进 `input` 组（人话在 `permission_hint()`）。
                    needs_permission: !running && evdev::permission_hint().is_some(),
                    display_server: server,
                    permission: String::new(),
                },
            };
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        {
            InputStatus {
                running: false,
                backend: "none".to_string(),
                last_error: last_error.clone(),
                degraded: false,
                want_keyboard: self.want_keyboard,
                want_mouse: self.want_mouse,
                stats,
                capability: InputCapability {
                    platform: std::env::consts::OS.to_string(),
                    backend: "none".to_string(),
                    supported: false,
                    reason: "unsupportedPlatform".to_string(),
                    needs_permission: false,
                    display_server: String::new(),
                    permission: String::new(),
                },
            }
        }
    }

    /// 状态有没有「值得告诉前端的变化」？
    ///
    /// 只比较会影响用户可见提示的那部分（统计数字每按一次键都在涨，不算）。
    /// 变了就返回新状态（并记下来），没变返回 None。
    /// 这样 250ms 的轮询循环不用自己存上一份状态。
    pub fn status_change(&mut self) -> Option<InputStatus> {
        let cur = self.status();
        let changed = match &self.last_status {
            Some(prev) => !prev.same_hint(&cur),
            None => true,
        };
        if changed {
            self.last_status = Some(cur.clone());
            Some(cur)
        } else {
            None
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
        // Linux：XRecord 那条线程阻塞在 enable 里，
        // 得先把上下文关掉把它叫醒，否则线程退不出来。
        #[cfg(target_os = "linux")]
        {
            linux::stop();
            evdev::stop();
        }
        self.want_keyboard = false;
        self.want_mouse = false;
    }

    pub fn start(&mut self, app: AppHandle, want_keyboard: bool, want_mouse: bool) {
        self.stop();
        // 两个都不想要、也没有生效的快捷键 —— 什么都不用装。
        //
        // ⚠️ 只看「两个都不想要」是不够的：暂停监听（防反作弊）时就是
        //    `start(app, false, false)`，而这时候**必须**留着键盘那一路
        //    （只要有快捷键），不然用户按「恢复」键没反应。
        if !want_keyboard && !want_mouse && !self.hotkeys.any_enabled() {
            return;
        }
        self.want_keyboard = want_keyboard;
        self.want_mouse = want_mouse;
        let flag = Arc::new(AtomicBool::new(false));
        self.stop_flag = Some(flag.clone());
        self.last_error = String::new();
        self.keyboard_blocked = false;
        self.keyboard_blocked_reason = String::new();
        self.started_at = Some(Instant::now());

        #[cfg(target_os = "macos")]
        {
            // ⚠️ 这里**不再**拿「辅助功能」当建 tap 的前提。
            //
            // 老代码是 `if !is_trusted() { return; }` —— 一旦没给辅助功能，
            // 整个 tap 都不建，于是：
            //   - 键盘：一条全局事件都收不到（只有窗口有焦点时，网页里的
            //     keydown 才管用）—— 就是「键盘只在焦点在小猫内才响应」；
            //   - 鼠标：靠 main.rs 里那个 16ms 轮询 get_cursor_pos() 的
            //     兜底，看起来「鼠标全局跟随是好的」—— 极具迷惑性。
            //
            // 实际上 macOS 10.15+ 分两种权限：
            //   「输入监控」→ 监听键盘事件（CGEventTap 的按键）
            //   「辅助功能」→ 改事件 + 读别的 app 的 UI（保密模式探测密码框）
            // 我们这个 tap 是 listen-only 的，只需要前者；后者留给 secret.rs。
            //
            // 所以：照样建 tap（鼠标不需要任何授权），
            // 键盘有没有权限由 status() 如实上报，设置页会提示用户去开。
            // 键盘钩子 / tap 要不要装：
            //   - 「要显示键盘浮窗」→ 装
            //   - 「有生效的快捷键」→ 也装（不然快捷键永远是死的）
            let hotkey_kb = self.hotkeys.any_enabled();
            let tap = macos::start(
                app,
                flag,
                want_keyboard,
                want_mouse,
                self.stats_key.clone(),
                self.stats_mouse.clone(),
                self.hotkeys.clone(),
                hotkey_kb,
                self.remap.clone(),
            );
            match tap {
                None => {
                    self.stop_flag = None;
                    // ⚠️ CGEventTapCreate 在缺「输入监控」时**直接返回 NULL**
                    //    （不只是「建起来但收不到事件」）。所以「tap 没建起来」
                    //    十有八九就是权限没给 —— 报成「启动失败」等于让用户瞎找。
                    //    顺手查一下缺哪个授权，别让用户自己猜。
                    self.keyboard_blocked_reason = if !macos::can_listen() {
                        "needInputMonitoring".to_string()
                    } else if !macos::is_trusted() {
                        "needAccessibilityForKeyboard".to_string()
                    } else {
                        String::new()
                    };
                    self.last_error = if self.keyboard_blocked_reason.is_empty() {
                        "tapCreateFailed".to_string()
                    } else {
                        self.keyboard_blocked_reason.clone()
                    };
                    crate::config::debug_log(&format!(
                        "macos: CGEventTap 创建失败（全局输入监听没装上，原因：{}）",
                        if self.keyboard_blocked_reason.is_empty() {
                            "unknown"
                        } else {
                            &self.keyboard_blocked_reason
                        }
                    ));
                }
                Some(t) => {
                    // ⚠️ 键盘那一半没装上（退回去只装鼠标）必须**如实上报**，
                    //    不然状态会显示「一切正常」而键盘其实还是死的。
                    self.keyboard_blocked = t.keyboard_blocked;
                    if t.keyboard_blocked {
                        // 顺手查一下**缺哪个授权** —— 别让用户自己猜。
                        //
                        // 建带键盘的 tap 失败，最常见就是 TCC 那道坎没过：
                        //   「输入监控」没给 → 键盘事件系统不给你；
                        //   「辅助功能」没给 → tap 根本建不起来。
                        // 两个都没给的话，先说「输入监控」（那是键盘的正主）。
                        self.keyboard_blocked_reason = if !macos::can_listen() {
                            "needInputMonitoring".to_string()
                        } else if !macos::is_trusted() {
                            "needAccessibilityForKeyboard".to_string()
                        } else {
                            String::new()
                        };
                        self.last_error = if self.keyboard_blocked_reason.is_empty() {
                            "keyboardBlocked".to_string()
                        } else {
                            self.keyboard_blocked_reason.clone()
                        };
                        crate::config::debug_log(&format!(
                            "macos: CGEventTap 只装上了鼠标那一半，键盘事件收不到（原因：{}）",
                            if self.keyboard_blocked_reason.is_empty() {
                                "unknown"
                            } else {
                                &self.keyboard_blocked_reason
                            }
                        ));
                    }
                    self.run_loop = Some(t.run_loop);
                    if t.mouse_blocked {
                        // 只丢了「鼠标按键」，位置还跟着（轮询在管）。
                        // 不弹提示 —— 这不是用户能授权解决的事。
                        crate::config::debug_log(
                            "macos: CGEventTap 只装上了键盘那一半，鼠标按键收不到（位置跟随不受影响）",
                        );
                    }
                }
            }
        }
        #[cfg(target_os = "windows")]
        {
            // Windows 上键盘钩子不需要任何授权，
            // 所以「有快捷键」就装，不用管用户有没有给权限。
            let hotkey_kb = self.hotkeys.any_enabled();
            let hook = win32::start(
                app,
                flag,
                want_keyboard,
                want_mouse,
                self.stats_key.clone(),
                self.stats_mouse.clone(),
                self.hotkeys.clone(),
                hotkey_kb,
            );
            match hook {
                None => {
                    self.stop_flag = None;
                    self.last_error = "hookInstallFailed".to_string();
                    crate::config::debug_log("win32: 低层钩子线程没起来");
                }
                Some(h) => {
                    // ⚠️ SetWindowsHookEx 失败时线程照样起来了（它就闲在那儿），
                    //    不看返回值的话「没装上」这件事永远不会被知道。
                    //
                    //    键盘钩子可能只是为了快捷键才装的 ——
                    //    那时候 want_keyboard 是 false，但钩子也得装上，
                    //    装不上同样要报。
                    if ((want_keyboard || hotkey_kb) && !h.keyboard_ok) || (want_mouse && !h.mouse_ok) {
                        self.last_error = "hookInstallFailed".to_string();
                        crate::config::debug_log(&format!(
                            "win32: SetWindowsHookEx 失败（键盘 ok={} 鼠标 ok={}）",
                            h.keyboard_ok, h.mouse_ok
                        ));
                    }
                    self.thread_id = Some(h.thread_id);
                }
            }
        }
        #[cfg(target_os = "linux")]
        {
            let hotkey_kb = self.hotkeys.any_enabled();
            let x11 = linux::display_server() == "x11" && linux::has_x11_display();
            if x11 {
                // X11：XRecord 直接就能录，不需要任何授权。
                let started = linux::start(
                    app,
                    flag,
                    want_keyboard,
                    want_mouse,
                    self.stats_key.clone(),
                    self.stats_mouse.clone(),
                    self.hotkeys.clone(),
                    hotkey_kb,
                );
                match started {
                    None => {
                        self.stop_flag = None;
                        self.last_error = "x11Unavailable".to_string();
                        crate::config::debug_log("linux: X11 的 XRecord 没起来");
                    }
                    Some(s) => {
                        if !s.ok && !s.reason.is_empty() {
                            self.last_error = s.reason.to_string();
                            crate::config::debug_log(&format!(
                                "linux: 全局键鼠没起来（{}）",
                                s.reason
                            ));
                        }
                    }
                }
            } else {
                // Wayland / 没有 X 显示：直接读 /dev/input/event*（只读旁观，
                // 绝不 EVIOCGRAB —— 一抓用户的键盘就废一半）。
                let (ev_tx, ev_rx) = std::sync::mpsc::channel::<evdev::Event>();
                let (tx, rx) = std::sync::mpsc::channel::<linux::Event>();
                let started = evdev::start(ev_tx);
                // evdev 的 Event 跟 XRecord 的是两套类型（形状一样），转发一下 ——
                // 后面「判快捷键 / 发前端 / 去重 / 节流」那套逻辑只有一份（linux::worker）。
                std::thread::spawn(move || {
                    while let Ok(ev) = ev_rx.recv() {
                        let _ = tx.send(match ev {
                            evdev::Event::Key { down, code } => linux::Event::Key { down, code },
                            evdev::Event::Button { down, button } => {
                                linux::Event::Button { down, button }
                            }
                            evdev::Event::Move { x, y } => linux::Event::Move { x, y },
                        });
                    }
                });
                let stats_key = self.stats_key.clone();
                let stats_mouse = self.stats_mouse.clone();
                let hotkeys = self.hotkeys.clone();
                std::thread::spawn(move || {
                    linux::worker(
                        app,
                        rx,
                        flag,
                        want_keyboard,
                        want_mouse,
                        stats_key,
                        stats_mouse,
                        hotkeys,
                    );
                });
                let need_kb = want_keyboard || hotkey_kb;
                if !started.reason.is_empty() {
                    self.last_error = started.reason.to_string();
                } else if need_kb && !started.keyboard_ok {
                    self.last_error = "noKeyboardDevice".to_string();
                } else if want_mouse && !started.mouse_ok {
                    self.last_error = "noMouseDevice".to_string();
                }
                if !self.last_error.is_empty() {
                    crate::config::debug_log(&format!(
                        "linux: evdev 没起来（{}）设备：{}",
                        self.last_error,
                        evdev::describe_devices().join(" | ")
                    ));
                }
            }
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
    #[cfg(target_os = "linux")]
    {
        // evdev 那条路自己记着光标（从屏幕中心起步）；XRecord 那条用 X 的。
        if evdev::is_started() {
            return evdev::cursor_pos();
        }
        return linux::cursor_pos();
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        None
    }
}

/// 弹系统的授权框（macOS 专用）。
///
/// ⚠️ 只在**真需要**的时候弹：
///   want_keyboard → 要「输入监控」（监听键盘事件）
///   保密模式     → 要「辅助功能」（读别的 app 的 UI）
/// 鼠标跟随两种权限都不需要 —— 别为一个用不上的功能弹框吓人。
pub fn prompt_permission_if_needed(want_keyboard: bool, want_secret: bool) {
    #[cfg(target_os = "macos")]
    {
        // 「输入监控」优先 —— 没有它，全局键盘就是聋的。
        // 先请求它，系统的授权框会弹出来；用户点「允许」之后，
        // 靠 main.rs 里那个 250ms 的重试循环把 tap 重新装上。
        if want_keyboard && !macos::can_listen() {
            macos::request_listen_access();
        }
        if want_secret && !macos::is_trusted() {
            macos::prompt_accessibility();
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (want_keyboard, want_secret);
    }
}

/// 打开系统设置里缺的那一项。
///
/// - `want_keyboard` → 要「输入监控」（监听键盘事件）
/// - `want_secret`   → 要「辅助功能」（读别的 app 的 UI）
///
/// ⚠️ 两个面板**不能一起开**：
///    老实现不管缺什么，先弹一遍辅助功能的授权框、再把两个面板挨个开一遍，
///    用户最后停在的是「辅助功能」—— 而他真正要开的是「输入监控」，
///    正好是这套文案想消除的那种困惑。
///    所以「输入监控」优先，开了它就直接返回。
pub fn open_permission_settings(want_keyboard: bool, want_secret: bool) {
    #[cfg(target_os = "macos")]
    {
        let need_listen = want_keyboard && !macos::can_listen();
        let need_ax = want_secret && !macos::is_trusted();

        if need_listen && macos::listen_permission_kind() == "inputMonitoring" {
            let _ = std::process::Command::new("open")
                .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_ListenEvent")
                .spawn();
            return;
        }
        if need_ax {
            macos::prompt_accessibility();
            let _ = std::process::Command::new("open")
                .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")
                .spawn();
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (want_keyboard, want_secret);
    }
}

/// 把「光标动了」推给桌宠窗口。
///
/// ⚠️ 这条函数会被**全局输入钩子的回调**调到（Windows 的 `WH_MOUSE_LL`、macOS 的 CGEventTap），
///    而回调里**绝对不能同步问窗口**（`outer_position()` / `scale_factor()` 都是
///    「往事件循环 post 一条消息，再等回包」）：
///
///    拖一个带原生标题栏的窗口（设置页 / 演示页 / 皮肤编辑器）时，主线程正卡在
///    系统自己的模态移动循环里，不排干用户消息 → 钩子线程就一直等回包 →
///    低层钩子不返回 → **系统的鼠标输入整体停住**，直到 `LowLevelHooksTimeout`
///    （默认 300ms）把钩子静默摘掉才恢复 —— 表现就是「拖窗口卡 1~2 秒然后又正常」。
///    别的软件拖窗口时我们的主线程是空闲的，取数立刻返回，所以只有自己的窗口会卡。
///
///    更糟的是钩子被摘掉之后那条线程还活着，`is_running()` 仍然是 true，
///    250ms 那条循环不会重装 —— 鼠标跟随就此失效到重启。
///
///    所以这里一律读主进程**缓存好**的几何（`crate::cached_pet_geometry`）：
///    60Hz 那条光标线程每 ~240ms 查一次，窗口的 Moved / Resized / ScaleFactorChanged
///    事件再即时补一次。读缓存只是一把短锁，永不阻塞。
pub fn emit_mouse_move(app: &AppHandle, x: f64, y: f64) {
    // 缓存是 None = 还没有桌宠窗口（或者刚起来还没查到）——
    // 跟以前「窗口不存在就不发」一个意思。
    let Some((px, py, _, _, scale)) = crate::cached_pet_geometry(app) else {
        return;
    };
    let (wx, wy) = (px as f64 / scale, py as f64 / scale);
    #[cfg(target_os = "macos")]
    let (local_x, local_y) = (x - wx, y - wy);
    #[cfg(not(target_os = "macos"))]
    let (local_x, local_y) = ((x / scale) - wx, (y / scale) - wy);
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

/// macOS 的诊断信息（两种授权 + 见过的键盘类型）。其它平台没有 → `None`。
pub fn diagnostic() -> Option<serde_json::Value> {
    #[cfg(target_os = "macos")]
    {
        Some(macos::diagnostic())
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

/// 「学习」模式开关：开着的时候 tap 会记下用户按下的那颗物理修饰键。
pub fn learn_modifier(on: bool) {
    #[cfg(target_os = "macos")]
    macos::set_learn(on);
    #[cfg(not(target_os = "macos"))]
    let _ = on;
}

/// 学习结果：`(物理键名, 键盘类型号)`。
pub fn learned_modifier() -> Option<(String, String)> {
    #[cfg(target_os = "macos")]
    {
        macos::learned()
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

/// 把本 app 的 macOS 授权重置掉（「输入监控」+「辅助功能」）。
///
/// `tccutil reset` 删的是**本 app 自己的**授权记录，不需要 sudo。
/// 重置之后用户得重新去「系统设置 → 隐私与安全性」里加一遍。
pub fn reset_permissions(bundle_id: &str) -> Result<String, String> {
    #[cfg(target_os = "macos")]
    {
        let mut report = String::new();
        for service in ["ListenEvent", "Accessibility"] {
            match std::process::Command::new("/usr/bin/tccutil")
                .args(["reset", service, bundle_id])
                .output()
            {
                Ok(out) => {
                    if out.status.success() {
                        report.push_str(&format!("{}: ok\n", service));
                    } else {
                        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                        report.push_str(&format!("{}: {}\n", service, err));
                    }
                }
                Err(e) => return Err(format!("tccutil: {}", e)),
            }
        }
        Ok(report)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = bundle_id;
        Err("unsupported".to_string())
    }
}

// ============================ macOS ============================
#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use crate::mac_remap::{Mapper, Phys};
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

    // ⚠️ macOS 10.15+ 才有的两个「输入监控」API，用 dlsym 找，**不直接 extern 声明**。
    //
    // 为什么：Intel Mac 上 rustc 的默认部署目标是 10.12，链接器会把
    // 10.15 才引入的符号标成 weak_import —— 在 10.13/10.14 上它等于 NULL，
    // 一调用就段错误（而且是在 status() 里调用，等于**启动即崩**）。
    // 用 dlsym 找就只是「这台机器没这个 API」，可以退回去走老路。
    //
    //   CGPreflightListenEventAccess  → 有没有「输入监控」授权
    //   CGRequestListenEventAccess    → 弹系统的授权框
    //
    // 这跟「辅助功能」（AXIsProcessTrusted）是**两件事**：
    //   输入监控 → 读全局键盘事件（CGEventTap 的 keyDown/keyUp）
    //   辅助功能 → 改事件 + 读别的 app 的 UI（AX API）
    // Apple 的 DTS 明确说过：「要监听键盘事件，你需要 Input Monitoring 权限」。
    // 只给辅助功能，键盘事件会被系统**静默丢掉**（鼠标不受影响）——
    // 这正是「键盘只在焦点在小猫内才响应」的成因。
    #[link(name = "System")]
    extern "C" {
        fn dlsym(handle: *mut c_void, symbol: *const std::ffi::c_char) -> *mut c_void;
    }

    /// Darwin 的 RTLD_DEFAULT：在所有已加载的库里找符号。
    const RTLD_DEFAULT: *mut c_void = -2isize as *mut c_void;

    /// dlsym 一次，缓存起来。
    ///
    /// ⚠️ status() 每 250ms 调一次，每次都 dlsym + 建 CString 是白花钱。
    ///    缓存里存 usize 而不是裸指针 —— 裸指针不是 Sync，static 装不下。
    fn lookup(name: &str, slot: &std::sync::OnceLock<Option<usize>>) -> Option<*mut c_void> {
        let found = *slot.get_or_init(|| {
            let c = match std::ffi::CString::new(name) {
                Ok(c) => c,
                Err(_) => return None,
            };
            let p = unsafe { dlsym(RTLD_DEFAULT, c.as_ptr()) };
            if p.is_null() {
                None
            } else {
                Some(p as usize)
            }
        });
        found.map(|p| p as *mut c_void)
    }

    fn preflight_symbol() -> Option<*mut c_void> {
        static SLOT: std::sync::OnceLock<Option<usize>> = std::sync::OnceLock::new();
        lookup("CGPreflightListenEventAccess", &SLOT)
    }

    fn request_symbol() -> Option<*mut c_void> {
        static SLOT: std::sync::OnceLock<Option<usize>> = std::sync::OnceLock::new();
        lookup("CGRequestListenEventAccess", &SLOT)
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
        fn CFRunLoopWakeUp(rl: CFRunLoopRef);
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

    // tap 被系统关掉的两种原因。
    //
    // ⚠️ 老代码把 DISABLED_BY_TIMEOUT 写成了 0xFFFFFFFE —— 那是
    //    DISABLED_BY_USER_INPUT 的值。于是**超时**导致的禁用永远不会被
    //    重新打开，tap 就此哑掉（表现：跑着跑着键盘就不灵了）。
    //    正确的两个值：0xFFFFFFFF（超时）、0xFFFFFFFE（用户输入）。
    const K_CG_EVENT_TAP_DISABLED_BY_TIMEOUT: u32 = 0xFFFF_FFFF;
    const K_CG_EVENT_TAP_DISABLED_BY_USER_INPUT: u32 = 0xFFFF_FFFE;

    // CGEventTapCreate 的参数
    // kCGHIDEventTap 留着当参考：只有 root 进程能用，普通 app 调它拿到的是 NULL。
    #[allow(dead_code)]
    const K_CG_HID_EVENT_TAP: u32 = 0;
    const K_CG_SESSION_EVENT_TAP: u32 = 1;
    const K_CG_HEAD_INSERT_EVENT_TAP: u32 = 0;
    const K_CG_EVENT_TAP_OPTION_LISTEN_ONLY: u32 = 1;

    /// 有没有「输入监控」授权（= 能不能读到全局键盘事件）。
    ///
    /// ⚠️ 这跟「辅助功能」（AXIsProcessTrusted）是两件事：
    ///   输入监控 → 监听键盘事件；辅助功能 → 改事件 + 读别的 app 的 UI。
    /// Apple's DTS 明确说过：要监听键盘事件需要 Input Monitoring 权限。
    /// 只给辅助功能，键盘事件会被系统**静默丢掉**（鼠标不受影响）。
    ///
    /// macOS 10.15 之前没有「输入监控」这回事 —— 那时监听键盘要的是辅助功能，
    /// 所以这里退回 is_trusted()。
    pub fn can_listen() -> bool {
        unsafe {
            match preflight_symbol() {
                Some(p) => {
                    let f: unsafe extern "C" fn() -> bool = std::mem::transmute(p);
                    f()
                }
                None => is_trusted(),
            }
        }
    }

    /// 这台机器要哪种授权才管用？
    ///
    ///   "inputMonitoring" → macOS 10.15+（「输入监控」）
    ///   "accessibility"   → 更老的 macOS（「辅助功能」）
    ///
    /// 前端拿它决定提示文案，别写死。
    pub fn listen_permission_kind() -> &'static str {
        if preflight_symbol().is_some() {
            "inputMonitoring"
        } else {
            "accessibility"
        }
    }

    /// 请求「输入监控」授权（会弹系统的授权框）。
    ///
    /// ⚠️ 用户拒绝过一次之后 macOS 就不会再弹了 —— 这时只能让他自己去
    ///    「系统设置 → 隐私与安全性 → 输入监控」里手动打开。
    pub fn request_listen_access() {
        unsafe {
            if let Some(p) = request_symbol() {
                let f: unsafe extern "C" fn() -> bool = std::mem::transmute(p);
                f();
            }
            // 10.15 之前没有这个 API —— 那台的授权框由 prompt_accessibility() 弹。
        }
    }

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
                // ⚠️ 光 Stop 不够 —— 如果 run loop 正在睡（或者还没进去），
                //    它可能**过一会儿才醒**，那条线程就还活着。
                //    WakeUp 把它叫醒，Stop 才真的生效。
                CFRunLoopWakeUp(rl as CFRunLoopRef);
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
        stats_key: Arc<AtomicU64>,
        stats_mouse: Arc<AtomicU64>,
        /// 当前生效的全局快捷键（共享，用户改设置时主线程会换内容）。
        hotkeys: Shared,
        /// 修饰键重映射（共享，用户改设置时主线程会换内容）。
        remap: Arc<std::sync::Mutex<Mapper>>,
    }

    const K_CG_EVENT_KEYBOARD_TYPE: u32 = 37;

    /// 「学习」模式：开着的时候，用户按下的第一颗物理修饰键会被记下来
    /// （设置页用它来填「哪块键盘 / 哪颗键」，不用用户自己猜编号）。
    static LEARN: AtomicBool = AtomicBool::new(false);
    static LEARNED: std::sync::Mutex<Option<(String, String)>> = std::sync::Mutex::new(None);
    /// 见过的键盘类型（设置页显示出来，用户照着填规则里的 `device`）。
    static SEEN_TYPES: std::sync::Mutex<Vec<i64>> = std::sync::Mutex::new(Vec::new());

    fn note_keyboard_type(device: i64) {
        if device <= 0 {
            return;
        }
        if let Ok(mut v) = SEEN_TYPES.lock() {
            if !v.contains(&device) {
                v.push(device);
                if v.len() > 16 {
                    v.remove(0);
                }
            }
        }
    }

    /// 诊断面板：macOS 的两种授权 + 见过的键盘类型。
    pub fn diagnostic() -> serde_json::Value {
        serde_json::json!({
            "listen": can_listen(),
            "accessibility": is_trusted(),
            "listenKind": listen_permission_kind(),
            "keyboardTypes": SEEN_TYPES.lock().map(|v| v.clone()).unwrap_or_default(),
        })
    }

    pub fn set_learn(on: bool) {
        LEARN.store(on, Ordering::Relaxed);
    }

    pub fn learned() -> Option<(String, String)> {
        LEARNED.lock().ok().and_then(|v| v.clone())
    }

    // CGEventFlags 里的修饰键位。
    const FLAG_SHIFT: u64 = 0x0002_0000;
    const FLAG_CONTROL: u64 = 0x0004_0000;
    const FLAG_ALT: u64 = 0x0008_0000;
    const FLAG_META: u64 = 0x0010_0000;

    /// 事件自带的 flags → 我们的修饰键状态。
    ///
    /// ⚠️ 为什么不自己跟踪修饰键的按下/松开：
    ///    焦点切走时那个 keyup 可能收不到，
    ///    自己跟踪就会出现「Ctrl 卡在按下的状态」——
    ///    之后按什么键都像多按了个 Ctrl。
    ///    事件自带的 flags 永远是**当下**的真实状态。
    fn modifiers_from_flags(flags: u64) -> Modifiers {
        Modifiers {
            shift: flags & FLAG_SHIFT != 0,
            ctrl: flags & FLAG_CONTROL != 0,
            alt: flags & FLAG_ALT != 0,
            meta: flags & FLAG_META != 0,
        }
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
        // tap 被系统关掉了（回调超时 / 用户狂按）。必须重新打开，
        // 否则这条 tap 就此哑掉 —— 键盘再也不响应了。
        // ⚠️ 两种原因都要处理：老代码只认 0xFFFFFFFE（用户输入），
        //    把真正的「超时」(0xFFFFFFFF) 漏掉了。
        if event_type == K_CG_EVENT_TAP_DISABLED_BY_TIMEOUT
            || event_type == K_CG_EVENT_TAP_DISABLED_BY_USER_INPUT
        {
            if !ctx.tap.is_null() {
                unsafe { CGEventTapEnable(ctx.tap, true) };
            }
            return event;
        }

        match event_type {
            // ⚠️ 这个分支**不再**用 `if ctx.want_keyboard` 挡着 ——
            //    快捷键跟「要不要显示键盘浮窗」是两回事：
            //    用户只想用快捷键的时候，浮窗可以不显示，
            //    但快捷键得照样能按出来。
            //
            //    显示事件（pet:global-key）还是照旧只在 want_keyboard 时发。
            K_CG_EVENT_KEY_DOWN | K_CG_EVENT_KEY_UP => {
                let keycode = unsafe { CGEventGetIntegerValueField(event, K_CG_EVENT_KEY_CODE) } as u16;
                if let Some(code) = mac_keycode_to_code(keycode) {
                    let is_down = event_type == K_CG_EVENT_KEY_DOWN;
                    let now = Instant::now();

                    // 全局快捷键：判一次组合键。
                    //
                    // ⚠️ 修饰键状态取**事件自带的 flags**，不自己跟踪。
                    //    keyup 在焦点切走时可能收不到，自己跟踪会留下
                    //    「Ctrl 卡在按下」的状态，之后按什么键都像多按了 Ctrl。
                    if let Some(action) = ctx.hotkeys.match_key(
                        code,
                        modifiers_from_flags({
                            let raw = unsafe { CGEventGetFlags(event) };
                            match ctx.remap.lock() {
                                Ok(m) => m.flags(raw),
                                Err(e) => e.into_inner().flags(raw),
                            }
                        }),
                        is_down,
                    ) {
                        run_hotkey(&ctx.app, action);
                    }

                    if !ctx.want_keyboard {
                        return event;
                    }

                    if is_down {
                        let skip = ctx
                            .pressed
                            .get(code)
                            .map(|t| now.duration_since(*t).as_millis() < 2000)
                            .unwrap_or(false);
                        if !skip {
                            ctx.pressed.insert(code, now);
                            // 计数放在**真的发出去**的地方。
                            ctx.stats_key.fetch_add(1, Ordering::Relaxed);
                            let _ = ctx.app.emit("pet:global-key", KeyPayload { kind: "down", code });
                        }
                    } else {
                        ctx.pressed.remove(code);
                        ctx.stats_key.fetch_add(1, Ordering::Relaxed);
                        let _ = ctx.app.emit("pet:global-key", KeyPayload { kind: "up", code });
                    }
                }
            }
            K_CG_EVENT_FLAGS_CHANGED => {
                let flags = unsafe { CGEventGetFlags(event) };
                let keycode =
                    unsafe { CGEventGetIntegerValueField(event, K_CG_EVENT_KEY_CODE) } as u16;
                let device = unsafe { CGEventGetIntegerValueField(event, K_CG_EVENT_KEYBOARD_TYPE) };
                note_keyboard_type(device);
                let phys = Phys::from_keycode(keycode);

                // 「学习」模式：记下用户按下的这颗物理修饰键和它所在的键盘。
                if LEARN.load(Ordering::Relaxed) {
                    if let Some(p) = phys {
                        if let Ok(mut slot) = LEARNED.lock() {
                            *slot = Some((p.name().to_string(), device.to_string()));
                        }
                        LEARN.store(false, Ordering::Relaxed);
                        let _ = ctx.app.emit("input:learned", ());
                    }
                }

                let mut mapper = ctx.remap.lock().unwrap_or_else(|e| e.into_inner());
                if mapper.is_active() {
                    // 有重映射规则：自己跟踪每一颗物理修饰键，
                    // 浮窗上亮的是**映射之后**的那颗。
                    if let Some(p) = phys {
                        let down = mapper.transition(p, flags);
                        if let Some(code) = mapper.update(p, down, device) {
                            if ctx.want_keyboard {
                                let _ = ctx.app.emit(
                                    "pet:global-key",
                                    KeyPayload {
                                        kind: if down { "down" } else { "up" },
                                        code,
                                    },
                                );
                            }
                        }
                    }
                } else if ctx.want_keyboard {
                    let prev = ctx.last_flags;
                    let checks: &[(u64, &'static str)] = &[
                        (FLAG_SHIFT, "ShiftLeft"),
                        (FLAG_CONTROL, "ControlLeft"),
                        (FLAG_ALT, "AltLeft"),
                        (FLAG_META, "MetaLeft"),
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
                ctx.last_flags = flags;
            }
            // ⚠️ 这个分支现在**不会触发** —— ms_mask 里没有 MOUSE_MOVED 了。
            //    光标位置改由 main.rs 的 16ms 轮询负责（不需要任何授权）。
            //    留着这段是因为万一以后要把位置也交回 tap，改个 mask 就行。
            K_CG_EVENT_MOUSE_MOVED
            | K_CG_EVENT_LEFT_MOUSE_DRAGGED
            | K_CG_EVENT_RIGHT_MOUSE_DRAGGED
            | K_CG_EVENT_OTHER_MOUSE_DRAGGED
                if ctx.want_mouse =>
            {
                let now = Instant::now();
                if now.duration_since(ctx.last_move).as_millis() >= 16 {
                    ctx.last_move = now;
                    ctx.stats_mouse.fetch_add(1, Ordering::Relaxed);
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
                ctx.stats_mouse.fetch_add(1, Ordering::Relaxed);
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

    /// tap 起来之后的结果。
    pub struct TapStart {
        /// CFRunLoop 的指针（0 = 没起来）。
        pub run_loop: usize,
        /// 键盘那一半是不是没装上（退回去只装了鼠标）。
        pub keyboard_blocked: bool,
        /// 鼠标**按键**那一半是不是没装上（退回去只装了键盘）。
        /// 光标**位置**不受影响 —— 那是 main.rs 的轮询在管。
        pub mouse_blocked: bool,
    }

    pub fn start(
        app: AppHandle,
        stop_flag: Arc<AtomicBool>,
        want_keyboard: bool,
        want_mouse: bool,
        stats_key: Arc<AtomicU64>,
        stats_mouse: Arc<AtomicU64>,
        hotkeys: Shared,
        hotkey_kb: bool,
        remap: Arc<std::sync::Mutex<Mapper>>,
    ) -> Option<TapStart> {
        let (tx, rx) = mpsc::channel::<TapStart>();
        std::thread::spawn(move || unsafe {
            let mut kb_mask: u64 = 0;
            // ⚠️ 快捷键也要键盘事件，但**只在已经拿到「输入监控」的时候**才加进去。
            //
            // 为什么不能无条件加：
            //    CGEventTapCreate 的 mask 里只要有按键位，而用户又没给
            //    「输入监控」，它就**整条 tap 都返回 NULL** —— 鼠标也跟着一起死
            //    （v1.0.6 的回归就是这么来的：键盘一哑，鼠标也不动了）。
            //
            //    所以没授权时老老实实只装鼠标：快捷键那边会在设置页
            //    如实告诉用户「需要授权」，而不是偷偷把鼠标也搭进去。
            let hotkey_kb = hotkey_kb && can_listen();
            // 我们**需要**键盘事件：要么浮窗要显示，要么快捷键要判组合键。
            let need_kb = want_keyboard || hotkey_kb;
            if need_kb {
                kb_mask |= (1 << K_CG_EVENT_KEY_DOWN)
                    | (1 << K_CG_EVENT_KEY_UP)
                    | (1 << K_CG_EVENT_FLAGS_CHANGED);
            }
            let mut ms_mask: u64 = 0;
            if want_mouse {
                // ⚠️ 这里**故意不含** MOUSE_MOVED 和三个 *_DRAGGED。
                //
                // 光标**位置**走 main.rs 的 16ms 轮询（CGEventGetLocation，
                // 不需要任何授权），tap 只管鼠标**按键**。分工是清楚的：
                //   位置 → 轮询（零权限，谁都能用）
                //   按键 → tap（要「辅助功能」）
                //   键盘 → tap（要「输入监控」）
                //
                // 以前位置和按键都塞在 tap 里，结果「没给辅助功能」时
                // tap 一条事件都送不来，鼠标跟随跟着一起死
                // （v1.0.6 的回归就是这么来的）。
                ms_mask |= (1 << K_CG_EVENT_LEFT_MOUSE_DOWN)
                    | (1 << K_CG_EVENT_LEFT_MOUSE_UP)
                    | (1 << K_CG_EVENT_RIGHT_MOUSE_DOWN)
                    | (1 << K_CG_EVENT_RIGHT_MOUSE_UP)
                    | (1 << K_CG_EVENT_OTHER_MOUSE_DOWN)
                    | (1 << K_CG_EVENT_OTHER_MOUSE_UP);
            }
            let mask = kb_mask | ms_mask;

            let ctx = Box::into_raw(Box::new(TapContext {
                app,
                stop_flag,
                want_keyboard,
                want_mouse,
                tap: std::ptr::null_mut(),
                last_move: Instant::now(),
                pressed: HashMap::new(),
                last_flags: 0,
                stats_key,
                stats_mouse,
                hotkeys,
                remap,
            }));

            // tap 放在 **session** 层（kCGSessionEventTap）。
            //
            // 为什么不是 HID 层（kCGHIDEventTap）：
            //   Apple 文档明说 —— 只有 root 进程才能把 tap 放在 HID 层，
            //   普通用户调 CGEventTapCreate 拿到的就是 NULL。
            //   session 层是普通 app 的正解（KeyCastr / PopClip 都用这个）。
            //
            // options = ListenOnly：我们只看不改，不需要辅助功能权限。
            let mut tap = CGEventTapCreate(
                K_CG_SESSION_EVENT_TAP,
                K_CG_HEAD_INSERT_EVENT_TAP,
                K_CG_EVENT_TAP_OPTION_LISTEN_ONLY,
                mask,
                tap_callback,
                ctx as *mut c_void,
            );
            let mut keyboard_blocked = false;
            let mut mouse_blocked = false;

            // 建不起来就**先保键盘**。
            //
            // 光标**位置**走 main.rs 的 16ms 轮询（零授权），
            // 所以 tap 这一路整条丢掉，最多是「点别处时爪子不按下去」；
            // 键盘可不能丢 —— 它是唯一真正只能靠 tap 的功能。
            //
            // ⚠️ 老代码退的是「只装鼠标」，等于把键盘直接扔了：
            //    v1.0.6 的键盘全程没响、鼠标也跟着死，就是这么来的。
            if tap.is_null() && need_kb && want_mouse {
                tap = CGEventTapCreate(
                    K_CG_SESSION_EVENT_TAP,
                    K_CG_HEAD_INSERT_EVENT_TAP,
                    K_CG_EVENT_TAP_OPTION_LISTEN_ONLY,
                    kb_mask,
                    tap_callback,
                    ctx as *mut c_void,
                );
                if !tap.is_null() {
                    // 这条 tap 收不到鼠标按键，别让回调以为能收到。
                    (*ctx).want_mouse = false;
                    mouse_blocked = true;
                }
            }
            // 连「只要键盘」都不行 → 退到只装鼠标，并且**如实上报**键盘被挡。
            if tap.is_null() && need_kb {
                tap = CGEventTapCreate(
                    K_CG_SESSION_EVENT_TAP,
                    K_CG_HEAD_INSERT_EVENT_TAP,
                    K_CG_EVENT_TAP_OPTION_LISTEN_ONLY,
                    ms_mask,
                    tap_callback,
                    ctx as *mut c_void,
                );
                if !tap.is_null() {
                    // 这条 tap 收不到键盘，别让回调以为能收到。
                    (*ctx).want_keyboard = false;
                    keyboard_blocked = true;
                }
            }

            crate::config::debug_log(&format!(
                "macos tap start: listen={} trusted={} tap_ok={} want_kb={} want_ms={} kb_blocked={} ms_blocked={}",
                can_listen(),
                is_trusted(),
                !tap.is_null(),
                want_keyboard,
                want_mouse,
                keyboard_blocked,
                mouse_blocked
            ));
            if tap.is_null() {
                (*ctx).stop_flag.store(true, Ordering::Relaxed);
                let _ = tx.send(TapStart {
                    run_loop: 0,
                    keyboard_blocked: need_kb,
                    mouse_blocked: want_mouse,
                });
                let _ = Box::from_raw(ctx);
                return;
            }
            (*ctx).tap = tap;
            let src = CFMachPortCreateRunLoopSource(std::ptr::null(), tap, 0);
            let rl = CFRunLoopGetCurrent();
            CFRunLoopAddSource(rl, src, kCFRunLoopCommonModes);
            CGEventTapEnable(tap, true);
            let _ = tx.send(TapStart {
                run_loop: rl as usize,
                keyboard_blocked,
                mouse_blocked,
            });
            // ⚠️ 停的时候可能正好卡在这个窗口里（run loop 还没进）：
            //    CFRunLoopStop 对没跑起来的 run loop 是**空操作**，
            //    那样这条线程就永远停不下来（每次重启都漏一条线程 + 一个 mach port）。
            //    所以进 run loop 之前再看一眼 stop_flag。
            if !(*ctx).stop_flag.load(Ordering::Relaxed) {
                CFRunLoopRun();
            }

            CGEventTapEnable(tap, false);
            CFRelease(src as CFTypeRef);
            CFRelease(tap as CFTypeRef);
            let _ = Box::from_raw(ctx);
        });
        rx.recv().ok().filter(|t| t.run_loop != 0)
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
    // `AtomicU32` 只有 Windows 这边用（钩子线程 id / 打字键计数），放在模块里 import，
    // 免得 macOS / Linux 上顶层多一条 unused import 警告。
    use std::sync::atomic::AtomicU32;
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::sync::mpsc;
    use std::time::Instant;
    use windows::Win32::Foundation::{LPARAM, LRESULT, POINT, WPARAM};
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, GetCursorPos, GetMessageW, PostThreadMessageW, SetWindowsHookExW,
        UnhookWindowsHookEx, HC_ACTION, KBDLLHOOKSTRUCT, MSG, MSLLHOOKSTRUCT, WH_KEYBOARD_LL,
        WH_MOUSE_LL, WM_APP, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN,
        WM_MBUTTONUP, WM_MOUSEMOVE, WM_QUIT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SYSKEYDOWN,
        WM_SYSKEYUP, WM_XBUTTONDOWN, WM_XBUTTONUP,
    };

    /// 钩子线程的 id（装好键盘钩子之后才写）—— 重装钩子的请求要 post 到这条线程上。
    static HOOK_TID: AtomicU32 = AtomicU32::new(0);
    /// 键盘钩子现在装没装好。
    static KB_HOOK_READY: AtomicBool = AtomicBool::new(false);
    /// 「收到过几个打字键」的计数（0 = 从没收到过；1 = 装上之后还没人打过字）。
    /// `hook_guard` 用它判断「钩子是不是还活着」。
    static TYPING_TICKS: AtomicU32 = AtomicU32::new(0);
    /// 别的线程请求重装键盘钩子。
    const WM_REHOOK_KB: u32 = WM_APP + 1;

    pub fn kb_hook_ready() -> bool {
        KB_HOOK_READY.load(Ordering::Relaxed)
    }

    pub fn last_typing_tick() -> u32 {
        TYPING_TICKS.load(Ordering::Relaxed)
    }

    /// 请钩子线程把键盘钩子拆掉再装一遍（回到钩子链的最前面）。
    ///
    /// 只在 `hook_guard`（CAD 在前台时）里用。钩子必须由**装它的线程**拆装，
    /// 所以这里只是 post 一条消息过去，真正动手的是那条线程的消息循环。
    pub fn request_kb_rehook() {
        if !KB_HOOK_READY.load(Ordering::Relaxed) {
            return;
        }
        let tid = HOOK_TID.load(Ordering::Relaxed);
        if tid == 0 {
            return;
        }
        unsafe {
            let _ = PostThreadMessageW(tid, WM_REHOOK_KB, WPARAM(0), LPARAM(0));
        }
    }

    struct HookState {
        app: AppHandle,
        last_move: Instant,
        pressed: HashMap<&'static str, Instant>,
        stats_key: Arc<AtomicU64>,
        stats_mouse: Arc<AtomicU64>,
        /// 当前生效的全局快捷键（共享，用户改设置时主线程会换内容）。
        hotkeys: Shared,
        /// 当前按着的修饰键。
        ///
        /// ⚠️ Windows 的键盘事件里没有「现在按着哪些修饰键」这种现成信息，
        ///    得自己跟踪。`WH_KEYBOARD_LL` 是系统级的，keydown / keyup
        ///    都收得到，不会像窗口焦点那样丢事件。
        mods: Modifiers,
        /// 要不要把按键发给前端（键盘浮窗）。
        ///
        /// 快捷键判定**不看**这个 —— 钩子只是为了快捷键装着的时候，
        /// 也不该把每个按键都往网页里发（那是白白的开销）。
        want_keyboard: bool,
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
            if is_down || is_up {
                if is_down {
                    // 键盘钩子自愈（`hook_guard`）：记一笔「真的收到过一个打字键」。
                    // 放在 `vk_to_code` 之前 —— 认不认得出键名跟「钩子活没活着」无关。
                    let mapped_vk = if kb.vkCode == 0x0D && (kb.flags.0 & 0x01) != 0 {
                        0x10D // 小键盘回车
                    } else {
                        kb.vkCode
                    };
                    let ctrl_down = HOOK_STATE.with(|cell| {
                        cell.borrow()
                            .as_ref()
                            .map(|st| st.mods.ctrl)
                            .unwrap_or(false)
                    });
                    if crate::hook_guard::is_confirming_typing_key(
                        msg,
                        mapped_vk,
                        kb.flags.0,
                        ctrl_down,
                    ) {
                        // 0 是「从没收到过」，所以跳过 0。
                        let next = TYPING_TICKS.load(Ordering::Relaxed).wrapping_add(1);
                        TYPING_TICKS.store(next.max(1), Ordering::Relaxed);
                    }
                }
                if let Some(key_code) = vk_to_code(kb.vkCode, kb.scanCode, kb.flags.0) {
                    HOOK_STATE.with(|cell| {
                        if let Some(st) = cell.borrow_mut().as_mut() {
                            let now = Instant::now();

                            // 全局快捷键：先把修饰键状态更新一下，再判组合键。
                            let mut mods = st.mods;
                            mods.apply(key_code, is_down);
                            st.mods = mods;
                            if let Some(action) = st.hotkeys.match_key(key_code, mods, is_down) {
                                run_hotkey(&st.app, action);
                            }

                            // 键盘浮窗没开的话，后面那些发给前端的事件就别发了 ——
                            // 钩子只是因为「有快捷键」才装着的。
                            if !st.want_keyboard {
                                return;
                            }

                            if is_down {
                                let skip = st
                                    .pressed
                                    .get(key_code)
                                    .map(|t| now.duration_since(*t).as_millis() < 2000)
                                    .unwrap_or(false);
                                if !skip {
                                    st.pressed.insert(key_code, now);
                                    // 计数放在**真的发出去**的地方 ——
                                    st.stats_key.fetch_add(1, Ordering::Relaxed);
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
                                st.stats_key.fetch_add(1, Ordering::Relaxed);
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
                            st.stats_mouse.fetch_add(1, Ordering::Relaxed);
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
                            // 按键事件也计数 —— macOS 那边就是这么数的，
                            // 两个平台的计数口径得一样才好横向比。
                            st.stats_mouse.fetch_add(1, Ordering::Relaxed);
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

    /// 钩子起来之后的结果。
    pub struct HookStart {
        pub thread_id: u32,
        /// SetWindowsHookEx 到底成没成。
        ///
        /// ⚠️ 失败时线程照样起来了（它就闲在 GetMessageW 里）——
        ///    不把返回值带出去的话，「没装上」这件事永远不会被知道，
        ///    用户只看到「全局跟随没反应」却没有任何提示。
        pub keyboard_ok: bool,
        pub mouse_ok: bool,
    }

    pub fn start(
        app: AppHandle,
        stop_flag: Arc<AtomicBool>,
        want_keyboard: bool,
        want_mouse: bool,
        stats_key: Arc<AtomicU64>,
        stats_mouse: Arc<AtomicU64>,
        hotkeys: Shared,
        hotkey_kb: bool,
    ) -> Option<HookStart> {
        let (tx, rx) = mpsc::channel::<HookStart>();
        std::thread::spawn(move || unsafe {
            let tid = GetCurrentThreadId();
            HOOK_STATE.with(|cell| {
                *cell.borrow_mut() = Some(HookState {
                    app,
                    last_move: Instant::now(),
                    pressed: HashMap::new(),
                    stats_key,
                    stats_mouse,
                    hotkeys,
                    mods: Modifiers::default(),
                    want_keyboard,
                });
            });
            // ⚠️ 键盘钩子在**有快捷键**的时候也要装 ——
            //    用户只想用快捷键、不想看键盘浮窗时，
            //    钩子不装的话快捷键永远是死的。
            //
            //    Windows 这边不需要任何授权，装一个低级键盘钩子的代价
            //    也就一点点（回调里啥也不干，就等着匹配组合键）。
            let want_kb_hook = want_keyboard || hotkey_kb;
            let mut h_kb = if want_kb_hook {
                SetWindowsHookExW(WH_KEYBOARD_LL, Some(kb_proc), None, 0).ok()
            } else {
                None
            };
            let h_ms = if want_mouse {
                SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), None, 0).ok()
            } else {
                None
            };
            HOOK_TID.store(tid, Ordering::Relaxed);
            KB_HOOK_READY.store(h_kb.is_some(), Ordering::Relaxed);
            TYPING_TICKS.store(1, Ordering::Relaxed);
            let _ = tx.send(HookStart {
                thread_id: tid,
                keyboard_ok: !want_kb_hook || h_kb.is_some(),
                mouse_ok: !want_mouse || h_ms.is_some(),
            });
            let mut msg = MSG::default();
            while !stop_flag.load(Ordering::Relaxed) && GetMessageW(&mut msg, None, 0, 0).as_bool()
            {
                if msg.message == WM_REHOOK_KB {
                    // 键盘钩子自愈（`hook_guard`）：拆掉再装一遍 → 回到钩子链的最前面。
                    // 之前的证据作废，重新数打字键。
                    if let Some(h) = h_kb.take() {
                        let _ = UnhookWindowsHookEx(h);
                    }
                    h_kb = SetWindowsHookExW(WH_KEYBOARD_LL, Some(kb_proc), None, 0).ok();
                    KB_HOOK_READY.store(h_kb.is_some(), Ordering::Relaxed);
                    TYPING_TICKS.store(1, Ordering::Relaxed);
                    crate::config::debug_log(&format!(
                        "win32: 键盘钩子已重装 ok={}",
                        h_kb.is_some()
                    ));
                }
            }
            // 只清自己这一份 —— 旧线程退出时可能已经有新线程接管了。
            let _ = HOOK_TID.compare_exchange(tid, 0, Ordering::Relaxed, Ordering::Relaxed);
            if HOOK_TID.load(Ordering::Relaxed) == 0 {
                KB_HOOK_READY.store(false, Ordering::Relaxed);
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
