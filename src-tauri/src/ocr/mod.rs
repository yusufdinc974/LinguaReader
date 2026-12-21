// Text recognition for pages that are pictures (scans, manga, webtoons):
// the PaddleOCR pipeline (PP-OCRv6 / PP-OCRv5 ONNX models) on ONNX Runtime.
// Ported from electron/ocr/engine.ts; keep the two in step.
//   1. detect: a probability map of "text here", split into regions, each
//      fitted with its tightest rotated rectangle;
//   2. recognise: every region is cropped upright (vertical CJK columns are
//      turned on their side, as the models were trained), read with CTC, and
//      each character's position along the line is kept for the text layer.

pub mod geometry;
mod layout;
pub mod install;
pub mod service;

use geometry::{hull, min_area_rect, regions, sample_crop, Pt, RotRect};
use ort::session::{builder::GraphOptimizationLevel, Session};
use ort::value::Tensor;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::f64::consts::PI;
use std::path::PathBuf;
use std::sync::LazyLock;

const DET_MAX_SIDE: f64 = 1536.0;
const DET_THRESH: f64 = 0.2;
const BOX_THRESH: f64 = 0.45;
const UNCLIP: f64 = 1.4;
const REC_H: usize = 48;
const REC_BATCH: usize = 8;
const MIN_CONF: f64 = 0.5;

pub const SCRIPTS: [&str; 9] = ["v6", "cyrillic", "korean", "arabic", "greek", "thai", "devanagari", "tamil", "telugu"];
/// Bumped when models or post-processing change, so old cached results are redone.
pub const OCR_VERSION: i64 = 1;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct OcrLine {
    pub text: String,
    pub conf: f64,
    pub vertical: bool,
    pub cx: f64,
    pub cy: f64,
    pub len: f64,
    pub thick: f64,
    pub angle: f64,
    pub cuts: Vec<f64>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub rtl: Option<bool>,
    pub block: usize,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct OcrPage {
    pub width: usize,
    pub height: usize,
    pub script: String,
    pub lines: Vec<OcrLine>,
}

pub struct RgbaImage<'a> {
    pub data: &'a [u8],
    pub width: usize,
    pub height: usize,
}

static NATIVE: LazyLock<HashMap<&'static str, Regex>> = LazyLock::new(|| {
    [
        ("v6", r"[\p{Latin}\p{Han}\p{Hiragana}\p{Katakana}]"),
        ("cyrillic", r"\p{Cyrillic}"),
        ("korean", r"[\p{Hangul}\p{Han}]"),
        ("arabic", r"\p{Arabic}"),
        ("greek", r"\p{Greek}"),
        ("thai", r"\p{Thai}"),
        ("devanagari", r"\p{Devanagari}"),
        ("tamil", r"\p{Tamil}"),
        ("telugu", r"\p{Telugu}"),
    ]
    .into_iter()
    .map(|(k, v)| (k, Regex::new(v).unwrap()))
    .collect()
});
// Letters that belong to one script (not ー, 々 and other shared marks)
static LETTER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[\p{L}&&[^\p{Common}\p{Inherited}]]$").unwrap());

/// Share of letters in `script`'s own alphabet, counting letters in mixed-script words as foreign.
pub fn plausibility(text: &str, script: &str) -> f64 {
    let (mut letters, mut native) = (0usize, 0usize);
    let re = &NATIVE[script];
    let mut buf = [0u8; 4];
    for word in text.split(char::is_whitespace) {
        let ls: Vec<char> = word.chars().filter(|c| LETTER.is_match(c.encode_utf8(&mut buf))).collect();
        if ls.is_empty() {
            continue;
        }
        let n = ls.iter().filter(|c| re.is_match(c.encode_utf8(&mut [0u8; 4]))).count();
        letters += ls.len();
        // "Bсе" (Latin B + Cyrillic) is a misread, not a word
        if n == ls.len() {
            native += n;
        }
    }
    if letters == 0 { 0.0 } else { native as f64 / letters as f64 }
}

/// JavaScript's Math.round.
fn js_round(v: f64) -> f64 {
    (v + 0.5).floor()
}
fn round(v: f64, d: i32) -> f64 {
    let k = 10f64.powi(d);
    js_round(v * k) / k
}

