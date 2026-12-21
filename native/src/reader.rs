// The reader: PDF pages (rendered by PDFium, with the page's text laid over
// them for taps and highlights) and EPUB chapters (laid out as text). Tap a word
// or drag across a phrase to translate it, then save it to a list.

use crate::epub::{self, Block, Kind};
use crate::pdf::{PageText, Pdf};
use crate::text::{self, Highlighter, Range};
use crate::translation::TranslationResult;
use crate::ui::{self, Palette};
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontFamily, FontId, Pos2, Rect, RichText, Sense, Stroke, TextureHandle, TextureOptions};
use std::path::Path;

pub enum Doc {
    Pdf(Pdf),
    Epub(epub::Book),
}

/// What the reader asks the app to do after a frame.
pub enum Action {
    None,
    Library,
    Translate {
        id: u64,
        text: String,
    },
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

pub struct Card {
    pub id: u64,
    pub text: String,
    pub context: String,
    pub result: Option<Result<TranslationResult, String>>,
    pub anchor: Pos2,
    pub level: i64,
    pub saved_id: Option<i64>,
    pub new_list: String,
}

struct Chapter {
    index: usize,
    /// Pictures, by block, decoded when the chapter opens
    images: Vec<Option<TextureHandle>>,
    blocks: Vec<Block>,
    chars: Vec<Vec<char>>,
    ranges: Vec<Vec<Range>>,
}

struct PdfPage {
    index: usize,
    text: PageText,
    ranges: Vec<Range>,
}

pub struct Reader {
    pub path: String,
    pub name: String,
    pub doc: Doc,
    pub page: usize,
    pub pages: usize,
    zoom: f32,
    tex: Option<(usize, u32, TextureHandle)>,
    pdf_text: Option<PdfPage>,
    chapter: Option<Chapter>,
    /// (block, anchor char, current char); block is 0 for PDF pages
    sel: Option<(usize, usize, usize)>,
    pub card: Option<Card>,
    hl_version: u64,
    scroll_top: bool,
    page_input: String,
}

const ZOOM_MIN: f32 = 0.5;
const ZOOM_MAX: f32 = 3.0;

impl Reader {
    pub fn open(path: &str, start_page: i64, zoom: f32) -> Result<Self, String> {
        let p = Path::new(path);
        let ext = p.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
        let doc = if ext == "epub" {
            Doc::Epub(epub::Book::open(p)?)
        } else {
            Doc::Pdf(Pdf::open(p)?)
        };
        let pages = match &doc {
            Doc::Pdf(d) => d.pages,
            Doc::Epub(b) => b.chapters.len(),
        };
        if pages == 0 {
            return Err("This document has no pages.".into());
        }
        let page = (start_page.max(1) as usize - 1).min(pages - 1);
        Ok(Self {
            path: path.to_string(),
            name: ui::file_name(path),
            doc,
            page,
            pages,
            zoom: zoom.clamp(ZOOM_MIN, ZOOM_MAX),
            tex: None,
            pdf_text: None,
            chapter: None,
            sel: None,
            card: None,
            hl_version: u64::MAX,
            scroll_top: true,
            page_input: (page + 1).to_string(),
        })
    }

    pub fn zoom(&self) -> f32 {
        self.zoom
    }

    pub fn language(&self) -> &str {
        match &self.doc {
            Doc::Epub(b) => &b.language,
            Doc::Pdf(_) => "",
        }
    }

