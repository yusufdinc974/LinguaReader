// The Words page (src/pages/Words.tsx): lists, the review schedule, the words
// in a list, and the way into reviews and import/export.

use crate::review::{Mode, ReviewConfig};
use crate::store::{Store, Word, WordList};
use crate::ui::{self, Palette};
use crate::widgets::{self, Answer, Confirm, Toast};
use crate::{bg, i18n, tr};
use eframe::egui::{self, vec2, Color32, FontFamily, RichText, Stroke};
use serde_json::Value;
use std::collections::HashMap;

/// The colors offered for a new list (src/lib/words.ts).
pub const LIST_COLORS: [&str; 10] = ["#c8553d", "#d08a3a", "#c9a83b", "#5f9a5a", "#3f8f84", "#4f7fb0", "#6c6fc2", "#9467b8", "#b65f8f", "#7d7a72"];

pub enum Action {
    None,
    Review(ReviewConfig),
    GoReader,
    Changed,
}

#[derive(Default)]
struct NewList {
    name: String,
    description: String,
    color: usize,
}

#[derive(Default)]
pub struct WordsState {
    pub selected: Option<i64>,
    query: String,
    words: Vec<Word>,
    counts: HashMap<i64, (i64, i64)>,
    schedule: Value,
    loaded: Option<(Option<i64>, u64)>,
    creating: Option<NewList>,
    confirm: Option<(Confirm, ConfirmAction)>,
    pub toast: Toast,
    setup: Option<crate::review::Setup>,
    pub io: Option<crate::io::IoDialog>,
    pub anki: Option<crate::io::AnkiDialog>,
}

enum ConfirmAction {
    DeleteList(i64),
    RemoveWord(i64, i64),
}

impl WordsState {
    pub fn new(store: &Store) -> Self {
        Self { selected: store.setting("native_words_list").and_then(|s| s.parse().ok()), ..Default::default() }
    }

    /// The Library's "Review now": the setup for all words.
    pub fn start_review_all(&mut self, store: &Store) {
        let s = crate::commands::get_review_schedule(bg::state()).unwrap_or(Value::Null);
        let total = s["totalWords"].as_u64().unwrap_or(0) as usize;
        let due = (s["overdue"].as_u64().unwrap_or(0) + s["dueToday"].as_u64().unwrap_or(0)) as usize;
        self.setup = Some(crate::review::Setup::new(store, None, String::new(), total, due));
    }

    fn load(&mut self, store: &Store, lists: &[WordList], version: u64) {
        if self.loaded == Some((self.selected, version)) {
            return;
        }
        if self.loaded.map(|l| l.1) != Some(version) {
            let due = store.due_keys();
            self.counts = lists
                .iter()
                .map(|l| {
                    let ws = store.words(Some(l.id));
                    let d = ws.iter().filter(|w| due.contains(&crate::db::word_key(&w.word))).count() as i64;
                    (l.id, (ws.len() as i64, d))
                })
                .collect();
            self.schedule = crate::commands::get_review_schedule(bg::state()).unwrap_or(Value::Null);
        }
        if !self.selected.is_some_and(|id| lists.iter().any(|l| l.id == id)) {
            self.selected = lists.first().map(|l| l.id);
        }
        if let Some(id) = self.selected {
            store.set_setting("native_words_list", &id.to_string());
        }
        self.words = self.selected.map(|id| store.words(Some(id))).unwrap_or_default();
        self.loaded = Some((self.selected, version));
    }
}

/// "Due", "Tomorrow", "In 3 days", or the date.
pub fn next_label(iso: Option<&str>) -> String {
    let Some(d) = crate::srs::parse_date(iso) else { return "—".into() };
    let local = d.with_timezone(&chrono::Local).date_naive();
    let diff = (local - chrono::Local::now().date_naive()).num_days();
    match diff {
        ..=0 => tr!("words.due"),
        1 => tr!("words.tomorrow"),
        2..=6 => tr!("words.inDays", count = diff),
        _ => short_date(local),
    }
}

fn short_date(d: chrono::NaiveDate) -> String {
    use chrono::Datelike;
    if i18n::locale() == "zh-CN" {
        format!("{}月{}日", d.month(), d.day())
    } else {
        format!("{} {}", d.format("%b"), d.day())
    }
}

