//! MCP 服务端 —— 让 AI 助手读写小叽的皮肤、设置、状态和动作。
//!
//! ## 这是什么
//!
//! 一个只监听 `127.0.0.1` 的 HTTP 服务（`POST /mcp`），说的是 MCP 的
//! JSON-RPC 2.0 方言：AI 客户端连上来就能列出猫、改皮肤、读写设置、
//! 上报状态、触发动作。另有一条 stdio 通道（`run_stdio`），给
//! 「把小叽当成子进程拉起来」的客户端用。
//!
//! ## 为什么是手写的
//!
//! 不想为它加依赖（`rmcp` / `axum` / `hyper` 都要拖一串 crate 进来，
//! Tauri 的编译时间和包体积都跟着涨）。MCP 的 HTTP 传输层本来就只有
//! 「读一个 JSON、返回一个 JSON」这么点事，标准库足够。
//!
//! ## 安全边界
//!
//! 只绑 loopback，并且**要令牌**：`start()` 生成一个令牌写进
//! `<数据目录>/mcp.json`，每个请求都得带 `Authorization: Bearer <令牌>`
//! （`/health` 除外，它只回 `{"ok":true}`）；带 `Origin` 头的请求一律 403
//! —— 那是浏览器发来的跨站请求，本机的 MCP 客户端不发这个头。
//! ⚠️ 令牌挡的是「本机别的进程 / 浏览器页面乱连」，不是防人：读得到
//!    `mcp.json` 的进程就等于拿到令牌。所以别把端口转发出去，也别把带令牌的
//!    配置发给别人。
//! ⚠️ 外面来的东西一律当不可信：JSON 交给 `serde_json` 解析（解析失败回
//!    `-32700`），字段逐个校验，**没有一处 `unwrap()` 落在外部输入上**。
//!    皮肤颜色必须是 `#rgb` / `#rrggbb` —— 坏颜色会让前端的 `THREE.Color.set()`
//!    抛异常，把整只猫带走（见 CLAUDE.md 第 4 条）。

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::OnceLock;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};

use crate::agent::AgentState;
use crate::config::{read_skins, write_skins};

// ==================== 常量 ====================

/// 默认端口。
///
/// ⚠️ 改了要同步改文档和客户端配置 —— 客户端是照着这个端口连的。
pub const DEFAULT_PORT: u16 = 27420;

/// MCP 协议版本（`initialize` 里报的那个）。
const PROTOCOL_VERSION: &str = "2024-11-05";

/// 单个连接的读写超时。
///
/// ⚠️ 为什么必须有：不设的话，一个连上来又什么都不发的客户端会把这根线程
///    永远挂住 —— 挂几根就白占几根线程。20 秒足够一个正常的 MCP 客户端
///    （它连上就发 `initialize`），又不会让空闲连接堆积。
const IO_TIMEOUT: Duration = Duration::from_secs(20);

/// 请求头最多多少字节。
const MAX_HEADER_BYTES: usize = 16 * 1024;

/// 请求体最多多少字节。
///
/// 皮肤里可以带 PNG 贴图（base64 data URL），一张 512×512 就是几十 KB，
/// 所以给得宽一点；但不能无上限 —— 内存是别人的。
const MAX_BODY_BYTES: usize = 16 * 1024 * 1024;

/// 非阻塞 accept 的轮询间隔。
const ACCEPT_POLL: Duration = Duration::from_millis(50);

/// 内置皮肤（id, 名字）。
///
/// ⚠️ 这张表跟 `frontend/src/skins.ts` 里的 `COATS` 是一一对应的 ——
///    那边改了这里也要改，否则 `list_cats` 会漏猫或者多报一只。
///    放在后端是因为 MCP 的工具是在 Rust 里回答的，前端那棵树够不着。
const BUILTIN_COATS: [(&str, &str); 10] = [
    ("jiba", "叽吧猫"),
    ("tuxedo", "奶牛猫"),
    ("orange", "橘猫"),
    ("tabby", "狸花猫"),
    ("calico", "三花猫"),
    ("white", "白猫"),
    ("blue", "蓝灰猫"),
    ("rune", "符文猫"),
    ("yuanshou", "元首猫"),
    ("christmas", "圣诞猫"),
];

/// 花纹名（`pattern` 字段里能出现的词）。
///
/// `pattern` 是一个**字符串**，前端用「包不包含某个词」来判断要不要画那种花纹，
/// 所以一个皮肤可以同时带好几种（`"calico tabby"`）。
const PATTERNS: [&str; 6] = ["tuxedomask", "tabby", "calico", "rune", "swept", "christmas"];

/// 颜色字段（值必须是 `#rgb` / `#rrggbb`）。
const COLOR_KEYS: [&str; 17] = [
    "fur", "patch", "line", "eye", "whisker", "whiskerOut", "stripe", "inner", "tail",
    "patchA", "patchB", "runeBase", "runeInk", "runeGlow", "ink", "browInk", "shade",
];

/// 体型字段（key, 最小, 最大, 默认）—— 跟 `frontend/src/skins.ts` 的 `SHAPE` 一致。
///
/// ⚠️ 同 `BUILTIN_COATS`：那边改了这里也要改。
const SHAPE: [(&str, f64, f64, f64); 19] = [
    ("headSize", 0.75, 1.5, 0.86),
    ("headW", 0.8, 1.35, 0.94),
    ("headH", 0.75, 1.25, 1.01),
    ("neck", -0.3, 0.3, 0.02),
    ("neckW", 0.8, 2.2, 1.31),
    ("earSize", 0.5, 1.6, 1.05),
    ("earSpread", 0.6, 1.4, 0.95),
    ("eyeSize", 0.6, 1.8, 1.2),
    ("eyeSpread", 0.6, 1.5, 0.9),
    ("eyeY", -0.25, 0.4, 0.31),
    ("eyeTilt", -0.7, 0.7, -0.08),
    ("bodyW", 0.7, 1.5, 0.86),
    ("bodyH", 0.8, 1.3, 0.98),
    ("legThick", 0.5, 1.7, 0.97),
    ("legGap", 0.5, 1.8, 1.0),
    ("footSize", 0.6, 1.7, 0.89),
    ("tailThick", 0.4, 1.7, 0.73),
    ("shoulderW", 0.8, 1.6, 1.15),
    ("whiskY", -0.15, 0.25, 0.08),
];

/// 腿的键：新的四条腿 + 老版本留下的左右两条（前端两种都认）。
const LEG_KEYS: [&str; 6] = ["FL", "FR", "HL", "HR", "L", "R"];

/// 能触发的动作（前端 `pet:action` 认的名字）。
const ACTIONS: [&str; 10] = [
    "happy", "pet", "angry", "boop", "chin", "dizzy", "curious", "sleep", "wake", "tail_pat",
];

/// 状态名（`set_agent_status` 的 `status`）。
const STATUSES: [&str; 6] = ["working", "thinking", "waiting", "done", "error", "idle"];

/// 气泡文字最多多少个字符。
const TEXT_MAX_CHARS: usize = 72;

/// id / source 最多多少个字符。
const ID_MAX_CHARS: usize = 64;

/// source 最多多少个字符（会话 id 是 `mcp:<source>`，别让它太长）。
const SOURCE_MAX_CHARS: usize = 32;

/// 上报的 `cwd` / `workspaceRoot` 最多多少个字符 —— 反正只留最后一段，长路径截掉即可。
const CWD_MAX_CHARS: usize = 512;

// ==================== 运行状态 ====================

/// 服务在不在跑（`start` 成功之后为 true，`stop` 之后立刻为 false）。
static RUNNING: AtomicBool = AtomicBool::new(false);

/// 让 accept 线程自己退出。
///
/// ⚠️ 为什么不用「关掉 listener」：`TcpListener` 没有 shutdown，
///    阻塞在 `accept()` 上的线程永远醒不过来。改成非阻塞 + 轮询这个标志，
///    代价是每 50ms 醒一次（可以忽略）。
static STOP: AtomicBool = AtomicBool::new(false);

/// 实际绑上的端口（`start` 里从 listener 读出来，测试里可能不是默认端口）。
static PORT: AtomicU16 = AtomicU16::new(DEFAULT_PORT);

/// 鉴权令牌（`start()` 里生成，整个进程只生成一次）。
///
/// `OnceLock`：没起过服务就是 `None` —— 那时候任何请求都 401（默认关门）。
/// 进程内停掉再起**不换**令牌（用户只是开关了一下设置，不用重新贴配置）；
/// 下次启动小叽才换。
static TOKEN: OnceLock<String> = OnceLock::new();

/// 令牌文件的名字（放在 `config::data_dir` 里，给用户贴配置用）。
const MCP_FILE: &str = "mcp.json";

// ==================== 公开入口 ====================

