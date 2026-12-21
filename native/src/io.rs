// Import and export (src/components/ImportExportDialog.tsx) and the Anki
// deck import (AnkiImportDialog.tsx). The file work is the shared commands'.

use crate::store::WordList;
use crate::ui::Palette;
use crate::{bg, lang, tr, widgets};
use eframe::egui::{self, RichText};
use serde_json::{json, Value};
use std::collections::HashMap;

pub enum IoResult {
    Open,
    Close,
    Done(String),
    Anki(Value),
}

pub struct IoDialog {
    list: Option<i64>,
    error: Option<String>,
}

const KEYS: [&str; 7] = ["io:anki", "io:backup", "io:apkg", "io:csv", "io:json", "io:json-progress", "io:full"];

impl IoDialog {
    pub fn new(lists: &[WordList], selected: Option<i64>) -> Self {
        Self { list: selected.or(lists.first().map(|l| l.id)), error: None }
    }

    fn results(&mut self) -> Option<IoResult> {
        for k in KEYS {
            let Some(r) = bg::take(k) else { continue };
            let r = match r {
                Ok(v) => v,
                Err(e) => {
                    self.error = Some(e);
                    continue;
                }
            };
            let err = r["error"].as_str().map(String::from);
            match k {
                "io:anki" => {
                    if r["success"] == true {
                        return Some(IoResult::Anki(r));
                    }
                    self.error = err.filter(|_| r["cancelled"] != true);
                }
                "io:backup" => {
                    if r["anki"].is_object() {
                        return Some(IoResult::Anki(r["anki"].clone()));
                    }
                    if r["success"] == true {
                        let lists = tr!("io.listCount", count = r["imported"]["lists"].as_i64().unwrap_or(0));
                        return Some(IoResult::Done(tr!("io.imported", count = r["imported"]["words"].as_i64().unwrap_or(0), lists = lists)));
                    }
                    self.error = err.filter(|e| e != "Import cancelled");
                }
                "io:full" => {
                    if r["success"] == true {
                        return Some(IoResult::Done(tr!("io.backupSaved", path = r["path"].as_str().unwrap_or(""))));
                    }
                    self.error = err.filter(|e| e != "Export cancelled");
                }
                _ => {
                    if r["success"] == true {
                        let n = r["wordCount"].as_i64().unwrap_or(0);
                        return Some(IoResult::Done(if k == "io:apkg" { tr!("io.exportedAnki", count = n) } else { tr!("io.exported", count = n) }));
                    }
                    self.error = err.filter(|e| e != "Export cancelled");
                }
            }
        }
        None
    }

