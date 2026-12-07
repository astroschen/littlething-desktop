// keyboard-layouts.ts — 键盘配列数据（纯数据：不碰 three.js，也不碰页面）
//
// ⚠️ 这里只描述「哪颗键、多宽、叫什么」；键帽怎么建、板子怎么摆都在 cat.ts。
//    单独拆一个文件是为了能在 Node 里直接核对每排的宽度和键数（见文件末尾的注释）。
//
// 每颗键是 `[code, 宽度(u), 标签, 跨几排]`：
//   code —— Rust 全局钩子发来的那套名字（KeyA / Digit1 / Backquote / Escape / F1 /
//           Numpad0 …）。认不出的 code 只是永远不亮，不影响别的。
//   空位 —— `gap(宽度)`：只占宽度、不建键帽（真键盘上键与键之间的缝）。
//   跨排 —— 第四项。数字小键盘的「+」和「回车」在真键盘上占两排高。
//
// 七种配列按参考图来（100% / 95% / 80% / 75% / 70% / 65% / 60%）。
// 每一排的宽度加起来必须相等（下面每个布局的注释里写了总宽），
// 键托的宽高是从排布数据算出来的，不再写死。
//
// 板子越宽每格就越小 —— 窗口只有 420×360，总宽得留在 2.7～2.85 之间，
// 所以每个布局各有一个 unit（见 LAYOUTS）。

export type KeySlot = [code: string, width: number, label: string, rowSpan?: number];

// ---------- 标签 ----------
//
// 按键时键帽上方会飘一个小标签出来（cat.ts 的 addChip），文字就取自这里。
// 用词跟参考图一致：esc / tab / caps lock / shift / ctrl / win / alt / space /
// enter / menu / backspace / prtsc / scrlk / pause / insert / delete / home / end /
// pgup / pgdn / num lock。方向键用箭头。
//
// ⚠️ Mac 上没有「Win」键（那是 ⌘），也没有「Alt」（那是 ⌥）—— 按平台换一下，
//    免得 Mac 用户看到「win」两个字觉得莫名其妙。
const IS_MAC = typeof navigator !== 'undefined' && /Mac|iPhone|iPad/.test((navigator as any).platform || navigator.userAgent || '');

const WORDS: Record<string, string> = {
  Escape: 'esc', Tab: 'tab', CapsLock: 'caps lock', ShiftLeft: 'shift', ShiftRight: 'shift',
  ControlLeft: IS_MAC ? '⌃' : 'ctrl', ControlRight: IS_MAC ? '⌃' : 'ctrl',
  AltLeft: IS_MAC ? '⌥' : 'alt', AltRight: IS_MAC ? '⌥' : 'alt',
  MetaLeft: IS_MAC ? '⌘' : 'win', MetaRight: IS_MAC ? '⌘' : 'win',
  Space: 'space', Enter: 'enter', Backspace: 'backspace', ContextMenu: 'menu', Fn: 'fn',
  PrintScreen: 'prtsc', ScrollLock: 'scrlk', Pause: 'pause',
  Insert: 'insert', Delete: 'delete', Home: 'home', End: 'end', PageUp: 'pgup', PageDown: 'pgdn',
  NumLock: 'num lock', NumpadDivide: '/', NumpadMultiply: '*', NumpadSubtract: '-',
  NumpadAdd: '+', NumpadDecimal: '.', NumpadEnter: 'enter',
  ArrowUp: '↑', ArrowDown: '↓', ArrowLeft: '←', ArrowRight: '→',
};

/** 这颗键按下时飘出来的标签。名字表里没有的（字母、数字、符号、F 键）直接取 code 的最后一个字符。 */
function labelOf(code: string): string {
  if (WORDS[code]) return WORDS[code];
  if (/^F\d+$/.test(code)) return code;
  return code.slice(-1);
}

// ---------- 搭排布的小工具 ----------

