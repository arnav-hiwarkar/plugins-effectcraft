use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use serde_json::json;

use super::panel_tests::until;
use crate::EffectcraftApp;
use crate::panels::plugin_tools::tests::{STAMP_TOOL, comp_point, element, harness, press_drag_release, probe_session, settle, tool_texts};

const PROBE: &str = "test.viewer-tool-ui";

fn pad_text(harness: &Harness<'_, EffectcraftApp>) -> String {
    harness.query_all(egui_kittest::kittest::by()).filter_map(|node| node.accesskit_node().value()).find(|text| text.starts_with("pad ")).unwrap_or_default()
}

fn open_pad(harness: &mut Harness<'_, EffectcraftApp>) -> egui::Rect {
    let scope = format!("plugin.{PROBE}.pad");
    until(harness, "the pad panel registering", |h| h.state().session.plugin_items.iter().any(|item| item.plugin == PROBE && item.id == "pad"));
    let ctx = harness.ctx.clone();
    crate::menus::invoke(harness.state_mut(), &ctx, "window.pluginPanel", json!({"plugin": PROBE, "panel": "pad"})).expect("the pad opens");
    until(harness, "the pad drawn", |h| {
        h.state().auto.find(&scope).is_some()
            && !h.state().plugin_ui.panels.busy(&effectcraft_plugin::Owner::panel(PROBE, "pad", None))
            && !pad_text(h).is_empty()
    });
    element(harness, &scope)
}

#[test]
fn a_right_click_and_a_double_click_on_the_probe_pad_reach_the_plugin_at_the_pointer() {
    let mut harness = harness(probe_session());
    let scope = open_pad(&mut harness);
    let pad = harness.get_all_by_label("Plug-in drawing").find(|node| scope.contains(node.rect().center())).expect("the pad shows its canvas");
    let (at, origin) = (pad.rect().center(), pad.rect().min);
    let expected = |what: &str| format!("pad {what} {:.0} {:.0}", at.x - origin.x, at.y - origin.y);
    pad.click_secondary();
    until(&mut harness, "the right-click reaching the plugin", |h| pad_text(h).starts_with(&expected("context")));
    let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    harness.input_mut().events.extend([egui::Event::PointerMoved(at), button(true), button(false), button(true), button(false)]);
    until(&mut harness, "the double click reaching the plugin", |h| pad_text(h).starts_with(&expected("open")));
}

#[test]
fn a_plugin_tool_gets_context_on_a_right_click_and_open_after_a_double_click_in_the_viewer() {
    let _one_at_a_time = STAMP_TOOL.lock().unwrap_or_else(|e| e.into_inner());
    let mut harness = harness(probe_session());
    settle(&mut harness, |h| h.state().auto.find(&format!("tools.plugin.{PROBE}.stamp")).is_some());
    let stamp = element(&harness, &format!("tools.plugin.{PROBE}.stamp")).center();
    press_drag_release(&mut harness, &[stamp]);
    harness.state_mut().ui.viewer.zoom = Some(1.0);
    harness.run_steps(2);
    let at = comp_point(&harness, [40.0, 30.0]);
    let button = |button, pressed| egui::Event::PointerButton { pos: at, button, pressed, modifiers: egui::Modifiers::NONE };
    let (primary, secondary) = (egui::PointerButton::Primary, egui::PointerButton::Secondary);
    harness.input_mut().events.extend([
        egui::Event::PointerMoved(at),
        button(primary, true),
        button(primary, false),
        button(primary, true),
        button(primary, false),
    ]);
    crate::panels::plugin_tools::tests::settle_opened_stamp(&mut harness);
    assert_eq!(tool_texts(&mut harness), ["Down 40.0 30.0", "Up 40.0 30.0", "Open 40.0 30.0"]);
    harness.input_mut().events.extend([button(secondary, true), button(secondary, false)]);
    settle(&mut harness, |h| h.state().plugin_ui.panels.idle());
    assert_eq!(tool_texts(&mut harness).last().map(String::as_str), Some("Context 40.0 30.0"));
}

