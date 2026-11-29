use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::Instant;

use craft_plugin_host::testing::{Picture, TestPlugin};
use craft_plugin_host::{Bundle, MaskPath, Pixel, Scene, Value};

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

const BACKDROP: Pixel = [0.02, 0.02, 0.05, 1.0];

pub struct Loaded<'a> {
    scenario: &'a Scenario,
    plugin: TestPlugin,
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
        Loaded { scenario: self, plugin: TestPlugin::load(&bundle).expect("Ember loads") }
    }
}

impl Loaded<'_> {
    pub fn timed(&self, frame: u32) -> (Vec<Pixel>, f64) {
        let [width, height] = self.scenario.size;
        let backdrop = Picture { width, height, pixels: vec![BACKDROP; (width * height) as usize] };
        let scene = self.scenario.scene.clone().unwrap_or_default();
        let placed = self.plugin.render("ember").size(width, height).input(backdrop).time(f64::from(frame) / 30.0).scene(scene);
        let set = self.scenario.params.iter().fold(placed, |render, (id, value)| render.set(id, value.clone()));
        let render = self.scenario.masks.iter().fold(set, |render, mask| render.mask_path(mask.clone()));
        let start = Instant::now();
        let picture = render.run().expect("render");
        (picture.pixels, start.elapsed().as_secs_f64() * 1000.0)
    }

    pub fn frame(&self, frame: u32) -> Vec<Pixel> {
        self.timed(frame).0
    }
}
