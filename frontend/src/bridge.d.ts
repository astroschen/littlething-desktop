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
  position: { x: number; y: number } | null;
  /** 界面风格：`glass`（液态玻璃）/ `doodle`（涂鸦）。 */
  skinUi: string;
  deskCap: string;
  deskTray: string;
  deskMouse: string;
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
}

export interface AgentStatus {
  supported: boolean;
  installed: boolean;
  settingsPath: string;
  reason: string;
  state: AgentState;
  sessions: number;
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
  /** 快捷键提示。⚠️ Rust 的 `MenuItem` 现在不发这个字段（Electron 时代的遗留），留着类型是为了那几行渲染代码。 */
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
  getHeadphoneState: () => HeadphoneState | null;
  onHeadphoneState: (cb: (p: HeadphoneState) => void) => void;
  openSettings: () => Promise<void>;
  saveUiTheme: (theme: string) => Promise<void>;
  onUiThemeChanged: (cb: (theme: string) => void) => void;
  showContextMenu: (x: number, y: number) => Promise<void>;
  setIgnoreMouse: (ignore: boolean) => Promise<void>;
  drag: (dx: number, dy: number) => Promise<void>;
  setDragging: (on: boolean) => Promise<void>;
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
  agentInstallHook: () => Promise<AgentStatus>;
  agentUninstallHook: () => Promise<AgentStatus>;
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
}
