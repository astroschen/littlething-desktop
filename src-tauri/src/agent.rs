// agent.rs —— B1「AI 编程伴侣」后端
//
// Claude Code 的 hook 会把**同一个可执行文件**再用 `--agent-hook` 启一份，
// 把事件（SessionStart / PreToolUse / …）通过 stdin 的 JSON 送进来。
// 这一份小叽不建窗口、不画猫、不跑 setup，只做一件事：
//
//     stdin 的 JSON  →  127.0.0.1 上的本地 socket  →  正在跑的那只小叽
//
// ⚠️ 为什么 hook 进程必须**静默退出（exit 0）**：
//    Claude Code 会把 hook 的 stderr 显示给用户，非 0 还会中断整轮流程。
//    所以读不到 stdin、连不上 socket、JSON 坏了 —— 一律安静退出，
//    连 stderr 都不写一行。
//
// ⚠️ 为什么只取四个字段：
//    hook 的 stdin 里可能有 prompt、tool_input、tool_response
//    （用户的代码和对话内容）。我们**只取状态**：事件名、会话 id、工具名、
//    通知类型。其余字段既不解析（serde 直接忽略），也不落盘，更不转发。
//
// ⚠️ 为什么状态要按 session_id 分开记账：
//    Claude Code 的每个窗口/标签是一个 session，可能同时有好几个在跑。
//    全局状态 = 最近有动静的那个活跃会话；`sessions` 计数 = 非 idle 的会话数。

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager};

use crate::ledger::{Ledger, Observation, LEDGER_FILE};

/// 应用的 identifier —— 必须跟 `tauri.conf.json` 里的 `identifier` 一致。
///
/// ⚠️ 为什么这里要手写一份：
///    hook 进程是一个**独立的进程**，它没有 `AppHandle`，
///    拿不到 tauri 的路径解析（`app.path().app_data_dir()`）。
///    而 app 侧和 hook 侧必须算出**同一个**目录，
///    否则 hook 永远找不到 `agent-ipc.json`。
///    所以这里照抄 tauri 的规则（`dirs::data_dir()` + identifier）：
///      Windows → %APPDATA%\com.littlething.cat
///      macOS   → ~/Library/Application Support/com.littlething.cat
///      Linux   → ~/.local/share/com.littlething.cat
const APP_IDENTIFIER: &str = "com.littlething.cat";

/// IPC 文件名（放在应用数据目录里）。
const IPC_FILE: &str = "agent-ipc.json";

/// socket 读写超时（秒）。
///
/// ⚠️ 为什么必须有：hook 进程是被 Claude Code 拉起来的，
///    卡住的话会把用户的整轮流程拖住。我们自己 2 秒就撒手。
const IO_TIMEOUT_SECS: u64 = 2;

/// 读 hook 的 stdin 最多等多久（秒）。
///
/// 比 socket 超时宽松些 —— stdin 里可能有整段对话内容，写管道会慢一点。
const STDIN_TIMEOUT_SECS: u64 = 10;

/// `done` 状态多久之后自己回落到 `idle`（秒）。
///
/// 庆祝一下就好，别一直举着牌子。
const DONE_FALLBACK_SECS: u64 = 8;

/// 早就闲下来的会话多久之后从表里清掉（毫秒）。
///
/// 不清的话表会随着「今天开过多少个 Claude Code 窗口」慢慢长大。
const IDLE_PRUNE_MS: u64 = 60 * 60 * 1000;

/// 一次广播最多带几个会话（`session_list` 的上限）。
///
/// 前端最多画 3 个气泡，多的折成一行「还有 N 个」——
/// 再多也没用，还平白让负载变大。
const MAX_SESSION_LIST: usize = 8;

/// 外部来源（MCP）上报的气泡文字最多多少个字符。
///
/// ⚠️ 跟 `mcp.rs` 里的校验是一个数 —— 那边先挡一道，这边再截一道
///    （万一有别的调用方直接调 `record_external`）。
const EXTERNAL_TEXT_MAX: usize = 72;

/// 外部来源指定的 TTL 范围（毫秒）。
///
/// ⚠️ 下限 1 秒：0 的话 `tick` 一跑就过期，等于「报了立刻没了」。
///    上限 30 分钟：再长就该由上报方自己撤（发一次 `idle`），
///    不然一个忘了撤的状态会一直把猫占着。
const EXTERNAL_TTL_MIN_MS: u64 = 1000;
const EXTERNAL_TTL_MAX_MS: u64 = 30 * 60 * 1000;

/// 外部来源的标识最多多少个字符（它会拼进会话 id `mcp:<source>`）。
const EXTERNAL_SOURCE_MAX: usize = 32;

/// 「正在忙」的状态多久没有任何事件，就当作这一轮已经被打断（秒）。
///
/// ⚠️ 为什么必须有超时：Claude Code 在用户按 Esc 打断一轮对话时**不发任何
///    hook 事件**。于是「最后一条是 PostToolUse → thinking」这种记录会一直停在那儿，
///    属主进程又还活着 —— 猫就永远停在「思考中」。
///
/// 各状态给不同的时长（太短会把正常的长任务误判成断了）：
///   - thinking：模型在两次工具调用之间想问题。正常几十秒，难的问题想几分钟也有。
///   - working：一个工具正在跑。挂十几分钟的构建 / 测试是常事。
///   - waiting：挂着权限确认框等你。走开一会儿很正常。
///   - error：工具报错了，模型马上会接着处理；没动静就是断了。
const STALE_THINKING_SECS: u64 = 5 * 60;
const STALE_WORKING_SECS: u64 = 15 * 60;
const STALE_WAITING_SECS: u64 = 30 * 60;
const STALE_ERROR_SECS: u64 = 10 * 60;

/// 各状态的「没动静就算断了」时长（秒）。
fn active_ttl_secs(state: AgentState) -> u64 {
    match state {
        AgentState::Thinking => STALE_THINKING_SECS,
        AgentState::Working => STALE_WORKING_SECS,
        AgentState::Waiting => STALE_WAITING_SECS,
        AgentState::Error => STALE_ERROR_SECS,
        // done 走 `done_since` 那条规则（8 秒）；idle 根本不会被 tick 看到。
        AgentState::Done | AgentState::Idle => DONE_FALLBACK_SECS,
    }
}

/// 找属主进程时要跳过的「中间层」（不含扩展名、小写）。
const SHELL_NAMES: [&str; 15] = [
    "cmd", "powershell", "pwsh", "sh", "bash", "zsh", "dash", "fish", "ksh", "conhost",
    "openconsole", "env", "timeout", "xargs", "login",
];

/// 可能是 Claude Code 本体的进程名（不含扩展名、小写）。
///
/// ⚠️ 为什么只认这几个：认错属主的代价是**把活着的会话误判成死了**
/// （猫在干活时突然什么都不演了）；认不出来的代价只是退回「按状态算的超时」
/// 那条兜底 —— 也就是修之前的行为。所以宁可认不出，也不要乱认。
const OWNER_NAMES: [&str; 8] = [
    "claude",
    "node",
    "nodejs",
    "bun",
    "deno",
    // 别的客户端：Cursor / Antigravity 是 Electron 应用，Copilot 的 hook 由 VS Code 拉起来。
    // 认不出属主也没关系 —— 状态照样有超时兜底（见 `active_ttl_secs`）。
    "cursor",
    "code",
    "antigravity",
];

/// 我们在 settings.json 里的标记 —— 卸载时靠它认出「哪些是自己加的」。
const HOOK_MARK: &str = "--agent-hook";

/// 装 hook 时要写进 settings.json 的 9 个事件。
const HOOK_EVENTS: [&str; 9] = [
    "UserPromptSubmit",
    "PreToolUse",
    "PostToolUse",
    "PostToolUseFailure",
    "Notification",
    "Stop",
    "SubagentStop",
    "SessionStart",
    "SessionEnd",
];

/// 需要写 `"matcher": "*"` 的事件。
///
/// ⚠️ 工具类（PreToolUse / PostToolUse / PostToolUseFailure）的 matcher
///    是「工具名」—— 不写 `*` 就只匹配不到东西，等于没装。
/// ⚠️ Notification 的 matcher 是「通知类型」—— 想收全部通知也得写 `*`。
/// 其它事件（UserPromptSubmit / SessionStart / SessionEnd / SubagentStop）
/// 的 matcher 用不上，**不要写**（Claude Code 自己的配置里也不写）。
const WILDCARD_EVENTS: [&str; 4] = [
    "PreToolUse",
    "PostToolUse",
    "PostToolUseFailure",
    "Notification",
];

/// 数据来源标记（前端可能拿它做区分）。
const SOURCE: &str = "claude-code";

// ==================== 状态 ====================

/// 猫的「正在干嘛」状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentState {
    /// 没事干（回到平时的样子）。
    Idle,
    /// 正在干活（敲键盘）。
    Working,
    /// 在想下一步（冒气泡）。
    Thinking,
    /// 在等你确认（抬头看你）。
    Waiting,
    /// 出错了（炸毛）。
    Error,
    /// 这一轮答完了（摇尾巴）。
    Done,
}

/// hook 事件名 → 状态。
///
/// 规格 `docs/agent-companion.md` 第二节的表。
/// 认不出来的事件返回 `None` —— **一律忽略**，不记账、不广播。
///
/// `kind` 是 `Notification` 的 `notification_type`（其它事件用不上，传空串）。
/// 老版 Claude Code 的 Notification 不带这个字段 —— 那时传空串，
/// `state_for_notification` 会返回 `None`，由调用方再问一句
/// 「这个会话是不是正在一轮里」（见 `AgentHub::is_mid_turn`）。
pub fn state_for_event(event: &str, kind: &str) -> Option<AgentState> {
    match event {
        // 刚开一个会话：什么都还没干呢，别让猫白敲键盘。
        "SessionStart" => Some(AgentState::Idle),
        "UserPromptSubmit" => Some(AgentState::Working),
        "PreToolUse" => Some(AgentState::Working),
        "PostToolUse" => Some(AgentState::Thinking),
        "PostToolUseFailure" => Some(AgentState::Error),
        "Notification" => state_for_notification(kind),
        "Stop" => Some(AgentState::Done),
        // ⚠️ `SubagentStop` 故意**不映射**：子代理收工不代表主对话又开始想问题了。
        //    前台的子代理一返回，主对话自己的 `PostToolUse` 紧跟着就来；
        //    后台的子代理收工时，主对话往往已经答完（`Stop` → done）——
        //    这时再把会话拨回 thinking，猫就会在「没人说话」的时候一直「思考中」。
        "SubagentStop" => None,
        "SessionEnd" => Some(AgentState::Idle),
        _ => None,
    }
}

/// `Notification` 的 `notification_type` → 状态。
///
/// ⚠️ 为什么不能「Notification 一律 waiting」：
///    Claude Code 什么通知都往 Notification hook 里送，其中
///    `idle_prompt`（输入框闲了一阵子的提醒）和 `agent_completed`（后台子代理收工）
///    **恰恰是在没人干活的时候发的**。一律 waiting 的话，会话会从 idle 被拨回 waiting，
///    属主进程又还活着 —— 猫就举着「等你确认…」一直举到超时（30 分钟）。
///    这就是「什么都没在跑，却一直显示等你确认」的原因。
///
/// 只有真的卡在等你的那几种才 waiting，其余一律忽略。
/// **认不出来的类型也忽略**：漏报一个「等你」只是少举一次牌子，
/// 误报的代价是猫在闲着的时候骗你。新增类型时往这里加一行。
fn state_for_notification(kind: &str) -> Option<AgentState> {
    match kind {
        // 工具权限确认框；后台子代理的权限框。
        "permission_prompt" | "worker_permission_prompt"
        // MCP / 插件弹出来问你话。
        | "elicitation_dialog" | "elicitation_url_dialog"
        // 后台子代理要你给输入。
        | "agent_needs_input" => Some(AgentState::Waiting),
        // `idle_prompt` / `agent_completed` / `auth_success` / `plugin_notification` / … 落在这儿。
        // 空串（老版 Claude Code 没这个字段）也落在这儿，由调用方兜底。
        _ => None,
    }
}

/// 广播给前端的事件负载（事件名 `agent:state`）。
///
/// 字段名跟 `docs/agent-companion.md` 第六节一模一样 —— 前端是照那份文档写的。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentStatePayload {
    /// 当前状态。
    pub state: AgentState,
    /// 状态来自哪个会话（没有活跃会话时是空串）。
    pub session_id: String,
    /// 正在跑的会话数（非 idle 的会话数）。
    pub sessions: usize,
    /// 短信息（工具名之类的）。
    pub detail: String,
    /// 数据来源。
    pub source: String,
    /// 毫秒时间戳。
    pub at: u64,
    /// **每个**非 idle 会话各一条，最新的在前（给前端叠气泡用）。
    ///
    /// ⚠️ 为什么光有上面的 `state` / `detail` 不够：
    ///    那两个只描述「最近有动静的那一个」会话。
    ///    A 闲下来而 B 还在跑的时候，后端**不会**为 A 单独广播一次
    ///    （全局状态还是 B 的）—— 前端要是自己按 sessionId 记气泡，
    ///    A 的气泡就会永远挂在那儿。
    ///    所以每次广播都把整张表带上，前端只管照着画，不用自己记账。
    pub session_list: Vec<SessionInfo>,
    /// 气泡里显示的那句话（外部来源上报的原文，最多 72 个字符）。
    ///
    /// ⚠️ 只有外部来源（MCP）会填 —— hook 会话带的是工具名（`detail`）。
    ///    没填就不出现在 JSON 里，前端照旧只看 `detail`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// 一个会话的快照（`session_list` 里的一项）。