/// 起服务：绑 `127.0.0.1:DEFAULT_PORT`，后台线程收连接。
///
/// 绑不上（端口被占、地址不可用）返回 `Err`，**不**重试 —— 端口被占多半是
/// 另一个小叽实例还活着，重试只会一直转圈。
pub fn start(app: AppHandle) -> Result<(), String> {
    if RUNNING.load(Ordering::SeqCst) {
        return Ok(());
    }
    let listener = TcpListener::bind(("127.0.0.1", DEFAULT_PORT))
        .map_err(|e| format!("mcp: bind 127.0.0.1:{} failed: {}", DEFAULT_PORT, e))?;
    listener
        .set_nonblocking(true)
        .map_err(|e| format!("mcp: set_nonblocking failed: {}", e))?;
    let port = listener.local_addr().map(|a| a.port()).unwrap_or(DEFAULT_PORT);
    PORT.store(port, Ordering::SeqCst);
    // 令牌在绑上端口之后才生成、才写文件：绑不上（多半是另一个小叽实例还活着）
    // 就什么都不留，免得把上一个实例的令牌覆盖掉。
    let token = TOKEN.get_or_init(crate::agent::random_token).clone();
    write_token_file(&app, port, &token);
    STOP.store(false, Ordering::SeqCst);
    RUNNING.store(true, Ordering::SeqCst);
    std::thread::spawn(move || accept_loop(app, listener));
    Ok(())
}

/// 当前的鉴权令牌（没起过服务就是 `None`）。
///
/// 设置页用它显示「令牌」，好让用户贴进 MCP 客户端的配置。
pub fn token() -> Option<&'static str> {
    TOKEN.get().map(String::as_str)
}

/// 把连接信息写进 `<数据目录>/mcp.json`。
///
/// 写失败不影响服务：设置页照样显示地址和令牌，用户能手动贴。
fn write_token_file(app: &AppHandle, port: u16, token: &str) {
    let dir = crate::config::data_dir(app);
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let Ok(text) = serde_json::to_string_pretty(&json!({
        "url": format!("http://127.0.0.1:{}/mcp", port),
        "token": token,
    })) else {
        return;
    };
    let path = dir.join(MCP_FILE);
    #[cfg(unix)]
    {
        // 0600：别让同一台机器上的其他用户读到令牌。
        // 先删再建 —— 文件已存在时 `mode` 不会改它原来的权限。
        use std::os::unix::fs::OpenOptionsExt;
        let _ = std::fs::remove_file(&path);
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&path)
        {
            let _ = f.write_all(text.as_bytes());
        }
    }
    #[cfg(not(unix))]
    {
        // Windows 上数据目录在用户自己的 AppData 里，本来就只有本人可读。
        let _ = std::fs::write(&path, text);
    }
}

/// 停服务。
///
/// ⚠️ 只能让 accept 线程在下一个轮询点（≤50ms）自己退出；已经连上的连接
///    会把手上那个请求做完。所以 `stop()` 之后**立刻** `start()` 可能会因为
///    旧 listener 还没放掉而绑不上 —— 等 100ms 再起。
pub fn stop() {
    STOP.store(true, Ordering::SeqCst);
    RUNNING.store(false, Ordering::SeqCst);
}

/// 服务在不在跑。
pub fn is_running() -> bool {
    RUNNING.load(Ordering::SeqCst)
}

/// 给客户端的地址，例如 `http://127.0.0.1:27420/mcp`。
pub fn address() -> String {
    format!("http://127.0.0.1:{}/mcp", PORT.load(Ordering::SeqCst))
}

/// stdio 模式：stdin 一行一个 JSON-RPC 请求，stdout 一行一个响应。
///
/// 给「把小叽当子进程拉起来」的 MCP 客户端用（`--mcp`）。
/// 返回进程退出码。
///
/// ⚠️ **别在主线程上调它**：它会一直读 stdin 直到 EOF，而 Tauri 的事件循环
///    必须留在主线程（macOS 上 NSApplication 更是只能在主线程跑）。
///    所以在 `setup` 里 `std::thread::spawn(move || mcp::run_stdio(handle))`，
///    主线程照常 `app.run()`。
pub fn run_stdio(app: AppHandle) -> i32 {
    let stdin = std::io::stdin();
    let mut out = std::io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        if let Some(resp) = handle_body(Some(&app), &line) {
            // 一行一个响应；写不出去（客户端关了）就没必要再读下去了。
            if writeln!(out, "{}", resp).is_err() || out.flush().is_err() {
                break;
            }
        }
    }
    0
}

// ==================== HTTP 层 ====================

/// 收连接的线程（见 `STOP` 的注释）。
fn accept_loop(app: AppHandle, listener: TcpListener) {
    loop {
        if STOP.load(Ordering::SeqCst) {
            break;
        }
        match listener.accept() {
            Ok((stream, _peer)) => {
                // listener 是非阻塞的，但**收下来的连接要改回阻塞**：
                // 非阻塞读会立刻返回 WouldBlock，读请求头就成了一团乱麻。
                // （Windows 上 accept 不继承非阻塞，Unix 上继承 —— 都显式设一遍。）
                let _ = stream.set_nonblocking(false);
                let app = app.clone();
                // 一个连接一根线程：MCP 客户端连上来就发请求、说完就断，
                // 不值得为它开线程池。
                std::thread::spawn(move || serve_conn(Some(app), stream));
            }
            Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(ACCEPT_POLL);
            }
            Err(_) => break,
        }
    }
    RUNNING.store(false, Ordering::SeqCst);
}

/// 鉴权（纯函数，单元测试直接测它）。
///
/// `public` 是 `/health`：它只回 `{"ok":true}`，不要令牌 —— 但浏览器跨站请求
/// 照样拒。返回 `Some((状态码, 原因))` 是拒绝，`None` 是放行。
fn check_auth(
    origin: Option<&str>,
    authorization: Option<&str>,
    token: Option<&str>,
    public: bool,
) -> Option<(u16, &'static str)> {
    // 浏览器发来的跨站请求一定带 Origin；本机的 MCP 客户端（Node / Python）不发。
    if origin.is_some() {
        return Some((403, "forbidden: cross-origin requests are not allowed"));
    }
    if public {
        return None;
    }
    let Some(token) = token else {
        // 服务没起过（测试 / 没调过 start）：默认关门，别做成「没令牌就放行」。
        return Some((401, "unauthorized: server has no token"));
    };
    let Some(value) = authorization else {
        return Some((401, "unauthorized: missing Authorization header"));
    };
    // 认证方案名大小写不敏感（RFC 7235）；`Bearer` 后面跟一个空格再跟令牌。
    let (scheme, rest) = value.split_once(' ').unwrap_or((value, ""));
    if !scheme.eq_ignore_ascii_case("bearer") || !ct_eq(rest.trim(), token) {
        return Some((401, "unauthorized: bad token"));
    }
    None
}

