// The reader (src/pages/Reader.tsx): PDF pages rendered by PDFium, comics and
// pictures, and EPUB chapters laid out as text. Pages without a text layer are
// read by text recognition (the shared OCR module). Tap a word or drag across a
// phrase to translate it, then save it to a list.

use crate::epub::{self, Block, Kind};
use crate::images::Images;
use crate::pdf::{PageText, Pdf};
use crate::store::{Store, WordList};
use crate::text::{self, Highlighter, Range};
use crate::translation::TranslationResult;
use crate::ui::{self, Palette};
use crate::{bg, i18n, lang, tr, widgets};
use eframe::egui::{self, pos2, vec2, Color32, FontFamily, FontId, Pos2, Rect, RichText, Sense, Stroke, TextureHandle, TextureOptions};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;

pub enum Doc {
    Pdf(Pdf),
    Epub(epub::Book),
    Images(Images),
}

/// What the reader asks the app to do after a frame.
pub enum Action {
    None,
    Library,
    OpenFile,
    Save {
        word: String,
        translation: String,
        source_lang: String,
        context: String,
        list: ListChoice,
        level: i64,
    },
    Remove(i64),
    Progress(i64, i64),
}

pub enum ListChoice {
    Existing(i64),
    New(String),
}

#[derive(Clone, Copy, PartialEq)]
pub enum OcrMode {
    Auto,
    Always,
    Off,
}

const SCRIPTS: [&str; 9] = ["v6", "cyrillic", "korean", "arabic", "greek", "thai", "devanagari", "tamil", "telugu"];
/// A PDF page with fewer characters than this is treated as a scan.
const SCANNED_PAGE_CHARS: usize = 25;
const ZOOM_MIN: f32 = 0.5;
const ZOOM_MAX: f32 = 3.0;
const ZOOM_STEP: f32 = 0.2;

// ---------------------------------------------------------------- installed dictionaries

static DICTS: Mutex<Option<Vec<String>>> = Mutex::new(None);

fn installed_dictionaries() -> Vec<String> {
    DICTS.lock().unwrap().get_or_insert_with(crate::dictionary::dict_status).clone()
}

/// Settings changed the dictionaries.
pub fn forget_dictionaries() {
    *DICTS.lock().unwrap() = None;
}

// ---------------------------------------------------------------- the word card

enum DictState {
    Missing(Option<String>),
    NotFound(String),
    Found(Vec<Value>),
}

pub struct Card {
    pub id: u64,
    pub text: String,
    pub context: String,
    pub result: Option<Result<TranslationResult, String>>,
    /// The selection on screen: the card goes under it, or above
    anchor: Rect,
    level: i64,
    saved_id: Option<i64>,
    saved_as: Option<(String, i64)>,
    new_list: String,
    menu: bool,
    dict: Option<DictState>,
    dict_more: bool,
}

// ---------------------------------------------------------------- pages

#[derive(PartialEq)]
enum Ocr {
    /// Not needed, or not looked at yet
    Idle,
    Running,
    Missing,
    Failed(String),
    Done,
}

/// A page shown as a picture (PDF page, comic page), with its text.
struct Visual {
    tex: Option<(u32, TextureHandle)>,
    /// The PDF's own text
    native: Option<PageText>,
    text: Option<PageText>,
    ranges: Vec<Range>,
    hl: u64,
    ocr: Ocr,
}

struct Chapter {
    index: usize,
    images: Vec<Option<TextureHandle>>,
    blocks: Vec<Block>,
    chars: Vec<Vec<char>>,
    ranges: Vec<Vec<Range>>,
    hl: u64,
}

pub struct Reader {
    pub path: String,
    pub name: String,
    pub doc: Doc,
    pub page: usize,
    pub pages: usize,
    zoom: f32,
    spread: bool,
    continuous: bool,
    pub focus: bool,
    visuals: HashMap<usize, Visual>,
    chapter: Option<Chapter>,
    /// (page or block, anchor char, current char)
    sel: Option<(usize, usize, usize)>,
    pub card: Option<Card>,
    next_id: u64,
    // highlights
    hl: Highlighter,
    hl_version: u64,
    seen_version: u64,
    shown_lists: Vec<i64>,
    colors: Vec<(String, String)>,
    forms: HashMap<String, String>,
    // OCR
    ocr_mode: OcrMode,
    hash: Option<String>,
    doc_script: Value,
    ocr_progress: Option<(f64, f64)>,
    ocr_error: Option<String>,
    // view
    scroll_top: bool,
    scroll_to_page: Option<usize>,
    page_input: String,
    fit: bool,
}

fn setting(store: &Store, k: &str) -> Option<String> {
    store.setting(k).filter(|s| !s.is_empty())
}

impl Reader {
    pub fn open(path: &str, start_page: i64, zoom: f32, store: &Store) -> Result<Self, String> {
        let p = Path::new(path);
        let ext = p.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
        let head = {
            use std::io::Read;
            let mut b = [0u8; 1024];
            let n = std::fs::File::open(p).and_then(|mut f| f.read(&mut b)).map_err(|_| tr!("reader.openFailed"))?;
            b[..n].to_vec()
        };
        let is_zip = head.starts_with(b"PK\x03\x04");
        let is_epub = is_zip && (String::from_utf8_lossy(&head[30.min(head.len())..128.min(head.len())]).contains("application/epub+zip") || ext == "epub");
        let doc = if head.windows(4).any(|w| w == b"%PDF") {
            Doc::Pdf(Pdf::open(p)?)
        } else if is_epub {
            Doc::Epub(epub::Book::open(p)?)
        } else if is_zip || crate::images::is_image(path) {
            Doc::Images(Images::open(path)?)
        } else {
            Doc::Pdf(Pdf::open(p)?)
        };
        let pages = match &doc {
            Doc::Pdf(d) => d.pages,
            Doc::Epub(b) => b.chapters.len(),
            Doc::Images(i) => i.len(),
        };
        if pages == 0 {
            return Err(tr!("reader.openFailed"));
        }
        let page = (start_page.max(1) as usize - 1).min(pages - 1);
        let shown_lists: Vec<i64> = setting(store, "native_hl_lists").and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        let ocr_mode = match setting(store, "native_ocr_mode").as_deref() {
            Some("always") => OcrMode::Always,
            Some("off") => OcrMode::Off,
            _ => OcrMode::Auto,
        };
        let is_images = matches!(doc, Doc::Images(_));
        let mut r = Self {
            path: path.to_string(),
            name: ui::file_name(path),
            doc,
            page,
            pages,
            zoom: zoom.clamp(ZOOM_MIN, ZOOM_MAX),
            spread: setting(store, "native_spread").as_deref() == Some("1"),
            continuous: is_images && setting(store, &format!("native_continuous:{path}")).as_deref() == Some("1"),
            focus: false,
            visuals: HashMap::new(),
            chapter: None,
            sel: None,
            card: None,
            next_id: 0,
            hl: Highlighter::new(&[]),
            hl_version: 1,
            seen_version: u64::MAX,
            shown_lists,
            colors: vec![],
            forms: HashMap::new(),
            ocr_mode,
            hash: None,
            doc_script: Value::Null,
            ocr_progress: None,
            ocr_error: None,
            scroll_top: true,
            scroll_to_page: Some(page),
            page_input: (page + 1).to_string(),
            fit: false,
        };
        // Old OCR results from a book read before
        for i in 0..8 {
            let _ = bg::take(&format!("ocr:{i}"));
        }
        if is_images && r.continuous {
            r.scroll_to_page = Some(page);
        }
        Ok(r)
    }

    pub fn zoom(&self) -> f32 {
        self.zoom
    }

    pub fn is_epub(&self) -> bool {
        matches!(self.doc, Doc::Epub(_))
    }

    pub fn language(&self) -> String {
        match &self.doc {
            Doc::Epub(b) => b.language.clone(),
            _ => String::new(),
        }
    }

    /// Text on screen (to know whether CJK fonts are needed).
    pub fn sample_text(&self) -> String {
        let mut s: String = self.visuals.values().filter_map(|v| v.text.as_ref()).flat_map(|t| t.chars.iter().take(2000)).collect();
        if let Some(c) = &self.chapter {
            s.extend(c.blocks.iter().take(40).flat_map(|b| b.text.chars()));
        }
        if let Some(c) = &self.card {
            s.push_str(&c.text);
        }
        s
    }

