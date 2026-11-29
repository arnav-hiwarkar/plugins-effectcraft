use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use craft_plugin::doc_core::{DocEdit, DocOp, DocValue, NodeRef, PropPath, Ref, Seg};
use craft_plugin::{HookKind, HookReply, Invoke, RasterCx, Read, Trigger};
use craft_plugin_adapter::conformance::{self, Case, Edit, Subject};
use craft_plugin_host::lifecycle::{AppAdapter, Loaded};
use craft_plugin_host::{CoreCallHost, EffectSpec};
use effectcraft_engine::Session;
use effectcraft_engine::plugin_hooks::{PluginHook, PluginSide, PluginVeto};
use effectcraft_engine::project::{GroupKind, LayerId};
use effectcraft_plugin::{HeldRender, Plugins, SessionHost};
use serde_json::{Value, json};

const PROBE_ID: &str = "test.conformance";

struct EcSubject {
    session: Session,
    plugins: Arc<Plugins>,
    loaded: Arc<Loaded>,
    target: LayerId,
    matte: LayerId,
    other: LayerId,
    camera: LayerId,
    comp: u64,
    second: u64,
    table: PathBuf,
    last: Option<(usize, EffectSpec)>,
    folder: tempfile::TempDir,
}

fn made(answer: &Value, key: &str) -> Result<u64, String> {
    answer[key].as_u64().ok_or_else(|| format!("no `{key}` in {answer}"))
}

impl EcSubject {
    fn run(&mut self, id: &str, params: Value) -> Result<Value, String> {
        self.session.execute(id, params).map_err(|error| error.to_string())
    }

    fn outer(&mut self) -> Result<(), String> {
        self.run("comp.open", json!({"comp": self.comp})).map(drop)
    }

    fn effect_index(&self, id: &str) -> Option<usize> {
        let comp = self.session.project.comp(effectcraft_engine::project::ItemId(self.comp))?;
        let layer = comp.layer(self.target)?;
        layer.effects()?.groups().position(|group| matches!(&group.kind, GroupKind::Effect { effect } if effect == id))
    }

    fn applied(&mut self, spec: &EffectSpec) -> Result<usize, String> {
        let id = format!("{PROBE_ID}.{}", spec.id);
        if let Some(index) = self.effect_index(&id) {
            self.last = Some((index, spec.clone()));
            return Ok(index);
        }
        self.outer()?;
        self.run("effect.apply", json!({"layer": self.target.0, "effect": id}))?;
        let index = self.effect_index(&id).ok_or_else(|| format!("`{id}` was applied and is not on the layer"))?;
        let path = |param: &str| format!("effects/#{}/{param}", index + 1);
        for param in &spec.params {
            let value = match param.id.as_str() {
                "matte" => json!(self.matte.0),
                "other" => json!(self.other.0),
                "table" | "file" => json!(self.table.to_string_lossy()),
                "path" => json!(1),
                _ => continue,
            };
            self.run("prop.set", json!({"layer": self.target.0, "path": path(&param.id), "value": value}))?;
        }
        self.last = Some((index, spec.clone()));
        Ok(index)
    }

    fn with_plugins<T>(&mut self, ask: &mut dyn FnMut(HookKind, &str, &[String]) -> HookReply, run: impl FnOnce(&mut Session) -> T + Send) -> T
    where
        T: Send,
    {
        let (asks, asked) = channel::<Asked>();
        let real = self.session.plugins.take();
        self.session.plugins = Some(Arc::new(Relay { real: real.clone(), asks: Mutex::new(asks) }));
        let session = &mut self.session;
        let result = std::thread::scope(|scope| {
            let action = scope.spawn(move || run(session));
            let mut answer = |Asked { kind, path, files, reply }: Asked| {
                let _ = reply.send(ask(kind, &path, &files));
            };
            while !action.is_finished() {
                if let Ok(asked) = asked.recv_timeout(std::time::Duration::from_millis(5)) {
                    answer(asked);
                }
            }
            asked.try_iter().for_each(&mut answer);
            action.join()
        });
        self.session.plugins = real;
        match result {
            Ok(value) => value,
            Err(panic) => std::panic::resume_unwind(panic),
        }
    }
}

