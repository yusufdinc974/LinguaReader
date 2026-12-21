// The Library (src/pages/Library.tsx): the due banner, "Continue reading"
// with the last book, and the recent books with their covers.

use crate::store::{Book, Store};
use crate::ui::{self, Palette};
use crate::widgets::{self, Answer, Confirm};
use crate::{bg, tr};
use eframe::egui::{self, vec2, Color32, FontFamily, RichText, Stroke};
use std::collections::HashMap;

pub enum Action {
    None,
    Open(String),
    Pick,
    Review,
    Changed,
}

#[derive(Default)]
pub struct LibraryState {
    covers: HashMap<String, Option<egui::TextureHandle>>,
    removing: Option<Book>,
    pub error: Option<String>,
}

/// First page or cover, small. Made on this thread (PDFium lives here), one per frame.
fn make_cover(ctx: &egui::Context, path: &str) -> Option<egui::TextureHandle> {
    let lower = path.to_lowercase();
    let img = if lower.ends_with(".pdf") {
        crate::pdf::Pdf::open(std::path::Path::new(path)).ok()?.render(0, 240)?
    } else if lower.ends_with(".epub") {
        crate::epub::Book::open(std::path::Path::new(path)).ok()?.cover_image(320)?
    } else {
        let mut im = crate::images::Images::open(path).ok()?;
        let r = im.decode(0, 240)?;
        egui::ColorImage::from_rgba_unmultiplied([r.width() as usize, r.height() as usize], r.as_raw())
    };
    Some(ctx.load_texture(format!("cover-{path}"), img, egui::TextureOptions::LINEAR))
}

fn progress_label(b: &Book) -> Option<String> {
    let n = b.page_count.filter(|n| *n > 0)?;
    let page = b.last_page.max(1);
    Some(if b.name.to_lowercase().ends_with(".epub") { tr!("library.chapterOf", n = page, total = n) } else { tr!("library.pageOf", n = page, total = n) })
}

fn cover(ui: &mut egui::Ui, p: &Palette, st: &LibraryState, b: &Book, size: egui::Vec2) {
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    ui.painter().rect_filled(rect, 4.0, p.surface2);
    match st.covers.get(&b.path) {
        Some(Some(t)) => {
            let s = t.size_vec2();
            let k = (size.x / s.x).max(size.y / s.y);
            let shown = s * k;
            // Fill the frame, cropped to the middle
            let uv_w = (size.x / shown.x).min(1.0);
            let uv_h = (size.y / shown.y).min(1.0);
            let uv = egui::Rect::from_center_size(egui::pos2(0.5, 0.5), vec2(uv_w, uv_h));
            ui.painter().image(t.id(), rect, uv, Color32::WHITE);
        }
        _ => {
            ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, "📄", egui::FontId::proportional(22.0), p.text3);
        }
    }
    ui.painter().rect_stroke(rect, 4.0, Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
}

