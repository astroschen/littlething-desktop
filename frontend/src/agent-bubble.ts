import type { AgentStatePayload, AgentState, Inbox, InboxItem } from './bridge';

// AI 编程伴侣的气泡栈（图标 + 文字）。
//
// 两类气泡叠在同一摞里：
//
// ① 瞬时气泡 —— 后端每来一次 `agent:state` 广播就调一次 update(payload, lang)：
//
//   { state, sessionId, sessions, detail, source, at,
//     sessionList: [{ sessionId, state, detail, at, seq }, …] }   ← 最新的在前
//
// ⚠️ 瞬时气泡**不自己记账**，只照着 payload 画：
//    payload 里没有的会话就是不该有气泡。
//    早先只有 `state`/`sessionId` 的时候前端是按 sessionId 自己记的，
//    但「A 闲下来、B 还在跑」时后端不会为 A 单独广播，A 的气泡就永远挂着。
//    所以后端现在每次都带上整张表（见 agent.rs 的 `session_list`）。
//
// ② 驻留气泡 —— 收件箱里的条目（后端 `agent:inbox` 广播 → setInbox）：
//    不设超时，一直挂到用户点它、真的跳过去了为止；跳不过去就留着。
//    数据来自账本（`agent-ledger.json`），所以关掉再开还在。
//    排在瞬时气泡的下面（离猫头最近）—— 它是最需要用户看一眼的东西。
//
// ⚠️ 只认这几个字段：state / sessionId / detail / at / seq / project / since / no / text；
//    收件箱那边只认 id / project / lastState / waitedMs / no。
//    气泡上永远不出现 prompt、tool_input、tool_response —— 后端压根没解析它们。
const STATES = ['working', 'thinking', 'waiting', 'error', 'done'] as const;
type BubbleState = (typeof STATES)[number];
const ICON: Record<BubbleState, string> = { working: '💻', thinking: '🧠', waiting: '⏳', done: '✅', error: '❌' };

// 气泡栈的优先级：数字越小越靠前（离猫头越近）—— 跟后端 `agent.rs` 的 `urgency()` 一套。
// 「需要你」排在「只是在忙」前面：扫一眼猫头，最先看到的是在等你的那个。
const URGENCY: Record<BubbleState, number> = { waiting: 0, error: 1, working: 2, thinking: 2, done: 3 };

// 多久没人更新就自己收掉（毫秒）。**只管瞬时气泡**；驻留气泡不设超时。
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
//   bubble_ended                     驻留行：会话已经关了
//   bubble_more                      占位符 {n}
//   act_plan / act_code / act_command / act_web / act_read / act_task
//   act_other                        占位符 {tool}
//   waitMin                          占位符 {n}（等了几分钟）
//   waitHour                         占位符 {h} {m}（等了几小时几分）
//   bubbleJumpTip / inboxOpenTip     鼠标悬停的提示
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

// 「等了多久」—— 不到一分钟不显示（刚问你的事，不用强调）。
// 时钟往回拨过（`since` 在未来）也当没等，不显示负数。
function waitedText(since: number, now: number, text: BubbleTextProvider): string {
  const ms = since ? now - since : 0;
  if (ms < 60 * 1000) return '';
  const mins = Math.floor(ms / 60000);
  return mins < 60
    ? text('waitMin', { n: mins })
    : text('waitHour', { h: Math.floor(mins / 60), m: mins % 60 });
}

const norm = (s: any): BubbleState | null => (STATES.includes(s) ? s : null);