    /// Events from background work: the OCR download.
    pub fn on_event(&mut self, name: &str, v: &Value) {
        if name == "ocr-progress" {
            self.ocr_progress = Some((v["got"].as_f64().unwrap_or(0.0), v["total"].as_f64().unwrap_or(0.0)));
        }
    }

    fn step(&self) -> usize {
        if self.spread && !self.continuous && !self.is_epub() {
            2
        } else {
            1
        }
    }

    fn go(&mut self, page: isize) -> Action {
        let next = page.clamp(0, self.pages as isize - 1) as usize;
        if next == self.page {
            return Action::None;
        }
        self.page = next;
        self.page_input = (next + 1).to_string();
        self.card = None;
        self.sel = None;
        if self.continuous {
            self.scroll_to_page = Some(next);
        } else {
            self.scroll_top = true;
            // Only the pages on screen are kept in memory
            self.visuals.clear();
            self.chapter = None;
        }
        Action::Progress(next as i64 + 1, self.pages as i64)
    }

    // ---------- highlights ----------

    /// Rebuilds the highlighter when saved words or the list filter change.
    fn refresh_highlights(&mut self, store: &Store, version: u64) {
        if let Some(Ok(v)) = bg::take("forms") {
            let pairs: Vec<(String, String)> = serde_json::from_value(v).unwrap_or_default();
            let known: std::collections::HashSet<&str> = self.colors.iter().map(|c| c.0.as_str()).collect();
            let mut forms = HashMap::new();
            for (f, base) in pairs {
                if !known.contains(f.as_str()) {
                    forms.entry(f).or_insert(base);
                }
            }
            self.forms = forms;
            self.rebuild_hl();
        }
        if self.seen_version == version {
            return;
        }
        self.seen_version = version;
        self.colors = store.word_colors(&self.shown_lists);
        self.rebuild_hl();
        // Other forms of the saved words, from the offline dictionaries
        let have = installed_dictionaries();
        if have.is_empty() {
            self.forms.clear();
            return;
        }
        let learn = lang::learn_lang();
        let shown: std::collections::HashSet<String> = self.colors.iter().map(|c| c.0.clone()).collect();
        let mut ask = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for (key, l) in store.word_langs() {
            if !shown.contains(&key) {
                continue;
            }
            let fam = lang::family(&l).or(lang::family(&learn)).map(|f| f.to_lowercase());
            let langs: Vec<String> = match fam.as_deref() {
                Some("zh") | Some("ja") if key.chars().all(lang::is_han) => vec!["ja".into(), "zh".into()],
                Some(f) => vec![f.to_string()],
                None => vec![],
            };
            for l in langs {
                if have.contains(&l) && seen.insert(format!("{l}:{key}")) {
                    ask.push(json!({ "key": key, "lang": l }));
                }
            }
        }
        if !ask.is_empty() {
            bg::run_blocking("forms", move || bg::val::<_, String>(Ok(crate::dictionary::dict_forms(bg::state(), ask))));
        }
    }

    fn rebuild_hl(&mut self) {
        let color: HashMap<&str, &str> = self.colors.iter().map(|(w, c)| (w.as_str(), c.as_str())).collect();
        let mut all = self.colors.clone();
        for (f, base) in &self.forms {
            if let Some(c) = color.get(base.as_str()) {
                all.push((f.clone(), c.to_string()));
            }
        }
        self.hl = Highlighter::new(&all);
        self.hl_version += 1;
    }

    fn set_shown_lists(&mut self, store: &Store, ids: Vec<i64>) {
        self.shown_lists = ids;
        store.set_setting("native_hl_lists", &serde_json::to_string(&self.shown_lists).unwrap_or_default());
        self.seen_version = u64::MAX;
    }

    // ---------- pages ----------

    fn page_size(&mut self, i: usize) -> (f32, f32) {
        match &mut self.doc {
            Doc::Pdf(p) => p.size(i),
            Doc::Images(im) => im.size(i),
            Doc::Epub(_) => (600.0, 800.0),
        }
    }

    fn ocr_available() -> bool {
        crate::ocr::service::ocr_available(bg::app())
    }

    /// Makes sure page `i` has its picture at `px` wide and its text.
    fn ensure_visual(&mut self, ctx: &egui::Context, i: usize, px: u32, zooming: bool) {
        let mut need_hash = false;
        let v = self.visuals.entry(i).or_insert_with(|| Visual { tex: None, native: None, text: None, ranges: vec![], hl: 0, ocr: Ocr::Idle });
        // Picture: re-rendered when the size changes, but not in the middle of a zoom gesture
        let fresh = v.tex.as_ref().is_some_and(|(w, _)| (*w as i64 - px as i64).abs() <= 1);
        if !fresh && (v.tex.is_none() || !zooming) {
            let img = match &mut self.doc {
                Doc::Pdf(pdf) => pdf.render(i, px),
                Doc::Images(im) => im
                    .decode(i, px.max(64))
                    .map(|r| egui::ColorImage::from_rgba_unmultiplied([r.width() as usize, r.height() as usize], r.as_raw())),
                Doc::Epub(_) => None,
            };
            if let Some(img) = img {
                v.tex = Some((px, ctx.load_texture(format!("page-{i}"), img, TextureOptions::LINEAR)));
            }
        } else if !fresh {
            ctx.request_repaint_after(std::time::Duration::from_millis(120));
        }
        // Text
        if v.native.is_none() {
            if let Doc::Pdf(pdf) = &self.doc {
                v.native = Some(pdf.text(i));
            }
        }
        let native_chars = v.native.as_ref().map(|t| t.chars.iter().filter(|c| !c.is_whitespace()).count()).unwrap_or(0);
        let wants_ocr = match (&self.doc, self.ocr_mode) {
            (_, OcrMode::Off) => false,
            (Doc::Images(_), _) => true,
            (Doc::Pdf(_), OcrMode::Always) => true,
            (Doc::Pdf(_), OcrMode::Auto) => native_chars < SCANNED_PAGE_CHARS,
            _ => false,
        };
        if !wants_ocr {
            if v.text.is_none() {
                v.text = v.native.take().or(Some(PageText { chars: vec![], boxes: vec![] }));
                v.hl = 0;
            }
        } else if v.ocr == Ocr::Idle && v.text.is_none() {
            if !Self::ocr_available() {
                v.ocr = Ocr::Missing;
                v.text = v.native.clone();
            } else if let Some(hash) = self.hash.clone() {
                // Cached, or queued: one page is read at a time
                let chosen = self.doc_script["chosen"] == true;
                let script = if chosen { self.doc_script["script"].as_str().unwrap_or("auto").to_string() } else { "auto".to_string() };
                if let Some(page) = crate::ocr::service::ocr_cached(bg::state(), hash.clone(), i as i64 + 1, script.clone()) {
                    v.text = Some(crate::ocrtext::page_text(&page));
                    v.ocr = Ocr::Done;
                    v.hl = 0;
                } else if !bg::busy_prefix("ocr:") {
                    let pixels = match &mut self.doc {
                        Doc::Pdf(pdf) => {
                            let (w, h) = pdf.size(i);
                            // OCR reads best with text about 30–60 px tall: pages near 1800 px wide
                            let mut scale = (1800.0 / w).min(4.0);
                            if w * h * scale * scale > 40e6 {
                                scale = (40e6 / (w * h)).sqrt();
                            }
                            pdf.render_rgba(i, (w * scale) as u32)
                        }
                        Doc::Images(im) => im.decode(i, 2600).map(|r| {
                            let (w, h) = (r.width() as usize, r.height() as usize);
                            (r.into_raw(), w, h)
                        }),
                        Doc::Epub(_) => None,
                    };
                    match pixels {
                        Some((data, w, h)) => {
                            v.ocr = Ocr::Running;
                            let headers = [
                                ("x-hash", hash),
                                ("x-page", (i + 1).to_string()),
                                ("x-script", script),
                                ("x-width", w.to_string()),
                                ("x-height", h.to_string()),
                            ];
                            bg::run(&format!("ocr:{i}"), async move {
                                let req = tauri::ipc::Request::new(&headers, data);
                                bg::val(crate::ocr::service::ocr_recognize(bg::app(), req).await)
                            });
                        }
                        None => v.ocr = Ocr::Failed(tr!("page.ocrFailed")),
                    }
                }
            } else {
                need_hash = true;
            }
        }
        if v.ocr == Ocr::Running {
            if let Some(r) = bg::take(&format!("ocr:{i}")) {
                match r {
                    Ok(page) => {
                        v.text = Some(crate::ocrtext::page_text(&page));
                        v.ocr = Ocr::Done;
                        v.hl = 0;
                    }
                    Err(e) => v.ocr = Ocr::Failed(e),
                }
            }
        }
        if let Some(t) = &v.text {
            if v.hl != self.hl_version {
                v.ranges = self.hl.ranges(&t.chars);
                v.hl = self.hl_version;
            }
        }
        if need_hash {
            self.start_hash();
        }
    }

