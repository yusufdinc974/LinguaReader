// LinguaReader with a native interface: egui drawn with OpenGL, no web view.
// The data layer (database, translation providers, keychain) is the Tauri
// build's Rust code, compiled in from src-tauri/src unchanged.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[rustfmt::skip]
#[path = "../../src-tauri/src/db.rs"]
pub mod db;
#[rustfmt::skip]
#[path = "../../src-tauri/src/secrets.rs"]
pub mod secrets;
#[rustfmt::skip]
#[path = "../../src-tauri/src/translation.rs"]
pub mod translation;
#[rustfmt::skip]
#[path = "../../src-tauri/src/backup.rs"]
pub mod backup;
#[rustfmt::skip]
#[path = "../../src-tauri/src/anki.rs"]
pub mod anki;
#[rustfmt::skip]
#[path = "../../src-tauri/src/dictionary.rs"]
pub mod dictionary;
#[rustfmt::skip]
#[path = "../../src-tauri/src/sync.rs"]
pub mod sync;
#[rustfmt::skip]
#[path = "../../src-tauri/src/ocr/mod.rs"]
pub mod ocr;
#[rustfmt::skip]
#[path = "../../src-tauri/src/tts/mod.rs"]
pub mod tts;

/// The shared modules' state, as in src-tauri/src/lib.rs.
pub struct AppState {
    pub db: std::sync::Mutex<rusqlite::Connection>,
    pub http: reqwest::Client,
    pub anki_pending: std::sync::Mutex<Option<anki::Package>>,
    pub dicts: dictionary::Dictionaries,
    pub ocr: ocr::service::Ocr,
    pub tts: tts::Tts,
    pub sync: std::sync::Mutex<Option<sync::Running>>,
}

mod epub;
mod net;
mod pages;
mod pdf;
mod reader;
mod srs;
mod store;
mod text;
mod ui;

use eframe::egui::{self, RichText, Stroke};
use reader::{Action, ListChoice, Reader};
use std::collections::HashMap;
use store::{Book, Store, WordList};

#[derive(PartialEq, Clone, Copy)]
enum Page {
    Library,
    Reader,
    Words,
    Review,
    Settings,
}

struct App {
    store: Store,
    net: net::Net,
    page: Page,
    dark: bool,
    target: String,
    books: Vec<Book>,
    lists: Vec<WordList>,
    levels: HashMap<String, i64>,
    hl: text::Highlighter,
    /// Bumped whenever saved words change, so pages and highlights reload.
    version: u64,
    reader: Option<Reader>,
    zoom: f32,
    next_id: u64,
    error: Option<String>,
    words: pages::WordsState,
    review: pages::ReviewState,
    settings: pages::SettingsState,
    fonts: egui::FontDefinitions,
    cjk: bool,
    applied_dark: bool,
}

/// Events from background work (downloads, sync), read by the interface each frame.
pub fn events() -> &'static std::sync::Mutex<Vec<(String, serde_json::Value)>> {
    static E: std::sync::OnceLock<std::sync::Mutex<Vec<(String, serde_json::Value)>>> = std::sync::OnceLock::new();
    E.get_or_init(Default::default)
}

/// Opens the database and sets up the shared state, as src-tauri/src/lib.rs does.
fn init_state() -> Result<&'static AppState, String> {
    let dir = db::data_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let conn = db::open(&dir.join("linguareader.db")).map_err(|e| e.to_string())?;
    ocr::service::init_tables(&conn).map_err(|e| e.to_string())?;
    let state = tauri::manage(AppState {
        db: std::sync::Mutex::new(conn),
        http: translation::client(),
        anki_pending: Default::default(),
        dicts: Default::default(),
        ocr: Default::default(),
        tts: Default::default(),
        sync: Default::default(),
    });
    // Background timers run on the shared async runtime
    let _guard = tauri::async_runtime::runtime().enter();
    ocr::service::start_idle_timer(tauri::AppHandle);
    tts::start_idle_timer(tauri::AppHandle);
    Ok(state)
}

impl App {
    fn new(cc: &eframe::CreationContext) -> Result<Self, String> {
        let app_state = init_state()?;
        let ctx2 = cc.egui_ctx.clone();
        tauri::on_event(move |name, value| {
            events().lock().unwrap().push((name.to_string(), value));
            ctx2.request_repaint();
        });
        let store = Store::new(app_state);
        let dark = store.setting("theme").as_deref() != Some("light");
        let target = store.setting("native_target_lang").unwrap_or_else(|| "tr".into());
        let zoom = store.setting("native_zoom").and_then(|z| z.parse().ok()).unwrap_or(1.4);
        let fonts = ui::base_fonts();
        cc.egui_ctx.set_fonts(fonts.clone());
        ui::apply_theme(&cc.egui_ctx, dark);
        let mut app = Self {
            net: net::Net::start(cc.egui_ctx.clone()),
            store,
            page: Page::Library,
            dark,
            target,
            books: vec![],
            lists: vec![],
            levels: HashMap::new(),
            hl: text::Highlighter::new(&[]),
            version: 0,
            reader: None,
            zoom,
            next_id: 0,
            error: None,
            words: Default::default(),
            review: Default::default(),
            settings: Default::default(),
            fonts,
            cjk: false,
            applied_dark: dark,
        };
        app.reload();
        // "Open with": files passed on the command line
        if let Some(file) = std::env::args().skip(1).find(|a| !a.starts_with('-') && std::path::Path::new(a).exists()) {
            app.open(&file);
        }
        Ok(app)
    }

