use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use craft_plugin::prelude::serde_json;
use craft_plugin::{RasterCall, TimeCx};
use craft_plugin_host::{
    Access, Answer, AudioRequest, AuxPlanes, Bundle, Call, CallHost, Channel, CoreHost, Coverage, EffectSpec, Form, FrameRequest, Headless, LayerPlacement,
    Layout, Limits, MaskPath, ParamsAt, PickFile, Pixel, Pixels, Place, Plugin, RasterCallHost, RasterCx, RasterHost, Read, Samples, Scene, SceneHost,
    TimeReadsHost, Value,
};

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Wasm,
    Native,
}

const MANIFEST: &str = env!("CARGO_MANIFEST_DIR");

pub fn bundle(kind: Kind) -> PathBuf {
    static BUILT: [OnceLock<PathBuf>; 2] = [OnceLock::new(), OnceLock::new()];
    BUILT[kind as usize].get_or_init(|| built(kind)).clone()
}

fn built(kind: Kind) -> PathBuf {
    let root = Path::new(MANIFEST);
    let mut build = Command::new(env!("CARGO"));
    build.args(["build", "--release", "--quiet", "--manifest-path"]).arg(root.join("Cargo.toml")).env_remove("CARGO_TARGET_DIR");
    if kind == Kind::Wasm {
        build.args(["--target", "wasm32-unknown-unknown"]);
    }
    assert!(build.status().expect("cargo runs").success(), "Ember builds");
    let name = if kind == Kind::Wasm { "wasm" } else { "native" };
    let dir = std::env::temp_dir().join(format!("ember-bundle-{}-{name}", std::process::id())).join("org.craftkit.ember");
    std::fs::create_dir_all(&dir).expect("bundle dir");
    let manifest = std::fs::read_to_string(root.join("plugin.json")).expect("manifest");
    match kind {
        Kind::Wasm => {
            std::fs::copy(root.join("target/wasm32-unknown-unknown/release/ember.wasm"), dir.join("plugin.wasm")).expect("copy the wasm");
            std::fs::write(dir.join("plugin.json"), manifest).expect("write the manifest");
        }
        Kind::Native => {
            stage_helper();
            let library = format!("{}ember{}", std::env::consts::DLL_PREFIX, std::env::consts::DLL_SUFFIX);
            std::fs::copy(root.join("target/release").join(&library), dir.join(&library)).expect("copy the library");
            let entry = format!(r#""entry": {{ "native": {{ "{}": "{library}" }} }}"#, craft_plugin::native_target());
            std::fs::write(dir.join("plugin.json"), manifest.replace(r#""entry": { "wasm": "plugin.wasm" }"#, &entry)).expect("write the manifest");
        }
    }
    dir
}

fn stage_helper() {
    let running = std::env::current_exe().expect("the running program has a path");
    let beside = running.with_file_name("craft-plugin-helper");
    let built = running.parent().expect("the running program is in a folder").with_file_name("examples").join("craft-plugin-helper");
    assert!(built.is_file(), "{} is missing: build it with `cargo build --example craft-plugin-helper`", built.display());
    if built == beside {
        return;
    }
    let staged = beside.with_extension(std::process::id().to_string());
    std::fs::copy(&built, &staged).expect("copy the helper");
    std::fs::rename(&staged, &beside).expect("stage the helper beside the running program");
}

pub fn camera(size: [f64; 2], turn: f64, zoom: f64) -> Scene {
    let (sin, cos) = turn.sin_cos();
    let centre = [size[0] / 2.0, size[1] / 2.0];
    let w = [-sin, 0.0, cos, sin * centre[0] + zoom];
    let x = [zoom * cos, 0.0, zoom * sin, -zoom * cos * centre[0]];
    let y = [0.0, zoom, 0.0, -zoom * centre[1]];
    let add = |a: [f64; 4], k: f64| std::array::from_fn(|i| a[i] + k * w[i]);
    Scene { projection: Some([add(x, centre[0]), add(y, centre[1]), w]), camera_layer: true, ..Default::default() }
}

#[derive(Clone)]
pub struct Scenario {
    pub size: [u32; 2],
    pub params: BTreeMap<String, Value>,
    pub masks: Vec<MaskPath>,
    pub scene: Option<Scene>,
}

struct Inputs<'a> {
    scenario: &'a Scenario,
    effect: &'a EffectSpec,
}

impl CoreHost for Inputs<'_> {
    fn access(&self, command: &str, params: &serde_json::Value) -> Access {
        Headless.access(command, params)
    }

    fn command(&mut self, id: &str, params: serde_json::Value) -> Answer<serde_json::Value> {
        Headless.command(id, params)
    }

    fn notify(&mut self, _message: &str) {}

    fn pick_file(&mut self, request: &PickFile) -> Answer<Option<PathBuf>> {
        Headless.pick_file(request)
    }

    fn form(&mut self, form: &Form) -> Answer<Option<BTreeMap<String, Value>>> {
        Headless.form(form)
    }

    fn command_state(&mut self, command: &str, enabled: bool, checked: Option<bool>) -> Result<(), String> {
        Headless.command_state(command, enabled, checked)
    }

    fn panel(&mut self, panel: &str, instance: Option<&str>, open: bool) -> Result<(), String> {
        Headless.panel(panel, instance, open)
    }

    fn project_closed(&self) -> Option<Arc<AtomicBool>> {
        None
    }

    fn cancel(&self) -> Option<Arc<AtomicBool>> {
        None
    }

    fn clipboard(&mut self) -> Result<String, String> {
        Headless.clipboard()
    }

    fn set_clipboard(&mut self, text: &str) -> Result<(), String> {
        Headless.set_clipboard(text)
    }

    fn data(&mut self, plugin: &str, place: Place, key: &str) -> Result<Option<Vec<u8>>, String> {
        Headless.data(plugin, place, key)
    }

    fn set_data(&mut self, plugin: &str, place: Place, key: &str, value: Option<Vec<u8>>) -> Result<(), String> {
        Headless.set_data(plugin, place, key, value)
    }

    fn revision(&self) -> u64 {
        0
    }
}

impl RasterHost for Inputs<'_> {
    fn effect(&self) -> &EffectSpec {
        self.effect
    }

    fn layer(&mut self, _param: &str) -> Option<Pixels> {
        None
    }

    fn file(&mut self, param: &str) -> Result<Vec<u8>, String> {
        Err(format!("the scenario has no file for `{param}`"))
    }

    fn masks(&mut self) -> Vec<MaskPath> {
        self.scenario.masks.clone()
    }

    fn mask_coverage(&mut self, _mask: Option<u32>, _rows: Option<[u32; 2]>, _size: Option<[u32; 2]>) -> Result<Option<Coverage>, String> {
        Ok(None)
    }

    fn aux(&mut self, _channels: &[Channel], _rows: Option<[u32; 2]>, _size: Option<[u32; 2]>) -> Result<Option<AuxPlanes>, String> {
        Ok(None)
    }

    fn read_key(&mut self, _read: &Read) -> u64 {
        0
    }

    fn finish(&mut self, _written: &mut [Pixel]) {}

    fn finish_writes(&self) -> bool {
        false
    }
}