#[test]
fn the_eyedropper_of_a_plugin_colour_picks_a_red_viewer_pixel_into_the_panel() {
    let mut session = probe_session();
    session.execute("layer.newSolid", json!({"name": "Red", "color": "#ff0000", "width": 320, "height": 180})).unwrap();
    let mut harness = harness(session);
    let scope = open_pad(&mut harness);
    settle(&mut harness, |h| h.state().frames.inflight() == 0 && h.state().viewer_image.is_some());
    let swatch = harness
        .get_all(egui_kittest::kittest::by().role(egui::accesskit::Role::ColorWell))
        .find(|node| scope.contains(node.rect().center()))
        .expect("the pad shows its Ink swatch");
    swatch.click();
    until(&mut harness, "the colour picker", |h| h.state().auto.find("colorPicker.eyedropper").is_some());
    let eyedropper = element(&harness, "colorPicker.eyedropper").center();
    press_drag_release(&mut harness, &[eyedropper]);
    assert!(crate::color_picker::eyedropper_armed(&harness.ctx), "the eyedropper is armed");
    let red = comp_point(&harness, [20.0, 20.0]);
    press_drag_release(&mut harness, &[red]);
    until(&mut harness, "the picked colour reaching the plugin", |h| pad_text(h).ends_with("ink [1.0, 0.0, 0.0, 1.0]"));
}

#[test]
fn a_right_click_with_a_plugin_tool_active_reaches_the_tool_and_opens_no_viewer_menu() {
    let _one_at_a_time = STAMP_TOOL.lock().unwrap_or_else(|e| e.into_inner());
    let mut harness = harness(probe_session());
    settle(&mut harness, |h| h.state().auto.find(&format!("tools.plugin.{PROBE}.stamp")).is_some());
    let stamp = element(&harness, &format!("tools.plugin.{PROBE}.stamp")).center();
    press_drag_release(&mut harness, &[stamp]);
    harness.state_mut().ui.viewer.zoom = Some(1.0);
    harness.run_steps(2);
    let at = comp_point(&harness, [40.0, 30.0]);
    let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Secondary, pressed, modifiers: egui::Modifiers::NONE };
    harness.input_mut().events.extend([egui::Event::PointerMoved(at), button(true), button(false)]);
    settle(&mut harness, |h| h.state().plugin_ui.panels.idle());
    harness.run_steps(3);
    assert_eq!(tool_texts(&mut harness).last().map(String::as_str), Some("Context 40.0 30.0"));
    assert!(!super::panel_tests::shows(&harness, "Copy Frame to Clipboard"), "the viewer's context menu opened under the tool");
}

#[test]
fn a_pen_gesture_pressed_in_the_main_view_and_released_over_the_other_view_of_a_two_view_layout_stays_one_gesture_with_its_pen_samples() {
    let _one_at_a_time = STAMP_TOOL.lock().unwrap_or_else(|e| e.into_inner());
    let mut session = probe_session();
    session.execute("view.layout", json!({"views": 2})).unwrap();
    let mut harness = harness(session);
    settle(&mut harness, |h| h.state().auto.find(&format!("tools.plugin.{PROBE}.stamp")).is_some());
    let stamp = element(&harness, &format!("tools.plugin.{PROBE}.stamp")).center();
    press_drag_release(&mut harness, &[stamp]);
    harness.state_mut().ui.viewer.zoom = Some(1.0);
    harness.run_steps(2);
    let pen = crate::PenSource::default();
    harness.state_mut().hooks.pen = Some(pen.clone());
    let main = element(&harness, "viewer.area");
    let from = comp_point(&harness, [40.0, 30.0]);
    let over_other = egui::pos2(main.min.x - 40.0, from.y);
    let [other_x, other_y] = crate::panels::viewer::screen_to_comp(&harness.ctx, over_other).unwrap().map(|v| v as f32);
    let reading = |pressure| Some(effectcraft_plugin::viewer::Pen { pressure, tilt: [0.0, 0.0], eraser: false, rotation: 0.0 });
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    let gesture = [
        (reading(0.0), egui::Event::PointerMoved(from)),
        (reading(0.25), button(from, true)),
        (reading(0.5), egui::Event::PointerMoved(over_other)),
        (reading(0.0), button(over_other, false)),
    ];
    for (reading, event) in gesture {
        pen.set(reading);
        harness.input_mut().events.push(event);
        settle(&mut harness, |h| h.state().plugin_ui.panels.idle());
    }
    let line = |kind: &str, at: [f32; 2], pressure: &str| format!("{kind} {:.1} {:.1} pen {pressure} 0.00 0.00 turn 0.00 at {pressure}", at[0], at[1]);
    assert_eq!(
        tool_texts(&mut harness),
        [line("Down", [40.0, 30.0], "0.25"), line("Move", [other_x, other_y], "0.50"), line("Up", [other_x, other_y], "0.00")]
    );
    let before = tool_texts(&mut harness);
    pen.set(reading(0.75));
    let inside_other = egui::pos2(main.min.x - 60.0, from.y);
    harness.input_mut().events.extend([egui::Event::PointerMoved(inside_other), button(inside_other, true), button(inside_other, false)]);
    settle(&mut harness, |h| h.state().plugin_ui.panels.idle());
    assert_eq!(tool_texts(&mut harness), before, "the other view took a press for the tool");
}

