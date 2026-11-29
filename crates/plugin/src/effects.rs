use craft_plugin::{CoreCall, RasterCall};
use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, OnceLock};

use craft_plugin::{PixelAspect, Primaries, Shutter, TimeCx, Transfer, WorkingSpace};
use craft_plugin_host::{
    AuxPlanes, Call, CallHost, Camera, Channel, EffectSpec, Focus, Gradient as WireGradient, Headless, LayerPlacement, Layout, Light, LightKind, MaskPath,
    Memo, Offer, Param, ParamKind, ParamValues, ParamsAt, Pixels, Place, RasterCx, RasterRegistry, Read, Rect, Scene, Value as Wire,
};
use effectcraft_engine::color::ColorSpace;
use effectcraft_engine::effects::dynamic::{self, DynamicEffect, DynamicParam, GpuProgram, Grid, Planning};
use effectcraft_engine::effects::{Buf, EffectCtx, Image, LayerPixels, MaskShape, Params, SceneLightKind, util};
use effectcraft_engine::keyframe::{Gradient, Value};
use effectcraft_engine::project::{ChoiceOption, ParamUi};
use effectcraft_engine::raster::AuxChannels;
use effectcraft_engine::raster::channels3d::{self, AuxLookup};

use crate::manage::{Loaded, Plugins};

const PROBE_SIDE: u32 = 256;
const STAMP_LIFETIME: std::time::Duration = std::time::Duration::from_millis(500);

pub(crate) fn effect_id(plugin: &str, effect: &str) -> String {
    format!("{plugin}.{effect}")
}

pub(crate) struct Engine;

/// What EffectCraft answers of what an effect may read.
impl Offer for Engine {
    fn offers(&self, read: &Read) -> bool {
        matches!(read, Read::OtherFrames | Read::Scene | Read::Aux(_) | Read::Masks | Read::ParamHistory | Read::File(_))
    }
}

impl RasterRegistry for Engine {
    fn supports(&self, _kind: &craft_plugin_host::ParamKind) -> bool {
        true
    }

    fn register(&self, loaded: &Arc<Loaded>) {
        register(loaded);
    }

    fn unregister(&self, plugin: &str) {
        dynamic::unregister(plugin);
    }
}

fn register(loaded: &Arc<Loaded>) {
    let plugin_id = &loaded.bundle.manifest.id;
    for spec in &loaded.plugin.contributions().effects {
        let (render_plugin, render_spec) = (loaded.clone(), spec.clone());
        let (plugin, gpu_spec) = (loaded.clone(), spec.clone());
        let (margin_plugin, margin_spec) = (loaded.clone(), spec.clone());
        let (migrate_plugin, migrate_spec) = (loaded.clone(), spec.clone());
        let state_params = spec.params.clone();
        let identity_spec = spec.clone();
        let gpu: dynamic::GpuDyn = Box::new(move |ctx: &EffectCtx, grid: Grid, planning| gpu_program(&plugin, &gpu_spec, ctx, grid, planning));
        let id = effect_id(plugin_id, &spec.id);
        dynamic::register(DynamicEffect {
            owner: plugin_id.clone(),
            owner_name: loaded.bundle.manifest.name.clone(),
            version: loaded.bundle.manifest.version.clone(),
            id: id.clone(),
            name: spec.name.clone(),
            category: spec.category.clone(),
            params: spec.params.iter().map(declare).collect(),
            render: Box::new(move |ctx, buf| render(&render_plugin, &render_spec, ctx, buf)),
            shader: Some(Arc::from(spec.shader.as_deref().unwrap_or_default())),
            gpu: Some(gpu),
            time_dependent: spec.time_dependent,
            reads_other_frames: spec.reads.contains(&Read::OtherFrames),
            reads_comp_scene: spec.reads.contains(&Read::Scene),
            reads_masks: spec.reads.contains(&Read::Masks),
            reads_param_history: spec.reads.contains(&Read::ParamHistory),
            presets: spec.presets.iter().map(|preset| (preset.name.clone(), preset_values(spec, &preset.values))).collect(),
            revision: loaded.revision,
            files: Some(revision_stamp(loaded.clone())),
            margin: Some(Box::new(move |ctx, scale| margin(&margin_plugin, &margin_spec, ctx, scale))),
            state_version: spec.version,
            migrate: Some(Box::new(move |from, values| migrate(&migrate_plugin, &migrate_spec, from, values))),
            param_state: Some(Box::new(move |id, value| {
                state_params.iter().find(|param| param.id == id).map_or([true, true], |param| param_state(param, &state_params, value))
            })),
            aux: Channel::unique(&reads_aux(spec)).iter().flat_map(aux_lookups).collect(),
            identity: (!spec.identity.is_empty()).then(|| -> dynamic::IdentityDyn { Box::new(move |ctx| passes_through(&identity_spec, ctx)) }),
        });
        if spec.shader.is_none()
            && let Some(registered) = dynamic::get(&id)
        {
            let (probe_plugin, probe_spec) = (loaded.clone(), spec.clone());
            let _ = registered.gpu_probe.set(Box::new(move || default_plan_runs_on_gpu(&probe_plugin, &probe_spec)));
        }
    }
}

fn reads_aux(spec: &EffectSpec) -> Vec<Channel> {
    spec.reads.iter().filter_map(|read| if let Read::Aux(channel) = read { Some(channel.clone()) } else { None }).collect()
}

fn plan_runs_on_gpu(spec: &EffectSpec, plan: &craft_plugin_host::Plan) -> bool {
    spec.shader.is_some() || plan.passes.iter().all(|pass| pass.host.is_some())
}