///
/// ⚠️ 这里只有状态、工具名、时间 —— **没有** prompt / tool_input / tool_response，
///    那些东西连解析都不解析（见 `HookPayload`）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfo {
    /// 会话 id。
    pub session_id: String,
    /// 这个会话现在的状态。
    pub state: AgentState,
    /// 工具名（没有就空串）。
    pub detail: String,
    /// 毫秒时间戳（前端按它算气泡多久没人更新）。
    pub at: u64,
    /// 记账序号 —— 越大越新（同一毫秒里也能分出先后）。
    pub seq: u64,
    /// 这个会话来自哪个客户端（`claude-code` / `cursor` / `antigravity` / `copilot` / `mcp`…）。
    pub source: String,
    /// 项目名 —— agent 工作目录的**最后一段**（`D:\code\git\littlething-desktop` → `littlething-desktop`）。
    /// 完整路径不存、不广播；拿不到就是空串。
    pub project: String,
    /// 进入 `waiting` 的时刻（毫秒时间戳）；不在等待就是 `None`。
    /// 前端拿它显示「等了多久」。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<u64>,
    /// 账本给这个会话发的序号（气泡上的 `#N`）—— 同一个项目开好几个会话时靠它分清是哪一条。
    /// 没有（外部来源、或者账本里已经结掉）就是 `None`，前端不显示号。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no: Option<u32>,
    /// 这个会话自己带的那句话（外部来源上报的原文）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// 设置页拿到的状态。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentStatus {
    /// 这台机器能不能装（Claude Code 的配置文件在不在、是不是合法 JSON）。
    pub supported: bool,
    /// hook 装没装。
    pub installed: bool,
    /// Claude Code 的配置文件在哪。
    pub settings_path: String,
    /// 机器可读的原因码（前端负责翻成人话）；没问题时是空串。
    pub reason: String,
    /// 当前状态。
    pub state: AgentState,
    /// 正在跑的会话数。
    pub sessions: usize,
    /// 每个客户端的安装情况（Claude Code / Cursor / Antigravity / GitHub Copilot）。
    pub targets: Vec<TargetStatus>,
}

/// 一个客户端的 hook 安装情况。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetStatus {
    /// 机器可读的代号：`claude` / `cursor` / `antigravity` / `copilot`。
    pub key: String,
    /// 显示用的名字。
    pub label: String,
    /// 能不能装（配置文件所在目录在不在、文件是不是合法 JSON）。
    pub supported: bool,
    /// 装没装。
    pub installed: bool,
    /// 配置文件在哪。
    pub settings_path: String,
    /// 机器可读的原因码；没问题时是空串。
    pub reason: String,
}

/// 一个会话的记账。
struct SessionRecord {
    state: AgentState,
    detail: String,
    /// 毫秒时间戳（给前端看）。
    at: u64,
    /// 递增序号 —— 「最近有动静」按它比，不按 `at`。
    ///
    /// ⚠️ 为什么不用 `at` 比：同一毫秒里来的两个事件 `at` 一样，
    ///    而 HashMap 的遍历顺序是随机的 —— 谁赢就变成随机的了。
    seq: u64,
    /// 什么时候进的 `done` —— 8 秒后要自己回落成 `idle`。
    done_since: Option<Instant>,
    /// 属主进程（Claude Code 本体）的 PID —— 进程没了，这个会话就该算结束。
    ///
    /// hook 进程启动时往上找祖先进程找到的（见 `owner_pid`）。
    /// 拿不到就是 `None`，只能靠「太久没动静」那条兜底。
    owner_pid: Option<u32>,
    /// 上一次收到这个会话的事件（单调时钟，给「太久没动静」用）。
    last_event: Instant,
    /// 外部来源（MCP）上报的那句话；hook 会话一直是 `None`。
    text: Option<String>,
    /// 外部来源指定的过期时刻；`None` = 按 hook 会话那几条规则走。
    ///
    /// ⚠️ 只有 `record_external` 会填它。hook 走 `record`，那边显式写 `None`，
    ///    所以**不会**改变任何 hook 会话的寿命。
    expires_at: Option<Instant>,
    /// 来自哪个客户端（见 `Target::key`；外部上报是 `mcp`）。
    source: String,
    /// 项目名（工作目录的最后一段，见 `project_label`）；拿不到就是空串。
    project: String,
    /// 什么时候进的 `waiting` —— 前端显示「等了多久」用。
    ///
    /// ⚠️ 只在**刚进** waiting 时记一次；已经在等的时候又来一条 waiting 事件
    ///    （同一个确认框又提醒了一遍）不重置，否则等待时长会被打断重来。
    waiting_since: Option<Instant>,
    /// 账本给这个会话发的序号（见 [`SessionInfo::no`]）；外部来源一直是 `None`。
    no: Option<u32>,
}

struct HubInner {
    sessions: HashMap<String, SessionRecord>,
    /// socket 的令牌：hook 进程要拿它来证明「我确实是本机那个小叽拉起来的」。
    token: String,
    /// 记账流水号。
    seq: u64,
}

/// 多会话记账 + socket 令牌。
pub struct AgentHub {
    inner: Mutex<HubInner>,
    /// 账本：会话元数据落盘。`record` / `tick` 顺带更新它。
    ///
    /// ⚠️ 锁顺序永远是 hub → 账本（见 `ledger.rs` 顶上的说明）。
    ledger: Arc<Ledger>,
}

impl AgentHub {
    fn new(token: String, ledger: Arc<Ledger>) -> Self {
        Self {
            inner: Mutex::new(HubInner {
                sessions: HashMap::new(),
                token,
                seq: 0,
            }),
            ledger,
        }
    }

    /// 账本（`ledger_list` / `ledger_clear` / 退出前落盘用）。
    pub fn ledger(&self) -> &Arc<Ledger> {
        &self.ledger
    }

    /// 令牌对不对。
    fn token_matches(&self, token: &str) -> bool {
        let inner = lock(&self.inner);
        if inner.token.len() != token.len() {
            return false;
        }
        // 逐字节比：长度一样才进循环，省得用 timing 侧信道猜令牌。
        let mut diff = 0u8;
        for (a, b) in inner.token.bytes().zip(token.bytes()) {
            diff |= a ^ b;
        }
        diff == 0
    }

    /// 记一笔，返回广播用的快照。
    ///
    /// `project` 是**已经**过 `project_label` 的项目名（调用方保证不带路径）。
    ///
    /// `event` 是 hook 事件名 —— 账本按它计数（`UserPromptSubmit` / `PreToolUse` /
    /// `PostToolUseFailure`）；`SessionEnd` 还要立刻落盘。
    fn record(
        &self,
        session_id: &str,
        event: &str,
        state: AgentState,
        detail: &str,
        owner_pid: Option<u32>,
        source: &str,
        project: &str,
    ) -> AgentStatePayload {
        let mut inner = lock(&self.inner);
        inner.seq = inner.seq.wrapping_add(1);
        let seq = inner.seq;
        let now = Instant::now();
        let entry = inner
            .sessions
            .entry(session_id.to_string())
            .or_insert_with(|| SessionRecord {
                state: AgentState::Idle,
                detail: String::new(),
                at: 0,
                seq: 0,
                done_since: None,
                owner_pid: None,
                last_event: now,
                text: None,
                expires_at: None,
                source: String::new(),
                project: String::new(),
                waiting_since: None,
                no: None,
            });
        entry.state = state;
        entry.detail = detail.to_string();
        entry.at = now_ms();
        entry.seq = seq;
        entry.last_event = now;
        entry.source = source.to_string();
        // 这次没带项目名（hook 没给 `cwd`）就沿用上次的 —— 会话不会半路换目录，
        // 不该因此把已经知道的丢掉。
        if !project.is_empty() {
            entry.project = project.to_string();
        }
        // 刚进 waiting 才记起点；已经在等的时候再来一条 waiting 不重置。
        entry.waiting_since = if state == AgentState::Waiting {
            entry.waiting_since.or(Some(now))
        } else {
            None
        };
        // hook 事件不带气泡原文，也不用外部 TTL —— 显式清掉，
        // 免得同一个 id 上一次外部上报的残留跟着这次一起广播。
        entry.text = None;
        entry.expires_at = None;
        // 这次没拿到 PID 就沿用上次的 —— hook 偶尔会认不出属主，
        // 不该因此把已经知道的 PID 丢掉。
        if owner_pid.is_some() {
            entry.owner_pid = owner_pid;
        }
        entry.done_since = if state == AgentState::Done {
            Some(Instant::now())
        } else {
            None
        };
        // 账本（锁顺序 hub → 账本）：只喂元数据 —— 事件名、状态、工具名、来源、项目名。
        self.ledger.observe(
            Observation {
                id: session_id,
                event,
                state: state_name(state),
                tool: detail,
                source,
                project,
                ended: event == "SessionEnd",
            },
            now,
            entry.at,
        );
        // 账本刚给这个会话发过号（或它手里本来就有号）—— 气泡上的 `#N` 和收件箱里的对得上。
        entry.no = self.ledger.number_of(session_id);
        snapshot_locked(&inner)
    }

    /// 外部来源（MCP）上报一笔：会话 id 由调用方给，文字原样带进快照。
    ///
    /// ⚠️ 跟 `record` 的区别只有三处：多带一句 `text`、多一个 `expires_at`、
    ///    以及**没有属主 PID**（外部来源不是本机的某个进程，没法查它活没活）。
    ///    所以它只能靠 TTL 和「太久没动静」兜底 —— 上报方自己记得撤。
    fn record_external(
        &self,
        session_id: &str,
        state: AgentState,
        text: Option<String>,
        ttl: Option<Duration>,
        project: &str,
    ) -> AgentStatePayload {
        let mut inner = lock(&self.inner);
        inner.seq = inner.seq.wrapping_add(1);
        let seq = inner.seq;
        let now = Instant::now();
        let entry = inner
            .sessions
            .entry(session_id.to_string())
            .or_insert_with(|| SessionRecord {
                state: AgentState::Idle,
                detail: String::new(),
                at: 0,
                seq: 0,
                done_since: None,
                owner_pid: None,
                last_event: now,
                text: None,
                expires_at: None,
                source: String::new(),
                project: String::new(),
                waiting_since: None,
                no: None,
            });
        entry.state = state;
        // 外部来源没有「工具名」—— `detail` 留空，气泡里的话走 `text`。
        entry.detail = String::new();
        entry.text = text;
        entry.source = "mcp".to_string();
        // MCP 上报也可以带项目名（`cwd` / `workspaceRoot` 只取最后一段）；
        // 没带就沿用上次的，别把已显示的名字清空。
        if !project.is_empty() {
            entry.project = project.to_string();
        }
        entry.at = now_ms();
        entry.seq = seq;
        entry.last_event = now;
        entry.owner_pid = None;
        entry.done_since = if state == AgentState::Done {
            Some(now)
        } else {
            None
        };
        // 外部上报也可能是「等你确认」：同样记一下从什么时候开始等的，
        // 这样气泡里的「等了 N 分钟」对两种来源是一套算法。
        entry.waiting_since = if state == AgentState::Waiting {
            entry.waiting_since.or(Some(now))
        } else {
            None
        };
        entry.expires_at = ttl.map(|d| now + d);
        // 外部来源不进收件箱，也就没有号 —— 显式清掉，别让同一个 id 上次的残留跟着广播。
        entry.no = None;
        snapshot_locked(&inner)
    }

    /// 当前全局快照。
    fn snapshot(&self) -> AgentStatePayload {
        let inner = lock(&self.inner);
        snapshot_locked(&inner)
    }

    /// 这个会话是不是「正在一轮对话里」（working / thinking / waiting / error）。
    ///
    /// 只给老版 Claude Code 的 Notification 用（它不带 `notification_type`，
    /// 分不出「权限确认框」和「输入框闲了」的提醒）：
    /// 权限确认框一定夹在工具调用之间（那时是 working / thinking），
    /// 而闲着的提醒是在一轮结束之后（idle / done）。
    /// 从没见过的会话算「不在一轮里」—— 宁可少举一次牌子。
    fn is_mid_turn(&self, session_id: &str) -> bool {
        let inner = lock(&self.inner);
        inner
            .sessions
            .get(session_id)
            .map(|rec| {
                matches!(
                    rec.state,
                    AgentState::Working
                        | AgentState::Thinking
                        | AgentState::Waiting
                        | AgentState::Error
                )
            })
            .unwrap_or(false)
    }

    /// 这个会话的属主进程 PID（hook 进程认出来的客户端本体）；不知道就是 `None`。
    ///
    /// 「带路」从它开始往上找窗口（见 `agent_window::jump`）。
    fn owner_pid_of(&self, session_id: &str) -> Option<u32> {
        lock(&self.inner)
            .sessions
            .get(session_id)
            .and_then(|rec| rec.owner_pid)
    }