fn weekday(d: chrono::NaiveDate) -> String {
    use chrono::Datelike;
    if i18n::locale() == "zh-CN" {
        let w = ["一", "二", "三", "四", "五", "六", "日"][d.weekday().num_days_from_monday() as usize];
        format!("周{w} {}", d.day())
    } else {
        format!("{} {}", d.format("%a"), d.day())
    }
}

fn upcoming(ui: &mut egui::Ui, p: &Palette, days: &Value, due_now: i64) {
    let today = chrono::Local::now().date_naive();
    let data: Vec<(String, i64)> = (0..14)
        .map(|i| {
            let d = today + chrono::Days::new(i);
            // Same key as the web page: the UTC day of local midnight + i days
            let key = (chrono::Utc::now() + chrono::Duration::days(i as i64)).format("%Y-%m-%d").to_string();
            let n = days[&key].as_i64().unwrap_or(0);
            let label = if i == 0 { tr!("library.today") } else { weekday(d) };
            (label, if i == 0 { n.max(due_now) } else { n })
        })
        .collect();
    let max = data.iter().map(|d| d.1).max().unwrap_or(1).max(1);
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 44.0), egui::Sense::hover());
    let bw = w / 14.0;
    for (i, (label, n)) in data.iter().enumerate() {
        let h = (44.0 * (*n as f32 / max as f32)).max(44.0 * 0.08);
        let x = rect.left() + i as f32 * bw;
        let r = egui::Rect::from_min_max(egui::pos2(x + 1.5, rect.bottom() - h), egui::pos2(x + bw - 1.5, rect.bottom()));
        let c = if *n == 0 { p.surface2 } else if i == 0 { p.accent } else { p.text3 };
        ui.painter().rect_filled(r, 2.0, c);
        if resp.hovered() && ui.rect_contains_pointer(r.expand2(vec2(0.0, 44.0))) {
            resp.clone().on_hover_text(tr!("words.upcomingBar", day = label.clone(), count = *n));
        }
    }
    ui.horizontal(|ui| {
        ui.label(RichText::new(tr!("library.today")).size(11.0).color(p.text3));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(RichText::new(tr!("words.twoWeeks")).size(11.0).color(p.text3));
        });
    });
}

