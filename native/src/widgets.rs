// Small pieces shared by the pages: dialogs, notices, the speak button.

use crate::ui::Palette;
use crate::{bg, lang, speech, tr};
use eframe::egui::{self, vec2, Color32, RichText, Stroke};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Another part of the interface asked to open Settings (at a section).
pub static OPEN_SETTINGS: Mutex<Option<&'static str>> = Mutex::new(None);

pub fn open_settings(section: &'static str) {
    *OPEN_SETTINGS.lock().unwrap() = Some(section);
}

/// A dialog with a title, a body and buttons at the bottom. Returns false when it should close.
pub fn dialog(ctx: &egui::Context, id: &str, title: &str, width: f32, body: impl FnOnce(&mut egui::Ui) -> bool) -> bool {
    let mut keep = true;
    let r = egui::Modal::new(egui::Id::new(id)).show(ctx, |ui| {
        ui.set_width(width);
        ui.label(RichText::new(title).size(17.0).strong());
        ui.add_space(10.0);
        keep = body(ui);
    });
    keep && !r.should_close()
}

pub struct Confirm {
    pub title: String,
    pub message: String,
    pub label: String,
}

pub enum Answer {
    Waiting,
    Yes,
    No,
}

pub fn confirm(ctx: &egui::Context, p: &Palette, c: &Confirm) -> Answer {
    let mut a = Answer::Waiting;
    let open = dialog(ctx, "confirm", &c.title, 380.0, |ui| {
        ui.label(RichText::new(&c.message).color(p.text2));
        ui.add_space(14.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.add(egui::Button::new(RichText::new(&c.label).color(Color32::WHITE)).fill(p.danger)).clicked() {
                a = Answer::Yes;
            }
            if ui.button(tr!("common.cancel")).clicked() {
                a = Answer::No;
            }
        });
        true
    });
    if !open && matches!(a, Answer::Waiting) {
        a = Answer::No;
    }
    a
}

/// A short message at the bottom of the window that goes away by itself.
#[derive(Default)]
pub struct Toast(Option<(String, Instant)>);

impl Toast {
    pub fn show(&mut self, msg: impl Into<String>) {
        self.0 = Some((msg.into(), Instant::now()));
    }
    pub fn ui(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some((msg, at)) = &self.0 else { return };
        if at.elapsed() > Duration::from_secs(3) {
            self.0 = None;
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(250));
        egui::Area::new(egui::Id::new("toast"))
            .anchor(egui::Align2::CENTER_BOTTOM, vec2(0.0, -24.0))
            .order(egui::Order::Tooltip)
            .show(ctx, |ui| {
                egui::Frame::new().fill(p.text).corner_radius(8.0).inner_margin(egui::Margin::symmetric(14, 8)).show(ui, |ui| {
                    ui.label(RichText::new(msg.as_str()).color(p.bg));
                });
            });
    }
}

/// An ok or error notice inside a panel.
pub fn notice(ui: &mut egui::Ui, p: &Palette, ok: bool, text: &str) {
    let (fg, bg) = if ok { (p.accent, p.accent.gamma_multiply(0.15)) } else { (p.danger, p.danger.gamma_multiply(0.15)) };
    egui::Frame::new().fill(bg).corner_radius(6.0).inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| {
        ui.label(RichText::new(format!("{} {text}", if ok { "✔" } else { "⚠" })).color(fg));
    });
}

/// A plain button without a frame, in a quiet color.
pub fn quiet(ui: &mut egui::Ui, p: &Palette, text: &str) -> egui::Response {
    ui.add(egui::Button::new(RichText::new(text).color(p.text2)).frame(false))
}

pub fn spinner_label(ui: &mut egui::Ui, busy: bool, text: &str) -> egui::Response {
    if busy {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.add_enabled(false, egui::Button::new(text))
        })
        .inner
    } else {
        ui.button(text)
    }
}

