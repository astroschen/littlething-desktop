//! 把 agent 的窗口提到前台（「带路」）。
//!
//! 只做三件事：
//!   1. 从 hook 报上来的**属主 PID**（`agent.rs` 的 `owner_pid`：Claude Code 本体那层）
//!      起，顺进程树往上最多 12 层 —— 终端 / IDE 里跑的 agent 窗口在祖先进程上；
//!   2. 在每一层找这个进程的**可见顶层窗口**；
//!   3. 把它提到前台（最小化先还原；抢不到就挂输入队列再试；还不行闪任务栏）。
//!
//! 三条补出来的规矩（都是实测踩出来的，见 `target_pids` / `jump`）：
//!   - **不往桌面外壳上跳**：`explorer.exe` 几乎是所有进程树的尽头，它名下的窗口是桌面、
//!     任务栏和文件管理器。真正的窗口没找着就跳到它，用户看到的是「文件管理器弹出来了」。
//!   - **传统控制台的窗口在子进程上**：`cmd` / `powershell` 自己没有窗口，窗口属于它拉起来的
//!     `conhost.exe`。只在祖先链上找的话，这种终端永远找不到。
//!   - **Windows Terminal 跟 shell 在进程树上不挨着**：它由系统的终端服务拉起，既不是 shell
//!     的祖先也不是它的子进程，链上怎么找都找不到。链上都没有窗口时，退而求其次把终端程序里
//!     最靠前的那个可见窗口提上来（具体是哪个标签页，进程树和窗口属性里都看不出来）。
//!
//! ⚠️ **不读窗口标题**：窗口标题里有文件名、命令、网页标题 —— 小叽不需要它，
//!    所以压根不读，只看「这个窗口属于哪个进程、看不看得见」。
//!
//! ⚠️ macOS / Linux 这一批先不做：返回 `unsupported`（macOS 要按 PID 激活
//!    `NSRunningApplication`，Linux 要看桌面环境，留到后面）。

use serde::Serialize;
use std::collections::HashMap;

/// 往上找几层（跟 `agent.rs` 的 `owner_pid` 一个数）。
const MAX_ANCESTOR_LEVELS: usize = 12;

/// 跳过去的结果。
///
/// `reason` 是**机器可读代号**（跟 `capability.reason` 一个规矩），不是给人看的句子：
/// `noPid` / `noWindow` / `notForeground` / `unsupported`；成功时是空串。
#[derive(Debug, Clone, Serialize)]
pub struct JumpResult {
    pub ok: bool,
    pub reason: &'static str,
}

impl JumpResult {
    // 只有 Windows 那条路用得上；别的平台留着备用。
    #[allow(dead_code)]
    pub(crate) fn ok() -> Self {
        Self {
            ok: true,
            reason: "",
        }
    }
    pub(crate) fn fail(reason: &'static str) -> Self {
        Self {
            ok: false,
            reason,
        }
    }
}

/// 从 `owner_pid` 起顺进程树往上列候选 PID（最近的祖先在前）。
///
/// 纯函数：吃一张 `pid → (父 pid, 进程名)` 的表，单测直接测它。
/// 防住两种脏数据：自己当自己的爹（PID 复用 / 快照脏）、父 PID 是 0。
pub fn candidate_pids(owner_pid: u32, table: &HashMap<u32, (u32, String)>) -> Vec<u32> {
    let mut out: Vec<u32> = Vec::with_capacity(MAX_ANCESTOR_LEVELS);
    let mut pid = owner_pid;
    for _ in 0..MAX_ANCESTOR_LEVELS {
        if pid == 0 || out.contains(&pid) {
            break;
        }
        out.push(pid);
        match table.get(&pid) {
            Some((ppid, _)) if *ppid != 0 && *ppid != pid => pid = *ppid,
            _ => break,
        }
    }
    out
}

/// 桌面外壳（不含扩展名、小写）。祖先链走到它就停。
const DESKTOP_SHELL: &str = "explorer";

/// 传统控制台窗口的宿主进程（不含扩展名、小写）—— shell 拉起来的**子进程**。
const CONSOLE_HOSTS: [&str; 2] = ["conhost", "openconsole"];

/// 终端程序（不含扩展名、小写）。链上找不到窗口时的兜底，见 `jump`。
const TERMINAL_APPS: [&str; 1] = ["windowsterminal"];

fn base_name(name: &str) -> &str {
    name.strip_suffix(".exe").unwrap_or(name)
}

/// 进程名（带不带 `.exe`、大小写都无所谓）是不是 `wanted` 里的某一个。
fn is_named(name: &str, wanted: &[&str]) -> bool {
    let base = base_name(name);
    wanted.iter().any(|w| base.eq_ignore_ascii_case(w))
}

