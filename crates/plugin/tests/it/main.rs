mod aux;
#[path = "../support/build_plugin.rs"]
mod build_plugin;
mod conformance;
mod controls;
mod data;
mod data_only;
mod docs;
mod forge;
mod gate;
mod gpu;
mod hooks;
mod lumen;
mod media;
#[path = "../support/native_helper.rs"]
mod native_helper;
mod panels;
mod params;
#[path = "../support/process_dir.rs"]
mod process_dir;
mod reference;
mod render;
mod state;
mod trust;
mod viewer;

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use effectcraft_engine::Session;
use effectcraft_plugin::Plugins;
use serde_json::json;

fn probe_wasm() -> &'static Path {
    static BUILT: OnceLock<PathBuf> = OnceLock::new();
    BUILT.get_or_init(|| build_plugin::wasm(craft_plugin_host::testing::probe_dir(), "probe"))
}

struct App {
    session: Session,
    plugins: std::sync::Arc<Plugins>,
    bundle: tempfile::TempDir,
    id: String,
    _config: process_dir::ProcessDir,
}

fn app(id: &str, permissions: &[&str]) -> App {
    let config = process_dir::ProcessDir::new();
    let mut session = effectcraft_host::session();
    let plugins = effectcraft_plugin::install(&mut session, Some(config.path()));

    let bundle = tempfile::tempdir().expect("temp dir");
    std::fs::copy(probe_wasm(), bundle.path().join("probe.wasm")).expect("copy the probe");
    let manifest = json!({"id": id, "name": "Probe", "version": "1.0.0", "api": 3, "entry": {"wasm": "probe.wasm"}, "permissions": permissions});
    std::fs::write(bundle.path().join("plugin.json"), manifest.to_string()).expect("write the manifest");
    plugins.load_for_session(bundle.path()).expect("the probe loads");

    session.execute("comp.new", json!({"name": "Test", "width": 64, "height": 36, "frameRate": 24, "duration": 2})).expect("comp.new");
    App { session, plugins, bundle, id: id.to_string(), _config: config }
}

fn approve(plugins: &Plugins, shown: &effectcraft_plugin::PluginInfo) -> effectcraft_plugin::PluginInfo {
    plugins.approve(&shown.id, shown.digest.as_deref().unwrap(), shown.installation.as_deref().unwrap()).unwrap()
}

impl App {
    fn run(&mut self, command: &str) -> Result<(), String> {
        effectcraft_plugin::run_command(&mut self.session, &self.id, command)
    }

    fn relay(&mut self, command: &str, params: serde_json::Value) -> Result<(), String> {
        let request = json!({"command": command, "params": params});
        std::fs::write(self.bundle.path().join("relay.json"), request.to_string()).expect("write the relayed command");
        self.run("relay")
    }

    fn layer_names(&self) -> Vec<String> {
        self.session.active_comp().map(|comp| comp.layers.iter().map(|layer| layer.name.clone()).collect()).unwrap_or_default()
    }
}
