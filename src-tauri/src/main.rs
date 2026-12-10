#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod agent;
mod agent_window;
mod audio;
mod config;
mod elevate;
mod hotkey;
mod hook_guard;
mod input;
mod ledger;
mod mac_remap;
mod mcp;
mod power;
mod sanitize;
mod secret;
mod updater;

use agent::{
    agent_install_hook, agent_jump, agent_prompt_for_ai, agent_status, agent_uninstall_hook,
    inbox_list, inbox_open, inbox_resolve, AgentHub,
};
use config::{
    debug_log, get_worn_skin, load_config, read_skins, save_config, tr, write_skins, Config,
    Position,
};
use input::{get_cursor_pos, open_permission_settings, InputController};
use serde::Serialize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tauri::{
    image::Image,
    tray::{MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent},
    AppHandle, Emitter, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent,
};

const BASE_W: f64 = 420.0;
const BASE_H: f64 = 360.0;
const BRIDGE_JS: &str = include_str!("tauri_bridge.js");
const TRAY_PNG: &[u8] = include_bytes!("../icons/tray.png");

/// 右键菜单窗口的 label。
///
/// ⚠️ 菜单窗口**整个生命周期只建一次**，之后反复 hide / show。
///
/// 之前是「每次右键都新建一个窗口，label 用 menu-1 / menu-2 / …」。
/// 之所以要换 label，是因为 Tauri v2 里 `close()` / `destroy()` 都是
/// **往事件循环投递一条消息**（异步），函数返回时窗口**还在**，
/// 所以「关掉旧的 + 立刻用同一个 label 建新的」必然撞 label。
///
/// 但这个绕法有更贵的问题：**新建 WebView2 窗口这件事本身**在 Windows 上
/// 不能在 UI 线程里做（详见 `build_window_off_ui_thread` 的注释），
/// 而「关旧 + 建新」又必须保证顺序，否则会留下一个关不掉的野窗口。
/// 复用同一个窗口把这两个问题一起解决了：
///   - 不用建新 WebView2 → 不可能触发 wry#583 的死锁；
///   - 不用 destroy → 不用操心异步 close 的顺序；
///   - 顺带还快了：菜单是「show 一个已经加载好的窗口」，不是「现建一个」。
const MENU_LABEL: &str = "menu";

/// 菜单窗口的固定尺寸（逻辑像素）。
const MENU_W: f64 = 216.0;
const MENU_H: f64 = 176.0;

/// 在独立线程上建窗口。
///
/// ⚠️ Windows 上 WebView2 有个著名的死锁（wry#583）：
///    **在 WebView2 自己的回调里同步创建第二个 WebView2，整个 UI 线程会永久卡死。**
///    表现就是「右键弹菜单 → 整个程序卡住」，而且因为卡的是 UI 线程，
///    托盘、菜单、设置页全都点不动了。
///
///    而同步的 `#[tauri::command]` 和托盘事件回调**都跑在 UI 线程上** ——
///    也就是都跑在 WebView2 的 IPC 回调里。所以凡是「要新建窗口」的地方，
///    都必须绕开 UI 线程。
///
///    Tauri 官方也是这么要求的（tauri/src/webview/mod.rs 的注释原文）：
///    > On Windows, this function deadlocks when used in a synchronous command
///    > or event handlers ... You should use `async` commands and separate
///    > threads when creating webviews.
///
///    建好之后 `build()` 立刻返回，窗口真正出现在屏幕上要等事件循环处理完
///    排队的消息 —— 对设置页/演示页/皮肤编辑器这种「开一次用一会儿」的窗口
///    完全无感。
fn build_window_off_ui_thread<F>(f: F)
where
    F: FnOnce() + Send + 'static,
{
    std::thread::spawn(f);
}

/// 取锁。
///
/// 用 `unwrap_or_else(|e| e.into_inner())` 而不是 `unwrap()`：
/// 任何一个线程 panic 之后，这把 Mutex 就被「毒化」，之后每次 `lock()` 都返回 Err。
/// 用 `unwrap()` 的话，一次 panic 会**连锁**把所有用到这把锁的线程全部带走；
/// 再叠加 release profile 的 `panic = "abort"`，就是「整个程序当场闪退」。
/// 这里宁可拿到一把可能不完整的锁，也不让一次 panic 引发连锁反应。
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// 带时间戳的调试日志（毫秒级 Unix 时间）。
fn debug_log_ts(tag: &str) {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    debug_log(&format!("[{}] {}", ms, tag));
}

/// 右键菜单的运行时状态。
struct MenuState {
    /// 当前菜单是不是开着（false = 没开或者已经关掉）
    open: bool,
    /// 菜单窗口刚被显示的时刻 —— 用来挡「刚弹出就被自己的失焦事件关掉」
    shown_at: Option<Instant>,
    /// 菜单当前的**逻辑**矩形 (x, y, w, h) —— 用来判断光标是不是还停在菜单上
    rect: Option<(f64, f64, f64, f64)>,
    /// 菜单是从**哪个点**长出来的（右键的位置，逻辑像素）。
    ///
    /// ⚠️ 尺寸变了要重新摆的时候，得从这个锚点重新算，不能拿上一次摆好的
    ///    左上角再算一遍 —— 那个角已经被夹过 / 翻转过，再夹一次会翻到反方向。
    anchor: Option<(f64, f64)>,
    /// 菜单所在那块屏幕的缩放比（光标物理坐标 -> 逻辑坐标要用）
    scale: f64,
    /// 菜单窗口该多大（逻辑像素）—— 渲染进程量好面板后报上来。
    ///
    /// ⚠️ 以前这里是两个写死的常量（216×176），菜单项一多下面几项就被窗口切掉了。
    ///    菜单项的文字长度随语言变（九种语言），高度也随风格变，
    ///    主进程算不准，所以改成「前端量、后端记」。
    ///    还没量到之前用 [`MENU_W`] × [`MENU_H`] 兜底。
    size: (f64, f64),
    /// 菜单弹出**之前**系统前台窗口的句柄（HWND 存成整数）。
    ///
    /// ⚠️ 为什么存 isize 而不是 HWND：
    ///    HWND 是 windows crate 里的裸指针包装（`*mut c_void`），
    ///    要跨线程共享就得操心 Send/Sync；存成整数这些问题全没了。
    ///
    /// ⚠️ 每次 show 都要更新、close 的时候用完清掉：
    ///    菜单窗口是「常驻 + hide/show」的设计，状态不会随窗口销毁而清空，
    ///    留着旧值的话下次关菜单会把焦点还给一个早就没意义的窗口。
    prev_fg: Option<isize>,
}

struct AppState {
    config: Mutex<Config>,
    input: Mutex<InputController>,
    pet_dragging: AtomicBool,
    /// 拖动改了猫的位置，但还没写进配置文件（拖动中不写盘，松手才写）。
    pet_pos_unsaved: AtomicBool,
    pet_ignoring_mouse: AtomicBool,
    last_secret_state: AtomicBool,
    is_quitting: AtomicBool,
    pet_logical_pos: Mutex<Option<(f64, f64)>>,
    /// 桌宠窗口几何的缓存（物理像素 + 缩放比）。
    ///
    /// ⚠️ 谁要问桌宠窗口在哪，**读这份缓存**，别自己 `win.outer_position()` ——
    ///    那是同步的事件循环往返，而全局输入钩子的回调里一旦阻塞，
    ///    系统的鼠标输入会整体停住（详见 `input::emit_mouse_move` 的注释）。
    ///    写它的只有两处：60Hz 光标线程每 ~240ms 查一次、桌宠窗口的
    ///    Moved / Resized / ScaleFactorChanged 事件。
    pet_geom: Mutex<Option<PetGeometry>>,
    /// 光标下面有没有东西（猫 / 键盘 / 鼠标 / 气泡）—— 渲染进程做射线命中后报上来。
    ///
    /// 空白处要真正穿透，所以裁决不能只看「光标在不在窗口里」（那是整扇矩形）。
    /// 只有渲染进程知道光标下面有没有东西，主进程只能听它的。
    pet_hit_now: AtomicBool,
    /// 上一次收到命中报告的时间（`pet_hit_now` 的有效期从这儿算）。
    pet_hit_at: Mutex<Option<Instant>>,
    headphone_state: Mutex<audio::HeadphoneState>,
    menu: Mutex<MenuState>,
    /// 「暂停监听并隐藏」（防反作弊）。
    paused: AtomicBool,
    /// 用户自己用快捷键 / 菜单把猫藏起来了。
    user_hidden: AtomicBool,
    /// 全屏退让：这一轮是我们把猫藏起来的。
    yielded: AtomicBool,
    /// 气泡留白：桌宠窗口比猫多出来的高度（逻辑像素；0 = 没有）。
    pet_headroom: Mutex<f64>,
}

#[derive(Debug, Clone, Serialize)]
struct MenuItem {
    #[serde(rename = "type")]
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    action: Option<&'static str>,
    /// 右侧显示的快捷键提示（配置里留空 = 用户禁用了这条快捷键，不显示）。
    #[serde(skip_serializing_if = "Option::is_none")]
    accel: Option<String>,
}

/// 菜单右侧那三条快捷键提示：设置 / 隐藏小叽 / 暂停监听。
///
/// 串直接取配置里用户填的那个 —— 设置页能改，也能留空禁用（留空就不显示）。
struct MenuAccels {
    settings: Option<String>,
    toggle_pet: Option<String>,
    toggle_pause: Option<String>,
}

impl MenuAccels {
    fn from_config(cfg: &Config) -> Self {
        let one = |s: &str| {
            let t = s.trim();
            if t.is_empty() {
                None
            } else {
                Some(t.to_string())
            }
        };
        Self {
            settings: one(&cfg.hotkey_open_settings),
            toggle_pet: one(&cfg.hotkey_toggle_pet),
            toggle_pause: one(&cfg.hotkey_toggle_pause),
        }
    }
}

/// 收件箱里现在有几件在等你（菜单最上面那一项的计数）。
///
/// agent 那套没起来 / 没有收件箱就是 0。
fn inbox_total(app: &AppHandle) -> usize {
    app.try_state::<Arc<AgentHub>>()
        .map(|hub| hub.ledger().inbox().total)
        .unwrap_or(0)
}

/// 右键菜单的菜单项。
///
/// ⚠️ 「隐藏小叽」和「暂停监听并隐藏」**不是同一件事**，名字得让人一眼看出来：
///   - 隐藏小叽：只是窗口不显示，键鼠钩子**还挂着** —— 适合「专心干活别看见猫」。
///   - 暂停监听并隐藏：钩子整个卸掉，进程里一个键盘钩子都没有 —— 给反作弊看的。
/// `hidden` / `paused` 决定各自显示哪一句，所以两项的文字都跟着状态走。
///
/// `inbox` 是收件箱里「还需要你」的件数：大于 0 才在最上面加一行。
fn context_menu_items(
    lang: &str,
    paused: bool,
    hidden: bool,
    accels: &MenuAccels,
    inbox: usize,
) -> Vec<MenuItem> {
    let mut items = Vec::new();
    // 收件箱非空才加 —— 平时菜单里不该多一行「还需要你（0）」。
    if inbox > 0 {
        items.push(MenuItem {
            kind: "item",
            label: Some(tr(lang, "menuInbox").replace("{n}", &inbox.to_string())),
            action: Some("inbox"),
            accel: None,
        });
        items.push(MenuItem { kind: "separator", label: None, action: None, accel: None });
    }
    items.push(MenuItem {
        kind: "item",
        label: Some(tr(lang, if hidden { "showPet" } else { "hidePet" }).to_string()),
        action: Some("toggle-pet"),
        accel: accels.toggle_pet.clone(),
    });
    items.push(MenuItem { kind: "item", label: Some(tr(lang, "settings").to_string()), action: Some("settings"), accel: accels.settings.clone() });
    items.push(MenuItem { kind: "item", label: Some(tr(lang, "resetPosition").to_string()), action: Some("reset-position"), accel: None });
    items.push(MenuItem { kind: "item", label: Some(tr(lang, "checkUpdate").to_string()), action: Some("check-update"), accel: None });
    items.push(MenuItem { kind: "separator", label: None, action: None, accel: None });
    items.push(MenuItem {
        kind: "item",
        label: Some(tr(lang, if paused { "resumeListening" } else { "pauseListening" }).to_string()),
        action: Some("toggle-pause"),
        accel: accels.toggle_pause.clone(),
    });
    // 只有 Windows 有「提权」这回事（UIPI：管理员窗口的输入普通进程收不到）。
    #[cfg(target_os = "windows")]
    items.push(MenuItem {
        kind: "item",
        label: Some(tr(lang, "relaunchAdmin").to_string()),
        action: Some("relaunch-admin"),
        accel: None,
    });
    items.push(MenuItem { kind: "item", label: Some(tr(lang, "quit").to_string()), action: Some("quit"), accel: None });
    items
}

/// 绑定的那块显示器（`primary` 或序号）；`free` / 认不出 = None。
fn bound_monitor(app: &AppHandle, spec: &str) -> Option<tauri::Monitor> {
    if spec.is_empty() || spec == "free" {
        return None;
    }
    if spec == "primary" {
        return app.primary_monitor().ok().flatten();
    }
    let idx: usize = spec.parse().ok()?;
    sorted_monitors(app).get(idx).cloned()
}

/// 所有显示器，按（左上角 x、y）排序 —— 序号得稳定，不能靠系统返回的顺序。
fn sorted_monitors(app: &AppHandle) -> Vec<tauri::Monitor> {
    let mut list = app.available_monitors().unwrap_or_default();
    list.sort_by_key(|m| (m.position().x, m.position().y));
    list
}

/// 某块显示器工作区里的默认落点（右下角往里收 32px）。坐标是逻辑像素。
fn position_on(mon: &tauri::Monitor, width: f64, height: f64) -> Position {
    let area = mon.work_area();
    let sf = mon.scale_factor();
    let ax = area.position.x as f64 / sf;
    let ay = area.position.y as f64 / sf;
    let aw = area.size.width as f64 / sf;
    let ah = area.size.height as f64 / sf;
    Position {
        x: ax + aw - width - 32.0,
        y: ay + ah - height - 32.0,
    }
}

fn pet_size(cfg: &Config) -> (f64, f64) {
    (
        (BASE_W * cfg.scale).round(),
        (BASE_H * cfg.scale).round(),
    )
}

fn default_position(app: &AppHandle, width: f64, height: f64) -> Position {
    if let Ok(Some(mon)) = app.primary_monitor() {
        return position_on(&mon, width, height);
    }
    Position { x: 800.0, y: 500.0 }
}

fn is_position_visible(app: &AppHandle, pos: &Position, width: f64, height: f64) -> bool {
    is_position_on(app, None, pos, width, height)
}

/// 位置在不在某块显示器上（`only` = None 表示「任意一块」）。
fn is_position_on(
    app: &AppHandle,
    only: Option<&tauri::Monitor>,
    pos: &Position,
    width: f64,
    height: f64,
) -> bool {
    if !pos.x.is_finite() || !pos.y.is_finite() {
        return false;
    }
    let min_visible = 80.0;
    let on = |mon: &tauri::Monitor| {
        let area = mon.work_area();
        let sf = mon.scale_factor();
        let ax = area.position.x as f64 / sf;
        let ay = area.position.y as f64 / sf;
        let aw = area.size.width as f64 / sf;
        let ah = area.size.height as f64 / sf;
        let overlap_w = (pos.x + width).min(ax + aw) - pos.x.max(ax);
        let overlap_h = (pos.y + height).min(ay + ah) - pos.y.max(ay);
        overlap_w >= min_visible && overlap_h >= min_visible
    };
    match only {
        Some(mon) => on(mon),
        None => {
            if let Ok(monitors) = app.available_monitors() {
                monitors.iter().any(on)
            } else {
                true
            }
        }
    }
}