    /// SHA-256 of the file: names it in the OCR cache even if it's renamed.
    fn start_hash(&mut self) {
        if let Some(Ok(v)) = bg::take("ocr-hash") {
            if v["path"].as_str() == Some(self.path.as_str()) {
                self.hash = v["hash"].as_str().map(String::from);
                if let Some(h) = &self.hash {
                    self.doc_script = crate::ocr::service::ocr_get_doc(bg::state(), h.clone());
                }
                return;
            }
        }
        let path = self.path.clone();
        bg::run_blocking("ocr-hash", move || {
            use sha2::Digest;
            let mut f = std::fs::File::open(&path).map_err(|e| e.to_string())?;
            let mut h = sha2::Sha256::new();
            std::io::copy(&mut f, &mut h).map_err(|e| e.to_string())?;
            let hex: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
            Ok(json!({ "path": path, "hash": hex }))
        });
    }

    fn reset_ocr(&mut self) {
        for v in self.visuals.values_mut() {
            v.text = None;
            v.ocr = Ocr::Idle;
            v.hl = 0;
        }
    }

    fn ensure_chapter(&mut self, ctx: &egui::Context) {
        let Doc::Epub(book) = &mut self.doc else { return };
        if self.chapter.as_ref().map(|c| c.index) != Some(self.page) {
            let blocks = book.chapter(self.page);
            let chars: Vec<Vec<char>> = blocks.iter().map(|b| b.text.chars().collect()).collect();
            let images = blocks
                .iter()
                .enumerate()
                .map(|(i, b)| {
                    if b.kind != Kind::Image {
                        return None;
                    }
                    let img = book.image(&b.text, 1600)?;
                    Some(ctx.load_texture(format!("epub-{}-{i}", self.page), img, TextureOptions::LINEAR))
                })
                .collect();
            self.chapter = Some(Chapter { index: self.page, images, blocks, chars, ranges: vec![], hl: 0 });
        }
        if let Some(c) = &mut self.chapter {
            if c.hl != self.hl_version {
                c.ranges = c.chars.iter().map(|ch| self.hl.ranges(ch)).collect();
                c.hl = self.hl_version;
            }
        }
    }

    /// Text and sentence for a selection on page/block `b`, chars [s, e).
    fn selection_text(&self, b: usize, s: usize, e: usize) -> Option<(String, String)> {
        let chars = match &self.doc {
            Doc::Epub(_) => self.chapter.as_ref()?.chars.get(b)?,
            _ => &self.visuals.get(&b)?.text.as_ref()?.chars,
        };
        let e = e.min(chars.len());
        if s >= e {
            return None;
        }
        let raw: String = chars[s..e].iter().collect();
        let t = text::clean_selection(&raw);
        if t.is_empty() || t.chars().count() > 300 {
            return None;
        }
        Some((t, text::sentence_around(chars, s, e)))
    }

    fn open_card(&mut self, text: String, context: String, anchor: Rect, store: &Store, levels: &HashMap<String, i64>, target: &str) {
        self.next_id += 1;
        let id = self.next_id;
        let key = crate::db::word_key(&text);
        let saved_id = store.word_id(&text);
        let saved_as = if saved_id.is_none() { self.forms.get(&key).map(|b| (b.clone(), levels.get(b).copied().unwrap_or(1))) } else { None };
        self.card = Some(Card {
            id,
            level: levels.get(&key).copied().unwrap_or(1),
            saved_id,
            saved_as,
            text: text.clone(),
            context,
            result: None,
            anchor,
            new_list: String::new(),
            menu: false,
            dict: None,
            dict_more: false,
        });
        let target = target.to_string();
        bg::run(&format!("tr:{id}"), async move { bg::val(crate::commands::translate_text(bg::state(), text, Some(target), None).await) });
    }

    // ---------------------------------------------------------------- frame

    #[allow(clippy::too_many_arguments)]
    pub fn ui(&mut self, root: &mut egui::Ui, p: &Palette, version: u64, lists: &[WordList], levels: &HashMap<String, i64>, store: &Store, target: &mut String) -> Action {
        let mut action = Action::None;
        let ctx = &root.ctx().clone();
        self.refresh_highlights(store, version);
        if self.hash.is_none() && bg::take("ocr-hash").is_some() {
            // finished while another book was open: ask again
        }
        if self.hash.is_none() && bg::busy("ocr-hash") {
            // still working
        }
        if let Some(r) = bg::take("ocr-install") {
            self.ocr_progress = None;
            match r {
                Ok(_) => {
                    self.ocr_error = None;
                    self.reset_ocr();
                }
                Err(e) => self.ocr_error = Some(e),
            }
        }
        // Translation that came back
        if let Some(card) = &mut self.card {
            if let Some(r) = bg::take(&format!("tr:{}", card.id)) {
                card.result = Some(r.map(|v| TranslationResult {
                    translated_text: v["translatedText"].as_str().unwrap_or("").to_string(),
                    detected_language: v["detectedLanguage"].as_str().unwrap_or("").to_string(),
                    source: v["source"].as_str().unwrap_or("").to_string(),
                }).map_err(|e| {
                    let e = e.trim_start_matches("Error: ").trim_start_matches("TranslationError: ").trim().to_string();
                    if e.is_empty() {
                        tr!("card.failedShort")
                    } else {
                        e
                    }
                }));
                // The dictionary, once the language is known
                let detected = card.result.as_ref().and_then(|r| r.as_ref().ok()).map(|r| r.detected_language.clone()).unwrap_or_default();
                let book = match &self.doc {
                    Doc::Epub(b) => b.language.clone(),
                    _ => String::new(),
                };
                card.dict = Some(lookup(&card.text, lang::word_lang(&card.text, &card.context, &[&detected, &book])));
            }
        }

        // ---------- toolbar ----------
        if !self.focus || true {
            self.toolbar(root, p, &mut action, lists, store, target);
        }

        // ---------- keys ----------
        let typing = ctx.memory(|m| m.focused().is_some());
        if !typing {
            let visual = !self.is_epub();
            let (left, right, esc, zin, zout) = ctx.input(|i| {
                let cmd = i.modifiers.command;
                (
                    i.key_pressed(egui::Key::ArrowLeft) || (i.key_pressed(egui::Key::PageUp) && visual && !self.continuous),
                    i.key_pressed(egui::Key::ArrowRight) || (i.key_pressed(egui::Key::PageDown) && visual && !self.continuous),
                    i.key_pressed(egui::Key::Escape),
                    cmd && (i.key_pressed(egui::Key::Plus) || i.key_pressed(egui::Key::Equals)),
                    cmd && i.key_pressed(egui::Key::Minus),
                )
            });
            let step = self.step() as isize;
            if left {
                action = self.go(self.page as isize - step);
            }
            if right {
                action = self.go(self.page as isize + step);
            }
            if esc {
                if self.card.is_some() || self.sel.is_some() {
                    self.card = None;
                    self.sel = None;
                } else if self.focus {
                    self.focus = false;
                }
            }
            if zin {
                self.set_zoom(self.zoom + ZOOM_STEP);
            }
            if zout {
                self.set_zoom(self.zoom - ZOOM_STEP);
            }
        }
        let wheel_zoom = ctx.input(|i| if i.modifiers.command { i.zoom_delta() } else { 1.0 });
        if wheel_zoom != 1.0 {
            self.set_zoom(self.zoom * wheel_zoom);
        }

        // ---------- pages ----------
        let mut picked: Option<(usize, usize, usize, Rect)> = None;
        let mut clicked_empty = false;
        egui::CentralPanel::default().frame(egui::Frame::new().fill(p.reader_bg)).show(root, |ui| {
            if self.fit {
                self.fit = false;
                self.fit_width(ui.available_width());
            }
            if self.is_epub() {
                self.ensure_chapter(ctx);
                let mut area = egui::ScrollArea::vertical().auto_shrink([false, false]);
                if self.scroll_top {
                    area = area.vertical_scroll_offset(0.0);
                    self.scroll_top = false;
                }
                area.show(ui, |ui| self.epub_chapter(ui, p, &mut picked, &mut clicked_empty));
            } else if self.continuous {
                if let Some(a) = self.continuous_pages(ui, p, &mut picked, &mut clicked_empty) {
                    action = a;
                }
            } else {
                let mut area = egui::ScrollArea::both().auto_shrink([false, false]);
                if self.scroll_top {
                    area = area.vertical_scroll_offset(0.0).horizontal_scroll_offset(0.0);
                    self.scroll_top = false;
                }
                area.show(ui, |ui| self.spread_pages(ui, p, &mut picked, &mut clicked_empty));
            }
        });

        if let Some((b, s, e, anchor)) = picked {
            if let Some((t, sentence)) = self.selection_text(b, s, e) {
                self.open_card(t, sentence, anchor, store, levels, target);
            }
        } else if clicked_empty {
            self.card = None;
            self.sel = None;
        }

        if let Some(a) = self.card_ui(ctx, p, lists) {
            action = a;
        }
        action
    }

