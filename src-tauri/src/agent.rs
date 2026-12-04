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
// ⚠️ 为什么只取三个字段：
//    hook 的 stdin 里可能有 prompt、tool_input、tool_response
//    （用户的代码和对话内容）。我们**只取状态**：事件名、会话 id、工具名。
//    其余字段既不解析（serde 直接忽略），也不落盘，更不转发。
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

/// 应用的 identifier —— 必须跟 `tauri.conf.json` 里的 `identifier` 一致。
///
/// ⚠️ 为什么这里要手写一份：
///    hook 进程是一个**独立的进程**，它没有 `AppHandle`，
///    拿不到 tauri 的路径解析（`app.path().app_data_dir()`）。
///    而 app 侧和 hook 侧必须算出**同一个**目录，
///    否则 hook 永远找不到 `agent-ipc.json`。
///    所以这里照抄 tauri 的规则（`dirs::data_dir()` + identifier）：
///      Windows → %APPDATA%\com.workbuddy.littlething.cat
///      macOS   → ~/Library/Application Support/com.workbuddy.littlething.cat
///      Linux   → ~/.local/share/com.workbuddy.littlething.cat
const APP_IDENTIFIER: &str = "com.workbuddy.littlething.cat";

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

/// 不知道属主进程时，一个会话多久没有任何事件就算「多半已经死了」（秒）。
///
/// 只有拿不到属主 PID 的时候才用这条 —— 拿得到的话看进程在不在就够了。
const STALE_UNKNOWN_SECS: u64 = 30 * 60;

/// 知道属主进程还活着时的兜底（秒）。
///
/// 防的是 **PID 被别的进程复用**：那时我们会一直以为「它还活着」。
/// 两小时足够把这种误判也清掉，又不至于把正常的长任务（比如挂着一个等确认的
/// 权限框去吃饭）误判成死了。
const STALE_BACKSTOP_SECS: u64 = 2 * 60 * 60;

/// 找属主进程时要跳过的「中间层」（不含扩展名、小写）。
const SHELL_NAMES: [&str; 15] = [
    "cmd", "powershell", "pwsh", "sh", "bash", "zsh", "dash", "fish", "ksh", "conhost",
    "openconsole", "env", "timeout", "xargs", "login",
];

