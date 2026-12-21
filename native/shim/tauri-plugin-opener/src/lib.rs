//! `app.opener().open_url(url, None)` as the shared code calls it.

pub trait OpenerExt {
    fn opener(&self) -> Opener;
}

impl OpenerExt for tauri::AppHandle {
    fn opener(&self) -> Opener {
        Opener
    }
}

pub struct Opener;

impl Opener {
    pub fn open_url(&self, url: impl Into<String>, _with: Option<&str>) -> Result<(), String> {
        open(&url.into())
    }
    pub fn open_path(&self, path: impl Into<String>, _with: Option<&str>) -> Result<(), String> {
        open(&path.into())
    }
}

/// Hands a link or file to the system (browser, file manager).
pub fn open(target: &str) -> Result<(), String> {
    #[cfg(windows)]
    let r = {
        use std::os::windows::process::CommandExt;
        // No console window, and no shell parsing of "&" in links
        std::process::Command::new("rundll32").args(["url.dll,FileProtocolHandler", target]).creation_flags(0x0800_0000).spawn()
    };
    #[cfg(target_os = "macos")]
    let r = std::process::Command::new("open").arg(target).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let r = std::process::Command::new("xdg-open").arg(target).spawn();
    r.map(|_| ()).map_err(|e| e.to_string())
}
