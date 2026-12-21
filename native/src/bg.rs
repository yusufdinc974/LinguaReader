// Background work for the interface: a job runs on the shared async runtime
// and its result waits under a name until the page that asked takes it.
//
//   bg::run("dict-install", async move { … });   // start
//   if let Some(r) = bg::take("dict-install") { … }   // later frame

use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::{Mutex, OnceLock};

pub type Res = Result<Value, String>;

#[derive(Default)]
struct Jobs {
    running: HashSet<String>,
    done: HashMap<String, Res>,
}

fn jobs() -> &'static Mutex<Jobs> {
    static J: OnceLock<Mutex<Jobs>> = OnceLock::new();
    J.get_or_init(Default::default)
}

static CTX: OnceLock<eframe::egui::Context> = OnceLock::new();

pub fn init(ctx: eframe::egui::Context) {
    let _ = CTX.set(ctx);
}

pub fn repaint() {
    if let Some(c) = CTX.get() {
        c.request_repaint();
    }
}

/// Starts `fut` under `key`, unless a job with that key is already running.
pub fn run<F>(key: &str, fut: F)
where
    F: Future<Output = Res> + Send + 'static,
{
    {
        let mut j = jobs().lock().unwrap();
        if !j.running.insert(key.to_string()) {
            return;
        }
        j.done.remove(key);
    }
    let key = key.to_string();
    tauri::async_runtime::spawn(async move {
        let r = fut.await;
        let mut j = jobs().lock().unwrap();
        j.running.remove(&key);
        j.done.insert(key, r);
        drop(j);
        repaint();
    });
}

/// Like `run`, for blocking work (file dialogs, big files).
pub fn run_blocking<F>(key: &str, f: F)
where
    F: FnOnce() -> Res + Send + 'static,
{
    run(key, async move { tauri::async_runtime::spawn_blocking(f).await.map_err(|e| e.to_string())? });
}

pub fn busy(key: &str) -> bool {
    jobs().lock().unwrap().running.contains(key)
}

pub fn busy_prefix(prefix: &str) -> bool {
    jobs().lock().unwrap().running.iter().any(|k| k.starts_with(prefix))
}

pub fn take(key: &str) -> Option<Res> {
    jobs().lock().unwrap().done.remove(key)
}

/// The shared state, as Tauri commands take it.
pub fn state() -> tauri::State<'static, crate::AppState> {
    use tauri::Manager;
    tauri::AppHandle.state::<crate::AppState>()
}

pub fn app() -> tauri::AppHandle {
    tauri::AppHandle
}

/// Turns any serializable command result into a job result.
pub fn val<T: serde::Serialize, E: ToString>(r: Result<T, E>) -> Res {
    r.map_err(|e| e.to_string()).and_then(|v| serde_json::to_value(v).map_err(|e| e.to_string()))
}
