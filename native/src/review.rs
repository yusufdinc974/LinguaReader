// Reviews (src/pages/Review.tsx and src/components/ReviewSetup.tsx):
// flashcards, multiple choice and reverse, with the saved sentence.

use crate::store::{Store, Word};
use crate::ui::Palette;
use crate::{bg, i18n, srs, tr, widgets};
use eframe::egui::{self, vec2, Color32, FontFamily, RichText, Stroke};
use rand::seq::SliceRandom;

#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    Flashcard,
    Choice,
    Reverse,
}

impl Mode {
    fn id(self) -> &'static str {
        match self {
            Mode::Flashcard => "flashcard",
            Mode::Choice => "multiple-choice",
            Mode::Reverse => "reverse",
        }
    }
    fn from_id(s: &str) -> Self {
        match s {
            "multiple-choice" => Mode::Choice,
            "reverse" => Mode::Reverse,
            _ => Mode::Flashcard,
        }
    }
}

#[derive(Clone)]
pub struct ReviewConfig {
    pub list_id: Option<i64>,
    pub list_name: String,
    pub mode: Mode,
    pub size: usize,
    pub due_only: bool,
}

// ---------------------------------------------------------------- setup

pub struct Setup {
    list_id: Option<i64>,
    list_name: String,
    total: usize,
    due: usize,
    mode: Mode,
    due_only: bool,
    size: usize,
}

impl Setup {
    pub fn new(store: &Store, list_id: Option<i64>, list_name: String, total: usize, due: usize) -> Self {
        Self {
            list_id,
            list_name,
            total,
            due,
            mode: Mode::from_id(&store.setting("native_review_mode").unwrap_or_default()),
            due_only: due > 0,
            size: store.setting("native_review_size").and_then(|s| s.parse().ok()).unwrap_or(20),
        }
    }

    /// None while open; Some(None) cancelled; Some(Some(config)) start.
    pub fn ui(&mut self, ctx: &egui::Context, p: &Palette) -> Option<Option<ReviewConfig>> {
        let mut out = None;
        let title = if self.list_name.is_empty() { tr!("review.allWords") } else { self.list_name.clone() };
        let open = widgets::dialog(ctx, "review-setup", &title, 340.0, |ui| {
            let label = |ui: &mut egui::Ui, k: &str| {
                ui.label(RichText::new(tr!(k).to_uppercase()).size(11.0).color(p.text3).strong());
            };
            label(ui, "reviewSetup.mode");
            ui.horizontal(|ui| {
                for (m, k) in [(Mode::Flashcard, "reviewSetup.flashcards"), (Mode::Choice, "reviewSetup.choice"), (Mode::Reverse, "reviewSetup.reverse")] {
                    ui.selectable_value(&mut self.mode, m, tr!(k));
                }
            });
            let hint = match self.mode {
                Mode::Flashcard => "reviewSetup.flashcardsHint",
                Mode::Choice => "reviewSetup.choiceHint",
                Mode::Reverse => "reviewSetup.reverseHint",
            };
            ui.label(RichText::new(tr!(hint)).size(12.5).color(p.text2));
            if self.due > 0 && self.due < self.total {
                ui.add_space(8.0);
                label(ui, "reviewSetup.words");
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.due_only, true, tr!("reviewSetup.dueN", count = self.due));
                    ui.selectable_value(&mut self.due_only, false, tr!("reviewSetup.allN", count = self.total));
                });
            }
            let pool = if self.due_only { self.due } else { self.total };
            if pool > 10 {
                ui.add_space(8.0);
                label(ui, "reviewSetup.length");
                let sizes: Vec<usize> = [10, 20, 50].into_iter().filter(|s| *s < pool).collect();
                ui.horizontal(|ui| {
                    for s in &sizes {
                        ui.selectable_value(&mut self.size, *s, s.to_string());
                    }
                    let all = self.size == 0 || !sizes.contains(&self.size);
                    if ui.selectable_label(all, tr!("reviewSetup.allPool", count = pool)).clicked() {
                        self.size = 0;
                    }
                });
            }
            ui.add_space(14.0);
            let mut keep = true;
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add_enabled(pool > 0, egui::Button::new(RichText::new(tr!("reviewSetup.start")).color(p.on_accent)).fill(p.accent)).clicked() {
                    out = Some(Some(ReviewConfig {
                        list_id: self.list_id,
                        list_name: self.list_name.clone(),
                        mode: self.mode,
                        size: self.size,
                        due_only: self.due_only,
                    }));
                }
                if ui.button(tr!("common.cancel")).clicked() {
                    keep = false;
                }
            });
            keep
        });
        if let Some(Some(_)) = &out {
            if let Ok(c) = bg::state().db.lock() {
                let _ = crate::db::set_setting(&c, "native_review_mode", self.mode.id());
                let _ = crate::db::set_setting(&c, "native_review_size", &self.size.to_string());
            }
        }
        if !open && out.is_none() {
            out = Some(None);
        }
        out
    }
}

