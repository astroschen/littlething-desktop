// 桌宠渲染进程：只保留小猫本体、透明背景、输入跟随、鼠标穿透、拖动和右键菜单。
(() => {
  const stage = document.getElementById('stage');
  const api = window.petAPI;
  if (!stage || !api || !window.createCat) return;

  const DEFAULT = {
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
    floatNotes: true
  };
  let config = { ...DEFAULT, ...(api.getConfig() || {}) };

  let cat = null;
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
  try {
    cat = window.createCat(stage, {
      coat: config.coat,
      sleepMinutes: config.sleepMinutes
    });
  } catch (err) {
    console.error('桌宠启动失败：', err);
    return;
  }
  if (!cat) return;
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
  function wearUserSkin(skinId) {
    if (!skinId || !api.getSkin) return false;
    let skin = null;
    try { skin = api.getSkin(); } catch (_) { skin = null; }
    if (!skin || !skin.id) return false;
    if (!cat.wearSkin) return false;
    try { cat.wearSkin(skin); } catch (err) {
      console.error('穿上自定义皮肤失败：', err);
      return false;
    }
    return true;
  }

  function applyConfig(next) {
    config = { ...DEFAULT, ...next };
    const en = config.language === 'en';
    document.documentElement.lang = en ? 'en' : 'zh-CN';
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
      mouseJitterAmount: config.mouseJitterAmount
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
    stage.style.setProperty('--scene-scale', String(Number(config.scale) || 1));
  }
  applyConfig(config);
  api.onConfig(applyConfig);

  // ---------- 输入跟随 ----------
  const held = new Set();
  const heldAt = new Map();
  const buttons = new Set();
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
        if (cat.setPointer) cat.setPointer(localX, localY);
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
  function startDrag(e) {
    dragging = true;
    last = { x: e.screenX, y: e.screenY };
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
    if (api.setDragging) api.setDragging(false);
    if (cat && cat.setDragging) cat.setDragging(false);
  }
  stage.addEventListener('pointermove', e => {
    if (!dragging) return;
    const dx = e.screenX - last.x, dy = e.screenY - last.y;
    if (!dx && !dy) return;
    api.drag(dx, dy);
    last = { x: e.screenX, y: e.screenY };
  });
  stage.addEventListener('pointerup', endDrag);
  stage.addEventListener('pointercancel', endDrag);
  // 窗口失去焦点时结束拖动 —— 但拖动本身可能让焦点短暂丢失
  // （比如点着猫身拖到窗口边界外、或主进程抢回焦点）。
  // 只要还在按住鼠标，就不该中断：pointerup 才是拖动的真正终点。
  addEventListener('blur', () => { setTimeout(() => { if (!mouseStillDown) endDrag(); }, 0); });

  // ---------- 鼠标穿透 ----------
  // 透明窗口默认让鼠标事件穿透到桌面，只有指针在窗口范围内时才接收点击。
  //
  // ★ 这里原本有个死锁，是「点不动猫 / 一会能拖一会不能拖」的根本原因：
  //   穿透状态是靠 document 的 mousemove 来切换的 —— 判断指针是否落在窗口内，
  //   在内就关掉穿透。可是窗口一旦开启穿透，就再也收不到自己的 mousemove，
  //   于是：穿透 → 收不到 mousemove → 无法判断 → 永远穿透。
  // 表现就是「鼠标移到猫身上完全没反应，怎么点都点不动」。
  //
  // 现在穿透的裁决权交给主进程：
  // 主进程用 screen.getCursorScreenPoint() 直接问操作系统要光标位置，
  // 再结合窗口 bounds 判断指针在不在窗口内 —— 完全不依赖窗口是否接收事件。
  // 渲染进程这边不再自己裁决，避免和主进程的状态打架。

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
    let hpState = (api.getHeadphoneState && api.getHeadphoneState()) || {
      connected: false, audioActive: false, playing: false, title: '', artist: '', position: 0, lyrics: ''
    };
    let syncedAt = Date.now();
    const lyricCache = new Map(); // key -> { synced: [{time, text}], plain: [text] } | null
    let lastTrackKey = '';
    let lastLyricKey = '';
    let lastPlainAt = 0;
    let lastNoteAt = 0;
    let charActiveUntil = 0;
    let plainIdx = 0;
    let noteSide = 1;
    let noteTimer = 0;
    let lyricTimer = 0;
    let charTimers = [];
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

    function parseLrc(raw) {
      const synced = [];
      const plain = [];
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

    function pickBestSearchHit(list) {
      if (!Array.isArray(list) || !list.length) return null;
      const withSynced = list.find(it => it && it.syncedLyrics);
      if (withSynced) return withSynced;
      return list.find(it => it && it.plainLyrics) || null;
    }

    async function ensureLyrics(title, artist) {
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

    function spawnFloat(className, text, side) {
      if (!cat || !cat.headphonePos || reduceMotion) return;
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

    function emitLyricChars(line, durationSec) {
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

    function onHeadphoneUpdate(next) {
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