/// 常量时间比较两个字符串（不因为「第几个字节错了」而提前返回）。
///
/// 令牌定长，所以长度不同直接判否不算泄露；长度一样时逐字节 XOR 累加，
/// 最后只看累加值是不是 0。
fn ct_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for i in 0..a.len() {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

/// 处理一个 HTTP 连接：读请求 → 回响应 → 关。
///
/// `app` 是 `None` 时只跑协议层（工具会报「没有 app handle」），单元测试用。
fn serve_conn(app: Option<AppHandle>, stream: TcpStream) {
    let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
    let Ok(mut writer) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(stream);

    // ---- 请求行 ----
    let mut request_line = String::new();
    let mut header_bytes = 0usize;
    match read_line(&mut reader, &mut request_line, &mut header_bytes) {
        Ok(true) => {}
        Ok(false) => return,
        Err(_) => {
            write_http(&mut writer, "400 Bad Request", b"", "text/plain");
            return;
        }
    }
    let mut parts = request_line.trim_end().split_whitespace();
    let method = parts.next().unwrap_or("").to_ascii_uppercase();
    let raw_path = parts.next().unwrap_or("");
    let path = raw_path.split('?').next().unwrap_or("");

    // ---- 请求头 ----
    let mut content_length: usize = 0;
    let mut expect_continue = false;
    let mut chunked = false;
    let mut authorization: Option<String> = None;
    let mut origin: Option<String> = None;
    loop {
        let mut line = String::new();
        match read_line(&mut reader, &mut line, &mut header_bytes) {
            Ok(true) => {}
            Ok(false) => return,
            Err(_) => {
                write_http(&mut writer, "431 Request Header Fields Too Large", b"", "text/plain");
                return;
            }
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        let Some((name, value)) = trimmed.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match name.trim().to_ascii_lowercase().as_str() {
            "content-length" => {
                // 解析不出来就当 0 —— 后面会按「没有 body」处理，回 -32700。
                content_length = value.parse::<usize>().unwrap_or(0);
            }
            "expect" => {
                expect_continue = value.eq_ignore_ascii_case("100-continue");
            }
            "transfer-encoding" => {
                chunked = value.to_ascii_lowercase().contains("chunked");
            }
            "authorization" => {
                authorization = Some(value.to_string());
            }
            "origin" => {
                // 只记「有没有」就够了，但留着值方便排查。
                origin = Some(value.to_string());
            }
            _ => {}
        }
    }

    // ---- 鉴权 ----
    //
    // 在读请求体之前就查：没令牌的人连 body 都不配让我们花内存读。
    let is_health = (method == "GET" || method == "HEAD") && (path == "/health" || path == "/healthz");
    if let Some((code, reason)) = check_auth(
        origin.as_deref(),
        authorization.as_deref(),
        TOKEN.get().map(String::as_str),
        is_health,
    ) {
        write_auth_error(&mut writer, code, reason);
        return;
    }

    if method == "GET" || method == "HEAD" {
        if path == "/health" || path == "/healthz" {
            let body = br#"{"ok":true,"server":"littlething"}"#;
            if method == "HEAD" {
                write_http(&mut writer, "200 OK", b"", "application/json");
            } else {
                write_http(&mut writer, "200 OK", body, "application/json");
            }
        } else {
            write_http(&mut writer, "404 Not Found", br#"{"error":"not found"}"#, "application/json");
        }
        return;
    }

    if method != "POST" {
        write_http(
            &mut writer,
            "405 Method Not Allowed",
            br#"{"error":"use POST /mcp"}"#,
            "application/json",
        );
        return;
    }
    if path != "/mcp" && path != "/" {
        write_http(&mut writer, "404 Not Found", br#"{"error":"not found"}"#, "application/json");
        return;
    }
    if chunked {
        // 不支持 chunked：明说，别让客户端以为是我们把它的大包吃了。
        let body = rpc_error(Value::Null, -32700, "Parse error: chunked bodies are not supported");
        write_json(&mut writer, "400 Bad Request", &body);
        return;
    }
    if content_length > MAX_BODY_BYTES {
        let body = rpc_error(Value::Null, -32700, "Parse error: body too large");
        write_json(&mut writer, "413 Payload Too Large", &body);
        return;
    }

    // curl 之类发大包时会先问「100-continue」—— 不回它的话它会一直等到超时。
    if expect_continue {
        let _ = writer.write_all(b"HTTP/1.1 100 Continue\r\n\r\n");
        let _ = writer.flush();
    }

    let mut body = vec![0u8; content_length];
    if content_length > 0 && reader.read_exact(&mut body).is_err() {
        return;
    }
    let text = String::from_utf8_lossy(&body).to_string();

    match handle_body(app.as_ref(), &text) {
        // 通知（没有 id）不回内容：202 + 空 body。
        None => write_http(&mut writer, "202 Accepted", b"", "application/json"),
        Some(resp) => write_json(&mut writer, "200 OK", &resp),
    }
}

/// 读一行（连同行尾），累计字节数并守住上限。
///
/// 返回 `Ok(false)` 表示对端关了 / 读到 EOF（请求头没读完就断了）。
fn read_line(
    reader: &mut BufReader<TcpStream>,
    buf: &mut String,
    total: &mut usize,
) -> Result<bool, ()> {
    let mut line = Vec::new();
    // 逐字节读到 \n：比 `read_line` 多几次系统调用，但不用管非 UTF-8
    // （请求头里出现非法 UTF-8 时 `read_line` 直接 Err，我们连 400 都回不了）。
    loop {
        let mut byte = [0u8; 1];
        match reader.read(&mut byte) {
            Ok(0) => return Ok(false),
            Ok(_) => {
                line.push(byte[0]);
                *total = total.saturating_add(1);
                if *total > MAX_HEADER_BYTES {
                    return Err(());
                }
                if byte[0] == b'\n' {
                    break;
                }
            }
            Err(_) => return Ok(false),
        }
    }
    match String::from_utf8(line) {
        Ok(s) => {
            buf.push_str(&s);
            Ok(true)
        }
        Err(_) => Err(()),
    }
}

/// 写一个 HTTP 响应（`Connection: close`，写完就半关）。
fn write_http(writer: &mut TcpStream, status: &str, body: &[u8], content_type: &str) {
    write_http_extra(writer, status, body, content_type, "");
}

/// 同 `write_http`，多带一行额外的响应头（`extra` 要以 `\r\n` 结尾，没有就空串）。
fn write_http_extra(
    writer: &mut TcpStream,
    status: &str,
    body: &[u8],
    content_type: &str,
    extra: &str,
) {
    let head = format!(
        "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n{}\r\n",
        status,
        content_type,
        body.len(),
        extra
    );
    let _ = writer.write_all(head.as_bytes());
    let _ = writer.write_all(body);
    let _ = writer.flush();
    let _ = writer.shutdown(Shutdown::Write);
}

/// 鉴权失败：401 / 403 + 一句机器读得懂的原因。
///
/// 401 带 `WWW-Authenticate: Bearer` —— 规范的 MCP 客户端（和 curl 的 `-i`）
/// 看到它才知道「是要令牌」而不是「服务坏了」。
fn write_auth_error(writer: &mut TcpStream, code: u16, reason: &str) {
    let (status, extra) = match code {
        401 => ("401 Unauthorized", "WWW-Authenticate: Bearer\r\n"),
        _ => ("403 Forbidden", ""),
    };
    let body = serde_json::to_string(&json!({ "error": reason })).unwrap_or_else(|_| "null".to_string());
    write_http_extra(writer, status, body.as_bytes(), "application/json", extra);
}

/// 写一个 JSON 响应体。
fn write_json(writer: &mut TcpStream, status: &str, body: &Value) {
    let text = serde_json::to_string(body).unwrap_or_else(|_| "null".to_string());
    write_http(writer, status, text.as_bytes(), "application/json");
}

// ==================== JSON-RPC 层 ====================

/// 解析一整个请求体并处理（HTTP 和 stdio 共用）。
///
/// 解析不了就是 `-32700`（Parse error），id 只能填 `null` —— 这时候我们
/// 连请求里有没有 id 都不知道。
fn handle_body(app: Option<&AppHandle>, body: &str) -> Option<Value> {
    match serde_json::from_str::<Value>(body) {
        Ok(value) => handle_value(app, &value),
        Err(e) => Some(rpc_error(
            Value::Null,
            -32700,
            &format!("Parse error: {}", e),
        )),
    }
}

/// 处理一个请求：单个对象，或者一批（数组）。
///
/// 整批都是通知的话返回 `None`（MCP 规定：通知不回任何东西）。
fn handle_value(app: Option<&AppHandle>, value: &Value) -> Option<Value> {
    match value {
        Value::Array(items) => {
            if items.is_empty() {
                return Some(rpc_error(Value::Null, -32600, "Invalid Request: empty batch"));
            }
            let out: Vec<Value> = items
                .iter()
                .filter_map(|item| handle_request(app, item))
                .collect();
            if out.is_empty() {
                None
            } else {
                Some(Value::Array(out))
            }
        }
        other => handle_request(app, other),
    }
}

/// 处理**一个** JSON-RPC 请求；通知（没有 `id`）返回 `None`。
///
/// 做成纯函数（`app` 可以是 `None`）是为了能在没有 Tauri 的情况下单测协议层。
pub fn handle_request(app: Option<&AppHandle>, req: &Value) -> Option<Value> {
    let Some(obj) = req.as_object() else {
        return Some(rpc_error(
            Value::Null,
            -32600,
            "Invalid Request: expected a JSON-RPC object",
        ));
    };
    // ⚠️ 没有 `id` 就是通知：不管方法认不认识，一律不回。
    //    反过来，`id` 写成了 `null` 也**算请求**（照 JSON-RPC 2.0 的写法）。
    let id = obj.get("id").cloned()?;
    let method = obj.get("method").and_then(|m| m.as_str()).unwrap_or("");
    let params = obj.get("params").cloned().unwrap_or(Value::Null);

    let result: Result<Value, (i64, String)> = match method {
        "initialize" => Ok(json!({
            "protocolVersion": PROTOCOL_VERSION,
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "littlething", "version": env!("CARGO_PKG_VERSION") },
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tools_list() })),
        "tools/call" => match params.get("name").and_then(|n| n.as_str()) {
            Some(name) => {
                let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
                Ok(call_tool(app, name, args))
            }
            None => Err((-32602, "Invalid params: missing tool name".to_string())),
        },
        // 客户端发完 initialize 会发这条通知 —— 它不是请求，别回。
        "notifications/initialized" | "notifications/cancelled" => return None,
        other => Err((-32601, format!("Method not found: {}", other))),
    };

    Some(match result {
        Ok(value) => rpc_result(id, value),
        Err((code, message)) => rpc_error(id, code, &message),
    })
}

fn rpc_result(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn rpc_error(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

/// 工具成功：内容是一段 JSON 文本（`isError: false`）。
fn tool_text(value: &Value) -> Value {
    let text = serde_json::to_string(value).unwrap_or_else(|_| "null".to_string());
    json!({ "content": [{ "type": "text", "text": text }], "isError": false })
}

/// 工具失败：**不是**协议错误，是「这个工具没干成」—— 客户端能照常读这段话。
fn tool_fail(message: &str) -> Value {
    json!({ "content": [{ "type": "text", "text": message }], "isError": true })
}

// ==================== 工具清单 ====================

/// 工具清单（`tools/list`）。
fn tools_list() -> Vec<Value> {
    let statuses = STATUSES.join("|");
    let actions = ACTIONS.join("|");
    vec![
        json!({
            "name": "list_cats",
            "description": "列出所有猫（内置 + 用户自定义）。返回 {cats:[{id,name,builtin,description?}]}。改皮肤前先调它看有哪些 id。",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false },
        }),
        json!({
            "name": "get_cat_schema",
            "description": "返回一份皮肤对象的字段说明（JSON Schema 风格）：有哪些字段、什么类型、取值范围、内置 id 有哪些。写 upsert_cat 之前先读它。",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false },
        }),
        json!({
            "name": "upsert_cat",
            "description": "新建或整份替换一只**自定义**猫。arguments 就是皮肤对象本身（必须有 id 和 name；id 不能是内置 id）。成功返回 {saved, created}。",
            "inputSchema": {
                "type": "object",
                "required": ["id", "name"],
                "properties": {
                    "id": { "type": "string", "description": "皮肤 id，建议 custom_xxx；字母数字、下划线、连字符、点，最多 64 字符。" },
                    "name": { "type": "string", "description": "显示名，最多 60 字符。" },
                    "fur": { "type": "string", "description": "毛色 #rrggbb（其余颜色字段同此）。" },
                    "pattern": { "type": "string", "description": "花纹名，可以是几个词拼在一起。" },
                    "shape": { "type": "object", "description": "体型，字段和取值范围见 get_cat_schema。" },
                    "legs": { "type": "object", "description": "腿的覆盖：{FL,FR,HL,HR} 或老的 {L,R}，值是颜色或 \"rune\"。" },
                    "textures": { "type": "object", "description": "贴图：{槽位: \"data:image/png;base64,...\"}。" },
                    "description": { "type": "string", "description": "给人看的备注（可选，最多 200 字符）。" }
                },
                "additionalProperties": true
            },
        }),
        json!({
            "name": "patch_cat",
            "description": "给一只**自定义**猫打补丁：只给要改的字段。shape / legs / textures 是逐键合并（只改一个体型值不会把别的重置）。内置 id 不能改。",
            "inputSchema": {
                "type": "object",
                "required": ["id"],
                "properties": {
                    "id": { "type": "string", "description": "要改的那只猫的 id。" },
                    "patch": { "type": "object", "description": "要改的字段。也可以直接把字段平铺在 arguments 里（id 之外）。" }
                },
                "additionalProperties": true
            },
        }),
        json!({
            "name": "switch_cat",
            "description": "让小叽换上某只猫（id 可以是内置的，也可以是自定义的）。等价于设置页里点那件衣服。",
            "inputSchema": {
                "type": "object",
                "required": ["id"],
                "properties": { "id": { "type": "string", "description": "要换上的猫的 id。" } },
                "additionalProperties": false
            },
        }),
        json!({
            "name": "delete_cat",
            "description": "删掉一只**自定义**猫（内置的删不掉）。如果它正穿着，猫会退回默认。",
            "inputSchema": {
                "type": "object",
                "required": ["id"],
                "properties": { "id": { "type": "string", "description": "要删的猫的 id。" } },
                "additionalProperties": false
            },
        }),
        json!({
            "name": "get_settings",
            "description": "读当前设置（camelCase，跟设置页看到的一样）：语言、皮肤、缩放、位置、各开关……",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false },
        }),
        json!({
            "name": "update_settings",
            "description": "改设置：给一份**部分**字段（camelCase），没给的字段不动。改完立刻生效（窗口位置 / 缩放 / 皮肤都会马上变）。返回改完之后的整份设置。",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": true,
                "description": "字段名跟 get_settings 返回的一致；坏字段只会被护栏挡掉自己，不会连累别的。"
            },
        }),
        json!({
            "name": "set_agent_status",
            "description": "告诉小叽「AI 现在在干嘛」，猫会换成对应的状态（敲键盘 / 冒气泡 / 抬头看你 / 炸毛 / 摇尾巴）。也可以用 status=idle 清掉。",
            "inputSchema": {
                "type": "object",
                "required": ["status"],
                "properties": {
                    "status": { "type": "string", "enum": STATUSES, "description": statuses },
                    "text": { "type": "string", "description": "气泡里显示的话（最多 72 个字符，不能有换行）。" },
                    "source": { "type": "string", "description": "谁报的（会话 id 是 mcp:<source>）。不填就是 mcp。" },
                    "session": { "type": "string", "description": "source 的别名：没给 source 时用它。" },
                    "cwd": { "type": "string", "description": "工作目录：只取最后一段当项目名，气泡和收件箱里显示。也可用 workspaceRoot。" },
                    "workspaceRoot": { "type": "string", "description": "cwd 的别名：没给 cwd 时用它。" },
                    "ttlMs": { "type": "integer", "description": "这条状态多久之后自己回落成 idle（毫秒，1 秒到 30 分钟之间；不填按状态默认）。" }
                },
                "additionalProperties": false
            },
        }),
        json!({
            "name": "trigger_action",
            "description": "让猫做一个动作（开心 / 被摸 / 生气 / 戳鼻子 / 挠下巴 / 晕 / 好奇 / 睡 / 醒 / 拍尾巴）。",
            "inputSchema": {
                "type": "object",
                "required": ["action"],
                "properties": {
                    "action": { "type": "string", "enum": ACTIONS, "description": actions }
                },
                "additionalProperties": false
            },
        }),
    ]
}

/// 皮肤对象的字段说明（`get_cat_schema`）。
fn cat_schema() -> Value {
    let mut shape_props = serde_json::Map::new();
    for (key, min, max, default) in SHAPE.iter() {
        shape_props.insert(
            (*key).to_string(),
            json!({ "type": "number", "minimum": min, "maximum": max, "default": default }),
        );
    }
    let mut color_props = serde_json::Map::new();
    for key in COLOR_KEYS {
        color_props.insert(
            key.to_string(),
            json!({ "type": "string", "pattern": "^#([0-9a-fA-F]{3}|[0-9a-fA-F]{6})$" }),
        );
    }
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": "LittleThing skin",
        "type": "object",
        "required": ["id", "name"],
        "properties": {
            "id": { "type": "string", "maxLength": ID_MAX_CHARS, "pattern": "^[A-Za-z0-9_.-]+$", "description": "唯一 id。**不能**用内置 id（见 x-builtinIds），建议 custom_xxx。" },
            "name": { "type": "string", "maxLength": 60, "description": "显示名。" },
            "description": { "type": "string", "maxLength": 200, "description": "可选备注，list_cats 会带出来。" },
            "pattern": { "type": "string", "description": "花纹：一个字符串里可以拼几个词，见 x-patterns。前端按「包不包含」判断。" },
            "noStripes": { "type": "boolean", "description": "true = 不画额头那三道纹。" },
            "stern": { "type": "number", "minimum": 0, "maximum": 1, "description": "眼睛下垂多少（0..1）。" },
            "legs": {
                "type": "object",
                "description": "腿的覆盖。键是 FL/FR/HL/HR（新的四条腿）或 L/R（老的左右两条）；值是颜色，或字符串 \"rune\"（符文腿）。",
                "additionalProperties": { "type": "string" }
            },
            "shape": { "type": "object", "description": "体型比例，缺哪个就用哪个的默认值。", "properties": shape_props },
            "texSize": { "type": "integer", "minimum": 64, "maximum": 1024, "default": 256, "description": "程序生成贴图的边长。" },
            "textures": {
                "type": "object",
                "description": "自带的贴图：{槽位: \"data:image/png;base64,...\"}。没有就不用给。",
                "additionalProperties": { "type": "string" }
            }
        },
        "x-colors": color_props,
        "x-builtinIds": BUILTIN_COATS.iter().map(|(id, name)| json!({ "id": id, "name": name })).collect::<Vec<_>>(),
        "x-patterns": PATTERNS,
        "x-legKeys": LEG_KEYS,
        "x-notes": [
            "颜色一律 #rgb 或 #rrggbb；别的写法（\"red\"、\"rgb(1,2,3)\"）会让前端的 THREE.Color.set() 抛异常，这边直接拒绝。",
            "没给的字段由前端按默认值补（fur #8a8f98、tail 跟 fur 一样……），所以一只猫最少只要 id + name。",
            "内置 id 不能被 upsert / patch / delete —— 要改内置猫就照着它另存一只。",
            "皮肤存在用户数据目录的 custom-skins.json 里，格式是 {version:1, skins:[...]}。"
        ]
    })
}