// ---------------------------------------------------------------- session

#[derive(Clone)]
struct Item {
    word: Word,
    options: Vec<String>,
    correct: String,
    attempts: u32,
}

#[derive(PartialEq)]
enum Status {
    Empty,
    Active,
    Complete,
}

pub struct Review {
    pub config: ReviewConfig,
    queue: Vec<Item>,
    done: usize,
    total: usize,
    first_try: usize,
    revealed: bool,
    picked: Option<String>,
    status: Status,
    saved: bool,
}

pub enum Out {
    None,
    Exit,
    Changed,
}

/// The sentence with the word in three parts, matched as a whole word.
pub fn split_around(sentence: &str, word: &str) -> Option<(String, String, String)> {
    let w = word.trim();
    if sentence.is_empty() || w.is_empty() {
        return None;
    }
    let s: Vec<char> = sentence.chars().collect();
    let hay: Vec<char> = s.iter().map(|c| c.to_lowercase().next().unwrap_or(*c)).collect();
    let needle: Vec<char> = w.chars().map(|c| c.to_lowercase().next().unwrap_or(c)).collect();
    let bounded = !needle.iter().any(|c| crate::lang::is_han(*c) || ('\u{3040}'..='\u{30ff}').contains(c));
    let n = needle.len();
    let mut i = 0;
    while i + n <= hay.len() {
        if hay[i..i + n] == needle[..] {
            let before = i.checked_sub(1).map(|j| hay[j].is_alphabetic()).unwrap_or(false);
            let after = hay.get(i + n).map(|c| c.is_alphabetic()).unwrap_or(false);
            if !bounded || (!before && !after) {
                let part = |a: usize, b: usize| s[a..b].iter().collect::<String>();
                return Some((part(0, i), part(i, i + n), part(i + n, s.len())));
            }
        }
        i += 1;
    }
    None
}

impl Review {
    pub fn new(store: &Store, config: ReviewConfig) -> Self {
        let mut r = Review {
            config,
            queue: vec![],
            done: 0,
            total: 0,
            first_try: 0,
            revealed: false,
            picked: None,
            status: Status::Active,
            saved: false,
        };
        r.build(store);
        r
    }

    fn build(&mut self, store: &Store) {
        self.saved = false;
        let mut rng = rand::rng();
        let pool = store.words(self.config.list_id);
        let mut cands = pool.clone();
        if self.config.due_only {
            let due = store.due_keys();
            cands.retain(|w| due.contains(&crate::db::word_key(&w.word)));
            if cands.is_empty() {
                self.status = Status::Empty;
                return;
            }
        }
        cands.shuffle(&mut rng);
        if self.config.size > 0 {
            cands.truncate(self.config.size);
        }
        let reverse = self.config.mode == Mode::Reverse;
        self.queue = cands
            .into_iter()
            .map(|word| {
                let mut others: Vec<&Word> = pool.iter().filter(|w| w.id != word.id).collect();
                others.shuffle(&mut rng);
                let pick = |w: &Word| if reverse { w.word.clone() } else { w.translation.clone() };
                let correct = pick(&word);
                let mut options: Vec<String> = std::iter::once(correct.clone()).chain(others.iter().take(3).map(|w| pick(w))).collect();
                options.shuffle(&mut rng);
                Item { word, options, correct, attempts: 0 }
            })
            .collect();
        self.done = 0;
        self.total = self.queue.len();
        self.first_try = 0;
        self.revealed = false;
        self.picked = None;
        self.status = Status::Active;
    }

