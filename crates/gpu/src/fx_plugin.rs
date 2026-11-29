use std::hash::{DefaultHasher, Hash, Hasher};

use craft_plugin_wgpu::{EffectKey, Inputs, Ran};
use effectcraft_effects::EffectCtx;
use effectcraft_effects::dynamic::{Grid, Planning, Registered};

use crate::context::{Enc, GpuContext, GpuImage};
use crate::effects::GBuf;
use crate::fx_key::{Placed, fit, fitted};

pub(crate) fn apply(e: &mut Enc, registered: &Registered, ctx: &EffectCtx, mut b: GBuf) -> Option<GBuf> {
    if registered.passes_through(ctx) {
        return Some(b);
    }
    let effect = &registered.effect;
    let (Some(wgsl), Some(plan)) = (effect.shader.as_deref(), effect.gpu.as_ref()) else { return None };
    let effects = ctx.env.plugins();
    let key = EffectKey { id: registered.spec.id, revision: program_revision(effects.id(), effect.revision, wgsl), wgsl };
    let g = e.g;
    let declined = || {
        registered.decline_gpu(ctx);
        None
    };
    let Ok(gpu) = g.plugin_gpu_for(effects) else { return declined() };
    let program = plan(ctx, Grid { width: b.img.width, height: b.img.height, offset: b.offset, scale: b.scale }, Planning::Frame)?;
    let builds = gpu.warm(key, &program, &mut |event| g.counters.plugin(event)).is_ok();
    let inputs = if builds {
        if let Err(why) = padded_frame(&b, program.padding) {
            log::warn!("gpu {}: plugin effect {} renders on the CPU: {why}", g.name, key.id);
            return declined();
        }
        b.pad_sides(e, program.padding)?;
        let layers = program.layers.iter().map(|param| layer_image(e, ctx, &b, param)).collect::<Option<Vec<_>>>()?;
        let sources = program.sources.iter().map(|time| source_image(e, ctx, &b, *time)).collect::<Option<Vec<_>>>()?;
        Inputs { source: &b.img, layers, sources }
    } else {
        let blank = e.zeros(b.img.width, b.img.height);
        Inputs { source: &b.img, layers: vec![blank.clone(); program.layers.len()], sources: vec![blank; program.sources.len()] }
    };
    let (frame, passes) = ([inputs.source.width, inputs.source.height], program.passes.len());
    match e.run_plugin(gpu, key, &program, inputs) {
        Ran::Done { output, flag } if builds => {
            e.holds_loop_flag(flag);
            b.img = output;
            log::debug!("gpu {}: plugin effect {} ran {passes} passes at {}x{}", g.name, key.id, frame[0], frame[1]);
            Some(b)
        }
        Ran::Done { .. } | Ran::Declined(_) => declined(),
        Ran::Stopped(why) => {
            let _ = registered.gpu_stopped.set(why);
            declined()
        }
    }
}

pub(crate) fn program_revision(registry: u64, revision: u64, wgsl: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    (registry, revision, wgsl).hash(&mut hasher);
    hasher.finish()
}

pub(crate) fn warm(g: &GpuContext, registry: u64, registered: &Registered) {
    let effect = &registered.effect;
    let (Some(plan), Some(wgsl)) = (effect.gpu.as_ref(), effect.shader.as_deref()) else { return };
    let size = [1920, 1080];
    let layer_size = size.map(f64::from);
    let params = effectcraft_effects::Params {
        values: registered.spec.params.iter().map(|p| (p.id.to_string(), effectcraft_effects::default_value(p, layer_size))).collect(),
    };
    let ctx = EffectCtx { params: &params, time: 0.0, layer_size, seed: 0, adjustment: false, env: Default::default() };
    let Some(program) = plan(&ctx, Grid { width: size[0], height: size[1], offset: [0.0, 0.0], scale: 1.0 }, Planning::WarmUp) else { return };
    let key = EffectKey { id: registered.spec.id, revision: program_revision(registry, effect.revision, wgsl), wgsl };
    if g.plugin_gpu().is_ok_and(|gpu| gpu.warm(key, &program, &mut |event| g.counters.plugin(event)).is_ok()) {
        registered.gpu_planned.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

fn padded_frame(b: &GBuf, padding: [u32; 4]) -> Result<[u32; 2], String> {
    let [left, top, right, bottom] = padding.map(f64::from);
    let (width, height) = (b.img.width, b.img.height);
    let budgeted = effectcraft_effects::grow_sides([-left, -top], [f64::from(width) + right, f64::from(height) + bottom], width, height).unwrap_or_default();
    let grown = |side: u32, a: u32, b: u32| side.checked_add(a)?.checked_add(b);
    match (grown(width, padding[0], padding[2]), grown(height, padding[1], padding[3])) {
        (Some(w), Some(h)) if budgeted == padding => Ok([w, h]),
        _ => Err("the frame could not be padded as far as the plan asks".into()),
    }
}

fn layer_image(e: &mut Enc, ctx: &EffectCtx, frame: &GBuf, param: &str) -> Option<GpuImage> {
    let [w, h] = [frame.img.width, frame.img.height];
    if let Some(shared) = ctx.shared_layer_param(param) {
        if shared.buf.img.is_empty() {
            return Some(e.zeros(w, h));
        }
        let src = e.g.upload_buf(&shared.buf)?;
        return Some(fit(e, ctx, frame, &src, Placed { offset: shared.offset, scale: shared.buf.scale, size: shared.size }, false));
    }
    let fitted = fitted(e, ctx, frame, param, true, false)?;
    if fitted.is_some() {
        e.g.counters.plugin_layer_copied();
    }
    Some(fitted.unwrap_or_else(|| e.zeros(w, h)))
}

fn source_image(e: &mut Enc, ctx: &EffectCtx, frame: &GBuf, layer_time: f64) -> Option<GpuImage> {
    let Some(other) = ctx.env.host.and_then(|host| host.self_at(layer_time, ctx.env.effect_index)).filter(|other| !other.img.is_empty()) else {
        return Some(e.zeros(frame.img.width, frame.img.height));
    };
    let src = e.g.upload_image(&other.img)?;
    Some(fit(e, ctx, frame, &src, Placed { offset: other.offset, scale: other.scale, size: ctx.layer_size }, false))
}
