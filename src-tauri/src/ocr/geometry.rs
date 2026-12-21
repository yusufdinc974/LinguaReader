// Pixel geometry for the text detector's output: connected regions, their
// tightest rotated rectangle, and sampling a rotated crop.
// Ported from electron/ocr/geometry.ts; keep the two in step.

use std::collections::HashMap;
use std::f64::consts::PI;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pt {
    pub x: f64,
    pub y: f64,
}

pub struct Region {
    /// Pixel indices (y * width + x).
    pub pixels: Vec<i32>,
    /// Mean probability over the region.
    pub score: f64,
}

/// 8-connected regions of `mask`; `prob` gives each region's mean score.
pub fn regions(mask: &[u8], prob: &[f32], width: usize, height: usize, min_pixels: usize) -> Vec<Region> {
    let mut label = vec![0i32; width * height];
    let mut stack: Vec<i32> = Vec::new();
    let mut out = Vec::new();
    let mut next = 1;
    for start in 0..mask.len() {
        if mask[start] == 0 || label[start] != 0 {
            continue;
        }
        let (mut count, mut sum) = (0usize, 0f64);
        stack.clear();
        stack.push(start as i32);
        label[start] = next;
        let mut members = Vec::new();
        while let Some(p) = stack.pop() {
            members.push(p);
            count += 1;
            sum += prob[p as usize] as f64;
            let x = p as usize % width;
            let y = p as usize / width;
            for dy in -1i32..=1 {
                let ny = y as i32 + dy;
                if ny < 0 || ny >= height as i32 {
                    continue;
                }
                for dx in -1i32..=1 {
                    let nx = x as i32 + dx;
                    if (dx == 0 && dy == 0) || nx < 0 || nx >= width as i32 {
                        continue;
                    }
                    let q = ny as usize * width + nx as usize;
                    if mask[q] != 0 && label[q] == 0 {
                        label[q] = next;
                        stack.push(q as i32);
                    }
                }
            }
        }
        next += 1;
        if count >= min_pixels {
            out.push(Region { pixels: members, score: sum / count as f64 });
        }
    }
    out
}

/// Convex hull (monotone chain) of a region's pixel corners.
pub fn hull(pixels: &[i32], width: usize) -> Vec<Pt> {
    // Only the leftmost and rightmost pixel of each row can be on the hull.
    let mut rows: HashMap<i32, (i32, i32)> = HashMap::new();
    for &p in pixels {
        let x = p % width as i32;
        let y = p / width as i32;
        rows.entry(y).and_modify(|r| {
            r.0 = r.0.min(x);
            r.1 = r.1.max(x);
        }).or_insert((x, x));
    }
    let mut pts: Vec<Pt> = Vec::with_capacity(rows.len() * 4);
    for (y, (x0, x1)) in rows {
        let (y, x0, x1) = (y as f64, x0 as f64, x1 as f64);
        pts.extend([Pt { x: x0, y }, Pt { x: x0, y: y + 1.0 }, Pt { x: x1 + 1.0, y }, Pt { x: x1 + 1.0, y: y + 1.0 }]);
    }
    pts.sort_by(|a, b| a.x.partial_cmp(&b.x).unwrap().then(a.y.partial_cmp(&b.y).unwrap()));
    let cross = |o: Pt, a: Pt, b: Pt| (a.x - o.x) * (b.y - o.y) - (a.y - o.y) * (b.x - o.x);
    let mut lower: Vec<Pt> = Vec::new();
    for &p in &pts {
        while lower.len() >= 2 && cross(lower[lower.len() - 2], lower[lower.len() - 1], p) <= 0.0 {
            lower.pop();
        }
        lower.push(p);
    }
    let mut upper: Vec<Pt> = Vec::new();
    for &p in pts.iter().rev() {
        while upper.len() >= 2 && cross(upper[upper.len() - 2], upper[upper.len() - 1], p) <= 0.0 {
            upper.pop();
        }
        upper.push(p);
    }
    upper.pop();
    lower.pop();
    lower.extend(upper);
    lower
}

#[derive(Clone, Copy, Debug)]
pub struct RotRect {
    pub cx: f64,
    pub cy: f64,
    /// Extent along `angle` and across it.
    pub w: f64,
    pub h: f64,
    /// Direction of the `w` side, radians, normalised to (-π/4, π/4].
    pub angle: f64,
}

