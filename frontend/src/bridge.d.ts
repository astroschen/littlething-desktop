// 主进程注入的 `tauri_bridge.js`（src-tauri/src/tauri_bridge.js，Rust `include_str!`）
// 往 window 上挂的那几个对象的类型。
//
// ⚠️ 改 Rust 那边的事件载荷 / 命令返回值时，这里要一起改 ——
//    不然 tsc 会「通过」，运行时却是 undefined。
//    对应的 Rust 类型：`config::Config`、`input::{InputStatus,KeyPayload,MousePayload}`、
//    `agent::{AgentStatus,AgentStatePayload,SessionInfo}`、`updater::{UpdateInfo,UpdateProgress}`。

export {};

declare global {
  interface Window {
    /** Tauri 注入的 IPC（2.x 两种形态都认）。 */
    __TAURI__?: {
      core?: { invoke: (cmd: string, args?: Record<string, unknown>) => Promise<any> };
      event?: { listen: (name: string, cb: (ev: { payload: any }) => void) => Promise<unknown> };
    };
    __TAURI_INTERNALS__?: { invoke: (cmd: string, args?: Record<string, unknown>) => Promise<any> };
    /** 主进程在建窗口时塞进来的初始数据（配置、皮肤文本、窗口名…）。 */
    __LT_CACHE__?: any;

    petAPI: PetAPI;
    settingsAPI: SettingsAPI;
    skinEditorAPI: SkinEditorAPI;
    menuAPI: MenuAPI;

    // ---- 调试 / 测试钩子（cat.ts / pet.ts / editor.ts / menu.ts 挂上去的）----
    __catInstance?: any;
    __forceFps?: number;
    __frameMarks?: number[];
    __perfProbe?: boolean;
    __menu?: any;
    __skinEditor?: any;
    __skinStore?: any;
    localCat?: any;
  }
}

/** pet-config.json 的形状（Rust `config::Config`，serde camelCase）。 */
export interface PetConfig {
  language: string;
  coat: string;
  skinId: string;
  showKeyboard: boolean;
  showMouse: boolean;
  leftMouse: boolean;
  autoDemo: boolean;
  globalKeys: boolean;
  globalMouse: boolean;
  mouseJitter: boolean;
  mouseJitterAmount: number;
  sleepMinutes: number;
  opacity: number;
  scale: number;
  alwaysOnTop: boolean;
  autoLaunch: boolean;
  allowDrag: boolean;
  secretMode: boolean;
  headphoneMode: boolean;
  floatNotes: boolean;
  debug: boolean;
  /** 规格串（`Ctrl+Alt+S`），空串 = 禁用。 */
  hotkeyOpenSettings: string;
  hotkeyTogglePet: string;
  /** 快捷键：暂停监听并隐藏小猫（防反作弊）。空串 = 禁用。 */
  hotkeyTogglePause: string;
  position: { x: number; y: number } | null;
  /** 界面风格：`glass`（液态玻璃）/ `doodle`（涂鸦）。 */
  skinUi: string;
  /** 键盘配列：`65` / `98` / `108`。 */
  keyboardLayout: string;
  /** 键盘朝向：`cat`（面向猫）/ `viewer`（面向观众）。 */
  keyboardFacing: string;
  /** 帧率上限：`auto` / `60` / `30`。 */
  fpsCap: string;
  /** 全屏（看视频 / 玩游戏）时自动把猫藏起来。 */
  fullscreenYield: boolean;
  /** 穿透锁定：整个窗口穿透，按住 Alt / Option 才临时接鼠标。 */
  clickThroughLock: boolean;
  /** 前台是带反作弊的游戏时自动暂停监听并隐藏。 */
  pauseOnAnticheat: boolean;
  /** 开机自启时以管理员身份运行（Windows）。 */
  autostartAdmin: boolean;
  /** 多显示器绑定：`free` / `primary` / 显示器序号（从 0 起）。 */
  monitor: string;
  /** MCP server 总开关。 */
  mcpEnabled: boolean;
  /** macOS：键盘修饰键重映射规则。 */
  macRemap: MacRemapRule[];
  deskCap: string;
  deskTray: string;
  deskMouse: string;
}