    /// 每秒调一次：把「其实已经结束了」的会话收成 `idle`。有变化才返回 Some。
    ///
    /// 三条规则（按顺序）：
    ///   1. `done` 超过 8 秒 → idle（庆祝完就放下牌子）；
    ///   2. **属主进程没了** → idle。Claude Code 被直接关掉（任务管理器杀掉、
    ///      终端整个关掉）时 `SessionEnd` 根本来不及发 —— 这个会话就会永远停在
    ///      thinking / working，全局状态被它一直占着。用户看到的就是
    ///      「明明没在对话，猫却一直在思考中」。
    ///   3. 太久没有任何事件 → idle（`active_ttl_secs`：按 Esc 打断时 Claude Code
    ///      不发任何事件，只能靠超时收；也顺带防住 PID 被别的进程复用）。
    fn tick(&self) -> Option<AgentStatePayload> {
        let mut inner = lock(&self.inner);
        let mut changed = false;
        let now = Instant::now();
        let at = now_ms();
        for (id, rec) in inner.sessions.iter_mut() {
            if rec.state == AgentState::Idle {
                continue;
            }
            // 显式 TTL 排在最前面：上报方说了「就显示这么久」，
            // 那就别让 `done` 的 8 秒回落去提前打断它。
            let ttl_expired = rec
                .expires_at
                .map(|t| Instant::now() >= t)
                .unwrap_or(false);
            let done_expired = rec.state == AgentState::Done
                && rec
                    .done_since
                    .map(|t| t.elapsed() >= Duration::from_secs(DONE_FALLBACK_SECS))
                    .unwrap_or(false);
            let why = if ttl_expired {
                "ttl"
            } else if done_expired {
                "done"
            } else if rec.owner_pid.map(|pid| !process_alive(pid)).unwrap_or(false) {
                "owner-gone"
            } else if rec.state == AgentState::Waiting && rec.owner_pid.is_some() {
                // 在等人、属主还活着：那条「太久没动静」**对它不适用** ——
                // 等你这件事不该被忘掉（收件箱靠它）。气泡自己会收（前端 TTL），
                // 账本不停表；属主什么时候没了，上面那条规则会来收。
                continue;
            } else if rec.last_event.elapsed() >= Duration::from_secs(active_ttl_secs(rec.state))
            {
                "stale"
            } else {
                continue;
            };
            log(&format!(
                "agent: session {} -> idle ({})",
                short_id(id),
                why
            ));
            rec.state = AgentState::Idle;
            rec.done_since = None;
            rec.waiting_since = None;
            rec.detail.clear();
            // 外部来源的那句话和 TTL 也一起作废 —— 下次上报会重新带。
            rec.text = None;
            rec.expires_at = None;
            // 账本：冻结等待时长（属主进程没了才算「结束」）；`last_state` 留着。
            // 在等人、属主又认不出来的那条也按「结束」记 —— 已经没法带路了，
            // 等同于它关了（`ended_at` 有值 → 收件箱里归到「等你」那一摞）。
            let ended = why == "owner-gone"
                || (why == "stale" && rec.state == AgentState::Waiting);
            self.ledger.freeze(id, ended, now, at);
            changed = true;
        }
        if changed {
            // 顺便把闲了很久的会话清掉，别让表一直长。
            let cutoff = now_ms().saturating_sub(IDLE_PRUNE_MS);
            let before = inner.sessions.len();
            inner
                .sessions
                .retain(|_, rec| rec.state != AgentState::Idle || rec.at >= cutoff);
            if inner.sessions.len() != before {
                changed = true;
            }
        }
        if changed {
            Some(snapshot_locked(&inner))
        } else {
            None
        }
    }

    /// 「做完了，等你验收」的条目：你把它的窗口切到前台了 → 记一笔 `seen`。
    ///
    /// 比的是**进程**（`agent_window::target_pids`：属主 PID、它的祖先、祖先拉起的控制台宿主
    /// —— 窗口在终端 / IDE 那一层），不读窗口标题。
    /// 返回有没有结掉一条。
    #[cfg(target_os = "windows")]
    fn auto_seen(&self) -> bool {
        let ids = self.ledger.to_review_ids();
        if ids.is_empty() {
            return false;
        }
        let Some(foreground) = crate::agent_window::foreground_pid() else {
            return false;
        };
        let table = proc_probe::table();
        for id in ids {
            let Some(pid) = self.owner_pid_of(&id) else {
                continue;
            };
            if crate::agent_window::target_pids(pid, &table).contains(&foreground) {
                let done = self.ledger.resolve(&id, "seen", now_ms());
                log(&format!("agent: inbox [{}] seen", short_id(&id)));
                return done;
            }
        }
        false
    }

    /// macOS / Linux 先不做自动「看过」（要按平台认前台应用，留到后面）。
    #[cfg(not(target_os = "windows"))]
    fn auto_seen(&self) -> bool {
        false
    }
}

/// 气泡栈的优先级：数字越小越靠前（离猫头越近）。
///
/// 「需要你」排在「只是在忙」前面 —— 扫一眼猫头，最先看到的是在等你的那个。
fn urgency(state: AgentState) -> u8 {
    match state {
        AgentState::Waiting => 0,
        AgentState::Error => 1,
        AgentState::Working | AgentState::Thinking => 2,
        AgentState::Done => 3,
        AgentState::Idle => 4,
    }
}

/// 状态的小写名（跟 `AgentState` 的 serde 序列化名一致；账本里存的是这个）。
pub(crate) fn state_name(state: AgentState) -> &'static str {
    match state {
        AgentState::Idle => "idle",
        AgentState::Working => "working",
        AgentState::Thinking => "thinking",
        AgentState::Waiting => "waiting",
        AgentState::Error => "error",
        AgentState::Done => "done",
    }
}

/// 全局快照。
///
/// ⚠️ 为什么在「活跃会话」里挑，而不是在全部会话里挑：
///    一个会话刚结束（SessionEnd → idle）、另一个还在干活，
///    按「最近有动静」挑会挑到刚结束的那个 → 全局显示 idle，
///    但明明还有活儿在干。全局状态应该反映「还有谁在忙」。
///    全都闲下来时才回到 idle（这跟规格里「全部空闲 → idle」一致）。
fn snapshot_locked(inner: &HubInner) -> AgentStatePayload {
    let mut best: Option<(&String, &SessionRecord)> = None;
    for (id, rec) in inner.sessions.iter() {
        if rec.state == AgentState::Idle {
            continue;
        }
        let better = match best {
            Some((_, cur)) => rec.seq > cur.seq,
            None => true,
        };
        if better {
            best = Some((id, rec));
        }
    }
    let sessions = inner
        .sessions
        .values()
        .filter(|rec| rec.state != AgentState::Idle)
        .count();

    // 每个非 idle 会话一条，最新的在前；超过上限就截断
    // （前端最多画 3 个气泡，多的它自己显示成「还有 N 个」）。
    let mut session_list: Vec<SessionInfo> = inner
        .sessions
        .iter()
        .filter(|(_, rec)| rec.state != AgentState::Idle)
        .map(|(id, rec)| SessionInfo {
            session_id: id.clone(),
            state: rec.state,
            detail: rec.detail.clone(),
            at: rec.at,
            seq: rec.seq,
            source: rec.source.clone(),
            project: rec.project.clone(),
            since: rec
                .waiting_since
                .map(|t| now_ms().saturating_sub(t.elapsed().as_millis() as u64)),
            no: rec.no,
            text: rec.text.clone(),
        })
        .collect();
    // 排序：先按「要不要你管」排（等待 > 报错 > 干活 > 完成），同级里新的在前。
    // 气泡栈把第一行画在最下面（离猫头最近）—— 最需要你的那条贴着猫头。
    // ⚠️ 全局 `state` 上面已经按 `seq` 挑完了，没受这个顺序影响：
    //    猫演什么还是跟「最近有动静」走。
    session_list.sort_by(|a, b| {
        urgency(a.state)
            .cmp(&urgency(b.state))
            .then_with(|| b.seq.cmp(&a.seq))
    });
    session_list.truncate(MAX_SESSION_LIST);

    match best {
        Some((id, rec)) => AgentStatePayload {
            state: rec.state,
            session_id: id.clone(),
            sessions,
            detail: rec.detail.clone(),
            source: rec.source.clone(),
            at: rec.at,
            session_list,
            text: rec.text.clone(),
        },
        None => AgentStatePayload {
            state: AgentState::Idle,
            session_id: String::new(),
            sessions,
            detail: String::new(),
            source: SOURCE.to_string(),
            at: now_ms(),
            session_list,
            text: None,
        },
    }
}

/// 取锁。
///
/// 跟 main.rs 里那个一样：**毒了也要锁**。
/// `unwrap()` 的话，一次 panic 会连锁把所有用到这把锁的线程带走。
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// 毫秒时间戳。
fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 项目名：工作目录的**最后一段**。完整路径不存、不广播、不进日志。
///
/// 小叽只需要知道「这是哪个项目」，不需要知道它在哪个盘、哪个用户目录下
/// （`D:\code\git\littlething-desktop` → `littlething-desktop`）。
/// 截到 40 个字符 —— 超长的目录名会把气泡撑破。
/// 认不出来（空串、根目录、盘符）就返回空串，前端退回显示会话 id 的尾巴。
fn project_label(cwd: &str) -> String {
    cwd.trim_end_matches(&['/', '\\'][..])
        .rsplit(&['/', '\\'][..])
        .find(|seg| !seg.is_empty() && !seg.ends_with(':'))
        .unwrap_or("")
        .chars()
        .take(40)
        .collect()
}

/// 生成 64 位随机 hex（32 字节）当 socket 令牌 / MCP 鉴权令牌。
///
/// ⚠️ 不用 rand —— 这个 crate 不许加依赖。
///    `RandomState` 的种子来自操作系统（每次新建都不一样），
///    SipHash 的输出拿来当令牌够用了：它只是用来挡「本机别的进程乱连我们的 socket」。
pub(crate) fn random_token() -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    let mut out = String::with_capacity(32);
    for i in 0..4u64 {
        let mut hasher = RandomState::new().build_hasher();
        hasher.write_u64(i);
        hasher.write_u64(std::process::id() as u64);
        hasher.write_u64(now_ms());
        out.push_str(&format!("{:016x}", hasher.finish()));
    }
    out
}

// ==================== 本地 socket ====================

/// app 启动时调一次：起 socket 服务端 + 建初始状态。
pub fn start(app: &AppHandle) {
    let token = random_token();
    // 账本：会话元数据落盘（只存清单里的字段，见 `ledger.rs`）。
    let ledger = Arc::new(Ledger::open(crate::config::data_dir(app).join(LEDGER_FILE)));
    let hub = Arc::new(AgentHub::new(token.clone(), ledger));

    // 状态要能被命令和后台线程同时拿到 —— 放 tauri 的 managed state 里。
    app.manage(hub.clone());

    // 端口用 0 让系统挑 —— 免得跟别的程序撞。
    let Ok(listener) = TcpListener::bind("127.0.0.1:0") else {
        return;
    };
    let Ok(addr) = listener.local_addr() else {
        return;
    };
    write_ipc_file(app, addr.port(), &token);

    // 收连接的线程。
    {
        let app = app.clone();
        let hub = hub.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                // 每个连接单独一个线程：hook 进程连上就发一行、就断，
                // 不值得为它开一条线程池。
                let app = app.clone();
                let hub = hub.clone();
                std::thread::spawn(move || handle_hook_event(hub, app, stream));
            }
        });
    }

    // 「其实已经结束了」的会话收成 idle 的线程（顺带广播一次）。
    // 不只是 done → idle：属主进程没了的会话也在这里清掉（见 AgentHub::tick）。
    {
        let app = app.clone();
        let hub = hub.clone();
        std::thread::spawn(move || {
            let mut inbox_key = String::new();
            loop {
                std::thread::sleep(Duration::from_millis(1000));
                if let Some(payload) = hub.tick() {
                    let _ = app.emit("agent:state", payload);
                }
                // 「待验收」的条目：你切到它的窗口了 → 自动记一笔 `seen`。
                hub.auto_seen();
                // 收件箱的内容变了才广播（等待时长每秒都在变，不算「变了」）。
                let key = hub.ledger().inbox_key();
                if key != inbox_key {
                    inbox_key = key;
                    let inbox = hub.ledger().inbox();
                    log(&format!(
                        "agent: inbox changed: needs_you={} waiting={} to_review={}",
                        inbox.needs_you.len(),
                        inbox.waiting.len(),
                        inbox.to_review.len()
                    ));
                    let _ = app.emit("agent:inbox", inbox);
                }
                // 账本攒着的改动：最多每 5 秒写一次盘。
                hub.ledger().maybe_flush(Instant::now());
            }
        });
    }
}

