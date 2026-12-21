// Library, Words, Review and Settings.

use crate::store::{Book, Store, Word, WordList};
use crate::ui::{self, Palette};
use eframe::egui::{self, vec2, Color32, FontFamily, RichText, Stroke};

pub enum LibAction {
    None,
    Open(String),
    Pick,
}

pub fn library(ui: &mut egui::Ui, p: &Palette, books: &[Book], store: &Store, changed: &mut bool) -> LibAction {
    let mut action = LibAction::None;
    ui.horizontal(|ui| {
        ui.heading("Library");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui::primary(ui, p, "Open a file…").clicked() {
                action = LibAction::Pick;
            }
        });
    });
    ui.label(RichText::new("PDF and EPUB. You can also drop files on the window.").color(p.text2));
    ui.add_space(12.0);
    if books.is_empty() {
        ui.add_space(40.0);
        ui.vertical_centered(|ui| {
            ui.label(RichText::new("No books yet").size(18.0));
            ui.label(RichText::new("Open a PDF or EPUB to start reading.").color(p.text2));
        });
        return action;
    }
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        let card_w = 210.0;
        let cols = ((ui.available_width() + 12.0) / (card_w + 12.0)).floor().max(1.0) as usize;
        egui::Grid::new("books").spacing(vec2(12.0, 12.0)).show(ui, |ui| {
            for (i, b) in books.iter().enumerate() {
                let missing = !std::path::Path::new(&b.path).exists();
                let ext = std::path::Path::new(&b.path)
                    .extension()
                    .map(|e| e.to_string_lossy().to_uppercase())
                    .unwrap_or_default();
                let r = egui::Frame::new()
                    .fill(p.surface)
                    .stroke(Stroke::new(1.0, p.border))
                    .corner_radius(8.0)
                    .inner_margin(12.0)
                    .show(ui, |ui| {
                        ui.set_width(card_w - 24.0);
                        ui.set_height(96.0);
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(&ext).size(10.5).color(p.accent).strong());
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if ui
                                        .add(egui::Button::new(RichText::new("✕").size(11.0).color(p.text3)).frame(false))
                                        .on_hover_text("Remove from library")
                                        .clicked()
                                    {
                                        store.remove_book(&b.path);
                                        *changed = true;
                                    }
                                });
                            });
                            ui.add(egui::Label::new(RichText::new(ui::display_name(&b.name)).family(FontFamily::Name("serif".into())).size(15.5)).truncate());
                            ui.add_space(4.0);
                            if missing {
                                ui.label(RichText::new("File not found").size(12.0).color(p.danger));
                            } else if let Some(n) = b.page_count.filter(|n| *n > 0) {
                                let unit = if ext == "EPUB" { "Chapter" } else { "Page" };
                                ui.label(RichText::new(format!("{unit} {} of {n}", b.last_page.max(1))).size(12.0).color(p.text2));
                                let frac = b.last_page.max(1) as f32 / n as f32;
                                let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 3.0), egui::Sense::hover());
                                ui.painter().rect_filled(rect, 2.0, p.surface2);
                                ui.painter()
                                    .rect_filled(egui::Rect::from_min_size(rect.min, vec2(rect.width() * frac.min(1.0), 3.0)), 2.0, p.accent);
                            } else {
                                ui.label(RichText::new("Not started").size(12.0).color(p.text3));
                            }
                        });
                    });
                let resp = r.response.interact(egui::Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                if resp.clicked() && !missing {
                    action = LibAction::Open(b.path.clone());
                }
                if (i + 1) % cols == 0 {
                    ui.end_row();
                }
            }
        });
    });
    action
}

// ---------- Words ----------

#[derive(Default)]
pub struct WordsState {
    pub list: Option<i64>,
    pub search: String,
    pub new_list: String,
    pub words: Vec<Word>,
    pub loaded_for: Option<(Option<i64>, u64)>,
    pub confirm_delete_list: Option<i64>,
}