/** 一颗键。 */
function key(code: string, w = 1, span?: number): KeySlot {
  return span ? [code, w, labelOf(code), span] : [code, w, labelOf(code)];
}
/** 一串 1u 的键。 */
function run(...codes: string[]): KeySlot[] {
  return codes.map(c => key(c));
}
/** 空位：只占宽度，不建键帽。 */
function gap(w: number): KeySlot {
  return ['', w, ''];
}

// ---------- 主键区（15u）----------
//
// 七种配列的主键区都是同一套 ANSI 排布，区别只在右边接什么。

/** 数字排：` 1–0 - = Backspace(2u) */
const NUM_ROW = (): KeySlot[] => [
  ...run('Backquote', 'Digit1', 'Digit2', 'Digit3', 'Digit4', 'Digit5', 'Digit6', 'Digit7', 'Digit8', 'Digit9', 'Digit0', 'Minus', 'Equal'),
  key('Backspace', 2),
];
/** Tab 排：Tab(1.5u) Q–P [ ] \(1.5u) */
const TAB_ROW = (): KeySlot[] => [
  key('Tab', 1.5),
  ...run('KeyQ', 'KeyW', 'KeyE', 'KeyR', 'KeyT', 'KeyY', 'KeyU', 'KeyI', 'KeyO', 'KeyP', 'BracketLeft', 'BracketRight'),
  key('Backslash', 1.5),
];
/** Caps 排：Caps Lock(1.75u) A–L ; ' Enter(2.25u) */
const CAPS_ROW = (): KeySlot[] => [
  key('CapsLock', 1.75),
  ...run('KeyA', 'KeyS', 'KeyD', 'KeyF', 'KeyG', 'KeyH', 'KeyJ', 'KeyK', 'KeyL', 'Semicolon', 'Quote'),
  key('Enter', 2.25),
];
/** Shift 排：Shift(2.25u) Z–/ Shift。右边那颗 Shift 的宽度由调用方给（右边接不接别的键）。 */
const SHIFT_ROW = (rightShift: number): KeySlot[] => [
  key('ShiftLeft', 2.25),
  ...run('KeyZ', 'KeyX', 'KeyC', 'KeyV', 'KeyB', 'KeyN', 'KeyM', 'Comma', 'Period', 'Slash'),
  key('ShiftRight', rightShift),
];
/** 底排：Ctrl Win Alt Space(6.25u) Alt Win Menu Ctrl —— 全是 1.25u，一共 15u。 */
const MODS_15 = (): KeySlot[] => [
  key('ControlLeft', 1.25), key('MetaLeft', 1.25), key('AltLeft', 1.25), key('Space', 6.25),
  key('AltRight', 1.25), key('MetaRight', 1.25), key('ContextMenu', 1.25), key('ControlRight', 1.25),
];
/** 底排：Ctrl Win Alt Space(6.25u) Alt Fn Ctrl —— 右边三颗 1u，一共 13u（给方向键腾地方）。 */
const MODS_13 = (): KeySlot[] => [
  key('ControlLeft', 1.25), key('MetaLeft', 1.25), key('AltLeft', 1.25), key('Space', 6.25),
  key('AltRight', 1), key('Fn', 1), key('ControlRight', 1),
];
const ARROWS = (): KeySlot[] => [key('ArrowLeft'), key('ArrowDown'), key('ArrowRight')];
const NAV_TOP = (): KeySlot[] => [key('Insert'), key('Home'), key('PageUp')];
const NAV_BOTTOM = (): KeySlot[] => [key('Delete'), key('End'), key('PageDown')];
/** F 排的前半：Esc 后空 1u，三组 F 键之间各空 0.5u —— 正好 15u。 */
const F_ROW_15 = (): KeySlot[] => [
  key('Escape'), gap(1),
  ...run('F1', 'F2', 'F3', 'F4'), gap(0.5),
  ...run('F5', 'F6', 'F7', 'F8'), gap(0.5),
  ...run('F9', 'F10', 'F11', 'F12'),
];
/** 数字小键盘的顶上四颗。 */
const PAD_TOP = (): KeySlot[] => [key('NumLock'), key('NumpadDivide'), key('NumpadMultiply'), key('NumpadSubtract')];

