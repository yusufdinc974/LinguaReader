// App updates (port of the electron-updater setup in electron/main.ts).
//
// Windows and Linux use Tauri's updater: it reads latest.json from the newest
// GitHub release and only installs a download signed with our updater key
// (minisign; the public key is in tauri.conf.json). macOS, and any build made
// without that key, only checks GitHub for a newer version and opens the
// release page, as the Electron app did on macOS.

use crate::AppState;
use serde_json::{json, Value};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_updater::UpdaterExt;

const LATEST_API: &str = "https://api.github.com/repos/yusufdinc974/LinguaReader/releases/latest";

#[derive(Default)]
pub struct Updates {
    found: Mutex<Option<tauri_plugin_updater::Update>>,
    downloaded: Mutex<Option<Vec<u8>>>,
}

/// JS isNewerVersion (electron/version.ts).
pub fn is_newer_version(a: &str, b: &str) -> bool {
    let parse = |v: &str| -> Vec<i64> {
        let v = v.strip_prefix('v').unwrap_or(v);
        v.split('-').next().unwrap_or("").split('.').map(|n| {
            let digits: String = n.trim_start().chars().take_while(|c| c.is_ascii_digit()).collect();
            digits.parse().unwrap_or(0)
        }).collect()
    };
    let (x, y) = (parse(a), parse(b));
    for i in 0..x.len().max(y.len()) {
        let d = x.get(i).copied().unwrap_or(0) - y.get(i).copied().unwrap_or(0);
        if d != 0 {
            return d > 0;
        }
    }
    false
}

/// The signed updater is used when this build has a public key and isn't macOS.
fn signed_updates(app: &AppHandle) -> bool {
    if cfg!(target_os = "macos") {
        return false;
    }
    app.config().plugins.0.get("updater").and_then(|u| u["pubkey"].as_str()).is_some_and(|k| !k.trim().is_empty())
}

fn status(app: &AppHandle, v: Value) {
    let _ = app.emit("update-status", v);
}

async fn check_github(app: &AppHandle) -> Value {
    let state = app.state::<AppState>();
    let res = async {
        let r = state.http.get(LATEST_API).header("User-Agent", "LinguaReader").header("Accept", "application/vnd.github+json").timeout(Duration::from_secs(30)).send().await.map_err(|e| e.to_string())?;
        r.json::<Value>().await.map_err(|e| e.to_string())
    }
    .await;
    match res {
        Ok(release) => {
            let tag = release["tag_name"].as_str().unwrap_or("");
            let latest = tag.replacen('v', "", 1);
            if is_newer_version(&latest, &app.package_info().version.to_string()) {
                json!({ "hasUpdate": true, "version": latest, "downloadUrl": release["html_url"], "releaseDate": release["published_at"] })
            } else {
                json!({ "hasUpdate": false })
            }
        }
        Err(e) => {
            log::error!("Failed to check for updates: {e}");
            json!({ "hasUpdate": false, "error": "Failed to check" })
        }
    }
}

/// `silent`: the background check at start, which says nothing when it fails.
async fn check(app: &AppHandle, silent: bool) -> Value {
    if !signed_updates(app) {
        return check_github(app).await;
    }
    status(app, json!({ "status": "checking" }));
    let result = async { app.updater().map_err(|e| e.to_string())?.check().await.map_err(|e| e.to_string()) }.await;
    match result {
        Ok(Some(update)) => {
            let version = update.version.clone();
            let has = is_newer_version(&version, &app.package_info().version.to_string());
            status(
                app,
                json!({
                    "status": "available",
                    "version": version,
                    "releaseDate": update.date.map(|d| d.to_string()),
                    "releaseNotes": update.body,
                }),
            );
            *app.state::<AppState>().updates.found.lock().unwrap() = Some(update);
            json!({ "hasUpdate": has, "version": version })
        }
        Ok(None) => {
            status(app, json!({ "status": "not-available" }));
            json!({ "hasUpdate": false })
        }
        Err(e) => {
            log::error!("Auto-update check failed: {e}");
            if !silent {
                status(app, json!({ "status": "error", "message": e }));
            }
            json!({ "hasUpdate": false, "error": "Failed to check" })
        }
    }
}

/// Looks for an update a few seconds after start (release builds only).
pub fn start_background_check(app: AppHandle) {
    if cfg!(debug_assertions) || cfg!(target_os = "macos") || !signed_updates(&app) {
        return;
    }
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(5)).await;
        check(&app, true).await;
    });
}

#[tauri::command]
pub async fn check_for_updates(app: AppHandle) -> Value {
    check(&app, false).await
}

#[tauri::command]
pub fn download_update(app: AppHandle) -> bool {
    if !signed_updates(&app) {
        return false;
    }
    let Some(update) = app.state::<AppState>().updates.found.lock().unwrap().clone() else { return false };
    tauri::async_runtime::spawn(async move {
        let mut got = 0u64;
        let started = std::time::Instant::now();
        let a2 = app.clone();
        let result = update
            .download(
                |chunk, total| {
                    got += chunk as u64;
                    let total = total.unwrap_or(0);
                    let secs = started.elapsed().as_secs_f64().max(0.001);
                    status(
                        &a2,
                        json!({
                            "status": "downloading",
                            "percent": if total > 0 { got as f64 * 100.0 / total as f64 } else { 0.0 },
                            "bytesPerSecond": (got as f64 / secs) as u64,
                            "transferred": got,
                            "total": total,
                        }),
                    );
                },
                || {},
            )
            .await;
        match result {
            Ok(bytes) => {
                *app.state::<AppState>().updates.downloaded.lock().unwrap() = Some(bytes);
                status(&app, json!({ "status": "downloaded" }));
            }
            Err(e) => status(&app, json!({ "status": "error", "message": e.to_string() })),
        }
    });
    true
}

fn install_now(app: &AppHandle) -> Result<bool, String> {
    let state = app.state::<AppState>();
    let Some(update) = state.updates.found.lock().unwrap().clone() else { return Ok(false) };
    let Some(bytes) = state.updates.downloaded.lock().unwrap().take() else { return Ok(false) };
    // On Windows this starts the installer and quits the app
    update.install(bytes).map_err(|e| e.to_string())?;
    Ok(true)
}

#[tauri::command]
pub fn install_update(app: AppHandle) {
    if !signed_updates(&app) {
        return;
    }
    match install_now(&app) {
        Ok(true) => app.restart(),
        Ok(false) => {}
        Err(e) => status(&app, json!({ "status": "error", "message": e })),
    }
}

/// A downloaded update is installed when the app quits (electron-updater's autoInstallOnAppQuit).
pub fn install_on_quit(app: &AppHandle) {
    if signed_updates(app) {
        if let Err(e) = install_now(app) {
            log::error!("Update install on quit failed: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_like_js() {
        assert!(is_newer_version("1.5.0", "1.4.3"));
        assert!(is_newer_version("v1.4.10", "1.4.9"));
        assert!(!is_newer_version("1.4.3", "1.4.3"));
        assert!(!is_newer_version("1.4.3-beta", "1.4.3"));
        assert!(is_newer_version("2", "1.9.9"));
        assert!(!is_newer_version("1.4", "1.4.0"));
    }
}