fn resolve_position(app: &AppHandle, cfg: &mut Config, width: f64, height: f64) -> Position {
    // 绑了显示器：只认那块屏幕上的位置，不在那块屏幕上就落到它的默认位置。
    if let Some(mon) = bound_monitor(app, &cfg.monitor) {
        if let Some(ref saved) = cfg.position {
            if is_position_on(app, Some(&mon), saved, width, height) {
                return saved.clone();
            }
        }
        let pos = position_on(&mon, width, height);
        cfg.position = Some(pos.clone());
        save_config(app, cfg);
        return pos;
    }
    if let Some(ref saved) = cfg.position {
        if is_position_visible(app, saved, width, height) {
            return saved.clone();
        }
        cfg.position = None;
        save_config(app, cfg);
    }
    default_position(app, width, height)
}

fn build_init_script(
    app: &AppHandle,
    window_label: &str,
    open_payload: Option<serde_json::Value>,
) -> String {
    let state = app.state::<AppState>();
    let cfg = lock(&state.config).clone();
    let skins = read_skins(app);
    let skin = get_worn_skin(app, &cfg.skin_id);
    let input_status = lock(&state.input).status();
    let paused = state.paused.load(Ordering::Relaxed);
    let hidden = state.user_hidden.load(Ordering::Relaxed);
    let menu_items = context_menu_items(
        &cfg.language,
        paused,
        hidden,
        &MenuAccels::from_config(&cfg),
        inbox_total(app),
    );
    let headphone_state = lock(&state.headphone_state).clone();

    let cache = serde_json::json!({
        "config": cfg,
        "skins": skins,
        "skin": skin,
        "inputStatus": input_status,
        "menuItems": menu_items,
        "openPayload": open_payload,
        "windowLabel": window_label,
        "headphoneState": headphone_state,
        "paused": paused,
        // 设置页「以管理员身份重启」那一栏要知道自己现在是不是管理员。
        "elevated": elevate::is_elevated(),
        // 应用版本号。设置页的「当前版本 x.y.z」要用 ——
        // 配置里没有这个字段，前端自己也不知道跑的是哪一版。
        "appVersion": app.package_info().version.to_string(),
    });
    format!("window.__LT_CACHE__ = {};\n{}", cache, BRIDGE_JS)
}

fn create_pet_window(app: &AppHandle) {
    if app.get_webview_window("pet").is_some() {
        // 窗口已经在了：要不要显示由 refresh_pet_visibility 说了算
        // （用户隐藏 / 暂停监听 / 全屏退让都可能让它保持隐藏）。
        refresh_pet_visibility(app);
        return;
    }
    let state = app.state::<AppState>();
    let (w, h, pos, always_on_top, theme) = {
        let mut cfg = lock(&state.config);
        let (w, h) = pet_size(&cfg);
        let pos = resolve_position(app, &mut cfg, w, h);
        // 界面风格写进 URL（?theme=）—— 气泡的配色跟着设置页那两套风格走，
        // 头部内联脚本在样式表之前读它，第一帧就是对的（不闪）。
        let theme = if cfg.skin_ui == "doodle" { "doodle" } else { "glass" };
        (w, h, pos, cfg.always_on_top, theme)
    };
    // 新建的窗口没有气泡留白（headroom = 0），所以窗口位置 = 猫画面的位置。
    *lock(&state.pet_logical_pos) = Some((pos.x, pos.y));
    *lock(&state.pet_headroom) = 0.0;
    let init_js = build_init_script(app, "pet", None);

    let builder = WebviewWindowBuilder::new(app, "pet", WebviewUrl::App(format!("pet.html?theme={}", theme).into()))
        .title("小叽")
        .inner_size(w, h)
        .position(pos.x, pos.y)
        .transparent(true)
        .decorations(false)
        .resizable(false)
        .shadow(false)
        .skip_taskbar(true)
        .always_on_top(always_on_top)
        .initialization_script(&init_js);

    if let Ok(win) = builder.build() {
        let _ = win.set_ignore_cursor_events(true);
        state.pet_ignoring_mouse.store(true, Ordering::Relaxed);
        let app_clone = app.clone();
        win.on_window_event(move |event| {
            match event {
                WindowEvent::CloseRequested { api, .. } => {
                    let st = app_clone.state::<AppState>();
                    if !st.is_quitting.load(Ordering::Relaxed) {
                        api.prevent_close();
                        // 被系统要求关闭（Alt+F4 之类）= 用户想把它收起来，
                        // 跟托盘菜单的「显示 / 隐藏」走同一个开关。
                        st.user_hidden.store(true, Ordering::Relaxed);
                        refresh_pet_visibility(&app_clone);
                    }
                }
                // 几何缓存跟着窗口事件走：拖动 / 改大小 / 换到缩放比不同的屏幕
                // 立刻生效，不用等 60Hz 那条线程 ~240ms 一次的刷新。
                WindowEvent::Moved(pos) => {
                    patch_pet_geometry(&app_clone, |g| {
                        g.0 = pos.x;
                        g.1 = pos.y;
                    });
                }
                WindowEvent::Resized(size) => {
                    patch_pet_geometry(&app_clone, |g| {
                        g.2 = size.width;
                        g.3 = size.height;
                    });
                }
                WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                    patch_pet_geometry(&app_clone, |g| g.4 = *scale_factor);
                }
                _ => {}
            }
        });
        // 窗口建出来之后立刻按「该不该显示」摆一次
        // （启动时就处于暂停 / 全屏退让的话，不能先闪一下再藏）。
        refresh_pet_visibility(app);
    }
}

fn create_settings_window(app: &AppHandle) {
    create_settings_window_with(app, None)
}

/// 开设置页。带 open_payload 的话，顺手把那件事也办了。
///
/// ⚠️ 设置页**整个生命周期只建一次**（跟菜单窗口一样），
///    所以「已经开着」的时候不能只 show —— 得把 payload 送进去，
///    否则托盘里的「检查更新」点了没反应。
pub(crate) fn create_settings_window_with(app: &AppHandle, open_payload: Option<serde_json::Value>) {
    if let Some(win) = app.get_webview_window("settings") {
        let _ = win.show();
        let _ = win.set_focus();
        if let Some(payload) = open_payload {
            let _ = win.emit("settings:open", payload);
        }
        return;
    }
    let state = app.state::<AppState>();
    let (theme, title) = {
        let cfg = lock(&state.config);
        let t = if cfg.skin_ui == "doodle" { "doodle" } else { "glass" };
        (t, tr(&cfg.language, "settingsTitle"))
    };
    let init_js = build_init_script(app, "settings", open_payload);
    let url = format!("settings.html?theme={}", theme);
    // ⚠️ 建窗口必须放到独立线程上：同步 command 跑在 UI 线程上，
    //    在那儿建 WebView2 会踩 wry#583 的死锁，整个程序卡住。
    //    详见 `build_window_off_ui_thread`。
    let app = app.clone();
    build_window_off_ui_thread(move || {
        let result = WebviewWindowBuilder::new(&app, "settings", WebviewUrl::App(url.into()))
            .title(title)
            .inner_size(440.0, 560.0)
            .resizable(false)
            .center()
            .initialization_script(&init_js)
            .build();
        match result {
            Ok(win) => {
                let _ = win.set_focus();
            }
            Err(err) => debug_log(&format!("[settings] build failed: {}", err)),
        }
    });
}

fn create_skin_editor_window(app: &AppHandle, base_id: &str) {
    let payload = serde_json::json!({ "baseId": base_id });
    if let Some(win) = app.get_webview_window("skin-editor") {
        let _ = win.show();
        let _ = win.set_focus();
        let _ = win.emit("skin-editor:open", payload);
        return;
    }
    let state = app.state::<AppState>();
    let title = {
        let cfg = lock(&state.config);
        tr(&cfg.language, "skinEditorTitle")
    };
    let init_js = build_init_script(app, "skin-editor", Some(payload));
    let base_id = base_id.to_string();
    // ⚠️ 建窗口必须放到独立线程上 —— 详见 `build_window_off_ui_thread`。
    let app = app.clone();
    build_window_off_ui_thread(move || {
        let result = WebviewWindowBuilder::new(
            &app,
            "skin-editor",
            WebviewUrl::App("skin-editor.html".into()),
        )
        .title(title)
        .inner_size(1240.0, 860.0)
        .min_inner_size(1000.0, 700.0)
        .center()
        .initialization_script(&init_js)
        .build();
        match result {
            Ok(win) => {
                let _ = win.set_focus();
            }
            Err(err) => debug_log(&format!("[skin-editor] build failed: {}", err)),
        }
        let _ = base_id;
    });
}

fn show_demo_window(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("demo") {
        let _ = win.show();
        let _ = win.set_focus();
        return;
    }
    let state = app.state::<AppState>();
    let (theme, title) = {
        let cfg = lock(&state.config);
        let t = if cfg.skin_ui == "doodle" { "doodle" } else { "glass" };
        (t, tr(&cfg.language, "demoTitle"))
    };
    let init_js = build_init_script(app, "demo", None);
    let url = format!("index.html?theme={}", theme);
    // ⚠️ 建窗口必须放到独立线程上 —— 详见 `build_window_off_ui_thread`。
    let app = app.clone();
    build_window_off_ui_thread(move || {
        let result = WebviewWindowBuilder::new(&app, "demo", WebviewUrl::App(url.into()))
            .title(title)
            .inner_size(1040.0, 860.0)
            .center()
            .initialization_script(&init_js)
            .build();
        match result {
            Ok(win) => {
                let _ = win.set_focus();
            }
            Err(err) => debug_log(&format!("[demo] build failed: {}", err)),
        }
    });
}

/// 记下当前系统前台窗口（HWND）。
///
/// ⚠️ 菜单为了收键盘事件（Esc / 方向键）必须自己拿焦点，
///    关菜单的时候不把焦点还回去，用户在密码框里打的字就丢了 ——
///    保密模式的意义打折扣。
///    所以**弹菜单之前**先把当时的前台窗口记下来。
#[cfg(target_os = "windows")]
fn capture_foreground_window() -> Option<isize> {
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_invalid() {
            None
        } else {
            Some(hwnd.0 as isize)
        }
    }
}

/// 非 Windows 上没有 HWND 这回事，记不了。
#[cfg(not(target_os = "windows"))]
fn capture_foreground_window() -> Option<isize> {
    None
}

/// 取窗口所属进程的 PID。
///
/// 用来判断「这个 HWND 是不是我们自己进程的窗口」。
/// 纯 Win32 调用，不用等事件循环 —— 这点很重要：
/// 下面区分自家窗口还要用 Tauri 的 `hwnd()`（同步往返，慢），
/// 而 `SetForegroundWindow` 越早调越容易成功（见 `restore_focus_blocking`）。
#[cfg(target_os = "windows")]
fn window_process_id(raw: isize) -> Option<u32> {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
    let hwnd = HWND(raw as *mut core::ffi::c_void);
    let mut pid: u32 = 0;
    unsafe {
        if GetWindowThreadProcessId(hwnd, Some(&mut pid as *mut u32)) == 0 {
            return None;
        }
    }
    Some(pid)
}

/// 非 Windows 上取不到进程号。
#[cfg(not(target_os = "windows"))]
fn window_process_id(_raw: isize) -> Option<u32> {
    None
}

/// 这个 HWND 是不是我们自己某个窗口？是的话返回它的 label。
///
/// ⚠️ `hwnd()` 是**同步的事件循环往返**（post 一条消息然后等回包），
///    只能从**后台线程**调 —— 在 UI 线程上调就是自己等自己，直接死锁。
#[cfg(target_os = "windows")]
fn own_window_label(app: &AppHandle, raw: isize) -> Option<&'static str> {
    for label in ["pet", "settings", "skin-editor", "demo", MENU_LABEL] {
        if let Some(win) = app.get_webview_window(label) {
            if let Ok(h) = win.hwnd() {
                if h.0 as isize == raw {
                    return Some(label);
                }
            }
        }
    }
    None
}

/// 非 Windows 上认不出自家窗口。
#[cfg(not(target_os = "windows"))]
fn own_window_label(_app: &AppHandle, _raw: isize) -> Option<&'static str> {
    None
}

/// 把键盘焦点还给菜单弹出前的那个窗口。
///
/// ⚠️ 必须放到**后台线程**上做：
///    下面要分「自家窗口 / 别的进程的窗口」，前者得调 Tauri 的 `hwnd()`，
///    那玩意是**同步的事件循环往返**（post 一条消息然后等回包）。
///    `close_context_menu()` 是被同步 command 调到的 —— 同步 command 跑在 UI 线程上，
///    在那儿等事件循环回包就是自己等自己，直接死锁。
///    （同一个坑见 `build_window_off_ui_thread` 的注释。）
fn restore_focus_after_menu(app: &AppHandle, prev_fg: Option<isize>) {
    let Some(raw) = prev_fg else {
        return;
    };
    let app = app.clone();
    std::thread::spawn(move || restore_focus_blocking(&app, raw));
}

/// 真正还焦点的地方（跑在后台线程上）。
fn restore_focus_blocking(app: &AppHandle, raw: isize) {
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{IsWindow, SetForegroundWindow};

        let hwnd = HWND(raw as *mut core::ffi::c_void);
        unsafe {
            // 那个窗口已经被关了 —— 什么都不做。
            if !IsWindow(hwnd).as_bool() {
                return;
            }
        }

        // 自家窗口，还是别的进程的窗口？
        //
        // ⚠️ 用 PID 判（纯 Win32，不用等事件循环）：
        //    分自家窗口还要用 Tauri 的 `hwnd()`（同步往返，慢），
        //    而 `SetForegroundWindow` 越早调越容易成功 ——
        //    Windows 的前台锁规定「拥有前台窗口的进程才能抢前台」，
        //    菜单刚藏起来的时候前台很可能已经易主了。
        if window_process_id(raw) == Some(std::process::id()) {
            // 自家窗口：桌宠**不还**焦点 —— 桌宠抢焦点会让用户在密码框里没法打字；
            // 别的自家窗口（设置页 / 皮肤编辑器…）用 Tauri 的 `set_focus()` 还，
            // 比裸调 SetForegroundWindow 稳。
            if let Some(label) = own_window_label(app, raw) {
                // 菜单本身也不还：它已经藏起来了，focus 一个看不见的窗口没意义。
                if label != "pet" && label != MENU_LABEL {
                    if let Some(win) = app.get_webview_window(label) {
                        let _ = win.set_focus();
                    }
                }
            }
            return;
        }

        // 别的进程的窗口（用户的编辑器、终端……）。
        // SetForegroundWindow 有前台锁限制，失败就静默忽略 —— 抢不到焦点不是错误。
        unsafe {
            let _ = SetForegroundWindow(hwnd);
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (app, raw);
    }
}

/// 关掉当前右键菜单，并把焦点还给菜单弹出前的那个窗口。
///
/// ⚠️ 用 `hide()` 而不是 `close()` / `destroy()`：
///   - `close()` / `destroy()` 在 Tauri v2 里都是**往事件循环投递一条消息**（异步），
///     函数返回时窗口**还在**，「关掉旧的 + 立刻用同一个 label 建新的」必然撞 label；
///   - `destroy()` 还会真的拆掉 WebView2，从 WebView2 自己的回调里调它有死锁风险；
///   - `hide()` 只是把窗口藏起来，WebView2 还活着 —— 下次右键直接 show 出来，
///     **一个 WebView2 都不用新建**，也就彻底避开了 wry#583 的死锁。
///
/// 菜单窗口整个生命周期只建一次，label 恒为 [`MENU_LABEL`]。
fn close_context_menu(app: &AppHandle) {
    let state = app.state::<AppState>();
    let prev_fg = {
        let mut menu = lock(&state.menu);
        menu.open = false;
        // 焦点只还一次：用完就清掉。
        menu.prev_fg.take()
    };
    // ⚠️ 顺序：**先藏菜单，再还焦点**。
    //    反过来的话，正在隐藏的菜单窗口还会继续吃焦点，
    //    焦点刚还回去又被它抢走（Windows 上 hide 是异步生效的）。
    if let Some(win) = app.get_webview_window(MENU_LABEL) {
        let _ = win.hide();
    }
    // 焦点还给菜单弹出前的那个窗口 ——
    // 用户在密码框里打字时点了右键菜单，菜单一关键盘焦点就没了，
    // 接着打字会丢字，保密模式的意义打折扣。
    restore_focus_after_menu(app, prev_fg);
}

