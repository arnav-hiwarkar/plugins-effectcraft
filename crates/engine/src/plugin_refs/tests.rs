use std::sync::Arc;

use effectcraft_effects::Effects;
use effectcraft_effects::dynamic::{DynamicEffect, DynamicParam};
use effectcraft_keyframe::Value as KV;
use effectcraft_project::ParamUi;
use serde_json::{Value, json};

use crate::Session;
use crate::rq_tests::MockExporter;

const OWNER: &str = "test.refs.glow";
const EFFECT: &str = "test.refs.glow.glow";

fn registered() -> Arc<Effects> {
    let effects = Arc::new(Effects::default());
    register_params(&effects, vec![DynamicParam { id: "amount".into(), name: "Amount".into(), default: KV::Scalar(1.0), ui: ParamUi::default() }]);
    effects
}

fn session(effects: &Arc<Effects>) -> Session {
    Session { effects: effects.clone(), ..Session::new() }
}

fn register_params(effects: &Effects, params: Vec<DynamicParam>) {
    effects.register(DynamicEffect {
        owner: OWNER.into(),
        owner_name: "Refs Glow Pack".into(),
        version: "2.1.0".into(),
        id: EFFECT.into(),
        name: "Refs Glow".into(),
        category: "Test".into(),
        params,
        render: Box::new(|ctx, buf| ctx.unchanged(buf)),
        shader: None,
        gpu: None,
        time_dependent: false,
        reads_other_frames: false,
        reads_comp_scene: false,
        reads_masks: false,
        reads_param_history: false,
        presets: Vec::new(),
        revision: 1,
        files: None,
        margin: None,
        state_version: 0,
        migrate: None,
        param_state: None,
        aux: Vec::new(),
        identity: None,
    });
}

fn effect_group(path: &std::path::Path) -> Value {
    let text: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut found = Vec::new();
    collect(&text, &mut found);
    assert_eq!(found.len(), 1, "{text}");
    found.remove(0)
}

fn collect(v: &Value, found: &mut Vec<Value>) {
    match v {
        Value::Object(m) if m.get("kind").is_some_and(|k| k["effect"] == EFFECT) => found.push(v.clone()),
        Value::Object(m) => m.values().for_each(|c| collect(c, found)),
        Value::Array(a) => a.iter().for_each(|c| collect(c, found)),
        _ => {}
    }
}

#[test]
fn a_project_names_its_missing_plugin_refuses_a_final_render_and_keeps_the_values() {
    let dir = tempfile::tempdir().unwrap();
    let (first, second) = (dir.path().join("first.ecproj"), dir.path().join("second.ecproj"));
    let effects = registered();
    let mut s = session(&effects);
    s.execute("comp.new", json!({"name": "Main"})).unwrap();
    let layer = s.execute("layer.newSolid", json!({})).unwrap()["layer"].clone();
    s.execute("effect.apply", json!({"layer": layer, "effect": EFFECT})).unwrap();
    s.execute("prop.set", json!({"layer": layer, "path": "effects/#1/amount", "value": 0.123456789})).unwrap();
    s.execute("renderQueue.add", json!({"output": dir.path().join("out.mp4")})).unwrap();
    s.execute("file.saveAs", json!({"path": first})).unwrap();
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&first).unwrap()).unwrap();
    assert_eq!(saved["plugins"], json!([{"id": OWNER, "version": "2.1.0", "name": "Refs Glow Pack"}]));

    effects.unregister(OWNER);
    let mut s = Session::new();
    s.exporter = Some(Arc::new(MockExporter { log: Default::default() }));
    let opened = s.execute("file.open", json!({"path": first})).unwrap();
    assert_eq!(opened["plugins"], json!([{"id": OWNER, "version": "2.1.0", "installed": null, "status": "missing"}]));
    let refused = s.execute("renderQueue.render", json!({})).unwrap_err().to_string();
    assert!(refused.contains(OWNER), "{refused}");
    let rendered = s.execute("renderQueue.render", json!({"withoutMissingPlugins": true})).unwrap();
    assert_eq!(rendered["items"][0]["status"], "Done", "{rendered}");

    s.execute("file.saveAs", json!({"path": second})).unwrap();
    assert_eq!(effect_group(&second), effect_group(&first));
    let resaved: Value = serde_json::from_str(&std::fs::read_to_string(&second).unwrap()).unwrap();
    assert_eq!(resaved["plugins"], saved["plugins"]);
}

