// ---------------------------------------------------------------------------
// editor-v2.js — 结构改造版编辑器（样例）
//
// 这个文件是「结构」的实验稿：**布局骨架**在所有主题之间是共用的，
// 主题（精修 / 液态玻璃 / 卡通涂鸦 / 极简工作台）只换 CSS，不换结构。
//
// 相比原版（skin-editor.js）改了什么：
//
// 1. 顶栏只留高频操作：名字、保存/取消。低频的「纹理精度」挪进设置区。
// 2. 实时预览提到**第一屏最显眼的位置**，窄屏时不再被挤到最后。
// 3. 工具图标从 Unicode 字符换成**内联 SVG** —— `✎ ▨ ⌫` 在不同系统上
//    渲染不一致（`⌫` 还会显示成退格键），SVG 是跨平台一致的。
// 4. 体型参数按部位**分组折叠**（头/眼/耳/身/腿/尾），默认只展开最常改的
//    「整体」组。20 个滑杆平铺一屏是旧版最大的信息密度问题。
// 5. 颜料槽位加**缩略图**，不用靠记忆文字找部位。
// 6. 删除按钮改为二次确认态，不再裸放红色。
// 7. 加未保存提示（dirty 状态终于有反馈了）。
// 8. 键盘可达：Tab 顺序、Esc 取消、Cmd/Ctrl+S 保存。
// ---------------------------------------------------------------------------

import { createSkins } from './skins';
import { createCat, type CatApi } from './cat';

/** 皮肤编辑器（面板本身）跟宿主之间约好的回调和数据。 */
export interface SkinEditorOptions {
  /** 保存。返回 false = 宿主没存成（编辑器会提示，别把界面当成功）。 */
  onSave?: (skin: any) => boolean | void;
  onDelete?: ((skin: any) => void) | null;
  /** 「保存并穿上」成功 = 'saved' + 皮肤；点取消 = 'cancel'。 */
  onDone?: ((status: 'saved' | 'cancel', skin?: any) => void) | null;
  /** 宿主管持久化的界面风格（`glass` / `doodle`）。 */
  onUiTheme?: (id: string) => void;
  /** 用户自己的皮肤列表。 */
  skins?: any[];
  uiTheme?: string;
}