struct Recogniser {
    session: Session,
    /// index 0 = CTC blank
    chars: Vec<String>,
    reverse: bool,
}

#[derive(Clone, Copy)]
pub struct BoxRead {
    rect: RotRect,
    vertical: bool,
    origin: Pt,
    dir_u: Pt,
    dir_v: Pt,
    len: f64,
    thick: f64,
}

struct Read {
    text: String,
    conf: f64,
    cuts: Vec<f64>,
}

pub struct OcrEngine {
    models: PathBuf,
    env: ort::environment::Environment,
    det: Option<Session>,
    recs: HashMap<String, Recogniser>,
}

type Res<T> = Result<T, String>;
fn e<E: std::fmt::Display>(x: E) -> String {
    x.to_string()
}

impl OcrEngine {
    pub fn new(env: ort::environment::Environment, models: PathBuf) -> Self {
        Self { models, env, det: None, recs: HashMap::new() }
    }

    fn session(&self, file: &str) -> Res<Session> {
        let bytes = std::fs::read(self.models.join(file)).map_err(|x| format!("{file}: {x}"))?;
        Session::builder(&self.env)
            .map_err(e)?
            .with_optimization_level(GraphOptimizationLevel::All)
            .map_err(e)?
            .commit_from_memory(&bytes)
            .map_err(e)
    }

    /// Reads all text in `img`. With script "auto" the best model is chosen from a
    /// sample of lines, trying `hint` (the script of the book so far) first.
    pub fn recognize(&mut self, img: &RgbaImage, script: &str, hint: &str) -> Res<OcrPage> {
        let boxes = self.detect(img)?;
        let mut chosen = if script == "auto" { hint.to_string() } else { script.to_string() };
        if script == "auto" && !boxes.is_empty() {
            chosen = self.pick_script(img, &boxes, hint)?;
        }
        let reads = self.read(img, &boxes, &chosen)?;
        let mut lines = vec![];
        for (b, r) in boxes.iter().zip(reads) {
            if r.text.trim().is_empty() || r.conf < MIN_CONF {
                continue;
            }
            lines.push(OcrLine {
                text: r.text,
                conf: round(r.conf, 3),
                vertical: b.vertical,
                cx: round(b.rect.cx, 1),
                cy: round(b.rect.cy, 1),
                len: round(b.len, 1),
                thick: round(b.thick, 1),
                angle: round(b.dir_u.y.atan2(b.dir_u.x) - if b.vertical { PI / 2.0 } else { 0.0 }, 4),
                cuts: r.cuts.iter().map(|c| round(*c, 4)).collect(),
                rtl: (chosen == "arabic").then_some(true),
                block: 0,
            });
        }
        Ok(OcrPage { width: img.width, height: img.height, script: chosen, lines: layout::arrange_lines(lines) })
    }

    /// Which model reads this page best: confidence times the share of what it
    /// read that is written in its own script (see engine.ts).
    fn pick_script(&mut self, img: &RgbaImage, boxes: &[BoxRead], first: &str) -> Res<String> {
        let mut sample: Vec<BoxRead> = boxes.to_vec();
        sample.sort_by(|a, b| (b.len * b.thick).partial_cmp(&(a.len * a.thick)).unwrap_or(std::cmp::Ordering::Equal));
        sample.truncate(12);
        let score = |me: &mut Self, s: &str| -> Res<f64> {
            let reads: Vec<Read> = me.read(img, &sample, s)?.into_iter().filter(|r| !r.text.trim().is_empty()).collect();
            let chars: usize = reads.iter().map(|r| r.text.encode_utf16().count()).sum();
            if chars == 0 {
                return Ok(0.0);
            }
            let conf = reads.iter().map(|r| r.conf * r.text.encode_utf16().count() as f64).sum::<f64>() / chars as f64;
            let joined = reads.iter().map(|r| r.text.as_str()).collect::<Vec<_>>().join(" ");
            Ok(conf * plausibility(&joined, s))
        };
        let base = score(self, first)?;
        if base >= 0.95 {
            return Ok(first.to_string());
        }
        let (mut best, mut best_score) = (first.to_string(), base);
        for s in SCRIPTS.iter().filter(|x| **x != first) {
            let v = score(self, s)?;
            if v > best_score + 0.02 {
                best = s.to_string();
                best_score = v;
            }
        }
        Ok(best)
    }

