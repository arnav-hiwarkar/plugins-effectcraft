#[cfg(test)]
mod tests;

use craft_plugin::prelude::*;

options! {
    pub enum Method {
        MotionVectors = ("motion-vectors", "Motion vectors"),
        FrameBlend = ("frame-blend", "Frame blend"),
        NearestFrame = ("nearest-frame", "Nearest frame"),
    }
}

params! {
    struct Settings {
        speed: f64 = slider("Speed", 0.5, 0.05..=4.0),
        method: Method = choice("Method", Method::MotionVectors),
    }
}

const SAME_FRAME: f64 = 1e-6;
const MAX_SPEED_SAMPLES: f64 = 50_000.0;

fn integrate(time: f64, step: f64, totals: &mut Vec<f64>, speed: impl Fn(f64) -> f64) -> f64 {
    let span = time.abs();
    let whole = (span / step).floor() as usize;
    let sample = |at: f64| speed(time.signum() * at);
    let mut total = totals.last().copied().unwrap_or(0.0);
    for cell in totals.len()..whole {
        total += sample((cell as f64 + 0.5) * step) * step;
        totals.push(total);
    }
    let full = whole.checked_sub(1).and_then(|last| totals.get(last)).copied().unwrap_or(0.0);
    let rest = span - whole as f64 * step;
    let part = if rest > step * SAME_FRAME { sample(whole as f64 * step + rest * 0.5) * rest } else { 0.0 };
    time.signum() * (full + part)
}

fn source_time(cx: &Cx, layer_time: f64, rate: f64, now: f64) -> f64 {
    let span = layer_time.abs();
    let step = (1.0 / rate).max(span / MAX_SPEED_SAMPLES);
    if !(span.is_finite() && step > 0.0) {
        return layer_time * now;
    }
    let kept = cx.param_history().filter(|_| span <= MAX_SPEED_SAMPLES / rate);
    let key = kept.map(|history| format!("speed {history} {rate} {}", layer_time.signum()));
    let stored = key.as_deref().and_then(host::cache_get).unwrap_or_default();
    let mut totals: Vec<f64> = stored.as_chunks::<8>().0.iter().map(|total| f64::from_le_bytes(*total)).collect();
    let known = totals.len();
    let time = integrate(layer_time, step, &mut totals, |at| cx.at(at).map_or(now, |then| Settings::read(&then).speed));
    if let Some(key) = key.filter(|_| totals.len() > known) {
        let bytes: Vec<u8> = totals.iter().flat_map(|total| total.to_le_bytes()).collect();
        if let Err(error) = host::cache_put(&key, &bytes) {
            log!(warn, "the speed totals were not kept: {error}");
        }
    }
    time
}

pub struct TimeWarp;

impl Effect for TimeWarp {
    fn spec(&self) -> EffectSpec {
        EffectSpec::new("timewarp", "Time Warp", "Time").params(Settings::params()).time_dependent().reads_other_frames().reads_param_history()
    }

    fn layout(&self, cx: &Cx) -> Layout {
        let Some(now) = cx.time else { return Layout::whole_frame() };
        let settings = Settings::read(cx);
        let rate = now.frame_rate.max(1.0);
        let frame = source_time(cx, now.time, rate, settings.speed) * rate;
        let (first, between) = (frame.floor(), frame - frame.floor());
        let mut plan = Plan::new();
        let output = PlanImage::Output;
        let scale = |amount: f32| [[amount, 0.0, 0.0, 0.0], [0.0, amount, 0.0, 0.0], [0.0, 0.0, amount, 0.0], [0.0, 0.0, 0.0, amount]];
        if settings.method == Method::NearestFrame || !(SAME_FRAME..=1.0 - SAME_FRAME).contains(&between) {
            let nearest = plan.source_at(frame.round() / rate);
            return Layout::whole_frame().passes(plan.pass(PlanPass::matrix(nearest, output, scale(1.0))));
        }
        let (before, after) = (plan.source_at(first / rate), plan.source_at((first + 1.0) / rate));
        let t = between as f32;
        let later = plan.scratch(cx.size);
        let plan = if settings.method == Method::FrameBlend {
            plan.pass(PlanPass::matrix(before, output, scale(1.0 - t))).pass(PlanPass::matrix(after, later, scale(t)))
        } else {
            let (forward, backward) = (plan.scratch(cx.size), plan.scratch(cx.size));
            plan.pass(PlanPass::flow(before, after, forward))
                .pass(PlanPass::flow(after, before, backward))
                .pass(PlanPass::warp(before, backward, output, [t, t]))
                .pass(PlanPass::matrix(output, output, scale(1.0 - t)))
                .pass(PlanPass::warp(after, forward, later, [1.0 - t, 1.0 - t]))
                .pass(PlanPass::matrix(later, later, scale(t)))
        };
        Layout::whole_frame().passes(plan.pass(PlanPass::blend_images(output, later, output, BlendMode::Add, 1.0)))
    }
}

fn plugin() -> Plugin {
    Plugin::new().effect(TimeWarp)
}

craft_plugin::export!(plugin);
