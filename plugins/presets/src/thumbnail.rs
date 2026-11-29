use crate::preset::{Amount, Preset};

pub const WIDTH: u32 = 96;
pub const HEIGHT: u32 = 54;
const PAD: u32 = 6;
const SHOWN_SECONDS: f64 = 1.0;
const BACKGROUND: [u8; 4] = [28, 30, 38, 255];
const INKS: [[u8; 4]; 4] = [[96, 180, 255, 255], [255, 170, 80, 255], [130, 220, 140, 255], [220, 130, 230, 255]];

struct Picture(Vec<u8>);

impl Picture {
    fn new() -> Picture {
        Picture(BACKGROUND.repeat((WIDTH * HEIGHT) as usize))
    }

    fn fill(&mut self, columns: std::ops::Range<u32>, rows: std::ops::Range<u32>, ink: [u8; 4]) {
        for y in rows.start..rows.end.min(HEIGHT) {
            for x in columns.start..columns.end.min(WIDTH) {
                let at = ((y * WIDTH + x) * 4) as usize;
                if let Some(pixel) = self.0.get_mut(at..at + 4) {
                    pixel.copy_from_slice(&ink);
                }
            }
        }
    }
}

fn number(value: &Amount) -> Option<f64> {
    match value {
        Amount::Number(number) => Some(*number),
        _ => None,
    }
}

/// The row of `share`, from 0 at the bottom to 1 at the top.
fn row(share: f64) -> u32 {
    let usable = f64::from(HEIGHT - 2 * PAD - 2);
    PAD + (usable * (1.0 - share.clamp(0.0, 1.0))).round() as u32
}

fn at(points: &[(f64, f64)], time: f64) -> Option<f64> {
    let after = points.iter().position(|(at, _)| *at >= time);
    match after {
        Some(0) => points.first().map(|(_, value)| *value),
        Some(next) => {
            let ((t0, v0), (t1, v1)) = (points.get(next - 1)?, points.get(next)?);
            Some(v0 + (v1 - v0) * (time - t0) / (t1 - t0).max(f64::EPSILON))
        }
        None => points.last().map(|(_, value)| *value),
    }
}

fn curves(picture: &mut Picture, preset: &Preset) {
    let end = preset.keys.values().flatten().map(|key| key.time).fold(SHOWN_SECONDS, f64::max);
    for (curve, keys) in preset.keys.values().enumerate() {
        let points: Vec<(f64, f64)> = keys.iter().filter_map(|key| Some((key.time, number(&key.value)?))).collect();
        let low = points.iter().map(|(_, value)| *value).fold(f64::INFINITY, f64::min);
        let high = points.iter().map(|(_, value)| *value).fold(f64::NEG_INFINITY, f64::max);
        let mut last = None;
        for x in PAD..WIDTH - PAD {
            let time = end * f64::from(x - PAD) / f64::from(WIDTH - 2 * PAD - 1);
            let Some(value) = at(&points, time) else { continue };
            let y = row((value - low) / (high - low).max(f64::EPSILON));
            let from = last.unwrap_or(y);
            picture.fill(x..x + 1, from.min(y)..from.max(y) + 2, INKS[curve % INKS.len()]);
            last = Some(y);
        }
    }
}

/// A preset without keys is drawn as one bar per number it sets.
fn bars(picture: &mut Picture, preset: &Preset) {
    let numbers: Vec<f64> = preset.params.values().filter_map(number).map(f64::abs).collect();
    let high = numbers.iter().copied().fold(f64::EPSILON, f64::max);
    let width = (WIDTH - 2 * PAD) / numbers.len().max(1) as u32;
    for (bar, value) in numbers.iter().enumerate() {
        let left = PAD + bar as u32 * width;
        picture.fill(left + 1..left + width - 1, row(value / high)..HEIGHT - PAD, INKS[bar % INKS.len()]);
    }
}

/// The `WIDTH` by `HEIGHT` RGBA picture of what `preset` does: its curves over its first second or longer, or the
/// values it sets.
pub fn draw(preset: &Preset) -> Vec<u8> {
    let mut picture = Picture::new();
    if preset.keys.is_empty() {
        bars(&mut picture, preset)
    } else {
        curves(&mut picture, preset)
    }
    picture.0
}