pub fn words(ui: &mut egui::Ui, p: &Palette, st: &mut WordsState, lists: &[WordList], store: &Store, version: u64, changed: &mut bool) {
    if st.loaded_for != Some((st.list, version)) {
        st.words = store.words(st.list);
        st.loaded_for = Some((st.list, version));
    }
    egui::Panel::left("lists")
        .resizable(false)
        .exact_size(230.0)
        .frame(egui::Frame::new().fill(p.bg).inner_margin(egui::Margin {
            left: 0,
            right: 12,
            top: 0,
            bottom: 0,
        }))
        .show(ui, |ui| {
            ui.heading("Words");
            ui.add_space(8.0);
            let total: i64 = store.c().query_row("SELECT COUNT(*) FROM words", [], |r| r.get(0)).unwrap_or(0);
            if ui.selectable_label(st.list.is_none(), format!("All words  ·  {total}")).clicked() {
                st.list = None;
            }
            ui.add_space(4.0);
            egui::ScrollArea::vertical().max_height(ui.available_height() - 80.0).show(ui, |ui| {
                for l in lists {
                    ui.horizontal(|ui| {
                        let c = crate::text::parse_hex(&l.color);
                        ui::dot(ui, Color32::from_rgb(c[0], c[1], c[2]), 4.0);
                        if ui.selectable_label(st.list == Some(l.id), format!("{}  ·  {}", l.name, l.count)).clicked() {
                            st.list = Some(l.id);
                        }
                    });
                }
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let r = ui.add(egui::TextEdit::singleline(&mut st.new_list).hint_text("New list").desired_width(140.0));
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if (ui.button("Add").clicked() || enter) && !st.new_list.trim().is_empty() {
                    if let Ok(id) = store.create_list(st.new_list.trim()) {
                        st.list = Some(id);
                    }
                    st.new_list.clear();
                    *changed = true;
                }
            });
        });

    egui::CentralPanel::default().frame(egui::Frame::new().fill(p.bg)).show(ui, |ui| {
        ui.horizontal(|ui| {
            let title = st
                .list
                .and_then(|id| lists.iter().find(|l| l.id == id))
                .map(|l| l.name.clone())
                .unwrap_or_else(|| "All words".into());
            ui.label(RichText::new(title).size(18.0).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some(id) = st.list {
                    if st.confirm_delete_list == Some(id) {
                        if ui.button(RichText::new("Yes, delete").color(p.danger)).clicked() {
                            let _ = store.delete_list(id);
                            st.list = None;
                            st.confirm_delete_list = None;
                            *changed = true;
                        }
                        if ui.button("Cancel").clicked() {
                            st.confirm_delete_list = None;
                        }
                        ui.label(RichText::new("Delete this list and the words only in it?").color(p.text2));
                    } else if ui.button("Delete list").clicked() {
                        st.confirm_delete_list = Some(id);
                    }
                }
                ui.add(egui::TextEdit::singleline(&mut st.search).hint_text("Search").desired_width(180.0));
            });
        });
        ui.add_space(8.0);
        let q = st.search.trim().to_lowercase();
        let shown: Vec<&Word> = st
            .words
            .iter()
            .filter(|w| q.is_empty() || w.word.to_lowercase().contains(&q) || w.translation.to_lowercase().contains(&q))
            .collect();
        if shown.is_empty() {
            ui.label(
                RichText::new(if st.words.is_empty() {
                    "No words here yet. Select a word while reading to save it."
                } else {
                    "No matches."
                })
                .color(p.text2),
            );
            return;
        }
        let mut delete = None;
        let mut set_level = None;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show_rows(ui, 58.0, shown.len(), |ui, range| {
                for w in &shown[range] {
                    egui::Frame::new()
                        .fill(p.surface)
                        .stroke(Stroke::new(1.0, p.border))
                        .corner_radius(6.0)
                        .inner_margin(egui::Margin::symmetric(12, 7))
                        .show(ui, |ui| {
                            ui.set_height(38.0);
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new(&w.word).family(FontFamily::Name("serif".into())).size(16.0).strong());
                                        ui.label(RichText::new(&w.translation).color(p.text2));
                                    });
                                    let ctx = if w.sentence_context.is_empty() {
                                        ui::display_name(&w.pdf_name)
                                    } else {
                                        w.sentence_context.clone()
                                    };
                                    ui.add(egui::Label::new(RichText::new(ctx).size(12.0).color(p.text3)).truncate());
                                });
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    let del = if st.list.is_some() { "Remove" } else { "Delete" };
                                    if ui.add(egui::Button::new(RichText::new(del).size(12.0).color(p.danger)).frame(false)).clicked() {
                                        delete = Some(w.id);
                                    }
                                    let c = ui::level_color(w.level);
                                    egui::ComboBox::from_id_salt(("lvl", w.id))
                                        .width(92.0)
                                        .selected_text(RichText::new(ui::level_name(w.level)).color(c))
                                        .show_ui(ui, |ui| {
                                            for l in 1..=5 {
                                                if ui
                                                    .selectable_label(w.level == l, RichText::new(ui::level_name(l)).color(ui::level_color(l)))
                                                    .clicked()
                                                {
                                                    set_level = Some((w.word.clone(), l));
                                                }
                                            }
                                        });
                                });
                            });
                        });
                    ui.add_space(4.0);
                }
            });
        if let Some(id) = delete {
            let _ = match st.list {
                Some(list) => store.remove_from_list(id, list),
                None => store.delete_word(id),
            };
            *changed = true;
        }
        if let Some((word, l)) = set_level {
            let _ = store.set_familiarity(&word, l, None);
            *changed = true;
        }
    });
}