    // ------------------------------------------------------------ detection

    pub fn detect(&mut self, img: &RgbaImage) -> Res<Vec<BoxRead>> {
        // Tall pages (webtoon strips) are detected in overlapping tiles.
        let tile_h = js_round(img.width as f64 * 1.5) as usize;
        if img.height as f64 <= tile_h as f64 * 1.4 {
            return Ok(self.detect_tile(img, 0, img.height)?.into_iter().map(to_box).collect());
        }
        let overlap = js_round(img.width as f64 * 0.3) as usize;
        let mut out = vec![];
        let mut y = 0;
        while y < img.height {
            let y1 = img.height.min(y + tile_h);
            let rects = self.detect_tile(img, y, y1)?;
            // Keep a box in the tile whose core contains its centre; the overlap belongs half to each.
            let lo = if y == 0 { f64::NEG_INFINITY } else { y as f64 + overlap as f64 / 2.0 };
            let hi = if y1 >= img.height { f64::INFINITY } else { y1 as f64 - overlap as f64 / 2.0 };
            out.extend(rects.into_iter().filter(|r| r.cy >= lo && r.cy < hi).map(to_box));
            if y1 >= img.height {
                break;
            }
            y += tile_h - overlap;
        }
        Ok(out)
    }

    fn detect_tile(&mut self, img: &RgbaImage, top: usize, bottom: usize) -> Res<Vec<RotRect>> {
        if self.det.is_none() {
            self.det = Some(self.session("det.onnx")?);
        }
        let src_h = bottom - top;
        let k = (DET_MAX_SIDE / (img.width.max(src_h) as f64)).min(1.0);
        let w = 32usize.max((js_round(img.width as f64 * k / 32.0) * 32.0) as usize);
        let h = 32usize.max((js_round(src_h as f64 * k / 32.0) * 32.0) as usize);
        let mut input = vec![0f32; 3 * w * h];
        const MEAN: [f64; 3] = [0.485, 0.456, 0.406];
        const STD: [f64; 3] = [0.229, 0.224, 0.225];
        let sx = img.width as f64 / w as f64;
        let sy = src_h as f64 / h as f64;
        let data = img.data;
        let iw = img.width;
        for y in 0..h {
            let fy = ((y as f64 + 0.5) * sy - 0.5).max(0.0).min((src_h - 1) as f64);
            let y0 = fy.floor() as usize;
            let y1 = (y0 + 1).min(src_h - 1);
            let ay = fy - y0 as f64;
            for x in 0..w {
                let fx = ((x as f64 + 0.5) * sx - 0.5).max(0.0).min((iw - 1) as f64);
                let x0 = fx.floor() as usize;
                let x1 = (x0 + 1).min(iw - 1);
                let ax = fx - x0 as f64;
                let (i00, i10) = (((top + y0) * iw + x0) * 4, ((top + y0) * iw + x1) * 4);
                let (i01, i11) = (((top + y1) * iw + x0) * 4, ((top + y1) * iw + x1) * 4);
                for c in 0..3 {
                    let s = 2 - c; // the models expect BGR
                    let v = (data[i00 + s] as f64 * (1.0 - ax) + data[i10 + s] as f64 * ax) * (1.0 - ay) + (data[i01 + s] as f64 * (1.0 - ax) + data[i11 + s] as f64 * ax) * ay;
                    input[c * w * h + y * w + x] = ((v / 255.0 - MEAN[c]) / STD[c]) as f32;
                }
            }
        }
        let session = self.det.as_mut().unwrap();
        let in_name = session.inputs()[0].name().to_string();
        let tensor = Tensor::from_array(([1usize, 3, h, w], input)).map_err(e)?;
        let out = session.run(ort::inputs![in_name => tensor]).map_err(e)?;
        let (shape, prob) = out[0].try_extract_tensor::<f32>().map_err(e)?;
        let (ph, pw) = (shape[2] as usize, shape[3] as usize);
        let mask: Vec<u8> = prob.iter().map(|p| (*p as f64 > DET_THRESH) as u8).collect();

        let mut rects = vec![];
        let (to_x, to_y) = (img.width as f64 / pw as f64, src_h as f64 / ph as f64);
        for reg in regions(&mask, prob, pw, ph, 4) {
            if reg.score < BOX_THRESH {
                continue;
            }
            let r = min_area_rect(&hull(&reg.pixels, pw));
            if r.w.min(r.h) < 3.0 {
                continue;
            }
            // DB "unclip": the map marks a shrunk text kernel; grow it back.
            let d = (r.w * r.h * UNCLIP) / (2.0 * (r.w + r.h));
            let (rw, rh) = (r.w + 2.0 * d, r.h + 2.0 * d);
            if rw.min(rh) < 5.0 {
                continue;
            }
            // Back to image pixels (axes may scale differently by a hair; use the rotated axes).
            let (c, s) = (r.angle.cos(), r.angle.sin());
            let (wx, wy) = (rw * c * to_x, rw * s * to_y);
            let (hx, hy) = (-rh * s * to_x, rh * c * to_y);
            rects.push(RotRect { cx: r.cx * to_x, cy: r.cy * to_y + top as f64, w: wx.hypot(wy), h: hx.hypot(hy), angle: wy.atan2(wx) });
        }
        Ok(rects)
    }

