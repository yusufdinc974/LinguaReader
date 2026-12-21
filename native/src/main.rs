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
#[path = "../../src-tauri/src/commands.rs"]
pub mod commands;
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
    pub grants: std::sync::Mutex<std::collections::HashSet<String>>,
}

mod bg;
mod epub;
mod i18n;
mod images;
mod io;
mod lang;
mod library;
mod ocrtext;
mod pdf;
mod reader;
mod review;
mod settings;
mod speech;
mod srs;
mod store;
mod text;
mod ui;
mod update;
mod widgets;
mod words;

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
}

struct App {
    store: Store,
    page: Page,
    dark: bool,
    ui_lang: String,
    target: String,
    books: Vec<Book>,
    lists: Vec<WordList>,
    levels: HashMap<String, i64>,
    due: usize,
    /// Bumped whenever saved words change, so pages and highlights reload.
    version: u64,
    reader: Option<Reader>,
    reader_error: Option<String>,
    zoom: f32,
    library: library::LibraryState,
    words: words::WordsState,
    review: Option<review::Review>,
    settings: settings::SettingsState,
    fonts: egui::FontDefinitions,
    cjk: bool,
    applied_dark: bool,
    drop_error: Option<String>,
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
        grants: Default::default(),
    });
    tauri::set_version(env!("CARGO_PKG_VERSION"));
    // Background timers run on the shared async runtime
    let _guard = tauri::async_runtime::runtime().enter();
    ocr::service::start_idle_timer(tauri::AppHandle);
    tts::start_idle_timer(tauri::AppHandle);
    Ok(state)
}

const OPENABLE: [&str; 11] = ["pdf", "epub", "cbz", "zip", "png", "jpg", "jpeg", "webp", "gif", "bmp", "avif"];

fn openable(path: &str) -> bool {
    std::path::Path::new(path).extension().map(|e| OPENABLE.contains(&e.to_string_lossy().to_lowercase().as_str())).unwrap_or(false)
}