    fn set_zoom(&mut self, z: f32) {
        self.zoom = (z * 100.0).round() / 100.0;
        self.zoom = self.zoom.clamp(ZOOM_MIN, ZOOM_MAX);
    }

    fn fit_width(&mut self, avail: f32) {
        let (w, _) = self.page_size(self.page);
        let n = if self.spread && !self.continuous && !self.is_epub() { 2.0 } else { 1.0 };
        let w = if self.is_epub() { 520.0 } else { w };
        let z = (avail - 48.0 - (n - 1.0) * 16.0) / (w * n);
        self.set_zoom(z);
    }

    fn toolbar(&mut self, root: &mut egui::Ui, p: &Palette, action: &mut Action, lists: &[WordList], store: &Store, target: &mut String) {
        let is_epub = self.is_epub();
        let is_images = matches!(self.doc, Doc::Images(_));
        egui::Panel::top("reader-bar")
            .frame(egui::Frame::new().fill(p.surface).inner_margin(egui::Margin::symmetric(10, 6)).stroke(Stroke::new(1.0, p.border)))
            .show(root, |ui| {
                ui.horizontal(|ui| {
                    if self.focus && ui.button("📚").on_hover_text(tr!("nav.library")).clicked() {
                        *action = Action::Library;
                    }
                    ui.add(egui::Label::new(RichText::new(ui::display_name(&self.name)).strong()).truncate()).on_hover_text(&self.name);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("📂").on_hover_text(tr!("reader.openTitle")).clicked() {
                            *action = Action::OpenFile;
                        }
                        let ft = if self.focus { tr!("reader.exitFocus") } else { tr!("reader.focus") };
                        if ui.selectable_label(self.focus, "⛶").on_hover_text(ft).clicked() {
                            self.focus = !self.focus;
                        }
                        // Translate into
                        let tname = lang::name(target);
                        ui.menu_button(format!("文A {tname}"), |ui| {
                            ui.label(RichText::new(tr!("reader.translateInto")).size(11.5).color(p.text3));
                            egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                                for c in lang::TARGETS {
                                    if ui.selectable_label(target == c, lang::name(c)).clicked() {
                                        *target = c.to_string();
                                        ui.close();
                                    }
                                }
                            });
                        })
                        .response
                        .on_hover_text(tr!("reader.translateInto"));
                        // Highlighted lists
                        let filtered = !self.shown_lists.is_empty();
                        let mut new_shown = None;
                        ui.menu_button(if filtered { "🖊•" } else { "🖊" }, |ui| {
                            ui.label(RichText::new(tr!("reader.highlightFrom")).size(11.5).color(p.text3));
                            if lists.is_empty() {
                                ui.label(RichText::new(tr!("reader.noLists")).color(p.text2));
                            }
                            for l in lists {
                                let mut on = self.shown_lists.is_empty() || self.shown_lists.contains(&l.id);
                                ui.horizontal(|ui| {
                                    if ui.checkbox(&mut on, "").changed() {
                                        // From "all": unticking one shows all the others
                                        let mut ids: Vec<i64> = if self.shown_lists.is_empty() { lists.iter().map(|x| x.id).collect() } else { self.shown_lists.clone() };
                                        if on {
                                            ids.push(l.id);
                                        } else {
                                            ids.retain(|x| *x != l.id);
                                        }
                                        ids.sort();
                                        ids.dedup();
                                        if ids.len() == lists.len() {
                                            ids.clear();
                                        }
                                        new_shown = Some(ids);
                                    }
                                    ui::dot(ui, widgets::hex(&l.color), 4.0);
                                    ui.label(&l.name);
                                });
                            }
                            if filtered && ui.button(tr!("reader.showAllLists")).clicked() {
                                new_shown = Some(vec![]);
                            }
                        })
                        .response
                        .on_hover_text(tr!("reader.highlightedLists"));
                        if let Some(ids) = new_shown {
                            self.set_shown_lists(store, ids);
                        }
                        // Text recognition
                        if !is_epub {
                            let mut changed_mode = None;
                            let mut changed_script: Option<Option<&str>> = None;
                            let label = if self.ocr_mode == OcrMode::Off { "OCR ⊘" } else { "OCR" };
                            let r = ui.menu_button(label, |ui| {
                                ui.label(RichText::new(tr!("reader.ocrMenuTitle")).size(11.5).color(p.text3));
                                for (m, k) in [(OcrMode::Auto, "reader.ocrAuto"), (OcrMode::Always, "reader.ocrAlways"), (OcrMode::Off, "reader.ocrOff")] {
                                    if ui.selectable_label(self.ocr_mode == m, tr!(k)).clicked() {
                                        changed_mode = Some(m);
                                    }
                                }
                                ui.separator();
                                ui.label(RichText::new(tr!("reader.ocrScript")).size(11.5).color(p.text3));
                                let chosen = self.doc_script["chosen"] == true;
                                let detected = self.doc_script["script"].as_str().filter(|_| !chosen).map(|s| format!(" · {}", tr!(&format!("reader.scripts.{s}")))).unwrap_or_default();
                                if ui.selectable_label(!chosen, format!("{}{detected}", tr!("reader.ocrDetect"))).clicked() {
                                    changed_script = Some(None);
                                }
                                for s in SCRIPTS {
                                    let on = chosen && self.doc_script["script"].as_str() == Some(s);
                                    if ui.selectable_label(on, tr!(&format!("reader.scripts.{s}"))).on_hover_text(tr!(&format!("reader.scriptLanguages.{s}"))).clicked() {
                                        changed_script = Some(Some(s));
                                    }
                                }
                            });
                            r.response.on_hover_text(tr!("reader.ocrTitle"));
                            if let Some(m) = changed_mode {
                                self.ocr_mode = m;
                                store.set_setting(
                                    "native_ocr_mode",
                                    match m {
                                        OcrMode::Auto => "auto",
                                        OcrMode::Always => "always",
                                        OcrMode::Off => "off",
                                    },
                                );
                                self.reset_ocr();
                            }
                            if let Some(s) = changed_script {
                                if let Some(h) = self.hash.clone() {
                                    crate::ocr::service::ocr_set_doc_script(bg::state(), h.clone(), s.map(String::from));
                                    self.doc_script = crate::ocr::service::ocr_get_doc(bg::state(), h);
                                    self.reset_ocr();
                                }
                            }
                        }
                        if !is_epub && !self.continuous && ui.selectable_label(self.spread, "▯▯").on_hover_text(tr!("reader.twoPageView")).clicked() {
                            self.spread = !self.spread;
                            self.card = None;
                            self.visuals.clear();
                            store.set_setting("native_spread", if self.spread { "1" } else { "0" });
                        }
                        if let Doc::Epub(book) = &self.doc {
                            if !book.toc.is_empty() {
                                let toc = book.toc.clone();
                                let mut jump = None;
                                ui.menu_button("☰", |ui| {
                                    ui.label(RichText::new(tr!("reader.contents")).size(11.5).color(p.text3));
                                    egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                                        for (t, ch) in &toc {
                                            if ui.selectable_label(*ch == self.page, t).clicked() {
                                                jump = Some(*ch);
                                                ui.close();
                                            }
                                        }
                                    });
                                })
                                .response
                                .on_hover_text(tr!("reader.contents"));
                                if let Some(i) = jump {
                                    *action = self.go(i as isize);
                                }
                            }
                        }
                        if is_images && ui.selectable_label(self.continuous, "⇳").on_hover_text(tr!("reader.continuousTitle")).clicked() {
                            self.continuous = !self.continuous;
                            self.visuals.clear();
                            self.card = None;
                            self.scroll_to_page = Some(self.page);
                            self.scroll_top = true;
                            store.set_setting(&format!("native_continuous:{}", self.path), if self.continuous { "1" } else { "0" });
                        }
                        ui.separator();
                        if ui.add_enabled(self.zoom < ZOOM_MAX, egui::Button::new("+")).on_hover_text(tr!("reader.zoomIn")).clicked() {
                            self.set_zoom(self.zoom + ZOOM_STEP);
                        }
                        if ui.button(format!("{:.0}%", self.zoom * 100.0)).on_hover_text(tr!("reader.fitWidth")).clicked() {
                            self.fit = true;
                        }
                        if ui.add_enabled(self.zoom > ZOOM_MIN, egui::Button::new("−")).on_hover_text(tr!("reader.zoomOut")).clicked() {
                            self.set_zoom(self.zoom - ZOOM_STEP);
                        }
                        ui.separator();
                        let step = self.step() as isize;
                        let (prev, next) = if is_epub { ("reader.prevChapter", "reader.nextChapter") } else { ("reader.prevPage", "reader.nextPage") };
                        if ui.add_enabled(self.page + (step as usize) < self.pages, egui::Button::new("▶")).on_hover_text(tr!(next)).clicked() {
                            *action = self.go(self.page as isize + step);
                        }
                        ui.label(format!("/ {}", self.pages));
                        let r = ui
                            .add(egui::TextEdit::singleline(&mut self.page_input).desired_width(38.0))
                            .on_hover_text(if is_epub { tr!("reader.chapter") } else { tr!("reader.pageNumber") });
                        if r.lost_focus() {
                            if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                                if let Ok(n) = self.page_input.trim().parse::<isize>() {
                                    *action = self.go(n.max(1) - 1);
                                }
                            }
                            self.page_input = (self.page + 1).to_string();
                        }
                        if ui.add_enabled(self.page > 0, egui::Button::new("◀")).on_hover_text(tr!(prev)).clicked() {
                            *action = self.go(self.page as isize - step);
                        }
                    });
                });
            });
    }

    /// One page, or two side by side.
    fn spread_pages(&mut self, ui: &mut egui::Ui, p: &Palette, picked: &mut Option<(usize, usize, usize, Rect)>, clicked_empty: &mut bool) {
        let idx: Vec<usize> = (self.page..(self.page + self.step()).min(self.pages)).collect();
        self.visuals.retain(|k, _| idx.contains(k));
        let sizes: Vec<egui::Vec2> = idx.iter().map(|&i| {
            let (w, h) = self.page_size(i);
            vec2(w * self.zoom, h * self.zoom)
        }).collect();
        let gap = 16.0;
        let total_w: f32 = sizes.iter().map(|s| s.x).sum::<f32>() + gap * (sizes.len() as f32 - 1.0);
        let max_h = sizes.iter().map(|s| s.y).fold(0.0, f32::max);
        ui.add_space(16.0);
        let avail = ui.available_width();
        let (outer, _) = ui.allocate_exact_size(vec2(avail.max(total_w + 32.0), max_h + 16.0), Sense::hover());
        let mut x = outer.center().x - total_w / 2.0;
        for (k, &i) in idx.iter().enumerate() {
            let rect = Rect::from_min_size(pos2(x, outer.min.y), sizes[k]);
            x += sizes[k].x + gap;
            self.visual_page(ui, p, i, rect, picked, clicked_empty);
        }
        ui.add_space(24.0);
    }

    /// Webtoon: every page in one column; only the ones on screen are loaded.
    fn continuous_pages(&mut self, ui: &mut egui::Ui, p: &Palette, picked: &mut Option<(usize, usize, usize, Rect)>, clicked_empty: &mut bool) -> Option<Action> {
        let sizes: Vec<egui::Vec2> = (0..self.pages).map(|i| {
            let (w, h) = self.page_size(i);
            vec2(w * self.zoom, h * self.zoom)
        }).collect();
        let mut tops = Vec::with_capacity(sizes.len());
        let mut y = 0.0;
        for s in &sizes {
            tops.push(y);
            y += s.y;
        }
        let total_h = y;
        let max_w = sizes.iter().map(|s| s.x).fold(0.0, f32::max);
        let mut area = egui::ScrollArea::both().auto_shrink([false, false]);
        if let Some(pg) = self.scroll_to_page.take() {
            area = area.vertical_scroll_offset(tops.get(pg).copied().unwrap_or(0.0));
        }
        let mut action = None;
        area.show_viewport(ui, |ui, viewport| {
            let avail = ui.available_width();
            let (outer, _) = ui.allocate_exact_size(vec2(avail.max(max_w + 32.0), total_h), Sense::hover());
            let margin = viewport.height();
            let visible: Vec<usize> = (0..self.pages).filter(|&i| tops[i] + sizes[i].y >= viewport.min.y - margin && tops[i] <= viewport.max.y + margin).collect();
            self.visuals.retain(|k, _| visible.contains(k));
            for &i in &visible {
                let rect = Rect::from_min_size(pos2(outer.center().x - sizes[i].x / 2.0, outer.min.y + tops[i]), sizes[i]);
                self.visual_page(ui, p, i, rect, picked, clicked_empty);
            }
            // The page at the top of the screen is the current one
            let mid = viewport.min.y + viewport.height() * 0.3;
            let cur = (0..self.pages).rfind(|&i| tops[i] <= mid).unwrap_or(0);
            if cur != self.page {
                self.page = cur;
                self.page_input = (cur + 1).to_string();
                action = Some(Action::Progress(cur as i64 + 1, self.pages as i64));
            }
        });
        action
    }

    fn visual_page(&mut self, ui: &mut egui::Ui, p: &Palette, i: usize, rect: Rect, picked: &mut Option<(usize, usize, usize, Rect)>, clicked_empty: &mut bool) {
        let resp = ui.interact(rect, ui.id().with(("page", i)), Sense::click_and_drag());
        let painter = ui.painter().clone();
        if !ui.is_rect_visible(rect.expand(400.0)) {
            return;
        }
        if !self.continuous {
            painter.rect_filled(rect.translate(vec2(0.0, 2.0)).expand(1.0), 2.0, Color32::from_black_alpha(40));
        }
        painter.rect_filled(rect, 0.0, Color32::WHITE);
        let ctx = ui.ctx().clone();
        let px = (rect.width() * ctx.pixels_per_point()).round() as u32;
        let zooming = ctx.input(|i| i.pointer.any_down() || i.zoom_delta() != 1.0);
        self.ensure_visual(&ctx, i, px, zooming);
        let Some(v) = self.visuals.get(&i) else { return };
        if let Some((_, tex)) = &v.tex {
            painter.image(tex.id(), rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        }
        // Text recognition status
        match &v.ocr {
            Ocr::Running => {
                egui::Area::new(ui.id().with(("ocr", i))).fixed_pos(rect.min + vec2(10.0, 10.0)).show(&ctx, |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(RichText::new(tr!("page.ocrRunning")).size(12.0));
                        })
                        .response
                        .on_hover_text(tr!("page.ocrRunningTitle"));
                    });
                });
            }
            Ocr::Failed(e) => {
                let e = e.clone();
                egui::Area::new(ui.id().with(("ocr", i))).fixed_pos(rect.min + vec2(10.0, 10.0)).show(&ctx, |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        ui.label(RichText::new(tr!("page.ocrFailed")).size(12.0).color(p.danger)).on_hover_text(e);
                    });
                });
            }
            Ocr::Missing => {
                egui::Area::new(ui.id().with(("ocr", i))).fixed_pos(rect.min + vec2(10.0, 10.0)).show(&ctx, |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        ui.set_max_width(300.0);
                        ui.label(RichText::new(tr!("page.ocrMissing")).size(12.5));
                        if crate::ocr::install::supported() {
                            if bg::busy("ocr-install") {
                                let pct = self.ocr_progress.filter(|(_, t)| *t > 0.0).map(|(g, t)| (g / t * 100.0).round() as i64).unwrap_or(0);
                                ui.horizontal(|ui| {
                                    ui.spinner();
                                    ui.label(tr!("page.ocrDownloading", percent = pct));
                                });
                            } else {
                                let label = if self.ocr_error.is_some() {
                                    tr!("page.ocrDownloadRetry")
                                } else {
                                    let mb = (crate::ocr::install::download_bytes() as f64 / 1e6).round() as i64;
                                    tr!("page.ocrDownload", size = format!("{mb} MB"))
                                };
                                if ui.add(egui::Button::new(RichText::new(label).color(p.on_accent)).fill(p.accent)).clicked() {
                                    self.ocr_error = None;
                                    bg::run("ocr-install", async { bg::val(crate::ocr::service::ocr_install(bg::app(), bg::state()).await) });
                                }
                                if let Some(e) = &self.ocr_error {
                                    ui.label(RichText::new(e).size(11.5).color(p.danger));
                                }
                            }
                        }
                    });
                });
            }
            _ => {}
        }
        let Some(page) = v.text.as_ref() else { return };
        let size = rect.size();
        let to_screen = |b: &[f32; 4]| Rect::from_min_max(pos2(rect.min.x + b[0] * size.x, rect.min.y + b[1] * size.y), pos2(rect.min.x + b[2] * size.x, rect.min.y + b[3] * size.y));
        for r in &v.ranges {
            for line in line_boxes(&page.boxes[r.start..r.end.min(page.boxes.len())]) {
                painter.rect_filled(to_screen(&line), 2.0, Color32::from_rgba_unmultiplied(r.color[0], r.color[1], r.color[2], 85));
            }
        }
        if let Some((pg, a, b)) = self.sel {
            if pg == i {
                let (s, e) = text::snap(&page.chars, a.min(b), a.max(b) + 1);
                for line in line_boxes(&page.boxes[s.min(page.boxes.len())..e.min(page.boxes.len())]) {
                    painter.rect_filled(to_screen(&line), 2.0, p.accent.gamma_multiply(0.35));
                }
            }
        }
        let hit = |pos: Pos2| -> Option<usize> {
            let u = (pos.x - rect.min.x) / size.x;
            let w = (pos.y - rect.min.y) / size.y;
            let mut best: Option<(f32, usize)> = None;
            for (k, b) in page.boxes.iter().enumerate() {
                let Some(b) = b else { continue };
                let dx = if u < b[0] { b[0] - u } else if u > b[2] { u - b[2] } else { 0.0 };
                let dy = if w < b[1] { b[1] - w } else if w > b[3] { w - b[3] } else { 0.0 };
                let d = dx * dx + dy * dy;
                if d == 0.0 {
                    return Some(k);
                }
                if best.is_none_or(|(bd, _)| d < bd) {
                    best = Some((d, k));
                }
            }
            best.filter(|(d, _)| *d < 0.000_1).map(|(_, k)| k)
        };
        let span_rect = |s: usize, e: usize| {
            page.boxes[s..e.min(page.boxes.len())].iter().flatten().map(to_screen).reduce(|a, b| a.union(b)).unwrap_or(Rect::from_center_size(rect.center(), vec2(1.0, 1.0)))
        };
        if resp.hovered() && ui.ctx().pointer_hover_pos().and_then(hit).is_some() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
        }
        if resp.drag_started() {
            if let Some(k) = resp.interact_pointer_pos().and_then(hit) {
                self.sel = Some((i, k, k));
                self.card = None;
            }
        }
        if resp.dragged() {
            if let (Some((pg, a, _)), Some(k)) = (self.sel, resp.interact_pointer_pos().and_then(hit)) {
                if pg == i {
                    self.sel = Some((i, a, k));
                }
            }
        }
        if resp.drag_stopped() {
            if let Some((pg, a, b)) = self.sel.filter(|s| s.0 == i) {
                let (s, e) = text::snap(&page.chars, a.min(b), a.max(b) + 1);
                *picked = Some((pg, s, e, span_rect(s, e)));
            }
        }
        if resp.clicked() {
            match resp.interact_pointer_pos().and_then(hit) {
                Some(k) => match text::word_at(&page.chars, k, &v.ranges) {
                    Some((s, e)) => {
                        self.sel = Some((i, s, e - 1));
                        *picked = Some((i, s, e, span_rect(s, e)));
                    }
                    None => *clicked_empty = true,
                },
                None => *clicked_empty = true,
            }
        }
    }

    fn epub_chapter(&mut self, ui: &mut egui::Ui, p: &Palette, picked: &mut Option<(usize, usize, usize, Rect)>, clicked_empty: &mut bool) {
        let Some(ch) = &self.chapter else { return };
        let width = (520.0 * self.zoom).min(ui.available_width() - 48.0 - 80.0).max(200.0);
        let left = (ui.available_width() - width - 80.0) / 2.0;
        let serif = FontFamily::Name("serif".into());
        let base = 13.0 * self.zoom;
        let sel = self.sel;
        let mut new_sel = self.sel;
        let mut next = false;
        ui.add_space(32.0);
        ui.horizontal_top(|ui| {
            ui.add_space(left.max(0.0));
            egui::Frame::new().fill(p.surface).inner_margin(egui::Margin::symmetric(40, 36)).corner_radius(4.0).show(ui, |ui| {
                ui.set_width(width);
                ui.vertical(|ui| {
                    if ch.blocks.is_empty() {
                        ui.label(RichText::new(tr!("reader.chapterFailed")).color(p.text3));
                    }
                    for (bi, block) in ch.blocks.iter().enumerate() {
                        if block.kind == Kind::Image {
                            if let Some(Some(tex)) = ch.images.get(bi) {
                                let s = tex.size_vec2();
                                let scale = (width / s.x).min(700.0 * self.zoom / s.y).min(self.zoom.max(1.0));
                                ui.add_space(8.0);
                                ui.vertical_centered(|ui| ui.image((tex.id(), s * scale)));
                                ui.add_space(8.0);
                            }
                            continue;
                        }
                        let (size, color, top) = match block.kind {
                            Kind::Heading(1) => (base * 1.6, p.text, 18.0),
                            Kind::Heading(2) => (base * 1.35, p.text, 14.0),
                            Kind::Heading(_) => (base * 1.15, p.text, 10.0),
                            Kind::Quote => (base * 0.95, p.text2, 4.0),
                            _ => (base, p.text, 4.0),
                        };
                        ui.add_space(top * self.zoom);
                        let chars = &ch.chars[bi];
                        let ranges: &[Range] = ch.ranges.get(bi).map(|r| r.as_slice()).unwrap_or(&[]);
                        let font = FontId::new(size, serif.clone());
                        let indent = if block.kind == Kind::Quote || block.kind == Kind::Item { 24.0 } else { 0.0 };
                        let mut job = egui::text::LayoutJob::default();
                        job.wrap.max_width = width - indent;
                        let fmt = |bg: Color32| egui::TextFormat { font_id: font.clone(), color, background: bg, line_height: Some(size * 1.55), ..Default::default() };
                        let sel_range = sel.filter(|(b, _, _)| *b == bi).map(|(_, a, b)| text::snap(chars, a.min(b), a.max(b) + 1));
                        let mut bounds: Vec<usize> = vec![0, chars.len()];
                        for r in ranges {
                            bounds.push(r.start);
                            bounds.push(r.end);
                        }
                        if let Some((s, e)) = sel_range {
                            bounds.push(s.min(chars.len()));
                            bounds.push(e.min(chars.len()));
                        }
                        bounds.sort_unstable();
                        bounds.dedup();
                        for w in bounds.windows(2) {
                            let (s, e) = (w[0], w[1]);
                            if s >= e {
                                continue;
                            }
                            let in_sel = sel_range.is_some_and(|(a, b)| s >= a && e <= b);
                            let saved = ranges.iter().find(|r| s >= r.start && e <= r.end);
                            let bg = if in_sel {
                                p.accent.gamma_multiply(0.35)
                            } else if let Some(r) = saved {
                                Color32::from_rgba_unmultiplied(r.color[0], r.color[1], r.color[2], 85)
                            } else {
                                Color32::TRANSPARENT
                            };
                            let piece: String = chars[s..e].iter().collect();
                            job.append(&piece, 0.0, fmt(bg));
                        }
                        let galley = ui.fonts_mut(|f| f.layout_job(job));
                        let (rect, resp) = ui.allocate_exact_size(vec2(width, galley.size().y), Sense::click_and_drag());
                        let origin = rect.min + vec2(indent, 0.0);
                        if block.kind == Kind::Item {
                            ui.painter().circle_filled(origin + vec2(-12.0, size * 0.8), 2.5, p.text2);
                        }
                        if block.kind == Kind::Quote {
                            ui.painter().vline(rect.min.x + 6.0, rect.y_range(), Stroke::new(2.0, p.border));
                        }
                        let index_at = |pos: Pos2| galley.cursor_from_pos(pos - origin).index.0;
                        let span_rect = |s: usize, e: usize| {
                            let a = galley.pos_from_cursor(egui::text::CCursor::new(s));
                            let b = galley.pos_from_cursor(egui::text::CCursor::new(e));
                            Rect::from_min_max(origin + a.min.to_vec2(), origin + b.max.to_vec2()).union(Rect::from_min_size(origin + a.min.to_vec2(), vec2(1.0, a.height())))
                        };
                        if resp.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
                        }
                        if resp.drag_started() {
                            if let Some(pos) = resp.interact_pointer_pos() {
                                let k = index_at(pos).min(chars.len().saturating_sub(1));
                                new_sel = Some((bi, k, k));
                            }
                        }
                        if resp.dragged() {
                            if let (Some((b, a, _)), Some(pos)) = (new_sel, resp.interact_pointer_pos()) {
                                if b == bi {
                                    let k = index_at(pos);
                                    let last = if k > a { k - 1 } else { k };
                                    new_sel = Some((bi, a, last.min(chars.len().saturating_sub(1))));
                                }
                            }
                        }
                        if resp.drag_stopped() {
                            if let Some((b, a, c)) = new_sel.filter(|(b, _, _)| *b == bi) {
                                let (s, e) = text::snap(chars, a.min(c), a.max(c) + 1);
                                *picked = Some((b, s, e, span_rect(s, e)));
                            }
                        }
                        if resp.clicked() {
                            if let Some(pos) = resp.interact_pointer_pos() {
                                let c = galley.cursor_from_pos(pos - origin);
                                let r = galley.pos_from_cursor(c);
                                let k = if pos.x < origin.x + r.min.x { c.index.0.saturating_sub(1) } else { c.index.0 };
                                match text::word_at(chars, k.min(chars.len().saturating_sub(1)), ranges) {
                                    Some((s, e)) => {
                                        new_sel = Some((bi, s, e - 1));
                                        *picked = Some((bi, s, e, span_rect(s, e)));
                                    }
                                    None => *clicked_empty = true,
                                }
                            }
                        }
                        ui.painter().galley(origin, galley, p.text);
                    }
                    // Next chapter
                    if self.page + 1 < self.pages {
                        ui.add_space(30.0);
                        let title = match &self.doc {
                            Doc::Epub(b) => b.toc.iter().find(|t| t.1 == self.page + 1).map(|t| t.0.clone()),
                            _ => None,
                        };
                        let label = title.map(|t| tr!("reader.nextNamed", title = t)).unwrap_or_else(|| tr!("reader.nextChapter"));
                        ui.vertical_centered(|ui| {
                            if ui.button(format!("{label}  →")).clicked() {
                                next = true;
                            }
                        });
                    }
                });
            });
        });
        ui.add_space(40.0);
        self.sel = new_sel;
        if next {
            self.go(self.page as isize + 1);
        }
    }

    fn card_ui(&mut self, ctx: &egui::Context, p: &Palette, lists: &[WordList]) -> Option<Action> {
        let mut action = None;
        let mut close = false;
        let book_lang = self.language();
        let card = self.card.as_mut()?;
        let screen = ctx.content_rect();
        let w = 320.0;
        let a = card.anchor;
        let x = (a.center().x - w / 2.0).clamp(screen.min.x + 12.0, screen.max.x - w - 12.0);
        // Under the selection, or above it if there's no room
        let id = egui::Id::new("word-card");
        let h = ctx.memory(|m| m.area_rect(id)).map(|r| r.height()).unwrap_or(260.0);
        let y = if a.max.y + 10.0 + h > screen.max.y - 12.0 { (a.min.y - 10.0 - h).max(12.0) } else { a.max.y + 10.0 };
        egui::Area::new(id).order(egui::Order::Foreground).fixed_pos(pos2(x, y)).show(ctx, |ui| {
            egui::Frame::popup(ui.style()).fill(p.surface).inner_margin(14.0).corner_radius(10.0).show(ui, |ui| {
                ui.set_width(w);
                let detected = match &card.result {
                    Some(Ok(r)) => r.detected_language.clone(),
                    _ => String::new(),
                };
                ui.horizontal(|ui| {
                    ui.add(egui::Label::new(RichText::new(&card.text).family(FontFamily::Name("serif".into())).size(20.0).strong()).wrap());
                    widgets::speak_button(ui, p, ("card", card.id), &card.text, &[&detected, &book_lang], &card.context, 15.0, false);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                        if ui.add(egui::Button::new(RichText::new("✖").color(p.text3)).frame(false)).on_hover_text(tr!("common.close")).clicked() {
                            close = true;
                        }
                    });
                });
                match &card.result {
                    None => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(RichText::new(tr!("card.translating")).color(p.text2));
                        });
                    }
                    Some(Err(e)) => {
                        ui.label(RichText::new(tr!("card.failed")).color(p.danger));
                        ui.label(RichText::new(e).size(12.0).color(p.text2));
                    }
                    Some(Ok(r)) => {
                        ui.label(RichText::new(&r.translated_text).size(15.5));
                        if let (Some((word, level)), None) = (&card.saved_as, card.saved_id) {
                            ui.horizontal_wrapped(|ui| {
                                ui::dot(ui, ui::level_color(*level), 3.5);
                                ui.label(RichText::new(tr!("card.formOf", word = word.clone(), level = i18n::level(*level))).size(12.0).color(p.text2));
                            });
                        }
                        if !r.source.is_empty() {
                            ui.label(RichText::new(tr!("card.via", source = r.source.clone())).size(11.0).color(p.text3));
                        }
                    }
                }
                // Dictionary
                if let Some(d) = &card.dict {
                    dictionary_panel(ui, p, d, &card.text, &mut card.dict_more);
                }
                ui.add_space(6.0);
                ui.label(RichText::new(tr!("card.howWell").to_uppercase()).size(10.5).color(p.text3));
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    for l in 1..=5 {
                        let on = card.level == l;
                        let c = ui::level_color(l);
                        let b = egui::Button::new(RichText::new(format!("● {}", i18n::level(l))).size(11.0).color(if on { p.text } else { p.text3 }))
                            .fill(if on { p.surface2 } else { Color32::TRANSPARENT })
                            .stroke(if on { Stroke::new(1.0, p.border) } else { Stroke::NONE })
                            .min_size(vec2(58.0, 24.0));
                        let r = ui.add(b);
                        ui.painter().circle_filled(r.rect.left_center() + vec2(9.0, 0.0), 3.5, c);
                        if r.clicked() {
                            card.level = l;
                        }
                    }
                });
                ui.add_space(6.0);
                let translation = match &card.result {
                    Some(Ok(r)) if !r.translated_text.is_empty() => Some(r.clone()),
                    _ => None,
                };
                let saved = card.saved_id.is_some();
                ui.horizontal(|ui| {
                    let label = if saved { format!("✔ {}  ▾", tr!("card.saveAnother")) } else { format!("+ {}  ▾", tr!("card.save")) };
                    let b = egui::Button::new(RichText::new(label).color(if saved { p.text } else { p.on_accent })).fill(if saved { p.surface2 } else { p.accent });
                    if ui.add_enabled(translation.is_some(), b).clicked() {
                        card.menu = !card.menu;
                    }
                    if let Some(id) = card.saved_id {
                        if ui.add(egui::Button::new(RichText::new(tr!("card.remove")).color(p.danger)).frame(false)).on_hover_text(tr!("card.removeTitle")).clicked() {
                            action = Some(Action::Remove(id));
                        }
                    }
                });
                if let (true, Some(r)) = (card.menu, translation) {
                    let save = |list: ListChoice, card: &Card| Action::Save {
                        word: card.text.clone(),
                        translation: r.translated_text.clone(),
                        source_lang: if !r.detected_language.is_empty() {
                            r.detected_language.clone()
                        } else if !book_lang.is_empty() {
                            book_lang.clone()
                        } else {
                            "auto".into()
                        },
                        context: card.context.clone(),
                        list,
                        level: card.level,
                    };
                    egui::Frame::new().fill(p.surface2).corner_radius(6.0).inner_margin(6.0).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        if lists.is_empty() {
                            ui.label(RichText::new(tr!("card.noLists")).size(12.0).color(p.text2));
                        }
                        egui::ScrollArea::vertical().max_height(160.0).show(ui, |ui| {
                            for l in lists {
                                let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::click());
                                if r.hovered() {
                                    ui.painter().rect_filled(rect, 4.0, p.surface);
                                }
                                ui.painter().circle_filled(rect.left_center() + vec2(8.0, 0.0), 4.0, widgets::hex(&l.color));
                                ui.painter().text(rect.left_center() + vec2(20.0, 0.0), egui::Align2::LEFT_CENTER, &l.name, FontId::proportional(13.0), p.text);
                                if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                    action = Some(save(ListChoice::Existing(l.id), card));
                                }
                            }
                        });
                        ui.horizontal(|ui| {
                            let r = ui.add(egui::TextEdit::singleline(&mut card.new_list).hint_text(tr!("card.newList")).desired_width(220.0));
                            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                            if (ui.add_enabled(!card.new_list.trim().is_empty(), egui::Button::new("+")).on_hover_text(tr!("card.createList")).clicked() || enter)
                                && !card.new_list.trim().is_empty()
                            {
                                action = Some(save(ListChoice::New(card.new_list.trim().to_string()), card));
                            }
                        });
                    });
                }
            });
        });
        if close {
            self.card = None;
            self.sel = None;
        }
        if matches!(action, Some(Action::Save { .. }) | Some(Action::Remove(_))) {
            self.card = None;
            self.sel = None;
        }
        action
    }
}

