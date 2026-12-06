import type { AgentStatePayload, AgentState } from './bridge';

// AI 编程伴侣的气泡栈（图标 + 文字）。
//
// 后端每来一次 `agent:state` 广播就调一次 update(payload, lang)：
//
//   { state, sessionId, sessions, detail, source, at,
//     sessionList: [{ sessionId, state, detail, at, seq }, …] }   ← 最新的在前
//
// ⚠️ 气泡**不自己记账**，只照着 payload 画：
//    payload 里没有的会话就是不该有气泡。
//    早先只有 `state`/`sessionId` 的时候前端是按 sessionId 自己记的，
//    但「A 闲下来、B 还在跑」时后端不会为 A 单独广播，A 的气泡就永远挂着。
//    所以后端现在每次都带上整张表（见 agent.rs 的 `session_list`）。
//
// ⚠️ 只认这几个字段：state / sessionId / detail / at / seq。
//    气泡上永远不出现 prompt、tool_input、tool_response —— 后端压根没解析它们。
const STATES = ['working', 'thinking', 'waiting', 'error', 'done'] as const;
type BubbleState = (typeof STATES)[number];
const ICON: Record<BubbleState, string> = { working: '💻', thinking: '🧠', waiting: '⏳', done: '✅', error: '❌' };

// 多久没人更新就自己收掉（毫秒）。
//
// ⚠️ 必须有：Claude Code 要是被强杀了 / 机器睡着了，`working` 之后不会有
//    任何后续事件 —— 没超时的话气泡会一直挂到下次启动。
//    `done` / `error` 短一点：通知到了就行，别举着牌子不放。
//
//    `working` / `thinking` / `waiting` 故意比后端的超时（`agent.rs` 的
//    `active_ttl_secs`：thinking 5 分钟 / working 15 分钟 / waiting 30 分钟）长一点：
//    平时由后端说了算（它到点会广播「回 idle」），前端这个只是后端那条 1 秒线程
//    万一没跑时的兜底 —— 前端先收掉的话，猫还在演、气泡却没了，不一致。
const TTL: Record<BubbleState, number> = {
  working: 16 * 60 * 1000,
  thinking: 6 * 60 * 1000,
  waiting: 31 * 60 * 1000,
  done: 6000,
  error: 8500,
};

// 最多画几个气泡（多出来的折成一行「还有 N 个」）。
//
// 以前是 3：气泡叠在猫头上方的窗口里，再多就压到耳朵上了。
// 现在气泡栈在 #stage **外面**、从舞台顶边往上长，窗口按气泡的高度往上撑
// （pet.ts 量好高度报给主进程的 `pet_headroom`），猫的画面钉在原地不动 ——
// 所以这里不用再受「猫头到窗口顶」那点距离的限制，四个会话各占一行。
const MAX_SLOTS = 4;

// 气泡上的字全部走 i18n（frontend/src/i18n.ts）—— 宿主把 `t(lang, key, vars)`
// 传进来，这个模块自己不再存任何语言的文字。
//
// 用到的 key（翻译按这个名单加）：
//   bubble_working / bubble_thinking / bubble_waiting / bubble_done / bubble_error
//   bubble_more                      占位符 {n}
//   act_plan / act_code / act_command / act_web / act_read / act_task
//   act_other                        占位符 {tool}
export type BubbleTextProvider = (key: string, vars?: Record<string, string | number>) => string;

// 工具名 → 「在干什么」。
//
// 状态还是那五个（working / thinking / waiting / done / error），细的是文字：
// 同样是 working，改文件是「写代码中」，跑命令是「运行命令中」。
// （KuroCat 也是这么做的 —— 它的 describeTool 按工具名出文案，没有第六个状态。）
// 顺序有讲究：先排掉 TodoWrite 这种名字里带 write 但其实不是在写代码的。
const ACTIVITY: Array<[string, RegExp]> = [
  ['plan', /todo|plan/],
  ['code', /edit|write|patch|replace|notebook|apply|create/],
  ['command', /bash|shell|pwsh|powershell|exec|terminal|command|run/],
  ['web', /browser|web|fetch|http|url/],
  ['read', /read|grep|glob|search|find|list|view|inspect|outline/],
  ['task', /subagent|agent|delegate|task/]
];
export function activityOf(tool: string): string {
  const lower = String(tool || '').toLowerCase();
  if (!lower) return '';
  for (const [kind, re] of ACTIVITY) if (re.test(lower)) return kind;
  return 'other';
}
function describeTool(tool: string, text: BubbleTextProvider) {
  const kind = activityOf(tool);
  if (!kind) return text('bubble_working');
  // 认不出来的工具名直接亮出来（截断，别把气泡撑成一行命令）。
  return kind === 'other' ? text('act_other', { tool: String(tool).slice(0, 18) }) : text('act_' + kind);
}

const norm = (s: any): BubbleState | null => (STATES.includes(s) ? s : null);

