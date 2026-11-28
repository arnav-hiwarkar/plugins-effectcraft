use std::sync::{Arc, RwLock};

use effectcraft_keyframe::Value;
use effectcraft_project::ParamUi;

use crate::{Buf, EffectCtx, EffectSpec, ParamSpec};

pub type RenderDyn = Box<dyn Fn(&EffectCtx, Buf) -> Buf + Send + Sync>;
pub type GpuDyn = Box<dyn Fn(&EffectCtx, Grid, Planning) -> Option<GpuProgram> + Send + Sync>;
pub type StampDyn = Box<dyn Fn() -> u64 + Send + Sync>;
pub type MarginDyn = Box<dyn Fn(&EffectCtx, f64) -> Option<f64> + Send + Sync>;
pub type IdentityDyn = Box<dyn Fn(&EffectCtx) -> bool + Send + Sync>;
pub type GpuProbeDyn = Box<dyn Fn() -> bool + Send + Sync>;
pub type ParamStateDyn = Box<dyn Fn(&str, &dyn Fn(&str) -> Option<Value>) -> [bool; 2] + Send + Sync>;
pub type MigrateDyn = Box<dyn Fn(u32, &mut std::collections::BTreeMap<String, Value>) -> Result<(), String> + Send + Sync>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Planning {
    Frame,
    WarmUp,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grid {
    pub width: u32,
    pub height: u32,
    pub offset: [f64; 2],
    pub scale: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct GpuProgram {
    pub padding: [u32; 4],
    pub images: Vec<[u32; 2]>,
    pub buffers: Vec<GpuBytes>,
    pub textures: Vec<GpuPicture>,
    pub layers: Vec<String>,
    pub sources: Vec<f64>,
    pub passes: Vec<GpuPass>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GpuBytes {
    pub name: String,
    pub bytes: Arc<[u8]>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GpuPicture {
    pub name: String,
    pub size: [u32; 2],
    pub bytes: Arc<[u8]>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GpuPass {
    pub kernel: String,
    pub src: GpuSlot,
    pub aux: Option<GpuSlot>,
    pub out: GpuSlot,
    pub f: Vec<f32>,
    pub u: Vec<u32>,
    pub data: Vec<f32>,
    pub draw: Option<GpuDraw>,
    pub host: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct GpuDraw {
    pub vertices: usize,
    pub layout: Vec<u32>,
    pub indices: Option<usize>,
    pub instances: Option<usize>,
    pub instance_layout: Vec<u32>,
    pub count: Option<u32>,
    pub depth: bool,
    pub blend: GpuBlend,
    pub cull: GpuCull,
    pub clear: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GpuBlend {
    #[default]
    Replace,
    Over,
    Add,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GpuCull {
    #[default]
    None,
    Back,
    Front,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GpuSlot {
    Source,
    Output,
    Scratch(usize),
    Texture(usize),
    Layer(usize),
    SourceAt(usize),
}

pub struct DynamicParam {
    pub id: String,
    pub name: String,
    pub default: Value,
    pub ui: ParamUi,
}

pub struct DynamicEffect {
    pub owner: String,
    pub owner_name: String,
    pub version: String,
    pub id: String,
    pub name: String,
    pub category: String,
    pub params: Vec<DynamicParam>,
    pub render: RenderDyn,
    pub shader: Option<Arc<str>>,
    pub gpu: Option<GpuDyn>,
    pub time_dependent: bool,
    pub reads_other_frames: bool,
    pub reads_comp_scene: bool,
    pub reads_param_history: bool,
    pub presets: Vec<(String, Vec<(String, Value)>)>,
    pub revision: u64,
    pub files: Option<StampDyn>,
    pub margin: Option<MarginDyn>,
    pub state_version: u32,
    pub migrate: Option<MigrateDyn>,
    pub param_state: Option<ParamStateDyn>,
    pub aux: Vec<effectcraft_raster::channels3d::AuxLookup>,
    /// Whether the effect changes nothing at these params, so its input is used as is and
    /// neither `render` nor `gpu` is called.
    pub identity: Option<IdentityDyn>,
}

pub struct Registered {
    pub spec: &'static EffectSpec,
    pub effect: DynamicEffect,
    pub gpu_planned: std::sync::atomic::AtomicBool,
    gpu_declined: std::sync::Mutex<std::collections::HashMap<u64, crate::Params>>,
    pub gpu_probe: std::sync::OnceLock<GpuProbeDyn>,
    gpu_probed: std::sync::OnceLock<()>,
}

impl Registered {
    pub fn passes_through(&self, ctx: &EffectCtx) -> bool {
        self.effect.identity.as_ref().is_some_and(|identity| identity(ctx))
    }

    /// The GPU declined this instance at these settings: it renders on the CPU until its
    /// params change or its plug-in is registered again.
    pub fn decline_gpu(&self, ctx: &EffectCtx) {
        let Ok(mut declined) = self.gpu_declined.lock() else { return };
        if declined.len() >= MAX_GPU_DECLINES && !declined.contains_key(&ctx.env.instance) {
            declined.clear();
        }
        declined.insert(ctx.env.instance, ctx.params.clone());
    }

    /// Whether the GPU declined this instance at these settings ([`Registered::decline_gpu`]).
    pub fn gpu_declined(&self, ctx: &EffectCtx) -> bool {
        let Ok(mut declined) = self.gpu_declined.lock() else { return false };
        match declined.get(&ctx.env.instance) {
            Some(params) if params.values == ctx.params.values => true,
            Some(_) => {
                declined.remove(&ctx.env.instance);
                false
            }
            None => false,
        }
    }

    pub fn probe_gpu(&self) {
        let Some(probe) = self.gpu_probe.get() else { return };
        self.gpu_probed.get_or_init(|| {
            if probe() {
                self.gpu_planned.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        });
    }
}

const MAX_GPU_DECLINES: usize = 4096;

static REGISTRY: RwLock<Vec<Arc<Registered>>> = RwLock::new(Vec::new());
static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub fn generation() -> u64 {
    GENERATION.load(std::sync::atomic::Ordering::Acquire)
}

fn passthrough(_: &EffectCtx, buf: Buf) -> Buf {
    buf
}

fn keep(text: &str) -> &'static str {
    Box::leak(text.to_owned().into_boxed_str())
}

static SPECS: RwLock<Vec<&'static EffectSpec>> = RwLock::new(Vec::new());

fn declares(spec: &EffectSpec, effect: &DynamicEffect) -> bool {
    let same_param = |(known, param): (&ParamSpec, &DynamicParam)| {
        known.id == param.id && known.name == param.name && known.default == param.default && known.ui == param.ui
    };
    spec.id == effect.id
        && spec.name == effect.name
        && spec.category == effect.category
        && spec.gpu == effect.gpu.is_some()
        && spec.params.len() == effect.params.len()
        && spec.params.iter().zip(&effect.params).all(same_param)
}

fn spec_of(effect: &DynamicEffect) -> &'static EffectSpec {
    let mut specs = SPECS.write().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(known) = specs.iter().find(|spec| declares(spec, effect)) {
        return known;
    }
    let params = effect.params.iter().map(|p| ParamSpec { id: keep(&p.id), name: keep(&p.name), default: p.default.clone(), ui: p.ui.clone() }).collect();
    let spec: &'static EffectSpec = Box::leak(Box::new(EffectSpec {
        id: keep(&effect.id),
        name: keep(&effect.name),
        category: keep(&effect.category),
        params,
        render: passthrough,
        gpu: effect.gpu.is_some(),
        float: true,
    }));
    specs.push(spec);
    spec
}

pub fn register(effect: DynamicEffect) {
    let spec = spec_of(&effect);
    effectcraft_project::declare_reads_other_frames(spec.id, effect.reads_other_frames);
    let mut registry = REGISTRY.write().unwrap_or_else(|poisoned| poisoned.into_inner());
    registry.retain(|r| r.spec.id != spec.id);
    let gpu_planned = std::sync::atomic::AtomicBool::new(effect.shader.as_deref().is_some_and(|wgsl| !wgsl.is_empty()));
    registry.push(Arc::new(Registered {
        spec,
        effect,
        gpu_planned,
        gpu_declined: Default::default(),
        gpu_probe: std::sync::OnceLock::new(),
        gpu_probed: std::sync::OnceLock::new(),
    }));
    GENERATION.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
}

pub fn unregister(owner: &str) {
    let mut registry = REGISTRY.write().unwrap_or_else(|poisoned| poisoned.into_inner());
    for gone in registry.iter().filter(|r| r.effect.owner == owner) {
        effectcraft_project::declare_reads_other_frames(gone.spec.id, false);
    }
    registry.retain(|r| r.effect.owner != owner);
    GENERATION.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
}

pub fn get(id: &str) -> Option<Arc<Registered>> {
    REGISTRY.read().unwrap_or_else(|poisoned| poisoned.into_inner()).iter().find(|r| r.spec.id == id).cloned()
}

pub fn plugin_version(owner: &str) -> Option<String> {
    REGISTRY.read().unwrap_or_else(|poisoned| poisoned.into_inner()).iter().find(|r| r.effect.owner == owner).map(|r| r.effect.version.clone())
}

pub fn plugin_name(owner: &str) -> Option<String> {
    REGISTRY.read().unwrap_or_else(|poisoned| poisoned.into_inner()).iter().find(|r| r.effect.owner == owner).map(|r| r.effect.owner_name.clone())
}

/// The ids of the plugins with registered effects.
pub fn owners() -> Vec<String> {
    let registry = REGISTRY.read().unwrap_or_else(|poisoned| poisoned.into_inner());
    let owners: std::collections::BTreeSet<&str> = registry.iter().map(|r| r.effect.owner.as_str()).collect();
    owners.into_iter().map(str::to_string).collect()
}

/// The registered effects, to compare with [`changed_since`] later.
pub fn snapshot() -> Vec<Arc<Registered>> {
    REGISTRY.read().unwrap_or_else(|poisoned| poisoned.into_inner()).clone()
}

/// The ids of the effects registered, unregistered or registered again since `before`.
pub fn changed_since(before: &[Arc<Registered>]) -> std::collections::BTreeSet<String> {
    let now = snapshot();
    let missing_from = |from: &[Arc<Registered>], r: &Arc<Registered>| !from.iter().any(|other| Arc::ptr_eq(other, r));
    let gone = before.iter().filter(|r| missing_from(&now, r));
    let added = now.iter().filter(|r| missing_from(before, r));
    gone.chain(added).map(|r| r.spec.id.to_string()).collect()
}

pub fn specs() -> Vec<&'static EffectSpec> {
    REGISTRY.read().unwrap_or_else(|poisoned| poisoned.into_inner()).iter().map(|r| r.spec).collect()
}

#[cfg(test)]
mod tests;
