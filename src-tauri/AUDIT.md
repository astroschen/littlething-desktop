# Tauri v2 Rust 宿主层审计报告（事实清单）

> 目标文件：`src-tauri/src/main.rs`（报告完成时它是 985 行 / 32.8KB）
> 对照物（Electron 版）：`main.js`、`input\win32-koffi.js`、`password-probe.js`、`input\index.js`
> 说明：`main.rs:3-6` 声明 `mod audio; mod config; mod input; mod secret;`，宿主层实际逻辑分布在
> `src-tauri\src\{config.rs, input.rs, secret.rs, audio.rs}` 与 `src-tauri\src\tauri_bridge.js`。
> 本报告每条结论均标注文件 + 行号或函数名。审计全程只读，未修改任何被审计文件。



> **路径与行号说明（2026-11-30 更新）**：
> 报告里引用的绝对路径已全部改成仓库内相对路径。
> 但**行号是按 2026-11 那棵树记的** —— 那时宿主层逻辑还摊在 crate 根目录的
> `main.rs` 里；现在它已经拆进 `src/main.rs`（crate 根是 `src/main.rs`，
> 根目录那份是死代码）。所以本报告的行号只能当**定位线索**，
> 改代码前请以文件当前内容为准。

---

## 1. 窗口管理

### 1.1 创建了哪些窗口

`tauri.conf.json` 的 `app.windows` 是**空数组** —— 5 个窗口全部在运行时用 `WebviewWindowBuilder` 动态创建。

| label | 创建函数（main.rs） | 关键设置（行号） |
|---|---|---|
| `pet` | `create_pet_window`（140-183） | `transparent(true)`(159)、`decorations(false)`(160)、`resizable(false)`(161)、`shadow(false)`(162)、`skip_taskbar(true)`(163)、`always_on_top(always_on_top)`(164)、`inner_size(w,h)`=420x360xscale(157)、`position(pos.x,pos.y)`(158)、`initialization_script(&init_js)`(165)、构建成功后立刻 `win.set_ignore_cursor_events(true)`(168) |
| `settings` | `create_settings_window`（185-209） | `inner_size(440.0,560.0)`(201)、`resizable(false)`(202)、`.center()`(203)、**不透明 / 不置顶 / 无 transparent**，URL 带 `?theme=`(198) |
| `skin-editor` | `create_skin_editor_window`（211-239） | `inner_size(1240.0,860.0)`(231)、`min_inner_size(1000.0,700.0)`(232)、`.center()`(233)、**可缩放**、已存在时 `win.emit("skin-editor:open", payload)`(216) |
| `demo` | `show_demo_window`（241-264） | `inner_size(1040.0,860.0)`(256)、`.center()`(257)、可缩放、URL 带 `?theme=`(254) |
| `menu` | `show_context_menu`（272-333） | `inner_size(216.0,176.0)`(279-280)、`transparent(true)`(316)、`decorations(false)`(317)、`resizable(false)`(318)、`shadow(false)`(319)、`always_on_top(true)`(320)、`skip_taskbar(true)`(321)、`.position(x,y)`(315) |

尺寸常量：`BASE_W = 420.0` / `BASE_H = 360.0`（main.rs:23-24）；`pet_size()`（59-64）= 基准 x `cfg.scale`。

### 1.2 Electron 关键设置 -> Rust 对应

| Electron（main.js） | Rust | 对齐 |
|---|---|---|
| `resizable:false`（pet 620 / settings 703 / menu 1630） | `.resizable(false)`(161/202/318) | 完全对齐（skin-editor、demo 两边都可缩放） |
| `transparent:true`（pet 618 / menu 1629） | `.transparent(true)`(159/316) | 对齐 |
| `frame:false`（pet 619 / menu 1628） | `.decorations(false)`(160/317) | 对齐 |
| `hasShadow:false`（pet 621 / menu 1647） | `.shadow(false)`(162/319) | 对齐 |
| `skipTaskbar:true`（pet 624 / menu 1635） | `.skip_taskbar(true)`(163/321) | 对齐 |
| `alwaysOnTop`（pet 623） | `.always_on_top(always_on_top)`(164) + `apply_config` 内 `win.set_always_on_top(cfg.always_on_top)`(496) | 对齐 |
| `focusable:true`（pet 630 / menu 1646） | **无 `focusable` 设置**，走 Tauri 默认（默认可聚焦） | 行为接近，但缺配套的焦点归还逻辑（见第 4、9 条） |
| `setOpacity(config.opacity)`（638 / 982） | **无窗口级 `setOpacity`**；改由 `tauri_bridge.js` 的 `applyPetOpacity()` 给 `document.documentElement.style.opacity`（CSS 透明度） | 降级实现，非原生 alpha |
| `movable:true`（pet 622） | 未用系统拖动，自实现 `pet_drag` 命令（572-600） | 等价（自实现） |

### 1.3 鼠标穿透的动态切换（Electron `setIgnoreMouseEvents` 的 Rust 对应）

- Electron：`applyIgnoreMouse()`（main.js:1071-1077）-> `setIgnoreMouseEvents(ignore, { forward: true })`；
  `updateIgnoreFromCursor()`（1082+）按光标是否落在窗口内裁决；`startIgnorePolling()` 每 16ms（1107-1110）。
- Rust 三件套完全对应：
  - `apply_ignore_mouse(app, win, ignore)`（**main.rs:335-341**）：用 `AtomicBool::swap` 去重（337），
    **仅在状态变化时**才调 `win.set_ignore_cursor_events(ignore)`(339)。
  - `update_ignore_from_cursor(app)`（**main.rs:343-372**）：`get_cursor_pos()`(352) +
    `win.outer_position()/outer_size()/scale_factor()`(355)，算 overlap；`pad = 4.0 * sf`(364) 余量与 Electron 一致；
    **拖动期间强制不穿透**(348-351)。
  - 16ms 轮询线程（**main.rs:866-885**）：`sleep(16ms)` -> `update_ignore_from_cursor`。
  - 渲染进程主动请求：`pet_ignore_mouse` 命令（**main.rs:560-569**）—— 请求「不穿透」直接关，
    请求「穿透」仍走光标裁决，与 Electron `pet:ignore-mouse`（main.js:1967-1976）语义一致。
  - 拖动相关：`pet_dragging(on)` 命令（**main.rs:602-613**）：拖动开始立刻 `apply_ignore_mouse(false)`(608)，
    结束回到 `update_ignore_from_cursor`(610)，对应 Electron `pet:dragging`（main.js:2002-2010）。