fn mark_gpu_planned(id: &str) {
    if let Some(registered) = dynamic::get(id) {
        registered.gpu_planned.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

fn default_plan_runs_on_gpu(loaded: &Loaded, spec: &EffectSpec) -> bool {
    let grid = Grid { width: PROBE_SIDE, height: PROBE_SIDE, offset: [0.0; 2], scale: 1.0 };
    let layer_size = [f64::from(PROBE_SIDE); 2];
    let cx = RasterCx { params: wire_params(spec, &Params::default(), layer_size, grid), scale: 1.0, layer_size, size: [PROBE_SIDE; 2], ..RasterCx::default() };
    let layout = loaded.plugin.call::<Layout>(&Call::Raster(RasterCall::Layout { effect: spec.id.clone(), cx }), None, CallHost::Core(&mut Headless));
    layout.is_ok_and(|layout| layout.gpu.is_some_and(|plan| plan_runs_on_gpu(spec, &plan)))
}

fn revision_stamp(loaded: Arc<Loaded>) -> dynamic::StampDyn {
    let folders = vec![loaded.bundle.dir.clone(), loaded.data_dir.clone()];
    let recent: std::sync::Mutex<Option<(std::time::Instant, u64)>> = std::sync::Mutex::new(None);
    Box::new(move || {
        let files = {
            let mut recent = recent.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            match *recent {
                Some((at, stamp)) if at.elapsed() < STAMP_LIFETIME => stamp,
                _ => {
                    let stamp = crate::stamp::folders(&folders);
                    *recent = Some((std::time::Instant::now(), stamp));
                    stamp
                }
            }
        };
        let mut hasher = std::hash::DefaultHasher::new();
        (files, loaded.plugin.cache_generation()).hash(&mut hasher);
        hasher.finish()
    })
}

fn declare(param: &Param) -> DynamicParam {
    let (default, ui) = match &param.kind {
        ParamKind::Slider { default, min, max, soft, log, percent, integer } => {
            let [slider_min, slider_max] = soft.map(|[low, high]| [low.max(*min), high.min(*max)]).filter(|[low, high]| low < high).unwrap_or([*min, *max]);
            let decimals = match slider_max - slider_min {
                _ if *integer => 0,
                ..=10.0 => 2,
                _ => 1,
            };
            let log = *log && slider_min > 0.0;
            let ui = if log || *percent {
                ParamUi::Scaled { min: *min, max: *max, slider_min, slider_max, decimals, log, percent: *percent }
            } else {
                ParamUi::Slider { min: *min, max: *max, slider_min, slider_max, decimals }
            };
            (Value::Scalar(*default), ui)
        }
        ParamKind::Percent { default, .. } => (Value::Scalar(*default), ParamUi::Percent),
        ParamKind::Angle { default } => (Value::Scalar(*default), ParamUi::Angle),
        ParamKind::Checkbox { default } => (Value::Bool(*default), ParamUi::Checkbox),
        ParamKind::Choice { options, default } => {
            let options = options.iter().map(|option| ChoiceOption { id: option.id.clone(), label: option.label.clone() }).collect();
            (Value::Str(default.clone()), ParamUi::Choice { options })
        }
        ParamKind::Int { default, min, max } => {
            let (min, max) = (*min as f64, *max as f64);
            (Value::Scalar(*default as f64), ParamUi::Slider { min, max, slider_min: min, slider_max: max, decimals: 0 })
        }
        ParamKind::File { extensions, .. } => (Value::Str(String::new()), ParamUi::File { filters: extensions.clone() }),
        ParamKind::Point { default } => (Value::Vec2(*default), ParamUi::Point),
        ParamKind::Point3 { default } => (Value::Vec3(*default), ParamUi::Point3),
        ParamKind::Color { default } => (Value::Color(*default), ParamUi::Color),
        ParamKind::Text { default } => (Value::Str(default.clone()), ParamUi::Text),
        ParamKind::Custom { default } => (Value::Str(default.clone()), ParamUi::Custom),
        ParamKind::Layer => (Value::Layer(None), ParamUi::Layer),
        ParamKind::Mask => (Value::Enum(0), ParamUi::Mask),
        ParamKind::Gradient { default } => (Value::Gradient(app_gradient(default)), ParamUi::Gradient),
        ParamKind::Curve { default, channels } => {
            (Value::Str(craft_plugin_host::default_curves_text(default, *channels)), ParamUi::Curve { channels: *channels })
        }
        ParamKind::Button => (Value::Bool(false), ParamUi::Button),
    };
    DynamicParam { id: param.id.clone(), name: param.name.clone(), default, ui }
}

fn app_gradient(gradient: &WireGradient) -> Gradient {
    Gradient {
        colors: gradient.colors.iter().map(|(at, color)| (*at, color.map(|c| c as f32))).collect(),
        opacities: gradient.opacities.iter().map(|(at, opacity)| (*at, *opacity as f32)).collect(),
    }
}

pub(crate) fn preset_values(spec: &EffectSpec, values: &BTreeMap<String, Wire>) -> Vec<(String, Value)> {
    spec.params.iter().filter_map(|param| Some((param.id.clone(), Placed::from_wire(param, values.get(&param.id)?.clone())?))).collect()
}

struct Placed(Grid);

impl ParamValues for Placed {
    type Value = Value;

    fn from_wire(param: &Param, value: Wire) -> Option<Value> {
        Some(match (&param.kind, param.fit(value).ok()?) {
            (_, Wire::File(file)) => Value::Str(file.path),
            (ParamKind::Mask | ParamKind::Layer, _) => return None,
            (_, Wire::Number(n)) => Value::Scalar(n),
            (_, Wire::Bool(b)) => Value::Bool(b),
            (ParamKind::Point { .. }, Wire::List(v)) => Value::Vec2([v[0], v[1]]),
            (ParamKind::Point3 { .. }, Wire::List(v)) => Value::Vec3([v[0], v[1], v[2]]),
            (_, Wire::List(v)) => Value::Color([v[0], v[1], v[2], v[3]]),
            (_, Wire::Text(text)) => Value::Str(text),
            (_, Wire::Gradient(gradient)) => Value::Gradient(app_gradient(&gradient)),
        })
    }

    fn to_wire(&self, param: &Param, value: &Value) -> Wire {
        let grid = self.0;
        match &param.kind {
            ParamKind::Slider { .. } | ParamKind::Percent { .. } | ParamKind::Angle { .. } => Wire::Number(value.as_f64()),
            ParamKind::Checkbox { .. } => Wire::Bool(value.as_bool()),
            ParamKind::Mask => Wire::Number(f64::from(value.as_enum())),
            ParamKind::Int { .. } => Wire::Number(value.as_f64().round()),
            ParamKind::Choice { .. } => choice_id(param, value),
            ParamKind::File { .. } => match value {
                Value::Str(path) => craft_plugin_host::file_ref(std::path::Path::new(path))
                    .map_or_else(|_| Wire::File(craft_plugin::FileRef { path: path.clone(), ..Default::default() }), Wire::File),
                _ => Wire::File(craft_plugin::FileRef::default()),
            },
            ParamKind::Point { .. } => Wire::List(to_px(grid, value.as_vec2()).to_vec()),
            ParamKind::Point3 { .. } => {
                let [x, y, z] = value.as_vec3();
                let [x, y] = to_px(grid, [x, y]);
                Wire::List(vec![x, y, z * grid.scale])
            }
            ParamKind::Color { .. } => Wire::List(value.as_color().iter().map(|c| f64::from(*c)).collect()),
            ParamKind::Text { .. } | ParamKind::Custom { .. } | ParamKind::Curve { .. } => match value {
                Value::Str(text) => Wire::Text(text.clone()),
                _ => Wire::Text(String::new()),
            },
            ParamKind::Layer | ParamKind::Button => Wire::Bool(value.as_layer().is_some()),
            ParamKind::Gradient { .. } => match value {
                Value::Gradient(gradient) => Wire::Gradient(WireGradient {
                    colors: gradient.colors.iter().map(|(at, color)| (*at, color.map(f64::from))).collect(),
                    opacities: gradient.opacities.iter().map(|(at, opacity)| (*at, f64::from(*opacity))).collect(),
                }),
                _ => Wire::Gradient(WireGradient::default()),
            },
        }
    }
}

pub fn plugin_param(session: &effectcraft_engine::Session, effect: &str, param: &str) -> Option<Param> {
    let (_, loaded, local) = crate::manage::effect_owner(session, effect).ok()?;
    let spec = loaded.plugin.contributions().effects.iter().find(|spec| spec.id == local)?;
    spec.params.iter().find(|declared| declared.id == param).cloned()
}

fn param_state(param: &Param, params: &[Param], value: &dyn Fn(&str) -> Option<Value>) -> [bool; 2] {
    let wire = |id: &str| {
        let saved = value(id)?;
        match params.iter().find(|sibling| sibling.id == id) {
            Some(sibling @ Param { kind: ParamKind::Choice { .. }, .. }) => Some(choice_id(sibling, &saved)),
            _ => saved_to_wire(&saved),
        }
    };
    [param.visible(wire), param.enabled(wire)]
}

/// A choice's saved value on the wire: its option id, the id at an index a project saved before API 3 (as
/// `Param::load` reads it), else the default.
fn choice_id(param: &Param, value: &Value) -> Wire {
    let saved = match value {
        Value::Str(id) => Wire::Text(id.clone()),
        Value::Enum(at) => Wire::Number(f64::from(*at)),
        _ => Wire::Bool(false),
    };
    param.load(saved, [1.0, 1.0]).0
}

pub(crate) fn saved_to_wire(value: &Value) -> Option<Wire> {
    Some(match value {
        Value::Scalar(n) => Wire::Number(*n),
        Value::Enum(n) => Wire::Number(f64::from(*n)),
        Value::Bool(b) => Wire::Bool(*b),
        Value::Vec2(v) => Wire::List(v.to_vec()),
        Value::Vec3(v) => Wire::List(v.to_vec()),
        Value::Color(c) => Wire::List(c.to_vec()),
        Value::Str(text) => Wire::Text(text.clone()),
        Value::Gradient(gradient) => Wire::Gradient(WireGradient {
            colors: gradient.colors.iter().map(|(at, color)| (*at, color.map(f64::from))).collect(),
            opacities: gradient.opacities.iter().map(|(at, opacity)| (*at, f64::from(*opacity))).collect(),
        }),
        _ => return None,
    })
}

fn wire_to_saved(spec: &EffectSpec, id: &str, value: Wire) -> Option<Value> {
    if let Some(param) = spec.params.iter().find(|param| param.id == id) {
        return Placed::from_wire(param, value);
    }
    Some(match value {
        Wire::File(file) => Value::Str(file.path),
        Wire::Number(n) => Value::Scalar(n),
        Wire::Bool(b) => Value::Bool(b),
        Wire::List(v) if v.len() == 2 => Value::Vec2([v[0], v[1]]),
        Wire::List(v) if v.len() == 3 => Value::Vec3([v[0], v[1], v[2]]),
        Wire::List(v) if v.len() == 4 => Value::Color([v[0], v[1], v[2], v[3]]),
        Wire::Text(text) => Value::Str(text),
        Wire::Gradient(gradient) => Value::Gradient(app_gradient(&gradient)),
        Wire::List(_) => return None,
    })
}

fn migrate(loaded: &Loaded, spec: &EffectSpec, from: u32, values: &mut BTreeMap<String, Value>) -> Result<(), String> {
    let sent: BTreeMap<String, Wire> = values.iter().filter_map(|(id, value)| Some((id.clone(), saved_to_wire(value)?))).collect();
    let call = Call::Core(CoreCall::Migrate { effect: spec.id.clone(), from, values: sent.clone() });
    let migrated: BTreeMap<String, Wire> = loaded.plugin.call(&call, None, CallHost::Core(&mut Headless)).map_err(|error| error.to_string())?;
    for id in sent.keys().filter(|id| !migrated.contains_key(*id)) {
        values.remove(id);
    }
    for (id, value) in migrated.into_iter().filter(|(id, value)| sent.get(id) != Some(value)) {
        let saved = wire_to_saved(spec, &id, value).ok_or_else(|| format!("the migration gave `{id}` a value it cannot hold"))?;
        values.insert(id, saved);
    }
    Ok(())
}

fn grid_of(buf: &Buf) -> Grid {
    Grid { width: buf.img.width, height: buf.img.height, offset: buf.offset, scale: buf.scale }
}

fn to_px(grid: Grid, point: [f64; 2]) -> [f64; 2] {
    [point[0] * grid.scale + grid.offset[0], point[1] * grid.scale + grid.offset[1]]
}

fn declared_default(param: &Param, layer_size: [f64; 2]) -> Value {
    match declare(param).default {
        Value::Vec2([x, y]) => Value::Vec2([x * layer_size[0], y * layer_size[1]]),
        Value::Vec3([x, y, z]) => Value::Vec3([x * layer_size[0], y * layer_size[1], z]),
        other => other,
    }
}

pub(crate) fn wire_params(spec: &EffectSpec, params: &Params, layer_size: [f64; 2], grid: Grid) -> BTreeMap<String, Wire> {
    let placed = Placed(grid);
    let convert = |param: &Param| match params.get(&param.id) {
        Some(value) => placed.to_wire(param, value),
        None => placed.to_wire(param, &declared_default(param, layer_size)),
    };
    spec.params.iter().filter_map(|param| Some((param.id.clone(), param.fit(convert(param)).ok()?))).collect()
}

fn warn_dropped_stops(loaded: &Loaded, spec: &EffectSpec, ctx: &EffectCtx, grid: Grid) {
    for param in spec.params.iter().filter(|param| matches!(param.kind, ParamKind::Gradient { .. })) {
        if let Some(value @ Value::Gradient(_)) = ctx.params.get(&param.id) {
            let wire = Placed(grid).to_wire(param, value);
            loaded.plugin.warn_dropped_stops(&spec.id, &param.id, &wire);
        }
    }
}

fn render_cx(loaded: &Loaded, spec: &EffectSpec, ctx: &EffectCtx, grid: Grid) -> RasterCx {
    warn_dropped_stops(loaded, spec, ctx, grid);
    RasterCx {
        params: wire_params(spec, ctx.params, ctx.layer_size, grid),
        scale: grid.scale,
        layer_size: ctx.layer_size,
        offset: grid.offset,
        size: [grid.width, grid.height],
        instance: ctx.env.instance,
        float: ctx.env.float_depth,
        space: working_space(ctx.env.working_space, ctx.env.working_linear),
        time: Some(TimeCx {
            time: ctx.time,
            comp_time: ctx.env.comp_time,
            frame_rate: ctx.fps(),
            shutter: ctx.env.shutter.map(|(angle, phase, samples)| Shutter { angle, phase, samples }),
            span: ctx.env.comp.map(|comp| comp.layer_in_out),
            comp_duration: ctx.env.comp.map_or(0.0, |comp| comp.duration),
        }),
        seed: ctx.seed,
        pixel_aspect: ctx.env.comp.map_or_else(PixelAspect::default, |comp| pixel_aspect(comp.pixel_aspect)),
        adjustment: ctx.adjustment,
    }
}

pub(crate) fn pixel_aspect(aspect: f64) -> PixelAspect {
    if aspect.is_finite() && aspect > 0.0 { PixelAspect(aspect) } else { PixelAspect::default() }
}

/// The working space as API 3 names it: primaries and transfer. A space the kit has no primaries for renders as linear
/// or sRGB-encoded Rec.709, as before.
pub(crate) fn working_space(space: Option<ColorSpace>, linear: bool) -> WorkingSpace {
    let transfer = if linear { Transfer::Linear } else { Transfer::Srgb };
    let (primaries, transfer) = match space {
        Some(ColorSpace::Rec2020) => (Primaries::Rec2020, transfer),
        Some(ColorSpace::DisplayP3) => (Primaries::P3, transfer),
        Some(ColorSpace::AcesCg) => (Primaries::AcesCg, Transfer::Linear),
        Some(ColorSpace::Rec2100Pq) => (Primaries::Rec2020, Transfer::Pq),
        Some(ColorSpace::Rec2100Hlg) => (Primaries::Rec2020, Transfer::Hlg),
        _ => (Primaries::Rec709, transfer),
    };
    WorkingSpace { primaries, transfer, hdr_white_nits: None }
}

impl Plugins {
    pub fn instance_error(&self, effect_id: &str, instance: u64) -> Option<String> {
        let kept = self.effect_owner(effect_id).ok().and_then(|(_, loaded, local)| loaded.plugin.render_error(&local, instance));
        kept.or_else(|| self.render_error(effect_id))
    }
}

type SourceAux = OnceLock<Option<Arc<AuxChannels>>>;

struct RenderHost<'a, 'b> {
    ctx: &'a EffectCtx<'b>,
    grid: Grid,
    spec: &'a EffectSpec,
    aux: &'a SourceAux,
}

fn source_aux(cell: &SourceAux, ctx: &EffectCtx) -> Option<Arc<AuxChannels>> {
    cell.get_or_init(|| ctx.env.host.and_then(|host| host.aux())).clone()
}

impl RenderHost<'_, '_> {
    fn on_grid(&self, other: &LayerPixels) -> Option<Pixels> {
        let grid = Buf { img: Image { width: self.grid.width, height: self.grid.height, data: Vec::new() }, offset: self.grid.offset, scale: self.grid.scale };
        let image = util::fit_layer(self.ctx, &grid, other, false);
        Some(Pixels { width: image.width, height: image.height, data: image.data })
    }
}

impl RenderHost<'_, '_> {
    fn host_cancel(&self) -> Option<std::sync::Arc<std::sync::atomic::AtomicBool>> {
        self.ctx.env.host?.cancel()
    }

    fn host_finish(&mut self, written: &mut [craft_plugin_host::Pixel]) {
        self.ctx.quantize_chunk(written);
    }

    fn host_layer(&mut self, param: &str, comp_time: Option<f64>) -> Option<Pixels> {
        let other = match comp_time {
            None => self.ctx.layer_param(param, true)?,
            Some(time) => {
                let layer = self.ctx.params.get(param)?.as_layer()?;
                self.ctx.env.host?.layer_at(layer, time, true)?
            }
        };
        self.on_grid(&other)
    }

    fn host_source(&mut self, layer_time: f64) -> Option<Pixels> {
        let buf = self.ctx.env.host?.self_at(layer_time, self.ctx.env.effect_index)?;
        self.on_grid(&LayerPixels { buf, size: self.ctx.layer_size })
    }

    fn host_masks(&mut self) -> Vec<MaskPath> {
        let grid = self.grid;
        let outlines = self.ctx.env.host.map(|host| host.mask_outlines()).unwrap_or_default();
        let placed = |points: &[[f64; 2]]| points.iter().map(|point| to_px(grid, *point)).collect::<Vec<_>>();
        let scaled = |tangents: &[[f64; 2]]| tangents.iter().map(|tangent| [tangent[0] * grid.scale, tangent[1] * grid.scale]).collect::<Vec<_>>();
        let convert = |(place, mask): (usize, &MaskShape)| {
            let flat = MaskPath { name: mask.name.clone(), points: placed(&mask.points), closed: mask.closed, inverted: mask.inverted, ..MaskPath::default() };
            let Some(outline) = outlines.get(place) else { return flat };
            MaskPath {
                vertices: placed(&outline.path.vertices),
                ins: scaled(&outline.path.in_tangents),
                outs: scaled(&outline.path.out_tangents),
                mode: match outline.mode {
                    effectcraft_engine::project::MaskMode::None => craft_plugin::MaskMode::None,
                    effectcraft_engine::project::MaskMode::Add => craft_plugin::MaskMode::Add,
                    effectcraft_engine::project::MaskMode::Subtract => craft_plugin::MaskMode::Subtract,
                    effectcraft_engine::project::MaskMode::Intersect => craft_plugin::MaskMode::Intersect,
                    effectcraft_engine::project::MaskMode::Lighten => craft_plugin::MaskMode::Lighten,
                    effectcraft_engine::project::MaskMode::Darken => craft_plugin::MaskMode::Darken,
                    effectcraft_engine::project::MaskMode::Difference => craft_plugin::MaskMode::Difference,
                },
                feather: outline.feather.map(|side| side * grid.scale),
                expansion: outline.expansion * grid.scale,
                opacity: outline.opacity,
                ..flat
            }
        };
        self.ctx.env.masks.iter().enumerate().map(convert).collect()
    }

    fn host_mask_coverage(&mut self, mask: Option<u32>, rows: Option<[u32; 2]>, size: Option<[u32; 2]>) -> Result<Option<craft_plugin_host::Coverage>, String> {
        let Some(host) = self.ctx.env.host else { return Ok(None) };
        let Grid { width: frame_width, height: frame_height, offset, scale } = self.grid;
        let [width, height] = size.unwrap_or([frame_width, frame_height]);
        if width > frame_width || height > frame_height {
            return Err(format!("mask coverage is given up to the frame's {frame_width}x{frame_height}, not at {width}x{height}"));
        }
        let fit = f64::from(width) / f64::from(frame_width.max(1));
        if (f64::from(frame_height) * fit - f64::from(height)).abs() > 1.0 {
            return Err(format!("mask coverage keeps the frame's proportions; {width}x{height} does not fit {frame_width}x{frame_height}"));
        }
        let [first, count] = rows.unwrap_or([0, height]);
        let rows = first.min(height)..first.saturating_add(count).min(height);
        let size = [width, rows.len() as u32];
        let offset = [offset[0] * fit, offset[1] * fit - f64::from(rows.start)];
        let values = host.mask_coverage(mask.map(|place| place as usize), size, scale * fit, offset);
        Ok(values.map(|values| craft_plugin_host::Coverage { width, height: size[1], values }))
    }

    fn host_aux(&mut self, channels: &[Channel], rows: Option<[u32; 2]>, size: Option<[u32; 2]>) -> Result<Option<AuxPlanes>, String> {
        let wanted: Vec<AuxLookup> = channels.iter().flat_map(aux_lookups).collect();
        let held = source_aux(self.aux, self.ctx).filter(|aux| wanted.iter().all(|lookup| aux_plane(aux, lookup).is_some()));
        let asked = || self.ctx.env.host.and_then(|host| host.aux_for(&channels3d::AuxNeed::Lookups(wanted.clone())));
        let Some(aux) = held.or_else(asked).or_else(|| source_aux(self.aux, self.ctx)) else { return Ok(None) };
        let Grid { width: frame_width, height: frame_height, offset, scale } = self.grid;
        let [width, height] = size.unwrap_or([frame_width, frame_height]);
        let [first, count] = rows.unwrap_or([0, height]);
        let rows = first.min(height)..first.saturating_add(count).min(height);
        let found: Vec<(Channel, Vec<&[f32]>)> = channels
            .iter()
            .filter_map(|channel| Some((channel.clone(), aux_lookups(channel).iter().map(|lookup| aux_plane(&aux, lookup)).collect::<Option<_>>()?)))
            .collect();
        let bytes = Channel::read_bytes(width, rows.len() as u32, &found.iter().map(|(channel, _)| channel.clone()).collect::<Vec<_>>())?;
        let mut planes: Vec<(Channel, Vec<f32>)> = Vec::with_capacity(found.len());
        for (channel, sources) in &found {
            let mut plane = Vec::new();
            plane.try_reserve_exact(width as usize * rows.len() * sources.len()).map_err(|_| format!("no memory for {bytes} bytes of channels"))?;
            planes.push((channel.clone(), plane));
        }
        let step = [f64::from(frame_width) / f64::from(width.max(1)), f64::from(frame_height) / f64::from(height.max(1))];
        for y in rows.clone() {
            for x in 0..width {
                let centre = [(f64::from(x) + 0.5) * step[0], (f64::from(y) + 0.5) * step[1]];
                let [ax, ay] = effectcraft_engine::effects::aux_point(scale, offset, centre);
                let at = aux.index_at(ax, ay);
                for ((channel, sources), (_, plane)) in found.iter().zip(&mut planes) {
                    let outside = if *channel == Channel::Depth { channels3d::BACKGROUND_DEPTH } else { 0.0 };
                    plane.extend(sources.iter().map(|source| at.and_then(|i| source.get(i).copied()).unwrap_or(outside)));
                }
            }
        }
        Ok(Some(AuxPlanes { width, height: rows.len() as u32, planes }))
    }

    fn host_params_at(&mut self, layer_time: f64) -> Option<ParamsAt> {
        let host = self.ctx.env.host?;
        let params = host.params_at(layer_time)?;
        Some(ParamsAt {
            params: wire_params(self.spec, &params, self.ctx.layer_size, self.grid),
            history: host.param_history(),
            comp_time: host.comp_time_of(layer_time),
        })
    }

    fn host_scene(&mut self) -> Option<Scene> {
        Some(wire_scene(self.ctx.env.host?.comp_scene()?))
    }

    fn host_scene_at(&mut self, comp_time: f64) -> Option<Scene> {
        Some(wire_scene(self.ctx.env.host?.comp_scene_at(comp_time)?))
    }

    fn host_data(&mut self, plugin: &str, _place: Place, key: &str) -> Result<Option<Vec<u8>>, String> {
        Ok(self.ctx.env.host.and_then(|host| host.layer_data(plugin, key)))
    }

    fn host_placement(&mut self, param: &str, comp_time: Option<f64>) -> Option<LayerPlacement> {
        let layer = self.ctx.params.get(param)?.as_layer()?;
        let placement = self.ctx.env.host?.placement(layer, comp_time)?;
        Some(LayerPlacement { matrix: placement.matrix, opacity: placement.opacity, size: placement.size })
    }
}

impl craft_plugin_host::CoreHost for RenderHost<'_, '_> {
    fn revision(&self) -> u64 {
        0
    }

    fn access(&self, _a_command: &str, _a_params: &serde_json::Value) -> craft_plugin_host::Access {
        craft_plugin_host::Access::Refused("commands are not available here".into())
    }

    fn command(&mut self, _a_id: &str, _a_params: serde_json::Value) -> craft_plugin_host::Answer<serde_json::Value> {
        craft_plugin_host::Answer::Refused("commands are not available here".into())
    }

    fn notify(&mut self, _a_message: &str) {}

    fn pick_file(&mut self, _a_request: &craft_plugin::PickFile) -> craft_plugin_host::Answer<Option<std::path::PathBuf>> {
        craft_plugin_host::Answer::Refused("a file dialog is not available here".into())
    }

    fn form(&mut self, _a_form: &craft_plugin::Form) -> craft_plugin_host::Answer<Option<std::collections::BTreeMap<String, craft_plugin::Value>>> {
        craft_plugin_host::Answer::Refused("a form cannot open here".into())
    }

    fn command_state(&mut self, _a_command: &str, _a_enabled: bool, _a_checked: Option<bool>) -> Result<(), String> {
        Err("this app does not show plugin command state".into())
    }

    fn panel(&mut self, _a_panel: &str, _a_instance: Option<&str>, _a_open: bool) -> Result<(), String> {
        Err("this app cannot open or close plugin panels".into())
    }

    fn project_closed(&self) -> Option<std::sync::Arc<std::sync::atomic::AtomicBool>> {
        None
    }

    fn cancel(&self) -> Option<std::sync::Arc<std::sync::atomic::AtomicBool>> {
        self.host_cancel()
    }

    fn clipboard(&mut self) -> Result<String, String> {
        Err("the clipboard is not available here".into())
    }

    fn set_clipboard(&mut self, _a_text: &str) -> Result<(), String> {
        Err("the clipboard is not available here".into())
    }

    fn data(&mut self, _a_plugin: &str, _a_place: craft_plugin::Place, _a_key: &str) -> Result<Option<Vec<u8>>, String> {
        self.host_data(_a_plugin, _a_place, _a_key)
    }

    fn set_data(&mut self, _a_plugin: &str, _a_place: craft_plugin::Place, _a_key: &str, _a_value: Option<Vec<u8>>) -> Result<(), String> {
        Err("this app keeps no plugin data here".into())
    }
}

impl craft_plugin_host::RasterHost for RenderHost<'_, '_> {
    /// The file the param names now: the project relinks a moved file on open, so its path is the file's.
    fn file(&mut self, param: &str) -> Result<Vec<u8>, String> {
        match self.ctx.params.get(param) {
            Some(Value::Str(path)) if !path.is_empty() => std::fs::read(path).map_err(|error| format!("{path}: {error}")),
            _ => Err(format!("`{param}` names no file")),
        }
    }

    fn effect(&self) -> &craft_plugin::EffectSpec {
        self.spec
    }

    fn layer(&mut self, _a_param: &str) -> Option<craft_plugin_host::Pixels> {
        self.host_layer(_a_param, None)
    }

    fn masks(&mut self) -> Vec<craft_plugin::MaskPath> {
        self.host_masks()
    }

    fn mask_coverage(
        &mut self,
        _a_mask: Option<u32>,
        _a_rows: Option<[u32; 2]>,
        _a_size: Option<[u32; 2]>,
    ) -> Result<Option<craft_plugin_host::Coverage>, String> {
        self.host_mask_coverage(_a_mask, _a_rows, _a_size)
    }

    fn aux(
        &mut self,
        _a_channels: &[craft_plugin::Channel],
        _a_rows: Option<[u32; 2]>,
        _a_size: Option<[u32; 2]>,
    ) -> Result<Option<craft_plugin_host::AuxPlanes>, String> {
        self.host_aux(_a_channels, _a_rows, _a_size)
    }

    fn read_key(&mut self, _a_read: &craft_plugin::Read) -> u64 {
        0
    }

    fn finish(&mut self, _a_written: &mut [craft_plugin::Pixel]) {
        self.host_finish(_a_written)
    }

    fn finish_writes(&self) -> bool {
        true
    }
}

impl craft_plugin_host::TimeReadsHost for RenderHost<'_, '_> {
    fn layer_at(&mut self, _a_param: &str, _a_comp_time: f64) -> Option<craft_plugin_host::Pixels> {
        self.host_layer(_a_param, Some(_a_comp_time))
    }

    fn source(&mut self, _a_layer_time: f64) -> Option<craft_plugin_host::Pixels> {
        self.host_source(_a_layer_time)
    }

    fn params_at(&mut self, _a_layer_time: f64) -> Option<craft_plugin::ParamsAt> {
        self.host_params_at(_a_layer_time)
    }

    fn frame(&mut self, _a_request: &craft_plugin::FrameRequest) -> Result<craft_plugin_host::Pixels, String> {
        Err("frames are not available here".into())
    }

    fn audio(&mut self, _a_request: &craft_plugin::AudioRequest) -> Result<craft_plugin_host::Samples, String> {
        Err("audio is not available here".into())
    }
}

impl craft_plugin_host::SceneHost for RenderHost<'_, '_> {
    fn scene(&mut self) -> Option<craft_plugin::Scene> {
        self.host_scene()
    }

    fn scene_at(&mut self, _a_comp_time: f64) -> Option<craft_plugin::Scene> {
        self.host_scene_at(_a_comp_time)
    }

    fn placement(&mut self, _a_param: &str, _a_comp_time: Option<f64>) -> Option<craft_plugin::LayerPlacement> {
        self.host_placement(_a_param, _a_comp_time)
    }
}

impl craft_plugin_host::RasterCallHost for RenderHost<'_, '_> {
    fn time(&mut self) -> Option<&mut dyn craft_plugin_host::TimeReadsHost> {
        Some(self)
    }

    fn scene(&mut self) -> Option<&mut dyn craft_plugin_host::SceneHost> {
        Some(self)
    }
}

fn aux_lookups(channel: &Channel) -> Vec<AuxLookup> {
    let find = AuxLookup::find;
    match channel {
        Channel::Depth => vec![find(&channels3d::DEPTH_NAMES)],
        Channel::Normal => channels3d::NORMAL_NAMES.map(find).into(),
        Channel::Uv => channels3d::UV_NAMES[..2].iter().map(|names| find(names)).collect(),
        Channel::ObjectId => vec![find(&channels3d::OBJECT_ID_NAMES)],
        Channel::MaterialId => vec![find(&channels3d::MATERIAL_ID_NAMES)],
        Channel::Coverage => vec![find(&channels3d::COVERAGE_NAMES)],
        Channel::Background => channels3d::BACKGROUND_NAMES.map(find).into(),
        Channel::Named(name) => vec![AuxLookup::Name(name.trim().to_string())],
    }
}

fn aux_plane<'a>(aux: &'a AuxChannels, lookup: &AuxLookup) -> Option<&'a [f32]> {
    match lookup {
        AuxLookup::Name(name) => aux.get(name),
        AuxLookup::Find(names) => aux.find(&names.iter().map(String::as_str).collect::<Vec<_>>()),
        AuxLookup::Crypto { .. } => None,
    }
}