// ==================== 工具实现 ====================

/// 分发一次 `tools/call`。
fn call_tool(app: Option<&AppHandle>, name: &str, args: Value) -> Value {
    // `get_cat_schema` 只是把一张字段表吐出去，不碰猫也不碰磁盘 ——
    // 所以没有 app handle（纯协议层 / 单测）也能答。
    if name == "get_cat_schema" {
        return tool_text(&cat_schema());
    }
    let Some(app) = app else {
        // 只跑协议层（单测 / 忘了传 app）—— 说清楚，别让人以为是猫坏了。
        return tool_fail("no app handle: 这个 MCP 服务没有连到正在运行的小叽");
    };
    match name {
        "list_cats" => tool_list_cats(app),
        "upsert_cat" => tool_upsert_cat(app, &args),
        "patch_cat" => tool_patch_cat(app, &args),
        "switch_cat" => tool_switch_cat(app, &args),
        "delete_cat" => tool_delete_cat(app, &args),
        "get_settings" => tool_get_settings(app),
        "update_settings" => tool_update_settings(app, &args),
        "set_agent_status" => tool_set_agent_status(app, &args),
        "trigger_action" => tool_trigger_action(app, &args),
        other => tool_fail(&format!("unknown tool: {}", other)),
    }
}

/// `list_cats`：内置 + 自定义。
fn tool_list_cats(app: &AppHandle) -> Value {
    let root = read_root(app);
    let mut cats: Vec<Value> = BUILTIN_COATS
        .iter()
        .map(|(id, name)| json!({ "id": id, "name": name, "builtin": true }))
        .collect();
    cats.extend(custom_cats(&skins_of(&root)));
    tool_text(&json!({ "cats": cats }))
}

