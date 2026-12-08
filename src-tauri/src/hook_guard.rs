//! 键盘钩子自愈（Windows）。
//!
//! 照 KuroCat 的 `src-tauri/src/game_detect.rs`（`CadKeyboardRehookGuard`）和
//! `src-tauri/src/input_hook.rs`（`is_cad_confirming_typing_key`）搬过来，MIT 许可，
//! 声明见 `THIRD_PARTY_LICENSES.md`。这里全是纯逻辑（不碰任何系统 API），所以能单测；
//! 真正拆装钩子的那几行在 `input.rs`，判断「CAD 在不在前台」的在 `power.rs`。
//!
//! ## 为什么需要它
//!
//! Windows 的低层键盘钩子（`WH_KEYBOARD_LL`）是一条**后进先出**的链：后装的先被调用。
//! CAD / 三维软件（AutoCAD 配 ARX / LISP 插件之类）如果比小叽**晚**启动，它自己的
//! 键盘钩子就排在小叽前面；那个钩子要是不调 `CallNextHookEx`，小叽就一个键也收不到 ——
//! 键盘浮窗和快捷键一起哑掉，只能重启小叽。
//!
//! ## 怎么治
//!
//! CAD 进前台时，把小叽的钩子**重装一次**（拆掉再装 → 回到链头），之后按
//! 4s → 10s → 20s → 35s → 60s 的节奏再试几次 —— 插件可能加载得很慢。
//! 什么时候停：CAD 的主窗口在前台时**真的收到了一个打字键**（说明链头已经是我们的）。
//! 每个 CAD 进程最多 10 次。

use std::time::{Duration, Instant};

/// 一个 CAD 进程的记录。
#[derive(Debug, Clone)]
struct CadPidState {
    pid: u32,
    last_hwnd: isize,
    rehooks_done: u8,
    last_rehook_at: Instant,
    /// 这一轮「分阶段重试」的起点（进前台 / 换窗口的那一刻）。
    stage_anchor: Instant,
    next_settle_stage: usize,
    /// 上一次看这个进程时，「打字键计数」是多少。
    kb_tick_in_cad: u32,
    confirmed_kb_alive: bool,
}

/// 判断「要不要重装键盘钩子」的状态机。
#[derive(Debug, Default)]
pub struct CadKeyboardRehookGuard {
    active_cad_pid: Option<u32>,
    entries: Vec<CadPidState>,
}