fn wire_scene(scene: effectcraft_engine::effects::CompScene) -> Scene {
    let camera = scene.view.map(|camera| Camera {
        view: camera.layer_to_camera_rows,
        position: camera.eye,
        zoom: camera.zoom,
        focus: camera.focus.map(|[distance, aperture, blur]| Focus { distance, aperture, blur }),
    });
    let light = |light: &effectcraft_engine::effects::SceneLight| Light {
        kind: match light.kind {
            SceneLightKind::Parallel => LightKind::Parallel,
            SceneLightKind::Ambient => LightKind::Ambient,
            SceneLightKind::Spot => LightKind::Spot,
            SceneLightKind::Point => LightKind::Point,
        },
        position: light.pos,
        direction: light.travel_direction,
        colour: light.color,
        intensity: light.intensity,
        cone_angle: light.cone_degrees,
        feather: light.feather,
    };
    Scene { projection: scene.camera, camera_layer: scene.camera_layer, camera, lights: scene.lights.iter().map(light).collect() }
}

type Planned = Result<Layout, craft_plugin_host::PluginError>;

fn layout(loaded: &Loaded, spec: &EffectSpec, ctx: &EffectCtx, grid: Grid, aux: &SourceAux) -> Planned {
    staged_layout(loaded, spec, ctx, grid, aux, None)
}

