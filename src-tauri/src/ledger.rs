//! 账本：会话元数据落盘（`<data_dir>/agent-ledger.json`）。
//!
//! 小叽答应过「只存元数据」：这里记的是**一个会话发生过什么**，
//! 不是**它说了什么**。清单（多一项都不行）：
//!
//! | 字段 | 是什么 |
//! |---|---|
//! | `id` | 会话 id |
//! | `source` / `project` | 哪个客户端 / 哪个项目（工作目录的最后一段） |
//! | `no` | 用户看得见的序号（`#1`、`#2`…），气泡和设置页收件箱共用 |
//! | `startedAt` / `endedAt` | 第一次见到这个会话 / 它什么时候结束的（毫秒） |
//! | `lastState` | 最后一次有动静时的状态 |
//! | `prompts` / `tools` / `errors` | 你说了几句 / 它调了几次工具 / 报了几次错 |
//! | `toolsUsed` | 工具名直方图（最多 16 个名字） |
//! | `waitedMs` | 累计等了你多久 |
//! | `resolved` | 你说「结掉了」时记 `{ at, how }` |
//!
//! **不存**：prompt 原文、代码、工具入参 / 输出、窗口标题、完整路径、属主 PID。
//! 这里压根没有能存那些东西的字段 —— 承诺不是靠「记得别写」守的，
//! 是靠「结构里没有」。
//!
//! 保留：30 天或 500 条，先到先清。`clear()` 一键清空。
//!
//! ⚠️ 锁顺序：谁同时拿着 hub 和账本的锁，都是 **hub → 账本**（见
//!    `AgentHub::record` / `tick`）。反过来就是死锁。

use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// 账本文件名（放在 `config::data_dir` 里）。
pub const LEDGER_FILE: &str = "agent-ledger.json";

/// 文件格式版本。读的时候不挑版本（逐条解析，认得多少算多少）。
const VERSION: u32 = 1;

/// 最多留几条。
pub const MAX_ENTRIES: usize = 500;

/// 最多留多久（30 天，毫秒）。
pub const KEEP_MS: u64 = 30 * 24 * 60 * 60 * 1000;

/// `toolsUsed` 最多记几个不同的工具名。
const MAX_TOOL_NAMES: usize = 16;

/// 名字类字段的长度上限（字符）。
const NAME_MAX: usize = 32;
const ID_MAX: usize = 128;
const PROJECT_MAX: usize = 40;

/// 脏了以后最多多久落一次盘。
const FLUSH_EVERY: Duration = Duration::from_secs(5);

/// 有会话正在等人、但没有别的改动时，多久把 `waited_ms` 往文件里跟一次。
const HEARTBEAT_EVERY: Duration = Duration::from_secs(30);

/// 账本里认得的状态名（跟 `AgentState` 的小写序列化名一一对应）。
const STATES: [&str; 6] = ["idle", "working", "thinking", "waiting", "error", "done"];

/// 「结掉了」：什么时候、怎么结的。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Resolved {
    /// 毫秒时间戳。
    pub at: u64,
    /// 机器可读的代号（见 [`RESOLUTIONS`]：`handled` / `seen` / `jumped`）。
    pub how: String,
}

/// 账本里的一条会话。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LedgerEntry {
    pub id: String,
    pub source: String,
    pub project: String,
    /// 用户看得见的序号（`#1`、`#2`…）。
    ///
    /// 第一次见到这个会话时发号，写进文件、重启不变 —— 气泡上和设置页收件箱里
    /// 是同一个号，靠它对号入座。条目「结掉」之后这个号空出来给新会话用。
    pub no: Option<u32>,
    pub started_at: u64,
    pub ended_at: Option<u64>,
    pub last_state: String,
    pub prompts: u64,
    pub tools: u64,
    pub errors: u64,
    pub waited_ms: u64,
    pub tools_used: BTreeMap<String, u64>,
    pub resolved: Option<Resolved>,
}

impl LedgerEntry {
    fn new(id: &str, source: &str, project: &str, at: u64) -> Self {
        Self {
            id: clean_text(id, ID_MAX),
            source: clean_text(source, NAME_MAX),
            project: clean_text(project, PROJECT_MAX),
            no: None,
            started_at: at,
            ended_at: None,
            last_state: "idle".to_string(),
            prompts: 0,
            tools: 0,
            errors: 0,
            waited_ms: 0,
            tools_used: BTreeMap::new(),
            resolved: None,
        }
    }
}

/// 收件箱里的一条。
///
/// **不另存**：它是从账本条目推导出来的（`lastState` + `endedAt` + `resolved`），
/// 所以清空账本就等于清空收件箱，账本里也用不着为它多一个字段。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InboxItem {
    pub id: String,
    pub source: String,
    pub project: String,
    /// 序号（气泡和设置页里是同一个 `#N`）。
    pub no: Option<u32>,
    /// `waiting`（在等你）/ `done`（做完了，等你验收）。
    pub last_state: String,
    /// 累计等了你多久（正在走的等待已经折进来）。
    pub waited_ms: u64,
    pub started_at: u64,
    pub ended_at: Option<u64>,
    /// 会话还活着（没收到 `SessionEnd`、属主进程没消失）—— 可以「跳过去」。
    pub live: bool,
}

/// 收件箱：「还需要你」的那几件事。
///
/// 三摞，对应汇总句里的三段：
///   - `needs_you`：它**还在**等你（属主进程活着）—— 跳过去就能处理；
///   - `waiting`：它关了 / 没了的时候还在等你 —— 没法跳，只能你说一句话；
///   - `to_review`：做完了，等你验收 —— 切到它的窗口看一眼就算「看过」。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Inbox {
    pub needs_you: Vec<InboxItem>,
    pub waiting: Vec<InboxItem>,
    pub to_review: Vec<InboxItem>,
    /// 单条最长等待（毫秒）—— 汇总句里「等了 8 小时 16 分」取的就是它。
    pub longest_wait_ms: u64,
    /// 三摞加起来。
    pub total: usize,
}

/// 「结掉了」的代号白名单（`Resolved::how` 只认这几个）。
///
/// `handled` = 用户在设置页说「结掉」（他已经在别处处理了）；
/// `seen` = 「待验收」的条目，用户把它的窗口切到前台了（自动记）；
/// `jumped` = 驻留气泡被点了一下、真的跳过去了（前端记）。
pub const RESOLUTIONS: [&str; 3] = ["handled", "seen", "jumped"];

