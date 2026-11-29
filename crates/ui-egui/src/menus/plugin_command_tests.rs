use egui::{Pos2, pos2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use serde_json::json;

use crate::EffectcraftApp;
use crate::panels::plugin_tools::tests::{WORDS, harness, menu_row, probe_session, settle, words_session};

const PROBE: &str = "test.viewer-tool-ui";

fn names(harness: &Harness<'_, EffectcraftApp>) -> Vec<String> {
    harness.state().session.active_comp().unwrap().layers.iter().map(|layer| layer.name.clone()).collect()
}

fn made(harness: &Harness<'_, EffectcraftApp>) -> usize {
    names(harness).iter().filter(|name| name.starts_with("From Plugin")).count()
}

fn center(harness: &Harness<'_, EffectcraftApp>, id: &str) -> Pos2 {
    let found = harness.state().auto.find(id).unwrap_or_else(|| panic!("`{id}` is on screen"));
    pos2(found.rect[0] + found.rect[2] / 2.0, found.rect[1] + found.rect[3] / 2.0)
}

fn click(harness: &mut Harness<'_, EffectcraftApp>, pos: Pos2, button: egui::PointerButton) {
    harness.event(egui::Event::PointerMoved(pos));
    for pressed in [true, false] {
        harness.event(egui::Event::PointerButton { pos, button, pressed, modifiers: egui::Modifiers::NONE });
    }
    harness.run_steps(2);
}

#[test]
fn a_plugin_command_with_a_menu_path_runs_from_layer_probe_tools() {
    let mut harness = harness(probe_session());
    settle(&mut harness, |h| h.state().session.plugin_items.iter().any(|item| item.plugin == PROBE && item.id == "edit"));
    harness.state_mut().ui.show_menu_bar = true;
    settle(&mut harness, |h| h.state().auto.find("menu.Layer").is_some());
    let layer = center(&harness, "menu.Layer");
    click(&mut harness, layer, egui::PointerButton::Primary);
    let edit = json!({"plugin": PROBE, "command": "edit"});
    let in_plugins_menu = effectcraft_engine::menus::plugin_commands(&harness.state().session, None).iter().any(|(_, entry)| entry.params == edit);
    assert!(!in_plugins_menu, "a command with a menu path leaves the Plugins menu");
    harness.get(menu_row("Probe Tools")).hover();
    harness.run_steps(3);
    let toolbar_button = center(&harness, &format!("tools.command.{PROBE}.edit"));
    let entries: Vec<_> = harness.query_all(menu_row("Edit Document")).filter(|node| !node.rect().contains(toolbar_button)).collect();
    assert_eq!(entries.len(), 1, "Layer ▸ Probe Tools lists Edit Document once");
    entries[0].click();
    drop(entries);
    settle(&mut harness, |h| made(h) == 1);
    assert_eq!(names(&harness), ["From Plugin"]);
}

#[test]
fn a_layers_command_runs_from_the_timeline_layer_context_menu_on_the_layer_under_the_pointer() {
    let mut session = probe_session();
    session.execute("layer.newNull", json!({"name": "Target"})).unwrap();
    let target = session.active_comp().unwrap().layers[0].id.0;
    let mut harness = harness(session);
    let row = format!("timeline.layer.{target}.row");
    settle(&mut harness, |h| h.state().auto.find(&row).is_some() && h.state().session.plugin_items.iter().any(|item| item.id == "edit"));
    let pos = center(&harness, &row);
    click(&mut harness, pos, egui::PointerButton::Secondary);
    let entry = format!("timeline.layerMenu.plugin.{PROBE}.edit");
    settle(&mut harness, |h| h.state().auto.find(&entry).is_some());
    assert!(harness.state().auto.find(&format!("viewer.context.plugin.{PROBE}.edit")).is_none(), "the command asks for Layers only");
    let pos = center(&harness, &entry);
    click(&mut harness, pos, egui::PointerButton::Primary);
    settle(&mut harness, |h| made(h) == 1);
    let mut after = names(&harness);
    after.sort();
    assert_eq!(after, ["From Plugin", "Target"]);
}

#[test]
fn a_toolbar_command_runs_by_pointer_and_by_keyboard_and_is_named_by_its_title() {
    let mut harness = harness(probe_session());
    let id = format!("tools.command.{PROBE}.edit");
    settle(&mut harness, |h| h.state().auto.find(&id).is_some());
    let tools = center(&harness, &format!("tools.plugin.{PROBE}.stamp"));
    let button = center(&harness, &id);
    assert!(button.x > tools.x, "the command button comes after the plug-in tools");
    click(&mut harness, button, egui::PointerButton::Primary);
    settle(&mut harness, |h| made(h) == 1);
    harness.event(egui::Event::PointerMoved(pos2(5.0, 790.0)));
    harness.run_steps(2);
    harness.get_by_role_and_label(egui::accesskit::Role::Button, "Edit Document").focus();
    harness.run_steps(2);
    harness.key_press(egui::Key::Enter);
    settle(&mut harness, |h| made(h) == 2);
    assert_eq!(names(&harness), ["From Plugin 2", "From Plugin"]);
}

#[test]
fn the_app_draws_every_kit_icon_name_it_has_a_drawing_for() {
    let missing: Vec<&str> = craft_plugin::ICONS.iter().copied().filter(|name| crate::panels::plugin_view::named_icon(name).is_none()).collect();
    assert!(missing.is_empty(), "no drawing for {missing:?}");
}

fn marked(harness: &Harness<'_, EffectcraftApp>) -> usize {
    names(harness).iter().filter(|name| name.starts_with("From Context")).count()
}

#[test]
fn a_timeline_command_runs_from_the_empty_timeline_context_menu() {
    let mut harness = harness(probe_session());
    settle(&mut harness, |h| h.state().auto.find("timeline.empty").is_some() && h.state().session.plugin_items.iter().any(|item| item.id == "mark"));
    let pos = center(&harness, "timeline.empty");
    click(&mut harness, pos, egui::PointerButton::Secondary);
    let entry = format!("timeline.context.graph.plugin.{PROBE}.mark");
    settle(&mut harness, |h| h.state().auto.find(&entry).is_some());
    assert!(harness.state().auto.find(&format!("timeline.context.graph.plugin.{PROBE}.edit")).is_none(), "a Layers command stays out");
    let pos = center(&harness, &entry);
    click(&mut harness, pos, egui::PointerButton::Primary);
    settle(&mut harness, |h| marked(h) == 1);
}

#[test]
fn a_viewer_command_runs_from_the_viewer_context_menu() {
    let mut harness = harness(probe_session());
    settle(&mut harness, |h| {
        crate::panels::viewer::comp_to_screen(&h.ctx, [10.0, 10.0]).is_some() && h.state().session.plugin_items.iter().any(|item| item.id == "mark")
    });
    let pos = crate::panels::plugin_tools::tests::comp_point(&harness, [10.0, 10.0]);
    click(&mut harness, pos, egui::PointerButton::Secondary);
    let entry = format!("viewer.context.plugin.{PROBE}.mark");
    settle(&mut harness, |h| h.state().auto.find(&entry).is_some());
    let pos = center(&harness, &entry);
    click(&mut harness, pos, egui::PointerButton::Primary);
    settle(&mut harness, |h| marked(h) == 1);
}

#[test]
fn a_plugin_label_written_as_a_key_shows_in_the_interface_language_in_the_window_menu() {
    let mut harness = harness(words_session());
    let title = |h: &Harness<'_, EffectcraftApp>| {
        h.state().session.plugin_items.iter().find(|item| item.plugin == WORDS && item.id == "export").map(|item| item.title.clone())
    };
    let in_window_menu = |h: &mut Harness<'_, EffectcraftApp>, label: &str| {
        h.run_steps(3);
        let window = center(h, "menu.Window");
        click(h, window, egui::PointerButton::Primary);
        h.get(menu_row("Plug-ins")).hover();
        h.run_steps(3);
        let listed = h.query_all(menu_row(label)).count();
        for _ in 0..2 {
            h.key_press(egui::Key::Escape);
            h.run_steps(2);
        }
        listed
    };
    harness.state_mut().ui.show_menu_bar = true;
    settle(&mut harness, |h| title(h).is_some() && h.state().auto.find("menu.Window").is_some());
    assert_eq!(title(&harness).as_deref(), Some("Export Frames"));
    assert_eq!(in_window_menu(&mut harness, "Export Frames"), 1);

    harness.state_mut().session.prefs.general.language = "de".into();
    settle(&mut harness, |h| title(h).as_deref() == Some("Bilder exportieren"));
    assert_eq!(in_window_menu(&mut harness, "Bilder exportieren"), 1, "the Window menu lists the panel under its German title");
    assert_eq!(in_window_menu(&mut harness, "Export Frames"), 0);

    harness.state_mut().session.prefs.general.language = "en".into();
    settle(&mut harness, |h| title(h).as_deref() == Some("Export Frames"));
}