// ---------- 七种配列 ----------

/** 100%（全尺寸，104 键，6 排 × 22.5u）：15u 主键区 + 0.25u 缝 + 3u 编辑区 + 0.25u 缝 + 4 列数字小键盘。 */
const ROWS_100: KeySlot[][] = [
  [...F_ROW_15(), gap(0.25), key('PrintScreen'), key('ScrollLock'), key('Pause'), gap(4.25)],
  [...NUM_ROW(), gap(0.25), ...NAV_TOP(), gap(0.25), ...PAD_TOP()],
  [...TAB_ROW(), gap(0.25), ...NAV_BOTTOM(), gap(0.25), ...run('Numpad7', 'Numpad8', 'Numpad9'), key('NumpadAdd', 1, 2)],
  [...CAPS_ROW(), gap(3.5), ...run('Numpad4', 'Numpad5', 'Numpad6'), gap(1)],
  [...SHIFT_ROW(2.75), gap(1.25), key('ArrowUp'), gap(1.25), ...run('Numpad1', 'Numpad2', 'Numpad3'), key('NumpadEnter', 1, 2)],
  [...MODS_15(), gap(0.25), ...ARROWS(), gap(0.25), key('Numpad0', 2), key('NumpadDecimal'), gap(1)],
];

/** 95%（980 / 1800，98 键，6 排 × 19.5u）：主键区 + 0.5u 缝 + 数字小键盘；方向键挤在右 Shift 和小键盘之间。 */
const ROWS_95: KeySlot[][] = [
  [...F_ROW_15(), gap(0.5), key('Delete'), key('Insert'), key('PageUp'), key('PageDown')],
  [...NUM_ROW(), gap(0.5), ...PAD_TOP()],
  [...TAB_ROW(), gap(0.5), ...run('Numpad7', 'Numpad8', 'Numpad9'), key('NumpadAdd', 1, 2)],
  [...CAPS_ROW(), gap(0.5), ...run('Numpad4', 'Numpad5', 'Numpad6'), gap(1)],
  [...SHIFT_ROW(1.75), gap(0.25), key('ArrowUp'), gap(0.25), ...run('Numpad1', 'Numpad2', 'Numpad3'), key('NumpadEnter', 1, 2)],
  [
    key('ControlLeft', 1.25), key('MetaLeft', 1.25), key('AltLeft', 1.25), key('Space', 6.25),
    key('AltRight', 1), key('MetaRight', 1), key('Fn', 1),
    gap(0.25), ...ARROWS(), gap(0.25), key('Numpad0'), key('NumpadDecimal'), gap(1),
  ],
];

/** 80%（TKL，87 键，6 排 × 18.25u）：15u 主键区 + 0.25u 缝 + 3u 编辑区，没有数字小键盘。 */
const ROWS_80: KeySlot[][] = [
  [...F_ROW_15(), gap(0.25), key('PrintScreen'), key('ScrollLock'), key('Pause')],
  [...NUM_ROW(), gap(0.25), ...NAV_TOP()],
  [...TAB_ROW(), gap(0.25), ...NAV_BOTTOM()],
  [...CAPS_ROW(), gap(3.25)],
  [...SHIFT_ROW(2.75), gap(1.25), key('ArrowUp'), gap(1)],
  [...MODS_15(), gap(0.25), ...ARROWS()],
];

/** 75%（83 键，6 排 × 16u）：F 排 + 主键区，右边一列 Home / End / PgUp / PgDn，方向键在右下角。 */
const ROWS_75: KeySlot[][] = [
  [key('Escape'), gap(1), ...run('F1', 'F2', 'F3', 'F4', 'F5', 'F6', 'F7', 'F8', 'F9', 'F10', 'F11', 'F12'), key('PrintScreen'), key('Delete')],
  [...NUM_ROW(), key('Home')],
  [...TAB_ROW(), key('End')],
  [...CAPS_ROW(), key('PageUp')],
  [...SHIFT_ROW(1.75), key('ArrowUp'), key('PageDown')],
  [...MODS_13(), ...ARROWS()],
];