    pub fn ui(&mut self, ctx: &egui::Context, p: &Palette, lists: &[WordList]) -> IoResult {
        if let Some(r) = self.results() {
            return r;
        }
        let busy = KEYS.iter().any(|k| bg::busy(k));
        let mut close = false;
        let list = self.list;
        let open = widgets::dialog(ctx, "io", &tr!("settings.io"), 440.0, |ui| {
            let btn = |ui: &mut egui::Ui, key: &str, label: String| -> bool {
                let w = ui.available_width();
                ui.add_enabled_ui(!busy, |ui| {
                    ui.horizontal(|ui| {
                        if bg::busy(key) {
                            ui.spinner();
                        }
                        ui.add_sized(egui::vec2(w - if bg::busy(key) { 24.0 } else { 0.0 }, 30.0), egui::Button::new(label)).clicked()
                    })
                    .inner
                })
                .inner
            };
            let head = |ui: &mut egui::Ui, t: String| {
                ui.add_space(6.0);
                ui.label(RichText::new(t.to_uppercase()).size(11.5).color(p.text3).strong());
                ui.add_space(2.0);
            };
            head(ui, format!("⬇ {}", tr!("io.import")));
            if btn(ui, "io:anki", tr!("io.ankiDeck")) {
                bg::run("io:anki", async { bg::val(crate::commands::anki_open(bg::app(), bg::state()).await) });
            }
            if btn(ui, "io:backup", tr!("io.lrFile")) {
                bg::run("io:backup", async { bg::val(crate::commands::import_data(bg::app(), bg::state()).await) });
            }
            ui.label(RichText::new(tr!("io.importHint")).size(12.0).color(p.text2));
            ui.add_space(6.0);
            head(ui, format!("⬆ {}", tr!("io.exportList")));
            if lists.is_empty() {
                ui.label(RichText::new(tr!("io.noLists")).color(p.text2));
            } else {
                let name = list.and_then(|id| lists.iter().find(|l| l.id == id)).map(|l| l.name.clone()).unwrap_or_default();
                egui::ComboBox::from_id_salt("io-list").selected_text(name).width(ui.available_width() - 8.0).show_ui(ui, |ui| {
                    for l in lists {
                        ui.selectable_value(&mut self.list, Some(l.id), &l.name);
                    }
                });
                if let Some(id) = list {
                    for (key, label, fmt) in [
                        ("io:apkg", tr!("io.ankiDeck"), "apkg"),
                        ("io:csv", tr!("io.csv"), "csv"),
                        ("io:json-progress", tr!("io.jsonProgress"), "json-progress"),
                        ("io:json", tr!("io.jsonWords"), "json"),
                    ] {
                        if btn(ui, key, label) {
                            let f = fmt.to_string();
                            bg::run(key, async move {
                                match f.as_str() {
                                    "apkg" | "csv" => bg::val(crate::commands::export_list_file(bg::app(), bg::state(), id, f).await),
                                    _ => bg::val(crate::commands::export_list(bg::app(), bg::state(), id, f == "json-progress").await),
                                }
                            });
                        }
                    }
                }
                ui.label(RichText::new(tr!("io.exportHint")).size(12.0).color(p.text2));
            }
            ui.add_space(6.0);
            head(ui, tr!("io.backupTitle"));
            if btn(ui, "io:full", tr!("io.backup")) {
                bg::run("io:full", async { bg::val(crate::commands::export_data(bg::app(), bg::state()).await) });
            }
            ui.label(RichText::new(tr!("io.backupHint")).size(12.0).color(p.text2));
            if let Some(e) = &self.error {
                ui.add_space(6.0);
                widgets::notice(ui, p, false, e);
            }
            ui.add_space(10.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button(tr!("common.close")).clicked() {
                    close = true;
                }
            });
            true
        });
        if close || (!open && !busy) {
            IoResult::Close
        } else {
            IoResult::Open
        }
    }
}

// ---------------------------------------------------------------- Anki

#[derive(Clone, Copy, PartialEq)]
enum Target {
    New,
    List(i64),
}

pub struct AnkiDialog {
    deck: Value,
    deck_id: Option<i64>,
    maps: HashMap<i64, [i64; 3]>,
    target: Target,
    list_name: String,
    lang: String,
    keep: bool,
    error: Option<String>,
}

fn short_name(n: &str) -> String {
    n.rsplit("::").next().unwrap_or(n).to_string()
}

impl AnkiDialog {
    pub fn new(deck: Value) -> Self {
        let decks = deck["decks"].as_array().cloned().unwrap_or_default();
        let types = deck["noteTypes"].as_array().cloned().unwrap_or_default();
        let maps = types
            .iter()
            .filter_map(|t| {
                let g = &t["guess"];
                Some((t["id"].as_i64()?, [g["word"].as_i64().unwrap_or(0), g["translation"].as_i64().unwrap_or(1), g["sentence"].as_i64().unwrap_or(-1)]))
            })
            .collect();
        let single = (decks.len() == 1).then(|| decks[0].clone());
        let file = deck["fileName"].as_str().filter(|s| !s.is_empty()).unwrap_or("Anki").to_string();
        let list_name = single.as_ref().map(|d| short_name(d["name"].as_str().unwrap_or(""))).unwrap_or(file);
        // The words' language: from the alphabet of the first sample, else the language being learned
        let sample = types
            .first()
            .and_then(|t| t["samples"][0][t["guess"]["word"].as_u64().unwrap_or(0) as usize].as_str().map(String::from))
            .unwrap_or_default();
        let lang = lang::from_script(&sample).filter(|l| lang::LEARN.contains(l)).map(String::from).unwrap_or_else(lang::learn_lang);
        Self {
            deck_id: single.and_then(|d| d["id"].as_i64()),
            deck,
            maps,
            target: Target::New,
            list_name,
            lang,
            keep: true,
            error: None,
        }
    }