fn staged_layout(loaded: &Loaded, spec: &EffectSpec, ctx: &EffectCtx, grid: Grid, aux: &SourceAux, memo: Option<&Memo>) -> Planned {
    let call = Call::Raster(RasterCall::Layout { effect: spec.id.clone(), cx: render_cx(loaded, spec, ctx, grid) });
    let mut host = RenderHost { ctx, grid, spec, aux };
    let layout = match memo {
        Some(memo) => loaded.plugin.call_staged(&call, CallHost::Raster(&mut host), memo),
        None => loaded.plugin.call(&call, None, CallHost::Raster(&mut host)),
    };
    let mut layout: Layout = layout?;
    layout.padding = craft_plugin_host::applied_padding(layout.padding, [grid.width, grid.height]);
    Ok(layout)
}

pub(crate) fn passes_through(spec: &EffectSpec, ctx: &EffectCtx) -> bool {
    let [width, height] = ctx.layer_size.map(|side| side.ceil().clamp(1.0, f64::from(u32::MAX)) as u32);
    let grid = Grid { width, height, offset: [0.0; 2], scale: 1.0 };
    spec.is_identity(&wire_params(spec, ctx.params, ctx.layer_size, grid))
}

fn margin(loaded: &Loaded, spec: &EffectSpec, ctx: &EffectCtx, scale: f64) -> Option<f64> {
    if spec.reads.contains(&Read::OtherFrames) || !reads_aux(spec).is_empty() {
        return None;
    }
    let [width, height] = ctx.layer_size.map(|side| (side * scale).ceil().clamp(1.0, f64::from(u32::MAX)) as u32);
    let layout = layout(loaded, spec, ctx, Grid { width, height, offset: [0.0; 2], scale }, &SourceAux::new()).ok()?;
    if layout.reach != Some(0) || layout.maps_input || layout.gpu.is_some_and(|plan| !plan.layers.is_empty()) {
        return None;
    }
    Some(f64::from(layout.padding.into_iter().max().unwrap_or(0)) / scale)
}