impl CadKeyboardRehookGuard {
    const MAX_TRACKED_PIDS: usize = 16;
    const MAX_REHOOKS_PER_PID: u8 = 10;
    const REENTRY_MIN_GAP: Duration = Duration::from_secs(2);
    const SETTLE_DELAYS: &'static [Duration] = &[
        Duration::from_secs(4),
        Duration::from_secs(10),
        Duration::from_secs(20),
        Duration::from_secs(35),
        Duration::from_secs(60),
    ];

    /// 暂停监听（钩子都拆了）时调用：把「当前 CAD」清掉，恢复之后重新评估。
    pub fn on_paused(&mut self) {
        self.active_cad_pid = None;
    }

    /// 每轮探测调一次；返回 `true` = 该重装键盘钩子了。
    ///
    /// - `is_cad_fg`：前台是不是 CAD / 三维软件。
    /// - `fg_pid` / `fg_hwnd`：前台进程的 id 和它的顶层窗口。
    /// - `last_typing_kb_tick`：「收到过几个打字键」的计数（0 = 从没收到过）。
    /// - `allow_confirm`：前台窗口是不是 CAD 自己的主窗口。
    ///   标准对话框（`#32770`，打开 / 保存）里的打字不算数 ——
    ///   对话框是另一个窗口，收到键不代表主窗口那条链通了。
    pub fn evaluate(
        &mut self,
        is_cad_fg: bool,
        fg_pid: u32,
        fg_hwnd: isize,
        last_typing_kb_tick: u32,
        allow_confirm: bool,
        now: Instant,
    ) -> bool {
        if !is_cad_fg || fg_pid == 0 || fg_hwnd == 0 {
            self.active_cad_pid = None;
            return false;
        }

        let stayed_in_same_cad = self.active_cad_pid == Some(fg_pid);
        self.active_cad_pid = Some(fg_pid);

        if let Some(pos) = self.entries.iter().position(|e| e.pid == fg_pid) {
            let entry = &mut self.entries[pos];
            // 只有「这个 CAD 一直在前台、而且是主窗口、而且打字键计数真的动了」
            // 才算确认钩子活着。
            if stayed_in_same_cad
                && allow_confirm
                && last_typing_kb_tick != 0
                && last_typing_kb_tick != entry.kb_tick_in_cad
            {
                entry.confirmed_kb_alive = true;
                entry.kb_tick_in_cad = last_typing_kb_tick;
                entry.last_hwnd = fg_hwnd;
                return false;
            }
            // 在别的程序里打的字（Alt+Tab 出去又回来）、或者在对话框里打的字，
            // 只把基线刷新掉，不能拿来确认。
            if !stayed_in_same_cad || !allow_confirm {
                entry.kb_tick_in_cad = last_typing_kb_tick;
            }
            if entry.confirmed_kb_alive {
                entry.last_hwnd = fg_hwnd;
                return false;
            }
            if entry.rehooks_done >= Self::MAX_REHOOKS_PER_PID {
                entry.last_hwnd = fg_hwnd;
                return false;
            }

            let elapsed = now.saturating_duration_since(entry.last_rehook_at);
            let hwnd_changed = fg_hwnd != entry.last_hwnd;
            entry.last_hwnd = fg_hwnd;

            // 重新进前台，或者它换了顶层窗口（启动画面 → 主窗口）：
            // 隔够 2 秒就再装一次，并把分阶段重试的起点重置。
            if !stayed_in_same_cad || hwnd_changed {
                entry.stage_anchor = now;
                entry.next_settle_stage = 0;
                if elapsed >= Self::REENTRY_MIN_GAP {
                    entry.rehooks_done = entry.rehooks_done.saturating_add(1);
                    entry.last_rehook_at = now;
                    entry.kb_tick_in_cad = last_typing_kb_tick;
                    return true;
                }
                return false;
            }

            // 同一个窗口一直待着：按 4s → 10s → 20s → 35s → 60s 的节奏再试。
            let stage_elapsed = now.saturating_duration_since(entry.stage_anchor);
            if entry.next_settle_stage < Self::SETTLE_DELAYS.len()
                && stage_elapsed >= Self::SETTLE_DELAYS[entry.next_settle_stage]
            {
                while entry.next_settle_stage < Self::SETTLE_DELAYS.len()
                    && stage_elapsed >= Self::SETTLE_DELAYS[entry.next_settle_stage]
                {
                    entry.next_settle_stage += 1;
                }
                entry.rehooks_done = entry.rehooks_done.saturating_add(1);
                entry.last_rehook_at = now;
                entry.kb_tick_in_cad = last_typing_kb_tick;
                return true;
            }

            return false;
        }

        // 第一次见到这个 CAD 进程：进来就重装一次。
        if self.entries.len() >= Self::MAX_TRACKED_PIDS {
            self.entries.remove(0);
        }
        self.entries.push(CadPidState {
            pid: fg_pid,
            last_hwnd: fg_hwnd,
            rehooks_done: 1,
            last_rehook_at: now,
            stage_anchor: now,
            next_settle_stage: 0,
            kb_tick_in_cad: last_typing_kb_tick,
            confirmed_kb_alive: false,
        });
        true
    }
}

const WM_KEYDOWN_CODE: u32 = 0x0100;
const LLKHF_ALTDOWN: u32 = 0x20;