// ---------------------------------------------------------------- dictionary

/// Definitions for `text` from the offline dictionary of `lang` (DictionaryPanel.tsx).
fn lookup(text: &str, lang: Option<String>) -> DictState {
    let have = installed_dictionaries();
    let Some(l) = lang else { return DictState::Missing(None) };
    // Kanji words are written the same in Chinese and Japanese: try the other one too
    let han = !text.trim().is_empty() && text.trim().chars().all(lang::is_han);
    let langs: Vec<String> = if han && (l == "zh" || l == "ja") { vec![l.clone(), if l == "zh" { "ja".into() } else { "zh".into() }] } else { vec![l.clone()] };
    let usable: Vec<&String> = langs.iter().filter(|x| have.contains(x)).collect();
    if usable.is_empty() {
        return DictState::Missing(Some(l));
    }
    for u in usable {
        let entries = crate::dictionary::dict_lookup(bg::state(), u.clone(), text.to_string()).unwrap_or_default();
        if !entries.is_empty() {
            return DictState::Found(entries.iter().filter_map(|e| serde_json::to_value(e).ok()).collect());
        }
    }
    DictState::NotFound(l)
}

const POS: [&str; 22] = [
    "noun", "verb", "adj", "adv", "prep", "conj", "pron", "det", "num", "intj", "name", "phrase", "particle", "suffix", "prefix", "article", "postp", "character", "symbol", "abbrev", "proverb", "contraction",
];