struct Asked {
    kind: HookKind,
    path: String,
    files: Vec<String>,
    reply: Sender<HookReply>,
}

struct Relay {
    real: Option<Arc<dyn PluginSide>>,
    asks: Mutex<Sender<Asked>>,
}

fn kind_of(hook: PluginHook) -> HookKind {
    match hook {
        PluginHook::BeforeSave => HookKind::BeforeSave,
        PluginHook::BeforeExport => HookKind::BeforeExport,
        PluginHook::AfterOpen => HookKind::AfterOpen,
        PluginHook::BeforeClose => HookKind::BeforeClose,
        PluginHook::AfterRender => HookKind::AfterRender,
    }
}

impl PluginSide for Relay {
    fn command(&self, session: &mut Session, id: &str, params: &Value) -> effectcraft_engine::Result<Value> {
        match &self.real {
            Some(real) => real.command(session, id, params),
            None => Err(effectcraft_engine::EngineError::UnknownCommand(id.to_string())),
        }
    }

    fn hook(&self, _session: &Session, hook: PluginHook, path: &str, files: &[String]) -> Vec<PluginVeto> {
        let (reply, answer): (Sender<HookReply>, Receiver<HookReply>) = channel();
        let asked = Asked { kind: kind_of(hook), path: path.to_string(), files: files.to_vec(), reply };
        if self.asks.lock().map(|asks| asks.send(asked)).is_err() {
            return Vec::new();
        }
        match answer.recv() {
            Ok(HookReply::Veto { reason }) => vec![PluginVeto { plugin: PROBE_ID.into(), reason }],
            _ => Vec::new(),
        }
    }

    fn installed(&self, id: &str) -> Option<effectcraft_engine::project::PluginUse> {
        self.real.as_ref()?.installed(id)
    }

    fn into_any(self: Arc<Self>) -> Arc<dyn std::any::Any + Send + Sync> {
        self
    }
}

fn layer_of(answer: &Value) -> Result<LayerId, String> {
    made(answer, "layer").map(LayerId)
}

impl Subject for EcSubject {
    type Raster = HeldRender;

    fn open() -> Result<Self, String> {
        let folder = tempfile::tempdir().map_err(|error| error.to_string())?;
        let mut session = effectcraft_host::session();
        let plugins = effectcraft_plugin::install(&mut session, Some(folder.path()));
        let bundle = folder.path().join("probe");
        std::fs::create_dir_all(&bundle).map_err(|error| error.to_string())?;
        std::fs::copy(crate::probe_wasm(), bundle.join("probe.wasm")).map_err(|error| error.to_string())?;
        let manifest = json!({"id": PROBE_ID, "name": "Conformance Probe", "version": "1.0.0", "api": 3, "entry": {"wasm": "probe.wasm"}, "permissions": ["document.read", "document.write"]});
        std::fs::write(bundle.join("plugin.json"), manifest.to_string()).map_err(|error| error.to_string())?;
        session.execute("plugin.load", json!({"path": bundle})).map_err(|error| error.to_string())?;
        session.window_attached = true;
        let loaded = plugins.get(PROBE_ID).ok_or("the probe does not run")?;
        let table = folder.path().join("table.bin");
        std::fs::write(&table, [1u8, 2, 3]).map_err(|error| error.to_string())?;
        let mut app = EcSubject {
            session,
            plugins,
            loaded,
            target: LayerId(0),
            matte: LayerId(0),
            other: LayerId(0),
            camera: LayerId(0),
            comp: 0,
            second: 0,
            table,
            last: None,
            folder,
        };
        app.run("file.projectSettings", json!({"bitDepth": 32}))?;
        let [first, second] = [0.25, 0.75].map(|shade| app.folder.path().join(format!("passes-{shade}.exr")));
        for (path, shade) in [(&first, 0.25), (&second, 0.75)] {
            every_pass_exr(path, shade)?;
        }
        let imported = app.run("file.import", json!({"paths": [first, second]}))?;
        let item = |at: usize| imported["items"][at].as_u64().ok_or_else(|| format!("no item {at} in {imported}"));
        let (first, second) = (item(0)?, item(1)?);
        app.second = second;
        app.comp = made(&app.run("comp.new", json!({"name": "Scratch", "width": 64, "height": 36, "frameRate": 24, "duration": 2}))?, "comp")?;
        app.matte = layer_of(&app.run("layer.newSolid", json!({"name": "matte", "color": "#ff0000", "width": 64, "height": 36}))?)?;
        app.other = layer_of(&app.run("layer.newSolid", json!({"name": "other", "color": "#00ff00", "width": 64, "height": 36}))?)?;
        app.camera = layer_of(&app.run("layer.newCamera", json!({"name": "Camera"}))?)?;
        app.target = layer_of(&app.run("layer.addItem", json!({"item": first}))?)?;
        app.run("mask.new", json!({"layer": app.target.0, "vertices": [[4.0, 4.0], [60.0, 4.0], [60.0, 32.0]], "closed": true}))?;
        app.run("time.set", json!({"time": 1.0}))?;
        Ok(app)
    }