- **关键差异**：Electron 用了 `{ forward: true }`（穿透时仍把 mousemove 转发给页面）；Tauri 的
  `set_ignore_cursor_events` 在 Windows 上是切 `WS_EX_TRANSPARENT`，**没有 forward 语义**。
  Rust 靠那条 16ms 轮询线程补这个洞（main.rs:864 注释原话：60Hz cursor hit-test fallback for transparent click-through）。

---

## 2. 全局键盘钩子

- **机制**：`SetWindowsHookExW(WH_KEYBOARD_LL, Some(kb_proc), None, 0)` —— **input.rs:774**
  （`windows` crate 0.58，Cargo.toml 已开 `Win32_UI_Input_KeyboardAndMouse`）。
- **线程**：`win32::start()` 在 **`std::thread::spawn`** 出来的独立线程里安装钩子（**input.rs:764**），
  并在该线程跑 `GetMessageW` 消息循环（**input.rs:785-787**）。Windows 的 LL 钩子回调在**安装钩子的那个线程**
  上执行，因此状态用 `thread_local! { static HOOK_STATE }` 保存（**input.rs:629-631**，写入处 766-772）—— 设计正确。
- **回传 UI 的方式**：**不是 channel，是直接 `win.emit("pet:global-key", KeyPayload{ kind, code })`** ——
  **input.rs:667-675（down）/ 679-686（up）**，目标是 pet 窗口的 webview。
  `Emitter` trait 在 input.rs:4 import。`app.emit`（全局广播）只用于 `pet:secret-state`（main.rs:919）
  与 `pet:headphone-state`（main.rs:963）。
- **阻塞 UI 线程的风险**：
  - `emit` 发生在钩子回调线程，**不直接阻塞 Tauri 主线程**；
  - 但回调里做了 `st.app.get_webview_window("pet")`（input.rs:667、679）—— 一次 Tauri 窗口表查找 + 状态锁；
    再 `emit` 跨进程到 webview。Windows 对 LL 钩子有约 300ms 的 `LowLevelHooksTimeout`，
    超时会被系统**静默摘除钩子**（不报错、不回调）。**这是本实现最实在的运行时风险。**
  - 另一条阻塞路径：Tauri v2 中**同步（非 async）的 `#[tauri::command]` 在主线程执行**。
    `settings_save_config`(636-642) -> `apply_config`(449) -> `ctrl.start()`(472) -> `win32::start()`
    -> **`rx.recv()`（input.rs:798）阻塞等待钩子线程回报 tid** —— 「保存设置」这条路径会在主线程上同步阻塞一次。
- **支持的键位**：`vk_to_code(vk, scan, flags)` —— **input.rs:801-837**：
  - 修饰键：Shift/Ctrl/Alt 左右（`0x10`/`0x11`/`0x12` + extended 位判断 + `0xA0`-`0xA5`）
    -> `ShiftLeft/ShiftRight/ControlLeft/ControlRight/AltLeft/AltRight`
  - `Backspace 0x08`、`Tab 0x09`、`Enter 0x0D`、`Pause 0x13`、`CapsLock 0x14`、`Escape 0x1B`、`Space 0x20`
  - `PageUp 0x21`、`PageDown 0x22`、`End 0x23`、`Home 0x24`、方向键 `0x25-0x28`
  - `PrintScreen 0x2C`、`Insert 0x2D`、`Delete 0x2E`
  - `MetaLeft 0x5B`、`MetaRight 0x5C`、`NumLock 0x90`、`ScrollLock 0x91`
  - 标点：`0xBA ;`、`0xBB =`、`0xBC ,`、`0xBD -`、`0xBE .`、`0xBF /`、`0xC0 backquote`、
    `0xDB [`、`0xDC backslash`、`0xDD ]`、`0xDE quote`、`0xDF IntlBackslash`
  - 字母 `0x41-0x5A` -> `KeyA`-`KeyZ`；数字 `0x30-0x39` -> `Digit0`-`Digit9`；功能键 `0x70-0x7B` -> `F1`-`F12`
  - **未覆盖**：OEM 键 `0x2A/0x2B` 及 `VK_OEM_*` 全系列。
  - macOS 版走 `mac_keycode_to_code`（input.rs:576-602），键位表比 Windows 全（多 Quote/Backquote/Slash/Period），
    **两边键位表不完全一致**。
- **去抖**：keydown 用 2000ms 时间窗去重（input.rs:660-666），与 Electron `HOLD_MAX = 2000`
  （win32-koffi.js:182、214）一致；keyup 无条件外发（input.rs:678-688）。

---

## 3. 全局鼠标钩子

- **机制**：`SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), None, 0)` —— **input.rs:779**。
- **是否复用键盘钩子的线程/机制**：**完全复用**。`win32::start()` 在同一个 `std::thread::spawn`
  （input.rs:764）里安装两个钩子（键盘 773-777、鼠标 778-782），跑同一条 `GetMessageW` 循环（785-787），
  共用同一份 `HOOK_STATE`（thread-local，629-631）。两个钩子按 `want_keyboard`/`want_mouse` 分别可选安装
  （少一个全局钩子就少一份系统级开销）。
- **回调 -> UI**：
  - `mouse_proc`（**input.rs:697-755**）
  - mousemove -> `emit_mouse_move(&st.app, ms.pt.x as f64, ms.pt.y as f64)`（**input.rs:707** ->
    定义在 **input.rs:217-249**），事件名 `"pet:global-mouse"`(238)
  - mousedown/mouseup -> 直接 `win.emit("pet:global-mouse", MousePayload{...})`（**input.rs:736-748**）
- **事件类型与键位**：`WM_MOUSEMOVE`（16ms 节流，input.rs:704-707）；按钮取值
  `left/right/middle/extra1/extra2`（**input.rs:710-725**，含 `WM_XBUTTON*` 用 `mouseData >> 16` 判定 XBUTTON1/2）。
