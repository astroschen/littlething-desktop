//! 以管理员身份运行（Windows 免 UAC）。
//!
//! ## 为什么需要
//!
//! Windows 的 UIPI：普通权限的进程装不上「能看见管理员窗口输入」的低层钩子。
//! 以管理员身份运行的游戏（很多游戏默认这么干）按键和鼠标移动，
//! 普通权限的小叽**一条都收不到** —— 表现是「进了游戏猫就不动了」。
//! 解决办法只有一个：小叽自己也以管理员身份运行。
//!
//! ## 两条路
//!
//!   · **以管理员身份重启** —— 一次性。弹一次 UAC，之后这个进程就是管理员。
//!   · **开机自启（管理员）** —— 持久化。注册一个「最高权限」的计划任务，
//!     登录时由系统直接拉起，**不弹 UAC**。
//!
//! ## 计划任务而不是注册表
//!
//! 注册表 `Run` 拉起的进程永远是普通权限。要免 UAC 只能靠计划任务
//! （`RunLevel = Highest`）。注册这种任务本身需要管理员权限，
//! 所以「开机自启（管理员）」只有在**已经提权**的进程里才写得进去 ——
//! 没提权时如实报错，让用户先点「以管理员身份重启」。
//!
//! ⚠️ 计划任务用 PowerShell 的 `Register-ScheduledTask` 写，不调 `schtasks.exe` /
//!    `reg.exe`：受保护环境里那些可执行文件会被程序黑名单拦掉。

use std::path::Path;
use std::time::Duration;

/// 计划任务名。
pub const TASK_NAME: &str = "LittleThing";

/// 当前进程是不是管理员 / root。
pub fn is_elevated() -> bool {
    #[cfg(target_os = "windows")]
    {
        windows_impl::is_elevated()
    }
    #[cfg(not(target_os = "windows"))]
    {
        // 其它平台没有 UAC 这套东西；root 身份用 geteuid 粗略判断（不走 libc crate）。
        #[cfg(unix)]
        {
            extern "C" {
                fn geteuid() -> u32;
            }
            unsafe { geteuid() == 0 }
        }
        #[cfg(not(unix))]
        {
            false
        }
    }
}

/// 以管理员身份重新启动小叽。
///
/// **调用方负责在返回 Ok 之后退出当前进程** —— 新进程会等旧进程退出
/// （`--after-exit <pid>`，见 main.rs），否则单实例锁会把新进程顶掉，
/// 用户点了「以管理员重启」却什么都没发生。
pub fn relaunch_elevated() -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        windows_impl::relaunch_elevated()
    }
    #[cfg(target_os = "macos")]
    {
        let exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
        // osascript 弹一次系统授权框；新进程等两秒再起，等旧进程退干净。
        let script = format!(
            "do shell script \"sleep 2; nohup {} >/dev/null 2>&1 &\" with administrator privileges",
            shell_single_quote(&exe.to_string_lossy())
        );
        let status = std::process::Command::new("osascript")
            .arg("-e")
            .arg(&script)
            .status()
            .map_err(|e| format!("osascript: {e}"))?;
        if status.success() {
            Ok(())
        } else {
            Err("osascript failed".into())
        }
    }
    #[cfg(target_os = "linux")]
    {
        let exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
        let cmd = format!(
            "sleep 2; nohup {} >/dev/null 2>&1 &",
            shell_single_quote(&exe.to_string_lossy())
        );
        let status = std::process::Command::new("pkexec")
            .arg("sh")
            .arg("-c")
            .arg(&cmd)
            .status()
            .map_err(|e| format!("pkexec: {e}"))?;
        if status.success() {
            Ok(())
        } else {
            Err("pkexec failed".into())
        }
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        Err("unsupported".into())
    }
}

