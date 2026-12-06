// 小叽的 3D 渲染核心。桌面版（Tauri / Electron）和网页版共用这一份。
//
// ⚠️ 这份文件**曾经**是由 scripts/gen-cat3d.py 从 cat3d-source.html 生成的，
//   那个生成器和它的源文件早就没了 —— 现在它是**手工维护的源码**，直接改就行。
//   头部那句 "Do not edit" 是历史遗留，已经改掉了，别再被它误导。
//
// 这份文件在仓库里是**唯一一份**（frontend/src/cat.ts）：
// 桌面版直接 import 它；网页版用的是 `npm run build:web` 生成的经典脚本
// （littlething 仓库的 frontend/assets/cat.js，头部有「自动生成」横幅，别手改）。
// ⚠️ 要改渲染，直接改这一份，别再去找什么「权威副本」——
//   以前那套 E 树 / sync-from-tauri.js 的说法早就作废了。
import * as THREE from 'three';
import { ParametricGeometry } from 'three/examples/jsm/geometries/ParametricGeometry.js';
import { createSkins } from './skins';

// ---------- 颜色管理 / 光照单位 ----------
//
// 小叽的配色是按 three r128 调出来的：没有色彩管理、线性输出、旧的灯光单位。
// r152+ 默认开了色彩管理（十六进制颜色先转成线性、输出再转回 sRGB），
// r155+ 默认改用物理光照单位 —— 两样都会让明暗关系变样。
// 用户明确说过「喜欢现在这只猫」，所以这里把两样都关掉，让 r162 画出来跟 r128 一样。
//
// canvas 贴图同理：不标 sRGB（标了会被硬件解码、整体变暗）。
// （灯光单位其实不用关：这只猫全是 MeshBasicMaterial、没有任何光源 ——
//   createCat 里 renderer 那几行才是真正决定观感的。）
THREE.ColorManagement.enabled = false;

/** createCat 的可选项。 */
export interface CatOptions {
  /** 开场穿哪一身（skins 里的 id）。 */
  coat?: string;
  /** 不做发呆 / 伸懒腰这类自娱自乐的动作（编辑器预览用）。 */
  noIdle?: boolean;
  /** 摸头不触发（预览里点鼠标是要调参数，不是摸猫）。 */
  noPet?: boolean;
  /** 多久没动静就犯困（分钟）。 */
  sleepMinutes?: number;
  /** 眼睛不眨。 */
  stillEyes?: boolean;
  /** 第一帧真的画出来之后调用一次（启动自检 / 冒烟测试用）。 */
  onFirstFrame?: () => void;
  /** 键盘布局：65%（默认）/ 98 键 / 108 键全尺寸。 */
  keyboardLayout?: '65' | '98' | '108';
  /** 键盘面朝谁：'cat'（默认，数字排在靠近镜头一侧）/ 'viewer'（转 180°，数字排在里侧）。 */
  keyboardFacing?: 'cat' | 'viewer';
  /** 帧率上限：'auto'（默认，60 忙 / 30 闲 / 15 深闲）/ '60'（始终 60）/ '30'（最多 30）。 */
  fpsCap?: 'auto' | '60' | '30';
}