    fn reload(&mut self) {
        self.books = self.store.books();
        self.lists = self.store.lists();
        self.levels = self.store.levels();
        self.hl = text::Highlighter::new(&self.store.word_colors(&[]));
        self.version += 1;
    }

    fn open(&mut self, path: &str) {
        let name = ui::file_name(path);
        self.store.add_book(&name, path);
        let start = self.store.progress(path);
        match Reader::open(path, start, self.zoom) {
            Ok(r) => {
                self.store.set_progress(path, r.page as i64 + 1, r.pages as i64);
                self.reader = Some(r);
                self.page = Page::Reader;
                self.error = None;
            }
            Err(e) => self.error = Some(e),
        }
        self.books = self.store.books();
    }

    fn pick_file(&mut self) {
        let file = rfd::FileDialog::new()
            .add_filter("Books", &["pdf", "epub", "PDF", "EPUB"])
            .set_title("Open a book")
            .pick_file();
        if let Some(f) = file {
            self.open(&f.to_string_lossy());
        }
    }

    fn ensure_cjk(&mut self, ctx: &egui::Context, sample: &str) {
        if !self.cjk && ui::has_cjk(sample) {
            self.cjk = true;
            if ui::add_cjk_fonts(&mut self.fonts) {
                ctx.set_fonts(self.fonts.clone());
            }
        }
    }

