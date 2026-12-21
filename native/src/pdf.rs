// PDF pages through PDFium (the PDF engine in Chrome), loaded at run time from
// pdfium.dll / libpdfium.so / libpdfium.dylib next to the program. Pages are
// rendered to bitmaps one at a time; the file is read on demand, not loaded whole.

use eframe::egui::ColorImage;
use pdfium_render::prelude::*;
use std::cell::OnceCell;
use std::path::Path;

thread_local! {
    // PDFium is used from the interface thread only
    static PDFIUM: OnceCell<Result<&'static Pdfium, String>> = const { OnceCell::new() };
}

fn pdfium() -> Result<&'static Pdfium, String> {
    PDFIUM.with(|cell| {
        cell.get_or_init(|| {
            let exe_dir = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_default();
            let bindings = Pdfium::bind_to_library(Pdfium::pdfium_platform_library_name_at_path(&exe_dir))
                .or_else(|_| Pdfium::bind_to_library(Pdfium::pdfium_platform_library_name_at_path(&exe_dir.join("resources"))))
                .or_else(|_| Pdfium::bind_to_system_library())
                .map_err(|e| format!("The PDF engine (PDFium) could not be loaded: {e}"))?;
            Ok(&*Box::leak(Box::new(Pdfium::new(bindings))))
        })
        .clone()
    })
}

/// A page's text: one entry per char, with its box as fractions of the page
/// (x0, y0, x1, y1 from the top left), or None for chars PDFium made up (spaces, line ends).
#[derive(Clone)]
pub struct PageText {
    pub chars: Vec<char>,
    pub boxes: Vec<Option<[f32; 4]>>,
}

pub struct Pdf {
    doc: PdfDocument<'static>,
    pub pages: usize,
}

impl Pdf {
    pub fn open(path: &Path) -> Result<Self, String> {
        let doc = pdfium()?.load_pdf_from_file(path, None).map_err(|e| match e {
            PdfiumError::PdfiumLibraryInternalError(PdfiumInternalError::PasswordError) => "This PDF is protected with a password.".to_string(),
            e => format!("This PDF could not be opened ({e})."),
        })?;
        let pages = doc.pages().len() as usize;
        Ok(Self { doc, pages })
    }

    fn page(&self, i: usize) -> Option<PdfPage<'_>> {
        self.doc.pages().get(i as PdfPageIndex).ok()
    }

    /// Width and height in points.
    pub fn size(&self, i: usize) -> (f32, f32) {
        self.doc
            .pages()
            .page_size(i as PdfPageIndex)
            .map(|r| (r.width().value, r.height().value))
            .unwrap_or((612.0, 792.0))
    }

    pub fn render(&self, i: usize, width_px: u32) -> Option<ColorImage> {
        let page = self.page(i)?;
        let cfg = PdfRenderConfig::new().set_target_width(width_px.clamp(16, 8000) as i32).render_form_data(true);
        let bmp = page.render_with_config(&cfg).ok()?;
        let (w, h) = (bmp.width() as usize, bmp.height() as usize);
        let rgba = bmp.as_rgba_bytes();
        Some(ColorImage::from_rgba_unmultiplied([w, h], &rgba))
    }

    /// The page as RGBA pixels on white, for text recognition.
    pub fn render_rgba(&self, i: usize, width_px: u32) -> Option<(Vec<u8>, usize, usize)> {
        let page = self.page(i)?;
        let cfg = PdfRenderConfig::new().set_target_width(width_px.clamp(16, 8000) as i32).render_form_data(true);
        let bmp = page.render_with_config(&cfg).ok()?;
        Some((bmp.as_rgba_bytes(), bmp.width() as usize, bmp.height() as usize))
    }

    pub fn text(&self, i: usize) -> PageText {
        let mut out = PageText {
            chars: Vec::new(),
            boxes: Vec::new(),
        };
        let Some(page) = self.page(i) else { return out };
        let (w, h) = (page.width().value.max(1.0), page.height().value.max(1.0));
        let Ok(text) = page.text() else { return out };
        for ch in text.chars().iter() {
            let Some(c) = ch.unicode_char() else { continue };
            let c = if c == '\r' { '\n' } else { c };
            if c == '\n' && out.chars.last() == Some(&'\n') {
                continue;
            }
            let generated = ch.is_generated().unwrap_or(false);
            let b = if generated || c.is_whitespace() {
                None
            } else {
                ch.loose_bounds()
                    .ok()
                    .map(|r| [r.left().value / w, 1.0 - r.top().value / h, r.right().value / w, 1.0 - r.bottom().value / h])
            };
            out.chars.push(c);
            out.boxes.push(b);
        }
        out
    }
}
