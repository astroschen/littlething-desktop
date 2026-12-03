// updater.rs —— 自动更新
//
// 这个模块只做三件事，别的都不管：
//
//   1. **检查**：问服务器「有没有新版本」。走官方插件 tauri-plugin-updater，
//      下载包会用 minisign 验签（公钥写在 tauri.conf.json 的 plugins.updater.pubkey）。
//   2. **安装**：下载 + 验签 + 装上。Windows 上装完进程自己退（插件干的），
//      macOS 上装完要把猫叫回来（我们自己重启）。
//   3. **只做 Windows 和 macOS**。Linux 那边我们发的是 deb，装在 /usr/bin 下，
//      普通用户没有 root 写不进去，插件自己去装会失败 —— 所以不做，如实说「暂不支持」。
//
// ⚠️ 为什么**不在启动时自动检查**：
//   小叽是常驻桌宠，开机就联网去问版本号，对一个玩具来说太吵了。
//   想查的时候点一下「检查更新」就好。
//
// ⚠️ 为什么 manifest 里的 target 只有 "windows" / "darwin"：
//   插件按 `updater_os()` 取名字（updater.rs:1401），macOS 那边叫 "darwin"
//   而不是 "macos"，Linux 叫 "linux"，Windows 叫 "windows"。
//   写错一个名字，插件会报 "target not found"，更新永远装不上。

use serde::Serialize;
use tauri::AppHandle;

#[cfg(not(target_os = "linux"))]
use tauri::Emitter;
#[cfg(not(target_os = "linux"))]
use tauri_plugin_updater::UpdaterExt;

/// Linux 上没有自动更新时用的原因码。
///
/// 前端按这个码决定显示哪句说明（见 frontend/settings.js 的 ERROR_TEXT）。
pub const LINUX_UNSUPPORTED: &str = "linuxUnsupported";

/// 检查更新的结果。
#[derive(Serialize, Clone)]
pub struct UpdateInfo {
    /// 这一版支不支持自动更新（Linux 恒为 false）。
    pub supported: bool,
    /// 不支持的话，机器可读的原因码。
    pub reason: String,
    /// 当前跑着的版本。
    pub current_version: String,
    /// 有更新时是新版本号；没有更新时是空串。
    pub version: String,
    /// 更新说明（来自 manifest 的 notes）。
    pub notes: String,
    /// 有没有新版本可装。
    pub available: bool,
}

/// 下载进度。事件名 `updater:progress`。
#[derive(Serialize, Clone)]
pub struct UpdateProgress {
    /// 已经下了多少字节。
    pub downloaded: u64,
    /// 一共多少字节；服务器没告诉我们就不知道。
    pub total: Option<u64>,
}

fn current_version(app: &AppHandle) -> String {
    app.package_info().version.to_string()
}

fn unsupported(current_version: String, reason: &str) -> UpdateInfo {
    UpdateInfo {
        supported: false,
        reason: reason.to_string(),
        current_version,
        version: String::new(),
        notes: String::new(),
        available: false,
    }
}

/// 问服务器有没有新版本。
pub async fn check(app: &AppHandle) -> Result<UpdateInfo, String> {
    let current = current_version(app);

    #[cfg(target_os = "linux")]
    {
        let _ = app;
        return Ok(unsupported(current, LINUX_UNSUPPORTED));
    }

    #[cfg(not(target_os = "linux"))]
    {
        let updater = app.updater().map_err(|e| e.to_string())?;
        let found = updater.check().await.map_err(|e| e.to_string())?;
        Ok(match found {
            Some(update) => UpdateInfo {
                supported: true,
                reason: String::new(),
                current_version: current,
                version: update.version.clone(),
                notes: update.body.clone().unwrap_or_default(),
                available: true,
            },
            None => UpdateInfo {
                supported: true,
                reason: String::new(),
                current_version: current,
                version: String::new(),
                notes: String::new(),
                available: false,
            },
        })
    }
}

/// 下载并安装新版本。
///
/// ⚠️ 这条命令会**改掉用户机器上装着的程序**，所以只从设置页那个
///    「下载并安装」按钮进来 —— 前面必须先有用户点的「检查更新」。
pub async fn install(app: &AppHandle) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        let _ = app;
        return Err(LINUX_UNSUPPORTED.to_string());
    }

    #[cfg(not(target_os = "linux"))]
    {
        let updater = app.updater().map_err(|e| e.to_string())?;
        // 这里再查一次，不复用前面那次的结果 ——
        // Update 不是 Clone，而且两次查询之间可能已经出了更新的版本。
        let update = updater
            .check()
            .await
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "noUpdate".to_string())?;

        let progress_app = app.clone();
        update
            .download_and_install(
                move |downloaded, total| {
                    let _ = progress_app.emit(
                        "updater:progress",
                        UpdateProgress {
                            downloaded: downloaded as u64,
                            total,
                        },
                    );
                },
                || {
                    let _ = app.emit(
                        "updater:progress",
                        UpdateProgress {
                            downloaded: 0,
                            total: None,
                        },
                    );
                },
            )
            .await
            .map_err(|e| e.to_string())?;

        // Windows 上插件自己会 `std::process::exit(0)`（updater.rs:880），
        // 根本走不到这里。所以下面这行只有 macOS 会跑到 ——
        // macOS 换完 .app 之后不会自己重启，得我们把猫叫回来。
        #[cfg(target_os = "macos")]
        app.request_restart();

        Ok(())
    }
}