impl App {
    fn new(cc: &eframe::CreationContext) -> Result<Self, String> {
        let app_state = init_state()?;
        bg::init(cc.egui_ctx.clone());
        let ctx2 = cc.egui_ctx.clone();
        tauri::on_event(move |name, value| {
            events().lock().unwrap().push((name.to_string(), value));
            ctx2.request_repaint();
        });
        let store = Store::new(app_state);
        let ui_lang = store.setting("native_ui_lang").unwrap_or_else(|| "system".into());
        i18n::set(&ui_lang);
        let dark = store.setting("theme").as_deref() != Some("light");
        let target = store.setting("native_target_lang").unwrap_or_else(|| "tr".into());
        let zoom = store.setting("native_zoom").and_then(|z| z.parse().ok()).unwrap_or(1.4);
        let mut fonts = ui::base_fonts();
        let cjk = i18n::locale() == "zh-CN" && ui::add_cjk_fonts(&mut fonts);
        cc.egui_ctx.set_fonts(fonts.clone());
        ui::apply_theme(&cc.egui_ctx, dark);
        speech::warm_up();
        update::check_later();
        let mut app = Self {
            words: words::WordsState::new(&store),
            store,
            page: Page::Library,
            dark,
            ui_lang,
            target,
            books: vec![],
            lists: vec![],
            levels: HashMap::new(),
            due: 0,
            version: 0,
            reader: None,
            reader_error: None,
            zoom,
            library: Default::default(),
            review: None,
            settings: Default::default(),
            fonts,
            cjk,
            applied_dark: dark,
            drop_error: None,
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
        self.due = self.store.due_keys().len();
        self.version += 1;
    }

    fn open(&mut self, path: &str) {
        let name = ui::file_name(path);
        self.store.add_book(&name, path);
        if let Some(dir) = std::path::Path::new(path).parent() {
            self.store.set_setting("last_open_folder", &dir.to_string_lossy());
        }
        let start = self.store.progress(path);
        match Reader::open(path, start, self.zoom, &self.store) {
            Ok(r) => {
                self.store.set_progress(path, r.page as i64 + 1, r.pages as i64);
                self.reader = Some(r);
                self.reader_error = None;
                self.library.error = None;
            }
            Err(e) => {
                self.reader = None;
                self.reader_error = Some(e);
            }
        }
        self.page = Page::Reader;
        self.books = self.store.books();
    }

    fn pick_file(&mut self) {
        // The same dialog as the other builds
        bg::run("open-dialog", async { bg::val(commands::open_pdf_dialog(bg::app(), bg::state()).await) });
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
                self.page = Page::Library;
                if let Some(r) = &mut self.reader {
                    r.focus = false;
                }
            }
            Action::OpenFile => self.pick_file(),
            Action::Save { word, translation, source_lang, context, list, level } => {
                let list_id = match list {
                    ListChoice::Existing(id) => Ok(id),
                    ListChoice::New(name) => self.store.create_list(&name),
                };
                let book = self.reader.as_ref().map(|r| r.name.clone()).unwrap_or_default();
                let res = list_id.and_then(|id| self.store.save_word(&word, &translation, &source_lang, &self.target, &context, &book, id, level));
                if let Err(e) = res {
                    self.reader_error = Some(format!("{}: {e}", tr!("card.failedShort")));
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

    fn sidebar(&mut self, root: &mut egui::Ui, p: &ui::Palette) {
        egui::Panel::left("nav")
            .resizable(false)
            .exact_size(76.0)
            .frame(egui::Frame::new().fill(p.surface).inner_margin(egui::Margin::symmetric(6, 12)).stroke(Stroke::new(1.0, p.border)))
            .show(root, |ui| {
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new("L").size(22.0).family(egui::FontFamily::Name("serif".into())).strong().color(p.accent)).on_hover_text("LinguaReader");
                    ui.add_space(14.0);
                    for (page, icon, key) in [(Page::Library, "📚", "nav.library"), (Page::Reader, "📖", "nav.reader"), (Page::Words, "📑", "nav.words")] {
                        let active = self.page == page || (page == Page::Words && self.page == Page::Review);
                        let (rect, r) = ui.allocate_exact_size(egui::vec2(64.0, 52.0), egui::Sense::click());
                        if active || r.hovered() {
                            ui.painter().rect_filled(rect.shrink(2.0), 8.0, if active { p.surface2 } else { p.surface2.gamma_multiply(0.5) });
                        }
                        let c = if active { p.text } else { p.text3 };
                        ui.painter().text(rect.center() - egui::vec2(0.0, 8.0), egui::Align2::CENTER_CENTER, icon, egui::FontId::proportional(18.0), c);
                        ui.painter().text(rect.center() + egui::vec2(0.0, 13.0), egui::Align2::CENTER_CENTER, tr!(key), egui::FontId::proportional(10.5), c);
                        if page == Page::Words && self.due > 0 {
                            ui.painter().circle_filled(rect.center() + egui::vec2(10.0, -16.0), 4.0, p.accent);
                        }
                        if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                            self.page = page;
                        }
                    }
                    ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
                        if ui.add(egui::Button::new(RichText::new("⚙").size(19.0).color(p.text3)).frame(false)).on_hover_text(tr!("nav.settings")).clicked() {
                            if self.settings.open {
                                self.settings.close();
                            } else {
                                self.settings.open = true;
                            }
                        }
                    });
                });
            });
    }
}