export function createSkinEditor(host: HTMLElement, options: SkinEditorOptions = {}) {
  const skins = createSkins();
  const el = <K extends keyof HTMLElementTagNameMap>(tag: K, cls?: string | null, text?: string | null): HTMLElementTagNameMap[K] => {
    const n = document.createElement(tag);
    if (cls) n.className = cls;
    if (text != null) n.textContent = text;
    return n;
  };

  // 图标：内联 SVG。
  //
  // 为什么不用 Unicode 字符（✎ ▨ ⌫）：
  // 这些字符在不同系统/字体下渲染差别很大 —— `⌫` 在很多机器上显示成
  // 「退格键」而不是橡皮擦，`▨` 可能变成一个豆腐块。SVG 永远长一样。
  const ICON = {
    brush: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 19l7-7 3 3-7 7-3-3z"/><path d="M18 13l-1.5-7.5L2 2l3.5 14.5L13 18l5-5z"/><path d="M2 2l7.586 7.586"/><circle cx="11" cy="11" r="2"/></svg>',
    fill: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M19 11l-8-8-8 8 8 8 8-8z"/><path d="M5 10h10"/><path d="M14 4l6 6"/></svg>',
    erase: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M20 20H8.5L3 14.5a2 2 0 010-2.8l7.7-7.7a2 2 0 012.8 0l7 7a2 2 0 010 2.8L13 20"/><path d="M6 12l6 6"/></svg>',
    undo: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 7v6h6"/><path d="M3.5 13a9 9 0 102.1-6.4L3 9"/></svg>',
    trash: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 6h18"/><path d="M8 6V4a1 1 0 011-1h6a1 1 0 011 1v2"/><path d="M19 6l-1 14a2 2 0 01-2 2H8a2 2 0 01-2-2L5 6"/></svg>',
    check: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round"><path d="M20 6L9 17l-5-5"/></svg>',
    chevron: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round"><path d="M6 9l6 6 6-6"/></svg>',
    reset: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 12a9 9 0 109-9"/><path d="M3 3v6h6"/></svg>',
    // 界面风格切换用的两个图标。
    //
    // 玻璃：一个圆角方块 + 一道高光弧 —— 说的是「半透明、有反射」。
    // 涂鸦：一支笔 + 一道波浪 —— 说的是「手绘、不规整」。
    // 都画得「实」一点，不要太抽象 —— 这两个图标本身就在预告风格。
    glass: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4" width="18" height="16" rx="4"/><path d="M6.5 15.5c2.6-1.2 4.2-4.2 7-5.5"/><path d="M7 7.5h5"/></svg>',
    doodle: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M3 17c2.2-3.4 4.4 1.8 6.6-1.2S12 20 14.2 15.6 18.6 12 21 9.4"/><path d="M14.5 3.6l5.9 5.9-8.2 8.2-5.9-5.9z"/></svg>',
  };
  const icon = (name: string, cls?: string): HTMLSpanElement => {
    const s = document.createElement('span');
    s.className = cls || 'sk-ico';
    s.innerHTML = ICON[name] || '';
    return s;
  };

  // ---------------------------------------------------------------------------
  // 界面风格（两套视觉语言）
  //
  // 为什么保留两套而不是只留一套：
  //   用户的需求是「我可能会选择 B 和 C」—— 两套的气质差别很大
  //   （玻璃精致现代 / 涂鸦有个性年轻），不同用户、不同心情会挑不同的。
  //   既然结构完全相同，两套并存零成本 —— 只是多一张 CSS 和一个属性值。
  //
  // 关键约束：**切换必须零闪烁**。
  //   如果是两张 <link> 来回 disable/enable，中间会有一次样式重算，
  //   肉眼能看到一下白闪。所以两套视觉合并进一张 editor-themes.css，
  //   用 [data-skin-ui] 属性门控 —— 切换就是改一个属性，浏览器只重算
  //   匹配到的规则，没有加载/卸载。
  //
  // 持久化交给宿主（options.uiTheme / options.onUiTheme）：
  //   编辑器自己不碰存储 —— 网页版是 localStorage，桌面版是配置文件，
  //   两边机制不同，编辑器不该知道。宿主读出来传进来，切换时回调出去。
  // ---------------------------------------------------------------------------
  const UI_THEMES = [
    { id: 'glass',  title: '液态玻璃风格', icon: 'glass' },
    { id: 'doodle', title: '卡通涂鸦风格', icon: 'doodle' },
  ];
  const DEFAULT_UI_THEME = 'glass';

  const COLORS = [
    { key: 'fur', label: '毛色', hint: '身体和头的基本颜色' },
    { key: 'patch', label: '斑块', hint: '肚子、脚掌等浅色部分' },
    { key: 'line', label: '描边', hint: '轮廓线和阴影' },
    { key: 'stripe', label: '条纹', hint: '身上的花纹' },
    { key: 'eye', label: '眼睛', hint: '虹膜的颜色' },
    { key: 'inner', label: '耳内', hint: '耳朵内侧' },
    { key: 'tail', label: '尾巴', hint: '尾巴的颜色' },
  ];

  const SLOTS = [
    { key: 'body', label: '身体' },
    { key: 'head', label: '头部' },
    { key: 'FL', label: '左前腿' },
    { key: 'FR', label: '右前腿' },
    { key: 'HL', label: '左后腿' },
    { key: 'HR', label: '右后腿' },
    { key: 'tail', label: '尾巴' },
  ];

  const TOOLS = [
    { key: 'brush', label: '画笔', icon: 'brush' },
    { key: 'fill', label: '填充', icon: 'fill' },
    { key: 'erase', label: '擦除', icon: 'erase' },
  ];

  // 左栏「基础皮肤」列的条目。`mine` = 用户自己的皮肤（而不是内置那 10 款）。
  type BaseChoice = { id: string; label: string; fur: string; mine?: boolean };
  const BASES: BaseChoice[] = [
    { id: '', label: '空白（从零开始）', fur: '#c9ccd2' },
    ...skins.COATS.map(c => ({ id: c.id, label: c.name, fur: c.fur })),
  ];

  // 体型参数的分组。
  //
  // 旧版 20 个滑杆平铺在一个滚动列表里 —— 用户根本不知道哪些是常改的，
  // 滚动条又长，「体型」这一栏几乎没人敢动。分组折叠后默认只露「整体」，
  // 其余按部位收起，想改再展开。
  // 7 个体型分组，**全部默认展开**。
  //
  // ⚠️ 用户明确要求「底部体型这一栏不需要折叠全部展开」。
  // 之前折叠是为了省竖向空间，但现在体型栏横跨整宽、参数又改回单列，
  // 高度本来就会涨 —— 折叠只是多一次点击，换来的是「看不到有哪些参数」。
  // 现在全展开：19 个滑杆一眼扫完，改哪个一目了然。
  const SHAPE_GROUPS = [
    { id: 'overall', label: '整体', keys: ['headSize', 'bodyW', 'bodyH'] },
    { id: 'head', label: '头部', keys: ['headW', 'headH', 'neck', 'neckW'] },
    { id: 'ear', label: '耳朵', keys: ['earSize', 'earSpread'] },
    { id: 'eye', label: '眼睛', keys: ['eyeSize', 'eyeSpread', 'eyeY', 'eyeTilt'] },
    { id: 'body', label: '身体', keys: ['shoulderW', 'whiskY'] },
    { id: 'leg', label: '腿脚', keys: ['legThick', 'legGap', 'footSize'] },
    { id: 'tail', label: '尾巴', keys: ['tailThick'] },
  ];

  // 预览里的那只猫（cat.ts 的 createCat 返回的那一包接口）。
  let cat: CatApi | null = null;
  // 正在编辑的那份皮肤。形状跟 skins.ts 的 normalizeCustom 一致。
  let draft: any = null;
  let slot = 'body';
  let tool = 'brush';
  let brushColor = '#e05a4a';
  let brushSize = 24;
  let painting = false;
  let strokePts: number[][] | null = null;
  let dirty = false;
  let TEX_MAX = 512;

  let onSave = options.onSave || (() => true);
  let onDelete = options.onDelete || null;
  let onDone = options.onDone || null;

  let mySkins: any[] = [];
  if (Array.isArray(options.skins)) mySkins = options.skins.slice();

  // 「底子」有两种：内置的某一款（按 id），或者用户自己的某件皮肤（按整件）。
  // cat.ts 的 editorBegin / editorRebase 认的就是这两种形状。
  type BaseDescriptor = { kind: 'skin'; skin: any } | { kind: 'coat'; id: string };

  function baseDescriptor(id: string): BaseDescriptor | null {
    if (!id) return null;
    const mine = mySkins.find(s => s && s.id === id);
    if (mine) return { kind: 'skin', skin: mine };
    const coat = skins.COATS.find(c => c.id === id);
    if (coat) return { kind: 'coat', id: coat.id };
    return null;
  }

  function baseChoices() {
    const out = BASES.slice();
    for (const s of mySkins) {
      out.push({ id: s.id, label: s.name || s.id, fur: s.fur || '#888888', mine: true });
    }
    return out;
  }

  // ---------------- the panel's structure ----------------

  host.innerHTML = '';
  host.classList.add('sk-editor');

  // ============ 顶栏：只留高频 ============
  const bar = el('div', 'sk-bar');

  const brandBox = el('div', 'sk-brand');
  brandBox.appendChild(el('span', 'sk-brandmark', '✎'));
  const nameWrap = el('div', 'sk-namewrap');
  const nameInput = document.createElement('input');
  nameInput.type = 'text';
  nameInput.className = 'sk-name';
  nameInput.placeholder = '给皮肤起个名字';
  nameInput.maxLength = 40;
  nameWrap.appendChild(nameInput);
  brandBox.appendChild(nameWrap);
  bar.appendChild(brandBox);

  // ---------- 界面风格切换 ----------
  //
  // 位置：**放在品牌标记和皮肤名输入框之间**，而不是顶栏最右边。
  //
  // 为什么不在右边：顶栏右端是「删除 / 取消 / 保存并穿上」，
  //   那是最高频的操作区。把风格切换按钮塞在保存按钮旁边，
  //   两个都是小方钮，误点成本太高 —— 而风格切换是**低频**操作
  //   （一个人可能几个月不换一次）。低频按钮必须离高频按钮远。
  //
  // 为什么不用下拉框：选项只有两个，下拉要多点一次才能切换，
  //   而多一次点击就多一次「懒得换」的阻力。图标直接摊开，一眼看到两套。
  //
  // 切换只改一个属性（data-skin-ui），所以是零闪烁的 —— 视觉语言全在
  // editor-themes.css 里按属性门控，两套共用同一份 DOM。
  const uiSwitch = el('div', 'sk-uiswitch');
  uiSwitch.setAttribute('role', 'group');
  uiSwitch.setAttribute('aria-label', '界面风格');
  const uiBtns: Record<string, HTMLButtonElement> = {};
  for (const def of UI_THEMES) {
    const b = el('button', 'sk-uibtn');
    b.type = 'button';
    b.title = def.title;
    b.setAttribute('aria-label', def.title);
    b.setAttribute('aria-pressed', 'false');
    b.appendChild(icon(def.icon, 'sk-ico'));
    b.addEventListener('click', () => setUiTheme(def.id));
    uiSwitch.appendChild(b);
    uiBtns[def.id] = b;
  }
  // 插进 brandBox 的第 1 位（品牌标记之后、名字输入框之前）
  brandBox.insertBefore(uiSwitch, nameWrap);

  // 纹理精度：低频的全局设置。
  //
  // ⚠️ 它以前在左栏「配色」卡片底部 —— 那是左栏最宝贵的位置，
  // 却塞了一个几乎不改的东西，把整栏撑高了 40px。
  // 现在挪到顶栏：它跟「皮肤名字」「界面风格」一样，是**这次编辑的属性**，
  // 不是「配色」的一部分。
  const resRow = el('div', 'sk-resrow');
  resRow.appendChild(el('span', 'sk-label', '纹理精度'));
  const resSel = document.createElement('select');
  resSel.className = 'sk-res';
  for (const s of [256, 512]) {
    const o = document.createElement('option');
    o.value = String(s);
    o.textContent = s === 256 ? '256（省内存）' : '512（更精细）';
    resSel.appendChild(o);
  }
  resRow.appendChild(resSel);
  brandBox.appendChild(resRow);

  // 未保存指示 —— 旧版 dirty 只是内存里的一个布尔，用户看不到。
  const dirtyDot = el('span', 'sk-dirty', '未保存');
  dirtyDot.hidden = true;
  bar.appendChild(dirtyDot);

  const barBtns = el('div', 'sk-barbtns');
  const btnDelete = el('button', 'sk-btn danger');
  btnDelete.appendChild(icon('trash', 'sk-ico'));
  btnDelete.appendChild(el('span', null, '删除'));
  btnDelete.hidden = true;
  const btnCancel = el('button', 'sk-btn', '取消');
  const btnSave = el('button', 'sk-btn primary');
  btnSave.appendChild(icon('check', 'sk-ico'));
  btnSave.appendChild(el('span', null, '保存并穿上'));
  barBtns.appendChild(btnDelete);
  barBtns.appendChild(btnCancel);
  barBtns.appendChild(btnSave);
  bar.appendChild(barBtns);
  host.appendChild(bar);

  // ---------------------------------------------------------------------------
  // 切换界面风格
  //
  // 只做两件事：改 data-skin-ui 属性、更新按钮的按下态。
  // 视觉本身全在 CSS 里（editor-themes.css 按属性门控），所以这里
  // 不需要碰任何一个样式属性 —— 也就不可能漏掉某个元素。
  // ---------------------------------------------------------------------------
  let uiTheme: string = UI_THEMES.some(t => t.id === options.uiTheme)
    ? options.uiTheme as string
    : DEFAULT_UI_THEME;

  function setUiTheme(id: string, opts?: { silent?: boolean }) {
    if (!UI_THEMES.some(t => t.id === id)) return;
    // ⚠️ opts.silent = 只改外观，不触发持久化。
    //   用途：从「别的窗口广播过来的风格变化」同步时用 ——
    //   那个风格已经被存过盘了（是主进程广播的），再存一遍是白写，
    //   还会引发「广播 → 又广播」的回环。
    const silent = opts && opts.silent;
    uiTheme = id;
    host.setAttribute('data-skin-ui', id);
    for (const k in uiBtns) {
      uiBtns[k].setAttribute('aria-pressed', String(k === id));
    }
    // 交给宿主去持久化 —— 编辑器不碰存储。
    if (!silent && options.onUiTheme) options.onUiTheme(id);
  }

  // 初始风格：宿主传进来的优先，没有就用默认。
  // ⚠️ 必须在 UI 按钮建好之后调 —— setUiTheme 会更新按钮的按下态。
  setUiTheme(uiTheme);

  // ============ 主体：三栏 + 底部体型 ============
  //
  // 布局演进：
  //   v1 三栏     底子+配色+体型 | 预览 | 花纹
  //   v2 两栏     预览(300px) | 属性栏(Tab 切换)
  //   v3 三栏+底  底子+配色 | 预览 | 花纹  /  底部：体型
  //
  // v2 用 Tab 藏内容，看着清爽，但用户明确反馈：**一个屏显示不完整**。
  // Tab 的问题是把「同时需要看到的东西」强行拆开了 —— 选底子时看不到
  // 配色结果，调花纹时看不到体型变化，每切一次 Tab 都要重新建立上下文。
  //
  // v3 回到 v1 的骨架，但按用户建议重排，并做两处关键改进：
  //   1. **去掉 Tab**，四块内容同时在场，一屏看完
  //   2. **体型挪到底部横跨整宽** —— 19 个滑杆在窄栏里永远要滚，
  //      横过来之后两列并排 + 折叠分组，一屏装得下
  //
  // 区块顺序按用户给的优先级：**底子 → 配色 → 花纹 → 体型**。
  // 底子最先（决定画什么）、配色次之（定调）、花纹再次（画细节）、
  // 体型最后（微调比例）。
  const body = el('div', 'sk-body');

  // --- 左栏：底子 + 配色 ---
  const left = el('div', 'sk-col sk-left');

  // --- 中栏：预览 ---
  const mid = el('div', 'sk-col sk-mid');

  // --- 右栏：花纹 ---
  const right = el('div', 'sk-col sk-right');

  // --- 底部：体型（横跨整宽）---
  const shapeSec = el('div', 'sk-col sk-shapebar');

  // 中栏：预览舞台
  //
  // ⚠️ 这里**不套卡片**（不是 .sk-panel）。
  //   预览区是「窗口」，不是「一块内容」—— 套一层卡片会多出两层边框
  //   （卡片边 + 画布边），看起来像画布被框在盒子里。
  //   用户要求「实时预览中间就不需要再用一个容器了」。
  const stageCard = el('div', 'sk-stagecard');
  const stage = el('div', 'sk-stage');
  stageCard.appendChild(stage);
  // 舞台下方的小工具条：视图操作
  const stageTools = el('div', 'sk-stagetools');
  const btnRotate = el('button', 'sk-mini sk-ghost', '转一圈');
  btnRotate.title = '让小猫自动转一圈';
  stageTools.appendChild(btnRotate);
  stageCard.appendChild(stageTools);
  mid.appendChild(stageCard);

  // ---------------------------------------------------------------------------
  // 预览猫：鼠标拖动 → 绕 Y 轴旋转
  //
  // 用户的原话：「小猫能被鼠标拖动按 y 轴旋转，方便用户从多方位看到
  // 自己绘制的纹理」。画完花纹要检查「转到侧面看对不对」，光靠一个
  // 「转一圈」按钮不够 —— 得能停在任意角度。
  //
  // 交互：
  //   按住左键左右拖 → 猫跟着转（1px ≈ 0.012 弧度，转一整圈要拖约 520px）
  //   松手 → 停在那个角度
  //   「转一圈」按钮 → 自动转一圈（原来这个按钮建了但**没绑事件**，
  //     点了没反应 —— 现在接上了）
  //
  // ⚠️ 方向：**往右拖，猫脸就往右转**（像抓住猫的脸往右拽）。
  //   底层转的是相机（S.spin）：相机绕到 +X 侧时，猫脸是朝屏幕左甩的，
  //   所以拖动那里要取负号，把「鼠标往哪走」和「猫脸往哪甩」对上。
  //   之前没取负号 —— 往右拖猫脸反而往左转，像推着转台反方向掰。
  //
  // ⚠️ 必须用 pointer 事件 + setPointerCapture：
  //   鼠标移出舞台后仍然要能拖（不然拖到边缘就「粘住」了）。
  //
  // ⚠️ 拖动阈值 4px：小于这个距离视为「点击」，不转角度。
  //   否则用户只是想在舞台上点一下（虽然现在舞台没有点击功能），
  //   猫就会莫名其妙地转一下。
  const SPIN_PER_PX = 0.012;
  // 「转一圈」按钮要和拖动同方向（猫脸往右甩），所以这里传 -1。
  const SPIN_DIR = -1;
  let spinDragging = false;
  let spinLastX = 0;
  let spinMoved = 0;

  stage.addEventListener('pointerdown', e => {
    if (!cat) return;
    // 只响应左键 —— 右键是「打开菜单」，中键/右键拖动没有意义。
    if (e.button !== 0) return;
    spinDragging = true;
    spinMoved = 0;
    spinLastX = e.clientX;
    try { stage.setPointerCapture(e.pointerId); } catch (_) {}
    e.preventDefault();
  });

  stage.addEventListener('pointermove', e => {
    if (!spinDragging || !cat) return;
    const dx = e.clientX - spinLastX;
    spinLastX = e.clientX;
    spinMoved += Math.abs(dx);
    if (spinMoved < 4) return;      // 抖动不算拖动
    if (cat.spinBy) cat.spinBy(-dx * SPIN_PER_PX);
    e.preventDefault();
  });

  const endSpinDrag = e => {
    if (!spinDragging) return;
    spinDragging = false;
    try {
      if (e && e.pointerId != null && stage.hasPointerCapture && stage.hasPointerCapture(e.pointerId)) {
        stage.releasePointerCapture(e.pointerId);
      }
    } catch (_) {}
  };
  stage.addEventListener('pointerup', endSpinDrag);
  stage.addEventListener('pointercancel', endSpinDrag);

  // 拖动时给个「正在转」的提示，光标也要变 —— 否则用户不知道能拖。
  stage.classList.add('sk-stage-draggable');

  btnRotate.addEventListener('click', () => {
    if (!cat) return;
    if (cat.spinAround) cat.spinAround(SPIN_DIR);
  });

  // ---------- 配色面板 ----------
  const colorList = el('div', 'sk-colors');
  const colorInputs: Record<string, HTMLInputElement> = {};
  for (const c of COLORS) {
    const row = el('label', 'sk-colorrow');
    row.title = c.hint;
    const sw = document.createElement('input');
    sw.type = 'color';
    sw.className = 'sk-swatch';
    sw.value = '#888888';
    row.appendChild(sw);
    row.appendChild(el('span', 'sk-colorname', c.label));
    colorList.appendChild(row);
    colorInputs[c.key] = sw;
    sw.addEventListener('input', () => {
      if (!draft || !cat) return;
      cat.editorSet(c.key, sw.value);
      markDirty();
    });
  }

  // 一行体型滑杆：参数键、滑杆本身、右边的数值。
  type ShapeRow = { key: string; input: HTMLInputElement; val: HTMLSpanElement };

  // ---------- 体型面板 ----------
  const shapePanel = el('div', 'sk-panel');
  // 标题和「全部恢复默认」并排 —— 单独占一行太浪费竖向空间。
  const shapeTop = el('div', 'sk-shapehead');
  shapeTop.appendChild(el('h3', 'sk-h', '体型'));
  const btnResetShape = el('button', 'sk-mini sk-ghost');
  btnResetShape.appendChild(icon('reset', 'sk-ico'));
  btnResetShape.appendChild(el('span', null, '全部恢复默认'));
  shapeTop.appendChild(btnResetShape);
  shapePanel.appendChild(shapeTop);

  const shapeGroups: ShapeRow[][] = [];
  const shapeGroupsWrap = el('div', 'sk-shapegroups');
  // 7 个分组排成 4 列 × 2 行（按用户截图）。
  //
  // ⚠️ 为什么用「每列一个 flex 竖列容器」而不是 grid 的 gridColumn：
  //   grid 的「指定列 + 自动行」放置算法会把光标前推 ——
  //   原本想让它停在第 1 行，结果 body/leg/tail 被甩到第 3、4 行，
  //   整块从 2 行变成 4 行，反而更高（实测 459px，比 auto-placement 还糟）。
  //   正确做法是每列一个 flex 竖列容器，组在列内依次堆叠。
  //
  // 排布（用户截图）：
  //   列1: 整体(3) + 身体(2) = 5
  //   列2: 腿脚(3) + 耳朵(2) = 5
  //   列3: 头部(4) + 尾巴(1) = 5
  //   列4: 眼睛(4)            = 4  ← 最矮的一列
  // 四列高度几乎一致 → 底部一排对齐，第二行只占一列高度。
  const SHAPE_COLS = [
    ['overall', 'body'],
    ['leg', 'ear'],
    ['head', 'tail'],
    ['eye'],
  ];
  const groupById: Record<string, { id: string; label: string; keys: string[] }> = {};
  for (const g of SHAPE_GROUPS) groupById[g.id] = g;

  for (const colIds of SHAPE_COLS) {
    const colEl = el('div', 'sk-shapecol');
    for (const id of colIds) {
      const g = groupById[id];
      if (!g) continue;
      const wrap = el('div', 'sk-shapegroup');
      // 分组名不再是可点击的折叠按钮 —— 全部常开，没有东西可折叠。
      // 但保留一个标题元素，视觉上仍能看出参数属于哪一组。
      const head = el('div', 'sk-shapeghead');
      head.appendChild(el('span', 'sk-shapegname', g.label));
      const bodyEl = el('div', 'sk-shapebody');
      const rows: ShapeRow[] = [];
      for (const key of g.keys) {
        const spec = skins.SHAPE.find(s => s[0] === key);
        if (!spec) continue;
        const row = el('div', 'sk-shaperow');
        const input = document.createElement('input');
        input.type = 'range';
        input.className = 'sk-shapeRange';
        input.min = String(spec[2]);
        input.max = String(spec[3]);
        input.step = '0.01';
        input.setAttribute('aria-label', spec[1]);
        const val = el('span', 'sk-val', '');
        input.addEventListener('input', () => {
          if (!draft || !cat) return;
          cat.editorSet('shape.' + spec[0], +input.value);
          val.textContent = (+input.value).toFixed(2);
          markDirty();
        });
        row.appendChild(el('span', 'sk-shapeLabel', spec[1]));
        row.appendChild(input);
        row.appendChild(val);
        bodyEl.appendChild(row);
        rows.push({ key: spec[0], input, val });
      }
      wrap.appendChild(head);
      wrap.appendChild(bodyEl);
      colEl.appendChild(wrap);
      shapeGroups.push(rows);
    }
    shapeGroupsWrap.appendChild(colEl);
  }
  shapePanel.appendChild(shapeGroupsWrap);

  // ---------- 花纹面板 ----------
  const paintPanel = el('div', 'sk-panel');
  paintPanel.appendChild(el('h3', 'sk-h', '花纹'));

  // 部位槽位 —— 带缩略图
  const slotRow = el('div', 'sk-slotrow');
  const slotBtns: Record<string, HTMLButtonElement> = {};
  for (const s of SLOTS) {
    const b = el('button', 'sk-slot');
    b.type = 'button';
    b.dataset.slot = s.key;
    b.setAttribute('aria-pressed', String(s.key === slot));
    const thumb = el('span', 'sk-slothumb');
    b.appendChild(thumb);
    b.appendChild(el('span', 'sk-slotname', s.label));
    b.addEventListener('click', () => {
      slot = s.key;
      if (painting) endStroke();
      for (const k in slotBtns) slotBtns[k].setAttribute('aria-pressed', String(k === slot));
      refreshCanvas();
      updateSlotThumbs();
    });
    slotRow.appendChild(b);
    slotBtns[s.key] = b;
  }
  paintPanel.appendChild(slotRow);

  // 画布和工具**左右并排**。
  //
  // 为什么要改：原来画布是正方形占满右栏，下面依次是工具、笔刷、撤销。
  // 在 400px 宽的右栏里，正方形画布就有 400px 高 —— 加上工具和笔刷，
  // 「花纹」这个 Tab 的内容比整个窗口还高，用户得滚很久才看到撤销按钮。
  //
  // 现在：画布在左边（跟着栏宽缩到约 240px），工具/笔刷/撤销在右边一列。
  // 整个花纹面板压到一屏以内，「选部位 → 画 → 调笔刷 → 撤销」都在右半边。
  const paintRow = el('div', 'sk-paintrow');
  const paintSide = el('div', 'sk-paintside');

  const canvasWrap = el('div', 'sk-canvaswrap');
  const paintCanvas = document.createElement('canvas');
  paintCanvas.className = 'sk-canvas';
  paintCanvas.width = paintCanvas.height = 256;
  canvasWrap.appendChild(paintCanvas);

  // ---------------------------------------------------------------------------
  // 笔刷光标（跟着鼠标走的那个圈）
  //
  // 用户的原话：「自定义皮肤时纹理绘制时希望鼠标能看到画笔的大小」。
  // 光有滑杆上的数字不够 —— 数字是「纹理像素」，画布上看到的是「屏幕像素」，
  // 两者差着 TEX_MAX/画布宽 的倍数（512/223 ≈ 2.3 倍），
  // 用户根本没法把「滑杆上的 24」和「屏幕上那一坨」对上。
  // 所以要在鼠标处画一个**实际大小**的圈，一眼就知道这一笔会画多大。
  //
  // ⚠️ 换算：笔宽 w 是**纹理像素**，画布实际显示宽度是 rect.width 屏幕像素，
  //    对应 TEX_MAX 个纹理像素 → 屏幕半径 = (w/2) × rect.width / TEX_MAX。
  const brushCursor = el('div', 'sk-brushcursor');
  brushCursor.hidden = true;
  canvasWrap.appendChild(brushCursor);

  paintRow.appendChild(canvasWrap);
  // 工具行：SVG 图标 + 文字
  const toolRow = el('div', 'sk-toolrow');
  const toolBtns: Record<string, HTMLButtonElement> = {};
  for (const t of TOOLS) {
    const b = el('button', 'sk-tool');
    b.type = 'button';
    b.appendChild(icon(t.icon, 'sk-ico'));
    b.appendChild(el('span', null, t.label));
    b.addEventListener('click', () => {
      tool = t.key;
      for (const k in toolBtns) toolBtns[k].setAttribute('aria-pressed', String(k === tool));
      // 切到「填充」时圈要收起来（填充没有笔宽），切回画笔/擦除时补上。
      if (tool === 'fill') hideBrushCursor();
      else if (lastBrushEvent) updateBrushCursor(lastBrushEvent);
    });
    toolRow.appendChild(b);
    toolBtns[t.key] = b;
  }
  paintSide.appendChild(toolRow);

  // 笔刷选项
  const optRow = el('div', 'sk-optrow');
  const brushColorInput = document.createElement('input');
  brushColorInput.type = 'color';
  brushColorInput.className = 'sk-swatch sk-swatch-sm';
  brushColorInput.value = brushColor;
  brushColorInput.title = '画笔颜色';
  const sizeInput = document.createElement('input');
  sizeInput.type = 'range';
  sizeInput.className = 'sk-size';
  sizeInput.min = '4';
  sizeInput.max = '120';
  sizeInput.value = String(brushSize);
  sizeInput.setAttribute('aria-label', '笔刷粗细');
  const sizeVal = el('span', 'sk-val', brushSize + '');
  optRow.appendChild(el('span', 'sk-label', '笔'));
  optRow.appendChild(brushColorInput);
  optRow.appendChild(sizeInput);
  optRow.appendChild(sizeVal);
  paintSide.appendChild(optRow);
  const actRow = el('div', 'sk-actrow');
  const btnUndo = el('button', 'sk-mini');
  btnUndo.appendChild(icon('undo', 'sk-ico'));
  btnUndo.appendChild(el('span', null, '撤销'));
  const btnClear = el('button', 'sk-mini');
  btnClear.appendChild(el('span', null, '清空'));
  actRow.appendChild(btnUndo);
  actRow.appendChild(btnClear);
  paintSide.appendChild(actRow);

  paintRow.appendChild(paintSide);
  paintPanel.appendChild(paintRow);

  // ---------- 底子列表 ----------
  const baseList = el('div', 'sk-baselist');

  // ============ 装配 ============
  //
  // 顺序即用户的操作顺序：**底子 → 配色 → 花纹 → 体型**。
  //
  // 左栏把「底子」和「配色」放进**同一张卡片** —— 用户明确说
  // 「左侧可以把基础皮肤+配色放在一块」。
  // 这不只是省一张卡片的内边距：这两件事本来就是同一层决策
  // （「我要一只橘色的、奶牛花纹的猫」），合成一张卡语义上也更顺。
  //
  // 右栏给「花纹」—— 画布要够大才画得准。
  //
  // 体型横跨底部 —— 19 个滑杆在窄栏里永远要滚，横过来分组折叠就装下了。
  const leftCard = el('div', 'sk-panel sk-leftcard');
  leftCard.appendChild(el('h3', 'sk-h', '基础皮肤'));
  leftCard.appendChild(baseList);
  leftCard.appendChild(el('p', 'sk-hint', '选一件当底子，它的花纹会带进来。'));
  leftCard.appendChild(el('h3', 'sk-h sk-h-gap', '配色'));
  leftCard.appendChild(colorList);

  left.appendChild(leftCard);
  right.appendChild(paintPanel);
  shapeSec.appendChild(shapePanel);

  body.appendChild(left);
  body.appendChild(mid);
  body.appendChild(right);
  body.appendChild(shapeSec);
  host.appendChild(body);

  // ---------------- the painting canvas ----------------

  const pctx = paintCanvas.getContext('2d') as CanvasRenderingContext2D;

  function drawChecker(g: CanvasRenderingContext2D, w: number, h: number) {
    const n = 16;
    for (let y = 0; y < h; y += n) {
      for (let x = 0; x < w; x += n) {
        g.fillStyle = ((x / n + y / n) % 2) ? '#e8e8e4' : '#f6f6f2';
        g.fillRect(x, y, n, n);
      }
    }
  }

  function refreshCanvas() {
    if (!cat || !draft) return;
    const src = cat.editorCanvas ? cat.editorCanvas(slot) : null;
    if (src) {
      pctx.clearRect(0, 0, paintCanvas.width, paintCanvas.height);
      drawChecker(pctx, paintCanvas.width, paintCanvas.height);
      pctx.drawImage(src, 0, 0, paintCanvas.width, paintCanvas.height);
      scheduleThumbUpdate();
      return;
    }
    const url = cat.editorSnapshot(slot);
    if (!url) return;
    const img = new Image();
    img.onload = () => {
      pctx.clearRect(0, 0, paintCanvas.width, paintCanvas.height);
      drawChecker(pctx, paintCanvas.width, paintCanvas.height);
      pctx.drawImage(img, 0, 0, paintCanvas.width, paintCanvas.height);
      scheduleThumbUpdate();
    };
    img.src = url;
  }

  // 槽位缩略图 —— 让用户一眼看到每个部位画成什么样。
  //
  // 旧版只有文字标签（身体/头部/左前腿…），要靠记忆来回找。
  //
  // ⚠️ 性能：`editorCanvas()` 返回的是 canvas 元素，`toDataURL()` 是
  // **同步且昂贵**的（要编码 PNG）。7 个槽位每次都调 = 每帧 7 次编码，
  // 画笔拖动时会明显卡顿。
  // 解法：只在**槽位切换/笔画结束后**刷新一次（不是每帧），
  // 并且用一张离屏 canvas 把元素画进去 —— 一次 drawImage + 一次 toDataURL
  // 就够了，比直接对 512×512 的源 canvas 编码快得多。
  const thumbCanvas = document.createElement('canvas');
  thumbCanvas.width = thumbCanvas.height = 64;
  const thumbCtx = thumbCanvas.getContext('2d') as CanvasRenderingContext2D;
  let thumbTimer = 0;

  function updateSlotThumbs() {
    if (!cat || !cat.editorCanvas) return;
    for (const s of SLOTS) {
      const btn = slotBtns[s.key];
      if (!btn) continue;
      const thumb = btn.querySelector<HTMLElement>('.sk-slothumb');
      if (!thumb) continue;
      const src = cat.editorCanvas(s.key);
      if (!src) continue;
      // 源纹理可能是 512×512，缩到 64 再编码 —— 体积小 64 倍。
      thumbCtx.clearRect(0, 0, 64, 64);
      thumbCtx.drawImage(src, 0, 0, 64, 64);
      thumb.style.backgroundImage = 'url(' + thumbCanvas.toDataURL('image/png') + ')';
    }
  }

  // 缩略图刷新要**合并**到下一帧，别在每次 pointermove 里做。
  function scheduleThumbUpdate() {
    if (thumbTimer) return;
    thumbTimer = requestAnimationFrame(() => {
      thumbTimer = 0;
      updateSlotThumbs();
    });
  }

  function drawLiveCanvas() {
    if (!cat) return;
    const src = cat.editorCanvas ? cat.editorCanvas(slot) : null;
    if (!src) return;
    pctx.clearRect(0, 0, paintCanvas.width, paintCanvas.height);
    drawChecker(pctx, paintCanvas.width, paintCanvas.height);
    pctx.drawImage(src, 0, 0, paintCanvas.width, paintCanvas.height);
  }

  function pointerAt(e: PointerEvent): number[] {
    const r = paintCanvas.getBoundingClientRect();
    const x = (e.clientX - r.left) / r.width;
    const y = (e.clientY - r.top) / r.height;
    return [Math.max(0, Math.min(1, x)), Math.max(0, Math.min(1, 1 - y))];
  }

  // ---------------------------------------------------------------------------
  // 笔刷光标的显示与定位
  //
  // 半径换算：笔宽 w 是**纹理像素**（512×512 那张贴图上的单位），
  // 而画布在屏幕上是 rect.width 像素宽 —— 它显示的是整张贴图，
  // 所以 1 个纹理像素 = rect.width / TEX_MAX 个屏幕像素。
  //   屏幕半径 = (w / 2) × rect.width / TEX_MAX
  //
  // ⚠️ 「填充」工具不画圈 —— 填充没有笔宽的概念，画个圈只会误导。
  // ⚠️ 擦除工具**要**画圈（它也是按笔宽擦的）。
  let lastBrushEvent: PointerEvent | null = null;
  function updateBrushCursor(e: PointerEvent) {
    if (!draft || tool === 'fill') { brushCursor.hidden = true; return; }
    lastBrushEvent = e;
    const r = paintCanvas.getBoundingClientRect();
    if (!r.width || !r.height) { brushCursor.hidden = true; return; }
    const scale = r.width / (TEX_MAX || 512);
    const rad = Math.max(2, (brushSize / 2) * scale);
    brushCursor.hidden = false;
    // 画布是方的，用宽度算比例就行；位置用画布内的相对坐标。
    brushCursor.style.width = (rad * 2) + 'px';
    brushCursor.style.height = (rad * 2) + 'px';
    brushCursor.style.left = (e.clientX - r.left) + 'px';
    brushCursor.style.top = (e.clientY - r.top) + 'px';
    // 笔刷很大时圈会盖住画布中央 —— 给个半透明填充，看得清底下的花纹。
    brushCursor.classList.toggle('sk-brushcursor-fill', rad > 14);
    // 圈的颜色跟着笔色走，用户能对上「这是我这支笔」。
    brushCursor.style.borderColor = tool === 'erase' ? 'rgba(255,59,48,.95)' : brushColor;
  }

  function hideBrushCursor() {
    brushCursor.hidden = true;
  }

  function currentStrokeOp() {
    return {
      op: 'stroke',
      color: brushColor,
      erase: tool === 'erase',
      width: brushSize,
      pts: strokePts ? strokePts.slice() : [],
    };
  }

  paintCanvas.addEventListener('pointerdown', e => {
    if (!draft || !cat) return;
    paintCanvas.setPointerCapture(e.pointerId);
    const p = pointerAt(e);
    updateBrushCursor(e);
    if (tool === 'fill') {
      cat.editorFill(slot, brushColor);
      markDirty();
      refreshCanvas();
      hideBrushCursor();
      return;
    }
    painting = true;
    strokePts = [p];
    e.preventDefault();
    cat.editorPreviewStroke(slot, [currentStrokeOp()]);
    drawLiveCanvas();
  });

  paintCanvas.addEventListener('pointermove', e => {
    // ⚠️ 先更新光标 —— 即使没在画（painting=false）也要跟着鼠标走，
    //   否则用户把笔调粗之后，光圈会消失，看不出大小。
    updateBrushCursor(e);
    if (!painting || !strokePts || !cat) return;
    const p = pointerAt(e);
    const last = strokePts[strokePts.length - 1];
    if (Math.abs(p[0] - last[0]) < 0.004 && Math.abs(p[1] - last[1]) < 0.004) return;
    strokePts.push(p);
    cat.editorPreviewStroke(slot, [currentStrokeOp()]);
    drawLiveCanvas();
  });

  const endStroke = () => {
    if (!painting || !cat) return;
    painting = false;
    if (strokePts && strokePts.length) {
      cat.editorPaint(slot, [currentStrokeOp()]);
      markDirty();
    }
    strokePts = null;
    refreshCanvas();
  };
  paintCanvas.addEventListener('pointerup', endStroke);
  paintCanvas.addEventListener('pointercancel', endStroke);
  paintCanvas.addEventListener('pointerleave', () => {
    endStroke();
    // 鼠标离开画布 → 收起光标圈（它悬在画布外面没意义）。
    hideBrushCursor();
  });
  // 鼠标进画布（还没动）也把圈显示出来 —— 否则要等第一次移动才看见。
  paintCanvas.addEventListener('pointerenter', e => { updateBrushCursor(e); });

  brushColorInput.addEventListener('input', () => {
    brushColor = brushColorInput.value;
    // 笔色变了，光圈的描边色要跟着变（颜色是从笔色输入框取的）。
    if (!brushCursor.hidden) {
      brushCursor.style.borderColor = tool === 'erase' ? 'rgba(255,59,48,.95)' : brushColor;
    }
  });
  sizeInput.addEventListener('input', () => {
    brushSize = +sizeInput.value;
    sizeVal.textContent = String(brushSize);
    // ⚠️ 笔宽变了，光圈要**立刻**变粗细 —— 不然用户得挪一下鼠标
    //   才知道新笔有多大。lastBrushEvent 记着上一次的位置。
    if (lastBrushEvent) updateBrushCursor(lastBrushEvent);
  });
  btnUndo.addEventListener('click', () => {
    if (!draft || !cat) return;
    if (cat.editorUndo(slot)) { markDirty(); refreshCanvas(); }
  });
  btnClear.addEventListener('click', () => {
    if (!draft || !cat) return;
    if (cat.editorClearStrokes(slot)) { markDirty(); refreshCanvas(); }
  });

  // ---------------- the basic skin ----------------

  function renderBaseList(currentId: string) {
    baseList.innerHTML = '';
    const choices = baseChoices();
    let lastMine = false;
    for (const b of choices) {
      if (b.mine && !lastMine) {
        baseList.appendChild(el('div', 'sk-basegroup', '我的皮肤'));
        lastMine = true;
      }
      const btn = el('button', 'sk-basebtn');
      btn.type = 'button';
      btn.dataset.base = b.id;
      btn.setAttribute('aria-pressed', String(b.id === currentId));
      const sw = el('span', 'sw');
      sw.style.background = b.fur || '#888888';
      btn.appendChild(sw);
      btn.appendChild(el('span', 'sk-basename', b.label));
      btn.addEventListener('click', () => pickBase(b.id));
      baseList.appendChild(btn);
    }
    const sel = baseList.querySelector('.sk-basebtn[aria-pressed="true"]');
    if (sel && sel.scrollIntoView) {
      try { sel.scrollIntoView({ block: 'nearest' }); } catch (_) {}
    }
  }

  function pickBase(id: string) {
    if (!cat || !draft) return;
    const cur = cat.editorBase ? cat.editorBase() : '';
    if (id === cur) return;
    const typed = nameInput.value;
    const wasName = draft.name || '';
    const descriptor = baseDescriptor(id);
    const next = cat.editorRebase ? cat.editorRebase(descriptor) : null;
    if (!next) return;
    draft = next;
    markDirty();
    nameInput.value = (typed && typed !== wasName) ? typed : (draft.name || '');
    syncColorControls();
    syncShapeControls();
    renderBaseList(id);
    refreshCanvas();
  }

  // ---------------- the proportions ----------------

  const shapeRows: ShapeRow[] = [];
  for (const g of shapeGroups) for (const r of g) shapeRows.push(r);

  btnResetShape.addEventListener('click', () => {
    if (!draft || !cat) return;
    for (const spec of skins.SHAPE) cat.editorSet('shape.' + spec[0], spec[4]);
    syncShapeControls();
    markDirty();
  });

  function syncShapeControls() {
    if (!draft) return;
    for (const r of shapeRows) {
      const v = draft.shape[r.key];
      r.input.value = String(v);
      r.val.textContent = Number(v).toFixed(2);
    }
  }

  function syncColorControls() {
    if (!draft) return;
    for (const c of COLORS) {
      colorInputs[c.key].value = draft[c.key] || '#888888';
    }
  }

  // ---------------- dirty feedback ----------------

  function markDirty() {
    dirty = true;
    dirtyDot.hidden = false;
  }

  // ---------------- saving ----------------

  btnSave.addEventListener('click', () => {
    if (!draft || !cat) return;
    const exported = cat.editorExport(+resSel.value);
    if (!exported) return;
    exported.id = draft.id;
    exported.name = nameInput.value.trim() || exported.name || '我的皮肤';
    exported.shape = JSON.parse(JSON.stringify(draft.shape));
    exported.custom = true;
    const saved = onSave(exported);
    if (saved !== false) {
      dirty = false;
      dirtyDot.hidden = true;
      onDone && onDone('saved', exported);
    }
  });

  btnCancel.addEventListener('click', () => {
    dirty = false;
    onDone && onDone('cancel');
  });

  // 删除：二次确认。
  //
  // 旧版顶栏裸放一个红色「删除」，一点就删 —— 而且删的是**用户自己的皮肤**。
  // 这里改成两段式：第一次点变成「确定删除？」，点别处或再点别的按钮取消。
  let deleteArmed = false;
  let deleteTimer = 0;
  btnDelete.addEventListener('click', () => {
    if (!draft) return;
    if (!deleteArmed) {
      deleteArmed = true;
      btnDelete.classList.add('armed');
      (btnDelete.lastChild as HTMLElement).textContent = '确定删除？';
      clearTimeout(deleteTimer);
      deleteTimer = setTimeout(disarmDelete, 3200);
      return;
    }
    clearTimeout(deleteTimer);
    onDelete && onDelete(draft.id);
  });
  function disarmDelete() {
    deleteArmed = false;
    btnDelete.classList.remove('armed');
    (btnDelete.lastChild as HTMLElement).textContent = '删除';
  }
  host.addEventListener('click', e => {
    if (deleteArmed && !btnDelete.contains(e.target as Node)) disarmDelete();
  });

  // ---------------- keyboard ----------------

  host.addEventListener('keydown', e => {
    if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 's') {
      e.preventDefault();
      btnSave.click();
    }
  });

  // ---------------- the public interface ----------------

  function open(base?: string | BaseDescriptor | null) {
    if (!cat) {
      cat = createCat(stage, { coat: 'jiba', sleepMinutes: 999 });
      if (!cat) return null;
      cat.setOptions({ showKeyboard: false, showMouse: false, followKeys: false });
    }
    if (cat.onEditorTexture) {
      cat.onEditorTexture(changedSlot => {
        if (!changedSlot || changedSlot === slot) refreshCanvas();
      });
    }
    draft = cat.editorBegin(base);
    if (!draft) return null;

    if (cat.editorTexSize) TEX_MAX = cat.editorTexSize();

    nameInput.value = draft.name || '';
    resSel.value = String(cat.texSize());
    syncColorControls();
    syncShapeControls();
    renderBaseList(cat.editorBase ? cat.editorBase() : '');

    // 打开新皮肤时，画笔部位回到「身体」、工具回到「画笔」。
    //
    // ⚠️ 否则从「尾巴」切到另一件皮肤，编辑区还停在尾巴上 ——
    // 用户会以为新皮肤没有花纹（其实只是看不到自己正在看的那个部位）。
    slot = 'body';
    tool = 'brush';
    for (const k in slotBtns) slotBtns[k].setAttribute('aria-pressed', String(k === slot));
    for (const k in toolBtns) toolBtns[k].setAttribute('aria-pressed', String(k === tool));

    btnDelete.hidden = !(draft.origin === 'skin');
    dirtyDot.hidden = true;
    dirty = false;

    refreshCanvas();
    return draft;
  }

  function close() {
    if (cat) cat.editorEnd(null);
  }

  function openById(id: string) {
    return open(baseDescriptor(id || ''));
  }

  return {
    open, close, openById,
    get draft() { return draft; },
    get dirty() { return dirty; },
    get cat() { return cat; },
    // 界面风格：宿主可以读当前值，也可以在初始化后改。
    //
    // ⚠️ 改风格**不会**动草稿 —— 纯视觉，用户的编辑内容一点不丢。
    //   这点很重要：如果切风格会重置编辑器，用户就不敢随便试了。
    get uiTheme() { return uiTheme; },
    setUiTheme,
    setSkins(list) {
      if (!Array.isArray(list)) return;
      mySkins = list.slice();
      renderBaseList(cat && cat.editorBase ? cat.editorBase() : '');
    },
    get base() { return cat && cat.editorBase ? cat.editorBase() : ''; },
    pickBase,
    set onSave(fn) { onSave = fn; },
    set onDelete(fn) { onDelete = fn; },
    set onDone(fn) { onDone = fn; },
  };
}

export type SkinEditorApi = ReturnType<typeof createSkinEditor>;
