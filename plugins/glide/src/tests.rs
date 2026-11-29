use craft_plugin::doc::{DocValue, Ease, Interp, Key, LayerId, LayerKind, PropPath};
use craft_plugin::doc_core::{NodeRef, OpKind, PropSpec, PropType, Unit, motion};
use craft_plugin::{AppEvent, Invoke, KeyTarget, Paint, Panel, Pointer, PointerPhase, Shape, Ui, UiEvent, UiEventKind, UiInput, Widget};
use craft_plugin_host::testing::{FakeDoc, FakeProp, PanelTest, TestPlugin};

use crate::curve::{Curve, Handle};
use crate::panel::GlidePanel;
use crate::presets::{self, BUILTIN, EASY_EASE, PRESETS_FILE, Preset};
use crate::shared::Shared;

const PANEL_SIZE: [f32; 2] = [300.0, 900.0];
const OPACITY: &str = "transform/opacity";
const ROTATION: &str = "transform/rotation";
const SCALE: &str = "transform/scale";
const POSITION: &str = "transform/position";
const SIXTH: f64 = 100.0 / 6.0;

fn frame(panel: &mut GlidePanel, events: Vec<UiEvent>) -> Vec<Widget> {
    let input = UiInput { events, size: PANEL_SIZE, ..Default::default() };
    let mut ui = Ui::new(&input);
    panel.ui(&mut ui);
    ui.finish()
}

fn flatten(widgets: &[Widget]) -> Vec<&Widget> {
    widgets
        .iter()
        .flat_map(|w| match w {
            Widget::Row { children } | Widget::Column { children } | Widget::Group { children, .. } => {
                std::iter::once(w).chain(flatten(children)).collect::<Vec<_>>()
            }
            other => vec![other],
        })
        .collect()
}

fn canvases(widgets: &[Widget]) -> Vec<(u64, Vec<Shape>)> {
    flatten(widgets).into_iter().filter_map(|w| if let Widget::Canvas { id, shapes, .. } = w { Some((*id, shapes.clone())) } else { None }).collect()
}

fn pointer(id: u64, pos: [f32; 2], phase: PointerPhase) -> Vec<UiEvent> {
    vec![UiEvent { id, kind: UiEventKind::Pointer(Pointer::new(pos, phase)) }]
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

fn key(time: f64, value: impl Into<DocValue>) -> Key {
    Key { time, value: value.into(), ..Key::default() }
}

fn eased_pair(time: f64, value: f64, incoming: Option<(f64, f64)>, outgoing: Option<(f64, f64)>) -> Key {
    let side = |ease: Option<(f64, f64)>| ease.map_or((Interp::Linear, Ease::default()), |(speed, influence)| (Interp::Bezier, Ease { speed, influence }));
    let ((in_interp, in_ease), (out_interp, out_ease)) = (side(incoming), side(outgoing));
    Key { interp: [in_interp, out_interp], ease: vec![[in_ease, out_ease]], ..key(time, value) }
}

fn opacity_keys() -> Vec<Key> {
    vec![eased_pair(0.0, 0.0, None, Some((0.0, 42.0))), eased_pair(2.0, 100.0, Some((0.0, 42.0)), None)]
}

fn document(props: Vec<(&str, Vec<Key>)>) -> (FakeDoc, LayerId) {
    let mut doc = FakeDoc::new();
    let layer_kind = doc.schema.kinds.iter_mut().find(|kind| kind.name == motion::LAYER).unwrap();
    let transform = layer_kind.props.iter_mut().find(|prop| prop.name == "transform").unwrap();
    if let PropType::Struct(fields) = &mut transform.ty {
        for field in fields.iter_mut().filter(|field| ["position", "anchor_point", "scale"].contains(&field.name.as_str())) {
            field.ty = PropType::Point(3);
        }
    }
    let layer = doc.add_layer("Solid", LayerKind::Null);
    for (path, keys) in props {
        doc.set_prop(layer, PropPath::from(path), FakeProp { keys, ..FakeProp::default() }).unwrap();
    }
    (doc, layer)
}

fn picked(layer: LayerId, picks: &[(&str, &[u32])]) -> Invoke {
    let keys = picks.iter().flat_map(|(prop, indices)| indices.iter().map(|index| KeyTarget { node: NodeRef(layer.0), prop: (*prop).into(), index: *index }));
    Invoke { keys: keys.collect(), ..Invoke::default() }
}

fn keys(doc: &FakeDoc, layer: LayerId, path: &str) -> Vec<Key> {
    doc.prop(layer, &PropPath::from(path)).unwrap().keys.clone()
}

fn with_selection(doc: &FakeDoc, invoke: Invoke) -> TestPlugin {
    let plugin = TestPlugin::of(crate::plugin);
    plugin.set_doc(doc.clone());
    let _ = plugin.run("linear", invoke);
    plugin.set_doc(doc.clone());
    plugin
}

fn open(plugin: &TestPlugin) -> PanelTest<'_> {
    plugin.panel("glide").unwrap()
}

