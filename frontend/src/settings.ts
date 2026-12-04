import { createSkins } from './skins';
import { createSkinStore } from './skin-store';
import type { AgentStatus, HotkeyCheck, PetConfig, UpdateInfo } from './bridge';

(() => {
  const api = window.settingsAPI;
  if (!api) return;

  const cfg: PetConfig = { ...api.getConfig() };
  cfg.language = cfg.language === 'en' ? 'en' : 'zh';
  // 页面上这些 id 都在 settings.html 里写死。类型上按「表单控件」放宽：
  // value / checked / disabled 在 input、select、button 上都有，
  // 省得每个调用点都断言一遍（运行时行为一点不变）。
  type Ctl = HTMLElement & { value: string; checked: boolean; disabled: boolean };
  const $ = (id: string) => document.getElementById(id) as Ctl;

  const I18N = {
    zh: {
      title: '小叽 · 桌宠设置',
      subtitle: '设置保存在本机，重启后依然生效。',
      appearance: '外观',
      uiTheme: '界面风格',
      language: '界面语言',
      coat: '毛色',
      // 皮肤名：键名与 skins.js 的 coat id 对齐（coat_<id>）。
      // 新增皮肤时只需在 skins.js 的 COATS 里加一项，这里补一条翻译即可；
      // 没补翻译也不影响显示 —— 会退回 skins.js 里的中文名。
      coat_jiba: '叽吧猫',
      coat_tuxedo: '奶牛猫',
      coat_orange: '橘猫',
      coat_tabby: '狸花猫',
      coat_calico: '三花猫',
      coat_white: '白猫',
      coat_blue: '蓝灰猫',
      coat_rune: '符文猫',
      coat_yuanshou: '元首猫',
      coat_christmas: '圣诞猫',
      customSkin: '自定义皮肤',
      customSkinEdit: '✎ 编辑皮肤…',
      customSkinEmpty: '还没有自己的皮肤 —— 点「编辑皮肤…」画一只吧。',
      demoWindow: '演示窗口',
      demoWindowOpen: '打开演示窗口…',
      showKeyboard: '显示键盘',
      showMouse: '显示鼠标',
      leftMouse: '左手鼠标布局',
      deskCap: '键帽颜色',
      deskTray: '键托颜色',
      deskMouse: '鼠标颜色',
      deskNote: '桌具配色不跟着皮肤走。',
      deskReset: '恢复默认',
      autoDemo: '演示模式（自动打字）',
      globalKeys: '全局键盘跟随',
      globalMouse: '全局鼠标跟随',
      mouseJitter: '允许鼠标躁动',
      mouseJitterAmount: '躁动强度',
      behavior: '行为',
      hotkeyOpenSettings: '快捷键：打开设置',
      hotkeyTogglePet: '快捷键：显示 / 隐藏小猫',
      hotkeyHint: '写法：Ctrl / Alt / Shift / Meta + 一个键，比如 Ctrl+Alt+S。留空 = 禁用。',
      hotkeyBad: '这个写法认不出来',
      hotkeyNeedsModifier: '得带修饰键（Ctrl / Alt / Shift / Meta），或者用 F1–F12',
      sleepMinutes: '入睡等待（分钟）',
      scale: '整体缩放（猫和桌子一起）',
      opacity: '不透明度',
      alwaysOnTop: '永远置顶',
      autoLaunch: '开机自动启动',
      allowDrag: '允许拖动猫咪',
      secretMode: '保密模式（输密码时扭头不看）',
      headphoneMode: '耳机监听（戴耳机时小猫戴耳机并飘歌词）',
      floatNotes: '播放时飘音符（没插耳机也飘）',
      debug: '启用诊断日志',
      save: '保存',
      cancel: '取消',
      resetPosition: '重置位置',
      tip: '提示：按住猫咪本体拖动即可移动位置（可在下方「允许拖动猫咪」中关闭）；托盘图标右键可以显示/隐藏猫、打开设置或退出。全局输入跟随只读取键位与鼠标按键/移动用于驱动动画，不记录输入内容，可随时关闭。保密模式只向系统询问「当前焦点是不是密码框」，绝不读取密码内容，保密期间小键盘也不会显示任何字符。',
      minutes: ' 分钟',
      // 全局输入状态条
      stWorking: '全局跟随已就绪',
      stWorkingDetail: '猫会跟着你的键盘和鼠标动。',
      stNeedPerm: 'macOS 需要「辅助功能」授权',
      stNeedPermDetail: '没有这个授权，系统不会把你在别的软件里的输入告诉小叽。点下面的按钮打开系统设置，把小叽打开。授权后小叽会自动重装监听；如果键盘还是没反应，退出小叽再打开一次。',
      // 「输入监控」是另一个授权（监听键盘事件专用）。
      // Tauri 版走原生 CGEventTap，要的是它。
      // 写死一句会让一半的用户照着找错开关。
      stNeedPermInput: 'macOS 需要「输入监控」授权',
      stNeedPermInputDetail: '没有这个授权，小叽读不到你在别的软件里按的键（鼠标不受影响）。点下面的按钮打开系统设置 → 隐私与安全性 → 输入监控，把小叽打开。授权后小叽会自动重装监听；如果键盘还是没反应，退出小叽再打开一次。',
      stNeedPermBtn: '打开系统设置',
      stNeedPermHotkey: '快捷键需要授权',
      stNeedPermHotkeyDetail: '全局快捷键要读你在别的软件里按的键，macOS 得给「输入监控」权限，小叽才认得出这个组合键。点下面的按钮打开系统设置 → 隐私与安全性 → 输入监控，把小叽打开。授权后小叽会自动重装监听；如果快捷键还是没反应，退出小叽再打开一次。',
      stUnsupported: '这个平台暂时不支持全局跟随',
      stUnsupportedDetail: '全局键鼠跟随目前只支持 Windows、macOS 和 Linux（X11 会话）。',
      stUnsupportedHotkey: '这个平台暂时不支持全局快捷键',
      stUnsupportedHotkeyDetail: '全局快捷键要读你在别的软件里按的键，目前 Windows、macOS 和 Linux（X11 会话）能做到。Wayland 还不支持。先用右键菜单。',
      stWayland: 'Wayland 下暂时不支持全局跟随',
      stWaylandDetail: 'Wayland 下 X11 的录制只能录到一半（只听得见 X11 客户端的按键），半聋比全聋更坑人，所以不做。登录界面右下角选「Ubuntu on Xorg」用 X11 会话就能用。',
      stFailed: '全局跟随启动失败',
      stFailedDetail: '小叽没能装上系统级的输入监听。',
      // 后端返回的是**代号**（不是给人看的句子）——
      // 这个字段会被原样显示出来，英文界面下出现一段中文没法看。
      // 代号 → 文案的映射在 errorText() 里。
      stErrTapCreate: '系统级的输入监听装不上（CGEventTap 创建失败）',
      stErrHookInstall: '系统级的输入监听装不上（SetWindowsHookEx 失败）',
      stErrNoX11: '找不到 X11 显示（DISPLAY 没设，或这台机器上没跑 X11）',
      stErrNoXtst: '系统里没装 libXtst（XRecord 录全局输入要它）：装个 libxtst6 就行',
      stErrXRecord: 'XRecord 录不上全局输入（X 服务还没起来？）',
      stKeyboardBlocked: '键盘这一路被系统挡住了',
      stKeyboardBlockedDetail: '监听器起来了、鼠标也在跟，但一个键盘事件都没收到。macOS 上通常是「输入监控」还没授权，或者授权之后要退出小叽再打开一次。鼠标跟随不受影响。',
      stKeyboardSilent: '授权拿到了，但键盘还没通',
      stKeyboardSilentDetail: '「输入监控」已经授权了，可小叽还是一个键盘事件都没收到。macOS 上这种情况通常要退出并重开一次小叽才生效。鼠标跟随不受影响。',
      stDegraded: '全局跟随可能不完整',
      stDegradedDetail: '监听装上了，但系统没有授权它读取输入，功能可能不生效。',
      stOff: '全局跟随已关闭',
      stOffDetail: '打开上面的开关，小叽才会跟着你的键盘和鼠标动。',
      stRecheck: '重新检测',
      // 自动更新
      update: '更新',
      updateCurrent: '当前版本',
      updateCheck: '检查更新',
      updateCheckBtn: '检查更新',
      updateChecking: '正在检查…',
      updateUpToDate: '已经是最新版本了',
      updateUpToDateDetail: '当前版本 {v}，没什么要装的。',
      updateAvailable: '有新版本',
      updateAvailableDetail: '{v} 已经放出来了。装之前可以先看看下面这段更新说明。',
      updateInstall: '下载并安装',
      updateDownloading: '正在下载…',
      updateDownloadingDetail: '已经下了 {done}{total}',
      updateInstalling: '正在安装…',
      updateInstalled: '装好了，正在重新打开小叽…',
      updateUnsupported: '这个系统暂时不支持自动更新',
      updateUnsupportedDetail: 'Windows 和 macOS 能自动更新；Linux 这边我们发的是 deb，装到系统目录要管理员权限，暂不支持自动更新 —— 到发布页手动下就行。',
      updateFailed: '检查失败',
      updateFailedDetail: '连不上更新服务器，或者下载包没通过签名校验。稍后再试一次，或者到发布页手动下载。',
      updateNotes: '更新说明',
      updateBytes: ' {n}',
      // AI 编程伴侣（Claude Code）
      agent: '🤖 AI 编程伴侣',
      agentHook: 'Claude Code hook',
      agentInstall: '安装 hook',
      agentUninstall: '卸载 hook',
      agentInstalling: '正在安装…',
      agentUninstalling: '正在卸载…',
      agentInstalled: 'hook 已安装',
      agentInstalledDetail: '装在 {path}。当前状态：{state}，正在跑的会话：{n} 个。',
      agentNotInstalled: 'hook 还没装',
      agentNotInstalledDetail: '装上以后，Claude Code 一有动静，小叽就会跟着演（干活敲键盘、思考冒气泡、等你确认时抬头看你）。装 hook 只会往 {path} 里追加几条命令，别的 hook 都保留 —— 而且只报状态，不读你的对话内容。',
      agentIdle: '闲着',
      agentWorking: '在干活',
      agentThinking: '在思考',
      agentWaiting: '在等你确认',
      agentError: '出错了',
      agentDone: '刚干完',
      agentUnsupported: '这台机器上暂时用不了',
      agentUnsupportedDetail: '没找到 Claude Code 的设置目录，或者它的设置文件不是合法的 JSON —— 为了不弄坏你的配置，我们没有动它。',
      // agent_status 的 reason 是机器可读代号 —— 这里翻成人话。
      agentErrClaudeSettingsMissing: '找不到 Claude Code 的设置文件（{path}）',
      agentErrClaudeSettingsInvalid: 'Claude Code 的设置文件不是合法的 JSON —— 为了不弄坏你的配置，没有动它。',
      agentErrHomeUnknown: '找不到用户目录，不知道 Claude Code 的设置在哪',
      agentErrHookInstall: 'hook 装不上（写不进 ~/.claude/settings.json）',
      agentFailed: '操作失败',
      agentFailedDetail: '{err}'
    },
    en: {
      title: 'LittleThing · Desktop Pet Settings',
      subtitle: 'Settings are saved locally and apply after restart.',
      appearance: 'Appearance',
      uiTheme: 'Interface style',
      language: 'Language',
      coat: 'Coat color',
      coat_jiba: 'Jiba',
      coat_tuxedo: 'Tuxedo',
      coat_orange: 'Orange',
      coat_tabby: 'Tabby',
      coat_calico: 'Calico',
      coat_white: 'White',
      coat_blue: 'Blue-gray',
      coat_rune: 'Rune',
      coat_yuanshou: 'Marshal',
      coat_christmas: 'Christmas',
      customSkin: 'Custom skin',
      customSkinEdit: '✎ Edit skin…',
      customSkinEmpty: 'No custom skins yet — hit "Edit skin…" to make one.',
      demoWindow: 'Demo window',
      demoWindowOpen: 'Open demo window…',
      showKeyboard: 'Show keyboard',
      showMouse: 'Show mouse',
      leftMouse: 'Left-handed layout',
      deskCap: 'Keycap color',
      deskTray: 'Tray color',
      deskMouse: 'Mouse color',
      deskNote: 'Desk colours are global — they do not follow the coat.',
      deskReset: 'Reset',
      autoDemo: 'Demo mode (auto typing)',
      globalKeys: 'Global keyboard follow',
      globalMouse: 'Global mouse follow',
      mouseJitter: 'Allow mouse jitter',
      mouseJitterAmount: 'Jitter strength',
      behavior: 'Behavior',
      hotkeyOpenSettings: 'Shortcut: open settings',
      hotkeyTogglePet: 'Shortcut: show / hide the cat',
      hotkeyHint: 'Format: Ctrl / Alt / Shift / Meta + one key, e.g. Ctrl+Alt+S. Leave empty to disable.',
      hotkeyBad: 'This does not look like a shortcut',
      hotkeyNeedsModifier: 'It needs a modifier (Ctrl / Alt / Shift / Meta), or use F1–F12',
      sleepMinutes: 'Sleep after (minutes)',
      scale: 'Overall scale (cat and desk together)',
      opacity: 'Opacity',
      alwaysOnTop: 'Always on top',
      autoLaunch: 'Launch at login',
      allowDrag: 'Allow dragging the cat',
      secretMode: 'Secret mode (look away while typing passwords)',
      headphoneMode: 'Headphone mode (wear headphones & float lyrics)',
      floatNotes: 'Float notes while audio plays (no headphones needed)',
      debug: 'Enable diagnostic log',
      save: 'Save',
      cancel: 'Cancel',
      resetPosition: 'Reset position',
      tip: 'Tip: press and drag the cat itself to move it (you can turn this off with "Allow dragging the cat" below); right-click the tray icon to show/hide the cat, open the settings or quit. Global input follow only reads keys and mouse buttons/position to drive the animation; nothing is recorded, and it can be turned off anytime. Secret mode only asks the system whether the focused control is a password field; it never reads password content, and no character is shown on the on-screen keyboard while you type.',
      minutes: ' min',
      stWorking: 'Global follow is ready',
      stWorkingDetail: 'The cat will move along with your keyboard and mouse.',
      stNeedPerm: 'macOS needs "Accessibility" permission',
      stNeedPermDetail: 'Without this permission the system will not tell LittleThing what you type in other apps. Hit the button below to open System Settings and turn LittleThing on. The listener is reinstalled automatically — if the keyboard still does not respond, quit and reopen LittleThing once.',
      stNeedPermInput: 'macOS needs "Input Monitoring" permission',
      stNeedPermInputDetail: 'Without this permission LittleThing cannot see the keys you press in other apps (the mouse still works). Hit the button below to open System Settings → Privacy & Security → Input Monitoring and turn LittleThing on. The listener is reinstalled automatically — if the keyboard still does not respond, quit and reopen LittleThing once.',
      stNeedPermBtn: 'Open System Settings',
      stNeedPermHotkey: 'The shortcut needs permission',
      stNeedPermHotkeyDetail: 'Global shortcuts read the keys you press in other apps, so macOS needs the Input Monitoring permission before LittleThing can recognise the combination. Hit the button below to open System Settings → Privacy & Security → Input Monitoring and turn LittleThing on. The listener is reinstalled automatically — if the shortcut still does not respond, quit and reopen LittleThing once.',
      stUnsupported: 'Global follow is not available on this platform',
      stUnsupportedDetail: 'Global key and mouse follow currently supports Windows, macOS and Linux (X11 sessions).',
      stUnsupportedHotkey: 'Global shortcuts are not available on this platform',
      stUnsupportedHotkeyDetail: 'Global shortcuts read the keys you press in other apps; Windows, macOS and Linux (X11 sessions) can do that today. Wayland is not supported yet. Use the right-click menu for now.',
      stWayland: 'Global follow is not available on Wayland',
      stWaylandDetail: 'On Wayland, X11 recording only catches half of it (keys pressed inside X11 apps only). Half-deaf is worse than deaf, so we skip it. Pick "Ubuntu on Xorg" at the bottom right of the login screen to use an X11 session.',
      stFailed: 'Global follow failed to start',
      stFailedDetail: 'LittleThing could not install the system-level input listener.',
      // Backend failures come back as machine-readable codes, not sentences —
      // they are shown verbatim, so an English UI would otherwise show Chinese.
      stErrTapCreate: 'The system-level input listener could not be installed (CGEventTap creation failed)',
      stErrHookInstall: 'The system-level input listener could not be installed (SetWindowsHookEx failed)',
      stErrNoX11: 'No X11 display found (DISPLAY is not set, or this machine does not run X11)',
      stErrNoXtst: 'libXtst is missing (XRecord needs it to record global input): install libxtst6',
      stErrXRecord: 'XRecord could not start recording global input (is the X server up?)',
      stKeyboardBlocked: 'The keyboard path is blocked by the system',
      stKeyboardBlockedDetail: 'The listener is up and the mouse is following, but not a single key event came through. On macOS this usually means "Input Monitoring" is still off, or you need to quit and reopen LittleThing once after granting it. Mouse follow is unaffected.',
      stKeyboardSilent: 'Permission granted, but the keyboard is still silent',
      stKeyboardSilentDetail: '"Input Monitoring" is granted, yet LittleThing still receives no key events at all. On macOS this usually needs one quit-and-relaunch of LittleThing. Mouse follow is unaffected.',
      stDegraded: 'Global follow may be incomplete',
      stDegradedDetail: 'The listener is installed, but the system has not authorized it to read input, so it may not work.',
      stOff: 'Global follow is off',
      stOffDetail: 'Turn on the switch above for the cat to follow your keyboard and mouse.',
      stRecheck: 'Re-check',
      // Auto update
      update: 'Update',
      updateCurrent: 'Current version',
      updateCheck: 'Check for updates',
      updateCheckBtn: 'Check',
      updateChecking: 'Checking…',
      updateUpToDate: 'You are up to date',
      updateUpToDateDetail: '{v} is the latest version — nothing to install.',
      updateAvailable: 'A new version is out',
      updateAvailableDetail: '{v} has been released. Read the notes below before installing.',
      updateInstall: 'Download and install',
      updateDownloading: 'Downloading…',
      updateDownloadingDetail: 'Downloaded {done}{total}',
      updateInstalling: 'Installing…',
      updateInstalled: 'Installed — reopening LittleThing…',
      updateUnsupported: 'Automatic updates are not available on this system',
      updateUnsupportedDetail: 'Windows and macOS can update themselves. On Linux we ship a .deb, which needs administrator rights to install, so automatic updates are not available there — grab it from the releases page instead.',
      updateFailed: 'The check failed',
      updateFailedDetail: 'Could not reach the update server, or the downloaded package failed the signature check. Try again later, or download it from the releases page.',
      updateNotes: 'Release notes',
      updateBytes: ' {n}',
      // AI coding companion (Claude Code)
      agent: '🤖 AI Coding Companion',
      agentHook: 'Claude Code hook',
      agentInstall: 'Install hook',
      agentUninstall: 'Uninstall hook',
      agentInstalling: 'Installing…',
      agentUninstalling: 'Uninstalling…',
      agentInstalled: 'Hook is installed',
      agentInstalledDetail: 'Installed in {path}. Current state: {state}. Running sessions: {n}.',
      agentNotInstalled: 'Hook is not installed',
      agentNotInstalledDetail: 'Once installed, LittleThing acts along whenever Claude Code does something (paws on the keyboard while working, a thought bubble while thinking, looks at you while it waits for your confirmation). Installing only appends a few commands to {path} and keeps every other hook — and it reports state only, never the content of your conversations.',
      agentIdle: 'Idle',
      agentWorking: 'Working',
      agentThinking: 'Thinking',
      agentWaiting: 'Waiting for you',
      agentError: 'Something went wrong',
      agentDone: 'Just finished',
      agentUnsupported: 'Not available on this machine',
      agentUnsupportedDetail: "Claude Code's settings folder was not found, or its settings file is not valid JSON — we left it untouched rather than risk breaking it.",
      // The reason from agent_status is a machine-readable code — turn it into a sentence.
      agentErrClaudeSettingsMissing: 'Could not find the Claude Code settings file ({path})',
      agentErrClaudeSettingsInvalid: 'The Claude Code settings file is not valid JSON — it was left untouched so your configuration cannot break.',
      agentErrHomeUnknown: 'Could not find the home directory, so the location of the Claude Code settings is unknown',
      agentErrHookInstall: 'The hook could not be installed (writing ~/.claude/settings.json failed)',
      agentFailed: 'The operation failed',
      agentFailedDetail: '{err}'
    }
  };

  function t(key) {
    const table = I18N[cfg.language] || I18N.zh;
    return table[key] || I18N.zh[key] || key;
  }

  // catch 拿到的是 unknown —— 把「出错的原因」变成一句能显示的话。
  const errText = (err: unknown) => String((err instanceof Error && err.message) || err || '');

  // 后端报的错是**代号**（tapCreateFailed / hookInstallFailed / keyboardBlocked），
  // 不是给人看的句子 —— 因为这个字段会被原样显示在提示条里，
  // 英文界面下出现一段中文没法看。这里把代号翻成人话。
  //
  // 不认识的代号原样返回（万一是以后新加的后端写的），别吞掉。
  const ERROR_TEXT = {
    tapCreateFailed: 'stErrTapCreate',
    hookInstallFailed: 'stErrHookInstall',
    keyboardBlocked: 'stKeyboardBlocked',
    // 「授权中途拿到了，但一个键都没收到」——
    // 跟 keyboardBlocked 的区别是：这次是**授权之后**才哑的，
    // 处置办法也不一样（要重启一次小叽，不是再去授权一遍）。
    keyboardSilent: 'stKeyboardSilent',
    // 权限类的代号（后端 capability.reason 里逗号分隔的那几个）。
    needInputMonitoring: 'stNeedPermInput',
    // macOS 10.15 之前没有「输入监控」，那时监听键盘靠的是「辅助功能」。
    needAccessibilityForKeyboard: 'stNeedPerm',
    needAccessibility: 'stNeedPerm',
    unsupportedPlatform: 'stUnsupported',
    // Linux 的 Wayland 会话 —— 不是「平台不支持」，是「这个桌面环境不支持」。
    waylandUnsupported: 'stWayland',
    // Linux 起不来 XRecord 的几种原因。
    noX11Display: 'stErrNoX11',
    noX11Lib: 'stErrNoX11',
    noXtstLib: 'stErrNoXtst',
    xrecordUnavailable: 'stErrXRecord',
    // AI 编程伴侣（Claude Code）的 reason 代号。
    claudeSettingsMissing: 'agentErrClaudeSettingsMissing',
    claudeSettingsInvalid: 'agentErrClaudeSettingsInvalid',
    homeUnknown: 'agentErrHomeUnknown'
  };
  function errorText(code) {
    if (!code) return '';
    const key = ERROR_TEXT[code];
    return key ? t(key) : code;
  }

  // ---------- 全局快捷键 ----------
  //
  // ⚠️ 规则**只有一份**，在 Rust 那边的 `src-tauri/src/hotkey.rs`。
  //    这里**不实现**任何解析规则，只把用户写的原话发过去问一句。
  //
  //    为什么不让前端自己判：
  //    两份规则迟早会跑偏，跑偏的表现是「设置页说没问题，
  //    存进去后端却判成坏的、把配置退回默认值」——
  //    快捷键一点反应都没有，用户完全不知道发生了什么。
  const HOTKEY_FIELDS = ['hotkeyOpenSettings', 'hotkeyTogglePet'];

  // 问后端：这个写法认不认？认的话规范串长什么样。
  // 返回 { ok, canonical, reason }，reason 只有 '' / 'bad' / 'needsModifier'。
  async function askBackend(raw: string) {
    const text = String(raw || '');
    let res: HotkeyCheck | null = null;
    try {
      res = api.validateHotkey ? await api.validateHotkey(text) : null;
    } catch (err) {
      res = null;
    }
    // 后端没回话（页面在浏览器里开着、或者桥坏了）——
    // 那就别拦着用户了，存下去后端自己会兜底（sanitize.rs 的护栏）。
    if (!res || typeof res.ok !== 'boolean') {
      return { ok: true, canonical: text, reason: '' };
    }
    return { ok: !!res.ok, canonical: res.canonical || '', reason: res.reason || '' };
  }

  // 校验两个快捷键输入框。写坏了就当场标红 + 说清哪儿不对。
  // 返回 null 表示没问题；否则返回出问题的那个输入框的 id。
  async function checkHotkeyInputs() {
    let badId: string | null = null;
    for (const id of HOTKEY_FIELDS) {
      const el = $(id);
      if (!el) continue;
      const r = await askBackend(el.value);
      if (r.ok) {
        el.classList.remove('bad');
        el.title = t('hotkeyHint');
        el.dataset.canonical = r.canonical;
      } else {
        el.classList.add('bad');
        el.title = t(r.reason === 'needsModifier' ? 'hotkeyNeedsModifier' : 'hotkeyBad');
        if (!badId) badId = id;
      }
    }
    return badId;
  }

  // 皮肤列表来自 assets/skins.js 的 COATS —— 设置页不再维护第二份清单。
  // 名字优先用 I18N 里的 coat_<id>（英文界面用），没有翻译就退回 skins 里的中文名。
  const COATS = createSkins ? createSkins().COATS : [];

  // 用户自己的皮肤存在 userData 目录的文件里（网页版存在 localStorage）。
  // 格式一样，所以两边用的是同一个存储模块。
  const skinStore = createSkinStore({
    key: 'littlething.skins',
    read: () => (window.settingsAPI && window.settingsAPI.getSkins) ? window.settingsAPI.getSkins() : '',
    write: text => { if (window.settingsAPI && window.settingsAPI.saveSkins) window.settingsAPI.saveSkins(text); },
  });

  function coatLabel(c: any) {
    // 用户自己的皮肤没有翻译 —— 它叫什么就是什么。
    if (c.custom) return c.name || c.id;
    const zh = I18N.zh['coat_' + c.id], en = I18N.en['coat_' + c.id];
    if (cfg.language === 'en' && en) return en;
    return zh || en || c.name || c.id;
  }
  function renderCoats() {
    const sel = $('coat');
    const prev = sel.value || cfg.skinId || cfg.coat;
    sel.innerHTML = '';
    // 内置皮肤在前，用户自己的在后 —— 顺序不变，用户不会找不到常用的。
    const list = skinStore.all();
    for (const c of list) {
      const o = document.createElement('option');
      o.value = c.id;
      o.textContent = coatLabel(c);
      sel.appendChild(o);
    }
    // 配置里的皮肤可能已经被删了 —— 选第一个能用的，别留下空值
    if (list.some(c => c.id === prev)) sel.value = prev;
    else if (list.length) sel.value = list[0].id;
  }

  // 用户自己的皮肤单独列一排，免得和内置的混在一起分不清。
  function renderMySkins() {
    const row = $('mySkinsRow');
    const box = $('mySkins');
    if (!row || !box) return;
    const mine = skinStore.mine();
    box.innerHTML = '';
    if (!mine.length) {
      row.hidden = true;
      return;
    }
    row.hidden = false;
    const current = cfg.skinId || cfg.coat;
    for (const s of mine) {
      const b = document.createElement('button');
      b.type = 'button';
      b.title = t('customSkinEdit');
      const sw = document.createElement('span');
      sw.className = 'sw';
      sw.style.background = s.fur || '#888';
      b.appendChild(sw);
      b.appendChild(document.createTextNode(s.name || s.id));
      b.setAttribute('aria-pressed', String(s.id === current));
      b.addEventListener('click', () => {
        // 点一下就穿上 —— 不用先在下拉框里选再点保存。
        if (api.wearSkin) api.wearSkin(s.id);
        cfg.skinId = s.id;
        $('coat').value = s.id;
        renderMySkins();
        renderCoats();
      });
      box.appendChild(b);
    }
  }

  function renderRanges() {
    $('sleepMinutesVal').textContent = Number($('sleepMinutes').value) + t('minutes');
    $('scaleVal').textContent = Math.round(Number($('scale').value) * 100) + '%';
    $('opacityVal').textContent = Math.round(Number($('opacity').value) * 100) + '%';
    $('mouseJitterAmountVal').textContent = Math.round(Number($('mouseJitterAmount').value)) + '%';
  }

  // 强度滑杆是「允许鼠标躁动」的从属控件：开关没开就藏起来。
  // 用户不该在功能关闭时还要面对一个调不动的滑杆。
  function syncJitterRow() {
    const on = $('mouseJitter').checked;
    $('mouseJitterAmountRow').hidden = !on;
  }

  // ---------- 全局输入状态条 ----------
  //
  // 这个条子的核心原则：**如实说**。
  //
  // 之前 Windows 上 setLoginItemSettings 静默失败（不报错但也没生效），
  // 用户完全不知道发生了什么，只能以为功能坏了。同一类问题在
  // 「全局跟随」上更常见：macOS 没授权、Linux 跑在 Wayland、
  // 钩子装失败 —— 三种情况表现完全一样（猫眼睛不动），
  // 但原因和解法完全不同。所以必须把原因显示出来。
  //
  // 什么时候显示：
  //   - 用户开了跟随开关，但后端没正常工作 → 显示 bad/warn
  //   - 平台不支持 → 显示 bad
  //   - 一切正常 → 不显示（正常时不该占地方）
  //
  // 什么时候不显示：
  //   - 用户根本没开跟随开关 → 不显示（没开就没必要提醒）
  function inputStatusState() {
    if (!api.getInputStatus) return null;
    let st;
    try { st = api.getInputStatus(); } catch (_) { return null; }
    if (!st) return null;
    const caps = st.capability || {};

    // 快捷键也要读键盘事件 ——
    // 所以「只设了快捷键、没开跟随」的用户也得能看到状态条。
    const hotkeyOn = !!(cfg.hotkeyOpenSettings || cfg.hotkeyTogglePet);

    // 用户没开任何一项 → 无话可说。
    if (!cfg.globalKeys && !cfg.globalMouse && !hotkeyOn) return null;

    // 平台层面就不支持（Linux 的 Wayland 会话之类）
    if (caps.supported === false) {
      // ⚠️ Wayland 不一样：不是「这个平台不支持」，是「这个**桌面环境**不支持」——
      //    换个 X11 会话就能用，所以得说清楚怎么换，
      //    不然用户看着像装错了。
      const wayland = (caps.reason || '').indexOf('waylandUnsupported') >= 0;
      // 只设了快捷键的话，说清楚是**快捷键**用不了 ——
      // 不然用户看到「全局跟随不支持」，会以为自己哪里没打开。
      if (hotkeyOn && !cfg.globalKeys && !cfg.globalMouse) {
        return {
          level: 'bad',
          title: wayland ? t('stWayland') : t('stUnsupportedHotkey'),
          detail: wayland ? t('stWaylandDetail') : t('stUnsupportedHotkeyDetail'),
          action: null
        };
      }
      return {
        level: 'bad',
        title: wayland ? t('stWayland') : t('stUnsupported'),
        detail: wayland ? t('stWaylandDetail') : t('stUnsupportedDetail'),
        action: null
      };
    }

    // macOS 缺系统授权 —— 启动会「成功」但收不到事件。
    //
    // ⚠️ 要哪一种授权，后端用 `capability.permission` 告诉前端：
    //   'inputMonitoring' → 「输入监控」（10.15+，监听键盘事件用的）
    //   'accessibility'   → 「辅助功能」（10.15 之前的 macOS）
    // 写死一句会让一半的用户照着找错开关。
    // ⚠️ 只在**用户真的要读键盘**的时候才提示。
    //    只开鼠标跟随的用户不需要「输入监控」授权 ——
    //    后端的 needsPermission 不看键盘开关，得在这里自己挡一下，
    //    不然会被催着去开一个用不上的权限。
    //
    //    快捷键也算要读键盘（它判的就是组合键）。
    if (caps.needsPermission && (cfg.globalKeys || hotkeyOn)) {
      const inputMonitor = caps.permission === 'inputMonitoring';
      // 只设了快捷键的话，说清楚是**快捷键**要授权 ——
      // 否则用户会去「键盘跟随」那一栏找开关，而那一栏根本没开。
      const onlyHotkey = hotkeyOn && !cfg.globalKeys;
      if (onlyHotkey) {
        return {
          level: 'warn',
          title: t('stNeedPermHotkey'),
          detail: t('stNeedPermHotkeyDetail'),
          action: { label: t('stNeedPermBtn'), kind: 'open-permission' }
        };
      }
      return {
        level: 'warn',
        title: inputMonitor ? t('stNeedPermInput') : t('stNeedPerm'),
        detail: inputMonitor ? t('stNeedPermInputDetail') : t('stNeedPermDetail'),
        action: { label: t('stNeedPermBtn'), kind: 'open-permission' }
      };
    }

    // 后端启动失败
    if (!st.running && st.lastError) {
      return {
        level: 'bad',
        title: t('stFailed'),
        // ⚠️ 后端给的是代号，翻译了再显示（英文界面下别冒中文）。
        detail: errorText(st.lastError) + ' — ' + t('stFailedDetail'),
        action: null
      };
    }

    // 「授权中途拿到了，但键盘一直没通」——
    // 比下面的 keyboardBlocked 更具体：这次是**授权之后**才哑的，
    // 所以要说的是「重启一次」，不是「再去授权一遍」。
    // ⚠️ 必须排在 keyboardBlocked 前面 —— 它的条件 keyboardSilent 也满足。
    if (st.lastError === 'keyboardSilent') {
      return {
        level: 'warn',
        title: t('stKeyboardSilent'),
        detail: t('stKeyboardSilentDetail'),
        action: { label: t('stRecheck'), kind: 'recheck' }
      };
    }

    // 键盘那一路被挡住了 ——
    // 监听器起来了、鼠标在跟，但一个键都没收到。
    // macOS 上最常见：授权了但 tap 没重建，或者授权之后需要重启一次小叽。
    // 这时候**不能**说「一切正常」—— 键盘确实还是死的。
    const stats = st.stats || {};
    const keysWanted = cfg.globalKeys;
    if (st.lastError === 'keyboardBlocked' ||
        (st.running && st.degraded && keysWanted && stats.mouse > 0 && stats.key === 0)) {
      return {
        level: 'warn',
        title: t('stKeyboardBlocked'),
        detail: t('stKeyboardBlockedDetail'),
        action: { label: t('stRecheck'), kind: 'recheck' }
      };
    }

    // 后端起来了但处于降级态
    if (st.running && st.degraded) {
      return {
        level: 'warn',
        title: t('stDegraded'),
        detail: t('stDegradedDetail'),
        action: { label: t('stRecheck'), kind: 'recheck' }
      };
    }

    // 一切正常 —— 不显示。
    return null;
  }

  function renderInputStatus() {
    const box = $('inputStatus');
    if (!box) return;
    const s = inputStatusState();
    if (!s) {
      box.classList.remove('show', 'ok', 'warn', 'bad');
      return;
    }
    box.classList.add('show');
    box.classList.remove('ok', 'warn', 'bad');
    box.classList.add(s.level);
    $('inputStatusTitle').textContent = s.title;
    $('inputStatusDetail').textContent = s.detail;

    const btn = $('inputStatusAction');
    if (!s.action) {
      btn.hidden = true;
      return;
    }
    btn.hidden = false;
    btn.textContent = s.action.label;
    btn.onclick = () => {
      if (s.action.kind === 'open-permission') {
        if (api.openInputPermissionSettings) api.openInputPermissionSettings();
      } else if (s.action.kind === 'recheck') {
        renderInputStatus();
      }
    };
  }

  // ---------- AI 编程伴侣（Claude Code）----------
  //
  // ⚠️ 装 hook 一定是用户点的 —— 后端不自动装，这里也不自动装。
  //   hook 只报「在干什么」，不碰对话内容（见 docs/agent-companion.md §8）。
  //
  // ⚠️ 后端还没上这个功能时（api.agentStatus 不存在）整段跳过，
  //   设置页照旧能用。
  const agentBox = $('agentStatus');
  const agentTitle = $('agentStatusTitle');
  const agentDetail = $('agentStatusDetail');
  const agentHookBtn = $('agentHookBtn');
  let agentInfo: AgentStatus | null = null;  // 最近一次 agent_status 的结果
  let agentErrUntil = 0;         // 出错提示留一会儿，别被定时刷新抹掉
  const AGENT_STATE_TEXT = {
    idle: 'agentIdle', working: 'agentWorking', thinking: 'agentThinking',
    waiting: 'agentWaiting', error: 'agentError', done: 'agentDone'
  };
  // ⚠️ hookInstallFailed 在 ERROR_TEXT 里说的是「系统级输入监听装不上」，
  //   在 AI 伴侣这儿是另一回事 —— 所以单独覆盖，别串台。
  const AGENT_REASON_TEXT = { hookInstallFailed: 'agentErrHookInstall' };
  function agentReasonText(code) {
    if (!code) return '';
    const key = AGENT_REASON_TEXT[code];
    return key ? t(key) : errorText(code);
  }

  function showAgent(level, title, detail) {
    if (!agentBox) return;
    agentBox.classList.add('show');
    agentBox.classList.remove('ok', 'warn', 'bad');
    if (level) agentBox.classList.add(level);
    if (agentTitle) agentTitle.textContent = title;
    if (agentDetail) agentDetail.textContent = detail || '';
  }

  function renderAgentStatus() {
    if (!agentBox) return;
    const info = agentInfo;
    if (!info) {
      agentBox.classList.remove('show', 'ok', 'warn', 'bad');
      if (agentHookBtn) agentHookBtn.textContent = t('agentInstall');
      return;
    }
    if (info.supported === false) {
      showAgent('warn', t('agentUnsupported'), t('agentUnsupportedDetail'));
    } else if (info.installed) {
      const state = t(AGENT_STATE_TEXT[info.state] || 'agentIdle');
      const n = Number(info.sessions) || 0;
      showAgent('ok', t('agentInstalled'),
        fill(t('agentInstalledDetail'), { path: info.settingsPath || '', state: state, n: n }));
    } else {
      const reason = fill(agentReasonText(info.reason), { path: info.settingsPath || '' });
      showAgent('warn', t('agentNotInstalled'),
        fill(t('agentNotInstalledDetail'), { path: info.settingsPath || '' }) +
        (reason ? '\n' + reason : ''));
    }
    // 装过就显示卸载，没装就显示安装。
    if (agentHookBtn) {
      agentHookBtn.textContent = info.installed ? t('agentUninstall') : t('agentInstall');
      // 这台机器上装不了（找不到 ~/.claude，或者它的 settings.json 不是合法 JSON）
      // → 按钮别给了，给了也是白给。
      agentHookBtn.disabled = info.supported === false;
    }
  }

  async function refreshAgentStatus() {
    if (!api.agentStatus) return null;
    try {
      agentInfo = await api.agentStatus();
    } catch (err) {
      console.error('agent: status failed', err);
      agentInfo = null;
      const msg = errText(err);
      agentErrUntil = performance.now() + 8000;
      showAgent('bad', t('agentFailed'), fill(t('agentFailedDetail'), { err: msg }));
      return null;
    }
    // 出错提示还在屏幕上就别急着覆盖它。
    if (performance.now() < agentErrUntil) return agentInfo;
    renderAgentStatus();
    return agentInfo;
  }

  if (agentHookBtn) {
    agentHookBtn.addEventListener('click', async () => {
      // 平台不支持就别试了（后端也会失败，白白报错）。
      if (!agentInfo || agentInfo.supported === false) return;
      const installing = !(agentInfo && agentInfo.installed);
      const fn = installing ? api.agentInstallHook : api.agentUninstallHook;
      if (!fn) return;
      agentHookBtn.disabled = true;
      showAgent('warn', installing ? t('agentInstalling') : t('agentUninstalling'), '');
      try {
        // 后端装/卸完返回的就是一份新的状态快照。
        agentInfo = await fn() || agentInfo;
        agentErrUntil = 0;
        renderAgentStatus();
      } catch (err) {
        console.error('agent: hook failed', err);
        const msg = errText(err);
        // 失败原因可能是代号，也可能是后端给的人话 —— 能翻就翻，翻不了原样显示。
        await refreshAgentStatus();
        agentErrUntil = performance.now() + 8000;
        showAgent('bad', t('agentFailed'),
          fill(t('agentFailedDetail'), { err: agentReasonText(msg) || msg }));
        if (agentHookBtn) agentHookBtn.disabled = false;
      }
    });
  }

  // 状态是活的（Claude Code 随时在动），所以定期拉一次。
  if (typeof api.agentStatus === 'function') {
    refreshAgentStatus();
    setInterval(refreshAgentStatus, 3000);
  }

  function applyLanguage() {
    document.documentElement.lang = cfg.language === 'en' ? 'en' : 'zh-CN';
    document.title = t('title');
    document.querySelectorAll<HTMLElement>('[data-i18n]').forEach(el => {
      el.textContent = t(el.dataset.i18n);
    });
    $('language').value = cfg.language;
    renderCoats();     // 皮肤名也要跟着语言变
    renderMySkins();
    renderRanges();
    renderInputStatus();
    renderAgentStatus();   // AI 伴侣那块也要跟着语言变
  }

  // ---------- 界面风格（液态玻璃 / 卡通涂鸦） ----------
  //
  // ⚠️ 为什么切换**立即存盘**，不等用户点「保存」：
  //   风格是「看到什么」而不是「做了什么」—— 用户切了风格就是想要它，
  //   如果非得再点一次保存，那这一眼就白看了。
  //   皮肤编辑器那边也是这个路子（切风格立刻生效）。
  //
  // ⚠️ 为什么走独立通道 saveUiTheme，而不是复用 api.saveConfig：
  //   api.saveConfig 走的是 settings:save-config，主进程那边会
  //   settingsWindow.close() —— 切个风格就把设置窗口关掉，显然不对。
  const root = document.getElementById('settingsRoot') as HTMLElement;
  const uiSwitch = document.getElementById('uiSwitch') as HTMLElement | null;

  function applyUiTheme(theme: string | null | undefined) {
    const id = theme === 'doodle' ? 'doodle' : 'glass';
    // 三处都要打上：<html> 给共享变量用，<body> 给页面背景用，
    // .settings-root 给内容区的样式门控用。
    document.documentElement.setAttribute('data-skin-ui', id);
    document.body.setAttribute('data-skin-ui', id);
    root.setAttribute('data-skin-ui', id);
    if (uiSwitch) {
      uiSwitch.querySelectorAll<HTMLElement>('.ui-btn').forEach(b => {
        b.setAttribute('aria-pressed', String(b.dataset.theme === id));
      });
    }
    cfg.skinUi = id;
  }

  if (uiSwitch) {
    uiSwitch.addEventListener('click', e => {
      const btn = (e.target as Element).closest<HTMLElement>('.ui-btn');
      if (!btn) return;
      applyUiTheme(btn.dataset.theme);
      // 立刻存 —— 只带 skinUi 这一个键，别的一概不碰。
      if (api.saveUiTheme) api.saveUiTheme(cfg.skinUi);
    });
  }
  // 初始风格：跟着上次存的那套走，默认液态玻璃。
  //
  // ⚠️ URL 参数优先 —— 主进程加载时把当前风格写进了 ?theme=xxx。
  //   为什么不让 applyUiTheme 自己兜底：
  //   applyUiTheme 是在脚本执行时跑的，而脚本在 <body> 之后加载 ——
  //   浏览器已经画过第一帧了（玻璃色的窗口闪一下才变成涂鸦）。
  //   URL 参数让 <html> 的静态属性一开始就是对的。
  //
  //   两边都取，以 URL 为准 —— 它是主进程刚写的，最新。
  let initialTheme = cfg.skinUi === 'doodle' ? 'doodle' : 'glass';
  try {
    const q = new URLSearchParams(location.search).get('theme');
    if (q === 'doodle' || q === 'glass') initialTheme = q;
  } catch (_) {}
  applyUiTheme(initialTheme);

  // 别的窗口（皮肤编辑器）改了界面风格，设置页要跟着换。
  //
  // ⚠️ 这里只改外观，不往回存 —— 那个风格主进程已经存过了，
  //   再存一遍会引发「广播 → 又广播」的回环。
  if (api.onUiThemeChanged) {
    api.onUiThemeChanged(theme => applyUiTheme(theme));
  }

  renderCoats();
  renderMySkins();
  $('coat').value = cfg.skinId || cfg.coat;
  ['showKeyboard', 'showMouse', 'leftMouse', 'autoDemo', 'globalKeys', 'globalMouse', 'mouseJitter', 'alwaysOnTop', 'autoLaunch', 'allowDrag', 'secretMode', 'headphoneMode', 'floatNotes', 'debug']
    .forEach(id => { $(id).checked = !!cfg[id]; });

  const ranges = ['sleepMinutes', 'scale', 'opacity'];
  ranges.forEach(id => {
    $(id).value = cfg[id];
  });

  // 躁动强度：配置里存 0..1，滑杆用 0..100（整数更好点）。
  // 换算放在这一层，cat.js 只认 0..1。
  $('mouseJitterAmount').value = String(Math.round((+cfg.mouseJitterAmount || 0) * 100));
  syncJitterRow();

  // 全局快捷键。空 = 禁用。
  //
  // ⚠️ 存盘前不校验：配置里的值本来就是后端存下来的规范串，
  //    不用再问一遍（省两次 IPC）。
  HOTKEY_FIELDS.forEach(id => {
    const el = $(id);
    if (!el) return;
    el.value = cfg[id] || '';
    el.title = t('hotkeyHint');
    el.dataset.canonical = el.value;
  });
  // 用户改完（失焦）再验一次 —— 边打字边问后端太吵。
  HOTKEY_FIELDS.forEach(id => {
    const el = $(id);
    if (el) el.addEventListener('change', () => { checkHotkeyInputs(); });
  });

  // ---------- 桌具配色（键帽 / 键托 / 鼠标身） ----------
  //
  // ⚠️ 为什么独立一条通道、而且**立即存盘**：
  //   和「界面风格」一个路子 —— 颜色是「看到什么」而不是「做了什么」。
  //   桌宠就开在旁边，拖色板时它实时变色，拖完就是最终结果。
  //   走 settings:save-desk 而不是 saveConfig：后者会关掉设置窗口。
  //
  // ⚠️ cfg 必须跟着一起更新：
  //   点「保存」时会把整份 cfg 发回主进程。cfg 里若还是旧颜色，
  //   就把刚改好的新颜色又盖回去了。
  const DESK_DEFAULT = { cap: '#fbfbf3', tray: '#22231f', mouse: '#fbfbf3' };
  const deskInputs = { cap: $('deskCap'), tray: $('deskTray'), mouse: $('deskMouse') };

  function readDesk() {
    return {
      cap: deskInputs.cap.value || DESK_DEFAULT.cap,
      tray: deskInputs.tray.value || DESK_DEFAULT.tray,
      mouse: deskInputs.mouse.value || DESK_DEFAULT.mouse
    };
  }
  function writeDesk(d) {
    deskInputs.cap.value = d.cap;
    deskInputs.tray.value = d.tray;
    deskInputs.mouse.value = d.mouse;
  }
  function pushDesk() {
    const d = readDesk();
    cfg.deskCap = d.cap;
    cfg.deskTray = d.tray;
    cfg.deskMouse = d.mouse;
    if (api.saveDesk) api.saveDesk(d);
  }

  writeDesk({
    cap: cfg.deskCap || DESK_DEFAULT.cap,
    tray: cfg.deskTray || DESK_DEFAULT.tray,
    mouse: cfg.deskMouse || DESK_DEFAULT.mouse
  });
  for (const k of Object.keys(deskInputs)) {
    deskInputs[k].addEventListener('input', pushDesk);
  }
  const deskResetBtn = $('deskReset');
  if (deskResetBtn) {
    deskResetBtn.addEventListener('click', () => {
      writeDesk(DESK_DEFAULT);
      pushDesk();
    });
  }

  $('language').addEventListener('change', e => {
    cfg.language = (e.target as HTMLSelectElement).value === 'en' ? 'en' : 'zh';
    applyLanguage();
    api.setLanguage(cfg.language);
  });

  ranges.forEach(id => {
    $(id).addEventListener('input', renderRanges);
  });
  $('mouseJitterAmount').addEventListener('input', renderRanges);

  // 勾上/取消跟随开关时，状态条要立刻变。
  // 用户刚打开开关却看不到任何反馈，会以为功能没生效。
  ['globalKeys', 'globalMouse'].forEach(id => {
    $(id).addEventListener('change', () => {
      cfg[id] = $(id).checked;
      renderInputStatus();
    });
  });

  // 「允许鼠标躁动」的开关：勾上就把强度滑杆显示出来。
  $('mouseJitter').addEventListener('change', e => {
    cfg.mouseJitter = (e.target as HTMLInputElement).checked;
    syncJitterRow();
  });

  applyLanguage();

  // ---------- 自定义皮肤 ----------
  //
  // 打开编辑器窗口。从当前穿着的皮肤开始改 —— 用户看到的、所改的，
  // 是同一件。如果当前穿的是用户自己的皮肤，改完存回去就是覆盖它；
  // 如果穿的是内置皮肤，改完存下来就是一件新的皮肤。
  $('openSkinEditor').addEventListener('click', () => {
    const current = cfg.skinId || cfg.coat || '';
    if (api.openSkinEditor) api.openSkinEditor(current);
  });

  // 演示窗口的入口。
  //
  // ⚠️ 右键菜单里的那个入口已经去掉了 —— 这是唯一能打开演示窗口的地方。
  //   演示窗口跟设置页用同一个界面风格（skinUi），打开时会带着当前风格。
  const openDemoBtn = $('openDemo');
  if (openDemoBtn) {
    openDemoBtn.addEventListener('click', () => {
      if (api.openDemo) api.openDemo();
    });
  }

  // 编辑器里做完一轮，列表就变了 —— 刷新下拉框和用户皮肤那一排。
  if (api.onSkinsChanged) {
    api.onSkinsChanged(() => {
      renderCoats();
      renderMySkins();
    });
  }

  // 系统授权的状态变了（用户去「系统设置」里把开关打开了）——
  // 提示条要立刻重画，不然他会一直看着「还是缺授权」，以为没生效。
  if (api.onInputStatusChanged) {
    api.onInputStatusChanged(() => renderInputStatus());
  }

  // 另外每 2 秒也重画一次。两个原因：
  //   1. 事件可能在这个页面挂上监听**之前**就发过了（页面开得晚）；
  //   2. 「收到几个键 / 几个鼠标事件」这类数字本身就在动。
  setInterval(renderInputStatus, 2000);

  $('save').addEventListener('click', async () => {
    // 全局快捷键：先问后端验一遍格式。
    //
    // ⚠️ 写坏了**不存**，当场标红。
    //    存下去后端会把它退回默认值（sanitize.rs 的护栏），
    //    用户看着「我明明填了 Ctrl+Alt+S，怎么没反应」，
    //    还不如当场告诉他「这个写法认不出来」。
    const hkBad = await checkHotkeyInputs();
    if (hkBad) {
      const el = $(hkBad);
      if (el) el.focus();
      return;
    }

    const next = { ...cfg };
    // 界面风格：切的时候已经单独存过了，这里再带一遍保证一致
    // （比如用户切了风格又改了别的，保存时写的是最新值）。
    next.skinUi = cfg.skinUi === 'doodle' ? 'doodle' : 'glass';
    const picked = $('coat').value;
    // 下拉框里可能选的是用户自己的皮肤，也可能选的是内置的。
    // 分开记：skinId 只在选的是用户皮肤时才有值，coat 则是内置皮肤 id。
    //
    // 桌宠那边按这个约定决定穿哪一件：skinId 优先，没有就用 coat。
    const isCustom = !!skinStore.find(picked);
    next.skinId = isCustom ? picked : '';
    next.coat = isCustom ? 'jiba' : picked;
    ['showKeyboard', 'showMouse', 'leftMouse', 'autoDemo', 'globalKeys', 'globalMouse', 'mouseJitter', 'alwaysOnTop', 'autoLaunch', 'allowDrag', 'secretMode', 'headphoneMode', 'floatNotes', 'debug']
      .forEach(id => { next[id] = $(id).checked; });
    ranges.forEach(id => { next[id] = Number($(id).value); });
    // 全局快捷键：存**规范串**（"Ctrl+Alt+S"），
    // 空串 = 禁用。后端认的就是这个格式。
    // 规范串是后端给的（见上面的 askBackend），不是前端自己拼的。
    HOTKEY_FIELDS.forEach(id => {
      const el = $(id);
      next[id] = el ? (el.dataset.canonical || '') : '';
    });
    // 躁动强度：滑杆 0..100 → 配置 0..1。
    next.mouseJitterAmount = Math.max(0, Math.min(100, Number($('mouseJitterAmount').value) || 0)) / 100;
    api.saveConfig(next);
    // ⚠️ cfg 必须跟着更新 —— 它是设置页唯一的「当前值」。
    //    不更新的话，用户刚勾上「全局键盘跟随」，
    //    inputStatusState() 里读到的还是旧的 false →
    //    「需要授权」的提示条永远不出现（或者反之，一直挂着）。
    Object.assign(cfg, next);
    // 保存后主进程才真正启停后端，所以这时候再查一次状态才准。
    // 用 setTimeout 让主进程先把配置落定。
    setTimeout(renderInputStatus, 120);
  });

  $('cancel').addEventListener('click', () => api.close());
  $('resetPosition').addEventListener('click', () => api.resetPosition());

  // ---------- 自动更新 ----------
  //
  // ⚠️ 只在用户点了「检查更新」之后才联网。
  //   小叽是常驻桌宠，开机就偷偷去问版本号不合适。
  const updateBox = $('updateStatus');
  const updateTitle = $('updateStatusTitle');
  const updateDetail = $('updateStatusDetail');
  const updateInstallBtn = $('updateInstall');
  const updateCheckBtn = $('updateCheck');
  let updateInfo: UpdateInfo | null = null;

  function showUpdate(level: string, title: string, detail?: string, installLabel?: string) {
    if (!updateBox) return;
    updateBox.classList.add('show');
    updateBox.classList.remove('ok', 'warn', 'bad');
    if (level) updateBox.classList.add(level);
    updateTitle.textContent = title;
    updateDetail.textContent = detail || '';
    if (installLabel) {
      updateInstallBtn.hidden = false;
      updateInstallBtn.textContent = installLabel;
    } else {
      updateInstallBtn.hidden = true;
    }
  }

  function fmtBytes(n: number | null | undefined): string {
    if (n === null || n === undefined) return '';
    if (n < 1024) return n + ' B';
    if (n < 1024 * 1024) return (n / 1024).toFixed(1) + ' KB';
    return (n / 1024 / 1024).toFixed(1) + ' MB';
  }

  // 文案里的 {v}、{done} 这种占位符。
  function fill(text: string, vars?: Record<string, unknown>) {
    return String(text || '').replace(/\{(\w+)\}/g, (m, k) =>
      (vars && vars[k] !== undefined && vars[k] !== null) ? String(vars[k]) : m);
  }

  async function checkUpdate() {
    if (!api.checkUpdate || !updateCheckBtn) return;
    updateInstallBtn.hidden = true;
    updateInfo = null;
    updateCheckBtn.disabled = true;
    showUpdate('warn', t('updateChecking'), '');
    try {
      const info = await api.checkUpdate();
      updateInfo = info || null;
      if (!info || !info.supported) {
        showUpdate('warn', t('updateUnsupported'), t('updateUnsupportedDetail'));
      } else if (!info.available) {
        showUpdate('ok', t('updateUpToDate'),
          fill(t('updateUpToDateDetail'), { v: info.current_version }));
      } else {
        const notes = String(info.notes || '').trim();
        const detail = fill(t('updateAvailableDetail'), { v: info.version });
        showUpdate('warn', t('updateAvailable'),
          notes ? detail + '\n\n' + t('updateNotes') + '\n' + notes : detail,
          t('updateInstall'));
      }
    } catch (err) {
      console.error('update: check failed', err);
      showUpdate('bad', t('updateFailed'), t('updateFailedDetail'));
    } finally {
      updateCheckBtn.disabled = false;
    }
  }

  if (updateCheckBtn) updateCheckBtn.addEventListener('click', checkUpdate);

  if (updateInstallBtn) {
    updateInstallBtn.addEventListener('click', async () => {
      updateInstallBtn.disabled = true;
      showUpdate('warn', t('updateDownloading'), '');
      try {
        await api.installUpdate();
        // Windows 上装完程序自己退出了，走不到这行；
        // macOS 上后端会重启小叽。留一句提示算是兜底。
        showUpdate('ok', t('updateInstalled'), '');
      } catch (err) {
        console.error('update: install failed', err);
        showUpdate('bad', t('updateFailed'), t('updateFailedDetail'));
        updateInstallBtn.disabled = false;
      }
    });
  }

  if (api.onUpdateProgress) {
    api.onUpdateProgress(p => {
      if (!p || !p.downloaded) return;
      const done = fmtBytes(p.downloaded);
      const total = p.total ? ' / ' + fmtBytes(p.total) : '';
      showUpdate('warn', t('updateDownloading'),
        fill(t('updateDownloadingDetail'), { done, total }));
    });
  }

  // 托盘里的「检查更新」：设置页已经开着的时候，主进程会把这件事送进来。
  if (api.onOpen) {
    api.onOpen(p => {
      if (p && p.checkUpdate) checkUpdate();
    });
  }

  // 当前版本号 —— 配置里没有这个字段，前端自己不知道跑的是哪一版。
  if (api.getAppVersion && $('updateCurrent')) {
    $('updateCurrent').textContent = api.getAppVersion() || '—';
  }
})();