/// 只把菜单藏起来，**不还焦点**。
///
/// ⚠️ 用户点菜单外面关菜单时必须走这条：
///    他刚点了别的窗口，那个窗口现在就该有焦点，
///    我们把焦点抢回来等于跟用户作对。
fn hide_menu_only(app: &AppHandle) {
    let state = app.state::<AppState>();
    {
        let mut menu = lock(&state.menu);
        menu.open = false;
        // 焦点不还，记下来的 HWND 也一并作废。
        menu.prev_fg = None;
    }
    if let Some(win) = app.get_webview_window(MENU_LABEL) {
        let _ = win.hide();
    }
}

/// 建菜单窗口（整个进程只建一次）。
///
/// 放在 `setup()` 里、事件循环启动之前 —— 这时候建窗口是安全的：
/// wry#583 的死锁要求「在 WebView2 的回调里建 WebView2」，
/// 而 setup() 既不在回调里，也没有别的 WebView2 在跑。
/// 桌宠窗口 `pet` 也是这么建的，能正常跑出来，说明这条路是通的。
fn create_menu_window(app: &AppHandle) {
    if app.get_webview_window(MENU_LABEL).is_some() {
        return;
    }
    let state = app.state::<AppState>();
    let theme = {
        let cfg = lock(&state.config);
        if cfg.skin_ui == "doodle" { "doodle" } else { "glass" }
    };
    let init_js = build_init_script(app, MENU_LABEL, None);
    let url = format!("menu.html?theme={}", theme);
    let builder = WebviewWindowBuilder::new(app, MENU_LABEL, WebviewUrl::App(url.into()))
        .title("小叽 · 菜单")
        .inner_size(MENU_W, MENU_H)
        .position(0.0, 0.0)
        .transparent(true)
        .decorations(false)
        .resizable(false)
        .shadow(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .visible(false)
        .initialization_script(&init_js);

    match builder.build() {
        Ok(win) => {
            let app_clone = app.clone();
            win.on_window_event(move |event| {
                match event {
                    WindowEvent::Focused(false) => on_menu_blurred(&app_clone),
                    WindowEvent::Focused(true) => debug_log_ts("menu: Focused(true)"),
                    _ => {}
                }
            });
        }
        Err(err) => {
            debug_log(&format!("[menu] build failed: {}", err));
        }
    }
}

fn show_context_menu(app: &AppHandle, screen_x: f64, screen_y: f64) {
    let state = app.state::<AppState>();
    // ⚠️ 焦点要在这之前记：菜单一旦 show 出来就会自己抢焦点，
    //    那时候再问系统「谁是前台窗口」，问到的就是菜单自己了。
    let prev_fg = capture_foreground_window();
    let theme = {
        let cfg = lock(&state.config);
        if cfg.skin_ui == "doodle" { "doodle" } else { "glass" }
    };
    // 菜单窗口是自绘的 HTML，尺寸由渲染进程量好报上来（`menu_resize`）。
    // 报上来之前先用建窗口时的那个大小 —— 菜单项变多 / 换语言后文案变长，
    // 写死尺寸的话底下几项会被窗口切掉（v1.0.10 就是这么翻车的）。
    let (menu_w, menu_h) = lock(&state.menu).size;

    // ---- 定位 ---------------------------------------------------------
    //
    // ⚠️ 缩放比必须用「光标所在那块屏幕」的，不能用主屏的。
    //    多显示器、或者主屏 100% 而副屏 150% 时，按主屏缩放比换算出来的
    //    逻辑坐标会落到别的位置 —— 表现就是「点了没反应 / 菜单跑偏了」。
    //
    // ⚠️ 而且不能问「哪块屏幕的**工作区**包住了这个点」：托盘图标在任务栏上，
    //    任务栏不在工作区里，一块都挑不中（v1.0.11 用户实测：托盘右键的菜单
    //    整块伸到屏幕底下）。所以这里走 `screen_at_point`，按屏幕全尺寸找。
    let screen_scale = screen_at_point(app, screen_x, screen_y)
        .map(|s| s.scale)
        .unwrap_or(1.0);
    let anchor = (screen_x / screen_scale, screen_y / screen_scale);
    let (x, y) = clamp_menu_position(app, anchor.0, anchor.1, menu_w, menu_h);

    // ---- 显示 ---------------------------------------------------------
    //
    // 菜单窗口是复用的：不存在就现建一个（建在独立线程上，见
    // `build_window_off_ui_thread`），存在就直接挪位置 + 显示。
    let Some(win) = app.get_webview_window(MENU_LABEL) else {
        // 菜单窗口还没建出来 —— 建一个。建在独立线程上，避开 wry#583 的死锁。
        let app_clone = app.clone();
        let theme = theme.to_string();
        build_window_off_ui_thread(move || {
            let state = app_clone.state::<AppState>();
            let init_js = build_init_script(&app_clone, MENU_LABEL, None);
            let url = format!("menu.html?theme={}", theme);
            let builder = WebviewWindowBuilder::new(&app_clone, MENU_LABEL, WebviewUrl::App(url.into()))
                .title("小叽 · 菜单")
                .inner_size(MENU_W, MENU_H)
                .position(x, y)
                .transparent(true)
                .decorations(false)
                .resizable(false)
                .shadow(false)
                .always_on_top(true)
                .skip_taskbar(true)
                .initialization_script(&init_js);
            match builder.build() {
                Ok(w) => {
                    let app2 = app_clone.clone();
                    w.on_window_event(move |event| {
                        if let WindowEvent::Focused(false) = event {
                            on_menu_blurred(&app2);
                        }
                    });
                    let _ = w.set_focus();
                    {
                        let mut menu = lock(&state.menu);
                        menu.open = true;
                        menu.shown_at = Some(Instant::now());
                        // 菜单是在后台线程上建出来的，焦点可能还没被抢走，
                        // 但记的还是「弹菜单之前」的那个窗口 —— 不能等建完再记。
                        menu.prev_fg = prev_fg;
                        // 窗口是按兜底尺寸建的；渲染进程量好真实尺寸报上来之后，
                        // `menu_resize` 会按锚点重新摆一次（没有锚点就摆不回去）。
                        menu.rect = Some((x, y, MENU_W, MENU_H));
                        menu.anchor = Some(anchor);
                        menu.scale = screen_scale;
                    }
                }
                Err(err) => debug_log(&format!("[menu] build failed: {}", err)),
            }
        });
        return;
    };

    // 主题可能跟建窗口那一刻不一样（用户在设置页换过风格）——推一次。
    debug_log_ts("menu: show begin");
    let _ = win.emit("ui:theme-changed", theme);
    debug_log_ts("menu: emitted theme");
    let (lang, accels) = {
        let cfg = lock(&state.config);
        (cfg.language.clone(), MenuAccels::from_config(&cfg))
    };
    let paused = state.paused.load(Ordering::Relaxed);
    let hidden = state.user_hidden.load(Ordering::Relaxed);
    let _ = win.emit("menu:items", context_menu_items(&lang, paused, hidden, &accels, inbox_total(app)));
    debug_log_ts("menu: emitted items");
    let _ = win.set_position(tauri::LogicalPosition::new(x, y));
    debug_log_ts("menu: set_position");
    {
        let mut menu = lock(&state.menu);
        menu.open = true;
        menu.shown_at = Some(Instant::now());
        menu.rect = Some((x, y, menu_w, menu_h));
        menu.anchor = Some(anchor);
        menu.scale = screen_scale;
        // 记下「菜单弹出前的前台窗口」，关菜单时还焦点用。
        menu.prev_fg = prev_fg;
    }
    let _ = win.show();
    debug_log_ts("menu: show() returned");
    let _ = win.set_focus();
    debug_log_ts("menu: set_focus() returned");
}

/// 菜单窗口失焦。
///
/// 这里有两个坑，缺一个都会让菜单「弹不出来」或「刚弹出就没」：
///
/// 1. **刚显示时的焦点抖动**：显示菜单的过程中焦点会来回跳，
///    这时候收到的 `Focused(false)` 不是用户点的 —— 直接关的话，
///    菜单会「闪一下就没了」。
/// 2. **自激**：关菜单本身也会引发一次 `Focused(false)`，
///    如果不加判断，就会变成「关 → 失焦 → 再关」的循环。
///
/// 所以要判断两件事：菜单是不是开着，以及它是不是**刚显示**。
fn on_menu_blurred(app: &AppHandle) {
    debug_log_ts("menu: Focused(false)");
    let state = app.state::<AppState>();
    {
        let menu = lock(&state.menu);
        // 菜单没开着 —— 这是我们主动 hide 时收到的，忽略。
        if !menu.open {
            return;
        }
        // 刚显示，焦点还在抖，别关。
        if let Some(t) = menu.shown_at {
            if t.elapsed() < Duration::from_millis(400) {
                return;
            }
        }
    }

    // ⚠️ 焦点被抢走有两种情况，只有一種该关菜单：
    //
    //   1. 用户点了别的窗口 / 别的程序 → 菜单该关；
    //   2. **光标还停在菜单上** —— 这不是用户点了外面，
    //      只是焦点抖了一下。
    //
    // 第 2 种在实际使用里非常常见：菜单是弹在**光标底下**的，
    // 右键按下的一瞬间菜单就出现了，随后的鼠标事件全落在菜单上；
    // 桌宠窗口那边一被激活，菜单就莫名失焦 —— 表现就是「菜单刚弹出就没了」。
    //
    // 判据：失焦时看光标还在不在菜单矩形里。
    // 在 → 当作抖动，不关；不在 → 用户真的点了外面，关掉。
    {
        let menu = lock(&state.menu);
        if let (Some((rx, ry, rw, rh)), Some((cx, cy))) = (menu.rect, get_cursor_pos()) {
            let sf = if menu.scale > 0.0 { menu.scale } else { 1.0 };
            let lx = cx / sf;
            let ly = cy / sf;
            let pad = 8.0;
            if lx >= rx - pad && lx <= rx + rw + pad && ly >= ry - pad && ly <= ry + rh + pad {
                debug_log_ts("menu: blur ignored (cursor is still over the menu)");
                return;
            }
        }
    }

    // ⚠️ 走「只藏不还焦点」那条路：能走到这里说明用户点了菜单外面，
    //    他刚点的那个窗口现在就该有焦点 —— 我们抢回来是在跟用户作对。
    hide_menu_only(app);
}

fn apply_ignore_mouse(app: &AppHandle, win: &WebviewWindow, ignore: bool) {
    let state = app.state::<AppState>();
    let prev = state.pet_ignoring_mouse.swap(ignore, Ordering::Relaxed);
    if prev != ignore {
        debug_log_ts(&format!("pet: set_ignore_cursor_events({})", ignore));
        let _ = win.set_ignore_cursor_events(ignore);
    }
}

/// 桌宠窗口的几何信息（物理像素 + 缩放比）。
type PetGeometry = (i32, i32, u32, u32, f64);

/// 查一次桌宠窗口的几何。
///
/// ⚠️ Tauri 的窗口查询是**同步**的：往事件循环 post 一条消息，然后等回包。
///    60Hz 每帧查三次 = 每秒 250 次事件循环往返。主进程一忙（比如右键弹菜单，
///    要新建一个 WebView2 窗口，几百毫秒），这条线程就整条卡住，
///    鼠标穿透裁决跟着失灵 —— 表现就是「菜单弹出来之后鼠标点不动猫」。
///    所以把查询单独拆出来，让调用方自己决定多久查一次。
fn query_pet_geometry(app: &AppHandle) -> Option<PetGeometry> {
    let geom = (|| {
        let win = app.get_webview_window("pet")?;
        let pos = win.outer_position().ok()?;
        let size = win.outer_size().ok()?;
        let sf = win.scale_factor().ok()?;
        Some((pos.x, pos.y, size.width, size.height, sf))
    })();
    // 顺手刷新缓存 —— 谁查到了新几何，钩子回调那边就立刻能用上
    // （钩子里不能自己查，见 `cached_pet_geometry`）。
    store_pet_geometry(app, geom);
    geom
}

/// 读缓存里的桌宠几何 —— **永不阻塞**，全局输入钩子的回调里也能用
/// （为什么不能自己查窗口，见 `input::emit_mouse_move` 的注释）。
fn cached_pet_geometry(app: &AppHandle) -> Option<PetGeometry> {
    *lock(&app.state::<AppState>().pet_geom)
}

/// 把查到的几何存进缓存。
fn store_pet_geometry(app: &AppHandle, geom: Option<PetGeometry>) {
    *lock(&app.state::<AppState>().pet_geom) = geom;
}

/// 在缓存里就地改（窗口事件用 —— 事件里已经带着新位置/尺寸/缩放比了，
/// 不必再同步查一次窗口）。缓存还是 None 的话什么都不做，
/// 等 60Hz 那条线程下一次查出来。
fn patch_pet_geometry(app: &AppHandle, f: impl FnOnce(&mut PetGeometry)) {
    if let Some(g) = lock(&app.state::<AppState>().pet_geom).as_mut() {
        f(g);
    }
}

/// 用已查好的几何做命中测试（光标是否落在桌宠窗口里）。
fn pet_hit_test(geom: PetGeometry, cx: f64, cy: f64) -> bool {
    let (px, py, pw, ph, sf) = geom;
    #[cfg(target_os = "macos")]
    let (cur_x, cur_y) = (cx * sf, cy * sf);
    #[cfg(not(target_os = "macos"))]
    let (cur_x, cur_y) = (cx, cy);
    let pad = 4.0 * sf;
    cur_x >= px as f64 - pad
        && cur_x <= px as f64 + pw as f64 + pad
        && cur_y >= py as f64 - pad
        && cur_y <= py as f64 + ph as f64 + pad
}

/// 「命中」报告的有效期（毫秒）。
///
/// 两个值：
///   · 没命中之后还要等 150ms 才恢复穿透 —— 光标从猫身上滑到旁边空白的那一下，
///     猫的轮廓在呼吸 / 转头，边缘会抖；没有缓冲就会出现「一会穿透一会不穿透」，
///     点击正好落在穿透的那一瞬间就丢了。
///   · 命中期间每 100ms 由渲染进程续一次期，这里留 500ms —— 是给渲染进程
///     卡一下的余量。光标停在猫身上不动时不会有任何事件，没有这个余量的话
///     窗口会在「穿透 / 不穿透」之间来回闪。
const PET_HIT_GRACE_MS: u64 = 150;
const PET_HIT_HOLD_MS: u64 = 500;

/// 光标下面有没有东西（猫 / 键盘 / 鼠标 / 气泡）—— 渲染进程报上来的。
///
/// 只在**值变了**的时候调（渲染进程那边做了去重），所以光标停在空白处不动时
/// 不会有任何 IPC。
#[tauri::command]
fn pet_hit(app: AppHandle, hit: bool) {
    let state = app.state::<AppState>();
    state.pet_hit_now.store(hit, Ordering::Relaxed);
    *lock(&state.pet_hit_at) = Some(Instant::now());
}

fn update_ignore_from_cursor(app: &AppHandle) {
    update_ignore_with_geometry(app, query_pet_geometry(app));
}

/// 用（可能已经缓存好的）几何做鼠标穿透裁决。
///
/// 裁决是「光标在窗口里 **且** 下面有东西」才接收鼠标 —— 空白处真正穿透。
fn update_ignore_with_geometry(app: &AppHandle, geom: Option<PetGeometry>) {
    let Some(win) = app.get_webview_window("pet") else {
        return;
    };
    let state = app.state::<AppState>();
    if state.pet_dragging.load(Ordering::Relaxed) {
        apply_ignore_mouse(app, &win, false);
        return;
    }
    let Some((cx, cy)) = get_cursor_pos() else {
        return;
    };
    let Some(geom) = geom else {
        return;
    };
    // 穿透锁定：整个窗口一律穿透，按住 Alt / Option 才临时接鼠标。
    // 放在「拖动中」判断之后 —— 锁定时按住 Alt 拖走是允许的。
    if lock(&state.config).click_through_lock && !power::alt_held() {
        apply_ignore_mouse(app, &win, true);
        return;
    }
    let on_object = {
        let hit_now = state.pet_hit_now.load(Ordering::Relaxed);
        let at = *lock(&state.pet_hit_at);
        let hold = if hit_now { PET_HIT_HOLD_MS } else { PET_HIT_GRACE_MS };
        hit_now && at.map(|t| t.elapsed() < Duration::from_millis(hold)).unwrap_or(false)
    };
    apply_ignore_mouse(app, &win, !(pet_hit_test(geom, cx, cy) && on_object));
}

fn apply_login_item(app: &AppHandle, enabled: bool, admin: bool) {
    // 只有 macOS 那一支用得上（它要 AppHandle 拿应用数据目录）。
    let _ = app;
    if cfg!(debug_assertions) {
        return;
    }
    #[cfg(target_os = "windows")]
    {
        // Windows 上的登录项有两种：注册表 Run（普通权限）和计划任务（可带最高权限）。
        // 「以管理员自启」要的是后者 —— 而建计划任务本身需要管理员权限，
        // 所以普通运行时这一步会报 needsElevation：下次以管理员启动时再补上。
        let exe = std::env::current_exe().unwrap_or_default();
        if let Err(e) = elevate::set_autostart(enabled, admin, &exe) {
            debug_log(&format!("autostart: {} (enabled={} admin={})", e, enabled, admin));
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Ok(home) = std::env::var("HOME") {
            let agents = std::path::PathBuf::from(home).join("Library/LaunchAgents");
            // v1.0.5 ~ v1.0.9 用的旧 label —— 留着的话登录时它会跟新的各拉起一次。
            let _ = std::fs::remove_file(agents.join("com.workbuddy.littlething.cat.plist"));
            let plist = agents.join("com.littlething.cat.plist");
            if enabled {
                if let Ok(exe) = std::env::current_exe() {
                    let content = format!(
                        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>com.littlething.cat</string>
  <key>ProgramArguments</key><array><string>{}</string></array>
  <key>RunAtLoad</key><true/>
</dict>
</plist>
"#,
                        exe.display()
                    );
                    if let Some(dir) = plist.parent() {
                        let _ = std::fs::create_dir_all(dir);
                    }
                    let _ = std::fs::write(plist, content);
                }
            } else {
                let _ = std::fs::remove_file(plist);
            }
        }
    }
}

/// 把桌宠窗口摆到「猫画面的左上角 = (x, y)」的位置。
///
/// 窗口 = 猫的画面 + 上方给气泡留的高度（headroom）。
/// 配置里记的 `position` 是**猫画面的左上角**（也就是没有气泡时的窗口位置），
/// 这样气泡来了又走，猫都不会跟着上下跳。
fn place_pet_window(
    app: &AppHandle,
    win: &WebviewWindow,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    headroom: f64,
) {
    let _ = win.set_size(tauri::LogicalSize::new(w, h + headroom));
    let _ = win.set_position(tauri::LogicalPosition::new(x, y - headroom));
    let state = app.state::<AppState>();
    *lock(&state.pet_logical_pos) = Some((x, y - headroom));
    let mut cfg = lock(&state.config);
    cfg.position = Some(Position { x, y });
    save_config(app, &cfg);
}

/// 猫现在该不该在屏幕上。
///
/// 三种「不在」的原因各自独立记着，只有三个都没占才显示：
///   - `user_hidden`：用户自己按了隐藏（快捷键 / 菜单）
///   - `paused`：暂停监听并隐藏（防反作弊）
///   - `yielded`：全屏看视频 / 玩游戏，自动退让
fn refresh_pet_visibility(app: &AppHandle) {
    let state = app.state::<AppState>();
    let paused = state.paused.load(Ordering::Relaxed);
    let yielded = state.yielded.load(Ordering::Relaxed);
    let want = !state.user_hidden.load(Ordering::Relaxed) && !paused && !yielded;
    if let Some(win) = app.get_webview_window("pet") {
        if want {
            let _ = win.show();
        } else {
            let _ = win.hide();
        }
    } else if want {
        // 桌宠窗口没了才需要重建 —— 建窗口不能放在 UI 线程上（wry#583）。
        let app = app.clone();
        build_window_off_ui_thread(move || create_pet_window(&app));
    }
    let _ = app.emit(
        "pet:visibility",
        serde_json::json!({ "visible": want, "paused": paused, "yielded": yielded }),
    );
}

/// 「暂停监听并隐藏」（防反作弊）。
///
/// 真暂停要**把钩子摘掉**：反作弊扫的是「有没有别的进程在挂键盘 / 鼠标钩子」，
/// 只是不处理事件是不够的。所以这里按 (false, false) 重装一次 ——
/// 全局键鼠都摘掉，只留快捷键那一路（否则就没法恢复了）。
///
/// 摘掉之后猫自然不会跟着动，再叠上「隐藏」，屏幕上什么都不留。
pub fn set_paused(app: &AppHandle, paused: bool) {
    let state = app.state::<AppState>();
    if state.paused.swap(paused, Ordering::Relaxed) == paused {
        return;
    }
    let (want_keys, want_mouse) = {
        let cfg = lock(&state.config);
        (cfg.global_keys, cfg.global_mouse)
    };
    {
        let mut ctrl = lock(&state.input);
        if paused {
            ctrl.start(app.clone(), false, false);
        } else {
            ctrl.start(app.clone(), want_keys, want_mouse);
        }
    }
    refresh_pet_visibility(app);
    debug_log(&format!("paused: {}", paused));
}

/// 快捷键 / 菜单：暂停监听并隐藏 ↔ 恢复。
fn toggle_pause(app: &AppHandle) {
    let state = app.state::<AppState>();
    let paused = state.paused.load(Ordering::Relaxed);
    if paused {
        // 恢复时顺手把「用户隐藏」也清掉 —— 否则按了没反应，
        // 用户会以为快捷键坏了。
        state.user_hidden.store(false, Ordering::Relaxed);
    }
    set_paused(app, !paused);
}

/// 全屏退让（power.rs 的 1Hz 线程调）。
fn set_yielded(app: &AppHandle, yielded: bool) {
    let state = app.state::<AppState>();
    if state.yielded.swap(yielded, Ordering::Relaxed) == yielded {
        return;
    }
    refresh_pet_visibility(app);
}

fn power_targets(app: &AppHandle) -> power::Targets {
    let state = app.state::<AppState>();
    let cfg = lock(&state.config);
    power::Targets {
        fullscreen_yield: cfg.fullscreen_yield,
        pause_on_anticheat: cfg.pause_on_anticheat,
    }
}

/// 三个有标题的窗口跟着配置里的语言走。
fn refresh_titles(app: &AppHandle) {
    let lang = lock(&app.state::<AppState>().config).language.clone();
    if let Some(win) = app.get_webview_window("settings") {
        let _ = win.set_title(tr(&lang, "settingsTitle"));
    }
    if let Some(win) = app.get_webview_window("demo") {
        let _ = win.set_title(tr(&lang, "demoTitle"));
    }
    if let Some(win) = app.get_webview_window("skin-editor") {
        let _ = win.set_title(tr(&lang, "skinEditorTitle"));
    }
}

/// 托盘图标只能在 UI 线程上动 —— 语言变了要把 tooltip 换成新的。
///
/// ⚠️ **只换 tooltip，别删了重建**：tray-icon 每次建图标都从进程内计数器取一个
///    新的数字 id（`Shell_NotifyIconW(NIM_ADD)` 不带 GUID），而 Windows 的
///    「任务栏 › 其他系统托盘图标」给**每个新建的图标**记一行（行里留着它的
///    tooltip 和数字 id），删了再建 = 设置页里多一只小叽。
///    实测：同一个 exe 切一次语言就多一行（1.0.10 攒出过 UID=2 和 UID=12 两行）。
///    原地改走的是 `NIM_MODIFY`，图标身份不变，不会多出行。
fn rebuild_tray(app: &AppHandle) {
    let app2 = app.clone();
    let _ = app.run_on_main_thread(move || {
        let lang = lock(&app2.state::<AppState>().config).language.clone();
        refresh_tray(&app2, &lang);
    });
}

/// 让托盘图标跟当前语言对齐 —— 同时保证托盘上**有且只有一只**小叽。
///
/// 「只有一只」是这块代码的全部难点（v1.0.11 的「任务栏两只小猫」）：
///   · Tauri 只把图标记在一个 `Vec<(TrayIconId, ResourceId)>` 里，`build` 一次就
///     `push` 一条、从来不查重，`tray_by_id` 只取第一条 —— 多建的那只永远没人摘。
///   · 实测复现：语言设成「跟随系统」时，前端在**初始化脚本**里就报一次语言
///     （`tauri_bridge.js` 末尾，`__LT_CACHE__.config.language === 'auto'`），
///     这条 IPC 会在 `setup()` 还没跑完（建窗口时主线程在泵消息）就被处理，
///     于是 `rebuild_tray` → 这里先建了第一只；`setup()` 接着又**无条件**建第二只。
///     两只都活着、都归同一个进程管，所以「关掉一只另一只也跟着退出」。
///   · 删了再建也不划算：Windows 的「任务栏 › 其他系统托盘图标」给每个新建的图标记一行。
///
/// 所以句柄自己存一份（`TRAY_ICON`）：**有了就原地刷新**（`NIM_MODIFY`，图标身份不变），
/// 确实丢了才摘干净重建。tray-icon 0.24.2 的 `set_icon` / `set_tooltip` 在
/// `Shell_NotifyIconW` 返回 0 时会给出 `Err` —— 拿这个当「图标还在不在」的判据
/// （睡眠期间 Explorer 重启过，图标注册就失效了）。
///
/// ⚠️ 必须在 **UI 线程**上调用（跟 `build_tray` 一样）。
fn refresh_tray(app: &AppHandle, lang: &str) {
    // 以**我们自己存的句柄**为准（理由见 `TRAY_ICON`）；Tauri 那边只是顺带记一笔，
    // 两边对不上也照常原地刷新 —— 查不到就重建的话，正好是多一只小猫的来源。
    let tray = lock(&TRAY_ICON).clone();
    let in_registry = app.tray_by_id(TRAY_ID).is_some();
    debug_log_ts(&format!(
        "tray: refresh handle={} registry={}",
        tray.is_some(),
        in_registry
    ));
    if let Some(tray) = tray {
        let icon = Image::from_bytes(TRAY_PNG).ok();
        let tip = tr(lang, "trayTip");
        if tray.set_icon(icon).is_ok() && tray.set_tooltip(Some(tip)).is_ok() {
            return;
        }
        debug_log_ts("tray: in-place refresh failed, recreating");
    }
    // 没有 / 丢了：先把壳里和 Tauri 登记表里的旧图标摘干净，再建一只新的。
    remove_tray(app);
    build_tray(app, lang);
}

/// 把托盘图标摘干净（壳里一只都不剩）。
///
/// ⚠️ 两边都得摘：Tauri 的登记表里按 id 记着的条目可能不止一条（历史上重复建过），
///    一条一条摘；我们自己留的句柄放掉之后，最后一个引用没了，
///    tray-icon 的 `Drop` 才会真的 `NIM_DELETE` + `DestroyWindow`。
///
/// ⚠️ 必须在 **UI 线程**上调用（`DestroyWindow` 得在窗口所属线程上做）。
fn remove_tray(app: &AppHandle) {
    for _ in 0..8 {
        if app.remove_tray_by_id(TRAY_ID).is_none() {
            break;
        }
    }
    *lock(&TRAY_ICON) = None;
}

/// 这次保存里**明确给了**的窗口位置（没给 / 给坏了都是 None）。
///
/// 设置页的表单里没有「位置」这一项，所以正常保存不会带它；
/// 带它的只有 MCP 之类的外部调用方 —— 它们给了就应当生效。
fn explicit_position(patch: &serde_json::Value) -> Option<(f64, f64)> {
    let pos = patch.get("position")?;
    let x = pos.get("x")?.as_f64()?;
    let y = pos.get("y")?.as_f64()?;
    if x.is_finite() && y.is_finite() {
        Some((x, y))
    } else {
        None
    }
}

fn apply_config(app: &AppHandle, next: serde_json::Value) {
    let state = app.state::<AppState>();
    let (cfg, hook_changed, want_keys, want_mouse, secret_enabled, keys_enabled, monitor_changed) = {
        let mut cfg = lock(&state.config);
        let was_keys = cfg.global_keys;
        let was_mouse = cfg.global_mouse;
        let was_secret = cfg.secret_mode;
        let was_monitor = cfg.monitor.clone();

        // ⚠️ 合并之后**再**过一遍护栏：补丁里的坏字段只坏它自己，
        //    不会把没改的字段一起带走（旧实现是 `from_value::<Config>`，
        //    一个字段类型不对 → 整个补丁被丢掉，设置页表现为「改了没反应」）。
        *cfg = sanitize::merge_config(&cfg, &next);
        save_config(app, &cfg);
        let changed = was_keys != cfg.global_keys || was_mouse != cfg.global_mouse;
        (
            cfg.clone(),
            changed,
            cfg.global_keys,
            cfg.global_mouse,
            !was_secret && cfg.secret_mode,
            !was_keys && cfg.global_keys,
            was_monitor != cfg.monitor,
        )
    };

    // ⚠️ 保密模式是**运行中**才被打开的 → 这时候补弹一次「辅助功能」授权。
    //    setup() 里那次 prompt 是按启动时的配置来的；
    //    用户当时没开保密模式，那个框就没弹过，
    //    于是 secret.rs 的 AXIsProcessTrusted() 永远返回 false ——
    //    保密模式看着「开着」，其实一直没在探测密码框。
    if secret_enabled {
        input::prompt_permission_if_needed(false, true);
    }

    // 全局快捷键：改了**立刻**生效，不用重启 hook。
    //
    // ⚠️ 这里锁的是 input 的那把锁，但只是换个内容（微秒级），
    //    不会跟输入线程抢 —— 输入线程读的是同一份 `Shared`，
    //    那边只持锁读几个 bool。
    {
        let mut ctrl = lock(&state.input);
        ctrl.set_hotkeys(hotkey::HotkeySet::from_config(
            &cfg.hotkey_open_settings,
            &cfg.hotkey_toggle_pet,
            &cfg.hotkey_toggle_pause,
        ));
        // macOS：修饰键重映射规则（别的平台没有这一路）。
        #[cfg(target_os = "macos")]
        ctrl.set_remap(cfg.mac_remap.clone());
    }

    // MCP 服务端：开关变了才动它。
    // ⚠️ `stop()` 之后旧 listener 不会立刻放掉，所以只在这一处切换，不做「关了马上又开」。
    {
        let want = cfg.mcp_enabled;
        if want != mcp::is_running() {
            if want {
                if let Err(e) = mcp::start(app.clone()) {
                    debug_log(&e);
                }
            } else {
                mcp::stop();
            }
        }
    }

    if hook_changed {
        // ⚠️ 同理：全局键盘也可能是**运行中**才被打开的。
        //    setup() 里那次 prompt 按的是启动时的配置 ——
        //    用户当时没开这个开关，「输入监控」的授权框就一次都没弹过，
        //    于是键盘静悄悄地聋着，用户只会觉得「这功能坏了」。
        //    这里补弹一次（已经授权过的话什么也不会发生）。
        if keys_enabled {
            input::prompt_permission_if_needed(true, false);
        }
        let mut ctrl = lock(&state.input);
        ctrl.start(app.clone(), want_keys, want_mouse);
    }

    if !cfg.secret_mode && state.last_secret_state.swap(false, Ordering::Relaxed) {
        let _ = app.emit(
            "pet:secret-state",
            serde_json::json!({ "isPassword": false, "dir": 1 }),
        );
    }

    apply_login_item(app, cfg.auto_launch, cfg.autostart_admin);
    refresh_titles(app);
    rebuild_tray(app);
    if let Some(win) = app.get_webview_window("pet") {
        let (w, h) = pet_size(&cfg);
        // 窗口上方的气泡留白（逻辑像素）。窗口高度 = 猫的画面 + 这段留白。
        let headroom = *lock(&state.pet_headroom);
        // 窗口变大时**以中心为锚点**长出去，位置跟着挪。
        //
        // 不挪的话，滑杆一动猫就朝右下角跑一大截 ——
        // 那是「左上角钉死 + 画布变大」的必然结果
        // （猫在画布里居中，画布一大，它相对左上角就往右下挪）。
        //
        // 锚在中心之后：水平方向猫正好不动（猫在画面里是居中的）；
        // 垂直方向猫比画面中线略低，最多差 0.07 × 高度变化
        // （1.6 倍时约 15px），看不出来。
        let sf = win.scale_factor().unwrap_or(1.0);
        let mut anchored = None;
        if let (Ok(pos), Ok(size)) = (win.outer_position(), win.outer_size()) {
            let cur_w = size.width as f64 / sf;
            // ⚠️ 这里的 y 是**猫画面**的左上角 —— 窗口比它高出一个 headroom。
            let cur_stage_h = size.height as f64 / sf - headroom;
            let nx = pos.x as f64 / sf + (cur_w - w) / 2.0;
            let ny = pos.y as f64 / sf + headroom + (cur_stage_h - h) / 2.0;
            anchored = Some((nx, ny));
        }
        // 换了绑定的显示器 → 不做中心锚定，直接落到那块屏幕的默认位置。
        // 这次保存里**明确给了**位置的话，以它为准 —— MCP / 脚本会以为「给了就生效」。
        let explicit = explicit_position(&next);
        let (nx, ny) = match (monitor_changed, bound_monitor(app, &cfg.monitor)) {
            // 绑到某块屏幕 → 那块屏幕说了算。
            (true, Some(mon)) => {
                let p = position_on(&mon, w, h);
                (p.x, p.y)
            }
            (_, _) if explicit.is_some() => explicit.unwrap_or((0.0, 0.0)),
            _ => anchored.unwrap_or_else(|| {
                let p = default_position(app, w, h);
                (p.x, p.y)
            }),
        };
        place_pet_window(app, &win, nx, ny, w, h, headroom);
        let _ = win.set_always_on_top(cfg.always_on_top);
        let skin = get_worn_skin(app, &cfg.skin_id);
        let _ = app.emit("pet:skin-cache", skin);
        let _ = app.emit("pet:config", &cfg);
    }
}

fn toggle_pet(app: &AppHandle) {
    let state = app.state::<AppState>();
    let paused = state.paused.load(Ordering::Relaxed);
    let yielded = state.yielded.load(Ordering::Relaxed);
    if paused {
        // 暂停时按「显示 / 隐藏」= 恢复（不然按了没反应）。
        state.user_hidden.store(false, Ordering::Relaxed);
        set_paused(app, false);
        return;
    }
    let visible = !state.user_hidden.load(Ordering::Relaxed) && !yielded;
    state.user_hidden.store(visible, Ordering::Relaxed);
    refresh_pet_visibility(app);
}

fn bring_pet_on_screen(app: &AppHandle) {
    let state = app.state::<AppState>();
    let (w, h, pos, headroom) = {
        let cfg = lock(&state.config);
        let (w, h) = pet_size(&cfg);
        let pos = match bound_monitor(app, &cfg.monitor) {
            Some(mon) => position_on(&mon, w, h),
            None => default_position(app, w, h),
        };
        (w, h, pos, *lock(&state.pet_headroom))
    };
    state.user_hidden.store(false, Ordering::Relaxed);
    if let Some(win) = app.get_webview_window("pet") {
        place_pet_window(app, &win, pos.x, pos.y, w, h, headroom);
        refresh_pet_visibility(app);
    } else {
        // 同上：重建窗口不能放在 UI 线程上（wry#583）。
        let app = app.clone();
        build_window_off_ui_thread(move || create_pet_window(&app));
    }
}

fn broadcast_ui_theme(app: &AppHandle, theme: &str) {
    let val = if theme == "doodle" { "doodle" } else { "glass" };
    // ⚠️ 桌宠窗口也在里面 —— 它带着气泡，气泡的配色跟着界面风格走。
    for label in ["pet", "settings", "skin-editor", "demo", MENU_LABEL] {
        if let Some(win) = app.get_webview_window(label) {
            let _ = win.emit("ui:theme-changed", val);
        }
    }
}

// ==================== Tauri Commands ====================

#[tauri::command]
fn pet_open_settings(app: AppHandle) {
    create_settings_window(&app);
}

#[tauri::command]
fn pet_open_demo(app: AppHandle) {
    show_demo_window(&app);
}

#[tauri::command]
fn pet_show_context_menu(app: AppHandle, x: f64, y: f64) {
    show_context_menu(&app, x, y);
}

#[tauri::command]
fn pet_ignore_mouse(app: AppHandle, ignore: bool) {
    if let Some(win) = app.get_webview_window("pet") {
        // 穿透锁定期间，「别穿透」这个请求直接作废 —— 锁定的意义就是什么都不接。
        let locked = lock(&app.state::<AppState>().config).click_through_lock;
        if !ignore && !locked {
            apply_ignore_mouse(&app, &win, false);
        } else {
            update_ignore_from_cursor(&app);
        }
    }
}

#[tauri::command]
fn pet_drag(app: AppHandle, dx: f64, dy: f64) {
    let state = app.state::<AppState>();
    let allow = lock(&state.config).allow_drag;
    if !allow {
        return;
    }
    state.pet_dragging.store(true, Ordering::Relaxed);
    let Some(win) = app.get_webview_window("pet") else {
        return;
    };
    let mut pos_guard = lock(&state.pet_logical_pos);
    let (cx, cy) = match *pos_guard {
        Some(p) => p,
        None => {
            if let (Ok(p), Ok(sf)) = (win.outer_position(), win.scale_factor()) {
                (p.x as f64 / sf, p.y as f64 / sf)
            } else {
                return;
            }
        }
    };
    let mut nx = cx + dx;
    let mut ny = cy + dy;
    let headroom = *lock(&state.pet_headroom);
    // 绑了显示器：猫的画面不能被拖出那块屏幕（至少留 80px 看得见）。
    let bound = {
        let cfg = lock(&state.config);
        let (w, h) = pet_size(&cfg);
        bound_monitor(&app, &cfg.monitor).map(|mon| {
            let area = mon.work_area();
            let sf = mon.scale_factor();
            (
                area.position.x as f64 / sf,
                area.position.y as f64 / sf,
                area.size.width as f64 / sf,
                area.size.height as f64 / sf,
                w,
                h,
            )
        })
    };
    if let Some((ax, ay, aw, ah, w, h)) = bound {
        // 猫画面的左上角（窗口左上角 + 气泡留白）。
        let sx = nx;
        let sy = ny + headroom;
        let min_x = ax - w + 80.0;
        let max_x = (ax + aw - 80.0).max(min_x);
        let min_y = ay - h + 80.0;
        let max_y = (ay + ah - 80.0).max(min_y);
        nx = sx.clamp(min_x, max_x);
        ny = sy.clamp(min_y, max_y) - headroom;
    }
    *pos_guard = Some((nx, ny));
    let _ = win.set_position(tauri::LogicalPosition::new(nx, ny));
    let mut cfg = lock(&state.config);
    // 配置里记的是猫画面的位置（没有气泡留白时的窗口位置）。
    cfg.position = Some(Position { x: nx, y: ny + headroom });
    // ⚠️ 拖动中**只改内存、不写盘**。
    //    以前每个 pointermove 都 `save_config` 一次（解析路径 + 建目录 + 写文件），
    //    而同步 command 是跑在主线程上的 —— 鼠标一动主线程就在写文件，
    //    窗口跟着一步一顿（表现就是「猫不立刻跟手」）。松手时再写一次，见 `pet_dragging`。
    state.pet_pos_unsaved.store(true, Ordering::Relaxed);
}

#[tauri::command]
fn pet_dragging(app: AppHandle, on: bool) {
    let state = app.state::<AppState>();
    state.pet_dragging.store(on, Ordering::Relaxed);
    if !on && state.pet_pos_unsaved.swap(false, Ordering::Relaxed) {
        // 松手：把拖动期间攒下的位置写进配置文件（整个拖动只写这一次）。
        let cfg = lock(&state.config);
        save_config(&app, &cfg);
    }
    if let Some(win) = app.get_webview_window("pet") {
        if on {
            apply_ignore_mouse(&app, &win, false);
        } else {
            update_ignore_from_cursor(&app);
        }
    }
}

#[tauri::command]
fn pet_quit(app: AppHandle) {
    let state = app.state::<AppState>();
    state.is_quitting.store(true, Ordering::Relaxed);
    // 拖着猫的时候退出：位置还在内存里，先落盘再走。
    if state.pet_pos_unsaved.swap(false, Ordering::Relaxed) {
        let cfg = lock(&state.config);
        save_config(&app, &cfg);
    }
    lock(&state.input).stop();
    // 账本：退出前把还没落盘的会话元数据写掉（`SessionEnd` 之外唯一的立刻落盘点）。
    if let Some(hub) = app.try_state::<Arc<AgentHub>>() {
        hub.ledger().flush();
    }
    app.exit(0);
}

/// 账本里现在有什么（新的在前）。
///
/// 只回那几项元数据 —— 见 `ledger.rs` 顶上的清单。
#[tauri::command]
fn ledger_list(app: AppHandle) -> Vec<ledger::LedgerEntry> {
    app.try_state::<Arc<AgentHub>>()
        .map(|hub| hub.ledger().list())
        .unwrap_or_default()
}

/// 一键清空账本（内存和磁盘上的文件一起清，清完立刻落盘）。
#[tauri::command]
fn ledger_clear(app: AppHandle) -> bool {
    match app.try_state::<Arc<AgentHub>>() {
        Some(hub) => {
            hub.ledger().clear();
            true
        }
        None => false,
    }
}

#[tauri::command]
fn pet_renderer_log(app: AppHandle, message: String) {
    if lock(&app.state::<AppState>().config).debug {
        debug_log(&format!("renderer: {}", message));
    }
}

/// 启动自检标记（C2 冒烟测试）。
///
/// 前端把第一帧画出来之后报一次 `ready`；渲染器起不来、抛异常、着色器编译失败
/// 报 `error`。跟 `pet_renderer_log` 不同，**不受 `config.debug` 开关影响** ——
/// CI 里 `build-support/smoke.mjs` 要靠它在日志里认出「真的跑起来了」。
#[tauri::command]
fn pet_smoke(kind: String, detail: String) {
    debug_log(&format!("smoke: {} {}", kind, detail.replace('\n', " | ")));
}

#[tauri::command]
fn settings_set_language(app: AppHandle, language: String) {
    // 「auto」= 跟随系统；其余必须是白名单里的语言，认不出就退回简体中文。
    let lang = if config::LANGUAGES.contains(&language.as_str()) {
        language
    } else {
        "zh".to_string()
    };
    config::set_ui_language(config::resolve_language(&lang));
    apply_config(&app, serde_json::json!({ "language": lang }));
}

#[tauri::command]
fn settings_save_config(app: AppHandle, next: serde_json::Value) {
    apply_config(&app, next);
    if let Some(win) = app.get_webview_window("settings") {
        let _ = win.close();
    }
}

/// 校验一个快捷键写法，返回规范串。
///
/// ⚠️ 为什么要有这个命令：
///   快捷键的规则**只有一份**，就是 `src-tauri/src/hotkey.rs`。
///   设置页**不要**自己再实现一遍 —— 两份规则迟早会跑偏，
///   跑偏的表现是「设置页说没问题，存进去却不认」，最难查。
///   所以设置页把用户写的原话发过来问一句，规则怎么定的这里说了算。
///
/// 返回 `{ ok: bool, canonical: string, reason: string }`：
/// - ok = true  → canonical 是规范写法（禁用时是空串）
/// - ok = false → reason 是 "bad"（认不出来）或 "needsModifier"（得带修饰键）
#[tauri::command]
fn settings_validate_hotkey(raw: String) -> serde_json::Value {
    match hotkey::parse(&raw) {
        Ok(None) => serde_json::json!({ "ok": true, "canonical": "", "reason": "" }),
        Ok(Some(h)) => serde_json::json!({
            "ok": true,
            "canonical": hotkey::canonical(&h),
            "reason": "",
        }),
        Err(hotkey::ParseError::Bad) => serde_json::json!({
            "ok": false,
            "canonical": "",
            "reason": "bad",
        }),
        Err(hotkey::ParseError::NeedsModifier) => serde_json::json!({
            "ok": false,
            "canonical": "",
            "reason": "needsModifier",
        }),
    }
}

#[tauri::command]
fn settings_save_ui_theme(app: AppHandle, theme: String) {
    let val = if theme == "doodle" { "doodle" } else { "glass" };
    let state = app.state::<AppState>();
    {
        let mut cfg = lock(&state.config);
        if cfg.skin_ui == val {
            return;
        }
        cfg.skin_ui = val.to_string();
        save_config(&app, &cfg);
    }
    broadcast_ui_theme(&app, val);
}

// 桌具配色（键帽 / 键托 / 鼠标身）：独立通道，**立即存盘**。
//
// ⚠️ 为什么不能复用 settings_save_config：
//   那条命令的语义是「设置页保存完毕，把设置窗口关掉」—— 复用了会在
//   用户拖色板的时候把窗口关掉。
//
// ⚠️ 为什么立即存盘、不等用户点「保存」：
//   和「界面风格」一个道理 —— 颜色是「看到什么」而不是「做了什么」。
//   桌宠就开在旁边，拖色板时它实时变色，拖完就是最终结果。
#[tauri::command]
fn settings_save_desk(app: AppHandle, next: serde_json::Value) {
    let cap = sanitize::hex_color(next.get("cap").and_then(|v| v.as_str()), "#fbfbf3");
    let tray = sanitize::hex_color(next.get("tray").and_then(|v| v.as_str()), "#22231f");
    let mouse = sanitize::hex_color(next.get("mouse").and_then(|v| v.as_str()), "#fbfbf3");
    apply_config(
        &app,
        serde_json::json!({ "deskCap": cap, "deskTray": tray, "deskMouse": mouse }),
    );
}

// 颜色只认 #rgb / #rrggbb —— 别的（"red"、空、手改配置写坏的）一律退回默认值。
// 一个坏颜色会让前端的 THREE.Color.set() 抛异常，把整只猫带走。
//
// ⚠️ 实现在 `sanitize::hex_color`（跟配置护栏共用一份，别在这里再抄一遍）。

#[tauri::command]
fn skin_editor_save_config(app: AppHandle, next: serde_json::Value) {
    let theme = next
        .get("skinUi")
        .and_then(|v| v.as_str())
        .unwrap_or("glass");
    settings_save_ui_theme(app, theme.to_string());
}

#[tauri::command]
fn settings_close(app: AppHandle) {
    if let Some(win) = app.get_webview_window("settings") {
        let _ = win.close();
    }
}

#[tauri::command]
fn settings_reset_position(app: AppHandle) {
    bring_pet_on_screen(&app);
}

#[tauri::command]
fn input_open_permission_settings(app: AppHandle) {
    // 打开哪个面板由**当前配置**决定：
    // 开了全局键盘 → 「输入监控」；开了保密模式 → 「辅助功能」。
    // 不用让前端再传一遍 —— 后端本来就知道用户要什么。
    let state = app.state::<AppState>();
    let (want_keys, want_secret) = {
        let cfg = lock(&state.config);
        (cfg.global_keys, cfg.secret_mode)
    };
    open_permission_settings(want_keys, want_secret);
}

#[tauri::command]
fn skin_save_skins(app: AppHandle, text: String) {
    write_skins(&app, &text);
    for label in ["pet", "settings", "skin-editor", "demo"] {
        if let Some(win) = app.get_webview_window(label) {
            let _ = win.emit("settings:skins-changed", &text);
        }
    }
}

#[tauri::command]
fn skin_wear(app: AppHandle, id: String) {
    if id.is_empty() {
        return;
    }
    let state = app.state::<AppState>();
    let cfg = {
        let mut cfg = lock(&state.config);
        cfg.skin_id = id.clone();
        save_config(&app, &cfg);
        cfg.clone()
    };
    if let Some(win) = app.get_webview_window("pet") {
        let skin = get_worn_skin(&app, &id);
        let _ = win.emit("pet:skin-cache", skin);
        let _ = win.emit("pet:config", &cfg);
    }
}

#[tauri::command]
fn skin_removed(app: AppHandle, id: String) {
    let state = app.state::<AppState>();
    let updated = {
        let mut cfg = lock(&state.config);
        if cfg.skin_id != id {
            return;
        }
        cfg.skin_id.clear();
        save_config(&app, &cfg);
        cfg.clone()
    };
    if let Some(win) = app.get_webview_window("pet") {
        let _ = win.emit("pet:skin-cache", serde_json::Value::Null);
        let _ = win.emit("pet:config", &updated);
    }
}

#[tauri::command]
fn skin_open_editor(app: AppHandle, base_id: String) {
    create_skin_editor_window(&app, &base_id);
}

#[tauri::command]
fn skin_editor_close(app: AppHandle) {
    if let Some(win) = app.get_webview_window("skin-editor") {
        let _ = win.close();
    }
}

#[tauri::command]
fn skin_changed(app: AppHandle) {
    let text = read_skins(&app);
    if let Some(win) = app.get_webview_window("settings") {
        let _ = win.emit("settings:skins-changed", &text);
    }
}

#[tauri::command]
fn menu_get_items(app: AppHandle) -> Vec<MenuItem> {
    let state = app.state::<AppState>();
    let (lang, accels) = {
        let cfg = lock(&state.config);
        (cfg.language.clone(), MenuAccels::from_config(&cfg))
    };
    context_menu_items(
        &lang,
        state.paused.load(Ordering::Relaxed),
        state.user_hidden.load(Ordering::Relaxed),
        &accels,
        inbox_total(&app),
    )
}

/// 把菜单窗口的左上角 (x, y) 夹回「点菜单的那块屏幕」的工作区里（贴边时翻到另一边）。
///
/// 坐标是**逻辑**像素，屏幕工作区是物理像素 —— 要除以那块屏幕的缩放比。
/// 找不到 (x, y) 所在的屏幕（显示器摆成奇形怪状时会发生）就原样返回。
fn clamp_menu_position(app: &AppHandle, x: f64, y: f64, w: f64, h: f64) -> (f64, f64) {
    match screen_at_point(app, x, y) {
        Some(screen) => fit_menu((x, y), w, h, screen.work),
        None => (x, y),
    }
}

/// 一块屏幕：缩放比 + **逻辑像素**下的工作区 (x, y, w, h)。
struct ScreenAt {
    scale: f64,
    work: (f64, f64, f64, f64),
}

/// 屏幕上离这个点最近的那块屏幕。
///
/// ⚠️ 按屏幕**全尺寸**找，不是按工作区找 —— 任务栏不在工作区里，
///    而托盘图标正好在任务栏上。只问「哪块工作区包住了这个点」的话，
///    从托盘右键会一块都挑不中，缩放比回落成 1.0、位置也不贴边。
///    一块屏幕的全尺寸都包不住（显示器之间有缝）时，取离得最近的那块。
fn screen_at_point(app: &AppHandle, x: f64, y: f64) -> Option<ScreenAt> {
    let monitors = app.available_monitors().ok()?;
    let mut best: Option<(f64, ScreenAt)> = None;
    for mon in monitors {
        let (px, py) = (mon.position().x as f64, mon.position().y as f64);
        let (pw, ph) = (mon.size().width as f64, mon.size().height as f64);
        // 点在屏幕矩形外时，离它最近的那条边有多远（在里面就是 0）。
        let dx = if x < px {
            px - x
        } else if x > px + pw {
            x - (px + pw)
        } else {
            0.0
        };
        let dy = if y < py {
            py - y
        } else if y > py + ph {
            y - (py + ph)
        } else {
            0.0
        };
        let dist = dx * dx + dy * dy;
        let area = mon.work_area();
        let sf = mon.scale_factor();
        let screen = ScreenAt {
            scale: sf,
            work: (
                area.position.x as f64 / sf,
                area.position.y as f64 / sf,
                area.size.width as f64 / sf,
                area.size.height as f64 / sf,
            ),
        };
        if dist == 0.0 {
            return Some(screen);
        }
        if best.as_ref().map(|(d, _)| dist < *d).unwrap_or(true) {
            best = Some((dist, screen));
        }
    }
    best.map(|(_, screen)| screen)
}

/// 把菜单摆进工作区里，返回它的左上角（逻辑像素）。
///
/// `anchor` 是「菜单从哪儿长出来」的那个点（右键的位置），`work` 是那块屏幕
/// 的工作区。两种情况：
///
/// - **锚点在工作区里**（在猫身上右键）：菜单贴着光标长，伸出去了就翻到光标另一侧。
/// - **锚点不在工作区里**（在托盘图标上右键）：不能原样返回 ——
///   那样菜单会摆在任务栏上、往屏幕底下伸出去（v1.0.11 用户实测）。
///   整个菜单夹进工作区，贴着离光标最近的那条边。
fn fit_menu(anchor: (f64, f64), w: f64, h: f64, work: (f64, f64, f64, f64)) -> (f64, f64) {
    let (ax, ay, aw, ah) = work;
    let (x, y) = anchor;
    let margin = 8.0;
    if x >= ax && x <= ax + aw && y >= ay && y <= ay + ah {
        let mut nx = x;
        let mut ny = y;
        if nx + w > ax + aw - margin {
            nx = (nx - w).max(ax + margin);
        }
        if ny + h > ay + ah - margin {
            ny = (ny - h).max(ay + margin);
        }
        return (nx, ny);
    }
    let min_x = ax + margin;
    let min_y = ay + margin;
    let max_x = ax + aw - margin - w;
    let max_y = ay + ah - margin - h;
    (
        if max_x >= min_x { x.clamp(min_x, max_x) } else { min_x },
        if max_y >= min_y { y.clamp(min_y, max_y) } else { min_y },
    )
}

/// 渲染进程量好菜单面板的实际大小之后报上来，主进程把菜单窗口改成这个尺寸。
///
/// ⚠️ 窗口尺寸以前是写死的（MENU_W × MENU_H），v1.0.10 多加了两项之后
///    底下几项直接被窗口切掉。写死也不对 —— 九种语言里菜单项长短差一倍，
///    两套主题的分隔线粗细也不同，主进程算不准，只有渲染进程能量准。
///    报上来的值会记住，下一次 show 用它来定位和贴边翻转。
#[tauri::command]
fn menu_resize(app: AppHandle, width: f64, height: f64) {
    if !(width.is_finite() && height.is_finite()) {
        return;
    }
    // 夹在合理范围内：再离谱的数也不该把窗口撑得比屏幕还大。
    let w = width.clamp(168.0, 560.0).ceil();
    let h = height.clamp(40.0, 720.0).ceil();
    let state = app.state::<AppState>();
    {
        let mut menu = lock(&state.menu);
        if menu.size == (w, h) {
            return;
        }
        menu.size = (w, h);
    }
    debug_log(&format!("menu: resize {}x{}", w, h));
    let Some(win) = app.get_webview_window(MENU_LABEL) else {
        return;
    };
    let _ = win.set_size(tauri::LogicalSize::new(w, h));
    // 菜单正开着的话，尺寸一变就可能伸到屏幕外面去 —— 按新尺寸重新贴边一次。
    let mut menu = lock(&state.menu);
    if !menu.open {
        return;
    }
    // 按**锚点**（右键的位置）重新算，而不是拿上一次摆好的左上角再算一遍：
    // 那个角已经被夹过 / 翻转过，再夹一次会翻到反方向去。
    if let Some((ax, ay)) = menu.anchor {
        let (nx, ny) = clamp_menu_position(&app, ax, ay, w, h);
        menu.rect = Some((nx, ny, w, h));
        drop(menu);
        let _ = win.set_position(tauri::LogicalPosition::new(nx, ny));
    }
}

#[tauri::command]
fn menu_pick(app: AppHandle, action: String) {
    close_context_menu(&app);
    match action.as_str() {
        "toggle-pet" => toggle_pet(&app),
        "settings" => create_settings_window(&app),
        "reset-position" => bring_pet_on_screen(&app),
        "check-update" => create_settings_window_with(&app, Some(serde_json::json!({ "checkUpdate": true }))),
        "inbox" => create_settings_window_with(&app, Some(serde_json::json!({ "open": "inbox" }))),
        "toggle-pause" => toggle_pause(&app),
        // 提权重启：新的进程起来之前这个旧的得先退（elevate.rs 里新进程在等我们）。
        "relaunch-admin" => match elevate::relaunch_elevated() {
            Ok(()) => pet_quit(app),
            Err(e) => debug_log(&format!("relaunch-admin: {}", e)),
        },
        "quit" => pet_quit(app),
        _ => {}
    }
}

#[tauri::command]
fn menu_close(app: AppHandle) {
    close_context_menu(&app);
}

// ==================== 气泡留白 / 显示器 / 提权 / 语言 ====================

/// 渲染进程量好「气泡要多大地方」之后报上来，主进程把桌宠窗口往上撑高。
///
/// 猫的画面钉在窗口底部（前端 `#stage` 的活），撑出来的留白只在猫头顶 ——
/// 这样气泡叠到第 4 行也不会压到耳朵，窗口一多高猫自己不会上下跳。
#[tauri::command]
fn pet_headroom(app: AppHandle, height: f64) {
    if !height.is_finite() {
        return;
    }
    let state = app.state::<AppState>();
    let (w, h, max) = {
        let cfg = lock(&state.config);
        let (w, h) = pet_size(&cfg);
        (w, h, 240.0 * cfg.scale)
    };
    let want = height.max(0.0).min(max).round();
    let old = {
        let mut guard = lock(&state.pet_headroom);
        if (*guard - want).abs() < 1.0 {
            return;
        }
        let old = *guard;
        *guard = want;
        old
    };
    let Some(win) = app.get_webview_window("pet") else {
        return;
    };
    let sf = win.scale_factor().unwrap_or(1.0);
    let Ok(pos) = win.outer_position() else {
        return;
    };
    // 窗口左上角不动（那是 猫画面顶 − 旧留白），猫画面顶 = 窗口顶 + 新留白。
    place_pet_window(
        &app,
        &win,
        pos.x as f64 / sf,
        pos.y as f64 / sf + old,
        w,
        h,
        want,
    );
}

/// 设置页的「显示器」下拉框要列出所有屏幕。坐标是逻辑像素。
#[tauri::command]
fn settings_monitors(app: AppHandle) -> serde_json::Value {
    let primary = app.primary_monitor().ok().flatten();
    let primary_pos = primary.as_ref().map(|m| (m.position().x, m.position().y));
    let monitors: Vec<serde_json::Value> = sorted_monitors(&app)
        .iter()
        .enumerate()
        .map(|(i, m)| {
            let area = m.work_area();
            let sf = m.scale_factor();
            serde_json::json!({
                "index": i,
                "name": m.name().cloned().unwrap_or_default(),
                "primary": Some((m.position().x, m.position().y)) == primary_pos,
                "x": area.position.x as f64 / sf,
                "y": area.position.y as f64 / sf,
                "width": area.size.width as f64 / sf,
                "height": area.size.height as f64 / sf,
            })
        })
        .collect();
    serde_json::json!({ "monitors": monitors })
}

/// 设置页问「现在是不是管理员」。
/// 以管理员身份重启（Windows）。成功了本进程就该退出 —— 新进程会带
/// `--after-exit <本进程 pid>` 起来，等这边退干净再抢单实例锁。
#[tauri::command]
fn settings_relaunch_admin(app: AppHandle) -> Result<(), String> {
    elevate::relaunch_elevated()?;
    pet_quit(app);
    Ok(())
}

#[tauri::command]
fn settings_elevated_status() -> serde_json::Value {
    serde_json::json!({
        "elevated": elevate::is_elevated(),
        "supported": cfg!(target_os = "windows"),
    })
}

/// MCP 服务端的状态（设置页用）：开着没有、地址和令牌是多少。
#[tauri::command]
fn settings_mcp_status() -> serde_json::Value {
    let running = mcp::is_running();
    serde_json::json!({
        "enabled": running,
        "address": mcp::address(),
        // 令牌只给设置页显示（好让用户贴进 MCP 客户端的配置）；服务没开就不给。
        "token": if running { mcp::token() } else { None },
    })
}

/// 渲染进程上报它实际用的界面语言（配置是「跟随系统」时由它说了算）。
///
/// 后端没有浏览器，读不到 `navigator.language`；「跟随系统」时只有渲染进程知道答案。
/// 每个窗口启动时报一次，值变了才重建托盘和窗口标题。
static REPORTED_LANG: Mutex<Option<&'static str>> = Mutex::new(None);

#[tauri::command]
fn ui_report_language(app: AppHandle, language: String) {
    let lang = config::match_locale(&language);
    let prev = {
        let mut guard = lock(&REPORTED_LANG);
        let prev = *guard;
        *guard = Some(lang);
        prev
    };
    if prev == Some(lang) {
        return;
    }
    config::set_ui_language(lang);
    refresh_titles(&app);
    rebuild_tray(&app);
}

// ==================== macOS 输入诊断 ====================

/// 重建一次输入后端（macOS：CGEventTap）。
///
/// 键盘突然不响应、换了外接键盘、装了 Karabiner 之类的虚拟键盘之后，
/// tap 可能已经被系统关掉了 —— 重连一次比重启整个 app 轻。
#[tauri::command]
fn input_reconnect(app: AppHandle) {
    let state = app.state::<AppState>();
    let (want_keys, want_mouse) = {
        let cfg = lock(&state.config);
        (cfg.global_keys, cfg.global_mouse)
    };
    let mut ctrl = lock(&state.input);
    ctrl.stop();
    ctrl.start(app.clone(), want_keys, want_mouse);
    debug_log("input: reconnect");
}

/// macOS：两种授权各自的状态 + 见过的键盘类型（其它平台是 `null`）。
#[tauri::command]
fn input_diagnostic() -> serde_json::Value {
    input::diagnostic().unwrap_or(serde_json::Value::Null)
}

/// macOS：把本 app 的「输入监控 / 辅助功能」授权重置掉。
#[tauri::command]
fn input_reset_permissions(app: AppHandle) -> Result<String, String> {
    let id = app.config().identifier.clone();
    input::reset_permissions(&id)
}

/// macOS：开 / 关「按下你想改的那颗键」的学习模式。
#[tauri::command]
fn input_learn_modifier(on: bool) {
    input::learn_modifier(on);
}

/// macOS：学习结果 `{ from: 物理键名, device: 键盘类型号 }`。
#[tauri::command]
fn input_learned() -> Option<serde_json::Value> {
    input::learned_modifier()
        .map(|(from, device)| serde_json::json!({ "from": from, "device": device }))
}

// ==================== 自动更新 ====================

/// 问服务器有没有新版本。
///
/// 返回值见 updater::UpdateInfo。
/// 「支不支持」这件事由后端说了算 —— Linux 我们不发能自动装的包，
/// 前端不该自己猜平台。
#[tauri::command]
async fn updater_check(app: AppHandle) -> Result<updater::UpdateInfo, String> {
    updater::check(&app).await
}

/// 下载并安装新版本。
///
/// ⚠️ 这条命令会**换掉用户机器上装着的程序**。
///    只有用户在设置页点了「下载并安装」才会走到这里。
#[tauri::command]
async fn updater_install(app: AppHandle) -> Result<(), String> {
    updater::install(&app).await
}

// ==================== 托盘 / 睡眠唤醒 ====================

/// 托盘图标的 id。
///
/// ⚠️ 必须有 id：睡眠唤醒后要刷新托盘（睡眠期间 Explorer 可能重启过，
///    之前注册的图标就失效了 —— 跟 Windows 的 TaskbarCreated 一个道理）。
///    没有 id 就既找不到也摘不掉旧的，Tauri 内部会同时留着两个图标，
///    表现为「任务栏上多出两只小猫」。
///    但**光有 id 不够** —— Tauri 那边按 id 查只取第一条、第二条永远摘不掉，
///    所以真正保证「只有一只」的是 `TRAY_ICON` + `refresh_tray`。
const TRAY_ID: &str = "main";

/// 我们**自己**留着的那个托盘图标句柄（`build_tray` 建成功后存进来）。
///
/// ⚠️ 为什么不能只靠 Tauri 的 `app.tray_by_id(TRAY_ID)`：
///    Tauri 那边只是把图标按 id 记在一个 `Vec<(TrayIconId, ResourceId)>` 里
///    （tauri 2.11.6 `src/manager/tray.rs`），`TrayIcon::register` 是**往后 push**，
///    从不检查「这个 id 是不是已经有一个了」；`tray_by_id` 只取第一条。
///    所以只要图标被多建一次（哪怕 Tauri 那边查不到旧图标），
///    壳里就多一只小猫，而且**没人能摘掉第一只** ——
///    v1.0.11 实测：同一个进程里有两只（tray-icon 内部 id 2 和 4）。
///    自己拿着句柄的话，`remove_tray` 里放掉最后一个引用，
///    tray-icon 的 `Drop` 才会真的 `NIM_DELETE` + `DestroyWindow`。
static TRAY_ICON: Mutex<Option<TrayIcon<tauri::Wry>>> = Mutex::new(None);

/// 睡多久算「睡过了」（毫秒）。
///
/// 阈值不能太小：机器偶尔卡一下、或者被别的程序短暂挂起，
/// 两次 tick 之间的时间也会拉长。5 秒足够宽松，
/// 又比真实的睡眠（几十秒到几小时）短得多。
const WAKE_GAP_MS: u64 = 5000;

/// 是不是 `--mcp`（stdio 模式）启动的。
///
/// 放进 `AppState` 之前先用一个全局量传一下 —— `main()` 比 `setup()` 早，
/// 那时候还没有 `AppHandle` 可以 `manage`。
static MCP_STDIO: AtomicBool = AtomicBool::new(false);

/// 建一只托盘图标（**无条件**建 —— 调用方 `refresh_tray` 负责保证此刻一只都没有）。
///
/// ⚠️ 抽成函数是有原因的：睡眠唤醒后要重建托盘，
///    重建时得用**完全一样**的 id / 图标 / 提示 / 右键事件，
///    复制一遍代码早晚会跟这边走样。
///
/// ⚠️ 必须在 **UI 线程**上建：托盘图标底层是个隐藏窗口
///    （tray-icon crate 里的 `CreateWindowExW`），
///    窗口的消息要靠它所属线程的消息循环派发 ——
///    在别的线程上建，图标就点不动了。
fn build_tray(app: &AppHandle, lang: &str) {
    let Ok(icon) = Image::from_bytes(TRAY_PNG) else {
        return;
    };
    let app_tray = app.clone();
    let built = TrayIconBuilder::<tauri::Wry>::with_id(TRAY_ID)
        .icon(icon)
        .tooltip(tr(lang, "trayTip"))
        .on_tray_icon_event(move |_tray, event| {
            if let TrayIconEvent::Click {
                button_state: MouseButtonState::Up,
                position,
                ..
            } = event
            {
                // 用事件自带的坐标，而不是现去问系统要光标位置 ——
                // 事件里这个坐标就是点在图标上的那个点，更准。
                debug_log_ts(&format!("tray: click at ({},{})", position.x, position.y));
                show_context_menu(&app_tray, position.x, position.y);
            }
        })
        .build(app);
    match built {
        Ok(tray) => {
            *lock(&TRAY_ICON) = Some(tray);
            debug_log_ts("tray: created");
        }
        Err(e) => debug_log_ts(&format!("tray: create failed: {}", e)),
    }
}

/// 开机以来的毫秒数（Win32）。
#[cfg(target_os = "windows")]
fn tick_count_ms() -> u64 {
    use windows::Win32::System::SystemInformation::GetTickCount64;
    unsafe { GetTickCount64() }
}

/// 非 Windows：拿 Unix 时间凑合一下（同样包含睡眠期间流逝的时间）。
#[cfg(not(target_os = "windows"))]
fn tick_count_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 睡眠/唤醒后的恢复动作。
///
/// 做三件事：
///   · 关掉可能已经僵住的菜单窗口（睡眠期间渲染进程可能卡住）
///   · 刷新托盘图标（睡眠期间 Explorer 可能重启过，图标注册失效了）
///   · 重新算一次鼠标穿透裁决（睡眠时光标位置可能变了）
fn handle_wake_up(app: &AppHandle) {
    debug_log_ts("system: woke up, recovering");

    // 菜单窗口如果还挂着（多半是卡住的），先藏起来。
    // ⚠️ 不还焦点：刚醒过来的时候焦点该在哪由系统说了算，
    //    我们在这儿抢一把，用户刚解锁就看到窗口抢焦点，反而更糟。
    hide_menu_only(app);

    // 穿透状态重新裁决 —— 睡眠时光标可能不在猫身上。
    update_ignore_from_cursor(app);

    // 托盘图标刷新 —— 原地改，图标真丢了才重建（理由见 `refresh_tray`）。
    // ⚠️ 必须在 UI 线程上做：托盘图标底层是个隐藏窗口，
    //    摘掉旧的（DestroyWindow）和建新的都得到它所属的线程上做。
    let lang = lock(&app.state::<AppState>().config).language.clone();
    let app_clone = app.clone();
    let _ = app.run_on_main_thread(move || {
        refresh_tray(&app_clone, &lang);
    });
}

/// 睡眠/唤醒检测线程。
///
/// ⚠️ 为什么不用 Tauri 自带的电源事件：
///    `tauri::RunEvent::Resumed` / `Suspended` 在 **Windows 上压根不会触发** ——
///    wry 只在移动端分支里处理它们（tauri-runtime-wry 的 lib.rs 里有注释说明）。
///    所以只能自己实现：记下上一次的时间戳，醒来时看间隔，
///    间隔超过阈值就认为机器睡过了。
///
/// ⚠️ 用 `GetTickCount64()`（开机以来的毫秒数）而不是 `Instant`：
///    前者**包含睡眠期间流逝的时间**，睡一觉回来间隔直接跳到几万毫秒。
///    （休眠 hibernate 会把计数还原成休眠前的值，表现为计数**倒退**，
///    这种情况也得当成醒过来 —— 见下面的 `now < last`。）
///
/// ⚠️ 这个线程必须是**安静**的：1 秒一次的检测不能刷日志，
///    只有真的检测到「睡过了」才记一行。
fn spawn_wake_detector(app: &AppHandle) {
    let app = app.clone();
    std::thread::spawn(move || {
        let mut last = tick_count_ms();
        loop {
            std::thread::sleep(Duration::from_millis(1000));
            let now = tick_count_ms();
            // 间隔超过阈值 → 机器睡过了；
            // 计数倒退 → 从休眠恢复（系统时间被还原了），也算醒过来。
            let woke = now < last || now - last > WAKE_GAP_MS;
            last = now;
            if woke {
                handle_wake_up(&app);
            }
        }
    });
}

fn main() {
    let args: Vec<String> = std::env::args().collect();

    // ⚠️ hook 模式必须在建 Builder **之前**判掉：
    //    Claude Code 拉起来的这个进程只负责把事件转给正在跑的那只小叽，
    //    绝不能建窗口、跑 setup、抢单实例锁。
    if args.iter().any(|arg| arg == "--agent-hook") {
        // ⚠️ 失败也 exit(0)：hook 报非 0 会打断用户那一轮 Claude Code 对话。
        agent::run_hook_mode();
        std::process::exit(0);
    }

    // 提权重启：新的这个进程是管理员，旧的（没提权的）那个得先退出。
    // 这里等它退干净再继续 —— 否则两个实例会抢单实例锁，
    // 新的那个会被当成「已经在运行」，窗口一个都不出来。
    if let Some(idx) = args.iter().position(|arg| arg == "--after-exit") {
        if let Some(pid) = args.get(idx + 1).and_then(|v| v.parse::<u32>().ok()) {
            elevate::wait_for_exit(pid, Duration::from_secs(20));
        }
    }

    // `--mcp`：MCP 客户端把小叽当子进程拉起来，走 stdio（stdin 一行一个请求，
    // stdout 一行一个响应）。这个模式**不弹窗口、不建托盘**，读完 stdin 就退出。
    //
    // ⚠️ 它必须把整个 Tauri app 建起来（工具要改设置、换皮肤、广播事件），
    //    只是不显示界面 —— 所以不能像 `--agent-hook` 那样在建 Builder 之前判掉。
    // ⚠️ 已经有一个小叽在跑的时候，这个进程会被单实例锁顶掉（客户端收不到任何响应）。
    //    所以常态是 HTTP 那个地址，stdio 只给「没有别的实例在跑」的场景。
    let mcp_stdio = args.iter().any(|arg| arg == "--mcp");
    MCP_STDIO.store(mcp_stdio, Ordering::Relaxed);

    // macOS 上 `set_activation_policy` 要 `&mut App`；别的平台用不到 `mut`，别让编译器念。
    #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
    let mut app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            // 又一个实例被拉起来了（比如用户又双击了一次图标）：
            // 把猫叫出来 —— 「用户隐藏」清掉，但暂停 / 退让状态不动。
            app.state::<AppState>()
                .user_hidden
                .store(false, Ordering::Relaxed);
            refresh_pet_visibility(app);
        }))
        // 自动更新。公钥和服务器地址在 tauri.conf.json 的 plugins.updater 里。
        //
        // ⚠️ 这个插件**必须注册**，哪怕暂时没人点「检查更新」——
        //   不注册的话 `app.updater()` 直接返回 Err，
        //   前端会看到一句莫名其妙的「检查失败」。
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(AppState {
            config: Mutex::new(Config::default()),
            input: Mutex::new(InputController::new()),
            pet_dragging: AtomicBool::new(false),
            pet_pos_unsaved: AtomicBool::new(false),
            pet_ignoring_mouse: AtomicBool::new(true),
            last_secret_state: AtomicBool::new(false),
            is_quitting: AtomicBool::new(false),
            pet_logical_pos: Mutex::new(None),
            pet_geom: Mutex::new(None),
            pet_hit_now: AtomicBool::new(false),
            pet_hit_at: Mutex::new(None),
            headphone_state: Mutex::new(audio::HeadphoneState::default()),
            menu: Mutex::new(MenuState {
                open: false,
                shown_at: None,
                rect: None,
                anchor: None,
                scale: 1.0,
                size: (MENU_W, MENU_H),
                prev_fg: None,
            }),
            paused: AtomicBool::new(false),
            user_hidden: AtomicBool::new(false),
            yielded: AtomicBool::new(false),
            pet_headroom: Mutex::new(0.0),
        })
        .invoke_handler(tauri::generate_handler![
            pet_open_settings,
            pet_open_demo,
            pet_show_context_menu,
            pet_ignore_mouse,
            pet_drag,
            pet_dragging,
            pet_quit,
            pet_renderer_log,
            pet_hit,
            pet_smoke,
            settings_set_language,
            settings_save_config,
            settings_validate_hotkey,
            settings_save_ui_theme,
            settings_save_desk,
            skin_editor_save_config,
            settings_close,
            settings_reset_position,
            input_open_permission_settings,
            skin_save_skins,
            skin_wear,
            skin_removed,
            skin_open_editor,
            skin_editor_close,
            skin_changed,
            menu_get_items,
            menu_pick,
            menu_close,
            menu_resize,
            pet_headroom,
            settings_monitors,
            settings_elevated_status,
    settings_relaunch_admin,
            settings_mcp_status,
            ui_report_language,
            input_reconnect,
            input_diagnostic,
            input_reset_permissions,
            input_learn_modifier,
            input_learned,
            updater_check,
            updater_install,
            agent_status,
            agent_install_hook,
            agent_jump,
            inbox_list,
            inbox_resolve,
            inbox_open,
            ledger_list,
            ledger_clear,
            agent_uninstall_hook,
            agent_prompt_for_ai,
        ])
        .setup(|app| {
            // macOS 的 ActivationPolicy::Accessory 不在这里设 —— 见 main() 末尾的注释：
            // 要等 App 建好、run() 之前再设。

            let handle = app.handle().clone();
            let cfg = load_config(&handle);
            let want_keys = cfg.global_keys;
            let want_mouse = cfg.global_mouse;
            let auto_launch = cfg.auto_launch;
            let auto_admin = cfg.autostart_admin;
            let mcp_enabled = cfg.mcp_enabled;
            let mcp_stdio = MCP_STDIO.load(Ordering::Relaxed);
            let lang = cfg.language.clone();
            // 全局快捷键：用户可能早就改过，按配置里的来（不是写死的默认值）。
            let hotkeys = hotkey::HotkeySet::from_config(
                &cfg.hotkey_open_settings,
                &cfg.hotkey_toggle_pet,
                &cfg.hotkey_toggle_pause,
            );

            {
                let state = handle.state::<AppState>();
                #[cfg(target_os = "macos")]
                lock(&state.input).set_remap(cfg.mac_remap.clone());
                *lock(&state.config) = cfg;
                lock(&state.input).set_hotkeys(hotkeys);
            }

            if !mcp_stdio {
                create_pet_window(&handle);
                // 菜单窗口也只建一次，之后反复 hide / show。
                // 放在 setup() 里建是安全的：这时事件循环还没跑，不在 WebView2 的回调里，
                // 不会踩 wry#583 的死锁。
                create_menu_window(&handle);
                // 冒烟测试的后端标记（build-support/smoke.mjs 在日志里找它）。
                // 有了这一行 = 窗口都建出来了；还缺 `smoke: ready` = 渲染器没起来。
                debug_log("smoke: backend ready");
            }

            // 只为「真要用到」的权限弹框：
            // 全局键盘 → 「输入监控」；保密模式 → 「辅助功能」。
            // 鼠标跟随两种都不需要。
            //
            // ⚠️ 这段**不能**塞进 `if want_keys || want_mouse` 里 ——
            //    只开保密模式、不开全局跟随的用户，也需要「辅助功能」
            //    才能探测密码框。老代码把 prompt 放在那个 if 里面，
            //    这类用户永远拿不到授权框。
            if !mcp_stdio {
                let state = handle.state::<AppState>();
                let want_secret = lock(&state.config).secret_mode;
                input::prompt_permission_if_needed(want_keys, want_secret);

                if want_keys || want_mouse {
                    lock(&state.input).start(handle.clone(), want_keys, want_mouse);
                }
            }

            apply_login_item(&handle, auto_launch, auto_admin);

            // System Tray
            // ⚠️ 走 `refresh_tray`（有就原地刷新，没有才建），不能无条件建：
            //    前端报语言的那条 IPC 可能已经在 `setup()` 跑到这里之前把图标建出来了
            //    （见 `refresh_tray` 的说明），再无条件建一次就是第二只小猫。
            if !mcp_stdio {
                refresh_tray(&handle, &lang);
            }

            // B1 AI 编程伴侣：起本地 socket 服务端 + 建初始状态。
            //
            // ⚠️ 放在 setup 里（而不是 main 里）：这个服务只在「界面已经跑起来」时才有意义，
            //    而且 hook 进程正是靠它写出来的 agent-ipc.json 找到我们的。
            agent::start(&handle);

            // MCP 服务端（HTTP `127.0.0.1:27420/mcp`）：只有用户开了才起。
            if mcp_enabled {
                if let Err(e) = mcp::start(handle.clone()) {
                    debug_log(&e);
                }
            }
            // `--mcp`：另起一条线程读 stdin（不能占主线程 —— 事件循环得留在主线程）。
            // 客户端关了 stdin → `run_stdio` 返回 → 整个进程退出。
            if mcp_stdio {
                let h = handle.clone();
                std::thread::spawn(move || {
                    let code = mcp::run_stdio(h);
                    std::process::exit(code);
                });
            }

            // 前台探测（全屏 / 游戏 / CAD / 反作弊）：1Hz 一条线程。
            // 决定「全屏退让」「自动暂停监听」「降到 30 帧」。
            power::start(&handle);

            // 睡眠/唤醒检测线程 —— 见 spawn_wake_detector 的注释。
            spawn_wake_detector(&handle);

            // 60Hz cursor hit-test fallback for transparent click-through + fallback mousemove
            let app_cursor = handle.clone();
            std::thread::spawn(move || {
                let mut last_cursor: Option<(f64, f64)> = None;
                // 桌宠窗口的几何缓存到本地，4Hz 刷新一次。
                // 理由见 query_pet_geometry 的注释：窗口查询是同步的事件循环往返，
                // 60Hz 每帧查三次会把主进程压垮，主进程一忙鼠标穿透就失灵。
                let mut geom: Option<PetGeometry> = None;
                let mut tick: u32 = 0;
                loop {
                    std::thread::sleep(Duration::from_millis(16));
                    tick = tick.wrapping_add(1);
                    // 暂停监听（防反作弊）时这条线程整个歇着：窗口都藏了，没什么可判的，
                    // 而且反作弊正在扫「谁在读光标」。
                    if app_cursor.state::<AppState>().paused.load(Ordering::Relaxed) {
                        continue;
                    }
                    if tick % 15 == 0 || geom.is_none() {
                        geom = query_pet_geometry(&app_cursor);
                        // 顺手存进全局缓存 —— 全局输入钩子的回调也要用它
                        // （那边绝不能自己同步查窗口，见 input::emit_mouse_move）。
                        store_pet_geometry(&app_cursor, geom);
                    }
                    update_ignore_with_geometry(&app_cursor, geom);
                    let st = app_cursor.state::<AppState>();
                    // 穿透状态下，渲染进程收不到自己的 pointermove（事件都漏到下面的窗口去了），
                    // 得由主进程把光标在窗口里的位置告诉它，它才能判断「光标下面有没有东西」。
                    // ⚠️ 这条流**不依赖**全局鼠标开关 —— 关掉「鼠标跟随」的用户也得能点猫。
                    //    只在「光标在窗口里 + 窗口正穿透」时发，每两拍一次（~33ms）。
                    if tick % 2 == 0 {
                        if let (Some(g), Some((cx, cy))) = (geom, get_cursor_pos()) {
                            if st.pet_ignoring_mouse.load(Ordering::Relaxed)
                                && pet_hit_test(g, cx, cy)
                            {
                                let (px, py, _, _, sf) = g;
                                let (wx, wy) = (px as f64 / sf, py as f64 / sf);
                                #[cfg(target_os = "macos")]
                                let (lx, ly) = (cx - wx, cy - wy);
                                #[cfg(not(target_os = "macos"))]
                                let (lx, ly) = (cx / sf - wx, cy / sf - wy);
                                let _ = app_cursor
                                    .emit("pet:cursor", serde_json::json!({ "x": lx, "y": ly }));
                            }
                        }
                    }
                    let global_mouse = lock(&st.config).global_mouse;
                    // ⚠️ macOS 上**永远**轮询光标位置 ——
                    //    位置用 CGEventGetLocation 拿，不需要任何授权；
                    //    而 tap 的鼠标事件要「辅助功能」，没给就一条都不送。
                    //    老代码把轮询写成「钩子没跑起来才跑」，去掉建 tap 的门槛后
                    //    tap 一定能建 → 轮询被关 → 鼠标跟随整个死掉（v1.0.6 的回归）。
                    //    平台差异见 InputController::cursor_polling_needed 的注释。
                    let need_poll = {
                        let ctrl = lock(&st.input);
                        ctrl.cursor_polling_needed()
                    };
                    if global_mouse && need_poll {
                        if let Some((cx, cy)) = get_cursor_pos() {
                            let moved = last_cursor
                                .map(|(lx, ly)| (cx - lx).abs() >= 0.5 || (cy - ly).abs() >= 0.5)
                                .unwrap_or(true);
                            if moved {
                                last_cursor = Some((cx, cy));
                                // 计数也得在这儿补一份 ——
                                // macOS 上光标位置不是 tap 发出来的。
                                lock(&st.input).note_mouse_move();
                                input::emit_mouse_move(&app_cursor, cx, cy);
                            }
                        }
                    }
                }
            });

            // 250ms secret mode probe + auto-retry input hook when permission is granted
            let app_secret = handle.clone();
            std::thread::spawn(move || {
                let mut tick: u32 = 0;
                // 上一拍看到的「有没有系统授权」。用来发现「用户刚刚授权了」。
                let mut last_perm_ok: Option<bool> = None;
                // 连续失败了几次 → 决定退避多久（别每 250ms 重建一次 tap）。
                let mut fail_streak: u32 = 0;
                loop {
                    std::thread::sleep(Duration::from_millis(250));
                    tick = tick.wrapping_add(1);
                    let state = app_secret.state::<AppState>();
                    let (secret_on, want_keys, want_mouse) = {
                        let cfg = lock(&state.config);
                        (cfg.secret_mode, cfg.global_keys, cfg.global_mouse)
                    };
                    // 权限状态变了就把新状态推给前端 ——
                    // 用户在系统设置里把开关打开之后，设置页上的提示要立刻消失，
                    // 不然他只会看到「还是缺授权」，以为没生效。
                    let status_pair = {
                        let mut ctrl = lock(&state.input);
                        // ⚠️ 判据从 is_trusted()（辅助功能）换成了 has_permission()
                        //    （macOS 上 = 「输入监控」）。
                        //    辅助功能是保密模式要的，跟能不能读全局键盘是两回事；
                        //    老代码拿它当门槛，结果「没给辅助功能 → 整个 tap 不建」。
                        let perm_ok = ctrl.has_permission();
                        // 用户**刚刚**在「系统设置」里给了授权。
                        let granted_now = perm_ok && last_perm_ok == Some(false);
                        last_perm_ok = Some(perm_ok);
                        if granted_now {
                            // 记下「授权是这次运行中途才拿到的」——
                            // macOS 上这种授权光重建 tap 不一定够，
                            // 可能还得退出并重开一次小叽才放行。
                            // 有了这个时间戳，状态里才能给出**准确**的提示，
                            // 不会去打扰那些「启动之前就授过权」的用户。
                            ctrl.note_permission_granted();
                        }
                        let paused = state.paused.load(Ordering::Relaxed);
                        if paused {
                            // 暂停期间只留快捷键那一路钩子；它要是没建起来就退避重试，
                            // 不然用户按「恢复」键没反应。
                            if !ctrl.is_running() && perm_ok && tick % 8 == 0 {
                                ctrl.start(app_secret.clone(), false, false);
                            }
                        } else if want_keys || want_mouse {
                            if granted_now {
                                // ⚠️ 必须重建一次 hook。
                                //    原来那条 tap 是在没授权的时候建的，macOS 不会
                                //    让它凭空开始送键盘事件 —— 不重建的话，用户明明
                                //    已经给了权限，键盘还是没反应。
                                ctrl.start(app_secret.clone(), want_keys, want_mouse);
                                fail_streak = 0;
                            } else if !ctrl.is_running() && perm_ok {
                                // 退避：2s → 4s → 8s → 16s → 封顶 30s。
                                // 一直重试下去会白开一堆线程，用户又改不了什么；
                                // 但也不能就此放弃 —— 权限随时可能给。
                                let wait_ticks = (1u32 << fail_streak.min(4)).max(1) * 8;
                                if tick % wait_ticks == 0 {
                                    ctrl.start(app_secret.clone(), want_keys, want_mouse);
                                    if ctrl.is_running() {
                                        fail_streak = 0;
                                    } else {
                                        fail_streak = fail_streak.saturating_add(1);
                                    }
                                }
                            }
                        } else {
                            fail_streak = 0;
                        }
                        // ⚠️ 状态要在**重建之后**再取一次。
                        //    不然推给前端的是「重建前」的样子：
                        //    用户刚点完授权，看到的却是上一轮的「启动失败」红条。
                        let changed = ctrl.status_change();
                        // 顺手留一份完整快照 —— 下面要定期推，
                        // 好让设置页上的统计数字（收到几个键、几个鼠标事件）是活的。
                        (changed, ctrl.status())
                    };
                    // 状态有变化 → 立刻推。
                    // 没有变化 → 每 8 拍（≈2 秒）推一次快照，
                    // 让「收到几个键 / 几个鼠标事件」这类数字保持新鲜。
                    let payload = match status_pair.0 {
                        Some(st) => Some(st),
                        None => {
                            if tick % 8 == 0 {
                                Some(status_pair.1)
                            } else {
                                None
                            }
                        }
                    };
                    if let Some(status) = payload {
                        let _ = app_secret.emit("input:status-changed", status);
                    }
                    if secret_on && !state.paused.load(Ordering::Relaxed) {
                        if let Some(res) = secret::probe_password_field() {
                            let prev = state
                                .last_secret_state
                                .swap(res.is_password, Ordering::Relaxed);
                            if prev != res.is_password {
                                // 密码框在猫的哪一侧 → 猫往反方向扭头。
                                // 几何读缓存（不阻塞）；还没有缓存就按「在右边」处理。
                                let dir = match cached_pet_geometry(&app_secret) {
                                    Some((px, _, w, _, _sf)) => {
                                        // macOS 的光标坐标是逻辑点、窗口几何是物理像素 → 要除以缩放比；
                                        // Windows 两边都是物理像素，缩放比用不上。
                                        #[cfg(target_os = "macos")]
                                        let sf = _sf;
                                        #[cfg(target_os = "macos")]
                                        let cx = px as f64 / sf + (w as f64 / sf) / 2.0;
                                        #[cfg(not(target_os = "macos"))]
                                        let cx = px as f64 + w as f64 / 2.0;
                                        if res.cursor_x >= cx { 1 } else { -1 }
                                    }
                                    None => 1,
                                };
                                // cursorX：光标的**系统**坐标（Windows 物理像素 / macOS 逻辑点）。
                                // 演示窗口里那只猫不在桌宠窗口的位置上，它拿这个坐标按自己的位置重算方向。
                                let _ = app_secret.emit(
                                    "pet:secret-state",
                                    serde_json::json!({
                                        "isPassword": res.is_password,
                                        "dir": dir,
                                        "cursorX": res.cursor_x,
                                    }),
                                );
                            }
                        }
                    }
                }
            });

            // Headphone + Now Playing / Lyrics + 音符 polling thread
            //
            // ⚠️ 两件事共用一次探测，但**开关是分开的**：
            //   - headphone_mode：插了耳机才戴耳机、才飘歌词 → 要 now-playing（贵）
            //   - float_notes：机器在出声就飘音符 → 只要 audio_active（便宜）
            // 所以耳机模式关掉**不等于**可以停探测 ——
            // 音符模式还开着的时候，得知道「现在有没有声音」。
            let app_audio = handle.clone();
            std::thread::spawn(move || {
                let mut tick: u32 = 0;
                loop {
                    let (hp_on, notes_on) = {
                        let state = app_audio.state::<AppState>();
                        let cfg = lock(&state.config);
                        (cfg.headphone_mode, cfg.float_notes)
                    };
                    if hp_on || notes_on {
                        // now-playing 只在耳机模式下取（要标题和歌词，贵）；
                        // 音符模式用不上那些。
                        let fetch_np = hp_on && tick % 2 == 0;
                        let next = audio::poll_headphone_state(fetch_np);
                        let st = app_audio.state::<AppState>();
                        let mut guard = lock(&st.headphone_state);
                        let changed = if fetch_np {
                            *guard != next
                        } else {
                            guard.connected != next.connected
                                || guard.device_name != next.device_name
                                || guard.audio_active != next.audio_active
                        };
                        if changed {
                            if fetch_np {
                                *guard = next.clone();
                            } else {
                                guard.connected = next.connected;
                                guard.device_name = next.device_name;
                                guard.audio_active = next.audio_active;
                                if !next.connected || !hp_on {
                                    guard.playing = false;
                                    guard.title.clear();
                                    guard.artist.clear();
                                    guard.lyrics.clear();
                                }
                            }
                            let snapshot = guard.clone();
                            drop(guard);
                            let _ = app_audio.emit("pet:headphone-state", &snapshot);
                        }
                    } else {
                        let st = app_audio.state::<AppState>();
                        let mut guard = lock(&st.headphone_state);
                        if *guard != audio::HeadphoneState::default() {
                            *guard = audio::HeadphoneState::default();
                            let snapshot = guard.clone();
                            drop(guard);
                            let _ = app_audio.emit("pet:headphone-state", &snapshot);
                        }
                    }
                    tick = tick.wrapping_add(1);
                    std::thread::sleep(Duration::from_millis(1200));
                }
            });

            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building LittleThing");

    // macOS：`ActivationPolicy::Accessory` 要对**已建好的 App** 设，而且得在 `run()` 之前 ——
    // 这样 tao 启动事件循环、配置 NSApp 的时候它已经生效。
    // 放在 `.setup()` 里的话，窗口是按「普通 app」的身份建出来的，
    // 之后才切成 Accessory，容易卡在别的 Space 上（KuroCat #228 修的就是这个）。
    #[cfg(target_os = "macos")]
    let _ = app.set_activation_policy(tauri::ActivationPolicy::Accessory);
    app.run(|_, _| {});
}

#[cfg(test)]
mod menu_fit_tests {
    use super::fit_menu;

    /// 1920×1080 的屏幕，底下 48 像素是任务栏。
    const WORK_BOTTOM_BAR: (f64, f64, f64, f64) = (0.0, 0.0, 1920.0, 1032.0);
    /// 任务栏在顶上（48 像素）。
    const WORK_TOP_BAR: (f64, f64, f64, f64) = (0.0, 48.0, 1920.0, 984.0);

    #[test]
    fn a_tray_click_opens_upward_inside_the_work_area() {
        // 托盘图标在任务栏上（y = 1056，不在工作区里）。
        let (x, y) = fit_menu((1300.0, 1056.0), 280.0, 400.0, WORK_BOTTOM_BAR);
        assert_eq!(y, 1032.0 - 8.0 - 400.0, "菜单底边应当贴着任务栏上沿");
        assert_eq!(x, 1300.0);
    }

    #[test]
    fn a_tray_click_near_the_right_edge_stays_on_screen() {
        let (x, _) = fit_menu((1900.0, 1056.0), 280.0, 400.0, WORK_BOTTOM_BAR);
        assert_eq!(x, 1920.0 - 8.0 - 280.0);
    }

    #[test]
    fn a_top_taskbar_hangs_the_menu_downward() {
        let (x, y) = fit_menu((1300.0, 20.0), 280.0, 400.0, WORK_TOP_BAR);
        assert_eq!((x, y), (1300.0, 56.0));
    }

    #[test]
    fn a_click_inside_the_work_area_still_flips() {
        // 右键在右下角：菜单往左上翻。
        assert_eq!(
            fit_menu((1900.0, 1020.0), 280.0, 400.0, WORK_BOTTOM_BAR),
            (1900.0 - 280.0, 1020.0 - 400.0)
        );
        // 右键在中间：原样。
        assert_eq!(
            fit_menu((900.0, 500.0), 280.0, 400.0, WORK_BOTTOM_BAR),
            (900.0, 500.0)
        );
    }

    #[test]
    fn a_menu_bigger_than_the_screen_sticks_to_the_top_left() {
        assert_eq!(
            fit_menu((900.0, 1060.0), 280.0, 5000.0, WORK_BOTTOM_BAR),
            (900.0, 8.0)
        );
    }
}