- **坐标换算的 bug**：`emit_mouse_move`（input.rs:221-235）中
  `let (wx, wy) = (pos.x as f64 / scale, pos.y as f64 / scale);` 在 macOS 与 non-macOS 两个分支
  **表达式完全相同**（222-225），但 Windows 上 `outer_position()` 已是物理像素、后续又用
  `local_x = (x / scale) - wx`（233）—— **两边 scale 语义不自洽，缩放屏上 localX/localY 大概率偏**。
- **钩子未跑起来时的兜底**：**main.rs:872-883** —— 若 `global_mouse` 打开但 `!ctrl.is_running()`，
  用 16ms 轮询 `get_cursor_pos()` 并 `input::emit_mouse_move()` 补发。
  **Electron 版没有这个兜底**（Electron 只靠钩子的 mousemove，main.js:1038）。
- **阻塞风险**：与键盘钩子相同 —— 回调里 `get_webview_window` + `emit`，有触发 LL 钩子超时的风险。

---

## 4. 保密模式 / 密码框探测

### 4.1 Rust 的实现

- 入口：`secret::probe_password_field()` —— **secret.rs:8-30**；
  Windows 分支 `win32::is_focused_password_field()` —— **secret.rs:198-203**（原生层失败才降级到 UIA）。
- **用了 `Win32_UI_Accessibility` 的哪部分**（Cargo.toml 已开该 feature）：
  - **第 1 层 · 原生 Win32（主路径）**：`probe_native()` —— **secret.rs:142-179**
    - `GetForegroundWindow()`(144) -> `GetWindowThreadProcessId`(148) -> `GetGUIThreadInfo`(156)
      -> `gti.hwndFocus` -> `GetClassNameW`(160) -> `GetWindowLongW(GWL_STYLE)`(168)
    - 判据：`style & ES_PASSWORD`（0x0020，secret.rs:140、174）
    - 命中类名：`Edit` / `TEdit` / `RICHEDIT50W` / 类名含 edit（169-173）
    - `Chrome_WidgetWin_1` 与 `ApplicationFrameWindow` 返回 **None**（secret.rs:165-167）-> 下探 UIA
  - **第 2 层 · UI Automation（辅路径）**：`probe_uia()` —— **secret.rs:181-196**
    - `CoInitializeEx(None, COINIT_APARTMENTTHREADED)`(183) -> `CoCreateInstance(&CUIAutomation, ...)`(184-186)
      -> `uia.GetFocusedElement()`(187) -> `el.GetCurrentPropertyValue(UIA_IsPasswordPropertyId)`(190)
      -> `bool::try_from(&var)`(194)
- **轮询间隔**：**250ms** —— **main.rs:889-890**（`std::thread::sleep(Duration::from_millis(250))`），
  与 Electron 的 `setInterval(..., 250)`（main.js:1181-1212）一致。
- **保密状态边沿检测**：**main.rs:902-926** ——
  `state.last_secret_state.swap(res.is_password, Ordering::Relaxed)`(906)，变化时
  `app_secret.emit("pet:secret-state", { isPassword, dir })`(919-922)；
  方向 `dir` 用「光标 X vs 桌宠中心 X」（909-918），等价于 Electron `sendSecretState`(main.js:1226-1238)。
- **关闭保密模式时补发**：`apply_config` 内
  `if !cfg.secret_mode && state.last_secret_state.swap(false, ...)` -> `emit("pet:secret-state", {isPassword:false, dir:1})`
  —— **main.rs:475-480**，等价 Electron `stopSecretProbe`(main.js:1214-1224)。

### 4.2 与 Electron password-probe.js 的差距（明确缺失）

| Electron 能力 | Electron 证据 | Rust 状态 |
|---|---|---|
| 焦点稳定重试 3 圈 | `UIA_FOCUS_SETTLE_TRIES = 3`（password-probe.js:34） | 缺失 |
| 读 `UIA_HasKeyboardFocusPropertyId`(30008) 校验元素真有焦点 | password-probe.js:159、196、199 | 缺失（只读 IsPassword） |
| `ElementFromPoint` 光标下元素兜底 | password-probe.js:166-170、198-199 | 缺失 |
| 「读不到就返回 null，沿用上次结论」 | password-probe.js:201-205 | 缺失 —— secret.rs:186/192 把失败当 false |
| `VT_BOOL` 类型校验（防读到垃圾值） | password-probe.js:148-151 | 缺失（用 `bool::try_from(&VARIANT)`，不做属性不存在判定） |
| 记录 `previousForeground` + `SetForegroundWindow` 归还焦点 | main.js:1196-1208、666-680 | 缺失 —— Rust `grep SetForegroundWindow` 零命中 |

> 最后一行是保密模式的功能性缺口：Rust 只做了「检测」没做「保护」，桌宠抢走键盘焦点时无法归还。

---

## 5. 托盘

- **图标来源**：**编译期内嵌 PNG** ——
  `const TRAY_PNG: &[u8] = include_bytes!("../icons/tray.png");`（**main.rs:26**），
  运行时 `Image::from_bytes(TRAY_PNG)`（**main.rs:845**）。`icons/tray.png` 2.4KB。**不是运行时生成。**
  Electron 是运行时按 DPI 从 `assets/icons/tray-*.png` 挑一张（main.js:87-88 `trayIcon()`）
  -> Rust **只有单一尺寸**，高 DPI 下被系统拉伸。
- **创建时机**：`setup()` 里一次性创建（**main.rs:845-861**）。
  **`TrayIconBuilder::new()...build(&handle)` 的返回值被 `let _ =` 丢弃**（main.rs:847、861）
  -> 宿主层**拿不到托盘句柄**，无法销毁/重建。
- **左键/右键分别做什么**：只匹配
  `TrayIconEvent::Click { button_state: MouseButtonState::Up, .. }`（**main.rs:851-854**）
  —— **左键抬起和右键抬起都触发同一动作**：`get_cursor_pos()` -> `show_context_menu(x, y)`（**main.rs:856-858**）。
  即「托盘左键 = 托盘右键 = 弹同一个自绘菜单」，与 Electron（left-click -> showContextMenu，
  right-click -> showContextMenu，main.js:1272-1290）**行为等价**。
