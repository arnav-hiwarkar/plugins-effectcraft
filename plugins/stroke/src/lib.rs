mod path;
mod raster;
#[cfg(test)]
mod tests;

use craft_plugin::Read;
use craft_plugin::prelude::*;

use path::Path;
use raster::{Look, Segment};

const SAMPLES_AT_FULL_SCALE: f64 = 4.0;
const MAX_SAMPLES: f64 = 16.0;

params! {
    struct Settings {
        mask: usize = mask("Mask"),
        all_masks: bool = checkbox("All Masks", false),
        width: f64 = slider("Width", 6.0, 0.0..=400.0).soft(0.5..=60.0).log(),
        colour: [f32; 4] = color("Colour", [0.35, 0.8, 1.0, 1.0]),
        start: f64 = percent("Start", 0.0),
        end: f64 = percent("End", 100.0),
        offset: f64 = percent("Offset", 0.0),
        taper: f64 = percent("Taper", 0.0),
        glow: f64 = percent("Glow", 60.0),
        glow_radius: f64 = slider("Glow Radius", 12.0, 0.0..=400.0).soft(0.0..=100.0),
    }
}

fn number(value: f64) -> f64 {
    if value.is_finite() { value } else { 0.0 }
}

fn fraction(percent: f64) -> f64 {
    number(percent) / 100.0
}

fn segments(path: &Path, settings: &Settings, scale: f64) -> Vec<Segment> {
    let total = path.length();
    let [a, b] = [fraction(settings.start), fraction(settings.end)].map(|f| f.clamp(0.0, 1.0));
    let (lo, hi, shift) = (a.min(b), a.max(b), fraction(settings.offset));
    let (from, to) = if path.is_closed() {
        let from = (lo + shift).rem_euclid(1.0) * total;
        (from, from + (hi - lo) * total)
    } else {
        ((lo + shift).clamp(0.0, 1.0) * total, (hi + shift).clamp(0.0, 1.0) * total)
    };
    let span = to - from;
    if span <= 0.0 {
        return Vec::new();
    }
    let half = 0.5 * number(settings.width).max(0.0) * scale;
    let taper = fraction(settings.taper).clamp(0.0, 1.0);
    let radius = |along: f64| half * (1.0 - taper * along / span);
    path.trimmed(from, to)
        .windows(2)
        .filter_map(|pair| pair.first().zip(pair.get(1)))
        .map(|(&(a, la), &(b, lb))| Segment::new(a, b, [radius(la), radius(lb)]))
        .collect()
}

fn look(settings: &Settings, cx: &Cx) -> Look {
    let scale = number(cx.scale).max(1e-3);
    Look {
        colour: cx.space.of_srgb(settings.colour.map(|c| if c.is_finite() { c.max(0.0) } else { 0.0 })),
        glow: fraction(settings.glow).max(0.0) as f32,
        sigma: (number(settings.glow_radius).max(0.0) * scale) as f32,
        samples: (SAMPLES_AT_FULL_SCALE / scale).ceil().clamp(1.0, MAX_SAMPLES) as usize,
    }
}

struct Stroke;

impl Effect for Stroke {
    fn spec(&self) -> EffectSpec {
        EffectSpec::new("stroke", "Stroke", "Generate").params(Settings::params()).reads([Read::Masks])
    }

    fn layout(&self, _cx: &Cx) -> Layout {
        Layout::pointwise()
    }

    fn render(&self, cx: &Cx, frame: &mut Frame) -> Result<()> {
        let settings = Settings::read(cx);
        let masks = cx.masks();
        let chosen: Vec<&MaskPath> = match (settings.all_masks, settings.mask) {
            (true, _) => masks.iter().collect(),
            (false, 0) => Vec::new(),
            (false, n) => masks.get(n - 1).into_iter().collect(),
        };
        let scale = number(cx.scale).max(1e-3);
        let segments: Vec<Segment> = chosen.into_iter().flat_map(|mask| segments(&Path::of(mask), &settings, scale)).collect();
        let size = cx.size.map(|side| side as usize);
        raster::render(&segments, &look(&settings, cx), size, frame);
        Ok(())
    }
}

fn plugin() -> Plugin {
    Plugin::new().effect(Stroke)
}

craft_plugin::export!(plugin);