pub fn page(ui: &mut egui::Ui, p: &Palette, st: &mut LibraryState, books: &[Book], store: &Store, due: usize) -> Action {
    let mut action = Action::None;
    let ctx = ui.ctx().clone();
    // One new cover per frame
    if let Some(b) = books.iter().take(16).find(|b| !st.covers.contains_key(&b.path)) {
        let t = if std::path::Path::new(&b.path).exists() { make_cover(&ctx, &b.path) } else { None };
        st.covers.insert(b.path.clone(), t);
        ctx.request_repaint();
    }
    let total: i64 = store.c().query_row("SELECT COUNT(*) FROM words", [], |r| r.get(0)).unwrap_or(0);

    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.label(RichText::new(tr!("library.title")).size(26.0).family(FontFamily::Name("serif".into())));
            let sub = if total == 0 { tr!("library.noWordsHint") } else { tr!("library.savedWords", count = total) };
            ui.label(RichText::new(sub).color(p.text2));
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui::primary(ui, p, &format!("📂 {}", tr!("library.openFile"))).clicked() {
                action = Action::Pick;
            }
        });
    });
    ui.add_space(14.0);
    if due > 0 {
        let r = egui::Frame::new().fill(p.accent.gamma_multiply(0.12)).corner_radius(8.0).inner_margin(egui::Margin::symmetric(14, 10)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui::dot(ui, p.accent, 4.0);
                ui.label(tr!("library.dueBanner", count = due, num = due));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new(format!("{} →", tr!("library.reviewNow"))).color(p.accent).strong());
                });
            });
        });
        if r.response.interact(egui::Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            action = Action::Review;
        }
        ui.add_space(14.0);
    }
    if let Some(e) = &st.error {
        widgets::notice(ui, p, false, e);
        ui.add_space(8.0);
    }
    if books.is_empty() {
        ui.add_space(50.0);
        ui.vertical_centered(|ui| {
            ui.label(RichText::new("📄").size(26.0).color(p.text3));
            ui.label(RichText::new(tr!("library.emptyTitle")).size(18.0).strong());
            ui.label(RichText::new(tr!("library.emptyBody")).color(p.text2));
            ui.add_space(10.0);
            if ui::primary(ui, p, &format!("📂 {}", tr!("library.chooseFile"))).clicked() {
                action = Action::Pick;
            }
        });
        return action;
    }
    let mut open = |b: &Book, st: &mut LibraryState| {
        if std::path::Path::new(&b.path).is_file() {
            st.error = None;
            Action::Open(b.path.clone())
        } else {
            st.error = Some(tr!("library.openFailed", name = b.name.clone()));
            Action::None
        }
    };
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        // Continue reading
        let latest = &books[0];
        ui.label(RichText::new(tr!("library.continueReading").to_uppercase()).size(11.5).color(p.text3).strong());
        ui.add_space(6.0);
        let r = egui::Frame::new().fill(p.surface).stroke(Stroke::new(1.0, p.border)).corner_radius(10.0).inner_margin(14.0).show(ui, |ui| {
            ui.set_width(ui.available_width().min(640.0));
            ui.horizontal(|ui| {
                cover(ui, p, st, latest, vec2(84.0, 116.0));
                ui.add_space(8.0);
                ui.vertical(|ui| {
                    ui.add(egui::Label::new(RichText::new(ui::display_name(&latest.name)).size(18.0).family(FontFamily::Name("serif".into()))).truncate());
                    let when = widgets::relative_day(&latest.last_opened).to_lowercase();
                    let mut sub = progress_label(latest).map(|s| format!("{s} · ")).unwrap_or_default();
                    sub.push_str(&tr!("library.opened", when = when));
                    ui.label(RichText::new(sub).size(12.5).color(p.text2));
                    if let Some(n) = latest.page_count.filter(|n| *n > 0) {
                        let frac = latest.last_page.max(1) as f32 / n as f32;
                        let (rect, _) = ui.allocate_exact_size(vec2(220.0, 3.0), egui::Sense::hover());
                        ui.painter().rect_filled(rect, 2.0, p.surface2);
                        ui.painter().rect_filled(egui::Rect::from_min_size(rect.min, vec2(rect.width() * frac.min(1.0), 3.0)), 2.0, p.accent);
                    }
                    ui.add_space(8.0);
                    let label = if latest.last_page > 1 { tr!("library.resume") } else { tr!("library.open") };
                    ui.label(RichText::new(format!("{label} →")).color(p.accent).strong());
                });
            });
        });
        let resp = r.response.interact(egui::Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        if resp.clicked() {
            action = open(latest, st);
        }
        resp.context_menu(|ui| {
            if ui.button(format!("🗑 {}", tr!("library.remove"))).clicked() {
                st.removing = Some(latest.clone());
                ui.close();
            }
        });

        // Recent
        if books.len() > 1 {
            ui.add_space(22.0);
            ui.label(RichText::new(tr!("library.recent").to_uppercase()).size(11.5).color(p.text3).strong());
            ui.add_space(6.0);
            let card_w = 150.0;
            let cols = ((ui.available_width() + 14.0) / (card_w + 14.0)).floor().max(1.0) as usize;
            egui::Grid::new("recent").spacing(vec2(14.0, 16.0)).show(ui, |ui| {
                for (i, b) in books.iter().skip(1).take(15).enumerate() {
                    let missing = !std::path::Path::new(&b.path).exists();
                    let r = ui.vertical(|ui| {
                        ui.set_width(card_w);
                        cover(ui, p, st, b, vec2(card_w, card_w * 1.38));
                        ui.add(egui::Label::new(RichText::new(ui::display_name(&b.name)).size(13.0)).truncate());
                        let sub = if missing {
                            RichText::new(tr!("reader.openFailed")).size(11.5).color(p.danger)
                        } else {
                            RichText::new(progress_label(b).unwrap_or_else(|| widgets::relative_day(&b.last_opened))).size(11.5).color(p.text3)
                        };
                        ui.add(egui::Label::new(sub).truncate());
                    });
                    let resp = r.response.interact(egui::Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(&b.name);
                    if resp.clicked() {
                        action = open(b, st);
                    }
                    resp.context_menu(|ui| {
                        if ui.button(format!("🗑 {}", tr!("library.remove"))).clicked() {
                            st.removing = Some(b.clone());
                            ui.close();
                        }
                    });
                    if (i + 1) % cols == 0 {
                        ui.end_row();
                    }
                }
            });
        }
    });
    if let Some(b) = st.removing.clone() {
        let c = Confirm { title: tr!("library.removeTitle"), message: tr!("library.removeMessage", name = b.name.clone()), label: tr!("library.removeConfirm") };
        match widgets::confirm(&ctx, p, &c) {
            Answer::Waiting => {}
            Answer::No => st.removing = None,
            Answer::Yes => {
                let _ = crate::commands::remove_recent_pdf(bg::state(), b.path.clone());
                st.covers.remove(&b.path);
                st.removing = None;
                action = Action::Changed;
            }
        }
    }
    action
}