fn float(harness: &mut Harness<'_, EffectcraftApp>, kind: crate::dock::PanelKind) {
    use crate::dock::WorkspaceExt;
    let ctx = harness.ctx.clone();
    let place = egui::Rect::from_min_size(egui::pos2(320.0, 180.0), egui::vec2(420.0, 320.0));
    harness.state_mut().dock_command(&ctx, craft_behavior::dock::Action::float(kind, place)).unwrap();
    until(harness, "the panel floating", |h| h.state().ui.dock.is_floating(kind));
    harness.run_steps(3);
}

fn focused_in(harness: &Harness<'_, EffectcraftApp>, kind: crate::dock::PanelKind) -> Option<bool> {
    let focused = crate::framework::focused_widget(&harness.ctx)?;
    let auto = &harness.state().auto;
    Some(auto.previous.iter().chain(&auto.elements).any(|element| element.response_id == Some(focused) && element.panel == Some(kind)))
}

#[test]
fn typed_text_reaches_a_floating_plugin_panel_after_a_click_in_it() {
    use super::places_tests::{NOTES, fresh_note, note_shown, open, type_note};
    use crate::dock::WorkspaceExt;
    let _notes = NOTES.lock().unwrap_or_else(|e| e.into_inner());
    let mut harness = harness(probe_session());
    until(&mut harness, "the probe's notes panel registering", |h| {
        h.state().session.plugin_items.iter().any(|item| item.plugin == PROBE && item.id == "notes")
    });
    open(&mut harness, json!({"plugin": PROBE, "panel": "notes", "instance": "afloat"}));
    fresh_note(&mut harness, "afloat");
    let kind = crate::dock::PanelKind::plugin_instance(&mut harness.state_mut().ui.plugin_panels, PROBE, "notes", "afloat");
    float(&mut harness, kind);
    note_shown(&mut harness, "afloat");
    harness.state_mut().ui.focused = crate::dock::PanelKind::Timeline;
    type_note(&mut harness, "afloat", "tea");
    until(&mut harness, "the floating note holding the typed text", |h| super::panel_tests::shows(h, "note afloat: tea"));
    assert!(harness.state().ui.dock.is_floating(kind));
    assert_eq!(harness.state().ui.focused, kind, "the click in the floating panel focused it");
}

#[test]
fn a_panel_chord_works_in_a_floating_plugin_panel() {
    use super::app_tests::{click, names, said, with_app_panel};
    let mut harness = with_app_panel();
    let kind = crate::dock::PanelKind::plugin(&mut harness.state_mut().ui.plugin_panels, PROBE, "app");
    float(&mut harness, kind);
    harness.state_mut().ui.focused = crate::dock::PanelKind::Timeline;
    let body = element(&harness, &format!("plugin.{PROBE}.app"));
    click(&mut harness, body.max - egui::vec2(12.0, 12.0), egui::PointerButton::Primary);
    assert_eq!(harness.state().ui.focused, kind);
    harness.key_press(egui::Key::Delete);
    said(&mut harness, "pressed Delete");
    assert_eq!(names(&harness), ["Keep"], "the key went to the floating panel, not to the app's Clear");
}