- **重建逻辑**：**没有**。
  - Electron 有三套：`refreshTrayForSystemSettings()`（800ms 节流销毁重建，main.js:1316-1332）、
    托盘可见性注册表轮询（`TRAY_POLL_INTERVAL = 5000`，main.js:1354-1369+）、唤醒时重建（main.js:1853-1861）。
  - Rust **全部缺失**（grep 无 `refreshTray` / `NotifyIconSettings` / `power`）。
- **其它缺失**：
  - tooltip 在 setup 时写死（**main.rs:849**），`apply_config` 切语言时**不更新托盘 tooltip**
    （Electron 有，main.js:1242-1243）。
  - Electron 有原生 `tray.setContextMenu` -> 主动改成自绘菜单的说明（main.js:1279-1285）；
    Rust 没有 `menu` / `on_menu_event`，只有 `on_tray_icon_event`。
- **定位精度**：Rust 直接用 `get_cursor_pos()` 的**物理像素**（input.rs:633-640，Windows `GetCursorPos`），
  再在 `show_context_menu` 里按 **primary_monitor** 的 scale_factor 换算（**main.rs:284-289**）
  -> 多显示器不同缩放时会错位。

---

## 6. 自绘右键菜单窗口：有没有 Electron 那套四路兜底

**结论：没有。Rust 版把 Electron 的整套状态机简化掉了。**

### 6.1 Electron 的四路兜底（main.js:1424-1819）

| 兜底 | Electron 位置 |
|---|---|
| (1) `ready-to-show` 首选路径 | main.js:1702-1704 |
| (2) 1.2s 超时（`MENU_SHOW_TIMEOUT = 1200`） | main.js:1513、1717-1732 |
| (3) 加载失败重建（`did-fail-load` -> `retryContextMenu`） | main.js:1738-1743、1793-1812 |
| (4) 渲染进程崩溃重建（`render-process-gone`） | main.js:1746-1749 |
| (5) 重试用尽（`MENU_MAX_RETRIES = 2`）-> **原生 `Menu.buildFromTemplate` 兜底** | main.js:1537-1555、1794-1799 |
| 附：`menuState` 状态对象（win/ready/settled/timer/retries/fallbackShown） | main.js:1504-1511 |
| 附：blur 关闭的 settled 闸门（防止刚弹出就自关） | main.js:1767-1770 |
| 附：关闭时把焦点还给原窗口 | main.js:1475-1485 |
| 附：唤醒时丢弃卡住的菜单窗口 | main.js:1842-1848 |

### 6.2 Rust 实际有的（main.rs:266-333）

- `close_context_menu(app)`（**266-270**）：`get_webview_window("menu")` -> `win.close()`。
- `show_context_menu(app, x, y)`（**272-333**）：关旧 -> 读 `skin_ui` 定主题(274-278)
  -> 尺寸常量 `menu_w = 216.0 / menu_h = 176.0`(279-280) -> 物理转逻辑坐标(284-289)
  -> 多显示器工作区内收 8px(291-309) -> `build_init_script`(311)
  -> `WebviewWindowBuilder::new(app, "menu", ...)`(313) -> `set_focus()`(325)
  -> 注册 `WindowEvent::Focused(false)` 关闭(327-331)。
- **没有的**：ready-to-show 等待、任何超时定时器、加载失败/崩溃重建、重试计数、
  **原生菜单兜底**、settled 闸门、焦点归还。

### 6.3 菜单项从哪里来

- Electron：`contextMenuItems()`（main.js:1438-1446）硬编码 4 项 + 1 分隔线，经 `menu:items` IPC 推给渲染进程。
- Rust：**同样硬编码** —— `context_menu_items(lang)`（**main.rs:49-57**），通过 `build_init_script` 的
  `menuItems` 字段注入初始缓存（**main.rs:124、135**），另提供 `menu_get_items` 命令供渲染进程主动拉取
  （**main.rs:752-756**）。**菜单内容与 Electron 完全一致**：
  toggle-pet / settings / reset-position / separator / quit；双语靠 `config::tr()`（**config.rs:69-82**）。
- 动作分发：`menu_pick` 命令（**main.rs:758-768**），与 Electron `runContextMenuAction`（main.js:1449-1457）一一对应。

---

## 7. 配置读写

- **路径**：`config::config_file(app)` = `app.path().app_data_dir()` / `pet-config.json`（**config.rs:84-92**）。
  取不到 app_data_dir 时降级到 `std::env::temp_dir().join("littlething-cat-desktop")`（config.rs:87）。
  Windows 上通常是 `%APPDATA%\com.workbuddy.littlething.cat\pet-config.json`。
- **格式**：JSON，`serde_json::to_string_pretty`（**config.rs:136**），字段名 camelCase
  （`#[serde(rename_all = "camelCase")]`，**config.rs:7、14**）。
- **字段**（`Config` 结构体，**config.rs:15-38**，共 21 个）+ 默认值（**config.rs:40-67**）：
  `language`(zh)、`coat`(jiba)、`skinId`("")、`showKeyboard`(true)、`showMouse`(true)、`leftMouse`(false)、
  `autoDemo`(false)、`globalKeys`(true)、`globalMouse`(true)、`mouseJitter`(false)、`mouseJitterAmount`(0.5)、
  `sleepMinutes`(2.0)、`opacity`(1.0)、`scale`(1.0)、`alwaysOnTop`(true)、`autoLaunch`(false)、
  `allowDrag`(true)、`secretMode`(true)、`headphoneMode`(true，**Rust 新增，Electron 无**)、
  `debug`(false)、`position`(`Option<Position>`，None)、`skinUi`("glass")。
- **加载**：`load_config(app)`（**config.rs:98-129**），含**旧目录迁移**
  （从同级 `*-cat-desktop` 目录找 `pet-config.json`，config.rs:106-127）—— 等价 Electron main.js:285-303。
  启动时调用：**main.rs:823**。
- **落盘时机（立即写，无防抖）**：
  - `save_config` in `resolve_position`（**main.rs:109**）—— 保存位置不可见时清空 `position` 并落盘
  - `apply_config`（**main.rs:465**）—— 设置页保存 / 语言切换
  - `settings_save_ui_theme`（**main.rs:654**）
  - `skin_wear`（**main.rs:704**）、`skin_removed`（**main.rs:723**）
  - **`pet_drag`（main.rs:599）—— 拖动过程中每一次 mousemove 都写一次磁盘**。
    Electron 用 `scheduleSave()` 300ms 防抖（main.js:316-319、1999）避免了这个 I/O 风暴 -> **明确的退化**。
  - `bring_pet_on_screen`（**main.rs:522**）