    /// None while open; Some(None) closed; Some(Some((list, message))) imported.
    pub fn ui(&mut self, ctx: &egui::Context, p: &Palette, lists: &[WordList]) -> Option<Option<(i64, String)>> {
        if let Some(r) = bg::take("anki-import") {
            match r {
                Ok(r) if r["success"] == true && r["listId"].as_i64().is_some() => {
                    let added = r["added"].as_i64().unwrap_or(0);
                    let existing = r["existing"].as_i64().unwrap_or(0);
                    let msg = if existing > 0 { tr!("anki.doneExisting", count = added, existing = existing) } else { tr!("anki.done", count = added) };
                    return Some(Some((r["listId"].as_i64().unwrap_or(0), msg)));
                }
                Ok(r) => self.error = Some(r["error"].as_str().map(String::from).unwrap_or_else(|| tr!("anki.failed"))),
                Err(e) => self.error = Some(e),
            }
        }
        let busy = bg::busy("anki-import");
        let decks = self.deck["decks"].as_array().cloned().unwrap_or_default();
        let types = self.deck["noteTypes"].as_array().cloned().unwrap_or_default();
        let all_notes: i64 = types.iter().map(|t| t["notes"].as_i64().unwrap_or(0)).sum();
        let total = self
            .deck_id
            .and_then(|id| decks.iter().find(|d| d["id"].as_i64() == Some(id)))
            .map(|d| d["notes"].as_i64().unwrap_or(0))
            .unwrap_or(all_notes);
        let shown: Vec<&Value> = types.iter().filter(|t| t["fields"].as_array().is_some_and(|f| !f.is_empty())).collect();
        let mut result = None;
        let open = widgets::dialog(ctx, "anki", &tr!("anki.title"), 500.0, |ui| {
            egui::ScrollArea::vertical().max_height(ctx.content_rect().height() * 0.6).show(ui, |ui| {
                if decks.len() > 1 {
                    ui.label(tr!("anki.deck"));
                    let sel = self
                        .deck_id
                        .and_then(|id| decks.iter().find(|d| d["id"].as_i64() == Some(id)))
                        .map(|d| format!("{} ({})", d["name"].as_str().unwrap_or(""), d["notes"]))
                        .unwrap_or_else(|| tr!("anki.allDecks", count = all_notes));
                    egui::ComboBox::from_id_salt("anki-deck").selected_text(sel).width(ui.available_width() - 8.0).show_ui(ui, |ui| {
                        if ui.selectable_label(self.deck_id.is_none(), tr!("anki.allDecks", count = all_notes)).clicked() {
                            self.deck_id = None;
                            self.list_name = self.deck["fileName"].as_str().filter(|s| !s.is_empty()).unwrap_or("Anki").to_string();
                        }
                        for d in &decks {
                            let id = d["id"].as_i64();
                            if ui.selectable_label(self.deck_id == id, format!("{} ({})", d["name"].as_str().unwrap_or(""), d["notes"])).clicked() {
                                self.deck_id = id;
                                self.list_name = short_name(d["name"].as_str().unwrap_or(""));
                            }
                        }
                    });
                    ui.add_space(8.0);
                }
                for t in &shown {
                    let id = t["id"].as_i64().unwrap_or(0);
                    let fields: Vec<String> = t["fields"].as_array().map(|a| a.iter().map(|f| f.as_str().unwrap_or("").to_string()).collect()).unwrap_or_default();
                    let head = if shown.len() > 1 {
                        tr!("anki.fieldsOf", name = t["name"].as_str().unwrap_or(""), count = t["notes"].as_i64().unwrap_or(0))
                    } else {
                        tr!("anki.fields")
                    };
                    ui.label(RichText::new(head).strong());
                    let m = self.maps.entry(id).or_insert([0, 1, -1]);
                    egui::Grid::new(("anki-fields", id)).num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                        for (slot, label, optional) in [(0, tr!("words.colWord"), false), (1, tr!("words.colTranslation"), false), (2, tr!("anki.sentence"), true)] {
                            ui.label(label);
                            let cur = m[slot];
                            let text = if cur < 0 { tr!("anki.none") } else { fields.get(cur as usize).cloned().unwrap_or_default() };
                            egui::ComboBox::from_id_salt(("anki-f", id, slot)).selected_text(text).width(260.0).show_ui(ui, |ui| {
                                if optional {
                                    ui.selectable_value(&mut m[slot], -1, tr!("anki.none"));
                                }
                                for (i, f) in fields.iter().enumerate() {
                                    ui.selectable_value(&mut m[slot], i as i64, f);
                                }
                            });
                            ui.end_row();
                        }
                    });
                    let sample = &t["samples"][0];
                    if sample.is_array() {
                        let get = |i: i64| if i < 0 { String::new() } else { sample[i as usize].as_str().unwrap_or("").to_string() };
                        let w = get(m[0]);
                        let tr_ = get(m[1]);
                        egui::Frame::new().fill(p.surface2).corner_radius(6.0).inner_margin(8.0).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(format!(
                                "{} — {}",
                                if w.is_empty() { tr!("anki.empty") } else { w },
                                if tr_.is_empty() { tr!("anki.empty") } else { tr_ }
                            ));
                            let s = get(m[2]);
                            if !s.is_empty() {
                                ui.label(RichText::new(s).size(12.0).color(p.text2));
                            }
                        });
                    }
                    ui.add_space(8.0);
                }
                ui.label(tr!("anki.language"));
                let ln = if self.lang.is_empty() { tr!("anki.detect") } else { lang::name(&self.lang) };
                egui::ComboBox::from_id_salt("anki-lang").selected_text(ln).width(260.0).show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.lang, String::new(), tr!("anki.detect"));
                    for l in lang::LEARN {
                        ui.selectable_value(&mut self.lang, l.to_string(), lang::name(l));
                    }
                });
                ui.add_space(8.0);
                ui.label(tr!("anki.addTo"));
                let tn = match self.target {
                    Target::New => tr!("anki.newList"),
                    Target::List(id) => lists.iter().find(|l| l.id == id).map(|l| l.name.clone()).unwrap_or_default(),
                };
                egui::ComboBox::from_id_salt("anki-target").selected_text(tn).width(260.0).show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.target, Target::New, tr!("anki.newList"));
                    for l in lists {
                        ui.selectable_value(&mut self.target, Target::List(l.id), &l.name);
                    }
                });
                if self.target == Target::New {
                    ui.add(egui::TextEdit::singleline(&mut self.list_name).hint_text(tr!("anki.listName")).desired_width(260.0));
                }
                let studied = self.deck["studied"].as_i64().unwrap_or(0);
                if studied > 0 {
                    ui.add_space(8.0);
                    ui.checkbox(&mut self.keep, tr!("anki.keep"));
                    ui.label(RichText::new(tr!("anki.keepHint", count = studied)).size(12.0).color(p.text2));
                }
                if let Some(e) = &self.error {
                    ui.add_space(6.0);
                    widgets::notice(ui, p, false, e);
                }
            });
            ui.add_space(12.0);
            let mut keep = true;
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let can = !busy && !(self.target == Target::New && self.list_name.trim().is_empty());
                let label = if busy { tr!("anki.importing") } else { tr!("anki.import", count = total) };
                if ui.add_enabled(can, egui::Button::new(RichText::new(label).color(p.on_accent)).fill(p.accent)).clicked() {
                    self.error = None;
                    let maps: serde_json::Map<String, Value> = self
                        .maps
                        .iter()
                        .map(|(id, m)| (id.to_string(), json!({ "word": m[0], "translation": m[1], "sentence": m[2] })))
                        .collect();
                    let opts = json!({
                        "decks": self.deck_id.map(|d| json!([d])).unwrap_or(Value::Null),
                        "maps": maps,
                        "listId": match self.target { Target::New => Value::Null, Target::List(id) => json!(id) },
                        "listName": if self.list_name.trim().is_empty() { "Anki".to_string() } else { self.list_name.trim().to_string() },
                        "lang": if self.lang.is_empty() { "auto".to_string() } else { self.lang.clone() },
                        "keepProgress": self.keep,
                    });
                    bg::run_blocking("anki-import", move || Ok(crate::commands::anki_import(bg::state(), opts)));
                }
                if ui.button(tr!("common.cancel")).clicked() {
                    keep = false;
                }
            });
            keep
        });
        if !open && !busy {
            result = Some(None);
        }
        result
    }
}
