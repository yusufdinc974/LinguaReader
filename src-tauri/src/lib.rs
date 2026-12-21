// LinguaReader on Tauri: the React app runs in the system's web view and this
// Rust process replaces Electron's main process (no bundled Chromium or Node).

mod anki;
mod backup;
mod commands;
mod dictionary;
pub mod ocr;
pub mod db;
mod secrets;
mod sync;
mod update;
pub mod translation;
pub mod tts;

use rusqlite::Connection;
use std::collections::HashSet;
use std::path::Path;
use std::sync::Mutex;
use tauri::Manager;

pub struct AppState {
    pub db: Mutex<Connection>,
    pub grants: Mutex<HashSet<String>>,
    pub http: reqwest::Client,
    /// The Anki deck being imported, between choosing the file and confirming
    pub anki_pending: Mutex<Option<anki::Package>>,
    pub dicts: dictionary::Dictionaries,
    pub ocr: ocr::service::Ocr,
    pub tts: tts::Tts,
    pub sync: Mutex<Option<sync::Running>>,
    pub updates: update::Updates,
}

/// Files passed on the command line ("Open with").
fn files_from_args() -> Vec<String> {
    std::env::args()
        .skip(1)
        .filter(|a| !a.starts_with('-') && commands::is_openable(a) && Path::new(a).exists())
        .collect()
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(|app| {
            let dir = db::data_dir();
            std::fs::create_dir_all(&dir)?;
            let conn = db::open(&dir.join("linguareader.db"))?;
            ocr::service::init_tables(&conn)?;
            ocr::service::start_idle_timer(app.handle().clone());
            tts::start_idle_timer(app.handle().clone());
            update::start_background_check(app.handle().clone());
            let state = AppState { db: Mutex::new(conn), grants: Mutex::new(HashSet::new()), http: translation::client(), anki_pending: Mutex::new(None), dicts: Default::default(), ocr: Default::default(), tts: Default::default(), sync: Mutex::new(None), updates: Default::default() };
            {
                let c = state.db.lock().unwrap();
                // Files the user opened before may be opened again.
                let paths: Vec<String> = c.prepare("SELECT path FROM recent_pdfs")?.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
                drop(c);
                for p in paths {
                    state.grant(&p);
                }
                // Files passed on the command line go into the library.
                for file in files_from_args() {
                    state.grant(&file);
                    let name = Path::new(&file).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    state.db.lock().unwrap().execute(
                        "INSERT INTO recent_pdfs (name, path, last_opened) VALUES (?, ?, CURRENT_TIMESTAMP)
                         ON CONFLICT(path) DO UPDATE SET last_opened = CURRENT_TIMESTAMP",
                        [name, file],
                    )?;
                }
            }
            app.manage(state);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::open_pdf_dialog,
            commands::open_dropped_file,
            commands::read_book,
            commands::open_pdf_by_path,
            commands::get_word_lists,
            commands::create_word_list,
            commands::delete_word_list,
            commands::update_word_list,
            commands::get_words_in_list,
            commands::get_all_words,
            commands::add_word,
            commands::add_word_to_list,
            commands::remove_word_from_list,
            commands::move_word_to_list,
            commands::update_word_mastery,
            commands::delete_word,
            commands::get_word_by_lower,
            commands::save_quiz_result,
            commands::get_quiz_results,
            commands::get_stats,
            commands::get_setting,
            commands::set_setting,
            commands::get_deepl_key_status,
            commands::set_deepl_key,
            commands::get_translation_settings,
            commands::set_translation_config,
            commands::set_provider_key,
            commands::translate_text,
            commands::get_recent_pdfs,
            commands::remove_recent_pdf,
            commands::add_recent_pdf,
            commands::get_pdf_progress,
            commands::set_pdf_progress,
            commands::get_last_pdf_path,
            commands::get_word_familiarity,
            commands::set_word_familiarity,
            commands::update_word_srs,
            commands::get_all_word_familiarity,
            commands::get_word_colors,
            commands::get_words_due_for_review,
            commands::get_review_schedule,
            commands::export_data,
            commands::import_data,
            commands::import_parsed_backup,
            commands::parse_import_file,
            commands::import_words_to_list,
            commands::export_list,
            commands::export_list_file,
            commands::anki_open,
            commands::anki_import,
            dictionary::dict_status,
            dictionary::dict_available,
            dictionary::dict_install,
            dictionary::dict_remove,
            dictionary::dict_lookup,
            dictionary::dict_forms,
            ocr::service::ocr_available,
            ocr::service::ocr_get_doc,
            ocr::service::ocr_set_doc_script,
            ocr::service::ocr_cached,
            ocr::service::ocr_recognize,
            ocr::service::ocr_download_info,
            ocr::service::ocr_install,
            tts::tts_status,
            tts::tts_catalog,
            tts::tts_install,
            tts::tts_remove,
            tts::tts_speak,
            sync::start_sync_server,
            sync::stop_sync_server,
            update::check_for_updates,
            update::download_update,
            update::install_update,
            commands::get_app_version,
            commands::open_release_page,
        ])
        .build(tauri::generate_context!())
        .expect("error while running LinguaReader")
        .run(|app, event| {
            if let tauri::RunEvent::Exit = event {
                tts::shutdown(app);
                update::install_on_quit(app);
            }
        });
}