/// 外部来源（MCP）主动上报状态：不算 hook，会话 id 固定为 `mcp:<source>`。
///
/// 跟 hook 的区别：
///   - 不走 socket、不用令牌（调用方就在本进程里）；
///   - 没有属主 PID 可查，所以只能靠 TTL / 「太久没动静」回收 ——
///     上报方自己记得撤（再报一次 `idle`）；
///   - 可以带一句气泡原文（`text`），按字符截到 72 个。
///
/// ⚠️ 立刻广播一次 `agent:state`：上报的人要马上看到猫变样，
///    不能等 `tick` 那一秒一次的例行扫描。
pub fn record_external(
    app: &tauri::AppHandle,
    state: AgentState,
    text: Option<String>,
    source: Option<String>,
    ttl_ms: Option<u64>,
    cwd: Option<String>,
) {
    let Some(hub) = app.try_state::<Arc<AgentHub>>() else {
        return;
    };
    let hub = hub.inner().clone();
    let source = sanitize_source(source);
    let session_id = format!("mcp:{}", source);
    let text = text.map(|t| clean_external_text(&t));
    let ttl =
        ttl_ms.map(|ms| Duration::from_millis(ms.clamp(EXTERNAL_TTL_MIN_MS, EXTERNAL_TTL_MAX_MS)));
    // 工作目录只留最后一段当项目名 —— 完整路径不存、不进日志。
    let project = project_label(cwd.as_deref().unwrap_or(""));
    log(&format!(
        "agent: external {} -> {:?} ttl={:?} proj={}",
        short_id(&session_id),
        state,
        ttl,
        if project.is_empty() { "?" } else { &project },
    ));
    let payload = hub.record_external(&session_id, state, text, ttl, &project);
    let _ = app.emit("agent:state", payload);
}

/// 外部来源的标识：只留字母数字、下划线、连字符、点，最多 32 个字符。
///
/// ⚠️ 它要拼进会话 id（`mcp:<source>`），所以不能带冒号、空格之类的怪字符；
///    清理完是空的就退回 `mcp`。
fn sanitize_source(source: Option<String>) -> String {
    let raw = source.unwrap_or_default();
    let cleaned: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-' || *c == '.')
        .take(EXTERNAL_SOURCE_MAX)
        .collect();
    if cleaned.is_empty() {
        "mcp".to_string()
    } else {
        cleaned
    }
}

/// 气泡原文：去掉控制字符（换行会把气泡撑坏），按**字符**截到 72 个。
///
/// ⚠️ 按字符截，不按字节 —— 按字节会把一个多字节汉字劈成两半，
///    劈坏的那个字节序列会让前端显示成乱码。
fn clean_external_text(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control())
        .take(EXTERNAL_TEXT_MAX)
        .collect()
}

/// 处理一个 hook 连接：读一行 JSON、验令牌、记账、广播。
fn handle_hook_event(hub: Arc<AgentHub>, app: AppHandle, stream: TcpStream) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(IO_TIMEOUT_SECS)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(IO_TIMEOUT_SECS)));
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    // 一行 JSON —— 读不出来就当没这回事。
    if reader.read_line(&mut line).is_err() || line.trim().is_empty() {
        return;
    }
    let Ok(value) = serde_json::from_str::<Value>(&line) else {
        return;
    };
    let token = value.get("token").and_then(|v| v.as_str()).unwrap_or("");
    if !hub.token_matches(token) {
        return;
    }
    let event = value.get("event").and_then(|v| v.as_str()).unwrap_or("");
    let session_id = value.get("session_id").and_then(|v| v.as_str()).unwrap_or("");
    // Notification 的类型（老版 Claude Code 不送 → 空串）。
    let kind = value
        .get("notification_type")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    // 认不出来的事件一律忽略（规格第二节的表）—— 不记账、不广播。
    // 留一行日志：查「猫为什么是这个状态」时，得能看出「这个事件我们收到了、故意没理」。
    let state = if event == "Notification" && kind.is_empty() {
        // 老版 Claude Code 的 Notification 不带类型：只能靠「这个会话是不是正在一轮里」
        // 分辨「权限确认框」和「输入框闲了」的提醒（见 `AgentHub::is_mid_turn`）。
        hub.is_mid_turn(session_id).then_some(AgentState::Waiting)
    } else {
        state_for_event(event, kind)
    };
    let Some(state) = state else {
        log(&format!(
            "agent: {}{} [{}] ignored",
            event,
            if kind.is_empty() {
                String::new()
            } else {
                format!("({})", kind)
            },
            short_id(session_id)
        ));
        return;
    };
    let detail = value.get("detail").and_then(|v| v.as_str()).unwrap_or("");
    let pid = value
        .get("pid")
        .and_then(|v| v.as_u64())
        .filter(|v| *v > 0 && *v <= u32::MAX as u64)
        .map(|v| v as u32);
    // 来自哪个客户端（hook 进程用 `--source` 报上来）。旧版 hook 不带这个字段 → Claude Code。
    let source: String = value
        .get("source")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(32).collect())
        .unwrap_or_else(|| SOURCE.to_string());
    // 工作目录 → 只留最后一段当项目名（`project_label`）；完整路径不存、不进日志。
    let project = project_label(value.get("cwd").and_then(|v| v.as_str()).unwrap_or(""));
    log(&format!(
        "agent: {} [{}] -> {:?} pid={} src={} proj={}",
        event,
        short_id(session_id),
        state,
        pid.map(|p| p.to_string()).unwrap_or_else(|| "?".into()),
        source,
        if project.is_empty() { "?" } else { &project },
    ));
    let payload = hub.record(session_id, event, state, detail, pid, &source, &project);
    // 会话结束：账本立刻落盘（不等 tick 那 5 秒）。
    if event == "SessionEnd" {
        hub.ledger().flush();
    }
    let _ = app.emit("agent:state", payload);
}

/// 写一行调试日志（`%TEMP%\littlething-pet-debug.log`）。
///
/// agent 的事件量很小（一轮对话几十条），全记下来 —— 「猫为什么一直在思考中」
/// 这类问题只有看事件流才查得清。
fn log(message: &str) {
    crate::config::debug_log(message);
}

/// 会话 id 的前 8 位（日志里用，整条太长）。
fn short_id(id: &str) -> String {
    id.chars().take(8).collect()
}

/// 应用数据目录的候选路径（按优先级）。
///
/// 第一个是「跟 tauri 的 app_data_dir() 一致」的那个；
/// 后面的兜底 —— 万一环境变量被改过/没设，hook 那边还能找到文件。
fn ipc_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();

    #[cfg(target_os = "windows")]
    {
        // %APPDATA%\<identifier>（tauri 的 app_data_dir 就是这么算的）
        if let Ok(appdata) = std::env::var("APPDATA") {
            dirs.push(PathBuf::from(appdata).join(APP_IDENTIFIER));
        }
        // 兜底：%USERPROFILE%\AppData\Roaming\<identifier>
        if let Ok(profile) = std::env::var("USERPROFILE") {
            dirs.push(
                PathBuf::from(profile)
                    .join("AppData")
                    .join("Roaming")
                    .join(APP_IDENTIFIER),
            );
        }
    }

    #[cfg(target_os = "macos")]
    {
        // ~/Library/Application Support/<identifier>
        if let Ok(home) = std::env::var("HOME") {
            dirs.push(
                PathBuf::from(home)
                    .join("Library")
                    .join("Application Support")
                    .join(APP_IDENTIFIER),
            );
        }
    }

    #[cfg(target_os = "linux")]
    {
        // $XDG_DATA_HOME/<identifier>
        if let Ok(xdg) = std::env::var("XDG_DATA_HOME") {
            dirs.push(PathBuf::from(xdg).join(APP_IDENTIFIER));
        }
        // ~/.local/share/<identifier>
        if let Ok(home) = std::env::var("HOME") {
            dirs.push(
                PathBuf::from(home)
                    .join(".local")
                    .join("share")
                    .join(APP_IDENTIFIER),
            );
        }
    }

    dirs
}

/// 把端口和令牌写进 `agent-ipc.json`（Unix 上权限 0600）。
///
/// ⚠️ 为什么写**好几个**地方：
///    app 侧用 tauri 的 `app_data_dir()`（权威路径），
///    _hook_ 侧是另一个进程、拿不到 AppHandle，只能按同样的规则自己算一遍。
///    两边只要有一个对不上，hook 就找不到我们 —— 所以多写几份，谁读到算谁的。
fn write_ipc_file(app: &AppHandle, port: u16, token: &str) {
    let Ok(text) = serde_json::to_string_pretty(&json!({ "port": port, "token": token })) else {
        return;
    };
    let mut dirs: Vec<PathBuf> = Vec::new();
    // tauri 自己算出来的那个（权威）。
    if let Ok(dir) = app.path().app_data_dir() {
        dirs.push(dir);
    }
    // 自己算的兜底（跟 hook 侧同一套规则）。
    dirs.extend(ipc_dirs());

    let mut seen: Vec<PathBuf> = Vec::new();
    for dir in dirs {
        if seen.iter().any(|p| p == &dir) {
            continue;
        }
        seen.push(dir.clone());
        if fs::create_dir_all(&dir).is_err() {
            continue;
        }
        let path = dir.join(IPC_FILE);
        if fs::write(&path, text.as_bytes()).is_err() {
            continue;
        }
        // ⚠️ Unix 上这个文件里有 socket 令牌 —— 别让别的用户读到。
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Ok(meta) = fs::metadata(&path) {
                let mut perm = meta.permissions();
                perm.set_mode(0o600);
                let _ = fs::set_permissions(&path, perm);
            }
        }
    }
}

/// hook 进程读到的 IPC 信息。
struct IpcInfo {
    port: u16,
    token: String,
}

/// 读 `agent-ipc.json`（找到第一个能用的）。
fn read_ipc_file() -> Option<IpcInfo> {
    for dir in ipc_dirs() {
        let path = dir.join(IPC_FILE);
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        let Some(port) = value.get("port").and_then(|v| v.as_u64()) else {
            continue;
        };
        let Some(token) = value.get("token").and_then(|v| v.as_str()) else {
            continue;
        };
        if port == 0 || port > u16::MAX as u64 {
            continue;
        }
        return Some(IpcInfo {
            port: port as u16,
            token: token.to_string(),
        });
    }
    None
}

// ==================== hook 模式（--agent-hook） ====================

/// 读 stdin（带超时）。
///
/// ⚠️ 为什么要在另一个线程里读：
///    万一有人手动在终端里敲 `--agent-hook`，stdin 是 tty，
///    `read_to_end` 会**一直等下去** —— Claude Code 那边就卡死了。
///    所以另起一条线程读，主线程只等 `STDIN_TIMEOUT_SECS` 秒；
///    超时就当没收到，安静退出（那条读线程会随进程退出一起死掉）。
fn read_stdin_with_timeout() -> Option<String> {
    let (tx, rx) = std::sync::mpsc::channel::<Option<String>>();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        // 非法 UTF-8 也不该炸 —— 丢掉坏字节继续。
        let text = match std::io::stdin().read_to_end(&mut buf) {
            Ok(_) => Some(String::from_utf8_lossy(&buf).into_owned()),
            Err(_) => None,
        };
        let _ = tx.send(text);
    });
    // recv_timeout 超时会返回 Err —— 当成「没读到」。
    rx.recv_timeout(Duration::from_secs(STDIN_TIMEOUT_SECS))
        .ok()
        .flatten()
}

/// hook 送过来的 stdin。
///
/// ⚠️ **只声明这几个字段**：
///    serde 的 derive 会把没声明的字段直接丢掉 —— prompt、tool_input、
///    tool_response 这些内容既不会被读进内存，也不会落盘。
///    `cwd` 是唯一的例外：它只用来取目录名（见 `project_label`），完整路径不存。
#[derive(Deserialize)]
struct HookPayload {
    #[serde(rename = "hook_event_name")]
    hook_event_name: Option<String>,
    #[serde(rename = "session_id")]
    session_id: Option<String>,
    #[serde(rename = "tool_name")]
    tool_name: Option<String>,
    /// `Notification` 的类型（`permission_prompt` / `idle_prompt` / …）。
    ///
    /// Claude Code 自己生成的枚举，不是对话内容 —— app 那边靠它分辨
    /// 「真的在等你确认」和「只是提醒你输入框闲了」（见 `state_for_notification`）。
    #[serde(rename = "notification_type")]
    notification_type: Option<String>,
    /// 这次会话在哪个目录里干活。
    ///
    /// **只用来取目录名**（`project_label`）—— 完整路径不存、不广播、不进日志。
    /// 老版客户端不给这个字段 → `None`，气泡退回显示会话 id 的尾巴。
    #[serde(
        default,
        rename = "cwd",
        alias = "workspace_root",
        alias = "workspaceRoot"
    )]
    cwd: Option<String>,
}

/// 只读 stdin 的**第一行**（别的客户端的负载是一行 JSON，而且它们不一定关 stdin）。
///
/// Claude Code 会关 stdin，所以那边读到底没问题；Cursor / Antigravity / Copilot
/// 不一定 —— 读到底会把 hook 拖到超时被客户端杀掉。所以非 Claude 的来源只读一行。
fn read_stdin_line_with_timeout() -> Option<String> {
    let (tx, rx) = std::sync::mpsc::channel::<Option<String>>();
    std::thread::spawn(move || {
        let mut line = String::new();
        let text = match std::io::stdin().lock().read_line(&mut line) {
            Ok(n) if n > 0 => Some(line),
            _ => None,
        };
        let _ = tx.send(text);
    });
    rx.recv_timeout(Duration::from_secs(IO_TIMEOUT_SECS))
        .ok()
        .flatten()
}

/// hook 进程的来源：`--agent-hook` 后面跟着的 `--source X`。
///
/// 认不出来的值一律当 Claude Code —— 装歪了最多是状态不准，
/// 不该让 hook 进程死掉（那样客户端会把错误糊在用户脸上）。
fn hook_source_arg() -> &'static str {
    let args: Vec<String> = std::env::args().collect();
    let Some(idx) = args.iter().position(|arg| arg == "--source") else {
        return "claude";
    };
    match args.get(idx + 1).map(|s| s.to_ascii_lowercase()).as_deref() {
        Some("cursor") => "cursor",
        Some("antigravity") => "antigravity",
        Some("copilot") => "copilot",
        _ => "claude",
    }
}