pub fn page(ui: &mut egui::Ui, p: &Palette, st: &mut WordsState, lists: &[WordList], store: &Store, version: u64) -> Action {
    st.load(store, lists, version);
    let mut action = Action::None;
    let ctx = ui.ctx().clone();

    // ---------- left column ----------
    egui::Panel::left("word-lists")
        .resizable(false)
        .exact_size(260.0)
        .frame(egui::Frame::new().fill(p.surface).inner_margin(16.0).stroke(Stroke::new(1.0, p.border)))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr!("nav.words")).size(20.0).strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button(format!("⇅ {}", tr!("words.io"))).on_hover_text(tr!("words.ioTitle")).clicked() {
                        st.io = Some(crate::io::IoDialog::new(lists, st.selected));
                    }
                });
            });
            let s = &st.schedule;
            let total = s["totalWords"].as_i64().unwrap_or(0);
            if total > 0 {
                let due_now = s["overdue"].as_i64().unwrap_or(0) + s["dueToday"].as_i64().unwrap_or(0);
                let learned = s["good"].as_i64().unwrap_or(0) + s["mastered"].as_i64().unwrap_or(0);
                ui.add_space(10.0);
                ui.columns(3, |cols| {
                    for (i, (n, l, strong)) in
                        [(due_now, tr!("words.dueNow"), due_now > 0), (s["dueSoon"].as_i64().unwrap_or(0), tr!("words.soon"), false), (learned, tr!("words.learned"), false)]
                            .into_iter()
                            .enumerate()
                    {
                        cols[i].vertical(|ui| {
                            ui.label(RichText::new(n.to_string()).size(20.0).strong().color(if strong { p.accent } else { p.text }));
                            ui.label(RichText::new(l).size(11.5).color(p.text2));
                        });
                    }
                });
                ui.add_space(8.0);
                upcoming(ui, p, &s["upcomingDays"], due_now);
                ui.add_space(8.0);
                let label = if due_now > 0 { tr!("words.reviewDue", count = due_now) } else { tr!("words.practiceAll") };
                if ui.add_sized(vec2(ui.available_width(), 30.0), egui::Button::new(format!("▶ {label}"))).clicked() {
                    st.setup = Some(crate::review::Setup::new(store, None, String::new(), total as usize, due_now as usize));
                }
            }
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr!("words.lists").to_uppercase()).size(11.5).color(p.text3).strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("+").on_hover_text(tr!("words.newList")).clicked() {
                        st.creating = Some(NewList { color: 5, ..Default::default() });
                    }
                });
            });
            ui.add_space(4.0);
            if lists.is_empty() {
                ui.label(RichText::new(tr!("reader.noLists")).color(p.text2));
                if ui.button(format!("+ {}", tr!("words.newList"))).clicked() {
                    st.creating = Some(NewList { color: 5, ..Default::default() });
                }
            }
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                for l in lists {
                    let active = st.selected == Some(l.id);
                    let (total, due) = st.counts.get(&l.id).copied().unwrap_or((l.count, 0));
                    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), egui::Sense::click());
                    if active || r.hovered() {
                        ui.painter().rect_filled(rect, 6.0, if active { p.surface2 } else { p.surface2.gamma_multiply(0.5) });
                    }
                    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(vec2(8.0, 0.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
                    ui::dot(&mut child, widgets::hex(&l.color), 4.5);
                    child.add(egui::Label::new(RichText::new(&l.name).color(if active { p.text } else { p.text2 })).truncate().selectable(false));
                    child.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new(total.to_string()).size(12.0).color(p.text3));
                        if due > 0 {
                            ui.label(RichText::new(due.to_string()).size(11.5).color(p.accent).strong());
                        }
                    });
                    if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        st.selected = Some(l.id);
                        st.query.clear();
                    }
                }
            });
        });

    // ---------- main ----------
    egui::CentralPanel::default().frame(egui::Frame::new().fill(p.bg).inner_margin(24.0)).show(ui, |ui| {
        let Some(sel) = st.selected.and_then(|id| lists.iter().find(|l| l.id == id)).cloned() else {
            // No lists yet
            ui.add_space(60.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(tr!("words.firstListTitle")).size(18.0).strong());
                ui.add_space(4.0);
                ui.label(RichText::new(tr!("words.firstListBody")).color(p.text2));
                ui.add_space(12.0);
                if ui::primary(ui, p, &format!("+ {}", tr!("words.newList"))).clicked() {
                    st.creating = Some(NewList { color: 5, ..Default::default() });
                }
                if ui.link(tr!("words.orImport")).clicked() {
                    st.io = Some(crate::io::IoDialog::new(lists, None));
                }
            });
            return;
        };
        let (total, due) = st.counts.get(&sel.id).copied().unwrap_or((st.words.len() as i64, 0));
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    ui::dot(ui, widgets::hex(&sel.color), 5.0);
                    ui.label(RichText::new(&sel.name).size(20.0).strong());
                });
                let mut sub = tr!("words.wordCount", count = total);
                if due > 0 {
                    sub += &format!(" · {}", tr!("words.dueCount", count = due));
                }
                if !sel.description.is_empty() {
                    sub += &format!(" · {}", sel.description);
                }
                ui.label(RichText::new(sub).size(12.5).color(p.text2));
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.menu_button(" ⋯ ", |ui| {
                    if ui.button(tr!("words.exportList")).clicked() {
                        st.io = Some(crate::io::IoDialog::new(lists, Some(sel.id)));
                        ui.close();
                    }
                    ui.separator();
                    if ui.button(RichText::new(tr!("words.deleteListMenu")).color(p.danger)).clicked() {
                        st.confirm = Some((
                            Confirm { title: tr!("words.deleteListTitle", name = sel.name.clone()), message: tr!("words.deleteListBody"), label: tr!("words.deleteList") },
                            ConfirmAction::DeleteList(sel.id),
                        ));
                        ui.close();
                    }
                })
                .response
                .on_hover_text(tr!("words.listOptions"));
                if ui.add_enabled(!st.words.is_empty(), egui::Button::new(format!("▶ {}", tr!("words.review")))).clicked() {
                    st.setup = Some(crate::review::Setup::new(store, Some(sel.id), sel.name.clone(), total as usize, due as usize));
                }
            });
        });
        if !st.words.is_empty() {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut st.query).hint_text(format!("🔍 {}", tr!("words.search"))).desired_width(280.0));
                if !st.query.is_empty() && ui.small_button("✖").on_hover_text(tr!("words.clearSearch")).clicked() {
                    st.query.clear();
                }
            });
        }
        ui.add_space(10.0);
        if st.words.is_empty() {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(tr!("words.emptyTitle")).size(16.0).strong());
                ui.label(RichText::new(tr!("words.emptyBody", action = tr!("card.save"))).color(p.text2));
                ui.add_space(8.0);
                if ui.button(tr!("words.goToReader")).clicked() {
                    action = Action::GoReader;
                }
            });
            return;
        }
        let q = st.query.trim().to_lowercase();
        let shown: Vec<&Word> = st
            .words
            .iter()
            .filter(|w| q.is_empty() || w.word.to_lowercase().contains(&q) || w.translation.to_lowercase().contains(&q))
            .collect();
        if shown.is_empty() {
            ui.label(RichText::new(tr!("words.noMatch", query = st.query.trim())).color(p.text2));
            return;
        }
        // Table
        let w_all = ui.available_width();
        let w_cols = (w_all - 84.0).max(200.0);
        let cols = [w_cols * 0.29, w_cols * 0.43, w_cols * 0.14, w_cols * 0.14];
        ui.horizontal(|ui| {
            for (i, k) in ["words.colWord", "words.colTranslation", "words.colLevel", "words.colNext"].iter().enumerate() {
                ui.allocate_ui(vec2(cols[i], 18.0), |ui| {
                    ui.set_width(cols[i]);
                    ui.label(RichText::new(tr!(k).to_uppercase()).size(11.0).color(p.text3));
                });
            }
        });
        ui.separator();
        let others: Vec<&WordList> = lists.iter().filter(|l| l.id != sel.id).collect();
        let mut remove = None;
        let mut mv = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show_rows(ui, 52.0, shown.len(), |ui, range| {
            for w in &shown[range] {
                let row = ui.horizontal(|ui| {
                    ui.set_height(46.0);
                    ui.allocate_ui(vec2(cols[0], 46.0), |ui| {
                        ui.set_width(cols[0]);
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                ui.add(egui::Label::new(RichText::new(&w.word).family(FontFamily::Name("serif".into())).size(16.0).strong()).truncate());
                                widgets::speak_button(ui, p, ("w", w.id), &w.word, &[&w.source_language], &w.sentence_context, 13.0, false);
                            });
                            if !w.pdf_name.is_empty() {
                                ui.add(egui::Label::new(RichText::new(ui::display_name(&w.pdf_name)).size(11.5).color(p.text3)).truncate())
                                    .on_hover_text(&w.pdf_name);
                            }
                        });
                    });
                    ui.allocate_ui(vec2(cols[1], 46.0), |ui| {
                        ui.set_width(cols[1]);
                        ui.vertical(|ui| {
                            ui.set_width(cols[1] - 8.0);
                            ui.add(egui::Label::new(&w.translation).truncate());
                            if !w.sentence_context.is_empty() {
                                ui.add(egui::Label::new(RichText::new(&w.sentence_context).size(11.5).color(p.text3)).truncate())
                                    .on_hover_text(&w.sentence_context);
                            }
                        });
                    });
                    ui.allocate_ui(vec2(cols[2], 46.0), |ui| {
                        ui.set_width(cols[2]);
                        ui.horizontal_centered(|ui| {
                            ui::dot(ui, ui::level_color(w.level), 3.5);
                            ui.label(RichText::new(i18n::level(w.level)).size(12.5));
                        });
                    });
                    ui.allocate_ui(vec2(cols[3], 46.0), |ui| {
                        ui.set_width(cols[3]);
                        ui.horizontal_centered(|ui| {
                            ui.label(RichText::new(next_label(w.next_review_date.as_deref())).size(12.5).color(p.text2));
                        });
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add(egui::Button::new(RichText::new("🗑").color(p.text3)).frame(false)).on_hover_text(tr!("common.remove")).clicked() {
                            remove = Some((*w).clone());
                        }
                        ui.menu_button(RichText::new("⇄").color(p.text3), |ui| {
                            ui.label(RichText::new(tr!("words.moveTo")).size(11.5).color(p.text3));
                            if others.is_empty() {
                                ui.label(RichText::new(tr!("words.noOtherLists")).color(p.text2));
                            }
                            for l in &others {
                                ui.horizontal(|ui| {
                                    ui::dot(ui, widgets::hex(&l.color), 4.0);
                                    if ui.button(&l.name).clicked() {
                                        mv = Some((w.id, l.id));
                                        ui.close();
                                    }
                                });
                            }
                        })
                        .response
                        .on_hover_text(tr!("words.moveToList"));
                    });
                });
                let _ = row;
                ui.painter().hline(ui.min_rect().x_range(), ui.cursor().top() + 2.0, Stroke::new(1.0, p.border));
                ui.add_space(5.0);
            }
        });
        if let Some(w) = remove {
            st.confirm = Some((
                Confirm { title: tr!("words.removeWordTitle", word = w.word.clone()), message: tr!("words.removeWordBody"), label: tr!("common.remove") },
                ConfirmAction::RemoveWord(w.id, sel.id),
            ));
        }
        if let Some((word, to)) = mv {
            let r = crate::commands::move_word_to_list(bg::state(), word, sel.id, to);
            if r["success"] == true {
                action = Action::Changed;
            } else {
                st.toast.show(r["message"].as_str().map(String::from).unwrap_or_else(|| tr!("words.moveFailed")));
            }
        }
    });

    // ---------- dialogs ----------
    if let Some(n) = &mut st.creating {
        let mut create = false;
        let open = widgets::dialog(&ctx, "new-list", &tr!("words.newList"), 380.0, |ui| {
            ui.label(tr!("words.name"));
            let r = ui.add(egui::TextEdit::singleline(&mut n.name).hint_text(tr!("words.namePlaceholder")).desired_width(f32::INFINITY));
            if !r.has_focus() && n.name.is_empty() {
                r.request_focus();
            }
            ui.add_space(6.0);
            ui.label(format!("{} ({})", tr!("words.description"), tr!("words.optional")));
            ui.add(egui::TextEdit::singleline(&mut n.description).desired_width(f32::INFINITY));
            ui.add_space(6.0);
            ui.label(tr!("words.color"));
            ui.horizontal(|ui| {
                for (i, c) in LIST_COLORS.iter().enumerate() {
                    if widgets::swatch(ui, widgets::hex(c), n.color == i, p).on_hover_text(tr!("words.colorLabel", color = *c)).clicked() {
                        n.color = i;
                    }
                }
            });
            ui.add_space(14.0);
            let mut keep = true;
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                if ui.add_enabled(!n.name.trim().is_empty(), egui::Button::new(RichText::new(tr!("words.create")).color(p.on_accent)).fill(p.accent)).clicked()
                    || (enter && !n.name.trim().is_empty())
                {
                    create = true;
                }
                if ui.button(tr!("common.cancel")).clicked() {
                    keep = false;
                }
            });
            keep
        });
        if create {
            let c = LIST_COLORS[n.color];
            if let Ok(id) = crate::commands::create_word_list(bg::state(), n.name.trim().to_string(), n.description.trim().to_string(), Some(c.to_string())) {
                st.selected = Some(id);
            }
            st.creating = None;
            action = Action::Changed;
        } else if !open {
            st.creating = None;
        }
    }
    if let Some((c, what)) = &st.confirm {
        match widgets::confirm(&ctx, p, c) {
            Answer::Waiting => {}
            Answer::No => st.confirm = None,
            Answer::Yes => {
                match what {
                    ConfirmAction::DeleteList(id) => {
                        let _ = crate::commands::delete_word_list(bg::state(), *id);
                        st.selected = None;
                    }
                    ConfirmAction::RemoveWord(w, l) => {
                        let _ = crate::commands::remove_word_from_list(bg::state(), *w, *l);
                    }
                }
                st.confirm = None;
                action = Action::Changed;
            }
        }
    }
    if let Some(s) = &mut st.setup {
        match s.ui(&ctx, p) {
            Some(Some(cfg)) => {
                st.setup = None;
                action = Action::Review(cfg);
            }
            Some(None) => st.setup = None,
            None => {}
        }
    }
    if let Some(d) = &mut st.io {
        match d.ui(&ctx, p, lists) {
            crate::io::IoResult::Open => {}
            crate::io::IoResult::Close => st.io = None,
            crate::io::IoResult::Done(msg) => {
                st.io = None;
                st.toast.show(msg);
                action = Action::Changed;
            }
            crate::io::IoResult::Anki(deck) => {
                st.io = None;
                st.anki = Some(crate::io::AnkiDialog::new(deck));
            }
        }
    }
    if let Some(d) = &mut st.anki {
        match d.ui(&ctx, p, lists) {
            None => {}
            Some(None) => st.anki = None,
            Some(Some((list, msg))) => {
                st.anki = None;
                st.selected = Some(list);
                st.toast.show(msg);
                action = Action::Changed;
            }
        }
    }
    st.toast.ui(&ctx, p);
    let _ = Color32::WHITE;
    action
}