/// 一条 hook 事件对账本的影响（由 `AgentHub::record` 组装好送过来）。
pub struct Observation<'a> {
    /// 会话 id。
    pub id: &'a str,
    /// hook 事件名（`UserPromptSubmit` / `PreToolUse` / …）。
    pub event: &'a str,
    /// 这次事件映射出来的状态（小写名）。
    pub state: &'a str,
    /// `PreToolUse` 的工具名；别的事件是空串。
    pub tool: &'a str,
    pub source: &'a str,
    pub project: &'a str,
    /// 这个会话是不是就此结束了（`SessionEnd`）。
    pub ended: bool,
}

/// 一条会话在内存里的样子：落盘的那份 + 正在走的等待。
struct Slot {
    entry: LedgerEntry,
    /// 正在走的这一段等待从什么时候开始（单调时钟）；不在等就是 `None`。
    ///
    /// ⚠️ 落盘的 `waited_ms` 是**已经走完**的等待；正在走的这段在
    ///    `list_at` / `flush` 时才折进去。进程重启后它停在折进去的那一刻 ——
    ///    重启后我们不知道属主进程还在不在（PID 不存），所以不再接着走。
    waiting_since: Option<Instant>,
}

struct Inner {
    /// 新的在前（按 `started_at` 降序）。
    slots: Vec<Slot>,
    /// 有改动还没落盘。
    dirty: bool,
    /// 上一次落盘（单调时钟）。
    last_flush: Option<Instant>,
    /// 落盘路径；`None` = 不落盘（测试用）。
    path: Option<PathBuf>,
}

/// 账本。
pub struct Ledger {
    inner: Mutex<Inner>,
}

impl Ledger {
    /// 打开（没有就新建）账本。
    ///
    /// 整份读不出来时把坏文件改名留底、从空账本开始 —— 不删用户的文件，
    /// 也不因为它读不出来就永远不再记账。
    pub fn open(path: PathBuf) -> Self {
        let mut inner = Inner {
            slots: Vec::new(),
            dirty: false,
            last_flush: None,
            path: Some(path),
        };
        if let Some(path) = inner.path.clone() {
            inner.load(&path);
        }
        inner.prune(now_ms());
        Self {
            inner: Mutex::new(inner),
        }
    }

    /// 不落盘的空账本（单测用）。
    pub fn detached() -> Self {
        Self {
            inner: Mutex::new(Inner {
                slots: Vec::new(),
                dirty: false,
                last_flush: None,
                path: None,
            }),
        }
    }

    /// 记一条 hook 事件。
    pub fn observe(&self, ev: Observation<'_>, now: Instant, at: u64) {
        let mut inner = self.lock();
        let idx = match inner.slots.iter().position(|s| s.entry.id == ev.id) {
            Some(i) => i,
            None => {
                inner.slots.insert(
                    0,
                    Slot {
                        entry: LedgerEntry::new(ev.id, ev.source, ev.project, at),
                        waiting_since: None,
                    },
                );
                0
            }
        };
        let slot = &mut inner.slots[idx];
        {
            let e = &mut slot.entry;
            // 这次没带来源 / 项目名就沿用上次的（会话不会半路换目录）。
            if !ev.source.is_empty() {
                e.source = clean_text(ev.source, NAME_MAX);
            }
            if !ev.project.is_empty() {
                e.project = clean_text(ev.project, PROJECT_MAX);
            }
            match ev.event {
                "UserPromptSubmit" => e.prompts = e.prompts.saturating_add(1),
                "PreToolUse" => {
                    e.tools = e.tools.saturating_add(1);
                    bump_tool(e, ev.tool);
                }
                "PostToolUseFailure" => e.errors = e.errors.saturating_add(1),
                _ => {}
            }
        }
        if ev.ended {
            // SessionEnd：冻结等待、记下结束时刻，**不改** `last_state` ——
            // 「它关了的时候还在等你」这件事得留着（收件箱靠它）。
            settle_wait(slot, now);
            slot.entry.ended_at = Some(at);
        } else {
            slot.entry.last_state = clean_state(ev.state);
            // 又有新动静了：之前「结掉」的那一下作废（它又需要你了）。
            slot.entry.resolved = None;
            if ev.state == "waiting" {
                // 已经在等的时候又来一条 waiting（同一个确认框又提醒了一遍）不重置。
                if slot.waiting_since.is_none() {
                    slot.waiting_since = Some(now);
                }
            } else {
                settle_wait(slot, now);
            }
        }
        inner.dirty = true;
        // 还没结掉的条目得有一个没人占用的号 —— 新建的、复活的都在这儿发号。
        if inner.slots[idx].entry.resolved.is_none() {
            inner.ensure_no(idx);
        }
    }

    /// 会话被收成 idle（`AgentHub::tick`：属主进程没了 / 太久没动静 / done 回落）。
    ///
    /// 只冻结时钟：`last_state` 留着最后那次有动静的状态。
    /// `ended` = 属主进程没了 —— 那才算「这个会话结束了」。
    pub fn freeze(&self, id: &str, ended: bool, now: Instant, at: u64) {
        let mut inner = self.lock();
        let Some(slot) = inner.slots.iter_mut().find(|s| s.entry.id == id) else {
            return;
        };
        let was_waiting = slot.waiting_since.is_some();
        settle_wait(slot, now);
        let mut changed = was_waiting;
        if ended && slot.entry.ended_at.is_none() {
            slot.entry.ended_at = Some(at);
            changed = true;
        }
        if changed {
            inner.dirty = true;
        }
    }

    /// 当前账本（新的在前）。正在走的等待已经折进 `waited_ms`。
    pub fn list(&self) -> Vec<LedgerEntry> {
        self.list_at(Instant::now())
    }

    /// 收件箱：账本里「还没结掉」的条目。正在走的等待已经折进 `waited_ms`。
    pub fn inbox(&self) -> Inbox {
        self.inbox_at(Instant::now())
    }

    pub(crate) fn inbox_at(&self, now: Instant) -> Inbox {
        let mut inbox = Inbox::default();
        for slot in self.lock().slots.iter() {
            let e = &slot.entry;
            if e.resolved.is_some() {
                continue;
            }
            // 正在走的等待只有还没结束的条目才有（结束 / 冻结时已经折进去了）。
            let item = InboxItem {
                id: e.id.clone(),
                source: e.source.clone(),
                project: e.project.clone(),
                no: e.no,
                last_state: e.last_state.clone(),
                waited_ms: folded(e, slot.waiting_since, now).waited_ms,
                started_at: e.started_at,
                ended_at: e.ended_at,
                live: e.ended_at.is_none(),
            };
            match e.last_state.as_str() {
                "waiting" => {
                    inbox.longest_wait_ms = inbox.longest_wait_ms.max(item.waited_ms);
                    if item.live {
                        inbox.needs_you.push(item);
                    } else {
                        inbox.waiting.push(item);
                    }
                }
                "done" => inbox.to_review.push(item),
                // working / thinking / error / idle：不需要你，压根不进收件箱。
                _ => {}
            }
        }
        // 每一摞里等得最久的排最前（其次是最近才开的）。
        for list in [
            &mut inbox.needs_you,
            &mut inbox.waiting,
            &mut inbox.to_review,
        ] {
            list.sort_by(|a, b| {
                b.waited_ms
                    .cmp(&a.waited_ms)
                    .then(b.started_at.cmp(&a.started_at))
            });
        }
        inbox.total = inbox.needs_you.len() + inbox.waiting.len() + inbox.to_review.len();
        inbox
    }