/** 70%（71 键，5 排 × 18u）：没有 F 排，Esc 挪到数字排最左边；右边 3 列编辑键，方向键嵌在右下角。 */
const ROWS_70: KeySlot[][] = [
  [key('Escape'), ...run('Digit1', 'Digit2', 'Digit3', 'Digit4', 'Digit5', 'Digit6', 'Digit7', 'Digit8', 'Digit9', 'Digit0', 'Minus', 'Equal'), key('Backspace', 2), ...NAV_TOP()],
  [...TAB_ROW(), ...NAV_BOTTOM()],
  [...CAPS_ROW(), gap(3)],
  [...SHIFT_ROW(2.75), gap(1), key('ArrowUp'), gap(1)],
  [...MODS_15(), ...ARROWS()],
];

/** 65%（68 键，5 排 × 16u）：主键区 + 右边一列 Home / Delete / PgUp / PgDn + 方向键。 */
const ROWS_65: KeySlot[][] = [
  [...NUM_ROW(), key('Home')],
  [...TAB_ROW(), key('Delete')],
  [...CAPS_ROW(), key('PageUp')],
  [...SHIFT_ROW(1.75), key('ArrowUp'), key('PageDown')],
  [...MODS_13(), ...ARROWS()],
];

/** 60%（62 键，5 排 × 15u）：只有主键区 —— 没有 F 排、没有编辑键、没有方向键。 */
const ROWS_60: KeySlot[][] = [
  NUM_ROW(),
  TAB_ROW(),
  CAPS_ROW(),
  [...SHIFT_ROW(1.75), key('Delete')],
  [
    key('ControlLeft', 1.25), key('MetaLeft', 1.25), key('AltLeft', 1.25), key('Space', 6.25),
    key('AltRight', 1.25), key('MetaRight', 1.25), key('ControlRight', 1.25), key('Fn', 1.25),
  ],
];

// ---------- 对外 ----------

/**
 * 每个布局一个 unit：板子总宽 = 总列数 × unit。
 * 60% 是 15u × 0.18 = 2.7（跟旧版一样大）；其余都夹在 2.7～2.85 之间，
 * 420×360 的窗口里整块板子仍然完整可见。
 */
export const LAYOUTS = {
  '100': { unit: 0.126, rows: ROWS_100 },
  '95': { unit: 0.146, rows: ROWS_95 },
  '80': { unit: 0.156, rows: ROWS_80 },
  '75': { unit: 0.175, rows: ROWS_75 },
  '70': { unit: 0.158, rows: ROWS_70 },
  '65': { unit: 0.16875, rows: ROWS_65 },
  '60': { unit: 0.18, rows: ROWS_60 },
} as const;

export type LayoutId = keyof typeof LAYOUTS;
export const LAYOUT_IDS = Object.keys(LAYOUTS) as LayoutId[];
export const DEFAULT_LAYOUT: LayoutId = '65';

/**
 * 旧版本的配列名字 → 现在的。
 *
 * 旧版的「65」其实是一块没有方向键的 60% 板子，「98」是 1800，「108」是全尺寸。
 * 现在按参考图改成了真正的 65% / 95% / 100%，配置里的老值按这里换过去，
 * 用户升级后不会莫名其妙掉回默认。
 */
const LEGACY: Record<string, LayoutId> = { '108': '100', '98': '95' };

/** 把配置里的值变成一个认得的布局名；认不出的（含空值）回落到默认。 */
export function normalizeLayoutId(id: unknown): LayoutId {
  if (typeof id === 'string') {
    if (Object.prototype.hasOwnProperty.call(LAYOUTS, id)) return id as LayoutId;
    if (LEGACY[id]) return LEGACY[id];
  }
  return DEFAULT_LAYOUT;
}