pub fn section(ui: &mut egui::Ui, p: &Palette, title: &str, hint: Option<&str>) {
    ui.add_space(14.0);
    ui.label(RichText::new(title).size(14.5).strong());
    if let Some(h) = hint {
        ui.label(RichText::new(h).size(12.5).color(p.text2));
    }
    ui.add_space(6.0);
}

// ---------------------------------------------------------------- speak button

#[derive(Clone)]
struct Hint(String, Instant);

/// A speaker button that reads `text` aloud, with a hint when no voice is installed.
/// `press` also plays it (a keyboard shortcut); `auto` plays when `text` changes.
pub fn speak_button(ui: &mut egui::Ui, p: &Palette, salt: impl std::hash::Hash + std::fmt::Debug, text: &str, hints: &[&str], context: &str, size: f32, press: bool) {
    let id = ui.id().with(("speak", salt));
    let key = format!("speak:{:?}", id);
    let busy = bg::busy(&key);
    let r = ui
        .add(egui::Button::new(RichText::new(if busy { "…" } else { "🔊" }).size(size).color(p.text3)).frame(false))
        .on_hover_text(tr!("speak.listen"));
    if r.clicked() || press {
        let l = lang::word_lang(text, context, hints);
        speech::speak(&key, text, l, 0.9);
    }
    if let Some(Ok(v)) = bg::take(&key) {
        let hint = match speech::outcome(&v) {
            speech::Outcome::Ok => None,
            speech::Outcome::NoLang => Some(tr!("speak.noLang")),
            speech::Outcome::NoVoice(l) => Some(tr!("speak.noVoice", language = lang::name(&l))),
            speech::Outcome::Failed(m) if m.is_empty() => Some(tr!("speak.failed")),
            speech::Outcome::Failed(m) => Some(tr!("speak.failedWith", error = m)),
        };
        ui.data_mut(|d| match hint {
            Some(h) => {
                d.insert_temp(id, Hint(h, Instant::now()));
            }
            None => d.remove::<Hint>(id),
        });
    }
    if let Some(Hint(h, at)) = ui.data(|d| d.get_temp::<Hint>(id)) {
        if at.elapsed() > Duration::from_secs(6) {
            ui.data_mut(|d| d.remove::<Hint>(id));
        } else {
            ui.ctx().request_repaint_after(Duration::from_millis(500));
            egui::Area::new(id.with("hint"))
                .fixed_pos(r.rect.left_bottom() + vec2(0.0, 4.0))
                .order(egui::Order::Tooltip)
                .show(ui.ctx(), |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        ui.set_max_width(260.0);
                        ui.label(RichText::new(&h).size(12.5));
                        if ui.link(tr!("speak.voiceSettings")).clicked() {
                            open_settings("pronunciation");
                            ui.data_mut(|d| d.remove::<Hint>(id));
                        }
                    });
                });
        }
    }
}

/// A color swatch button.
pub fn swatch(ui: &mut egui::Ui, color: Color32, selected: bool, p: &Palette) -> egui::Response {
    let (rect, r) = ui.allocate_exact_size(vec2(24.0, 24.0), egui::Sense::click());
    ui.painter().circle_filled(rect.center(), 9.0, color);
    if selected {
        ui.painter().circle_stroke(rect.center(), 11.5, Stroke::new(2.0, p.text));
    }
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub fn hex(c: &str) -> Color32 {
    let v = crate::text::parse_hex(c);
    Color32::from_rgb(v[0], v[1], v[2])
}

/// "Today", "Yesterday", "3 days ago".
pub fn relative_day(ts: &str) -> String {
    let Some(d) = crate::srs::parse_date(Some(ts)) else { return String::new() };
    let local = d.with_timezone(&chrono::Local).date_naive();
    let today = chrono::Local::now().date_naive();
    let days = (today - local).num_days();
    match days {
        ..=0 => tr!("library.today"),
        1 => tr!("library.yesterday"),
        n => tr!("library.daysAgo", count = n),
    }
}