fn shown_area(ctx: &EffectCtx, grid: Grid) -> Option<Rect> {
    let shown = ctx.env.host?.shown()?;
    let [left, top, right, bottom] = shown.part;
    let step = f64::from(shown.grid);
    let edge = |at: f64, round: fn(f64) -> f64| (round(at / step) * step).clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32;
    let [left, top] = to_px(grid, [left, top]).map(|at| edge(at, f64::floor));
    let [right, bottom] = to_px(grid, [right, bottom]).map(|at| edge(at, f64::ceil));
    Some(Rect { left, top, right, bottom })
}

fn render(loaded: &Loaded, spec: &EffectSpec, ctx: &EffectCtx, mut buf: Buf) -> Buf {
    let aux = SourceAux::new();
    let (layout, unplanned) = match layout(loaded, spec, ctx, grid_of(&buf), &aux) {
        Ok(layout) => (layout, None),
        Err(craft_plugin_host::PluginError::Cancelled) => return buf,
        Err(why) => (Layout::default(), Some(why.to_string())),
    };
    if !reads_aux(spec).is_empty() {
        source_aux(&aux, ctx);
    }
    if spec.shader.is_none() && layout.gpu.as_ref().is_some_and(|plan| plan_runs_on_gpu(spec, plan)) {
        mark_gpu_planned(&effect_id(&loaded.bundle.manifest.id, &spec.id));
    }
    buf.pad_sides(layout.padding);
    let grid = grid_of(&buf);
    let cx = render_cx(loaded, spec, ctx, grid);
    let host = || RenderHost { ctx, grid, spec, aux: &aux };
    let passes = layout.gpu.as_ref().filter(|plan| layout.cpu && plan.runs_on_cpu());
    let shown = shown_area(ctx, grid);
    let size = [grid.width, grid.height];
    let rendered = match passes {
        Some(plan) => loaded.plugin.run_passes(&spec.id, &cx, plan, &mut buf.img.data, host),
        None => loaded.plugin.render(&spec.id, &cx, &layout, shown, &mut buf.img.data, host).map(|area| {
            let kept = shown.map_or(Rect::of_size(size), |shown| shown.clipped(size)).union(area);
            buf.img.width = area.width();
            buf.img.height = area.height();
            buf.offset = [buf.offset[0] - f64::from(area.left), buf.offset[1] - f64::from(area.top)];
            buf.pad_sides([area.left - kept.left, area.top - kept.top, kept.right - area.right, kept.bottom - area.bottom].map(|side| side as u32));
            if kept.is_empty() {
                buf.img = Image::new(1, 1);
            }
        }),
    };
    if matches!(rendered, Err(craft_plugin_host::PluginError::Cancelled)) {
        return buf;
    }
    let finished_in_bands = passes.is_none() && rendered.is_ok();
    let stopped = dynamic::get(&effect_id(&loaded.bundle.manifest.id, &spec.id)).and_then(|r| r.gpu_stopped.get().map(|why| format!("on the GPU: {why}")));
    let error = unplanned.or_else(|| rendered.err().map(|e| e.to_string())).or_else(|| stopped.clone());
    if loaded.report(&spec.id, error.clone())
        && error == stopped
        && let Some(stop) = stopped
    {
        loaded.plugin.warn(format!("effect `{}` {stop}", spec.id));
    }
    if finished_in_bands { buf } else { ctx.quantized(buf) }
}