- **缺失的输入校验**：Electron 有 `sanitizeConfig`（main.js:251-274）做 `clampOpacity(0..1)`、
  `clampScale(0..3)`、`toBool`（能识别字符串 false）、`normalizePosition`（整数化）。
  **Rust 的 `Config` 只有 `#[serde(default)]`（config.rs:14），只补缺失字段，不做任何范围/类型钳制。**
  后果：`scale <= 0` -> `pet_size()` 返回 (0,0)（main.rs:59-64）-> `inner_size(0,0)`；
  `opacity > 1` 原样写盘；`position` 可为 NaN（`is_position_visible` 有 `is_finite` 检查 main.rs:83-85
  算是一道防线，但 `pet_drag` 写入时无此检查）。
- **i18n 覆盖**：`config::tr()`（**config.rs:69-82**）只有 **9 个 key**；
  Electron 的 `I18N` 表（main.js:143-196）有 30 个（含应用菜单 file/edit/view/window 及其子项）。

---

## 8. 皮肤存储

- **走磁盘，不走 localStorage**。路径：`config::skins_file(app)` = `app_data_dir()/custom-skins.json`（**config.rs:94-96**）。
- 读：`read_skins(app)` -> `fs::read_to_string(...).unwrap_or_default()`（**config.rs:141-143**），返回**原始字符串**。
- 写：`write_skins(app, text)` -> `fs::write`（**config.rs:145-151**）。
- 格式与网页版 localStorage **完全一致**（Electron main.js:209-217 注释明说），
  JSON 字符串，结构 `{ "skins": [ { id, ... } ] }`。
- 命令接口：
  - `skin_save_skins(app, text)`（**main.rs:685-693**）-> 写盘后向 pet/settings/skin-editor/demo
    广播 `"settings:skins-changed"`(690)
  - `skin_wear(app, id)`（**main.rs:695-712**）-> 写 `cfg.skin_id`，发 `"pet:skin-cache"` + `"pet:config"`(709-710)
  - `skin_removed(app, id)`（**main.rs:714-730**）-> 清 `skin_id`，发 `"pet:skin-cache": null`(727)
  - `skin_changed(app)`（**main.rs:744-750**）-> 只向 settings 发 `"settings:skins-changed"`
  - `skin_open_editor(app, base_id)`（**main.rs:732-735**）
- 当前生效皮肤解析：`get_worn_skin(app, &cfg.skin_id)`（**config.rs:153-171**）从 `skins` 数组按 `id` 匹配，
  注入初始缓存（**main.rs:122、132**）。
- 与 Electron 等价（Electron 同名同路径，main.js:209-236）。

---

## 9. 明确缺失 / 降级 / 占位清单（逐条 + 证据）

> Rust 代码里 **没有** `todo!()` / `unimplemented!()` / `TODO` / `FIXME` / 「暂不支持」等标记（grep 零命中）。
> 以下是**对照 Electron 逐项比对**得出的缺失。

| # | 功能 | 状态 | 证据 |
|---|---|---|---|
| 1 | **菜单四路兜底状态机**（ready-to-show / 1.2s 超时 / 失败重建 / 崩溃重建 / 重试上限） | 完全缺失 | main.rs:272-333 无定时器、无 settled、无 retry；对比 main.js:1504-1812 |
| 2 | **菜单原生 `Menu.buildFromTemplate` 兜底** | 完全缺失 | Rust 无 `tauri::menu` 任何引用；对比 main.js:1537-1555 |
| 3 | **菜单关闭时把焦点还给原窗口** | 完全缺失 | main.rs:266-270 只 `win.close()`；对比 main.js:1475-1485 |
| 4 | **菜单 blur 关闭的 settled 闸门** | 完全缺失（任何失焦立即关） | main.rs:327-331；对比 main.js:1767-1770 |
| 5 | **保密模式焦点归还**（`SetForegroundWindow(previousForeground)`） | 完全缺失 | grep `SetForegroundWindow` 零命中；对比 main.js:666-680、1196-1208 |
| 6 | **UIA 焦点稳定重试 / `UIA_HasKeyboardFocus` 校验 / `ElementFromPoint` 兜底 / 读不到沿用上次结论** | 完全缺失 | secret.rs:181-196 只读 `GetFocusedElement` + IsPassword，读不到即 false；对比 password-probe.js:34、159、182-206 |
| 7 | **睡眠/锁屏/唤醒处理**（`powerMonitor` suspend/resume/lock/unlock/user-active） | 完全缺失 | Rust grep power/suspend/resume 零命中；对比 main.js:1865-1886 |
| 8 | **唤醒时清理卡住菜单 + 重建托盘 + 重算穿透** | 完全缺失 | 对比 main.js:1836-1862 |
| 9 | **托盘重建逻辑**（800ms 节流重建 / `NotifyIconSettings` 5s 轮询 / 唤醒重建） | 完全缺失，且托盘句柄被丢弃 | main.rs:847、861 `let _ =`；对比 main.js:1316-1369、1853-1861 |
| 10 | **托盘 tooltip 随语言更新** | 缺失（setup 时写死） | main.rs:849；对比 main.js:1242-1243 |
| 11 | **全局快捷键** Ctrl+Alt+S / Ctrl+Alt+H | 完全缺失 | Cargo.toml 无 `tauri-plugin-global-shortcut`；对比 main.js:1814-1817、2273 |
| 12 | **原生应用菜单**（文件/编辑/视图/窗口 四组 + CmdOrCtrl+Q） | 完全缺失 | 对比 main.js:556-599、1241 |
| 13 | **托盘多 DPI 尺寸选择** | 降级为单张内嵌 PNG | main.rs:26；对比 main.js:87-88 |
| 14 | **配置输入校验/钳制**（clampOpacity / clampScale / toBool / normalizePosition） | 缺失 | config.rs:14；对比 main.js:251-274 |
| 15 | **配置保存 300ms 防抖** | 缺失（拖动时每次 mousemove 写盘） | main.rs:599；对比 main.js:316-319 |
| 16 | **窗口 build 失败的可观测性** | 全部 `if let Ok(win)` 静默吞错 | main.rs:167、199、225、255、313 |
| 17 | **Windows 版 now-playing / 歌词** | 降级：Windows `audio::win32::poll()` 只返回 connected/device_name/audio_active，playing/title/artist/position/lyrics 恒为默认 | audio.rs:519-563（macOS 版才有完整实现 audio.rs:217-462） |
| 18 | **opacity 的原生窗口级实现** | 降级为 CSS `documentElement.style.opacity` | tauri_bridge.js `applyPetOpacity`；对比 main.js:638/982 `setOpacity` |
| 19 | **鼠标事件 forward（穿透时仍转发 mousemove）** | 降级为 16ms 轮询兜底 | main.rs:866-885；对比 main.js:1075 的 `{forward:true}` |
| 20 | **`pet:global-mouse` 的 localX/localY 换算** | 实现有 bug（Windows 分支 scale 语义不自洽） | input.rs:221-235 |
| 21 | **hook 不可用时的状态上报**（hook error 通道 / reason 字符串） | 部分缺失：Windows 恒 `needs_permission:false`、`reason` 为空 | input.rs:106-118；对比 main.js:2093-2104 |
| 22 | **开机自启的历史 `electron.app.*` 键清理** | 缺失 | main.rs:374-447 只写/删 `LittleThing` 一个键；对比 main.js:859-918 |
| 23 | **「演示模式（自动打字）」等渲染层开关的宿主侧实现** | 渲染层有，宿主层无对应命令 | main.rs 的 `invoke_handler`(792-817) 无 demo/autoDemo 命令 |

