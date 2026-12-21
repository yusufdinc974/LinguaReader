// Update check: asks GitHub for the latest release and offers it
// (src/components/UpdateNotification.tsx). On Windows the installer is
// downloaded and started; elsewhere the release page opens.

use crate::ui::Palette;
use crate::{bg, tr};
use eframe::egui::{self, RichText};
use serde_json::{json, Value};
use std::sync::Mutex;

const API: &str = "https://api.github.com/repos/yusufdinc974/LinguaReader/releases/latest";
const PAGE: &str = "https://github.com/yusufdinc974/LinguaReader/releases/latest";

#[derive(Clone, PartialEq)]
enum Status {
    Idle,
    Available { version: String, asset: Option<String> },
    Downloading(u8),
    Failed,
}

static STATUS: Mutex<Status> = Mutex::new(Status::Idle);
static DISMISSED: Mutex<bool> = Mutex::new(false);

fn newer(remote: &str, local: &str) -> bool {
    let parse = |v: &str| -> Vec<u64> { v.trim_start_matches('v').split(['.', '-']).take(3).map(|x| x.parse().unwrap_or(0)).collect() };
    parse(remote) > parse(local)
}

/// The installer that fits this build, if the release has one.
fn pick_asset(assets: &[Value]) -> Option<String> {
    if !cfg!(windows) {
        return None;
    }
    assets
        .iter()
        .filter_map(|a| Some((a["name"].as_str()?.to_lowercase(), a["browser_download_url"].as_str()?.to_string())))
        .find(|(n, _)| n.contains("native") && n.ends_with(".exe"))
        .map(|(_, u)| u)
}

pub fn check_later() {
    bg::run("update-check", async {
        tokio::time::sleep(std::time::Duration::from_secs(8)).await;
        let http = &bg::state().http;
        let v: Value = http
            .get(API)
            .header("User-Agent", "LinguaReader")
            .header("Accept", "application/vnd.github+json")
            .send()
            .await
            .map_err(|e| e.to_string())?
            .json()
            .await
            .map_err(|e| e.to_string())?;
        let tag = v["tag_name"].as_str().unwrap_or("").to_string();
        if !tag.is_empty() && newer(&tag, env!("CARGO_PKG_VERSION")) {
            let asset = pick_asset(v["assets"].as_array().map(|a| a.as_slice()).unwrap_or(&[]));
            *STATUS.lock().unwrap() = Status::Available { version: tag.trim_start_matches('v').to_string(), asset };
        }
        Ok(Value::Null)
    });
}

fn download(url: String) {
    *STATUS.lock().unwrap() = Status::Downloading(0);
    bg::run("update-download", async move {
        let r = async {
            let http = &bg::state().http;
            let mut resp = http.get(&url).header("User-Agent", "LinguaReader").send().await.map_err(|e| e.to_string())?.error_for_status().map_err(|e| e.to_string())?;
            let total = resp.content_length().unwrap_or(0);
            let mut bytes = Vec::with_capacity(total as usize);
            while let Some(chunk) = resp.chunk().await.map_err(|e| e.to_string())? {
                bytes.extend_from_slice(&chunk);
                if total > 0 {
                    *STATUS.lock().unwrap() = Status::Downloading(((bytes.len() as u64 * 100) / total) as u8);
                    bg::repaint();
                }
            }
            let path = std::env::temp_dir().join("LinguaReader-update-setup.exe");
            std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
            std::process::Command::new(&path).spawn().map_err(|e| e.to_string())?;
            Ok::<_, String>(())
        }
        .await;
        match r {
            // The installer closes this copy itself; exit to free the files
            Ok(()) => std::process::exit(0),
            Err(e) => {
                log::error!("Update failed: {e}");
                *STATUS.lock().unwrap() = Status::Failed;
            }
        }
        Ok(json!(null))
    });
}

/// The notice in the corner when an update is available.
pub fn notice(ctx: &egui::Context, p: &Palette) {
    let _ = bg::take("update-check");
    let _ = bg::take("update-download");
    let s = STATUS.lock().unwrap().clone();
    if s == Status::Idle || *DISMISSED.lock().unwrap() {
        return;
    }
    egui::Area::new(egui::Id::new("update"))
        .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-16.0, -16.0))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style()).inner_margin(12.0).show(ui, |ui| {
                ui.set_max_width(280.0);
                match &s {
                    Status::Available { version, asset } => {
                        ui.label(RichText::new(tr!("update.available", version = version.clone())).strong());
                        ui.label(RichText::new(tr!("update.current", version = env!("CARGO_PKG_VERSION"))).size(12.0).color(p.text2));
                        ui.horizontal(|ui| {
                            if let Some(url) = asset {
                                if ui.add(egui::Button::new(RichText::new(tr!("update.download")).color(p.on_accent)).fill(p.accent)).clicked() {
                                    download(url.clone());
                                }
                            } else if ui.add(egui::Button::new(RichText::new(tr!("update.openPage")).color(p.on_accent)).fill(p.accent)).clicked() {
                                let _ = tauri_plugin_opener::open(PAGE);
                                *DISMISSED.lock().unwrap() = true;
                            }
                            if ui.button(tr!("update.dismiss")).clicked() {
                                *DISMISSED.lock().unwrap() = true;
                            }
                        });
                    }
                    Status::Downloading(pct) => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(format!("{} {pct}%", tr!("update.downloading")));
                        });
                    }
                    Status::Failed => {
                        ui.label(RichText::new(tr!("update.failed")).strong());
                        ui.label(RichText::new(tr!("update.tryLater")).size(12.0).color(p.text2));
                        ui.horizontal(|ui| {
                            if ui.button(tr!("update.openPage")).clicked() {
                                let _ = tauri_plugin_opener::open(PAGE);
                            }
                            if ui.button(tr!("update.dismiss")).clicked() {
                                *DISMISSED.lock().unwrap() = true;
                            }
                        });
                    }
                    Status::Idle => {}
                }
            });
        });
}

/// In Settings → About, when an update is waiting.
pub fn settings_row(ui: &mut egui::Ui, p: &Palette) {
    if let Status::Available { version, .. } = STATUS.lock().unwrap().clone() {
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr!("update.available", version = version)).color(p.accent));
            if ui.small_button(tr!("update.openPage")).clicked() {
                let _ = tauri_plugin_opener::open(PAGE);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn versions() {
        assert!(super::newer("v1.5.0", "1.4.3"));
        assert!(!super::newer("v1.4.3", "1.4.3"));
        assert!(super::newer("1.10.0", "1.9.9"));
    }
}