fn shape(panel: &mut PanelTest, curve: Curve) {
    for (field, value) in [("x1", curve.x1), ("y1", curve.y1), ("x2", curve.x2), ("y2", curve.y2)] {
        panel.send(field, UiEventKind::Number(value)).unwrap();
    }
}

fn applied(doc: &FakeDoc, invoke: Invoke, curve: Curve) -> FakeDoc {
    let plugin = with_selection(doc, invoke);
    let mut panel = open(&plugin);
    shape(&mut panel, curve);
    panel.click("Apply").unwrap();
    plugin.doc()
}

fn says(panel: &PanelTest, message: &str) -> bool {
    panel.texts().iter().any(|text| text == message)
}

fn back_out_canvas() -> usize {
    1 + BUILTIN.iter().position(|preset| preset.name == "Back Out").unwrap()
}

#[test]
fn dragging_the_start_handle_follows_the_pointer_and_clamps_overshoot() {
    let mut panel = GlidePanel::new(Shared::default());
    let editor = canvases(&frame(&mut panel, vec![]))[0].0;
    frame(&mut panel, pointer(editor, [116.0, 191.0], PointerPhase::Down));
    assert_eq!(panel.drag.grabbed, Some(Handle::Start));
    frame(&mut panel, pointer(editor, [75.0, 136.0], PointerPhase::Drag));
    assert!(close(panel.curve.x1, 0.25) && close(panel.curve.y1, 0.5));
    frame(&mut panel, pointer(editor, [-40.0, -10.0], PointerPhase::Up));
    assert_eq!(panel.curve, Curve::new(0.0, 1.6, 0.58, 1.0));
    assert_eq!(panel.drag.grabbed, None);
}

#[test]
fn hovering_highlights_the_nearer_handle() {
    let mut panel = GlidePanel::new(Shared::default());
    let editor = canvases(&frame(&mut panel, vec![]))[0].0;
    let widgets = frame(&mut panel, pointer(editor, [160.0, 75.0], PointerPhase::Hover));
    assert_eq!(panel.drag.hovered, Some(Handle::End));
    let highlighted: Vec<[f32; 2]> = canvases(&widgets)[0]
        .1
        .iter()
        .filter_map(|s| match s {
            Shape::Circle { center, fill: Some(Paint::Accent), radius, .. } if *radius > 7.0 => Some(*center),
            _ => None,
        })
        .collect();
    assert_eq!(highlighted.len(), 1);
    assert!((highlighted[0][0] - 155.52).abs() < 1e-3 && (highlighted[0][1] - 80.545_45).abs() < 1e-3);
}

#[test]
fn number_fields_edit_the_curve_and_clamp_it() {
    let mut panel = GlidePanel::new(Shared::default());
    let widgets = frame(&mut panel, vec![]);
    let field = |name: &str| {
        flatten(&widgets).into_iter().find_map(|w| match w {
            Widget::Number { id, text, .. } if text == name => Some(*id),
            _ => None,
        })
    };
    let (x2, y1) = (field("x2").unwrap_or_default(), field("y1").unwrap_or_default());
    frame(&mut panel, vec![UiEvent { id: x2, kind: UiEventKind::Number(1.7) }, UiEvent { id: y1, kind: UiEventKind::Number(-0.3) }]);
    assert_eq!(panel.curve, Curve::new(0.42, -0.3, 1.0, 1.0));
}