/// Smallest-area rectangle around a convex polygon (rotating calipers over hull edges).
pub fn min_area_rect(poly: &[Pt]) -> RotRect {
    let mut best: Option<RotRect> = None;
    let mut best_area = f64::INFINITY;
    let n = poly.len();
    for i in 0..n {
        let a = poly[i];
        let b = poly[(i + 1) % n];
        let len = (b.x - a.x).hypot(b.y - a.y);
        if len == 0.0 {
            continue;
        }
        let ux = (b.x - a.x) / len;
        let uy = (b.y - a.y) / len;
        let (mut min_u, mut max_u, mut min_v, mut max_v) = (f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY);
        for p in poly {
            let u = p.x * ux + p.y * uy;
            let v = -p.x * uy + p.y * ux;
            min_u = min_u.min(u);
            max_u = max_u.max(u);
            min_v = min_v.min(v);
            max_v = max_v.max(v);
        }
        let area = (max_u - min_u) * (max_v - min_v);
        if area < best_area {
            best_area = area;
            let cu = (min_u + max_u) / 2.0;
            let cv = (min_v + max_v) / 2.0;
            best = Some(RotRect { cx: cu * ux - cv * uy, cy: cu * uy + cv * ux, w: max_u - min_u, h: max_v - min_v, angle: uy.atan2(ux) });
        }
    }
    match best {
        Some(r) => normalise_angle(r),
        None => {
            let p = poly.first().copied().unwrap_or(Pt { x: 0.0, y: 0.0 });
            RotRect { cx: p.x, cy: p.y, w: 1.0, h: 1.0, angle: 0.0 }
        }
    }
}

/// Same rectangle, described with the side closest to horizontal as `w`.
pub fn normalise_angle(r: RotRect) -> RotRect {
    let (mut w, mut h, mut angle) = (r.w, r.h, r.angle);
    while angle > PI / 4.0 {
        angle -= PI / 2.0;
        std::mem::swap(&mut w, &mut h);
    }
    while angle <= -PI / 4.0 {
        angle += PI / 2.0;
        std::mem::swap(&mut w, &mut h);
    }
    RotRect { cx: r.cx, cy: r.cy, w, h, angle }
}

/// Samples a rotated crop into a BGR float tensor slice, resized to out_w × out_h
/// and normalised as the recogniser expects ((x/255 − 0.5) / 0.5).
#[allow(clippy::too_many_arguments)]
pub fn sample_crop(data: &[u8], width: usize, height: usize, origin: Pt, dir_u: Pt, dir_v: Pt, out_w: usize, out_h: usize, dst: &mut [f32], dst_offset: usize, dst_stride: usize) {
    let plane = out_h * dst_stride;
    let (wm, hm) = ((width - 1) as f64, (height - 1) as f64);
    for v in 0..out_h {
        let fv = (v as f64 + 0.5) / out_h as f64;
        for u in 0..out_w {
            let fu = (u as f64 + 0.5) / out_w as f64;
            let x = (origin.x + dir_u.x * fu + dir_v.x * fv - 0.5).clamp(0.0, wm.max(0.0));
            let y = (origin.y + dir_u.y * fu + dir_v.y * fv - 0.5).clamp(0.0, hm.max(0.0));
            let (x0, y0) = (x.floor() as usize, y.floor() as usize);
            let (x1, y1) = ((x0 + 1).min(width - 1), (y0 + 1).min(height - 1));
            let (ax, ay) = (x - x0 as f64, y - y0 as f64);
            let (i00, i10) = ((y0 * width + x0) * 4, (y0 * width + x1) * 4);
            let (i01, i11) = ((y1 * width + x0) * 4, (y1 * width + x1) * 4);
            let o = dst_offset + v * dst_stride + u;
            for c in 0..3 {
                let s = 2 - c; // BGR
                let top = data[i00 + s] as f64 * (1.0 - ax) + data[i10 + s] as f64 * ax;
                let bot = data[i01 + s] as f64 * (1.0 - ax) + data[i11 + s] as f64 * ax;
                dst[o + c * plane] = ((top * (1.0 - ay) + bot * ay) / 127.5 - 1.0) as f32;
            }
        }
    }
}