fn gpu_program(loaded: &Loaded, spec: &EffectSpec, ctx: &EffectCtx, grid: Grid, planning: Planning) -> Option<GpuProgram> {
    let memo = Memo::default();
    let program = planned(loaded, spec, ctx, grid, &memo);
    if planning == Planning::Frame {
        loaded.plugin.keep(memo);
    }
    program
}

fn planned(loaded: &Loaded, spec: &EffectSpec, ctx: &EffectCtx, grid: Grid, memo: &Memo) -> Option<GpuProgram> {
    let refused = |why: String| {
        loaded.report(&spec.id, Some(why));
        None
    };
    let mut layout = match staged_layout(loaded, spec, ctx, grid, &SourceAux::new(), Some(memo)) {
        Ok(layout) => layout,
        Err(craft_plugin_host::PluginError::Cancelled) => return None,
        Err(why) => return refused(why.to_string()),
    };
    layout.gpu = layout.gpu.filter(|plan| plan_runs_on_gpu(spec, plan));
    GpuProgram::from_layout(layout, [grid.width, grid.height], spec.reads.contains(&Read::OtherFrames), |key| loaded.plugin.cached_in(memo, key))
        .unwrap_or_else(refused)
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_plugin_host::RasterHost as _;

    fn ctx_with<'a>(params: &'a Params) -> EffectCtx<'a> {
        EffectCtx { params, time: 0.0, layer_size: [64.0, 36.0], seed: 0, adjustment: false, env: Default::default() }
    }

    #[test]
    fn identity_rules_read_the_param_values_of_the_layer() {
        let spec = EffectSpec::new("glow", "Glow", "Light")
            .param(Param::slider("amount", "Amount", 1.0, 0.0..=1.0))
            .param(Param::checkbox("enabled", "Enabled", true))
            .identity_when([("amount", Wire::Number(0.0))])
            .identity_when([("enabled", Wire::Bool(false))]);
        let with = |values: &[(&str, Value)]| Params { values: values.iter().map(|(id, value)| (id.to_string(), value.clone())).collect() };

        assert!(passes_through(&spec, &ctx_with(&with(&[("amount", Value::Scalar(0.0))]))));
        assert!(passes_through(&spec, &ctx_with(&with(&[("amount", Value::Scalar(0.4)), ("enabled", Value::Bool(false))]))));
        assert!(!passes_through(&spec, &ctx_with(&with(&[("amount", Value::Scalar(0.4))]))));
        assert!(!passes_through(&spec, &ctx_with(&with(&[]))));
    }

    #[test]
    fn an_integer_slider_is_declared_with_no_decimals() {
        let slider = Param::slider("copies", "Copies", 3.0, 0.0..=8.0);
        let decimals = |param: &Param| match declare(param).ui {
            ParamUi::Slider { decimals, .. } => Some(decimals),
            _ => None,
        };
        assert_eq!((decimals(&slider), decimals(&slider.clone().integer())), (Some(2), Some(0)));
    }

    struct Masked(Vec<effectcraft_engine::effects::MaskOutline>);

    impl effectcraft_engine::effects::EffectHost for Masked {
        fn layer(&self, _id: u64, _masks_and_effects: bool) -> Option<LayerPixels> {
            None
        }

        fn audio(&self, _id: u64, _start: f64, _frames: usize, _rate: u32) -> Option<Vec<f32>> {
            None
        }

        fn mask_outlines(&self) -> Vec<effectcraft_engine::effects::MaskOutline> {
            self.0.clone()
        }
    }

    #[test]
    fn a_curved_masks_tangents_and_how_it_cuts_reach_the_plugin_on_the_frame_grid() {
        let corners = vec![[10.0, 10.0], [30.0, 10.0], [20.0, 30.0]];
        let path = effectcraft_engine::keyframe::ShapePath {
            vertices: corners.clone(),
            in_tangents: vec![[-4.0, 0.0], [0.0, -4.0], [4.0, 0.0]],
            out_tangents: vec![[4.0, 0.0], [0.0, 4.0], [-4.0, 0.0]],
            closed: true,
            feather: Vec::new(),
        };
        let outline = effectcraft_engine::effects::MaskOutline {
            name: "Curve".into(),
            path,
            mode: effectcraft_engine::project::MaskMode::Subtract,
            inverted: true,
            feather: [6.0, 2.0],
            expansion: -3.0,
            opacity: 0.5,
        };
        let shapes = [MaskShape { name: "Curve".into(), points: corners, closed: true, inverted: true }];
        let host = Masked(vec![outline]);
        let params = Params { values: Default::default() };
        let spec = EffectSpec::new("fx", "Fx", "Test");
        let grid = Grid { width: 32, height: 18, offset: [1.0, 2.0], scale: 0.5 };
        let read = |host: Option<&dyn effectcraft_engine::effects::EffectHost>| {
            let env = effectcraft_engine::effects::EffectEnv { masks: &shapes, host, ..Default::default() };
            let ctx = EffectCtx { env, ..ctx_with(&params) };
            RenderHost { ctx: &ctx, grid, spec: &spec, aux: &SourceAux::new() }.masks()
        };

        let on_grid = vec![[6.0, 7.0], [16.0, 7.0], [11.0, 17.0]];
        let masks = read(Some(&host));
        let [mask] = masks.as_slice() else { panic!("one mask, got {masks:?}") };
        assert_eq!((mask.name.as_str(), &mask.points, &mask.vertices), ("Curve", &on_grid, &on_grid));
        assert_eq!(mask.ins, [[-2.0, 0.0], [0.0, -2.0], [2.0, 0.0]], "a tangent keeps its direction and takes the grid's scale, not its offset");
        assert_eq!(mask.outs, [[2.0, 0.0], [0.0, 2.0], [-2.0, 0.0]]);
        assert_eq!((mask.mode, mask.inverted, mask.closed), (craft_plugin::MaskMode::Subtract, true, true));
        assert_eq!((mask.feather, mask.expansion, mask.opacity), ([3.0, 1.0], -1.5, 0.5));

        let flat = read(None);
        assert_eq!((&flat[0].points, flat[0].vertices.len(), flat[0].inverted), (&on_grid, 0, true), "without the renderer the polyline is all there is");
    }
}