/// 这个会话的窗口可能落在哪些进程上，由近到远。纯函数，单测直接测它。
///
/// = 祖先链（`candidate_pids`）+ 两条规矩：
///
/// - **到 `explorer.exe` 为止**：它名下的窗口是桌面 / 任务栏 / 文件管理器，不是「那个任务的窗口」。
///   用户实测：终端里的任务点气泡，弹出来的是文件管理器 —— 就是这么来的。
/// - **每一层后面跟它的控制台宿主子进程**：`cmd` / `powershell` 自己没有窗口，
///   传统控制台的窗口在它拉起来的 `conhost.exe` 上。Windows Terminal / mintty / IDE
///   的窗口在祖先上，本来就找得到；只有传统控制台需要这一条。
pub fn target_pids(owner_pid: u32, table: &HashMap<u32, (u32, String)>) -> Vec<u32> {
    let mut out: Vec<u32> = Vec::new();
    for pid in candidate_pids(owner_pid, table) {
        let name = table.get(&pid).map(|(_, n)| n.as_str()).unwrap_or("");
        if is_named(name, &[DESKTOP_SHELL]) {
            break;
        }
        out.push(pid);
        // 这一层拉起来的控制台宿主（可能有多个；按 pid 排一下，顺序才稳定）。
        let mut hosts: Vec<u32> = table
            .iter()
            .filter(|(child, (ppid, cname))| {
                *ppid == pid && **child != pid && is_named(cname, &CONSOLE_HOSTS)
            })
            .map(|(child, _)| *child)
            .collect();
        hosts.sort_unstable();
        out.extend(hosts);
    }
    out
}

/// 快照里所有的终端程序进程（按 pid 排好，顺序稳定）。纯函数，单测直接测它。
///
/// Windows Terminal 由系统的终端服务（`svchost` → `WindowsTerminal.exe -Embedding`）拉起，
/// 跟 shell 之间在进程树上没有任何父子关系 —— 只能「这台机器上开着哪些终端进程」这么找。
pub fn terminal_app_pids(table: &HashMap<u32, (u32, String)>) -> Vec<u32> {
    let mut out: Vec<u32> = table
        .iter()
        .filter(|(_, (_, name))| is_named(name, &TERMINAL_APPS))
        .map(|(pid, _)| *pid)
        .collect();
    out.sort_unstable();
    out
}

/// 把 `owner_pid` 这个会话的窗口提到前台。
#[cfg(target_os = "windows")]
pub fn jump(owner_pid: u32) -> JumpResult {
    if owner_pid == 0 {
        return JumpResult::fail("noPid");
    }
    let table = crate::agent::proc_probe::table();
    for pid in target_pids(owner_pid, &table) {
        if let Some(&hwnd) = win::visible_windows_of(pid).first() {
            return win::raise(hwnd);
        }
    }
    // 链上都没有窗口：控制台多半被交给了 Windows Terminal（见 `terminal_app_pids`）。
    // 退而求其次，把终端程序里最靠前的那个可见窗口提上来 —— 至少回到终端，而不是开设置页。
    if let Some(hwnd) = win::first_window_of_any(&terminal_app_pids(&table)) {
        return win::raise(hwnd);
    }
    JumpResult::fail("noWindow")
}

#[cfg(not(target_os = "windows"))]
pub fn jump(_owner_pid: u32) -> JumpResult {
    JumpResult::fail("unsupported")
}

/// 现在在前台的那个窗口属于哪个进程。**不读标题。**
///
/// 「待验收」靠它：你把某个会话的窗口切到前台 = 你看过了（见 `AgentHub::auto_seen`）。
#[cfg(target_os = "windows")]
pub fn foreground_pid() -> Option<u32> {
    win::foreground_pid()
}

#[cfg(not(target_os = "windows"))]
pub fn foreground_pid() -> Option<u32> {
    None
}