#[test]
fn an_old_project_without_a_plugin_record_is_refused_for_a_missing_plugin_effect_and_renders_with_the_option() {
    let dir = tempfile::tempdir().unwrap();
    let (saved, old) = (dir.path().join("saved.ecproj"), dir.path().join("old.ecproj"));
    let effects = registered();
    let mut s = session(&effects);
    s.execute("comp.new", json!({"name": "Main"})).unwrap();
    let layer = s.execute("layer.newSolid", json!({})).unwrap()["layer"].clone();
    s.execute("effect.apply", json!({"layer": layer, "effect": EFFECT})).unwrap();
    s.execute("renderQueue.add", json!({"output": dir.path().join("out.mp4")})).unwrap();
    s.execute("file.saveAs", json!({"path": saved})).unwrap();
    let mut text: Value = serde_json::from_str(&std::fs::read_to_string(&saved).unwrap()).unwrap();
    assert!(text.as_object_mut().unwrap().remove("plugins").is_some());
    std::fs::write(&old, text.to_string()).unwrap();

    effects.unregister(OWNER);
    let mut s = Session::new();
    s.exporter = Some(Arc::new(MockExporter { log: Default::default() }));
    let opened = s.execute("file.open", json!({"path": old})).unwrap();
    assert_eq!(opened["plugins"], json!([]));
    let refused = s.execute("renderQueue.render", json!({})).unwrap_err().to_string();
    assert!(refused.contains(EFFECT) && refused.contains("withoutMissingPlugins"), "{refused}");
    let rendered = s.execute("renderQueue.render", json!({"withoutMissingPlugins": true})).unwrap();
    assert_eq!(rendered["items"][0]["status"], "Done", "{rendered}");
}

#[test]
fn a_missing_effect_counts_only_in_the_queued_comps_and_the_comps_they_nest() {
    let dir = tempfile::tempdir().unwrap();
    let saved = dir.path().join("saved.ecproj");
    let effects = registered();
    let mut s = session(&effects);
    let inner = s.execute("comp.new", json!({"name": "Inner"})).unwrap()["comp"].clone();
    let layer = s.execute("layer.newSolid", json!({})).unwrap()["layer"].clone();
    s.execute("effect.apply", json!({"layer": layer, "effect": EFFECT})).unwrap();
    let outer = s.execute("comp.new", json!({"name": "Outer"})).unwrap()["comp"].clone();
    s.execute("layer.addItem", json!({"comp": outer, "item": inner})).unwrap();
    let clean = s.execute("comp.new", json!({"name": "Clean"})).unwrap()["comp"].clone();
    s.execute("layer.newSolid", json!({"comp": clean})).unwrap();
    s.execute("file.saveAs", json!({"path": saved})).unwrap();

    effects.unregister(OWNER);
    let mut s = Session::new();
    s.exporter = Some(Arc::new(MockExporter { log: Default::default() }));
    s.execute("file.open", json!({"path": saved})).unwrap();
    s.execute("renderQueue.add", json!({"comp": clean, "output": dir.path().join("clean.mp4")})).unwrap();
    let rendered = s.execute("renderQueue.render", json!({})).unwrap();
    assert_eq!(rendered["items"][0]["status"], "Done", "{rendered}");

    s.execute("renderQueue.add", json!({"comp": outer, "output": dir.path().join("outer.mp4")})).unwrap();
    let refused = s.execute("renderQueue.render", json!({})).unwrap_err().to_string();
    assert!(refused.contains(EFFECT), "{refused}");
}

#[test]
fn a_missing_effect_on_a_layer_whose_fx_switch_is_off_does_not_block_export() {
    let dir = tempfile::tempdir().unwrap();
    let saved = dir.path().join("saved.ecproj");
    let effects = registered();
    let mut s = session(&effects);
    let comp = s.execute("comp.new", json!({"name": "Main"})).unwrap()["comp"].clone();
    let layer = s.execute("layer.newSolid", json!({})).unwrap()["layer"].clone();
    s.execute("effect.apply", json!({"layer": layer, "effect": EFFECT})).unwrap();
    s.execute("layer.setSwitch", json!({"comp": comp, "layers": [layer], "switch": "fx", "value": false})).unwrap();
    s.execute("file.saveAs", json!({"path": saved})).unwrap();

    effects.unregister(OWNER);
    let mut s = Session::new();
    s.exporter = Some(Arc::new(MockExporter { log: Default::default() }));
    s.execute("file.open", json!({"path": saved})).unwrap();
    s.execute("renderQueue.add", json!({"comp": comp, "output": dir.path().join("out.mp4")})).unwrap();
    let rendered = s.execute("renderQueue.render", json!({})).unwrap();
    assert_eq!(rendered["items"][0]["status"], "Done", "{rendered}");
}