// ---------- Review ----------

#[derive(Default)]
pub struct ReviewState {
    pub list: Option<i64>,
    pub due_only: bool,
    pub size: usize,
    pub queue: Vec<Word>,
    pub answered: std::collections::HashSet<i64>,
    pub total: usize,
    pub first_try: usize,
    pub revealed: bool,
    pub active: bool,
    pub finished: bool,
    pub empty: bool,
}

pub fn review(ui: &mut egui::Ui, p: &Palette, st: &mut ReviewState, lists: &[WordList], store: &Store, changed: &mut bool) {
    if st.size == 0 {
        st.size = 20;
        st.due_only = true;
    }
    if !st.active {
        ui.heading("Review");
        ui.add_space(8.0);
        if st.finished {
            egui::Frame::new().fill(p.surface).corner_radius(8.0).inner_margin(16.0).show(ui, |ui| {
                ui.label(RichText::new("Session complete").size(18.0).strong());
                ui.label(RichText::new(format!("{} of {} right on the first try.", st.first_try, st.total)).color(p.text2));
            });
            ui.add_space(12.0);
        }
        if st.empty {
            ui.label(RichText::new("Nothing to review here. Turn off “Only words due today” to practise anyway.").color(p.text2));
            ui.add_space(8.0);
        }
        let due = store.due_keys().len();
        ui.label(RichText::new(format!("{due} words are due today.")).color(p.text2));
        ui.add_space(8.0);
        egui::Grid::new("review-setup").num_columns(2).spacing(vec2(16.0, 10.0)).show(ui, |ui| {
            ui.label("Words from");
            let name = st
                .list
                .and_then(|id| lists.iter().find(|l| l.id == id))
                .map(|l| l.name.clone())
                .unwrap_or_else(|| "All lists".into());
            egui::ComboBox::from_id_salt("review-list").selected_text(name).width(220.0).show_ui(ui, |ui| {
                ui.selectable_value(&mut st.list, None, "All lists");
                for l in lists {
                    ui.selectable_value(&mut st.list, Some(l.id), &l.name);
                }
            });
            ui.end_row();
            ui.label("Words per session");
            ui.add(egui::Slider::new(&mut st.size, 5..=100));
            ui.end_row();
            ui.label("");
            ui.checkbox(&mut st.due_only, "Only words due today");
            ui.end_row();
        });
        ui.add_space(12.0);
        if ui::primary(ui, p, "Start review").clicked() {
            let pool = store.words(st.list);
            let mut cands: Vec<Word> = if st.due_only {
                let due = store.due_keys();
                pool.into_iter().filter(|w| due.contains(&crate::db::word_key(&w.word))).collect()
            } else {
                pool
            };
            // Shuffle
            for i in (1..cands.len()).rev() {
                cands.swap(i, rand::random_range(0..=i));
            }
            cands.truncate(st.size);
            st.empty = cands.is_empty();
            st.finished = false;
            if !cands.is_empty() {
                st.total = cands.len();
                st.queue = cands;
                st.answered.clear();
                st.first_try = 0;
                st.revealed = false;
                st.active = true;
            }
        }
        return;
    }

    let Some(w) = st.queue.first().cloned() else {
        st.active = false;
        st.finished = true;
        *changed = true;
        return;
    };
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("{} left", st.queue.len())).color(p.text2));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("End session").clicked() {
                st.active = false;
                st.finished = true;
                *changed = true;
            }
        });
    });
    let done = st.total - st.queue.len();
    ui.add(egui::ProgressBar::new(done as f32 / st.total.max(1) as f32).desired_height(4.0));
    ui.add_space(40.0);
    let mut grade = None;
    ui.vertical_centered(|ui| {
        ui.set_max_width(560.0);
        egui::Frame::new()
            .fill(p.surface)
            .stroke(Stroke::new(1.0, p.border))
            .corner_radius(12.0)
            .inner_margin(32.0)
            .show(ui, |ui| {
                ui.set_width(520.0);
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new(&w.word).family(FontFamily::Name("serif".into())).size(34.0));
                    ui.add_space(12.0);
                    if st.revealed {
                        ui.label(RichText::new(&w.translation).size(20.0).color(p.text2));
                        if !w.sentence_context.is_empty() {
                            ui.add_space(12.0);
                            ui.label(
                                RichText::new(&w.sentence_context)
                                    .family(FontFamily::Name("serif".into()))
                                    .size(15.0)
                                    .color(p.text2),
                            );
                        }
                    } else {
                        ui.label(RichText::new("Do you remember what it means?").color(p.text3));
                    }
                });
            });
        ui.add_space(20.0);
        if !st.revealed {
            if ui::primary(ui, p, "Show answer  (Space)").clicked() || ui.input(|i| i.key_pressed(egui::Key::Space)) {
                st.revealed = true;
            }
        } else {
            ui.horizontal(|ui| {
                let total_w = 3.0 * 150.0 + 2.0 * 10.0;
                ui.add_space((ui.available_width() - total_w).max(0.0) / 2.0);
                for (g, label, color) in [
                    (1u8, "Didn't know  (1)", p.danger),
                    (2, "Unsure  (2)", ui::level_color(2)),
                    (3, "Knew it  (3)", ui::level_color(4)),
                ] {
                    if ui
                        .add(
                            egui::Button::new(RichText::new(label).color(Color32::WHITE))
                                .fill(color)
                                .min_size(vec2(150.0, 34.0)),
                        )
                        .clicked()
                    {
                        grade = Some(g);
                    }
                }
            });
            ui.input(|i| {
                for (k, g) in [(egui::Key::Num1, 1u8), (egui::Key::Num2, 2), (egui::Key::Num3, 3)] {
                    if i.key_pressed(k) {
                        grade = Some(g);
                    }
                }
            });
        }
    });
    if let Some(g) = grade {
        // Only the first answer in a session moves the schedule
        if st.answered.insert(w.id) {
            store.grade(&w.word, g);
            if g == 3 {
                st.first_try += 1;
            }
        }
        let item = st.queue.remove(0);
        if !crate::srs::leaves_session(g) {
            let at = 3.min(st.queue.len());
            st.queue.insert(at, item);
        }
        st.revealed = false;
    }
}