/// `upsert_cat`：整份写进去（同 id 就替换）。
fn tool_upsert_cat(app: &AppHandle, args: &Value) -> Value {
    let Some(skin) = extract_skin(args) else {
        return tool_fail("upsert_cat: arguments 必须是皮肤对象 {id,name,...}（或 {skin:{...}}）");
    };
    if let Err(e) = validate_skin(&skin) {
        return tool_fail(&format!("upsert_cat: {}", e));
    }
    let id = skin
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .trim()
        .to_string();

    let mut root = read_root(app);
    let mut skins = skins_of(&root);
    let mut created = true;
    for s in skins.iter_mut() {
        if s.get("id").and_then(|v| v.as_str()) == Some(id.as_str()) {
            *s = skin.clone();
            created = false;
            break;
        }
    }
    if created {
        skins.push(skin.clone());
    }
    if let Err(e) = write_store(app, &mut root, skins) {
        return tool_fail(&format!("upsert_cat: {}", e));
    }
    tool_text(&json!({ "saved": skin, "created": created }))
}

/// `patch_cat`：只给要改的字段。
fn tool_patch_cat(app: &AppHandle, args: &Value) -> Value {
    let Some(id) = arg_str(args, "id") else {
        return tool_fail("patch_cat: 缺少字符串字段 id");
    };
    let id = id.trim().to_string();
    if id.is_empty() {
        return tool_fail("patch_cat: id 不能为空");
    }
    if is_builtin(&id) {
        return tool_fail(&format!(
            "patch_cat: `{}` 是内置皮肤，不能改 —— 照着它另存一只自定义的（upsert_cat）",
            id
        ));
    }
    // 补丁既可以放在 patch / changes / set 里，也可以直接平铺在 arguments 里。
    let partial = match args
        .get("patch")
        .or_else(|| args.get("changes"))
        .or_else(|| args.get("set"))
    {
        Some(v) => v.clone(),
        None => {
            let mut obj = args.as_object().cloned().unwrap_or_default();
            obj.remove("id");
            obj.remove("patch");
            obj.remove("changes");
            obj.remove("set");
            Value::Object(obj)
        }
    };
    if !partial.is_object() {
        return tool_fail("patch_cat: patch 必须是对象");
    }
    if let Some(new_id) = partial.get("id").and_then(|v| v.as_str()) {
        if new_id.trim() != id {
            return tool_fail("patch_cat: 不能通过 patch 改 id（要换 id 就 upsert 一只新的）");
        }
    }

    let mut root = read_root(app);
    let mut skins = skins_of(&root);
    let Some(existing) = skins
        .iter()
        .find(|s| s.get("id").and_then(|v| v.as_str()) == Some(id.as_str()))
        .cloned()
    else {
        return tool_fail(&format!("patch_cat: 没有 id 为 `{}` 的自定义皮肤", id));
    };
    let merged = merge_skin(&existing, &partial);
    if let Err(e) = validate_skin(&merged) {
        return tool_fail(&format!("patch_cat: {}", e));
    }
    for s in skins.iter_mut() {
        if s.get("id").and_then(|v| v.as_str()) == Some(id.as_str()) {
            *s = merged.clone();
            break;
        }
    }
    if let Err(e) = write_store(app, &mut root, skins) {
        return tool_fail(&format!("patch_cat: {}", e));
    }
    tool_text(&json!({ "saved": merged }))
}

/// `switch_cat`：等价于设置页里点那件衣服。
fn tool_switch_cat(app: &AppHandle, args: &Value) -> Value {
    let Some(id) = arg_str(args, "id") else {
        return tool_fail("switch_cat: 缺少字符串字段 id");
    };
    let id = id.trim().to_string();
    if id.is_empty() {
        return tool_fail("switch_cat: id 不能为空");
    }
    if !cat_exists(app, &id) {
        return tool_fail(&format!("switch_cat: 没有 id 为 `{}` 的猫（先 list_cats 看看）", id));
    }
    // 直接调 main.rs 里那个命令的函数体 —— 换皮、存盘、给猫窗口发
    // `pet:skin-cache` / `pet:config` 全在里面，别在这儿抄一遍（抄了就会分叉）。
    crate::skin_wear(app.clone(), id.clone());
    tool_text(&json!({ "worn": id }))
}

/// `delete_cat`：只删自定义的。
fn tool_delete_cat(app: &AppHandle, args: &Value) -> Value {
    let Some(id) = arg_str(args, "id") else {
        return tool_fail("delete_cat: 缺少字符串字段 id");
    };
    let id = id.trim().to_string();
    if id.is_empty() {
        return tool_fail("delete_cat: id 不能为空");
    }
    if is_builtin(&id) {
        return tool_fail(&format!("delete_cat: `{}` 是内置皮肤，删不掉", id));
    }
    let mut root = read_root(app);
    let mut skins = skins_of(&root);
    let before = skins.len();
    skins.retain(|s| s.get("id").and_then(|v| v.as_str()) != Some(id.as_str()));
    if skins.len() == before {
        return tool_fail(&format!("delete_cat: 没有 id 为 `{}` 的自定义皮肤", id));
    }
    if let Err(e) = write_store(app, &mut root, skins) {
        return tool_fail(&format!("delete_cat: {}", e));
    }
    // 正穿着它的话要脱下来 —— 跟前端删皮肤时走的那个命令一样。
    crate::skin_removed(app.clone(), id.clone());
    tool_text(&json!({ "deleted": id }))
}

/// `get_settings`：当前配置。
fn tool_get_settings(app: &AppHandle) -> Value {
    tool_text(&json!({ "settings": current_config(app) }))
}

/// `update_settings`：部分字段 → 立刻生效。
fn tool_update_settings(app: &AppHandle, args: &Value) -> Value {
    if !args.is_object() {
        return tool_fail("update_settings: arguments 必须是对象（要改哪些字段就写哪些）");
    }
    // `apply_config` 里已经做了「合并 + 过护栏 + 存盘 + 通知各窗口」，
    // 这里别再存一遍（存两次，中间态可能不一致）。
    crate::apply_config(app, args.clone());
    tool_text(&json!({ "settings": current_config(app) }))
}

/// `set_agent_status`：外部上报状态。
fn tool_set_agent_status(app: &AppHandle, args: &Value) -> Value {
    let Some(status) = arg_str(args, "status") else {
        return tool_fail(&format!(
            "set_agent_status: 缺少字符串字段 status（{}）",
            STATUSES.join("|")
        ));
    };
    let state: AgentState = match serde_json::from_value(json!(status)) {
        Ok(s) => s,
        Err(_) => {
            return tool_fail(&format!(
                "set_agent_status: 不认识的状态 `{}`（只能是 {}）",
                status,
                STATUSES.join("|")
            ))
        }
    };
    let text = arg_str(args, "text");
    if let Some(t) = &text {
        if t.chars().count() > TEXT_MAX_CHARS {
            return tool_fail(&format!(
                "set_agent_status: text 太长（{} 个字符，最多 {}）",
                t.chars().count(),
                TEXT_MAX_CHARS
            ));
        }
        // 换行 / 控制字符会把气泡撑坏，直接拒绝。
        if t.chars().any(|c| c.is_control()) {
            return tool_fail("set_agent_status: text 里不能有换行或控制字符");
        }
    }
    // session 是 source 的别名 —— record_external 的会话 id 固定是 `mcp:<source>`。
    let source = arg_str(args, "source").or_else(|| arg_str(args, "session"));
    if let Some(s) = &source {
        if !is_clean_token(s, SOURCE_MAX_CHARS) {
            return tool_fail(
                "set_agent_status: source / session 只能由字母、数字、下划线、连字符、点组成，最多 32 个字符",
            );
        }
    }
    let ttl_ms = match args.get("ttlMs").or_else(|| args.get("ttl_ms")) {
        None | Some(Value::Null) => None,
        Some(v) => match v.as_u64() {
            Some(ms) if ms > 0 => Some(ms),
            _ => {
                return tool_fail("set_agent_status: ttlMs 必须是正整数（毫秒）");
            }
        },
    };
    // 工作目录：只取最后一段当项目名（`project_label`），完整路径不存、不进日志。
    let cwd = match args.get("cwd").or_else(|| args.get("workspaceRoot")) {
        None | Some(Value::Null) => None,
        Some(v) => v.as_str().map(|s| s.to_string()),
    };
    if let Some(c) = &cwd {
        if c.chars().count() > CWD_MAX_CHARS || c.chars().any(|ch| ch.is_control()) {
            return tool_fail(&format!(
                "set_agent_status: cwd 最多 {} 个字符，且不能有控制字符",
                CWD_MAX_CHARS
            ));
        }
    }
    let source_for_id = source.clone().unwrap_or_else(|| "mcp".to_string());
    crate::agent::record_external(app, state, text, source, ttl_ms, cwd);
    tool_text(&json!({
        "ok": true,
        "status": status,
        "sessionId": format!("mcp:{}", source_for_id),
        "ttlMs": ttl_ms,
    }))
}