fn saved_json(path: &std::path::Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

#[test]
fn a_save_records_each_plugin_effect_as_a_plugin_ref_and_keeps_it_while_the_plugin_is_missing() {
    let dir = tempfile::tempdir().unwrap();
    let (first, second) = (dir.path().join("first.ecproj"), dir.path().join("second.ecproj"));
    let effects = registered();
    let mut s = session(&effects);
    s.execute("comp.new", json!({"name": "Main"})).unwrap();
    let layer = s.execute("layer.newSolid", json!({})).unwrap()["layer"].clone();
    s.execute("effect.apply", json!({"layer": layer, "effect": EFFECT})).unwrap();
    s.execute("file.saveAs", json!({"path": first})).unwrap();
    assert_eq!(saved_json(&first)["plugin_refs"], json!(["test.refs.glow/glow@2.1.0"]));

    effects.unregister(OWNER);
    let mut s = Session::new();
    s.execute("file.open", json!({"path": first})).unwrap();
    assert_eq!(super::missing_owner(&s.effects, &s.project, EFFECT).as_deref(), Some(OWNER));
    assert_eq!(super::plugin_name(&s.effects, &s.project, OWNER), "Refs Glow Pack");
    assert_eq!(super::plugin_name(&s.effects, &s.project, "test.refs.never"), "test.refs.never");
    s.execute("file.saveAs", json!({"path": second})).unwrap();
    assert_eq!(saved_json(&second)["plugin_refs"], json!(["test.refs.glow/glow@2.1.0"]));
    assert_eq!(saved_json(&second)["plugins"][0]["name"], "Refs Glow Pack");
    assert_eq!(effect_group(&second), effect_group(&first));
}

#[test]
fn an_old_project_gets_its_plugin_refs_from_the_installed_plugin_and_unreadable_refs_are_kept() {
    let dir = tempfile::tempdir().unwrap();
    let (saved, old, resaved) = (dir.path().join("saved.ecproj"), dir.path().join("old.ecproj"), dir.path().join("resaved.ecproj"));
    let effects = registered();
    let mut s = session(&effects);
    s.execute("comp.new", json!({"name": "Main"})).unwrap();
    let layer = s.execute("layer.newSolid", json!({})).unwrap()["layer"].clone();
    s.execute("effect.apply", json!({"layer": layer, "effect": EFFECT})).unwrap();
    s.execute("file.saveAs", json!({"path": saved})).unwrap();
    let mut text = saved_json(&saved);
    let fields = text.as_object_mut().unwrap();
    assert!(fields.remove("plugins").is_some() && fields.remove("plugin_refs").is_some());
    fields.insert("plugin_refs".into(), json!(["from a newer format: glow #2"]));
    std::fs::write(&old, text.to_string()).unwrap();

    let mut s = session(&effects);
    s.execute("file.open", json!({"path": old})).unwrap();
    assert_eq!(super::effect_ref(&s.effects, &s.project, EFFECT), Some(craft_plugin::PluginRef::new(OWNER, "glow", "2.1.0")));
    assert_eq!(super::effect_ref(&s.effects, &s.project, "ec.blur.gaussian"), None);
    assert_eq!(super::effect_ref(&s.effects, &s.project, "nobody.knows.this"), None);
    s.execute("file.saveAs", json!({"path": resaved})).unwrap();
    assert_eq!(saved_json(&resaved)["plugin_refs"], json!(["from a newer format: glow #2", "test.refs.glow/glow@2.1.0"]));
}

#[test]
fn a_recovered_autosave_and_every_project_copy_name_their_missing_plugin() {
    let dir = tempfile::tempdir().unwrap();
    let effects = registered();
    let mut s = session(&effects);
    s.autosave_folder_override = Some(dir.path().join("autosave"));
    s.execute("comp.new", json!({"name": "Main"})).unwrap();
    let layer = s.execute("layer.newSolid", json!({})).unwrap()["layer"].clone();
    s.execute("effect.apply", json!({"layer": layer, "effect": EFFECT})).unwrap();
    let mut copies = vec![s.autosave_now().unwrap()];
    s.autosave_wait().unwrap();
    for (command, file) in [("file.saveCopy", "copy.ecproj"), ("file.saveCopyAsXml", "copy.ecprojx")] {
        let path = dir.path().join(file).to_string_lossy().into_owned();
        s.execute(command, json!({"path": path})).unwrap();
        copies.push(path);
    }
    s.execute("file.collectFiles", json!({"folder": dir.path().join("collected")})).unwrap();
    copies.push(dir.path().join("collected/Untitled Project.ecproj").to_string_lossy().into_owned());

    effects.unregister(OWNER);
    for copy in copies {
        let mut s = Session::new();
        let opened = s.execute("file.open", json!({"path": copy})).unwrap();
        assert_eq!(opened["plugins"], json!([{"id": OWNER, "version": "2.1.0", "installed": null, "status": "missing"}]), "{copy}");
        assert_eq!(crate::plugin_refs::plugin_name(&s.effects, &s.project, OWNER), "Refs Glow Pack", "{copy}");
    }
}

#[test]
fn plugin_refs_name_a_plugin_registered_on_this_session_only() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mine.ecproj");
    let effects = registered();
    let mut mine = session(&effects);
    mine.execute("comp.new", json!({"name": "Main"})).unwrap();
    let layer = mine.execute("layer.newSolid", json!({})).unwrap()["layer"].clone();
    mine.execute("effect.apply", json!({"layer": layer, "effect": EFFECT})).unwrap();
    mine.execute("file.saveAs", json!({"path": path})).unwrap();
    assert_eq!(saved_json(&path)["plugin_refs"], json!(["test.refs.glow/glow@2.1.0"]));

    let mut other = session(&Arc::default());
    let opened = other.execute("file.open", json!({"path": path})).unwrap();
    assert_eq!(opened["plugins"], json!([{"id": OWNER, "version": "2.1.0", "installed": null, "status": "missing"}]));
    assert!(other.execute("effect.apply", json!({"layer": layer, "effect": EFFECT})).is_err(), "the other session cannot apply it");

    let opened = session(&effects).execute("file.open", json!({"path": path})).unwrap();
    assert_eq!(opened["plugins"], json!([]));
}