/** macOS 修饰键重映射的一条规则。 */
export interface MacRemapRule {
  /** `all` 或键盘类型号（37/38/39/40…）。 */
  device: string;
  /** LeftCommand / RightCommand / LeftControl / RightControl / LeftOption / RightOption / LeftShift / RightShift / CapsLock */
  from: string;
  /** Meta / Control / Alt / Shift / CapsLock / None */
  to: string;
}

/** 桌具配色（键帽 / 键托 / 鼠标身）—— 全局设置，不跟皮肤走。 */
export interface DeskColors {
  cap?: string;
  tray?: string;
  mouse?: string;
}

export interface InputStats {
  key: number;
  mouse: number;
}

export interface InputCapability {
  platform: string;
  backend: string;
  supported: boolean;
  /** 机器可读代号，翻译在 settings.ts 的 i18n 表里。 */
  reason: string;
  needsPermission: boolean;
  displayServer: string;
  /** `inputMonitoring` / `accessibility`（macOS 的两种授权），没有就缺省。 */
  permission?: string;
}

export interface InputStatus {
  running: boolean;
  backend: string;
  lastError: string;
  degraded: boolean;
  wantKeyboard: boolean;
  wantMouse: boolean;
  stats: InputStats;
  capability: InputCapability;
}

/** `pet:global-key` */
export interface KeyPayload {
  type: 'down' | 'up';
  code: string;
}

/** `pet:global-mouse` */
export interface MousePayload {
  type: string;
  button?: 'left' | 'middle' | 'right' | 'extra1' | 'extra2';
  x?: number;
  y?: number;
  localX?: number;
  localY?: number;
}

/** `pet:secret-state` */
export interface SecretStatePayload {
  isPassword: boolean;
  /** 密码框在猫的哪一侧（1 = 右，-1 = 左）—— 相对**桌宠窗口**算的。 */
  dir: number;
  /** 光标的屏幕 X 坐标（Windows 是物理像素，macOS 是逻辑点）。 */
  cursorX?: number;
}

export type AgentState = 'idle' | 'working' | 'thinking' | 'waiting' | 'error' | 'done';

/** `agent:state` 的一个会话。 */
export interface AgentSession {
  sessionId: string;
  state: AgentState;
  detail: string;
  at: number;
  seq: number;
  /** 来自哪个客户端（`claude-code` / `cursor` / `antigravity` / `copilot` / `mcp`）。 */
  source: string;
  /** 外部来源（MCP）上报的那句话。 */
  text?: string;
  /** 项目目录名（只有最后一段，不带路径）；拿不到就没有。 */
  project?: string;
  /** 进入 `waiting` 的毫秒时间戳；不在等待里就没有。 */
  since?: number;
  /** 账本给这个会话发的序号（气泡上的 `#N`）；外部来源、已结掉的没有。 */
  no?: number;
}

/** `agent_jump` 的返回：`reason` 是机器可读代号（`noSession` / `noPid` / `noWindow` / `notForeground` / `unsupported`）。 */
export interface JumpResult {
  ok: boolean;
  reason: string;
}

/** 收件箱里的一条（从账本推导出来的，不另存）。 */
export interface InboxItem {
  id: string;
  source: string;
  /** 项目目录名（只有最后一段，不带路径）。 */
  project: string;
  /** `waiting`（在等你）/ `done`（做完了，等你验收）。 */
  lastState: string;
  /** 累计等了你多久（正在走的等待已经折进来）。 */
  waitedMs: number;
  startedAt: number;
  endedAt: number | null;
  /** 会话还活着 —— 可以「跳过去」。 */
  live: boolean;
  /** 序号（`#N`）—— 和气泡上、账本里的是同一个。 */
  no?: number;
}

/** 收件箱：「还需要你」的那几件事。 */
export interface Inbox {
  needsYou: InboxItem[];
  waiting: InboxItem[];
  toReview: InboxItem[];
  longestWaitMs: number;
  total: number;
}

