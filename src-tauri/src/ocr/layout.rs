// Reading order for recognised lines: drop furigana, group lines into blocks
// (speech bubbles, paragraphs) and order them as a reader would.
// Ported from electron/ocr/layout.ts; keep the two in step.

use super::OcrLine;
use regex::Regex;
use std::sync::LazyLock;

#[derive(Clone, Copy)]
struct Rect {
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
}

/// Axis-aligned bounds of a line.
fn bounds(l: &OcrLine) -> Rect {
    let (c, s) = (l.angle.cos(), l.angle.sin());
    // Reading axis: along `angle` (rotated a further 90° for columns)
    let (ux, uy) = if l.vertical { (-s, c) } else { (c, s) };
    let (vx, vy) = (-uy, ux);
    let hx = (ux * l.len / 2.0).abs() + (vx * l.thick / 2.0).abs();
    let hy = (uy * l.len / 2.0).abs() + (vy * l.thick / 2.0).abs();
    Rect { x0: l.cx - hx, y0: l.cy - hy, x1: l.cx + hx, y1: l.cy + hy }
}

static KANA: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[\p{Hiragana}\p{Katakana}ー・]+$").unwrap());
static CJK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\p{Han}\p{Hiragana}\p{Katakana}]").unwrap());

fn overlap(a0: f64, a1: f64, b0: f64, b1: f64) -> f64 {
    (a1.min(b1) - a0.max(b0)).max(0.0)
}

/// Furigana: small kana beside kanji as a reading aid. To the right of a
/// column in vertical text, above the line in horizontal text.
fn is_furigana(i: usize, b: Rect, all: &[OcrLine], rects: &[Rect]) -> bool {
    let l = &all[i];
    if !KANA.is_match(&l.text) {
        return false;
    }
    all.iter().enumerate().any(|(j, m)| {
        if j == i || m.vertical != l.vertical || m.thick < l.thick * 1.6 || !CJK.is_match(&m.text) {
            return false;
        }
        let r = rects[j];
        if l.vertical {
            let near = b.x0 >= r.x1 - m.thick * 0.35 && b.x0 <= r.x1 + m.thick * 0.6;
            return near && overlap(b.y0, b.y1, r.y0, r.y1) >= (b.y1 - b.y0) * 0.6;
        }
        let near = b.y1 <= r.y0 + m.thick * 0.35 && b.y1 >= r.y0 - m.thick * 0.6;
        near && overlap(b.x0, b.x1, r.x0, r.x1) >= (b.x1 - b.x0) * 0.6
    })
}

fn find(parent: &mut [usize], i: usize) -> usize {
    if parent[i] == i {
        return i;
    }
    let r = find(parent, parent[i]);
    parent[i] = r;
    r
}