fn tab_walks_through_the_app_panel(back: bool) {
    use super::app_tests::with_app_panel;
    let mut harness = with_app_panel();
    let kind = crate::dock::PanelKind::plugin(&mut harness.state_mut().ui.plugin_panels, PROBE, "app");
    let controls = {
        let auto = &harness.state().auto;
        auto.elements.iter().filter(|element| element.panel == Some(kind) && element.response_id.is_some()).count()
    };
    assert!(controls > 0);
    let mut walk = Vec::new();
    for _ in 0..600 {
        let held = if back { egui::Modifiers::SHIFT } else { egui::Modifiers::NONE };
        harness.key_press_modifiers(held, egui::Key::Tab);
        harness.run_steps(2);
        walk.push(focused_in(&harness, kind));
        let entered = walk.iter().position(|at| *at == Some(true));
        if entered.is_some_and(|entered| walk[entered..].iter().any(|at| *at != Some(true))) {
            break;
        }
    }
    let entered = walk.iter().position(|at| *at == Some(true)).expect("Tab reaches a control of the plugin panel");
    let inside = walk[entered..].iter().take_while(|at| **at == Some(true)).count();
    assert!(inside < walk.len() - entered, "Tab leaves the panel again: {walk:?}");
    assert!(inside <= controls, "Tab visits each control of the panel at most once before leaving: {inside} stops for {controls} controls");
}

#[test]
fn tab_moves_into_and_out_of_a_docked_plugin_panel() {
    tab_walks_through_the_app_panel(false);
}

#[test]
fn shift_tab_moves_back_into_and_out_of_a_docked_plugin_panel() {
    tab_walks_through_the_app_panel(true);
}

#[test]
fn escape_cancels_a_plugin_form_and_returns_focus() {
    use super::app_tests::{click, names, said, with_app_panel};
    use super::panel_tests::shows;
    let mut harness = with_app_panel();
    let kind = crate::dock::PanelKind::plugin(&mut harness.state_mut().ui.plugin_panels, PROBE, "app");
    let body = element(&harness, &format!("plugin.{PROBE}.app"));
    click(&mut harness, body.max - egui::vec2(12.0, 12.0), egui::PointerButton::Primary);
    assert_eq!(harness.state().ui.focused, kind);
    let ctx = harness.ctx.clone();
    let ask = effectcraft_engine::shortcuts::plugin_command_params(PROBE, "ask");
    crate::menus::invoke(harness.state_mut(), &ctx, "plugin.run", ask).unwrap();
    until(&mut harness, "the plugin's form", |h| shows(h, "Radius"));
    harness.key_press(egui::Key::Delete);
    harness.run_steps(3);
    assert!(!shows(&harness, "pressed Delete"), "a key pressed while the form is up does not reach the panel behind it");
    harness.key_press(egui::Key::Escape);
    until(&mut harness, "the form closing", |h| !shows(h, "Radius") && h.state().plugin_ui.panels.idle());
    assert_eq!(harness.state().ui.focused, kind, "the panel that had the keyboard has it again");
    assert_eq!(crate::framework::focused_widget(&harness.ctx), None, "no control of the closed form holds the keyboard");
    harness.key_press(egui::Key::Delete);
    said(&mut harness, "pressed Delete");
    assert_eq!(names(&harness), ["Keep"]);
}