    fn adapter(&self) -> &dyn AppAdapter {
        self.plugins.adapter()
    }

    fn core(&mut self, _plugin: &str) -> Box<dyn CoreCallHost + '_> {
        Box::new(SessionHost::new(&mut self.session, &self.loaded))
    }

    fn raster(&mut self, _plugin: &str, effect: &EffectSpec) -> Option<HeldRender> {
        let index = self.applied(effect).ok()?;
        HeldRender::of(&self.session, self.target, index, effect.clone())
    }

    fn cache_key(&mut self, effect: &EffectSpec, _cx: &RasterCx) -> u64 {
        let _ = self.applied(effect);
        let renderer = effectcraft_engine::render::Renderer::new(&self.session.project, self.session.footage.as_ref(), Default::default());
        let time = self.session.time_of(effectcraft_engine::project::ItemId(self.comp));
        let Some(ctx) = renderer.eval_ctx(effectcraft_engine::project::ItemId(self.comp), time) else { return 0 };
        ctx.comp.layer(self.target).and_then(|layer| renderer.layer_cache_key(&ctx, layer)).unwrap_or_default()
    }

    fn change(&mut self, read: &Read) -> Result<(), String> {
        match read {
            Read::Masks => {
                self.outer()?;
                self.run("mask.new", json!({"layer": self.target.0, "vertices": [[8.0, 8.0], [40.0, 8.0], [40.0, 30.0]], "closed": true})).map(drop)
            }
            Read::Scene => {
                self.outer()?;
                self.run("prop.set", json!({"layer": self.camera.0, "path": "transform/position", "value": [32.0, 18.0, -500.0]})).map(drop)
            }
            Read::Aux(_) => {
                self.outer()?;
                self.run("layer.replaceSource", json!({"layer": self.target.0, "item": self.second})).map(drop)
            }
            Read::OtherFrames => {
                self.outer()?;
                for layer in [self.matte, self.other] {
                    self.run("prop.addKey", json!({"layer": layer.0, "path": "transform/opacity", "time": 0.0, "value": 20.0}))?;
                }
                self.run("prop.addKey", json!({"layer": self.target.0, "path": "masks/#1/opacity", "time": 0.0, "value": 50.0})).map(drop)
            }
            Read::ParamHistory => {
                self.outer()?;
                let (index, spec) = self.last.clone().ok_or("no effect is on the scratch layer yet")?;
                let slider = spec.params.iter().find(|param| matches!(param.kind, craft_plugin_host::ParamKind::Slider { .. }));
                let path = match slider {
                    Some(param) => format!("effects/#{}/{}", index + 1, param.id),
                    None => "transform/opacity".to_string(),
                };
                self.run("prop.addKey", json!({"layer": self.target.0, "path": path, "time": 0.0, "value": 40.0})).map(drop)
            }
            Read::File(_) => std::fs::write(&self.table, [9u8, 9, 9, 9]).map_err(|error| error.to_string()),
            other => Err(format!("this subject has no change for {other:?}")),
        }
    }

    fn save(&mut self) -> Result<Vec<u8>, String> {
        self.session.project.to_file_json_with_view(&self.session.saved_view(), false).map(String::into_bytes).map_err(|error| error.to_string())
    }

    fn load(&mut self, saved: &[u8]) -> Result<(), String> {
        let path = self.folder.path().join("loaded.ecproj");
        std::fs::write(&path, saved).map_err(|error| error.to_string())?;
        self.run("file.open", json!({"path": path})).map(drop)
    }

    fn undo(&mut self) -> Result<(), String> {
        self.run("edit.undo", json!({})).map(drop)
    }

    fn node(&mut self) -> NodeRef {
        NodeRef(self.target.0)
    }

    fn duplicate(&mut self, node: NodeRef) -> Result<NodeRef, String> {
        self.outer()?;
        let before: Vec<LayerId> = self.session.active_comp().map(|comp| comp.layers.iter().map(|layer| layer.id).collect()).unwrap_or_default();
        self.run("layer.select", json!({"layers": [node.0]}))?;
        self.run("edit.duplicate", json!({}))?;
        let after = self.session.active_comp().map(|comp| comp.layers.iter().map(|layer| layer.id).collect::<Vec<_>>()).unwrap_or_default();
        after.into_iter().find(|id| !before.contains(id)).map(|id| NodeRef(id.0)).ok_or_else(|| "the duplicate made no layer".into())
    }

    fn edits(&mut self) -> Vec<(Edit, Edit)> {
        let layer = self.target.0;
        let set = |path: &str, value: Value| json!({"command": "prop.set", "params": {"layer": layer, "path": path, "value": value}});
        let batch = |steps: Vec<Value>| Edit::Command { id: "engine.batch".into(), params: json!({"steps": steps}) };
        let prop = |names: &[&str]| PropPath(names.iter().map(|name| Seg::Name((*name).into())).collect());
        let doc_set = |names: &[&str], value: f64| DocOp::Set { node: Ref::Node(NodeRef(layer)), prop: prop(names), value: DocValue::Number(value) };
        vec![
            (
                batch(vec![set("transform/opacity", json!(50.0)), set("transform/rotation", json!(10.0))]),
                batch(vec![set("transform/opacity", json!(30.0)), set("transform/no-such-property", json!(1.0))]),
            ),
            (
                Edit::Doc(DocEdit { label: "Two Sets".into(), ops: vec![doc_set(&["transform", "opacity"], 60.0), doc_set(&["transform", "rotation"], 20.0)] }),
                Edit::Doc(DocEdit {
                    label: "A Set Then A Failure".into(),
                    ops: vec![doc_set(&["transform", "opacity"], 70.0), doc_set(&["transform", "no-such-property"], 1.0)],
                }),
            ),
        ]
    }

    fn refused(&self) -> Vec<(String, Value)> {
        vec![("app.quit".into(), json!({})), ("comp.copyFrame".into(), json!({}))]
    }

    fn actions(&self, kind: HookKind) -> Vec<String> {
        let names: &[&str] = match kind {
            HookKind::BeforeSave => &["file.saveAs", "file.save", "file.saveCopy"],
            HookKind::BeforeExport => &["comp.saveFrameAs"],
            HookKind::AfterOpen => &["file.open"],
            HookKind::BeforeClose => &["file.closeProject"],
            HookKind::AfterRender => &["renderQueue.render"],
        };
        names.iter().map(|name| (*name).to_string()).collect()
    }

    fn act(&mut self, action: &str, path: &Path, ask: &mut dyn FnMut(HookKind, &str, &[String]) -> HookReply) -> Result<(), String> {
        let at = path.to_string_lossy().into_owned();
        let comp = self.comp;
        let output = self.folder.path().join("rendered.png").to_string_lossy().into_owned();
        self.outer()?;
        if matches!(action, "file.save" | "file.closeProject" | "renderQueue.render") {
            self.session.path = Some(at.clone());
        }
        if action == "renderQueue.render" {
            self.run("renderQueue.add", json!({"comp": comp, "output": output}))?;
        }
        let action = action.to_string();
        self.with_plugins(ask, move |session| {
            let params = match action.as_str() {
                "file.saveAs" | "file.saveCopy" | "file.open" | "comp.saveFrameAs" => json!({"path": at}),
                "renderQueue.render" => json!({"wait": true}),
                _ => json!({}),
            };
            session.execute(&action, params).map(drop).map_err(|error| error.to_string())
        })
    }

    fn open_panels(&self) -> Vec<String> {
        let mut open: Vec<String> = Vec::new();
        for event in &self.session.events {
            let effectcraft_engine::Event::Frontend { command, params } = event else { continue };
            if command != "window.pluginPanel" {
                continue;
            }
            let name = format!("plugin.{}.{}", params["plugin"].as_str().unwrap_or_default(), params["panel"].as_str().unwrap_or_default());
            open.retain(|known| *known != name);
            if params["close"] != json!(true) {
                open.push(name);
            }
        }
        open
    }

    fn context(&mut self) -> Invoke {
        let _ = self.outer();
        let _ = self.run("layer.select", json!({"layers": [self.target.0]}));
        effectcraft_plugin::invoke_of(&self.session, Trigger::Menu, None, Value::Null)
    }

    fn run_command(
        &mut self,
        from: Trigger,
        args: Value,
        deliver: &mut dyn FnMut(&mut dyn CoreCallHost, Invoke) -> Result<Value, String>,
    ) -> Result<Value, String> {
        let invoke = effectcraft_plugin::invoke_of(&self.session, from, None, args);
        let mut host = SessionHost::new(&mut self.session, &self.loaded);
        deliver(&mut host, invoke)
    }
}