#[test]
fn glide_eases_the_invoked_keys_in_one_undo_step() {
    let flagged = Key { continuous: true, roving: true, ..key(1.0, 5.0) };
    let (doc, layer) = document(vec![(OPACITY, vec![key(0.0, 0.0), key(2.0, 100.0), key(4.0, 50.0)]), (ROTATION, vec![flagged])]);
    let plugin = TestPlugin::of(crate::plugin);
    plugin.set_doc(doc.clone());
    plugin.run("easy-ease", picked(layer, &[(OPACITY, &[0, 1]), (ROTATION, &[0])])).unwrap();
    let after = plugin.doc();
    assert_eq!(after.undo_steps(), ["Glide: Easy Ease"]);
    assert!(plugin.commands().is_empty(), "{:?}", plugin.commands());
    let opacity = keys(&after, layer, OPACITY);
    let (out, into) = (EASY_EASE.outgoing(50.0), EASY_EASE.incoming(50.0));
    assert_eq!((opacity[0].interp[1], opacity[1].interp[0]), (Interp::Bezier, Interp::Bezier));
    assert_eq!(opacity[0].ease[0][1], Ease { speed: out.speed, influence: out.influence * 100.0 });
    assert_eq!(opacity[1].ease[0][0], Ease { speed: into.speed, influence: into.influence * 100.0 });
    assert_eq!(opacity[2], keys(&doc, layer, OPACITY)[2], "a key outside the selection keeps everything");
    assert_eq!(keys(&after, layer, ROTATION), keys(&doc, layer, ROTATION), "a skipped property keeps its flags");
}

#[test]
fn a_refused_property_leaves_every_property_unchanged() {
    let (mut doc, layer) = document(vec![(OPACITY, opacity_keys())]);
    let (effect, path) = doc.add_effect(layer, "ec.control.slider").unwrap();
    doc.set_prop(layer, path.join(&PropPath::from("slider")), FakeProp { keys: opacity_keys(), ..FakeProp::default() }).unwrap();
    let kind = doc.schema.kinds.iter_mut().find(|kind| kind.name == motion::EFFECT).unwrap();
    kind.props.push(PropSpec::new("slider", PropType::Number { unit: Unit::Plain }).animatable());
    kind.ops.remove(&OpKind::SetKeys);
    let mut invoke = picked(layer, &[(OPACITY, &[0, 1])]);
    invoke.keys.extend((0..2).map(|index| KeyTarget { node: NodeRef(effect), prop: "slider".into(), index }));
    let plugin = TestPlugin::of(crate::plugin);
    plugin.set_doc(doc.clone());
    let error = plugin.run("easy-ease", invoke).unwrap_err();
    assert!(error.contains("SetKeys"), "{error}");
    assert_eq!(plugin.doc(), doc);
}

#[test]
fn the_apply_command_uses_the_curve_the_panel_shows() {
    let (doc, layer) = document(vec![(OPACITY, opacity_keys())]);
    let plugin = TestPlugin::of(crate::plugin);
    plugin.set_doc(doc);
    shape(&mut open(&plugin), Curve::new(0.25, 0.5, 0.75, 1.0));
    plugin.run("apply", picked(layer, &[(OPACITY, &[0, 1])])).unwrap();
    let eased = keys(&plugin.doc(), layer, OPACITY);
    assert!(close(eased[0].ease[0][1].speed, 100.0) && close(eased[0].ease[0][1].influence, 25.0), "{eased:?}");
}

#[test]
fn clicking_a_preset_thumbnail_loads_its_curve_without_applying() {
    let (doc, layer) = document(vec![(OPACITY, opacity_keys())]);
    let plugin = with_selection(&doc, picked(layer, &[(OPACITY, &[0, 1])]));
    let mut panel = open(&plugin);
    panel.pointer(back_out_canvas(), [20.0, 20.0], PointerPhase::Up).unwrap();
    panel.redraw().unwrap();
    assert!(says(&panel, "cubic-bezier(0.34, 1.56, 0.64, 1)"), "{:?}", panel.texts());
    assert_eq!(plugin.doc(), doc);
}

#[test]
fn applying_without_a_selection_says_what_to_select() {
    let plugin = TestPlugin::of(crate::plugin);
    let mut panel = open(&plugin);
    panel.click("Apply").unwrap();
    assert!(says(&panel, "Select two or more neighbouring keyframes on a property."), "{:?}", panel.texts());
    assert!(plugin.doc().undo_steps().is_empty());
}

#[test]
fn applying_with_one_selected_key_says_what_to_select() {
    let (doc, layer) = document(vec![(OPACITY, opacity_keys())]);
    let plugin = with_selection(&doc, picked(layer, &[(OPACITY, &[0])]));
    let mut panel = open(&plugin);
    panel.click("Apply").unwrap();
    assert!(says(&panel, "Each property has only one selected keyframe: select two or more neighbouring keyframes."), "{:?}", panel.texts());
    assert_eq!(plugin.doc(), doc);
}