const INVOKE_PROBE: &str = "test.invoke-probe";

fn invoke_session() -> effectcraft_engine::Session {
    use crate::panels::plugin_tools::tests::{ProcessDir, bundle, session, wasm};
    static BUNDLE: std::sync::OnceLock<ProcessDir> = std::sync::OnceLock::new();
    let mut session = session();
    let dir = BUNDLE.get_or_init(|| {
        let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/invoke-probe");
        let manifest = json!({"id": INVOKE_PROBE, "name": "Invoke Probe", "version": "1.0.0", "api": 3, "entry": {"wasm": "plugin.wasm"}});
        bundle(&wasm(&source, "invoke-probe"), manifest)
    });
    session.execute("plugin.load", json!({"path": dir.path()})).expect("the invoke probe loads");
    for name in ["Below", "Above"] {
        session.execute("layer.newNull", json!({"name": name})).unwrap();
    }
    session
}

fn layer(harness: &Harness<'_, EffectcraftApp>, name: &str) -> u64 {
    harness.state().session.active_comp().unwrap().layers.iter().find(|layer| layer.name == name).map(|layer| layer.id.0).unwrap()
}

fn recorded(harness: &Harness<'_, EffectcraftApp>, file: &str) -> Option<String> {
    let loaded = effectcraft_plugin::plugins(&harness.state().session)?.get(INVOKE_PROBE)?;
    std::fs::read_to_string(loaded.data_dir.join(file)).ok()
}