    /// 收件箱的**内容**签名（不含等待时长 —— 那个每秒都在变）。
    ///
    /// 1 秒一次的 tick 线程拿它跟上次比：变了才广播 `agent:inbox`。
    pub fn inbox_key(&self) -> String {
        let inbox = self.inbox();
        let mut key = format!(
            "{}/{}/{}|",
            inbox.needs_you.len(),
            inbox.waiting.len(),
            inbox.to_review.len()
        );
        for item in inbox
            .needs_you
            .iter()
            .chain(inbox.waiting.iter())
            .chain(inbox.to_review.iter())
        {
            key.push_str(&item.id);
            key.push(':');
            key.push_str(&item.last_state);
            if let Some(no) = item.no {
                key.push('#');
                key.push_str(&no.to_string());
            }
            key.push(if item.live { '+' } else { '-' });
            key.push(';');
        }
        key
    }

    /// 这个会话的序号（气泡上的 `#N` 和设置页收件箱里的是同一个）。
    pub fn number_of(&self, id: &str) -> Option<u32> {
        self.lock()
            .slots
            .iter()
            .find(|s| s.entry.id == id)
            .and_then(|s| s.entry.no)
    }

    /// 还没结掉的「待验收」条目 id（tick 线程拿去跟前台窗口比对）。
    pub fn to_review_ids(&self) -> Vec<String> {
        self.lock()
            .slots
            .iter()
            .filter(|s| s.entry.resolved.is_none() && s.entry.last_state == "done")
            .map(|s| s.entry.id.clone())
            .collect()
    }

    /// 用户说「结掉了」。`how` 只认白名单里的代号（[`RESOLUTIONS`]）。
    ///
    /// 返回 `false` = 没这条 / 代号不认识 / 本来就结掉了。
    pub fn resolve(&self, id: &str, how: &str, at: u64) -> bool {
        if !RESOLUTIONS.contains(&how) {
            return false;
        }
        let mut inner = self.lock();
        let Some(slot) = inner.slots.iter_mut().find(|s| s.entry.id == id) else {
            return false;
        };
        if slot.entry.resolved.is_some() {
            return false;
        }
        slot.entry.resolved = Some(Resolved {
            at,
            how: how.to_string(),
        });
        inner.dirty = true;
        true
    }

    pub(crate) fn list_at(&self, now: Instant) -> Vec<LedgerEntry> {
        self.lock()
            .slots
            .iter()
            .map(|s| folded(&s.entry, s.waiting_since, now))
            .collect()
    }

    /// 一键清空，并且**立刻**落盘（清完文件里就该是空数组）。
    pub fn clear(&self) {
        let mut inner = self.lock();
        inner.slots.clear();
        inner.dirty = true;
        inner.flush(now_ms(), Instant::now());
    }

    /// 脏了就落盘。
    pub fn flush(&self) {
        let mut inner = self.lock();
        inner.flush(now_ms(), Instant::now());
    }

    /// 1 秒一次的 tick 线程调它：
    /// - 有改动：距上次落盘满 5 秒就写；
    /// - 没有别的改动、但有会话正在等人：每 30 秒写一次 —— 文件里的 `waited_ms`
    ///   得跟着走（重启后从那儿接着算），否则一次长等待只在开头留个零头。
    pub fn maybe_flush(&self, now: Instant) {
        let mut inner = self.lock();
        let running = inner.slots.iter().any(|s| s.waiting_since.is_some());
        let every = if inner.dirty {
            FLUSH_EVERY
        } else {
            HEARTBEAT_EVERY
        };
        let due = inner
            .last_flush
            .map(|t| now.saturating_duration_since(t) >= every)
            .unwrap_or(true);
        if (inner.dirty || running) && due {
            // 上次落盘的时刻也用传进来的这个 `now` 记 —— 用 `Instant::now()` 的话，
            // 5 秒的节拍就从「写完那一刻」算起，单测里注入的时钟永远追不上。
            inner.flush(now_ms(), now);
        }
    }