/// 可能是 Claude Code 本体的进程名（不含扩展名、小写）。
///
/// ⚠️ 为什么只认这几个：认错属主的代价是**把活着的会话误判成死了**
/// （猫在干活时突然什么都不演了）；认不出来的代价只是退回「30 分钟没动静才算死」
/// 那条兜底 —— 也就是修之前的行为。所以宁可认不出，也不要乱认。
const OWNER_NAMES: [&str; 5] = ["claude", "node", "nodejs", "bun", "deno"];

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
/// 规格 `docs/agent-companion.md` 第二节的表，一个字都不能差。
/// 认不出来的事件返回 `None` —— **一律忽略**，不记账、不广播。
pub fn state_for_event(event: &str) -> Option<AgentState> {
    match event {
        "SessionStart" => Some(AgentState::Working),
        "UserPromptSubmit" => Some(AgentState::Working),
        "PreToolUse" => Some(AgentState::Working),
        "PostToolUse" => Some(AgentState::Thinking),
        "PostToolUseFailure" => Some(AgentState::Error),
        "Notification" => Some(AgentState::Waiting),
        "Stop" => Some(AgentState::Done),
        "SubagentStop" => Some(AgentState::Thinking),
        "SessionEnd" => Some(AgentState::Idle),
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
}

impl AgentHub {
    fn new(token: String) -> Self {
        Self {
            inner: Mutex::new(HubInner {
                sessions: HashMap::new(),
                token,
                seq: 0,
            }),
        }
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
    fn record(
        &self,
        session_id: &str,
        state: AgentState,
        detail: &str,
        owner_pid: Option<u32>,
    ) -> AgentStatePayload {
        let mut inner = lock(&self.inner);
        inner.seq = inner.seq.wrapping_add(1);
        let seq = inner.seq;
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
                last_event: Instant::now(),
            });
        entry.state = state;
        entry.detail = detail.to_string();
        entry.at = now_ms();
        entry.seq = seq;
        entry.last_event = Instant::now();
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
        snapshot_locked(&inner)
    }

    /// 当前全局快照。
    fn snapshot(&self) -> AgentStatePayload {
        let inner = lock(&self.inner);
        snapshot_locked(&inner)
    }

    /// 每秒调一次：把「其实已经结束了」的会话收成 `idle`。有变化才返回 Some。
    ///
    /// 三条规则（按顺序）：
    ///   1. `done` 超过 8 秒 → idle（庆祝完就放下牌子）；
    ///   2. **属主进程没了** → idle。Claude Code 被直接关掉（任务管理器杀掉、
    ///      终端整个关掉）时 `SessionEnd` 根本来不及发 —— 这个会话就会永远停在
    ///      thinking / working，全局状态被它一直占着。用户看到的就是
    ///      「明明没在对话，猫却一直在思考中」。
    ///   3. 太久没有任何事件 → idle（兜底：拿不到属主 PID，或者 PID 被别的进程复用了）。
    fn tick(&self) -> Option<AgentStatePayload> {
        let mut inner = lock(&self.inner);
        let mut changed = false;
        for (id, rec) in inner.sessions.iter_mut() {
            if rec.state == AgentState::Idle {
                continue;
            }
            let done_expired = rec.state == AgentState::Done
                && rec
                    .done_since
                    .map(|t| t.elapsed() >= Duration::from_secs(DONE_FALLBACK_SECS))
                    .unwrap_or(false);
            let stale_after = if rec.owner_pid.is_some() {
                STALE_BACKSTOP_SECS
            } else {
                STALE_UNKNOWN_SECS
            };
            let why = if done_expired {
                "done"
            } else if rec.owner_pid.map(|pid| !process_alive(pid)).unwrap_or(false) {
                "owner-gone"
            } else if rec.last_event.elapsed() >= Duration::from_secs(stale_after) {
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
            rec.detail.clear();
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
        })
        .collect();
    session_list.sort_by(|a, b| b.seq.cmp(&a.seq));
    session_list.truncate(MAX_SESSION_LIST);

    match best {
        Some((id, rec)) => AgentStatePayload {
            state: rec.state,
            session_id: id.clone(),
            sessions,
            detail: rec.detail.clone(),
            source: SOURCE.to_string(),
            at: rec.at,
            session_list,
        },
        None => AgentStatePayload {
            state: AgentState::Idle,
            session_id: String::new(),
            sessions,
            detail: String::new(),
            source: SOURCE.to_string(),
            at: now_ms(),
            session_list,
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

/// 生成 32 位随机 hex（16 字节）当 socket 令牌。
///
/// ⚠️ 不用 rand —— 这个 crate 不许加依赖。
///    `RandomState` 的种子来自操作系统（每次新建都不一样），
///    SipHash 的输出拿来当令牌够用了：它只是用来挡「本机别的进程乱连我们的 socket」。
fn random_token() -> String {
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
    let hub = Arc::new(AgentHub::new(token.clone()));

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
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_millis(1000));
            if let Some(payload) = hub.tick() {
                let _ = app.emit("agent:state", payload);
            }
        });
    }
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
    // 认不出来的事件一律忽略（规格第二节的表）。
    let Some(state) = state_for_event(event) else {
        return;
    };
    let session_id = value.get("session_id").and_then(|v| v.as_str()).unwrap_or("");
    let detail = value.get("detail").and_then(|v| v.as_str()).unwrap_or("");
    let pid = value
        .get("pid")
        .and_then(|v| v.as_u64())
        .filter(|v| *v > 0 && *v <= u32::MAX as u64)
        .map(|v| v as u32);
    log(&format!(
        "agent: {} [{}] -> {:?} pid={}",
        event,
        short_id(session_id),
        state,
        pid.map(|p| p.to_string()).unwrap_or_else(|| "?".into())
    ));
    let payload = hub.record(session_id, state, detail, pid);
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
/// ⚠️ **只声明这三个字段**：
///    serde 的 derive 会把没声明的字段直接丢掉 —— prompt、tool_input、
///    tool_response 这些内容既不会被读进内存，也不会落盘。
#[derive(Deserialize)]
struct HookPayload {
    #[serde(rename = "hook_event_name")]
    hook_event_name: Option<String>,
    #[serde(rename = "session_id")]
    session_id: Option<String>,
    #[serde(rename = "tool_name")]
    tool_name: Option<String>,
}

/// hook 进程的主流程。
///
/// ⚠️ **任何一步失败都直接返回**（外层 `exit(0)`）：
///    读不到 stdin、文件没了、连不上 socket、JSON 坏了 —— 一律安静退出。
///    往 stderr 吐一个字都会让 Claude Code 把错误显示给用户。
pub fn run_hook_mode() {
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
    let session_id = payload.session_id.unwrap_or_default();
    let detail = payload.tool_name.unwrap_or_default();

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
        // 属主进程（Claude Code 本体）的 PID —— app 那边靠它判断
        // 「这个会话是不是其实已经死了」（见 AgentHub::tick）。
        "pid": owner_pid(),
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
mod proc_probe {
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
    fn table() -> HashMap<u32, (u32, String)> {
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
    let exe = std::env::current_exe()
        .ok()
        .and_then(|p| p.to_str().map(|s| s.to_string()))
        .unwrap_or_default();
    format!("\"{}\" {}", exe, HOOK_MARK)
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
        });
    AgentStatus {
        supported: info.supported,
        installed: info.installed,
        settings_path: info.settings_path,
        reason: info.reason,
        state: snapshot.state,
        sessions: snapshot.sessions,
    }
}

/// 设置页问：装没装、装在哪、现在什么状态。
#[tauri::command]
pub fn agent_status(app: AppHandle) -> AgentStatus {
    status_of(&app)
}

/// 装 hook（带备份）。
///
/// 出错时返回**机器可读的原因码**（`claudeSettingsMissing` /
/// `claudeSettingsInvalid` / `hookInstallFailed`），前端负责翻成人话。
#[tauri::command]
pub fn agent_install_hook(app: AppHandle) -> Result<AgentStatus, String> {
    install_hook()?;
    Ok(status_of(&app))
}

/// 卸 hook（只删我们自己加的那些）。
#[tauri::command]
pub fn agent_uninstall_hook(app: AppHandle) -> Result<AgentStatus, String> {
    uninstall_hook()?;
    Ok(status_of(&app))
}