fn strs(v: &Value) -> Vec<String> {
    v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default()
}

fn dictionary_panel(ui: &mut egui::Ui, p: &Palette, d: &DictState, text: &str, more: &mut bool) {
    match d {
        DictState::Missing(None) => {}
        DictState::Missing(Some(l)) => {
            if ui.add(egui::Button::new(RichText::new(format!("📖 {}", tr!("dict.get", language = lang::name(l)))).size(11.5).color(p.text3)).frame(false)).clicked() {
                widgets::open_settings("dictionaries");
            }
        }
        DictState::NotFound(l) => {
            ui.label(RichText::new(tr!("dict.notFound", language = lang::name(l))).size(11.5).color(p.text3));
        }
        DictState::Found(entries) => {
            ui.add_space(4.0);
            egui::Frame::new().fill(p.surface2).corner_radius(6.0).inner_margin(8.0).show(ui, |ui| {
                ui.set_width(ui.available_width());
                egui::ScrollArea::vertical().max_height(if *more { 260.0 } else { 140.0 }).show(ui, |ui| {
                    let shown = if *more { entries.len() } else { 1 };
                    for (i, e) in entries.iter().take(shown).enumerate() {
                        let word = e["word"].as_str().unwrap_or("");
                        let pos = e["pos"].as_str().unwrap_or("");
                        let mut head = String::new();
                        if i > 0 || word.to_lowercase() != text.trim().to_lowercase() {
                            head.push_str(word);
                            head.push(' ');
                        }
                        let pos_name = if POS.contains(&pos) { tr!(&format!("dict.pos.{pos}")) } else { pos.to_string() };
                        let mut tail = String::new();
                        if let Some(ipa) = e["ipa"].as_str() {
                            tail.push_str(&format!(" · {ipa}"));
                        }
                        if let Some(f) = e["viaForm"].as_str().filter(|f| *f != "form" && *f != "reading") {
                            tail.push_str(&format!(" · {}", tr!("dict.isForm", word = text.trim(), form = f)));
                        }
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(head).strong().size(12.5));
                            ui.label(RichText::new(pos_name).italics().size(12.0).color(p.text2));
                            ui.label(RichText::new(tail).size(11.5).color(p.text3));
                        });
                        let senses = e["senses"].as_array().cloned().unwrap_or_default();
                        let n = if *more { senses.len() } else { 3 };
                        for (j, s) in senses.iter().take(n).enumerate() {
                            let tags = strs(&s["t"]);
                            let mut line = format!("{}. ", j + 1);
                            if !tags.is_empty() {
                                line.push_str(&format!("({}) ", tags.join(", ")));
                            }
                            line.push_str(s["g"].as_str().unwrap_or(""));
                            ui.label(RichText::new(line).size(12.5));
                            if *more {
                                for x in s["e"].as_array().cloned().unwrap_or_default() {
                                    let ex = x["x"].as_str().unwrap_or("");
                                    let trn = x["tr"].as_str().map(|t| format!(" {t}")).unwrap_or_default();
                                    ui.label(RichText::new(format!("   “{ex}”{trn}")).size(11.5).italics().color(p.text2));
                                }
                            }
                            let syn = strs(&s["y"]);
                            if !syn.is_empty() {
                                ui.label(RichText::new(format!("   ≈ {}", syn.join(", "))).size(11.5).color(p.text3));
                            }
                        }
                        let syn = strs(&e["synonyms"]);
                        if !syn.is_empty() {
                            ui.label(RichText::new(tr!("dict.synonyms", list = syn.join(", "))).size(11.5).color(p.text2));
                        }
                        let ant = strs(&e["antonyms"]);
                        if !ant.is_empty() {
                            ui.label(RichText::new(tr!("dict.opposite", list = ant.join(", "))).size(11.5).color(p.text2));
                        }
                    }
                    let first_senses = entries.first().and_then(|e| e["senses"].as_array()).map(|a| a.len()).unwrap_or(0);
                    let hidden = entries.len() - 1 + first_senses.saturating_sub(3);
                    let has_examples = entries.iter().any(|e| e["senses"].as_array().is_some_and(|s| s.iter().any(|x| x["e"].as_array().is_some_and(|a| !a.is_empty()))));
                    if !*more && (hidden > 0 || has_examples) {
                        let label = if hidden > 0 { tr!("dict.moreCount", count = hidden) } else { tr!("dict.more") };
                        if ui.add(egui::Button::new(RichText::new(format!("{label} ▾")).size(11.5).color(p.accent)).frame(false)).clicked() {
                            *more = true;
                        }
                    }
                    if *more {
                        ui.label(RichText::new(tr!("dict.source")).size(10.5).color(p.text3));
                    }
                });
            });
        }
    }
}

/// Joins char boxes into one box per line, for highlights that read as one mark.
fn line_boxes(boxes: &[Option<[f32; 4]>]) -> Vec<[f32; 4]> {
    let mut out: Vec<[f32; 4]> = Vec::new();
    for b in boxes.iter().flatten() {
        if let Some(last) = out.last_mut() {
            let overlap = last[3].min(b[3]) - last[1].max(b[1]);
            let h = (last[3] - last[1]).min(b[3] - b[1]).max(1e-6);
            if overlap / h > 0.5 && b[0] >= last[0] - 0.01 {
                last[0] = last[0].min(b[0]);
                last[1] = last[1].min(b[1]);
                last[2] = last[2].max(b[2]);
                last[3] = last[3].max(b[3]);
                continue;
            }
        }
        out.push(*b);
    }
    out
}