/// 「这一下算不算真的在打字」。
///
/// 只有这种键才被当成「钩子还活着」的证据：CAD 里画图全靠命令和字符键；
/// 要是把 `Ctrl` / `Alt` / `Esc` / 功能键也算进去，别的程序抢先吞掉它们时
/// 我们会误以为钩子没事。
///
/// - `msg`：`WM_KEYDOWN` / `WM_SYSKEYDOWN` / `WM_KEYUP` …（只有 `WM_KEYDOWN` 算数）。
/// - `mapped_vk`：虚拟键码（主键盘回车是 `0x0D`，小键盘回车传 `0x10D`）。
/// - `flags`：`KBDLLHOOKSTRUCT.flags`。
/// - `ctrl_down`：Ctrl 现在是不是按着（自己跟踪的）。
pub fn is_confirming_typing_key(msg: u32, mapped_vk: u32, flags: u32, ctrl_down: bool) -> bool {
    if msg != WM_KEYDOWN_CODE || (flags & LLKHF_ALTDOWN) != 0 || ctrl_down {
        return false;
    }

    matches!(
        mapped_vk,
        0x41..=0x5A       // A..Z
            | 0x30..=0x39 // 0..9
            | 0x60..=0x6F // 小键盘的数字和运算符
            | 0x20        // 空格
            | 0x0D        // 回车
            | 0x10D       // 小键盘回车
            | 0x08        // 退格
            | 0xBA..=0xC0 // 标点
            | 0xDB..=0xDF // 标点
            | 0xE2        // OEM_102
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn cad_rehook_handles_startup_order_staged_settle_dialogs_and_confirmation() {
        let t0 = Instant::now();
        let mut guard = CadKeyboardRehookGuard::default();

        // 前台不是 CAD：什么都不做。
        assert!(!guard.evaluate(false, 50, 1001, 10, true, t0));

        // 1) AutoCAD 比小叽晚启动（启动画面 2001）→ 立刻重装 #1。
        assert!(guard.evaluate(true, 4242, 2001, 10, true, t0));
        // 同一个窗口、还没到 4 秒：别折腾。
        assert!(!guard.evaluate(true, 4242, 2001, 10, true, t0 + Duration::from_secs(1)));

        // 2) 3 秒后从启动画面换成主窗口 2002 → 重装 #2（分阶段重试的起点跟着挪）。
        assert!(guard.evaluate(true, 4242, 2002, 10, true, t0 + Duration::from_secs(3)));
        // 起点往后 3 秒：还没到 4 秒。
        assert!(!guard.evaluate(true, 4242, 2002, 10, true, t0 + Duration::from_secs(6)));
        // 起点往后 4 秒 → 重装 #3。
        assert!(guard.evaluate(true, 4242, 2002, 10, true, t0 + Duration::from_secs(7)));

        // 3) 用户 Alt+Tab 去记事本打了字（计数 10 → 99）再切回来：
        //    记事本里的打字**不能**当成「CAD 里钩子是活的」。
        assert!(!guard.evaluate(false, 77, 3001, 99, true, t0 + Duration::from_secs(8)));
        assert!(guard.evaluate(true, 4242, 2002, 99, true, t0 + Duration::from_secs(10))); // #4

        // 4) 快捷键（Alt+Q 之类）不会让计数动（还是 99），所以还是「没确认」，
        //    分阶段重试继续走。
        assert!(!guard.evaluate(true, 4242, 2002, 99, true, t0 + Duration::from_secs(13)));
        assert!(guard.evaluate(true, 4242, 2002, 99, true, t0 + Duration::from_secs(14))); // #5

        // 5) 在 `#32770` 打开 / 保存对话框里打文件名（计数 99 → 150）：
        //    对话框开着和刚关掉都不算确认。
        assert!(!guard.evaluate(true, 4242, 2099, 150, false, t0 + Duration::from_secs(15)));
        assert!(guard.evaluate(true, 4242, 2002, 150, true, t0 + Duration::from_secs(17))); // #6

        // 6) 10 次用完就收手。
        assert!(guard.evaluate(true, 4242, 2003, 150, true, t0 + Duration::from_secs(20))); // #7
        assert!(guard.evaluate(true, 4242, 2004, 150, true, t0 + Duration::from_secs(23))); // #8
        assert!(guard.evaluate(true, 4242, 2005, 150, true, t0 + Duration::from_secs(26))); // #9
        assert!(guard.evaluate(true, 4242, 2006, 150, true, t0 + Duration::from_secs(29))); // #10
        assert!(!guard.evaluate(true, 4242, 2007, 150, true, t0 + Duration::from_secs(40))); // 到顶了

        // 7) 新的 CAD 进程（5000）：主窗口在前台时真的收到了打字键（200 → 225）
        //    → 立刻确认，之后换窗口也不再折腾。
        assert!(guard.evaluate(true, 5000, 4001, 200, true, t0 + Duration::from_secs(50)));
        assert!(!guard.evaluate(true, 5000, 4001, 225, true, t0 + Duration::from_secs(52)));
        assert!(!guard.evaluate(true, 5000, 4001, 225, true, t0 + Duration::from_secs(55)));
        assert!(!guard.evaluate(true, 5000, 4002, 225, true, t0 + Duration::from_secs(70)));

        // 8) 插件加载特别慢（同一个窗口、60 多秒没人打字）：
        //    4s → 10s → 20s → 35s → 60s 各装一次，然后停。
        let t_slow = t0 + Duration::from_secs(100);
        assert!(guard.evaluate(true, 6000, 5001, 300, true, t_slow)); // #1 进来
        assert!(!guard.evaluate(true, 6000, 5001, 300, true, t_slow + Duration::from_secs(3)));
        assert!(guard.evaluate(true, 6000, 5001, 300, true, t_slow + Duration::from_secs(4))); // #2
        assert!(!guard.evaluate(true, 6000, 5001, 300, true, t_slow + Duration::from_secs(9)));
        assert!(guard.evaluate(true, 6000, 5001, 300, true, t_slow + Duration::from_secs(10))); // #3
        assert!(!guard.evaluate(true, 6000, 5001, 300, true, t_slow + Duration::from_secs(19)));
        assert!(guard.evaluate(true, 6000, 5001, 300, true, t_slow + Duration::from_secs(20))); // #4
        assert!(!guard.evaluate(true, 6000, 5001, 300, true, t_slow + Duration::from_secs(34)));
        assert!(guard.evaluate(true, 6000, 5001, 300, true, t_slow + Duration::from_secs(35))); // #5
        assert!(!guard.evaluate(true, 6000, 5001, 300, true, t_slow + Duration::from_secs(59)));
        assert!(guard.evaluate(true, 6000, 5001, 300, true, t_slow + Duration::from_secs(60))); // #6
        assert!(!guard.evaluate(true, 6000, 5001, 300, true, t_slow + Duration::from_secs(120)));
    }

    #[test]
    fn pausing_clears_the_active_cad_so_resume_re_evaluates() {
        let t0 = Instant::now();
        let mut guard = CadKeyboardRehookGuard::default();
        assert!(guard.evaluate(true, 7000, 6001, 5, true, t0)); // #1
        guard.on_paused();
        // 恢复后 1 秒：间隔不够，不再装（分阶段重试的起点挪到这一刻）。
        assert!(!guard.evaluate(true, 7000, 6001, 5, true, t0 + Duration::from_secs(1)));
        assert!(!guard.evaluate(true, 7000, 6001, 5, true, t0 + Duration::from_secs(3)));
        // 恢复后 5 秒（起点往后 4 秒）→ #2。
        assert!(guard.evaluate(true, 7000, 6001, 5, true, t0 + Duration::from_secs(5)));
    }

    #[test]
    fn confirming_typing_key_accepts_plain_typing_and_rejects_shortcuts() {
        const WM_KEYDOWN: u32 = 0x0100;
        const WM_KEYUP: u32 = 0x0101;
        const WM_SYSKEYDOWN: u32 = 0x0104;
        const WM_SYSKEYUP: u32 = 0x0105;
        const LLKHF_EXTENDED: u32 = 0x01;
        const LLKHF_ALTDOWN: u32 = 0x20;
        let ok = is_confirming_typing_key;

        // 打字和 CAD 命令键算证据。
        assert!(ok(WM_KEYDOWN, 0x41, 0, false)); // A
        assert!(ok(WM_KEYDOWN, 0x4C, 0, false)); // L（Line）
        assert!(ok(WM_KEYDOWN, 0x5A, 0, false)); // Z
        assert!(ok(WM_KEYDOWN, 0x30, 0, false)); // 0
        assert!(ok(WM_KEYDOWN, 0x39, 0, false)); // 9
        assert!(ok(WM_KEYDOWN, 0x60, 0, false)); // 小键盘 0
        assert!(ok(WM_KEYDOWN, 0x69, 0, false)); // 小键盘 9
        assert!(ok(WM_KEYDOWN, 0x6B, 0, false)); // 小键盘 +
        assert!(ok(WM_KEYDOWN, 0x6E, 0, false)); // 小键盘 .
        assert!(ok(WM_KEYDOWN, 0x6F, LLKHF_EXTENDED, false)); // 小键盘 /
        assert!(ok(WM_KEYDOWN, 0x20, 0, false)); // 空格
        assert!(ok(WM_KEYDOWN, 0x0D, 0, false)); // 回车
        assert!(ok(WM_KEYDOWN, 0x10D, LLKHF_EXTENDED, false)); // 小键盘回车
        assert!(ok(WM_KEYDOWN, 0x08, 0, false)); // 退格
        assert!(ok(WM_KEYDOWN, 0xBA, 0, false)); // ;
        assert!(ok(WM_KEYDOWN, 0xBE, 0, false)); // .
        assert!(ok(WM_KEYDOWN, 0xC0, 0, false)); // `
        assert!(ok(WM_KEYDOWN, 0xDB, 0, false)); // [
        assert!(ok(WM_KEYDOWN, 0xDF, 0, false)); // OEM_8
        assert!(ok(WM_KEYDOWN, 0xE2, 0, false)); // OEM_102

        // Alt+Q、Alt+Tab、任何 WM_SYSKEYDOWN / 带 ALTDOWN 的事件都不算。
        assert!(!ok(WM_SYSKEYDOWN, 0x51, LLKHF_ALTDOWN, false));
        assert!(!ok(WM_KEYDOWN, 0x51, LLKHF_ALTDOWN, false));
        assert!(!ok(WM_SYSKEYDOWN, 0x51, 0, false));
        assert!(!ok(WM_SYSKEYDOWN, 0x09, LLKHF_ALTDOWN, false));

        // Ctrl 组合键不算。
        assert!(!ok(WM_KEYDOWN, 0x43, 0, true)); // Ctrl+C
        assert!(!ok(WM_KEYDOWN, 0x53, 0, true)); // Ctrl+S
        assert!(!ok(WM_KEYDOWN, 0x5A, 0, true)); // Ctrl+Z
        assert!(!ok(WM_KEYDOWN, 0x20, 0, true)); // Ctrl+空格

        // 松开不算。
        assert!(!ok(WM_KEYUP, 0x41, 0, false));
        assert!(!ok(WM_SYSKEYUP, 0x51, LLKHF_ALTDOWN, false));

        // 光按修饰键、Esc、Tab、F1..F12 都不算。
        for vk in [0x10, 0xA0, 0xA1, 0x11, 0xA2, 0xA3, 0x12, 0xA4, 0xA5, 0x5B, 0x5C, 0x1B, 0x09] {
            assert!(!ok(WM_KEYDOWN, vk, 0, false), "vk=0x{vk:X} 不该算打字");
        }
        for vk in 0x70..=0x7B {
            assert!(!ok(WM_KEYDOWN, vk, 0, false), "功能键 vk=0x{vk:X} 不该算打字");
        }
    }
}