    /// Text on the current page (to know whether CJK fonts are needed).
    pub fn sample_text(&self) -> String {
        match (&self.pdf_text, &self.chapter) {
            (Some(p), _) => p.text.chars.iter().take(4000).collect(),
            (_, Some(c)) => c.blocks.iter().take(40).map(|b| b.text.as_str()).collect::<Vec<_>>().join(" "),
            _ => String::new(),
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
        self.scroll_top = true;
        // Free the previous page right away: only one page is kept in memory
        self.tex = None;
        self.pdf_text = None;
        self.chapter = None;
        Action::Progress(next as i64 + 1, self.pages as i64)
    }

    fn ensure_content(&mut self, hl: &Highlighter, hl_version: u64) {
        let stale = self.hl_version != hl_version;
        self.hl_version = hl_version;
        match &mut self.doc {
            Doc::Pdf(pdf) => {
                if self.pdf_text.as_ref().map(|p| p.index) != Some(self.page) {
                    let text = pdf.text(self.page);
                    self.pdf_text = Some(PdfPage {
                        index: self.page,
                        ranges: hl.ranges(&text.chars),
                        text,
                    });
                } else if stale {
                    if let Some(p) = &mut self.pdf_text {
                        p.ranges = hl.ranges(&p.text.chars);
                    }
                }
            }
            Doc::Epub(book) => {
                if self.chapter.as_ref().map(|c| c.index) != Some(self.page) {
                    let blocks = book.chapter(self.page);
                    let chars: Vec<Vec<char>> = blocks.iter().map(|b| b.text.chars().collect()).collect();
                    let ranges = chars.iter().map(|c| hl.ranges(c)).collect();
                    self.chapter = Some(Chapter {
                        index: self.page,
                        images: Vec::new(),
                        blocks,
                        chars,
                        ranges,
                    });
                } else if stale {
                    if let Some(c) = &mut self.chapter {
                        c.ranges = c.chars.iter().map(|ch| hl.ranges(ch)).collect();
                    }
                }
            }
        }
    }

    fn load_images(&mut self, ctx: &egui::Context) {
        let (Doc::Epub(book), Some(ch)) = (&mut self.doc, &mut self.chapter) else {
            return;
        };
        if ch.images.len() == ch.blocks.len() {
            return;
        }
        ch.images = ch
            .blocks
            .iter()
            .enumerate()
            .map(|(i, b)| {
                if b.kind != Kind::Image {
                    return None;
                }
                let img = book.image(&b.text, 1600)?;
                Some(ctx.load_texture(format!("epub-{}-{i}", ch.index), img, TextureOptions::LINEAR))
            })
            .collect();
    }

    /// Text and sentence for a selection in block `b`, chars [s, e).
    fn selection_text(&self, b: usize, s: usize, e: usize) -> Option<(String, String)> {
        let chars = match (&self.pdf_text, &self.chapter) {
            (Some(p), _) if matches!(self.doc, Doc::Pdf(_)) => &p.text.chars,
            (_, Some(c)) => c.chars.get(b)?,
            _ => return None,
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

    fn open_card(
        &mut self,
        text: String,
        context: String,
        anchor: Pos2,
        next_id: &mut u64,
        store: &crate::store::Store,
        levels: &std::collections::HashMap<String, i64>,
    ) -> Action {
        *next_id += 1;
        let key = crate::db::word_key(&text);
        self.card = Some(Card {
            id: *next_id,
            level: levels.get(&key).copied().unwrap_or(1),
            saved_id: store.word_id(&text),
            text: text.clone(),
            context,
            result: None,
            anchor,
            new_list: String::new(),
        });
        Action::Translate { id: *next_id, text }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn ui(
        &mut self,
        root: &mut egui::Ui,
        p: &Palette,
        hl: &Highlighter,
        hl_version: u64,
        lists: &[crate::store::WordList],
        levels: &std::collections::HashMap<String, i64>,
        store: &crate::store::Store,
        target: &mut String,
        next_id: &mut u64,
    ) -> Action {
        let mut action = Action::None;
        let ctx = &root.ctx().clone();
        self.ensure_content(hl, hl_version);
        self.load_images(ctx);

        // ---------- toolbar ----------
        egui::Panel::top("reader-bar")
            .frame(
                egui::Frame::new()
                    .fill(p.surface)
                    .inner_margin(egui::Margin::symmetric(10, 6))
                    .stroke(Stroke::new(1.0, p.border)),
            )
            .show(root, |ui| {
                ui.horizontal(|ui| {
                    if ui.button("◀ Library").clicked() {
                        action = Action::Library;
                    }
                    ui.add_space(6.0);
                    ui.label(RichText::new(ui::display_name(&self.name)).strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        egui::ComboBox::from_id_salt("target")
                            .selected_text(format!("→ {}", ui::language_name(target)))
                            .width(150.0)
                            .show_ui(ui, |ui| {
                                for (code, name) in ui::LANGUAGES {
                                    ui.selectable_value(target, code.to_string(), name);
                                }
                            });
                        ui.separator();
                        if ui.button("+").on_hover_text("Zoom in (Ctrl +)").clicked() {
                            self.zoom = (self.zoom + 0.1).min(ZOOM_MAX);
                        }
                        ui.label(format!("{:.0}%", self.zoom * 100.0));
                        if ui.button("−").on_hover_text("Zoom out (Ctrl −)").clicked() {
                            self.zoom = (self.zoom - 0.1).max(ZOOM_MIN);
                        }
                        ui.separator();
                        if ui.button("▶").on_hover_text("Next (→)").clicked() {
                            action = self.go(self.page as isize + 1);
                        }
                        let is_epub = matches!(self.doc, Doc::Epub(_));
                        ui.label(format!("/ {}", self.pages));
                        let r = ui.add(
                            egui::TextEdit::singleline(&mut self.page_input)
                                .desired_width(38.0)
                                .horizontal_align(egui::Align::Center),
                        );
                        if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            if let Ok(n) = self.page_input.trim().parse::<isize>() {
                                action = self.go(n - 1);
                            }
                            self.page_input = (self.page + 1).to_string();
                        }
                        if ui.button("◀").on_hover_text("Previous (←)").clicked() {
                            action = self.go(self.page as isize - 1);
                        }
                        if let Doc::Epub(book) = &self.doc {
                            let titles = book.titles.clone();
                            let mut jump = None;
                            egui::ComboBox::from_id_salt("toc").selected_text("Contents").width(120.0).show_ui(ui, |ui| {
                                for (i, t) in titles.iter().enumerate() {
                                    if ui.selectable_label(i == self.page, t).clicked() {
                                        jump = Some(i);
                                    }
                                }
                            });
                            if let Some(i) = jump {
                                action = self.go(i as isize);
                            }
                        }
                        let _ = is_epub;
                    });
                });
            });

        // ---------- keys ----------
        let typing = ctx.memory(|m| m.focused().is_some());
        if !typing {
            let (left, right, esc, zin, zout) = ctx.input(|i| {
                let cmd = i.modifiers.command;
                (
                    i.key_pressed(egui::Key::ArrowLeft) || (i.key_pressed(egui::Key::PageUp) && matches!(self.doc, Doc::Pdf(_))),
                    i.key_pressed(egui::Key::ArrowRight) || (i.key_pressed(egui::Key::PageDown) && matches!(self.doc, Doc::Pdf(_))),
                    i.key_pressed(egui::Key::Escape),
                    cmd && (i.key_pressed(egui::Key::Plus) || i.key_pressed(egui::Key::Equals)),
                    cmd && i.key_pressed(egui::Key::Minus),
                )
            });
            if left {
                action = self.go(self.page as isize - 1);
            }
            if right {
                action = self.go(self.page as isize + 1);
            }
            if esc {
                self.card = None;
                self.sel = None;
            }
            if zin {
                self.zoom = (self.zoom + 0.1).min(ZOOM_MAX);
            }
            if zout {
                self.zoom = (self.zoom - 0.1).max(ZOOM_MIN);
            }
        }
        let wheel_zoom = ctx.input(|i| if i.modifiers.command { i.zoom_delta() } else { 1.0 });
        if wheel_zoom != 1.0 {
            self.zoom = (self.zoom * wheel_zoom).clamp(ZOOM_MIN, ZOOM_MAX);
        }
        if !matches!(action, Action::None) {
            self.ensure_content(hl, hl_version);
            self.load_images(ctx);
        }

        // ---------- page ----------
        let mut picked: Option<(usize, usize, usize, Pos2)> = None;
        let mut clicked_empty = false;
        egui::CentralPanel::default().frame(egui::Frame::new().fill(p.reader_bg)).show(root, |ui| {
            let mut area = if matches!(self.doc, Doc::Epub(_)) {
                egui::ScrollArea::vertical()
            } else {
                egui::ScrollArea::both()
            }
            .auto_shrink([false, false]);
            if self.scroll_top {
                area = area.vertical_scroll_offset(0.0).horizontal_scroll_offset(0.0);
                self.scroll_top = false;
            }
            area.show(ui, |ui| match &self.doc {
                Doc::Pdf(_) => self.pdf_page(ui, p, &mut picked, &mut clicked_empty),
                Doc::Epub(_) => self.epub_chapter(ui, p, &mut picked, &mut clicked_empty),
            });
        });

        if let Some((b, s, e, anchor)) = picked {
            if let Some((t, sentence)) = self.selection_text(b, s, e) {
                action = self.open_card(t, sentence, anchor, next_id, store, levels);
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

    fn pdf_page(&mut self, ui: &mut egui::Ui, p: &Palette, picked: &mut Option<(usize, usize, usize, Pos2)>, clicked_empty: &mut bool) {
        let Doc::Pdf(pdf) = &self.doc else { return };
        let (pw, ph) = pdf.size(self.page);
        let size = vec2(pw * self.zoom, ph * self.zoom);
        let avail = ui.available_width();
        ui.add_space(16.0);
        let (outer, resp) = ui.allocate_exact_size(vec2(avail.max(size.x + 32.0), size.y + 16.0), Sense::click_and_drag());
        let rect = Rect::from_min_size(pos2(outer.center().x - size.x / 2.0, outer.min.y), size);
        let painter = ui.painter_at(outer);
        painter.rect_filled(rect.translate(vec2(0.0, 2.0)).expand(1.0), 2.0, Color32::from_black_alpha(40));
        painter.rect_filled(rect, 0.0, Color32::WHITE);

        // Render at the screen's pixel size; re-render when the zoom changes
        let px = (size.x * ui.ctx().pixels_per_point()).round() as u32;
        let fresh = matches!(&self.tex, Some((i, w, _)) if *i == self.page && (*w as i64 - px as i64).abs() <= 1);
        if !fresh {
            let zooming = ui.ctx().input(|i| i.pointer.any_down() || i.zoom_delta() != 1.0);
            if self.tex.as_ref().is_none_or(|(i, _, _)| *i != self.page) || !zooming {
                if let Some(img) = pdf.render(self.page, px) {
                    let tex = ui.ctx().load_texture(format!("page-{}", self.page), img, TextureOptions::LINEAR);
                    self.tex = Some((self.page, px, tex));
                }
            } else {
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(120));
            }
        }
        if let Some((_, _, tex)) = &self.tex {
            painter.image(tex.id(), rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        }

        let Some(page) = &self.pdf_text else { return };
        let to_screen = |b: &[f32; 4]| {
            Rect::from_min_max(
                pos2(rect.min.x + b[0] * size.x, rect.min.y + b[1] * size.y),
                pos2(rect.min.x + b[2] * size.x, rect.min.y + b[3] * size.y),
            )
        };

        // Saved words
        for r in &page.ranges {
            for line in line_boxes(&page.text.boxes[r.start..r.end]) {
                painter.rect_filled(to_screen(&line), 2.0, Color32::from_rgba_unmultiplied(r.color[0], r.color[1], r.color[2], 85));
            }
        }
        // Selection
        if let Some((_, a, b)) = self.sel {
            let (s, e) = text::snap(&page.text.chars, a.min(b), a.max(b) + 1);
            for line in line_boxes(&page.text.boxes[s.min(page.text.boxes.len())..e.min(page.text.boxes.len())]) {
                painter.rect_filled(to_screen(&line), 2.0, p.accent.gamma_multiply(0.35));
            }
        }

        let hit = |pos: Pos2| -> Option<usize> {
            let u = (pos.x - rect.min.x) / size.x;
            let v = (pos.y - rect.min.y) / size.y;
            let mut best: Option<(f32, usize)> = None;
            for (i, b) in page.text.boxes.iter().enumerate() {
                let Some(b) = b else { continue };
                let dx = if u < b[0] {
                    b[0] - u
                } else if u > b[2] {
                    u - b[2]
                } else {
                    0.0
                };
                let dy = if v < b[1] {
                    b[1] - v
                } else if v > b[3] {
                    v - b[3]
                } else {
                    0.0
                };
                let d = dx * dx + dy * dy;
                if d == 0.0 {
                    return Some(i);
                }
                if best.is_none_or(|(bd, _)| d < bd) {
                    best = Some((d, i));
                }
            }
            best.filter(|(d, _)| *d < 0.000_1).map(|(_, i)| i)
        };

        if resp.hovered() && ui.ctx().pointer_hover_pos().and_then(hit).is_some() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
        }
        if resp.drag_started() {
            if let Some(i) = resp.interact_pointer_pos().and_then(hit) {
                self.sel = Some((0, i, i));
                self.card = None;
            }
        }
        if resp.dragged() {
            if let (Some((_, a, _)), Some(i)) = (self.sel, resp.interact_pointer_pos().and_then(hit)) {
                self.sel = Some((0, a, i));
            }
        }
        if resp.drag_stopped() {
            if let Some((_, a, b)) = self.sel {
                let (s, e) = text::snap(&page.text.chars, a.min(b), a.max(b) + 1);
                let anchor = page.text.boxes[s..e]
                    .iter()
                    .flatten()
                    .last()
                    .map(|b| to_screen(b).left_bottom())
                    .unwrap_or(rect.center());
                *picked = Some((0, s, e, anchor));
            }
        }
        if resp.clicked() {
            match resp.interact_pointer_pos().and_then(|pos| hit(pos).map(|i| (i, pos))) {
                Some((i, pos)) => {
                    if let Some((s, e)) = text::word_at(&page.text.chars, i, &page.ranges) {
                        self.sel = Some((0, s, e - 1));
                        let anchor = page.text.boxes[s..e].iter().flatten().next().map(|b| to_screen(b).left_bottom()).unwrap_or(pos);
                        *picked = Some((0, s, e, anchor));
                    } else {
                        *clicked_empty = true;
                    }
                }
                None => *clicked_empty = true,
            }
        }
        ui.add_space(24.0);
    }

    fn epub_chapter(&mut self, ui: &mut egui::Ui, p: &Palette, picked: &mut Option<(usize, usize, usize, Pos2)>, clicked_empty: &mut bool) {
        let Some(ch) = &self.chapter else { return };
        let width = (520.0 * self.zoom).min(ui.available_width() - 48.0 - 80.0).max(200.0);
        let left = (ui.available_width() - width - 80.0) / 2.0;
        let serif = FontFamily::Name("serif".into());
        let base = 13.0 * self.zoom;
        let sel = self.sel;
        let mut new_sel = self.sel;
        ui.add_space(32.0);
        ui.horizontal_top(|ui| {
            ui.add_space(left.max(0.0));
            egui::Frame::new()
                .fill(p.surface)
                .inner_margin(egui::Margin::symmetric(40, 36))
                .corner_radius(4.0)
                .show(ui, |ui| {
                    ui.set_width(width);
                    ui.vertical(|ui| {
                        if ch.blocks.is_empty() {
                            ui.label(RichText::new("This chapter has no text.").color(p.text3));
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
                            let font = FontId::new(size, serif.clone());
                            let mut job = egui::text::LayoutJob::default();
                            job.wrap.max_width = width - if block.kind == Kind::Quote || block.kind == Kind::Item { 24.0 } else { 0.0 };
                            let fmt = |bg: Color32| egui::TextFormat {
                                font_id: font.clone(),
                                color,
                                background: bg,
                                line_height: Some(size * 1.55),
                                ..Default::default()
                            };
                            // Split into runs: plain, saved word (list color), selected
                            let sel_range = sel.filter(|(b, _, _)| *b == bi).map(|(_, a, b)| text::snap(chars, a.min(b), a.max(b) + 1));
                            let mut bounds: Vec<usize> = vec![0, chars.len()];
                            for r in &ch.ranges[bi] {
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
                                let saved = ch.ranges[bi].iter().find(|r| s >= r.start && e <= r.end);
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
                            let indent = if block.kind == Kind::Quote || block.kind == Kind::Item { 24.0 } else { 0.0 };
                            let (rect, resp) = ui.allocate_exact_size(vec2(width, galley.size().y), Sense::click_and_drag());
                            let origin = rect.min + vec2(indent, 0.0);
                            if block.kind == Kind::Item {
                                ui.painter().circle_filled(origin + vec2(-12.0, size * 0.8), 2.5, p.text2);
                            }
                            if block.kind == Kind::Quote {
                                ui.painter().vline(rect.min.x + 6.0, rect.y_range(), Stroke::new(2.0, p.border));
                            }
                            let index_at = |pos: Pos2| galley.cursor_from_pos(pos - origin).index.0;
                            if resp.hovered() {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
                            }
                            if resp.drag_started() {
                                if let Some(pos) = resp.interact_pointer_pos() {
                                    let i = index_at(pos).min(chars.len().saturating_sub(1));
                                    new_sel = Some((bi, i, i));
                                }
                            }
                            if resp.dragged() {
                                if let (Some((b, a, _)), Some(pos)) = (new_sel, resp.interact_pointer_pos()) {
                                    if b == bi {
                                        // The cursor sits between chars: the char before it is the last selected
                                        let i = index_at(pos);
                                        let last = if i > a { i - 1 } else { i };
                                        new_sel = Some((bi, a, last.min(chars.len().saturating_sub(1))));
                                    }
                                }
                            }
                            if resp.drag_stopped() {
                                if let Some((b, a, c)) = new_sel.filter(|(b, _, _)| *b == bi) {
                                    let (s, e) = text::snap(chars, a.min(c), a.max(c) + 1);
                                    let anchor = origin + galley.pos_from_cursor(egui::text::CCursor::new(e)).left_bottom().to_vec2();
                                    *picked = Some((b, s, e, anchor));
                                }
                            }
                            if resp.clicked() {
                                if let Some(pos) = resp.interact_pointer_pos() {
                                    let c = galley.cursor_from_pos(pos - origin);
                                    // cursor_from_pos rounds to the nearest gap; use the char under the pointer
                                    let r = galley.pos_from_cursor(c);
                                    let i = if pos.x < origin.x + r.min.x { c.index.0.saturating_sub(1) } else { c.index.0 };
                                    match text::word_at(chars, i.min(chars.len().saturating_sub(1)), &ch.ranges[bi]) {
                                        Some((s, e)) => {
                                            new_sel = Some((bi, s, e - 1));
                                            let anchor = origin + galley.pos_from_cursor(egui::text::CCursor::new(s)).left_bottom().to_vec2();
                                            *picked = Some((bi, s, e, anchor));
                                        }
                                        None => *clicked_empty = true,
                                    }
                                }
                            }
                            ui.painter().galley(origin, galley, p.text);
                        }
                    });
                });
        });
        ui.add_space(40.0);
        self.sel = new_sel;
    }

    fn card_ui(&mut self, ctx: &egui::Context, p: &Palette, lists: &[crate::store::WordList]) -> Option<Action> {
        let mut action = None;
        let mut close = false;
        let lang_hint = self.language().to_string();
        let card = self.card.as_mut()?;
        let screen = ctx.content_rect();
        let w = 320.0;
        let x = (card.anchor.x - 20.0).clamp(screen.min.x + 12.0, screen.max.x - w - 12.0);
        let below = card.anchor.y + 8.0;
        let (pos, pivot) = if below + 320.0 > screen.max.y {
            (pos2(x, card.anchor.y - 30.0), Align2::LEFT_BOTTOM)
        } else {
            (pos2(x, below), Align2::LEFT_TOP)
        };
        egui::Area::new(egui::Id::new("word-card"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos)
            .pivot(pivot)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style())
                    .fill(p.surface)
                    .inner_margin(14.0)
                    .corner_radius(10.0)
                    .show(ui, |ui| {
                        ui.set_width(w);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(&card.text).family(FontFamily::Name("serif".into())).size(20.0).strong());
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                                if ui.small_button("✕").clicked() {
                                    close = true;
                                }
                            });
                        });
                        match &card.result {
                            None => {
                                ui.horizontal(|ui| {
                                    ui.spinner();
                                    ui.label(RichText::new("Translating…").color(p.text2));
                                });
                            }
                            Some(Err(e)) => {
                                ui.label(RichText::new("Translation failed").color(p.danger));
                                ui.label(RichText::new(e).size(12.0).color(p.text2));
                            }
                            Some(Ok(r)) => {
                                ui.label(RichText::new(&r.translated_text).size(15.5).color(p.text2));
                                if !r.source.is_empty() {
                                    ui.label(RichText::new(format!("via {}", r.source)).size(11.0).color(p.text3));
                                }
                            }
                        }
                        ui.add_space(6.0);
                        ui.separator();
                        ui.label(RichText::new("HOW WELL DO YOU KNOW IT?").size(10.5).color(p.text3));
                        ui.horizontal(|ui| {
                            for l in 1..=5 {
                                let on = card.level == l;
                                let c = ui::level_color(l);
                                let b = egui::Button::new(RichText::new(ui::level_name(l)).size(11.5).color(if on { Color32::WHITE } else { c }))
                                    .fill(if on { c } else { c.gamma_multiply(0.12) })
                                    .min_size(vec2(56.0, 24.0));
                                if ui.add(b).clicked() {
                                    card.level = l;
                                }
                            }
                        });
                        ui.add_space(4.0);
                        let translation = match &card.result {
                            Some(Ok(r)) => Some(r.clone()),
                            _ => None,
                        };
                        if let Some(r) = translation {
                            ui.label(RichText::new("SAVE TO A LIST").size(10.5).color(p.text3));
                            let save = |list: ListChoice| Action::Save {
                                word: card.text.clone(),
                                translation: r.translated_text.clone(),
                                source_lang: if !r.detected_language.is_empty() {
                                    r.detected_language.clone()
                                } else if !lang_hint.is_empty() {
                                    lang_hint.clone()
                                } else {
                                    "auto".into()
                                },
                                context: card.context.clone(),
                                list,
                                level: card.level,
                            };
                            ui.horizontal_wrapped(|ui| {
                                for l in lists {
                                    let c = text::parse_hex(&l.color);
                                    let b = egui::Button::new(RichText::new(&l.name).size(12.5)).stroke(Stroke::new(1.5, Color32::from_rgb(c[0], c[1], c[2])));
                                    if ui.add(b).clicked() {
                                        action = Some(save(ListChoice::Existing(l.id)));
                                    }
                                }
                            });
                            ui.horizontal(|ui| {
                                let r = ui.add(egui::TextEdit::singleline(&mut card.new_list).hint_text("New list…").desired_width(200.0));
                                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                if (ui.button("Create & save").clicked() || enter) && !card.new_list.trim().is_empty() {
                                    action = Some(save(ListChoice::New(card.new_list.trim().to_string())));
                                }
                            });
                        }
                        if let Some(id) = card.saved_id {
                            ui.add_space(4.0);
                            if ui
                                .add(egui::Button::new(RichText::new("Remove from my words").color(p.danger)).frame(false))
                                .clicked()
                            {
                                action = Some(Action::Remove(id));
                            }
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