---

## 10. 风险点

### 10.1 panic 风险

- **`Mutex::lock().unwrap()` 共 31 处**（main.rs 行号：120、123、125、147、152、193、221、249、276、452、471、
  518、525、574、582、597、619、625、649、702、718、754、831、839、872 等）。任一线程持锁时 panic
  -> mutex poisoned -> 后续所有 `lock().unwrap()` **连锁 panic**。
- **release profile 配了 `panic = "abort"`（Cargo.toml `[profile.release]`）** -> 任何一次 panic
  **直接终止整个进程**（不 unwind），中毒问题从「连锁 panic」变成「直接闪退」。
- **`panic = "abort"` + `std::thread::spawn`**：三个常驻线程（main.rs:866 / 889 / 931）里任何一次 panic
  都会 **abort 整个进程**，没有线程级隔离。这三个线程里的 `lock().unwrap()`（872、893、934、939、967）
  是最可能的 abort 触发点。
- `main.rs:983` 的 `.expect("error while running LittleThing")` 是启动期 panic（可接受）。

### 10.2 明确的 bug

1. **`show_context_menu` 的 label 冲突 / 竞态（最高危）**
   - main.rs:273 `close_context_menu(app)` 用的是 `win.close()`（**main.rs:268**），而 Tauri v2 的 `close()`
     是**延迟**的（`tauri-2.11.6/src/webview/webview_window.rs:2217-2219`，文档明确说 force close 的是 `destroy()`）。
   - 紧接着 main.rs:313 用**同一个 label menu** 立刻 `WebviewWindowBuilder::build()` -> 大概率 Err
     （label 已存在）-> 被 `if let Ok(win)` **静默吞掉**(313) -> **右键菜单第二次弹不出来**。
   - 即便侥幸建成，旧窗口的 `WindowEvent::Focused(false)` 处理器（**main.rs:327-331**）会在新窗口抢焦点时
     触发 `close_context_menu` -> **把刚建好的新菜单关掉**。
   - Electron 规避了这点：用 `win.destroy()`（main.js:1479，Electron 的 destroy 是同步的），且每次新建不冲突。
2. **主线程同步阻塞**（Tauri v2 同步 command 跑在主线程）
   - `settings_save_config`(636-642) -> `apply_config`(449) -> `save_config`(465，**持 config 锁写磁盘**)
     + `ctrl.start()`(472，**持 input 锁做 `rx.recv()` 阻塞**，input.rs:798)。
   - `apply_config` 在**持有 config 锁的情况下**调 `save_config`(465) 与 `apply_login_item`(482，**注册表读写**)。
     而 16ms 线程每 16ms 要 `st.config.lock()`(872) -> 被磁盘/注册表 I/O 卡住。
3. **60Hz 线程对 Tauri 事件循环的消息洪水**
   - main.rs:866-885 每 16ms 执行 `update_ignore_from_cursor`（内部 3 次 Tauri 窗口查询
     `outer_position/outer_size/scale_factor`，main.rs:355）+ `get_cursor_pos()`(Win32)
     + `st.config.lock()`(872) + `st.input.lock()`(873)。
   - Tauri 的窗口查询是**投递到事件循环的同步消息** -> 约 240 次/秒的事件循环往返，与 UI 消息抢队列。
4. **锁顺序不一致（尚未构成确定死锁，但存在隐患）**
   - `pet_drag`（main.rs:572-600）：先持 `pet_logical_pos` 锁(**582**)，**仍持有它**时再拿 `config` 锁(**597**)
     -> 顺序 pos -> config；且持锁期间写磁盘(599)。
   - `build_init_script`（114-138）：顺序 config(120) -> input(123) -> headphone(125)。
   - `apply_config`（449-501）：`config`(452) 于 468 释放，之后 `input`(471)。
   - 目前没有形成严格的反向嵌套，**故未构成确定死锁**，但 `pet_drag` 与 60Hz 线程争 config 锁会造成明显卡顿。
5. **`secret.rs` 的 COM 初始化泄漏**
   - `probe_uia()` 每次调用都 `CoInitializeEx(..., COINIT_APARTMENTTHREADED)`（**secret.rs:183**），
     **从不 `CoUninitialize`**；同一 250ms 线程上每秒调用 4 次。`audio.rs:521` 同样问题。
6. **COM 失败被当成「不是密码框」**
   - secret.rs:186 `let Ok(uia) = uia else { return false };`、secret.rs:192 `Err(_) => return false`
     —— **读不到 != 不是密码框**。Electron 对应位置返回 null（保持上次结论，password-probe.js:201-205）。
     -> 保密模式在 Chromium 应用里可能**间歇性失效**。

