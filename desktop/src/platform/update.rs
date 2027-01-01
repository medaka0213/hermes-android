//! Platform updater: on APT-managed Linux `.deb` installs it checks the signed APT repository
//! index and updates through `pkexec` + `apt-get` (verifying our pinned GPG key). Elsewhere it
//! checks GitHub Releases and opens the release page.

use std::sync::Arc;

use hermes_core::update::{self, Release};

use crate::ui::{Available, UpdateFuture, Updater};

const CURRENT_VERSION: &str = env!("HERMES_VERSION");

#[cfg(target_os = "linux")]
const APT_SOURCE_FILE: &str = "/etc/apt/sources.list.d/hermes-desktop.sources";
#[cfg(target_os = "linux")]
const APT_UPDATE_CMD: &str = "DEBIAN_FRONTEND=noninteractive apt-get update -o Dir::Etc::sourcelist=/etc/apt/sources.list.d/hermes-desktop.sources -o Dir::Etc::sourceparts=- -o APT::Get::List-Cleanup=0 && DEBIAN_FRONTEND=noninteractive apt-get install -y --only-upgrade hermes-desktop";

#[derive(Debug)]
struct DesktopUpdater {
    apt_managed: bool,
}

pub fn updater() -> Option<Arc<dyn Updater>> {
    Some(Arc::new(DesktopUpdater { apt_managed: detect_apt_managed() }))
}

fn to_available(release: Release) -> Available {
    Available { version: release.version, url: release.url }
}

#[cfg(target_os = "linux")]
fn detect_apt_managed() -> bool {
    if !std::path::Path::new(APT_SOURCE_FILE).is_file() {
        return false;
    }
    let has_pkexec = std::path::Path::new("/usr/bin/pkexec").is_file()
        || std::process::Command::new("which")
            .arg("pkexec")
            .output()
            .is_ok_and(|o| o.status.success());
    has_pkexec && installed_deb_version().is_some()
}

#[cfg(not(target_os = "linux"))]
fn detect_apt_managed() -> bool {
    false
}

#[cfg(target_os = "linux")]
fn installed_deb_version() -> Option<String> {
    let out = std::process::Command::new("dpkg-query")
        .args(["-W", "-f=${db:Status-Abbrev} ${Version}", "hermes-desktop"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let (status, ver) = text.trim().split_once(' ')?;
    status.starts_with("ii").then(|| ver.trim().to_string())
}

#[cfg(target_os = "linux")]
fn run_apt_upgrade() -> Result<(), String> {
    let before = installed_deb_version();
    let status = std::process::Command::new("pkexec")
        .args(["/bin/sh", "-c", APT_UPDATE_CMD])
        .status()
        .map_err(|e| format!("更新コマンドを起動できませんでした（{e}）"))?;
    match status.code() {
        Some(0) => {
            let after = installed_deb_version();
            if before.is_some() && after == before {
                return Err("APT リポジトリに新しい版がまだ反映されていません。少し待ってから試してください".into());
            }
            Ok(())
        }
        Some(126) | Some(127) => Err("認証がキャンセルされました".into()),
        Some(code) => Err(format!("更新に失敗しました（終了コード {code}）")),
        None => Err("更新が中断されました".into()),
    }
}

#[cfg(not(target_os = "linux"))]
fn run_apt_upgrade() -> Result<(), String> {
    Err("この環境では自動インストールに対応していません".into())
}

impl Updater for DesktopUpdater {
    fn current(&self) -> String {
        CURRENT_VERSION.to_string()
    }

    fn can_install(&self) -> bool {
        self.apt_managed
    }

    fn check(&self) -> UpdateFuture<Result<Option<Available>, String>> {
        let apt_managed = self.apt_managed;
        Box::pin(async move {
            let found = if apt_managed {
                update::fetch_apt_latest(CURRENT_VERSION).await?
            } else {
                update::fetch_github_latest(CURRENT_VERSION).await?
            };
            Ok(found.map(to_available))
        })
    }

    fn install(&self) -> UpdateFuture<Result<(), String>> {
        Box::pin(async move {
            let (tx, rx) = iced::futures::channel::oneshot::channel();
            std::thread::spawn(move || {
                let _ = tx.send(run_apt_upgrade());
            });
            rx.await.map_err(|_| "更新処理が中断されました".to_string())?
        })
    }

    fn restart(&self) -> Result<(), String> {
        let target = if cfg!(target_os = "linux") && self.apt_managed {
            std::path::PathBuf::from("/usr/bin/hermes-desktop")
        } else {
            std::env::current_exe().map_err(|_| "再起動する実行ファイルが見つかりません".to_string())?
        };
        std::process::Command::new(target)
            .spawn()
            .map_err(|e| format!("再起動できませんでした（{e}）"))?;
        std::process::exit(0);
    }
}