/// 别的客户端的事件名 → 我们内部那套（照 Claude Code 的叫法）。
///
/// 认不出来返回 `None`（安静退出）：我们只注册自己认识的事件，
/// 没注册的事件客户端不会调，调了也只是版本对不上。
fn map_event(source: &str, raw: &str) -> Option<&'static str> {
    let lower = raw.to_ascii_lowercase();
    Some(match (source, lower.as_str()) {
        ("cursor", "beforesubmitprompt") => "UserPromptSubmit",
        ("cursor", "posttooluse") => "PostToolUse",
        ("cursor", "posttoolusefailure") => "PostToolUseFailure",
        ("cursor", "stop") => "Stop",
        ("antigravity", "sessionstart") => "SessionStart",
        ("antigravity", "preinvocation") => "UserPromptSubmit",
        ("antigravity", "posttooluse") => "PostToolUse",
        ("antigravity", "stop") => "Stop",
        ("copilot", "userpromptsubmit") => "UserPromptSubmit",
        ("copilot", "posttooluse") => "PostToolUse",
        ("copilot", "erroroccurred") => "PostToolUseFailure",
        ("copilot", "stop") => "Stop",
        _ => return None,
    })
}

/// 别的客户端（Cursor / Antigravity / Copilot）送过来的 stdin。
///
/// 字段名各家不一样，所以每个字段都挂几个别名；**同样只声明这几个字段**，
/// 对话内容、工具入参、工具输出连解析都不解析。
#[derive(Deserialize)]
struct ForeignPayload {
    #[serde(
        rename = "hook_event_name",
        alias = "hookEventName",
        alias = "event",
        alias = "eventName"
    )]
    hook_event_name: Option<String>,
    #[serde(
        rename = "session_id",
        alias = "sessionId",
        alias = "conversation_id",
        alias = "conversationId",
        alias = "threadId"
    )]
    session_id: Option<String>,
    #[serde(rename = "tool_name", alias = "toolName")]
    tool_name: Option<String>,
    /// 工作目录（各家叫法不一）；同样只用来取目录名，完整路径不存。
    #[serde(
        default,
        rename = "cwd",
        alias = "workspaceRoot",
        alias = "workspace_root",
        alias = "workspaceFolder",
        alias = "workspace_folder"
    )]
    cwd: Option<String>,
}

/// hook 进程的主流程。
///
/// ⚠️ **任何一步失败都直接返回**（外层 `exit(0)`）：
///    读不到 stdin、文件没了、连不上 socket、JSON 坏了 —— 一律安静退出。
///    往 stderr 吐一个字都会让客户端把错误显示给用户。
pub fn run_hook_mode() {
    let source = hook_source_arg();
    // (事件名, 会话 id, 工具名, Notification 类型, 工作目录, 要回给客户端的一行)
    let (event, session_id, detail, notification_type, cwd, reply) = if source == "claude" {
        let Some(text) = read_stdin_with_timeout() else {
            return;
        };
        let Ok(payload) = serde_json::from_str::<HookPayload>(&text) else {
            return;
        };
        let event = payload.hook_event_name.unwrap_or_default();
        if event.is_empty() {
            return;
        }
        (
            event,
            payload.session_id.unwrap_or_default(),
            payload.tool_name.unwrap_or_default(),
            payload.notification_type.unwrap_or_default(),
            payload.cwd.unwrap_or_default(),
            // Claude Code 不需要我们回话 —— 保持一个字都不输出。
            None,
        )
    } else {
        let Some(line) = read_stdin_line_with_timeout() else {
            return;
        };
        let Ok(payload) = serde_json::from_str::<ForeignPayload>(&line) else {
            return;
        };
        let raw = payload.hook_event_name.unwrap_or_default();
        let Some(event) = map_event(source, &raw) else {
            return;
        };
        // 会话 id 加来源前缀：不同客户端的 id 撞了也不会串成一个会话。
        let session_id = format!("{}:{}", source, payload.session_id.unwrap_or_default());
        // Cursor 的 beforeSubmitPrompt 把「没有输出」当成拦住提交，所以给它一句放行。
        let reply = if source == "cursor" && event == "UserPromptSubmit" {
            "{\"continue\":true}"
        } else {
            "{}"
        };
        (
            event.to_string(),
            session_id,
            payload.tool_name.unwrap_or_default(),
            String::new(),
            payload.cwd.unwrap_or_default(),
            Some(reply),
        )
    };
    // 先回话再找 app —— app 没在跑也该给客户端一个正常的答复。
    if let Some(reply) = reply {
        let _ = writeln!(std::io::stdout(), "{}", reply);
    }

    let Some(ipc) = read_ipc_file() else {
        // app 没在跑（或文件被删了）—— 安静退出。
        return;
    };

    let Ok(addr) = format!("127.0.0.1:{}", ipc.port).parse() else {
        return;
    };
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_secs(IO_TIMEOUT_SECS))
    else {
        return;
    };
    let _ = stream.set_write_timeout(Some(Duration::from_secs(IO_TIMEOUT_SECS)));

    let line = json!({
        "token": ipc.token,
        "event": event,
        "session_id": session_id,
        "detail": detail,
        // Notification 的类型（老版 Claude Code 没有这个字段 → 空串）。
        "notification_type": notification_type,
        // 属主进程（客户端本体）的 PID —— app 那边靠它判断
        // 「这个会话是不是其实已经死了」（见 AgentHub::tick）。
        "pid": owner_pid(),
        // 来自哪个客户端。
        "source": source,
        // 工作目录 —— app 那边只取最后一段当项目名（见 `project_label`），
        // 完整路径不落盘、不进日志。
        "cwd": cwd,
    })
    .to_string();
    if stream.write_all(line.as_bytes()).is_err() {
        return;
    }
    if stream.write_all(b"\n").is_err() {
        return;
    }
    let _ = stream.flush();
    // 主动断开：app 那边读到一行就够了。
    let _ = stream.shutdown(Shutdown::Both);
}

// ==================== 进程探测 ====================
//
// 只做两件事：
//   · 查一个进程的父进程 / 名字 —— hook 进程启动时找「属主」（Claude Code 本体）；
//   · 判断一个 PID 还在不在 —— app 里每秒清一次已经死掉的会话。
//
// 全部手写 FFI / 读 /proc：这个 crate 不许为这点事再加依赖。

#[cfg(target_os = "windows")]
pub(crate) mod proc_probe {
    use std::collections::HashMap;
    use std::ffi::c_void;

    type Handle = *mut c_void;

    /// `PROCESSENTRY32W`（ToolHelp 快照里的一条进程记录）。
    #[repr(C)]
    struct ProcessEntry32W {
        dw_size: u32,
        cnt_usage: u32,
        th32_process_id: u32,
        th32_default_heap_id: usize,
        th32_module_id: u32,
        cnt_threads: u32,
        th32_parent_process_id: u32,
        pc_pri_class_base: i32,
        dw_flags: u32,
        sz_exe_file: [u16; 260],
    }

    const TH32CS_SNAPPROCESS: u32 = 0x0000_0002;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const SYNCHRONIZE: u32 = 0x0010_0000;
    const WAIT_TIMEOUT: u32 = 0x0000_0102;
    const ERROR_ACCESS_DENIED: u32 = 5;

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateToolhelp32Snapshot(flags: u32, process_id: u32) -> Handle;
        fn Process32FirstW(snapshot: Handle, entry: *mut ProcessEntry32W) -> i32;
        fn Process32NextW(snapshot: Handle, entry: *mut ProcessEntry32W) -> i32;
        fn OpenProcess(desired_access: u32, inherit_handle: i32, process_id: u32) -> Handle;
        fn WaitForSingleObject(handle: Handle, milliseconds: u32) -> u32;
        fn CloseHandle(handle: Handle) -> i32;
        fn GetLastError() -> u32;
    }

    /// pid → (父 pid, 进程名)。整张系统进程表（一次快照，几十到几百条）。
    ///
    /// `agent_window` 的「带路」要顺着整条祖先链找窗口，所以这张表对它也是公开的。
    pub fn table() -> HashMap<u32, (u32, String)> {
        let mut map = HashMap::new();
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap.is_null() || snap as isize == -1 {
                return map;
            }
            let mut entry: ProcessEntry32W = std::mem::zeroed();
            entry.dw_size = std::mem::size_of::<ProcessEntry32W>() as u32;
            let mut more = Process32FirstW(snap, &mut entry) != 0;
            while more {
                let raw = String::from_utf16_lossy(&entry.sz_exe_file);
                let name = raw.trim_end_matches('\0').to_lowercase();
                map.insert(entry.th32_process_id, (entry.th32_parent_process_id, name));
                more = Process32NextW(snap, &mut entry) != 0;
            }
            CloseHandle(snap);
        }
        map
    }

    pub fn parent(pid: u32) -> Option<u32> {
        table().get(&pid).map(|(ppid, _)| *ppid)
    }

    pub fn name(pid: u32) -> Option<String> {
        table().get(&pid).map(|(_, name)| name.clone())
    }

    pub fn alive(pid: u32) -> bool {
        unsafe {
            let handle = OpenProcess(SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                // 打不开 ≠ 死了：权限不够（比如另一个用户 / 提权跑的 Claude Code）
                // 也会打不开。这种情况当它活着，交给「太久没动静」那条兜底。
                return GetLastError() == ERROR_ACCESS_DENIED;
            }
            let waited = WaitForSingleObject(handle, 0);
            CloseHandle(handle);
            // 进程句柄在进程**结束之后**才变成有信号 —— 所以超时 = 还没结束。
            waited == WAIT_TIMEOUT
        }
    }
}

#[cfg(target_os = "macos")]
mod proc_probe {
    use std::ffi::c_void;

    const PROC_PIDTBSDINFO: i32 = 3;

    extern "C" {
        fn proc_pidinfo(pid: i32, flavor: i32, arg: u64, buffer: *mut c_void, buffersize: i32) -> i32;
        fn proc_name(pid: i32, buffer: *mut c_void, buffersize: u32) -> i32;
        fn kill(pid: i32, sig: i32) -> i32;
    }

    pub fn parent(pid: u32) -> Option<u32> {
        // struct proc_bsdinfo：pbi_flags / pbi_status / pbi_xstatus / pbi_pid 各 4 字节，
        // 紧接着就是 pbi_ppid（偏移 16）。结构体本身 64 字节。
        let mut buf = [0u8; 128];
        let n = unsafe {
            proc_pidinfo(pid as i32, PROC_PIDTBSDINFO, 0, buf.as_mut_ptr() as *mut c_void, 64)
        };
        if n < 24 {
            return None;
        }
        Some(u32::from_ne_bytes([buf[16], buf[17], buf[18], buf[19]]))
    }

    pub fn name(pid: u32) -> Option<String> {
        let mut buf = [0u8; 256];
        let n = unsafe { proc_name(pid as i32, buf.as_mut_ptr() as *mut c_void, 256) };
        if n <= 0 {
            return None;
        }
        let bytes = &buf[..(n as usize).min(buf.len())];
        let end = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
        Some(String::from_utf8_lossy(&bytes[..end]).to_lowercase())
    }

    pub fn alive(pid: u32) -> bool {
        // kill(pid, 0) 不发信号，只问「能不能发」：0 = 能；EPERM = 活着但没权限；ESRCH = 没了。
        let rc = unsafe { kill(pid as i32, 0) };
        rc == 0 || std::io::Error::last_os_error().raw_os_error() == Some(1)
    }
}

#[cfg(target_os = "linux")]
mod proc_probe {
    use std::path::PathBuf;

    pub fn parent(pid: u32) -> Option<u32> {
        // /proc/<pid>/stat 的第 2 个字段是 `(可执行名)` —— 名字里可能有空格和括号，
        // 所以从**最后一个** `)` 之后开始数。之后依次是 state、ppid。
        let text = std::fs::read_to_string(PathBuf::from(format!("/proc/{}/stat", pid))).ok()?;
        let rest = text.rsplit_once(')')?.1;
        rest.split_whitespace().nth(1)?.parse().ok()
    }

    pub fn name(pid: u32) -> Option<String> {
        std::fs::read_to_string(PathBuf::from(format!("/proc/{}/comm", pid)))
            .ok()
            .map(|s| s.trim().to_lowercase())
    }