    // ---------------------------------------------------------- recognition

    fn recogniser(&mut self, script: &str) -> Res<&mut Recogniser> {
        if !self.recs.contains_key(script) {
            let session = self.session(&format!("rec-{script}.onnx"))?;
            let dict = std::fs::read_to_string(self.models.join(format!("rec-{script}.txt"))).map_err(e)?;
            // A leading empty line (the CTC blank), one character per line,
            // and the class after the last character is a space.
            let mut lines: Vec<String> = dict.replace('\r', "").split('\n').map(String::from).collect();
            if lines.last().map(|l| l.is_empty()).unwrap_or(false) {
                lines.pop();
            }
            if lines.first().map(|l| !l.is_empty()).unwrap_or(true) {
                lines.insert(0, String::new());
            }
            lines.push(" ".into());
            self.recs.insert(script.to_string(), Recogniser { session, chars: lines, reverse: script == "arabic" });
        }
        Ok(self.recs.get_mut(script).unwrap())
    }

    fn read(&mut self, img: &RgbaImage, boxes: &[BoxRead], script: &str) -> Res<Vec<Read>> {
        let rec = self.recogniser(script)?;
        let mut order: Vec<usize> = (0..boxes.len()).collect();
        order.sort_by(|&a, &b| (boxes[a].len / boxes[a].thick).partial_cmp(&(boxes[b].len / boxes[b].thick)).unwrap_or(std::cmp::Ordering::Equal));
        let mut out: Vec<Option<Read>> = (0..boxes.len()).map(|_| None).collect();
        for idx in order.chunks(REC_BATCH) {
            let ratios: Vec<f64> = idx.iter().map(|&i| (boxes[i].len / boxes[i].thick.max(1.0)).max(0.5)).collect();
            let max_ratio = ratios.iter().copied().fold(320.0 / REC_H as f64, f64::max);
            let big_w = (REC_H * 80).min(((REC_H as f64 * max_ratio / 8.0).ceil() * 8.0) as usize);
            let mut input = vec![0f32; idx.len() * 3 * REC_H * big_w];
            let mut widths = vec![];
            for (n, &i) in idx.iter().enumerate() {
                let b = &boxes[i];
                let w = 8usize.max(big_w.min((REC_H as f64 * ratios[n]).ceil() as usize));
                sample_crop(img.data, img.width, img.height, b.origin, b.dir_u, b.dir_v, w, REC_H, &mut input, n * 3 * REC_H * big_w, big_w);
                widths.push(w);
            }
            let in_name = rec.session.inputs()[0].name().to_string();
            let tensor = Tensor::from_array(([idx.len(), 3, REC_H, big_w], input)).map_err(e)?;
            let res = rec.session.run(ort::inputs![in_name => tensor]).map_err(e)?;
            let (shape, probs) = res[0].try_extract_tensor::<f32>().map_err(e)?;
            let (t, c) = (shape[1] as usize, shape[2] as usize);
            if c != rec.chars.len() {
                return Err(format!("rec-{script}: model has {c} classes, dictionary {}", rec.chars.len()));
            }
            for (n, &bi) in idx.iter().enumerate() {
                out[bi] = Some(decode(probs, n * t * c, t, c, &rec.chars, widths[n] as f64 / big_w as f64, rec.reverse));
            }
        }
        Ok(out.into_iter().map(|r| r.unwrap()).collect())
    }
}