#[test]
fn a_plugin_that_restarts_with_new_params_upgrades_its_effects_without_an_undo_step() {
    let dir = tempfile::tempdir().unwrap();
    let effects = registered();
    let mut s = session(&effects);
    s.execute("comp.new", json!({"name": "Main"})).unwrap();
    let layer = s.execute("layer.newSolid", json!({})).unwrap()["layer"].clone();
    s.execute("effect.apply", json!({"layer": layer, "effect": EFFECT})).unwrap();
    s.execute("file.saveAs", json!({"path": dir.path().join("p.ecproj")})).unwrap();
    let undo = s.history.undo.len();
    let before = effects.snapshot();
    register_params(
        &effects,
        vec![
            DynamicParam { id: "amount".into(), name: "Amount".into(), default: KV::Scalar(1.0), ui: ParamUi::default() },
            DynamicParam { id: "spread".into(), name: "Spread".into(), default: KV::Scalar(2.0), ui: ParamUi::default() },
        ],
    );
    let changed = effects.changed_since(&before);
    assert!(changed.contains(EFFECT), "{changed:?}");
    s.upgrade_plugin_effects(&changed);
    assert!(s.execute("prop.get", json!({"layer": layer, "path": "effects/#1/spread"})).is_ok(), "the effect has the new param");
    assert_eq!(s.history.undo.len(), undo, "no undo step");
    assert!(!s.is_dirty(), "a saved project stays saved");
}

struct Build(&'static str);

impl crate::plugin_hooks::PluginSide for Build {
    fn command(&self, _: &mut Session, id: &str, _: &Value) -> crate::Result<Value> {
        Err(crate::EngineError::UnknownCommand(id.to_string()))
    }

    fn hook(&self, _: &Session, _: crate::plugin_hooks::PluginHook, _: &str, _: &[String]) -> Vec<crate::plugin_hooks::PluginVeto> {
        Vec::new()
    }

    fn installed(&self, id: &str) -> Option<effectcraft_project::PluginUse> {
        let digest = Some(self.0.to_string());
        (id == OWNER).then(|| effectcraft_project::PluginUse { id: OWNER.into(), version: "2.1.0".into(), digest, name: Some("Refs Glow Pack".into()) })
    }

    fn into_any(self: Arc<Self>) -> Arc<dyn std::any::Any + Send + Sync> {
        self
    }
}

#[test]
fn a_project_from_another_build_of_the_same_version_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("built.ecproj");
    let effects = registered();
    let with_build = |digest: &'static str| Session { plugins: Some(Arc::new(Build(digest))), ..session(&effects) };
    let mut s = with_build("aa");
    s.execute("comp.new", json!({"name": "Main"})).unwrap();
    let layer = s.execute("layer.newSolid", json!({})).unwrap()["layer"].clone();
    s.execute("effect.apply", json!({"layer": layer, "effect": EFFECT})).unwrap();
    s.execute("file.saveAs", json!({"path": path})).unwrap();
    assert_eq!(saved_json(&path)["plugins"], json!([{"id": OWNER, "version": "2.1.0", "digest": "aa", "name": "Refs Glow Pack"}]));

    let same = with_build("aa").execute("file.open", json!({"path": path})).unwrap();
    assert_eq!(same["plugins"], json!([]), "the build it was saved with is the build installed");

    let mut other = with_build("bb");
    let opened = other.execute("file.open", json!({"path": path})).unwrap();
    assert_eq!(opened["plugins"], json!([{"id": OWNER, "version": "2.1.0", "installed": "2.1.0", "status": "differentBuild"}]));
    let told = other.events.iter().any(|event| matches!(event, crate::Event::Toast { message, .. } if message.contains("another build of this version")));
    assert!(told, "{:?}", other.events);
}