/// `trigger_action`：让猫做个动作。
fn tool_trigger_action(app: &AppHandle, args: &Value) -> Value {
    let Some(action) = arg_str(args, "action") else {
        return tool_fail(&format!(
            "trigger_action: 缺少字符串字段 action（{}）",
            ACTIONS.join("|")
        ));
    };
    if !ACTIONS.contains(&action.as_str()) {
        return tool_fail(&format!(
            "trigger_action: 不认识的动作 `{}`（只能是 {}）",
            action,
            ACTIONS.join("|")
        ));
    }
    // 猫窗口监听 `pet:action`，负载是 {name}。
    let _ = app.emit("pet:action", json!({ "name": action }));
    tool_text(&json!({ "ok": true, "action": action }))
}

// ==================== 皮肤存取 ====================

/// 读皮肤文件，解析不出来就当空的。
///
/// ⚠️ 跟前端 `skin-store.ts` 的 `readRaw` 一个脾气：文件坏了不能把整个
///    皮肤列表带走，从空列表开始。
fn read_root(app: &AppHandle) -> Value {
    let text = read_skins(app);
    if let Ok(value) = serde_json::from_str::<Value>(&text) {
        if value.is_object() {
            return value;
        }
    }
    json!({ "version": 1, "skins": [] })
}

/// 取出皮肤数组（只留对象 —— 数组里的数字 / null 会把前端的合并搞乱）。
fn skins_of(root: &Value) -> Vec<Value> {
    root.get("skins")
        .and_then(|v| v.as_array())
        .map(|list| list.iter().filter(|s| s.is_object()).cloned().collect())
        .unwrap_or_default()
}

/// 把皮肤数组写回文件并通知各窗口。
///
/// ⚠️ 通知用**整份文件的文本**当负载 —— 设置页 / 皮肤编辑器就是照
///    `skin_save_skins` 那样直接拿它重新解析的，别换成别的形状。
fn write_store(app: &AppHandle, root: &mut Value, skins: Vec<Value>) -> Result<(), String> {
    if let Some(obj) = root.as_object_mut() {
        obj.insert("skins".to_string(), Value::Array(skins));
    }
    let text = serde_json::to_string(root)
        .map_err(|e| format!("序列化皮肤文件失败：{}", e))?;
    if !write_skins(app, &text) {
        return Err("写皮肤文件失败（磁盘满了或者目录没权限？）".to_string());
    }
    emit_skins_changed(app, &text);
    Ok(())
}

/// 告诉所有开着的窗口「皮肤变了」。
///
/// 事件名和收件窗口跟 `skin_save_skins` 完全一样。
fn emit_skins_changed(app: &AppHandle, text: &str) {
    for label in ["pet", "settings", "skin-editor", "demo"] {
        if let Some(win) = app.get_webview_window(label) {
            let _ = win.emit("settings:skins-changed", text);
        }
    }
}

/// 自定义皮肤 → `list_cats` 的条目。
fn custom_cats(skins: &[Value]) -> Vec<Value> {
    skins
        .iter()
        .filter_map(|s| {
            let id = s.get("id").and_then(|v| v.as_str())?;
            if id.is_empty() {
                return None;
            }
            let name = s
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or(id)
                .to_string();
            let mut entry = json!({ "id": id, "name": name, "builtin": false });
            if let Some(desc) = s.get("description").and_then(|v| v.as_str()) {
                if let Some(obj) = entry.as_object_mut() {
                    obj.insert("description".to_string(), json!(desc));
                }
            }
            Some(entry)
        })
        .collect()
}

/// 是不是内置 id。
fn is_builtin(id: &str) -> bool {
    BUILTIN_COATS.iter().any(|(builtin, _)| *builtin == id)
}

/// 这只猫在不在（内置 or 自定义）。
fn cat_exists(app: &AppHandle, id: &str) -> bool {
    if is_builtin(id) {
        return true;
    }
    let root = read_root(app);
    skins_of(&root)
        .iter()
        .any(|s| s.get("id").and_then(|v| v.as_str()) == Some(id))
}

/// `upsert_cat` 的参数：arguments 本身就是皮肤，或者包在 skin / cat 里。
fn extract_skin(args: &Value) -> Option<Value> {
    for key in ["skin", "cat"] {
        if let Some(v) = args.get(key) {
            if v.is_object() {
                return Some(v.clone());
            }
        }
    }
    if args.is_object() {
        Some(args.clone())
    } else {
        None
    }
}

/// 补丁合并：顶层键替换；`shape` / `legs` / `textures` 这类「一层对象」
/// 逐键合并 —— 只改一个体型值不该把别的全重置回默认。
fn merge_skin(base: &Value, partial: &Value) -> Value {
    let mut out = base.as_object().cloned().unwrap_or_default();
    let Some(patch) = partial.as_object() else {
        return Value::Object(out);
    };
    for (key, value) in patch {
        let deep = matches!(
            key.as_str(),
            "shape" | "legs" | "textures" | "slotBase" | "strokes"
        );
        if deep {
            if let (Some(base_obj), Some(new_obj)) = (
                out.get(key).and_then(|v| v.as_object()),
                value.as_object(),
            ) {
                let mut merged = base_obj.clone();
                for (k, v) in new_obj {
                    merged.insert(k.clone(), v.clone());
                }
                out.insert(key.clone(), Value::Object(merged));
                continue;
            }
        }
        out.insert(key.clone(), value.clone());
    }
    Value::Object(out)
}

// ==================== 校验 ====================

/// 校验一份皮肤（`upsert_cat` / `patch_cat` 共用）。
///
/// ⚠️ 这里的每一条都是为了「一只坏猫不能把渲染层带走」：
///    颜色不是 `#rgb` / `#rrggbb` 的话，前端的 `THREE.Color.set()` 会抛异常，
///    整只猫就没了（CLAUDE.md 第 4 条）。所以宁可不写，也不写坏的。
fn validate_skin(skin: &Value) -> Result<(), String> {
    let obj = skin
        .as_object()
        .ok_or_else(|| "皮肤必须是一个 JSON 对象".to_string())?;

    // ---- id ----
    let raw_id = obj
        .get("id")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "缺少字符串字段 id".to_string())?;
    let id = raw_id.trim();
    if id.is_empty() {
        return Err("id 不能为空".to_string());
    }
    if !is_clean_token(id, ID_MAX_CHARS) {
        return Err(format!(
            "id `{}` 不合法：只能由字母、数字、下划线、连字符、点组成，最多 {} 个字符",
            raw_id, ID_MAX_CHARS
        ));
    }
    if is_builtin(id) {
        return Err(format!(
            "id `{}` 是内置皮肤，不能覆盖 —— 换一个 id（建议 custom_xxx）",
            id
        ));
    }

    // ---- name ----
    let name = obj
        .get("name")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "缺少字符串字段 name".to_string())?;
    if name.trim().is_empty() {
        return Err("name 不能为空".to_string());
    }
    if name.chars().count() > 60 {
        return Err("name 太长（最多 60 个字符）".to_string());
    }

    // ---- 颜色 ----
    for key in COLOR_KEYS {
        let Some(value) = obj.get(key) else { continue };
        if value.is_null() {
            continue;
        }
        let Some(text) = value.as_str() else {
            return Err(format!("{} 必须是颜色字符串", key));
        };
        if !is_hex_color(text) {
            return Err(format!(
                "{} 的值 `{}` 不是 #rgb / #rrggbb 颜色 —— 坏颜色会让前端的 THREE.Color.set() 抛异常，把整只猫带走",
                key, text
            ));
        }
    }

    // ---- 杂项标量 ----
    if let Some(v) = obj.get("noStripes") {
        if !v.is_null() && !v.is_boolean() {
            return Err("noStripes 必须是 true / false".to_string());
        }
    }
    if let Some(v) = obj.get("pattern") {
        if !v.is_null() && !v.is_string() {
            return Err("pattern 必须是字符串".to_string());
        }
    }
    if let Some(v) = obj.get("description") {
        match v.as_str() {
            Some(d) if d.chars().count() <= 200 => {}
            Some(_) => return Err("description 太长（最多 200 个字符）".to_string()),
            None => return Err("description 必须是字符串".to_string()),
        }
    }
    if let Some(v) = obj.get("stern") {
        if !v.is_null() {
            let n = v
                .as_f64()
                .ok_or_else(|| "stern 必须是 0 到 1 之间的数".to_string())?;
            if !(0.0..=1.0).contains(&n) {
                return Err("stern 必须在 0 到 1 之间".to_string());
            }
        }
    }
    if let Some(v) = obj.get("texSize") {
        if !v.is_null() {
            let n = v
                .as_u64()
                .ok_or_else(|| "texSize 必须是 64 到 1024 之间的整数".to_string())?;
            if !(64..=1024).contains(&n) {
                return Err("texSize 必须在 64 到 1024 之间".to_string());
            }
        }
    }

    // ---- shape ----
    if let Some(v) = obj.get("shape") {
        if !v.is_null() {
            let shape = v
                .as_object()
                .ok_or_else(|| "shape 必须是对象".to_string())?;
            for (key, value) in shape {
                // 不认识的键放过去不管（前端只读它认识的那几个），
                // 认识的键才管范围 —— 免得老版本存下来的怪键把补丁卡死。
                let Some((_, min, max, _)) = SHAPE.iter().find(|(k, ..)| *k == key.as_str())
                else {
                    continue;
                };
                let n = value
                    .as_f64()
                    .ok_or_else(|| format!("shape.{} 必须是数", key))?;
                if !(*min..=*max).contains(&n) {
                    return Err(format!(
                        "shape.{} = {} 超出范围（{} 到 {}）",
                        key, n, min, max
                    ));
                }
            }
        }
    }

    // ---- legs ----
    if let Some(v) = obj.get("legs") {
        if !v.is_null() {
            let legs = v.as_object().ok_or_else(|| "legs 必须是对象".to_string())?;
            for (key, value) in legs {
                if !LEG_KEYS.contains(&key.as_str()) {
                    continue;
                }
                let Some(text) = value.as_str() else {
                    return Err(format!("legs.{} 必须是颜色字符串或 \"rune\"", key));
                };
                if text != "rune" && !is_hex_color(text) {
                    return Err(format!(
                        "legs.{} 的值 `{}` 既不是 #rgb / #rrggbb 颜色也不是 \"rune\"",
                        key, text
                    ));
                }
            }
        }
    }

    // ---- textures ----
    if let Some(v) = obj.get("textures") {
        if !v.is_null() {
            let textures = v
                .as_object()
                .ok_or_else(|| "textures 必须是对象".to_string())?;
            for (key, value) in textures {
                let Some(text) = value.as_str() else {
                    return Err(format!("textures.{} 必须是 data URL 字符串", key));
                };
                if !text.starts_with("data:image/") {
                    return Err(format!(
                        "textures.{} 必须是 data:image/... 开头的 data URL",
                        key
                    ));
                }
            }
        }
    }

    Ok(())
}