    pub fn alive(pid: u32) -> bool {
        PathBuf::from(format!("/proc/{}", pid)).exists()
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
mod proc_probe {
    pub fn parent(_pid: u32) -> Option<u32> {
        None
    }
    pub fn name(_pid: u32) -> Option<String> {
        None
    }
    /// 查不到就当它活着 —— 宁可留着，也不把活着的会话误判成死了。
    pub fn alive(_pid: u32) -> bool {
        true
    }
}

/// 这个 PID 的进程还在不在。
fn process_alive(pid: u32) -> bool {
    proc_probe::alive(pid)
}

/// hook 进程启动时找「属主」：从自己往上走祖先链，认第一个像 Claude Code 本体的进程。
///
/// Claude Code 拉起 hook 时中间可能夹着一层 shell（Windows 上是 `cmd.exe /c`，
/// macOS / Linux 上是 `sh -c`），所以不能直接取父进程。
///
/// ⚠️ 只认 `OWNER_NAMES` 里的名字，认不出就返回 `None`（退回「30 分钟没动静」兜底）：
/// 认错的代价是把活着的会话误判成死了，比认不出严重得多。
fn owner_pid() -> Option<u32> {
    let mut cur = std::process::id();
    let mut found: Option<u32> = None;
    for _ in 0..12 {
        let parent = proc_probe::parent(cur)?;
        if parent == 0 || parent == cur {
            break;
        }
        let raw = proc_probe::name(parent).unwrap_or_default();
        let base = raw.strip_suffix(".exe").unwrap_or(&raw).to_string();
        if OWNER_NAMES.contains(&base.as_str()) {
            // 继续往上走：claude 自己可能就是被一层 node 包着拉起来的，
            // 越往上越接近真正的本体。
            found = Some(parent);
        } else if !SHELL_NAMES.contains(&base.as_str()) {
            // 遇到一个既不是 shell 也不是 Claude Code 的进程 —— 往上没有意义了。
            break;
        }
        cur = parent;
    }
    found
}

// ==================== 装 / 卸 hook ====================

/// Claude Code 的配置文件路径。
fn claude_settings_path() -> Option<PathBuf> {
    home_dir().map(|home| home.join(".claude").join("settings.json"))
}

/// 用户主目录。
///
/// ⚠️ Windows 上是 `USERPROFILE`，其它平台是 `HOME`。
fn home_dir() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        std::env::var("USERPROFILE").ok().map(PathBuf::from)
    }
    #[cfg(not(target_os = "windows"))]
    {
        std::env::var("HOME").ok().map(PathBuf::from)
    }
}

/// 路径显示用（Windows 上把反斜杠换成正斜杠，跟文档里的示例一致）。
fn display_path(path: &Path) -> String {
    let text = path.to_string_lossy().to_string();
    #[cfg(target_os = "windows")]
    {
        text.replace('\\', "/")
    }
    #[cfg(not(target_os = "windows"))]
    {
        text
    }
}

/// hook 的安装情况。
struct HookInfo {
    supported: bool,
    installed: bool,
    settings_path: String,
    reason: String,
}

/// 查「装没装、能不能装」。
fn hook_info() -> HookInfo {
    let Some(path) = claude_settings_path() else {
        return HookInfo {
            supported: false,
            installed: false,
            settings_path: String::new(),
            reason: "homeUnknown".to_string(),
        };
    };
    let shown = display_path(&path);
    let Ok(text) = fs::read_to_string(&path) else {
        // 文件不在。
        // ⚠️ 但 `~/.claude` **目录**在的话，说明 Claude Code 装过 → 还是能装
        //    （很多人第一次用 Claude Code 时并没有 settings.json）。
        let supported = path.parent().map(|dir| dir.is_dir()).unwrap_or(false);
        return HookInfo {
            supported,
            installed: false,
            settings_path: shown,
            reason: "claudeSettingsMissing".to_string(),
        };
    };
    let Ok(root) = serde_json::from_str::<Value>(&text) else {
        // ⚠️ 不是合法 JSON —— **绝不覆盖**用户的文件。
        return HookInfo {
            supported: false,
            installed: false,
            settings_path: shown,
            reason: "claudeSettingsInvalid".to_string(),
        };
    };
    HookInfo {
        supported: true,
        installed: contains_our_hook(&root),
        settings_path: shown,
        reason: String::new(),
    }
}

/// 文件里有没有我们加的 hook。
fn contains_our_hook(root: &Value) -> bool {
    let mut found = false;
    for_each_hook_command(root, &mut |cmd| {
        if cmd.contains(HOOK_MARK) {
            found = true;
        }
    });
    found
}

/// 把 settings.json 里所有 hook 的 command 递给回调。
///
/// 结构（Claude Code 的）：
/// ```jsonc
/// "hooks": {
///   "PreToolUse": [
///     { "matcher": "*",
///       "hooks": [ { "type": "command", "command": "..." } ] }
///   ]
/// }
/// ```
fn for_each_hook_command(root: &Value, f: &mut dyn FnMut(&str)) {
    let Some(events) = root.get("hooks").and_then(|h| h.as_object()) else {
        return;
    };
    for (_event, groups) in events {
        let Some(groups) = groups.as_array() else { continue };
        for group in groups {
            let Some(list) = group.get("hooks").and_then(|h| h.as_array()) else {
                continue;
            };
            for entry in list {
                if let Some(cmd) = entry.get("command").and_then(|c| c.as_str()) {
                    f(cmd);
                }
            }
        }
    }
}

/// 这个组里有没有我们的 hook？有的话返回它的 command。
fn group_our_command(group: &Value) -> Option<String> {
    let list = group.get("hooks")?.as_array()?;
    for entry in list {
        if let Some(cmd) = entry.get("command").and_then(|c| c.as_str()) {
            if cmd.contains(HOOK_MARK) {
                return Some(cmd.to_string());
            }
        }
    }
    None
}

/// 我们自己的 hook 命令行。
///
/// ⚠️ 路径要加引号 —— Windows 上 `C:\Program Files\...` 有空格，
///    不加引号 Claude Code 会把它拆成两段。
fn hook_command() -> String {
    format!("\"{}\" {}", exe_path(), HOOK_MARK)
}

/// 小叽自己的可执行文件路径（拿不到就是空串）。
fn exe_path() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.to_str().map(|s| s.to_string()))
        .unwrap_or_default()
}

/// 某个客户端的 hook 命令行。
///
/// Claude Code 不带 `--source`；别的客户端带上，hook 进程靠它认自己是谁
/// （事件名和字段名各家不一样，见 `map_event`）。
fn hook_command_for(target: Target) -> String {
    match target.source_arg() {
        Some(src) => format!("\"{}\" {} --source {}", exe_path(), HOOK_MARK, src),
        None => hook_command(),
    }
}

/// 写回 settings.json（UTF-8，2 空格缩进）。
fn write_settings(path: &Path, root: &Value) -> Result<(), String> {
    // ~/.claude 可能压根不存在（第一次装 Claude Code 的用户）—— 先建出来。
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let Ok(mut text) = serde_json::to_string_pretty(root) else {
        return Err("hookInstallFailed".to_string());
    };
    text.push('\n');
    fs::write(path, text.as_bytes()).map_err(|_| "hookInstallFailed".to_string())
}

/// 把组里「我们自己加的」hook 条目删掉。
///
/// ⚠️ **只能删到条目一级，不能整组删**：
///    用户完全可能把自己的 hook 和我们的写在同一组里
///    （Claude Code 自己生成的配置就是这个形状）。
///    整组删会把用户的 hook 一起带走。
///
/// `keep_command`：
/// - `Some(cmd)` —— 装 hook 时用：只留命令**等于** cmd 的那条（已经装好了），
///   别的（exe 换了路径时的旧条目）删掉。
/// - `None` —— 卸载时用：我们的全删。
///
/// 删空的组会一起删掉 —— 不然 settings.json 里会留下一堆空壳。
fn strip_our_entries(groups: &mut Vec<Value>, keep_command: Option<&str>) {
    for index in (0..groups.len()).rev() {
        let became_empty = {
            let group = &mut groups[index];
            let Some(list) = group.get_mut("hooks").and_then(|l| l.as_array_mut()) else {
                continue;
            };
            list.retain(|entry| {
                let Some(cmd) = entry.get("command").and_then(|c| c.as_str()) else {
                    return true;
                };
                if !cmd.contains(HOOK_MARK) {
                    return true;
                }
                match keep_command {
                    // 保留「命令一模一样」的那条（已经装好了），
                    // 别的（exe 换过位置的旧条目）删掉。
                    Some(keep) => cmd == keep,
                    None => false,
                }
            });
            list.is_empty()
        };
        if became_empty {
            groups.remove(index);
        }
    }
}

/// 把我们的 hook 追加进 settings.json。
///
/// ⚠️ **追加，不覆盖**：
///    用户自己配的 hook、插件配的 hook 一律保留。
///    我们只往每个事件的数组里**追加**一个组。
pub fn install_hook() -> Result<(), String> {
    let path = claude_settings_path().ok_or_else(|| "homeUnknown".to_string())?;
    // 文件不存在 → 当成一个空的配置来建（没什么可备份的）。
    let mut root: Value = match fs::read_to_string(&path) {
        Ok(text) => {
            // ⚠️ 不是合法 JSON 就直接报错 —— 绝不覆盖用户的文件。
            let value: Value =
                serde_json::from_str(&text).map_err(|_| "claudeSettingsInvalid".to_string())?;
            if !value.is_object() {
                return Err("claudeSettingsInvalid".to_string());
            }
            value
        }
        Err(_) => json!({}),
    };

    // 先备份（只备份一次，不覆盖已有的备份）。
    if path.exists() {
        let backup = backup_path(&path);
        if !backup.exists() {
            fs::copy(&path, &backup).map_err(|_| "hookInstallFailed".to_string())?;
        }
    }

    let command = hook_command();
    let root_obj = match root.as_object_mut() {
        Some(obj) => obj,
        None => return Err("claudeSettingsInvalid".to_string()),
    };
    let hooks = root_obj
        .entry("hooks".to_string())
        .or_insert_with(|| json!({}));
    if !hooks.is_object() {
        return Err("claudeSettingsInvalid".to_string());
    }
    let events = match hooks.as_object_mut() {
        Some(obj) => obj,
        None => return Err("claudeSettingsInvalid".to_string()),
    };

    for event in HOOK_EVENTS {
        let entry = events
            .entry(event.to_string())
            .or_insert_with(|| json!([]));
        if !entry.is_array() {
            return Err("claudeSettingsInvalid".to_string());
        }
        let groups = match entry.as_array_mut() {
            Some(arr) => arr,
            None => return Err("claudeSettingsInvalid".to_string()),
        };
        // 路径变了的旧条目先清掉 —— 那是我们自己加的，只是 exe 换了位置。
        // ⚠️ 只删**条目**，不整组删 —— 用户的 hook 可能跟我们的同组。
        strip_our_entries(groups, Some(&command));
        // 已经装好（路径也对）就别重复加。
        if groups.iter().any(|group| group_our_command(group).is_some()) {
            continue;
        }
        let mut group = json!({
            "hooks": [{
                "type": "command",
                "command": command,
                // 超时兜底：我们内部也就 2 秒，别把 Claude Code 拖住。
                "timeout": 5
            }]
        });
        if WILDCARD_EVENTS.contains(&event) {
            // 工具类 / Notification 必须写 matcher 才管全部。
            group["matcher"] = json!("*");
        }
        groups.push(group);
    }

    write_settings(&path, &root)
}

/// 备份文件路径。
fn backup_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".littlething.bak");
    path.with_file_name(name)
}

/// 把我们的 hook 从 settings.json 里删掉（别人的 hook 不动）。
pub fn uninstall_hook() -> Result<(), String> {
    let path = claude_settings_path().ok_or_else(|| "homeUnknown".to_string())?;
    // 文件本来就不在 —— 没什么可卸的，当成功（幂等）。
    let Ok(text) = fs::read_to_string(&path) else {
        return Ok(());
    };
    let mut root: Value = serde_json::from_str(&text).map_err(|_| "claudeSettingsInvalid".to_string())?;
    let Some(root_obj) = root.as_object_mut() else {
        return Err("claudeSettingsInvalid".to_string());
    };
    if let Some(events) = root_obj.get_mut("hooks").and_then(|h| h.as_object_mut()) {
        let names: Vec<String> = events.keys().cloned().collect();
        for name in names {
            // 组里只要有我们的条目就把那个条目删掉；
            // 整个组被删空了就把组也删掉。
            //
            // ⚠️ 这里必须用 `get_mut` + 下标遍历：
            //    `Vec::retain` 的回调拿到的是 `&Value`（只读），
            //    没法把里面的 hook 条目删掉。
            let mut emptied = false;
            if let Some(groups) = events.get_mut(&name).and_then(|g| g.as_array_mut()) {
                strip_our_entries(groups, None);
                emptied = groups.is_empty();
            }
            if emptied {
                events.remove(&name);
            }
        }
    }
    write_settings(&path, &root)
}

// ==================== 别的客户端 ====================
//
// Cursor / Antigravity / GitHub Copilot 各有各的配置文件和事件名（见 `event_specs`）。
// 格式是照 KuroCat 的实现搬的 —— 三家的官方文档我们没有逐一核对，
// 所以装的时候只**追加**、卸载只删带 `HOOK_MARK` 的条目、坏 JSON 一律不覆盖：
// 就算格式有出入，最坏也只是「猫没反应」，不会把用户的配置弄坏。

/// hook 能装到哪些客户端里。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Target {
    Claude,
    Cursor,
    Antigravity,
    Copilot,
}

/// 全部客户端（设置页按这个顺序列）。
pub const TARGETS: [Target; 4] = [
    Target::Claude,
    Target::Cursor,
    Target::Antigravity,
    Target::Copilot,
];

/// Antigravity 的配置里，我们自己那一块的键名（只碰这一块，别人的不碰）。
const COMPANION_KEY: &str = "littlething-companion";