impl TimeReadsHost for Inputs<'_> {
    fn layer_at(&mut self, _param: &str, _comp_time: f64) -> Option<Pixels> {
        None
    }

    fn source(&mut self, _layer_time: f64) -> Option<Pixels> {
        None
    }

    fn params_at(&mut self, _layer_time: f64) -> Option<ParamsAt> {
        None
    }

    fn frame(&mut self, _request: &FrameRequest) -> Result<Pixels, String> {
        Err("the scenario has no other frames".into())
    }

    fn audio(&mut self, _request: &AudioRequest) -> Result<Samples, String> {
        Err("the scenario has no audio".into())
    }
}

impl SceneHost for Inputs<'_> {
    fn scene(&mut self) -> Option<Scene> {
        Some(self.scenario.scene.clone().unwrap_or_default())
    }

    fn scene_at(&mut self, _comp_time: f64) -> Option<Scene> {
        SceneHost::scene(self)
    }

    fn placement(&mut self, _param: &str, _comp_time: Option<f64>) -> Option<LayerPlacement> {
        None
    }
}

impl RasterCallHost for Inputs<'_> {
    fn time(&mut self) -> Option<&mut dyn TimeReadsHost> {
        Some(self)
    }

    fn scene(&mut self) -> Option<&mut dyn SceneHost> {
        Some(self)
    }
}