/// Greedy CTC decode, with each character's position along the crop.
fn decode(p: &[f32], off: usize, t_len: usize, c_len: usize, chars: &[String], used: f64, reverse: bool) -> Read {
    let mut picked: Vec<(&str, usize, f64)> = vec![];
    let mut prev = 0;
    for t in 0..t_len {
        let (mut best, mut bp) = (0usize, -1f64);
        let base = off + t * c_len;
        for c in 0..c_len {
            let v = p[base + c] as f64;
            if v > bp {
                bp = v;
                best = c;
            }
        }
        if best != 0 && best != prev {
            picked.push((&chars[best], t, bp));
        }
        prev = best;
    }
    // Trim spaces at the ends
    while picked.first().map(|q| q.0 == " ").unwrap_or(false) {
        picked.remove(0);
    }
    while picked.last().map(|q| q.0 == " ").unwrap_or(false) {
        picked.pop();
    }
    if picked.is_empty() {
        return Read { text: String::new(), conf: 0.0, cuts: vec![] };
    }
    // Positions as fractions of the crop (the used part of the padded input)
    let conf = picked.iter().map(|q| q.2).sum::<f64>() / picked.len() as f64;
    // A "character" may be several code points; spread each over its slot.
    let mut pieces: Vec<(char, f64)> = vec![];
    for q in &picked {
        let centre = (((q.1 as f64 + 0.5) / t_len as f64) / used).min(1.0);
        pieces.extend(q.0.chars().map(|cp| (cp, centre)));
    }
    if reverse {
        pieces = reverse_rtl(pieces);
    }
    let cuts = cuts_from(&pieces.iter().map(|s| s.1).collect::<Vec<_>>(), reverse);
    Read { text: pieces.iter().map(|s| s.0).collect(), conf, cuts }
}

/// Boundaries between characters, from their centre positions.
fn cuts_from(centres: &[f64], rtl: bool) -> Vec<f64> {
    let n = centres.len();
    let c: Vec<f64> = if rtl { centres.iter().map(|x| 1.0 - x).collect() } else { centres.to_vec() };
    let mut gaps: Vec<f64> = (1..n).map(|i| (c[i] - c[i - 1]).abs()).collect();
    gaps.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let typical = if gaps.is_empty() { 0.5 } else { gaps[gaps.len() >> 1] };
    let mut cuts = vec![(c[0] - typical / 2.0).max(0.0)];
    for i in 1..n {
        cuts.push((c[i - 1] + c[i]) / 2.0);
    }
    cuts.push((c[n - 1] + typical / 2.0).min(1.0));
    // Monotonic, in [0, 1]
    for i in 1..cuts.len() {
        cuts[i] = cuts[i].max(cuts[i - 1]);
    }
    cuts
}

/// Arabic is read right to left but the model emits visual order: reverse it,
/// keeping runs of digits and Latin in their own order (as PaddleOCR does).
fn reverse_rtl(seq: Vec<(char, f64)>) -> Vec<(char, f64)> {
    let keep = |c: char| c.is_ascii_alphanumeric() || ":*./%+-".contains(c);
    let rev: Vec<(char, f64)> = seq.into_iter().rev().collect();
    let mut out = Vec::with_capacity(rev.len());
    let mut i = 0;
    while i < rev.len() {
        if !keep(rev[i].0) {
            out.push(rev[i]);
            i += 1;
            continue;
        }
        let mut j = i;
        while j < rev.len() && keep(rev[j].0) {
            j += 1;
        }
        out.extend(rev[i..j].iter().rev());
        i = j;
    }
    out
}

