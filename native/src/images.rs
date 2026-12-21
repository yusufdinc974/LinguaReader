// Comics and pictures as pages: a CBZ/ZIP of images, or one image file
// (src/lib/document.ts). Their text comes from text recognition.

use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

const IMAGE_EXT: [&str; 7] = ["png", "jpg", "jpeg", "webp", "gif", "bmp", "avif"];
/// The first page is shown about as wide as a book page (in PDF points).
const PAGE_WIDTH: f32 = 600.0;

enum Src {
    File(PathBuf),
    Zip(zip::ZipArchive<std::fs::File>),
}

pub struct Images {
    src: Src,
    names: Vec<String>,
    sizes: Vec<Option<(u32, u32)>>,
    /// Page units per image pixel
    unit: f32,
}

pub fn is_image(path: &str) -> bool {
    ext(path).map(|e| IMAGE_EXT.contains(&e.as_str())).unwrap_or(false)
}

fn ext(path: &str) -> Option<String> {
    Path::new(path).extension().map(|e| e.to_string_lossy().to_ascii_lowercase())
}

/// "page2" before "page10".
pub fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, _) => return std::cmp::Ordering::Less,
            (_, None) => return std::cmp::Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let mut n1 = String::new();
                while let Some(c) = x.peek().copied().filter(char::is_ascii_digit) {
                    n1.push(c);
                    x.next();
                }
                let mut n2 = String::new();
                while let Some(d) = y.peek().copied().filter(char::is_ascii_digit) {
                    n2.push(d);
                    y.next();
                }
                let (t1, t2) = (n1.trim_start_matches('0'), n2.trim_start_matches('0'));
                let o = t1.len().cmp(&t2.len()).then(t1.cmp(t2));
                if o != std::cmp::Ordering::Equal {
                    return o;
                }
            }
            (Some(c), Some(d)) => {
                let o = c.to_lowercase().cmp(d.to_lowercase());
                if o != std::cmp::Ordering::Equal {
                    return o;
                }
                x.next();
                y.next();
            }
        }
    }
}

impl Images {
    pub fn open(path: &str) -> Result<Self, String> {
        let (src, mut names) = if is_image(path) {
            (Src::File(PathBuf::from(path)), vec![crate::ui::file_name(path)])
        } else {
            let f = std::fs::File::open(path).map_err(|e| e.to_string())?;
            let zip = zip::ZipArchive::new(f).map_err(|_| "This archive could not be read.".to_string())?;
            let names: Vec<String> = zip
                .file_names()
                .filter(|n| is_image(n) && !n.starts_with("__MACOSX/") && !n.split('/').any(|p| p.starts_with('.')))
                .map(String::from)
                .collect();
            (Src::Zip(zip), names)
        };
        names.sort_by(|a, b| natural_cmp(a, b));
        if names.is_empty() {
            return Err("This archive has no images.".into());
        }
        let mut me = Self { sizes: vec![None; names.len()], names, src, unit: 1.0 };
        let (w, _) = me.pixel_size(0).ok_or("This image could not be read.")?;
        me.unit = PAGE_WIDTH / w.max(1) as f32;
        Ok(me)
    }

    pub fn len(&self) -> usize {
        self.names.len()
    }

    fn bytes(&mut self, i: usize, limit: Option<u64>) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        match &mut self.src {
            Src::File(p) => {
                let f = std::fs::File::open(p).ok()?;
                match limit {
                    Some(l) => f.take(l).read_to_end(&mut out).ok()?,
                    None => std::io::BufReader::new(f).read_to_end(&mut out).ok()?,
                };
            }
            Src::Zip(z) => {
                let f = z.by_name(self.names.get(i)?).ok()?;
                if f.size() > 200 << 20 {
                    return None;
                }
                match limit {
                    Some(l) => f.take(l).read_to_end(&mut out).ok()?,
                    None => {
                        let mut f = f;
                        f.read_to_end(&mut out).ok()?
                    }
                };
            }
        }
        Some(out)
    }

    fn pixel_size(&mut self, i: usize) -> Option<(u32, u32)> {
        if let Some(s) = self.sizes.get(i).copied().flatten() {
            return Some(s);
        }
        let dims = |b: &[u8]| image::ImageReader::new(Cursor::new(b)).with_guessed_format().ok()?.into_dimensions().ok();
        // The header is enough for most files; some JPEGs need more
        let s = self.bytes(i, Some(256 << 10)).as_deref().and_then(dims).or_else(|| self.bytes(i, None).as_deref().and_then(dims))?;
        self.sizes[i] = Some(s);
        Some(s)
    }

    /// Page size in page units.
    pub fn size(&mut self, i: usize) -> (f32, f32) {
        let (w, h) = self.pixel_size(i).unwrap_or((600, 900));
        (w as f32 * self.unit, h as f32 * self.unit)
    }

    /// The picture, at most `max_w` pixels wide.
    pub fn decode(&mut self, i: usize, max_w: u32) -> Option<image::RgbaImage> {
        let b = self.bytes(i, None)?;
        let img = image::load_from_memory(&b).ok()?;
        let img = if img.width() > max_w {
            img.resize(max_w, ((img.height() as f64) * max_w as f64 / img.width() as f64).round() as u32, image::imageops::FilterType::Triangle)
        } else {
            img
        };
        Some(img.to_rgba8())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn natural() {
        let mut v = vec!["p10.jpg", "p2.jpg", "p1.jpg"];
        v.sort_by(|a, b| super::natural_cmp(a, b));
        assert_eq!(v, ["p1.jpg", "p2.jpg", "p10.jpg"]);
    }
}
