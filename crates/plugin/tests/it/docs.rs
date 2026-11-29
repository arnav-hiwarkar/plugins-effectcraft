use serde_json::{Value, json};

use crate::{App, app};

fn doc_probe(app: &App, id: &str) -> String {
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/doc-probe");
    let bundle = tempfile::tempdir().unwrap();
    std::fs::copy(crate::build_plugin::wasm(&fixture, "doc-probe"), bundle.path().join("plugin.wasm")).unwrap();
    let manifest = json!({
        "id": id, "name": "Doc Probe", "version": "1.0.0",
        "api": 3, "entry": {"wasm": "plugin.wasm"},
        "permissions": ["document.read", "document.write"]
    });
    std::fs::write(bundle.path().join("plugin.json"), manifest.to_string()).unwrap();
    app.plugins.load_for_session(bundle.path()).unwrap();
    id.to_string()
}

#[test]
fn a_plugin_builds_a_rig_through_the_document_api_as_one_undo_step() {
    let mut app = app("test.docs-rig-host", &[]);
    let probe = doc_probe(&app, "test.docs-rig");
    let (steps, layers) = (app.session.history.undo.len(), app.layer_names().len());
    effectcraft_plugin::run_command(&mut app.session, &probe, "rig").unwrap();

    let data = app.plugins.get(&probe).unwrap().data_dir.clone();
    let report: Value = serde_json::from_slice(&std::fs::read(data.join("report.json")).unwrap()).unwrap();
    let comp = app.session.active_comp().unwrap();
    let layer = |id: &Value| comp.layers.iter().find(|layer| Some(layer.id.0) == id.as_u64()).unwrap();
    let (rig, plate) = (layer(&report["rig"]), layer(&report["plate"]));
    assert_eq!((rig.name.as_str(), plate.parent), ("Pulse Rig", Some(rig.id)));
    let blur = rig.props.sub("effects").unwrap().groups().next().expect("the rig carries the effect");
    assert_eq!(blur.get("blurriness").unwrap().keys.len(), 2);

    assert_eq!(report["keys"][0]["keys"].as_array().map(Vec::len), Some(2), "{report}");
    let read: Vec<&str> = report["layers"].as_array().unwrap().iter().filter_map(|layer| layer["name"].as_str()).collect();
    assert_eq!(read, app.layer_names(), "the plugin reads the layers the project has, in its order");
    assert_eq!(report["comp"][0]["comp"]["name"], "Test", "{report}");
    assert_eq!(app.layer_names().len(), layers + 2);

    assert_eq!(app.session.history.undo.len(), steps + 1, "the whole edit is one undo step");
    assert_eq!(app.session.history.undo.last().map(|(label, _)| label.as_str()), Some("Pulse Rig"));
    app.session.execute("edit.undo", json!({})).unwrap();
    assert_eq!(app.layer_names().len(), layers);
}

#[test]
fn a_plugin_edit_that_fails_in_the_app_leaves_the_project_as_it_was() {
    let mut app = app("test.docs-broken-host", &[]);
    let probe = doc_probe(&app, "test.docs-broken");
    let before = (app.session.history.undo.len(), app.layer_names());
    let refused = effectcraft_plugin::run_command(&mut app.session, &probe, "broken").unwrap_err();
    assert!(refused.contains("no.such.effect"), "{refused}");
    assert_eq!((app.session.history.undo.len(), app.layer_names()), before);
}