pub struct Loaded<'a> {
    scenario: &'a Scenario,
    plugin: Plugin,
}

impl Scenario {
    pub fn new(size: [u32; 2]) -> Scenario {
        Scenario { size, params: BTreeMap::new(), masks: Vec::new(), scene: None }
    }

    pub fn param(mut self, id: &str, value: f64) -> Scenario {
        self.params.insert(id.into(), Value::Number(value));
        self
    }

    pub fn choice(mut self, id: &str, option: &str) -> Scenario {
        self.params.insert(id.into(), Value::Text(option.into()));
        self
    }

    pub fn list(mut self, id: &str, value: &[f64]) -> Scenario {
        self.params.insert(id.into(), Value::List(value.to_vec()));
        self
    }

    pub fn scene(mut self, scene: Scene) -> Scenario {
        self.scene = Some(scene);
        self
    }

    pub fn load(&self, bundle: &Path) -> Loaded<'_> {
        let bundle = Bundle::open(bundle).expect("bundle opens");
        let data = std::env::temp_dir().join(format!("ember-data-{}", std::process::id()));
        let plugin = Plugin::load(&bundle, bundle.manifest.permissions.clone(), data, Limits::default()).expect("Ember loads");
        Loaded { scenario: self, plugin }
    }
}

impl Loaded<'_> {
    fn effect(&self) -> &EffectSpec {
        self.plugin.contributions().effects.iter().find(|e| e.id == "ember").expect("the ember effect")
    }

    fn inputs(&self) -> Inputs<'_> {
        Inputs { scenario: self.scenario, effect: self.effect() }
    }

    fn cx(&self, frame: u32) -> RasterCx {
        let [w, h] = self.scenario.size;
        let defaults = self.effect().params.iter().filter_map(|p| {
            use craft_plugin_host::ParamKind as K;
            let value = match &p.kind {
                K::Slider { default, .. } | K::Percent { default, .. } | K::Angle { default } => Value::Number(*default),
                K::Checkbox { default } => Value::Bool(*default),
                K::Choice { default, .. } => Value::Text(default.clone()),
                K::Point3 { default } => Value::List(vec![default[0] * f64::from(w), default[1] * f64::from(h), default[2]]),
                K::Color { default } => Value::List(default.to_vec()),
                _ => return None,
            };
            Some((p.id.clone(), value))
        });
        let seconds = f64::from(frame) / 30.0;
        RasterCx {
            params: defaults.chain(self.scenario.params.clone()).collect(),
            time: Some(TimeCx { time: seconds, comp_time: seconds, frame_rate: 30.0, ..Default::default() }),
            scale: 1.0,
            layer_size: [f64::from(w), f64::from(h)],
            size: [w, h],
            instance: 1,
            ..Default::default()
        }
    }

    pub fn timed(&self, frame: u32) -> (Vec<Pixel>, [f64; 2]) {
        let cx = self.cx(frame);
        let start = Instant::now();
        let call = Call::Raster(RasterCall::Layout { effect: "ember".into(), cx: cx.clone() });
        let layout: Layout = self.plugin.call(&call, None, CallHost::Raster(&mut self.inputs())).expect("layout");
        let layout_ms = start.elapsed().as_secs_f64() * 1000.0;
        let [w, h] = self.scenario.size;
        let mut pixels = vec![[0.02, 0.02, 0.05, 1.0]; (w * h) as usize];
        let start = Instant::now();
        self.plugin.render("ember", &cx, &layout, None, &mut pixels, || self.inputs()).expect("render");
        (pixels, [layout_ms, start.elapsed().as_secs_f64() * 1000.0])
    }

    pub fn frame(&self, frame: u32) -> Vec<Pixel> {
        self.timed(frame).0
    }
}