// payload → 该画出来的瞬时行（已去掉 idle / 不认识的状态 / 超时的）。
type Row = { id: string; state: BubbleState; detail: string; at: number; seq: number; project: string; since: number; no: number; text: string };
function rowsOf(payload: AgentStatePayload | null | undefined, now: number) {
  const p: Partial<AgentStatePayload> = payload || {};
  const list = Array.isArray(p.sessionList) ? p.sessionList : null;
  const raw = list
    ? list.map(r => ({
      id: String((r && r.sessionId) || ''),
      state: norm(r && r.state),
      detail: String((r && r.detail) || ''),
      at: Number(r && r.at) || 0,
      seq: Number(r && r.seq) || 0,
      project: String((r && r.project) || ''),
      since: Number(r && r.since) || 0,
      no: Number(r && r.no) || 0,
      text: String((r && r.text) || '')
    }))
    // 老负载（没有 sessionList）退化成「一条」—— 桌面版和试用页都还能用。
    : [{
      id: String(p.sessionId || ''),
      state: norm(p.state),
      detail: String(p.detail || ''),
      at: Number(p.at) || 0,
      seq: 0,
      project: '',
      since: 0,
      no: 0,
      text: String(p.text || '')
    }];
  return raw
    .filter((r): r is Row => !!r.state && (!r.at || now - r.at < TTL[r.state]))
    // 先按「要不要你管」排，同级里新的在前 —— 跟后端 `snapshot_locked` 的排序一致。
    .sort((a, b) => (URGENCY[a.state] - URGENCY[b.state]) || (b.seq - a.seq) || (b.at - a.at));
}

// 驻留行（收件箱里的条目）。离猫头由近到远排：还需要你 → 已经关了 → 待验收。
// 每一摞后端都按「等得最久」排好了（`ledger.rs` 的 `inbox_at`）。
type Pinned = {
  id: string;
  project: string;
  state: BubbleState;
  /** 会话已经关了：跳不过去，只能在设置页里结掉。 */
  frozen: boolean;
  /** 账本给这个会话发的序号（没有就是 0，不显示）。 */
  no: number;
  /** 等待起点（epoch ms）。后端给的是「已经等了多久」，这里换算成起点，
   *  活着的等待就能自己往前走（到分钟重画一次）。 */
  since: number;
};

// MCP 那边主动报上来的状态（会话 id `mcp:<source>`）不是 agent 任务、没有窗口可跳，
// 不驻留 —— 它还是照老规矩做瞬时气泡。
const isExternal = (id: string) => id.startsWith('mcp:');

function pinnedOf(inbox: Inbox | null | undefined, at: number): Pinned[] {
  const src: Partial<Inbox> = inbox || {};
  const pile = (list: unknown, state: BubbleState, frozen: boolean): Pinned[] =>
    (Array.isArray(list) ? list : [])
      .map((it: InboxItem) => ({
        id: String((it && it.id) || ''),
        project: String((it && it.project) || ''),
        state,
        frozen,
        no: Number(it && it.no) || 0,
        since: at - Math.max(0, Number(it && it.waitedMs) || 0)
      }))
      .filter(r => !!r.id && !isExternal(r.id));
  return [
    ...pile(src.needsYou, 'waiting', false),
    ...pile(src.waiting, 'waiting', true),
    ...pile(src.toReview, 'done', true)
  ];
}

// 要画的一行：key → 样子。
//
// 一行分三段画（见 agent-bubble-core.css 里的 `.b-name` / `.b-no` / `.b-tail`）：
//   name  图标 + 项目名 —— 太长了它自己截断
//   no    `#序号`      —— 永远不截断（同一个项目开好几个会话时，就靠它认是哪一条）
//   tail  状态 + 等了多久
// 序号是**后端账本**发的（`agent.rs` 的 `SessionInfo.no` / `ledger.rs` 的 `LedgerEntry.no`），
// 前端自己不编号 —— 这样气泡上的 `#3`、设置页收件箱里的 `#3`、账本里的 `#3` 永远是同一条。
type Spec = { cls: string; tone: string; name: string; no: string; tail: string; session: string; tip: string; pinned: boolean };

// `项目名 #序号`：没有项目名就退回会话 id 的后四位；没有号（外部来源）就不显示号。
const labelOf = (id: string, project: string, no: number) => (project || id.slice(-4)) + (no > 0 ? ' #' + no : '');