### 10.3 线程安全

- **`HOOK_STATE` 用 `thread_local!`**（input.rs:629-631）：LL 钩子回调确实在安装线程执行，设计正确。
- **`stop_thread` 可能丢消息**：`InputController::stop()`（input.rs:136-150）-> `win32::stop_thread(tid)`
  -> `PostThreadMessageW(WM_QUIT)`（**input.rs:642-646**）。**若钩子线程还没跑过 `GetMessageW`、消息队列尚未创建，
  WM_QUIT 会被丢弃** -> 旧钩子线程继续跑、钩子不卸载。
- **重装时短暂双钩子**：`InputController::start` 先 `stop()` 再起新线程（input.rs:153、175-179），
  **旧线程可能还没执行 `UnhookWindowsHookEx`（input.rs:788-793）新线程就装上了** -> 事件重复。
- **`state.input` 锁竞争**：16ms 线程(main.rs:873)、250ms 线程(main.rs:897)、主线程命令(main.rs:471、619、839)
  竞争；`ctrl.start()` 持锁期间 `rx.recv()` 阻塞 -> 16ms 线程被拖慢。
- **`Ordering::Relaxed`**（main.rs:169、174、337、348、475、578、605、618、788 等）：对「是否穿透」
  「是否在拖拽」这类纯 UI 标志够用；但 `last_secret_state`（main.rs:906）在 250ms 线程用 `swap` 做边沿检测，
  Relaxed 下跨线程可见性无保证，理论上可能漏掉一次状态跳变。

### 10.4 阻塞调用汇总

| 位置 | 阻塞点 | 影响 |
|---|---|---|
| main.rs:465 / 109 / 599 / 654 / 704 / 723 | `save_config` -> 同步 `fs::write`，**且在持 config 锁时** | UI 卡顿 + 16ms 线程被卡 |
| main.rs:482 / 842 | `apply_login_item` -> 同步注册表读写（main.rs:389-415） | 主线程阻塞 |
| main.rs:472 -> input.rs:798 | `rx.recv()` 等钩子线程启动 | 主线程同步阻塞 |
| main.rs:282 / 355 / 586 / 911 | `win.outer_position()/outer_size()/scale_factor()` | 事件循环往返，60Hz x N |
| secret.rs:184-193 | `CoCreateInstance` + `GetFocusedElement` + `GetCurrentPropertyValue` | COM 调用可能几十 ms（250ms 线程） |
| audio.rs:519-563 | `CoCreateInstance` + 属性存储读取，每 1.2s（main.rs:976） | 后台线程，可接受 |

---

## 功能覆盖度结论

### 逐模块打分

| 模块 | 覆盖 |
|---|---|
| 桌宠窗口（透明/无边框/不可缩放/置顶/跳过任务栏/无阴影） | ~100% |
| 鼠标穿透动态裁决 + 16ms 轮询 | ~90%（丢 forward:true，轮询补） |
| 窗口拖动 | ~85%（自实现正确，但落盘无防抖） |
| 位置记忆 / 离屏纠正 / 「回到屏幕内」 | ~100% |
| 皮肤编辑器 / 演示 / 设置 三窗口 | ~100%（尺寸、min size、theme URL 全对齐） |
| 皮肤文件存储（磁盘 JSON） | ~100% |
| 配置文件读写 + 旧目录迁移 | ~80%（缺 sanitize/clamp） |
| i18n（zh/en） | ~30%（9 key vs Electron 30 key） |
| 全局键盘钩子 | ~95% |
| 全局鼠标钩子 | ~85%（localX/localY 换算有 bug） |
| 保密模式**探测** | ~65%（缺焦点稳定/HasKeyboardFocus/ElementFromPoint） |
| 保密模式**焦点归还** | 0% |
| 托盘 | ~60%（有图标/点击/提示；无重建、无多 DPI、tooltip 不随语言更新） |
| 自绘右键菜单（内容/主题/定位） | ~90% |
| 自绘右键菜单的**兜底状态机** | 0% |
| 睡眠/锁屏/唤醒处理 | 0% |
| 全局快捷键 | 0% |
| 原生应用菜单 | 0% |
| 耳机/媒体状态 | Windows ~40%（无 now-playing/歌词） |
| 开机自启 | ~75%（缺历史 electron.app.* 键清理） |

### 结论

- Electron 版约 **20 个大功能点**，Rust 版**完整实现约 13 个**、**部分实现约 4 个**、**完全缺失约 5 个**：
  - **完整实现率约 65%**
  - **部分实现折半计，覆盖度约 72~75%**
- **代码量/行数看覆盖度会显著偏高（像是做完了），但功能覆盖实际只有约 2/3**，
  因为缺的都是**「不容易被一眼看出来」的健壮性层**，且缺的部分正好是 Electron 版踩过坑后专门加固的地方：
  1. **自绘菜单四路兜底状态机**（Electron 专门写了 400+ 行 + 大量注释说明为何需要）—— Rust 完全没有，
     且 Rust 的 `close()` + 同 label 重建组合本身就有「第二次弹不出来」的实际 bug；
  2. **睡眠/锁屏/唤醒的系统事件处理** —— Rust 完全没有，而 Electron 明确记录过「睡眠后右键菜单弹不出来」这个真实故障；
  3. **保密模式的焦点归还** —— Rust 只做了「检测」没做「保护」，保密模式语义只完成一半；
  4. **托盘的重建/可见性恢复** —— Rust 完全没有，且连句柄都没保存；
  5. **全局快捷键、原生应用菜单** —— Rust 完全没有；
  6. **UIA 探测的稳定化处理** —— Rust 简化掉了，故障率会明显高于 Electron 版。

### 建议优先修的 5 件事（按性价比排序）

1. `show_context_menu` 的 label 冲突 -> 把 `close_context_menu` 的 `win.close()`（main.rs:268）换成
   `win.destroy()`，否则**右键菜单大概率第二次就弹不出来**（配合 main.rs:313）。
2. 保留 `TrayIconBuilder` 的返回值（main.rs:847、861 不要 `let _ =`）并加一条「重建托盘」路径。
3. `pet_drag` 的落盘加 300ms 防抖（对比 Electron `scheduleSave`），并把 `save_config` 移出 config 锁。
4. `probe_uia` 改成「读不到返回 None、沿用上次结论」语义，并补 `UIA_HasKeyboardFocus` 校验与 3 圈 settle 重试。
5. 补 `SetForegroundWindow` 焦点归还，把保密模式补完整。