fn invoked(harness: &mut Harness<'_, EffectcraftApp>) -> craft_plugin::Invoke {
    settle(harness, |h| recorded(h, "who.json").is_some());
    serde_json::from_str(&recorded(harness, "who.json").unwrap()).unwrap()
}

fn select(harness: &mut Harness<'_, EffectcraftApp>, name: &str) {
    let id = layer(harness, name);
    harness.state_mut().session.execute("layer.select", json!({"layers": [id]})).unwrap();
    harness.run_steps(2);
}

#[test]
fn a_context_menu_command_gets_the_right_clicked_layer() {
    let mut harness = harness(invoke_session());
    select(&mut harness, "Above");
    let below = layer(&harness, "Below");
    let row = format!("timeline.layer.{below}.row");
    settle(&mut harness, |h| h.state().auto.find(&row).is_some() && h.state().session.plugin_items.iter().any(|item| item.plugin == INVOKE_PROBE));
    let pos = center(&harness, &row);
    click(&mut harness, pos, egui::PointerButton::Secondary);
    let entry = format!("timeline.layerMenu.plugin.{INVOKE_PROBE}.who");
    settle(&mut harness, |h| h.state().auto.find(&entry).is_some());
    let pos = center(&harness, &entry);
    click(&mut harness, pos, egui::PointerButton::Primary);
    let invoke = invoked(&mut harness);
    assert_eq!(invoke.from, craft_plugin::Trigger::Context(craft_plugin::Context::Layers));
    assert_eq!(invoke.selected, [craft_plugin::NodeRef(below)], "the right-clicked layer, not the selection");
}

#[test]
fn a_shortcut_command_gets_the_selection_and_time() {
    let mut harness = harness(invoke_session());
    settle(&mut harness, |h| h.state().session.plugin_items.iter().any(|item| item.plugin == INVOKE_PROBE));
    select(&mut harness, "Below");
    harness.state_mut().session.execute("time.set", json!({"time": 1.0})).unwrap();
    harness.event(egui::Event::PointerMoved(pos2(600.0, 300.0)));
    harness.run_steps(2);
    harness.key_press_modifiers(egui::Modifiers::COMMAND | egui::Modifiers::ALT | egui::Modifiers::SHIFT, egui::Key::I);
    let invoke = invoked(&mut harness);
    let comp = harness.state().session.active_comp_id().unwrap().0;
    assert_eq!(invoke.from, craft_plugin::Trigger::Shortcut);
    assert_eq!((invoke.scope, invoke.selected.clone()), (Some(craft_plugin::NodeRef(comp)), vec![craft_plugin::NodeRef(layer(&harness, "Below"))]));
    assert!((invoke.time - 1.0).abs() < 1e-6, "the comp time, {}", invoke.time);
}

#[test]
fn automation_args_reach_the_plugin_and_its_value_comes_back() {
    let mut harness = harness(invoke_session());
    settle(&mut harness, |h| h.state().session.plugin_items.iter().any(|item| item.plugin == INVOKE_PROBE));
    let value = harness.state_mut().session.execute("plugin.run", json!({"plugin": INVOKE_PROBE, "command": "who", "args": {"answer": 42}})).unwrap();
    let back: craft_plugin::Invoke = serde_json::from_value(value).unwrap();
    assert_eq!((back.from, back.args), (craft_plugin::Trigger::Automation, json!({"answer": 42})));
}