export function createAgentBubbles(host: HTMLElement, getText: BubbleTextProvider) {
  if (!host) return null;
  // 没给文字来源（老宿主）就退化成「直接显示 key」—— 至少不会抛异常把气泡整栈带走。
  const text: BubbleTextProvider = typeof getText === 'function' ? getText : key => key;
  const els = new Map<string, HTMLElement>();   // key → 元素（复用，别每次重建 —— 会重放进场动画）
  let last: { payload: AgentStatePayload; lang: string } | null = null;
  let inbox: { data: Inbox; at: number } | null = null;
  let timer = 0;
  // 刚被用户「跳过去」的会话：id → 跳过去那一刻它的 seq。
  //
  // ⚠️ 为什么要有这个：跳成功之后这条已经结掉了，但会话本身还在 hub 里等确认，
  //    后端照旧广播它 —— 它会以瞬时气泡的身份原样回来，标签一模一样，
  //    用户看到的就是「我点了，它怎么没消失」。
  //    所以跳过去之后先把它的瞬时行压住，等它**下一次真的有事**（seq 变大）再照常显示。
  const muted = new Map<string, number>();

  function render() {
    clearTimeout(timer);
    timer = 0;
    if (!last && !inbox) {
      for (const el of els.values()) el.remove();
      els.clear();
      host.classList.remove('show');
      return;
    }
    const now = Date.now();
    const pinned = pinnedOf(inbox && inbox.data, inbox ? inbox.at : now);
    const pinnedIds = new Set(pinned.map(p => p.id));
    // 已经驻留的会话不再画瞬时气泡 —— 同一个会话不出现两行。
    // 刚被压住的（见 `muted`）也不画 —— 除非它之后又来了新动静。
    const live = last
      ? rowsOf(last.payload, now).filter(r => {
        if (pinnedIds.has(r.id)) return false;
        const at = muted.get(r.id);
        if (at === undefined) return true;
        if (r.seq > at) { muted.delete(r.id); return true; }
        return false;
      })
      : [];
    const total = pinned.length + live.length;

    // 位置不够：驻留的优先（它是要用户去处理的），瞬时的让位；折一行「还有 N 个」。
    let shownPinned = pinned, shownLive = live, more = 0;
    if (total > MAX_SLOTS) {
      const budget = MAX_SLOTS - 1;
      if (live.length === 0) {
        shownPinned = pinned.slice(0, budget);
      } else if (pinned.length === 0) {
        shownLive = live.slice(0, budget);
      } else {
        shownPinned = pinned.slice(0, Math.min(2, budget));
        shownLive = live.slice(0, budget - shownPinned.length);
      }
      more = total - shownPinned.length - shownLive.length;
    }

    // stack：离猫头由近到远（挂进 DOM 前再倒过来 —— 最新的在最下面）。
    const stack: Array<[string, Spec]> = [];
    for (const p of shownPinned) {
      const tail = [p.state === 'done' ? text('bubble_done') : text('bubble_waiting')];
      if (p.state !== 'done') {
        const waited = waitedText(p.since, now, text);
        if (waited) tail.push('· ' + waited);
        if (p.frozen) tail.push('· ' + text('bubble_ended'));
      }
      stack.push(['pin:' + p.id, {
        cls: 'agent-bubble pinned', tone: p.state,
        name: ICON[p.state] + ' ' + labelOf(p.id, p.project, 0),
        no: p.no > 0 ? '#' + p.no : '',
        tail: tail.join(' '),
        session: p.id, pinned: true,
        tip: text(p.frozen ? 'inboxOpenTip' : 'bubbleJumpTip')
      }]);
    }
    for (const r of shownLive) {
      const tail = [r.state === 'working' ? describeTool(r.detail, text) : text('bubble_' + r.state)];
      // 在等你的：满一分钟起显示「等了多久」。
      if (r.state === 'waiting') {
        const waited = waitedText(r.since, now, text);
        if (waited) tail.push('· ' + waited);
      }
      // 出错时挂上工具名（哪个工具炸的）；思考时那个工具已经跑完了，再挂名字反而让人误会。
      if (r.detail && r.state === 'error') tail.push('· ' + r.detail);
      stack.push([r.id || '__one__', {
        cls: 'agent-bubble', tone: r.state,
        name: ICON[r.state] + (r.id ? ' ' + labelOf(r.id, r.project, 0) : ''),
        no: r.id && r.no > 0 ? '#' + r.no : '',
        tail: tail.join(' '),
        session: r.id, pinned: false, tip: r.id ? text('bubbleJumpTip') : ''
      }]);
    }

    const want = new Map<string, Spec>();
    if (more > 0) want.set('__more__', { cls: 'agent-bubble more', tone: '', name: '', no: '', tail: text('bubble_more', { n: more }), session: '', tip: '', pinned: false });
    for (let i = stack.length - 1; i >= 0; i--) want.set(stack[i][0], stack[i][1]);

    for (const [key, el] of els) {
      if (!want.has(key)) { el.remove(); els.delete(key); }
    }
    for (const [key, w] of want) {
      let el = els.get(key);
      if (!el) {
        el = document.createElement('div');
        for (const part of ['b-name', 'b-no', 'b-tail']) el.appendChild(document.createElement('span')).className = part;
        els.set(key, el);
      }
      if (el.className !== w.cls) el.className = w.cls;
      if (w.tone) el.dataset.tone = w.tone; else delete el.dataset.tone;
      const [nameEl, noEl, tailEl] = el.children as unknown as [HTMLElement, HTMLElement, HTMLElement];
      if (nameEl.textContent !== w.name) nameEl.textContent = w.name;
      if (noEl.textContent !== w.no) noEl.textContent = w.no;
      if (tailEl.textContent !== w.tail) tailEl.textContent = w.tail;
      // 会话 id 挂在元素上：pet.ts 用事件委托接点击（「带路」）。
      if (w.session) el.dataset.session = w.session; else delete el.dataset.session;
      // 驻留的那条：pet.ts 跳成功之后要顺手把它结掉。
      if (w.pinned) el.dataset.pinned = '1'; else delete el.dataset.pinned;
      if (w.tip) el.title = w.tip; else el.removeAttribute('title');
      host.appendChild(el);        // 已存在的会被挪到队尾 → 顺序跟着「新旧」走
    }
    host.classList.toggle('show', want.size > 0);

    // 下一个该消失的时刻：到了点自己再画一遍（后端不会再广播的）。
    let next = Infinity;
    for (const r of live) {
      if (r.at) next = Math.min(next, r.at + TTL[r.state] - now + 30);
    }
    if (next !== Infinity) timer = setTimeout(render, Math.max(30, Math.min(next, 200000)));
    // 有会话在等人（驻留的也算）：每分钟重画一次，让「等了 N 分钟」自己往前走。
    if (pinned.some(p => p.state === 'waiting') || live.some(r => r.state === 'waiting' && r.since)) {
      clearTimeout(timer);
      timer = setTimeout(render, 60000);
    }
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
    /** 收件箱变了（后端 `agent:inbox` 广播，或启动时拉的那一次）：驻留行重画。 */
    setInbox(data: Inbox | null | undefined) {
      inbox = { data: (data || {}) as Inbox, at: Date.now() };
      render();
    },
    /** 语言换了：拿上一次的 payload 重画（文字从宿主传进来的 getText 现取）。 */
    setLang(lang: string) {
      if (last) last.lang = String(lang || '');
      render();
    },
    /**
     * 用户刚「跳过去」了这个会话：先别再画它的瞬时气泡，直到它下一次真的有新动静。
     * 会话此刻不在表里（已经关了）就不用压 —— 本来就没有行可画。
     */
    mute(id: string) {
      const key = String(id || '');
      if (!key) return;
      const list = last && Array.isArray(last.payload.sessionList) ? last.payload.sessionList : [];
      const row = list.find(r => r && String(r.sessionId) === key);
      if (!row) return;
      muted.set(key, Number(row.seq) || 0);
      render();
    },
    /** 全清（卸载 hook / 关掉功能时用）。 */
    clear() { last = null; inbox = null; muted.clear(); render(); },
    /** 现在画了几个气泡（自测用）。 */
    count() { return els.size; }
  };
}

// 给 pet.ts 用：把工具名换成「在干什么」的分类，好让猫的敲键节奏跟着变
// （写代码敲得快、跑命令敲得慢还带一下回车）。
// —— activityOf 本身就是导出，不再往 window 上挂。