    /// Grades the current word: 1 didn't know, 2 unsure, 3 knew.
    fn advance(&mut self, grade: u8) {
        if self.queue.is_empty() {
            return;
        }
        let mut head = self.queue.remove(0);
        head.attempts += 1;
        if srs::leaves_session(grade) {
            self.done += 1;
        } else {
            self.queue.push(head);
        }
        self.revealed = false;
        self.picked = None;
    }

    fn grade_flashcard(&mut self, store: &Store, grade: u8) {
        let Some(cur) = self.queue.first() else { return };
        if cur.attempts == 0 {
            if grade == 3 {
                self.first_try += 1;
            }
            store.grade(&cur.word.word, grade);
        }
        self.advance(grade);
    }

    fn choose(&mut self, store: &Store, option: &str) {
        let Some(cur) = self.queue.first() else { return };
        if self.revealed {
            return;
        }
        let ok = option == cur.correct;
        if cur.attempts == 0 {
            if ok {
                self.first_try += 1;
            }
            store.grade(&cur.word.word, if ok { 3 } else { 1 });
        }
        self.picked = Some(option.to_string());
        self.revealed = true;
    }

    fn next(&mut self) {
        let Some(cur) = self.queue.first() else { return };
        let ok = self.picked.as_deref() == Some(cur.correct.as_str());
        self.advance(if ok { 3 } else { 1 });
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette, store: &Store) -> Out {
        let mut out = Out::None;
        let mode = self.config.mode;
        let title = if self.config.list_name.is_empty() { tr!("review.allWords") } else { self.config.list_name.clone() };

        // Finished?
        if self.status == Status::Active && self.queue.is_empty() && self.done > 0 {
            self.status = Status::Complete;
            if !self.saved {
                self.saved = true;
                if let Some(id) = self.config.list_id {
                    let _ = crate::commands::save_quiz_result(bg::state(), id, self.first_try as i64, self.total as i64, mode.id().to_string());
                }
                out = Out::Changed;
            }
        }

        // Keys
        let (esc, p_key, space, enter, num) = ui.input(|i| {
            let num = (1..=4).find(|n| {
                let k = [egui::Key::Num1, egui::Key::Num2, egui::Key::Num3, egui::Key::Num4][*n - 1];
                i.key_pressed(k)
            });
            (i.key_pressed(egui::Key::Escape), i.key_pressed(egui::Key::P), i.key_pressed(egui::Key::Space), i.key_pressed(egui::Key::Enter), num)
        });
        let typing = ui.ctx().egui_wants_keyboard_input();
        if esc {
            return Out::Exit;
        }
        let mut speak_now = false;
        if self.status == Status::Active && !self.queue.is_empty() && !typing {
            if p_key {
                speak_now = true;
            }
            if mode == Mode::Flashcard {
                if !self.revealed && (space || enter) {
                    self.revealed = true;
                } else if self.revealed {
                    if let Some(n) = num.filter(|n| *n <= 3) {
                        self.grade_flashcard(store, n as u8);
                    }
                }
            } else if !self.revealed {
                if let Some(n) = num {
                    if let Some(o) = self.queue[0].options.get(n - 1).cloned() {
                        self.choose(store, &o);
                    }
                }
            } else if enter || space {
                self.next();
            }
        }

        // Header: close and progress
        ui.horizontal(|ui| {
            if ui.add(egui::Button::new(RichText::new("✖").size(16.0)).frame(false)).on_hover_text(tr!("review.endTitle")).clicked() {
                out = Out::Exit;
            }
            let frac = if self.total > 0 { self.done as f32 / self.total as f32 } else { 0.0 };
            let w = ui.available_width() - 70.0;
            let (rect, _) = ui.allocate_exact_size(vec2(w.max(40.0), 4.0), egui::Sense::hover());
            ui.painter().rect_filled(rect, 2.0, p.surface2);
            ui.painter().rect_filled(egui::Rect::from_min_size(rect.min, vec2(rect.width() * frac, 4.0)), 2.0, p.accent);
            if self.status != Status::Empty {
                ui.label(RichText::new(format!("{} / {}", self.done, self.total)).color(p.text2));
            }
        });
        ui.add_space(30.0);

        let col_w = ui.available_width().min(560.0);
        let pad = (ui.available_width() - col_w) / 2.0;
        ui.horizontal_top(|ui| {
            ui.add_space(pad.max(0.0));
            ui.vertical(|ui| {
                ui.set_width(col_w);
                match self.status {
                    Status::Empty => {
                        ui.vertical_centered(|ui| {
                            ui.add_space(40.0);
                            ui.label(RichText::new(tr!("review.nothing")).size(18.0).strong());
                            ui.label(RichText::new(tr!("review.nothingBody", title = title.clone())).color(p.text2));
                            ui.add_space(12.0);
                            if ui.button(tr!("review.back")).clicked() {
                                out = Out::Exit;
                            }
                        });
                    }
                    Status::Complete => {
                        ui.vertical_centered(|ui| {
                            ui.add_space(30.0);
                            ui.label(RichText::new(&title).color(p.text3));
                            ui.label(RichText::new(tr!("review.complete")).size(22.0).strong());
                            ui.add_space(6.0);
                            let score = tr!("review.scoreOf", n = self.first_try, total = self.total);
                            ui.label(RichText::new(format!("{}{}{}", tr!("review.score", score = score), i18n::gap(), tr!("review.missed"))).color(p.text2));
                            ui.add_space(16.0);
                            ui.horizontal(|ui| {
                                ui.add_space((col_w - 200.0).max(0.0) / 2.0);
                                if ui.button(tr!("common.done")).clicked() {
                                    out = Out::Exit;
                                }
                                if ui.add(egui::Button::new(RichText::new(tr!("review.again")).color(p.on_accent)).fill(p.accent)).clicked() {
                                    self.build(store);
                                }
                            });
                        });
                    }
                    Status::Active => self.card(ui, p, store, speak_now),
                }
            });
        });
        out
    }