/// `#rgb` / `#rrggbb`（跟 `sanitize.rs` 的颜色护栏一个口径）。
fn is_hex_color(s: &str) -> bool {
    let Some(hex) = s.strip_prefix('#') else {
        return false;
    };
    (hex.len() == 3 || hex.len() == 6) && hex.chars().all(|c| c.is_ascii_hexdigit())
}

/// id / source 这种「要拼进标识符里」的字符串：字母数字、下划线、连字符、点。
fn is_clean_token(s: &str, max_chars: usize) -> bool {
    !s.is_empty()
        && s.chars().count() <= max_chars
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.')
}

// ==================== 设置 ====================

/// 当前配置（camelCase —— 跟前端看到的一样）。
fn current_config(app: &AppHandle) -> Value {
    let cfg = crate::lock(&app.state::<crate::AppState>().config).clone();
    serde_json::to_value(&cfg).unwrap_or(Value::Null)
}

/// 取一个字符串参数。
fn arg_str(args: &Value, key: &str) -> Option<String> {
    args.get(key)
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
}

// ==================== 测试 ====================

#[cfg(test)]
mod tests {
    use super::*;

    /// 一个最小的合法皮肤。
    fn sample_skin() -> Value {
        json!({
            "id": "custom_test",
            "name": "测试猫",
            "fur": "#8a8f98",
            "tail": "#8a8f98",
            "pattern": "tabby",
            "shape": { "headSize": 1.0 },
            "legs": { "FL": "#ffffff", "HR": "rune" },
        })
    }