fn every_pass_exr(path: &Path, shade: f32) -> Result<(), String> {
    use effectcraft_engine::raster::channels3d::{BACKGROUND_NAMES, COVERAGE_NAMES, DEPTH_NAMES, MATERIAL_ID_NAMES, NORMAL_NAMES, OBJECT_ID_NAMES, UV_NAMES};
    use exr::prelude::*;
    let (width, height) = (64, 36);
    let plane = |name: &str, value: f32| AnyChannel::new(name, FlatSamples::F32(vec![value; width * height]));
    let mut names: Vec<&str> = vec!["R", "G", "B", "A", DEPTH_NAMES[0], OBJECT_ID_NAMES[0], MATERIAL_ID_NAMES[0], COVERAGE_NAMES[0]];
    names.extend(NORMAL_NAMES.iter().chain(&UV_NAMES).chain(&BACKGROUND_NAMES).filter_map(|names| names.first()));
    let channels = AnyChannels::sort(names.into_iter().map(|name| plane(name, if name == "A" { 1.0 } else { shade })).collect());
    Image::from_layer(Layer::new((width, height), LayerAttributes::default(), Encoding::FAST_LOSSLESS, channels))
        .write()
        .to_file(path)
        .map_err(|error| error.to_string())
}

#[test]
fn effectcraft_passes_the_adapter_conformance_suite() {
    let _hold = crate::exclusive();
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let failures = conformance::run::<EcSubject>(crate::probe_wasm(), scratch.path());
    for failure in &failures {
        eprintln!("{:?}: {}", failure.case, failure.why);
    }
    let kit_gap = |failure: &conformance::Failure| match failure.case {
        Case::Hooks => failure.why.contains("did not ask AfterRender"),
        Case::ClaimedProfiles => failure.why.contains("`file` names no file"),
        _ => false,
    };
    let (gaps, unexpected): (Vec<_>, Vec<_>) = failures.iter().partition(|failure| kit_gap(failure));
    assert!(unexpected.is_empty(), "{unexpected:?}");
    assert_eq!(
        gaps.len(),
        2,
        "the kit suite answers BeforeExport with a veto while it checks AfterRender, and asks `read-inputs` for a file param it lacks; when it no longer does, drop this: {gaps:?}"
    );
}