#[test]
fn a_listener_runs_with_no_panel_open() {
    let mut harness = harness(invoke_session());
    settle(&mut harness, |h| h.state().session.plugin_items.iter().any(|item| item.plugin == INVOKE_PROBE));
    harness.run_steps(3);
    assert_eq!(recorded(&harness, "heard.txt"), None, "nothing changed yet");
    select(&mut harness, "Below");
    settle(&mut harness, |h| recorded(h, "heard.txt").is_some());
    harness.run_steps(10);
    assert_eq!(recorded(&harness, "heard.txt").as_deref(), Some("1"), "one selection change, heard once");
}

#[test]
fn a_timer_runs_with_no_panel_open() {
    let mut harness = harness(invoke_session());
    settle(&mut harness, |h| h.state().session.plugin_items.iter().any(|item| item.plugin == INVOKE_PROBE));
    settle(&mut harness, |h| recorded(h, "ticks.txt").is_some_and(|ticks| ticks.parse::<u32>().unwrap_or(0) >= 3));
    let elapsed = harness.ctx.input(|i| i.time);
    let ticks: f64 = recorded(&harness, "ticks.txt").unwrap().parse().unwrap();
    assert!(ticks <= elapsed / 0.1 + 1.0, "{ticks} runs in {elapsed} s of a 100 ms timer");
}

fn data_dir(harness: &Harness<'_, EffectcraftApp>) -> std::path::PathBuf {
    effectcraft_plugin::plugins(&harness.state().session).and_then(|plugins| plugins.get(INVOKE_PROBE)).map(|loaded| loaded.data_dir.clone()).unwrap()
}

fn heard_times(harness: &Harness<'_, EffectcraftApp>) -> Vec<f64> {
    recorded(harness, "times.txt").unwrap_or_default().lines().filter_map(|line| line.parse().ok()).collect()
}

#[test]
fn a_slow_time_listener_hears_the_latest_time_without_a_backlog_of_the_times_it_missed() {
    let mut harness = harness(invoke_session());
    settle(&mut harness, |h| h.state().session.plugin_items.iter().any(|item| item.plugin == INVOKE_PROBE));
    let hold = data_dir(&harness).join("hold.txt");
    std::fs::create_dir_all(hold.parent().unwrap()).unwrap();
    std::fs::write(&hold, "").unwrap();
    let changes = 40;
    for frame in 1..=changes {
        harness.state_mut().session.execute("time.set", json!({"time": f64::from(frame) / 24.0})).unwrap();
        harness.run_steps(1);
    }
    std::fs::remove_file(&hold).unwrap();
    let comp = harness.state().session.active_comp_id().unwrap();
    let latest = harness.state().session.time_of(comp).seconds();
    settle(&mut harness, |h| heard_times(h).last().is_some_and(|time| (time - latest).abs() < 1e-6));
    harness.run_steps(10);
    let heard = heard_times(&harness).len();
    assert!(heard < changes as usize / 4, "the listener ran {heard} times for {changes} time changes");
}

#[test]
fn a_viewer_command_on_a_selected_layers_path_gets_that_layer_not_the_one_on_top() {
    let mut session = invoke_session();
    let masked = session.execute("layer.newSolid", json!({"name": "Masked"})).unwrap()["layer"].as_u64().unwrap();
    session.execute("layer.addMask", json!({"layer": masked, "shape": "rect", "rect": [80, 40, 160, 100]})).unwrap();
    session.execute("layer.newSolid", json!({"name": "Cover"})).unwrap();
    session.execute("layer.select", json!({"layers": [masked]})).unwrap();
    let mut harness = harness(session);
    let edge = [160.0, 40.0];
    settle(&mut harness, |h| {
        crate::panels::viewer::comp_to_screen(&h.ctx, edge).is_some() && h.state().session.plugin_items.iter().any(|item| item.plugin == INVOKE_PROBE)
    });
    let pos = crate::panels::plugin_tools::tests::comp_point(&harness, edge);
    click(&mut harness, pos, egui::PointerButton::Secondary);
    let entry = format!("viewer.context.plugin.{INVOKE_PROBE}.who");
    settle(&mut harness, |h| h.state().auto.find(&entry).is_some());
    let pos = center(&harness, &entry);
    click(&mut harness, pos, egui::PointerButton::Primary);
    let invoke = invoked(&mut harness);
    assert_eq!(invoke.from, craft_plugin::Trigger::Context(craft_plugin::Context::Viewer));
    assert_eq!(invoke.selected, [craft_plugin::NodeRef(masked)], "the selected layer whose path was right-clicked, not the layer on top of it");
}