// ---------- Settings ----------

#[derive(Default)]
pub struct SettingsState {
    pub key_input: String,
    pub message: Option<(bool, String)>,
    pub config: Option<crate::translation::Config>,
}

pub fn settings(ui: &mut egui::Ui, p: &Palette, st: &mut SettingsState, store: &Store, dark: &mut bool, target: &mut String) {
    ui.heading("Settings");
    ui.add_space(12.0);
    let config = st.config.get_or_insert_with(|| store.translation_config());
    let before = config.clone();
    egui::ScrollArea::vertical().show(ui, |ui| {
        section(ui, p, "Appearance", |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(dark, false, "Light");
                ui.selectable_value(dark, true, "Dark");
            });
        });
        section(ui, p, "Translation", |ui| {
            egui::Grid::new("tr").num_columns(2).spacing(vec2(16.0, 10.0)).show(ui, |ui| {
                ui.label("Translate into");
                egui::ComboBox::from_id_salt("target-set").selected_text(ui::language_name(target)).width(220.0).show_ui(ui, |ui| {
                    for (code, name) in ui::LANGUAGES {
                        ui.selectable_value(target, code.to_string(), name);
                    }
                });
                ui.end_row();
                ui.label("Service");
                let names = [("mymemory", "MyMemory (free, no key)"), ("deepl", "DeepL"), ("gemini", "Google Gemini"), ("deepseek", "DeepSeek"), ("custom", "Custom (OpenAI-compatible)")];
                let current = names.iter().find(|(c, _)| *c == config.provider).map(|(_, n)| *n).unwrap_or("MyMemory");
                egui::ComboBox::from_id_salt("provider").selected_text(current).width(220.0).show_ui(ui, |ui| {
                    for (code, name) in names {
                        if ui.selectable_label(config.provider == code, name).clicked() {
                            config.provider = code.to_string();
                            st.key_input.clear();
                            st.message = None;
                        }
                    }
                });
                ui.end_row();
                match config.provider.as_str() {
                    "gemini" => {
                        ui.label("Model");
                        ui.text_edit_singleline(&mut config.models.gemini);
                        ui.end_row();
                    }
                    "deepseek" => {
                        ui.label("Model");
                        ui.text_edit_singleline(&mut config.models.deepseek);
                        ui.end_row();
                    }
                    "custom" => {
                        ui.label("Base URL");
                        ui.text_edit_singleline(&mut config.custom_base_url);
                        ui.end_row();
                        ui.label("Model");
                        ui.text_edit_singleline(&mut config.models.custom);
                        ui.end_row();
                    }
                    _ => {}
                }
                if config.provider != "mymemory" {
                    ui.label("API key");
                    ui.horizontal(|ui| {
                        let hint = match store.key_hint(&config.provider) {
                            Some(h) => format!("Saved (…{h})"),
                            None => "Paste your key".into(),
                        };
                        ui.add(egui::TextEdit::singleline(&mut st.key_input).password(true).hint_text(hint).desired_width(220.0));
                        if ui.button("Save key").clicked() {
                            st.message = Some(match store.set_provider_key(&config.provider, &st.key_input) {
                                Ok(()) => (true, "Key saved in the system keychain.".into()),
                                Err(e) => (false, e),
                            });
                            st.key_input.clear();
                        }
                    });
                    ui.end_row();
                }
            });
            if let Some((ok, m)) = &st.message {
                ui.label(RichText::new(m).color(if *ok { p.accent } else { p.danger }));
            }
        });
        section(ui, p, "About", |ui| {
            ui.label(format!("LinguaReader {} (native interface preview)", env!("CARGO_PKG_VERSION")));
            ui.label(RichText::new(format!("Data folder: {}", crate::db::data_dir().display())).color(p.text2));
            ui.label(RichText::new("Same database as the Electron and Tauri builds: your library, lists and review progress are shared.").color(p.text2));
            ui.add_space(6.0);
            ui.label(RichText::new("Not in this preview yet: OCR for scans and manga, reading aloud, offline dictionaries, phone sync, Anki and backup import/export, images in EPUBs, updates.").color(p.text3));
        });
    });
    if *config != before {
        store.set_translation_config(config);
    }
}

fn section(ui: &mut egui::Ui, p: &Palette, title: &str, body: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(p.surface)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(8.0)
        .inner_margin(16.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width().min(640.0));
            ui.label(RichText::new(title).size(15.0).strong());
            ui.add_space(8.0);
            body(ui);
        });
    ui.add_space(12.0);
}