/** 账本里的一条：只有会话元数据（计数 / 状态 / 时长），没有 prompt、代码、工具参数、窗口标题。 */
export interface LedgerEntry {
  id: string;
  source: string;
  project: string;
  startedAt: number;
  endedAt: number | null;
  lastState: string;
  prompts: number;
  tools: number;
  errors: number;
  waitedMs: number;
  toolsUsed: Record<string, number>;
  resolved: { at: number; how: string } | null;
  /** 序号（`#N`）—— 同一个项目开好几个会话时靠它分清是哪一条。 */
  no?: number;
}

/** `agent:state` */
export interface AgentStatePayload {
  state: AgentState;
  sessionId: string;
  sessions: number;
  detail: string;
  source: string;
  at: number;
  /** 每个非 idle 会话各一条，最新的在前（前端只管照着画，不自己记账）。 */
  sessionList?: AgentSession[];
  /** 外部来源（MCP）上报的那句话。 */
  text?: string;
}

/** 一个客户端（Claude Code / Cursor / Antigravity / GitHub Copilot）的 hook 安装情况。 */
export interface AgentTargetStatus {
  key: string;
  label: string;
  supported: boolean;
  installed: boolean;
  settingsPath: string;
  /** 机器可读的原因码（`claudeSettingsMissing` / `cursorSettingsInvalid`…）。 */
  reason: string;
}

export interface AgentStatus {
  supported: boolean;
  installed: boolean;
  settingsPath: string;
  reason: string;
  state: AgentState;
  sessions: number;
  targets: AgentTargetStatus[];
}

/** `pet:visibility` —— 主进程裁决的窗口可见性。 */
export interface PetVisibility {
  visible: boolean;
  /** 「暂停监听并隐藏」开着。 */
  paused: boolean;
  /** 全屏退让中。 */
  yielded: boolean;
}

/** `pet:power` —— 前台程序的探测结果（每秒一次，变化了才推）。 */
export interface PowerPayload {
  /** 前台程序名（认不出来是空串）。 */
  name: string;
  fullscreen: boolean;
  /** 带反作弊的游戏。 */
  blocked: boolean;
  /** 游戏 / CAD —— 建议降到 30 帧。 */
  throttle: boolean;
  /** 小猫现在被藏起来了吗。 */
  hidden: boolean;
}