    /// 还有改动没落盘（单测用）。
    #[cfg(test)]
    pub(crate) fn is_dirty(&self) -> bool {
        self.lock().dirty
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        // 毒了也要锁：一次 panic 不该让账本从此写不进去。
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Inner {
    /// 读文件。整份读不出来 → 改名留底、从空账本开始。
    fn load(&mut self, path: &Path) {
        let Ok(text) = fs::read_to_string(path) else {
            return; // 没有这个文件：第一次跑。
        };
        let parsed = match serde_json::from_str::<Value>(&text) {
            Ok(Value::Object(map)) => match map.get("entries") {
                Some(Value::Array(items)) => {
                    let mut slots: Vec<Slot> = Vec::new();
                    let mut seen: Vec<String> = Vec::new();
                    for item in items {
                        // 坏一条只丢一条。
                        let Some(entry) = parse_entry(item) else {
                            continue;
                        };
                        // 同一个 id 出现两次：留第一条（文件里靠前的那条）。
                        if seen.iter().any(|id| id == &entry.id) {
                            continue;
                        }
                        seen.push(entry.id.clone());
                        slots.push(Slot {
                            entry,
                            waiting_since: None,
                        });
                    }
                    // 新的在前。
                    slots.sort_by(|a, b| b.entry.started_at.cmp(&a.entry.started_at));
                    self.slots = slots;
                    // 老文件里的条目没有号：按「老的前」补发；撞号的（手改过的文件）也在这儿改掉。
                    let mut renumbered = false;
                    for idx in (0..self.slots.len()).rev() {
                        if self.slots[idx].entry.resolved.is_some() {
                            continue;
                        }
                        let before = self.slots[idx].entry.no;
                        self.ensure_no(idx);
                        renumbered |= self.slots[idx].entry.no != before;
                    }
                    if renumbered {
                        self.dirty = true;
                    }
                    return;
                }
                _ => false,
            },
            _ => false,
        };
        if !parsed {
            let bad = path.with_extension(format!("json.bad-{}", now_ms()));
            let _ = fs::rename(path, &bad);
            self.dirty = true;
        }
    }

    /// 30 天 / 500 条，先到先清。
    fn prune(&mut self, now_ms: u64) {
        let cutoff = now_ms.saturating_sub(KEEP_MS);
        self.slots
            .retain(|s| s.entry.started_at >= cutoff || s.waiting_since.is_some());
        self.slots.truncate(MAX_ENTRIES);
    }

    /// 第 `idx` 条（还没结掉的）得有一个**没被别的未结条目占用**的号；
    /// 没有 / 撞号了就发一个最小的空号。
    ///
    /// 发号只在这几处发生：新建条目、条目复活（结掉之后又有新动静）、
    /// 读进来的旧条目没有号。号跟着条目走（写进文件），所以重启不变。
    fn ensure_no(&mut self, idx: usize) {
        if self.no_is_free(idx, self.slots[idx].entry.no) {
            return;
        }
        let no = self.free_no();
        self.slots[idx].entry.no = Some(no);
    }

    /// 第 `idx` 条手里的这个号，现在有没有被**别的**、还没结掉的条目占着
    /// （没有号 = 不算占着；自己占着自己的号当然不算）。
    ///
    /// ⚠️ 别把 `idx` 自己也数进去 —— 那会让每条已发号的条目每次都被判成「撞号」
    ///    然后重发一个，号就跟着别的条目结掉而乱跳了。
    fn no_is_free(&self, idx: usize, no: Option<u32>) -> bool {
        match no {
            None => false,
            Some(no) => !self
                .slots
                .iter()
                .enumerate()
                .any(|(i, s)| i != idx && s.entry.resolved.is_none() && s.entry.no == Some(no)),
        }
    }

    /// 最小的、还没被未结条目占用的正整数。
    fn free_no(&self) -> u32 {
        let mut used: Vec<u32> = self
            .slots
            .iter()
            .filter(|s| s.entry.resolved.is_none())
            .filter_map(|s| s.entry.no)
            .collect();
        used.sort_unstable();
        used.dedup();
        let mut no = 1u32;
        for n in used {
            if n == no {
                no += 1;
            } else if n > no {
                break;
            }
        }
        no
    }

    /// 写临时文件再 rename —— 账本不能冒「写一半断电」的险。
    fn flush(&mut self, now_ms: u64, now: Instant) {
        self.prune(now_ms);
        self.dirty = false;
        self.last_flush = Some(now);
        let Some(path) = self.path.clone() else {
            return;
        };
        let entries: Vec<LedgerEntry> = self
            .slots
            .iter()
            .map(|s| folded(&s.entry, s.waiting_since, now))
            .collect();
        if let Err(err) = write_file(&path, &entries) {
            // 写失败（目录没建好、文件被别的程序占着）：标脏，下一次 tick 再试。
            self.dirty = true;
            eprintln!("ledger: write failed: {}", err);
        }
    }
}

/// 落盘 / 给前端看的条目：把正在走的等待折进 `waited_ms`（不动原条目）。
fn folded(entry: &LedgerEntry, waiting_since: Option<Instant>, now: Instant) -> LedgerEntry {
    let mut out = entry.clone();
    if let Some(since) = waiting_since {
        let running = now.saturating_duration_since(since).as_millis() as u64;
        out.waited_ms = out.waited_ms.saturating_add(running);
    }
    out
}

/// 这一段等待走完了：折进 `waited_ms`，起点清掉。
fn settle_wait(slot: &mut Slot, now: Instant) {
    if let Some(since) = slot.waiting_since.take() {
        let ran = now.saturating_duration_since(since).as_millis() as u64;
        slot.entry.waited_ms = slot.entry.waited_ms.saturating_add(ran);
    }
}

/// 工具名直方图 +1。超过 16 个名字之后，新名字直接不记（不挤掉老的）。
fn bump_tool(entry: &mut LedgerEntry, tool: &str) {
    let Some(name) = valid_tool_name(tool) else {
        return;
    };
    if let Some(n) = entry.tools_used.get_mut(&name) {
        *n = n.saturating_add(1);
        return;
    }
    if entry.tools_used.len() >= MAX_TOOL_NAMES {
        return;
    }
    entry.tools_used.insert(name, 1);
}

/// 逐字段兜底地解析一条。`id` 认不出来就整条丢掉（没有 id 的条目没法用）。
fn parse_entry(value: &Value) -> Option<LedgerEntry> {
    let obj = value.as_object()?;
    let id = obj.get("id")?.as_str()?;
    let mut entry = LedgerEntry::new(
        id,
        obj.get("source").and_then(Value::as_str).unwrap_or(""),
        obj.get("project").and_then(Value::as_str).unwrap_or(""),
        obj.get("startedAt").and_then(Value::as_u64).unwrap_or(0),
    );
    if entry.id.is_empty() {
        return None;
    }
    entry.ended_at = obj.get("endedAt").and_then(Value::as_u64);
    entry.no = obj
        .get("no")
        .and_then(Value::as_u64)
        .filter(|n| *n >= 1 && *n <= 9999)
        .map(|n| n as u32);
    entry.last_state = clean_state(obj.get("lastState").and_then(Value::as_str).unwrap_or(""));
    entry.prompts = count(obj.get("prompts"));
    entry.tools = count(obj.get("tools"));
    entry.errors = count(obj.get("errors"));
    entry.waited_ms = count(obj.get("waitedMs"));
    if let Some(map) = obj.get("toolsUsed").and_then(Value::as_object) {
        for (name, n) in map {
            if entry.tools_used.len() >= MAX_TOOL_NAMES {
                break;
            }
            let Some(name) = valid_tool_name(name) else {
                continue;
            };
            let n = count(Some(n));
            if n > 0 {
                entry.tools_used.insert(name, n);
            }
        }
    }
    entry.resolved = obj.get("resolved").and_then(Value::as_object).map(|o| Resolved {
        at: o.get("at").and_then(Value::as_u64).unwrap_or(0),
        how: clean_text(o.get("how").and_then(Value::as_str).unwrap_or(""), NAME_MAX),
    });
    Some(entry)
}

/// 计数：只认非负整数；写坏了（字符串 / 负数 / 数组）当 0。
fn count(value: Option<&Value>) -> u64 {
    value.and_then(Value::as_u64).unwrap_or(0)
}

/// 文本：去控制字符，按字符截到 `max`。
fn clean_text(text: &str, max: usize) -> String {
    text.chars().filter(|c| !c.is_control()).take(max).collect()
}

/// 状态名：只认那六个，认不出来当 `idle`。
fn clean_state(state: &str) -> String {
    if STATES.contains(&state) {
        state.to_string()
    } else {
        "idle".to_string()
    }
}

/// 工具名：只有「字母数字、下划线、连字符、点」组成、且不超过 32 个字符的
/// 名字才认（`mcp__server__tool` 这种要留住）。
///
/// ⚠️ 工具名是**别人给的字符串**：带别的字符（空格、换行、反斜杠、中文…）
///    或者太长，一律**整个不记** —— 不做「滤掉坏字符接着用」，那样
///    `Bash\nrm -rf / 读一下 C:\Users\me\secret.txt` 会变成一个看着挺像工具名的
///    东西留在账本里。
fn valid_tool_name(name: &str) -> Option<String> {
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.')
    {
        return None;
    }
    if name.is_empty() || name.len() > NAME_MAX {
        return None;
    }
    Some(name.to_string())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct File {
    version: u32,
    entries: Vec<LedgerEntry>,
}

fn write_file(path: &Path, entries: &[LedgerEntry]) -> io::Result<()> {
    let text = serde_json::to_string_pretty(&File {
        version: VERSION,
        entries: entries.to_vec(),
    })
    .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, text.as_bytes())?;
    // Windows 上 rename 也能盖掉已有文件（MoveFileExW + REPLACE_EXISTING）。
    fs::rename(&tmp, path)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 测试共用的「现在」：第一次调用时取一次墙上时钟，之后一直用它 ——
    /// 同一段测试里前后两次 `now_ms()` 差 1 毫秒，断言就飘了（踩过）。
    fn t0_ms() -> u64 {
        static T0: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
        *T0.get_or_init(now_ms)
    }

    fn tmp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "lt-ledger-test-{}-{}",
            std::process::id(),
            name
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir.join(LEDGER_FILE)
    }

    fn obs<'a>(id: &'a str, event: &'a str, state: &'a str) -> Observation<'a> {
        Observation {
            id,
            event,
            state,
            tool: "",
            source: "claude-code",
            project: "proj",
            ended: event == "SessionEnd",
        }
    }

    fn at(secs: u64) -> Instant {
        Instant::now() + Duration::from_secs(secs)
    }

    #[test]
    fn counts_prompts_tools_and_errors() {
        let led = Ledger::detached();
        let now = at(0);
        led.observe(obs("s", "SessionStart", "idle"), now, t0_ms());
        led.observe(obs("s", "UserPromptSubmit", "working"), now, t0_ms());
        led.observe(obs("s", "UserPromptSubmit", "working"), now, t0_ms());
        let mut tool = obs("s", "PreToolUse", "working");
        tool.tool = "Bash";
        led.observe(tool, now, t0_ms());
        let mut tool = obs("s", "PreToolUse", "working");
        tool.tool = "Read";
        led.observe(tool, now, t0_ms());
        let mut tool = obs("s", "PreToolUse", "working");
        tool.tool = "Bash";
        led.observe(tool, now, t0_ms());
        led.observe(obs("s", "PostToolUseFailure", "error"), now, t0_ms());

        let list = led.list_at(now);
        assert_eq!(list.len(), 1);
        let e = &list[0];
        assert_eq!(e.prompts, 2);
        assert_eq!(e.tools, 3);
        assert_eq!(e.errors, 1);
        assert_eq!(e.tools_used.get("Bash"), Some(&2));
        assert_eq!(e.tools_used.get("Read"), Some(&1));
        assert_eq!(e.last_state, "error");
        assert_eq!(e.started_at, t0_ms());
        assert_eq!(e.source, "claude-code");
        assert_eq!(e.project, "proj");
    }

    #[test]
    fn tools_used_keeps_at_most_sixteen_names() {
        let led = Ledger::detached();
        let now = at(0);
        for i in 0..20 {
            let name = format!("Tool{}", i);
            let mut o = obs("s", "PreToolUse", "working");
            o.tool = &name;
            led.observe(o, now, t0_ms());
        }
        let list = led.list_at(now);
        assert_eq!(list[0].tools, 20, "调了 20 次就是 20 次");
        assert_eq!(list[0].tools_used.len(), 16);
        // 老的没被挤掉。
        assert_eq!(list[0].tools_used.get("Tool0"), Some(&1));
        assert_eq!(list[0].tools_used.get("Tool19"), None);
    }

    #[test]
    fn a_tool_name_cannot_smuggle_text_into_the_ledger() {
        let led = Ledger::detached();
        let now = at(0);
        let mut o = obs("s", "PreToolUse", "working");
        o.tool = "Bash\nrm -rf /  读一下 C:\\Users\\me\\secret.txt";
        led.observe(o, now, t0_ms());
        let list = led.list_at(now);
        assert_eq!(list[0].tools, 1, "调了就是调了");
        assert!(
            list[0].tools_used.is_empty(),
            "名字里混了别的东西：整个不记，不是滤一滤接着用"
        );
        let mut o = obs("s", "PreToolUse", "working");
        o.tool = "读文件";
        led.observe(o, now, t0_ms());
        assert!(led.list_at(now)[0].tools_used.is_empty());
        let mut o = obs("s", "PreToolUse", "working");
        o.tool = "mcp__server__tool";
        led.observe(o, now, t0_ms());
        let list = led.list_at(now);
        assert_eq!(list[0].tools, 3);
        assert_eq!(
            list[0].tools_used.keys().collect::<Vec<_>>(),
            vec!["mcp__server__tool"]
        );
    }

    #[test]
    fn waiting_time_adds_up_across_waits() {
        let led = Ledger::detached();
        let t0 = at(0);
        led.observe(obs("s", "UserPromptSubmit", "working"), t0, t0_ms());
        led.observe(obs("s", "Notification", "waiting"), t0, t0_ms());
        // 同一个确认框又提醒了一遍：不重置起点。
        led.observe(obs("s", "Notification", "waiting"), at(60), t0_ms());
        led.observe(obs("s", "PreToolUse", "working"), at(90), t0_ms());
        assert_eq!(led.list_at(at(90))[0].waited_ms, 90_000);
        // 第二段等到一半：list 里要能看见正在走的那段。
        led.observe(obs("s", "Notification", "waiting"), at(100), t0_ms());
        assert_eq!(led.list_at(at(130))[0].waited_ms, 120_000);
        // tick 把它收成 idle（属主进程没了）：冻结，不再走。
        led.freeze("s", true, at(130), t0_ms() + 130_000);
        assert_eq!(led.list_at(at(999))[0].waited_ms, 120_000);
        let e = &led.list_at(at(999))[0];
        assert_eq!(e.ended_at, Some(t0_ms() + 130_000));
        assert_eq!(e.last_state, "waiting", "冻结不改 last_state");
    }

    #[test]
    fn session_end_freezes_without_changing_the_last_state() {
        let led = Ledger::detached();
        led.observe(obs("s", "Notification", "waiting"), at(0), t0_ms());
        led.observe(obs("s", "SessionEnd", "idle"), at(30), t0_ms() + 30_000);
        let e = &led.list_at(at(500))[0];
        assert_eq!(e.last_state, "waiting");
        assert_eq!(e.waited_ms, 30_000);
        assert_eq!(e.ended_at, Some(t0_ms() + 30_000));
        assert!(e.resolved.is_none());
    }

    #[test]
    fn freeze_does_not_touch_sessions_that_were_never_waiting() {
        let led = Ledger::detached();
        led.observe(obs("s", "PreToolUse", "working"), at(0), t0_ms());
        led.freeze("s", true, at(10), t0_ms() + 10_000);
        let e = &led.list_at(at(10))[0];
        assert_eq!(e.waited_ms, 0);
        assert_eq!(e.last_state, "working");
        assert_eq!(e.ended_at, Some(t0_ms() + 10_000));
        // 没见过这个会话：什么都不做。
        led.freeze("nobody", true, at(10), t0_ms());
        assert_eq!(led.list_at(at(10)).len(), 1);
    }

    #[test]
    fn one_bad_entry_does_not_take_the_others_down() {
        let path = tmp("bad-entry");
        fs::write(
            &path,
            r#"{"version":1,"entries":[
                {"id":"good","source":"claude-code","project":"p","startedAt":__T__,
                 "endedAt":null,"lastState":"done","prompts":3,"tools":7,"errors":1,
                 "waitedMs":1200,"toolsUsed":{"Bash":7},"resolved":null},
                {"id":"bad-types","startedAt":__T__,"prompts":"three","tools":-4,
                 "lastState":"flying","toolsUsed":{"Bash":"many","Read":2},"resolved":"yes"},
                {"source":"no id at all","startedAt":__T__},
                "not even an object"
            ]}"#
                .replace("__T__", &t0_ms().to_string()),
        )
        .unwrap();
        let led = Ledger::open(path);
        let list = led.list();
        // 认不出 id 的两条（没 id、压根不是对象）丢了；
        // 字段类型坏的那条留着 —— 坏字段只坏它自己。
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].id, "good");
        assert_eq!(list[0].prompts, 3);
        assert_eq!(list[0].tools_used.get("Bash"), Some(&7));
        assert_eq!(list[1].id, "bad-types");
        assert_eq!(list[1].prompts, 0);
        assert_eq!(list[1].tools, 0);
        assert_eq!(list[1].last_state, "idle");

        // 单独喂那条坏类型的：字段坏了只坏那个字段，条目还在。
        let path = tmp("bad-fields");
        fs::write(
            &path,
            r#"{"entries":[{"id":"x","startedAt":__T__,"prompts":"three","tools":-4,"lastState":"flying",
                "toolsUsed":{"Bash":"many","Read":2},"resolved":"yes"}]}"#
                .replace("__T__", &t0_ms().to_string()),
        )
        .unwrap();
        let list = Ledger::open(path).list();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].prompts, 0);
        assert_eq!(list[0].tools, 0);
        assert_eq!(list[0].last_state, "idle");
        assert_eq!(list[0].tools_used.len(), 1);
        assert_eq!(list[0].tools_used.get("Read"), Some(&2));
        assert!(list[0].resolved.is_none());
    }

    #[test]
    fn a_file_that_is_not_a_ledger_is_kept_aside_and_we_start_empty() {
        let path = tmp("garbage");
        fs::write(&path, "这不是 JSON").unwrap();
        let led = Ledger::open(path.clone());
        assert!(led.list().is_empty());
        let kept: Vec<_> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| n.contains(".bad-"))
            .collect();
        assert_eq!(kept.len(), 1, "坏文件要留底，不能删");
        // 从空账本开始之后照样能落盘。
        led.observe(obs("s", "UserPromptSubmit", "working"), at(0), t0_ms());
        led.flush();
        let text = fs::read_to_string(&path).unwrap();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["entries"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn keeps_thirty_days_and_five_hundred_entries() {
        let now = now_ms();
        let path = tmp("retain");
        let mut items = Vec::new();
        for i in 0..300u64 {
            items.push(format!(r#"{{"id":"old{}","startedAt":{}}}"#, i, now - KEEP_MS - 1000 - i));
        }
        for i in 0..300u64 {
            items.push(format!(r#"{{"id":"new{}","startedAt":{}}}"#, i, now - i));
        }
        fs::write(
            &path,
            format!(r#"{{"version":1,"entries":[{}]}}"#, items.join(",")),
        )
        .unwrap();
        let led = Ledger::open(path);
        let list = led.list();
        assert_eq!(list.len(), 300, "超过 30 天的全清掉");
        assert!(list.iter().all(|e| e.id.starts_with("new")));

        // 600 条都在 30 天内：只留最新的 500 条。
        let path = tmp("cap");
        let mut items = Vec::new();
        for i in 0..600u64 {
            items.push(format!(r#"{{"id":"e{}","startedAt":{}}}"#, i, now - 600_000 + i));
        }
        fs::write(
            &path,
            format!(r#"{{"version":1,"entries":[{}]}}"#, items.join(",")),
        )
        .unwrap();
        let led = Ledger::open(path);
        let list = led.list();
        assert_eq!(list.len(), 500);
        assert_eq!(list[0].id, "e599", "新的在前");
        assert_eq!(list[499].id, "e100");
    }

    #[test]
    fn duplicate_ids_keep_the_first_one() {
        let path = tmp("dupes");
        fs::write(
            &path,
            r#"{"entries":[{"id":"s","startedAt":__T__,"prompts":1},{"id":"s","prompts":9}]}"#
                .replace("__T__", &t0_ms().to_string()),
        )
        .unwrap();
        let list = Ledger::open(path).list();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].prompts, 1);
    }

    #[test]
    fn resolved_survives_a_round_trip() {
        let path = tmp("resolved");
        fs::write(
            &path,
            r#"{"entries":[{"id":"s","startedAt":__T__,"resolved":{"at":9,"how":"handled"}}]}"#
                .replace("__T__", &t0_ms().to_string()),
        )
        .unwrap();
        let led = Ledger::open(path.clone());
        assert_eq!(
            led.list()[0].resolved,
            Some(Resolved {
                at: 9,
                how: "handled".into()
            })
        );
        led.flush();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains(r#""how": "handled""#), "{}", text);
    }

    #[test]
    fn only_the_listed_fields_are_written() {
        let path = tmp("fields");
        let led = Ledger::open(path.clone());
        led.observe(obs("s", "UserPromptSubmit", "working"), at(0), t0_ms());
        led.flush();
        let v: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(v["version"], 1);
        let mut top: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        top.sort_unstable();
        assert_eq!(top, vec!["entries", "version"]);
        let entry = v["entries"][0].as_object().unwrap();
        let mut keys: Vec<&str> = entry.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            vec![
                "endedAt",
                "errors",
                "id",
                "lastState",
                "no",
                "project",
                "prompts",
                "resolved",
                "source",
                "startedAt",
                "tools",
                "toolsUsed",
                "waitedMs",
            ]
        );
        // 临时文件不能留下。
        assert!(!path.with_extension("json.tmp").exists());
    }

    #[test]
    fn flush_happens_at_most_every_five_seconds() {
        let path = tmp("cadence");
        let led = Ledger::open(path);
        led.observe(obs("s", "UserPromptSubmit", "working"), at(0), t0_ms());
        assert!(led.is_dirty());
        let t = Instant::now();
        led.maybe_flush(t);
        assert!(!led.is_dirty(), "第一次：立刻落盘");
        led.observe(obs("s", "UserPromptSubmit", "working"), at(0), t0_ms());
        led.maybe_flush(t + Duration::from_secs(1));
        assert!(led.is_dirty(), "才过 1 秒：先攒着");
        led.maybe_flush(t + Duration::from_secs(5));
        assert!(!led.is_dirty(), "满 5 秒：落盘");
    }

    #[test]
    fn a_running_wait_keeps_the_file_fresh() {
        let path = tmp("heartbeat");
        let led = Ledger::open(path.clone());
        let t = Instant::now();
        led.observe(obs("s", "Notification", "waiting"), t, t0_ms());
        led.maybe_flush(t);
        assert!(!led.is_dirty());
        // 没有别的改动，但有会话正在等：30 秒跟一次盘。
        led.maybe_flush(t + Duration::from_secs(5));
        let v: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(v["entries"][0]["waitedMs"], 0);
        led.maybe_flush(t + Duration::from_secs(30));
        let v: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(v["entries"][0]["waitedMs"], 30000);
        assert_eq!(v["entries"][0]["lastState"], "waiting");
        assert!(v["entries"][0]["endedAt"].is_null());
    }

    #[test]
    fn clear_empties_the_file_right_away() {
        let path = tmp("clear");
        let led = Ledger::open(path.clone());
        led.observe(obs("s", "UserPromptSubmit", "working"), at(0), t0_ms());
        led.flush();
        led.clear();
        assert!(led.list().is_empty());
        let v: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(v["entries"].as_array().unwrap().len(), 0);
    }

    #[test]
    fn inbox_splits_waiting_done_and_frozen() {
        let led = Ledger::detached();
        let t0 = at(0);
        // 还在等你：属主活着。
        led.observe(obs("live", "Notification", "waiting"), t0, t0_ms());
        // 也在等，但等了更久（先等了一段，再接着等）。
        led.observe(obs("long", "Notification", "waiting"), at(1), t0_ms());
        led.observe(obs("long", "PreToolUse", "working"), at(31), t0_ms());
        led.observe(obs("long", "Notification", "waiting"), at(31), t0_ms());
        // 做完等验收。
        led.observe(obs("done", "Stop", "done"), t0, t0_ms());
        // 关了的时候还在等你。
        led.observe(obs("gone", "Notification", "waiting"), t0, t0_ms());
        led.observe(obs("gone", "SessionEnd", "idle"), at(10), t0_ms() + 10_000);
        // 只是在忙 / 闲着：不进收件箱。
        led.observe(obs("busy", "PreToolUse", "working"), t0, t0_ms());
        led.observe(obs("idle", "SessionStart", "idle"), t0, t0_ms());

        let inbox = led.inbox_at(at(61));
        assert_eq!(inbox.total, 4);
        fn names(v: &[InboxItem]) -> Vec<&str> {
            v.iter().map(|i| i.id.as_str()).collect()
        }
        assert_eq!(names(&inbox.needs_you), vec!["live", "long"]);
        assert_eq!(names(&inbox.waiting), vec!["gone"]);
        assert_eq!(names(&inbox.to_review), vec!["done"]);
        // 等得最久的排最前；时长把已经走完的那段也算进去了。
        assert_eq!(inbox.needs_you[0].waited_ms, 61_000);
        assert_eq!(inbox.needs_you[1].waited_ms, 30_000 + 30_000);
        assert!(inbox.needs_you.iter().all(|i| i.live));
        assert!(!inbox.waiting[0].live);
        assert_eq!(inbox.waiting[0].waited_ms, 10_000, "冻结之后不再走");
        assert!(inbox.to_review[0].live);
        // 汇总句里「等了 …」取单条最长。
        assert_eq!(inbox.longest_wait_ms, 61_000);
        // 账本本身一个字都没多。
        assert_eq!(led.list_at(at(61)).len(), 6);
    }

    #[test]
    fn resolving_takes_an_item_out_of_the_inbox() {
        let led = Ledger::detached();
        led.observe(obs("s", "Notification", "waiting"), at(0), t0_ms());
        led.observe(obs("d", "Stop", "done"), at(0), t0_ms());
        assert_eq!(led.to_review_ids(), vec!["d".to_string()]);
        assert!(led.resolve("s", "handled", t0_ms()));
        assert!(led.resolve("d", "seen", t0_ms()));
        assert!(led.inbox_at(at(5)).total == 0, "结掉的条目从收件箱消失");
        // 账本里还留着（结掉了不等于删了）。
        let list = led.list_at(at(5));
        assert_eq!(list.len(), 2);
        assert_eq!(
            list.iter().find(|e| e.id == "s").unwrap().resolved,
            Some(Resolved {
                at: t0_ms(),
                how: "handled".into()
            })
        );
        // 已经结过 / 没这条 / 代号不认识：都算没做成。
        assert!(!led.resolve("s", "seen", t0_ms()));
        assert!(!led.resolve("nobody", "handled", t0_ms()));
        assert!(!led.resolve("d", "rm -rf", t0_ms()));
    }

    #[test]
    fn jumping_there_resolves_the_item() {
        let led = Ledger::detached();
        led.observe(obs("s", "Notification", "waiting"), at(0), t0_ms());
        assert_eq!(led.inbox_at(at(5)).needs_you.len(), 1);
        // 点驻留气泡、真的跳过去了：结掉，条目从收件箱消失，账本里留着「怎么结的」。
        assert!(led.resolve("s", "jumped", t0_ms()));
        assert_eq!(led.inbox_at(at(5)).total, 0);
        let list = led.list_at(at(5));
        assert_eq!(list[0].resolved.as_ref().unwrap().how, "jumped");
    }

    #[test]
    fn new_activity_revives_a_resolved_item() {
        let led = Ledger::detached();
        led.observe(obs("s", "Stop", "done"), at(0), t0_ms());
        assert!(led.resolve("s", "seen", t0_ms()));
        assert_eq!(led.inbox_at(at(1)).total, 0);
        // 它又接了活、又在等你了：那句「结掉了」作废。
        led.observe(obs("s", "Notification", "waiting"), at(2), t0_ms());
        let inbox = led.inbox_at(at(3));
        assert_eq!(inbox.total, 1);
        assert_eq!(inbox.needs_you[0].id, "s");
        // SessionEnd 不会再把它「复活」（结束不是新动静）。
        led.resolve("s", "handled", t0_ms());
        led.observe(obs("s", "SessionEnd", "idle"), at(4), t0_ms());
        assert_eq!(led.inbox_at(at(5)).total, 0);
    }

    #[test]
    fn inbox_key_ignores_the_running_clock() {
        let led = Ledger::detached();
        led.observe(obs("s", "Notification", "waiting"), at(0), t0_ms());
        let first = led.inbox_key();
        // 等待时长每秒都在变，但内容没变 —— 不该每秒都广播一次。
        assert_eq!(first, led.inbox_key());
        assert_eq!(first, "1/0/0|s:waiting#1+;");
        led.observe(obs("d", "Stop", "done"), at(1), t0_ms());
        assert_eq!(led.inbox_key(), "1/0/1|s:waiting#1+;d:done#2+;");
        // 冻结（属主没了）也是内容变化：live 翻成 frozen。
        led.freeze("s", true, at(2), t0_ms() + 2_000);
        assert_eq!(led.inbox_key(), "0/1/1|s:waiting#1-;d:done#2+;");
    }

    #[test]
    fn a_frozen_but_unfinished_wait_is_not_live() {
        // 属主认不出来时的「太久没动静」：账本冻结时钟，但不写 endedAt。
        // 它照样在「还需要你」里，只是不能带路。
        let led = Ledger::detached();
        led.observe(obs("s", "Notification", "waiting"), at(0), t0_ms());
        led.freeze("s", false, at(60), t0_ms());
        let inbox = led.inbox_at(at(999));
        assert_eq!(inbox.needs_you.len(), 1);
        assert_eq!(inbox.needs_you[0].waited_ms, 60_000);
    }

    #[test]
    fn numbers_stay_put_and_a_resolved_number_is_reused() {
        let path = tmp("numbers");
        let led = Ledger::open(path.clone());
        led.observe(obs("a", "UserPromptSubmit", "working"), at(0), t0_ms());
        led.observe(obs("b", "UserPromptSubmit", "working"), at(0), t0_ms());
        led.observe(obs("c", "UserPromptSubmit", "working"), at(0), t0_ms());
        assert_eq!(led.number_of("a"), Some(1));
        assert_eq!(led.number_of("b"), Some(2));
        assert_eq!(led.number_of("c"), Some(3));
        assert!(led.resolve("b", "handled", t0_ms()));
        led.observe(obs("d", "UserPromptSubmit", "working"), at(0), t0_ms());
        assert_eq!(led.number_of("d"), Some(2), "b 结掉了，2 号空出来");
        led.flush();
        // 重启之后还是这几个号（号跟着条目写进了文件）。
        let again = Ledger::open(path);
        assert_eq!(again.number_of("a"), Some(1));
        assert_eq!(again.number_of("c"), Some(3));
        assert_eq!(again.number_of("d"), Some(2));
        // 收件箱里的条目带着同一个号 —— 气泡和设置页靠它对号入座。
        led.observe(obs("a", "Notification", "waiting"), at(1), t0_ms());
        assert_eq!(led.inbox_at(at(2)).needs_you[0].no, Some(1));
    }

    #[test]
    fn a_revived_item_whose_number_was_taken_gets_a_new_one() {
        let led = Ledger::detached();
        led.observe(obs("a", "UserPromptSubmit", "working"), at(0), t0_ms());
        led.observe(obs("b", "UserPromptSubmit", "working"), at(0), t0_ms());
        assert!(led.resolve("a", "handled", t0_ms()));
        led.observe(obs("c", "UserPromptSubmit", "working"), at(0), t0_ms());
        assert_eq!(led.number_of("c"), Some(1));
        // a 又有新动静了：它复活，但 1 号已经是 c 的 —— 不能两条共用一个号。
        // 它拿的是「最小的空号」：2 号是 b 的，所以是 3；b 和 c 的号都不该动。
        led.observe(obs("a", "UserPromptSubmit", "working"), at(1), t0_ms());
        assert_eq!(led.number_of("c"), Some(1));
        assert_eq!(led.number_of("b"), Some(2));
        assert_eq!(led.number_of("a"), Some(3));
    }

    #[test]
    fn an_entry_keeps_its_number_when_it_speaks_again() {
        // ⚠️ 回归测试：撞号判断要是把「自己」也数进去，
        //    每条已发号的条目每次来事件都会被重发一个新号 —— 号就跟着乱跳了。
        let led = Ledger::detached();
        led.observe(obs("a", "UserPromptSubmit", "working"), at(0), t0_ms());
        led.observe(obs("b", "UserPromptSubmit", "working"), at(0), t0_ms());
        for i in 1..5 {
            led.observe(obs("a", "PreToolUse", "working"), at(i), t0_ms());
            led.observe(obs("b", "Notification", "waiting"), at(i), t0_ms());
        }
        assert_eq!(led.number_of("a"), Some(1));
        assert_eq!(led.number_of("b"), Some(2));
    }

    #[test]
    fn an_old_file_without_numbers_gets_them_on_load() {
        let path = tmp("nonumbers");
        let old = t0_ms() - 60_000;
        fs::write(
            &path,
            r#"{"entries":[{"id":"new","startedAt":__N__},{"id":"old","startedAt":__O__}]}"#
                .replace("__N__", &t0_ms().to_string())
                .replace("__O__", &old.to_string()),
        )
        .unwrap();
        let led = Ledger::open(path.clone());
        assert_eq!(led.number_of("old"), Some(1), "老的先拿小号");
        assert_eq!(led.number_of("new"), Some(2));
        led.flush();
        let text = fs::read_to_string(&path).unwrap();
        assert!(
            text.contains(r#""no": 1"#) && text.contains(r#""no": 2"#),
            "{}",
            text
        );
    }
}