    fn card(&mut self, ui: &mut egui::Ui, p: &Palette, store: &Store, speak_now: bool) {
        let Some(cur) = self.queue.first().cloned() else { return };
        let mode = self.config.mode;
        let w = &cur.word;
        let mut head = if mode == Mode::Reverse { tr!("review.whichWord") } else { tr!("review.translate") };
        if cur.attempts > 0 {
            head += &format!(" · {}", tr!("review.againTag"));
        }
        ui.label(RichText::new(head.to_uppercase()).size(11.5).color(p.text3).strong());
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let big = if mode == Mode::Reverse { &w.translation } else { &w.word };
            ui.label(RichText::new(big).family(FontFamily::Name("serif".into())).size(34.0));
            if mode != Mode::Reverse || self.revealed {
                widgets::speak_button(ui, p, ("rev", w.id, cur.attempts), &w.word, &[&w.source_language], &w.sentence_context, 18.0, speak_now);
            }
        });
        // The sentence
        let blank = mode == Mode::Reverse && !self.revealed;
        let sentence = w.sentence_context.trim();
        if !sentence.is_empty() {
            let parts = split_around(sentence, &w.word);
            if !(blank && parts.is_none()) {
                ui.add_space(6.0);
                egui::Frame::new().fill(p.surface).corner_radius(8.0).inner_margin(12.0).stroke(Stroke::new(1.0, p.border)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let mut job = egui::text::LayoutJob::default();
                    let f = egui::TextFormat { font_id: egui::FontId::new(15.0, FontFamily::Name("serif".into())), color: p.text2, ..Default::default() };
                    match &parts {
                        Some((a, word, b)) => {
                            job.append(a, 0.0, f.clone());
                            if blank {
                                let gap = "\u{2007}".repeat(word.chars().count().clamp(3, 12));
                                job.append(&gap, 0.0, egui::TextFormat { underline: Stroke::new(1.5, p.text3), ..f.clone() });
                            } else {
                                job.append(word, 0.0, egui::TextFormat { color: p.text, background: p.accent.gamma_multiply(0.25), ..f.clone() });
                            }
                            job.append(b, 0.0, f.clone());
                        }
                        None => job.append(sentence, 0.0, f.clone()),
                    }
                    job.wrap.max_width = ui.available_width();
                    ui.horizontal_wrapped(|ui| {
                        ui.label(job);
                        if !blank {
                            widgets::speak_button(ui, p, ("ctx", w.id), sentence, &[&w.source_language], sentence, 13.0, false);
                        }
                    });
                    if !w.pdf_name.is_empty() {
                        ui.label(RichText::new(crate::ui::display_name(&w.pdf_name)).size(11.5).color(p.text3));
                    }
                });
            }
        }
        ui.add_space(18.0);
        if mode == Mode::Flashcard {
            if self.revealed {
                ui.label(RichText::new(&w.translation).size(22.0));
                ui.add_space(16.0);
                ui.columns(3, |cols| {
                    for (i, (g, k, c)) in [(1u8, "review.didntKnow", p.danger), (2, "review.unsure", Color32::from_rgb(0xd0, 0x8a, 0x3a)), (3, "review.knewIt", Color32::from_rgb(0x5f, 0x9a, 0x5a))]
                        .into_iter()
                        .enumerate()
                    {
                        let b = egui::Button::new(RichText::new(format!("{}   {g}", tr!(k))).color(c)).stroke(Stroke::new(1.0, c)).min_size(vec2(cols[i].available_width(), 40.0));
                        if cols[i].add(b).clicked() {
                            self.grade_flashcard(store, g);
                        }
                    }
                });
            } else {
                ui.add_space(30.0);
                let b = egui::Button::new(RichText::new(format!("{}   {}", tr!("review.show"), tr!("review.space"))).color(p.on_accent))
                    .fill(p.accent)
                    .min_size(vec2(ui.available_width(), 42.0));
                if ui.add(b).clicked() {
                    self.revealed = true;
                }
            }
        } else {
            for (i, opt) in cur.options.iter().enumerate() {
                let is_correct = *opt == cur.correct;
                let is_picked = self.picked.as_deref() == Some(opt.as_str());
                let (mut border, mut fill, mut fg) = (p.border, p.surface, p.text);
                if self.revealed && is_correct {
                    border = Color32::from_rgb(0x5f, 0x9a, 0x5a);
                    fill = border.gamma_multiply(0.15);
                } else if self.revealed && is_picked {
                    border = p.danger;
                    fill = p.danger.gamma_multiply(0.15);
                } else if self.revealed {
                    fg = p.text3;
                }
                let mark = if self.revealed && is_correct { "  ✔" } else if self.revealed && is_picked { "  ✖" } else { "" };
                let b = egui::Button::new(RichText::new(format!("{}   {opt}{mark}", i + 1)).size(15.0).color(fg))
                    .fill(fill)
                    .stroke(Stroke::new(1.0, border))
                    .min_size(vec2(ui.available_width(), 40.0));
                if ui.add(b).clicked() && !self.revealed {
                    let o = opt.clone();
                    self.choose(store, &o);
                }
                ui.add_space(6.0);
            }
            if self.revealed {
                ui.add_space(8.0);
                let ok = self.picked.as_deref() == Some(cur.correct.as_str());
                let label = if ok { tr!("review.continue") } else { tr!("review.continueAgain") };
                if ui.add(egui::Button::new(RichText::new(format!("{label}  →")).color(p.on_accent)).fill(p.accent).min_size(vec2(ui.available_width(), 40.0))).clicked() {
                    self.next();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn splits_whole_words() {
        assert_eq!(split_around("Start the art.", "art").map(|p| p.1), Some("art".into()));
        assert_eq!(split_around("Start the Art.", "art").map(|p| p.0), Some("Start the ".into()));
        assert!(split_around("Starting", "art").is_none());
    }
}
