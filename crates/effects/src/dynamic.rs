use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, RwLock};

use effectcraft_keyframe::Value;
use effectcraft_project::ParamUi;

use crate::{Buf, EffectCtx, EffectSpec, ParamSpec, contributed};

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

pub use craft_plugin_host::kernels::{GpuBytes, GpuDraw, GpuPass, GpuPicture, GpuProgram, GpuSlot};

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
    /// The effect reads the layer's masks and applies them itself, so the layer's source is not masked first.
    pub reads_masks: bool,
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
    pub gpu_stopped: std::sync::OnceLock<String>,
    pub gpu_probe: std::sync::OnceLock<GpuProbeDyn>,
    gpu_probed: std::sync::OnceLock<()>,
    gpu_declined: std::sync::Mutex<std::collections::HashMap<u64, crate::Params>>,
}

const MAX_GPU_DECLINES: usize = 4096;

impl Registered {
    pub fn passes_through(&self, ctx: &EffectCtx) -> bool {
        self.effect.identity.as_ref().is_some_and(|identity| identity(ctx))
    }

    pub fn decline_gpu(&self, ctx: &EffectCtx) {
        let Ok(mut declined) = self.gpu_declined.lock() else { return };
        if declined.len() >= MAX_GPU_DECLINES && !declined.contains_key(&ctx.env.instance) {
            declined.clear();
        }
        declined.insert(ctx.env.instance, ctx.params.clone());
    }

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

/// The plug-in effects of one app: its registered effects and the presets and LUTs its plug-ins contribute.
pub struct Effects {
    id: u64,
    registered: RwLock<Vec<Arc<Registered>>>,
    generation: AtomicU64,
    specs: RwLock<Vec<&'static EffectSpec>>,
    pub(crate) contributed: RwLock<contributed::Store>,
}

impl Default for Effects {
    fn default() -> Effects {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        Effects {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            registered: Default::default(),
            generation: Default::default(),
            specs: Default::default(),
            contributed: Default::default(),
        }
    }
}

/// The one registry the free functions use until every caller holds its own.
pub fn shared() -> &'static Arc<Effects> {
    static SHARED: OnceLock<Arc<Effects>> = OnceLock::new();
    SHARED.get_or_init(Arc::default)
}

fn passthrough(_: &EffectCtx, buf: Buf) -> Buf {
    buf
}

fn keep(text: &str) -> &'static str {
    Box::leak(text.to_owned().into_boxed_str())
}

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

impl Effects {
    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    fn spec_of(&self, effect: &DynamicEffect) -> &'static EffectSpec {
        let mut specs = self.specs.write().unwrap_or_else(|poisoned| poisoned.into_inner());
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

    pub fn register(&self, effect: DynamicEffect) {
        let spec = self.spec_of(&effect);
        effectcraft_project::declare_reads_other_frames(spec.id, effect.reads_other_frames);
        let mut registry = self.registered.write().unwrap_or_else(|poisoned| poisoned.into_inner());
        registry.retain(|r| r.spec.id != spec.id);
        let gpu_planned = std::sync::atomic::AtomicBool::new(effect.shader.as_deref().is_some_and(|wgsl| !wgsl.is_empty()));
        registry.push(Arc::new(Registered {
            spec,
            effect,
            gpu_planned,
            gpu_stopped: std::sync::OnceLock::new(),
            gpu_probe: std::sync::OnceLock::new(),
            gpu_probed: std::sync::OnceLock::new(),
            gpu_declined: Default::default(),
        }));
        self.generation.fetch_add(1, Ordering::AcqRel);
    }

    pub fn unregister(&self, owner: &str) {
        let mut registry = self.registered.write().unwrap_or_else(|poisoned| poisoned.into_inner());
        for gone in registry.iter().filter(|r| r.effect.owner == owner) {
            effectcraft_project::declare_reads_other_frames(gone.spec.id, false);
        }
        registry.retain(|r| r.effect.owner != owner);
        self.generation.fetch_add(1, Ordering::AcqRel);
    }

    pub fn get(&self, id: &str) -> Option<Arc<Registered>> {
        self.registered.read().unwrap_or_else(|poisoned| poisoned.into_inner()).iter().find(|r| r.spec.id == id).cloned()
    }

    pub fn plugin_version(&self, owner: &str) -> Option<String> {
        let registry = self.registered.read().unwrap_or_else(|poisoned| poisoned.into_inner());
        registry.iter().find(|r| r.effect.owner == owner).map(|r| r.effect.version.clone())
    }

    pub fn plugin_name(&self, owner: &str) -> Option<String> {
        let registry = self.registered.read().unwrap_or_else(|poisoned| poisoned.into_inner());
        registry.iter().find(|r| r.effect.owner == owner).map(|r| r.effect.owner_name.clone())
    }

    /// The ids of the plugins with registered effects.
    pub fn owners(&self) -> Vec<String> {
        let registry = self.registered.read().unwrap_or_else(|poisoned| poisoned.into_inner());
        let owners: std::collections::BTreeSet<&str> = registry.iter().map(|r| r.effect.owner.as_str()).collect();
        owners.into_iter().map(str::to_string).collect()
    }

    /// The registered effects, to compare with [`Effects::changed_since`] later.
    pub fn snapshot(&self) -> Vec<Arc<Registered>> {
        self.registered.read().unwrap_or_else(|poisoned| poisoned.into_inner()).clone()
    }

    /// The ids of the effects registered, unregistered or registered again since `before`.
    pub fn changed_since(&self, before: &[Arc<Registered>]) -> std::collections::BTreeSet<String> {
        let now = self.snapshot();
        let missing_from = |from: &[Arc<Registered>], r: &Arc<Registered>| !from.iter().any(|other| Arc::ptr_eq(other, r));
        let gone = before.iter().filter(|r| missing_from(&now, r));
        let added = now.iter().filter(|r| missing_from(before, r));
        gone.chain(added).map(|r| r.spec.id.to_string()).collect()
    }

    pub fn specs(&self) -> Vec<&'static EffectSpec> {
        self.registered.read().unwrap_or_else(|poisoned| poisoned.into_inner()).iter().map(|r| r.spec).collect()
    }
}

pub fn generation() -> u64 {
    shared().generation()
}

pub fn register(effect: DynamicEffect) {
    shared().register(effect);
}

pub fn unregister(owner: &str) {
    shared().unregister(owner);
}

pub fn get(id: &str) -> Option<Arc<Registered>> {
    shared().get(id)
}

pub fn plugin_version(owner: &str) -> Option<String> {
    shared().plugin_version(owner)
}

pub fn plugin_name(owner: &str) -> Option<String> {
    shared().plugin_name(owner)
}

pub fn owners() -> Vec<String> {
    shared().owners()
}

pub fn snapshot() -> Vec<Arc<Registered>> {
    shared().snapshot()
}

pub fn changed_since(before: &[Arc<Registered>]) -> std::collections::BTreeSet<String> {
    shared().changed_since(before)
}

pub fn specs() -> Vec<&'static EffectSpec> {
    shared().specs()
}

#[cfg(test)]
mod tests;