/// 等某个进程退出（最多 `timeout`）。给「提权后重新拉起」用。
pub fn wait_for_exit(pid: u32, timeout: Duration) {
    #[cfg(target_os = "windows")]
    {
        windows_impl::wait_for_exit(pid, timeout);
    }
    #[cfg(target_os = "macos")]
    {
        // macOS：kill(pid, 0) 探活（不走 libc crate）。
        extern "C" {
            fn kill(pid: i32, sig: i32) -> i32;
        }
        let deadline = std::time::Instant::now() + timeout;
        while std::time::Instant::now() < deadline {
            if unsafe { kill(pid as i32, 0) } != 0 {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    #[cfg(target_os = "linux")]
    {
        let deadline = std::time::Instant::now() + timeout;
        while std::time::Instant::now() < deadline {
            if !Path::new(&format!("/proc/{}", pid)).exists() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = (pid, timeout);
    }
}

/// 开机自启（仅 Windows 有「管理员」这一档）。
///
/// `admin == false` → 走注册表 `Run`（普通权限）；`admin == true` → 走计划任务。
/// 两条路互斥：选了普通就顺手把计划任务删掉，反之亦然 —— 免得登录时拉起两个。
///
/// 其它平台没有免 UAC 这回事，`admin` 被忽略，一律返回 Ok。
pub fn set_autostart(enabled: bool, admin: bool, exe: &Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        windows_impl::set_autostart(enabled, admin, exe)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (enabled, admin, exe);
        Ok(())
    }
}

#[allow(dead_code)]
fn shell_single_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

#[cfg(target_os = "windows")]
mod windows_impl {
    use super::{shell_single_quote, TASK_NAME};
    use std::os::windows::process::CommandExt;
    use std::path::Path;
    use std::process::Command;
    use std::time::Duration;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
    use windows::Win32::System::Threading::{
        GetCurrentProcess, OpenProcess, OpenProcessToken, WaitForSingleObject,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    };
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    pub fn is_elevated() -> bool {
        unsafe {
            let mut token = HANDLE::default();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
                return false;
            }
            let mut elevation = TOKEN_ELEVATION::default();
            let mut ret = 0u32;
            let ok = GetTokenInformation(
                token,
                TokenElevation,
                Some(&mut elevation as *mut _ as *mut _),
                std::mem::size_of::<TOKEN_ELEVATION>() as u32,
                &mut ret,
            )
            .is_ok();
            let _ = CloseHandle(token);
            ok && elevation.TokenIsElevated != 0
        }
    }

    pub fn relaunch_elevated() -> Result<(), String> {
        let exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
        let exe_w: Vec<u16> = exe.to_string_lossy().encode_utf16().chain([0]).collect();
        // 新进程起来后先等我们退出（否则单实例锁会把它顶掉）。
        let args_w: Vec<u16> = format!("--after-exit {}", std::process::id())
            .encode_utf16()
            .chain([0])
            .collect();
        let verb: Vec<u16> = "runas\0".encode_utf16().collect();
        let result = unsafe {
            ShellExecuteW(
                None,
                PCWSTR(verb.as_ptr()),
                PCWSTR(exe_w.as_ptr()),
                PCWSTR(args_w.as_ptr()),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            )
        };
        // ShellExecuteW 的返回值 ≤ 32 表示出错。
        if result.0 as isize <= 32 {
            return Err(format!("ShellExecuteW failed ({})", result.0 as isize));
        }
        Ok(())
    }

    pub fn wait_for_exit(pid: u32, timeout: Duration) {
        unsafe {
            let Ok(handle) = OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                false,
                pid,
            ) else {
                return; // 已经没了
            };
            let ms = timeout.as_millis().min(u32::MAX as u128) as u32;
            let _ = WaitForSingleObject(handle, ms);
            let _ = CloseHandle(handle);
        }
    }

    fn powershell(script: &str) -> Result<(), String> {
        let out = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-Command",
                script,
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| format!("powershell: {e}"))?;
        if out.status.success() {
            Ok(())
        } else {
            let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
            Err(if msg.is_empty() {
                "powershell failed".into()
            } else {
                msg
            })
        }
    }

    fn ps_quote(s: &str) -> String {
        // PowerShell 单引号字符串：内部单引号写两遍。
        format!("'{}'", s.replace('\'', "''"))
    }

    pub fn set_autostart(enabled: bool, admin: bool, exe: &Path) -> Result<(), String> {
        let exe = exe.to_string_lossy().to_string();
        if !enabled {
            // 两边都清掉。
            let _ = powershell(&format!(
                "Unregister-ScheduledTask -TaskName {} -Confirm:$false -ErrorAction SilentlyContinue",
                ps_quote(TASK_NAME)
            ));
            return registry_run(false, &exe);
        }
        if !admin {
            let _ = powershell(&format!(
                "Unregister-ScheduledTask -TaskName {} -Confirm:$false -ErrorAction SilentlyContinue",
                ps_quote(TASK_NAME)
            ));
            return registry_run(true, &exe);
        }
        if !is_elevated() {
            return Err("needsElevation".into());
        }
        let script = format!(
            "$a = New-ScheduledTaskAction -Execute {exe}; \
             $t = New-ScheduledTaskTrigger -AtLogOn; \
             $s = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries; \
             Register-ScheduledTask -TaskName {name} -Action $a -Trigger $t -Settings $s -RunLevel Highest -Force | Out-Null",
            exe = ps_quote(&exe),
            name = ps_quote(TASK_NAME),
        );
        powershell(&script)?;
        // 计划任务已经接管了，注册表那一份要清掉，否则会多拉起一个普通权限的。
        let _ = registry_run(false, &exe);
        Ok(())
    }

    /// 注册表 `HKCU\…\Run` 里的普通权限自启（现有逻辑，原样保留在这里）。
    fn registry_run(enabled: bool, exe: &str) -> Result<(), String> {
        use windows::Win32::System::Registry::{
            RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW, HKEY,
            HKEY_CURRENT_USER, KEY_SET_VALUE, REG_SZ,
        };
        let subkey: Vec<u16> = "Software\\Microsoft\\Windows\\CurrentVersion\\Run\0"
            .encode_utf16()
            .collect();
        let name: Vec<u16> = "LittleThing\0".encode_utf16().collect();
        unsafe {
            let mut hkey = HKEY::default();
            // windows 0.58 里这三个 Reg* 函数返回的是裸的 `WIN32_ERROR`，不是 Result。
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(subkey.as_ptr()),
                0,
                KEY_SET_VALUE,
                &mut hkey,
            )
            .ok()
            .map_err(|e| format!("RegOpenKeyExW: {e}"))?;
            let result = if enabled {
                let val_str = format!("\"{}\"\0", exe);
                let val_u16: Vec<u16> = val_str.encode_utf16().collect();
                let bytes =
                    std::slice::from_raw_parts(val_u16.as_ptr() as *const u8, val_u16.len() * 2);
                RegSetValueExW(hkey, PCWSTR(name.as_ptr()), 0, REG_SZ, Some(bytes))
                    .ok()
                    .map_err(|e| format!("RegSetValueExW: {e}"))
            } else {
                // 本来就没有 = 成功。
                match RegDeleteValueW(hkey, PCWSTR(name.as_ptr())).ok() {
                    Ok(()) => Ok(()),
                    Err(e) => {
                        if e.code().0 as u32 == 2 {
                            Ok(())
                        } else {
                            Err(format!("RegDeleteValueW: {e}"))
                        }
                    }
                }
            };
            let _ = RegCloseKey(hkey);
            result
        }
    }

    #[allow(dead_code)]
    fn _unused(s: &str) -> String {
        shell_single_quote(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_quoting_is_safe() {
        assert_eq!(shell_single_quote("/usr/bin/x"), "'/usr/bin/x'");
        assert_eq!(shell_single_quote("/a'b"), "'/a'\\''b'");
    }

    #[test]
    fn set_autostart_is_a_noop_off_windows() {
        // 其它平台没有免 UAC 的自启 —— 直接 Ok，不能因为这个把用户吓到。
        let result = set_autostart(true, true, Path::new("/tmp/x"));
        #[cfg(not(target_os = "windows"))]
        assert!(result.is_ok());
        #[cfg(target_os = "windows")]
        let _ = result; // Windows 上会真的去写计划任务，单测里不跑
    }
}
