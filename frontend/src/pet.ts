import { createCat, type CatApi } from './cat';
import { createAgentBubbles, activityOf } from './agent-bubble';
import { t, resolveLang, type Lang } from './i18n';
import type { AgentStatePayload, HeadphoneState, PetConfig } from './bridge';

// 桌宠渲染进程：只保留小猫本体、透明背景、输入跟随、鼠标穿透、拖动和右键菜单。
(() => {
  // （#stage 在 pet.html 里是写死的；断言成非空，后面那些回调里就不用再判空了。）
  const stage = document.getElementById('stage') as HTMLElement;
  const api = window.petAPI;
  if (!stage || !api || !createCat) return;

  const DEFAULT: PetConfig = {
    language: 'zh',
    coat: 'jiba', skinId: '', showKeyboard: true, showMouse: true, leftMouse: false,
    sleepMinutes: 2, autoDemo: false, globalKeys: true, globalMouse: true, opacity: 1, scale: 1,
    alwaysOnTop: true, autoLaunch: false, allowDrag: true, secretMode: true, position: null,
    // 「允许鼠标躁动」默认**关闭**。
    //
    // 旧实现里手边的鼠标一直在抽搐（桌面端全局鼠标钩子是 60Hz 高频事件，
    // 每次都叠加随机扰动，来不及衰减就又叠加下一次）。
    // 那个效果本身挺可爱，所以保留下来做成开关，但默认不开 ——
    // 开箱第一眼不该是「鼠标在抖」。
    mouseJitter: false, mouseJitterAmount: 0.5,
    // 桌具配色：键帽、键托、鼠标身。
    //
    // ⚠️ 全局设置，**不跟着皮肤走** —— 桌子是桌子，猫是猫，
    //   换一件毛色不该把用户的桌子也换掉。
    deskCap: '#fbfbf3', deskTray: '#22231f', deskMouse: '#fbfbf3',
    // 「耳机模式」：默认开着。戴上耳机时小猫戴上耳机并从耳边飘音符。
    //
    // ⚠️ Windows 上只能判断「有没有耳机」和「耳机是不是默认输出设备」，
    //   拿不到「正在放什么歌」—— 所以飘的是音符，不是歌词。
    //   歌词那条路要系统级的 now-playing 元数据，目前只有 macOS 有。
    headphoneMode: true,
    // 「播放时飘音符」：只要机器在出声（放音乐 / 看视频 / 网页有声音），
    // 小猫周围就飘音符 —— **不要求插耳机**。
    //
    // 跟「耳机模式」的区别：戴不戴耳机只看 headphoneMode + 有没有插耳机；
    // 飘不飘音符看的是这个开关 + 机器在不在出声。
    // 插着耳机听歌时飘的是歌词（macOS 有 now-playing 才有），没插耳机就只飘音符。
    floatNotes: true,
    // 下面这几项桌宠窗口自己不看，但类型上属于一份完整配置，给个默认免得判成 undefined。
    // 取值跟 src-tauri/src/config.rs 的 Default 对齐（那边才是真正兜底的那一份）。
    debug: false, hotkeyOpenSettings: '', hotkeyTogglePet: '', hotkeyTogglePause: '',
    skinUi: 'glass',
    keyboardLayout: '65', keyboardFacing: 'cat', fpsCap: 'auto',
    fullscreenYield: false, clickThroughLock: false, pauseOnAnticheat: false,
    autostartAdmin: false, monitor: 'free', mcpEnabled: false, macRemap: []
  };
  let config: PetConfig = { ...DEFAULT, ...(api.getConfig() || {}) };

  // 气泡栈（见 assets/agent-bubble.js）。先声明、后赋值：
  // applyConfig 在它被赋值之前就会跑一次（换语言时要重画气泡）。
  let bubbles: ReturnType<typeof createAgentBubbles> | null = null;
  // 当前 AI 伴侣的状态（'idle' 表示没有会话在忙）—— 漫画式思考气泡看它决定显不显示。
  let agentState = 'idle';

  // ---------- 语言 ----------
  //
  // 界面上所有文字都走 i18n.ts：配置里写的是具体语言就用它，写 `auto`（或写坏了）
  // 就看浏览器 / 系统语言（resolveLang）。以前这里只有 `en ? 'en' : 'zh'` 两档。
  let lang: Lang = resolveLang(config.language);
  // 气泡文字的来源。闭包读的是 `lang` 变量本身 —— 换了语言只要改 lang 再让气泡重画，
  // 不用重新造一个 provider（见 applyConfig 末尾的 bubbles.setLang）。
  const bubbleText = (key: string, vars?: Record<string, string | number>) => t(lang, key, vars);

  // ---------- 气泡留白（headroom）----------
  //
  // 气泡栈在 #stage **外面**、贴着舞台顶边往上长（见 pet.html / agent-bubble-core.css）。
  // 窗口不够高时，渲染进程把气泡栈的高度报给主进程（`pet_headroom` 命令），
  // 主进程把窗口**往上**撑高、猫的画面钉在原地 —— 气泡叠到第 4 行也不会压到耳朵。
  //
  // `headroomPx` 记的是**上一次报上去的值**：全局鼠标坐标是相对窗口左上角的，
  // 减掉它才是猫的画面（stage）里的坐标（见下面 onGlobalMouse）。
  let headroomPx = 0;
  let headroomTimer = 0;
  // 气泡上下浮动（agent-bubble-core.css 里 hpBubbleBob）的最大位移：-4px × 整体缩放。
  const BUBBLE_BOB = 4;
  // 气泡底边离舞台顶的视觉间隙（px × 整体缩放）→ 写成 CSS 变量 --bubble-gap。
  const BUBBLE_VISUAL_GAP = 8;
  // 浮到最高点之后还要留的余量（px × 整体缩放）：吸收取整 / 亚像素 / 主题层可能加的描边阴影。
  const BUBBLE_TOP_PAD = 4;
  // 主进程那边 `pet_headroom` 的上限（240 × 整体缩放）。这边先夹一遍：
  // 免得「以为撑了 300」而窗口其实只撑了 240，全局鼠标坐标就会偏 60px。
  const HEADROOM_MAX = 240;

  // 量「窗口顶边必须离舞台顶多远」→ 报给主进程。
  //
  // ⚠️ 量的是**实际几何**，不是「气泡栈高度 + 某个常数」：
  // 舞台顶边到气泡栈顶边的距离里已经含了 --bubble-gap、主题层的行高 / 边框 / 行间隙
  // （doodle 和 glass 两套的数不一样），再叠上浮动位移和余量。
  // 窗口顶边在「舞台顶 − 留白」，留白必须盖过这段距离，否则最上面一行浮到最高点时
  // 会被窗口顶切掉半行（气泡底边是圆的、顶边被削平就是这个症状）。
  //
  // ⚠️ 用 getElementById 现取，不依赖下面那个 const：applyConfig 在它之前就会跑。
  function measureHeadroom(): number {
    const host = document.getElementById('agentBubbles');
    const stageEl = document.getElementById('stage');
    if (!host || !stageEl) return 0;
    const hb = host.getBoundingClientRect();
    // 没有气泡（容器是 display:none，矩形高 0）→ 留白收回去。
    if (hb.height <= 0) return 0;
    const scale = Number(config.scale) || 1;
    const need = stageEl.getBoundingClientRect().top - hb.top + (BUBBLE_BOB + BUBBLE_TOP_PAD) * scale;
    return Math.max(0, Math.min(Math.ceil(need), Math.round(HEADROOM_MAX * scale)));
  }

  function reportHeadroom() {
    const want = measureHeadroom();
    // 变化不到 2px 不报（主进程那边自己也有 1px 的门槛）。
    if (Math.abs(want - headroomPx) < 2) return;
    headroomPx = want;
    if (api.setHeadroom) api.setHeadroom(want);
  }

  function scheduleHeadroom() {
    clearTimeout(headroomTimer);
    headroomTimer = 0;
    // 往上涨：**立刻**报。新冒出来的气泡已经在画了，窗口晚一帧撑高就有一帧被切掉
    //   （猫钉在窗口底部、窗口顶边往上长，所以猫不会跟着跳）。
    // 往回缩：debounce 60ms —— 气泡是一行一行收掉的，别让窗口顶边来回抖。
    if (measureHeadroom() > headroomPx) reportHeadroom();
    else headroomTimer = setTimeout(reportHeadroom, 60);
  }

  // 界面风格（glass 液态玻璃 / doodle 涂鸦）。气泡的配色跟着它走 ——
  // 见 assets/agent-bubble-themes.css。
  //
  // 第一帧由 pet.html 头部的内联脚本按 URL 上的 ?theme= 定好（不闪）；
  // 这里只管「之后变了」的情况：配置刷新、设置页推 `ui:theme-changed`。
  function applyUiTheme(theme: string | null | undefined) {
    document.documentElement.setAttribute('data-skin-ui', theme === 'doodle' ? 'doodle' : 'glass');
  }

  let created: CatApi | null = null;
  // 保密状态必须先于 applyConfig 声明。
  // applyConfig(config) 在下面就会被调用，它会读 secretActive；
  // 如果声明排在后面，let 的暂时性死区（TDZ）会抛 ReferenceError，
  // 整个 IIFE 当场中断 —— 后面所有的 pointerdown / contextmenu 处理器
  // 都没能注册，表现就是「猫拖不动、右键菜单也不弹」。
  let secretActive = false;
  // 拖动状态同样要提前声明：全局鼠标钩子的回调里会读 dragging，
  // 而那套钩子是在下面注册的。
  let dragging = false;
  let mouseStillDown = false;   // 鼠标还按着没松

  // 启动自检（C2 冒烟测试）。
  //
  // 第一帧真的画出来之后告诉主进程一声；渲染器起不来、抛异常、着色器编译失败
  // 也报上去。CI 里 build-support/smoke.mjs 就是靠日志里的 `smoke: ready`
  // 认出「真的跑起来了」，见到 `smoke: error` 直接判失败。
  function smoke(kind: string, detail: string) {
    if (api.smoke) api.smoke(kind, detail);
  }
  {
    // three.js 的着色器编译失败走的是 console.error('THREE.WebGLProgram: Shader Error …')，
    // 不是异常 —— 所以得把 console.error 也接上。
    const origError = console.error.bind(console);
    console.error = (...args: unknown[]) => {
      origError(...args);
      smoke('error', args.map(a => String(a)).join(' ').slice(0, 600));
    };
    addEventListener('error', e => smoke('error', `${e.message} @ ${e.filename}:${e.lineno}`));
    addEventListener('unhandledrejection', e => smoke('error', 'unhandled rejection: ' + String(e.reason)));
  }

  try {
    created = createCat(stage, {
      coat: config.coat,
      sleepMinutes: config.sleepMinutes,
      onFirstFrame: () => {
        const rev = created && created.editorMaterialState ? created.editorMaterialState().rev : '';
        smoke('ready', 'first frame three r' + rev);
      }
    });
  } catch (err) {
    console.error('桌宠启动失败：', err);
    return;
  }
  if (!created) return;
  // 判过空了 —— 后面（包括所有回调里）一律用这个非空的引用。
  const cat: CatApi = created;
  // 调试出口：把桌宠实例挂到 window 上，方便在 DevTools 里查状态
  // （降频档位 debugThrottle()、保密表演 debugSecret()、命中测试 hitCat()）。
  // 只读不改，不影响正常运行。
  window.__catInstance = cat;

  // 穿用户自己的皮肤。
  //
  // 皮肤本体（带 base64 贴图）存在主进程的文件里，太大了不适合塞进配置
  // 广播给所有窗口。所以需要的时候自己向主进程要 —— 要的是那一份当前
  // 穿着的皮肤。
  //
  // 贴图是异步加载的：先换上纯色，图片到了再补上。这跟内建皮肤换色的
  // 观感一致，不会闪一下空白。
  function wearUserSkin(skinId: string) {
    if (!skinId || !api.getSkin) return false;
    let skin: any = null;
    try { skin = api.getSkin(); } catch (_) { skin = null; }
    if (!skin || !skin.id) return false;
    if (!cat.wearSkin) return false;
    try { cat.wearSkin(skin); } catch (err) {
      console.error('穿上自定义皮肤失败：', err);
      return false;
    }
    return true;
  }

  // 配置里存的是字符串（Rust `config::Config` 里就是 String），cat.ts 要的是字面量联合。
  // 不认得的值退回默认 —— 免得一个手改坏的配置项把渲染层带进未定义行为。
  const oneOf = <T extends string>(v: unknown, allowed: readonly T[], fallback: T): T =>
    (allowed as readonly string[]).includes(String(v)) ? (v as T) : fallback;

  function applyConfig(next: PetConfig | null | undefined) {
    config = { ...DEFAULT, ...next };
    // 语言：具体语言直接用，`auto` / 写坏了看浏览器（见 i18n.ts 的 resolveLang）。
    lang = resolveLang(config.language);
    const en = lang === 'en';
    document.documentElement.lang = lang;
    applyUiTheme(config.skinUi);
    stage.setAttribute('aria-label', en ? 'LittleThing live demo' : '小叽的现场演示');
    // 保密模式被关掉时，立刻结束当前的保密表演
    if (!config.secretMode) exitSecret();
    // 用户自己的皮肤优先；没有就用内置的。
    //
    // 用户皮肤里带着自己的体型参数，所以走 wearSkin 而不是 setOptions —
    // 后者只认内建皮肤 id。
    if (!wearUserSkin(config.skinId)) {
      cat.setOptions({ coat: config.coat });
    }
    cat.setOptions({
      showKeyboard: config.showKeyboard,
      showMouse: config.showMouse,
      followKeys: true,
      leftMouse: config.leftMouse,
      sleepMinutes: config.sleepMinutes,
      // 「允许鼠标躁动」：开关 + 强度（存 0..1）。
      mouseJitter: !!config.mouseJitter,
      mouseJitterAmount: config.mouseJitterAmount,
      // 键盘配列（100 / 95 / 80 / 75 / 70 / 65 / 60）、键盘朝向（朝猫 / 朝观众）、帧率上限（auto / 60 / 30）。
      // 旧版的 '98' / '108' 也放行 —— cat.ts 会把它们换算成 '95' / '100'。
      keyboardLayout: oneOf(config.keyboardLayout, ['100', '95', '80', '75', '70', '65', '60', '98', '108'], '65'),
      keyboardFacing: oneOf(config.keyboardFacing, ['cat', 'viewer'], 'cat'),
      fpsCap: oneOf(config.fpsCap, ['auto', '60', '30'], 'auto')
    });
    // 桌具配色（键帽 / 键托 / 鼠标身）。
    //
    // ⚠️ 这三个是全局设置 —— 换皮肤不会动它们；
    //   设置页改了色，这里立刻跟着变（配置一变就会走到这段）。
    if (cat.setDeskColors) {
      cat.setDeskColors({
        cap: config.deskCap,
        tray: config.deskTray,
        mouse: config.deskMouse
      });
    }
    // 整体缩放：猫 + 键盘 + 鼠标 + 桌子一起放大缩小。
    //
    // 渲染这边**不用**做任何缩放 —— 窗口按 config.scale 变大，
    // 画布每帧跟着 stage 重设，同一片世界塞进更多像素，
    // 每样东西自然同比放大，构图一点不变（见 cat.js 顶部那段说明）。
    //
    // 音符/歌词是 DOM 元素，不跟着 three.js 的相机走 ——
    // 用一个 CSS 变量把倍数告诉样式表，字号和飘的距离自己乘上去。
    //
    // ⚠️ 打在 <html> 上而不是 #stage 上：气泡栈已经搬到 stage 外面了，
    //   继承不到 stage 上的变量；stage 里的东西（音符、歌词、思考气泡）照样能继承。
    const scale = Number(config.scale) || 1;
    document.documentElement.style.setProperty('--scene-scale', String(scale));
    // 气泡底边离舞台顶的间隙（agent-bubble-core.css 用它算 bottom）。
    // 这只是**视觉**上的间距：留白是现量的（measureHeadroom），改它不会让气泡被切。
    document.documentElement.style.setProperty('--bubble-gap', (BUBBLE_VISUAL_GAP * scale).toFixed(2) + 'px');
    // 换了语言，气泡上的字也要跟着变 —— 气泡自己记着上一次的状态。
    if (bubbles) bubbles.setLang(lang);
    // 缩放变了 → 舞台高度、间隙都变了，重新量一次气泡留白。
    scheduleHeadroom();
  }
  applyConfig(config);
  api.onConfig(applyConfig);

  // ---------- AI 编程伴侣 ----------
  //
  // Claude Code 的 hook 把「现在在干什么」告诉后端，后端广播 agent:state。
  // 这里只干两件事：猫怎么演（cat.setAgentState）+ 把负载交给气泡栈。
  //
  // ⚠ 猫睡着的时候**别把它叫醒** —— setAgentState 内部不碰 wake()，
  //   所以后端说什么，猫最多「记着」，醒来还是平时的样子；
  //   气泡照常显示（那是给用户看的，跟猫醒不醒没关系）。
  //
  // ⚠ 这是可选的：网页版（app.js）没有 onAgentState，桌面版后端还没上线时也没有。
  //   没有就整段跳过，桌宠照旧。
  //
  // ⚠ `bubbles` 是在上面（applyConfig 之前）声明的 —— 换语言时要重画气泡，
  //   而 applyConfig 在这行之前就已经跑过一次了。
  const bubbleHost = document.getElementById('agentBubbles') as HTMLElement | null;
  bubbles = bubbleHost ? createAgentBubbles(bubbleHost, bubbleText) : null;
  // 点气泡 = 「带路」：把那个会话的窗口提到前台（见 agent.rs 的 `agent_jump`）。
  //
  // ⚠️ 用事件委托：气泡元素是 agent-bubble.ts 重画时新建 / 复用的，
  //    逐个挂监听会漏。容器 #agentBubbles 一直都在。
  // ⚠️ 气泡不在拖动区里（`onDragArea` 只认猫和桌具），所以点气泡不会把猫拖走；
  //    命中判定（`onObject`）已经把气泡算进去，窗口在气泡上不穿透，点击能送到页面。
  const jumpToAgent = api.jumpToAgent;
  const openInbox = api.openInbox;
  const inboxResolve = api.inboxResolve;
  if (bubbleHost && (jumpToAgent || openInbox)) {
    // ⚠️ 只认「先在**同一行**上按下、再在同一行上松开」的点击。
    //
    //    WebView2 在窗口被别的窗口抢走前台 / 窗口尺寸变了之后，会在**最后的光标位置**
    //    合成一次 mouse-up，浏览器照旧把它算成一次 click。实测里一次真点击会因此
    //    连着点掉下面几条（跳过去 + 自动结掉），光标扫过气泡也可能白跳一次。
    //    合成的那一下前面没有同一行上的 pointerdown —— 拿它当口令对上，对不上的一律不认。
    const bubbleOf = (target: EventTarget | null) => {
      const el = target as HTMLElement | null;
      return el && el.closest ? el.closest('.agent-bubble[data-session]') as HTMLElement | null : null;
    };
    let armed: { el: HTMLElement; t: number } | null = null;
    bubbleHost.addEventListener('pointerdown', ev => {
      const el = bubbleOf(ev.target);
      armed = el ? { el, t: performance.now() } : null;
      if (el && api.debug) api.debug('bubble pointerdown ' + el.dataset.session);
    }, true);
    bubbleHost.addEventListener('click', ev => {
      const el = bubbleOf(ev.target);
      if (!el) return;
      const id = el.dataset.session || '';
      if (!id || !jumpToAgent) return;
      const down = armed;
      armed = null;
      if (!down || down.el !== el || performance.now() - down.t > 5000) {
        if (api.debug) api.debug('bubble click ignored ' + id + ' (no pointerdown)');
        return;
      }
      if (api.debug) api.debug('bubble click ' + id + (el.dataset.pinned ? ' pinned' : ''));
      jumpToAgent(id).then(res => {
        // `reason` 是机器可读代号；没跳成功时记一行（「抢不到前台」那种情况任务栏图标已经闪过了）。
        if (res && !res.ok) {
          if (api.debug) api.debug('jump ' + id + ' -> ' + res.reason);
          // 跳不过去：驻留的那条**留着**。
          // 「找不到窗口」后端已经自己打开了设置页的收件箱；「会话没了」（已经关了的那一摞）
          // 和「这台系统不支持带路」这边补上；「抢不到前台」窗口已经闪过了，不动。
          if (res.reason === 'noSession' || res.reason === 'unsupported' || res.reason === 'noPid') {
            if (openInbox) openInbox().catch(() => {});
          }
          return;
        }
        if (res && res.ok) {
          // 「做完待验收」的那条：跳过去看一眼 = 验收了 —— 结掉，气泡消失。
          // ⚠️ **只有 done 才这样**。「等你确认」的驻留行不结：跳过去不等于确认过，
          //    它得留到你在这边把事办了、状态真的变了（继续干活 → 不再是 waiting）
          //    才自然走；想提前结掉去设置页收件箱按「结掉」。
          if (el.dataset.pinned && el.dataset.tone === 'done' && inboxResolve) {
            inboxResolve(id, 'jumped').catch(() => {});
          }
          // 点击只带路，不碰气泡 —— 气泡只跟着任务状态走。
        }
      }).catch(() => {});
    });
  }
  // 收件箱 → 驻留气泡（见 agent-bubble.ts 的 `setInbox`）。
  // 后端在内容变了时推 `agent:inbox`；启动时先拉一次快照，
  // 免得第一下广播赶在监听挂上之前（拉回来之前要是已经推过了，就以推的为准）。
  if (bubbles) {
    let inboxPushed = false;
    if (api.onInbox) api.onInbox(data => { inboxPushed = true; if (bubbles) bubbles.setInbox(data); });
    if (api.inboxList) api.inboxList().then(data => { if (!inboxPushed && bubbles) bubbles.setInbox(data); }).catch(() => {});
  }
  // 气泡栈的高度变了（冒出一行 / 收掉一行）→ 重新量一次留白报给主进程。
  //
  // ⚠️ 量的是**容器**（#agentBubbles）的矩形：它自己没有 transform 动画，
  //   子气泡那个上下飘的动画（hpBubbleBob）不会让这个高度来回抖。
  if (bubbleHost && typeof ResizeObserver !== 'undefined') {
    new ResizeObserver(() => scheduleHeadroom()).observe(bubbleHost);
  }
  function showAgentState(payload: AgentStatePayload) {
    const p: Partial<AgentStatePayload> = payload || {};
    const s = (p.state === 'working' || p.state === 'thinking' || p.state === 'waiting'
      || p.state === 'error' || p.state === 'done') ? p.state : 'idle';
    agentState = s;
    // 第二个参数「在干什么」按工具名分（写代码 / 跑命令 / 读代码…），只影响敲键的节奏；
    // 气泡上的文字用的是同一个分类（agent-bubble.js 里 activityOf）。
    if (cat.setAgentState) cat.setAgentState(s, activityOf(p.detail || ''));
    // 气泡画什么、叠几个，全在 assets/agent-bubble.js 里（试用页用的是同一份）。
    if (bubbles) bubbles.update(p, lang);
  }
  if (api.onAgentState) {
    api.onAgentState(payload => {
      // 负载：{ state, sessionId, sessions, detail?, source, at, sessionList? }
      showAgentState(payload);
    });
  }
  // 设置页切了界面风格 → 气泡跟着换一套配色。
  //
  // ⚠️ 只改外观，不往回存 —— 主进程已经存过了，再存一遍会引发「广播 → 又广播」的回环。
  if (api.onUiThemeChanged) {
    api.onUiThemeChanged(theme => applyUiTheme(theme));
  }

  // ---------- 电源 / 动作 / 显隐（后端推过来的） ----------
  //
  // `pet:power`：后端每秒最多推一次（只在变了的时候推），
  // 里面是「要不要降频」（全屏看视频 / 电池省电…）。这里只管转给 cat.ts。
  if (api.onPower) {
    api.onPower(p => {
      cat.setThrottle(!!(p && p.throttle));
    });
  }
  // `pet:action`：后端 / 托盘 / 快捷键让猫做一个动作（挥手、打哈欠…）。
  if (api.onAction) {
    api.onAction(({ name }) => {
      cat.triggerAction(String(name || ''));
    });
  }
  // `pet:visibility`：窗口被 hide()（用户按了隐藏 / 暂停监听 / 全屏让位）之后又 show()。
  //
  // 这里**什么都不用做**：渲染循环整个在 cat.ts 里（rAF 全速档 + 空闲时 setTimeout 续命），
  // 窗口隐藏时浏览器自己就不派 rAF，重新显示时那条链会自己接上；
  // cat.ts 没有、也不需要一个「恢复渲染」的入口（它里面也没有 visibilitychange 处理）。
  // 留一个 debug 记录，方便排查「唤醒之后猫不动」这类问题时确认事件到过。
  if (api.onVisibility) {
    api.onVisibility(v => {
      if (api.debug) api.debug('visibility visible=' + !!(v && v.visible) +
        ' paused=' + !!(v && v.paused) + ' yielded=' + !!(v && v.yielded));
    });
  }

  // ---------- 输入跟随 ----------
  const held = new Set<string>();
  const heldAt = new Map<string, number>();
  const buttons = new Set<string>();
  const push = () => cat.setInput(held, buttons);
  const reduceMotion = matchMedia('(prefers-reduced-motion: reduce)').matches;
  let mouseReleaseTimer = 0;
  function scheduleButtonRelease() {
    clearTimeout(mouseReleaseTimer);
    mouseReleaseTimer = setTimeout(() => { buttons.clear(); push(); }, 1600);
  }

  // 系统偶尔会丢掉 keyup（切换窗口、Alt 组合键、钩子重启、其它程序抢占输入），
  // held 里就会永远留着这个 code，cat.js 的按键标签和爪子也会一直驻留。
  // 给每个按下的键记时间戳，超过 HOLD_TIMEOUT 没收到 up 就主动松开。
  const HOLD_TIMEOUT = 2000;
  setInterval(() => {
    const now = Date.now();
    let changed = false;
    for (const [code, at] of heldAt) {
      if (now - at > HOLD_TIMEOUT) { held.delete(code); heldAt.delete(code); changed = true; }
    }
    if (changed) push();
  }, 400);

  let demoOn = config.autoDemo && !reduceMotion;
  let demoTimer = 0;
  let step = 0;
  const script = ['KeyM', 'KeyE', 'KeyO', 'KeyW', 'Space', 'KeyM', 'KeyE', 'KeyO', 'KeyW', 'Period'];

  // ---------- 保密模式 ----------
  // 用户正在密码框里输入时，小猫要装作没看见：
  //   输入中   → 扭头看向密码框的反方向，一副不知所措的样子
  //   停手几秒 → 偷偷扭过来瞟一眼
  //   继续输入 → 立刻扭回去装没看见
  //
  // 隐私安全是硬约束：保密期间小键盘上一个字符都不许出现，
  // 所以这里既不喂按键，也不让演示模式继续跑。
  // （secretActive 的声明已提前到 applyConfig 之前，见文件上方。）

  function enterSecret(dir) {
    if (secretActive) return;
    secretActive = true;
    // 小键盘上不能残留任何字符
    stopDemo();
    held.clear();
    heldAt.clear();
    buttons.clear();
    push();
    cat.setSecret(true, dir);
  }

  function exitSecret() {
    if (!secretActive) return;
    secretActive = false;
    cat.setSecret(false);
  }

  if (api.onSecretState) {
    api.onSecretState(({ isPassword, dir }) => {
      if (!config.secretMode) {
        exitSecret();
        return;
      }
      if (isPassword) enterSecret(dir);
      else exitSecret();
    });
  }

  function stopDemo() {
    if (!demoOn) return;
    demoOn = false;
    clearTimeout(demoTimer);
    held.clear();
    heldAt.clear();
    buttons.clear();
    push();
  }

  function autoType() {
    if (!demoOn) return;
    // 保密模式下绝不能演示打字 —— 小键盘上会露出字符
    if (secretActive) {
      demoTimer = setTimeout(autoType, 500);
      return;
    }
    const code = script[step++ % script.length];
    held.add(code);
    heldAt.set(code, Date.now());
    push();
    setTimeout(() => {
      if (!demoOn) return;
      held.delete(code);
      heldAt.delete(code);
      push();
    }, 110);
    demoTimer = setTimeout(autoType, step % script.length === 0 ? 2600 : 190 + Math.random() * 120);
  }
  if (demoOn) demoTimer = setTimeout(autoType, 1200);

  addEventListener('keydown', e => {
    if (e.metaKey || e.ctrlKey || e.altKey) return;
    stopDemo();
    // 保密模式下同样不许把小键盘的按键显示出来
    if (secretActive) {
      cat.secretTyped();
      return;
    }
    if (e.code === 'Space' && e.target === document.body) e.preventDefault();
    held.add(e.code);
    heldAt.set(e.code, Date.now());
    push();
  });
  addEventListener('keyup', e => {
    held.delete(e.code);
    heldAt.delete(e.code);
    push();
  });
  addEventListener('blur', () => {
    held.clear();
    heldAt.clear();
    buttons.clear();
    push();
  });

  // 窗口没拿到焦点时，由主进程的全局键盘钩子转发按键。
  // 注意：这里不能再用 document.hasFocus() 过滤。透明桌宠窗口的焦点状态
  // 可能与系统实际输入焦点不一致，会把外部程序的按键误丢掉。
  let globalKeyLogCount = 0;
  api.onGlobalKey(({ type, code }) => {
    if (!code) return;
    if (globalKeyLogCount++ < 5 && api.debug) {
      api.debug('global key ' + type + ' ' + code + ' focus=' + document.hasFocus());
    }
    // 保密模式：用户又在密码框里敲键了。
    // 告诉小猫「你被逮到了」，让它立刻把头扭回去、装作什么都没看见。
    // ⚠️ 绝对不能把这个按键喂给小键盘 —— 那等于把密码显示在屏幕上。
    if (secretActive) {
      if (type === 'down') cat.secretTyped();
      return;
    }
    if (type === 'down') {
      stopDemo();
      held.add(code);
      heldAt.set(code, Date.now());
    } else {
      held.delete(code);
      heldAt.delete(code);
    }
    push();
  });

  // 系统级鼠标：移动唤醒小猫并让它去碰鼠标；按键点亮鼠标按下动画。
  // cat.js 内部自己的 pointermove 只在指针进入透明窗口时触发，覆盖不到外部程序。
  let globalMouseLogCount = 0;
  if (api.onGlobalMouse) {
    api.onGlobalMouse(({ type, button, localX, localY, x, y }) => {
      // 拖动的兜底收尾：如果用户是在窗口外松开的鼠标，
      // 窗口内的 pointerup 收不到，拖动会一直卡在「按住」状态。
      // 全局鼠标钩子能看到系统级的 mouseup，用它来补上。
      if (type === 'mouseup' && dragging) endDrag();
      if (!config.globalMouse) return;
      if (globalMouseLogCount++ < 5 && api.debug) {
        api.debug('global mouse ' + type + ' ' + (button || '') +
          (type === 'mousemove' ? ' @' + localX + ',' + localY : ''));
      }
      if (type === 'mousemove') {
        // 外部光标位置也要喂给 cat.js，眼睛和头部才会跟着看。
        //
        // ⚠️ localX / localY 是相对**窗口左上角**的（input.rs 里拿屏幕坐标减窗口
        // outer_position）。窗口因为气泡留白比猫的画面高出 headroomPx，
        // 而 cat.setPointer 收的是视口坐标（它自己减掉 stage 的矩形）——
        // 所以这里要先把留白减掉，否则窗口一撑高猫的眼睛就跟着往下偏。
        //
        // （`?? 0` 是为了跟以前一样：没有本地坐标的后端（Linux）给的是 null，
        //   原来直接传进去也是按 0 算的。）
        if (cat.setPointer) cat.setPointer(localX, (localY ?? 0) - headroomPx);
        // 把**屏幕坐标**也传下去：cat.js 要靠它做抖动过滤
        // （小于 3px 的移动不算「光标在动」，否则降频会被桌面微震打断）。
        cat.mouseMoved(x, y);
        return;
      }
      if (!button) return;
      if (type === 'mousedown') {
        stopDemo();
        buttons.add(button);
        scheduleButtonRelease();
      } else if (type === 'mouseup') {
        clearTimeout(mouseReleaseTimer);
        buttons.delete(button);
      } else {
        return;
      }
      push();
    });
  }

  addEventListener('pointerup', () => {
    buttons.clear();
    push();
  });

  // 桌宠窗口里，点击下方桌面区（键盘/鼠标所在区域）模拟按住鼠标；
  // 按在猫咪本体或桌面道具（键盘/鼠标）上则是拖动整扇窗口。
  stage.addEventListener('pointerdown', e => {
    if (e.pointerType !== 'mouse' || e.button !== 0) return;
    stopDemo();
    const rect = stage.getBoundingClientRect();
    const ny = (e.clientY - rect.top) / rect.height;
    const dragHit = onDragArea(e.clientX, e.clientY);
    // 开着 debug 时把命中判定记下来 —— 「点了猫却拖不动」这类问题，
    // 看这一行就知道是命中判定失败还是别的地方断了。
    if (api.debug) api.debug('pointerdown at ' + Math.round(e.clientX) + ',' + Math.round(e.clientY) +
      ' dragHit=' + dragHit + ' canDrag=' + canDrag());
    if (canDrag() && dragHit) {
      mouseStillDown = true;
      startDrag(e);
      return;
    }
    if (ny > 0.68) {
      buttons.add('left');
      push();
    }
  });

  // 配置更新时重新决定是否自动演示。
  api.onConfig(next => {
    if (!next.secretMode) exitSecret();
    if (next.autoDemo && !reduceMotion && !demoOn) {
      // 保密模式下不能启动演示 —— 演示会往小键盘上打字
      if (secretActive) return;
      demoOn = true;
      step = 0;
      demoTimer = setTimeout(autoType, 300);
    } else if (!next.autoDemo) {
      stopDemo();
    }
  });

  // ---------- 拖动 ----------
  // 只要在猫咪本体（或它脚下的键盘/鼠标）上按住鼠标左键就能拖动整扇窗口，
  // 不需要再去找一个拖动手柄。设置里的「允许拖动」关掉后，拖动入口完全关闭。
  const canDrag = () => !!config.allowDrag;
  // cat.js 的 hitCat / hitProps 接收的是 canvas 视口坐标，所以要减去 canvas 自身的偏移。
  const hitAt = (x, y) => {
    if (!cat) return null;
    const canvas = stage.querySelector('canvas');
    if (!canvas) return null;
    const rect = canvas.getBoundingClientRect();
    if (!rect.width || !rect.height) return null;
    const cx = x - rect.left, cy = y - rect.top;
    if (cat.hitCat && cat.hitCat(cx, cy)) return 'cat';
    if (cat.hitProps && cat.hitProps(cx, cy)) return 'props';
    return null;
  };
  // 拖动入口专用的判定：比右键菜单宽松一些。
  // 猫是会动的 —— 呼吸、转头、待机动作都会让轮廓移位，
  // 用户按下鼠标那一瞬间射线常常正好落在轮廓边缘而打空。
  // 一次打空就整次拖不动，而且「打不打得空」取决于猫那一刻的姿势，
  // 表现出来就是「一会能拖一会不能拖」。
  //
  // 所以这里在命中失败时，做**环形全方向探测**：
  //   - 只朝画面中心探一个方向是不够的 —— 猫头左右分两簇，
  //     从右耳朵外侧按下时，往中心探会从两簇之间的空洞穿过去，
  //     而往左探一下就命中了。
  //   - 环形探测覆盖所有方向，无论从哪个角度按都能兜住。
  const onDragArea = (x, y) => {
    if (hitAt(x, y)) return true;
    if (!cat) return false;
    const canvas = stage.querySelector('canvas');
    if (!canvas) return false;
    const rect = canvas.getBoundingClientRect();
    if (!rect.width || !rect.height) return false;
    const cx = x - rect.left, cy = y - rect.top;
    // 半径由小到大，每圈 8 个方向。
    for (const radius of [8, 16, 26, 38, 52]) {
      for (let a = 0; a < 8; a++) {
        const ang = a * Math.PI / 4 + Math.PI / 8;
        const px = cx + Math.cos(ang) * radius;
        const py = cy + Math.sin(ang) * radius;
        if (px < 0 || py < 0 || px > rect.width || py > rect.height) continue;
        if (cat.hitCat && cat.hitCat(px, py)) return true;
        if (cat.hitProps && cat.hitProps(px, py)) return true;
      }
    }
    return false;
  };

  let last = { x: 0, y: 0 };
  // 位移**攒着发**：上一次 `pet_drag` 还没回来，就把这期间的位移并进下一次。
  //
  // 主线程一次只处理一条命令 —— 每条命令要是比鼠标两次上报的间隔还慢，
  // 命令就会在队列里越积越多，表现就是「猫越来越落后于鼠标」。
  // 攒着发的话，队列里永远最多一条，窗口只会少走一两帧，不会越拖越远。
  let pendingDrag = { dx: 0, dy: 0 };
  let dragBusy = false;
  function flushDrag(force: boolean) {
    if (!pendingDrag.dx && !pendingDrag.dy) return;
    if (dragBusy && !force) return;
    const { dx, dy } = pendingDrag;
    pendingDrag = { dx: 0, dy: 0 };
    dragBusy = true;
    const done = () => {
      dragBusy = false;
      if (dragging) flushDrag(false);
    };
    try {
      Promise.resolve(api.drag(dx, dy)).then(done, done);
    } catch (_) {
      done();
    }
  }
  function startDrag(e) {
    dragging = true;
    last = { x: e.screenX, y: e.screenY };
    pendingDrag = { dx: 0, dy: 0 };
    document.body.style.cursor = 'grabbing';
    // 立刻告诉主进程「正在拖动」—— 期间它不能抢焦点，
    // 否则 blur 事件会反过来把这次拖动中断掉。
    if (api.setDragging) api.setDragging(true);
    // 也要告诉小猫自己：拖动期间鼠标一直在动，
    // 猫不该把「鼠标在动」当成「猫在追鼠标」——
    // 那样它会朝镜头前倾、扭头去追光标，画面上就是「一边拖一边越变越大」。
    if (cat && cat.setDragging) cat.setDragging(true);
    try { stage.setPointerCapture(e.pointerId); } catch (_) { /* 某些环境不支持捕获，忽略 */ }
  }
  function endDrag() {
    mouseStillDown = false;
    if (!dragging) return;
    dragging = false;
    document.body.style.cursor = '';
    // 松手前把攒着的最后一段位移发出去（不等上一条回来）——
    // 命令是按顺序处理的，所以 `setDragging(false)` 看到的一定是最终位置。
    flushDrag(true);
    if (api.setDragging) api.setDragging(false);
    if (cat && cat.setDragging) cat.setDragging(false);
  }
  stage.addEventListener('pointermove', e => {
    if (!dragging) return;
    const dx = e.screenX - last.x, dy = e.screenY - last.y;
    if (!dx && !dy) return;
    pendingDrag.dx += dx;
    pendingDrag.dy += dy;
    flushDrag(false);
    last = { x: e.screenX, y: e.screenY };
  });
  stage.addEventListener('pointerup', endDrag);
  stage.addEventListener('pointercancel', endDrag);
  // 窗口失去焦点时结束拖动 —— 但拖动本身可能让焦点短暂丢失
  // （比如点着猫身拖到窗口边界外、或主进程抢回焦点）。
  // 只要还在按住鼠标，就不该中断：pointerup 才是拖动的真正终点。
  addEventListener('blur', () => { setTimeout(() => { if (!mouseStillDown) endDrag(); }, 0); });

  // ---------- 鼠标穿透：按物体裁决 ----------
  // 透明处要**真正穿透** —— 只有猫、键盘、鼠标、气泡这些「看得见的东西」接鼠标，
  // 空白处的点击落到下面的窗口上。拖动和右键菜单也只在这几样东西上触发。
  //
  // 裁决分两半：
  //   · 渲染进程（这里）负责「光标下面有没有东西」—— 得做射线命中，只有我们知道；
  //   · 主进程负责「现在穿不穿透」—— 窗口穿透时它照样拿得到光标位置
  //     （见 main.rs 里那条 60Hz 光标线程），而且 set_ignore_cursor_events 只有它能调。
  // 这里只在**结果变了**的时候上报一次，光标停着不动就没有任何 IPC。
  //
  // ⚠️ 窗口穿透时收不到自己的 pointermove，所以光标位置有两条来路：
  //   ① 主进程推的 `pet:cursor`（窗口正穿透、光标在窗口里时每 ~33ms 一条，窗口内的本地坐标）；
  //   ② 窗口自己的 pointermove / pointerdown / pointerup（没穿透时）。
  // 两条都要用 —— 只用 ① 的话，窗口一旦变成「不穿透」就再也没人告诉它光标在哪了。
  let thoughtEl: HTMLDivElement | null = null;
  const HIT_RADIUS = 10;          // 缓冲圈半径（像素）：猫的轮廓在呼吸 / 转头，边缘会抖
  let hitOn: boolean | null = null;
  let hitCursor: { x: number; y: number } | null = null;

  // 光标下有没有东西：猫 / 键盘 / 鼠标 / 气泡。
  // 气泡是 DOM 元素（不在 three 的场景里），所以单独拿它们的矩形比一下。
  function onObject(clientX: number, clientY: number): boolean {
    const inRect = (el: Element) => {
      const r = el.getBoundingClientRect();
      return r.width > 0 && r.height > 0 && clientX >= r.left && clientX <= r.right
        && clientY >= r.top && clientY <= r.bottom;
    };
    const host = document.getElementById('agentBubbles');
    if (host) for (const el of Array.from(host.children)) if (inRect(el)) return true;
    if (thoughtEl && !thoughtEl.hidden) {
      for (const el of Array.from(thoughtEl.children)) if (inRect(el)) return true;
    }
    const canvas = stage.querySelector('canvas');
    if (!canvas) return false;
    const r = canvas.getBoundingClientRect();
    if (!r.width || !r.height) return false;
    // 轻量命中：正中心一次 + 一圈 8 个方向（hitTest 那套 32 方向的大范围探测太贵，
    // 而这个每 33~100ms 就要跑一次）。
    // ⚠️ cat.hitNear 收的是**视口坐标**（它自己会减掉画布的矩形），别在这儿再减一次。
    if (cat.hitNear) return cat.hitNear(clientX, clientY, HIT_RADIUS);
    return !!hitAt(clientX, clientY);
  }

  function probeHit() {
    if (!hitCursor) return;
    const on = onObject(hitCursor.x, hitCursor.y);
    if (on === hitOn) return;
    hitOn = on;
    if (api.setHit) api.setHit(on);
  }

  if (api.onCursor) {
    api.onCursor(({ x, y }) => {
      if (dragging) return;
      hitCursor = { x, y };
      probeHit();
    });
  }
  // 窗口自己的事件：没穿透时它们才是最新的光标位置。
  // 拖动期间不测 —— 主进程在拖动时强制不穿透，测了也没用。
  const remember = (e: PointerEvent) => {
    if (dragging) return;
    hitCursor = { x: e.clientX, y: e.clientY };
    probeHit();
  };
  addEventListener('pointermove', remember);
  addEventListener('pointerdown', remember);
  addEventListener('pointerup', remember);

  // 每 100ms 用最后已知的光标位置重测一次。
  //   · 命中要**续期**：光标停在猫身上不动时没有任何事件，不续期的话主进程那边
  //     500ms 后会以为光标已经走了，窗口闪回穿透；
  //   · 顺带跟上变化：气泡冒出来 / 消失了、猫的姿势变了、光标其实早就移开了
  //     （窗口不穿透时收不到 pointerleave）—— 都靠这一下补上。
  setInterval(() => {
    if (dragging || !hitCursor) return;
    const on = onObject(hitCursor.x, hitCursor.y);
    if (on !== hitOn) {
      hitOn = on;
      if (api.setHit) api.setHit(on);
    } else if (on && api.setHit) {
      api.setHit(true);
    }
  }, 100);

  // ---------- 漫画式思考气泡 ----------
  // 「思考中」时脑袋右上方冒出一串由小变大的白泡 + 一朵大云 —— 漫画里想事情的样子。
  // DOM 元素（不进 three 的场景），样式在 assets/agent-bubble-core.css 的 `.thought`。
  // 每帧把猫头重新投影一次，气泡跟着头走（猫会呼吸、转头、歪头）。
  thoughtEl = document.createElement('div');
  thoughtEl.className = 'thought';
  thoughtEl.hidden = true;
  thoughtEl.setAttribute('aria-hidden', 'true');
  // 三个圆（由小到大）+ 一朵云。云是「深色大一圈 + 白色」两层圆叠出来的描边。
  const cloud = (r: number) => [[20, 30, 11.5], [34, 18, 13.5], [50, 26, 12.5], [36, 32, 11.5], [58, 34, 7.5], [14, 36, 6.5]]
    .map(([cx, cy, rr]) => `<circle cx="${cx}" cy="${cy}" r="${(rr + r).toFixed(1)}"/>`).join('');
  thoughtEl.innerHTML = '<i></i><i></i><i></i><b><svg class="thought-cloud" viewBox="0 0 72 46">'
    + `<g class="o">${cloud(2.5)}</g><g class="f">${cloud(0)}</g></svg></b>`;
  // 插在最前面：气泡栈（#agentBubbles）盖在它上面。
  stage.insertBefore(thoughtEl, stage.firstChild);
  let thoughtShown = false;
  function trackThought() {
    // 用户接管操作时气泡保留（跟头顶那串状态气泡一致）；保密模式必须藏起来。
    const want = agentState === 'thinking' && !secretActive;
    if (want !== thoughtShown) {
      thoughtShown = want;
      if (thoughtEl) thoughtEl.hidden = !want;
    }
    if (want && thoughtEl && cat.headScreenBox) {
      const box = cat.headScreenBox();
      const canvas = stage.querySelector('canvas');
      if (box && canvas) {
        const cr = canvas.getBoundingClientRect(), sr = stage.getBoundingClientRect();
        const s = Number(config.scale) || 1;
        // 锚点：脑袋右侧边缘往外一点、耳朵和脸蛋之间的高度。
        // 小圆从这儿斜着往右上冒（见 agent-bubble-core.css 的 .thought）——
        // 不能从头顶往上冒：那儿是状态气泡栈，小圆会被它盖住。
        const x = (cr.left - sr.left) + box.right + 5 * s;
        const y = (cr.top - sr.top) + box.top + (box.bottom - box.top) * 0.45;
        // 云朵从锚点往上 58px、往右 142px —— 夹一下，别让它飘到窗口外面去
        //（猫转头 / 伸懒腰时脑袋会挪）。
        const maxX = Math.max(0, sr.width - 146 * s);
        thoughtEl.style.transform = `translate(${Math.min(maxX, Math.max(0, x)).toFixed(1)}px, ${Math.max(60 * s, y).toFixed(1)}px)`;
      }
    }
    requestAnimationFrame(trackThought);
  }
  requestAnimationFrame(trackThought);

  // ---------- 右键菜单 ----------
  // 在猫身或键盘/鼠标范围内点右键，弹出跟任务栏托盘一样的菜单。
  stage.addEventListener('contextmenu', e => {
    e.preventDefault();
    e.stopPropagation();
    // ⚠️ 这条路径之前**完全没有日志** —— 排查「右键没反应」时
    //   根本看不出 DOM 事件有没有到渲染进程。现在记一笔。
    if (api.debug) {
      api.debug('contextmenu at ' + Math.round(e.clientX) + ',' + Math.round(e.clientY) +
        ' hit=' + onDragArea(e.clientX, e.clientY));
    }
    if (!onDragArea(e.clientX, e.clientY)) return;
    api.showContextMenu(e.screenX, e.screenY);
  });

  // ---------- 耳机监听与耳机飘歌词 ----------
  (() => {
    let hpState: HeadphoneState = (api.getHeadphoneState && api.getHeadphoneState()) || {
      connected: false, deviceName: '', audioActive: false, playing: false, title: '', artist: '', position: 0, lyrics: ''
    };
    let syncedAt = Date.now();
    const lyricCache = new Map<string, { synced: Array<{ time: number; text: string }>; plain: string[] } | null>();
    let lastTrackKey = '';
    let lastLyricKey = '';
    let lastPlainAt = 0;
    let lastNoteAt = 0;
    let charActiveUntil = 0;
    let plainIdx = 0;
    let noteSide = 1;
    let noteTimer = 0;
    let lyricTimer = 0;
    let charTimers: Array<ReturnType<typeof setTimeout>> = [];
    const CHAR_COLORS = ['#ff6b7a', '#ffb703', '#5bc0eb', '#a3e635', '#f472b6'];
    let colorIdx = 0;

    function clearCharQueue() {
      for (const id of charTimers) clearTimeout(id);
      charTimers = [];
    }

    function cleanTrackTitle(title) {
      return String(title || '')
        .replace(/[\(\[（【]\s*(live|现场|feat\.?[^)\]）】]*|remaster[^)\]）】]*|remix[^)\]）】]*|acoustic|ver\.?[^)\]）】]*|版)\s*[\)\]）】]/gi, '')
        .replace(/\s*[-–—]\s*(live|remaster.*|acoustic.*)$/i, '')
        .trim() || String(title || '').trim();
    }

    function parseLrc(raw: string) {
      const synced: Array<{ time: number; text: string }> = [];
      const plain: string[] = [];
      for (const line of String(raw || '').split(/\r?\n/)) {
        const m = line.match(/^\s*\[(\d{1,2}):(\d{2})(?:[.:](\d{1,3}))?\]\s*(.*)$/);
        if (m) {
          const ms = m[3] ? Number(m[3].padEnd(3, '0')) : 0;
          const time = Number(m[1]) * 60 + Number(m[2]) + ms / 1000;
          const text = m[4].trim();
          if (text && !/^(作词|作曲|编曲|制作人|录音|混音|母带|和声|吉他|贝斯|鼓|弦乐|词|曲)\s*[:：]/.test(text)) {
            synced.push({ time, text });
          }
        } else {
          const t = line.trim();
          if (t) plain.push(t);
        }
      }
      synced.sort((a, b) => a.time - b.time);
      return { synced, plain };
    }

    function pickBestSearchHit(list: any) {
      if (!Array.isArray(list) || !list.length) return null;
      const withSynced = list.find(it => it && it.syncedLyrics);
      if (withSynced) return withSynced;
      return list.find(it => it && it.plainLyrics) || null;
    }

    async function ensureLyrics(title: string, artist?: string) {
      if (!title) return null;
      const key = `${title}\0${artist || ''}`;
      if (lyricCache.has(key)) return lyricCache.get(key);
      lyricCache.set(key, null);

      const cleanTitle = cleanTrackTitle(title);
      const attempts = [
        async () => {
          const q = `track_name=${encodeURIComponent(title)}` +
            (artist ? `&artist_name=${encodeURIComponent(artist)}` : '');
          const res = await fetch(`https://lrclib.net/api/get?${q}`);
          return res.ok ? await res.json() : null;
        },
        async () => {
          const q = `track_name=${encodeURIComponent(cleanTitle)}` +
            (artist ? `&artist_name=${encodeURIComponent(artist)}` : '');
          const res = await fetch(`https://lrclib.net/api/search?${q}`);
          return res.ok ? pickBestSearchHit(await res.json()) : null;
        },
        async () => {
          const q = encodeURIComponent(`${cleanTitle} ${artist || ''}`.trim());
          const res = await fetch(`https://lrclib.net/api/search?q=${q}`);
          return res.ok ? pickBestSearchHit(await res.json()) : null;
        }
      ];

      for (const run of attempts) {
        try {
          const data = await run();
          if (!data) continue;
          const parsed = parseLrc(data.syncedLyrics || data.plainLyrics || '');
          if (parsed.synced.length || parsed.plain.length) {
            lyricCache.set(key, parsed);
            lastLyricKey = '';
            return parsed;
          }
        } catch (_) { /* 尝试下一种匹配方式 */ }
      }
      return null;
    }

    function currentPlayPos() {
      const base = Number(hpState.position) || 0;
      const elapsed = hpState.playing ? Math.max(0, (Date.now() - syncedAt) / 1000) : 0;
      return base + elapsed;
    }

    function activeLyricsSource() {
      if (hpState.lyrics) {
        const parsed = parseLrc(hpState.lyrics);
        if (parsed.synced.length || parsed.plain.length) return parsed;
      }
      const key = `${hpState.title}\0${hpState.artist || ''}`;
      return lyricCache.get(key) || null;
    }

    function spawnFloat(className: string, text: string, side: number) {
      if (!cat.headphonePos || reduceMotion) return;
      const pos = cat.headphonePos(side);
      const el = document.createElement('div');
      el.className = className;
      el.textContent = text;
      const stageW = stage.clientWidth || 420;
      const jitterX = (Math.random() - 0.5) * 10;
      const x = Math.max(24, Math.min(stageW - 24, Math.round(pos.x + jitterX)));
      const y = Math.max(44, Math.round(pos.y - 4));
      el.style.left = `${x}px`;
      el.style.top = `${y}px`;
      el.style.setProperty('--dx', `${side * (12 + Math.round(Math.random() * 14)) * (Number(config.scale) || 1)}px`);
      if (className === 'lyric-char') {
        el.style.setProperty('--c', CHAR_COLORS[colorIdx++ % CHAR_COLORS.length]);
        const r = Math.round((Math.random() - 0.5) * 16);
        el.style.setProperty('--r0', `${r - 8}deg`);
        el.style.setProperty('--r1', `${r + 5}deg`);
        el.style.setProperty('--r2', `${r - 3}deg`);
      }
      stage.appendChild(el);
      setTimeout(() => el.remove(), className === 'note-float' ? 2150 : 2350);
    }

    function emitLyricChars(line: string, durationSec: number) {
      clearCharQueue();
      const chars = [...String(line || '')].filter(ch => !/[\s,，。！？、.!?;；:："'()（）\[\]【】~～\-—·]/.test(ch));
      if (!chars.length) return;
      const totalMs = Math.max(1200, Math.min(6000, (durationSec || 3.2) * 1000 * 0.85));
      const stepMs = Math.max(170, Math.min(440, Math.round(totalMs / chars.length)));
      charActiveUntil = Date.now() + chars.length * stepMs + 500;
      chars.forEach((ch, i) => {
        const id = setTimeout(() => {
          if (!hpState.connected || !hpState.playing || config.headphoneMode === false) return;
          noteSide = -noteSide;
          spawnFloat('lyric-char', ch, noteSide);
        }, i * stepMs);
        charTimers.push(id);
      });
    }

    function maybeEmitNote(now) {
      if (now < charActiveUntil || now - lastNoteAt < 1050) return;
      lastNoteAt = now;
      const notes = ['♪', '♫', '♬'];
      noteSide = -noteSide;
      spawnFloat('note-float', notes[Math.floor(Math.random() * notes.length)], noteSide);
    }

    function tickLyrics() {
      if (!hpState.connected || !hpState.playing || config.headphoneMode === false) return;
      const src = activeLyricsSource();
      const now = Date.now();
      if (src && src.synced.length) {
        const pos = currentPlayPos();
        let idx = -1;
        for (let i = 0; i < src.synced.length; i++) {
          if (src.synced[i].time <= pos + 0.35) idx = i;
          else break;
        }
        if (idx >= 0) {
          const item = src.synced[idx];
          const key = `s:${idx}:${item.text}`;
          if (key !== lastLyricKey) {
            lastLyricKey = key;
            const nextTime = idx + 1 < src.synced.length ? src.synced[idx + 1].time : item.time + 3.5;
            const dur = Math.max(1.4, Math.min(6.0, nextTime - item.time));
            emitLyricChars(item.text, dur);
          } else {
            // 间奏/尾奏等当前句已飘完、下一句未到时飘音符
            maybeEmitNote(now);
          }
          return;
        }
        // 前奏（第一句歌词还没到）时飘音符
        maybeEmitNote(now);
        return;
      }
      // 有纯文本歌词时逐句冒字
      if (src && src.plain.length) {
        if (now - lastPlainAt < 3400) return;
        lastPlainAt = now;
        const text = src.plain[plainIdx % src.plain.length];
        plainIdx++;
        if (text) emitLyricChars(text, 3.2);
        return;
      }
      // 没歌词（纯音乐 / 查不到歌词）时飘音符
      maybeEmitNote(now);
    }

    function refreshHeadphones() {
      const enabled = config.headphoneMode !== false;
      const notesOn = config.floatNotes !== false;
      // 戴不戴耳机：只看「耳机模式开着」+「真的插了耳机」。
      const worn = !!(enabled && hpState.connected);
      // 机器在不在出声：放音乐 / 看视频 / 网页有声音都算。
      const audible = !!(hpState.playing || hpState.audioActive);
      // 飘歌词：戴着耳机 + 在放。歌词要走 now-playing 的时间轴，要求高一点。
      const lyricMode = !!(worn && hpState.playing);
      // 飘音符：机器在出声 + 开关开着；正在飘歌词的时候不抢。
      // ⚠️ 这里**不要求插耳机** —— 没插耳机时小猫照样飘音符，只是不戴耳机。
      const noteMode = !!(notesOn && audible && !lyricMode);
      if (cat.setHeadphones) cat.setHeadphones(worn, worn && audible);

      // 有声音就飘音符（没插耳机也在内）。
      if (noteMode && !noteTimer) {
        noteTimer = setInterval(() => {
          const notes = ['♪', '♫', '♬'];
          noteSide = -noteSide;
          spawnFloat('note-float', notes[Math.floor(Math.random() * notes.length)], noteSide);
        }, 1100);
      } else if (!noteMode && noteTimer) {
        clearInterval(noteTimer);
        noteTimer = 0;
      }

      if (lyricMode && !lyricTimer) {
        tickLyrics();
        lyricTimer = setInterval(tickLyrics, 250);
      } else if (!lyricMode && lyricTimer) {
        clearInterval(lyricTimer);
        lyricTimer = 0;
        clearCharQueue();
      }
    }

    function onHeadphoneUpdate(next: HeadphoneState) {
      if (!next) return;
      const trackKey = `${next.title || ''}\0${next.artist || ''}`;
      syncedAt = Date.now();
      if (trackKey !== lastTrackKey) {
        lastTrackKey = trackKey;
        lastLyricKey = '';
        lastPlainAt = 0;
        plainIdx = 0;
        if (next.title && !next.lyrics) ensureLyrics(next.title, next.artist);
      }
      hpState = next;
      refreshHeadphones();
    }

    if (api.onHeadphoneState) api.onHeadphoneState(onHeadphoneUpdate);
    api.onConfig(next => {
      config = { ...config, ...next };
      refreshHeadphones();
    });
    if (hpState.title && !hpState.lyrics) ensureLyrics(hpState.title, hpState.artist);
    refreshHeadphones();
  })();
})();