// payload → 该画出来的行（已去掉 idle / 不认识的状态 / 超时的）。
type Row = { id: string; state: BubbleState; detail: string; at: number; seq: number };
function rowsOf(payload: AgentStatePayload | null | undefined, now: number) {
  const p: Partial<AgentStatePayload> = payload || {};
  const list = Array.isArray(p.sessionList) ? p.sessionList : null;
  const raw = list
    ? list.map(r => ({
      id: String((r && r.sessionId) || ''),
      state: norm(r && r.state),
      detail: String((r && r.detail) || ''),
      at: Number(r && r.at) || 0,
      seq: Number(r && r.seq) || 0
    }))
    // 老负载（没有 sessionList）退化成「一条」—— 桌面版和试用页都还能用。
    : [{
      id: String(p.sessionId || ''),
      state: norm(p.state),
      detail: String(p.detail || ''),
      at: Number(p.at) || 0,
      seq: 0
    }];
  return raw
    .filter((r): r is Row => !!r.state && (!r.at || now - r.at < TTL[r.state]))
    .sort((a, b) => (b.seq - a.seq) || (b.at - a.at));   // 最新的在前
}

export function createAgentBubbles(host: HTMLElement, getText: BubbleTextProvider) {
  if (!host) return null;
  // 没给文字来源（老宿主）就退化成「直接显示 key」—— 至少不会抛异常把气泡整栈带走。
  const text: BubbleTextProvider = typeof getText === 'function' ? getText : key => key;
  const els = new Map();          // key → 元素（复用，别每次重建 —— 会重放进场动画）
  let last: { payload: AgentStatePayload; lang: string } | null = null;
  let timer = 0;

  function render() {
    clearTimeout(timer);
    timer = 0;
    if (!last) {
      for (const el of els.values()) el.remove();
      els.clear();
      host.classList.remove('show');
      return;
    }
    const now = Date.now();
    const rows = rowsOf(last.payload, now);
    const total = rows.length;

    let shown = rows, more = 0;
    if (total > MAX_SLOTS) {
      shown = rows.slice(0, MAX_SLOTS - 1);
      more = total - shown.length;
    }

    // 要画的：key → { cls, tone, text }
    const want = new Map();
    if (more > 0) want.set('__more__', { cls: 'agent-bubble more', tone: '', text: text('bubble_more', { n: more }) });
    // 最新的在最下面（离猫头最近），所以倒过来排。
    for (const r of shown.slice().reverse()) {
      const parts = [ICON[r.state]];
      // 同时跑着好几个会话时带上会话 id 的尾巴，好分清哪个是哪个。
      if (total > 1 && r.id) parts.push(r.id.slice(-4) + ' ·');
      parts.push(r.state === 'working' ? describeTool(r.detail, text) : text('bubble_' + r.state));
      // 出错时挂上工具名（哪个工具炸的）；思考时那个工具已经跑完了，再挂名字反而让人误会。
      if (r.detail && r.state === 'error') parts.push('· ' + r.detail);
      want.set(r.id || '__one__', { cls: 'agent-bubble', tone: r.state, text: parts.join(' ') });
    }

    for (const [key, el] of els) {
      if (!want.has(key)) { el.remove(); els.delete(key); }
    }
    for (const [key, w] of want) {
      let el = els.get(key);
      if (!el) {
        el = document.createElement('div');
        els.set(key, el);
      }
      if (el.className !== w.cls) el.className = w.cls;
      if (w.tone) el.dataset.tone = w.tone; else delete el.dataset.tone;
      if (el.textContent !== w.text) el.textContent = w.text;
      host.appendChild(el);        // 已存在的会被挪到队尾 → 顺序跟着「新旧」走
    }
    host.classList.toggle('show', want.size > 0);

    // 下一个该消失的时刻：到了点自己再画一遍（后端不会再广播的）。
    let next = Infinity;
    for (const r of rows) {
      if (r.at) next = Math.min(next, r.at + TTL[r.state] - now + 30);
    }
    if (next !== Infinity) timer = setTimeout(render, Math.max(30, Math.min(next, 200000)));
  }

  return {
    /**
     * 来一次广播就调一次。
     *
     * `lang` 只是留个记号（气泡自己不再存文字，语言变了宿主重画一遍就行）。
     */
    update(payload: AgentStatePayload | Partial<AgentStatePayload> | null | undefined, lang: string) {
      last = { payload: (payload || {}) as AgentStatePayload, lang: String(lang || '') };
      render();
    },
    /** 语言换了：拿上一次的 payload 重画（文字从宿主传进来的 getText 现取）。 */
    setLang(lang: string) {
      if (!last) return;
      last.lang = String(lang || '');
      render();
    },
    /** 全清（卸载 hook / 关掉功能时用）。 */
    clear() { last = null; render(); },
    /** 现在画了几个气泡（自测用）。 */
    count() { return els.size; }
  };
}

// 给 pet.ts 用：把工具名换成「在干什么」的分类，好让猫的敲键节奏跟着变
// （写代码敲得快、跑命令敲得慢还带一下回车）。
// —— activityOf 本身就是导出，不再往 window 上挂。