#[derive(Clone)]
pub struct HeldRender {
    project: Arc<effectcraft_engine::project::Project>,
    footage: Arc<dyn effectcraft_engine::render::FootageSource>,
    comp: effectcraft_engine::project::ItemId,
    layer: effectcraft_engine::project::LayerId,
    index: usize,
    time: effectcraft_engine::time::Tick,
    spec: EffectSpec,
}

impl HeldRender {
    pub fn of(session: &effectcraft_engine::Session, layer: effectcraft_engine::project::LayerId, index: usize, spec: EffectSpec) -> Option<HeldRender> {
        let comp = session.active_comp_id()?;
        let time = session.time_of(comp);
        Some(HeldRender { project: session.project.clone(), footage: session.footage.clone(), comp, layer, index, time, spec })
    }

    fn with<T>(&self, run: impl FnOnce(&mut RenderHost) -> T) -> Option<T> {
        let renderer = effectcraft_engine::render::Renderer::new(&self.project, self.footage.as_ref(), effectcraft_engine::render::RenderOpts::default());
        let ctx = renderer.eval_ctx(self.comp, self.time)?;
        let layer = ctx.comp.layer(self.layer)?;
        renderer.with_effect_ctx(&ctx, layer, self.index, |effect| {
            let [width, height] = effect.layer_size.map(|side| side.ceil().max(1.0) as u32);
            let aux = SourceAux::new();
            let mut host = RenderHost { ctx: effect, grid: Grid { width, height, offset: [0.0; 2], scale: 1.0 }, spec: &self.spec, aux: &aux };
            run(&mut host)
        })
    }
}

