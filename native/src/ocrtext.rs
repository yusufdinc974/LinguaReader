// Recognised text (OCR) turned into the same per-char boxes as a PDF page's
// text, so taps, drags and highlights work the same (src/lib/ocrLayer.ts).

use crate::pdf::PageText;
use serde_json::Value;

/// `page` is the shared module's OcrPage; boxes come out as fractions of the page.
pub fn page_text(page: &Value) -> PageText {
    let mut out = PageText { chars: Vec::new(), boxes: Vec::new() };
    let pw = page["width"].as_f64().unwrap_or(1.0).max(1.0);
    let ph = page["height"].as_f64().unwrap_or(1.0).max(1.0);
    let lines = page["lines"].as_array().cloned().unwrap_or_default();
    for (n, line) in lines.iter().enumerate() {
        if n > 0 {
            out.chars.push('\n');
            out.boxes.push(None);
        }
        let cps: Vec<char> = line["text"].as_str().unwrap_or("").chars().collect();
        if cps.is_empty() {
            continue;
        }
        let f = |k: &str| line[k].as_f64().unwrap_or(0.0);
        let (cx, cy, len, thick, angle) = (f("cx"), f("cy"), f("len"), f("thick"), f("angle"));
        let vertical = line["vertical"] == true;
        let rtl = line["rtl"] == true;
        let raw: Vec<f64> = line["cuts"].as_array().map(|a| a.iter().filter_map(Value::as_f64).collect()).unwrap_or_default();
        let cuts: Vec<f64> = if raw.len() == cps.len() + 1 { raw } else { (0..=cps.len()).map(|i| i as f64 / cps.len() as f64).collect() };
        let (cos, sin) = (angle.cos(), angle.sin());
        // Along the reading direction, and across it
        let u = if vertical { (-sin, cos) } else { (cos, sin) };
        let v = if vertical { (-cos, -sin) } else { (-sin, cos) };
        let (sx, sy) = (cx - u.0 * len / 2.0, cy - u.1 * len / 2.0);
        for (i, c) in cps.iter().enumerate() {
            let (mut p0, mut p1) = (cuts[i], cuts[i + 1]);
            if rtl {
                (p0, p1) = (1.0 - p1, 1.0 - p0);
            }
            let b = if c.is_whitespace() || (p1 - p0) * len <= 0.5 {
                None
            } else {
                // The char's rectangle: from p0 to p1 along the line, `thick` across it
                let corner = |p: f64, s: f64| (sx + u.0 * p * len + v.0 * s * thick / 2.0, sy + u.1 * p * len + v.1 * s * thick / 2.0);
                let pts = [corner(p0, -1.0), corner(p0, 1.0), corner(p1, -1.0), corner(p1, 1.0)];
                let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
                for (x, y) in pts {
                    x0 = x0.min(x);
                    y0 = y0.min(y);
                    x1 = x1.max(x);
                    y1 = y1.max(y);
                }
                Some([(x0 / pw) as f32, (y0 / ph) as f32, (x1 / pw) as f32, (y1 / ph) as f32])
            };
            out.chars.push(*c);
            out.boxes.push(b);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn horizontal_line() {
        let page = serde_json::json!({ "width": 100, "height": 50, "script": "v6", "lines": [
            { "text": "ab", "conf": 1, "vertical": false, "cx": 50, "cy": 10, "len": 40, "thick": 10, "angle": 0, "cuts": [0, 0.5, 1], "block": 0 }
        ]});
        let t = super::page_text(&page);
        assert_eq!(t.chars, vec!['a', 'b']);
        let b = t.boxes[0].unwrap();
        assert!((b[0] - 0.3).abs() < 1e-4 && (b[2] - 0.5).abs() < 1e-4 && (b[1] - 0.1).abs() < 1e-4 && (b[3] - 0.3).abs() < 1e-4);
    }
}
