//! `app.dialog().file()…pick_file(cb)` as the shared code calls it, with rfd.

use std::path::PathBuf;

pub trait DialogExt {
    fn dialog(&self) -> Dialog;
}

impl DialogExt for tauri::AppHandle {
    fn dialog(&self) -> Dialog {
        Dialog
    }
}

pub struct Dialog;

impl Dialog {
    pub fn file(&self) -> FileDialogBuilder {
        FileDialogBuilder(rfd::FileDialog::new())
    }
}

pub struct FilePath(PathBuf);

impl FilePath {
    pub fn into_path(self) -> Result<PathBuf, String> {
        Ok(self.0)
    }
}

pub struct FileDialogBuilder(rfd::FileDialog);

impl FileDialogBuilder {
    pub fn add_filter(self, name: impl Into<String>, ext: &[&str]) -> Self {
        // rfd shows "All files" as "*"
        Self(self.0.add_filter(name.into(), ext))
    }
    pub fn set_title(self, title: impl Into<String>) -> Self {
        Self(self.0.set_title(title.into()))
    }
    pub fn set_file_name(self, name: impl Into<String>) -> Self {
        Self(self.0.set_file_name(name.into()))
    }
    pub fn set_directory(self, dir: impl AsRef<std::path::Path>) -> Self {
        Self(self.0.set_directory(dir))
    }
    /// Runs the dialog on its own thread and calls back with the choice.
    pub fn pick_file(self, f: impl FnOnce(Option<FilePath>) + Send + 'static) {
        let d = self.0;
        std::thread::spawn(move || f(d.pick_file().map(FilePath)));
    }
    pub fn save_file(self, f: impl FnOnce(Option<FilePath>) + Send + 'static) {
        let d = self.0;
        std::thread::spawn(move || f(d.save_file().map(FilePath)));
    }
}
