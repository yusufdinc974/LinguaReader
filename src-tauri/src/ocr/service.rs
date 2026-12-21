// OCR as the page sees it: results cached in SQLite per document (content hash)
// and page, so a page is only read once. Ported from electron/ocrService.ts.
//
// The models take a few hundred MB of memory, so they are loaded on first use
// and dropped again after three idle minutes (the Electron build stopped its
// OCR process for the same reason).

use super::{install, OcrEngine, OcrPage, RgbaImage, OCR_VERSION, SCRIPTS};
use crate::AppState;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::{ipc::InvokeBody, AppHandle, Manager, State};

const IDLE: Duration = Duration::from_secs(180);

#[derive(Default)]
pub struct Ocr {
    engine: Mutex<Option<(OcrEngine, Instant)>>,
    env: Mutex<Option<ort::environment::Environment>>,
    /// One download at a time
    installing: tokio::sync::Mutex<()>,
}

/// Where the models and the ONNX Runtime library are: downloaded into the data
/// folder (install.rs), else bundled resources, else the repository's folders
/// when running from source.
fn paths(app: &AppHandle) -> (PathBuf, PathBuf) {
    let lib = install::dylib_name();
    let mut models = install::dir();
    let mut ort = models.join("ort").join(lib);
    if !install::installed() {
        let res = app.path().resource_dir().unwrap_or_default();
        if res.join("ocr").join("det.onnx").exists() {
            models = res.join("ocr");
            ort = res.join("ort").join(lib);
        } else if cfg!(debug_assertions) {
            models = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../resources/ocr");
            ort = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources/ort").join(lib);
        }
    }
    if let Ok(p) = std::env::var("LINGUAREADER_ORT") {
        ort = PathBuf::from(p);
    }
    (models, ort)
}

fn available(app: &AppHandle) -> bool {
    let (models, ort) = paths(app);
    models.join("det.onnx").exists() && models.join("rec-v6.onnx").exists() && ort.exists()
}

pub fn init_tables(c: &Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS ocr_pages (
            doc_hash TEXT NOT NULL,
            page INTEGER NOT NULL,
            script TEXT NOT NULL,
            version INTEGER NOT NULL,
            data TEXT NOT NULL,
            created_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
            PRIMARY KEY (doc_hash, page, script)
        );
        CREATE TABLE IF NOT EXISTS ocr_docs (
            doc_hash TEXT PRIMARY KEY,
            script TEXT NOT NULL,
            chosen INTEGER NOT NULL DEFAULT 0
        );",
    )
}

fn is_script(s: &str) -> bool {
    SCRIPTS.contains(&s)
}

/// Loads ONNX Runtime once per run (it can't be unloaded); the models come and go.
fn environment(app: &AppHandle, ocr: &Ocr) -> Result<ort::environment::Environment, String> {
    let mut env = ocr.env.lock().unwrap();
    if env.is_none() {
        let (_, lib) = paths(app);
        let e = ort::init_from(&lib).map_err(|e| format!("Could not load ONNX Runtime: {e}"))?.with_name("LinguaReader OCR").build().map_err(|e| e.to_string())?;
        *env = Some(e);
    }
    Ok(env.as_ref().unwrap().clone())
}

/// Drops the models once OCR has been idle for a while.
pub fn start_idle_timer(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(30)).await;
            let state = app.state::<AppState>();
            // try_lock: a page being read holds the lock and is not idle
            let guard = state.ocr.engine.try_lock();
            if let Ok(mut engine) = guard {
                if engine.as_ref().map(|(_, at)| at.elapsed() > IDLE).unwrap_or(false) {
                    *engine = None;
                }
            }
        }
    });
}

#[tauri::command]
pub fn ocr_available(app: AppHandle) -> bool {
    available(&app)
}

/// The script of a document: chosen by the user (`chosen`), else the one detected first.
#[tauri::command]
pub fn ocr_get_doc(state: State<'_, AppState>, hash: String) -> Value {
    let c = state.db.lock().unwrap();
    let row: Option<(String, i64)> = c.query_row("SELECT script, chosen FROM ocr_docs WHERE doc_hash = ?", [&hash], |r| Ok((r.get(0)?, r.get(1)?))).optional().ok().flatten();
    match row {
        Some((s, chosen)) if is_script(&s) => json!({ "script": s, "chosen": chosen == 1 }),
        _ => Value::Null,
    }
}

/// null = back to automatic detection.
#[tauri::command]
pub fn ocr_set_doc_script(state: State<'_, AppState>, hash: String, script: Option<String>) -> bool {
    let c = state.db.lock().unwrap();
    match script {
        None => c.execute("DELETE FROM ocr_docs WHERE doc_hash = ?", [&hash]).is_ok(),
        Some(s) if is_script(&s) => c.execute("INSERT OR REPLACE INTO ocr_docs (doc_hash, script, chosen) VALUES (?, ?, 1)", [&hash, &s]).is_ok(),
        _ => true,
    }
}