#[test]
fn every_plugin_widget_has_a_role_and_a_label_in_the_accesskit_tree() {
    use egui::accesskit::Role;
    let mut harness = super::controls_tests::open_controls();
    let body = element(&harness, &format!("plugin.{PROBE}.controls"));
    let registered: Vec<egui::Rect> = {
        let kind = crate::dock::PanelKind::plugin(&mut harness.state_mut().ui.plugin_panels, PROBE, "controls");
        let auto = &harness.state().auto;
        let rect = |r: [f32; 4]| egui::Rect::from_min_size(egui::pos2(r[0], r[1]), egui::vec2(r[2], r[3]));
        auto.elements.iter().filter(|element| element.panel == Some(kind) && element.response_id.is_some()).map(|element| rect(element.rect)).collect()
    };
    assert!(registered.len() > 3, "the controls panel registers its widgets: {}", registered.len());
    let nodes: Vec<_> = harness
        .query_all(egui_kittest::kittest::by())
        .filter(|node| node.accesskit_node().raw_bounds().is_some())
        .filter(|node| body.contains(node.rect().center()))
        .collect();
    let unnamed: Vec<String> = nodes
        .iter()
        .filter(|node| !matches!(node.accesskit_node().role(), Role::GenericContainer | Role::Unknown | Role::Label | Role::TextRun | Role::ScrollBar))
        .filter(|node| {
            let named = node.accesskit_node().label().or(node.accesskit_node().value()).is_some_and(|text| !text.trim().is_empty());
            !named || matches!(node.accesskit_node().role(), Role::Unknown | Role::GenericContainer)
        })
        .map(|node| format!("{:?} at {:?}", node.accesskit_node().role(), node.rect()))
        .collect();
    assert!(unnamed.is_empty(), "controls a screen reader cannot name: {unnamed:?}");
    for widget in registered {
        let named = nodes.iter().any(|node| {
            let at = node.rect();
            at.intersects(widget) && !matches!(node.accesskit_node().role(), Role::GenericContainer | Role::Unknown) && node.accesskit_node().label().is_some()
        });
        assert!(named, "the widget at {widget:?} has no node with a role and a label");
    }
}

#[test]
fn typed_text_in_a_plugin_panel_survives_a_slow_reply_that_echoes_older_text() {
    use super::places_tests::{NOTES, fresh_note, open, type_note};
    let _notes = NOTES.lock().unwrap_or_else(|e| e.into_inner());
    let mut harness = harness(probe_session());
    until(&mut harness, "the probe's notes panel registering", |h| {
        h.state().session.plugin_items.iter().any(|item| item.plugin == PROBE && item.id == "notes")
    });
    open(&mut harness, json!({"plugin": PROBE, "panel": "notes", "instance": "slow"}));
    fresh_note(&mut harness, "slow");
    let owner = effectcraft_plugin::Owner::panel(PROBE, "notes", Some("slow"));
    let scope = format!("plugin.{PROBE}.notes#slow");
    let field = |h: &Harness<'_, EffectcraftApp>| {
        let within = element(h, &scope);
        let input = h.query_all(egui_kittest::kittest::by().role(egui::accesskit::Role::TextInput)).find(|node| within.contains(node.rect().center()));
        input.and_then(|node| node.accesskit_node().value()).unwrap_or_default()
    };
    let hold =
        effectcraft_plugin::plugins(&harness.state().session).expect("plugins are installed").get(PROBE).expect("the probe runs").bundle.dir.join("hold-notes");
    std::fs::write(&hold, "").expect("hold the notes panel's call");
    type_note(&mut harness, "slow", "a");
    until(&mut harness, "the first call held by the plugin", |h| h.state().plugin_ui.panels.busy(&owner));
    let held = harness.state().plugin_ui.panels.calls(&owner);
    let within = element(&harness, &scope);
    harness
        .get_all(egui_kittest::kittest::by().role(egui::accesskit::Role::TextInput))
        .find(|node| within.contains(node.rect().center()))
        .expect("the notes panel shows its text field")
        .type_text("b");
    harness.run_steps(2);
    assert_eq!(field(&harness), "ab");
    assert_eq!(harness.state().plugin_ui.panels.calls(&owner), held, "the second letter waits behind the held call");
    std::fs::remove_file(&hold).expect("let the call go");
    until(&mut harness, "the plugin answering both letters", |h| {
        assert_eq!(field(h), "ab", "the reply to the first letter never replaces what was typed after it");
        !h.state().plugin_ui.panels.busy(&owner) && h.state().plugin_ui.panels.calls(&owner) > held && super::panel_tests::shows(h, "note slow: ab")
    });
    assert_eq!(field(&harness), "ab");
}