const GONE: &str = "the effect is no longer on its layer";

impl craft_plugin_host::CoreHost for HeldRender {
    fn access(&self, command: &str, params: &serde_json::Value) -> craft_plugin_host::Access {
        self.with(|host| host.access(command, params)).unwrap_or_else(|| craft_plugin_host::Access::Refused(GONE.into()))
    }

    fn command(&mut self, id: &str, params: serde_json::Value) -> craft_plugin_host::Answer<serde_json::Value> {
        self.with(|host| host.command(id, params)).unwrap_or_else(|| craft_plugin_host::Answer::Refused(GONE.into()))
    }

    fn notify(&mut self, message: &str) {
        self.with(|host| host.notify(message));
    }

    fn pick_file(&mut self, request: &craft_plugin::PickFile) -> craft_plugin_host::Answer<Option<std::path::PathBuf>> {
        self.with(|host| host.pick_file(request)).unwrap_or_else(|| craft_plugin_host::Answer::Refused(GONE.into()))
    }

    fn form(&mut self, form: &craft_plugin::Form) -> craft_plugin_host::Answer<Option<BTreeMap<String, craft_plugin::Value>>> {
        self.with(|host| host.form(form)).unwrap_or_else(|| craft_plugin_host::Answer::Refused(GONE.into()))
    }

    fn command_state(&mut self, command: &str, enabled: bool, checked: Option<bool>) -> Result<(), String> {
        self.with(|host| host.command_state(command, enabled, checked)).unwrap_or_else(|| Err(GONE.into()))
    }

    fn panel(&mut self, panel: &str, instance: Option<&str>, open: bool) -> Result<(), String> {
        self.with(|host| host.panel(panel, instance, open)).unwrap_or_else(|| Err(GONE.into()))
    }

    fn project_closed(&self) -> Option<Arc<std::sync::atomic::AtomicBool>> {
        self.with(|host| host.project_closed()).flatten()
    }

    fn cancel(&self) -> Option<Arc<std::sync::atomic::AtomicBool>> {
        self.with(|host| host.cancel()).flatten()
    }

    fn clipboard(&mut self) -> Result<String, String> {
        self.with(|host| host.clipboard()).unwrap_or_else(|| Err(GONE.into()))
    }

    fn set_clipboard(&mut self, text: &str) -> Result<(), String> {
        self.with(|host| host.set_clipboard(text)).unwrap_or_else(|| Err(GONE.into()))
    }

    fn data(&mut self, plugin: &str, place: Place, key: &str) -> Result<Option<Vec<u8>>, String> {
        self.with(|host| host.data(plugin, place, key)).unwrap_or_else(|| Err(GONE.into()))
    }

    fn set_data(&mut self, plugin: &str, place: Place, key: &str, value: Option<Vec<u8>>) -> Result<(), String> {
        self.with(|host| host.set_data(plugin, place, key, value)).unwrap_or_else(|| Err(GONE.into()))
    }

    fn revision(&self) -> u64 {
        self.with(|host| host.revision()).unwrap_or_default()
    }
}

impl craft_plugin_host::RasterHost for HeldRender {
    fn effect(&self) -> &EffectSpec {
        &self.spec
    }

    fn layer(&mut self, param: &str) -> Option<Pixels> {
        self.with(|host| host.layer(param)).flatten()
    }

    fn file(&mut self, param: &str) -> Result<Vec<u8>, String> {
        self.with(|host| host.file(param)).unwrap_or_else(|| Err(GONE.into()))
    }

    fn masks(&mut self) -> Vec<MaskPath> {
        self.with(|host| host.masks()).unwrap_or_default()
    }

    fn mask_coverage(&mut self, mask: Option<u32>, rows: Option<[u32; 2]>, size: Option<[u32; 2]>) -> Result<Option<craft_plugin_host::Coverage>, String> {
        self.with(|host| host.mask_coverage(mask, rows, size)).unwrap_or_else(|| Err(GONE.into()))
    }

    fn aux(&mut self, channels: &[Channel], rows: Option<[u32; 2]>, size: Option<[u32; 2]>) -> Result<Option<AuxPlanes>, String> {
        self.with(|host| host.aux(channels, rows, size)).unwrap_or_else(|| Err(GONE.into()))
    }

    fn read_key(&mut self, read: &Read) -> u64 {
        self.with(|host| host.read_key(read)).unwrap_or_default()
    }

    fn finish(&mut self, written: &mut [craft_plugin::Pixel]) {
        self.with(|host| host.finish(written));
    }

    fn finish_writes(&self) -> bool {
        self.with(|host| host.finish_writes()).unwrap_or_default()
    }
}

impl craft_plugin_host::TimeReadsHost for HeldRender {
    fn layer_at(&mut self, param: &str, comp_time: f64) -> Option<Pixels> {
        self.with(|host| host.layer_at(param, comp_time)).flatten()
    }

    fn source(&mut self, layer_time: f64) -> Option<Pixels> {
        self.with(|host| host.source(layer_time)).flatten()
    }

    fn params_at(&mut self, layer_time: f64) -> Option<ParamsAt> {
        self.with(|host| host.params_at(layer_time)).flatten()
    }

    fn frame(&mut self, request: &craft_plugin::FrameRequest) -> Result<Pixels, String> {
        self.with(|host| host.frame(request)).unwrap_or_else(|| Err(GONE.into()))
    }

    fn audio(&mut self, request: &craft_plugin::AudioRequest) -> Result<craft_plugin_host::Samples, String> {
        self.with(|host| host.audio(request)).unwrap_or_else(|| Err(GONE.into()))
    }
}

impl craft_plugin_host::SceneHost for HeldRender {
    fn scene(&mut self) -> Option<Scene> {
        self.with(|host| craft_plugin_host::SceneHost::scene(host)).flatten()
    }

    fn scene_at(&mut self, comp_time: f64) -> Option<Scene> {
        self.with(|host| host.scene_at(comp_time)).flatten()
    }

    fn placement(&mut self, param: &str, comp_time: Option<f64>) -> Option<LayerPlacement> {
        self.with(|host| host.placement(param, comp_time)).flatten()
    }
}

impl craft_plugin_host::RasterCallHost for HeldRender {
    fn time(&mut self) -> Option<&mut dyn craft_plugin_host::TimeReadsHost> {
        Some(self)
    }

    fn scene(&mut self) -> Option<&mut dyn craft_plugin_host::SceneHost> {
        Some(self)
    }
}
