// The page's API (window.electronAPI in src/platform/tauri.ts), ported from the
// ipcMain handlers in electron/main.ts. Queries are kept the same so the
// Electron and Tauri builds read and write the database the same way.

use crate::{db, secrets, translation, AppState};
use rusqlite::{params, params_from_iter, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::Path;
use tauri::{ipc::Response, AppHandle, State};
use tauri_plugin_dialog::DialogExt;

type Res<T> = Result<T, String>;

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

// ---------- Files ----------

const OPENABLE: [&str; 11] = ["pdf", "epub", "cbz", "zip", "png", "jpg", "jpeg", "webp", "gif", "bmp", "avif"];

pub fn is_openable(p: &str) -> bool {
    let path = Path::new(p);
    !p.is_empty()
        && p.len() < 4096
        && !p.contains('\0')
        && path.is_absolute()
        && path.extension().and_then(|e| e.to_str()).map(|e| OPENABLE.contains(&e.to_lowercase().as_str())).unwrap_or(false)
}

fn norm(p: &str) -> String {
    let r = std::path::absolute(p).map(|x| x.to_string_lossy().into_owned()).unwrap_or_else(|_| p.to_string());
    if cfg!(any(windows, target_os = "macos")) { r.to_lowercase() } else { r }
}

impl AppState {
    /// Files the page may read: ones the user opened (dialog, drop, library, command line).
    pub fn grant(&self, p: &str) {
        if is_openable(p) {
            self.grants.lock().unwrap().insert(norm(p));
        }
    }
    pub fn granted(&self, p: &str) -> bool {
        is_openable(p) && self.grants.lock().unwrap().contains(&norm(p))
    }
}

fn book_info(state: &AppState, path: &str) -> Value {
    state.grant(path);
    if let Some(dir) = Path::new(path).parent() {
        let _ = db::set_setting(&state.db.lock().unwrap(), "last_open_folder", &dir.to_string_lossy());
    }
    json!({ "name": Path::new(path).file_name().map(|n| n.to_string_lossy()).unwrap_or_default(), "path": path })
}

#[tauri::command]
pub async fn open_pdf_dialog(app: AppHandle, state: State<'_, AppState>) -> Res<Value> {
    let last = db::setting(&state.db.lock().unwrap(), "last_open_folder").filter(|d| Path::new(d).is_dir());
    let mut dlg = app
        .dialog()
        .file()
        .add_filter("Books, comics and images", &OPENABLE)
        .add_filter("PDF", &["pdf"])
        .add_filter("EPUB", &["epub"])
        .add_filter("Comics (CBZ)", &["cbz", "zip"])
        .add_filter("Images", &["png", "jpg", "jpeg", "webp", "gif", "bmp", "avif"]);
    if let Some(d) = last {
        dlg = dlg.set_directory(d);
    }
    let (tx, rx) = std::sync::mpsc::channel();
    dlg.pick_file(move |f| {
        let _ = tx.send(f);
    });
    let picked = tauri::async_runtime::spawn_blocking(move || rx.recv().ok().flatten()).await.map_err(err)?;
    match picked.and_then(|f| f.into_path().ok()) {
        Some(p) => Ok(book_info(&state, &p.to_string_lossy())),
        None => Ok(Value::Null),
    }
}

/// A file dropped onto the window. The path comes from the window's own drop event.
#[tauri::command]
pub fn open_dropped_file(state: State<'_, AppState>, path: String) -> Value {
    if !is_openable(&path) || !Path::new(&path).is_file() {
        return json!({ "error": "unsupported" });
    }
    if std::fs::metadata(&path).is_err() {
        return json!({ "error": "unreadable" });
    }
    book_info(&state, &path)
}

/// The bytes of a file the user opened, sent as binary (no base64).
#[tauri::command]
pub async fn read_book(state: State<'_, AppState>, path: String) -> Res<Response> {
    if !state.granted(&path) {
        log::warn!("[security] Refused to open a file the user did not choose");
        return Err("not allowed".into());
    }
    let bytes = tokio_read(path).await?;
    Ok(Response::new(bytes))
}

async fn tokio_read(path: String) -> Res<Vec<u8>> {
    tauri::async_runtime::spawn_blocking(move || std::fs::read(path)).await.map_err(err)?.map_err(err)
}

#[tauri::command]
pub fn open_pdf_by_path(state: State<'_, AppState>, path: String) -> Value {
    if !state.granted(&path) {
        log::warn!("[security] Refused to open a file the user did not choose");
        return Value::Null;
    }
    if !Path::new(&path).is_file() {
        return Value::Null;
    }
    json!({ "name": Path::new(&path).file_name().map(|n| n.to_string_lossy()).unwrap_or_default(), "path": path })
}

// ---------- Word lists ----------

#[tauri::command]
pub fn get_word_lists(state: State<'_, AppState>) -> Res<Vec<Value>> {
    db::all(&state.db.lock().unwrap(), "SELECT * FROM word_lists ORDER BY created_at DESC", []).map_err(err)
}

#[tauri::command]
pub fn create_word_list(state: State<'_, AppState>, name: String, description: String, color: Option<String>) -> Res<i64> {
    let color = color.filter(|c| !c.is_empty()).unwrap_or_else(|| db::LIST_COLORS[rand::random_range(0..db::LIST_COLORS.len())].to_string());
    let c = state.db.lock().unwrap();
    c.execute("INSERT INTO word_lists (name, description, color) VALUES (?, ?, ?)", params![name, description, color]).map_err(err)?;
    Ok(c.last_insert_rowid())
}

#[tauri::command]
pub fn delete_word_list(state: State<'_, AppState>, id: i64) -> Res<bool> {
    let c = state.db.lock().unwrap();
    let tx = c.unchecked_transaction().map_err(err)?;
    let ids: Vec<i64> = c
        .prepare("SELECT word_id FROM word_list_items WHERE word_list_id = ?")
        .and_then(|mut s| s.query_map([id], |r| r.get(0))?.collect())
        .map_err(err)?;
    c.execute("DELETE FROM word_list_items WHERE word_list_id = ?", [id]).map_err(err)?;
    // Only words that were in no other list are deleted, with their progress.
    db::delete_orphan_words(&c, Some(&ids)).map_err(err)?;
    c.execute("DELETE FROM word_lists WHERE id = ?", [id]).map_err(err)?;
    tx.commit().map_err(err)?;
    Ok(true)
}

#[tauri::command]
pub fn update_word_list(state: State<'_, AppState>, id: i64, name: String, description: String) -> Res<bool> {
    state.db.lock().unwrap().execute("UPDATE word_lists SET name = ?, description = ? WHERE id = ?", params![name, description, id]).map_err(err)?;
    Ok(true)
}

// ---------- Words ----------

#[tauri::command]
pub fn get_words_in_list(state: State<'_, AppState>, list_id: i64) -> Res<Vec<Value>> {
    db::all(
        &state.db.lock().unwrap(),
        "SELECT w.*, wf.familiarity_level, wf.easiness_factor, wf.next_review_date
         FROM words w
         JOIN word_list_items wli ON w.id = wli.word_id
         LEFT JOIN word_familiarity wf ON wf.word_lower = word_key(w.word)
         WHERE wli.word_list_id = ?
         ORDER BY wli.added_at DESC",
        [list_id],
    )
    .map_err(err)
}

#[tauri::command]
pub fn get_all_words(state: State<'_, AppState>) -> Res<Vec<Value>> {
    db::all(
        &state.db.lock().unwrap(),
        "SELECT w.*, wf.familiarity_level, wf.easiness_factor, wf.next_review_date
         FROM words w
         LEFT JOIN word_familiarity wf ON wf.word_lower = word_key(w.word)
         ORDER BY w.created_at DESC",
        [],
    )
    .map_err(err)
}

#[tauri::command]
pub fn add_word(state: State<'_, AppState>, word: String, translation: String, source_lang: String, target_lang: String, context: Option<String>, pdf_name: Option<String>) -> Res<i64> {
    let c = state.db.lock().unwrap();
    let sentence: String = context.unwrap_or_default().chars().take(1000).collect();
    let pdf_name = pdf_name.unwrap_or_default();
    let existing: Option<(i64, Option<String>)> = c
        .query_row("SELECT id, sentence_context FROM words WHERE word_key(word) = ? LIMIT 1", [db::word_key(&word)], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()
        .map_err(err)?;
    if let Some((id, ctx)) = existing {
        // Words saved before sentences were kept get one the next time they're saved
        if !sentence.is_empty() && ctx.as_deref().unwrap_or("").is_empty() {
            c.execute("UPDATE words SET sentence_context = ?, pdf_name = COALESCE(NULLIF(pdf_name, ''), ?) WHERE id = ?", params![sentence, pdf_name, id]).map_err(err)?;
        }
        return Ok(id);
    }
    c.execute(
        "INSERT INTO words (word, translation, source_language, target_language, sentence_context, pdf_name) VALUES (?, ?, ?, ?, ?, ?)",
        params![word, translation, source_lang, target_lang, sentence, pdf_name],
    )
    .map_err(err)?;
    Ok(c.last_insert_rowid())
}

#[tauri::command]
pub fn add_word_to_list(state: State<'_, AppState>, word_id: i64, list_id: i64) -> bool {
    state.db.lock().unwrap().execute("INSERT INTO word_list_items (word_id, word_list_id) VALUES (?, ?)", [word_id, list_id]).is_ok()
}

#[tauri::command]
pub fn remove_word_from_list(state: State<'_, AppState>, word_id: i64, list_id: i64) -> Res<bool> {
    let c = state.db.lock().unwrap();
    let tx = c.unchecked_transaction().map_err(err)?;
    c.execute("DELETE FROM word_list_items WHERE word_id = ? AND word_list_id = ?", [word_id, list_id]).map_err(err)?;
    db::delete_orphan_words(&c, Some(&[word_id])).map_err(err)?;
    tx.commit().map_err(err)?;
    Ok(true)
}

#[tauri::command]
pub fn move_word_to_list(state: State<'_, AppState>, word_id: i64, from_list_id: i64, to_list_id: i64) -> Value {
    let c = state.db.lock().unwrap();
    let exists = c.query_row("SELECT 1 FROM word_list_items WHERE word_id = ? AND word_list_id = ?", [word_id, to_list_id], |_| Ok(())).is_ok();
    if exists {
        return json!({ "success": false, "message": "Word already exists in the target list" });
    }
    match c.execute("UPDATE word_list_items SET word_list_id = ? WHERE word_id = ? AND word_list_id = ?", [to_list_id, word_id, from_list_id]) {
        Ok(_) => json!({ "success": true }),
        Err(_) => json!({ "success": false, "message": "Failed to move word" }),
    }
}

#[tauri::command]
pub fn update_word_mastery(state: State<'_, AppState>, word_id: i64, mastery_level: i64) -> Res<bool> {
    state.db.lock().unwrap().execute("UPDATE words SET mastery_level = ? WHERE id = ?", [mastery_level, word_id]).map_err(err)?;
    Ok(true)
}

#[tauri::command]
pub fn delete_word(state: State<'_, AppState>, id: i64) -> Res<bool> {
    let c = state.db.lock().unwrap();
    let word: Option<String> = c.query_row("SELECT word FROM words WHERE id = ?", [id], |r| r.get(0)).optional().map_err(err)?;
    if let Some(w) = word {
        c.execute("DELETE FROM word_familiarity WHERE word_lower = ?", [db::word_key(&w)]).map_err(err)?;
    }
    c.execute("DELETE FROM words WHERE id = ?", [id]).map_err(err)?;
    Ok(true)
}

#[tauri::command]
pub fn get_word_by_lower(state: State<'_, AppState>, word_lower: String) -> Res<Value> {
    db::one(&state.db.lock().unwrap(), "SELECT id FROM words WHERE word_key(word) = ? LIMIT 1", [db::word_key(&word_lower)]).map_err(err)
}

// ---------- Quiz and stats ----------

#[tauri::command]
pub fn save_quiz_result(state: State<'_, AppState>, list_id: i64, score: i64, total: i64, quiz_type: String) -> Res<i64> {
    let c = state.db.lock().unwrap();
    c.execute("INSERT INTO quiz_results (word_list_id, score, total_questions, quiz_type) VALUES (?, ?, ?, ?)", params![list_id, score, total, quiz_type]).map_err(err)?;
    Ok(c.last_insert_rowid())
}

#[tauri::command]
pub fn get_quiz_results(state: State<'_, AppState>, list_id: Option<i64>) -> Res<Vec<Value>> {
    let c = state.db.lock().unwrap();
    match list_id.filter(|i| *i != 0) {
        Some(id) => db::all(&c, "SELECT * FROM quiz_results WHERE word_list_id = ? ORDER BY completed_at DESC", [id]),
        None => db::all(&c, "SELECT * FROM quiz_results ORDER BY completed_at DESC", []),
    }
    .map_err(err)
}

#[tauri::command]
pub fn get_stats(state: State<'_, AppState>) -> Res<Value> {
    let c = state.db.lock().unwrap();
    let count = |sql: &str| c.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap_or(0);
    let avg: f64 = c.query_row("SELECT AVG(CAST(score AS FLOAT) / total_questions * 100) FROM quiz_results", [], |r| r.get::<_, Option<f64>>(0)).ok().flatten().unwrap_or(0.0);
    Ok(json!({
        "totalWords": count("SELECT COUNT(*) FROM words"),
        "totalLists": count("SELECT COUNT(*) FROM word_lists"),
        "totalQuizzes": count("SELECT COUNT(*) FROM quiz_results"),
        "averageScore": avg,
        "masteryDistribution": db::all(&c, "SELECT mastery_level, COUNT(*) as count FROM words GROUP BY mastery_level", []).map_err(err)?,
        "recentQuizzes": db::all(&c, "SELECT qr.*, wl.name as list_name FROM quiz_results qr JOIN word_lists wl ON qr.word_list_id = wl.id ORDER BY completed_at DESC LIMIT 10", []).map_err(err)?,
    }))
}

// ---------- Settings ----------

#[tauri::command]
pub fn get_setting(state: State<'_, AppState>, key: String) -> Option<String> {
    if !secrets::RENDERER_SETTINGS.contains(&key.as_str()) {
        return None;
    }
    db::setting(&state.db.lock().unwrap(), &key)
}

#[tauri::command]
pub fn set_setting(state: State<'_, AppState>, key: String, value: String) -> bool {
    if !secrets::RENDERER_SETTINGS.contains(&key.as_str()) || value.chars().count() > 1000 {
        return false;
    }
    db::set_setting(&state.db.lock().unwrap(), &key, &value).is_ok()
}

#[tauri::command]
pub fn get_deepl_key_status(state: State<'_, AppState>) -> Value {
    secrets::status(&state.db.lock().unwrap(), "deepl_api_key")
}

#[tauri::command]
pub fn set_deepl_key(state: State<'_, AppState>, key: String) -> bool {
    secrets::plausible_deepl_key(&key) && secrets::set(&state.db.lock().unwrap(), "deepl_api_key", &key).is_ok()
}

// ---------- Translation ----------

fn read_translation_config(c: &rusqlite::Connection) -> translation::Config {
    match db::setting(c, "translation_config") {
        Some(raw) => translation::sanitize(&serde_json::from_str(&raw).unwrap_or(Value::Null)),
        None => {
            // Before provider choice existed, a saved DeepL key meant "use DeepL"
            let has_deepl = c
                .query_row("SELECT 1 FROM user_settings WHERE key IN ('deepl_api_key', 'deepl_api_key_enc', 'deepl_api_key_keychain')", [], |_| Ok(()))
                .is_ok();
            translation::sanitize(&json!({ "provider": if has_deepl { "deepl" } else { "mymemory" } }))
        }
    }
}

#[tauri::command]
pub fn get_translation_settings(state: State<'_, AppState>) -> Value {
    let c = state.db.lock().unwrap();
    let keys: serde_json::Map<String, Value> = secrets::NAMES.iter().map(|(p, n)| (p.to_string(), secrets::status(&c, n))).collect();
    json!({ "config": read_translation_config(&c), "keys": keys })
}

#[tauri::command]
pub fn set_translation_config(state: State<'_, AppState>, config: Value) -> Res<bool> {
    let c = state.db.lock().unwrap();
    let mut merged = serde_json::to_value(read_translation_config(&c)).map_err(err)?;
    if let (Some(m), Some(new)) = (merged.as_object_mut(), config.as_object()) {
        for (k, v) in new {
            m.insert(k.clone(), v.clone());
        }
    }
    let clean = translation::sanitize(&merged);
    db::set_setting(&c, "translation_config", &serde_json::to_string(&clean).map_err(err)?).map_err(err)?;
    Ok(true)
}

#[tauri::command]
pub fn set_provider_key(state: State<'_, AppState>, provider: String, key: String) -> Value {
    let Some(name) = secrets::name_for(&provider) else { return json!({ "ok": false, "error": "Invalid request." }) };
    let key = translation::clean_api_key(&key);
    let plausible = secrets::plausible_api_key(&key) && (provider != "deepl" || secrets::plausible_deepl_key(&key));
    if !plausible {
        let bad = key.chars().find(|c| !(('\x21'..='\x7e').contains(c)));
        return json!({ "ok": false, "error": match bad {
            Some(b) => format!("The key contains a character that API keys don't use (U+{:04X}). Copy it again from the provider's site.", b as u32),
            None => "That doesn't look like this provider's key.".to_string(),
        }});
    }
    match secrets::set(&state.db.lock().unwrap(), name, &key) {
        Ok(()) => json!({ "ok": true }),
        Err(e) => json!({ "ok": false, "error": format!("Could not save the key: {e}") }),
    }
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TranslateOpts {
    no_fallback: Option<bool>,
}

#[tauri::command]
pub async fn translate_text(state: State<'_, AppState>, text: String, target_lang: Option<String>, opts: Option<TranslateOpts>) -> Res<translation::TranslationResult> {
    let target = target_lang.unwrap_or_else(|| "en".into());
    let target_ok = (2..=8).contains(&target.len()) && target.chars().all(|c| c.is_ascii_alphabetic() || c == '-');
    if text.trim().is_empty() || text.encode_utf16().count() > 5000 || !target_ok {
        return Err("Invalid translation request".into());
    }
    let (config, keys) = {
        let c = state.db.lock().unwrap();
        let keys: Vec<(String, Option<String>)> = secrets::NAMES.iter().map(|(p, n)| (p.to_string(), secrets::get(&c, n))).collect();
        (read_translation_config(&c), keys)
    };
    let key = |p: &str| keys.iter().find(|(k, _)| k == p).and_then(|(_, v)| v.clone());
    match translation::translate_with(&state.http, &config, key, &text, &target).await {
        Ok(r) => Ok(r),
        Err(e) => {
            log::error!("[translate] {} failed: {e}", config.provider);
            if config.provider == "mymemory" || opts.and_then(|o| o.no_fallback).unwrap_or(false) {
                return Err(e);
            }
            // Fall back to the free service so reading isn't blocked, and say why on the card
            match translation::mymemory(&state.http, &text, &target).await {
                Ok(mut r) => {
                    r.source = format!("MyMemory (Free), because {e}");
                    Ok(r)
                }
                Err(_) => Err(e),
            }
        }
    }
}

// ---------- Library (recent files) ----------

#[tauri::command]
pub fn get_recent_pdfs(state: State<'_, AppState>) -> Res<Vec<Value>> {
    db::all(&state.db.lock().unwrap(), "SELECT * FROM recent_pdfs ORDER BY last_opened DESC LIMIT 10", []).map_err(err)
}

#[tauri::command]
pub fn remove_recent_pdf(state: State<'_, AppState>, path: String) -> Res<bool> {
    state.db.lock().unwrap().execute("DELETE FROM recent_pdfs WHERE path = ?", [path]).map_err(err)?;
    Ok(true)
}

#[tauri::command]
pub fn add_recent_pdf(state: State<'_, AppState>, name: String, path: String) -> Res<bool> {
    if !state.granted(&path) {
        return Ok(false);
    }
    state
        .db
        .lock()
        .unwrap()
        .execute(
            "INSERT INTO recent_pdfs (name, path, last_opened) VALUES (?, ?, CURRENT_TIMESTAMP)
             ON CONFLICT(path) DO UPDATE SET last_opened = CURRENT_TIMESTAMP, name = excluded.name",
            [name, path],
        )
        .map_err(err)?;
    Ok(true)
}

#[tauri::command]
pub fn get_pdf_progress(state: State<'_, AppState>, path: String) -> Res<Value> {
    db::one(&state.db.lock().unwrap(), "SELECT last_page, page_count FROM recent_pdfs WHERE path = ?", [path]).map_err(err)
}

#[tauri::command]
pub fn set_pdf_progress(state: State<'_, AppState>, path: String, page: i64, page_count: Option<i64>) -> Res<bool> {
    if page < 1 {
        return Ok(false);
    }
    let pc = page_count.filter(|n| *n != 0);
    state.db.lock().unwrap().execute("UPDATE recent_pdfs SET last_page = ?, page_count = ? WHERE path = ?", params![page, pc, path]).map_err(err)?;
    Ok(true)
}

#[tauri::command]
pub fn get_last_pdf_path(state: State<'_, AppState>) -> Option<String> {
    state.db.lock().unwrap().query_row("SELECT path FROM recent_pdfs ORDER BY last_opened DESC LIMIT 1", [], |r| r.get(0)).ok()
}

// ---------- Review progress (SRS) ----------

#[tauri::command]
pub fn get_word_familiarity(state: State<'_, AppState>, word_lower: String) -> Res<Value> {
    db::one(&state.db.lock().unwrap(), "SELECT * FROM word_familiarity WHERE word_lower = ?", [db::word_key(&word_lower)]).map_err(err)
}

#[tauri::command]
pub fn set_word_familiarity(state: State<'_, AppState>, word_lower: String, level: i64, translation: Option<String>, ef: Option<f64>) -> Res<bool> {
    let key = db::word_key(&word_lower);
    let c = state.db.lock().unwrap();
    // Saving a word that already has progress at the same level (e.g. adding
    // it to a second list) must not reset its review schedule.
    let current: Option<i64> = c.query_row("SELECT familiarity_level FROM word_familiarity WHERE word_lower = ?", [&key], |r| r.get(0)).optional().map_err(err)?;
    if current == Some(level) {
        return Ok(true);
    }
    let (ef, interval, reps) = match level {
        1 => (2.5, 0, 0),
        2 => (2.5, 1, 1),
        3 => (2.5, 3, 2),
        4 => (2.6, 7, 3),
        5 => (2.7, 14, 4),
        _ => (ef.unwrap_or(2.5), 0, 0),
    };
    let next = (chrono::Utc::now() + chrono::Duration::days(interval)).format("%Y-%m-%d").to_string();
    c.execute(
        "INSERT INTO word_familiarity (word_lower, familiarity_level, translation, easiness_factor, interval, repetitions, next_review_date, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, CURRENT_TIMESTAMP)
         ON CONFLICT(word_lower) DO UPDATE SET
            familiarity_level = excluded.familiarity_level, translation = excluded.translation,
            easiness_factor = excluded.easiness_factor, interval = excluded.interval,
            repetitions = excluded.repetitions, next_review_date = excluded.next_review_date,
            updated_at = CURRENT_TIMESTAMP",
        params![key, level, translation, ef, interval, reps, next],
    )
    .map_err(err)?;
    Ok(true)
}

#[tauri::command]
pub fn update_word_srs(state: State<'_, AppState>, word_lower: String, ef: f64, interval: i64, repetitions: i64, next_review_date: String, familiarity_level: i64) -> Res<bool> {
    state
        .db
        .lock()
        .unwrap()
        .execute(
            "UPDATE word_familiarity SET easiness_factor = ?, interval = ?, repetitions = ?, next_review_date = ?,
                last_review_date = CURRENT_TIMESTAMP, familiarity_level = ?, updated_at = CURRENT_TIMESTAMP
             WHERE word_lower = ?",
            params![ef, interval, repetitions, next_review_date, familiarity_level, db::word_key(&word_lower)],
        )
        .map_err(err)?;
    Ok(true)
}

#[tauri::command]
pub fn get_all_word_familiarity(state: State<'_, AppState>) -> Res<Vec<Value>> {
    db::all(&state.db.lock().unwrap(), "SELECT * FROM word_familiarity", []).map_err(err)
}

#[tauri::command]
pub fn get_word_colors(state: State<'_, AppState>, list_ids: Option<Vec<i64>>) -> Res<Vec<Value>> {
    let c = state.db.lock().unwrap();
    let base = "SELECT word_key(w.word) as word_lower, l.color, w.source_language
        FROM words w JOIN word_list_items wli ON w.id = wli.word_id JOIN word_lists l ON wli.word_list_id = l.id";
    match list_ids.filter(|v| !v.is_empty()) {
        Some(ids) => {
            let marks = vec!["?"; ids.len()].join(", ");
            db::all(&c, &format!("{base} WHERE l.id IN ({marks}) ORDER BY l.created_at DESC"), params_from_iter(ids))
        }
        None => db::all(&c, &format!("{base} ORDER BY l.created_at DESC"), []),
    }
    .map_err(err)
}

#[tauri::command]
pub fn get_words_due_for_review(state: State<'_, AppState>) -> Res<Vec<Value>> {
    db::all(
        &state.db.lock().unwrap(),
        "SELECT * FROM word_familiarity WHERE next_review_date IS NULL OR DATE(next_review_date) <= DATE(?) ORDER BY next_review_date ASC",
        [db::today()],
    )
    .map_err(err)
}

/// Review counts by urgency, for the stats page (same buckets as the Electron app).
#[tauri::command]
pub fn get_review_schedule(state: State<'_, AppState>) -> Res<Value> {
    let c = state.db.lock().unwrap();
    let dates: Vec<Option<String>> = c
        .prepare("SELECT next_review_date FROM word_familiarity")
        .and_then(|mut s| s.query_map([], |r| r.get(0))?.collect())
        .map_err(err)?;
    let today = chrono::Local::now().date_naive();
    // The Electron app keyed "today" by the UTC date of local midnight
    let today_str = today
        .and_hms_opt(0, 0, 0)
        .and_then(|t| t.and_local_timezone(chrono::Local).earliest())
        .map(|t| t.with_timezone(&chrono::Utc).format("%Y-%m-%d").to_string())
        .unwrap_or_else(db::today);
    let (mut overdue, mut due_today, mut due_soon, mut good, mut mastered) = (0, 0, 0, 0, 0);
    let mut upcoming = serde_json::Map::new();
    let mut bump = |k: &str| {
        let n = upcoming.get(k).and_then(|v| v.as_i64()).unwrap_or(0) + 1;
        upcoming.insert(k.to_string(), json!(n));
    };
    for d in &dates {
        let Some(d) = d else {
            due_today += 1;
            bump(&today_str);
            continue;
        };
        let day = d.get(..10).unwrap_or(d);
        let Ok(review) = chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d") else {
            mastered += 1;
            continue;
        };
        // `new Date("YYYY-MM-DD")` is UTC midnight, then setHours(0) moves it to that local day
        let review = if d.len() <= 10 { utc_day_in_local(review) } else { review };
        let diff = (review - today).num_days();
        if diff < 0 {
            overdue += 1;
            bump(&today_str);
        } else if diff == 0 {
            due_today += 1;
            bump(&today_str);
        } else if diff <= 3 {
            due_soon += 1;
            bump(day);
        } else if diff <= 7 {
            good += 1;
            bump(day);
        } else {
            mastered += 1;
            if diff <= 14 {
                bump(day);
            }
        }
    }
    Ok(json!({
        "overdue": overdue, "dueToday": due_today, "dueSoon": due_soon, "good": good, "mastered": mastered,
        "totalWords": dates.len(), "upcomingDays": upcoming,
    }))
}

fn utc_day_in_local(d: chrono::NaiveDate) -> chrono::NaiveDate {
    d.and_hms_opt(0, 0, 0).map(|t| t.and_utc().with_timezone(&chrono::Local).date_naive()).unwrap_or(d)
}

// ---------- App ----------

#[tauri::command]
pub fn get_app_version(app: AppHandle) -> String {
    app.package_info().version.to_string()
}

#[tauri::command]
pub fn open_release_page(app: AppHandle) {
    use tauri_plugin_opener::OpenerExt;
    let _ = app.opener().open_url("https://github.com/yusufdinc974/LinguaReader/releases/latest", None::<&str>);
}

// ---------- Dialogs ----------

pub async fn save_dialog(app: &AppHandle, title: &str, default_name: &str, filter: (&str, &[&str])) -> Option<std::path::PathBuf> {
    let (tx, rx) = std::sync::mpsc::channel();
    app.dialog().file().set_title(title).set_file_name(default_name).add_filter(filter.0, filter.1).save_file(move |f| {
        let _ = tx.send(f);
    });
    tauri::async_runtime::spawn_blocking(move || rx.recv().ok().flatten()).await.ok().flatten().and_then(|f| f.into_path().ok())
}

pub async fn open_dialog(app: &AppHandle, title: &str, filters: &[(&str, &[&str])]) -> Option<std::path::PathBuf> {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut d = app.dialog().file().set_title(title);
    for (name, ext) in filters {
        d = d.add_filter(*name, ext);
    }
    d.pick_file(move |f| {
        let _ = tx.send(f);
    });
    tauri::async_runtime::spawn_blocking(move || rx.recv().ok().flatten()).await.ok().flatten().and_then(|f| f.into_path().ok())
}

fn notify_data_updated(app: &AppHandle) {
    use tauri::Emitter;
    let _ = app.emit("data-updated", ());
}

// ---------- Backups and list files ----------

#[tauri::command]
pub async fn export_data(app: AppHandle, state: State<'_, AppState>) -> Res<Value> {
    let name = format!("linguareader-backup-{}.json", db::today());
    let Some(path) = save_dialog(&app, "Export LinguaReader Data", &name, ("JSON Files", &["json"])).await else {
        return Ok(json!({ "success": false, "error": "Export cancelled" }));
    };
    let data = crate::backup::export_all(&state.db.lock().unwrap()).map_err(err)?;
    match std::fs::write(&path, serde_json::to_string_pretty(&data).map_err(err)?) {
        Ok(()) => Ok(json!({ "success": true, "path": path })),
        Err(e) => Ok(json!({ "success": false, "error": e.to_string() })),
    }
}

#[tauri::command]
pub async fn import_data(app: AppHandle, state: State<'_, AppState>) -> Res<Value> {
    let filters: [(&str, &[&str]); 2] = [("LinguaReader backup or Anki deck", &["json", "apkg", "colpkg"]), ("All files", &["*"])];
    let Some(path) = open_dialog(&app, "Import LinguaReader Data", &filters).await else {
        return Ok(json!({ "success": false, "error": "Import cancelled" }));
    };
    // An Anki deck goes on to the Anki import on the Words page
    if !path.extension().map(|e| e.eq_ignore_ascii_case("json")).unwrap_or(false) {
        let anki = crate::anki::open_file(&state, &path);
        return Ok(if anki["success"] == true { json!({ "success": false, "anki": anki }) } else { json!({ "success": false, "error": anki["error"] }) });
    }
    let text = std::fs::read_to_string(&path).map_err(err)?;
    let Ok(raw) = serde_json::from_str::<Value>(&text) else { return Ok(json!({ "success": false, "error": "The file is not valid JSON" })) };
    let r = crate::backup::import(&state.db.lock().unwrap(), &raw);
    notify_data_updated(&app);
    Ok(r)
}

#[tauri::command]
pub fn import_parsed_backup(state: State<'_, AppState>, data: Value) -> Value {
    crate::backup::import(&state.db.lock().unwrap(), &data)
}

#[tauri::command]
pub async fn parse_import_file(app: AppHandle) -> Res<Value> {
    let filters: [(&str, &[&str]); 1] = [("JSON Files", &["json"])];
    let Some(path) = open_dialog(&app, "Import Words", &filters).await else {
        return Ok(json!({ "success": false, "cancelled": true }));
    };
    let text = std::fs::read_to_string(&path).map_err(err)?;
    match serde_json::from_str::<Value>(&text) {
        Ok(v) => Ok(crate::backup::classify_import(v)),
        Err(e) => Ok(json!({ "success": false, "error": format!("SyntaxError: {e}") })),
    }
}

#[tauri::command]
pub fn import_words_to_list(state: State<'_, AppState>, list_id: i64, words: Vec<Value>) -> Value {
    crate::backup::import_words_to_list(&state.db.lock().unwrap(), list_id, &words)
}

#[tauri::command]
pub async fn export_list(app: AppHandle, state: State<'_, AppState>, list_id: i64, include_progress: bool) -> Res<Value> {
    let Some((file, data, n)) = crate::backup::export_list(&state.db.lock().unwrap(), list_id, include_progress).map_err(err)? else {
        return Ok(json!({ "success": false, "error": "List not found" }));
    };
    let title = format!("Export \"{}\"", data["listName"].as_str().unwrap_or(""));
    let Some(path) = save_dialog(&app, &title, &file, ("JSON Files", &["json"])).await else {
        return Ok(json!({ "success": false, "error": "Export cancelled" }));
    };
    std::fs::write(&path, serde_json::to_string_pretty(&data).map_err(err)?).map_err(err)?;
    Ok(json!({ "success": true, "path": path, "wordCount": n }))
}

#[tauri::command]
pub async fn export_list_file(app: AppHandle, state: State<'_, AppState>, list_id: i64, format: String) -> Res<Value> {
    if format != "apkg" && format != "csv" {
        return Ok(json!({ "success": false, "error": "Invalid request" }));
    }
    let (name, rows) = {
        let c = state.db.lock().unwrap();
        let Some(name) = c.query_row("SELECT name FROM word_lists WHERE id = ?", [list_id], |r| r.get::<_, String>(0)).optional().map_err(err)? else {
            return Ok(json!({ "success": false, "error": "List not found" }));
        };
        (name, crate::backup::export_rows(&c, list_id).map_err(err)?)
    };
    let apkg = format == "apkg";
    let title = if apkg { format!("Export \"{name}\" to Anki") } else { format!("Export \"{name}\" as CSV") };
    let file = format!("{}.{format}", crate::backup::safe_file_name(&name));
    let filter: (&str, &[&str]) = if apkg { ("Anki deck", &["apkg"]) } else { ("CSV file", &["csv"]) };
    let Some(path) = save_dialog(&app, &title, &file, filter).await else {
        return Ok(json!({ "success": false, "cancelled": true }));
    };
    let bytes = if apkg { crate::anki::build_apkg(&name, &rows).map_err(err)? } else { crate::backup::words_csv(&rows).into_bytes() };
    std::fs::write(&path, bytes).map_err(err)?;
    Ok(json!({ "success": true, "path": path, "wordCount": rows.len() }))
}

// ---------- Anki ----------

#[tauri::command]
pub async fn anki_open(app: AppHandle, state: State<'_, AppState>) -> Res<Value> {
    let filters: [(&str, &[&str]); 2] = [("Anki deck", &["apkg", "colpkg", "anki2", "anki21", "zip"]), ("All files", &["*"])];
    let Some(path) = open_dialog(&app, "Import an Anki deck", &filters).await else {
        return Ok(json!({ "success": false, "cancelled": true }));
    };
    let state = state.inner();
    Ok(crate::anki::open_file(state, &path))
}

#[tauri::command]
pub fn anki_import(state: State<'_, AppState>, opts: Value) -> Value {
    crate::anki::import(&state, &opts)
}