    #[test]
    fn initialize_reports_protocol_and_server() {
        let req = json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} });
        let resp = handle_request(None, &req).expect("initialize 要有响应");
        assert_eq!(resp["jsonrpc"], "2.0");
        assert_eq!(resp["id"], 1);
        assert_eq!(resp["result"]["protocolVersion"], PROTOCOL_VERSION);
        assert_eq!(resp["result"]["serverInfo"]["name"], "littlething");
        assert!(resp["result"]["capabilities"]["tools"].is_object());
    }

    #[test]
    fn notification_gets_no_response() {
        let req = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
        assert!(handle_request(None, &req).is_none());
        // 别的通知也一样：没有 id 就不回。
        let req = json!({ "jsonrpc": "2.0", "method": "tools/call", "params": {} });
        assert!(handle_request(None, &req).is_none());
    }

    #[test]
    fn unknown_method_and_ping() {
        let req = json!({ "jsonrpc": "2.0", "id": 7, "method": "nope" });
        let resp = handle_request(None, &req).expect("要有响应");
        assert_eq!(resp["error"]["code"], -32601);

        let req = json!({ "jsonrpc": "2.0", "id": 8, "method": "ping" });
        let resp = handle_request(None, &req).expect("要有响应");
        assert!(resp["result"].as_object().map(|o| o.is_empty()).unwrap_or(false));
    }

    #[test]
    fn malformed_json_is_parse_error() {
        let resp = handle_body(None, "{ not json").expect("要有响应");
        assert_eq!(resp["error"]["code"], -32700);
        assert!(resp["id"].is_null());
    }

    #[test]
    fn tools_list_has_the_ten_tools() {
        let req = json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" });
        let resp = handle_request(None, &req).expect("要有响应");
        let tools = resp["result"]["tools"].as_array().expect("tools 是数组");
        let names: Vec<&str> = tools
            .iter()
            .filter_map(|t| t.get("name").and_then(|n| n.as_str()))
            .collect();
        for expected in [
            "list_cats",
            "get_cat_schema",
            "upsert_cat",
            "patch_cat",
            "switch_cat",
            "delete_cat",
            "get_settings",
            "update_settings",
            "set_agent_status",
            "trigger_action",
        ] {
            assert!(names.contains(&expected), "少了工具 {}", expected);
        }
        assert_eq!(tools.len(), 10);
        for t in tools {
            assert!(t.get("description").and_then(|d| d.as_str()).is_some());
            assert!(t.get("inputSchema").map(|s| s.is_object()).unwrap_or(false));
        }
    }

    #[test]
    fn tools_call_without_app_is_a_tool_error_not_a_protocol_error() {
        let req = json!({
            "jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": { "name": "list_cats", "arguments": {} }
        });
        let resp = handle_request(None, &req).expect("要有响应");
        assert!(resp.get("error").is_none(), "工具失败不该是协议错误");
        assert_eq!(resp["result"]["isError"], true);
        let content = resp["result"]["content"].as_array().expect("content 是数组");
        assert_eq!(content[0]["type"], "text");
        assert!(content[0]["text"].as_str().unwrap_or("").contains("app handle"));
    }

    #[test]
    fn get_cat_schema_describes_the_format() {
        let req = json!({
            "jsonrpc": "2.0", "id": 4, "method": "tools/call",
            "params": { "name": "get_cat_schema", "arguments": {} }
        });
        let resp = handle_request(None, &req).expect("要有响应");
        assert_eq!(resp["result"]["isError"], false);
        let text = resp["result"]["content"][0]["text"].as_str().expect("文本");
        let schema: Value = serde_json::from_str(text).expect("是 JSON");
        assert_eq!(schema["type"], "object");
        assert!(schema["properties"]["id"].is_object());
        assert!(schema["properties"]["shape"]["properties"]["headSize"].is_object());
        assert_eq!(schema["x-builtinIds"].as_array().map(|a| a.len()), Some(10));
        assert!(schema["x-colors"]["fur"].is_object());
    }

    #[test]
    fn skin_validation_accepts_and_rejects() {
        validate_skin(&sample_skin()).expect("样例皮肤应该合法");

        let mut bad = sample_skin();
        bad["id"] = json!("jiba");
        assert!(validate_skin(&bad).unwrap_err().contains("内置"));

        let mut bad = sample_skin();
        bad["fur"] = json!("red");
        assert!(validate_skin(&bad).unwrap_err().contains("fur"));

        let mut bad = sample_skin();
        bad["shape"]["headSize"] = json!(9.0);
        assert!(validate_skin(&bad).unwrap_err().contains("headSize"));

        let mut bad = sample_skin();
        bad["name"] = json!("");
        assert!(validate_skin(&bad).is_err());

        let mut bad = sample_skin();
        bad["id"] = json!("has space");
        assert!(validate_skin(&bad).is_err());

        let mut bad = sample_skin();
        bad["legs"]["FL"] = json!("blue");
        assert!(validate_skin(&bad).is_err());

        let mut bad = sample_skin();
        bad["textures"] = json!({ "body": "http://example.com/a.png" });
        assert!(validate_skin(&bad).is_err());
    }

    #[test]
    fn merge_skin_merges_shape_one_level() {
        let base = json!({
            "id": "custom_a", "name": "A",
            "shape": { "headSize": 1.0, "eyeSize": 1.4 },
            "legs": { "FL": "#ffffff" },
            "fur": "#000000"
        });
        let merged = merge_skin(&base, &json!({ "shape": { "headSize": 1.2 }, "fur": "#ffffff" }));
        assert_eq!(merged["shape"]["headSize"], 1.2);
        assert_eq!(merged["shape"]["eyeSize"], 1.4, "没给的体型键要留着");
        assert_eq!(merged["fur"], "#ffffff");
        assert_eq!(merged["legs"]["FL"], "#ffffff");
    }

    #[test]
    fn custom_cats_skips_junk() {
        let skins = vec![
            json!({ "id": "custom_a", "name": "甲", "description": "备注" }),
            json!({ "id": "", "name": "没 id" }),
            json!({ "name": "也没 id" }),
        ];
        let cats = custom_cats(&skins);
        assert_eq!(cats.len(), 1);
        assert_eq!(cats[0]["id"], "custom_a");
        assert_eq!(cats[0]["builtin"], false);
        assert_eq!(cats[0]["description"], "备注");
    }

    #[test]
    fn builtin_table_matches_the_frontend() {
        assert_eq!(BUILTIN_COATS.len(), 10);
        assert!(is_builtin("jiba"));
        assert!(is_builtin("christmas"));
        assert!(!is_builtin("custom_abc"));
    }

    /// 发一个 HTTP 请求，读回完整响应（头 + body）。
    fn http_round_trip(addr: &str, request: &str) -> String {
        let mut stream = TcpStream::connect(addr).expect("连得上");
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("设超时");
        stream.write_all(request.as_bytes()).expect("写得出去");
        stream.flush().expect("flush");
        let mut out = String::new();
        let _ = stream.read_to_string(&mut out);
        out
    }

    /// 起一个只跑协议层（`app = None`）的服务，收 `n` 个连接。
    fn spawn_test_server(n: usize) -> String {
        // 令牌是进程级的 `OnceLock`：谁先起服务谁设，所有测试共用同一个。
        let _ = TOKEN.set(TEST_TOKEN.to_string());
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr").to_string();
        std::thread::spawn(move || {
            for _ in 0..n {
                let Ok((stream, _)) = listener.accept() else { break };
                serve_conn(None, stream);
            }
        });
        addr
    }

    /// 测试用的固定令牌（`OnceLock` 全进程只能设一次）。
    const TEST_TOKEN: &str = "0123456789abcdef0123456789abcdef";

    fn post(body: &str) -> String {
        post_with(body, &format!("Authorization: Bearer {}\r\n", TEST_TOKEN))
    }

    /// `extra` 是额外的请求头（每行以 `\r\n` 结尾，没有就空串）。
    fn post_with(body: &str, extra: &str) -> String {
        format!(
            "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\n{}Content-Length: {}\r\nConnection: close\r\n\r\n{}",
            extra,
            body.len(),
            body
        )
    }

    fn body_of(response: &str) -> &str {
        response
            .split_once("\r\n\r\n")
            .map(|(_, b)| b)
            .unwrap_or("")
    }

    #[test]
    fn http_initialize_tools_list_and_list_cats() {
        let addr = spawn_test_server(3);

        let resp = http_round_trip(
            &addr,
            &post(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#),
        );
        assert!(resp.starts_with("HTTP/1.1 200"), "{}", resp);
        let value: Value = serde_json::from_str(body_of(&resp)).expect("body 是 JSON");
        assert_eq!(value["result"]["protocolVersion"], PROTOCOL_VERSION);

        let resp = http_round_trip(&addr, &post(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#));
        assert!(resp.starts_with("HTTP/1.1 200"), "{}", resp);
        let value: Value = serde_json::from_str(body_of(&resp)).expect("body 是 JSON");
        assert_eq!(value["result"]["tools"].as_array().map(|a| a.len()), Some(10));

        let resp = http_round_trip(
            &addr,
            &post(
                r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"list_cats","arguments":{}}}"#,
            ),
        );
        assert!(resp.starts_with("HTTP/1.1 200"), "{}", resp);
        let value: Value = serde_json::from_str(body_of(&resp)).expect("body 是 JSON");
        assert_eq!(value["result"]["isError"], true, "没有 app handle 时应该是工具错误");
        assert_eq!(value["result"]["content"][0]["type"], "text");
    }

    #[test]
    fn http_health_and_notification_and_bad_json() {
        let addr = spawn_test_server(3);

        let resp = http_round_trip(
            &addr,
            "GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        );
        assert!(resp.starts_with("HTTP/1.1 200"), "{}", resp);
        assert!(body_of(&resp).contains("\"server\":\"littlething\""));

        let resp = http_round_trip(
            &addr,
            &post(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#),
        );
        assert!(resp.starts_with("HTTP/1.1 202"), "{}", resp);
        assert!(body_of(&resp).is_empty());

        let resp = http_round_trip(&addr, &post("{ not json"));
        assert!(resp.starts_with("HTTP/1.1 200"), "{}", resp);
        let value: Value = serde_json::from_str(body_of(&resp)).expect("body 是 JSON");
        assert_eq!(value["error"]["code"], -32700);
    }

    #[test]
    fn http_batch_and_unknown_path() {
        let addr = spawn_test_server(2);

        let resp = http_round_trip(
            &addr,
            &post(r#"[{"jsonrpc":"2.0","id":1,"method":"ping"},{"jsonrpc":"2.0","id":2,"method":"ping"}]"#),
        );
        let value: Value = serde_json::from_str(body_of(&resp)).expect("body 是 JSON");
        assert_eq!(value.as_array().map(|a| a.len()), Some(2));

        // 路径不存在：带着令牌来是 404（没令牌的话先被 401 拦下，见下一个测试）。
        let resp = http_round_trip(
            &addr,
            &format!(
                "GET /nope HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {}\r\nConnection: close\r\n\r\n",
                TEST_TOKEN
            ),
        );
        assert!(resp.starts_with("HTTP/1.1 404"), "{}", resp);
    }

    #[test]
    fn check_auth_pure() {
        let tok = Some("abc123");
        // 没令牌 / 令牌不对 / 方案不对 → 401。
        assert_eq!(check_auth(None, None, tok, false).map(|r| r.0), Some(401));
        assert_eq!(check_auth(None, Some("Bearer wrong"), tok, false).map(|r| r.0), Some(401));
        assert_eq!(check_auth(None, Some("Basic abc123"), tok, false).map(|r| r.0), Some(401));
        assert_eq!(check_auth(None, Some("Bearer abc12"), tok, false).map(|r| r.0), Some(401));
        // 对的令牌放行；方案名大小写不敏感、令牌前后多空格也认。
        assert_eq!(check_auth(None, Some("Bearer abc123"), tok, false), None);
        assert_eq!(check_auth(None, Some("bearer  abc123 "), tok, false), None);
        // 带 Origin 一律 403 —— 公开的 /health 也不例外。
        assert_eq!(
            check_auth(Some("https://evil.example"), Some("Bearer abc123"), tok, false).map(|r| r.0),
            Some(403)
        );
        assert_eq!(
            check_auth(Some("https://evil.example"), None, tok, true).map(|r| r.0),
            Some(403)
        );
        // 服务没起过（没令牌）：默认关门。
        assert_eq!(check_auth(None, Some("Bearer abc123"), None, false).map(|r| r.0), Some(401));
        // /health 不要令牌。
        assert_eq!(check_auth(None, None, tok, true), None);
    }

    #[test]
    fn ct_eq_matches_only_identical() {
        assert!(ct_eq("abc", "abc"));
        assert!(!ct_eq("abc", "abd"));
        assert!(!ct_eq("abc", "ab"));
        assert!(!ct_eq("ab", "abc"));
        assert!(!ct_eq("", "a"));
        assert!(ct_eq("", ""));
    }

    #[test]
    fn http_rejects_missing_or_wrong_token() {
        let addr = spawn_test_server(3);
        let body = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;

        let resp = http_round_trip(&addr, &post_with(body, ""));
        assert!(resp.starts_with("HTTP/1.1 401"), "{}", resp);
        assert!(resp.contains("WWW-Authenticate: Bearer"), "{}", resp);
        assert!(!body_of(&resp).contains("\"result\""), "{}", resp);

        let resp = http_round_trip(&addr, &post_with(body, "Authorization: Bearer nope\r\n"));
        assert!(resp.starts_with("HTTP/1.1 401"), "{}", resp);

        // 带对了令牌：协议层照常工作。
        let resp = http_round_trip(&addr, &post(body));
        assert!(resp.starts_with("HTTP/1.1 200"), "{}", resp);
        let value: Value = serde_json::from_str(body_of(&resp)).expect("body 是 JSON");
        assert_eq!(value["id"], 1);
    }

    #[test]
    fn http_rejects_browser_origin() {
        let addr = spawn_test_server(3);
        let body = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;

        // 令牌是对的，但带着 Origin（浏览器跨站请求）→ 403，请求体碰都没碰。
        let resp = http_round_trip(
            &addr,
            &post_with(
                body,
                &format!("Authorization: Bearer {}\r\nOrigin: https://evil.example\r\n", TEST_TOKEN),
            ),
        );
        assert!(resp.starts_with("HTTP/1.1 403"), "{}", resp);
        assert!(!body_of(&resp).contains("\"result\""), "{}", resp);

        // /health 不要令牌……
        let resp = http_round_trip(
            &addr,
            "GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        );
        assert!(resp.starts_with("HTTP/1.1 200"), "{}", resp);

        // ……但浏览器跨站来探一样不行。
        let resp = http_round_trip(
            &addr,
            "GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\nOrigin: https://evil.example\r\nConnection: close\r\n\r\n",
        );
        assert!(resp.starts_with("HTTP/1.1 403"), "{}", resp);
    }
}