impl Target {
    /// 机器可读的代号（设置页的开关按它传回来）。
    pub fn key(self) -> &'static str {
        match self {
            Target::Claude => "claude",
            Target::Cursor => "cursor",
            Target::Antigravity => "antigravity",
            Target::Copilot => "copilot",
        }
    }

    /// 显示用的名字。
    pub fn label(self) -> &'static str {
        match self {
            Target::Claude => "Claude Code",
            Target::Cursor => "Cursor",
            Target::Antigravity => "Antigravity",
            Target::Copilot => "GitHub Copilot",
        }
    }

    /// 命令行 `--source` 的值（Claude Code 不带）。
    fn source_arg(self) -> Option<&'static str> {
        match self {
            Target::Claude => None,
            Target::Cursor => Some("Cursor"),
            Target::Antigravity => Some("Antigravity"),
            Target::Copilot => Some("Copilot"),
        }
    }

    /// 配置文件在哪。
    fn path(self) -> Option<PathBuf> {
        let home = home_dir()?;
        Some(match self {
            Target::Claude => home.join(".claude").join("settings.json"),
            Target::Cursor => home.join(".cursor").join("hooks.json"),
            Target::Antigravity => home.join(".gemini").join("config").join("hooks.json"),
            // Copilot 那个文件是我们专属的（文件名带 littlething），整份归我们管。
            Target::Copilot => home.join(".copilot").join("hooks").join("littlething.json"),
        })
    }

    /// 客户端装没装过（看它的配置目录在不在）。
    fn dir(self) -> Option<PathBuf> {
        let home = home_dir()?;
        Some(match self {
            Target::Claude => home.join(".claude"),
            Target::Cursor => home.join(".cursor"),
            Target::Antigravity => home.join(".gemini"),
            Target::Copilot => home.join(".copilot"),
        })
    }

    pub fn from_key(key: &str) -> Option<Target> {
        TARGETS.iter().copied().find(|t| t.key() == key)
    }

    fn invalid_reason(self) -> String {
        format!("{}SettingsInvalid", self.key())
    }

    fn missing_reason(self) -> String {
        format!("{}SettingsMissing", self.key())
    }

    fn info(self) -> HookInfo {
        match self {
            Target::Claude => hook_info(),
            other => foreign_info(other),
        }
    }

    fn install(self) -> Result<(), String> {
        match self {
            Target::Claude => install_hook(),
            other => install_foreign(other),
        }
    }

    fn uninstall(self) -> Result<(), String> {
        match self {
            Target::Claude => uninstall_hook(),
            other => uninstall_foreign(other),
        }
    }
}

/// 一个 handler 条目：`{type:"command", command, timeout}`。
///
/// Copilot 读的是 `powershell` / `bash` 字段（`command` 只是给人看的），
/// 两个都写上 —— 客户端用哪个都行。
fn handler_value(target: Target) -> Value {
    let cmd = hook_command_for(target);
    let mut handler = json!({ "type": "command", "command": cmd, "timeout": 5 });
    if target == Target::Copilot {
        let quoted = format!("'{}'", exe_path().replace('\'', "''"));
        handler["powershell"] = json!(format!("& {} --agent-hook --source Copilot", quoted));
        handler["bash"] = json!(cmd);
    }
    handler
}

/// 某个客户端要注册的事件：`(事件名, matcher, 要不要包一层 {matcher, hooks:[…]})`。
///
/// ⚠️ **故意不注册 PreToolUse**：Copilot 的 PreToolUse 是 fail-closed（hook 非零退出
///    会把工具调用拦下来），别的客户端也没必要在每次工具调用前多起一个进程。
///    「开始干活」靠用户提交提示词那个事件就够了。
fn event_specs(target: Target) -> &'static [(&'static str, Option<&'static str>, bool)] {
    match target {
        Target::Cursor => &[
            ("beforeSubmitPrompt", None, false),
            ("postToolUse", Some(".*"), false),
            ("postToolUseFailure", Some(".*"), false),
            ("stop", None, false),
        ],
        Target::Antigravity => &[
            ("SessionStart", None, false),
            ("PreInvocation", None, false),
            ("PostToolUse", Some("*"), true),
            ("Stop", None, false),
        ],
        Target::Copilot => &[
            ("UserPromptSubmit", None, false),
            ("PostToolUse", None, false),
            ("ErrorOccurred", None, false),
            ("Stop", None, false),
        ],
        Target::Claude => &[],
    }
}

/// 一个事件里要追加的那一条。
fn entry_for(target: Target, matcher: Option<&str>, grouped: bool) -> Value {
    let mut item = if grouped {
        json!({ "hooks": [handler_value(target)] })
    } else if target == Target::Cursor {
        // Cursor 的条目是平铺的：`{command, matcher?}`。
        json!({ "command": hook_command_for(target) })
    } else {
        handler_value(target)
    };
    if let Some(m) = matcher {
        item["matcher"] = json!(m);
    }
    item
}

/// 条目里的命令行（`command` / `bash` / `powershell` 任一个）。
fn entry_command(entry: &Value) -> Option<&str> {
    ["command", "bash", "powershell"]
        .iter()
        .find_map(|key| entry.get(key).and_then(|v| v.as_str()))
}

/// 这条是不是我们加的。
fn entry_is_ours(entry: &Value) -> bool {
    entry_command(entry)
        .map(|cmd| cmd.contains(HOOK_MARK))
        .unwrap_or(false)
}

/// 这一列里有没有我们的条目（含嵌套在 `hooks` 数组里的）。
fn list_has_ours(list: &[Value]) -> bool {
    list.iter().any(|item| {
        entry_is_ours(item)
            || item
                .get("hooks")
                .and_then(|h| h.as_array())
                .map(|nested| nested.iter().any(entry_is_ours))
                .unwrap_or(false)
    })
}

/// 把一列里我们加的条目删掉（兼容平铺的 `{command}` 和带 `hooks` 数组的组）。
///
/// `keep_command`：`Some(cmd)` 时保留命令**正好等于** cmd 的那条（已经装好了），
/// 别的（exe 换了位置的旧条目）删掉；`None` 全删。返回删没删。
fn strip_our_items(list: &mut Vec<Value>, keep_command: Option<&str>) -> bool {
    let keep = |entry: &Value| -> bool {
        if !entry_is_ours(entry) {
            return true;
        }
        match keep_command {
            Some(cmd) => entry_command(entry) == Some(cmd),
            None => false,
        }
    };
    let mut changed = false;
    for index in (0..list.len()).rev() {
        enum Act {
            Keep,
            Remove,
        }
        let act = {
            let item = &mut list[index];
            if let Some(nested) = item.get_mut("hooks").and_then(|h| h.as_array_mut()) {
                let before = nested.len();
                nested.retain(|entry| keep(entry));
                if nested.len() != before {
                    changed = true;
                }
                if nested.is_empty() {
                    Act::Remove
                } else {
                    Act::Keep
                }
            } else if keep(item) {
                Act::Keep
            } else {
                changed = true;
                Act::Remove
            }
        };
        if let Act::Remove = act {
            list.remove(index);
        }
    }
    changed
}

/// 往一个「事件 → 数组」的对象里，每个事件装一条。
fn install_into(
    block: &mut serde_json::Map<String, Value>,
    target: Target,
    invalid: &str,
) -> Result<(), String> {
    let command = hook_command_for(target);
    for (event, matcher, grouped) in event_specs(target) {
        let entry = block.entry(event.to_string()).or_insert_with(|| json!([]));
        if !entry.is_array() {
            return Err(invalid.to_string());
        }
        let Some(list) = entry.as_array_mut() else {
            return Err(invalid.to_string());
        };
        // exe 换了位置的旧条目先清掉，只留命令完全一样的那条。
        strip_our_items(list, Some(&command));
        if list_has_ours(list) {
            continue;
        }
        list.push(entry_for(target, *matcher, *grouped));
    }
    Ok(())
}

/// 第一次动别人的文件之前先备份一份（只备一次，不覆盖已有的备份）。
fn backup_once(path: &Path) -> Result<(), String> {
    if path.exists() {
        let backup = backup_path(path);
        if !backup.exists() {
            fs::copy(path, &backup).map_err(|_| "hookInstallFailed".to_string())?;
        }
    }
    Ok(())
}

/// 给 Cursor / Antigravity / Copilot 装 hook。
fn install_foreign(target: Target) -> Result<(), String> {
    let path = target.path().ok_or_else(|| "homeUnknown".to_string())?;
    let invalid = target.invalid_reason();
    let mut root: Value = match fs::read_to_string(&path) {
        Ok(text) => {
            // ⚠️ 不是合法 JSON 就直接报错 —— 绝不覆盖用户的文件。
            let value: Value = serde_json::from_str(&text).map_err(|_| invalid.clone())?;
            if !value.is_object() {
                return Err(invalid);
            }
            value
        }
        Err(_) => json!({}),
    };

    if target == Target::Copilot {
        // 这个文件是我们专属的，整份重写（没有别人的东西可丢）。
        let mut hooks = serde_json::Map::new();
        for (event, matcher, grouped) in event_specs(target) {
            hooks.insert(
                event.to_string(),
                json!([entry_for(target, *matcher, *grouped)]),
            );
        }
        root = json!({ "version": 1, "hooks": Value::Object(hooks) });
    } else {
        backup_once(&path)?;
        let Some(obj) = root.as_object_mut() else {
            return Err(invalid);
        };
        match target {
            Target::Cursor => {
                obj.entry("version".to_string()).or_insert(json!(1));
                let hooks = obj.entry("hooks".to_string()).or_insert_with(|| json!({}));
                if !hooks.is_object() {
                    return Err(invalid);
                }
                if let Some(events) = hooks.as_object_mut() {
                    install_into(events, target, &invalid)?;
                }
            }
            Target::Antigravity => {
                let block = obj
                    .entry(COMPANION_KEY.to_string())
                    .or_insert_with(|| json!({}));
                if !block.is_object() {
                    return Err(invalid);
                }
                if let Some(events) = block.as_object_mut() {
                    install_into(events, target, &invalid)?;
                }
            }
            _ => {}
        }
    }
    write_settings(&path, &root)
}

/// 从 Cursor / Antigravity / Copilot 卸 hook（别人的条目不动）。
fn uninstall_foreign(target: Target) -> Result<(), String> {
    let path = target.path().ok_or_else(|| "homeUnknown".to_string())?;
    // 文件本来就不在 —— 没什么可卸的，当成功（幂等）。
    let Ok(text) = fs::read_to_string(&path) else {
        return Ok(());
    };
    if target == Target::Copilot {
        // 专属文件，直接删掉。
        let _ = fs::remove_file(&path);
        return Ok(());
    }
    let invalid = target.invalid_reason();
    let mut root: Value = serde_json::from_str(&text).map_err(|_| invalid.clone())?;
    let Some(obj) = root.as_object_mut() else {
        return Err(invalid);
    };
    match target {
        Target::Cursor => {
            if let Some(events) = obj.get_mut("hooks").and_then(|h| h.as_object_mut()) {
                let names: Vec<String> = events.keys().cloned().collect();
                let mut changed = false;
                for name in names {
                    let mut emptied = false;
                    if let Some(list) = events.get_mut(&name).and_then(|g| g.as_array_mut()) {
                        changed |= strip_our_items(list, None);
                        emptied = list.is_empty();
                    }
                    if emptied {
                        events.remove(&name);
                    }
                }
                if changed && events.is_empty() {
                    obj.remove("hooks");
                }
            }
        }
        Target::Antigravity => {
            // 只碰我们自己那一块。
            if let Some(block) = obj.get_mut(COMPANION_KEY).and_then(|b| b.as_object_mut()) {
                let names: Vec<String> = block.keys().cloned().collect();
                for name in names {
                    let mut emptied = false;
                    if let Some(list) = block.get_mut(&name).and_then(|g| g.as_array_mut()) {
                        strip_our_items(list, None);
                        emptied = list.is_empty();
                    }
                    if emptied {
                        block.remove(&name);
                    }
                }
                if block.is_empty() {
                    obj.remove(COMPANION_KEY);
                }
            }
        }
        _ => {}
    }
    write_settings(&path, &root)
}

/// 值里任何地方有没有我们的命令行。
fn value_has_mark(value: &Value) -> bool {
    match value {
        Value::String(s) => s.contains(HOOK_MARK),
        Value::Array(list) => list.iter().any(value_has_mark),
        Value::Object(map) => map.values().any(value_has_mark),
        _ => false,
    }
}

/// 别的客户端的安装情况。
fn foreign_info(target: Target) -> HookInfo {
    let Some(path) = target.path() else {
        return HookInfo {
            supported: false,
            installed: false,
            settings_path: String::new(),
            reason: "homeUnknown".to_string(),
        };
    };
    let shown = display_path(&path);
    let Ok(text) = fs::read_to_string(&path) else {
        // 文件不在：客户端的目录在的话还是能装（很多人压根没建过 hooks.json）。
        let supported = target.dir().map(|dir| dir.is_dir()).unwrap_or(false);
        return HookInfo {
            supported,
            installed: false,
            settings_path: shown,
            reason: target.missing_reason(),
        };
    };
    let Ok(root) = serde_json::from_str::<Value>(&text) else {
        return HookInfo {
            supported: false,
            installed: false,
            settings_path: shown,
            reason: target.invalid_reason(),
        };
    };
    HookInfo {
        supported: true,
        installed: value_has_mark(&root),
        settings_path: shown,
        reason: String::new(),
    }
}

