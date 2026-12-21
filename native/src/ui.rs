// Look and feel: the desktop app's colors (src/index.css), system fonts, and
// a few shared widgets.

use eframe::egui::{self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, Stroke, Visuals};
use std::sync::Arc;

#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: Color32,
    pub surface: Color32,
    pub surface2: Color32,
    pub border: Color32,
    pub text: Color32,
    pub text2: Color32,
    pub text3: Color32,
    pub accent: Color32,
    pub on_accent: Color32,
    pub danger: Color32,
    pub reader_bg: Color32,
}

const fn hex(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

pub const LIGHT: Palette = Palette {
    bg: hex(0xf6f5f2),
    surface: hex(0xffffff),
    surface2: hex(0xefeeea),
    border: hex(0xe2e0da),
    text: hex(0x1c1b19),
    text2: hex(0x5c5952),
    text3: hex(0x918d85),
    accent: hex(0x2f6b5a),
    on_accent: hex(0xffffff),
    danger: hex(0xb3412f),
    reader_bg: hex(0xe9e7e2),
};

pub const DARK: Palette = Palette {
    bg: hex(0x121211),
    surface: hex(0x1a1a18),
    surface2: hex(0x232220),
    border: hex(0x2b2a27),
    text: hex(0xecebe6),
    text2: hex(0xa8a59d),
    text3: hex(0x6f6c65),
    accent: hex(0x7cc0a9),
    on_accent: hex(0x0f1a16),
    danger: hex(0xe07a68),
    reader_bg: hex(0x0c0c0b),
};

pub fn palette(dark: bool) -> Palette {
    if dark {
        DARK
    } else {
        LIGHT
    }
}

/// Review levels: label and color, as in src/lib/words.ts.
pub const LEVELS: [(&str, u32); 5] = [
    ("New", 0xc8553d),
    ("Seen", 0xd08a3a),
    ("Learning", 0xc9a83b),
    ("Familiar", 0x5f9a5a),
    ("Known", 0x4f7fb0),
];

pub fn level_color(level: i64) -> Color32 {
    hex(LEVELS[(level.clamp(1, 5) - 1) as usize].1)
}

pub fn level_name(level: i64) -> &'static str {
    LEVELS[(level.clamp(1, 5) - 1) as usize].0
}

pub fn apply_theme(ctx: &egui::Context, dark: bool) {
    let p = palette(dark);
    let mut v = if dark { Visuals::dark() } else { Visuals::light() };
    v.panel_fill = p.bg;
    v.window_fill = p.surface;
    v.extreme_bg_color = p.surface2;
    v.faint_bg_color = p.surface2;
    v.override_text_color = Some(p.text);
    v.hyperlink_color = p.accent;
    v.selection.bg_fill = p.accent.gamma_multiply(0.35);
    v.selection.stroke = Stroke::new(1.0, p.accent);
    v.window_stroke = Stroke::new(1.0, p.border);
    v.window_corner_radius = CornerRadius::same(10);
    v.menu_corner_radius = CornerRadius::same(8);
    for w in [
        &mut v.widgets.noninteractive,
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.corner_radius = CornerRadius::same(6);
    }
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, p.text2);
    v.widgets.inactive.weak_bg_fill = p.surface2;
    v.widgets.inactive.bg_fill = p.surface2;
    v.widgets.inactive.fg_stroke = Stroke::new(1.0, p.text);
    v.widgets.hovered.weak_bg_fill = p.border;
    v.widgets.hovered.bg_fill = p.border;
    v.widgets.hovered.bg_stroke = Stroke::NONE;
    v.widgets.active.weak_bg_fill = p.accent.gamma_multiply(0.5);
    v.widgets.active.bg_fill = p.accent.gamma_multiply(0.5);
    v.widgets.open.weak_bg_fill = p.border;
    ctx.all_styles_mut(|s| {
        s.visuals = v.clone();
        s.spacing.button_padding = egui::vec2(10.0, 5.0);
        s.spacing.item_spacing = egui::vec2(8.0, 6.0);
        s.spacing.interact_size.y = 26.0;
        use egui::{FontId, TextStyle};
        s.text_styles.insert(TextStyle::Body, FontId::proportional(14.0));
        s.text_styles.insert(TextStyle::Button, FontId::proportional(14.0));
        s.text_styles.insert(TextStyle::Small, FontId::proportional(11.5));
        s.text_styles.insert(TextStyle::Heading, FontId::proportional(22.0));
    });
}

fn first_existing(paths: &[&str]) -> Option<Vec<u8>> {
    paths.iter().find_map(|p| std::fs::read(p).ok())
}

fn windows_fonts() -> String {
    std::env::var("WINDIR")
        .map(|w| format!("{w}\\Fonts\\"))
        .unwrap_or_else(|_| "C:\\Windows\\Fonts\\".into())
}