fn to_box(r: RotRect) -> BoxRead {
    let (c, s) = (r.angle.cos(), r.angle.sin());
    let ax = Pt { x: c, y: s }; // along w, left → right
    let ay = Pt { x: -s, y: c }; // along h, top → bottom
    let vertical = r.h / r.w.max(1.0) >= 1.5;
    let tl = Pt { x: r.cx - (ax.x * r.w) / 2.0 - (ay.x * r.h) / 2.0, y: r.cy - (ax.y * r.w) / 2.0 - (ay.y * r.h) / 2.0 };
    let scale = |p: Pt, k: f64| Pt { x: p.x * k, y: p.y * k };
    if !vertical {
        return BoxRead { rect: r, vertical, origin: tl, dir_u: scale(ax, r.w), dir_v: scale(ay, r.h), len: r.w, thick: r.h };
    }
    // A column: read top → bottom; the crop's rows run from the right edge leftwards.
    let tr = Pt { x: tl.x + ax.x * r.w, y: tl.y + ax.y * r.w };
    BoxRead { rect: r, vertical, origin: tr, dir_u: scale(ay, r.h), dir_v: scale(ax, -r.w), len: r.h, thick: r.w }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plausible() {
        assert_eq!(plausibility("Привет мир", "cyrillic"), 1.0);
        assert_eq!(plausibility("Bсе", "cyrillic"), 0.0);
        assert_eq!(plausibility("ー 123", "v6"), 0.0);
    }

    #[test]
    fn cuts_and_rtl() {
        assert_eq!(cuts_from(&[0.25, 0.75], false), vec![0.0, 0.5, 1.0]);
        let r: String = reverse_rtl("ab12س".chars().map(|c| (c, 0.0)).collect()).into_iter().map(|p| p.0).collect();
        assert_eq!(r, "سab12");
    }
}

#[cfg(test)]
mod parity {
    use super::*;
    use serde_json::Value;

    /// Compares with electron/ocr/engine.ts on the same pictures:
    /// OCR_PARITY=<folder with meta.json, *.rgba and js.json> LINGUAREADER_ORT=<libonnxruntime> cargo test ocr::parity -- --ignored --nocapture
    #[test]
    #[ignore]
    fn matches_js() {
        let dir = PathBuf::from(std::env::var("OCR_PARITY").unwrap());
        let meta: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("meta.json")).unwrap()).unwrap();
        let js: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("js.json")).unwrap()).unwrap();
        let env = ort::init_from(std::env::var("LINGUAREADER_ORT").unwrap()).unwrap().build().unwrap();
        let mut engine = OcrEngine::new(env, PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../resources/ocr"));
        let mut out = serde_json::Map::new();
        let (mut same_text, mut total, mut max_dx) = (0, 0, 0f64);
        for m in meta.as_array().unwrap() {
            let name = m["name"].as_str().unwrap();
            let data = std::fs::read(dir.join(format!("{name}.rgba"))).unwrap();
            let t = std::time::Instant::now();
            let page = engine.recognize(&RgbaImage { data: &data, width: m["width"].as_u64().unwrap() as usize, height: m["height"].as_u64().unwrap() as usize }, "auto", "v6").unwrap();
            let want: OcrPage = serde_json::from_value(js[name].clone()).unwrap();
            println!("{name}: {} ms, script {} vs {}, {} vs {} lines", t.elapsed().as_millis(), page.script, want.script, page.lines.len(), want.lines.len());
            assert_eq!(page.script, want.script, "{name}");
            for (a, b) in page.lines.iter().zip(&want.lines) {
                total += 1;
                if a.text == b.text {
                    same_text += 1;
                } else {
                    println!("  {:?}\n  {:?}", a.text, b.text);
                }
                max_dx = max_dx.max((a.cx - b.cx).abs()).max((a.cy - b.cy).abs());
            }
            out.insert(name.into(), serde_json::to_value(&page).unwrap());
        }
        std::fs::write(dir.join("rust.json"), Value::Object(out).to_string()).unwrap();
        println!("same text on {same_text} of {total} lines; largest position difference {max_dx} px");
        assert_eq!(same_text, total);
    }
}