#[cfg(target_os = "windows")]
mod win {
    use super::JumpResult;
    use std::ffi::c_void;
    use windows::Win32::Foundation::{BOOL, FALSE, HWND, LPARAM, TRUE};
    use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, FlashWindowEx, GetForegroundWindow, GetWindow, GetWindowLongW,
        GetWindowThreadProcessId, IsIconic, IsWindowVisible, SetForegroundWindow, ShowWindow,
        FLASHWINFO, FLASHW_TIMERNOFG, FLASHW_TRAY, GWL_EXSTYLE, GW_OWNER, SW_RESTORE,
        WS_EX_TOOLWINDOW,
    };

    struct EnumCtx<'a> {
        pids: &'a [u32],
        out: Vec<isize>,
        /// 只要第一个（Z 序最靠前的那个）就收工。
        first_only: bool,
    }

    /// `EnumWindows` 的回调：留下这些进程的可见顶层窗口。
    ///
    /// ⚠️ 这是 `extern "system"` 回调 —— 里面**不能 panic**（跨 FFI 边界 unwind 是未定义行为），
    ///    所以全程不用 `unwrap` / 索引。
    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam.0 as *mut EnumCtx);
        let mut pid = 0u32;
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if ctx.pids.contains(&pid)
            && IsWindowVisible(hwnd).as_bool()
            // 有 owner 的是被别的窗口拥有的（对话框 / 工具窗），不是「那个程序的主窗口」。
            //
            // ⚠️ `GetWindow` 在 windows-rs 里返回 `Result`：Win32 返回 NULL（= 没有 owner）
            //    会被它包成 `Err`。所以 `Err` 恰恰是「没有 owner」，不是「查不到」。
            //    第一版把 `Err` 当成「不是主窗口」，结果所有窗口都被筛掉了。
            && match GetWindow(hwnd, GW_OWNER) {
                Ok(owner) => owner.0.is_null(),
                Err(_) => true,
            }
            // 工具窗口（调色板、输入法条之类）不算。
            && (GetWindowLongW(hwnd, GWL_EXSTYLE) & WS_EX_TOOLWINDOW.0 as i32) == 0
        {
            ctx.out.push(hwnd.0 as isize);
            if ctx.first_only {
                return FALSE;
            }
        }
        TRUE
    }

    /// 枚举这些进程的可见顶层窗口，按 Z 序（最上面的在前）。**不读标题。**
    fn enumerate(pids: &[u32], first_only: bool) -> Vec<isize> {
        let mut ctx = EnumCtx {
            pids,
            out: Vec::new(),
            first_only,
        };
        unsafe {
            let _ = EnumWindows(Some(enum_cb), LPARAM(&mut ctx as *mut EnumCtx as isize));
        }
        ctx.out
    }

    /// 这个进程的可见顶层窗口，按 Z 序（最上面的在前）。**不读标题。**
    pub fn visible_windows_of(pid: u32) -> Vec<isize> {
        enumerate(&[pid], false)
    }

    /// 这些进程里 Z 序最靠前的那个可见顶层窗口（跨进程比，所以要一趟枚举完）。**不读标题。**
    pub fn first_window_of_any(pids: &[u32]) -> Option<isize> {
        enumerate(pids, true).into_iter().next()
    }

    /// 前台窗口属于哪个进程。**不读标题。**
    pub fn foreground_pid() -> Option<u32> {
        unsafe {
            let h = GetForegroundWindow();
            if h.0.is_null() {
                return None;
            }
            let mut pid = 0u32;
            let _ = GetWindowThreadProcessId(h, Some(&mut pid));
            if pid == 0 {
                None
            } else {
                Some(pid)
            }
        }
    }

    /// 把窗口提到前台。返回 `{ ok, reason }`。
    pub fn raise(hwnd: isize) -> JumpResult {
        // windows 0.58 的 `HWND` 里装的是 `*mut c_void`；对外统一用 `isize`（`power.rs` 也这么转）。
        let h = HWND(hwnd as *mut c_void);
        unsafe {
            if IsIconic(h).as_bool() {
                let _ = ShowWindow(h, SW_RESTORE);
            }
            // `SetForegroundWindow` 返回 true 不等于真的到了前台 —— 再核一次。
            if SetForegroundWindow(h).as_bool() && GetForegroundWindow() == h {
                return JumpResult::ok();
            }
            // 抢不到（Windows 不让后台进程随便抢前台）：把自己挂到前台线程的输入队列上再试一次。
            let fg = GetForegroundWindow();
            if fg != HWND::default() {
                let mut fg_tid = 0u32;
                let _ = GetWindowThreadProcessId(fg, Some(&mut fg_tid));
                let me = GetCurrentThreadId();
                let _ = AttachThreadInput(me, fg_tid, TRUE);
                let raised = SetForegroundWindow(h).as_bool() && GetForegroundWindow() == h;
                let _ = AttachThreadInput(me, fg_tid, FALSE);
                if raised {
                    return JumpResult::ok();
                }
            }
            // 还不行：闪任务栏图标，用户自己点一下。
            let info = FLASHWINFO {
                cbSize: std::mem::size_of::<FLASHWINFO>() as u32,
                hwnd: h,
                dwFlags: FLASHW_TRAY | FLASHW_TIMERNOFG,
                uCount: 3,
                dwTimeout: 0,
            };
            let _ = FlashWindowEx(&info);
        }
        JumpResult::fail("notForeground")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table_of(rows: &[(u32, u32, &str)]) -> HashMap<u32, (u32, String)> {
        rows.iter()
            .map(|(pid, ppid, name)| (*pid, (*ppid, name.to_string())))
            .collect()
    }

    #[test]
    fn candidate_pids_walks_up_and_stops() {
        // node.exe（Claude Code 本体）→ pwsh.exe → WindowsTerminal.exe
        let table = table_of(&[
            (10, 20, "node.exe"),
            (20, 30, "pwsh.exe"),
            (30, 0, "windowsterminal.exe"),
            (40, 40, "self.exe"),
        ]);
        assert_eq!(candidate_pids(10, &table), vec![10, 20, 30]);
        // 不在表里：只有它自己（再往上就不知道了）。
        assert_eq!(candidate_pids(99, &table), vec![99]);
        // 自己当自己的爹（PID 复用 / 快照脏）：不能死循环。
        assert_eq!(candidate_pids(40, &table), vec![40]);
        // 0 不算进程。
        assert!(candidate_pids(0, &table).is_empty());
    }

    #[test]
    fn candidate_pids_stops_at_the_level_limit() {
        let rows: Vec<(u32, u32, &str)> = (1..=20u32).map(|i| (i, i + 1, "x.exe")).collect();
        let table = table_of(&rows);
        let chain = candidate_pids(1, &table);
        assert_eq!(chain.len(), MAX_ANCESTOR_LEVELS);
        assert_eq!(chain[0], 1);
        assert_eq!(chain[MAX_ANCESTOR_LEVELS - 1], MAX_ANCESTOR_LEVELS as u32);
    }

    #[test]
    fn target_pids_adds_the_console_host_child() {
        // claude → cmd → explorer；cmd 拉起了一个 conhost（传统控制台的窗口在它身上）。
        let table = table_of(&[
            (10, 20, "claude.exe"),
            (20, 30, "cmd.exe"),
            (30, 0, "explorer.exe"),
            (40, 20, "conhost.exe"),
        ]);
        assert_eq!(target_pids(10, &table), vec![10, 20, 40]);
    }

    #[test]
    fn target_pids_stops_at_the_desktop_shell() {
        // 传统控制台、但 conhost 不在快照里：走到 explorer 就得停 ——
        // 跳到它名下的窗口，用户看到的是文件管理器弹出来。
        let table = table_of(&[
            (10, 20, "pwsh.exe"),
            (20, 30, "explorer.exe"),
            (30, 40, "svchost.exe"),
            (40, 0, "wininit.exe"),
            (50, 20, "notepad.exe"),
        ]);
        assert_eq!(target_pids(10, &table), vec![10]);
        // 从 explorer 自己开始：空（它名下的窗口没有一个是「任务的窗口」）。
        assert!(target_pids(20, &table).is_empty());
    }

    #[test]
    fn target_pids_keeps_a_plain_chain() {
        // Windows Terminal / IDE：窗口在祖先上，链原样保留。
        let table = table_of(&[
            (10, 20, "node.exe"),
            (20, 30, "pwsh.exe"),
            (30, 0, "windowsterminal.exe"),
        ]);
        assert_eq!(target_pids(10, &table), vec![10, 20, 30]);
        assert!(target_pids(0, &table).is_empty());
    }

    #[test]
    fn target_pids_only_follows_console_hosts() {
        // shell 的别的子进程（notepad）不是窗口宿主；两个控制台宿主按 pid 排在这一层后面；
        // 祖先链接着往下走（windowsterminal 在第 20 号）。
        let table = table_of(&[
            (10, 20, "cmd.exe"),
            (20, 0, "windowsterminal.exe"),
            (30, 10, "notepad.exe"),
            (50, 10, "conhost.exe"),
            (40, 10, "OpenConsole.exe"),
        ]);
        assert_eq!(target_pids(10, &table), vec![10, 40, 50, 20]);
        // 自己当自己的爹的 conhost（脏数据）不会让这一层多出一条。
        let dirty = table_of(&[(10, 20, "cmd.exe"), (20, 0, "x.exe"), (10, 10, "conhost.exe")]);
        assert_eq!(target_pids(10, &dirty), vec![10]);
    }

    #[test]
    fn terminal_app_pids_picks_only_terminal_apps() {
        // Windows Terminal 跟 shell 不挨着（ppid 是 svchost），只能按名字挑。
        let table = table_of(&[
            (10, 20, "claude.exe"),
            (20, 30, "cmd.exe"),
            (30, 0, "explorer.exe"),
            (40, 50, "conhost.exe"),
            (50, 60, "svchost.exe"),
            (70, 60, "WindowsTerminal.exe"),
            (80, 60, "OpenConsole.exe"),
            (90, 60, "windowsterminal.exe"),
        ]);
        assert_eq!(terminal_app_pids(&table), vec![70, 90]);
        // 没有任何终端程序：空（`jump` 就不去兜底，直接报 noWindow）。
        let none = table_of(&[(10, 0, "notepad.exe")]);
        assert!(terminal_app_pids(&none).is_empty());
    }
}