/// 某个客户端的配置文件该长什么样（给「复制提示词」用）。
fn template_for(target: Target) -> String {
    let mut hooks = serde_json::Map::new();
    for (event, matcher, grouped) in event_specs(target) {
        hooks.insert(
            event.to_string(),
            json!([entry_for(target, *matcher, *grouped)]),
        );
    }
    let value = match target {
        // Antigravity 是并进已有文件里的一块，不是整个文件。
        Target::Antigravity => json!({ COMPANION_KEY: Value::Object(hooks) }),
        _ => json!({ "version": 1, "hooks": Value::Object(hooks) }),
    };
    serde_json::to_string_pretty(&value).unwrap_or_default()
}

// ==================== Tauri 命令 ====================

/// 把「hook 情况」和「当前状态」拼成设置页要的那个结构。
fn status_of(app: &AppHandle) -> AgentStatus {
    let info = hook_info();
    let snapshot = app
        .try_state::<Arc<AgentHub>>()
        .map(|state| state.inner().snapshot())
        .unwrap_or_else(|| AgentStatePayload {
            state: AgentState::Idle,
            session_id: String::new(),
            sessions: 0,
            detail: String::new(),
            source: SOURCE.to_string(),
            at: now_ms(),
            session_list: Vec::new(),
            text: None,
        });
    AgentStatus {
        supported: info.supported,
        installed: info.installed,
        settings_path: info.settings_path,
        reason: info.reason,
        state: snapshot.state,
        sessions: snapshot.sessions,
        targets: TARGETS
            .iter()
            .map(|target| {
                let i = target.info();
                TargetStatus {
                    key: target.key().to_string(),
                    label: target.label().to_string(),
                    supported: i.supported,
                    installed: i.installed,
                    settings_path: i.settings_path,
                    reason: i.reason,
                }
            })
            .collect(),
    }
}

/// 把某个会话的窗口提到前台（「带路」）。
///
/// 返回 `{ ok, reason }`：`reason` 是机器可读代号（`noSession` / `noPid` /
/// `noWindow` / `notForeground` / `unsupported`），不是给人看的句子。
#[tauri::command]
pub fn agent_jump(app: AppHandle, session_id: String) -> crate::agent_window::JumpResult {
    let pid = app
        .try_state::<Arc<AgentHub>>()
        .and_then(|hub| hub.owner_pid_of(&session_id));
    let Some(pid) = pid else {
        return crate::agent_window::JumpResult::fail("noSession");
    };
    let result = crate::agent_window::jump(pid);
    log(&format!(
        "agent: jump [{}] pid={} -> ok={} reason={}",
        short_id(&session_id),
        pid,
        result.ok,
        result.reason
    ));
    if !result.ok && result.reason == "noWindow" {
        // 窗口找不到了（比如 agent 跑在 WSL / 容器 / SSH 里）：退到设置页的收件箱。
        crate::create_settings_window_with(
            &app,
            Some(serde_json::json!({ "open": "inbox", "sessionId": session_id })),
        );
    }
    result
}

/// 设置页问：收件箱里现在有什么（「还需要你」）。
#[tauri::command]
pub fn inbox_list(app: AppHandle) -> crate::ledger::Inbox {
    app.try_state::<Arc<AgentHub>>()
        .map(|hub| hub.ledger().inbox())
        .unwrap_or_default()
}

/// 用户在设置页说「结掉了」。
///
/// `how` 是机器可读代号（账本那边有白名单，认不出的按 `false` 退回去）：
/// `handled`（用户在设置页说「结掉」）、`seen`（自动：窗口被切到前台了）、
/// `jumped`（点了驻留气泡、真的跳过去了）。结掉的条目从收件箱消失，账本里留着。
#[tauri::command]
pub fn inbox_resolve(app: AppHandle, id: String, how: String) -> bool {
    let Some(hub) = app.try_state::<Arc<AgentHub>>() else {
        return false;
    };
    let done = hub.ledger().resolve(&id, &how, now_ms());
    if done {
        log(&format!("agent: inbox [{}] {} (by user)", short_id(&id), how));
        let _ = app.emit("agent:inbox", hub.ledger().inbox());
    }
    done
}

/// 打开设置页的收件箱（开机气泡 / 右键菜单那一项都走这里）。
#[tauri::command]
pub fn inbox_open(app: AppHandle) {
    crate::create_settings_window_with(&app, Some(json!({ "open": "inbox" })));
}

/// 设置页问：装没装、装在哪、现在什么状态。
#[tauri::command]
pub fn agent_status(app: AppHandle) -> AgentStatus {
    status_of(&app)
}

/// 装 hook（带备份）。
///
/// `target`：`claude` / `cursor` / `antigravity` / `copilot`；不传 = 全装。
///
/// 出错时返回**机器可读的原因码**（`<客户端>SettingsMissing` /
/// `<客户端>SettingsInvalid` / `hookInstallFailed` / `unknownTarget`），
/// 前端负责翻成人话。
#[tauri::command]
pub fn agent_install_hook(app: AppHandle, target: Option<String>) -> Result<AgentStatus, String> {
    match target.as_deref() {
        Some(key) => Target::from_key(key)
            .ok_or_else(|| "unknownTarget".to_string())?
            .install()?,
        None => {
            // Claude Code 那一路照旧（没目录也建）；
            // 别的客户端只在它自己的目录已经存在时才装 ——
            // 用户没装 Cursor，就不该给他凭空造一个 ~/.cursor。
            let mut first_err: Option<String> = None;
            for t in TARGETS {
                if t != Target::Claude && !t.info().supported {
                    continue;
                }
                if let Err(e) = t.install() {
                    first_err.get_or_insert(e);
                }
            }
            if let Some(e) = first_err {
                return Err(e);
            }
        }
    }
    Ok(status_of(&app))
}

/// 卸 hook（只删我们自己加的那些）。
///
/// `target` 同上；不传 = 全卸（没装的当成功，幂等）。
#[tauri::command]
pub fn agent_uninstall_hook(app: AppHandle, target: Option<String>) -> Result<AgentStatus, String> {
    match target.as_deref() {
        Some(key) => Target::from_key(key)
            .ok_or_else(|| "unknownTarget".to_string())?
            .uninstall()?,
        None => {
            let mut first_err: Option<String> = None;
            for t in TARGETS {
                if let Err(e) = t.uninstall() {
                    first_err.get_or_insert(e);
                }
            }
            if let Some(e) = first_err {
                return Err(e);
            }
        }
    }
    Ok(status_of(&app))
}

/// 「复制提示词」用的一段话：把三家客户端该怎么配写清楚，交给 AI 去装。
///
/// 给的是**当前这台机器**上的真实命令（exe 路径），AI 照抄就行。
#[tauri::command]
pub fn agent_prompt_for_ai(lang: String) -> String {
    let en = lang == "en";
    let mut out = String::new();
    if en {
        out.push_str(
            "Please add the LittleThing (小叽) desktop-pet status hooks to the AI coding clients below.\n\n\
             Rules: read each config file (create it if missing), **merge** the entries below into it, \
             do not touch any existing entries, and keep the command strings exactly as they are.\n\n",
        );
    } else {
        out.push_str(
            "请在下面几个 AI 编程客户端里配置小叽（LittleThing 桌面宠）的状态 hook。\n\n\
             做法：读取每个配置文件（不存在就创建），把下面的条目**合并**进去；\
             不要动文件里已有的其它条目；命令字符串保持原样，一个字都别改。\n\n",
        );
    }
    for target in [Target::Cursor, Target::Antigravity, Target::Copilot] {
        let path = display_path(&target.path().unwrap_or_default());
        out.push_str(&format!(
            "### {} — {}\n```json\n{}\n```\n\n",
            target.label(),
            path,
            template_for(target)
        ));
    }
    if en {
        out.push_str("Tell me the result when you are done.\n");
    } else {
        out.push_str("配好之后告诉我结果。\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(state: AgentState, seq: u64) -> SessionRecord {
        SessionRecord {
            state,
            detail: String::new(),
            at: 0,
            seq,
            done_since: None,
            owner_pid: None,
            last_event: Instant::now(),
            text: None,
            expires_at: None,
            source: String::new(),
            project: String::new(),
            waiting_since: None,
            no: None,
        }
    }

    #[test]
    fn project_label_keeps_only_the_last_segment() {
        assert_eq!(
            project_label("D:\\code\\git\\littlething-desktop"),
            "littlething-desktop"
        );
        assert_eq!(project_label("/home/me/projects/my-app/"), "my-app");
        assert_eq!(project_label("/home/me/projects/my-app"), "my-app");
        assert_eq!(project_label("my-app"), "my-app");
        // 根目录 / 盘符 / 空串：认不出来就空串（前端退回显示会话 id 的尾巴）。
        assert_eq!(project_label("/"), "");
        assert_eq!(project_label("C:\\"), "");
        assert_eq!(project_label(""), "");
        // 超长截到 40 个字符。
        let long = "a".repeat(60);
        assert_eq!(project_label(&format!("/x/{}", long)), "a".repeat(40));
    }

    #[test]
    fn session_list_puts_what_needs_you_first() {
        let mut inner = HubInner {
            sessions: HashMap::new(),
            token: String::new(),
            seq: 0,
        };
        inner.sessions.insert("done".into(), rec(AgentState::Done, 5));
        inner
            .sessions
            .insert("working".into(), rec(AgentState::Working, 4));
        inner
            .sessions
            .insert("waiting".into(), rec(AgentState::Waiting, 1));
        inner
            .sessions
            .insert("error".into(), rec(AgentState::Error, 2));
        inner.sessions.insert("idle".into(), rec(AgentState::Idle, 9));

        let payload = snapshot_locked(&inner);
        let order: Vec<&str> = payload
            .session_list
            .iter()
            .map(|s| s.session_id.as_str())
            .collect();
        // 等待 > 报错 > 干活 > 完成；idle 不进列表。
        assert_eq!(order, vec!["waiting", "error", "working", "done"]);
        assert_eq!(payload.sessions, 4);
        // 全局状态还是跟「最近有动静」走（seq 最大的非 idle），没被排序带跑。
        assert_eq!(payload.state, AgentState::Done);
    }

    #[test]
    fn waiting_since_is_set_once_and_cleared() {
        let hub = AgentHub::new("t".into(), Arc::new(Ledger::detached()));
        // 直接比表里的**单调时钟**起点。`since` 是拿墙上时钟减出来的，
        // 拿它比较会被「墙上时钟和单调时钟不同步」晃到 —— 第一版就是这么挂的。
        let start = |hub: &AgentHub| {
            lock(&hub.inner)
                .sessions
                .get("s")
                .and_then(|rec| rec.waiting_since)
        };
        hub.record("s", "PreToolUse", AgentState::Working, "", None, "claude", "proj");
        assert!(start(&hub).is_none());
        let first = hub
            .record("s", "Notification", AgentState::Waiting, "", None, "claude", "proj")
            .session_list[0]
            .since;
        assert!(first.is_some());
        let t0 = start(&hub).expect("进了 waiting 就该记起点");
        std::thread::sleep(Duration::from_millis(5));
        // 同一个确认框又提醒了一遍：起点不重置（等了多久从第一次问算起）。
        hub.record("s", "Notification", AgentState::Waiting, "", None, "claude", "proj");
        assert_eq!(start(&hub), Some(t0));
        // 离开 waiting：清掉。
        let out = hub
            .record("s", "Notification", AgentState::Waiting, "", None, "claude", "proj");
        assert!(out.session_list[0].since.is_some());
        let out = hub
            .record("s", "PreToolUse", AgentState::Working, "", None, "claude", "")
            .session_list[0]
            .since;
        assert!(out.is_none());
        assert!(start(&hub).is_none());
        // 这次没带 cwd：项目名沿用上次的，不丢。
        assert_eq!(hub.snapshot().session_list[0].project, "proj");
    }

    #[test]
    fn hub_feeds_the_ledger() {
        let ledger = Arc::new(Ledger::detached());
        let hub = AgentHub::new("t".into(), ledger.clone());
        hub.record(
            "s",
            "UserPromptSubmit",
            AgentState::Working,
            "",
            None,
            "claude",
            "proj",
        );
        hub.record(
            "s",
            "PreToolUse",
            AgentState::Working,
            "Bash",
            None,
            "claude",
            "proj",
        );
        hub.record(
            "s",
            "PostToolUseFailure",
            AgentState::Error,
            "",
            None,
            "claude",
            "proj",
        );
        hub.record(
            "s",
            "Notification",
            AgentState::Waiting,
            "",
            Some(u32::MAX), // 不存在的 PID：tick 会当成「属主进程没了」
            "claude",
            "proj",
        );
        let list = ledger.list();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].prompts, 1);
        assert_eq!(list[0].tools, 1);
        assert_eq!(list[0].errors, 1);
        assert_eq!(list[0].tools_used.get("Bash"), Some(&1));
        assert_eq!(list[0].last_state, "waiting");
        assert_eq!(list[0].project, "proj");
        assert!(list[0].ended_at.is_none());

        // 外部来源（MCP）的气泡不进账本：它们是一次性的通知，没有会话生命周期。
        hub.record_external("mcp:x", AgentState::Waiting, Some("hi".into()), None, "");
        assert_eq!(ledger.list().len(), 1);

        // tick 把它收成 idle（属主进程没了）：账本冻结、记下结束时刻，
        // 但 `last_state` 留着「还在等你」。
        hub.tick();
        let list = ledger.list();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].last_state, "waiting");
        assert!(list[0].ended_at.is_some());
    }
}