pub fn arrange_lines(input: Vec<OcrLine>) -> Vec<OcrLine> {
    let rects_all: Vec<Rect> = input.iter().map(bounds).collect();
    let keep: Vec<bool> = (0..input.len()).map(|i| !is_furigana(i, rects_all[i], &input, &rects_all)).collect();
    let rects: Vec<Rect> = rects_all.iter().zip(&keep).filter(|(_, k)| **k).map(|(r, _)| *r).collect();
    let lines: Vec<OcrLine> = input.into_iter().zip(keep).filter(|(_, k)| *k).map(|(l, _)| l).collect();
    let n = lines.len();
    if n == 0 {
        return vec![];
    }

    // Union lines that belong to the same block
    let mut parent: Vec<usize> = (0..n).collect();
    for i in 0..n {
        for j in i + 1..n {
            let (a, b) = (&lines[i], &lines[j]);
            if a.vertical != b.vertical {
                continue;
            }
            let (ra, rb) = (rects[i], rects[j]);
            let t = a.thick.max(b.thick);
            if a.thick.min(b.thick) < t / 1.8 {
                continue; // a heading next to body text
            }
            let joined = if a.vertical {
                let gap = ra.x0.max(rb.x0) - ra.x1.min(rb.x1);
                gap <= t * 0.9 && overlap(ra.y0, ra.y1, rb.y0, rb.y1) > 0.0
            } else {
                let gap = ra.y0.max(rb.y0) - ra.y1.min(rb.y1);
                gap <= t * 0.8 && overlap(ra.x0, ra.x1, rb.x0, rb.x1) > (ra.x1 - ra.x0).min(rb.x1 - rb.x0) * 0.3
            };
            if joined {
                let (fi, fj) = (find(&mut parent, i), find(&mut parent, j));
                parent[fi] = fj;
            }
        }
    }

    // Groups in order of first appearance, as a JS Map keeps them
    let mut order: Vec<usize> = vec![];
    let mut groups: std::collections::HashMap<usize, Vec<usize>> = Default::default();
    for i in 0..n {
        let r = find(&mut parent, i);
        if !groups.contains_key(&r) {
            order.push(r);
        }
        groups.entry(r).or_default().push(i);
    }

    struct Block {
        ids: Vec<usize>,
        r: Rect,
        vertical: bool,
    }
    let mut blocks: Vec<Block> = order
        .into_iter()
        .map(|root| {
            let mut ids = groups.remove(&root).unwrap();
            let r = ids.iter().fold(Rect { x0: f64::INFINITY, y0: f64::INFINITY, x1: f64::NEG_INFINITY, y1: f64::NEG_INFINITY }, |acc, &i| Rect {
                x0: acc.x0.min(rects[i].x0),
                y0: acc.y0.min(rects[i].y0),
                x1: acc.x1.max(rects[i].x1),
                y1: acc.y1.max(rects[i].y1),
            });
            let vertical = lines[ids[0]].vertical;
            // Inside a block: columns right → left, lines top → bottom
            if vertical {
                ids.sort_by(|&a, &b| rects[b].x1.partial_cmp(&rects[a].x1).unwrap_or(std::cmp::Ordering::Equal));
            } else {
                ids.sort_by(|&a, &b| rects[a].y0.partial_cmp(&rects[b].y0).unwrap_or(std::cmp::Ordering::Equal));
            }
            Block { ids, r, vertical }
        })
        .collect();

    // Between blocks: rows top → bottom; within a row, right → left when the
    // page is mostly vertical text (manga), else left → right.
    let vertical_page = blocks.iter().filter(|b| b.vertical).count() * 2 > blocks.len();
    let cmp = |a: &Block, b: &Block| -> f64 {
        let same_row = overlap(a.r.y0, a.r.y1, b.r.y0, b.r.y1) > (a.r.y1 - a.r.y0).min(b.r.y1 - b.r.y0) * 0.5;
        if same_row {
            if vertical_page { b.r.x1 - a.r.x1 } else { a.r.x0 - b.r.x0 }
        } else {
            a.r.y0 - b.r.y0
        }
    };
    // "Same row" isn't transitive, so this order isn't total: slice::sort_by may
    // panic on it, and the result depends on the algorithm. js_sort does what V8
    // does, so pages come out in the same order as in the Electron build.
    js_sort(&mut blocks, cmp);

    let mut out = Vec::with_capacity(n);
    let mut lines: Vec<Option<OcrLine>> = lines.into_iter().map(Some).collect();
    for (bi, b) in blocks.iter().enumerate() {
        for &i in &b.ids {
            let mut l = lines[i].take().unwrap();
            l.block = bi;
            out.push(l);
        }
    }
    out
}

/// Array.prototype.sort as V8 runs it on short arrays (TimSort with one run:
/// the leading run, then binary insertion), for comparators that aren't a
/// total order. Longer arrays get the same binary insertion, which is safe.
fn js_sort<T>(a: &mut [T], cmp: impl Fn(&T, &T) -> f64) {
    let n = a.len();
    if n < 2 {
        return;
    }
    // Count the leading run; a strictly descending one is reversed
    let mut run = 2;
    let descending = cmp(&a[1], &a[0]) < 0.0;
    while run < n {
        let order = cmp(&a[run], &a[run - 1]);
        if (descending && order >= 0.0) || (!descending && order < 0.0) {
            break;
        }
        run += 1;
    }
    if descending {
        a[..run].reverse();
    }
    for start in run..n {
        let (mut left, mut right) = (0, start);
        while left < right {
            let mid = left + ((right - left) >> 1);
            if cmp(&a[start], &a[mid]) < 0.0 {
                right = mid;
            } else {
                left = mid + 1;
            }
        }
        a[left..=start].rotate_right(1);
    }
}

#[cfg(test)]
mod tests {
    use super::js_sort;

    #[test]
    fn sorts_like_v8() {
        let mut v = vec![5, 3, 9, 1, 1, 7];
        js_sort(&mut v, |a, b| (*a - *b) as f64);
        assert_eq!(v, vec![1, 1, 3, 5, 7, 9]);
    }
}