/// A cached page: in the given script, or with "auto" in whichever script it was read (the book's first).
#[tauri::command]
pub fn ocr_cached(state: State<'_, AppState>, hash: String, page: i64, script: String) -> Option<Value> {
    let c = state.db.lock().unwrap();
    let data: Option<String> = if script == "auto" {
        c.query_row(
            "SELECT p.data FROM ocr_pages p LEFT JOIN ocr_docs d ON d.doc_hash = p.doc_hash
             WHERE p.doc_hash = ? AND p.page = ? AND p.version = ? ORDER BY (p.script = d.script) DESC, p.created_at DESC LIMIT 1",
            params![hash, page, OCR_VERSION],
            |r| r.get(0),
        )
    } else {
        c.query_row("SELECT data FROM ocr_pages WHERE doc_hash = ? AND page = ? AND script = ? AND version = ?", params![hash, page, script, OCR_VERSION], |r| r.get(0))
    }
    .optional()
    .ok()
    .flatten();
    data.and_then(|d| serde_json::from_str(&d).ok())
}

/// Reads a page. The picture comes as raw RGBA bytes (no JSON), the rest in headers.
#[tauri::command]
pub async fn ocr_recognize(app: AppHandle, request: tauri::ipc::Request<'_>) -> Result<OcrPage, String> {
    let header = |k: &str| request.headers().get(k).and_then(|v| v.to_str().ok()).map(String::from).ok_or_else(|| format!("missing {k}"));
    let hash = header("x-hash")?;
    let page: i64 = header("x-page")?.parse().map_err(|_| "bad page")?;
    let script = header("x-script")?;
    let width: usize = header("x-width")?.parse().map_err(|_| "bad width")?;
    let height: usize = header("x-height")?.parse().map_err(|_| "bad height")?;
    if script != "auto" && !is_script(&script) {
        return Err(format!("Unknown script {script}"));
    }
    let InvokeBody::Raw(pixels) = request.body() else { return Err("The page picture is missing".into()) };
    if width == 0 || height == 0 || pixels.len() != width * height * 4 {
        return Err("The page picture has the wrong size".into());
    }
    let pixels = pixels.clone();
    let state = app.state::<AppState>();
    // Automatic: start from the script found on earlier pages; a page in another one is still caught.
    let known: Option<String> = state.db.lock().unwrap().query_row("SELECT script FROM ocr_docs WHERE doc_hash = ?", [&hash], |r| r.get(0)).optional().ok().flatten().filter(|s: &String| is_script(s));
    let env = environment(&app, &state.ocr)?;
    let (models, _) = paths(&app);
    let app2 = app.clone();
    let script2 = script.clone();
    // One page at a time (the models already use every core), off the async threads
    let result = tauri::async_runtime::spawn_blocking(move || {
        let state = app2.state::<AppState>();
        let mut slot = state.ocr.engine.lock().unwrap();
        let (engine, at) = slot.get_or_insert_with(|| (OcrEngine::new(env, models), Instant::now()));
        let img = RgbaImage { data: &pixels, width, height };
        let r = engine.recognize(&img, &script2, known.as_deref().unwrap_or("v6"));
        *at = Instant::now();
        r
    })
    .await
    .map_err(|e| e.to_string())??;
    let c = state.db.lock().unwrap();
    c.execute(
        "INSERT OR REPLACE INTO ocr_pages (doc_hash, page, script, version, data) VALUES (?, ?, ?, ?, ?)",
        params![hash, page, result.script, OCR_VERSION, serde_json::to_string(&result).map_err(|e| e.to_string())?],
    )
    .map_err(|e| e.to_string())?;
    // Remember the detected script so the next pages skip detection.
    if script == "auto" && !result.lines.is_empty() {
        let _ = c.execute("INSERT OR IGNORE INTO ocr_docs (doc_hash, script, chosen) VALUES (?, ?, 0)", [&hash, &result.script]);
    }
    Ok(result)
}

/// Whether text recognition can be downloaded here, and how big the download is.
#[tauri::command]
pub fn ocr_download_info(app: AppHandle) -> Value {
    json!({ "installed": available(&app), "supported": install::supported(), "bytes": install::download_bytes() })
}

/// Downloads the models and ONNX Runtime ("ocr-progress" events on the way).
#[tauri::command]
pub async fn ocr_install(app: AppHandle, state: State<'_, AppState>) -> Result<bool, String> {
    let _one = state.ocr.installing.lock().await;
    install::install(&app, &state.http).await?;
    Ok(available(&app))
}