export interface MonitorInfo {
  index: number;
  name: string | null;
  primary: boolean;
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface ElevatedStatus {
  elevated: boolean;
  /** 只有 Windows 支持「以管理员身份重启」。 */
  supported: boolean;
}

export interface McpStatus {
  enabled: boolean;
  address: string;
  /** 鉴权令牌（`Authorization: Bearer <token>`）；服务没开时后端不给。 */
  token?: string;
}

/** macOS 键盘监听诊断（其它平台是 null）。 */
export interface InputDiagnostic {
  listen: boolean;
  accessibility: boolean;
  listenKind: string;
  /** 见过的键盘类型号。 */
  keyboardTypes: number[];
}

export interface LearnedModifier {
  from: string;
  device: string;
}

/** `pet:headphone-state`（以及音频快照）。 */
export interface HeadphoneState {
  connected: boolean;
  deviceName: string;
  audioActive: boolean;
  playing: boolean;
  title: string;
  artist: string;
  position: number;
  lyrics: string;
}

export interface HotkeyCheck {
  ok: boolean;
  canonical: string;
  reason: string;
}

/** `updater_check` 的返回值（⚠️ 这一个 struct 没做 camelCase，字段是下划线）。 */
export interface UpdateInfo {
  supported: boolean;
  reason: string;
  current_version: string;
  version: string;
  notes: string;
  available: boolean;
}

/** `updater:progress` */
export interface UpdateProgress {
  downloaded: number;
  total: number | null;
}

/** 自绘右键菜单的一项（`menu:items`）。 */
export interface MenuItem {
  type: string;
  label?: string;
  action?: string;
  /** 右侧显示的快捷键提示（主进程按配置里的快捷键填；留空禁用时没有这个字段）。 */
  accel?: string;
}

/** 菜单项里「点它会打开哪个窗口」的附加数据。 */
export interface OpenPayload {
  baseId?: string;
  checkUpdate?: boolean;
  [key: string]: unknown;
}

export interface PetAPI {
  getConfig: () => PetConfig;
  getSkin: () => any | null;
  getSkins: () => string;
  saveSkins: (text: string) => void;
  openSkinEditor: (baseId?: string) => Promise<void>;
  wearSkin: (id?: string) => Promise<void>;
  skinRemoved: (id?: string) => Promise<void>;
  onConfig: (cb: (cfg: PetConfig) => void) => void;
  onGlobalKey: (cb: (p: KeyPayload) => void) => void;
  onGlobalMouse: (cb: (p: MousePayload) => void) => void;
  onSecretState: (cb: (p: SecretStatePayload) => void) => void;
  /** 光标在桌宠窗口里的位置（窗口正穿透时主进程推过来，用来判断光标下面有没有东西）。 */
  onCursor: (cb: (p: { x: number; y: number }) => void) => void;
  /** 光标下面有没有东西（猫 / 键盘 / 鼠标 / 气泡）。只在值变了的时候调。 */
  setHit: (on: boolean) => Promise<void>;
  onAgentState: (cb: (p: AgentStatePayload) => void) => void;
  /** 点气泡 → 把那个会话的窗口提到前台（「带路」）。 */
  jumpToAgent?: (sessionId: string) => Promise<JumpResult>;
  /** 打开设置页的收件箱（驻留气泡里跳不过去的条目点一下走这里）。 */
  openInbox?: () => Promise<void>;
  /** 收件箱现在有什么（启动时拉一次快照，之后靠 onInbox 推）。 */
  inboxList?: () => Promise<Inbox>;
  /** 结掉一条：`how` 是机器可读代号（`jumped` = 点了驻留气泡、真的跳过去了）。 */
  inboxResolve?: (id: string, how: string) => Promise<boolean>;
  /** 收件箱变了（后端 `agent:inbox`）。 */
  onInbox?: (cb: (inbox: Inbox) => void) => void;
  getHeadphoneState: () => HeadphoneState | null;
  onHeadphoneState: (cb: (p: HeadphoneState) => void) => void;
  openSettings: () => Promise<void>;
  saveUiTheme: (theme: string) => Promise<void>;
  onUiThemeChanged: (cb: (theme: string) => void) => void;
  showContextMenu: (x: number, y: number) => Promise<void>;
  setIgnoreMouse: (ignore: boolean) => Promise<void>;
  drag: (dx: number, dy: number) => Promise<void>;
  setDragging: (on: boolean) => Promise<void>;
  /** 窗口该不该显示（用户隐藏 / 暂停监听 / 全屏退让）。 */
  onVisibility: (cb: (p: PetVisibility) => void) => void;
  /** 前台程序的探测结果变了。 */
  onPower: (cb: (p: PowerPayload) => void) => void;
  /** 气泡栈占了多高 → 让主进程把窗口往上加高（最多 240px × 缩放）。 */
  setHeadroom: (height: number) => Promise<void>;
  /** MCP 触发的动作：`happy` / `pet` / `angry` / `boop` / `chin` / `dizzy` / `curious` / `sleep` / `wake` / `tail_pat`。 */
  onAction: (cb: (p: { name: string }) => void) => void;
  quit: () => Promise<void>;
  debug: (message: string) => Promise<void>;
  /** 启动自检（C2 冒烟测试）：'ready' = 第一帧画出来了，'error' = 渲染器出问题。 */
  smoke: (kind: string, detail: string) => Promise<void>;
}

export interface SettingsAPI {
  getConfig: () => PetConfig;
  saveConfig: (config: Partial<PetConfig>) => Promise<void>;
  /** 规则在 Rust（`hotkey.rs`）里，前端不实现解析。 */
  validateHotkey: (raw: string) => Promise<HotkeyCheck>;
  setLanguage: (language: string) => Promise<void>;
  saveUiTheme: (theme: string) => Promise<void>;
  saveDesk: (desk: DeskColors) => Promise<void>;
  onUiThemeChanged: (cb: (theme: string) => void) => void;
  close: () => Promise<void>;
  resetPosition: () => Promise<void>;
  getInputStatus: () => InputStatus;
  onInputStatusChanged: (cb: (st: InputStatus) => void) => void;
  openInputPermissionSettings: () => Promise<void>;
  openSkinEditor: (baseId?: string) => Promise<void>;
  openDemo: () => Promise<void>;
  onSkinsChanged: (cb: () => void) => void;
  agentStatus: () => Promise<AgentStatus>;
  // ⚠️ 装 / 卸完返回的是**一份新的状态快照**（Rust: `Result<AgentStatus, String>`）。
  //    `target`：`claude` / `cursor` / `antigravity` / `copilot`；不传 = 全部。
  agentInstallHook: (target?: string) => Promise<AgentStatus>;
  agentUninstallHook: (target?: string) => Promise<AgentStatus>;
  /** 「复制提示词」：别的客户端该怎么配（交给 AI 去装）。 */
  agentPromptForAi: (lang?: string) => Promise<string>;
  // ---- 收件箱 / 账本（后端 ledger.rs；收件箱从账本推导，不另存一份）----
  inboxList: () => Promise<Inbox>;
  /** 用户说「结掉了」。`how`：`handled`（已经在终端处理了）；`seen` 是「跳过去」时自动记的。 */
  inboxResolve: (id: string, how: string) => Promise<boolean>;
  onInbox: (cb: (inbox: Inbox) => void) => void;
  ledgerList: () => Promise<LedgerEntry[]>;
  ledgerClear: () => Promise<boolean>;
  /** 收件箱里的「跳过去」：跟桌宠气泡点一下是同一件事。 */
  agentJump: (sessionId: string) => Promise<JumpResult>;
  getMonitors: () => Promise<MonitorInfo[]>;
  getElevatedStatus: () => Promise<ElevatedStatus>;
  /** 以管理员身份重启（Windows）。成功后本进程会自己退出。 */
  relaunchAdmin: () => Promise<void>;
  getMcpStatus: () => Promise<McpStatus>;
  reconnectInput: () => Promise<void>;
  getInputDiagnostic: () => Promise<InputDiagnostic | null>;
  resetInputPermissions: () => Promise<string>;
  learnModifier: (on: boolean) => Promise<void>;
  getLearnedModifier: () => Promise<LearnedModifier | null>;
  onLearnedModifier: (cb: () => void) => void;
  /** 把渲染进程实际用的语言报给主进程（托盘 / 窗口标题用）。 */
  reportLanguage: (lang: string) => Promise<void>;
  getAppVersion: () => string;
  checkUpdate: () => Promise<UpdateInfo>;
  installUpdate: () => Promise<void>;
  onUpdateProgress: (cb: (p: UpdateProgress) => void) => void;
  onOpen: (cb: (p: OpenPayload) => void) => void;
  getSkins: () => string;
  saveSkins: (text: string) => void;
  wearSkin: (id?: string) => Promise<void>;
  skinRemoved: (id?: string) => Promise<void>;
}

export interface SkinEditorAPI {
  getConfig: () => PetConfig;
  saveConfig: (config: Partial<PetConfig>) => Promise<void>;
  onUiThemeChanged: (cb: (theme: string) => void) => void;
  getSkins: () => string;
  saveSkins: (text: string) => void;
  wearSkin: (id?: string) => Promise<void>;
  skinRemoved: (id?: string) => Promise<void>;
  skinsChanged: () => Promise<void>;
  onOpen: (cb: (p: OpenPayload) => void) => void;
  close: () => Promise<void>;
}

export interface MenuAPI {
  onItems: (cb: (items: MenuItem[]) => void) => void;
  getItems: () => MenuItem[];
  requestItems: (cb: (items: MenuItem[]) => void) => void;
  pick: (action: string) => Promise<void>;
  close: () => Promise<void>;
  onUiThemeChanged: (cb: (theme: string) => void) => void;
  /** 把量到的菜单面板大小报给主进程（主进程据此改菜单窗口的尺寸）。 */
  setSize: (width: number, height: number) => Promise<void>;
}