/// The system's UI and serif fonts. Chinese, Japanese and Korean fonts are large
/// (10 to 20 MB each) so they're only loaded once a book needs them.
pub fn base_fonts() -> FontDefinitions {
    let mut defs = FontDefinitions::default();
    let w = windows_fonts();
    let ui = first_existing(&[
        &format!("{w}segoeui.ttf"),
        "/System/Library/Fonts/SFNS.ttf",
        "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
        "/usr/share/fonts/noto/NotoSans-Regular.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/TTF/DejaVuSans.ttf",
    ]);
    let serif = first_existing(&[
        &format!("{w}georgia.ttf"),
        "/System/Library/Fonts/Supplemental/Georgia.ttf",
        "/usr/share/fonts/truetype/noto/NotoSerif-Regular.ttf",
        "/usr/share/fonts/noto/NotoSerif-Regular.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSerif.ttf",
        "/usr/share/fonts/TTF/DejaVuSerif.ttf",
    ]);
    let symbols = first_existing(&[&format!("{w}seguisym.ttf")]);
    if let Some(b) = ui {
        defs.font_data.insert("ui".into(), Arc::new(FontData::from_owned(b)));
        defs.families.get_mut(&FontFamily::Proportional).unwrap().insert(0, "ui".into());
    }
    let mut serif_fam = vec![];
    if let Some(b) = serif {
        defs.font_data.insert("serif".into(), Arc::new(FontData::from_owned(b)));
        serif_fam.push("serif".to_string());
    }
    serif_fam.extend(defs.families[&FontFamily::Proportional].iter().cloned());
    if let Some(b) = symbols {
        defs.font_data.insert("symbols".into(), Arc::new(FontData::from_owned(b)));
        defs.families.get_mut(&FontFamily::Proportional).unwrap().push("symbols".into());
        serif_fam.push("symbols".into());
    }
    // Arrows and shapes that only the monospace font has
    defs.families.get_mut(&FontFamily::Proportional).unwrap().push("Hack".into());
    serif_fam.push("Hack".into());
    defs.families.insert(FontFamily::Name("serif".into()), serif_fam);
    defs
}

/// Adds Chinese/Japanese/Korean fallback fonts. Returns false if none was found.
pub fn add_cjk_fonts(defs: &mut FontDefinitions) -> bool {
    let w = windows_fonts();
    let mut found = false;
    for (name, paths) in [
        (
            "cjk-ja",
            vec![
                format!("{w}YuGothR.ttc"),
                format!("{w}msgothic.ttc"),
                "/System/Library/Fonts/Hiragino Sans GB.ttc".into(),
            ],
        ),
        (
            "cjk-zh",
            vec![
                format!("{w}msyh.ttc"),
                format!("{w}simsun.ttc"),
                "/System/Library/Fonts/PingFang.ttc".into(),
                "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc".into(),
                "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc".into(),
                "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc".into(),
            ],
        ),
        ("cjk-ko", vec![format!("{w}malgun.ttf"), "/System/Library/Fonts/AppleSDGothicNeo.ttc".into()]),
    ] {
        let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
        if let Some(b) = first_existing(&refs) {
            defs.font_data.insert(name.into(), Arc::new(FontData::from_owned(b)));
            for fam in [FontFamily::Proportional, FontFamily::Name("serif".into())] {
                defs.families.get_mut(&fam).unwrap().push(name.into());
            }
            found = true;
        }
    }
    found
}

pub fn has_cjk(s: &str) -> bool {
    s.chars()
        .any(|c| crate::text::no_spaces(c) && !matches!(c as u32, 0x0E00..=0x0E7F) || matches!(c as u32, 0xAC00..=0xD7AF))
}

pub const LANGUAGES: [(&str, &str); 27] = [
    ("en", "English"),
    ("fr", "French"),
    ("de", "German"),
    ("it", "Italian"),
    ("pl", "Polish"),
    ("pt", "Portuguese"),
    ("es", "Spanish"),
    ("tr", "Turkish"),
    ("uk", "Ukrainian"),
    ("vi", "Vietnamese"),
    ("nl", "Dutch"),
    ("sv", "Swedish"),
    ("da", "Danish"),
    ("no", "Norwegian"),
    ("fi", "Finnish"),
    ("cs", "Czech"),
    ("ro", "Romanian"),
    ("hu", "Hungarian"),
    ("id", "Indonesian"),
    ("ru", "Russian"),
    ("zh-CN", "Chinese (Simplified)"),
    ("zh-TW", "Chinese (Traditional)"),
    ("ja", "Japanese"),
    ("ko", "Korean"),
    ("ar", "Arabic"),
    ("el", "Greek"),
    ("bg", "Bulgarian"),
];

pub fn language_name(code: &str) -> &str {
    LANGUAGES.iter().find(|(c, _)| *c == code).map(|(_, n)| *n).unwrap_or(code)
}

/// A filled accent button.
pub fn primary(ui: &mut egui::Ui, p: &Palette, text: &str) -> egui::Response {
    ui.add(egui::Button::new(egui::RichText::new(text).color(p.on_accent)).fill(p.accent))
}

pub fn dot(ui: &mut egui::Ui, color: Color32, r: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(r * 2.0 + 2.0, r * 2.0 + 2.0), egui::Sense::hover());
    ui.painter().circle_filled(rect.center(), r, color);
}

pub fn file_name(path: &str) -> String {
    std::path::Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string())
}

/// "Book.pdf" → "Book"
pub fn display_name(name: &str) -> String {
    let n = file_name(name);
    match n.rsplit_once('.') {
        Some((stem, ext)) if ["pdf", "epub"].contains(&ext.to_ascii_lowercase().as_str()) && !stem.is_empty() => stem.to_string(),
        _ => n,
    }
}