#[test]
fn auto_apply_sends_the_clicked_preset_as_one_edit() {
    let (doc, layer) = document(vec![(OPACITY, opacity_keys())]);
    let plugin = with_selection(&doc, picked(layer, &[(OPACITY, &[0, 1])]));
    let mut panel = open(&plugin);
    panel.send("Auto Apply", UiEventKind::Bool(true)).unwrap();
    panel.pointer(back_out_canvas(), [20.0, 20.0], PointerPhase::Up).unwrap();
    panel.redraw().unwrap();
    assert_eq!(plugin.doc().undo_steps(), ["Glide: Apply Curve"]);
    let eased = keys(&plugin.doc(), layer, OPACITY);
    let (out, into) = (eased[0].ease[0][1], eased[1].ease[0][0]);
    assert!(close(out.speed, 229.41176470588235) && close(out.influence, 34.0), "{out:?}");
    assert!(close(into.speed, 0.0) && close(into.influence, 36.0), "{into:?}");
    assert!(says(&panel, "Applied to 2 keys on 1 property"), "{:?}", panel.texts());
}

#[test]
fn auto_apply_runs_once_when_a_handle_drag_ends() {
    let (doc, layer) = document(vec![(OPACITY, opacity_keys())]);
    let plugin = with_selection(&doc, picked(layer, &[(OPACITY, &[0, 1])]));
    let mut panel = open(&plugin);
    panel.send("Auto Apply", UiEventKind::Bool(true)).unwrap();
    panel.pointer(0, [124.9, 206.0], PointerPhase::Down).unwrap();
    panel.pointer(0, [80.0, 146.0], PointerPhase::Drag).unwrap();
    assert!(plugin.doc().undo_steps().is_empty());
    panel.pointer(0, [80.0, 146.0], PointerPhase::Up).unwrap();
    assert_eq!(plugin.doc().undo_steps().len(), 1);
    let out = keys(&plugin.doc(), layer, OPACITY)[0].ease[0][1];
    assert!((out.speed - 100.0).abs() < 1e-3 && (out.influence - 25.0).abs() < 1e-3, "{out:?}");
}

#[test]
fn reading_the_selection_loads_the_curve_of_the_first_pair() {
    let (doc, layer) = document(vec![(OPACITY, opacity_keys())]);
    let plugin = with_selection(&doc, picked(layer, &[(OPACITY, &[0, 1])]));
    let mut panel = open(&plugin);
    shape(&mut panel, Curve::new(0.1, 0.2, 0.3, 0.4));
    panel.click("Read Selection").unwrap();
    panel.redraw().unwrap();
    assert!(says(&panel, "cubic-bezier(0.42, 0, 0.58, 1)"), "{:?}", panel.texts());
    assert!(says(&panel, "Read cubic-bezier(0.42, 0, 0.58, 1) from Opacity"), "{:?}", panel.texts());
    assert_eq!(plugin.doc(), doc);
}

#[test]
fn the_panel_reads_the_curve_when_the_keyframe_selection_changes_and_goes_idle_when_it_empties() {
    let (doc, layer) = document(vec![(OPACITY, opacity_keys())]);
    let plugin = with_selection(&doc, picked(layer, &[(OPACITY, &[0, 1])]));
    let mut panel = open(&plugin);
    let changed = |keyframes| AppEvent::Selection { layers: vec![NodeRef(layer.0)], properties: vec![], keyframes };
    let read = "Read cubic-bezier(0.42, 0, 0.58, 1) from Opacity";
    assert!(!says(&panel, read));
    panel.app_event(changed(2)).unwrap();
    assert!(says(&panel, read), "{:?}", panel.texts());
    panel.app_event(changed(0)).unwrap();
    assert!(says(&panel, "Select keyframes, shape the curve, then Apply."), "{:?}", panel.texts());
}

#[test]
fn a_selection_event_forgets_keys_the_app_no_longer_reports() {
    let (doc, layer) = document(vec![(OPACITY, opacity_keys())]);
    let plugin = with_selection(&doc, picked(layer, &[(OPACITY, &[0, 1])]));
    plugin.event(AppEvent::Selection { layers: vec![], properties: vec![], keyframes: 0 }).unwrap();
    open(&plugin).click("Apply").unwrap();
    assert_eq!(plugin.doc(), doc);
}