    fn handle(&mut self, action: Action) {
        match action {
            Action::None => {}
            Action::Library => {
                if let Some(r) = &self.reader {
                    self.zoom = r.zoom();
                    self.store.set_setting("native_zoom", &format!("{:.2}", self.zoom));
                }
                // Closing the book frees its pages and the PDF
                self.reader = None;
                self.page = Page::Library;
                self.books = self.store.books();
            }
            Action::Translate { id, text } => {
                self.net.send(net::Job {
                    id,
                    text,
                    target: self.target.clone(),
                    config: self.store.translation_config(),
                    keys: self.store.provider_keys(),
                });
            }
            Action::Save {
                word,
                translation,
                source_lang,
                context,
                list,
                level,
            } => {
                let list_id = match list {
                    ListChoice::Existing(id) => Ok(id),
                    ListChoice::New(name) => self.store.create_list(&name),
                };
                let book = self.reader.as_ref().map(|r| r.name.clone()).unwrap_or_default();
                let res = list_id.and_then(|id| {
                    self.store
                        .save_word(&word, &translation, &source_lang, &self.target, &context, &book, id, level)
                });
                if let Err(e) = res {
                    self.error = Some(format!("Could not save the word: {e}"));
                }
                self.reload();
            }
            Action::Remove(id) => {
                let _ = self.store.delete_word(id);
                self.reload();
            }
            Action::Progress(page, count) => {
                if let Some(r) = &self.reader {
                    self.store.set_progress(&r.path.clone(), page, count);
                }
            }
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, root: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = &root.ctx().clone();
        let p = ui::palette(self.dark);

        // Translations that came back
        while let Ok(done) = self.net.rx.try_recv() {
            if let Some(card) = self.reader.as_mut().and_then(|r| r.card.as_mut()).filter(|c| c.id == done.id) {
                card.result = Some(done.result);
            }
        }
        // Dropped files
        let dropped: Vec<String> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_string_lossy().into_owned())
                .filter(|s| !s.is_empty())
                .collect()
        });
        if let Some(f) = dropped.into_iter().find(|f| {
            let l = f.to_lowercase();
            l.ends_with(".pdf") || l.ends_with(".epub")
        }) {
            self.open(&f);
        }

        // Navigation
        egui::Panel::left("nav")
            .resizable(false)
            .exact_size(170.0)
            .frame(egui::Frame::new().fill(p.surface).inner_margin(12.0).stroke(Stroke::new(1.0, p.border)))
            .show(root, |ui| {
                ui.add_space(4.0);
                ui.label(RichText::new("LinguaReader").size(18.0).family(egui::FontFamily::Name("serif".into())).strong());
                ui.add_space(16.0);
                let due = self.store.due_keys().len();
                for (page, label) in [
                    (Page::Library, "Library".to_string()),
                    (Page::Reader, "Reader".to_string()),
                    (Page::Words, "Words".to_string()),
                    (Page::Review, if due > 0 { format!("Review  ·  {due}") } else { "Review".to_string() }),
                    (Page::Settings, "Settings".to_string()),
                ] {
                    let enabled = page != Page::Reader || self.reader.is_some();
                    let r = ui.add_enabled(
                        enabled,
                        egui::Button::selectable(self.page == page, RichText::new(label).size(14.5)).min_size(egui::vec2(146.0, 30.0)),
                    );
                    if r.clicked() {
                        self.page = page;
                    }
                }
                ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                    let t = if self.dark { "☀ Light mode" } else { "☾ Dark mode" };
                    if ui.add(egui::Button::new(RichText::new(t).color(p.text2)).frame(false)).clicked() {
                        self.dark = !self.dark;
                    }
                });
            });

        if let Some(e) = self.error.clone() {
            egui::Panel::top("error")
                .frame(egui::Frame::new().fill(p.danger.gamma_multiply(0.15)).inner_margin(8.0))
                .show(root, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(e).color(p.danger));
                        if ui.small_button("✕").clicked() {
                            self.error = None;
                        }
                    });
                });
        }

        let mut changed = false;
        match self.page {
            Page::Reader if self.reader.is_some() => {
                let sample = self.reader.as_ref().map(|r| r.sample_text()).unwrap_or_default();
                self.ensure_cjk(ctx, &sample);
                let mut target = self.target.clone();
                let action = {
                    let r = self.reader.as_mut().unwrap();
                    r.ui(
                        root,
                        &p,
                        &self.hl,
                        self.version,
                        &self.lists,
                        &self.levels,
                        &self.store,
                        &mut target,
                        &mut self.next_id,
                    )
                };
                if target != self.target {
                    self.target = target;
                    self.store.set_setting("native_target_lang", &self.target);
                }
                self.handle(action);
            }
            Page::Library | Page::Reader => {
                let mut action = pages::LibAction::None;
                egui::CentralPanel::default()
                    .frame(egui::Frame::new().fill(p.bg).inner_margin(24.0))
                    .show(root, |ui| {
                        action = pages::library(ui, &p, &self.books, &self.store, &mut changed);
                    });
                match action {
                    pages::LibAction::Open(path) => self.open(&path),
                    pages::LibAction::Pick => self.pick_file(),
                    pages::LibAction::None => {}
                }
            }
            Page::Words => {
                egui::CentralPanel::default()
                    .frame(egui::Frame::new().fill(p.bg).inner_margin(24.0))
                    .show(root, |ui| {
                        pages::words(ui, &p, &mut self.words, &self.lists, &self.store, self.version, &mut changed);
                    });
                if self.words.words.iter().any(|w| ui::has_cjk(&w.word)) {
                    let s: String = self.words.words.iter().take(50).map(|w| w.word.as_str()).collect();
                    self.ensure_cjk(ctx, &s);
                }
            }
            Page::Review => {
                egui::CentralPanel::default()
                    .frame(egui::Frame::new().fill(p.bg).inner_margin(24.0))
                    .show(root, |ui| {
                        pages::review(ui, &p, &mut self.review, &self.lists, &self.store, &mut changed);
                    });
                if let Some(w) = self.review.queue.first() {
                    let s = w.word.clone();
                    self.ensure_cjk(ctx, &s);
                }
            }
            Page::Settings => {
                let mut dark = self.dark;
                let mut target = self.target.clone();
                egui::CentralPanel::default()
                    .frame(egui::Frame::new().fill(p.bg).inner_margin(24.0))
                    .show(root, |ui| {
                        pages::settings(ui, &p, &mut self.settings, &self.store, &mut dark, &mut target);
                    });
                self.dark = dark;
                if target != self.target {
                    self.target = target;
                    self.store.set_setting("native_target_lang", &self.target);
                }
            }
        }
        if changed {
            self.reload();
        }
        // Theme
        let want_dark = self.dark;
        if self.applied_dark != want_dark {
            self.applied_dark = want_dark;
            ui::apply_theme(ctx, want_dark);
            self.store.set_setting("theme", if want_dark { "dark" } else { "light" });
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        tts::shutdown(&tauri::AppHandle);
        if let Some(r) = &self.reader {
            self.store.set_setting("native_zoom", &format!("{:.2}", r.zoom()));
        }
    }
}

fn main() -> eframe::Result<()> {
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../../src-tauri/icons/128x128.png")).ok();
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("LinguaReader")
        .with_inner_size([1200.0, 800.0])
        .with_min_inner_size([760.0, 520.0])
        .with_drag_and_drop(true);
    if let Some(i) = icon {
        viewport = viewport.with_icon(i);
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "LinguaReader",
        options,
        Box::new(|cc| match App::new(cc) {
            Ok(app) => Ok(Box::new(app) as Box<dyn eframe::App>),
            Err(e) => Err(e.into()),
        }),
    )
}
