import { createSkins } from './skins';
import { createSkinStore } from './skin-store';
import { LAYOUTS, normalizeLayoutId } from './keyboard-layouts';
// t 在这里改名成 tr：表里还有别的名字带 t 的本地函数（errText / errorText），
// 而且调用点一律写成 tr(lang, key) —— 语言是显式参数，
// 不靠某个模块级变量「猜」现在是什么语言。
import { HTML_LANG, LANG_OPTIONS, resolveLang, t as tr, type Lang } from './i18n';
import type { AgentStatus, HotkeyCheck, Inbox, InboxItem, InputDiagnostic, LearnedModifier, MacRemapRule, MonitorInfo, PetConfig, UpdateInfo } from './bridge';

(() => {
  const api = window.settingsAPI;
  if (!api) return;

  const cfg: PetConfig = { ...api.getConfig() };
  // cfg.language 不做钳制：后端本来就认 'auto' 和九种具体语言，
  // 这里原样留着（保存、api.setLanguage 都要用户选的那个值）。
  // 页面上这些 id 都在 settings.html 里写死。类型上按「表单控件」放宽：
  // value / checked / disabled 在 input、select、button 上都有，
  // 省得每个调用点都断言一遍（运行时行为一点不变）。
  type Ctl = HTMLElement & { value: string; checked: boolean; disabled: boolean };
  const $ = (id: string) => document.getElementById(id) as Ctl;

  // 语言：配置里可能是 'auto'（跟随系统），也可能是九种具体语言之一。
  // 这里只存**解析完的结果**（applyLanguage() 每次重新解析一遍）；
  // cfg.language 本身原样留着 —— 保存和 api.setLanguage 要的都是用户选的那个值，
  // 传 'auto' 给后端，后端才会自己去读系统语言。
  let lang: Lang = resolveLang(cfg.language);

  // 自动更新那块在文件**后面**才初始化，而 applyLanguage() 第一次跑的时候它还没起来
  // （const 还在暂时性死区里）。所以这里先放一个空钩子，等那边准备好了再赋值。
  let redrawUpdate: () => void = () => {};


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
    // Linux 的 evdev 后端（没有 X11 / Wayland 时走它）—— 报错代号跟 X 那套完全不一样。
    needInputGroup: 'stErrNeedInputGroup',
    noInputDevice: 'stErrNoInputDevice',
    openFailed: 'stErrOpenFailed',
    evdevNotStarted: 'stErrEvdevNotStarted',
    noSysfs: 'stErrNoSysfs',
    // AI 编程伴侣（Claude Code）的 reason 代号。
    claudeSettingsMissing: 'agentErrClaudeSettingsMissing',
    claudeSettingsInvalid: 'agentErrClaudeSettingsInvalid',
    homeUnknown: 'agentErrHomeUnknown'
  };
  // vars：有的句子带占位符（比如 AI 伴侣那几条要填 ~/.claude 的路径），
  // 顺手交给 t() 填掉，别让 `{path}` 原样漏到界面上。
  function errorText(code, vars?: Record<string, string | number>) {
    if (!code) return '';
    const key = ERROR_TEXT[code];
    return key ? tr(lang, key, vars) : code;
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
  const HOTKEY_FIELDS = ['hotkeyOpenSettings', 'hotkeyTogglePet', 'hotkeyTogglePause'];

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
        el.title = tr(lang, 'hotkeyHint');
        el.dataset.canonical = r.canonical;
      } else {
        el.classList.add('bad');
        // 记下是哪种坏法：换语言时要按同一个原因重写 title（见 applyLanguage）。
        el.dataset.reason = r.reason || '';
        el.title = tr(lang, r.reason === 'needsModifier' ? 'hotkeyNeedsModifier' : 'hotkeyBad');
        if (!badId) badId = id;
      }
    }
    return badId;
  }

  // 皮肤列表来自 assets/skins.js 的 COATS —— 设置页不再维护第二份清单。
  // 名字走 i18n.ts 的 coat_<id>；表里没有（以后新加的毛色还没翻译）就退回 skins 里的中文名。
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
    // t() 找不到 key 时会把 key 原样吐回来，所以拿返回值跟 key 比一下就知道有没有翻译。
    const key = 'coat_' + c.id;
    const text = tr(lang, key);
    return text === key ? (c.name || c.id) : text;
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
      b.title = tr(lang, 'customSkinEdit');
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
    $('sleepMinutesVal').textContent = Number($('sleepMinutes').value) + tr(lang, 'minutes');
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
          title: wayland ? tr(lang, 'stWayland') : tr(lang, 'stUnsupportedHotkey'),
          detail: wayland ? tr(lang, 'stWaylandDetail') : tr(lang, 'stUnsupportedHotkeyDetail'),
          action: null
        };
      }
      return {
        level: 'bad',
        title: wayland ? tr(lang, 'stWayland') : tr(lang, 'stUnsupported'),
        detail: wayland ? tr(lang, 'stWaylandDetail') : tr(lang, 'stUnsupportedDetail'),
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
          title: tr(lang, 'stNeedPermHotkey'),
          detail: tr(lang, 'stNeedPermHotkeyDetail'),
          action: { label: tr(lang, 'stNeedPermBtn'), kind: 'open-permission' }
        };
      }
      return {
        level: 'warn',
        title: inputMonitor ? tr(lang, 'stNeedPermInput') : tr(lang, 'stNeedPerm'),
        detail: inputMonitor ? tr(lang, 'stNeedPermInputDetail') : tr(lang, 'stNeedPermDetail'),
        action: { label: tr(lang, 'stNeedPermBtn'), kind: 'open-permission' }
      };
    }

    // 后端启动失败
    if (!st.running && st.lastError) {
      return {
        level: 'bad',
        title: tr(lang, 'stFailed'),
        // ⚠️ 后端给的是代号，翻译了再显示（英文界面下别冒中文）。
        detail: errorText(st.lastError) + ' — ' + tr(lang, 'stFailedDetail'),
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
        title: tr(lang, 'stKeyboardSilent'),
        detail: tr(lang, 'stKeyboardSilentDetail'),
        action: { label: tr(lang, 'stRecheck'), kind: 'recheck' }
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
        title: tr(lang, 'stKeyboardBlocked'),
        detail: tr(lang, 'stKeyboardBlockedDetail'),
        action: { label: tr(lang, 'stRecheck'), kind: 'recheck' }
      };
    }

    // 后端起来了但处于降级态
    if (st.running && st.degraded) {
      return {
        level: 'warn',
        title: tr(lang, 'stDegraded'),
        detail: tr(lang, 'stDegradedDetail'),
        action: { label: tr(lang, 'stRecheck'), kind: 'recheck' }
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
  // 每个客户端一行（claude / cursor / antigravity / copilot），行是现画的：
  // 后端说有几个 target 就画几行，页面上不写死清单。
  const agentTargetsBox = document.getElementById('agentTargets');
  const agentPromptBtn = $('agentPromptBtn');
  const agentPromptMsg = $('agentPromptMsg');
  const agentPromptBox = $('agentPromptBox');
  let agentInfo: AgentStatus | null = null;  // 最近一次 agent_status 的结果
  let agentErrUntil = 0;         // 出错提示留一会儿，别被定时刷新抹掉
  // 装 / 卸一个 hook 要写用户的配置文件，过程中别让人再点别的（会互相覆盖）。
  let agentBusy = false;
  const AGENT_STATE_TEXT = {
    idle: 'agentIdle', working: 'agentWorking', thinking: 'agentThinking',
    waiting: 'agentWaiting', error: 'agentError', done: 'agentDone'
  };
  // ⚠️ hookInstallFailed 在 ERROR_TEXT 里说的是「系统级输入监听装不上」，
  //   在 AI 伴侣这儿是另一回事 —— 所以单独覆盖，别串台。
  const AGENT_REASON_TEXT = { hookInstallFailed: 'agentErrHookInstall' };
  function agentReasonText(code, path = '') {
    if (!code) return '';
    const key = AGENT_REASON_TEXT[code];
    return key ? tr(lang, key, { path }) : errorText(code, { path });
  }

  // 单个客户端「为什么装不了」的那句话。
  // Claude 的两个代号在 ERROR_TEXT 里已经有人话（带 {path}）；其余几个客户端的
  // 代号是后端按 <key>SettingsMissing / <key>SettingsInvalid 拼出来的，
  // 拆开按通用句子说（带上客户端名），比甩一个英文代号给用户强。
  // 真正不认识的代号还是原样显示 —— 吞掉的话以后新加的代号就静默消失了。
  function agentTargetReasonText(target) {
    const code = target && target.reason ? String(target.reason) : '';
    if (!code) return '';
    const label = (target && target.label) || (target && target.key) || '';
    if (code !== 'claudeSettingsMissing' && code !== 'claudeSettingsInvalid') {
      if (/SettingsMissing$/.test(code)) {
        return tr(lang, 'agentErrClientSettingsMissing', { client: label, path: (target && target.settingsPath) || '' });
      }
      if (/SettingsInvalid$/.test(code)) {
        return tr(lang, 'agentErrClientSettingsInvalid', { client: label });
      }
    }
    return agentReasonText(code, (target && target.settingsPath) || '');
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
    // 客户端那几行跟状态条一起重画（语言切换、状态刷新都走这里）。
    renderAgentTargets();
    if (!agentBox) return;
    const info = agentInfo;
    if (!info) {
      agentBox.classList.remove('show', 'ok', 'warn', 'bad');
      return;
    }
    if (info.supported === false) {
      showAgent('warn', tr(lang, 'agentUnsupported'), tr(lang, 'agentUnsupportedDetail'));
    } else if (info.installed) {
      const state = tr(lang, AGENT_STATE_TEXT[info.state] || 'agentIdle');
      const n = Number(info.sessions) || 0;
      showAgent('ok', tr(lang, 'agentInstalled'),
        tr(lang, 'agentInstalledDetail', { path: info.settingsPath || '', state: state, n: n }));
    } else {
      const reason = agentReasonText(info.reason, info.settingsPath || '');
      showAgent('warn', tr(lang, 'agentNotInstalled'),
        tr(lang, 'agentNotInstalledDetail', { path: info.settingsPath || '' }) +
        (reason ? '\n' + reason : ''));
    }
  }

  // 每个客户端一行：名字 + 设置文件路径（小字）+ 装/卸按钮。
  // 整块现画 —— 后端 target 列表变了（以后加一个客户端）这边不用改。
  function renderAgentTargets() {
    const box = agentTargetsBox;
    if (!box) return;
    // 正在装 / 卸的时候别重建：按钮重建了，用户点的那个就丢了。
    if (agentBusy) return;
    box.innerHTML = '';
    const info = agentInfo;
    const targets = info && Array.isArray(info.targets) ? info.targets : [];
    for (const t of targets) {
      const row = document.createElement('div');
      row.className = 'agent-target';
      const who = document.createElement('div');
      who.className = 'who';
      const name = document.createElement('span');
      name.textContent = t.label || t.key || '';
      who.appendChild(name);
      // 路径放小字：用户要能确认「它到底往哪个文件里写」。
      if (t.settingsPath) {
        const path = document.createElement('span');
        path.className = 'path';
        path.textContent = t.settingsPath;
        who.appendChild(path);
      }
      const why = agentTargetReasonText(t);
      if (why) {
        const reason = document.createElement('span');
        reason.className = 'why';
        reason.textContent = why;
        who.appendChild(reason);
      }
      row.appendChild(who);
      const btn = document.createElement('button');
      btn.type = 'button';
      // 装过就显示卸载，没装就显示安装。
      btn.textContent = t.installed ? tr(lang, 'agentUninstall') : tr(lang, 'agentInstall');
      // 这台机器上装不了（找不到那个客户端、或者它的配置文件不是合法 JSON）
      // → 按钮别给了，给了也是白给。上面那行小字已经说明了原因。
      btn.disabled = !t.supported;
      btn.addEventListener('click', () => { toggleAgentTarget(t.key); });
      row.appendChild(btn);
      box.appendChild(row);
    }
  }

  // ---------- 收件箱 / 账本 ----------
  //
  // 收件箱从账本推导（后端 ledger.rs），这里只管照着画，三摞：
  //   还需要你（能跳过去）/ 已经关了（只能结掉）/ 做完了，等你验收。
  const inboxBox = $('inboxBox');
  const inboxListBox = $('inboxList');
  const inboxSummaryEl = $('inboxSummary');
  const inboxMsgEl = $('inboxMsg');
  const ledgerClearBtn = $('ledgerClearBtn');
  const ledgerClearMsg = $('ledgerClearMsg');
  let inbox: Inbox | null = null;

  // 等待时长 → 一句话。不到一分钟不显示（刚问你的事，不用强调）。
  function waitedLabel(ms: number): string {
    const n = Number(ms) || 0;
    if (n < 60 * 1000) return '';
    const mins = Math.floor(n / 60000);
    return mins < 60
      ? tr(lang, 'waitMin', { n: mins })
      : tr(lang, 'waitHour', { h: Math.floor(mins / 60), m: mins % 60 });
  }

  function inboxRow(item: InboxItem, why: string, canJump: boolean): HTMLElement {
    const row = document.createElement('div');
    row.className = 'inbox-row';
    const what = document.createElement('div');
    what.className = 'inbox-what';
    const name = document.createElement('span');
    // 项目名是目录的最后一段（不带路径）；拿不到就直说「未知项目」。
    // `#序号` 跟气泡上、账本里的是同一个 —— 同一个项目开好几个会话时靠它分清是哪一条。
    name.textContent = (item.project || tr(lang, 'inboxUnknown'))
      + (item.no ? ' #' + item.no : '')
      + (item.source ? ' · ' + item.source : '');
    const whyEl = document.createElement('span');
    whyEl.className = 'inbox-why';
    const waited = waitedLabel(item.waitedMs);
    whyEl.textContent = ' — ' + why + (waited ? ' · ' + waited : '');
    what.appendChild(name);
    what.appendChild(whyEl);
    row.appendChild(what);
    if (canJump && typeof api.agentJump === 'function') {
      const jump = document.createElement('button');
      jump.type = 'button';
      jump.textContent = tr(lang, 'inboxJump');
      jump.addEventListener('click', () => { jumpInboxItem(item.id); });
      row.appendChild(jump);
    }
    const done = document.createElement('button');
    done.type = 'button';
    done.textContent = tr(lang, 'inboxResolve');
    done.addEventListener('click', () => { resolveInboxItem(item.id); });
    row.appendChild(done);
    return row;
  }

  // 「跳过去」：跟桌宠气泡点一下是同一件事。跳不过去（那个会话已经不在了）就说一句，
  // 别让按钮按了跟没按一样。
  async function jumpInboxItem(id: string) {
    if (!api.agentJump) return;
    try {
      const res = await api.agentJump(id);
      if (inboxMsgEl) inboxMsgEl.textContent = res && !res.ok ? tr(lang, 'inboxJumpFailed') : '';
    } catch (err) {
      console.error('inbox: jump failed', err);
    }
  }

  async function resolveInboxItem(id: string) {
    if (!api.inboxResolve) return;
    try {
      await api.inboxResolve(id, 'handled');
      // 后端会广播一次 agent:inbox（onInbox 里重画）；这里再拉一次是保险。
      refreshInbox();
    } catch (err) {
      console.error('inbox: resolve failed', err);
    }
  }

  function renderInbox() {
    if (!inboxBox || !inboxListBox) return;
    const data = inbox;
    inboxListBox.innerHTML = '';
    if (!data || !data.total) {
      inboxSummaryEl.textContent = tr(lang, 'inboxEmpty');
      return;
    }
    const longest = waitedLabel(data.longestWaitMs);
    inboxSummaryEl.textContent = tr(lang, 'inboxSummary', { n: data.total }) +
      (longest ? ' — ' + tr(lang, 'inboxLongest', { wait: longest }) : '');
    const pile = (label: string, items: InboxItem[] | undefined, canJump: boolean) => {
      if (!items || !items.length) return;
      const head = document.createElement('div');
      head.className = 'inbox-pile';
      head.textContent = label;
      inboxListBox.appendChild(head);
      for (const item of items) inboxListBox.appendChild(inboxRow(item, label, canJump));
    };
    pile(tr(lang, 'inboxNeedsYou'), data.needsYou, true);
    pile(tr(lang, 'inboxWaiting'), data.waiting, false);
    pile(tr(lang, 'inboxToReview'), data.toReview, true);
  }

  async function refreshInbox() {
    if (!api.inboxList) return;
    try {
      inbox = (await api.inboxList()) || null;
      renderInbox();
    } catch (err) {
      console.error('inbox: list failed', err);
    }
  }

  // 清空账本 = 一键清空（收件箱是从账本推导的，所以一起清）。
  if (ledgerClearBtn) {
    ledgerClearBtn.addEventListener('click', async () => {
      if (!api.ledgerClear) return;
      try {
        await api.ledgerClear();
        if (ledgerClearMsg) ledgerClearMsg.textContent = tr(lang, 'ledgerCleared');
        refreshInbox();
      } catch (err) {
        console.error('ledger: clear failed', err);
      }
    });
  }

  // 装 / 卸某一个客户端。成功之后用后端返回的那份新快照重画整块。
  async function toggleAgentTarget(key: string) {
    if (agentBusy || !key) return;
    const info = agentInfo;
    const target = info && Array.isArray(info.targets) ? info.targets.find(t => t.key === key) : null;
    if (!target || !target.supported) return;
    const installing = !target.installed;
    const fn = installing ? api.agentInstallHook : api.agentUninstallHook;
    if (!fn) return;
    agentBusy = true;
    renderAgentTargets();   // agentBusy 的时候它不重建，这里只是保险
    showAgent('warn', installing ? tr(lang, 'agentInstalling') : tr(lang, 'agentUninstalling'), '');
    try {
      // 后端装/卸完返回的就是一份新的状态快照（含每个 target 的 installed）。
      agentInfo = (await fn(key)) || agentInfo;
      agentErrUntil = 0;
    } catch (err) {
      console.error('agent: hook failed', err);
      const msg = errText(err);
      // 失败原因可能是代号，也可能是后端给的人话 —— 能翻就翻，翻不了原样显示。
      agentErrUntil = performance.now() + 8000;
      showAgent('bad', tr(lang, 'agentFailed'),
        tr(lang, 'agentFailedDetail', { err: agentReasonText(msg) || msg }));
    } finally {
      agentBusy = false;
      renderAgentStatus();
    }
  }

  // 复制提示词：把「怎么让 AI 客户端接上小叽」的说明拷进剪贴板，
  // 用户粘到自己的 AI 客户端里就行。写文件那种事我们不替用户干。
  async function copyAgentPrompt() {
    if (!api.agentPromptForAi || !agentPromptMsg) return;
    agentPromptMsg.textContent = '';
    let text = '';
    try {
      text = String((await api.agentPromptForAi(lang)) || '');
    } catch (err) {
      console.error('agent: prompt failed', err);
      agentPromptMsg.textContent = tr(lang, 'agentPromptFailed', { err: errText(err) });
      return;
    }
    if (!text) {
      agentPromptMsg.textContent = tr(lang, 'agentPromptCopyFailed');
      return;
    }
    if (await writeClipboard(text)) {
      agentPromptMsg.textContent = tr(lang, 'agentPromptCopied');
      if (agentPromptBox) agentPromptBox.hidden = true;
    } else {
      // 剪贴板拿不到（权限、或者跑在浏览器里）→ 把提示词摆出来让人自己选中复制。
      // 总比弹一句「复制失败」然后什么都不给强。
      if (agentPromptBox) {
        agentPromptBox.value = text;
        agentPromptBox.hidden = false;
      }
      agentPromptMsg.textContent = tr(lang, 'agentPromptCopyFailed');
    }
  }

  // 先走新接口（navigator.clipboard，需要安全上下文），不行再退回老办法
  // （隐藏 textarea + execCommand）。WebView 里两条路都可能断，所以最后返回 false
  // 让调用方把文本显示出来。
  async function writeClipboard(text: string) {
    try {
      if (navigator.clipboard && typeof navigator.clipboard.writeText === 'function') {
        await navigator.clipboard.writeText(text);
        return true;
      }
    } catch (err) {
      // 继续走老办法。
    }
    try {
      const ta = document.createElement('textarea');
      ta.value = text;
      ta.setAttribute('readonly', '');
      // 不能 display:none —— 那样选不中，execCommand 会直接返回 false。
      ta.style.position = 'fixed';
      ta.style.left = '-9999px';
      ta.style.top = '0';
      document.body.appendChild(ta);
      ta.select();
      const ok = document.execCommand('copy');
      document.body.removeChild(ta);
      return !!ok;
    } catch (err) {
      return false;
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
      showAgent('bad', tr(lang, 'agentFailed'), tr(lang, 'agentFailedDetail', { err: msg }));
      return null;
    }
    // 出错提示还在屏幕上就别急着覆盖它。
    if (performance.now() < agentErrUntil) return agentInfo;
    renderAgentStatus();
    return agentInfo;
  }

  if (agentPromptBtn) {
    agentPromptBtn.addEventListener('click', () => { copyAgentPrompt(); });
  }

  // 状态是活的（Claude Code 随时在动），所以定期拉一次。
  if (typeof api.agentStatus === 'function') {
    refreshAgentStatus();
    setInterval(refreshAgentStatus, 3000);
  }

  // ---------- 窗口：显示器绑定 / 帧率 / 全屏退让 / 穿透锁定 / 暂停监听 ----------
  //
  // 显示器下拉框是**现填**的：机器上接了几台、哪台是主屏，只有后端知道。
  const monitorSel = $('monitor');
  // 记住上一次问到的列表：换语言时要按同一批数据重画一次（标签里有分辨率和「主」字）。
  let monitorList: MonitorInfo[] = [];

  function renderMonitorOptions() {
    const sel = monitorSel;
    if (!sel) return;
    // 用户选的那个值原样保留（保存时也要原样交回去）。
    const wanted = String(cfg.monitor || 'free');
    sel.innerHTML = '';
    const add = (value: string, text: string, disabled = false) => {
      const opt = document.createElement('option');
      opt.value = value;
      opt.textContent = text;
      opt.disabled = disabled;
      sel.appendChild(opt);
      return opt;
    };
    add('free', tr(lang, 'monitorFree'));
    add('primary', tr(lang, 'monitorPrimary'));
    let found = wanted === 'free' || wanted === 'primary';
    for (const m of monitorList) {
      // 后端给的 index 从 0 开始，给人看的时候 +1（「显示器 1」）。
      const n = Number(m.index) + 1;
      const size = `${m.width}×${m.height}`;
      add(String(m.index), m.primary
        ? tr(lang, 'monitorOptionPrimary', { n: n, size: size })
        : tr(lang, 'monitorOption', { n: n, size: size }));
      if (String(m.index) === wanted) found = true;
    }
    // 配置里绑的那台显示器现在不在（拔了线 / 换了扩展坞）→ 补一条 disabled 的
    // 「未连接」上去。⚠️ 不补的话保存时读到的值会被浏览器悄悄改成第一项，
    // 用户插回显示器就发现绑定没了 —— 这种静默改动最难查。
    if (!found) {
      const n = Number(wanted) + 1;
      add(wanted, tr(lang, 'monitorMissing', { n: Number.isFinite(n) && n > 0 ? n : wanted }), true);
    }
    sel.value = wanted;
  }

  async function refreshMonitors() {
    if (!monitorSel || typeof api.getMonitors !== 'function') return;
    try {
      const list = await api.getMonitors();
      monitorList = Array.isArray(list) ? list : [];
    } catch (err) {
      // 拿不到就只留「自由摆放 / 主显示器」两条：绑定功能照旧能用，
      // 只是选不了具体哪一台。
      console.error('settings: monitors failed', err);
      monitorList = [];
    }
    renderMonitorOptions();
  }

  // ---------- 管理员（仅 Windows）----------
  //
  // ⚠️ 整组默认 hidden，只有后端说「这台机器支持以管理员身份重启」才显示。
  //   Linux / macOS 上没有计划任务那套东西，摆出来只会让人点了没反应。
  const adminGroup = document.getElementById('adminGroup');
  const relaunchBtn = $('relaunchAdmin');
  const adminRunning = $('adminRunning');
  const adminMsg = $('adminMsg');
  let elevated = false;

  function renderAdmin() {
    // 已经提权跑着的时候「以管理员身份重启」没意义（点了还是它自己），
    // 换成一句「已以管理员身份运行」。
    if (relaunchBtn) relaunchBtn.hidden = elevated;
    if (adminRunning) adminRunning.hidden = !elevated;
  }

  async function refreshElevatedStatus() {
    if (!adminGroup || typeof api.getElevatedStatus !== 'function') return;
    try {
      const st = await api.getElevatedStatus();
      elevated = !!(st && st.elevated);
      adminGroup.hidden = !(st && st.supported);
    } catch (err) {
      console.error('settings: elevated status failed', err);
      adminGroup.hidden = true;
    }
    renderAdmin();
  }

  if (relaunchBtn) {
    relaunchBtn.addEventListener('click', async () => {
      if (adminMsg) adminMsg.textContent = '';
      try {
        // 成功的话进程会被新起的提权实例顶掉，这个窗口直接没了 ——
        // 所以后面不用再管界面。
        await api.relaunchAdmin();
      } catch (err) {
        console.error('settings: relaunch admin failed', err);
        // UAC 被取消是最常见的失败。把原因说出来，别让人以为程序死了。
        if (adminMsg) adminMsg.textContent = tr(lang, 'adminFailed', { err: errText(err) });
      }
    });
  }

  // ---------- MCP server ----------
  //
  // ⚠️ 开关是「点保存才生效」的：后端在 apply_config 里才起 / 停服务。
  //   所以这里不自己拉服务，只把后端现在报的地址和令牌显示出来。
  //
  // ⚠️ 令牌是后端每次启动现生成的（写在本机数据目录的 mcp.json 里）。
  //   客户端配置里必须带 `Authorization: Bearer <令牌>`，否则后端回 401。
  const mcpAddress = $('mcpAddress');
  const mcpToken = $('mcpToken');
  const mcpCopyBtn = $('mcpCopyBtn');
  const mcpCopyMsg = $('mcpCopyMsg');
  const mcpConfigBox = $('mcpConfigBox');
  let mcpAddr = '';
  let mcpTok = '';

  function renderMcpAddress() {
    if (!mcpAddress) return;
    mcpAddress.textContent = mcpAddr ? tr(lang, 'mcpAddress', { addr: mcpAddr }) : '';
    if (mcpToken) mcpToken.textContent = mcpTok ? tr(lang, 'mcpToken', { token: mcpTok }) : '';
    if (mcpCopyBtn) mcpCopyBtn.disabled = !mcpTok;
  }

  async function refreshMcpStatus() {
    if (!mcpAddress || typeof api.getMcpStatus !== 'function') return;
    try {
      const st = await api.getMcpStatus();
      mcpAddr = (st && st.address) || '';
      mcpTok = (st && st.token) || '';
    } catch (err) {
      console.error('settings: mcp status failed', err);
      mcpAddr = '';
      mcpTok = '';
    }
    renderMcpAddress();
  }

  // 「复制配置」：给一段能直接贴进 MCP 客户端的 mcpServers 片段。
  // 服务没开的时候没有令牌，按钮是灰的 —— 贴出去也没用。
  if (mcpCopyBtn) {
    mcpCopyBtn.addEventListener('click', async () => {
      if (!mcpTok) return;
      const text = JSON.stringify({
        mcpServers: {
          littlething: {
            type: 'http',
            url: mcpAddr,
            headers: { Authorization: 'Bearer ' + mcpTok }
          }
        }
      }, null, 2);
      if (await writeClipboard(text)) {
        if (mcpCopyMsg) mcpCopyMsg.textContent = tr(lang, 'mcpCopied');
        if (mcpConfigBox) mcpConfigBox.hidden = true;
      } else {
        // 剪贴板拿不到（权限、或者跑在浏览器里）→ 把配置摆出来让人自己选中复制。
        if (mcpConfigBox) {
          mcpConfigBox.value = text;
          mcpConfigBox.hidden = false;
        }
        if (mcpCopyMsg) mcpCopyMsg.textContent = tr(lang, 'mcpCopyFailed');
      }
    });
  }

  // ---------- macOS 工具 ----------
  //
  // ⚠️ 整组只在 macOS 上显示：重新连接 / 重置权限在别的系统上全是空操作
  //   （那边没有「输入监控 / 辅助功能」这回事），摆出来只会让人点了没反应。
  const IS_MAC = /Mac/i.test(navigator.userAgent);
  const macGroup = document.getElementById('macGroup');
  const macDiag = $('macDiag');
  const macMsgBox = $('macMsgBox');
  const macMsg = $('macMsg');
  const macReconnectBtn = $('macReconnect');
  const macResetBtn = $('macResetPerms');
  const macRemapList = $('macRemapList');
  const macRemapAdd = $('macRemapAdd');
  const macRemapLearn = $('macRemapLearn');
  const macRemapMsg = $('macRemapMsg');

  // 后端见过的键盘类型（device 就是这些数字之一，或者 'all'）。
  let seenKeyboards: number[] = [];
  // 正在编辑的规则草稿。改下拉框只动这份数据，保存时再统一清理
  // （去空行、去重、截断）—— 清理规则跟 sanitize.rs 的 to_remap_rules 对齐。
  let remapDraft: MacRemapRule[] = [];
  // 最多 32 条：后端 sanitize 也是取前 32 条，多了会被静默丢掉，
  // 还不如在界面上就说清楚。
  const REMAP_MAX = 32;
  // from / to 的取值：跟 src-tauri/src/mac_remap.rs 的 Phys / Target 名字一一对应，
  // ⚠️ 别自己改这里的字符串，后端按名字认。
  const REMAP_FROM = ['LeftCommand', 'RightCommand', 'LeftControl', 'RightControl',
    'LeftOption', 'RightOption', 'LeftShift', 'RightShift', 'CapsLock'];
  const REMAP_TO = ['Meta', 'Control', 'Alt', 'Shift', 'CapsLock', 'None'];

  function optionEl(value: string, text: string) {
    const opt = document.createElement('option');
    opt.value = value;
    opt.textContent = text;
    return opt;
  }

  function setMacMsg(level: string, text: string) {
    if (!macMsgBox) return;
    macMsgBox.classList.add('show');
    macMsgBox.classList.remove('ok', 'warn', 'bad');
    if (level) macMsgBox.classList.add(level);
    if (macMsg) macMsg.textContent = text || '';
  }

  // 一行里的「从哪颗键」/「改成什么」下拉框。
  // 带一条空的「请选择」：新加的一行还没选，得有个地方摆着。
  function makeRemapSelect(values: string[], keyOf: (v: string) => string,
    current: string, labelKey: string, onPick: (v: string) => void) {
    const sel = document.createElement('select');
    sel.setAttribute('aria-label', tr(lang, labelKey));
    sel.appendChild(optionEl('', tr(lang, 'macRemapPick')));
    for (const v of values) sel.appendChild(optionEl(v, tr(lang, keyOf(v))));
    sel.value = values.includes(current) ? current : '';
    sel.addEventListener('change', () => onPick(sel.value));
    return sel;
  }

  function makeDeviceSelect(rule: MacRemapRule) {
    const sel = document.createElement('select');
    sel.setAttribute('aria-label', tr(lang, 'macRemapDevice'));
    sel.appendChild(optionEl('all', tr(lang, 'macRemapAllKeyboards')));
    const values: string[] = [];
    for (const n of seenKeyboards) {
      values.push(String(n));
      sel.appendChild(optionEl(String(n), tr(lang, 'macRemapDeviceOption', { n: n })));
    }
    // 草稿里绑了一块现在没见过的键盘（比如重启前学到的、现在拔了）→
    // 也补一条上去，不然保存时这个值会被浏览器悄悄改成第一项。
    const cur = String(rule.device || 'all');
    if (cur !== 'all' && !values.includes(cur)) {
      sel.appendChild(optionEl(cur, tr(lang, 'macRemapDeviceOption', { n: cur })));
    }
    sel.value = cur;
    sel.addEventListener('change', () => { rule.device = sel.value; });
    return sel;
  }

  function renderRemapRows() {
    const box = macRemapList;
    if (!box) return;
    box.innerHTML = '';
    remapDraft.forEach(rule => {
      const row = document.createElement('div');
      row.className = 'macremap-row';
      row.appendChild(makeDeviceSelect(rule));
      row.appendChild(makeRemapSelect(REMAP_FROM, v => 'macKey' + v, String(rule.from || ''),
        'macRemapFrom', v => { rule.from = v; }));
      row.appendChild(makeRemapSelect(REMAP_TO, v => 'macTarget' + v, String(rule.to || ''),
        'macRemapTo', v => { rule.to = v; }));
      const del = document.createElement('button');
      del.type = 'button';
      del.textContent = tr(lang, 'macRemapDelete');
      del.addEventListener('click', () => {
        const i = remapDraft.indexOf(rule);
        if (i >= 0) remapDraft.splice(i, 1);
        renderRemapRows();
      });
      row.appendChild(del);
      box.appendChild(row);
    });
  }

  function addRemapRow(rule?: MacRemapRule) {
    if (!macRemapList) return;
    if (remapDraft.length >= REMAP_MAX) {
      if (macRemapMsg) macRemapMsg.textContent = tr(lang, 'macRemapFull');
      return;
    }
    remapDraft.push(rule || { device: 'all', from: '', to: '' });
    if (macRemapMsg) macRemapMsg.textContent = '';
    renderRemapRows();
  }

  // 保存前清理：规则跟 sanitize.rs 的 to_remap_rules 对齐 ——
  //   1. from / to 有空的丢掉（新加还没选的行）；
  //   2. 同一块键盘的同一颗键只留**最后**一条（后到的覆盖前面的）；
  //   3. 最多 REMAP_MAX 条。
  function collectRemap(): MacRemapRule[] {
    const out: MacRemapRule[] = [];
    for (const r of remapDraft) {
      const device = String(r.device || 'all');
      const from = String(r.from || '');
      const to = String(r.to || '');
      if (!from || !to) continue;
      const dup = out.findIndex(x => x.device === device && x.from === from);
      if (dup >= 0) out.splice(dup, 1);
      out.push({ device: device, from: from, to: to });
      if (out.length >= REMAP_MAX) break;
    }
    return out;
  }

  // 诊断：两个授权各自有没有给 + 后端到现在见过哪些键盘。
  async function refreshMacDiag() {
    if (!macDiag) return;
    if (typeof api.getInputDiagnostic !== 'function') {
      macDiag.textContent = tr(lang, 'macDiagNone');
      return;
    }
    let d: InputDiagnostic | null = null;
    try {
      d = await api.getInputDiagnostic();
    } catch (err) {
      console.error('settings: input diagnostic failed', err);
      macDiag.textContent = tr(lang, 'macDiagFailed', { err: errText(err) });
      return;
    }
    if (!d) {
      macDiag.textContent = tr(lang, 'macDiagNone');
      return;
    }
    seenKeyboards = Array.isArray(d.keyboardTypes)
      ? d.keyboardTypes.map(Number).filter(n => Number.isFinite(n))
      : [];
    const line = (key: string, ok: boolean) => tr(lang, key) + ': ' + tr(lang, ok ? 'macGranted' : 'macDenied');
    macDiag.textContent = [
      line('macListen', !!d.listen),
      line('macAccessibility', !!d.accessibility),
      // 键盘类型直接给数字：这不是给人读的，是给下面「哪块键盘」下拉框用的。
      tr(lang, 'macKeyboards') + ': ' +
        (seenKeyboards.length ? seenKeyboards.join(', ') : tr(lang, 'macNoKeyboard'))
    ].join('\n');
    // 键盘列表变了 → 规则里的「哪块键盘」得跟着多几项。
    renderRemapRows();
  }

  if (macGroup) macGroup.hidden = !IS_MAC;

  if (IS_MAC && macGroup) {
    remapDraft = Array.isArray(cfg.macRemap)
      ? cfg.macRemap.map(r => ({ device: String((r && r.device) || 'all'), from: String((r && r.from) || ''), to: String((r && r.to) || '') }))
      : [];
    renderRemapRows();
    refreshMacDiag();

    if (macReconnectBtn) {
      macReconnectBtn.addEventListener('click', async () => {
        try {
          if (api.reconnectInput) await api.reconnectInput();
        } catch (err) {
          console.error('settings: reconnect input failed', err);
          setMacMsg('bad', tr(lang, 'macReconnectFailed', { err: errText(err) }));
          return;
        }
        await refreshMacDiag();
        setMacMsg('ok', tr(lang, 'macReconnectDone'));
      });
    }

    if (macResetBtn) {
      macResetBtn.addEventListener('click', async () => {
        if (!api.resetInputPermissions) return;
        // ⚠️ 这个会把「输入监控 / 辅助功能」的授权整个抹掉，用户得重新去系统设置里给一遍。
        //   所以先问一句，别手滑点掉。
        if (!window.confirm(tr(lang, 'macResetConfirm'))) return;
        try {
          const text = String((await api.resetInputPermissions()) || '');
          setMacMsg('warn', tr(lang, 'macResetDone', { text: text }));
          await refreshMacDiag();
        } catch (err) {
          console.error('settings: reset permissions failed', err);
          setMacMsg('bad', tr(lang, 'macResetFailed', { err: errText(err) }));
        }
      });
    }

    if (macRemapAdd) {
      macRemapAdd.addEventListener('click', () => addRemapRow());
    }

    if (macRemapLearn) {
      macRemapLearn.addEventListener('click', async () => {
        if (!api.learnModifier) return;
        if (remapDraft.length >= REMAP_MAX) {
          if (macRemapMsg) macRemapMsg.textContent = tr(lang, 'macRemapFull');
          return;
        }
        if (macRemapMsg) macRemapMsg.textContent = tr(lang, 'macRemapLearning');
        try {
          // 后端开始等下一颗修饰键；学到了会推 input:learned（下面的 onLearnedModifier）。
          await api.learnModifier(true);
        } catch (err) {
          console.error('settings: learn modifier failed', err);
          if (macRemapMsg) macRemapMsg.textContent = tr(lang, 'macDiagFailed', { err: errText(err) });
        }
      });
    }

    if (typeof api.onLearnedModifier === 'function') {
      api.onLearnedModifier(async () => {
        if (!api.getLearnedModifier) return;
        let got: LearnedModifier | null = null;
        try {
          got = await api.getLearnedModifier();
        } catch (err) {
          console.error('settings: learned modifier failed', err);
          got = null;
        }
        if (!got || !got.from) {
          if (macRemapMsg) macRemapMsg.textContent = '';
          return;
        }
        // 学到的那颗键预填进一行新规则：键盘、from 都填好，to 留给用户自己选。
        addRemapRow({ device: String(got.device || 'all'), from: String(got.from), to: '' });
      });
    }
  }

  // 语言下拉框的选项由 LANG_OPTIONS 生成（settings.html 里不再写死 option）：
  // 以后加一种语言只改 i18n.ts，不用再动 HTML。
  function renderLanguageOptions() {
    const sel = $('language');
    if (!sel) return;
    sel.innerHTML = '';
    for (const o of LANG_OPTIONS) {
      const opt = document.createElement('option');
      opt.value = o.value;
      // 'auto' 那一条的文案跟着界面语言走（跟随系统 / Auto / …），
      // 其余是各语言自己的名字（English / 日本語 / …），不翻译。
      opt.textContent = o.value === 'auto' ? tr(lang, 'langAuto') : o.label;
      sel.appendChild(opt);
    }
    // 配置里的值要是页面上不认识（比如很老的配置），显示上退回「跟随系统」——
    // 但**不改 cfg 本身**，保存时还是原样交给后端去兜底。
    sel.value = LANG_OPTIONS.some(o => o.value === cfg.language) ? cfg.language : 'auto';
  }

  function applyLanguage() {
    // 语言每次都重新解析一遍：用户可能在窗口开着的时候改了系统语言，
    // 「跟随系统」得跟上。cfg.language 本身不动（那是用户选的值）。
    lang = resolveLang(cfg.language);
    document.documentElement.lang = HTML_LANG[lang];
    document.title = tr(lang, 'title');
    document.querySelectorAll<HTMLElement>('[data-i18n]').forEach(el => {
      el.textContent = tr(lang, el.dataset.i18n || '');
    });
    renderLanguageOptions();
    // 快捷键输入框的 title 是校验时写进去的（好 / 坏两种），
    // 换语言得按**当时的原因**重写一遍，不然会留着上一门语言的提示。
    HOTKEY_FIELDS.forEach(id => {
      const el = $(id);
      if (!el) return;
      el.title = el.classList.contains('bad')
        ? tr(lang, el.dataset.reason === 'needsModifier' ? 'hotkeyNeedsModifier' : 'hotkeyBad')
        : tr(lang, 'hotkeyHint');
    });
    renderCoats();     // 皮肤名也要跟着语言变
    renderMySkins();
    renderRanges();
    renderInputStatus();
    renderAgentStatus();   // AI 伴侣那块也要跟着语言变
    renderInbox();         // 收件箱里的「还需要你 / 等了多久」也是文案
    renderMonitorOptions();  // 显示器选项里的「主显示器 / 显示器 N」也要跟着变
    renderMcpAddress();
    renderAdmin();
    renderRemapRows();       // 规则行的下拉框里全是文案
    redrawUpdate();        // 「检查更新」那块同理（没显示过就什么都不做）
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

  // 键盘配列预览：用配列数据画一张小图（设置页下拉框下面那格）。
  // 画的是「键盘摆在用户面前」的样子 —— 数据里每排从左往右排，
  // 第 0 排（数字排 / F 排）在最上面。回车 / `~ / 小键盘回车用强调色，跟桌宠上的键帽一致。
  function renderKbPreview() {
    const box = document.getElementById('kbPreview');
    const sel = $('keyboardLayout');
    if (!box || !sel) return;
    const rows = LAYOUTS[normalizeLayoutId(sel.value)].rows;
    const w = Math.max(...rows.map(r => r.reduce((a, k) => a + k[1], 0)));
    const n = rows.length;
    const f = (v: number) => String(Math.round(v * 1000) / 1000);
    let keys = '';
    rows.forEach((row, r) => {
      let x = 0;
      row.forEach(([code, kw, , span = 1]) => {
        if (code) {
          const accent = code === 'Enter' || code === 'Backquote' || code === 'NumpadEnter';
          keys += `<rect class="kb-key${accent ? ' accent' : ''}" x="${f(x + 0.07)}" y="${f(r + 0.07)}" width="${f(kw - 0.14)}" height="${f(span - 0.14)}" rx="0.16"/>`;
        }
        x += kw;
      });
    });
    box.innerHTML = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="-0.25 -0.25 ${f(w + 0.5)} ${f(n + 0.5)}" preserveAspectRatio="xMinYMid meet" role="presentation"><rect class="kb-board" x="-0.2" y="-0.2" width="${f(w + 0.4)}" height="${f(n + 0.4)}" rx="0.3"/>${keys}</svg>`;
  }

  // 新增的几个开关单独一份清单：初始化和保存各用一次，
  // 放一起是为了以后加开关只改一处（跟上面那批一个路子）。
  const NEW_CHECKS = ['fullscreenYield', 'clickThroughLock', 'pauseOnAnticheat', 'autostartAdmin', 'mcpEnabled'];
  NEW_CHECKS.forEach(id => {
    const el = $(id);
    if (el) el.checked = !!cfg[id];
  });

  // 键盘配列 / 朝向 / 帧率：值本身就是配置里的字符串（'65' / 'cat' / 'auto'）。
  ['keyboardLayout', 'keyboardFacing', 'fpsCap'].forEach(id => {
    const el = $(id);
    if (el) el.value = String(cfg[id] || '');
  });
  renderKbPreview();
  const kbSel = $('keyboardLayout');
  if (kbSel) kbSel.addEventListener('change', renderKbPreview);

  // 显示器选项、提权状态、MCP 地址都要问后端才知道（都是异步的，回来再画）。
  refreshMonitors();
  refreshElevatedStatus();
  refreshMcpStatus();
  // 用户换了绑定之后 cfg.monitor 要跟上：换语言会按 cfg 重画整个下拉框，
  // 不跟上的话刚选的那台会被重画回旧值。
  if (monitorSel) {
    monitorSel.addEventListener('change', () => { cfg.monitor = monitorSel.value; });
  }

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
    el.title = tr(lang, 'hotkeyHint');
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
    // 存的是用户选的那个值（可能是 'auto'）—— 后端自己也认，
    // 传 'auto' 过去它才会去读系统语言；这里不能传解析后的结果。
    cfg.language = (e.target as HTMLSelectElement).value;
    applyLanguage();
    api.setLanguage(cfg.language);
    // 「跟随系统」时再把**解析完**的语言报给后端一次：托盘和窗口标题是后端画的，
    // 它自己读不到 webview 的语言（navigator.language 才是准的）。
    // 只报具体语言，不报 'auto' —— 后端要的是能直接用的那个值。
    if (cfg.language === 'auto' && api.reportLanguage) {
      api.reportLanguage(resolveLang('auto'));
    }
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
    // 新增的开关 / 下拉框。
    NEW_CHECKS.forEach(id => {
      const el = $(id);
      if (el) next[id] = el.checked;
    });
    ['keyboardLayout', 'keyboardFacing', 'fpsCap'].forEach(id => {
      const el = $(id);
      if (el) next[id] = el.value;
    });
    // 显示器绑定：读下拉框的当前值。
    // ⚠️ 那条 disabled 的「未连接」也在选项里，所以读到的还是用户原来绑的那台，
    //    不会被悄悄重置成「自由摆放」。
    if (monitorSel) next.monitor = monitorSel.value;
    // 修饰键重映射：只在 macOS 上编辑；别的系统保持配置里原来的值不动
    // （页面上根本没画那几行）。
    if (IS_MAC) next.macRemap = collectRemap();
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

  // showUpdate 收的是「怎么算出这句话」的闭包，不是算好的句子：
  // 换语言时 applyLanguage() 把同一个闭包再跑一遍就能重画，
  // 不然提示条上会一直留着上一门语言的话。
  type UpdateText = { title: string; detail: string; install?: string };
  let updateShown: { level: string; build: () => UpdateText } | null = null;

  function showUpdate(level: string, build: () => UpdateText) {
    if (!updateBox) return;
    updateShown = { level, build };
    const text = build();
    updateBox.classList.add('show');
    updateBox.classList.remove('ok', 'warn', 'bad');
    if (level) updateBox.classList.add(level);
    updateTitle.textContent = text.title;
    updateDetail.textContent = text.detail || '';
    if (text.install) {
      updateInstallBtn.hidden = false;
      updateInstallBtn.textContent = text.install;
    } else {
      updateInstallBtn.hidden = true;
    }
  }
  // 挂到文件前面那个空钩子上（见 redrawUpdate 的声明）。
  redrawUpdate = () => { if (updateShown) showUpdate(updateShown.level, updateShown.build); };

  function fmtBytes(n: number | null | undefined): string {
    if (n === null || n === undefined) return '';
    if (n < 1024) return n + ' B';
    if (n < 1024 * 1024) return (n / 1024).toFixed(1) + ' KB';
    return (n / 1024 / 1024).toFixed(1) + ' MB';
  }

  async function checkUpdate() {
    if (!api.checkUpdate || !updateCheckBtn) return;
    updateInstallBtn.hidden = true;
    updateInfo = null;
    updateCheckBtn.disabled = true;
    showUpdate('warn', () => ({ title: tr(lang, 'updateChecking'), detail: '' }));
    try {
      const info = await api.checkUpdate();
      updateInfo = info || null;
      if (!info || !info.supported) {
        showUpdate('warn', () => ({
          title: tr(lang, 'updateUnsupported'),
          detail: tr(lang, 'updateUnsupportedDetail')
        }));
      } else if (!info.available) {
        showUpdate('ok', () => ({
          title: tr(lang, 'updateUpToDate'),
          // 后端没给版本号就留空，别把 "undefined" 印到界面上。
          detail: tr(lang, 'updateUpToDateDetail', { v: info.current_version ?? '' })
        }));
      } else {
        showUpdate('warn', () => {
          const notes = String(info.notes || '').trim();
          const detail = tr(lang, 'updateAvailableDetail', { v: info.version });
          return {
            title: tr(lang, 'updateAvailable'),
            detail: notes ? detail + '\n\n' + tr(lang, 'updateNotes') + '\n' + notes : detail,
            install: tr(lang, 'updateInstall')
          };
        });
      }
    } catch (err) {
      console.error('update: check failed', err);
      showUpdate('bad', () => ({
        title: tr(lang, 'updateFailed'),
        detail: tr(lang, 'updateFailedDetail')
      }));
    } finally {
      updateCheckBtn.disabled = false;
    }
  }

  if (updateCheckBtn) updateCheckBtn.addEventListener('click', checkUpdate);

  if (updateInstallBtn) {
    updateInstallBtn.addEventListener('click', async () => {
      updateInstallBtn.disabled = true;
      showUpdate('warn', () => ({ title: tr(lang, 'updateDownloading'), detail: '' }));
      try {
        await api.installUpdate();
        // Windows 上装完程序自己退出了，走不到这行；
        // macOS 上后端会重启小叽。留一句提示算是兜底。
        showUpdate('ok', () => ({ title: tr(lang, 'updateInstalled'), detail: '' }));
      } catch (err) {
        console.error('update: install failed', err);
        showUpdate('bad', () => ({
          title: tr(lang, 'updateFailed'),
          detail: tr(lang, 'updateFailedDetail')
        }));
        updateInstallBtn.disabled = false;
      }
    });
  }

  if (api.onUpdateProgress) {
    api.onUpdateProgress(p => {
      if (!p || !p.downloaded) return;
      const done = fmtBytes(p.downloaded);
      const total = p.total ? ' / ' + fmtBytes(p.total) : '';
      showUpdate('warn', () => ({
        title: tr(lang, 'updateDownloading'),
        detail: tr(lang, 'updateDownloadingDetail', { done, total })
      }));
    });
  }

  // 托盘里的「检查更新」：设置页已经开着的时候，主进程会把这件事送进来。
  // 收件箱同理：气泡 / 菜单里的「还需要你（N）」、带路找不到窗口时，都会把设置页开到这里。
  if (api.onOpen) {
    api.onOpen(p => {
      if (!p) return;
      if (p.checkUpdate) checkUpdate();
      if (p.open === 'inbox') {
        refreshInbox();
        if (inboxBox) inboxBox.scrollIntoView({ block: 'center' });
      }
    });
  }

  // ---------- 收件箱：先拉一次，之后后端变了它会广播 ----------
  refreshInbox();
  if (api.onInbox) {
    api.onInbox(data => {
      inbox = data || null;
      renderInbox();
    });
  }

  // 当前版本号 —— 配置里没有这个字段，前端自己不知道跑的是哪一版。
  // 包一层 Promise.resolve：桥接层给的是字符串，别的宿主（演示页 / 测试桩）
  // 可能给 Promise，两种都别把 "[object Promise]" 显示到界面上。
  if (api.getAppVersion && $('updateCurrent')) {
    Promise.resolve(api.getAppVersion())
      .then(v => {
        $('updateCurrent').textContent = String(v || '') || '—';
      })
      .catch(() => {
        $('updateCurrent').textContent = '—';
      });
  }
})();