impl eframe::App for App {
    fn ui(&mut self, root: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = &root.ctx().clone();
        let p = ui::palette(self.dark);

        // Events from the shared modules
        let evs: Vec<(String, serde_json::Value)> = std::mem::take(&mut *events().lock().unwrap());
        for (name, v) in evs {
            if name == "data-updated" {
                self.reload();
            }
            self.settings.on_event(&name, &v);
            if let Some(r) = &mut self.reader {
                r.on_event(&name, &v);
            }
        }
        // A file chosen in the open dialog
        if let Some(Ok(v)) = bg::take("open-dialog") {
            if let Some(path) = v["path"].as_str() {
                let path = path.to_string();
                self.open(&path);
            }
        }
        // Settings asked for from elsewhere (speak hint, dictionary link)
        if let Some(section) = widgets::OPEN_SETTINGS.lock().unwrap().take() {
            self.settings.open = true;
            self.settings.scroll_to = Some(section);
        }
        // Dropped files
        let (hovering, dropped): (bool, Vec<String>) = ctx.input(|i| {
            (!i.raw.hovered_files.is_empty(), i.raw.dropped_files.iter().map(|f| f.path().to_string_lossy().into_owned()).filter(|s| !s.is_empty()).collect())
        });
        if let Some(f) = dropped.first() {
            if openable(f) && std::path::Path::new(f).is_file() {
                self.drop_error = None;
                let f = f.clone();
                self.open(&f);
            } else {
                self.drop_error = Some(tr!("library.dropUnsupported", name = ui::file_name(f)));
            }
        }

        let focus = self.page == Page::Reader && self.reader.as_ref().is_some_and(|r| r.focus);
        if !focus {
            self.sidebar(root, &p);
        }

        if self.settings.open {
            let mut dark = self.dark;
            let mut ui_lang = self.ui_lang.clone();
            let mut out = settings::Out::None;
            egui::Panel::right("settings")
                .resizable(false)
                .exact_size(440.0)
                .frame(egui::Frame::new().fill(p.surface).inner_margin(18.0).stroke(Stroke::new(1.0, p.border)))
                .show(root, |ui| {
                    // Claim the whole width, or the panel only reserves what its widgets used.
                    ui.set_min_width(ui.available_width());
                    out = settings::panel(ui, &p, &mut self.settings, &self.store, &mut dark, &mut ui_lang);
                });
            self.dark = dark;
            if ui_lang != self.ui_lang {
                self.ui_lang = ui_lang;
                self.store.set_setting("native_ui_lang", &self.ui_lang);
                i18n::set(&self.ui_lang);
                if i18n::locale() == "zh-CN" {
                    self.ensure_cjk(ctx, "中");
                }
            }
            if let settings::Out::OpenIo = out {
                self.settings.close();
                self.page = Page::Words;
                self.words.io = Some(io::IoDialog::new(&self.lists, self.words.selected));
            }
            if ctx.input(|i| i.key_pressed(egui::Key::Escape)) && !ctx.memory(|m| m.focused().is_some()) {
                self.settings.close();
            }
        }

        for e in [self.drop_error.clone(), self.reader_error.clone().filter(|_| self.page != Page::Reader)].into_iter().flatten() {
            let mut close = false;
            egui::Panel::top(egui::Id::new(("error", e.len())))
                .frame(egui::Frame::new().fill(p.danger.gamma_multiply(0.15)).inner_margin(8.0))
                .show(root, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&e).color(p.danger));
                        if ui.small_button("✖").clicked() {
                            close = true;
                        }
                    });
                });
            if close {
                self.drop_error = None;
                self.reader_error = None;
            }
        }

        match self.page {
            Page::Reader if self.reader.is_some() => {
                let sample = self.reader.as_ref().map(|r| r.sample_text()).unwrap_or_default();
                self.ensure_cjk(ctx, &sample);
                let mut target = self.target.clone();
                let action = {
                    let r = self.reader.as_mut().unwrap();
                    r.ui(root, &p, self.version, &self.lists, &self.levels, &self.store, &mut target)
                };
                if target != self.target {
                    self.target = target;
                    self.store.set_setting("native_target_lang", &self.target);
                }
                if let Some(r) = &self.reader {
                    if (r.zoom() - self.zoom).abs() > 0.001 {
                        self.zoom = r.zoom();
                        self.store.set_setting("native_zoom", &format!("{:.2}", self.zoom));
                    }
                }
                self.handle(action);
            }
            Page::Reader => {
                egui::CentralPanel::default().frame(egui::Frame::new().fill(p.bg).inner_margin(24.0)).show(root, |ui| {
                    ui.add_space(80.0);
                    ui.vertical_centered(|ui| {
                        ui.label(RichText::new(self.reader_error.clone().unwrap_or_else(|| tr!("reader.noDoc"))).size(18.0).strong());
                        ui.label(RichText::new(tr!("reader.noDocBody")).color(p.text2));
                        ui.add_space(12.0);
                        if ui::primary(ui, &p, &format!("📂 {}", tr!("library.openFile"))).clicked() {
                            self.pick_file();
                        }
                        if ui.button(tr!("nav.library")).clicked() {
                            self.page = Page::Library;
                        }
                    });
                });
            }
            Page::Library => {
                let mut action = library::Action::None;
                egui::CentralPanel::default().frame(egui::Frame::new().fill(p.bg).inner_margin(28.0)).show(root, |ui| {
                    action = library::page(ui, &p, &mut self.library, &self.books, &self.store, self.due);
                });
                if self.books.iter().any(|b| ui::has_cjk(&b.name)) {
                    let s: String = self.books.iter().map(|b| b.name.as_str()).collect();
                    self.ensure_cjk(ctx, &s);
                }
                match action {
                    library::Action::Open(path) => {
                        if self.reader.as_ref().is_some_and(|r| r.path == path) {
                            self.page = Page::Reader;
                        } else {
                            self.open(&path);
                        }
                    }
                    library::Action::Pick => self.pick_file(),
                    library::Action::Review => {
                        self.page = Page::Words;
                        self.words.start_review_all(&self.store);
                    }
                    library::Action::Changed => self.reload(),
                    library::Action::None => {}
                }
            }
            Page::Words => {
                let a = words::page(root, &p, &mut self.words, &self.lists, &self.store, self.version);
                let s: String = self.lists.iter().map(|l| l.name.as_str()).collect();
                self.ensure_cjk(ctx, &s);
                match a {
                    words::Action::Review(cfg) => {
                        self.review = Some(review::Review::new(&self.store, cfg));
                        self.page = Page::Review;
                    }
                    words::Action::GoReader => self.page = Page::Reader,
                    words::Action::Changed => self.reload(),
                    words::Action::None => {}
                }
            }
            Page::Review => {
                let mut out = review::Out::None;
                egui::CentralPanel::default().frame(egui::Frame::new().fill(p.bg).inner_margin(24.0)).show(root, |ui| {
                    if let Some(r) = &mut self.review {
                        out = r.ui(ui, &p, &self.store);
                    }
                });
                match out {
                    review::Out::Exit => {
                        self.review = None;
                        self.page = Page::Words;
                        self.reload();
                    }
                    review::Out::Changed => self.reload(),
                    review::Out::None => {}
                }
            }
        }

        // Drop overlay
        if hovering {
            egui::Area::new(egui::Id::new("drop")).fixed_pos(ctx.content_rect().min).order(egui::Order::Foreground).show(ctx, |ui| {
                let r = ctx.content_rect();
                ui.painter().rect_filled(r, 0.0, p.bg.gamma_multiply(0.85));
                ui.painter().rect_stroke(r.shrink(16.0), 12.0, Stroke::new(2.0, p.accent), egui::StrokeKind::Inside);
                ui.painter().text(r.center() - egui::vec2(0.0, 12.0), egui::Align2::CENTER_CENTER, tr!("library.dropTitle"), egui::FontId::proportional(22.0), p.text);
                ui.painter().text(r.center() + egui::vec2(0.0, 16.0), egui::Align2::CENTER_CENTER, tr!("library.dropHint"), egui::FontId::proportional(14.0), p.text2);
            });
        }
        update::notice(ctx, &p);

        // Theme
        if self.applied_dark != self.dark {
            self.applied_dark = self.dark;
            ui::apply_theme(ctx, self.dark);
            self.store.set_setting("theme", if self.dark { "dark" } else { "light" });
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        speech::stop();
        tts::shutdown(&tauri::AppHandle);
        if self.settings.open {
            self.settings.close();
        }
        if let Some(r) = &self.reader {
            self.store.set_setting("native_zoom", &format!("{:.2}", r.zoom()));
        }
    }
}

fn main() -> eframe::Result<()> {
    // The shared TTS module runs its worker as this program with --tts-worker
    if std::env::args().nth(1).as_deref() == Some("--tts-worker") {
        tts::worker::main();
        return Ok(());
    }
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../../src-tauri/icons/128x128.png")).ok();
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("LinguaReader")
        .with_inner_size([1200.0, 800.0])
        .with_min_inner_size([760.0, 520.0])
        .with_drag_and_drop(true);
    if let Some(i) = icon {
        viewport = viewport.with_icon(i);
    }
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    eframe::run_native(
        "LinguaReader",
        options,
        Box::new(|cc| match App::new(cc) {
            Ok(app) => Ok(Box::new(app) as Box<dyn eframe::App>),
            Err(e) => Err(e.into()),
        }),
    )
}
