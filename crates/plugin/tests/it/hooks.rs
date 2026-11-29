use std::time::Duration;

use effectcraft_plugin::Panels;
use serde_json::json;

use crate::{App, app};

fn pump(app: &mut App, panels: &mut Panels, done: impl Fn(&App, &Panels) -> bool) {
    for frame in 1..5000 {
        panels.frame(&mut app.session, Duration::from_millis(16 * frame));
        if done(app, panels) {
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("the plugin never got there")
}

#[test]
fn a_before_export_hook_can_read_the_comp() {
    let mut app = app("test.hooks-export", &["document.read"]);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("frame.png");
    let refused = app.session.execute("comp.saveFrameAs", json!({"path": path.to_string_lossy()})).unwrap_err().to_string();
    assert!(refused.contains("BeforeExport") && refused.contains("in Test"), "the hook read the comp it vetoed: {refused}");
    assert!(!path.exists(), "the veto wrote nothing");
}

#[test]
fn a_save_while_a_command_waits_on_a_form_does_not_block() {
    let mut app = app("test.hooks-save-form", &["document.read", "document.write"]);
    let mut panels = Panels::default();
    panels.command(&app.session, &app.id, "ask", Default::default()).unwrap();
    pump(&mut app, &mut panels, |app, _| effectcraft_plugin::asked_form(&app.session, |_| ()).is_some());

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("saved.ecproj");
    app.session.execute("file.saveAs", json!({"path": path.to_string_lossy()})).unwrap();
    assert!(path.exists(), "the save ran its hook and wrote while the command waited on its form");

    let form = effectcraft_plugin::asked_form(&app.session, |asked| asked.id).unwrap();
    effectcraft_plugin::answer_form(&app.session, form, Some(Default::default())).unwrap();
    pump(&mut app, &mut panels, |_, panels| panels.idle());
    let data = app.plugins.get(&app.id).unwrap().data_dir.clone();
    let answered = std::fs::read_to_string(data.join("form.json")).unwrap();
    assert!(answered.contains("radius"), "the command went on with the form's values: {answered}");
}
