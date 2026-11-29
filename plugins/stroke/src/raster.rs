use std::ops::Range;

use craft_plugin::Frame;
use craft_plugin::math::exp;

use crate::path::Point;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Segment {
    a: Point,
    b: Point,
    radius: [f64; 2],
    lo: Point,
    hi: Point,
}

impl Segment {
    pub fn new(a: Point, b: Point, radius: [f64; 2]) -> Segment {
        let reach = radius[0].max(radius[1]);
        let lo = [a[0].min(b[0]) - reach, a[1].min(b[1]) - reach];
        let hi = [a[0].max(b[0]) + reach, a[1].max(b[1]) + reach];
        Segment { a, b, radius, lo, hi }
    }

    fn covers(&self, p: Point) -> bool {
        let ab = [self.b[0] - self.a[0], self.b[1] - self.a[1]];
        let ap = [p[0] - self.a[0], p[1] - self.a[1]];
        let len2 = ab[0] * ab[0] + ab[1] * ab[1];
        let t = if len2 > 0.0 { ((ap[0] * ab[0] + ap[1] * ab[1]) / len2).clamp(0.0, 1.0) } else { 0.0 };
        let d = [ap[0] - ab[0] * t, ap[1] - ab[1] * t];
        let r = self.radius[0] + (self.radius[1] - self.radius[0]) * t;
        d[0] * d[0] + d[1] * d[1] <= r * r
    }

    fn rows(&self) -> Range<f64> {
        self.lo[1]..self.hi[1]
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub colour: [f32; 4],
    pub glow: f32,
    pub sigma: f32,
    pub samples: usize,
}

fn coverage_row(segments: &[Segment], y: usize, width: usize, samples: usize, near: &mut Vec<Segment>) -> Vec<f32> {
    let mut row = vec![0.0; width];
    let (top, bottom) = (y as f64, y as f64 + 1.0);
    let crossing: Vec<Segment> = segments.iter().filter(|s| s.rows().start <= bottom && s.rows().end >= top).copied().collect();
    if crossing.is_empty() {
        return row;
    }
    let step = 1.0 / samples as f64;
    let total = (samples * samples) as f32;
    for (x, cell) in row.iter_mut().enumerate() {
        let (left, right) = (x as f64, x as f64 + 1.0);
        near.clear();
        near.extend(crossing.iter().filter(|s| s.lo[0] <= right && s.hi[0] >= left));
        if near.is_empty() {
            continue;
        }
        let hits = (0..samples * samples)
            .filter(|k| {
                let p = [left + (k % samples) as f64 * step + 0.5 * step, top + (k / samples) as f64 * step + 0.5 * step];
                near.iter().any(|s| s.covers(p))
            })
            .count();
        *cell = hits as f32 / total;
    }
    row
}

fn kernel(sigma: f32) -> Vec<f32> {
    let radius = (3.0 * sigma).ceil().max(0.0) as usize;
    let weights: Vec<f32> = (0..=2 * radius).map(|i| i as f32 - radius as f32).map(|d| exp(-d * d / (2.0 * sigma * sigma))).collect();
    let sum: f32 = weights.iter().sum();
    weights.into_iter().map(|w| w / sum).collect()
}

fn blur_row(row: &[f32], kernel: &[f32]) -> Vec<f32> {
    let radius = kernel.len() / 2;
    (0..row.len()).map(|x| kernel.iter().enumerate().filter_map(|(k, w)| Some(w * row.get((x + k).checked_sub(radius)?)?)).sum()).collect()
}

fn over(top: [f32; 4], under: [f32; 4]) -> [f32; 4] {
    let keep = 1.0 - top[3];
    std::array::from_fn(|i| top[i] + under[i] * keep)
}

pub fn render(segments: &[Segment], look: &Look, size: [usize; 2], frame: &mut Frame) {
    let rows = frame.origin[1]..frame.origin[1] + frame.height;
    let kernel = (look.glow > 0.0 && look.sigma > 0.0).then(|| kernel(look.sigma));
    let reach = kernel.as_ref().map_or(0, |k| k.len() / 2);
    let first = rows.start.saturating_sub(reach);
    let last = (rows.end + reach).min(size[1]);
    let mut near = Vec::new();
    let coverage: Vec<Vec<f32>> = (first..last).map(|y| coverage_row(segments, y, size[0], look.samples.max(1), &mut near)).collect();
    let spread: Vec<Vec<f32>> = kernel.as_ref().map(|k| coverage.iter().map(|row| blur_row(row, k)).collect()).unwrap_or_default();
    let premultiplied = [look.colour[0] * look.colour[3], look.colour[1] * look.colour[3], look.colour[2] * look.colour[3], look.colour[3]];
    let x0 = frame.origin[0];
    let mut column = vec![0.0f32; size[0]];
    for (y, row) in frame.rows_in_place() {
        let Some(line) = y.checked_sub(first).and_then(|at| coverage.get(at)) else { continue };
        column.iter_mut().for_each(|c| *c = 0.0);
        if let Some(k) = &kernel {
            for (j, w) in k.iter().enumerate() {
                let Some(source) = (y + j).checked_sub(reach).and_then(|from| from.checked_sub(first)).and_then(|at| spread.get(at)) else { continue };
                column.iter_mut().zip(source).for_each(|(c, s)| *c += w * s);
            }
        }
        for (x, pixel) in (x0..).zip(row.iter_mut()) {
            let stroke = line.get(x).copied().unwrap_or(0.0);
            let glow = column.get(x).copied().unwrap_or(0.0) * look.glow;
            if stroke <= 0.0 && glow <= 0.0 {
                continue;
            }
            let lit = premultiplied.map(|c| c * stroke);
            let haze = [premultiplied[0] * glow, premultiplied[1] * glow, premultiplied[2] * glow, (premultiplied[3] * glow).min(1.0)];
            *pixel = over(over(lit, haze), *pixel);
        }
    }
}