---

## 补充：右键卡死的根因与修复（2026-11-27）

### 现象

`dist\LittleThing-1.0.1-x64.exe` 运行后，**右键小猫**或**右键系统托盘图标** → 整个程序卡死：
托盘、菜单、设置页全都点不动，窗口还在但完全不响应。

### 根因：Windows 上在 WebView2 回调里同步建 WebView2 会死锁（wry#583）

Tauri v2 自己的源码里就写着这条（`tauri-2.11.6/src/webview/mod.rs`，`WebviewBuilder::new` 的文档注释）：

> On Windows, this function deadlocks when used in a synchronous command
> or event handlers, see [the Webview2 issue].
> **You should use `async` commands and separate threads when creating webviews.**
> — https://github.com/tauri-apps/wry/issues/583

本项目的所有「建窗口」入口都踩在这个坑上：

| 入口 | 跑在哪个线程 | 结果 |
|---|---|---|
| `pet_show_context_menu`（同步 command） | UI 线程 = WebView2 的 IPC 回调里 | **死锁** |
| 托盘 `on_tray_icon_event` 回调 | UI 线程 | **死锁** |
| `pet_open_settings` / `pet_open_demo` / `skin_open_editor` | UI 线程 | **死锁** |

同步的 `#[tauri::command]` 默认跑在 UI 线程上，而 UI 线程此刻正处理 WebView2 的 IPC 回调 ——
这时再建一个 WebView2，浏览器进程和 UI 线程互相等，**UI 线程永久卡死**。

因为死的是 UI 线程，所以表现不是「菜单没出来」，而是**整个程序没反应**。

### 证据（修复前）

用 WebView2 的远程调试端口（`WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9222`）
从渲染进程里直接调 command，量 IPC 往返时间：

```
pet_renderer_log         = null            <- IPC 通道本身没问题
menu_get_items           = OK [...]
pet_show_context_menu    = <<TIMEOUT 6000ms>>   <- 卡死
menu_get_items (after)   = <<TIMEOUT 6000ms>>   <- 之后全部卡死
pet_renderer_log (after) = <<TIMEOUT 6000ms>>
```

`pet_open_settings` / `pet_open_demo` 同样超时 —— 说明不是菜单特有，是「建窗口」这条路整体卡死。

另外用 CDP 查 target 列表，修复前只有 `about:blank` 和 `pet.html`，
**根本没有 menu.html 的 target** —— 菜单窗口压根没建出来（建到一半就死锁了）。

### 修复清单

1. **菜单窗口改成「建一次，反复用」**
   （`src-tauri/src/main.rs`）
   - 之前是「每次右键新建一个窗口，label 用 `menu-1 / menu-2 / …`」，
     绕开 Tauri v2 里 `close()`/`destroy()` 异步、label 迟迟不释放导致的重名问题；
   - 现在固定一个 label `menu`，在 `setup()` 里建一次（隐藏），之后只用
     `set_position()` + `show()` + `hide()`；
   - **根治**：右键时不再新建 WebView2 → 不可能再触发 wry#583；
     顺带把「关旧 + 建新」的顺序竞态也一起消掉了，菜单还秒开。

2. **其余窗口改为在独立线程上建**
   新增 `build_window_off_ui_thread()`，设置页 / 演示页 / 皮肤编辑器 /
   桌宠窗口重建都走它。理由同上：不能在 UI 线程上建 WebView2。

3. **菜单失焦不再无条件关闭**
   菜单是弹在**光标底下**的，右键按下的一瞬间菜单就出现，随后的鼠标事件全落在菜单上；
   桌宠窗口那边一被激活，菜单就莫名失焦 —— 表现是「菜单刚弹出就没了」。
   现在失焦时先看**光标是不是还停在菜单矩形里**：在 → 当作焦点抖动，不关；
   不在 → 用户真的点了外面，才关。

4. **菜单窗口的失焦判断改用状态位**（`MenuState.open`），
   不再靠 label（菜单 label 已经固定成一个了）。

5. **`frontend/menu.js`**：菜单改成复用之后，每次重新渲染都要把键盘光标复位
   （`cursor = -1`），否则上一次高亮的项会串到下一次。

6. **`capabilities/default.json`**：`"menu-*"` 改成 `"menu"`。

7. **release profile 去掉 `panic = "abort"`**（上一轮改的）：
   三个常驻后台线程里任何一处 panic 都会把整个进程带走。

### 修复后的验证

| 检查项 | 结果 |
|---|---|
| 右键小猫 → 菜单出现 | 6/6 轮，约 60~80ms |
| 菜单出现后 1.8s 仍在 | 6/6 轮（修复前会自己消失） |
| 右键后 IPC 往返 | 3~27ms（修复前是永久超时） |
| ESC 关菜单 | 6/6 轮 |
| 菜单内容 | UIA 读到 4 个 MenuItem：显示/隐藏 小叽、设置…、窗口回到屏幕内、退出 |
| 点「设置…」 | 设置窗口正常打开（456x599 外框） |
| `pet_open_settings` / `pet_open_demo` | 都正常返回，不再卡死 |

### 还没做的（下一步可选）

- **托盘图标只保存了句柄、没做重建**：睡眠/锁屏唤醒后托盘图标可能消失
  （Electron 版专门处理过这件事）。
- **睡眠/锁屏/唤醒的系统事件**仍然没接（Electron 版有）。
- 保密模式只做了「检测」没做「保护」（焦点归还）。
- 托盘重建、快捷键、原生菜单这些 Electron 版有的功能还没移植。

---

## 参考文件（绝对路径）

- `src-tauri/main.rs`
- `src-tauri/src\config.rs`
- `src-tauri/src\input.rs`
- `src-tauri/src\secret.rs`
- `src-tauri/src\audio.rs`
- `src-tauri/src\tauri_bridge.js`
- `src-tauri/Cargo.toml` / `tauri.conf.json` / `capabilities\default.json`
- `main.js`
- `password-probe.js`
- `input\win32-koffi.js`
- `input\index.js`