export function createCat(host: HTMLElement, options: CatOptions = {}) {
// ---------------------------------------------------------------------------
// 类型
//
// 这份文件原本是 JS，里面有一批对象是「先声明一个字面量、之后在别处动态补字段」
// （材质表 M、键帽表 keys、前爪 paws、状态 S、编辑器会话 editor…）。
// 严格模式下 TS 要求字面量必须完整、并且知道每个字段的类型，所以在这里把形状写出来。
// ---------------------------------------------------------------------------

/** 屏幕左 / 右（猫的右爪在屏幕左边）。 */
type Side = 'L' | 'R';

/** 一颗键帽。 */
interface KeyCap {
  code: string;
  label: string;
  mesh: THREE.Mesh;
  base: THREE.Color;
  /** 板子自身坐标里的 x / z 偏移（换朝向、换左右手布局时用它重算世界坐标）。 */
  ox: number;
  oz: number;
  /** 世界坐标 —— 前爪落点、命中判定、标签气泡读的都是它。 */
  x: number;
  z: number;
  down: boolean;
  glow: number;
}

/** mkTex() 的返回值：一张实时贴图 + 它的 512 源画布。 */
interface SlotTexture {
  g: CanvasRenderingContext2D;
  t: THREE.CanvasTexture;
  src: CanvasRenderingContext2D;
  srcCanvas: HTMLCanvasElement;
}

/** 皮肤编辑器里的一层画布（base / pattern / stroke 都是它，live 是合成结果）。 */
interface SlotCanvas {
  canvas: HTMLCanvasElement;
  ctx: CanvasRenderingContext2D;
  t: THREE.CanvasTexture;
}

/** 编辑器会话里一个部位（body / head / 四条腿 / tail）的三层。 */
interface EditorSlot {
  live: SlotCanvas;
  baseColor: string;
  pattern: SlotCanvas;
  stroke: SlotCanvas;
  /** 合并三层时用的临时画布（第一次用到才建）。 */
  scratch?: { canvas: HTMLCanvasElement; ctx: CanvasRenderingContext2D };
  /** 撤销历史：每一步的 stroke 画布快照。 */
  history?: HTMLCanvasElement[];
}

/** 一只前爪（腿）。 */
interface Paw {
  side: Side;
  rim: THREE.Mesh;
  core: THREE.Mesh;
  legMat: THREE.MeshBasicMaterial;
  foot: THREE.Group;
  root: THREE.Mesh;
  pos: THREE.Vector3;
  to: THREE.Vector3;
  from: THREE.Vector3;
  tapAt: number;
  landed: boolean;
  landedAt: number;
  /** 抬起来之后要敲的那颗键（落下去的那一刻才真的敲）。 */
  pending: KeyCap | null;
  held: number;
  mode: string;
}

/** 飘在键帽上方的按键标签。 */
interface Chip {
  el: HTMLElement;
  k: KeyCap;
  code: string;
  born: number;
  /** 0 = 还活着；非 0 = 开始淡出的时刻。 */
  gone: number;
}

/** 保密模式的状态。 */
interface SecretState {
  /** 密码框相对小猫的方向（-1 在左、+1 在右）。 */
  dir: number;
  lastInput: number;
  nextPeek: number;
  peekUntil: number;
  peeked: boolean;
  jumpAt: number;
}

/** 猫的全部运行时状态（原来那个大对象 S）。 */
interface CatState {
  last: number;
  lastKey: number;
  lastMouse: number;
  lastInput: number;
  sleepAt: number;
  /** 当前按着的键 → 是哪只爪子敲的。 */
  down: Map<string, Side>;
  thump: number;
  thumpSide: number;
  jolt: number;
  rate: number;
  tailDown: number;
  tailWag: number;
  /** 怒意强度 0..1。 */
  angry: number;
  turn: number;
  nod: number;
  tilt: number;
  lid: number;
  blinkAt: number;
  blinkUntil: number;
  happyUntil: number;
  bounceAt: number;
  /** triggerAction 触发的几种限时反应（到点自己消，帧里按它们叠加姿态）。 */
  /** 装的怒意：到点之前怒意直接顶满，不看打字速率。 */
  angryUntil: number;
  /** 晕：头慢慢画圈。 */
  dizzyAt: number;
  /** 好奇：先甩一下耳朵（curiousAt），再歪头到 curiousUntil。 */
  curiousAt: number;
  curiousUntil: number;
  /** 挠下巴：抬头 + 眯眼。 */
  chinUntil: number;
  /** 替 triggerAction('pet') 记的松手时刻（用户自己摸头不走这里）。 */
  petEndAt: number;
  act: string | null;
  actUntil: number;
  nextAct: number;
  gazeX: number;
  gazeY: number;
  pointer: { x: number; y: number } | null;
  phase: number;
  lastSide: Side;
  alt: Side;
  spin: number;
  spinning: boolean;
  spinDir: number;
  mouseDown: boolean;
  wigX: number;
  wigZ: number;
  lidDir: number;
  mouseLean: number;
  sx: number;
  fwd: number;
  fwdGoal: number;
  demoMouse: number;
  chips: Chip[];
  dragging: boolean;
  cursorActiveAt: number;
  lastMouseX: number | null;
  lastMouseY: number | null;
  jitterOn: boolean;
  jitterAmount: number;
  jitterPhase: number;
  lastJitterAt: number;
  lastMoveAt: number;
  moveSpeed: number;
  lastMoveStamp: number;
  pushX: number;
  pushZ: number;
  secret: SecretState | null;
  /** AI 编程伴侣的状态：idle / working / thinking / waiting / error / done。 */
  agent: string;
  agentNextTap: number;
  agentTapAt: number;
  agentRuffle: number;
  agentHappy: boolean;
  agentKeys: Set<string>;
  agentHoldAt: number;
  agentYield: boolean;
  agentDefer: string | null;
  userAt: number;
  agentActivity: string;
  agentEnterIn: number;
  // —— 下面这些原本不在字面量里，是渲染循环 / 事件里才第一次赋值的 ——
// 见 S 后面那段 Object.assign。
  wokeAt: number;
  shake: number;
  lastSecret: string | null;
  lastTurnT: number;
  wantStretch: boolean;
  pounced: boolean;
  loaf: number;
  low: number;
  pet: boolean;
  petSide: number;
}
/** 拿 2D 上下文。TS 认为 getContext('2d') 可能返回 null（浏览器里其实不会），统一在这里兜住。 */
function ctx2d(cv: HTMLCanvasElement): CanvasRenderingContext2D {
  const g = cv.getContext('2d');
  if (!g) throw new Error('小叽：拿不到 2D 画布上下文');
  return g;
}
const stageEl = host, hintEl = document.createElement('div');
// The look-development page had on-page controls; here they are detached stand-ins so the shared drawing code stays identical.
const stubs: Record<string, HTMLElement> = {}, $ = (id: string): any => stubs[id] || (stubs[id] = document.createElement(id.startsWith('btn') ? 'button' : 'div'));
const offs: Array<() => void> = [], on = (type: string, fn: any, opt?: any) => { window.addEventListener(type, fn, opt); offs.push(() => window.removeEventListener(type, fn, opt)); };
let dead = false, raf = 0, followKeys = false, lastStrikeAt = -1e9;
// 空闲降频用的兜底定时器。必须提前声明：wake() 在文件前部就会读写它，
// 声明晚了会撞上暂时性死区（TDZ），让整个脚本当场崩掉。
let idleTimer = 0;
const reduceMotion = matchMedia('(prefers-reduced-motion: reduce)').matches;
const clamp = (v, a, b) => Math.max(a, Math.min(b, v)), mix = (a, b, t) => a + (b - a) * t, rnd = (a, b) => a + Math.random() * (b - a);
const V = (x, y, z) => new THREE.Vector3(x, y, z);

let renderer: THREE.WebGLRenderer;
try { renderer = new THREE.WebGLRenderer({ antialias: true, alpha: true }); }
catch (e) { return null; }
// 见文件头的「颜色管理 / 光照单位」：输出当线性，保持 r128 的观感。
// （光照单位那条不用管 —— 整只猫只有 MeshBasicMaterial，一个光源都没有，
//   legacy 与否零差别；r162 里设 useLegacyLights 只会多一条弃用警告。）
renderer.outputColorSpace = THREE.LinearSRGBColorSpace;
renderer.setPixelRatio(Math.min(2, devicePixelRatio || 1));
stageEl.appendChild(renderer.domElement);
const scene = new THREE.Scene();
const camera = new THREE.PerspectiveCamera(29, 1, 0.1, 100);
const CAM = V(0, 5.0, 10.2), LOOK = V(0, 1.35, 0.45);
const VIEW = new URLSearchParams(location.search);

// ---------- 整体缩放 ----------
// 「缩放」是**整体**的：猫、键盘、鼠标、桌子一起变大变小，不是只缩猫。
//
// ⚠️ 这里**没有**任何缩放代码，是故意的 —— 别再往这儿加 camera.zoom。
//
// 原因（实测过：窗口 420×360 → 672×576，比对截图）：
//   相机能看见的世界范围只由 fov 和长宽比决定，跟窗口有多少像素无关。
//   · 窗口变大 → 同一片世界塞进更多像素 → 每样东西同比放大、构图一点不变 ✓
//     （这就是「整体缩放」要的效果）
//   · camera.zoom > 1 → 看得见的世界**变小** → 画面占比涨、边缘被切掉 ✗
//     （1.6 倍时键盘的底边直接没了）
// 所以整体缩放 = 窗口按同一个倍数变大（config.scale，main.js / main.rs 负责），
// 渲染这边什么都不用做 —— 画布每帧跟着 stage 重设，three.js 自然就同比放大了。
const flat = color => new THREE.MeshBasicMaterial({ color });
const back = color => new THREE.MeshBasicMaterial({ color, side: THREE.BackSide });

/* ---------- materials that a coat preset recolours ---------- */
const onFace = (color, k) => new THREE.MeshBasicMaterial({ color, polygonOffset: true, polygonOffsetFactor: -4 * k, polygonOffsetUnits: -4 * k });
const M: Record<string, THREE.MeshBasicMaterial> = { lid: onFace('#101010', 3), blush: flat('#f08f9c'), shut: onFace('#8b8f86', 1), fur: flat('#101010'), patch: flat('#101010'), line: back('#8b8f86'), eye: onFace('#b9d36b', 1), pupil: onFace('#0b0b0b', 2), whisker: flat('#f4f4ee'), whiskerOut: flat('#101010'), stripe: onFace('#101010', 1), inner: flat('#101010') };

/* ---------- desk, keyboard, mouse ---------- */
const deskMat = flat('#e9ebb6'), deskEdge = flat('#1c1d1a');
const desk = new THREE.Mesh(new THREE.BoxGeometry(40, 0.4, 7), deskMat); desk.position.set(0, -0.2, 1.2); scene.add(desk); desk.visible = false;
const horizon = new THREE.Mesh(new THREE.BoxGeometry(40, 0.05, 0.05), deskEdge); horizon.position.set(0, 0.0, -2.3); scene.add(horizon); horizon.visible = false;

/* ---------- 键盘布局数据 ----------
 *
 * 每颗键是 `[code, 宽度(u), 标签, 跨几排]`：
 *   code —— Rust 全局钩子发来的那套名字（KeyA / Digit1 / Backquote / Escape / F1 /
 *           Numpad0 …）。认不出的 code 只是永远不亮，不影响别的。
 *   空位 —— `['', 宽度, '']`：只占宽度、不建键帽（真键盘上键与键之间的缝）。
 *   跨排 —— 第四项。数字小键盘的「+」和「回车」在真键盘上占两排高。
 *
 * 每排的宽度加起来必须相等（三张表都是），键托的宽高是从排布数据算出来的，
 * 不再写死 15 / 5。板子越宽每格就越小 —— 窗口只有 420×360，总宽得留在原来的
 * 2.7 附近：65% 正好 2.7（保持不变），98 是 2.85，108 是 2.82。
 */
type KeySlot = [code: string, width: number, label: string, rowSpan?: number];
const ROWS: KeySlot[][] = [
  [['Backquote',1,'`'],['Digit1',1,'1'],['Digit2',1,'2'],['Digit3',1,'3'],['Digit4',1,'4'],['Digit5',1,'5'],['Digit6',1,'6'],['Digit7',1,'7'],['Digit8',1,'8'],['Digit9',1,'9'],['Digit0',1,'0'],['Minus',1,'-'],['Equal',1,'='],['Backspace',2,'⌫']],
  [['Tab',1.5,'⇥'],['KeyQ',1,'Q'],['KeyW',1,'W'],['KeyE',1,'E'],['KeyR',1,'R'],['KeyT',1,'T'],['KeyY',1,'Y'],['KeyU',1,'U'],['KeyI',1,'I'],['KeyO',1,'O'],['KeyP',1,'P'],['BracketLeft',1,'['],['BracketRight',1,']'],['Backslash',1.5,'\\']],
  [['CapsLock',1.75,'⇪'],['KeyA',1,'A'],['KeyS',1,'S'],['KeyD',1,'D'],['KeyF',1,'F'],['KeyG',1,'G'],['KeyH',1,'H'],['KeyJ',1,'J'],['KeyK',1,'K'],['KeyL',1,'L'],['Semicolon',1,';'],['Quote',1,"'"],['Enter',2.25,'⏎']],
  [['ShiftLeft',2.25,'⇧'],['KeyZ',1,'Z'],['KeyX',1,'X'],['KeyC',1,'C'],['KeyV',1,'V'],['KeyB',1,'B'],['KeyN',1,'N'],['KeyM',1,'M'],['Comma',1,','],['Period',1,'.'],['Slash',1,'/'],['ShiftRight',2.75,'⇧']],
  [['ControlLeft',1.25,'⌃'],['AltLeft',1.25,'⌥'],['MetaLeft',1.25,'⌘'],['Space',7.5,'space'],['MetaRight',1.25,'⌘'],['AltRight',1.25,'⌥'],['ControlRight',1.25,'⌃']]
];
// 98 键（6 排 × 22.5u）：F 排 + 18u 的主键区（标准 15u 右边接 3u 的编辑键）+ 4 列数字小键盘。
const ROWS_98: KeySlot[][] = [
  [['Escape',1,'esc'],['',1,''],['F1',1,'F1'],['F2',1,'F2'],['F3',1,'F3'],['F4',1,'F4'],['',0.5,''],['F5',1,'F5'],['F6',1,'F6'],['F7',1,'F7'],['F8',1,'F8'],['',0.5,''],['F9',1,'F9'],['F10',1,'F10'],['F11',1,'F11'],['F12',1,'F12'],['',0.25,''],['PrintScreen',1,'prt'],['ScrollLock',1,'scr'],['Pause',1,'pause'],['',4.25,'']],
  [['Backquote',1,'`'],['Digit1',1,'1'],['Digit2',1,'2'],['Digit3',1,'3'],['Digit4',1,'4'],['Digit5',1,'5'],['Digit6',1,'6'],['Digit7',1,'7'],['Digit8',1,'8'],['Digit9',1,'9'],['Digit0',1,'0'],['Minus',1,'-'],['Equal',1,'='],['Backspace',2,'⌫'],['Delete',1,'del'],['Home',1,'home'],['PageUp',1,'pgup'],['',0.5,''],['NumLock',1,'num'],['NumpadDivide',1,'/'],['NumpadMultiply',1,'*'],['NumpadSubtract',1,'-']],
  [['Tab',1.5,'⇥'],['KeyQ',1,'Q'],['KeyW',1,'W'],['KeyE',1,'E'],['KeyR',1,'R'],['KeyT',1,'T'],['KeyY',1,'Y'],['KeyU',1,'U'],['KeyI',1,'I'],['KeyO',1,'O'],['KeyP',1,'P'],['BracketLeft',1,'['],['BracketRight',1,']'],['Backslash',1.5,'\\'],['Insert',1,'ins'],['End',1,'end'],['PageDown',1,'pgdn'],['',0.5,''],['Numpad7',1,'7'],['Numpad8',1,'8'],['Numpad9',1,'9'],['NumpadAdd',1,'+',2]],
  [['CapsLock',1.75,'⇪'],['KeyA',1,'A'],['KeyS',1,'S'],['KeyD',1,'D'],['KeyF',1,'F'],['KeyG',1,'G'],['KeyH',1,'H'],['KeyJ',1,'J'],['KeyK',1,'K'],['KeyL',1,'L'],['Semicolon',1,';'],['Quote',1,"'"],['Enter',2.25,'⏎'],['',3.5,''],['Numpad4',1,'4'],['Numpad5',1,'5'],['Numpad6',1,'6'],['',1,'']],
  [['ShiftLeft',2.25,'⇧'],['KeyZ',1,'Z'],['KeyX',1,'X'],['KeyC',1,'C'],['KeyV',1,'V'],['KeyB',1,'B'],['KeyN',1,'N'],['KeyM',1,'M'],['Comma',1,','],['Period',1,'.'],['Slash',1,'/'],['ShiftRight',2.75,'⇧'],['',3.5,''],['Numpad1',1,'1'],['Numpad2',1,'2'],['Numpad3',1,'3'],['NumpadEnter',1,'⏎',2]],
  [['ControlLeft',1.25,'⌃'],['AltLeft',1.25,'⌥'],['MetaLeft',1.25,'⌘'],['Space',7.5,'space'],['MetaRight',1.25,'⌘'],['AltRight',1.25,'⌥'],['ControlRight',1.25,'⌃'],['',3.5,''],['Numpad0',2,'0'],['NumpadDecimal',1,'.'],['',1,'']]
];
// 108 键（6 排 × 22.5u）：经典全尺寸 —— 15u 主键区 + 3u 编辑区（方向键在它下面）+ 0.5u 缝 + 4 列数字小键盘。
// F 排跟真键盘一样：Esc 后空 1u，三组 F 键之间各空 0.5u，PrtSc/ScrLk/Pause 前空 0.25u
// （所以它们落在编辑区上方偏右 0.25u 的位置 —— 真键盘就是这样，不是笔误）。
const ROWS_108: KeySlot[][] = [
  [['Escape',1,'esc'],['',1,''],['F1',1,'F1'],['F2',1,'F2'],['F3',1,'F3'],['F4',1,'F4'],['',0.5,''],['F5',1,'F5'],['F6',1,'F6'],['F7',1,'F7'],['F8',1,'F8'],['',0.5,''],['F9',1,'F9'],['F10',1,'F10'],['F11',1,'F11'],['F12',1,'F12'],['',0.25,''],['PrintScreen',1,'prt'],['ScrollLock',1,'scr'],['Pause',1,'pause'],['',4.25,'']],
  [['Backquote',1,'`'],['Digit1',1,'1'],['Digit2',1,'2'],['Digit3',1,'3'],['Digit4',1,'4'],['Digit5',1,'5'],['Digit6',1,'6'],['Digit7',1,'7'],['Digit8',1,'8'],['Digit9',1,'9'],['Digit0',1,'0'],['Minus',1,'-'],['Equal',1,'='],['Backspace',2,'⌫'],['Insert',1,'ins'],['Home',1,'home'],['PageUp',1,'pgup'],['',0.5,''],['NumLock',1,'num'],['NumpadDivide',1,'/'],['NumpadMultiply',1,'*'],['NumpadSubtract',1,'-']],
  [['Tab',1.5,'⇥'],['KeyQ',1,'Q'],['KeyW',1,'W'],['KeyE',1,'E'],['KeyR',1,'R'],['KeyT',1,'T'],['KeyY',1,'Y'],['KeyU',1,'U'],['KeyI',1,'I'],['KeyO',1,'O'],['KeyP',1,'P'],['BracketLeft',1,'['],['BracketRight',1,']'],['Backslash',1.5,'\\'],['Delete',1,'del'],['End',1,'end'],['PageDown',1,'pgdn'],['',0.5,''],['Numpad7',1,'7'],['Numpad8',1,'8'],['Numpad9',1,'9'],['NumpadAdd',1,'+',2]],
  [['CapsLock',1.75,'⇪'],['KeyA',1,'A'],['KeyS',1,'S'],['KeyD',1,'D'],['KeyF',1,'F'],['KeyG',1,'G'],['KeyH',1,'H'],['KeyJ',1,'J'],['KeyK',1,'K'],['KeyL',1,'L'],['Semicolon',1,';'],['Quote',1,"'"],['Enter',2.25,'⏎'],['',3.5,''],['Numpad4',1,'4'],['Numpad5',1,'5'],['Numpad6',1,'6'],['',1,'']],
  [['ShiftLeft',1.25,'⇧'],['IntlBackslash',1,'\\'],['KeyZ',1,'Z'],['KeyX',1,'X'],['KeyC',1,'C'],['KeyV',1,'V'],['KeyB',1,'B'],['KeyN',1,'N'],['KeyM',1,'M'],['Comma',1,','],['Period',1,'.'],['Slash',1,'/'],['ShiftRight',2.75,'⇧'],['',1,''],['ArrowUp',1,'↑'],['',1,''],['',0.5,''],['Numpad1',1,'1'],['Numpad2',1,'2'],['Numpad3',1,'3'],['NumpadEnter',1,'⏎',2]],
  [['ControlLeft',1.25,'⌃'],['AltLeft',1.25,'⌥'],['MetaLeft',1.25,'⌘'],['Space',6.25,'space'],['MetaRight',1.25,'⌘'],['AltRight',1.25,'⌥'],['ContextMenu',1.25,'menu'],['ControlRight',1.25,'⌃'],['ArrowLeft',1,'←'],['ArrowDown',1,'↓'],['ArrowRight',1,'→'],['',0.5,''],['Numpad0',2,'0'],['NumpadDecimal',1,'.'],['',1,'']]
];
// 每个布局一个 unit：板子总宽 = 排数最宽的那一排 × unit。
// 65 是 15u × 0.18 = 2.7（今天的样子，一个像素都不动）；
// 98 是 22.5u × 0.1266 ≈ 2.85，108 是 22.5u × 0.125 ≈ 2.81 —— 都在 2.7 加一点余量的范围内，
// 420×360 的窗口里整块板子仍然完整可见。
const LAYOUTS = {
  '65': { unit: 0.18, rows: ROWS },
  '98': { unit: 0.1266, rows: ROWS_98 },
  '108': { unit: 0.125, rows: ROWS_108 }
};
type LayoutId = keyof typeof LAYOUTS;
/** 键盘面朝谁：'cat' = 面朝猫（今天的默认），'viewer' = 转 180° 面朝屏幕前的人。 */
type Facing = 'cat' | 'viewer';

const KB = { unit: 0.18, z0: 0.92, x0: 0 }, KEY_TOP = 0.2;
const DESK_DX = 0.2825;                                  // keyboard + mouse together are centred on the cat
// 键区「靠近镜头」的那条边。所有布局都钉在今天的位置上（65% 板子数字排的外沿 = 1.82），
// 更深的板子朝猫那边长，而不是朝窗口底边长 —— 后者会被窗口切掉。
const KB_NEAR_Z = 0.92 + 5 * 0.18;
const KB65_WIDTH = 15 * 0.18;                            // 今天的板子总宽，鼠标的让位从它算起
const board = new THREE.Group(); scene.add(board);
const roundedSlab = (w, d, r, hgt) => { const sh = new THREE.Shape(), x = w / 2, y = d / 2; sh.moveTo(-x + r, -y); sh.lineTo(x - r, -y); sh.quadraticCurveTo(x, -y, x, -y + r); sh.lineTo(x, y - r); sh.quadraticCurveTo(x, y, x - r, y); sh.lineTo(-x + r, y); sh.quadraticCurveTo(-x, y, -x, y - r); sh.lineTo(-x, -y + r); sh.quadraticCurveTo(-x, -y, -x + r, -y);
  const g = new THREE.ExtrudeGeometry(sh, { depth: hgt, bevelEnabled: false, curveSegments: 6 }); g.rotateX(-Math.PI / 2); return g; };
// 几何体由 buildKeyboard 按布局数据重建（板子宽高随布局变），材质只建一次 —— 配色改的是材质。
const boardBase = new THREE.Mesh(new THREE.BufferGeometry(), flat('#22231f')); board.add(boardBase);
const KEYCAP = { plain: new THREE.Color('#fbfbf3'), mod: new THREE.Color('#e3dfce'), accent: new THREE.Color('#f2b25c') };
const keys = new Map<string, KeyCap>(), mouseColor = new THREE.Color('#fbfbf3'), hitColor = new THREE.Color('#b9d36b');
// 假敲的候选键（字母区）。换布局后要重算，所以放在这里由 buildKeyboard 填，不能在别处写死。
let AGENT_KEYS: string[] = [];
let kbLayout: LayoutId = '65', kbFacing: Facing = 'cat', kbWidth = KB65_WIDTH;
const MOUSE_AT = V(-1.795 + DESK_DX, 0, 1.08);
const mouseGroup = new THREE.Group(); mouseGroup.position.copy(MOUSE_AT); scene.add(mouseGroup);
// Which paw works the mouse, and which way the desk set is laid out. The picture mirrors its owner: a mouse in the owner's right
// hand sits on the left of the picture. For a left-handed mouse the keyboard and mouse swap sides, still centred on the cat together.
let MOUSE_PAW = 'L', DESK_DIR = 1;
// 键帽三档：回车 / `~ 是强调色，宽键和 Alt/Ctrl/⌘ 是修饰键，其余是普通键。
function keyTone(code: string, w: number) {
  return code === 'Enter' || code === 'Backquote' || code === 'NumpadEnter' ? KEYCAP.accent
    : (w > 1 && code !== 'Space') || /^(Alt|Meta|Control)/.test(code) ? KEYCAP.mod : KEYCAP.plain;
}
// 按布局数据把键帽建出来。换布局时先拆旧的：几何体尺寸各不相同，不能复用。
function buildKeyboard(id: LayoutId) {
  const L = LAYOUTS[id] || LAYOUTS['65'];
  kbLayout = LAYOUTS[id] ? id : '65';
  const rows = L.rows, n = rows.length, unit = L.unit;
  const W = rows.reduce((m, r) => Math.max(m, r.reduce((a, k) => a + k[1], 0)), 0);
  KB.unit = unit; kbWidth = W * unit;
  KB.z0 = KB_NEAR_Z - n * unit;        // 靠近猫的那条边（plainTap / reachGoal 拿它当基准）
  for (const k of keys.values()) { board.remove(k.mesh); k.mesh.geometry.dispose(); (k.mesh.material as THREE.Material).dispose(); }
  keys.clear();
  boardBase.geometry.dispose();
  boardBase.geometry = roundedSlab(W * unit + 0.2, n * unit + 0.2, 0.11, 0.1);
  rows.forEach((row, r) => { let x = 0; row.forEach(([code, w, label, span = 1]) => {
    // 键位记的是「板子自己的坐标」：键盘面朝猫，所以排首（`~）在 +x（屏幕右边）、
    // 第 0 排（数字排 / F 排）在 +z（靠近镜头）。
    const lx = (W / 2 - (x + w / 2)) * unit, lz = (n / 2 - r - 0.5) * unit - (span - 1) * unit / 2;
    x += w;
    if (!code) return;                 // 空位：只占宽度，不建键帽
    const mesh = new THREE.Mesh(roundedSlab(w * unit - 0.03, span * unit - 0.03, 0.035, 0.09), flat('#fbfbf3')); mesh.geometry.translate(0, -0.045, 0);
    mesh.position.set(lx, 0.145, lz); board.add(mesh);
    keys.set(code, { code, label, mesh, base: keyTone(code, w), ox: lx, oz: lz, x: 0, z: 0, down: false, glow: 0 });
  }); });
  AGENT_KEYS = [...keys.keys()].filter(c => /^Key[A-Z]$/.test(c));
  syncKeyboard();
}
// 板子的位置、朝向、左右手布局 —— 任何一项变了都走这里。
// 键帽的世界坐标也在这里算（前爪落点、命中判定、假敲、标签气泡读的都是 k.x / k.z），
// 用的是跟 three 同一套 sin/cos，所以爪子永远落在画面对应的键上。
function syncKeyboard() {
  const depth = LAYOUTS[kbLayout].rows.length * KB.unit;
  board.position.x = DESK_DX * DESK_DIR;
  board.position.z = KB_NEAR_Z - depth / 2;
  board.rotation.y = kbFacing === 'viewer' ? Math.PI : 0;
  const c = Math.cos(board.rotation.y), s = Math.sin(board.rotation.y);
  keys.forEach(k => { k.x = board.position.x + k.ox * c + k.oz * s; k.z = board.position.z - k.ox * s + k.oz * c; });
  // 板子变宽了就把鼠标往外推同样多，别让它们叠在一起（65% 时多出来的是 0，位置不变）。
  MOUSE_AT.x = (DESK_DX - 1.795 - Math.max(0, (kbWidth - KB65_WIDTH) / 2)) * DESK_DIR;
}
function setHanded(leftMouse) {
  DESK_DIR = leftMouse ? -1 : 1; MOUSE_PAW = leftMouse ? 'R' : 'L';
  syncKeyboard();
}
// Touch-typing hands: these keys belong to the left hand, everything else to the right. The keyboard faces the cat, so the
// owner's left hand is the paw on the right of the picture; when the board is turned to face the viewer that flips back.
const LEFT_HAND = new Set(['Escape', 'F1', 'F2', 'F3', 'F4', 'F5', 'Backquote', 'Digit1', 'Digit2', 'Digit3', 'Digit4', 'Digit5', 'Tab', 'KeyQ', 'KeyW', 'KeyE', 'KeyR', 'KeyT', 'CapsLock', 'KeyA', 'KeyS', 'KeyD', 'KeyF', 'KeyG', 'ShiftLeft', 'KeyZ', 'KeyX', 'KeyC', 'KeyV', 'KeyB', 'ControlLeft', 'AltLeft', 'MetaLeft']);
const pawFor = code => (LEFT_HAND.has(code) === (kbFacing === 'cat')) ? 'R' : 'L';
buildKeyboard('65');
const mouseBody = new THREE.Mesh(new THREE.SphereGeometry(0.3, 24, 16), flat('#fbfbf3')); mouseBody.scale.set(0.7, 0.42, 1.2); mouseBody.position.y = 0.1; mouseGroup.add(mouseBody);
const mouseRim = new THREE.Mesh(mouseBody.geometry, back('#1c1d1a')); mouseRim.scale.set(0.77, 0.47, 1.27); mouseRim.position.y = 0.1; mouseGroup.add(mouseRim);
const mouseBtn = new THREE.Mesh(new THREE.BoxGeometry(0.018, 0.02, 0.16), flat('#1c1d1a')); mouseBtn.position.set(0, 0.215, 0.24); mouseGroup.add(mouseBtn);
const mouseWheel = new THREE.Mesh(new THREE.BoxGeometry(0.04, 0.03, 0.09), flat('#f2b25c')); mouseWheel.position.set(0, 0.222, 0.16); mouseGroup.add(mouseWheel);

/* ---------- 桌具配色（键托 / 键帽 / 鼠标） ---------- */
//
// 这三个颜色是**全局**的，不跟着皮肤走 —— 桌子是桌子，猫是猫，
// 换一件毛色不该把用户的桌子也换掉。
//
// 键帽分三档：普通键、修饰键（宽的那些、还有 Alt/Ctrl/⌘）、强调键
// （回车和 `~`）。后两档**不是**让用户单独挑的，而是从键帽主色推出来的 ——
// 让用户挑三个相近的颜色，很容易挑出一套脏兮兮的键盘。
//
// 派生规则是「差值搬运」：把「键帽相对默认键帽变了多少」搬到其它档位上。
//
// ⚠️ 为什么不用「直接按公式算」：
//   默认的 #e3dfce / #f2b25c 是当初手调的，不是任何公式的自然产物 ——
//   直接算的话，键帽还是默认色时也还原不回今天的样子（差个两三个色阶）。
//   差值搬运保证：键帽没动过时，派生色**逐字节等于**今天的样子；
//   用户改了键帽，派生色才跟着一起动。
const DESK_DEFAULT = { cap: '#fbfbf3', tray: '#22231f', mouse: '#fbfbf3' };
// 派生档位的默认色 —— 今天的键盘就是这个配色，一个像素都不能变。
const DESK_MOD_DEFAULT = '#e3dfce';
const DESK_ACCENT_DEFAULT = '#f2b25c';
// 当前生效的桌具配色。
const DESK = { cap: DESK_DEFAULT.cap, tray: DESK_DEFAULT.tray, mouse: DESK_DEFAULT.mouse };

// 颜色 → HSL。THREE 的 getHSL 给的 h 是 0..1，这里换成角度（0..360），
// 和调色盘的习惯一致。
const _hslTmp = new THREE.Color();
function toHsl(hex) {
  _hslTmp.set(hex);
  const o = { h: 0, s: 0, l: 0 };
  _hslTmp.getHSL(o);
  return { h: o.h * 360, s: o.s, l: o.l };
}
function fromHsl(h, s, l) {
  _hslTmp.setHSL(((h % 360) + 360) / 360, s, l);
  return '#' + _hslTmp.getHexString();
}
// 色相差走最短的那条路 —— 350° 和 10° 只差 20°，不是 340°。
function hueDelta(a, b) {
  let d = (a - b) % 360;
  if (d > 180) d -= 360;
  if (d < -180) d += 360;
  return d;
}
// 颜色必须认得住 —— 只收 #rgb / #rrggbb，别的（'red'、null、乱码）一律退回默认值。
function validHex(v, fallback) {
  if (typeof v !== 'string') return fallback;
  const s = v.trim().toLowerCase();
  if (/^#[0-9a-f]{6}$/.test(s)) return s;
  if (/^#[0-9a-f]{3}$/.test(s)) return '#' + s[1] + s[1] + s[2] + s[2] + s[3] + s[3];
  return fallback;
}
const DESK_HSL_REF = {
  cap: toHsl(DESK_DEFAULT.cap),
  mod: toHsl(DESK_MOD_DEFAULT),
  accent: toHsl(DESK_ACCENT_DEFAULT),
};

// 从键帽主色推出另外两档键帽。
//
// 修饰键：色相、明度都跟着键帽走 —— 键帽是红的，修饰键就不该是绿的。
//   饱和度保留自己的（修饰键本来就该灰一点）。
//
// 强调键（回车、`~`）：**色相不跟着走** —— 强调色是这套键盘的固定身份
//   （一个暖橙），跟着键帽转的话，浅蓝键帽会配出荧光绿的回车键，很难看。
//   只让明度跟着走，而且是不对称的：键帽变暗时强调键暗得少一点
//   （不然深色键盘上的回车键会糊成一个黑点），键帽变亮时多暗一点。
//
// 灰色/白色没有可靠的色相 —— 这时色相差按 0 算，
// 否则「选了个白键帽」会把修饰键转成莫名其妙的洋红。
function deriveKeycaps(capHex) {
  // 键帽就是默认色时，直接用默认的档位色 —— 一个字节都不差。
  // （HSL 往返不是无损的，走一遍公式会差个两三个色阶。）
  if (capHex === DESK_DEFAULT.cap) {
    return { plain: DESK_DEFAULT.cap, mod: DESK_MOD_DEFAULT, accent: DESK_ACCENT_DEFAULT };
  }
  const b = toHsl(capHex);
  const ref = DESK_HSL_REF.cap;
  const dh = (b.s < 0.08 || ref.s < 0.08) ? 0 : hueDelta(b.h, ref.h);
  const dl = b.l - ref.l;
  return {
    plain: capHex,
    mod: fromHsl(DESK_HSL_REF.mod.h + dh, DESK_HSL_REF.mod.s,
      Math.max(0.10, Math.min(0.97, DESK_HSL_REF.mod.l + dl))),
    accent: fromHsl(DESK_HSL_REF.accent.h, DESK_HSL_REF.accent.s,
      Math.max(0.35, Math.min(0.85, DESK_HSL_REF.accent.l + dl * (dl < 0 ? 0.35 : 0.5)))),
  };
}

// 按压高亮：默认取皮肤的眼睛色（这是有意的萌点 —— 键盘会发猫眼睛的光）。
// 但如果键帽和高亮太接近，按下去就看不见了 —— 这时把高亮往相反的
// 明度推一点，保证「按下去有反应」。
const HIT_MIN_GAP = 0.2;
let hitEye = '#b9d36b';
function setHitColor(eyeHex) {
  hitEye = validHex(eyeHex, hitEye);
  applyHitContrast();
}
function applyHitContrast() {
  const h = toHsl(hitEye), c = toHsl(DESK.cap);
  if (Math.abs(h.l - c.l) >= HIT_MIN_GAP) { hitColor.set(hitEye); return; }
  // 往远离键帽的方向推，推到刚好能看清为止。
  const l = c.l > 0.5 ? Math.max(0, c.l - HIT_MIN_GAP) : Math.min(1, c.l + HIT_MIN_GAP);
  hitColor.set(fromHsl(h.h, h.s, l));
}

// 把桌具配色刷到 3D 场景上。
//
// 键帽的档位在建键盘时就定好了（哪个是修饰键、哪个是回车），
// 每颗键帽的 base 指向 KEYCAP 里的**同一个** Color 对象 —— 所以这里
// 改一次 KEYCAP，六十来颗键帽全都跟着变，不用一颗一颗重算。
function applyDeskColors(desk) {
  const d = desk || {};
  DESK.cap = validHex(d.cap, DESK_DEFAULT.cap);
  DESK.tray = validHex(d.tray, DESK_DEFAULT.tray);
  DESK.mouse = validHex(d.mouse, DESK_DEFAULT.mouse);

  const caps = deriveKeycaps(DESK.cap);
  KEYCAP.plain.set(caps.plain);
  KEYCAP.mod.set(caps.mod);
  KEYCAP.accent.set(caps.accent);

  boardBase.material.color.set(DESK.tray);
  mouseColor.set(DESK.mouse);
  // 鼠标身的颜色平时是每帧从 mouseColor 拷过去的 —— 这里也直接写一遍，
  // 免得改完色要等下一帧才看到（改色的那一瞬间会有一次「没反应」）。
  mouseBody.material.color.copy(mouseColor);
  // 鼠标的圈边和按键是「描边」，跟键托一个色系 —— 键托什么色，
  // 鼠标边就是什么色。默认时 #22231f × 0.84 = 今天的 #1c1d1a。
  const rim = new THREE.Color(DESK.tray).multiplyScalar(0.84);
  mouseRim.material.color.copy(rim);
  mouseBtn.material.color.copy(rim);
  mouseWheel.material.color.set(caps.accent);
  applyHitContrast();
  return { cap: DESK.cap, tray: DESK.tray, mouse: DESK.mouse, mod: caps.mod, accent: caps.accent };
}

/* ---------- the cat: one flowing body, an oval head, oval-ended legs, and a tail that grows out of the hip ---------- */
const cat = new THREE.Group(); cat.position.set(0, 0, 0.08); scene.add(cat);
const ball = (r, mat, sx = 1, sy = 1, sz = 1) => { const m = new THREE.Mesh(new THREE.SphereGeometry(r, 40, 28), mat); m.scale.set(sx, sy, sz); return m; };
const add = (parent, mesh, x, y, z) => { mesh.position.set(x, y, z); parent.add(mesh); return mesh; };
const spline = pts => { const c = new THREE.SplineCurve(pts.map(([a, b]) => new THREE.Vector2(a, b))); const table = c.getPoints(120); return y => { let k = 0; while (k < table.length - 2 && table[k + 1].x < y) k++; const a = table[k], b = table[k + 1], f = clamp((y - a.x) / Math.max(1e-6, b.x - a.x), 0, 1); return a.y + (b.y - a.y) * f; }; };
// The body is a single lofted surface: at each height an ellipse with its own width, depth and forward offset.
const BODY_H = 2.5;                                   // the neck continues up inside the head, so no gap can open behind it
const halfW = spline([[0, 0.86], [0.07, 0.9], [0.3, 1.0], [0.62, 1.03], [0.95, 0.93], [1.3, 0.75], [1.6, 0.58], [1.85, 0.47], [2.02, 0.41], [BODY_H, 0.37]]);
// Front and back outlines seen from the side: an upright chest and a full, rounded back down to the rump.
const frontZ = spline([[0, 0.4], [0.07, 0.43], [0.3, 0.5], [0.6, 0.54], [0.95, 0.52], [1.3, 0.48], [1.6, 0.46], [1.9, 0.42], [2.02, 0.4], [BODY_H, 0.36]]);
const backZ = spline([[0, -1.14], [0.07, -1.19], [0.3, -1.32], [0.6, -1.38], [0.95, -1.24], [1.3, -1.0], [1.6, -0.76], [1.9, -0.56], [2.02, -0.5], [BODY_H, -0.44]]);
const halfD = y => (frontZ(y) - backZ(y)) / 2, midZ = y => (frontZ(y) + backZ(y)) / 2;
const upper = new THREE.Group(); cat.add(upper);            // chest and head lean; the feet and tail stay put
const torso = new THREE.Group(); upper.add(torso);
let NECK_W = 1, SHOULDER_W = 1, builtNeck = -1;
const bodyMesh = new THREE.Mesh(new THREE.BufferGeometry(), new THREE.MeshBasicMaterial({ color: 0x101010, side: THREE.DoubleSide })); torso.add(bodyMesh); M.body = bodyMesh.material;
function buildBody() {
  if (builtNeck === NECK_W + SHOULDER_W * 100) return; builtNeck = NECK_W + SHOULDER_W * 100; bodyMesh.geometry.dispose();
  bodyMesh.geometry = new ParametricGeometry((u, v, out) => { const y = v * BODY_H, a = u * Math.PI * 2, close = Math.sqrt(1 - (1 - Math.min(1, y / 0.12)) ** 2), f = (1 + (NECK_W - 1) * smooth(1.15, 1.95, y)) * (1 + (SHOULDER_W - 1) * smooth(0.55, 1.4, y) * (1 - smooth(1.6, 2.25, y))) * (1 + 0.34 * smooth(1.72, 2.2, y)), g = 1 + (f / (1 + 0.34 * smooth(1.72, 2.2, y)) - 1) * 0.3; const top = 1 - 0.8 * smooth(2.17, 2.46, y);   /* the hidden top of the neck narrows to a point so it can never poke out of the head */ out.set(Math.cos(a) * halfW(y) * f * close * top, y, midZ(y) + 0.1 * (1 - top) + Math.sin(a) * halfD(y) * g * close * top); }, 56, 44);
  // 躯干的 UV 水平方向必须和**头部球体**保持一致，否则皮肤编辑器里
  // 「画布左边 = 猫的左边」这个直觉只在头部成立、在身体上却是反的
  // （在身体左边画一笔，预览里却跑到猫的右边去）。
  //
  // 为什么两个部位天生相反：
  //   ParametricGeometry（躯干）  u=0 → 世界 +X → 屏幕**右**
  //   SphereGeometry（头部）      u=0 → 世界 -X → 屏幕**左**
  //   两者的「正面」都在 u=0.25，所以差的就是左右那一半。
  //
  // 修法：把躯干的 u 绕「正面 u=0.25」镜像一次 —— u' = (0.5 - u) mod 1
  //   正面 0.25 → 0.25（不变）   背面 0.75 → 0.75（不变）
  //   屏幕左边 0 → 0            屏幕右边 0.5 → 0.5
  //
  // ⚠ 只改 UV、**不动顶点**：躯干横截面是绕 Y 轴的椭圆（关于 z 轴对称），
  //   改顶点虽然形状一样，但会把三角形绕向翻过来。改 UV 没这个问题。
  const uv = bodyMesh.geometry.attributes.uv;
  for (let i = 0; i < uv.count; i++) uv.setX(i, (0.5 - uv.getX(i) + 1) % 1);
  uv.needsUpdate = true;
}
const chest = add(torso, ball(1, M.patch, 0.3, 0.5, 0.16), 0, 1.22, 0.4);
const hindFeet = [-1, 1].map(s => {
  const g = new THREE.Group(); g.position.set(s * 0.6, 0.1, 0.25); cat.add(g);
  const rim = add(g, ball(1, M.line, 0.216, 0.118, 0.325), 0, -0.012, 0.022);
  // The hind paw gets its own material so it can carry a texture like the
  // forelegs do. It used to share M.patch with the front feet.
  const footMat = flat('#101010');
  const foot = add(g, ball(1, footMat, 0.2, 0.11, 0.31), 0, 0, 0);
  foot.renderOrder = 1; rim.renderOrder = 0;
  return { group: g, rim, foot, footMat, side: s < 0 ? 'HL' : 'HR' };
});

const HEAD_R = [0.86, 0.66, 0.7];
upper.matrixAutoUpdate = false;                              // the chest leans by shearing, so its base never leaves the desk
const headFix = new THREE.Group(); headFix.matrixAutoUpdate = false; upper.add(headFix);   // undoes the shear so the head keeps its shape
const head = new THREE.Group(); head.position.set(0, 2.3, 0.1); headFix.add(head);
// Texture resolution. 256 is enough for the built-in coats; 512 gives the
// custom-skin painter room for fine strokes without them turning to mush.
// The user picks one in the skin editor, so this has to be changeable at
// runtime — which means the canvases are re-created, not just resized.
//
// Each texture keeps its artwork in a SOURCE canvas at the higher of the two
// resolutions. Switching between 256 and 512 then just re-scales the source
// onto a fresh canvas, so a stroke made at 512 is not thrown away when the
// user drops back to 256 to save memory.
const TEX_SIZES = [256, 512];
const TEX_MAX = 512;
let TEX = 256;
const mkTex = () => {
  const c = document.createElement('canvas'); c.width = c.height = TEX;
  const src = document.createElement('canvas'); src.width = src.height = TEX_MAX;
  const g = ctx2d(c), srcCtx = ctx2d(src);
  return { g, t: new THREE.CanvasTexture(c), src: srcCtx, srcCanvas: src };
};
// Scale a source canvas down (or up) onto a target context.
const blitCanvas = (srcCtx, dstCtx, size) => {
  dstCtx.clearRect(0, 0, size, size);
  dstCtx.drawImage(srcCtx.canvas, 0, 0, TEX_MAX, TEX_MAX, 0, 0, size, size);
};
const bodyTex = mkTex(), headTex = mkTex(); M.body.map = bodyTex.t; M.head = new THREE.MeshBasicMaterial({ map: headTex.t }); M.tail = flat('#101010');
// One texture per leg, plus one for the tail. The tail's UV runs along its
// length, so a tail texture is a strip that wraps the tail from root to tip.
const legTexes = { FL: mkTex(), FR: mkTex(), HL: mkTex(), HR: mkTex() };
const tailTex = mkTex();
// u runs round the cat (0.25 = facing the viewer, 0.75 = the back), v runs bottom to top
add(head, ball(1, M.head, HEAD_R[0], HEAD_R[1], HEAD_R[2]), 0, 0, 0);
const tongue = add(head, ball(1, new THREE.MeshBasicMaterial({ color: '#f08a98' }), 0.06, 0.085, 0.04), 0.02, -0.36, 0.6); tongue.visible = false;
const muzzle = add(head, ball(1, M.patch, 0.13, 0.08, 0.1), 0, -0.4, 0.5);
for (const k of ['eye', 'pupil', 'stripe', 'inner']) M[k].side = THREE.DoubleSide;

// Ears: a solid rounded form whose base sits inside the head, so the outline runs from head to ear without a step.
const earR = spline([[0, 0.3], [0.12, 0.285], [0.32, 0.22], [0.48, 0.13], [0.56, 0.062], [0.588, 0]]), EAR_H = 0.588, EAR_T = 0.5;
const earGeo = new THREE.LatheGeometry(Array.from({ length: 29 }, (_, i) => new THREE.Vector2(Math.max(0, earR(i / 28 * EAR_H)), i / 28 * EAR_H)), 32);
// The inner marking is a strip of the ear's own front surface, lifted a hair so it never floats.
const earInnerGeo = new ParametricGeometry((u, v, out) => { const y = mix(0.1, 0.47, v), r = earR(y), a = (u - 0.5) * 2 * 0.72 * Math.sqrt(Math.max(0, 1 - v ** 5)) * (0.72 + 0.28 * Math.min(1, v * 6)); out.set(r * Math.sin(a), y, r * Math.cos(a) * EAR_T + 0.007); }, 20, 28);
const ears = [-1, 1].map(s => { const g = new THREE.Group(); g.position.set(s * 0.46, 0.3, -0.04); g.rotation.z = -s * 0.24; head.add(g);
  M.ear = M.ear || new THREE.MeshBasicMaterial({ color: 0x101010, side: THREE.DoubleSide }); const ear = new THREE.Mesh(earGeo, M.ear); ear.scale.z = EAR_T; g.add(ear);
  const inner = new THREE.Mesh(earInnerGeo, M.inner); inner.renderOrder = 3; g.add(inner); return g; });

// A patch is a small ellipse wrapped onto the head's surface, so eyes and markings sit on the face from every angle.
const PR = 6, PS = 32;
function makePatch(mat, order) {
  const geo = new THREE.BufferGeometry(), index: number[] = [];
  geo.setAttribute('position', new THREE.BufferAttribute(new Float32Array((1 + PR * PS) * 3), 3));
  for (let k = 0; k < PS; k++) index.push(0, 1 + k, 1 + (k + 1) % PS);
  for (let r = 0; r < PR - 1; r++) for (let k = 0; k < PS; k++) { const a = 1 + r * PS + k, b = 1 + r * PS + (k + 1) % PS, c = a + PS, d = b + PS; index.push(a, c, b, b, c, d); }
  geo.setIndex(index); const mesh = new THREE.Mesh(geo, mat); mesh.renderOrder = order; mesh.frustumCulled = false; head.add(mesh); return mesh;
}
const onHead = (x, y, z, lift, out, n) => { const k = 1 / Math.sqrt((x / HEAD_R[0]) ** 2 + (y / HEAD_R[1]) ** 2 + (z / HEAD_R[2]) ** 2); x *= k; y *= k; z *= k;
  const nx = x / HEAD_R[0] ** 2, ny = y / HEAD_R[1] ** 2, nz = z / HEAD_R[2] ** 2, nl = Math.hypot(nx, ny, nz); out.setXYZ(n, x + nx / nl * lift, y + ny / nl * lift, z + nz / nl * lift); };
function fillPatch(mesh, cx, cy, rx, ry, turn, lift) {
  cx = clamp(cx, -0.78, 0.78); cy = clamp(cy, -0.58, 0.58);
  const pos = mesh.geometry.attributes.position, inside = Math.max(0.03, 1 - (cx / HEAD_R[0]) ** 2 - (cy / HEAD_R[1]) ** 2), cz = HEAD_R[2] * Math.sqrt(inside);
  // tangent directions at the centre: along x and along y on the ellipsoid
  let ax = 1, az = -(cx / HEAD_R[0] ** 2) / (cz / HEAD_R[2] ** 2), al = Math.hypot(ax, az); ax /= al; az /= al;
  let by = 1, bz = -(cy / HEAD_R[1] ** 2) / (cz / HEAD_R[2] ** 2), bl = Math.hypot(by, bz); by /= bl; bz /= bl;
  const co = Math.cos(turn), si = Math.sin(turn);
  onHead(cx, cy, cz, lift, pos, 0);
  for (let r = 1; r <= PR; r++) for (let k = 0; k < PS; k++) { const a = k / PS * Math.PI * 2, u = Math.cos(a) * rx * r / PR, v = Math.sin(a) * ry * r / PR, lx = u * co - v * si, ly = u * si + v * co;
    onHead(cx + ax * lx, cy + by * ly, cz + az * lx + bz * ly, lift, pos, 1 + (r - 1) * PS + k); }
  pos.needsUpdate = true;
}
M.mouth = onFace('#d8667c', 2); const mouth = makePatch(M.mouth, 4); mouth.visible = false;
const eyes = [-1, 1].map(s => {
  // 每只眼的上眼睑压片独立材质：右侧可与额头的深色斜斑同色融合，避免戳出白杠。
  const browMat = onFace('#101010', 3);
  return { s, iris: makePatch(M.eye, 3), pupil: makePatch(M.pupil, 4), lid: makePatch(M.lid, 5), blush: makePatch(M.blush, 2), browMat, brow: makePatch(browMat, 6) };
});
const stripes = [-0.2, 0, 0.2].map(x => ({ x, mesh: makePatch(M.stripe, 3) }));

// Whiskers: three separate hairs per side, each rooted at its own spot on the cheek; light over the face, coat-dark beyond it.
const whiskers: { s: number; i: number; pivot: THREE.Group }[] = [];
for (const s of [-1, 1]) for (let i = 0; i < 3; i++) {
  const pivot = new THREE.Group(); head.add(pivot);
  const pts = new THREE.QuadraticBezierCurve3(V(0, 0, 0), V(s * 0.24, 0.005, 0), V(s * 0.44, -0.075, 0)).getPoints(14);
  pivot.add(new THREE.Mesh(new THREE.TubeGeometry(new THREE.CatmullRomCurve3(pts.slice(0, 7)), 8, 0.008, 5), M.whisker));
  pivot.add(new THREE.Mesh(new THREE.TubeGeometry(new THREE.CatmullRomCurve3(pts.slice(6)), 10, 0.008, 5), M.whiskerOut));
  whiskers.push({ s, i, pivot });
}

/* ---------- 怒意标记（头顶那个漫画式的「怒」） ---------- */
//
// 敲得太快的时候猫会生气：头顶冒出一个怒气符号，尾巴开始砸桌子。
// 这个符号由四段圆弧拼成 —— 四段弧各占一个象限，缺口都朝着中心，
// 合起来就是一个漫画里常见的「怒」记号。
//
// 每段弧都是两层：红色的本体 + 略粗一点的黑色描边层。
// 描边层用 back()（BackSide）材质，从正面看是圆环内侧那圈背面，
// 正好在红色外面镶一圈黑边 —— 不用额外做多边形描边。
const angerMark = new THREE.Group();
angerMark.visible = false;
angerMark.position.set(0.56, 0.44, 0.48);
angerMark.rotation.y = 0.35;
head.add(angerMark);
{
  const markRed = flat('#ef233c'), markEdge = back('#1c1d1a');
  for (const [sx, sy] of [[-1, 1], [1, 1], [-1, -1], [1, -1]]) {
    const arc = new THREE.Mesh(new THREE.TorusGeometry(0.085, 0.024, 6, 10, Math.PI * 0.55), markRed);
    arc.position.set(sx * 0.11, sy * 0.11, 0);
    // 每段弧要转到「缺口朝着中心」的方向 —— 转角由它落在哪个象限决定。
    arc.rotation.z = sx > 0 ? (sy > 0 ? Math.PI : Math.PI * 0.5) : (sy > 0 ? Math.PI * 1.5 : 0);
    angerMark.add(arc);
    const edge = new THREE.Mesh(new THREE.TorusGeometry(0.085, 0.034, 6, 10, Math.PI * 0.55), markEdge);
    edge.position.copy(arc.position);
    edge.rotation.copy(arc.rotation);
    angerMark.add(edge);
  }
}

/* ---------- 耳机（戴上耳机模式时戴在头上） ---------- */
//
// 耳机是「戴」在脑袋上的：一条半圆的箍 + 左右两个耳罩。
// 耳罩用 Torus 做成中间镂空的圈（这样能看见一圈内沿），
// 外面再套一个略大的 Cylinder 当作罩体，罩体用 back() 材质描边。
//
// ⚠️ 为什么用 back() 而不是单独做一圈描边网格：
//   back() 是 BackSide 材质，从正面看正好是「背面那一圈」，
//   套在本体外面就等于一圈黑边 —— 跟上面的怒气符号同一个套路。
const hpGroup = new THREE.Group();
hpGroup.visible = false;
head.add(hpGroup);
{
  // 箍：绕过头顶的半圈（开口朝下）。
  const bandGeo = new THREE.TorusGeometry(0.90, 0.068, 12, 32, Math.PI * 0.94);
  const band = new THREE.Mesh(bandGeo, flat('#2d3138'));
  band.position.set(0, 0.05, 0.02);
  band.rotation.z = Math.PI * 0.03;
  hpGroup.add(band);
  const bandOut = new THREE.Mesh(new THREE.TorusGeometry(0.90, 0.084, 10, 32, Math.PI * 0.94), back('#1c1d1a'));
  bandOut.position.copy(band.position);
  bandOut.rotation.copy(band.rotation);
  hpGroup.add(bandOut);

  const padGeo = new THREE.TorusGeometry(0.21, 0.082, 12, 24);   // 软垫
  const cupGeo = new THREE.CylinderGeometry(0.23, 0.20, 0.13, 24); // 罩体
  const cupOutGeo = new THREE.CylinderGeometry(0.25, 0.22, 0.15, 24);
  const ringGeo = new THREE.TorusGeometry(0.14, 0.022, 8, 24);   // 罩面上的装饰圈
  for (const side of [-1, 1]) {
    const pad = new THREE.Mesh(padGeo, flat('#23252a'));
    pad.rotation.y = Math.PI / 2;
    pad.position.set(0.87 * side, 0.01, 0.02);
    hpGroup.add(pad);
    const cup = new THREE.Mesh(cupGeo, flat('#ff6b7a'));
    cup.rotation.z = Math.PI / 2;
    cup.position.set(0.94 * side, 0.01, 0.02);
    hpGroup.add(cup);
    const cupOut = new THREE.Mesh(cupOutGeo, back('#1c1d1a'));
    cupOut.rotation.z = Math.PI / 2;
    cupOut.position.copy(cup.position);
    hpGroup.add(cupOut);
    const ring = new THREE.Mesh(ringGeo, flat('#ffd166'));
    ring.rotation.y = Math.PI / 2;
    ring.position.set(1.01 * side, 0.01, 0.02);
    hpGroup.add(ring);
  }
}
// ---------- 圣诞装扮 ----------
//
// 圣诞猫戴的那顶帽子和围巾。
//
// ⚠️ 为什么是立体件而不是画进贴图：
//   帽身是锥体、绒球是球体，贴图画不出来；
//   而且帽子要跟着头转（挂在 head 组上），围巾挂在 upper 上 —— 身子前倾时两者相对位置不同。
//
// 平时隐藏，只有穿上「圣诞猫」那套皮肤时才显示（见 applySkin 里的 isXmas）。
const xmasHat = new THREE.Group();
xmasHat.visible = false;
head.add(xmasHat);
{
  const brim = new THREE.Mesh(new THREE.TorusGeometry(0.56, 0.125, 12, 24), flat('#ffffff'));
  brim.rotation.x = Math.PI / 2;
  brim.rotation.y = -0.16;
  brim.position.set(-0.03, 0.54, -0.02);
  xmasHat.add(brim);
  const brimOut = new THREE.Mesh(new THREE.TorusGeometry(0.56, 0.142, 10, 24), back('#1c1d1a'));
  brimOut.position.copy(brim.position);
  brimOut.rotation.copy(brim.rotation);
  xmasHat.add(brimOut);

  const cone = new THREE.Mesh(new THREE.ConeGeometry(0.50, 0.96, 20), flat('#d62828'));
  cone.position.set(0.10, 0.98, -0.06);
  cone.rotation.z = -0.32;
  cone.rotation.x = -0.10;
  xmasHat.add(cone);
  const coneOut = new THREE.Mesh(new THREE.ConeGeometry(0.525, 0.99, 20), back('#1c1d1a'));
  coneOut.position.copy(cone.position);
  coneOut.rotation.copy(cone.rotation);
  xmasHat.add(coneOut);

  const pom = new THREE.Mesh(new THREE.SphereGeometry(0.16, 14, 12), flat('#ffffff'));
  pom.position.set(0.29, 1.43, -0.11);
  xmasHat.add(pom);
  const pomOut = new THREE.Mesh(new THREE.SphereGeometry(0.18, 12, 10), back('#1c1d1a'));
  pomOut.position.copy(pom.position);
  xmasHat.add(pomOut);
}

const xmasScarf = new THREE.Group();
xmasScarf.visible = false;
upper.add(xmasScarf);
{
  const collar = new THREE.Mesh(new THREE.TorusGeometry(0.60, 0.105, 10, 24), flat('#d62828'));
  collar.rotation.x = Math.PI / 2;
  collar.position.set(0, 1.62, 0.08);
  xmasScarf.add(collar);
  const stripe = new THREE.Mesh(new THREE.TorusGeometry(0.605, 0.108, 8, 24, Math.PI * 0.45), flat('#1f6f43'));
  stripe.rotation.x = Math.PI / 2;
  stripe.rotation.z = Math.PI * 0.28;
  stripe.position.copy(collar.position);
  xmasScarf.add(stripe);
  const bell = new THREE.Mesh(new THREE.SphereGeometry(0.11, 12, 10), flat('#ffd166'));
  bell.position.set(0, 1.50, 0.72);
  xmasScarf.add(bell);
  const bellOut = new THREE.Mesh(new THREE.SphereGeometry(0.128, 10, 8), back('#1c1d1a'));
  bellOut.position.copy(bell.position);
  xmasScarf.add(bellOut);
}
// 是否「正在放音乐」—— 放的时候耳机跟着节拍轻轻点头。
let hpPlaying = false;

/* A limb or tail is a "sausage": a tube whose thickness varies along its length and whose end is rounded. */
const SEG = 48, SIDES = 14, CAP = 5, RINGS = SEG + 1 + CAP;
function makeSausage(mat, order) {
  const geo = new THREE.BufferGeometry(), index: number[] = [];
  geo.setAttribute('position', new THREE.BufferAttribute(new Float32Array(RINGS * SIDES * 3), 3));
  // UV: u wraps around the tube, v runs from shoulder to paw. Needed so a single
  // leg can carry a striped (tabby / rune) texture while the others stay plain.
  const uv = new Float32Array(RINGS * SIDES * 2);
  for (let r = 0; r < RINGS; r++) for (let k = 0; k < SIDES; k++) { const n = (r * SIDES + k) * 2; uv[n] = k / (SIDES - 1); uv[n + 1] = r / (RINGS - 1); }
  geo.setAttribute('uv', new THREE.BufferAttribute(uv, 2));
  for (let r = 0; r < RINGS - 1; r++) for (let k = 0; k < SIDES; k++) { const a = r * SIDES + k, b = r * SIDES + (k + 1) % SIDES, c = a + SIDES, d = b + SIDES; index.push(a, b, c, b, d, c); }
  geo.setIndex(index); const mesh = new THREE.Mesh(geo, mat); mesh.frustumCulled = false; mesh.renderOrder = order; return mesh;
}
const sP = V(0, 0, 0), sT = V(0, 0, 0), sN = V(0, 0, 0), sB = V(0, 0, 0);
// Arc-length table for the current path, used to spread the V coordinate.
//
// Why this matters: the tail tapers from thick at the root to thin at the tip.
// If V were spread evenly over the ring indices, the same slice of texture
// would cover a lot of length near the root and very little near the tip —
// the stripes would bunch up at the tip. Spreading V by actual arc length
// makes one stripe occupy the same physical length everywhere.
const arcLen = new Float32Array(RINGS);
function shapeSausage(mesh: THREE.Mesh, path: THREE.Curve<THREE.Vector3>, radius: (t: number) => number, ref: THREE.Vector3, arcLengths?: Float32Array) {
  const pos = mesh.geometry.attributes.position; let n = 0, endR = 0;
  for (let r = 0; r < RINGS; r++) {
    let rad;
    if (r <= SEG) { const t = r / SEG; path.getPoint(t, sP); path.getTangent(t, sT); rad = radius(t); if (r === SEG) endR = rad; }
    else { const a = (r - SEG) / CAP * Math.PI / 2; path.getPoint(1, sP); path.getTangent(1, sT); sP.addScaledVector(sT, endR * Math.sin(a)); rad = endR * Math.cos(a); }
    sN.copy(ref).addScaledVector(sT, -ref.dot(sT)).normalize(); sB.crossVectors(sT, sN);
    for (let k = 0; k < SIDES; k++) { const a = k / SIDES * Math.PI * 2, c = Math.cos(a) * rad, d = Math.sin(a) * rad; pos.setXYZ(n++, sP.x + sN.x * c + sB.x * d, sP.y + sN.y * c + sB.y * d, sP.z + sN.z * c + sB.z * d); }
  }
  pos.needsUpdate = true;
  // Re-spread V by arc length when the caller asks for it (the tail does).
  if (arcLengths) {
    const uv = mesh.geometry.attributes.uv;
    for (let r = 0; r < RINGS; r++) for (let k = 0; k < SIDES; k++) { const n = (r * SIDES + k) * 2; uv.setY(n / 2, arcLengths[r]); }
    uv.needsUpdate = true;
  }
}
// Walk the path and record how much arc length each ring covers.
function measureArc(path, radius) {
  arcLen[0] = 0;
  const p0 = V(0, 0, 0), p1 = V(0, 0, 0);
  for (let r = 1; r <= SEG; r++) {
    path.getPoint((r - 1) / SEG, p0); path.getPoint(r / SEG, p1);
    arcLen[r] = arcLen[r - 1] + p0.distanceTo(p1);
  }
  // The rounded cap extends past the last point by roughly the end radius.
  const endR = radius(1);
  for (let r = SEG + 1; r < RINGS; r++) { const a = (r - SEG) / CAP * Math.PI / 2; arcLen[r] = arcLen[SEG] + endR * Math.sin(a); }
  const total = arcLen[RINGS - 1] || 1;
  for (let r = 0; r < RINGS; r++) arcLen[r] /= total;
  return arcLen;
}
const smooth = (a, b, v) => { const t = clamp((v - a) / (b - a), 0, 1); return t * t * (3 - 2 * t); };
const AX = V(1, 0, 0), AZ = V(0, 0, 1);

// ---------------------------------------------------------------------------
// Tail
//
// Shape: the tail starts inside the hip so it grows out of the body, is thick
// at the root and tapers to a round tip.
//
// The RESTING shape is a cat sitting on a desk with its tail dropping off the
// hip, sweeping out to the side, and then curling upward at the tip.
//
// The numbers are not hand-guessed. They came out of a small search that
// scored candidate curves by projecting them through the real camera
// (CAM = (0, 5.0, 10.2), fov 29) and asking three questions at once:
//
//   front — how much of the tail clears the body's silhouette? The body is
//           1.8 units wide, so a tail that stays inside x = 0.9 is invisible
//           from the angle the user actually looks at it from.
//   side  — does it read as a flowing line rather than a blob?
//   back  — is it still visible when the cat turns around?
//
// The shape that won every run drops to the desk at about a third of the way
// along, then sweeps out to x = 1.9 while rising to y = 0.78 — the classic
// "tail down, tip up" cat pose. Two independent random seeds converged on
// the same curve, which is a good sign that this is a genuine optimum rather
// than a lucky sample.
//
// The tip staying behind the hip (z ~ -0.7) is deliberate: a tail reaching
// forward would sit in front of the body and read as a second limb.
const TAIL_REST = [
  V(0.28, 0.52, -0.30),   // root, buried in the hip
  V(0.62, 0.44, -0.39),   // leaves the hip, dropping backwards
  V(0.96, 0.30, -0.54),   // sinks towards the desk
  V(1.30, 0.14, -0.72),   // lowest point, almost on the desk
  V(1.64, 0.28, -0.73),   // swings out and starts to lift
  V(1.98, 0.80, -0.70),   // tip curls up beside the shoulder
];
const tailCurve = new THREE.CatmullRomCurve3(TAIL_REST.map(q => q.clone()), false, 'catmullrom', 0.5);
const tail = makeSausage(M.tail, 1); cat.add(tail);
let TAIL_K = 1;
const tailRadius = t => 0.15 * TAIL_K * (1 + 0.8 * (1 - smooth(0, 0.15, t)) ** 2);
// The tail spreads its V coordinate by arc length, so a stripe covers the same
// physical length near the root and near the tip even though the tail tapers.
const buildTail = k => { TAIL_K = k; const rad = tailRadius; shapeSausage(tail, tailCurve, rad, AZ, measureArc(tailCurve, rad)); };
buildTail(1);
// Asleep, the tail comes down and lies flat on the desk beside the body —
// the same path, but with the upward curl at the tip undone.
const TAIL_DOWN = [
  V(0.28, 0.52, -0.30),
  V(0.62, 0.28, -0.43),
  V(0.96, 0.13, -0.62),
  V(1.32, 0.11, -0.80),
  V(1.66, 0.11, -0.86),
  V(1.98, 0.12, -0.84),
];
let tailDown = 0;
let tailWag = 0;
let tailBreath = 0;

// --- Tail motion ----------------------------------------------------------
// The tail is a DAMPED SPRING, not a wave generator.
//
// This matters more than it sounds. The first version drove the tail with a
// continuous sine wave whose amplitude followed the typing speed:
//
//     swing = sin(t / period) * amp
//
// That is wrong in two ways the user noticed immediately:
//
//   1. It never stops. The wave has its own period, so when the user stopped
//      typing the tail kept oscillating for as long as the sine wanted to —
//      "the animation is still running after I finished typing". The motion
//      belonged to a clock, not to the typing.
//   2. It read as a metronome, not as a whip. A real cat's tail does not
//      oscillate; it is *struck*. Each keystroke gives it a shove, the shove
//      travels down the tail, the tip whips over, and the whole thing winds
//      down under friction.
//
// So the model is now: every keystroke ADDS A KICK to a spring-damper.
//
//     a = -k * x - c * v        (the spring pulls back, friction bleeds off
//                                 the energy)
//     v += a * dt
//     x += v * dt
//
// The tail's position IS the spring's displacement. When the user stops
// typing there are no more kicks, friction takes over, and the tail coasts
// to rest on its own — exactly like a real tail.
//
// `tailKick()` is called from the key handler, so one keystroke = one kick.
// The kick alternates direction, which is what makes a run of keystrokes
// read as a left-right swish rather than a shove in one direction.
// The spring's natural period is 2π/sqrt(k) ≈ 1.4 s, which is about how
// fast a real cat's tail swings. The damping ratio is c / (2√k) ≈ 0.45,
// so the tail overshoots once or twice and then settles — it reads as
// "whipped" rather than "buzzing".
const TAIL_SPRING = 20;      // stiffness — sets how fast the tail swings back
const TAIL_DAMPING = 4.0;    // friction — sets how quickly it dies down
const TAIL_MAX_V = 3.2;     // clamp on the speed, so a burst of keys can't explode
// The swing is also clamped in POSITION. The tail is 1.7 units long, so
// 0.55 is a bit over a third of its length: a strong, clearly visible swish
// that still cannot leave the frame. Without this, a burst of keystrokes
// pushed the tip 3.8 units sideways and the tail swung clean off screen.
const TAIL_MAX_SWING = 0.55;

// How much of the bend follows the strict "perpendicular to the tail" rule,
// and how much is the cat's plain left-right axis. 0 = pure perpendicular,
// 1 = pure left-right. See poseTail() for why this is not 0.
//
// 0.25 was measured, not guessed. Projecting the tail tip through the real
// camera and moving it 0.40 units:
//     pure perpendicular  ->  front view  +2.0px sideways,  side view -37.4px
//     pure left-right     ->  front view +30.5px sideways,  side view  +4.4px
//     this 0.25 blend     ->  front view +30.4px sideways,  side view  -8.2px
// So the perpendicular rule alone moves the tail almost straight at the
// camera and it reads as "not moving at all". The blend keeps the front view
// fully legible while retaining a slice of true flex for the side view.
const BEND_PERP = 0.25;
// How far behind the root the tail's tip trails, in milliseconds. This is
// the whole "whip" feel: the base starts moving first, the tip catches up
// a beat later.
const TAIL_LAG_MS = 110;
// The cat's left-right axis, in world space. Precomputed so poseTail() does
// not allocate a Vector3 every frame.
const WORLD_X = V(1, 0, 0);

let tailPos = 0;            // the spring's displacement (= the tip offset)
let tailVel = 0;            // the spring's velocity
let tailKickDir = 1;        // which way the next kick pushes
let tailKickAt = -1e9;      // when the last kick landed

// Give the tail a shove. `power` scales with how hard the user is typing.
function tailKick(power, t) {
  // Alternate the direction, but not too rigidly: a real cat's tail does not
  // flip direction on every single key. Every third kick or so repeats the
  // previous direction, which breaks up the mechanical left-right pattern.
  if (t - tailKickAt > 260) tailKickDir = Math.random() < 0.5 ? -1 : 1;
  else if (Math.random() < 0.28) tailKickDir = -tailKickDir;
  tailKickAt = t;
  // Cap the shove by how much the tail has ALREADY swung in that direction.
  //
  // Without this the kicks piled up: ten keys in a second, most of them
  // pushing the same way, drove the tip almost four units sideways. The
  // tail did not whip, it flailed — and it left the frame. Measuring the
  // remaining headroom means a burst of typing pushes the tail out to its
  // limit and then just holds it there, which is both calmer and truer:
  // a cat being typed at hard holds its tail out, it does not flail.
  const headroom = tailKickDir > 0
    ? Math.max(0, TAIL_MAX_SWING - tailPos)
    : Math.max(0, TAIL_MAX_SWING + tailPos);
  const shove = Math.min(power, headroom * 4.5);
  tailVel += tailKickDir * shove;
}

// --- idle flick ------------------------------------------------------------
// Now and then the cat flicks its tail on its own, with no typing involved.
//
// The idle flick is NOT a kick into the spring — a kick would decay like the
// typing ones and read as "the tail wobbled". A deliberate flick has a shape:
// the tail swings OUT quickly, HOLDS at its extreme for a beat, and comes
// back. That hold is what makes it read as "the cat decided to move its
// tail" instead of "the tail is oscillating".
//
// So the flick is its own channel: an explicit envelope, added on top of the
// spring rather than fed into it. The two never fight, because the flick is
// suppressed while the user is typing hard.
const IDLE_FLY_MIN = 2600, IDLE_FLY_MAX = 7200;   // gap between idle flicks
let tailNext = 0;          // when the next idle flick may start (0 = "not scheduled yet")
let tailFlingUntil = 0;    // when the current flick is over
let tailFlingPhase = 0;    // 0..1 progress through the flick
let tailFlingDur = 600;    // how long the current flick lasts
let tailFlingDir = 1;      // which way it swings
let tailFlingAmp = 0;      // how far out it goes
let tailScheduled = false; // has the first idle flick been scheduled yet?
let tailIdleSuppressed = false;  // test hook: silences the idle flick
// 立刻甩一次尾巴（待机甩尾、triggerAction('tail_pat')、debugFlick 共用）。
// idleGap：下一次**自动**甩尾之前先歇多久 —— 手动触发的不该被紧接着的自动甩尾盖掉。
function flingTail(dir, amp, dur, idleGap) {
  const t = performance.now();
  tailFlingDir = dir >= 0 ? 1 : -1; tailFlingAmp = amp; tailFlingDur = dur;
  tailFlingUntil = t + dur; tailFlingPhase = 0; tailScheduled = true;
  tailNext = t + idleGap;
}

// The tail's displacement, in WORLD UNITS (how far the tip travels sideways).
// The cat's tail is about 1.7 units long, so 0.4 is a quarter of its length —
// a clearly visible swish.
function updateTail(t, dt, fast, typing, asleep) {
  // ---- idle flick: schedule and fire a kick of its own
  if (asleep) {
    tailFlingPhase = 0;
    tailNext = t + rnd(IDLE_FLY_MIN, IDLE_FLY_MAX);
    tailScheduled = true;
  } else if (tailIdleSuppressed) {
    tailFlingPhase = 0; tailFlingUntil = 0;
    tailNext = t + 1e7; tailScheduled = true;
  } else {
    if (!tailScheduled) { tailNext = t + rnd(IDLE_FLY_MIN, IDLE_FLY_MAX); tailScheduled = true; }
    if (t > tailNext) {
      // Never while the user is typing hard — the keystroke kicks already
      // carry the tail, and two motions at once looks broken.
      if (!typing || fast < 0.25) {
        tailFlingDir = Math.random() < 0.5 ? -1 : 1;
        tailFlingDur = rnd(700, 1100);
        tailFlingUntil = t + tailFlingDur;
        tailFlingPhase = 0;
        tailFlingAmp = rnd(0.30, 0.52);
        tailNext = t + tailFlingDur + rnd(IDLE_FLY_MIN, IDLE_FLY_MAX);
      } else {
        tailNext = t + 400;
      }
    }
    // Track the progress through the current flick, so the pose can hold the
    // tail out at its extreme for a beat.
    if (tailFlingPhase || t < tailFlingUntil) {
      if (t < tailFlingUntil) tailFlingPhase = clamp((t - (tailFlingUntil - tailFlingDur)) / tailFlingDur, 0, 1);
      else tailFlingPhase = 0;
    }
  }

  // ---- the spring-damper
  //
  // Semi-implicit Euler: update the velocity from the acceleration first, then
  // move the position using the NEW velocity. That ordering is what keeps the
  // motion stable at the frame rates this thing actually runs at.
  const a = -TAIL_SPRING * tailPos - TAIL_DAMPING * tailVel;
  tailVel += a * dt;
  if (tailVel > TAIL_MAX_V) tailVel = TAIL_MAX_V;
  else if (tailVel < -TAIL_MAX_V) tailVel = -TAIL_MAX_V;
  tailPos += tailVel * dt;
  // Hard stop at the limit. The spring alone would overshoot past it and
  // bounce back, which reads as the tail hitting a wall.
  if (tailPos > TAIL_MAX_SWING) { tailPos = TAIL_MAX_SWING; if (tailVel > 0) tailVel = 0; }
  else if (tailPos < -TAIL_MAX_SWING) { tailPos = -TAIL_MAX_SWING; if (tailVel < 0) tailVel = 0; }

  // The idle flick's envelope: out fast, hold at the extreme, back again.
  // `tailFlingAmp` is signed, so the flick and the spring can add up.
  let hold = 0;
  if (tailFlingPhase > 0) {
    const p = tailFlingPhase;
    const out = smooth(0, 0.30, p);          // the swing out
    const back = 1 - smooth(0.52, 1.0, p);   // the return
    const peak = smooth(0.25, 0.42, p) * (1 - smooth(0.42, 0.78, p));
    hold = tailFlingDir * tailFlingAmp * (out * back * 0.72 + peak * 0.42);
  }

  const swing = tailPos + hold;
  // The two channels can add up, so clamp the total as well.
  const swingClamped = Math.max(-TAIL_MAX_SWING, Math.min(TAIL_MAX_SWING, swing));

  // Keep a short history of the swing, so the tip can play it back with a
  // real time delay. This is what turns a rigid swing into a whip.
  if (t > swingHistLast) {
    swingHistLast = t;
    swingHist.push({ t, v: swingClamped });
    while (swingHist.length > SWING_HIST_MAX) swingHist.shift();
  }

  return swingClamped;
}

// The swing as it was `delay` ms ago, by interpolating the history.
function swingAt(t, delay) {
  const want = t - delay;
  if (!swingHist.length) return 0;
  if (want <= swingHist[0].t) return swingHist[0].v;
  for (let i = swingHist.length - 1; i > 0; i--) {
    const b = swingHist[i], a = swingHist[i - 1];
    if (want >= a.t && want <= b.t) {
      const span = b.t - a.t;
      const u = span > 1e-6 ? (want - a.t) / span : 1;
      return a.v + (b.v - a.v) * u;
    }
  }
  return swingHist[swingHist.length - 1].v;
}

// The tail is posed by BENDING the resting curve — not by rotating it.
//
// A real cat's tail is a flexible rod: the root stays welded to the hip and
// the wag travels up the tail as a wave, so the tip swings the most while
// the base barely moves. Modelling the wag as "rotate the whole tail around
// the hip" instead gives a stiff, mechanical result — and it also fails to
// read from the front, because a rotation only moves a point across the
// screen in proportion to its distance from the rotation axis.
//
// Bending has no such problem. Each point is displaced along the direction
// perpendicular to the tail itself, and that direction always has a healthy
// sideways component whatever pose the tail is in.
//
// Two details make it read as a WHIP rather than a hinge:
//
//   - the bend is concentrated in the outer half of the tail (a wave packet,
//     not a uniform ramp), so the base stays put and the middle of the tail
//     stays nearly straight while the last third does the work;
//   - the outer part of the tail LAGS BEHIND the inner part, so the bend
//     travels outwards instead of the whole tail swinging as one piece.
//
// `swing` is measured in WORLD UNITS (how far the tip travels), not in
// radians. That matters: the old code scaled a small angle by a small
// factor, which produced a movement of a few millimetres — invisible on
// screen no matter how the amplitude was tuned.
const TAIL_ROOT = TAIL_REST[0].clone();
const tailTan = V(0, 0, 0), tailSide = V(0, 0, 0);
let tailLagBuf = 0, tailVelLag = 0;   // lagged copy of the tail's velocity
// A time-indexed history of the swing, so the tip can play back what the
// root did a moment ago. Frame-indexed lag would be wrong here: the tail
// state machine runs before the frame-rate throttle, but the pose only
// updates on frames that actually get drawn, so a "previous frame" value
// would jump around whenever the throttle kicked in.
const SWING_HIST_MAX = 48;
const swingHist: { t: number; v: number }[] = [];   // oldest first
let swingHistLast = -1e9;
const poseTail = (k, swing = 0, breath = 0) => {
  if (Math.abs(k - tailDown) < 0.002 && Math.abs(swing - tailWag) < 0.002 && Math.abs(breath - tailBreath) < 0.002) return;
  tailDown = k; tailWag = swing; tailBreath = breath;
  const e = k * k * (3 - 2 * k), n = tailCurve.points.length;
  // First lay out the resting shape (plus the sleeping pose and the slow
  // breathing sway).
  tailCurve.points.forEach((q, i) => {
    q.lerpVectors(TAIL_REST[i], TAIL_DOWN[i], e);
    const t = i / (n - 1);
    q.z += breath * 0.10 * t * t;
    q.y += Math.abs(breath) * 0.02 * t;
  });
  // Then bend it.
  //
  // The bend direction.
  //
  // A naive choice is "the horizontal direction perpendicular to the tail" —
  // the mathematically clean one. But the tail rests pointing diagonally back
  // and out (+x, -z), so that perpendicular comes out almost along z: it
  // points at the camera. The wag then moves the tip towards and away from
  // the viewer instead of across the screen, and from the front it looks
  // like the tail barely moves at all. The maths is right; the shot is wrong.
  //
  // So the bend direction is a MIX: mostly the cat's own left-right axis
  // (which is what "swishing the tail" actually looks like), with a slice of
  // the strict perpendicular kept in so the tail still reads as a flexible
  // rod flexing rather than a rigid stick sliding sideways.
  const lagShift = 0.055;   // seconds of delay between root and tip
  const prev = tailLagBuf;
  tailLagBuf = tailVel;
  tailVelLag = tailVelLag * 0.55 + prev * 0.45;   // smoothed, for a gentle lag
  tailCurve.points.forEach((q, i) => {
    const t = i / (n - 1);
    if (t <= 0.001) return;
    tailCurve.getTangent(t, tailTan);
    tailSide.set(-tailTan.z, 0, tailTan.x);
    if (tailSide.lengthSq() < 1e-5) tailSide.set(0, 0, 1);
    tailSide.normalize();
    // Blend towards the cat's left-right axis, then re-normalise.
    tailSide.multiplyScalar(BEND_PERP).addScaledVector(WORLD_X, 1 - BEND_PERP).normalize();
    // The wave packet: nothing in the first third, all the action at the end.
    const packet = smooth(0.20, 0.58, t) * (0.25 + 0.75 * t * t);
    // The tip plays the swing back with a real time delay, so it trails the
    // root — that trailing is what makes the motion read as a whip rather
    // than a rigid stick pivoting at the hip.
    //
    // An earlier version scaled the live swing by (1 - t*t), which meant the
    // very tip — where that factor reaches zero — received none of the
    // swing at all and only ever moved by a fraction of the lagged
    // velocity. The tail's own motion was invisible no matter how large the
    // swing was. Delaying the swing instead keeps the full amplitude at the
    // tip while still making it trail.
    const delay = TAIL_LAG_MS * t * t;
    const lagged = swingAt(performance.now(), delay);
    const off = swing * packet * (1 - t * t * 0.85) + lagged * packet * (t * t * 0.85)
      + tailVelLag * t * t * 0.18 * packet;
    q.addScaledVector(tailSide, off);
    // The tail lifts a little as it swings, so it reads as a swish.
    q.y += Math.abs(off) * 0.30 * t;
    // Never let the tail sink into the desk.
    if (q.y < 0.07) q.y = 0.07;
  });
  buildTail(TAIL_K);
};

/* ---------- forelimbs: oval-ended legs from the shoulder to wherever the paw is ---------- */
const SHOULDER = { L: V(-0.25, 1.5, 0.19), R: V(0.25, 1.5, 0.19) };       // world; L is screen left = the cat's right paw
let LEG_R = 0.16, FOOT = 1;
const REST = { L: V(-0.23, 0.11, 0.76), R: V(0.23, 0.11, 0.76) }, UP = { L: V(-0.46, 1.1, 0.9), R: V(0.46, 1.1, 0.9) };
const paws = {} as Record<Side, Paw>;
for (const side of ['L', 'R'] as Side[]) {
  // Each leg owns its material: a skin can give one leg a striped (rune) texture
  // or a different solid colour while the other legs keep the coat colour.
  const legMat = flat('#101010');
  const rim = makeSausage(M.line, 1), core = makeSausage(legMat, 2); scene.add(rim, core);
  const root = ball(1, M.fur); scene.add(root);                       // closes the top of the leg inside the chest
  const foot = new THREE.Group(); scene.add(foot); const fr = add(foot, ball(1, M.line, 0.216, 0.118, 0.325), 0, -0.012, 0.022), ff = add(foot, ball(1, M.patch, 0.2, 0.11, 0.31), 0, 0, 0); fr.renderOrder = 2; ff.renderOrder = 3;  paws[side] = { side, rim, core, legMat, foot, root, pos: REST[side].clone(), to: REST[side].clone(), from: V(0, 0, 0), tapAt: -1e9, landed: true, landedAt: -1e9, pending: null, held: 0, mode: 'rest' };
}
// 桌宠拖动用：判断一个屏幕坐标落在哪一类东西上。
// 用一次射线检测完成，比逐像素采样便宜得多；只在按下鼠标的那一刻调用一次。
//   'cat'   —— 猫咪本体（头、耳、身体、四肢、尾巴）
//   'props' —— 桌面道具（键盘、鼠标）
//   null    —— 空白
// 键盘和鼠标摆在猫前面：按在它们上面时最近交点是道具而不是猫，所以要按距离比较；
// 爪子一类部件的 renderOrder 比键盘大，视觉上永远盖在键盘前面，遮挡时再按 renderOrder 判一次谁在前。
// 动态几何体（腿、尾巴、身体）每帧都在变形，检测前要重算包围球，否则旧包围球会让射线漏掉本该命中的部位。
const hitRay = new THREE.Raycaster(), hitAt = new THREE.Vector2();
const catHitParts = [bodyMesh, head, tail, ...hindFeet.map(h => h.group),
  ...['L', 'R'].flatMap(s => [paws[s].core, paws[s].rim, paws[s].foot, paws[s].root])];
const dynamicHitParts = [bodyMesh, tail, ...['L', 'R'].flatMap(s => [paws[s].core, paws[s].rim])];
// 命中容差（像素）：猫是会动的 —— 呼吸起伏、头部转动、待机动作都会让轮廓移来移去。
// 用户按下鼠标的那一瞬间，射线常常正好落在猫轮廓的边缘上而打空。
// 纯精确判定的后果是「明明点在猫身上却拖不动」，而且打不打得空取决于
// 猫那一刻的姿势 —— 这正是「一会能拖、一会不能拖」的随机性来源。
//
// 所以精确检测失败时，在多个半径上做**全方向**探测。
// 单方向探测是不够的：猫头是左右分开的两簇，从耳朵外侧按下时
// 往中心探会正好从两簇之间的空洞穿过去。
const HIT_PAD_RADII = [8, 18, 30, 44];
const PAD_OFFSETS: number[][] = [];
for (const radius of HIT_PAD_RADII) {
  for (let a = 0; a < 8; a++) {
    const ang = a * Math.PI / 4 + Math.PI / 8;
    PAD_OFFSETS.push([Math.cos(ang) * radius, Math.sin(ang) * radius]);
  }
}
function propMeshes() {
  const list: THREE.Mesh[] = [];
  if (board.visible) board.traverse(o => { if (o instanceof THREE.Mesh) list.push(o); });
  if (mouseGroup.visible) mouseGroup.traverse(o => { if (o instanceof THREE.Mesh) list.push(o); });
  return list;
}
// 交点是不是「看得见的」。
//
// ⚠️ three.js 的射线检测**根本不看 visible** —— 隐藏的网格照样会被打中
//   （实测：mesh.visible = false 时 intersectObjects 照样返回交点）。
//   头部下面挂着不少「平时藏着」的东西：头顶的怒气符号、耳机、眼皮、舌头……
//   它们一旦被加进头部，就在猫的脑袋周围留下一圈**看不见的命中区**：
//   在那片空白处右键会弹出菜单，按住会把猫拖走 —— 而用户看到的只是一片空气。
//
// 所以交点要自己过滤：自己和所有祖先都可见，才算数。
function hitIsVisible(obj) {
  let o = obj;
  while (o) {
    if (o.visible === false) return false;
    o = o.parent;
  }
  return true;
}
function hitTest(clientX, clientY) {
  const r = renderer.domElement.getBoundingClientRect();
  if (!r.width || !r.height) return null;
  scene.updateMatrixWorld(true);
  camera.updateMatrixWorld();
  for (const m of dynamicHitParts) m.geometry.computeBoundingSphere();
  const nx = (clientX - r.left) / r.width * 2 - 1;
  const ny = -((clientY - r.top) / r.height * 2 - 1);
  const pxX = r.width / 2, pxY = r.height / 2;
  const shoot = (ox, oy) => {
    hitAt.set(nx + ox / pxX, ny + oy / pxY);
    hitRay.setFromCamera(hitAt, camera);
    return {
      cat: hitRay.intersectObjects(catHitParts, true).filter(h => hitIsVisible(h.object)),
      prop: hitRay.intersectObjects(propMeshes(), true)
    };
  };
  const judge = (catHits, propHits) => {
    if (!catHits.length && !propHits.length) return null;
    const c = catHits[0], p = propHits[0];
    if (c && !p) return 'cat';
    if (!c && p) return 'props';
    if (c.distance < p.distance) return 'cat';
    return c.object.renderOrder > p.object.renderOrder ? 'cat' : 'props';   // 爪子画在键盘前面
  };
  const first = shoot(0, 0);
  const exact = judge(first.cat, first.prop);
  if (exact) return exact;
  // 精确没打中就在多个半径上全方向探测，避免用户「明明按在猫身上却拖不动」。
  for (const [ox, oy] of PAD_OFFSETS) {
    const s = shoot(ox, oy);
    const v = judge(s.cat, s.prop);
    if (v) return v;
  }
  return null;
}
function hitCat(clientX, clientY) { return hitTest(clientX, clientY) === 'cat'; }
function hitProps(clientX, clientY) { return hitTest(clientX, clientY) === 'props'; }
// 给「鼠标穿透裁决」用的**轻量**命中：只问「光标附近有没有东西」，不分辨是猫还是道具。
//
// hitTest 是给拖动 / 右键菜单用的 —— 精确没打中就往 4 个半径 × 8 个方向再探 32 次
// （宁可多兜一圈），而且 hitCat / hitProps 各自调一遍。可是穿透裁决每 33~100ms 就要跑一次，
// 光标停在空白处时每一次都要把那 32+1 次射线全打一遍，太贵。
// 这里只做「正中心 1 次 + 一圈 8 个方向」，猫和道具合成一趟 —— 空白处真穿透靠的就是它便宜。
function hitNearAny(clientX, clientY, radius = 10) {
  const r = renderer.domElement.getBoundingClientRect();
  if (!r.width || !r.height) return false;
  scene.updateMatrixWorld(true);
  camera.updateMatrixWorld();
  for (const m of dynamicHitParts) m.geometry.computeBoundingSphere();
  const nx = (clientX - r.left) / r.width * 2 - 1;
  const ny = -((clientY - r.top) / r.height * 2 - 1);
  const pxX = r.width / 2, pxY = r.height / 2;
  const shoot = (ox, oy) => {
    hitAt.set(nx + ox / pxX, ny + oy / pxY);
    hitRay.setFromCamera(hitAt, camera);
    return hitRay.intersectObjects(catHitParts, true).some(h => hitIsVisible(h.object))
      || hitRay.intersectObjects(propMeshes(), true).length > 0;
  };
  if (shoot(0, 0)) return true;
  for (let a = 0; a < 8; a++) {
    const ang = a * Math.PI / 4;
    if (shoot(Math.cos(ang) * radius, Math.sin(ang) * radius)) return true;
  }
  return false;
}
const tmpC = V(0, 0, 0), curve = new THREE.QuadraticBezierCurve3(V(0, 0, 0), V(0, 0, 0), V(0, 0, 0));
const legRadius = t => LEG_R * mix(1.6, 0.8, smooth(0, 0.8, t)), rimRadius = t => legRadius(t) + RIM_W * smooth(0.3, 0.6, t); let RIM_W = 0.03;
function drawLimb(p, shoulder) {
  // A leg hangs straight when the paw is on the desk below it, and bends at the elbow as the paw lifts or reaches.
  const s = p.side === 'L' ? -1 : 1, tip = tmpC.copy(p.pos); p.foot.position.copy(p.pos); tip.y += 0.05 * FOOT; tip.z -= 0.1 * FOOT;
  const dx = tip.x - shoulder.x, dz = tip.z - shoulder.z, drop = shoulder.y - tip.y, slack = clamp(1 - drop / 1.25, 0, 1), far = Math.hypot(dx, dz);
  curve.v0.copy(shoulder); curve.v2.copy(tip);
  curve.v1.set(shoulder.x + dx * 0.5 + s * (0.1 * slack + 0.04 * far), tip.y + drop * (0.5 - 0.35 * slack) + 0.16 * far, shoulder.z + dz * 0.5 + 0.08 + 0.45 * slack + 0.1 * far);
  // Standing on the desk, the leg bows forward just enough to sit in front of the chest so its outline shows; reaching out, the outline thins.
  const out = smooth(0.6, 1.0, far), lifted = smooth(0.25, 0.7, p.pos.y);   // a lifted paw keeps a full outline
  { const fr = p.foot.children[0]; fr.position.set(0, -0.012 - 0.024 * lifted, 0.022 * (1 - lifted)); fr.scale.set(0.216 - 0.01 * lifted, 0.118, 0.325 - 0.01 * lifted); } curve.v1.z = mix(Math.max(curve.v1.z, tip.z + 0.32), curve.v1.z, Math.max(out, lifted)); RIM_W = mix(0.03, 0.013, Math.max(out, lifted));
  shapeSausage(p.core, curve, legRadius, AX); shapeSausage(p.rim, curve, rimRadius, AX);
  p.root.position.copy(shoulder); p.root.scale.setScalar(legRadius(0) * 1.02);
}

/* ---------- coats and backgrounds ---------- */
// The skin system lives in its own file now (assets/skins.js): the coat
// definitions, the pattern painters and the proportion table are all data
// and pure drawing, with no knowledge of the 3D scene.
//
// What stays here is the part that cannot move: applying a proportion
// rebuilds the torso geometry and re-anchors the limbs, so it has to
// touch live scene objects.
const skins = createSkins();
const COATS = skins.COATS;
const SHAPE = skins.SHAPE;
const WALLS = skins.WALLS;
const P = skins.defaultShape() as Record<string, number>;
let stern = 0;   // 半垂「严肃眼」的强度：元首猫专用，0 表示普通圆眼
let currentCoat = 0;   // index of the coat currently worn (used by the debug hooks)
// Textures painted in the skin editor, keyed by the slot name the skin refers
// to ('texture:<slot>'). Empty for the built-in coats.
let currentCustomTextures: Record<string, { t: THREE.Texture }> = {};

// ---------------------------------------------------------------------------
// Painting pipeline
//
// Every texture is painted on a SOURCE canvas that is always TEX_MAX (512)
// across. The live texture is a scaled copy of that source at the resolution
// the user picked (256 or 512).
//
// Why bother: the editor lets the user draw with a brush. If the artwork only
// existed on the live canvas, dropping from 512 back to 256 would throw the
// strokes away. Keeping a 512 source means the switch is lossless in both
// directions — 256 is a downscale of the same drawing.
//
// The pattern painters are resolution-agnostic: they take TEX as a parameter
// and multiply every coordinate by it, so painting into a 512-wide canvas
// with TEX=512 is the same drawing as painting into a 256-wide one with
// TEX=256.
// ---------------------------------------------------------------------------
const paintTargets = () => [bodyTex, headTex, ...Object.values(legTexes), tailTex];

// The texture object behind a slot name. The editor names slots by the same
// strings the skin's `textures` map uses, so this is the single place that
// knows how a slot name maps to a canvas.
const slotOf = slot => slot === 'body' ? bodyTex : slot === 'head' ? headTex
  : slot === 'tail' ? tailTex : legTexes[slot] || null;

// Paint the current coat's artwork into every source canvas.
function paintSources(c) {
  const ctx = { body: bodyTex.src, head: headTex.src, TEX: TEX_MAX, M };
  skins.paintCoat(c, ctx);
  for (const key of skins.LEG_KEYS) {
    const tex = legTexes[key];
    // legSpec() knows about the old L/R keys as well as the new FL/FR/HL/HR.
    const spec = skins.legSpec(c, key);
    if (spec === 'rune') skins.paintRuneLeg(c, { leg: tex.src, legTex: tex.t, TEX: TEX_MAX });
    else { tex.src.fillStyle = spec || c.fur; tex.src.fillRect(0, 0, TEX_MAX, TEX_MAX); }
  }
  // The tail's own artwork (if the skin gives it one) goes on the tail source.
  const t = tailTex.src;
  t.fillStyle = c.tail || c.fur; t.fillRect(0, 0, TEX_MAX, TEX_MAX);
  if (c.tailPaint) skins.paintTailArt(c, { tail: t, TEX: TEX_MAX });
}

// Copy every source onto its live texture at the current resolution.
function uploadSources() {
  for (const tex of paintTargets()) {
    blitCanvas(tex.src, tex.g, TEX);
    tex.t.needsUpdate = true;
  }
}

// The skin currently worn. It may be one of the built-in COATS or a skin the
// user made in the editor — the latter is not in COATS, so the coat list is
// kept separately from "what is on the cat right now".
let currentSkin: any = null;

// The editor session, while one is open. See editorBegin() for why this is
// a separate set of canvases rather than the live ones.
let editor: { base?: any; draft: any; baseId: string; slots: string[]; tex: Record<string, EditorSlot> } | null = null;
// The skin that was on the cat before the editor opened — restored when the
// user cancels.
let prevSkinBeforeEditor: { kind: 'coat'; id: string } | { kind: 'skin'; skin: any } | null = null;
// Called whenever a slot's texture changes underneath the editor.
//
// A saved skin's artwork arrives as a PNG, and decoding it is
// asynchronous. The editor paints its canvas once when the panel opens —
// but at that moment the artwork has not arrived yet, so the canvas would
// keep showing the flat colour while the cat already wore the real
// artwork. The editor subscribes to this so it can repaint when the
// texture lands.
let editorTextureListener: ((slot: string) => void) | null = null;

// Apply a skin. `i` is an index into COATS; `skin` is a skin object used
// as-is. Passing both is a mistake — `skin` wins.
//
// Built-in coats and user-made skins work differently:
//
//   built-in  the artwork is PAINTED onto the live canvases (paintSources),
//             so the cat shows the coat's own pattern.
//   custom    the artwork was painted by the user and travels with the skin
//             as PNG images, loaded into their own textures. The live
//             canvases are left alone — they belong to the editor.
//
// Mixing the two up would mean a custom skin's drawing got wiped the moment
// the coat was re-applied, which is exactly the bug that would make the
// editor feel broken.
function applySkin(i, skin) {
  const c = skin || COATS[i];
  if (!c) return;
  const isCustom = !!skin;
  currentCoat = isCustom ? -1 : i;
  currentSkin = c;
  for (const k of ['fur', 'patch', 'line', 'eye', 'whisker', 'stripe', 'inner']) M[k].color.set(c[k]);
  M.body.color.set('#ffffff'); M.ear.color.set(c.fur);
  if (isCustom) {
    // A custom skin's own textures are loaded asynchronously; until they
    // arrive the flat colours stand in.
    applySkinMaterials(c);
  } else {
    currentCustomTextures = {};
    paintSources(c);
    uploadSources();
    applySkinMaterials(c);
  }
  // 圣诞装扮只在「圣诞猫」那套皮肤上出现。
  // 自定义皮肤如果 pattern 里带 christmas（编辑器可以改），也算。
  const isXmas = c.id === 'christmas' || (c.pattern || '').includes('christmas');
  xmasHat.visible = isXmas;
  xmasScarf.visible = isXmas;
  stern = c.stern || 0;
  M.lid.color.set(c.fur);
  eyes.forEach((e, i) => e.browMat.color.set(i === 1 && c.browInk ? c.browInk : (c.brow || c.fur)));
  whiskers.forEach(w => w.pivot.scale.setScalar(0.78));
  {
    // 用亮度而不是写死色值判断浅色猫，新加的三套皮肤也能自动获得灰色描边。
    const lum = new THREE.Color(c.fur), av = (lum.r + lum.g + lum.b) / 3;
    const pale = av > 0.72, o = pale ? '#a9a498' : '#f1eee2', w = pale ? 0.7 : 1;
    // 描边：从 4 层（上下左右各一层）减到 2 层（对角两个方向）。
    //
    // CSS 的 drop-shadow 每加一层，合成器就要对整张画布多做一次高斯模糊 ——
    // 420×360 的画布上跑 4 层，实测吃掉 9.4 个百分点的 CPU。
    // 改成 2 层对角后，描边在视觉上依然把猫的轮廓从桌面背景里「托」出来
    // （左上 + 右下两道边足以形成轮廓感），但合成开销减半。
    //
    // 为什么不用 1 层：单层 drop-shadow 只朝一个方向投影，
    // 深色桌面上会明显看出描边「缺了半边」，反而更像没做完。
    renderer.domElement.style.filter = [[w, w], [-w, -w]].map(([x, y]) => `drop-shadow(${x}px ${y}px 0 ${o})`).join(' ');
    M.shut.color.set(av < 0.22 ? c.eye : c.line);
  }
  M.whiskerOut.color.set(c.whiskerOut || c.line); muzzle.visible = false; chest.visible = false; setHitColor(c.eye);
  // 额头三道装饰纹本来是给虎斑猫用的；花纹皮肤若把它压在深色斑块上会戳出白洞。
  stripes.forEach(s => { s.mesh.visible = !c.noStripes; });
  [...stageEl.querySelectorAll('#coats button')].forEach((b, n) => b.setAttribute('aria-pressed', String(n === i)));
}

// Wear one of the built-in coats.
function setCoat(i) {
  applySkin(i, null);
}

// The colour a slot actually shows: its own base if it has one, otherwise
// what the shared palette would give it.
//
// A slot may carry its OWN base colour (draft.slotBase). That is what keeps
// the colour pickers honest: 「毛色」 changes the body and the head and
// nothing else, 「尾巴」 changes the tail and nothing else.
//
// Without it every slot derives its colour from the shared palette, so one
// swipe of the picker repaints the whole cat — the tail and the legs change
// because they happen to fall back to `fur`. The user asked for the opposite:
// "修改某一处的配色只修改那一块的配色".
function slotColor(c, slot) {
  if (c.slotBase && c.slotBase[slot]) return c.slotBase[slot];
  if (slot === 'body') return c.fur;
  if (slot === 'head') return c.fur;
  if (slot === 'tail') return c.tail || c.fur;
  return skins.legSpec(c, slot);
}

// ---------------------------------------------------------------------------
// Which slots a palette colour owns.
//
// WHY TWO TABLES
//
// The editor shows seven pickers: 毛色 / 斑块 / 描边 / 条纹 / 眼睛 / 耳内 /
// 尾巴. The user expects each of them to move ONE part of the cat, not the
// whole animal.
//
// But these are *palette* names, while the cat is made of *slots* (body,
// head, four legs, tail) — and the two do not line up. Worse, the seven
// pickers drive THREE different things:
//
//   1. the BASE layer  — the flat colour under a slot's artwork
//   2. the PATTERN     — the built-in markings, drawn with palette colours
//   3. a 3D MATERIAL  — a colour on the live scene (the iris, the ear
//                       lining, the outlines), which is not a texture at all
//
// Before these tables existed, changing 毛色 repainted the body, the head,
// the tail AND the legs, because every slot fell back to `fur` for its base
// colour. And changing 眼睛 repainted the whole body in the iris colour,
// which is plainly wrong.
//
// So the ownership is spelled out:
//
//   毛色 fur    base of body + head, and re-derives their pattern
//   尾巴 tail  base of the tail (and only the tail)
//   斑块 patch pattern of body + head (the bib, the belly)
//   条纹 stripe pattern of body + head (the stripes)
//   描边 line  the outline material only — no texture at all
//   眼睛 eye   the iris material only — no texture at all
//   耳内 inner the ear lining material only — no texture at all
//
// The four legs are deliberately in NO table. A leg's colour comes from the
// coat's `legs` map or from `patch`, and the editor exposes no leg picker —
// so the legs keep whatever they were seeded with. That is what "改一处只改
// 一处" means in practice: a picker moves the part it is named after and
// leaves everything else exactly as it was.
// ---------------------------------------------------------------------------

// The BASE layer: which slots a palette colour paints the flat colour of.
const PALETTE_BASE_SLOTS = {
  fur: ['body', 'head'],
  tail: ['tail'],
};

// The PATTERN layer: which slots a palette colour redraws the markings of.
//
// The pattern is re-derived from the draft by skins.paintCoat(), which uses
// `fur` for the fill and the pattern colours for the markings. So `fur`
// has to be here too — the fill is part of the derivation.
const PALETTE_PATTERN_SLOTS = {
  fur: ['body', 'head'],
  patch: ['body', 'head'],
  stripe: ['body', 'head'],
};

// The three layers an editor slot is made of.
//
// WHY THREE
//
// The obvious design — one canvas per slot, paint the pattern and the base
// colour into it — does not survive contact with the colour picker. The
// built-in coats bake their base colour and their pattern into the same
// pixels (paintCoat fills the canvas with fur and then draws the markings
// on top). So when the user picks a new fur colour, the markings stay their
// old colour and the base stays invisible under them: the slider moves and
// nothing happens. That is the "I changed it and the cat did not move"
// feeling, and it is exactly what an editor must not have.
//
// So the layers are separated:
//
//   base    a flat fill of the slot's colour. Repainted whenever the
//           palette changes, so a colour change is always visible.
//   pattern the built-in coat's markings, or the user's own painting.
//           Drawn once; the strokes the user adds go on top of it.
//   stroke  the user's brush work, on its own layer.
//
// The three are composited into the slot's texture. The base is repainted
// from scratch on every palette change, so it can never leave a stain.
function makeSlotTexture(): SlotCanvas {
  const cv = document.createElement('canvas');
  cv.width = cv.height = TEX_MAX;
  const ctx = ctx2d(cv);
  const t = new THREE.CanvasTexture(cv);
  return { canvas: cv, ctx, t };
}

// Composite an editor slot's three layers into its live texture.
function compositeSlot(slot) {
  const s = editor && editor.tex[slot];
  if (!s) return;
  const g = s.live.ctx;
  g.save();
  g.globalCompositeOperation = 'source-over';
  g.clearRect(0, 0, TEX_MAX, TEX_MAX);
  // 1. the base colour
  g.fillStyle = s.baseColor || '#888888';
  g.fillRect(0, 0, TEX_MAX, TEX_MAX);
  // 2. the pattern (the built-in markings, or the user's painting)
  g.drawImage(s.pattern.canvas, 0, 0);
  // 3. the user's brush strokes
  g.drawImage(s.stroke.canvas, 0, 0);
  g.restore();
  s.live.t.needsUpdate = true;
}

// Fill the editor's slots from a built-in coat.
//
// The coat's pattern is painted by skins.paintCoat() straight onto a pair
// of canvases — but that function wants the LIVE canvases of the cat, and
// the editor must not touch those. So the coat's artwork is painted onto a
// throwaway pair of canvases and then copied into the editor's pattern
// layers.
//
// The base layer stays a separate flat colour, so the user can recolour the
// cat without losing the markings.
function seedFromCoat(tex, coat) {
  const tmp: Record<string, CanvasRenderingContext2D | null> = {};
  for (const slot of ['body', 'head']) {
    const cv = document.createElement('canvas');
    cv.width = cv.height = TEX_MAX;
    tmp[slot] = ctx2d(cv);
  }
  skins.paintCoat(coat, { body: tmp.body, head: tmp.head, TEX: TEX_MAX, M });
  for (const slot of ['body', 'head']) {
    // The built-in painter fills the canvas with the coat's fur colour and
    // draws the markings on top. Here the markings are what we want; the
    // base colour is handled separately. So the fill is cut out by
    // re-drawing: the markings are opaque, the base is transparent.
    markOnly(tmp[slot], coat.fur);
    tex[slot].pattern.ctx.drawImage(tmp[slot]!.canvas, 0, 0);
    tex[slot].baseColor = slotColor(coat, slot);
  }
  // The legs and the tail are flat colours (or the rune sleeve).
  for (const key of skins.LEG_KEYS) {
    const spec = skins.legSpec(coat, key);
    if (spec === 'rune') {
      // Paint the rune sleeve onto a throwaway canvas and copy it in.
      const cv = document.createElement('canvas');
      cv.width = cv.height = TEX_MAX;
      const g = ctx2d(cv);
      skins.paintRuneLeg(coat, { leg: g, legTex: { needsUpdate: false }, TEX: TEX_MAX });
      tex[key].pattern.ctx.drawImage(cv, 0, 0);
      tex[key].baseColor = coat.runeBase || '#b0a898';
    } else {
      tex[key].baseColor = spec;
    }
  }
  tex.tail.baseColor = coat.tail || coat.fur;
}

// Turn a painted coat into "the markings only".
//
// The built-in painter fills the whole canvas with the coat's fur colour and
// then draws the markings on top. For the editor we want the opposite: the
// markings opaque, the rest transparent, so the base colour layer shows
// through.
//
// How: every pixel that still has the fur colour becomes transparent. The
// markings are a different colour, so they survive. It is not perfect (a
// marking that happens to be exactly the fur colour would vanish) but it
// covers every built-in coat, and it keeps the editor's colour slider
// meaningful — which is the whole point.
function markOnly(ctx, furColor) {
  const w = ctx.canvas.width, h = ctx.canvas.height;
  const img = ctx.getImageData(0, 0, w, h);
  const d = img.data;
  // The fur colour as it landed on the canvas.
  const probe = document.createElement('canvas');
  probe.width = probe.height = 1;
  const pg = ctx2d(probe);
  pg.fillStyle = furColor;
  pg.fillRect(0, 0, 1, 1);
  const fr = pg.getImageData(0, 0, 1, 1).data;
  const tol = 6;
  for (let i = 0; i < d.length; i += 4) {
    if (Math.abs(d[i] - fr[0]) <= tol && Math.abs(d[i + 1] - fr[1]) <= tol && Math.abs(d[i + 2] - fr[2]) <= tol) {
      d[i + 3] = 0;
    }
  }
  ctx.putImageData(img, 0, 0);
}

// Close the editor session.
//
// `saved` is the exported skin (from editorExport). When it is given, the cat
// keeps wearing it. Otherwise the skin the cat wore before the editor opened
// comes back.
//
// `keepListener` says whether the editor panel is still on screen. editorBegin()
// closes the previous session with keepListener=true — the panel is still
// there and will re-subscribe; only a real close passes false.
//
// This is a plain function rather than a method on the returned object
// because editorBegin() calls it, and inside a method `this` is the object,
// not what it looks like.
function editorEnd(saved: any, keepListener?: boolean) {
  if (!editor) return null;
  editor = null;
  // The editor is gone — nothing should repaint its canvas any more.
  //
  // The listener is cleared only when the panel really closed. editorBegin()
  // ends the previous session too, but the panel is still on screen then,
  // and it re-subscribes right after — clearing it there would leave the
  // panel deaf to the artwork arriving.
  if (!keepListener) editorTextureListener = null;
  if (saved) {
    wearSkin(saved);
    prevSkinBeforeEditor = null;
    return saved;
  }
  if (prevSkinBeforeEditor) {
    if (prevSkinBeforeEditor.kind === 'coat') {
      const i = COATS.findIndex(c => c.id === (prevSkinBeforeEditor as { kind: 'coat'; id: string }).id);
      if (i >= 0) applySkin(i, null);
    } else {
      wearSkin(prevSkinBeforeEditor.skin);
    }
  }
  prevSkinBeforeEditor = null;
  return null;
}

// A one-pixel canvas holding a flat colour, used as a texture.
// The custom skins need this: a slot with no painted artwork still has to
// show something, and a flat colour is cheaper and sharper than scaling a
// big canvas down to nothing.
const solidTextureCache = new Map();
function solidTexture(color) {
  const key = String(color);
  if (solidTextureCache.has(key)) return solidTextureCache.get(key);
  const cv = document.createElement('canvas');
  cv.width = cv.height = 4;
  const g = ctx2d(cv);
  g.fillStyle = key; g.fillRect(0, 0, 4, 4);
  const t = new THREE.CanvasTexture(cv);
  solidTextureCache.set(key, t);
  return t;
}

// Attach the materials for the skin that is on right now.
//
// The rules, in order:
//   - a leg that the skin gives a texture to shows that texture;
//   - a leg with only a colour shows that colour;
//   - the tail shows its texture if it has one, otherwise its colour;
//   - the body and head show their textures.
//
// For a built-in coat the textures are the live canvases (bodyTex, headTex,
// the four leg textures). For a custom skin they are the images that travel
// with the skin, loaded into their own texture objects.
function applySkinMaterials(c) {
  const legs = {
    FL: paws.L.legMat, FR: paws.R.legMat,
    HL: hindFeet[0].footMat, HR: hindFeet[1].footMat,
  };
  const isCustom = !COATS.includes(c);

  // Which texture object backs each slot.
  const backing: Record<string, THREE.Texture | null> = {
    body: isCustom ? (currentCustomTextures.body ? currentCustomTextures.body.t : solidTexture(c.fur))
      : bodyTex.t,
    head: isCustom ? (currentCustomTextures.head ? currentCustomTextures.head.t : solidTexture(c.fur))
      : headTex.t,
  };
  for (const key of skins.LEG_KEYS) {
    backing[key] = isCustom
      ? (currentCustomTextures[key] ? currentCustomTextures[key].t : null)
      : legTexes[key].t;
  }
  backing.tail = isCustom
    ? (currentCustomTextures.tail ? currentCustomTextures.tail.t : null)
    : tailTex.t;

  // The body and head always show their texture; the material colour stays
  // white so the texture is not tinted.
  M.body.map = backing.body; M.body.color.set('#ffffff'); M.body.needsUpdate = true;
  M.head.map = backing.head; M.head.color.set('#ffffff'); M.head.needsUpdate = true;

  // Each leg: the skin's own texture if it has one, otherwise a flat colour.
  const spec = {};
  for (const key of skins.LEG_KEYS) {
    const own = c.legs && c.legs[key];
    if (own) { spec[key] = own; continue; }
    if (isCustom && currentCustomTextures[key]) { spec[key] = 'texture:' + key; continue; }
    spec[key] = skins.legSpec(c, key);
  }
  skins.applyLegs({ ...c, legs: spec }, legs, {
    textures: isCustom ? null : legTexes,
    custom: currentCustomTextures,
  });

  // The tail: its own texture if the skin has one, otherwise its colour.
  const tailSpec = (c.tailSpec) || (isCustom && currentCustomTextures.tail ? 'texture:tail' : null);
  skins.applyTail({ ...c, tailSpec }, M.tail, {
    custom: currentCustomTextures,
    tailTexture: isCustom ? null : tailTex,
  });
}
function setWall(i) { stageEl.style.background = WALLS[i][1]; deskMat.color.set(WALLS[i][2]); [...stageEl.querySelectorAll('#walls button')].forEach((b, n) => b.setAttribute('aria-pressed', String(n === i))); }
// The coat buttons are built by app.js from skins.js (renderCoatButtons).
// Building them here too used to write into a stub element that never reached
// the page — the list lived in three places and drifted apart.
// The wallpaper buttons still come from here: the desk picker has no other host.
WALLS.forEach((w, i) => { const b = document.createElement('button'); b.type = 'button'; b.innerHTML = `<span class="sw" style="background:${w[1]}"></span>${w[0]}`; b.onclick = () => setWall(i); $('walls').appendChild(b); });

/* ---------- body shape: a handful of proportions, the same ones a custom pet would set ---------- */
// The parameter table lives in skins.js; applying it stays here, because it
// rebuilds geometry.
function applyShape() {
  head.scale.set(P.headSize * P.headW, P.headSize * P.headH, P.headSize);
  ears.forEach((g, i) => { const s = i ? 1 : -1; g.position.x = s * 0.46 * P.earSpread; g.scale.setScalar(P.earSize); });
  NECK_W = P.neckW; SHOULDER_W = P.shoulderW; buildBody();
  stripes.forEach(st => fillPatch(st.mesh, st.x * 0.8, clamp(P.eyeY + 0.3, 0.34, 0.5) - Math.abs(st.x) * 0.25, 0.04, 0.09, 0, 0.006));   // forehead marks stay above the eyes
  whiskers.forEach(w => { const x = w.s * 0.4, y = P.eyeY * 0.35 - 0.2 + P.whiskY - w.i * 0.085, z = HEAD_R[2] * Math.sqrt(Math.max(0.03, 1 - (x / HEAD_R[0]) ** 2 - (y / HEAD_R[1]) ** 2));
    w.pivot.position.set(x, y, z + 0.008); w.pivot.rotation.set(0, -w.s * 0.52, w.s * (0.2 - w.i * 0.2)); });
  hindFeet.forEach((h, i) => { h.group.position.x = (i ? 1 : -1) * 0.6 * P.bodyW; h.group.scale.setScalar(P.footSize); });
  LEG_R = 0.16 * P.legThick; FOOT = P.footSize; for (const side of ['L', 'R']) paws[side].foot.scale.setScalar(P.footSize);
  for (const side of ['L', 'R']) { const s = side === 'L' ? -1 : 1; SHOULDER[side].x = s * Math.min(0.25 * P.legGap, 0.42 * P.bodyW); SHOULDER[side].y = 1.5 * P.bodyH; REST[side].x = s * 0.23 * P.legGap; UP[side].x = s * 0.46 * P.legGap; UP[side].y = 1.1 * P.bodyH;
  }
  buildTail(P.tailThick);
  $('shapeOut').value = SHAPE.filter(([k, , , , d]) => P[k] !== d).map(([k]) => `${k}=${P[k]}`).join(' ') || '默认';
}
SHAPE.forEach(([k, label, lo, hi, d]) => {
  const wrap = document.createElement('label'); wrap.style.cssText = 'display:flex;flex-direction:column;font-size:13px;color:var(--muted)'; wrap.textContent = label;
  const input = document.createElement('input'); input.type = 'range'; input.id = 'sh-' + k; input.min = String(lo); input.max = String(hi); input.step = '0.01'; input.value = String(d);
  input.oninput = () => { P[k] = +input.value; applyShape(); }; wrap.appendChild(input); $('sliders').appendChild(wrap);
});
$('btnResetShape').onclick = () => { SHAPE.forEach(([k, , , , d]) => { P[k] = d; $('sh-' + k).value = d; }); applyShape(); };
$('btnCopy').onclick = () => { const out = $('shapeOut'), note = $('copied'); out.select();
  (navigator.clipboard ? navigator.clipboard.writeText(out.value) : Promise.reject()).then(() => note.textContent = '已复制，发给我就行', () => note.textContent = '请手动复制下面这行'); };

/* ---------- state ---------- */
const RISE = 30, FALL = 46, STRIKE = RISE + FALL;
const CHIP_MAX = 1200;   // 按键标签最长存活时间（ms）：即使 keyup 丢失也不允许永久驻留
const S: CatState = { last: performance.now(), lastKey: -1e9, lastMouse: -1e9, lastInput: performance.now(), sleepAt: 0, down: new Map(), thump: 0, thumpSide: 0, jolt: -1e9, rate: 0, tailDown: 0, tailWag: 0,
  // 怒意强度 0..1：由「最近敲键的累积速率」算出来（见渲染循环里那段）。
  // 0 = 平静，1 = 气到不行。头部抖动、怒眉、怒气符号、砸尾巴都由它驱动。
  angry: 0,
  turn: 0, nod: 0, tilt: 0, lid: 0, blinkAt: performance.now() + 2500, blinkUntil: 0, happyUntil: 0, bounceAt: -1e9, act: null, actUntil: 0, nextAct: performance.now() + 6000,
  // triggerAction 的限时反应窗口（初值都落在「已经过期」上，不触发任何东西）。
  angryUntil: 0, dizzyAt: -1e9, curiousAt: -1e9, curiousUntil: 0, chinUntil: 0, petEndAt: 0,
  gazeX: 0, gazeY: 0, pointer: null, phase: 0, lastSide: 'L', alt: 'L', spin: 0, spinning: false, spinDir: 1, mouseDown: false, wigX: 0, wigZ: 0, lidDir: 1, mouseLean: 0, sx: 0, fwd: 0, fwdGoal: 0, demoMouse: 0, chips: [],
  // 正在被拖着走（桌面端拖动窗口时置位，由 setDragging 控制）。
  //
  // ⚠️ 拖动期间**不能**把「鼠标在动」当成「猫在追鼠标」。
  //   桌面端拖动时鼠标一直在动，全局钩子会一直喂 mousemove，
  //   于是 mousing 恒为真 → S.fwd 顶到 0.2 → 猫的上半身整体朝镜头平移
  //   （upper.matrix 的 z += fwd*y），头还会跟着光标转。
  //   画面上就是「**一边拖一边越变越大**」，而且拖多久就鼓多久，
  //   松手后还要过两秒才缩回去。
  //   实测：静止时轮廓 246×234，拖动中 315×267（宽 +28%）。
  dragging: false,
  // 光标最近一次移动的时刻。与 lastInput 分开记：鼠标微动不该让降频失效。
  cursorActiveAt: -1e9,
  // 上一次全局鼠标事件的屏幕坐标，用来过滤「几乎没动」的抖动。
  lastMouseX: null, lastMouseY: null,
  // 「允许鼠标躁动」：手边那只鼠标的躁动状态。
  //   on       —— 开关是否打开（由 setOptions({mouseJitter}) 控制）
  //   amount   —— 强度 0..1，用户可调
  //   phase    —— 躁动的相位，渲染循环里自主推进
  //   lastJitterAt —— 上次施加随机扰动的时刻，用来限频
  //   lastMoveAt —— 上次鼠标**真正移动**的时刻。躁动只在这段时间窗口内生效：
  //   鼠标停住不动了，猫就该把手安分放好 —— 这才是「跟着你动」而不是「自己抽风」。
  //   moveSpeed —— 上一次移动的屏幕速度(px/ms)，用来给躁动幅度加权（指数平滑）。
  //   lastMoveStamp —— 上一次移动事件的时刻，用来算事件间隔（进而算速度）。
  //   pushX/pushZ —— 鼠标移动方向上的额外「甩动」偏移
  jitterOn: false, jitterAmount: 0.5, jitterPhase: 0, lastJitterAt: -1e9,
  lastMoveAt: -1e9, moveSpeed: 0, lastMoveStamp: 0,
  pushX: 0, pushZ: 0,
  // 保密模式：正在输入密码时，小猫扭头装作没看见。
  // dir = 密码框相对小猫的方向（-1 在左、+1 在右）；lastInput = 最后一次输入时刻；
  // peekUntil = 偷偷张望的截止时刻；nextPeek = 下一次允许张望的时刻；peeked = 是否已偷看过。
  secret: null,
  // AI 编程伴侣（Claude Code）的状态。
  // agent        —— 当前状态：idle / working / thinking / waiting / error / done
  // agentNextTap —— 下一次「假装敲键盘」的时刻
  // agentTapAt   —— 最近一次假敲的时刻（用来分辨「这下的 lastKey 是我们自己敲的」）
  // agentRuffle  —— 炸毛强度 0..1（error 演的），随时间自己消下去
  // agentHappy   —— 「开心」是不是我们自己给的（done 演的，不是用户撸猫给的）
  agent: 'idle', agentNextTap: 0, agentTapAt: -1e9,
  agentRuffle: 0, agentHappy: false,
  // —— 「用户优先」的配套 ——
  // agentKeys   —— 假敲此刻按着的键（code）。它们跟真键一样记在 S.down 里，
  //                单记一份才分得清「哪个是用户按的」，也才能一把全松开。
  // agentHoldAt —— 假敲按下的那颗键该松开的时刻（到点自动 keyUp）。
  // agentYield  —— 上一帧用户是否在操作（用来抓「刚被接管 / 用户刚停手」两个瞬间）。
  // agentDefer  —— 被用户打断而没演成的一次性效果（'error' / 'done'），等用户停手补演。
  // userAt      —— 用户最近一次真实输入的时刻（真键、鼠标移动 / 按键、撸猫）。
  agentKeys: new Set(), agentHoldAt: 0, agentYield: false, agentDefer: null, userAt: -1e9,
  // agentActivity —— working 时「在干什么」：code / command / web / read / task / plan / other / ''
  //                  （由 agent-bubble.js 的 agentToolActivity 按工具名分出来；只影响敲键节奏）
  // agentEnterIn   —— 跑命令时再敲几颗字母就该敲回车了
  agentActivity: '', agentEnterIn: 4,
  // —— 下面这些原本不在字面量里，是渲染循环 / 事件里才第一次赋值的（原来读到的是 undefined）。
  //    每一处用法都是「先赋值再读」或 `|| 兜底`，所以 0 / false / null 与 undefined 行为一致；
  //    这里补上初值，只是为了让 TS 认可这个字面量是完整的。
  wokeAt: 0, shake: 0, lastSecret: null, lastTurnT: 0, wantStretch: false, pounced: false,
  loaf: 0, low: 0, pet: false, petSide: 0 };
const sleeping = t => S.sleepAt && t > S.sleepAt;
if (VIEW.get('eyes') === 'shut') { S.blinkUntil = 1e13; S.blinkAt = 1e14; } if (VIEW.get('eyes') === 'happy') S.happyUntil = 1e13; if (VIEW.get('coat')) setTimeout(() => setCoat(+(VIEW.get('coat') as string)), 0); if (VIEW.get('wall')) setTimeout(() => setWall(+(VIEW.get('wall') as string)), 0);   // preview switches
// 设计稿截图用：关掉随机眨眼，保证每一款都能看清眼睛形状与颜色。
if (options.stillEyes) { S.blinkAt = 1e14; S.blinkUntil = 0; }
let SLEEP_AFTER = VIEW.get('sleep') ? +(VIEW.get('sleep') as string) * 1000 : (options.sleepMinutes || 5) * 60000;              // falls asleep by itself after this long without keys or mouse
const zzz = document.createElement('div'); zzz.className = 'zzz'; zzz.innerHTML = '<span>Z</span><span>Z</span><span>Z</span>'; stageEl.appendChild(zzz);
// 确保渲染循环处于「运行中」状态。
//
// 空闲时循环是靠 setTimeout 续命的（间隔最长 50ms），
// 如果等它自然醒来，用户敲第一个键之后猫会有几十毫秒的「跟手延迟」。
// 这里在输入发生的瞬间直接挂一个 rAF，把循环无缝切回 60fps。
//
// `raf` 在 frame() 开头会被清零，所以这里的 `if (!raf)` 正好能判断出
// 「当前循环停在空闲态（没有 pending 的 rAF）」，此时才需要重新挂一个。
// 反之若循环正在跑（raf 非 0），重复挂 rAF 会导致同一帧被渲染两次。
function ensureRunning() {
  if (idleTimer) { clearTimeout(idleTimer); idleTimer = 0; }
  if (!raf) raf = requestAnimationFrame(frame);
}
// 第一帧画出来了没有 —— 只用来触发一次 options.onFirstFrame。
let firstFrameDone = false;
// 有输入了 → 立刻把渲染拉回全速。
function wake(t) {
  if (S.sleepAt) { S.sleepAt = 0; S.blinkUntil = t + 320; S.blinkAt = t + 620; S.wokeAt = t; S.bounceAt = t + 150; }
  S.lastInput = t;
  ensureRunning();
}

// 记录一次鼠标移动：更新「最后移动时刻」和「移动速度」。
//
// 「允许鼠标躁动」完全靠这两个量驱动：
//   - 鼠标一动 → 躁动开始
//   - 鼠标一停 → 经过 JITTER_HOLD_MS 后躁动收敛回零
//   - 划得越快 → 躁动越明显
//
// 全局钩子的 mousemove 和窗口内的 pointermove 都走这个函数，
// 保证两条路径的行为一致（鼠标在窗口内移动时也会躁动）。
//
// 速度用**指数平滑**而不是瞬时值：瞬时速度在两次事件间隔不均匀时
// 会剧烈跳动（间隔 8ms 算出的速度是间隔 16ms 时的两倍），
// 直接拿来加权会让幅度忽大忽小。
function noteMouseMove(t, dx, dy) {
  const dist = Math.sqrt(dx * dx + dy * dy);
  const dtMove = Math.max(1, t - (S.lastMoveStamp || t - 16));
  S.lastMoveStamp = t;
  const instSpeed = dist / dtMove;
  S.moveSpeed = S.moveSpeed * 0.7 + instSpeed * 0.3;
  S.lastMoveAt = t;
  S.userAt = t;        // 鼠标真的动了 = 用户在操作（AI 伴侣的表演要让位）
}

function land(p, t) {
  p.landed = true; p.landedAt = t; S.thump = 1; S.thumpSide = p.side === 'L' ? -1 : 1; S.jolt = t;
  const k = p.pending; p.pending = null; if (!k) return;
  k.glow = 1; k.down = S.down.has(k.code); addChip(k); if (!k.down) { const c = S.chips[S.chips.length - 1]; setTimeout(() => c.gone = performance.now(), 160); }
}
function strike(side, x, z, t, key) {
  const p = paws[side]; if (!p.landed) land(p, t);
  if (p.mode === 'up') p.pos.copy(UP[side]);
  p.from.copy(p.pos); p.to.set(x, KEY_TOP + 0.09, z); p.tapAt = p.mode === 'up' ? t - RISE : t; p.landed = false; p.pending = key || null; p.mode = 'key';
  S.lastKey = t; lastStrikeAt = t; S.rate = Math.min(12, S.rate + 1); S.lastSide = side;
}
function keyDown(code, t = performance.now(), fake = false) {
  if (S.down.has(code)) {
    // 假敲按着的键被用户真按了 → 把假的那下松掉，真键照常生效（用户的键优先）。
    if (fake || !S.agentKeys.has(code)) return;
    agentKeyUp(code);
  }
  if (!fake) S.userAt = t;
  wake(t);
  const k = keys.get(code); let side, x, z;
  side = code === 'Space' && t - S.lastMouse < 1600 ? (MOUSE_PAW === 'L' ? 'R' : 'L') : pawFor(code);
  if (k) { x = k.x; z = k.z; if (code === 'Space') x += (side === 'L' ? -1 : 1) * 0.3; } else { x = (side === 'L' ? -1 : 1) * 0.8; z = KB.z0 + 0.55; }
  S.down.set(code, side); strike(side, x, z, t, k); paws[side].held = 1;
  // 每一次真实的按键都给尾巴一记冲量 —— 尾巴是"被敲"出来的，不是被时钟推出来的。
  // 力度跟着最近的打字速度走：敲得越急，尾巴被推得越猛。
  tailKick(1.5 + 2.4 * clamp(S.rate / 6, 0, 1), t);
}
function keyUp(code) {
  // 假敲的键也走这里 —— 任何释放路径都得把它从 agentKeys 里同步掉，否则会被当成「用户按着的键」。
  S.agentKeys.delete(code);
  // 先无条件收掉这个键的所有标签：即使 S.down 里已经没有它（keyup 丢了、
  // 或者爪子落地前就松开），也不能因为下面的提前 return 让 chip 永久驻留。
  const t = performance.now();
  S.chips.forEach(c => { if (c.code === code && !c.gone) c.gone = t; });
  const side = S.down.get(code); if (!side) return; S.down.delete(code);
  const k = keys.get(code); if (k) k.down = false;
  if (![...S.down.values()].includes(side)) paws[side].held = 0;
}
// ---------- AI 编程伴侣的「假敲」 ----------
//
// 走 keyDown/keyUp 同一套：键帽真的沉下去、亮一下、冒出标签，爪子也真的按下去 ——
// 看上去跟用户在打字没有区别（区别只在于没人按键）。
// 两点不同：记在 S.agentKeys 里（用户一接管就全松），不记 userAt（那不是用户输入）。
function agentKeyDown(code, t) {
  if (S.down.has(code) || !keys.has(code)) return false;
  S.agentKeys.add(code); keyDown(code, t, true); return true;
}
function agentKeyUp(code) { if (S.agentKeys.has(code)) keyUp(code); }
function releaseAgentKeys() { if (S.agentKeys.size) [...S.agentKeys].forEach(agentKeyUp); }
// 用户停手多久之后，AI 伴侣的表演才接着演（毫秒）。
// 2400：KuroCat 的 notifyRealUserInput() 用的就是这个数（agentCompanion.ts:214），
// 它的注释说「比 2D 那边 2200ms 的鼠标保持再长一点，用户的键鼠永远不该跟自动敲键打架」。
const AGENT_YIELD_MS = 2400;
// 假敲的候选键（字母区）在键盘段里：AGENT_KEYS 是 let，换布局时 buildKeyboard 会重算。
// 一次性效果：error = 炸毛 + 抖一下（抖复用「刚睡醒」那套，帧里按 S.wokeAt 算 S.shake）；
// done = 眯眼开心（复用现成的 happy 状态，跟被撸时是同一套）。
// 抽成函数是因为用户正在操作时不能演 —— 得先存着（agentDefer），停手了再补。
function agentOneShot(s, t) {
  if (s === 'error') { S.agentRuffle = 1; S.wokeAt = t; }
  else if (s === 'done') { S.agentHappy = true; S.happyUntil = Math.max(S.happyUntil, t + 2600); }
}
function addChip(k) { const el = document.createElement('div'); el.className = 'chip'; el.textContent = k.label; stageEl.appendChild(el); S.chips.push({ el, k, code: k.code, born: performance.now(), gone: 0 }); }

let demo = false;
const stopDemo = () => { if (!demo) return; demo = false; $('btnDemo').textContent = '播放演示'; hintEl.textContent = '正在跟随你的键盘'; [...S.down.keys()].forEach(keyUp); };
let lastPointer: { x: number; y: number } | null = null;
on('pointermove', e => { const r = stageEl.getBoundingClientRect(); S.pointer = { x: (e.clientX - r.left) / r.width * 2 - 1, y: (e.clientY - r.top) / r.height * 2 - 1 };
  if (e.pointerType === 'touch') return;
  // ⚠️ 窗口内的指针移动也走 push 通道（甩动），**不再**直接改 wigX。
  //
  // 旧实现把窗口内 pointermove 和全局钩子的 mousemove 都写进 wigX，
  // 于是 wigX 混着两件事：「随机躁动」和「跟随手指」。
  // 拆开之后 wigX 专供躁动、pushX/pushZ 专供跟随，
  // 「允许鼠标躁动」开关才能真正独立地控制躁动强度。
  //
  // 这里同样要记移动时刻与速度 —— 鼠标在桌宠窗口内移动时，
  // 躁动也该跟着动，不能只有「窗口外移动」才躁动。
  if (lastPointer) { const dx = e.clientX - lastPointer.x, dy = e.clientY - lastPointer.y; if (Math.abs(dx) + Math.abs(dy) > 2) { const t = performance.now(); wake(t); S.lastMouse = t; S.pushX = clamp(S.pushX + dx * 0.0016, -0.05, 0.05); S.pushZ = clamp(S.pushZ + dy * 0.0016, -0.04, 0.04); noteMouseMove(t, dx, dy); } }
  lastPointer = { x: e.clientX, y: e.clientY }; });
// Only a press on the head is a pet: the eyes arch shut and the head leans into the hand for as long as it is held.
const petRay = new THREE.Raycaster(), petAt = new THREE.Vector2();
const onHeadAt = e => { if (!stageEl.contains(e.target) || (e.target.closest && e.target.closest('button, input, a'))) return 0; const r = renderer.domElement.getBoundingClientRect(); petAt.set((e.clientX - r.left) / r.width * 2 - 1, -((e.clientY - r.top) / r.height * 2 - 1)); petRay.setFromCamera(petAt, camera);
  if (!petRay.intersectObject(head, true).length) return 0; proj.setFromMatrixPosition(head.matrixWorld).project(camera); return petAt.x > proj.x ? -1 : 1; };
on('pointerdown', e => { if (options.noPet) return; const t = performance.now(), side = onHeadAt(e); if (side) { wake(t); S.userAt = t; S.pet = true; S.petSide = side; S.happyUntil = 1e15; S.petEndAt = 0; return; }
});
on('pointerout', e => { if (!e.relatedTarget) S.pointer = null; });   // cursor left the window: stop staring at where it was
const endPet = () => { if (S.pet) { S.pet = false; S.happyUntil = performance.now() + 900; } };
on('pointerup', endPet); on('pointercancel', endPet);
$('btnDemo').onclick = () => { if (demo) stopDemo(); else { demo = true; demoI = 0; demoNext = performance.now() + 300; $('btnDemo').textContent = '停止演示'; hintEl.textContent = '演示中，敲任意键接管'; } };
$('btnSleep').onclick = () => { stopDemo(); S.sleepAt = performance.now() + 300; S.lastKey = S.lastMouse = -1e9; };
$('btnSpin').onclick = () => { S.spinning = true; S.spin = 0; S.spinDir = 1; };   // spinDir 要一起复位 —— 皮肤编辑器可能把它设成 -1

const DEMO = 'hello jibacat '; let demoI = 0, demoNext = performance.now() + 900, demoHold = null as string | null, demoRest = false;
function runDemo(t) {
  if (!demo || t < demoNext) return;
  if (demoHold) { keyUp(demoHold); demoHold = null; demoNext = t + rnd(70, 170); if (demoRest) { demoRest = false; demoNext = t + 6200; S.demoMouse = t + 4600; S.lastMouse = t; } return; }
  const ch = DEMO[demoI++], code = ch === ' ' ? 'Space' : 'Key' + ch.toUpperCase();
  keyDown(code, t); demoHold = code; demoNext = t + rnd(80, 130); if (demoI >= DEMO.length) { demoI = 0; demoRest = true; }
}

/* ---------- frame ---------- */
const shoulderW = V(0, 0, 0), proj = V(0, 0, 0), tmpGoal = V(0, 0, 0);

// ---------- 帧率调度（省电核心） ----------
// 桌宠 90% 的时间在「没人理它」的状态下，却一直用 60fps 渲染整张 3D 场景。
// 实测：60fps 满负荷时 GPU+渲染进程合计吃掉 30 个百分点的 CPU，
// 而降到 20fps 只要 14.7 —— 差的那 15 个百分点纯粹是画给空气看的。
//
// 这里按「有没有人在看它 / 有没有人在操作它」分三档：
//   活跃（3 秒内有输入）→ 60fps，保证打字时爪子跟手
//   空闲（3~10 秒）      → 30fps，呼吸和眨眼还看得清
//   深度空闲（>10 秒）   → 15fps，只保留最低限度的呼吸感
// 思路参考 kurocat 的 Smart 25fps idle throttle（它就是靠这个把 3D 模式压到 1~2% CPU）。
//
// ⚠️ 降频不能靠「跳过渲染」实现 —— 那样会让动作变得一顿一顿的。
// 正确做法是拉长两次渲染之间的间隔，但每帧的 dt 仍按真实时间推进，
// 这样呼吸/摆动速度不变，只是画面刷新得少一些。
//
// 档位是按实测成本曲线选的（占 1 核口径，420×360 画布）：
//   60fps → 77.44%（基准）    30fps → 35.46%（省 41.97pp）
//   20fps → 25.06%（省 52.38pp）    15fps → 20.76%（省 56.67pp）
//   10fps → 12.11%（省 65.33pp）
// **收益递减的拐点在 20~30fps 之间**：20→15fps 只再省 4.30pp，性价比已经很低；
// 15fps 是「长时间挂机还能明显再省一点」和「呼吸动作别太顿」之间的平衡点。
// 再往下（10fps）呼吸会明显卡顿，桌宠看起来像坏了，不划算。
const FPS_ACTIVE = 60, FPS_IDLE = 30, FPS_DEEP = 15;
const IDLE_AFTER = 3000, DEEP_AFTER = 10000;

// 单帧动画步长的上限（秒）。
//
// ⚠️ 这个值必须 ≥ 最慢档位的帧间隔（1/15 ≈ 0.0667s），否则降频后动画会变慢。
// 之前硬编码 0.05（50ms）在 20fps（间隔正好 50ms）下刚好不出问题，
// 但换成 15fps 后真实间隔是 66.7ms，被钳到 50ms 就等于动画只跑 75% 速度 ——
// 呼吸会肉眼可见地变慢。
//
// 上限的作用是防止「切后台 / 断点 / 长时间卡顿」后一帧跳了很长距离，
// 导致穿模或状态突变（e.g. 尾巴直接瞬移、弹簧直接跳到终点）。
// 取 0.1s 既能覆盖 15fps 的 66.7ms 间隔，又足以挡住极端跳变。
const MAX_DT = 0.1;

// 光标抖动的判定阈值（屏幕像素）。
// 小于这个距离的鼠标移动视为「没动」，不刷新 cursorActiveAt ——
// 否则光学鼠标的桌面微震会让猫永远保持 60fps，降频完全失效。
// 参考 kurocat 的 jitterThreshold（它按归一化坐标取 ~0.0028，
// 换算到 1920 宽屏约合 5px；我们取 3px 更保守一点，保证真的动了就一定跟上）。
const CURSOR_JITTER_PX = 3;

// 「允许鼠标躁动」在鼠标停下来之后的宽限期（毫秒）。
//
// 躁动是**跟着鼠标动**的：鼠标一动，手边那只鼠标就跟着晃两下；
// 鼠标一停，猫就该把手放好。这个值决定「停下来之后还晃多久」。
//
// 取 320ms 的原因：一次自然的鼠标移动通常是「划一段 → 停一下 → 再划」，
// 320ms 正好盖住中间的停顿，躁动看起来是连续的；
// 但如果你把鼠标放下不动，超过 320ms 躁动就收敛回零 ——
// 这是用户明确要的行为（「鼠标不移动的时候就不要躁动了」）。
const JITTER_HOLD_MS = 320;

// 这一帧有没有值得全速渲染的理由。
// 注意：S.lastMouse 会因为全局鼠标钩子而频繁刷新，
// 所以鼠标不在猫附近时（鼠标钩子只在移动时才通知）并不会一直算作活跃。
function isBusy(t) {
  if (demo) return true;                        // 自动演示必须流畅
  if (S.secret) return true;                    // 保密表演有明确时序，不能降频
  if (S.pet) return true;                       // 被撸
  if (t < S.happyUntil) return true;            // 开心表情
  if (S.chips.length) return true;              // 键盘上方的字符标签在动
  if (S.act) return true;                       // 待机动作（舔爪/伸懒腰/甩耳朵）
  // triggerAction 触发的限时反应：都是有时序的表演，不能降频。
  if (t < S.angryUntil || t < S.chinUntil || t < S.curiousUntil || t - S.dizzyAt < 1400) return true;
  if (S.wantStretch || S.spinning) return true;
  if (mouseGroup.visible && t - S.lastMouse < 1600) return true;   // 爪子在够鼠标
  // 「允许鼠标躁动」**正在发生**时保持流畅档。
  //
  // 降频档只有 20fps，正弦式的晃动在 20fps 下会一顿一顿的，看起来很廉价。
  // 用户既然主动开了这个效果，就该看到顺滑的晃动 —— 这里优先于省电。
  //
  // ⚠️ 只在「躁动确实在进行中」时才占着全速档：鼠标不动之后，
  // 躁动会收敛回零，这时不该继续占着 60fps 白烧 CPU。
  if (S.jitterOn && mouseGroup.visible && t - S.lastMoveAt < JITTER_HOLD_MS) return true;
  if (t - S.lastKey < 900) return true;         // 刚打完字
  if (t - S.cursorActiveAt < 2000) return true; // 光标刚动过（猫在跟着看）
  if (t - S.lastInput < IDLE_AFTER) return true;
  return false;
}

// 当前该用多少 fps。
//
// 两层封顶叠在自动档之上（取较低的那个）：
//   fpsCap（设置项）—— 'auto' 不管，'60' 连深闲也跑满，'30' 最多 30。
//   throttle（setThrottle）—— 前台是游戏 / CAD 时宿主调它，等于再压到 30。
// 两者都只「封顶」不「抬档」：深闲的 15fps 是省电手段，哪种组合下都留着。
let fpsCap: 'auto' | '60' | '30' = 'auto';
let throttleOn = false;
function targetFps(t) {
  // 调试覆盖：window.__forceFps 置成 15/20/30/60 可以强制某一档，
  // 用来对比不同帧率的实际开销。正常运行时没有这个变量。
  //
  // ⚠️ 必须做白名单校验：这是个全局可写变量，网页版下任何脚本（包括
  // 用户装的皮肤模组）都能改它。放任非正数会把间隔算成 NaN/负数导致渲染
  // 循环直接停摆，放任超大值则会把 CPU 打满。所以只认白名单里的四档。
  if (typeof window !== 'undefined') {
    const forced = window.__forceFps;
    if (forced === 15 || forced === 20 || forced === 30 || forced === 60) return forced;
  }
  let fps: number;
  if (isBusy(t)) fps = FPS_ACTIVE;
  else {
    // 空闲档的判定要看「输入」和「光标」两个时间基准。
    //
    // ⚠️ 这里必须取**较早**的那个活跃时刻（而不是较晚的）：
    // S.cursorActiveAt 的初值是 -1e9（表示「光标从没动过」），
    // 若用 Math.max(t - lastInput, t - cursorActiveAt)，
    // 那 t - cursorActiveAt ≈ 1e9 会永远顶掉 t - lastInput，
    // 结果就是 **30fps 这一档永远进不去**，一空闲就直接掉到 15fps。
    //
    // 正确语义：「输入和光标**都**静止了多久」——取两者的较小值。
    // 但 cursorActiveAt 是 -1e9 这个哨兵时，它代表「光标从来没动过」，
    // 不该参与「静止了多久」的比较（否则又变成取最大值了）。
    const inputIdle = t - S.lastInput;
    const cursorIdle = t - S.cursorActiveAt;
    // cursorIdle > 1e8 ⟺ 光标从未动过（cursorActiveAt 还是哨兵值）
    const idleFor = cursorIdle > 1e8 ? inputIdle : Math.min(inputIdle, cursorIdle);
    fps = idleFor < DEEP_AFTER ? FPS_IDLE : FPS_DEEP;
  }
  // '60'：用户明确要流畅，深闲也跑满（代价是 CPU）。
  if (fpsCap === '60') fps = FPS_ACTIVE;
  // '30' / throttle：只封顶。忙时 60 → 30，闲时本来就是 30，深闲 15 不动。
  if (fpsCap === '30' || throttleOn) fps = Math.min(fps, FPS_IDLE);
  return fps;
}

// 这一帧该不该真的渲染，以及下一帧该怎么安排。
//
// ⚠️ 这里踩过一个大坑，值得记下来：
// 第一版实现是「rAF 一直跑 60Hz，只在到点时才调用 renderer.render」。
// 看起来只省了绘制，但实测**CPU 一点没降**（空闲 30% vs 活跃 34%）。
// 原因是：Chromium 的合成器是**按 vsync 常驻合成**的 —— 只要这个窗口还是
// 「可见的、有绘制任务的」，GPU 进程每帧都会做一遍合成管线。
// 跳过 renderer.render 并不能让合成器停下来。
//
// 只有让 rAF **彻底停下来**，合成器才会进入低功耗状态。
// 所以空闲时改成用 setTimeout 兜底（kurocat 的 25fps 降频就是这么做的：
// busy → requestAnimationFrame，不 busy → setTimeout(40)）。
//
// 至于「setTimeout 控速精度不够」的担心，实测并不成立：
// setTimeout 的最小间隔就是我们要的间隔（20~50ms），
// 而 rAF 反而会被 vsync 对齐逻辑拖累。
//
// 用「累计时间」而不是「距上次渲染」判定：
//   nextRenderAt += gap —— 若这一帧已经超期太多（掉帧/切后台），
//   就把 nextRenderAt 重置到当前时刻，避免「补帧风暴」。
let nextRenderAt = 0;
function shouldRenderNow(t) {
  const gap = 1000 / targetFps(t);
  if (t < nextRenderAt) return false;
  // 超期太多就重新对齐，避免掉帧后一次性补一堆帧。
  nextRenderAt = (t - nextRenderAt > gap * 2) ? t + gap : nextRenderAt + gap;
  return true;
}

// 安排下一帧。
// 活跃时走 rAF（跟 vsync 对齐，动作最顺）；
// 空闲时走 setTimeout（让 rAF 彻底停下来，合成器才能进入低功耗状态）。
function scheduleNext(t) {
  const fps = targetFps(t);
  if (fps >= FPS_ACTIVE) {
    raf = requestAnimationFrame(frame);
    return;
  }
  // nextRenderAt 是「下一次该渲染的时刻」，等它到点即可。
  const wait = Math.max(0, nextRenderAt - t);
  clearTimeout(idleTimer);
  idleTimer = setTimeout(() => { idleTimer = 0; raf = requestAnimationFrame(frame); }, Math.max(8, wait));
}

function frame() {
  // 这一帧已经开跑了，之前排的 rAF 不再 pending。
  // 清零后，wake() 才能用 `if (!raf)` 判断出「循环正停在空闲态」并把它唤醒。
  raf = 0;
  const t = performance.now(), realDt = Math.min(1, (t - S.last) / 1000), dt = Math.min(MAX_DT, realDt); S.last = t;
  // 设计稿静止展示：关掉随机待机动作（舔爪、伸懒腰、甩耳朵、转圈），
  // 让每款皮肤始终以同一姿势、睁眼状态呈现；鼠标跟随转头仍然保留。
  if (options.noIdle) { S.act = null; S.actUntil = 0; S.nextAct = 1e14; S.wantStretch = false; S.spinning = false; S.spin = 0; }
  // triggerAction('pet') 装的「被撸」到点自己松手（跟用户松开鼠标是同一套收尾）。
  // 用户真摸头时 petEndAt 是 0，不会被这里打断。
  if (S.pet && S.petEndAt && t >= S.petEndAt) { S.pet = false; S.petEndAt = 0; S.happyUntil = t + 900; }
  const ease = k => 1 - Math.exp(-dt * k);
  runDemo(t);
  if (!S.sleepAt && !demo && !S.secret && t - S.lastInput > SLEEP_AFTER) S.sleepAt = t;
  if (VIEW.get('pose')) { S.act = VIEW.get('pose'); S.actUntil = t + (+(VIEW.get('left') as string) || 900); }   // preview switch: hold one idle action at a chosen moment
  // ---------- AI 编程伴侣 ----------
  //
  // Claude Code 那边有动静时，猫自己演出来 —— 全部复用现成的机制：
  // 敲键盘用 strike()（跟真按键同一套爪子动画）、抖一下用 S.wokeAt、
  // 开心用 S.happyUntil。不另起一套动画系统。
  const agent = S.agent;
  // —— 用户优先 ——
  // 用户自己在敲键盘 / 动鼠标 / 撸猫的时候，状态表演一律让位：假敲停、头不摆、
  // 眼睛不接管 —— 用户看到的是自己的输入动画。
  // （气泡不归这儿管，状态气泡照常显示。）
  // 「在操作」的判据：真键按着、鼠标按着、正在被撸、正在输密码，
  // 或者停手还不满 AGENT_YIELD_MS（打字是一阵一阵的，字间停顿不该让猫插进来）。
  let userKeys = 0; S.down.forEach((_, code) => { if (!S.agentKeys.has(code)) userKeys++; });
  const userBusy = userKeys > 0 || S.mouseDown || !!S.pet || !!S.secret || t - S.userAt < AGENT_YIELD_MS;
  if (userBusy && !S.agentYield) {
    // 刚被接管：假敲按着的键立刻松开，别跟用户的爪子抢键盘。
    releaseAgentKeys();
    // done 演到一半的「开心」也收掉（用户自己撸出来的开心不动）。
    if (S.agentHappy && !S.pet) { S.agentHappy = false; S.happyUntil = Math.min(S.happyUntil, t); }
  } else if (!userBusy && S.agentYield) {
    // 用户停手了：接着演。
    S.agentNextTap = t + 180; S.agentHoldAt = 0;
    if (S.agentDefer) { agentOneShot(S.agentDefer, t); S.agentDefer = null; }
  }
  S.agentYield = userBusy;
  // 状态表演的总开关（idle 不表演；睡觉、输密码时也不演）。
  const agentOn = agent !== 'idle' && !userBusy && !sleeping(t) && !S.secret;
  // 「真的在敲键盘」：按下去 → 停一会儿 → 松开 → 隔一下再按下一颗。
  // 走 keyDown/keyUp 同一套，所以键帽会真的下沉、变色、冒标签（不再是空挥爪子）。
  // 节奏跟着「在干什么」走（activityOf 分类，气泡上的文字是同一套）：
  //   写代码 —— 180~360ms 一颗，快；
  //   跑命令 —— 420~700ms 一颗，慢，而且每 3~5 颗敲一下回车（敲完一行就执行）；
  //   其余（读代码 / 查资料 / 子任务…）—— 280~480ms。
  // 最快那一档的稳态 S.rate ≈ 4.2，低于 5.5 的生气阈值 —— 那是留给「真敲太快」的。
  if (agentOn && agent === 'working') {
    if (S.agentKeys.size && t >= S.agentHoldAt) releaseAgentKeys();
    if (!S.agentKeys.size && t >= S.agentNextTap) {
      const act = S.agentActivity;
      let code: string | null = null;
      if (act === 'command' && --S.agentEnterIn <= 0) { code = 'Enter'; S.agentEnterIn = 3 + ((Math.random() * 3) | 0); }
      for (let i = 0; i < 6 && !code; i++) { const c = AGENT_KEYS[(Math.random() * AGENT_KEYS.length) | 0]; if (!S.down.has(c)) code = c; }
      if (code && agentKeyDown(code, t)) {
        S.agentNextTap = t + (act === 'command' ? 420 + Math.random() * 280 : act === 'code' ? 180 + Math.random() * 180 : 280 + Math.random() * 200);
        S.agentHoldAt = t + (act === 'command' ? 110 : 70) + Math.random() * 50;
        S.agentTapAt = t;    // 记住这是「假的」：idle 时才知道该不该把 lastKey 清掉
      } else S.agentNextTap = t + 60;
    }
  }
  const typing = t - S.lastKey < 3000, hover = VIEW.has('hover') || t - S.lastKey < 900, asleep = sleeping(t);   // hover: paws stay raised only briefly after the last key
  // 演示模式里「鼠标自己在动」—— 走 push 通道。
  // 它属于「跟随演示」，不是随机躁动，所以不占用 wigX（那是躁动专用的）。
  if (demo && t < S.demoMouse) { S.lastMouse = t; S.pushX = Math.sin(t / 170) * 0.12; S.pushZ = Math.cos(t / 230) * 0.08; S.mouseDown = S.demoMouse - t < 900 && S.demoMouse - t > 650; }
  const mouseOn = mouseGroup.visible && t - S.lastMouse < 1600 && !asleep, mousing = mouseGroup.visible && t - S.lastMouse < 2200 && S.lastMouse > S.lastKey && !asleep;   // paw on the mouse / whole attention on the mouse

  // ---------- 「允许鼠标躁动」 ----------
  //
  // 核心设计：躁动的**波形**由渲染循环自己驱动（自主相位推进），
  // 但**开关/幅度**由鼠标移动事件带动 —— 这两件事必须分开。
  //
  // 为什么波形不能直接挂在 mousemove 上：桌面端全局鼠标钩子是 60Hz 高频事件，
  // 每次都叠加随机扰动的话，扰动的产生速度远快于衰减速度（时间常数 1/5 秒），
  // 稳态抖动标准差约 0.105 世界单位 —— 接近鼠标模型半径（0.21）的一半，
  // 看上去就是手一直在抽搐。这正是修复前的现象。
  //
  // 为什么又必须由鼠标移动带动：用户明确要求「鼠标不移动的时候就不要躁动了」。
  // 如果只靠渲染循环自主推进，那开关一打开鼠标就会一直自己抽风 ——
  // 那是另一种形式的「抽搐」，同样不是想要的效果。
  //
  // 于是拆成两个量：鼠标移动事件只负责更新 lastMoveAt / moveSpeed，
  // 渲染循环每帧据此算出「现在该不该躁动、躁动多大」。
  //
  // 现在改成两个独立通道：
  //   1) 基础躁动：两组不同频率的正弦叠加，幅度由用户强度滑杆决定。
  //      频率刻意错开（一个快一个慢），运动看起来不规则、不像机械正弦。
  //      ⚠️ 躁动是**由鼠标移动带动**的，不是自己一直抽风：
  //      鼠标一停，躁动就在 JITTER_HOLD_MS 内平滑收敛回零（猫把手放好）。
  //      移动得越快，躁动越明显；慢速移动只有轻微晃动。
  //   2) 移动甩动：鼠标朝某个方向移动时，额外往那个方向推一下（pushX/pushZ），
  //      随时间衰减回零。这让「手动推鼠标」和「鼠标自己在躁动」两种运动叠加，
  //      手感更像猫在玩鼠标。
  //
  // 开关关闭时：基础躁动幅度为 0，且把已有的偏移平滑收回，避免「啪」地跳回去。
  const jAmt = S.jitterOn ? S.jitterAmount : 0;
  // 鼠标活跃度：距上次真正移动过去多久。
  // JITTER_HOLD_MS 是「鼠标停下来之后，躁动还要持续多久」的宽限期 ——
  // 太短会显得断续（移动一下停一下），太长又违背「鼠标不动就该安分」。
  const sinceMove = t - S.lastMoveAt;
  // 0..1 的活跃系数：刚动过时接近 1，停够久了衰减到 0。
  // 用 1 - exp 的形状，起步快、收尾柔。
  const moveActive = jAmt > 0 ? clamp(1 - sinceMove / JITTER_HOLD_MS, 0, 1) : 0;
  // 幅度还要按移动速度加权：慢速挪动只有轻微晃动，快速划动才晃得明显。
  // 速度下限取 0.25 px/ms（约 250px/s），更慢就当作「几乎没动」。
  const speedFactor = clamp(S.moveSpeed / 0.9, 0.25, 1.6);

  if (moveActive > 0.001) {
    // 有效幅度 = 用户强度 × 鼠标活跃度 × 速度系数
    const effAmt = jAmt * moveActive * speedFactor;
    // 相位自主推进。频率取 2.9Hz / 1.7Hz，比例接近黄金比，视觉上不规则。
    S.jitterPhase += dt;
    const w1 = S.jitterPhase * 2.9 * Math.PI * 2, w2 = S.jitterPhase * 1.7 * Math.PI * 2;
    // 幅度 0.045 世界单位 ≈ 鼠标半径的 21%，看得见但不夸张。
    S.wigX = Math.sin(w1) * 0.045 * effAmt + Math.sin(w2 * 0.63) * 0.022 * effAmt;
    S.wigZ = Math.cos(w2) * 0.035 * effAmt + Math.sin(w1 * 0.41) * 0.018 * effAmt;
    // 偶发的小幅顿挫 —— 让躁动不那么规律，像猫爪时不时抽搐一下。
    if (t - S.lastJitterAt > 260 + Math.random() * 420) {
      S.lastJitterAt = t;
      S.wigX += (Math.random() - 0.5) * 0.05 * effAmt;
      S.wigZ += (Math.random() - 0.5) * 0.04 * effAmt;
    }
  } else {
    // 鼠标停住了（或开关关闭）：把偏移平滑收回，而不是硬切。
    S.wigX *= Math.exp(-dt * 5); S.wigZ *= Math.exp(-dt * 5);
  }
  // 移动甩动始终存在（它属于「跟随」，不属于「躁动」），但衰减更快。
  S.pushX *= Math.exp(-dt * 9); S.pushZ *= Math.exp(-dt * 9);
  const wigTotalX = S.wigX + S.pushX, wigTotalZ = S.wigZ + S.pushZ;

  // 侧倾同理：拖动时不朝鼠标方向歪（会把脑袋甩出去，看着也像变大）。
  S.mouseLean += ((mousing && !S.dragging ? 1 : 0) - S.mouseLean) * ease(6);
  mouseGroup.position.set(MOUSE_AT.x + (DESK_DIR > 0 ? Math.min(wigTotalX, 0.05) : Math.max(wigTotalX, -0.05)), 0, MOUSE_AT.z + wigTotalZ); mouseBody.material.color.copy(mouseColor).lerp(hitColor, S.mouseDown && mouseOn ? 1 : 0);
  // S.rate 是「最近敲键的累积速率」：每次按键 +1，每秒按 exp(-1.2t) 衰减。
  // fast 是它的归一化版本：0 = 不紧不慢地敲，1 = 疯狂连打。
  // ⚠️ 之前这里写的是 `const fast = 0;` —— 硬编码的 0，把累加出来的 S.rate 整个丢掉了。
  // 结果就是「尾巴不随打字速度变化」「敲得再快身体也不紧绷」全都失效。
  S.rate *= Math.exp(-dt * 1.2);
  const fast = clamp(S.rate / 6, 0, 1);
  S.thump *= Math.exp(-dt * 13);

  // --- tail state machine ------------------------------------------------
  // This runs BEFORE the frame-rate throttle below, and that matters.
  //
  // The throttle skips the whole render body on most frames when the cat is
  // idle (the desktop build drops to 15 fps). If the tail's state lived
  // inside the render body it would only advance on the frames that are
  // actually drawn — so the tail would freeze mid-wag, and the "tail curls
  // up when the cat falls asleep" transition would never complete: S.tailDown
  // is an exponential approach that needs many frames to get close to 1.
  //
  // Advancing it here means the tail animates on real time regardless of
  // the current frame-rate tier.
  const actNow = S.act, crouchNow = actNow === 'pounce' && (S.actUntil - t) > 520;

  // ---------- 怒意 ----------
  //
  // 敲得太快猫就生气。判据是「最近敲键的累积速率」S.rate：
  // 每次按键 +1、每秒按 exp(-1.2t) 衰减，所以稳定状态下
  // S.rate ≈ 每秒按键数 / 1.2 —— 要越过 5.5 得每秒敲 6.6 下以上
  // （大约 150ms 一下）。日常打字不会触发，只有真在赶稿才会。
  //
  // 睡着了不生气，被撸的时候也不生气 —— 后者更要紧：
  // 一边撸猫一边打两下字，不该让猫当场翻脸。
  // triggerAction('angry') 装的怒意：到点之前直接顶满，不看打字速率（打字攒出来的那套照旧）。
  const angry = (!asleep && !S.pet) ? (t < S.angryUntil ? 1 : S.rate > 5.5 ? clamp((S.rate - 5.5) / 3.5, 0, 1) : 0) : 0;
  S.angry = angry;
  if (angry > 0.3) {
    // 生气的猫用尾巴砸桌子：一条正弦波驱动尾巴一上一下地甩。
    // 砸到最低点（slamWave > .85）时，让整个身体跟着一沉（thump）。
    const slamWave = Math.sin(t * (0.013 + 0.009 * angry));
    const slamTarget = slamWave > 0 ? 1 : 0.05;
    S.tailDown = (S.tailDown || 0) + (slamTarget - (S.tailDown || 0)) * ease(slamWave > 0 ? 24 : 11);
    if (slamWave > 0.85 && S.tailDown > 0.82) S.thump = Math.max(S.thump, 0.42 * angry);
  } else {
    S.tailDown = (S.tailDown || 0) + ((asleep ? 1 : 0) - (S.tailDown || 0)) * ease(2.6);
  }
  // The tail's own state — a damped spring that every keystroke kicks.
  // Nothing here is driven by a clock, so when the user stops typing the
  // tail coasts to a stop by itself.
  let tailWagNow = updateTail(t, dt, fast, typing, asleep);
  // Crouching makes the cat tremble, and the tail trembles with it. This one
  // IS a clock, but it only runs while the cat is actually crouching.
  if (crouchNow) tailWagNow += Math.sin(t / 60) * 0.16;
  // AI 编程伴侣：思考的时候尾巴慢慢地摇；干完了摇得欢快一点。
  // 这两条是叠在弹簧尾巴上的**额外**摆动，不去 kick 弹簧 ——
  // kick 出来的会像打字时那样一抽一抽，这里要的是慢悠悠地晃。
  if (agentOn && agent === 'thinking') tailWagNow += Math.sin(t / 1500) * 0.09;
  if (agentOn && agent === 'done') tailWagNow += Math.sin(t / 230) * 0.2;
  S.tailWag = tailWagNow;

  if (dead) return;
  // 帧率节流：距上次渲染不足当前档位的间隔时，这一帧什么都不画，
  // 直接把下一帧推到该画的时候。
  // 关键：dt 仍按真实时间推进（见函数开头），所以降频不会让动作变慢，
  // 只是画面刷新得少 —— 视觉上是流畅的慢动作，而不是卡顿。
  if (!shouldRenderNow(t)) { scheduleNext(t); return; }
  // 性能观测：默认关闭。只有外部把 window.__perfProbe 置为 true 时才记录，
  // 避免正式版每帧都做数组操作（这点开销虽小，但白给）。
  // 开启后 window.__frameMarks 是「只增不清」的渲染时刻序列，
  // 外部按时间窗取差值即可算出真实帧率与帧间隔分布。
  if (typeof window !== 'undefined' && window.__perfProbe) {
    window.__frameMarks = window.__frameMarks || [];
    window.__frameMarks.push(Math.round(t));
    if (window.__frameMarks.length > 600) window.__frameMarks.shift();
  }
  const w = stageEl.clientWidth, h = stageEl.clientHeight; if (!w || !h) { raf = requestAnimationFrame(frame); return; }
  zzz.style.fontSize = (w * 0.063) + 'px';
  // ---- 画布尺寸与相机取景 ------------------------------------------------
  //
  // ⚠️ 判定必须和 three.js 内部**完全一致**：setSize() 写的是
  //      canvas.width = Math.floor(w * pixelRatio)
  // 旧代码拿 Math.round 去比 —— pixelRatio 带小数时两者永远对不上，
  // 于是每帧都重跑一次 setSize，白白重建一遍缓冲区。
  //
  // devicePixelRatio 也得跟着刷新：像素比是初始化时定死的，
  // 而窗口被拖到另一块缩放不同的屏幕上时它会变，不刷新画面就糊了。
  const dpr = Math.min(2, devicePixelRatio || 1);
  if (dpr !== renderer.getPixelRatio()) renderer.setPixelRatio(dpr);
  if (renderer.domElement.width !== Math.floor(w * dpr) || renderer.domElement.height !== Math.floor(h * dpr)) renderer.setSize(w, h, false);
  // 取景跟窗口长宽比挂钩。旧写法是 `w/h < 1 ? 38 : 31` ——
  // 长宽比跨过 1 的那一瞬间画面会跳 24%（tan19°/tan15.5°），
  // 看着就像猫突然变大/变小。
  // 现在改成在 1 附近**连续**过渡；横屏仍然是 31、明显竖屏仍然是 38，
  // 两个基准取景一个都没动，只有中间那 8% 的窄带被抹平了。
  const aspect = w / h, fov = aspect >= 1 ? 31 : 31 + 7 * Math.min(1, (1 - aspect) / 0.08);
  if (camera.aspect !== aspect || camera.fov !== fov) { camera.aspect = aspect; camera.fov = fov; camera.updateProjectionMatrix(); }
  if (VIEW.has('a')) S.spin = +(VIEW.get('a') as string);
  // 自动旋转：dir 决定往哪转。
  //   dir=+1 → S.spin 递增（相机绕到 +X 侧，猫脸朝屏幕左甩）
  //   dir=-1 → S.spin 递减（相机绕到 -X 侧，猫脸朝屏幕右甩）
  // 皮肤编辑器里的拖动方向是「往右拖 → 猫脸往右转」（跟手），
  // 所以编辑器的「转一圈」按钮用 dir=-1，和拖动保持同一个方向。
  if (S.spinning) {
    const dir = S.spinDir >= 0 ? 1 : -1;
    S.spin += dt * 2.4 * dir;
    if (dir > 0 ? S.spin >= Math.PI * 2 : S.spin <= 0) { S.spin = 0; S.spinning = false; }
  }
  camera.position.set(Math.sin(S.spin) * CAM.z, CAM.y, Math.cos(S.spin) * CAM.z + (1 - Math.cos(S.spin)) * LOOK.z); camera.lookAt(LOOK);

  // keys
  const jolt = 0.03 * Math.exp(-(t - S.jolt) / 55); board.position.y = -jolt;
  keys.forEach(k => { if (!k.down && k.glow > 0) k.glow = Math.max(0, k.glow - dt * 5); k.mesh.position.y = 0.145 - (k.down ? 0.045 : 0); (k.mesh.material as THREE.MeshBasicMaterial).color.copy(k.base).lerp(hitColor, k.glow); });

  // body
  S.phase += dt * (asleep ? 0.9 : 1.7 + Math.min(1.4, S.rate * 0.14));
  const breath = reduceMotion ? 0 : Math.sin(S.phase), bounceE = (t - S.bounceAt) / 420, bounce = bounceE < 1 ? Math.sin(Math.PI * bounceE) : 0;
  const reach = (paws.L.pos.z > 0.86 ? paws.L.pos.x - REST.L.x : 0) + (paws.R.pos.z > 0.86 ? paws.R.pos.x - REST.R.x : 0);
  const act0 = S.act, stretching = act0 === 'stretch', licking = act0 === 'lick', yawning = act0 === 'yawn', pouncing = act0 === 'pounce', actLeft = S.actUntil - t;
  const yawn = yawning ? Math.sin(clamp(1 - actLeft / 1900, 0, 1) * Math.PI) ** 0.7 : 0, crouch = pouncing && actLeft > 520, swat = pouncing && actLeft <= 520 && actLeft > 120;
  if (pouncing && actLeft <= 520 && !S.pounced) { S.pounced = true; S.bounceAt = t; } if (!pouncing) S.pounced = false;
  S.loaf = 0; S.low = (S.low || 0) + ((stretching ? 1 : crouch ? 0.55 : 0) - (S.low || 0)) * ease(crouch ? 9 : 5);
  const loaf = S.loaf, squat = 1 - 0.4 * loaf - 0.16 * S.low;       // asleep the cat settles down into a loaf; a stretch dips the chest
  // 炸毛（error 演的）：没有「毛一根根竖起来」的模型，
  // 用身体胀大一点点来表现。只胀 4% —— 再多就成了「变胖」，不是「炸毛」。
  // 强度自己慢慢消下去，所以不会一直胀着。
  S.agentRuffle = Math.max(0, (S.agentRuffle || 0) - dt * 0.5);
  const ruffle = S.agentRuffle;
  torso.scale.set(P.bodyW * (1 + 0.14 * loaf + breath * (0.012 + 0.012 * loaf) - bounce * 0.03 + 0.04 * ruffle), P.bodyH * squat * (1 + breath * 0.012 + bounce * 0.05 - S.thump * (0.012 + 0.02 * fast)), 1 + 0.1 * loaf + breath * 0.02 + 0.05 * ruffle);
  // The body leans toward what the paws are doing, so the arms keep their length instead of stretching.
  // 前倾目标：手伸到多远，猫的上半身就跟进多少。
  //
  // ⚠️ 这里以前是个「只升不降」的棘轮 ——
  //   if (farZ) S.fwdGoal = clamp(0.14 + (farZ - KB.z0) * 0.32, 0.14, 0.42);
  // 只在 farZ 非零时赋值，键位够远就把 fwdGoal 顶高，之后再也不落回来。
  // 于是猫会随着使用时长一寸寸往镜头方向挪（头也跟着凑近），
  // 画面上就是「猫在慢慢变大」，而且停手之后也回不去。
  //
  // 现在改成：手伸出去时快速跟到目标，手收回来时慢慢退回基准。
  let farZ = 0; for (const sd of ['L', 'R']) { const q = paws[sd]; if (q.held || t - q.tapAt < 260) farZ = Math.max(farZ, q.to.z); }
  const reachGoal = farZ ? clamp(0.14 + (farZ - KB.z0) * 0.32, 0.14, 0.42) : 0;
  S.fwdGoal += (reachGoal - S.fwdGoal) * ease(farZ ? 12 : 0.9);
  // ⚠️ 被拖着走的时候**不能**朝镜头前倾。
  //   前倾是 upper.matrix 的 z += fwd*y —— 上半身整体往镜头挪，
  //   画面上猫会明显变大（实测轮廓宽 +28%）。
  //   拖动时鼠标一直压在猫身上，全局钩子的 mousemove 源源不断，
  //   mousing 恒为真 → 前倾恒为 0.2 → 整个拖动过程猫一直是鼓着的，
  //   用户的观感就是「**一边拖一边越变越大**」，松手后还要两秒才缩回去。
  //
  //   注意只掐掉「前倾」和「侧倾」，mousing 本身保持不变 ——
  //   它还管着「猫要不要扭头去看鼠标」和「猫算不算在待机」，
  //   一起掐掉会让拖动中的猫开始做随机待机动作（舔爪、甩耳朵），更难看。
  const fwdTarget = asleep || S.dragging ? 0 : mousing ? 0.2 : hover ? S.fwdGoal : 0;
  S.fwd += (fwdTarget - S.fwd) * ease(7);
  S.sx += (clamp(reach * 0.13, -0.2, 0.2) - DESK_DIR * S.mouseLean * 0.24 - S.sx) * ease(9);
  const sx = S.sx + S.thump * S.thumpSide * 0.012 + (crouch ? Math.sin(t / 55) * 0.02 : 0), fwd = S.fwd;
  upper.matrix.set(1, sx, 0, 0,  0, 1 - fwd * fwd * 0.35, 0, 0,  0, fwd, 1, 0,  0, 0, 0, 1);
  // The tail's state was already advanced above — before the frame-rate
  // throttle — so all that is left here is to push it onto the mesh.
  poseTail(S.tailDown < 0.003 ? 0 : S.tailDown > 0.997 ? 1 : S.tailDown, S.tailWag,
    Math.sin(t / 900) * (1 - S.tailDown));

  // head
  const happy = t < S.happyUntil, calm = !typing && !asleep && !happy && !mousing;
  if (S.wantStretch) { S.wantStretch = false; if (calm && !reduceMotion) { S.act = 'stretch'; S.actUntil = t + 1700; S.nextAct = t + rnd(6000, 12000); } }
  if (calm && !reduceMotion && t > S.nextAct) { const pool = ['lookL', 'lookR', 'tilt', 'ear', 'ear', 'lick', 'lick']; S.act = pool[Math.floor(Math.random() * pool.length)]; S.actUntil = t + ({ ear: 420, lick: 3200 }[S.act] || 1700); S.nextAct = t + rnd(6000, 14000); }
  if (S.act && (t > S.actUntil || !calm)) S.act = null;
  const looking = typing && t - S.lastKey < 1000;
  // 保密模式优先于一切跟随行为：只要还在输密码，猫就不看密码框。
  advanceSecret(t);                              // 每帧只在这里推进状态机
  const secret = S.secret ? secretBehavior(t) : null;
  // 保密时不要被随机的待机小动作（舔爪、甩耳朵、歪头）打断表演，否则三种神态就串味了。
  if (secret) { S.act = null; S.actUntil = 0; S.nextAct = t + 4000; }
  // While the real cursor is moving, the cat watches the cursor itself: direction is measured from the head's place on screen.
  const follow = mousing && S.pointer && !(demo && t < S.demoMouse); let pdx = 0, pdy = 0;
  if (follow) { proj.setFromMatrixPosition(head.matrixWorld).project(camera); pdx = S.pointer!.x - proj.x; pdy = S.pointer!.y + proj.y; }
  let turnT = asleep ? 0 : secret ? secretTurn(secret, S.secret!.dir) : follow ? clamp(pdx * 0.5, -0.4, 0.4) : mousing ? -0.36 * DESK_DIR : looking ? (S.lastSide === 'L' ? -0.3 : 0.3) : S.act === 'lookL' ? -0.45 : S.act === 'lookR' ? 0.45 : S.pointer && !typing ? clamp(S.pointer!.x, -1, 1) * 0.22 : 0;
  let nodT = asleep ? 0.5 : secret ? (secret === 'peek' ? -0.05 : 0.12) : yawning ? -0.3 * yawn : crouch ? 0.16 : happy ? -0.12 : licking ? 0.34 + Math.sin(t / 140) * 0.09 : stretching ? -0.18 : looking ? 0.3 : follow ? clamp(pdy * 0.5, -0.28, 0.4) : mousing ? 0.22 : S.pointer && !typing ? clamp(S.pointer!.y * 0.2, -0.16, 0.2) : 0, tiltT = asleep ? 0.16 : secret ? (secret === 'peek' ? 0.08 : -0.05) : licking ? -0.12 : S.act === 'tilt' ? 0.2 : happy ? (S.petSide || -1) * 0.1 + Math.sin(t / 330) * 0.06 : 0;
  // triggerAction 的两种限时姿态，叠在日常动作之上、让位给 AI 伴侣的表演（下面那段）。
  //   挠下巴 —— 头往上抬（配合 happy 的眯眼）；好奇 —— 歪着头看。
  if (t < S.chinUntil) nodT = -0.24;
  if (t < S.curiousUntil) tiltT = 0.22;
  // AI 编程伴侣的表演盖过日常动作（鼠标跟随、待机小动作）——
  // Claude Code 在等你确认的时候，猫得看着你，不能还在追着鼠标跑。
  // 但让位给保密模式（输密码时什么都不许看）和用户自己的操作（见帧里的 userBusy）。
  if (agentOn) {
    if (agent === 'waiting') { turnT = 0; nodT = -0.22; tiltT = 0; }        // 抬头看屏幕中间（看你）
    else if (agent === 'thinking') { turnT = 0; nodT = -0.1; tiltT = 0; }    // 眼睛往上看
    else if (agent === 'error') { turnT = 0; nodT = 0.16; tiltT = 0.04; }    // 低下头，炸毛
  }
  // 保密模式下转头要更利落：偷看时得快点转过去，被发现时也得立刻转回来。
  const turnEase = secret ? 14 : 7;
  S.turn += (turnT - S.turn) * ease(turnEase); S.nod += (nodT - S.nod) * ease(secret ? 11 : 6); S.tilt += (tiltT - S.tilt) * ease(secret ? 11 : 5);
  S.lastTurnT = turnT; S.lastSecret = secret;
  { const w = (t - (S.wokeAt || -1e9)) / 750; S.shake = w > 0.15 && w < 1 ? Math.sin(w * 26) * 0.16 * (1 - w) : 0; }
  // 生气的时候头会抖：angJit 是一个快速的小幅摆动，越生气摆得越猛。
  // 同时整体往前一压（rotation.x 加一点 angry），像是在憋着不发火。
  const angJit = (S.angry || 0) > 0.4 ? (S.angry - 0.4) * 0.06 * Math.sin(t / 28) : 0;
  // triggerAction('dizzy')：晕 —— 头慢慢画圈。比「刚睡醒」那套抖慢得多、幅度也大，
  // 直接加在最终转角上（不走 S.turn / S.tilt，否则会被下面的缓动吃掉一半）。
  let dizTurn = 0, dizTilt = 0;
  { const w = (t - (S.dizzyAt || -1e9)) / 1400; if (w > 0 && w < 1) { const k = Math.sin(w * Math.PI); dizTurn = Math.sin(w * Math.PI * 6) * 0.22 * k; dizTilt = Math.cos(w * Math.PI * 6) * 0.18 * k; } }
  head.rotation.set(S.nod + S.thump * (0.05 + 0.05 * fast) + (S.angry || 0) * 0.08, S.turn + S.shake + angJit + dizTurn, S.tilt - angJit * 0.5 + dizTilt);
  // 头顶的怒气符号：怒意过了 .35 才冒出来，并且带脉动（越气越大）。
  angerMark.visible = (S.angry || 0) > 0.35;
  if (angerMark.visible) angerMark.scale.setScalar(0.85 + 0.25 * Math.sin(t / 65));
  // 耳机：放音乐的时候跟着节拍轻轻点头（没放就老老实实戴着）。
  if (hpGroup.visible) {
    hpGroup.position.y = hpPlaying ? 0.018 * Math.sin(t / 90) : 0;
    hpGroup.rotation.z = hpPlaying ? 0.025 * Math.sin(t / 130) : 0;
  }
  head.position.z = 0.1 - fwd * 0.5 + 0.3 * loaf; head.position.y = (2.3 * P.bodyH + P.neck) * (1 - 0.43 * loaf - 0.16 * S.low) + breath * 0.018 + bounce * 0.09 - (asleep ? 0.14 : 0) - S.thump * 0.02;
  { const py = head.position.y; headFix.matrix.set(1, -sx, 0, sx * py,  0, 1, 0, 0,  0, -fwd, 1, fwd * py,  0, 0, 0, 1); }
  // 耳朵抖的三种来由共用同一个正弦：待机动作 'ear'、triggerAction('curious') 的第一下、
  // 保密模式偷看被抓住（幅度小一半）。
  const earPhase = S.act === 'ear' ? (S.actUntil - t) / 420 : (t - (S.curiousAt || -1e9)) < 420 ? (t - S.curiousAt) / 420 : -1;
  const flick = earPhase >= 0 ? Math.sin(earPhase * Math.PI * 2) * 0.28
    : (S.secret && S.secret.jumpAt && t - S.secret.jumpAt < 260) ? Math.sin((t - S.secret.jumpAt) / 260 * Math.PI * 2) * 0.16 : 0;   // 偷看被抓住时耳朵抖一下
  { const relax = S.lidDir < 0 ? 0.2 * smooth(0.5, 1, S.lid) : 0; ears[0].rotation.z = 0.24 + relax + flick + 0.16 * ruffle; ears[1].rotation.z = -0.24 - relax - flick * 0.5 - 0.16 * ruffle; ears[0].rotation.x = ears[1].rotation.x = -0.32 * fast; }   // ruffle: 炸毛时两只耳朵往外支起来

  // eyes
  if (t > S.blinkAt) { S.blinkUntil = t + 130; S.blinkAt = t + rnd(2600, 5600); }
  S.lidDir = 1;                      // happy: lower lid rises into an arch; blink and sleep: upper lid comes down
  const lidT = asleep || t < S.blinkUntil || happy || licking || stretching || yawn > 0.25 ? 1 : 0; S.lid += (lidT - S.lid) * (1 - Math.exp(-realDt * (lidT > S.lid ? 34 : 16)));   // eyelids keep real time even if frames are dropped
  // AI 编程伴侣的视线：干活时盯着键盘，思考 / 等确认时往上看。
  // 优先级在鼠标跟随之上（鼠标在动也得先看「在干活」的那块屏幕），
  // 但让位给保密模式（输密码时什么都不许看）和用户自己的操作（见帧里的 userBusy）。
  // ⚠️ `idle` **不接管视线**：它是默认状态，一旦接管猫就不看鼠标了，
  //    「跟随光标」这个基本功能会莫名其妙失灵。
  // gx 正负 = 左右；gy 正负 = 上下（正 = 往下看键盘，负 = 往上看）。
  let agentGx = 0, agentGy = 0, agentHas = false;
  if (agentOn) {
    if (agent === 'working') { agentHas = true; agentGx = S.lastSide === 'L' ? -0.5 : 0.5; agentGy = 1; }
    else if (agent === 'thinking') { agentHas = true; agentGx = 0; agentGy = -0.45; }
    else if (agent === 'waiting') { agentHas = true; agentGx = 0; agentGy = -0.3; }
    else if (agent === 'done') { agentHas = true; agentGx = 0; agentGy = -0.15; }
  }
  const gx = secret ? (secret === 'peek' ? S.secret!.dir * 0.55 : -S.secret!.dir * 0.5) : agentHas ? agentGx : follow ? clamp(pdx * 2.2, -1, 1) : mousing ? -0.8 * DESK_DIR : looking ? (S.lastSide === 'L' ? -0.5 : 0.5) : S.pointer ? clamp(S.pointer!.x * 1.2, -1, 1) : 0, gy = agentHas ? agentGy : follow ? clamp(pdy * 2.2, -1, 1) : looking || mousing ? 1 : S.pointer ? clamp(S.pointer!.y * 1.3, -1, 1) : 0;
  S.gazeX += (gx - S.gazeX) * ease(9); S.gazeY += (gy - S.gazeY) * ease(9);
  // 保密模式的三种眼神：
  //   away —— 眼睛半眯、目光飘向别处，一副「我不知道你在干嘛」的迷茫；
  //   peek —— 眼睛睁大、目光直勾勾盯着密码框，心虚又好奇；
  //   继续输入 —— 立刻眯回去（上面的 secretTyped 会补一次眨眼，装作什么都没发生）。
  // 注意 widen 只放大瞳孔；要让眼睛真的「睁大 / 眯起」，得缩放眼高（h）。
  const secretOpen = secret ? (secret === 'peek' ? 1.22 : 0.58) : 1;   // 眼睛开合
  const secretPupil = secret ? (secret === 'peek' ? 1.35 : 0.85) : 1;   // 瞳孔大小
  // 「严肃」有两种来源：毛色自带的 stern（元首猫），以及敲得太快攒出来的怒意。
  // 合成一个 effStern 往下传 —— 眯眼、睁大瞳孔、眉毛都跟着它走。
  const effStern = Math.max(stern, (S.angry || 0) * 0.95);
  const squint = 1 - 0.36 * effStern;                                  // 半垂眼：整只眼睛略扁（元首猫 / 生气）
  const widen = (looking ? 1.25 : pouncing ? 1.9 : 1) * (1 - 0.3 * fast) * (1 - 0.22 * effStern) * secretPupil;
  const ex = 0.37 * P.eyeSpread, ey = P.eyeY, er = 0.205 * P.eyeSize, iry = er * 0.74, c = S.lid, dir = S.lidDir || 1;
  for (const e of eyes) {                                           // the eye keeps its shape; a fur-coloured lid slides over it and leaves a soft crescent
    // Closing: the eye squashes flat, then becomes one clean curved line (down-curve for a blink or sleep, arch when happy).
    const pet = dir < 0, shut = c > 0.7, h = iry * mix(1, pet ? 0.7 : 0.3, smooth(0, 0.8, c)) * secretOpen, eyc = ey + (dir * h * (pet ? 0.84 : 0.7) - iry) * smooth(0.35, 0.7, c);   // the closed line rests half an eye below the eye's centre
    e.iris.material = shut ? M.shut : M.eye;
    fillPatch(e.iris, e.s * ex, eyc, er * (shut ? (pet ? 0.8 : 0.92) : 1), h * squint, e.s * P.eyeTilt, 0.008);
    const prx = er * 0.3 * widen, dx = clamp(S.gazeX * er * 0.42, -(er * 0.9 - prx), er * 0.9 - prx);
    const room = h * squint * Math.sqrt(Math.max(0, 1 - ((Math.abs(dx) + prx * 0.7) / er) ** 2));   // how tall the eye is where the pupil sits
    const pry = Math.min(er * 0.62, room * 0.68), dy = clamp(-S.gazeY * iry * 0.34, -(room - pry), room - pry);
    fillPatch(e.pupil, e.s * ex + dx, eyc + dy, prx, pry, e.s * P.eyeTilt * 0.5, 0.013);
    e.pupil.visible = c < 0.45;
    e.lid.visible = shut;
    if (shut) {
      fillPatch(e.lid, e.s * ex, eyc + dir * h * (pet ? 0.32 : 0.6), er * (pet ? 0.8 : 1.08), h, e.s * P.eyeTilt, 0.018);
    }
    // 半垂「严肃眼」：毛色上眼睑只压在眼睛椭圆内部，不越界到额头纹理上，
    // 否则会在斜刘海黑斑里戳出一条白杠。只做神态，不引入任何符号。
    //
    // ⚠ 生气的时候这根眉条会**往下压、加粗、变斜** —— 怒气就靠它表达。
    //   眼睛本身只跟着 effStern 眯一点，其余（瞳孔、虹膜形状）不变。
    e.brow.visible = effStern > 0.05 && !shut && c < 0.55;
    if (e.brow.visible) {
      const ang = S.angry || 0;
      fillPatch(e.brow, e.s * ex, eyc + h * squint * (0.52 - 0.12 * ang), er * 1.06, h * squint * (0.3 + 0.1 * ang), (0.12 + 0.36 * ang) * e.s, 0.022);
    }
    // 脸红有两种：被撸时的害羞红，和生气时的「气到涨红」——
    // 后者是喜剧效果，但也让「生气」这件事一眼就能看出来。
    const joy = Math.max(pet ? smooth(0.5, 1, c) : 0, (S.angry || 0) * 0.75);
    e.blush.visible = joy > 0.02;
    if (e.blush.visible) fillPatch(e.blush, e.s * ex * 1.42, ey - er * 1.3, er * 0.46 * joy, er * 0.25 * joy, 0, 0.007);
  }

  // paws
  for (const side of ['L', 'R']) {
    const p = paws[side], since = t - p.tapAt;
    if (since < STRIKE) {
      const k = 1 - Math.pow(1 - Math.min(1, since / 60), 3); p.pos.lerpVectors(p.from, p.to, k);
      p.pos.y = since < RISE ? mix(p.from.y, Math.max(p.from.y, p.to.y + 0.7), since / RISE) : mix(Math.max(p.from.y, p.to.y + 0.7), p.to.y - 0.03, Math.pow((since - RISE) / FALL, 2));
    } else {
      if (!p.landed) land(p, t);
      if (p.held) { p.pos.x += (p.to.x - p.pos.x) * ease(30); p.pos.z += (p.to.z - p.pos.z) * ease(30); p.pos.y += (p.to.y - 0.04 - p.pos.y) * ease(30); }
      else if (side === MOUSE_PAW && mouseOn && since > STRIKE + 110) { p.mode = 'mouse'; tmpGoal.copy(mouseGroup.position); tmpGoal.y = 0.3 - (S.mouseDown ? 0.05 : 0); tmpGoal.z += 0.02; p.pos.lerp(tmpGoal, ease(16)); }
      else if (licking && side === 'R' && since > STRIKE + 110) { p.mode = 'lick'; head.getWorldPosition(tmpGoal); tmpGoal.x += 0.06; tmpGoal.y += -0.5 * P.headSize - Math.sin(t / 140) * 0.06; tmpGoal.z += 0.66 * P.headSize; p.pos.lerp(tmpGoal, ease(12)); }
      else if (swat && side === (S.pointer && S.pointer!.x > 0 ? 'R' : 'L') && since > STRIKE + 110) { p.mode = 'swat'; tmpGoal.set((side === 'L' ? -1 : 1) * 0.62, 1.25, 1.05); p.pos.lerp(tmpGoal, ease(26)); }
      else if ((stretching || loaf > 0.05) && since > STRIKE + 110) { p.mode = 'rest'; tmpGoal.copy(REST[side]); tmpGoal.z += stretching ? 0.85 : 0.2 * loaf; p.pos.lerp(tmpGoal, ease(8)); }
      else if (since > STRIKE + 110) { p.mode = hover ? 'up' : 'rest'; const goal = hover ? tmpGoal.copy(UP[side]) : REST[side]; if (hover) goal.z += fwd * 0.6; p.pos.lerp(goal, ease(hover ? 20 : 9)); if (hover) p.pos.y += Math.sin(t / 240 + (side === 'L' ? 0 : 1.8)) * 0.004; }
    }
    shoulderW.copy(SHOULDER[side]); shoulderW.x += sx * shoulderW.y; shoulderW.z += fwd * shoulderW.y; shoulderW.y = shoulderW.y * (1 - fwd * fwd * 0.35) * squat + breath * 0.02 + bounce * 0.06; drawLimb(p, shoulderW);
  }

  renderer.render(scene, camera);
  if (!firstFrameDone) { firstFrameDone = true; if (options.onFirstFrame) options.onFirstFrame(); }
  // labels above the keys that were hit
  tongue.visible = licking && paws.R.mode === 'lick'; if (tongue.visible) { const k = Math.sin(t / 140); tongue.position.y = -0.38 - 0.05 * k; tongue.scale.set(0.06, 0.085 + 0.03 * k, 0.04); }
  mouth.visible = yawn > 0.04; if (mouth.visible) fillPatch(mouth, 0, -0.29 - 0.05 * yawn, 0.03 + 0.085 * yawn, 0.01 + 0.14 * yawn, 0, 0.012);
  zzz.style.display = asleep ? 'block' : 'none';
  if (asleep) { head.getWorldPosition(proj); proj.x += 0.5; proj.y += 0.5; proj.project(camera); zzz.style.left = ((proj.x + 1) / 2 * w) + 'px'; zzz.style.top = ((1 - proj.y) / 2 * h) + 'px'; }
  S.chips = S.chips.filter(c => {
    // 最后一道防线：无论 keyup 是否到达、状态是否错乱，标签都不能常驻。
    if (!c.gone && t - c.born > CHIP_MAX) c.gone = t;
    const out = c.gone ? (t - c.gone) / 240 : 0; if (out >= 1) { c.el.remove(); return false; }
    proj.set(c.k.x, 0.75, c.k.z).project(camera); c.el.style.left = ((proj.x + 1) / 2 * w) + 'px'; c.el.style.top = ((1 - proj.y) / 2 * h - out * 8) + 'px'; c.el.style.opacity = String(Math.min(1, (t - c.born) / 80) * (1 - out)); return true; });

  // 帧末统一调度下一帧（渲染节奏由 shouldRenderNow 门控）。
  scheduleNext(t);
}

/* ---------- 保密模式：输入密码时小猫装作没看见 ---------- */
// 场景：光标停在密码框里，用户正在输入。
//   1) 输入过程中：猫扭头看向密码框的**反方向**，一副「我不知道你在干嘛」的样子；
//   2) 用户停下几秒没输入：猫**偷偷**扭向密码框偷看一眼；
//   3) 用户一继续输入：猫立刻把头扭回去，重新装作没看见。
const SECRET = {
  IDLE_DELAY: 2600,     // 停顿多久后开始偷看（ms）
  PEEK_MS: 1200,        // 偷看一次持续多久（ms）——短促的一瞥，像做贼心虚
  PEEK_GAP: 4200,       // 两次偷看之间的最小间隔（ms），免得偷看太频繁
  TURN: 0.62,           // 扭头看向反方向的最大转角（弧度）
  PEEK_TURN: 0.34,      // 偷看时转多少
};
// 返回当前该看向哪里：'away' 装作没看见、'peek' 偷看、null 不在保密状态。
// **这个函数必须是纯函数**：不能有副作用。
// 早先的写法在函数里改 peekUntil，结果渲染循环和外部查询会互相"抢"状态——
// 外部查询抢先消费掉偷看窗口，渲染循环永远看不到 'peek'，头就卡在反方向不动。
// 现在把状态的推进交给 advanceSecret()，每帧在 frame() 里调用一次；
// secretBehavior() 只负责"读"，随便调多少次结果都一样。
// 状态机：
//   lastInput —— 最后一次输入的时刻。输入一停，IDLE_DELAY 之后猫就"忍不住"想偷看。
//   peekUntil —— 本次偷看的截止时刻（偷看是短促的一瞥，不是长时间盯着）。
//   peeked    —— 上一次偷看是否已经结束过（用来算下次偷看的时间）。
function secretBehavior(t) {
  const g = S.secret;
  if (!g) return null;
  if (t < g.peekUntil) return 'peek';                      // 正在偷看
  if (t - g.lastInput < SECRET.IDLE_DELAY) return 'away';  // 还在输入，装作没看见
  if (g.peeked && t < g.nextPeek) return 'away';           // 上一眼还没看够，忍住
  return 'peek';                                           // 该偷看了（由 advanceSecret 开启窗口）
}
// 每帧推进一次保密状态机（唯一允许改状态的地方）。
function advanceSecret(t) {
  const g = S.secret;
  if (!g) return;
  if (t < g.peekUntil) return;                             // 正在偷看
  if (t - g.lastInput < SECRET.IDLE_DELAY) return;         // 还在输入
  if (g.peeked && t < g.nextPeek) return;                  // 忍住
  g.peekUntil = t + SECRET.PEEK_MS;                        // 开启一次偷看
  g.peeked = true;
  g.nextPeek = t + SECRET.PEEK_GAP;
}
// 保密时的转角：'away' 看向反方向，'peek' 看向密码框方向。
function secretTurn(mode, dir) {
  if (mode === 'peek') return dir * SECRET.PEEK_TURN;
  return -dir * SECRET.TURN;
}

// A coat is named by its id; an unknown id falls back to the first coat.
const coatIndex = id => Math.max(0, COATS.findIndex(c => c.id === id));
setCoat(coatIndex(options.coat)); applyShape();
raf = requestAnimationFrame(frame);

/* ---------------------------------------------------------------------------
 * The skin editor.
 *
 * These are plain functions rather than methods on the returned object:
 * editorBegin() calls editorEnd() and editorPreview(), and inside a method
 * `this` is the object, not the closure. The object below just forwards to
 * them so callers have a tidy API.
 * ------------------------------------------------------------------------- */
// The slot names the editor can paint on.
function texSlots() {
  return ['body', 'head', ...skins.LEG_KEYS, 'tail'];
}

// Wear a skin object saved by the editor.
  //
// The artwork travels with the skin as PNG images (skin.textures, keyed by
// slot). They load asynchronously, so the flat colours stand in for a
// moment and then the artwork takes over.
function wearSkin(skin) {
  const c = skins.normalizeCustom(skin);
  if (!c) return false;
  const custom = {};
  for (const slot of texSlots()) {
    const url = c.textures && c.textures[slot];
    if (!url) continue;
    const img = new Image();
    img.onload = () => {
      const t = new THREE.CanvasTexture(img);
          custom[slot] = { t };
      // The image may arrive after the skin is on, so re-apply.
      if (currentSkin === c) applySkinMaterials(c);
    };
    img.src = url;
  }
  currentCustomTextures = custom;

// The proportions come with the skin. Applying them rebuilds the
// geometry, so they go on before the materials are attached.
  const patch = {};
  for (const [k, , lo, hi] of skins.SHAPE) {
    if (!(k in (c.shape || {}))) continue;
    const v = Number(c.shape[k]);
    if (Number.isFinite(v)) patch[k] = clamp(v, lo, hi);
  }
  if (Object.keys(patch).length) {
    for (const [k] of skins.SHAPE) if (k in patch) P[k] = patch[k];
    applyShape();
  }
  applySkin(-1, c);
  return true;
}

// Open an editor session.
//
// `base` is either:
//   { kind: 'coat', id }     start from one of the built-in coats
//   { kind: 'skin', skin }   start from a skin the user saved before
//   null                     start from scratch
//
// `carry` is optional: a map of slot → canvas holding brush strokes the user
// painted before this session began. They are put back on the stroke layer,
// so swapping the base does not throw the painting away.
//
// Returns the draft skin the editor starts with.
function editorBegin(base: any, carry?: Record<string, HTMLCanvasElement>) {
  // Close any previous session first.
  //
  // The listener is kept: the editor panel is still on screen and is about
  // to open a new session, so it re-subscribes and stays deaf to nothing.
  if (editor) editorEnd(null, true);

  const slots = texSlots();
  const tex = {};
  for (const slot of slots) {
    tex[slot] = {
      // The live texture the cat shows.
      live: makeSlotTexture(),
      // The three layers it is composited from.
      baseColor: '#888888',
      pattern: makeSlotTexture(),
      stroke: makeSlotTexture(),
      // The undo stack: a copy of the stroke layer before each change.
      history: [],
    };
  }

  let draft;
  if (base && base.kind === 'skin' && base.skin) {
    draft = skins.normalizeCustom(base.skin);
    // A saved skin remembers each slot's own base colour, so re-opening it
    // and changing one picker still cannot leak into the other slots.
    if (!draft.slotBase || typeof draft.slotBase !== 'object') draft.slotBase = {};
    // Seed each slot from the saved artwork. The images load
    // asynchronously, so the slot starts as the flat colour and is
    // replaced a moment later.
    for (const slot of slots) {
      const url = draft.textures && draft.textures[slot];
      tex[slot].baseColor = slotColor(draft, slot);
      if (!draft.slotBase[slot]) draft.slotBase[slot] = tex[slot].baseColor;
      // Brush strokes carried over from a previous session (a base change
      // mid-edit) belong on the stroke layer, under the artwork.
      const kept = carry && carry[slot];
      if (!url) {
        if (kept) tex[slot].stroke.ctx.drawImage(kept, 0, 0);
        compositeSlot(slot);
        continue;
      }
      const img = new Image();
      img.onload = () => {
        // The saved image is the finished artwork: base and pattern baked
        // together. Split it so the colour picker keeps working: the flat
        // base becomes the base layer, everything else the pattern layer.
        splitArtwork(img, tex[slot], draft, slot);
        // The user's own brush strokes come back on their own layer, so a
        // later colour change cannot wipe them.
        restoreStrokes(draft, tex[slot], slot, carry);
        compositeSlot(slot);
        editorPreview();
        // The editor's canvas has to be repainted now — until the artwork
        // arrives it was showing the flat colour.
        if (editorTextureListener) editorTextureListener(slot);
      };
      img.src = url;
    }
  } else if (base && base.kind === 'coat') {
    // Start from one of the built-in coats: its own markings are the seed.
    const coat = COATS.find(c => c.id === base.id) || COATS[0];
    draft = skins.normalizeCustom({
      ...skins.DEFAULT_CUSTOM,
      id: coat.id,
      name: coat.name + ' 改',
      // The proportions start at the cat's current ones, so the editor
      // opens showing the cat the user actually has.
      shape: JSON.parse(JSON.stringify(P)),
      fur: coat.fur, patch: coat.patch, line: coat.line, eye: coat.eye,
      whisker: coat.whisker, whiskerOut: coat.whiskerOut, stripe: coat.stripe,
      inner: coat.inner, tail: coat.tail || coat.fur,
      patchA: coat.patchA, patchB: coat.patchB,
      runeBase: coat.runeBase, runeInk: coat.runeInk, runeGlow: coat.runeGlow,
      ink: coat.ink, browInk: coat.browInk, shade: coat.shade,
      stern: coat.stern || 0,
      legs: { ...(coat.legs || {}) },
      // The pattern flags. Without them the draft has no pattern at all,
      // and every later re-derivation of the pattern layer (which happens
      // on each colour change) would paint a blank cat — the built-in
      // markings would silently disappear the first time the user touched
      // a colour picker.
      pattern: coat.pattern || '',
      noStripes: !!coat.noStripes,
    });
    // Seed the slots from the built-in coat's own artwork — that is what
    // "start from the tuxedo cat" should mean: its markings, editable.
    seedFromCoat(tex, coat);
    // Give every slot its OWN base colour, so a later change to one
    // picker cannot leak into the others. See PALETTE_SLOTS.
    draft.slotBase = {};
    for (const slot of slots) draft.slotBase[slot] = tex[slot].baseColor;
    // Brush strokes carried over from a previous session go back on top of
    // the new base's markings.
    for (const slot of slots) {
      const kept = carry && carry[slot];
      if (kept) tex[slot].stroke.ctx.drawImage(kept, 0, 0);
    }
  } else {
    // Start from scratch: a blank cat.
    //
    // The proportions still start at the cat's current ones — those are
    // the cat's *shape*, and a user who opens the editor to paint a new
    // coat does not mean "make it a different animal". The COLOURS and
    // the artwork are the blank parts.
    draft = skins.normalizeCustom({
      ...skins.DEFAULT_CUSTOM,
      name: '我的皮肤',
      shape: JSON.parse(JSON.stringify(P)),
    });
    // Every slot starts as a flat block of its own colour: the base layer
    // only, no markings, nothing painted on top.
    draft.slotBase = {};
    for (const slot of slots) {
      tex[slot].baseColor = slotColor(draft, slot);
      draft.slotBase[slot] = tex[slot].baseColor;
      // Brush strokes carried over from a previous session — on a blank
      // base they are all the artwork there is.
      const kept = carry && carry[slot];
      if (kept) tex[slot].stroke.ctx.drawImage(kept, 0, 0);
    }
  }

  // Remember what the cat was wearing, so cancelling can put it back.
  prevSkinBeforeEditor = currentSkin
    ? (COATS.includes(currentSkin) ? { kind: 'coat', id: currentSkin.id } : { kind: 'skin', skin: currentSkin })
    : null;

  // The editor always produces a NEW skin, so it is always "custom" from
  // the user's point of view — even when it started from a built-in coat.
  // The `custom` flag tells the editor whether "delete" makes sense.
  draft.custom = true;
  draft.origin = base && base.kind === 'skin' ? 'skin' : 'coat';

  // The id decides where the finished skin is saved.
  //
  // Starting from a built-in coat gives a NEW id — the finished skin is a
  // new thing, and it must not land on top of the built-in coat it was
  // based on. Starting from one of the user's own skins keeps that skin's
  // id, so saving overwrites it (which is what "edit" should do).
  if (base && base.kind === 'skin' && base.skin && base.skin.id) {
    draft.id = base.skin.id;
  } else {
    draft.id = 'custom_' + Math.random().toString(36).slice(2, 8);
  }

  editor = { draft, tex, slots, baseId: draft.id };
  // The coat this draft started from.
  //
  // It is remembered so the editor can offer "start again from another coat"
  // — the user may open the editor, change their mind about the base, and
  // want the tuxedo's markings instead of the tabby's. The id is enough:
  // the coat itself lives in COATS, and a user-made skin carries its own
  // artwork with it.
  editor!.base = base && base.kind === 'coat' ? base.id
    : (base && base.kind === 'skin' && base.skin ? base.skin.id : '');
  for (const slot of slots) {
    compositeSlot(slot);
    // The undo stack starts with the layer as it is now, so the first
    // "undo" has something to go back to.
    pushHistory(tex[slot]);
  }
  editorPreview();
  return editor!.draft;
}

// Split a saved artwork image into the base colour and the pattern.
//
// A saved skin's texture is base and markings baked together. To keep the
// colour picker working when the skin is opened again, the base is pulled
// out: every pixel that matches the slot's flat colour becomes transparent,
// so what is left is the markings.
//
// THE USER'S OWN PAINTING
//
// The finished texture also carries the user's brush strokes. Those must NOT
// end up on the pattern layer: a colour change re-derives the pattern layer
// from the palette, and it would wipe the painting.
//
// So the strokes are exported separately (see editorExport) and restored
// onto the stroke layer here. The pattern layer is built from the artwork
// with the strokes cut out of it, so the two never overlap.
//
// The result is approximate — a marking in exactly the base colour would
// disappear — but it means the user can recolour their own skin and see the
// result, which is worth far more than pixel-perfect separation.
function splitArtwork(img, slot, draft, slotName) {
  const base = slotColor(draft, slotName);
  const cv = document.createElement('canvas');
  cv.width = cv.height = TEX_MAX;
  const g = ctx2d(cv);
  g.drawImage(img, 0, 0, TEX_MAX, TEX_MAX);
  markOnly(g, base);
  slot.pattern.ctx.clearRect(0, 0, TEX_MAX, TEX_MAX);
  slot.pattern.ctx.drawImage(cv, 0, 0);
}

// Put the user's own brush strokes back onto the stroke layer.
//
// They were exported next to the finished artwork (see editorExport) so
// that a colour change could not wipe them. Without this, re-opening a
// saved skin would show an empty canvas even though the painting was
// still in the PNG — and the next colour change would erase it for good.
//
// `carry` is a canvas of strokes the user painted in a PREVIOUS session
// (the base was swapped while the editor stayed open). Those strokes are
// the user's own work and they go on TOP.
//
// The saved strokes of the base go UNDER them, and 'destination-over' is
// what makes that work: the saved strokes are drawn beneath whatever is
// already on the layer. So:
//
//   a fresh session       the saved strokes are all there is
//   a base change         the carried strokes sit on top of the base's own
//
// and in the one case where the carried strokes ALREADY contain the saved
// ones (the user went back to the skin they started from) the saved ones
// simply land underneath identical pixels — no double-painting, no
// difference in the result.
//
// NOTE: this function owns the stroke layer. It clears it, so it must not
// be called on a layer that already holds something the user wants — the
// carried strokes are passed in here rather than drawn on beforehand.
function restoreStrokes(draft, slot, slotName, carry) {
  const kept = carry && carry[slotName];
  const url = draft.strokes && draft.strokes[slotName];
  slot.stroke.ctx.clearRect(0, 0, TEX_MAX, TEX_MAX);
  // The carried strokes go down first — they are the ones on top.
  if (kept) slot.stroke.ctx.drawImage(kept, 0, 0, TEX_MAX, TEX_MAX);
  if (!url) {
    if (kept) {
      compositeSlot(slotName);
      editorPreview();
      if (editorTextureListener) editorTextureListener(slotName);
    }
    return;
  }
  const img = new Image();
  img.onload = () => {
    // The saved strokes of the base go UNDER the carried ones.
    const g = slot.stroke.ctx;
    g.save();
    g.globalCompositeOperation = 'destination-over';
    g.drawImage(img, 0, 0, TEX_MAX, TEX_MAX);
    g.restore();
    compositeSlot(slotName);
    editorPreview();
    if (editorTextureListener) editorTextureListener(slotName);
  };
  img.src = url;
}

// Apply the editor's current draft to the cat: the palette, the
// proportions and the painted artwork all show up at once.
function editorPreview() {
  if (!editor) return null;
  const d = editor.draft;

  // The colours.
  for (const k of ['fur', 'patch', 'line', 'eye', 'whisker', 'whiskerOut', 'stripe', 'inner']) {
    M[k].color.set(d[k]);
  }
  M.body.color.set('#ffffff');
  M.ear.color.set(d.fur);
  M.lid.color.set(d.fur);
  M.whiskerOut.color.set(d.whiskerOut || d.line);
  const lum = new THREE.Color(d.fur), av = (lum.r + lum.g + lum.b) / 3;
  M.shut.color.set(av < 0.22 ? d.eye : d.line);
  setHitColor(d.eye);
  stern = d.stern || 0;
  eyes.forEach((e, i) => e.browMat.color.set(i === 1 && d.browInk ? d.browInk : (d.brow || d.fur)));
  // The three forehead marks. Some coats hide them (叽吧猫, 符文猫, 元首猫),
  // and the editor's preview has to agree with the coat the user started
  // from — otherwise the preview shows marks the finished skin will not have.
  stripes.forEach(s => { s.mesh.visible = !d.noStripes; });

  // The proportions.
  const patch = {};
  for (const [k, , lo, hi] of skins.SHAPE) {
    if (!(k in d.shape)) continue;
    const v = Number(d.shape[k]);
    if (Number.isFinite(v)) patch[k] = clamp(v, lo, hi);
  }
  if (Object.keys(patch).length) {
    for (const [k] of skins.SHAPE) if (k in patch) P[k] = patch[k];
    applyShape();
  }

  // The artwork: the editor's own textures go straight onto the materials.
  const legs = {
    FL: paws.L.legMat, FR: paws.R.legMat,
    HL: hindFeet[0].footMat, HR: hindFeet[1].footMat,
  };
  M.body.map = editor.tex.body.live.t;
  M.body.color.set('#ffffff'); M.body.needsUpdate = true;
  M.head.map = editor.tex.head.live.t;
  M.head.color.set('#ffffff'); M.head.needsUpdate = true;
  const legSpec = {};
  for (const key of skins.LEG_KEYS) {
    const own = d.legs && d.legs[key];
    legSpec[key] = own || 'texture:' + key;
  }
  // applyLegs / applyTail look up `custom[slot].t`, so hand them a map of
  // the editor's live textures.
  const live = {};
  for (const slot of editor.slots) live[slot] = { t: editor.tex[slot].live.t };
  skins.applyLegs({ ...d, legs: legSpec }, legs, { textures: null, custom: live });
  skins.applyTail({ ...d, tailSpec: 'texture:tail' }, M.tail, { custom: live, tailTexture: null });
  return editor!.draft;
}

// The editor's draft skin — what the user is working on.
function editorDraft() {
  if (!editor) return null;
  return JSON.parse(JSON.stringify(editor.draft));
}

// Change one field of the draft and re-apply it.
// `field` is a top-level key of the draft ('fur', 'eye', ...) or
// 'shape.<key>' for a proportion or 'legs.<KEY>' for a leg.
//
// SCOPE
//
// A palette change is scoped to the slots that colour owns (see
// PALETTE_SLOTS). Changing 毛色 repaints the body and the head and leaves
// the tail and the four legs exactly as they were. Changing 尾巴 repaints
// the tail and leaves everything else alone.
//
// The scope covers BOTH layers:
//
//   base    the flat colour under the artwork
//   pattern the built-in markings, which are drawn with these same palette
//           colours (jiba's white bib IS "patch" pixels)
//
// so a colour change is still visible even where the pattern covers the
// base — but it does not leak into the parts it does not belong to.
//
// The user's own brush strokes live on a third layer and are never touched
// by a colour change.
function editorSet(field, value) {
  if (!editor) return null;
  const d = editor.draft;
  if (field.startsWith('shape.')) {
    const key = field.slice(6);
    d.shape[key] = Number(value);
  } else if (field.startsWith('legs.')) {
    d.legs = d.legs || {};
    d.legs[field.slice(5)] = value;
  } else if (field === 'name') {
    d.name = String(value).slice(0, 40);
  } else {
    d[field] = value;
  }

  // Which slots this change is allowed to touch.
  //
  // A palette colour knows its own slots, and it owns the base layer and
  // the pattern layer separately. Anything else (a proportion, the name, a
  // leg override) touches no slot's base colour at all.
  const baseScope = PALETTE_BASE_SLOTS[field];
  const patternScope = PALETTE_PATTERN_SLOTS[field];
  if (baseScope) {
    // The base layer of the affected slots. The colour is written into the
    // slot's OWN base (d.slotBase), not derived from the shared palette —
    // that is what keeps 「毛色」 from repainting the tail.
    d.slotBase = d.slotBase || {};
    for (const slot of baseScope) {
      const s = editor.tex[slot];
      if (!s) continue;
      s.baseColor = value;
      d.slotBase[slot] = value;
    }
  }
  // The pattern layer, so the markings follow the new colour.
  if (patternScope) refreshPattern(patternScope);
  for (const slot of editor.slots) compositeSlot(slot);
  editorPreview();
  return d;
}

// Re-derive the pattern layer from the current palette.
//
// This is what makes the colour pickers mean something. The built-in
// coats bake their markings in their own colours — jiba's white bib is
// literally "patch" pixels. If the pattern layer were frozen, changing
// "斑块" would leave the bib white and the user would see a slider that
// does nothing.
//
// So the pattern is re-derived whenever a palette colour changes. The
// user's own brush strokes live on a separate layer, so they survive.
//
// The pattern is drawn by skins.paintCoat() from the DRAFT, not from the
// original coat — the draft carries the coat's pattern flags (tabby,
// calico, rune, swept) and all of its colours, so it draws exactly the
// same thing with the new palette.
//
// SCOPE
//
// `scope` is the list of slots this change may touch. It is normally
// PALETTE_SLOTS[field]. When it does not include the body or the head,
// those two pattern layers are left exactly as they are — so changing the
// tail's colour does not redraw the bib.
//
// The body and the head are drawn by one call to paintCoat() (it paints
// both canvases at once), so they are re-derived together or not at all.
function refreshPattern(scope) {
  if (!editor) return;
  const d = editor.draft;
  const want = scope || ['body', 'head'];
  const slots = ['body', 'head'].filter(s => want.includes(s));
  if (!slots.length) return;
  const tmp: Record<string, CanvasRenderingContext2D | null> = {};
  for (const slot of slots) {
    const cv = document.createElement('canvas');
    cv.width = cv.height = TEX_MAX;
    tmp[slot] = ctx2d(cv);
  }
  // paintCoat fills the canvas with the fur colour and draws the markings
  // on top; markOnly then cuts the fur colour back out, leaving the
  // markings alone.
  //
  // paintCoat wants both canvases, so the ones outside the scope get a
  // scratch context — their contents are never copied back.
  const scratch = document.createElement('canvas');
  scratch.width = scratch.height = TEX_MAX;
  const scratchCtx = ctx2d(scratch);
  skins.paintCoat(d, {
    body: tmp.body || scratchCtx,
    head: tmp.head || scratchCtx,
    TEX: TEX_MAX, M
  });
  for (const slot of slots) {
    markOnly(tmp[slot], d.fur);
    editor.tex[slot].pattern.ctx.clearRect(0, 0, TEX_MAX, TEX_MAX);
    editor.tex[slot].pattern.ctx.drawImage(tmp[slot]!.canvas, 0, 0);
  }
  // The rune sleeve is drawn by its own painter. It belongs to a leg, and
  // a leg is never in a palette colour's scope, so it is left alone here.
  if (!want.some(s => skins.LEG_KEYS.includes(s))) return;
  for (const key of skins.LEG_KEYS) {
    const spec = skins.legSpec(d, key);
    if (spec === 'rune') {
      const cv = document.createElement('canvas');
      cv.width = cv.height = TEX_MAX;
      const g = ctx2d(cv);
      skins.paintRuneLeg(d, { leg: g, legTex: { needsUpdate: false }, TEX: TEX_MAX });
      editor.tex[key].pattern.ctx.clearRect(0, 0, TEX_MAX, TEX_MAX);
      editor.tex[key].pattern.ctx.drawImage(cv, 0, 0);
    } else {
      editor.tex[key].pattern.ctx.clearRect(0, 0, TEX_MAX, TEX_MAX);
    }
  }
}

// Change the base the draft is built on, while the editor session stays open.
//
// WHAT THIS IS FOR
//
// The editor needs a "basic skin" — the artwork and palette the user's own
// work sits on top of. Opening the editor picks one (the coat being worn, or
// a skin of the user's). But the user may change their mind *after* opening
// it: "I wanted the tuxedo's bib, not the tabby's stripes".
//
// Re-opening the editor would lose the strokes they have already painted, so
// the base is swapped in place instead.
//
// WHAT IS KEPT AND WHAT IS REPLACED
//
//   kept      the user's own brush strokes, and the proportions (the shape)
//   replaced  the base colours and the built-in markings
//
// The strokes live on their own layer, so they survive a base change — that
// is the whole reason the layers are separate. The base colours and the
// markings belong to the old base, so they are replaced.
//
// The colours the user picked by hand are NOT kept either: they belong to the
// old base's palette. Carrying them over would mix two palettes together and
// the result would look like neither coat.
//
// THE SHAPE IS KEPT
//
// The proportions are the cat's body, not its coat. A user who painted a
// mark on a fat cat and then wants the tuxedo's bib did not ask for a
// skinny cat — so the sliders keep their values across the swap. Only the
// colours and the markings come from the new base.
//
// THE ID DOES NOT FOLLOW THE BASE
//
// A re-base is "take the artwork and palette of THAT skin, but keep what I
// painted". It is an edit of the skin the user already has, not the start
// of a new one — so the draft keeps the id it had when the editor opened.
// Saving overwrites that skin, and the base is merely where the new
// artwork came from.
//
// This is what makes 「从原来的皮肤上去修改」 work: the user picks the
// tuxedo as the base, paints on it, and saves — and the skin they were
// editing is the one that changed.
function editorRebase(base) {
  if (!editor) return null;
  if (base && base.kind !== 'coat' && base.kind !== 'skin') return null;

  // The strokes, kept across the swap.
  //
  // They are copied onto fresh canvases: editorBegin() throws the old
  // session's textures away, and a canvas that is about to be discarded
  // cannot be drawn onto afterwards.
  const keepStrokes: Record<string, HTMLCanvasElement> = {};
  for (const slot of editor.slots) {
    const src = editor.tex[slot].stroke.canvas;
    const cv = document.createElement('canvas');
    cv.width = cv.height = TEX_MAX;
    ctx2d(cv).drawImage(src, 0, 0);
    keepStrokes[slot] = cv;
  }

  // The id, kept across the swap.
  //
  // editorBegin() gives a new id when the base is a built-in coat. Here the
  // id belongs to the skin being edited, so it is put back afterwards.
  const keepId = editor.draft.id;
  // And with it, where that id came from: a skin the user made can be
  // deleted, one the app made cannot. The id did not change, so neither
  // does this — the "delete" button must not appear or disappear because
  // the user changed the base.
  const keepOrigin = editor.draft.origin;

  // Start a fresh session on the new base. editorBegin() closes this one
  // first, which restores the cat to the coat it was wearing — harmless,
  // because the new session puts its own textures straight back.
  //
  // `carry` hands the strokes over, so they are not lost. editorBegin()
  // puts them on the stroke layer itself — the strokes live there, under
  // the new base's markings, which is exactly where they belong.
  const draft = editorBegin(base, keepStrokes);
  if (!draft) return null;

  // The id goes back.
  draft.id = keepId;
  draft.origin = keepOrigin;

  // The strokes are already in place (editorBegin() drew them), so all
  // that is left is to composite them into the live texture.
  for (const slot of editor.slots) compositeSlot(slot);
  editorPreview();
  return editor!.draft;
}

// Editor: paint on one of the session's stroke layers.
// `ops` = [{op:'stroke'|'dot', color, width, alpha, pts:[[u,v],...]}]
function editorPaint(slot, ops) {
  if (!editor) return false;
  const s = editor.tex[slot];
  if (!s || !ops || !ops.length) return false;
  const g = s.stroke.ctx, T = TEX_MAX;
  g.save();
  g.lineCap = 'round'; g.lineJoin = 'round';
  for (const o of ops) {
    // The eraser cuts the strokes away instead of adding paint.
    g.globalCompositeOperation = o.erase ? 'destination-out' : 'source-over';
    g.strokeStyle = o.color || '#000'; g.fillStyle = o.color || '#000';
    g.globalAlpha = o.alpha == null ? 1 : o.alpha;
    g.lineWidth = o.width || 4;
    if (o.op === 'dot') {
      g.beginPath(); g.arc(o.x * T, (1 - o.y) * T, (o.width || 4) / 2, 0, 7); g.fill();
      continue;
    }
    const pts = o.pts || [];
    if (!pts.length) continue;

    // A path with no length paints NOTHING — Chromium skips a zero-length
    // stroke entirely, even with a round cap. That is why a single click
    // used to leave no trace at all: the editor sent [p, p] and the eraser
    // and the brush both did nothing until the pointer moved.
    //
    // So: if every point is (practically) the same place, draw a round dab
    // instead of stroking a path. A click has to leave a mark the size of
    // the brush.
    let span = 0;
    for (let i = 1; i < pts.length; i++) {
      span += Math.hypot(pts[i][0] - pts[i - 1][0], pts[i][1] - pts[i - 1][1]);
    }
    if (pts.length === 1 || span < 1e-6) {
      const p0 = pts[0];
      g.beginPath();
      g.arc(p0[0] * T, (1 - p0[1]) * T, (o.width || 4) / 2, 0, 7);
      g.fill();
      continue;
    }
    g.beginPath();
    g.moveTo(pts[0][0] * T, (1 - pts[0][1]) * T);
    for (let i = 1; i < pts.length - 1; i++) {
      const mx = (pts[i][0] + pts[i + 1][0]) / 2 * T;
      const my = (1 - (pts[i][1] + pts[i + 1][1]) / 2) * T;
      g.quadraticCurveTo(pts[i][0] * T, (1 - pts[i][1]) * T, mx, my);
    }
    const last = pts[pts.length - 1];
    g.lineTo(last[0] * T, (1 - last[1]) * T);
    g.stroke();
  }
  g.restore();
  compositeSlot(slot);
  commitHistory(s);
  return true;
}

// Editor: flood one slot's stroke layer with a colour — a way to paint a
// whole area without dragging.
function editorFill(slot, color) {
  if (!editor) return false;
  const s = editor.tex[slot];
  if (!s) return false;
  s.stroke.ctx.fillStyle = color;
  s.stroke.ctx.fillRect(0, 0, TEX_MAX, TEX_MAX);
  compositeSlot(slot);
  commitHistory(s);
  return true;
}

// Editor: clear one slot's strokes, leaving the pattern alone.
function editorClearStrokes(slot) {
  if (!editor) return false;
  const s = editor.tex[slot];
  if (!s) return false;
  s.stroke.ctx.clearRect(0, 0, TEX_MAX, TEX_MAX);
  compositeSlot(slot);
  commitHistory(s);
  return true;
}

// Editor: the slot's live texture canvas, so the editor can draw it
// straight onto its own canvas.
//
// This exists because of a latency problem. The editor's canvas used to be
// filled from a data URL (toDataURL + Image.onload), and that decode is
// asynchronous — so the brush mark only appeared on the next frame, which
// in practice meant "only when the mouse came up". Drawing the canvas
// element directly is synchronous: the mark is on screen in the same tick
// as the pointer move.
//
// The canvas is the cat's real texture, so what the editor shows is exactly
// what the cat wears.
function editorCanvas(slot) {
  if (!editor) return null;
  const s = editor.tex[slot];
  return s ? s.live.canvas : null;
}

// Editor: preview a stroke WITHOUT committing it.
//
// The editor's canvas is a scaled-down copy of the texture, and the user
// has to see the brush mark while the pointer is still down. Committing
// every move to the cat would push an undo step per move and re-encode a
// 512×512 PNG per move — far too slow to feel live.
//
// So the stroke is drawn on a SCRATCH copy of the stroke layer, and the
// result is composited into the live texture so the editor can show it.
// The real stroke layer is untouched: the preview is a rehearsal, and the
// real thing is committed once, on pointerup.
//
// The scratch copy matters for the ERASER. An erasing stroke has to cut
// through what is already there — the earlier strokes, and the pattern
// underneath them. Applying 'destination-out' to a copy gives exactly that,
// and the real layer stays intact until the commit.
function editorPreviewStroke(slot, ops) {
  if (!editor) return null;
  const s = editor.tex[slot];
  if (!s || !ops || !ops.length) return null;
  const T = TEX_MAX;

  // A scratch copy of the stroke layer.
  if (!s.scratch) {
    const cv = document.createElement('canvas');
    cv.width = cv.height = T;
    s.scratch = { canvas: cv, ctx: ctx2d(cv) };
  }
  const sg = s.scratch.ctx;
  sg.clearRect(0, 0, T, T);
  sg.drawImage(s.stroke.canvas, 0, 0);

  sg.save();
  sg.lineCap = 'round'; sg.lineJoin = 'round';
  for (const o of ops) {
    sg.globalCompositeOperation = o.erase ? 'destination-out' : 'source-over';
    sg.strokeStyle = o.color || '#000'; sg.fillStyle = o.color || '#000';
    sg.globalAlpha = o.alpha == null ? 1 : o.alpha;
    sg.lineWidth = o.width || 4;
    const pts = o.pts || [];
    if (!pts.length) continue;
    let span = 0;
    for (let i = 1; i < pts.length; i++) {
      span += Math.hypot(pts[i][0] - pts[i - 1][0], pts[i][1] - pts[i - 1][1]);
    }
    if (pts.length === 1 || span < 1e-6) {
      const p0 = pts[0];
      sg.beginPath(); sg.arc(p0[0] * T, (1 - p0[1]) * T, (o.width || 4) / 2, 0, 7); sg.fill();
      continue;
    }
    sg.beginPath();
    sg.moveTo(pts[0][0] * T, (1 - pts[0][1]) * T);
    for (let i = 1; i < pts.length - 1; i++) {
      const mx = (pts[i][0] + pts[i + 1][0]) / 2 * T;
      const my = (1 - (pts[i][1] + pts[i + 1][1]) / 2) * T;
      sg.quadraticCurveTo(pts[i][0] * T, (1 - pts[i][1]) * T, mx, my);
    }
    const last = pts[pts.length - 1];
    sg.lineTo(last[0] * T, (1 - last[1]) * T);
    sg.stroke();
  }
  sg.restore();

  // Composite the scratch layer into the live texture, WITHOUT touching the
  // real stroke layer and WITHOUT pushing the undo history.
  const g = s.live.ctx;
  g.save();
  g.globalCompositeOperation = 'source-over';
  g.clearRect(0, 0, T, T);
  g.fillStyle = s.baseColor || '#888888';
  g.fillRect(0, 0, T, T);
  g.drawImage(s.pattern.canvas, 0, 0);
  g.drawImage(s.scratch.canvas, 0, 0);
  g.restore();
  s.live.t.needsUpdate = true;
  return s.live.canvas;
}

// Remember the stroke layer, so undo can put the previous one back.
//
// The stack holds the states the stroke layer has been in. It starts with
// the empty layer, so "undo" always has something to restore.
//
// The stack is bounded: an editor session left open for a long painting
// session should not grow without limit. 40 steps is plenty — nobody undoes
// more than a dozen strokes in a row.
function pushHistory(s) {
  if (!s.history) s.history = [];
  const cv = document.createElement('canvas');
  cv.width = cv.height = TEX_MAX;
  ctx2d(cv).drawImage(s.stroke.canvas, 0, 0);
  s.history.push(cv);
  while (s.history.length > 40) s.history.shift();
}

// Push the stroke layer's current state onto the undo stack.
//
// This is called AFTER a change, so the stack reads as "the states the
// layer has been in", newest last.
function commitHistory(s) {
  pushHistory(s);
}

// Editor: undo the last stroke on one slot.
//
// The strokes are kept as a stack of images, so undo is a matter of
// restoring the previous one. The stack is bounded — an unbounded one
// would eat the editor's memory on a long painting session.
function editorUndo(slot) {
  if (!editor) return false;
  const s = editor.tex[slot];
  if (!s || !s.history || s.history.length < 2) return false;
  // Drop the current state and restore the one before it.
  s.history.pop();
  const prev = s.history[s.history.length - 1];
  s.stroke.ctx.clearRect(0, 0, TEX_MAX, TEX_MAX);
  s.stroke.ctx.drawImage(prev, 0, 0);
  compositeSlot(slot);
  return true;
}

// Editor: read one slot's composited canvas back as an image.
function editorSnapshot(slot) {
  if (!editor) return null;
  const s = editor.tex[slot];
  return s ? s.live.canvas.toDataURL('image/png') : null;
}

// Editor: read a few pixels of a slot's composited texture.
//
// Debug hook — the editor UI does not need it, but the regression tests use
// it to check that a colour change actually reached the texture.
function editorPixels(slot, list) {
  if (!editor) return null;
  const s = editor.tex[slot];
  if (!s) return null;
  const g = s.live.ctx;
  return list.map(([u, v]) => {
    const d = g.getImageData(Math.round(u * TEX_MAX), Math.round(v * TEX_MAX), 1, 1).data;
    return [d[0], d[1], d[2], d[3]];
  });
}

// Editor: the finished skin — palette, proportions and artwork.
//
// The artwork is exported at the resolution the user picked (256 or 512).
// The editor's own canvases are always 512 so that a stroke drawn at 512
// survives a later switch down to 256 — the export is a downscale, not a
// crop.
function editorExport(texSize) {
  if (!editor) return null;
  const size = TEX_SIZES.includes(+texSize) ? +texSize : TEX;
  const textures = {};
  // The user's own brush strokes, kept apart from the finished artwork.
  //
  // The finished texture is base + pattern + strokes, all baked together.
  // That is what the cat wears — but the editor needs the strokes on their
  // own layer, because a colour change re-derives the pattern layer and
  // would otherwise wipe the user's painting.
  //
  // So the stroke layer is exported separately. On re-opening, it is put
  // back on the stroke layer, and the artwork is split into base + pattern
  // with the strokes cut out of it.
  const strokes = {};
  for (const slot of editor.slots) {
    const cv = editor.tex[slot].live.canvas;
    if (size === TEX_MAX) {
      textures[slot] = cv.toDataURL('image/png');
    } else {
      const small = document.createElement('canvas');
      small.width = small.height = size;
      const g = ctx2d(small);
      g.imageSmoothingQuality = 'high';
      g.drawImage(cv, 0, 0, size, size);
      textures[slot] = small.toDataURL('image/png');
    }
    // The stroke layer is empty for most slots — only export it when the
    // user actually painted something there, so the store stays small.
    const sc = editor.tex[slot].stroke.canvas;
    if (hasInk(sc)) {
      strokes[slot] = size === TEX_MAX
        ? sc.toDataURL('image/png')
        : downscaleDataURL(sc, size);
    }
  }
  return {
    ...JSON.parse(JSON.stringify(editor.draft)),
    texSize: size,
    textures,
    strokes,
  };
}

// Does this canvas hold anything at all?
//
// A canvas that was never drawn on is fully transparent; a canvas that was
// drawn on and then erased is also fully transparent. Either way there is
// nothing worth exporting.
function hasInk(canvas) {
  const g = ctx2d(canvas);
  const d = g.getImageData(0, 0, canvas.width, canvas.height).data;
  for (let i = 3; i < d.length; i += 4) if (d[i] > 0) return true;
  return false;
}

// A canvas as a PNG data URL, at the given size.
function downscaleDataURL(canvas, size) {
  const small = document.createElement('canvas');
  small.width = small.height = size;
  const g = ctx2d(small);
  g.imageSmoothingQuality = 'high';
  g.drawImage(canvas, 0, 0, size, size);
  return small.toDataURL('image/png');
}

/* ---------- what the app can ask of the cat ---------- */
// A press whose key is not being shown (privacy mode, or a key off the little keyboard) still gets a paw tap, with no key attached.
// The signal names the owner's hand; the keyboard faces the cat, so the owner's left hand is the paw on the right of the picture.
const plainTap = side => { const t = performance.now(), s = side === 'Left' ? 'R' : 'L'; wake(t); strike(s, (s === 'L' ? -1 : 1) * rnd(0.45, 1.0), KB.z0 + rnd(0.35, 0.7), t, null); };
let shownKeys = new Set(), buttonsDown = 0, buttonsAt = 0;
// The system sometimes never reports a key coming back up (on macOS, any key let go while Command is held). A paw therefore
// lets go by itself after a moment instead of staying planted on a key nobody is pressing.
const HOLD_MAX = 1400, downAt = new Map();
const letGo = setInterval(() => { const t = performance.now();
  for (const [code, at] of downAt) if (t - at > HOLD_MAX) { keyUp(code); downAt.delete(code); }
  if (S.mouseDown && buttonsAt && t - buttonsAt > HOLD_MAX) S.mouseDown = false; }, 200);
// 把一份配置落到猫身上。setOptions 和开场时的 createCat(options) 走的是同一份逻辑，
// 所以「构造时传」和「之后 setOptions」的效果完全一样。每个字段各自判断，坏值只坏自己。
function applyOptions(o) {
  if ('showKeyboard' in o) board.visible = !!o.showKeyboard;
  if ('showMouse' in o) mouseGroup.visible = !!o.showMouse;
  if ('followKeys' in o) { followKeys = !!o.followKeys; if (!followKeys) { [...S.down.keys()].forEach(keyUp); shownKeys = new Set(); downAt.clear(); } }
  if ('leftMouse' in o) setHanded(!!o.leftMouse);
  if ('coat' in o) setCoat(coatIndex(o.coat));
  if ('sleepMinutes' in o && !VIEW.get('sleep')) SLEEP_AFTER = clamp(+o.sleepMinutes || 5, 1, 120) * 60000;
  // 「允许鼠标躁动」：开关 + 强度。
  // 强度存 0..1（滑杆 0..100 换算），钳到合法区间防止脏数据把画面甩飞。
  //
  // ⚠️ 打开开关**不会**让鼠标立刻自己动起来 —— 躁动是跟着鼠标移动走的
  // （鼠标不动就不躁动）。这里只把残留的偏移收掉，让它从静止状态开始。
  if ('mouseJitter' in o) {
    S.jitterOn = !!o.mouseJitter;
    if (!S.jitterOn) { S.wigX = 0; S.wigZ = 0; }
  }
  if ('mouseJitterAmount' in o) {
    S.jitterAmount = clamp(+o.mouseJitterAmount || 0, 0, 1);
  }
  // 键盘布局：换布局要重建键帽（旧键帽的尺寸跟新布局对不上）。
  // 认不出的值一律当 '65' —— 跟配置护栏一个脾气：脏数据只坏一个字段。
  // 用 `!== undefined` 而不是 `in`：宿主把一份「字段没填」的设置整体传进来时
  // （keyboardLayout: undefined）不该把已经选好的布局悄悄打回 65。
  if (o.keyboardLayout !== undefined) {
    const id: LayoutId = o.keyboardLayout === '98' || o.keyboardLayout === '108' ? o.keyboardLayout : '65';
    if (id !== kbLayout) {
      // 先把手上的键都松开：旧 code 在新布局里可能根本不存在，
      // 留着会让前爪一直按在空气上。标签气泡记的也是旧键的坐标，一并清掉。
      [...S.down.keys()].forEach(keyUp);
      S.agentKeys.clear();
      S.chips.forEach(c => c.el.remove()); S.chips = [];
      shownKeys = new Set(); downAt.clear();
      Object.values(paws).forEach(p => { p.pending = null; });
      buildKeyboard(id);
    }
  }
  // 键盘朝向：只转板子，键帽的世界坐标由 syncKeyboard 重算（爪子 / 命中 / 标签都跟着走）。
  if (o.keyboardFacing !== undefined) {
    const f: Facing = o.keyboardFacing === 'viewer' ? 'viewer' : 'cat';
    if (f !== kbFacing) { kbFacing = f; syncKeyboard(); }
  }
  // 帧率上限：'auto' / '60' / '30'，脏值退回 'auto'。
  if (o.fpsCap !== undefined) fpsCap = o.fpsCap === '60' || o.fpsCap === '30' ? o.fpsCap : 'auto';
}
// 开场选项里带的键盘布局 / 朝向 / 帧率上限也照 setOptions 那套走一遍
// （字段缺省时什么都不改，所以默认组合跟今天逐像素一样）。
// ⚠️ 必须放在这里、而不是紧挨着 createCat 的开头：applyOptions 会碰 shownKeys /
// downAt / paws 这些在后面才初始化的 let，提前调用会撞上 TDZ（ReferenceError）。
applyOptions(options);
return {
  // 皮肤系统的可观测接口（调试/回归测试用）。
  // 拆分 skins 模块后，这些接口必须保持签名不变 —— 外部脚本依赖它们做对比。
  debugSkins() { return COATS.map(c => ({ id: c.id, name: c.name, pattern: c.pattern || '', swatch: c.fur })); },
  debugCoatColors() {
    // 逐值导出当前生效的配色。这是皮肤系统的核心输出，回归对比靠它。
    //
    // 穿自定义皮肤时 currentCoat 是 -1（内建列表里没有它），所以这里
    // 读的是「当前真正穿着的那件」——内建皮肤或用户皮肤都读得到。
    const c = currentSkin || COATS[currentCoat];
    if (!c) return {};
    const keys = ['fur', 'patch', 'line', 'eye', 'whisker', 'whiskerOut', 'stripe', 'inner', 'tail',
      'patchA', 'patchB', 'runeBase', 'runeInk', 'runeGlow', 'ink', 'browInk', 'shade'];
    const out: Record<string, any> = { __id: c.id };
    for (const k of keys) if (c[k]) out[k] = c[k];
    // 腿部和尾巴的实际材质颜色（从 THREE 材质读，不是从配置读）
    out.__legL = '#' + paws.L.legMat.color.getHexString();
    out.__legR = '#' + paws.R.legMat.color.getHexString();
    // 四条腿各自的状态：贴图贴上了没有、材质是什么颜色。
    // 贴图型（贴了 map）的腿，颜色恒为白色（颜色由贴图决定）。
    for (const key of skins.LEG_KEYS) {
      const m = key === 'FL' ? paws.L.legMat : key === 'FR' ? paws.R.legMat
        : key === 'HL' ? hindFeet[0].footMat : hindFeet[1].footMat;
      out['__leg_' + key] = (m.map ? 'tex:' : '') + '#' + m.color.getHexString();
    }
    out.__tail = '#' + M.tail.color.getHexString();
    out.__body = '#' + M.body.color.getHexString();
    out.__head = '#' + M.head.color.getHexString();
    out.__shape = JSON.parse(JSON.stringify(P));
    return out;
  },
  // 三张纹理画布的像素哈希。皮肤系统的真正不变量是「花纹像素」——
  // 截图会被呼吸/眨眼/尾巴的相位差干扰，但纹理是静态的，拆分前后必须逐字节一致。

  debugTextureStats() {
    const stat = (canvas) => {
      const g = ctx2d(canvas);
      const d = g.getImageData(0, 0, canvas.width, canvas.height).data;
      let r = 0, gg = 0, b = 0;
      const hist = new Array(16).fill(0);
      const px: number[] = [];
      for (let i = 0; i < d.length; i += 4) {
        r += d[i]; gg += d[i+1]; b += d[i+2];
        const lum = (d[i] * 3 + d[i+1] * 6 + d[i+2]) / 10;
        hist[Math.min(15, Math.floor(lum / 16))]++;
        if ((i >> 2) % 16 === 0) px.push(d[i], d[i+1], d[i+2]);
      }
      const n = d.length / 4;
      return { w: canvas.width, h: canvas.height, avg: [Math.round(r/n), Math.round(gg/n), Math.round(b/n)], hist, px };
    };
    return { body: stat(bodyTex.g.canvas), head: stat(headTex.g.canvas) };
  },

  debugTextureHash() {
    const hashCanvas = (cv) => {
      const g = ctx2d(cv);
      const d = g.getImageData(0, 0, cv.width, cv.height).data;
      let h1 = 0x811c9dc5, h2 = 0x01000193;
      for (let i = 0; i < d.length; i++) {
        h1 ^= d[i]; h1 = (h1 * 0x01000193) >>> 0;
        h2 = (h2 + d[i] * (i & 0xffff)) >>> 0;
        h2 = ((h2 ^ (h2 >>> 13)) * 0x85ebca6b) >>> 0;
      }
      return { h1: h1.toString(16).padStart(8, '0'), h2: h2.toString(16).padStart(8, '0'), px: d.length };
    };
    const out: Record<string, any> = { body: hashCanvas(bodyTex.g.canvas), head: hashCanvas(headTex.g.canvas), size: TEX * TEX * 4 };
    for (const key of skins.LEG_KEYS) out['leg_' + key] = hashCanvas(legTexes[key].g.canvas);
    out.tail = hashCanvas(tailTex.g.canvas);
    // Flat aliases so an old baseline can still be compared field by field.
    out.bodyHash = out.body.h1; out.headHash = out.head.h1; out.legHash = out.leg_FL.h1;
    return out;
  },
  // 纹理分辨率。256 够用，512 给画笔留出细笔画的空间。
  texSize() { return TEX; },
  texSizes() { return TEX_SIZES.slice(); },
  // 编辑器画布用的纹理尺寸。
  //
  // 编辑器自己的画布永远是 512（见 makeSlotTexture），即使猫身上显示的是
  // 256 —— 因为笔迹是在 512 上画的，导出时再缩小。所以画笔的笔宽换算
  // 要用这个尺寸，而不是猫身上那个。
  editorTexSize() { return TEX_MAX; },
  // -------------------------------------------------------------------------
  // 预览旋转（绕 Y 轴）
  //
  // 为什么需要这个：编辑器里要能**拖着猫转**，从各个方位看自己画的纹理。
  // 猫的相机本来就被 S.spin 驱动（见 frame() 里的 camera.position.set），
  // 但 S.spin 是内部状态，外部改不了 —— 所以这里开两个口子：
  //   setSpin(rad)  —— 直接设到某个角度
  //   spinBy(dRad)  —— 相对当前角度转一点（拖拽时用）
  //
  // ⚠️ 设角度时必须**同时**把 S.spinning 关掉。
  //   否则「转一圈」的自动旋转会继续推进角度，把用户刚拖到的位置又带走
  //   （拖一下 → 角度被自动旋转覆盖 → 感觉像拖不动）。
  setSpin(rad) {
    S.spinning = false;
    S.spin = Number.isFinite(rad) ? rad : 0;
    return S.spin;
  },
  spinBy(dRad) {
    S.spinning = false;
    S.spin += (Number.isFinite(dRad) ? dRad : 0);
    // 转满一圈就归零（跟自动旋转的语义一致，避免角度无限增长）。
    const TAU = Math.PI * 2;
    S.spin = ((S.spin % TAU) + TAU) % TAU;
    return S.spin;
  },
  getSpin() { return S.spin; },
  // 自动转一圈（编辑器里那个「转一圈」按钮）。
  //
  // dir：+1 = 猫脸朝屏幕左甩（旧的默认方向），-1 = 朝屏幕右甩。
  // 皮肤编辑器用 -1 —— 那边拖动是「往右拖 → 猫脸往右转」，
  // 按钮要跟拖动同方向，否则点一下按钮猫会「反向」转过去。
  spinAround(dir = 1) {
    S.spinning = true;
    S.spinDir = dir >= 0 ? 1 : -1;
    // 反向转的时候从一整圈开始往下减，减到 0 正好转满一圈。
    S.spin = S.spinDir > 0 ? 0 : Math.PI * 2;
  },
  isSpinning() { return !!S.spinning; },
  setTexSize(size) {
    const s = TEX_SIZES.includes(+size) ? +size : TEX;
    if (s === TEX) return TEX;
    TEX = s;
    // The live canvases have to be resized; the 512 source stays as it is.
    for (const tex of paintTargets()) { tex.g.canvas.width = TEX; tex.g.canvas.height = TEX; }
    uploadSources();
    return TEX;
  },

  // -------------------------------------------------------------------------
  // The skin editor's API.
  //
  // A user-made skin is a plain object: a palette, a set of proportions, and
  // optionally some painted artwork. The editor builds one of these, hands it
  // to `wearSkin`, and the cat wears it immediately — that is the "save and
  // see it right away" behaviour the whole feature is about.
  //
  // THE EDITOR SESSION
  //
  // The editor needs somewhere to draw that is not the live cat's own
  // textures. The live canvases belong to the built-in coats: `paintSources`
  // repaints them whenever a coat is applied. If the editor drew on them, the
  // user's work would be wiped the moment another coat was applied.
  //
  // So the editor gets its OWN set of canvases, one per slot, each with a
  // live THREE texture attached. While an editor session is open, the cat
  // shows those textures instead of the built-in ones. Everything the editor
  // paints lives there, and the session's draft skin carries the palette and
  // proportions.
  //
  // The saved skin then holds PNG images of those canvases. Loading a saved
  // skin at runtime creates fresh textures from those images — the same
  // shape, a different lifetime.
  // -------------------------------------------------------------------------

  // The skin editor's API — thin forwarders to the functions above.
  texSlots() { return texSlots(); },
  wearSkin(skin) { return wearSkin(skin); },
  editorBegin(base) { return editorBegin(base); },
  // Change the base the draft is built on, without losing the painting.
  editorRebase(base) { return editorRebase(base); },
  // Which skin this draft started from — '' when it started from scratch.
  editorBase() { return editor ? editor.base : ''; },
  editorPreview() { return editorPreview(); },
  editorDraft() { return editorDraft(); },
  editorSet(field, value) { return editorSet(field, value); },
  editorPaint(slot, ops) { return editorPaint(slot, ops); },
  editorFill(slot, color) { return editorFill(slot, color); },
  editorClearStrokes(slot) { return editorClearStrokes(slot); },
  editorPreviewStroke(slot, ops) { return editorPreviewStroke(slot, ops); },
  editorCanvas(slot) { return editorCanvas(slot); },
  // The editor's three layers for one slot, as raw canvases.
  //
  // The base (flat colour), the pattern (the built-in markings) and the
  // stroke (the user's own painting) are kept apart on purpose — that is
  // what lets a colour change repaint the base without touching the
  // markings or the painting. Diagnostics read them to prove it.
  editorLayers(slot) {
    if (!editor) return null;
    const s = editor.tex[slot];
    if (!s) return null;
    return { base: s.baseColor, pattern: s.pattern.canvas, stroke: s.stroke.canvas, live: s.live.canvas };
  },
  // Subscribe to "a slot's texture changed".
  //
  // A saved skin's artwork arrives asynchronously, so the editor has to
  // repaint its canvas when it lands — otherwise it keeps showing the flat
  // colour while the cat already wears the real thing.
  onEditorTexture(fn) {
    editorTextureListener = typeof fn === 'function' ? fn : null;
  },
  // What the 3D materials are actually pointing at.
  //
  // The editor paints its three layers into a live texture and hands that
  // texture to the body and head materials. If the cat still shows the old
  // coat, the material is pointing somewhere else — this says where.
  editorMaterialState() {
    const t = editor && editor.tex;
    const desc = m => m ? {
      hasMap: !!m.map,
      mapUuid: m.map ? m.map.uuid : null,
      mapVersion: m.map ? m.map.version : null,
      mapIsCanvas: !!(m.map && m.map.image && m.map.image.tagName === 'CANVAS'),
      color: m.color ? '#' + m.color.getHexString() : null,
    } : null;
    return {
      rev: THREE.REVISION,
      body: desc(M.body),
      head: desc(M.head),
      bodyIsLive: !!(t && M.body.map === t.body.live.t),
      headIsLive: !!(t && M.head.map === t.head.live.t),
      liveBody: t ? { uuid: t.body.live.t.uuid, version: t.body.live.t.version, w: t.body.live.canvas.width } : null,
      liveHead: t ? { uuid: t.head.live.t.uuid, version: t.head.live.t.version, w: t.head.live.canvas.width } : null,
      // The built-in coat's own texture — the one the cat wears outside the
      // editor. If the body points here, the editor never took over.
      coatBody: bodyTex.t.uuid,
      renderCalls: renderer.info.render.calls,
    };
  },
  editorUndo(slot) { return editorUndo(slot); },
  editorSnapshot(slot) { return editorSnapshot(slot); },
  editorPixels(slot, list) { return editorPixels(slot, list); },
  editorExport(texSize) { return editorExport(texSize); },
  editorEnd(saved) { return editorEnd(saved); },

  // The skin currently worn, as a plain object the editor can read.
  currentSkin() {
    if (!currentSkin) return null;
    const out: Record<string, any> = {};
    for (const k of ['id', 'name', 'fur', 'patch', 'line', 'eye', 'whisker', 'whiskerOut',
      'stripe', 'inner', 'tail', 'patchA', 'patchB', 'runeBase', 'runeInk', 'runeGlow',
      'ink', 'browInk', 'shade', 'stern']) {
      if (currentSkin[k] != null) out[k] = currentSkin[k];
    }
    out.legs = { ...(currentSkin.legs || {}) };
    out.shape = JSON.parse(JSON.stringify(P));
    out.texSize = TEX;
    return out;
  },

  // 皮肤系统的公开接口（保持不变）
  coats: COATS.map(c => c.id),
  // 体型参数：编辑器通过它改比例。返回当前完整参数表（副本，外部改不到内部状态）。
  // 只接受 SHAPE 里列出的键，未知键忽略。
  shape() { return JSON.parse(JSON.stringify(P)); },
  setShape(patch) {
    if (!patch || typeof patch !== 'object') return this.shape();
    for (const [k, , lo, hi, d] of SHAPE) {
      if (!(k in patch)) continue;
      const v = Number(patch[k]);
      if (!Number.isFinite(v)) continue;
      P[k] = clamp(v, lo, hi);
      const el = document.getElementById('sh-' + k);
      if (el) (el as HTMLInputElement).value = String(P[k]);
    }
    applyShape();
    return this.shape();
  },
  // 重置体型到默认值（编辑器「恢复默认」按钮）
  resetShape() {
    for (const [k, , , , d] of SHAPE) P[k] = d;
    for (const [k, , , , d] of SHAPE) { const el = document.getElementById('sh-' + k); if (el) (el as HTMLInputElement).value = String(d); }
    applyShape();
    return this.shape();
  },
  // SHAPE 参数表（键 / 中文标签 / 最小 / 最大 / 默认）—— 编辑器据此生成滑块
  shapeSpec() { return SHAPE.map(([k, label, lo, hi, d]) => ({ key: k, label, min: lo, max: hi, default: d })); },
  setInput(keySet, buttonSet) {
    // 保密模式：用户在输密码时，小键盘上一个字符都不许出现。
    // 上层（pet.js）本来就不会喂键，这里是第二道防线 ——
    // 万一上层逻辑漏了，也不至于把密码显示在屏幕上。
    if (S.secret) {
      for (const code of shownKeys) { keyUp(code); downAt.delete(code); }
      shownKeys = new Set();
      const t = performance.now(), n = buttonSet ? buttonSet.size : 0;
      if (n !== buttonsDown) { wake(t); S.lastMouse = t; S.userAt = t; S.mouseDown = n > 0; buttonsDown = n; buttonsAt = n > 0 ? t : 0; }
      return;
    }
    for (const code of shownKeys) if (!keySet.has(code)) { keyUp(code); downAt.delete(code); }
    for (const code of keySet) if (!shownKeys.has(code)) { keyDown(code); downAt.set(code, performance.now()); }
    shownKeys = new Set(keySet);
    const t = performance.now(), n = buttonSet.size;
    if (n !== buttonsDown) { wake(t); S.lastMouse = t; S.userAt = t; S.mouseDown = n > 0; buttonsDown = n; buttonsAt = n > 0 ? t : 0; }
  },
  tap(side) {
    if (!followKeys) { plainTap(side); return; }
    const at = performance.now(); setTimeout(() => { if (!dead && lastStrikeAt < at && !S.down.size && !shownKeys.size) plainTap(side); }, 45);
  },
  // ---------- AI 编程伴侣 ----------
  //
  // Claude Code 的状态由后端推过来（规格见 docs/agent-companion.md §6），
  // 猫自己决定怎么演。六个状态：
  //   working  —— 爪子敲键盘（复用现成的按键动画），眼睛看着键盘
  //   thinking —— 眼睛往上看，尾巴慢摇
  //   waiting  —— 抬头看屏幕中间（看你）
  //   error    —— 炸毛 + 抖一下
  //   done     —— 摇尾巴 + 开心（复用现成的 happy 状态）
  //   idle     —— 回到平时的样子
  //
  // ⚠ 这是**可选**接口：网页版（app.js）不调它。所以它必须自成一体 ——
  //   不改别的公开方法，也不要求外部先调什么。
  setAgentState(state, activity) {
    const s = (state === 'working' || state === 'thinking' || state === 'waiting'
      || state === 'error' || state === 'done') ? state : 'idle';
    const t = performance.now();
    S.agent = s;
    S.agentActivity = s === 'working' ? String(activity || '') : '';
    // 上一次的「开心」是我们自己给的（done 演的）→ 换状态就收回来，
    // 不然干活的时候猫还眯着眼（happy 会把眼皮合上）。
    // 用户正在撸猫时不动它 —— 那是用户自己的开心。
    if (s !== 'done' && S.agentHappy && !S.pet) { S.agentHappy = false; S.happyUntil = Math.min(S.happyUntil, t); }
    // 不在敲键盘了 → 假敲按着的键松开，别让键帽一直沉在那儿。
    if (s !== 'working') releaseAgentKeys();
    if (s === 'working') {
      // 下一下「假装敲键盘」马上就来，别让用户等半秒才看到反应。
      S.agentNextTap = 0;
    }
    if (s === 'error' || s === 'done') {
      // 用户正在操作 → 先存着，等用户停手了再演（见帧里的 userBusy 段）。
      if (S.agentYield) S.agentDefer = s; else { agentOneShot(s, t); S.agentDefer = null; }
    } else if (s !== 'done') S.agentDefer = null;
    if (s === 'idle') {
      // 回到平时的样子：把「假装在干活」留下的痕迹收干净。
      // 只有最后一下是我们自己敲的才清 lastKey —— 用户真敲的字不能被抹掉。
      if (S.agentTapAt && S.lastKey === S.agentTapAt) S.lastKey = -1e9;
      S.agentTapAt = -1e9;
      S.agentRuffle = 0;
    }
    ensureRunning();
  },
  setOptions(o) { applyOptions(o); },
  // 前台是游戏 / CAD 这类吃满 GPU 的程序时，宿主调它把帧率压到 30。
  // 只翻一个标志位：targetFps 每帧都重算，下一帧就生效，不用重启渲染循环。
  // 跟 fpsCap 是「取较低的一档」的关系（'30' + throttle 还是 30，'60' + throttle 是 30）。
  setThrottle(on: boolean) { throttleOn = !!on; },
  // 外部（MCP 工具 / 宿主）点名让猫做个动作。认不出的名字返回 false，绝不抛。
  // 能做的都是现成那几套：开心、被撸、怒意、抖头、甩尾、睡觉 —— 不另起一套动画系统。
  triggerAction(name: string) {
    const t = performance.now();
    switch (name) {
      case 'happy':      // 眯眼开心 + 轻轻一蹦
        wake(t); S.happyUntil = Math.max(S.happyUntil, t + 2600); S.bounceAt = t; return true;
      case 'pet':        // 被撸：跟按住头顶同一套，1.8 秒后自己松手
        wake(t); S.pet = true; S.petSide = Math.random() < 0.5 ? -1 : 1; S.happyUntil = 1e15; S.petEndAt = t + 1800; return true;
      case 'angry':      // 装怒 2.5 秒：怒眉、怒气符号、砸尾巴（复用打字攒出来的那套）
        wake(t); S.angryUntil = t + 2500; return true;
      case 'boop':       // 戳鼻子：吓一跳 —— 眨一下眼 + 甩甩头（抖复用「刚睡醒」那套）
        wake(t); S.blinkUntil = t + 200; S.blinkAt = t + 1100; S.wokeAt = t; return true;
      case 'chin':       // 挠下巴：抬头 + 眯眼 1.6 秒
        wake(t); S.chinUntil = t + 1600; S.happyUntil = Math.max(S.happyUntil, t + 1600); return true;
      case 'dizzy':      // 晕：头慢慢画圈 1.4 秒
        wake(t); S.dizzyAt = t; return true;
      case 'curious':    // 好奇：先甩一下耳朵，再歪头 1.5 秒
        wake(t); S.curiousAt = t; S.curiousUntil = t + 1500; return true;
      case 'sleep':      // 睡觉（跟「睡觉」按钮同一套）：先把假敲停掉，免得 AI 伴侣的表演把猫叫醒
        releaseAgentKeys(); S.sleepAt = t + 300; S.lastKey = S.lastMouse = -1e9; ensureRunning(); return true;
      case 'wake':       // 叫醒
        wake(t); return true;
      case 'tail_pat':   // 拍尾巴：甩一下（跟空闲甩尾同一条通道，4 秒内不再自动甩）
        wake(t); flingTail(Math.random() < 0.5 ? -1 : 1, 0.5, 900, 4000); return true;
      default: return false;
    }
  },
  // 桌具配色：键帽、键托、鼠标身三个颜色。
  //
  // ⚠️ 这三个是**全局**设置，不跟着皮肤走 —— 换毛色不该把桌子也换了。
  //   键帽另外两档（修饰键、强调键）是从键帽主色推出来的，
  //   用户不用（也不该）单独挑。
  //
  // 传 null / 空对象 = 回到默认配色。
  setDeskColors(desk) { return applyDeskColors(desk); },
  // 当前生效的桌具配色（诊断用）。
  //
  // ⚠️ 报的是**材质上真正在用的颜色**，不只是配置里那三个 ——
  //   派生档位和鼠标的圈边/滚轮都是从那三个推出来的，
  //   只看配置看不出画面到底长什么样。
  debugDesk() {
    const hex = c => '#' + c.getHexString();
    return {
      cap: DESK.cap, tray: DESK.tray, mouse: DESK.mouse,
      plain: hex(KEYCAP.plain), mod: hex(KEYCAP.mod), accent: hex(KEYCAP.accent),
      trayMesh: hex(boardBase.material.color),
      mouseBody: hex(mouseBody.material.color),
      mouseRim: hex(mouseRim.material.color),
      mouseWheel: hex(mouseWheel.material.color),
      hit: hex(hitColor)
    };
  },
  // 保密模式：开始/结束「正在输密码」。dir 是密码框相对小猫的方向（-1 左、+1 右）。
  // app 层负责判断光标是否落在密码框里，cat 只负责表演。
  setSecret(on, dir = 1) {
    const t = performance.now();
    if (!on) { S.secret = null; return; }
    if (!S.secret) S.secret = { dir: dir >= 0 ? 1 : -1, lastInput: t, nextPeek: t, peekUntil: 0, peeked: false, jumpAt: 0 };
    else { S.secret!.dir = dir >= 0 ? 1 : -1; S.secret.lastInput = t; S.secret.peekUntil = 0; }
    wake(t);
  },
  // 保密模式下用户又敲了一下键：立刻停止偷看、重新装作没看见。
  // 如果偷看时被抓到，额外眨一下眼（装作什么都没发生）+ 耳朵抖一下。
  secretTyped() {
    if (!S.secret) return;
    const t = performance.now();
    const wasPeeking = t < S.secret.peekUntil;
    S.secret.lastInput = t;
    S.secret.peekUntil = 0;
    if (wasPeeking) { S.secret.jumpAt = t; S.blinkUntil = t + 150; S.blinkAt = t + 900; }
    else S.secret.jumpAt = 0;
  },
  // 当前保密状态：null / 'away'（装作没看见）/ 'peek'（正在偷看）。
  secretState() { return S.secret ? secretBehavior(performance.now()) : null; },
  // ---------- 耳机模式 ----------
  // on = 是否戴着耳机；playing = 是否正在放音乐（放的时候耳机会跟着点头）。
  setHeadphones(on, playing = false) {
    hpGroup.visible = !!on;
    hpPlaying = !!playing;
    if (on) ensureRunning();
  },
  // 耳机所在一侧的**画布坐标**（stage 内的像素），给飘音符/飘歌词定位用。
  // side: 1 = 猫的右耳（画面右边），-1 = 左耳。
  headphonePos(side = 1) {
    const v = new THREE.Vector3(1.02 * (side >= 0 ? 1 : -1), 0.06, 0.02);
    head.updateMatrixWorld();
    v.applyMatrix4(head.matrixWorld).project(camera);
    const w = stageEl.clientWidth || 420, h = stageEl.clientHeight || 360;
    return { x: (v.x * 0.5 + 0.5) * w, y: (-0.5 * v.y + 0.5) * h };
  },
  // 光标附近有没有东西（猫 / 键盘 / 鼠标）—— 给鼠标穿透裁决用，轻量版，见 hitNearAny。
  // 传的是 canvas 视口坐标（跟 hitCat / hitProps 一样）。radius 是缓冲圈的半径（像素）。
  hitNear(clientX: number, clientY: number, radius = 10) { return hitNearAny(clientX, clientY, radius); },
  // 头部在**画布里的外接矩形**（stage 内的像素）—— 漫画式思考气泡要贴着脑袋冒出来，
  // 而气泡是 DOM 元素，得知道脑袋此刻在屏幕上的哪一块（猫会呼吸、转头、歪头）。
  // 拿不到时返回 null。
  //
  // ⚠️ 不能拿世界坐标的包围盒（Box3）去投影：耳朵是斜的，子网格的包围盒转过之后
  //   世界包围盒比真实轮廓大一大圈，投影出来的「头顶」能比真的高出 40 多像素 ——
  //   气泡就整朵飘到窗口外面去了。所以这里老老实实投影顶点（每个网格最多取 1500 个）。
  headScreenBox() {
    const w = stageEl.clientWidth || 420, h = stageEl.clientHeight || 360;
    try {
      head.updateMatrixWorld(true);
      let x0 = Infinity, y0 = Infinity, x1 = -Infinity, y1 = -Infinity;
      const v = new THREE.Vector3();
      head.traverse(o => {
        const pos = (o as THREE.Mesh).geometry && (o as THREE.Mesh).geometry.attributes
          && (o as THREE.Mesh).geometry.attributes.position;
        if (!pos || !hitIsVisible(o)) return;
        const step = Math.max(1, Math.floor(pos.count / 1500));
        for (let i = 0; i < pos.count; i += step) {
          v.fromBufferAttribute(pos, i).applyMatrix4(o.matrixWorld).project(camera);
          const sx = (v.x * 0.5 + 0.5) * w, sy = (-v.y * 0.5 + 0.5) * h;
          if (sx < x0) x0 = sx; if (sx > x1) x1 = sx; if (sy < y0) y0 = sy; if (sy > y1) y1 = sy;
        }
      });
      if (!isFinite(x0)) return null;
      return { left: x0, top: y0, right: x1, bottom: y1, width: w, height: h };
    } catch (_) { return null; }
  },
  // 调试用：当前头部的实际转角与眼球注视点。
  debugTurn() { return S.turn; },
  debugGaze() { return S.gazeX; },
  debugTarget() { const s = S.secret ? secretBehavior(performance.now()) : null; return s ? secretTurn(s, S.secret!.dir) : null; },
  debugSecret() { const g = S.secret; if (!g) return null; const t = performance.now(); return { dir: g.dir, idle: Math.round(t - g.lastInput), peekUntil: Math.round(g.peekUntil - t), nextPeek: Math.round(g.nextPeek - t), peeked: g.peeked, lastTurnT: S.lastTurnT, lastSecret: S.lastSecret, lid: +S.lid.toFixed(2), blinkLeft: Math.round(S.blinkUntil - t), sleepAt: S.sleepAt, dt: Math.round(1000 / 60) }; },
  // 降频状态诊断：当前档位、各判据的剩余时间
  debugTail() { return { tailDown: +(S.tailDown || 0).toFixed(3), tailWag: +(S.tailWag || 0).toFixed(3), tailPos: +tailPos.toFixed(4), tailVel: +tailVel.toFixed(4), sleeping: sleeping(performance.now()) }; },
  // 强制触发一次空闲甩尾（测试用）：把包络的重置与推进接回主循环。
  debugFlick(dir = 1, amp = 0.5, dur = 900) {
    flingTail(dir, amp, dur, 1e7);
    return 'fired';
  },
  // 甩尾包络的实时状态（测试用）
  debugFlickState() { return { phase: +tailFlingPhase.toFixed(3), amp: +tailFlingAmp.toFixed(3), dir: tailFlingDir, dur: tailFlingDur, until: Math.round(tailFlingUntil), next: Math.round(tailNext) }; },
  // 尾巴末梢的真实世界坐标（测试用）：确认几何到底有没有在动
  debugTailTip() { const p = tailCurve.getPoint(1); return { x: +p.x.toFixed(3), y: +p.y.toFixed(3), z: +p.z.toFixed(3) }; },
  // 抑制/恢复空闲甩尾（测试用）：把两种运动分开量
  debugSuppressIdle(on) { tailIdleSuppressed = !!on; if (on) { tailFlingPhase = 0; tailFlingUntil = 0; } return tailIdleSuppressed; },
  // 自测用：AI 编程伴侣这一摊的内部状态（试用页 / 桩测试拿它做断言）。
  debugAgent() {
    const t = performance.now();
    return {
      agent: S.agent, activity: S.agentActivity, keys: [...S.agentKeys], down: [...S.down.keys()],
      yield: S.agentYield, defer: S.agentDefer, ruffle: S.agentRuffle, sinceUser: Math.round(t - S.userAt),
      nextTapIn: Math.round(S.agentNextTap - t)
    };
  },
  debugThrottle() { const t = performance.now(); return { fps: targetFps(t), busy: isBusy(t), sinceInput: Math.round(t - S.lastInput), sinceCursor: Math.round(t - S.cursorActiveAt), sinceKey: Math.round(t - S.lastKey), act: S.act, chips: S.chips.length, pet: !!S.pet, demo, secret: !!S.secret, dragging: !!S.dragging, fwd: +S.fwd.toFixed(3) }; },
  // 只读调试口：看手边那只鼠标当前的偏移与躁动状态。
  // 和 debugThrottle 一样是「只读不改」，方便验证「允许鼠标躁动」的行为。
  debugJitter() { const t = performance.now(); return { wigX: S.wigX, wigZ: S.wigZ, pushX: S.pushX, pushZ: S.pushZ, on: S.jitterOn, amount: S.jitterAmount, phase: S.jitterPhase, sinceMove: Math.round(t - S.lastMoveAt), moveSpeed: S.moveSpeed, moveActive: clamp(1 - (t - S.lastMoveAt) / JITTER_HOLD_MS, 0, 1) }; },
  // 桌面端在拖动窗口时通知一下：拖动期间猫不该把「鼠标在动」当成「猫在追鼠标」。
  //
  // 拖动时鼠标一直压在猫身上，全局钩子的 mousemove 源源不断，
  // 于是 mousing 恒为真 —— 猫会朝镜头前倾、还会扭头去追光标，
  // 画面上就是「一边拖一边越变越大」（实测宽 +28%）。
  // 置位之后渲染循环里的 mousing 直接为假，猫就安安静静地被拎着走。
  setDragging(on) { S.dragging = !!on; },
  // Feed a pointer position in stage-local CSS pixels. The original pointermove
  // handler only fires inside the page; the desktop pet needs to inject global
  // cursor positions so the head and eyes can follow the mouse anywhere.
  setPointer(clientX, clientY) {
    if (!Number.isFinite(clientX) || !Number.isFinite(clientY)) return;
    const r = stageEl.getBoundingClientRect();
    if (!r.width || !r.height) return;
    S.pointer = {
      x: (clientX - r.left) / r.width * 2 - 1,
      y: (clientY - r.top) / r.height * 2 - 1
    };
  },
  // The mouse is being moved somewhere on the system. No position is involved; the paw goes to the mouse and nudges it.
  // ⚠️ 这里刻意**不**调用 wake()：wake 会刷新 S.lastInput，而 lastInput 是降频判据。
  // 桌面端的全局鼠标钩子在鼠标每次移动时都会走到这里，若刷新 lastInput，
  // 用户只要偶尔晃一下鼠标就永远降不了频。改用独立的 cursorActiveAt 记录光标活跃，
  // 并用 ensureRunning() 把渲染循环从空闲态唤醒（光标一动，猫就该跟着看，该全速）。
  //
  // ⚠️ 抖动过滤（参考 kurocat 的 jitterThreshold）：
  // 光学鼠标的桌面微震、以及某些触控板/远程桌面会持续发来「几乎没动」的 mousemove。
  // 若每次都刷新 cursorActiveAt，猫就会一直卡在 60fps，降频形同虚设。
  // 所以只有屏幕位移超过阈值才认为「光标真的在动」。
  // 阈值取 3px：小于这个距离的移动肉眼几乎看不出，猫转头也没必要跟上。
  // 坐标可缺省：没有坐标时（演示窗口那种本地 mousemove）只当作「动过」处理。
  mouseMoved(screenX?: number, screenY?: number) {
    const t = performance.now();
    if (S.sleepAt) wake(t);
    S.lastMouse = t;

    // 抖动过滤：位移太小就只当作「没有动」。
    if (screenX != null && screenY != null && Number.isFinite(screenX) && Number.isFinite(screenY)) {
      if (S.lastMouseX != null && S.lastMouseY != null) {
        const dx = screenX - S.lastMouseX, dy = screenY - S.lastMouseY;
        if (dx * dx + dy * dy < CURSOR_JITTER_PX * CURSOR_JITTER_PX) {
          // 只是微抖：把渲染循环唤醒（保证猫在动），但不刷新 cursorActiveAt。
          ensureRunning();
          return;
        }
        // ⚠️ 这里**不再**往 wigX/wigZ 叠加随机扰动。
        //
        // 旧实现每次 mousemove 都加一份 rnd(-0.07,0.07)。桌面端的全局鼠标
        // 钩子是 60Hz 的高频事件，而衰减时间常数只有 1/5 秒 —— 扰动持续
        // 叠加又来不及衰减，稳态抖动标准差约 0.105 世界单位，差不多是鼠标
        // 模型半径（0.21）的一半，看上去就是手一直在抽搐。
        //
        // 现在改成：随机躁动由渲染循环自主驱动（见 frame() 里的 jitter 段），
        // 鼠标移动本身只负责「朝移动方向轻轻一甩」。
        S.pushX = clamp(S.pushX + dx * 0.0016, -0.05, 0.05);
        S.pushZ = clamp(S.pushZ + dy * 0.0016, -0.04, 0.04);
        // 记录「移动时刻」和「移动速度」—— 躁动由这两个量驱动。
        noteMouseMove(t, dx, dy);
        S.userAt = t;    // 用户在动鼠标（AI 伴侣的表演要让位）
      }
      S.lastMouseX = screenX;
      S.lastMouseY = screenY;
      S.cursorActiveAt = t;
    } else {
      // 没有坐标（网页版或旧调用方）：只能按「有移动事件」处理。
      S.cursorActiveAt = t;
      S.userAt = t;
    }

    ensureRunning();
  },
  // Is this viewport point on the cat itself? The desktop pet uses it to decide
  // whether a left press should start dragging the whole window.
  hitCat(clientX, clientY) { return hitCat(clientX, clientY); },
  // Is this viewport point on the desk props (keyboard / mouse)?
  hitProps(clientX, clientY) { return hitProps(clientX, clientY); },
  clear() { [...S.down.keys()].forEach(keyUp); shownKeys = new Set(); downAt.clear(); buttonsDown = 0; buttonsAt = 0; S.mouseDown = false; },
  state() { const t = performance.now(); return sleeping(t) ? 'sleeping' : S.pet || t < S.happyUntil ? 'petting' : t - S.lastKey < 3000 ? 'typing' : mouseGroup.visible && t - S.lastMouse < 2200 ? 'mouse' : 'idle'; },
  fastForwardToSleep() { S.sleepAt = performance.now(); S.lastKey = S.lastMouse = -1e9; },
  destroy() { dead = true; clearInterval(letGo); cancelAnimationFrame(raf); offs.forEach(f => f()); S.chips.forEach(c => c.el.remove()); zzz.remove(); renderer.domElement.remove(); renderer.dispose(); },
};
}

/** createCat 返回的那一整包接口（方法名从实现里推出来，不手抄）。 */
// （createCat 拿不到 WebGL 时会返回 null，所以去掉 null —— 调用方先判空再用。）
export type CatApi = NonNullable<ReturnType<typeof createCat>>;