#[test]
fn saved_presets_are_written_and_load_in_a_new_panel() {
    let plugin = TestPlugin::of(crate::plugin);
    let mut panel = open(&plugin);
    shape(&mut panel, Curve::new(0.9, 0.0, 0.1, 1.0));
    panel.type_text("Preset name", "Snap").unwrap();
    panel.click("Save").unwrap();
    let saved = std::fs::read(plugin.data_dir().join(PRESETS_FILE)).unwrap();
    let snap = vec![Preset { name: "Snap".into(), curve: Curve::new(0.9, 0.0, 0.1, 1.0) }];
    assert_eq!(presets::decode(&saved), Ok(snap));
    let reopened = TestPlugin::of(crate::plugin);
    std::fs::create_dir_all(reopened.data_dir()).unwrap();
    std::fs::write(reopened.data_dir().join(PRESETS_FILE), saved).unwrap();
    let mut panel = open(&reopened);
    assert!(says(&panel, "Snap"), "{:?}", panel.texts());
    panel.click("Delete").unwrap();
    panel.redraw().unwrap();
    assert_eq!(presets::decode(&std::fs::read(reopened.data_dir().join(PRESETS_FILE)).unwrap()), Ok(vec![]));
    assert!(says(&panel, "Deleted preset Snap"), "{:?}", panel.texts());
}

#[test]
fn scale_gets_one_ease_per_dimension_from_its_own_value_change() {
    let (doc, layer) = document(vec![(SCALE, vec![key(0.0, [100.0, 50.0, 100.0]), key(4.0, [160.0, 250.0, 100.0])])]);
    let after = applied(&doc, picked(layer, &[(SCALE, &[0, 1])]), Curve::new(0.5, 0.25, 0.75, 1.0));
    let outgoing: Vec<f64> = keys(&after, layer, SCALE)[0].ease.iter().map(|sides| sides[1].speed).collect();
    assert_eq!(outgoing, vec![7.5, 25.0, 0.0]);
}

#[test]
fn a_spatial_property_eases_along_its_motion_path_length() {
    let straight = vec![key(0.0, [0.0, 0.0, 0.0]), key(2.0, [300.0, 400.0, 0.0])];
    let mut bent = straight.clone();
    bent[0].spatial = Some([[0.0; 3], [0.0, 400.0, 0.0]]);
    bent[1].spatial = Some([[-300.0, 0.0, 0.0], [0.0; 3]]);
    let curve = Curve::new(0.25, 0.5, 0.75, 1.0);
    let out = |keyed: &[Key]| {
        let (doc, layer) = document(vec![(POSITION, keyed.to_vec())]);
        let eased = keys(&applied(&doc, picked(layer, &[(POSITION, &[0, 1])]), curve), layer, POSITION);
        assert_eq!((eased[0].ease.len(), eased[1].ease.len()), (1, 1), "one ease along the path");
        assert_eq!(eased[0].spatial, keyed[0].spatial);
        eased[0].ease[0][1]
    };
    let direct = out(&straight);
    assert!(close(direct.speed, 500.0) && close(direct.influence, 25.0), "{direct:?}");
    assert!(out(&bent).speed > direct.speed, "a bent path is longer than the straight one");
}

#[test]
fn an_auto_bezier_key_keeps_its_outer_side_and_continuous_keys_are_released() {
    let before = eased_pair(0.0, 0.0, None, Some((40.0, SIXTH)));
    let auto = Key { auto_bezier: true, ..eased_pair(1.0, 40.0, Some((50.0, SIXTH)), Some((50.0, SIXTH))) };
    let continuous = Key { continuous: true, ..eased_pair(2.0, 100.0, Some((60.0, 30.0)), Some((60.0, 30.0))) };
    let (doc, layer) = document(vec![(ROTATION, vec![before.clone(), auto.clone(), continuous.clone()])]);
    let after = keys(&applied(&doc, picked(layer, &[(ROTATION, &[1, 2])]), Curve::DEFAULT), layer, ROTATION);
    assert_eq!(after[0], before);
    assert_eq!((after[1].auto_bezier, after[1].interp), (false, [Interp::Bezier; 2]));
    assert_eq!(after[1].ease[0][0], auto.ease[0][0]);
    assert_ne!(after[1].ease[0][1], auto.ease[0][1]);
    assert!(!after[2].continuous);
    assert_ne!(after[2].ease[0][0], continuous.ease[0][0]);
    assert_eq!(after[2].ease[0][1], continuous.ease[0][1]);
}

#[test]
fn the_result_names_properties_that_were_skipped() {
    let (doc, layer) = document(vec![(OPACITY, opacity_keys()), (ROTATION, vec![key(1.0, 10.0)])]);
    let plugin = with_selection(&doc, picked(layer, &[(OPACITY, &[0, 1]), (ROTATION, &[0])]));
    let mut panel = open(&plugin);
    panel.click("Apply").unwrap();
    assert!(says(&panel, "Applied to 2 keys on 1 property; skipped 1 property with one selected key"), "{:?}", panel.texts());
}
