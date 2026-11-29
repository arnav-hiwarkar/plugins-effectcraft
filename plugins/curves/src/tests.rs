use craft_plugin::prelude::*;
use craft_plugin::{Modifiers, UiEvent, UiEventKind, UiInput, Widget};

use crate::control::{self, ControlState, KEPT_CONTROLS};
use crate::curve::{Curves, Lut, Luts, Spline, identity};
use crate::presets::{PRESETS, THUMB, Thumbnails, thumbnail};
use crate::{CurvesEffect, PARAM};
use craft_plugin::doc::{LayerId, LayerKind};
use craft_plugin::doc_core::{DocInfo, DocRead, DocValue, NodeRef, PropSpec, PropType, motion};
use craft_plugin_host::assert_frame;
use craft_plugin_host::testing::{FakeDoc, PanelTest, TestPlugin};

const S_CURVE: &[[f64; 2]] = &[[0.0, 0.0], [0.3, 0.2], [0.7, 0.8], [1.0, 1.0]];

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-5
}

#[test]
fn the_identity_curve_leaves_pixels_unchanged_including_values_above_one() {
    let luts = Luts::new(&Curves::default());
    for pixel in [[0.2, 0.4, 0.1, 0.5], [2.5, 1.0, 0.0, 1.0], [0.0, 0.0, 0.0, 0.0], [0.03, 0.7, 0.9, 1.0]] {
        assert_eq!(luts.pixel(pixel), pixel);
    }
}

#[test]
fn an_identity_lookup_table_built_from_more_points_also_leaves_values_unchanged() {
    let lut = Lut::new(&[[0.0, 0.0], [0.5, 0.5], [1.0, 1.0]]);
    for v in [0.0f32, 0.1, 0.5, 0.9, 1.0, 1.5, 3.0] {
        assert!(close(lut.apply(v), v), "{v} -> {}", lut.apply(v));
    }
}

#[test]
fn the_s_curve_maps_a_quarter_and_three_quarters_to_the_monotone_cubic_values() {
    let spline = Spline::new(S_CURVE);
    assert!((spline.at(0.25) - 0.152_199_074_074_074_07).abs() < 1e-12);
    assert!((spline.at(0.75) - 0.847_800_925_925_926).abs() < 1e-12);
    let lut = Lut::new(S_CURVE);
    assert!(close(lut.apply(0.25), 0.152_199_07));
    assert!(close(lut.apply(0.75), 0.847_800_9));
}

#[test]
fn values_above_one_continue_the_last_segment_in_a_straight_line() {
    let lut = Lut::new(&[[0.0, 0.0], [1.0, 0.5]]);
    assert!(close(lut.apply(1.0), 0.5));
    assert!(close(lut.apply(2.0), 1.0));
    assert!(close(lut.apply(-1.0), -0.5));
}

#[test]
fn the_monotone_spline_does_not_overshoot_between_steep_points() {
    let spline = Spline::new(&[[0.0, 0.0], [0.1, 0.9], [0.2, 1.0], [1.0, 1.0]]);
    let highest = (0..=1000).map(|i| spline.at(i as f64 / 1000.0)).fold(f64::MIN, f64::max);
    assert!(highest <= 1.0 + 1e-12, "{highest}");
}

#[test]
fn colour_curves_apply_to_straight_colour_and_alpha_is_mapped_by_its_own_curve() {
    let mut curves = Curves::default();
    curves.channels[1] = vec![[0.0, 0.0], [1.0, 0.5]];
    curves.channels[4] = vec![[0.0, 0.0], [1.0, 0.5]];
    let out = Luts::new(&curves).pixel([0.4, 0.2, 0.1, 0.5]);
    let wanted = [0.8 * 0.5 * 0.25, 0.4 * 0.25, 0.2 * 0.25, 0.25];
    assert!(out.iter().zip(wanted).all(|(a, b)| close(*a, b)), "{out:?}");
}

#[test]
fn a_saved_value_round_trips_and_broken_text_falls_back_to_straight_lines() {
    let mut curves = Curves::default();
    curves.channels[0] = S_CURVE.to_vec();
    assert_eq!(Curves::parse(&curves.to_text()), curves);
    assert_eq!(Curves::parse("not json"), Curves::default());
    assert_eq!(Curves::parse(r#"{"channels":[[[0.5,0.5]],[],[],[],[]]}"#).channels[0], identity());
}

fn pointer(pos: [f32; 2], phase: PointerPhase, alt: bool) -> Pointer {
    Pointer { pos, phase, modifiers: Modifiers { alt, ..Default::default() }, scroll: [0.0; 2] }
}

#[test]
fn clicking_adds_a_point_dragging_moves_it_and_dragging_it_off_removes_it() {
    let side = 200.0;
    let mut state = ControlState::default();
    let mut points = identity();
    assert!(control::edit(&mut state, &mut points, pointer([100.0, 50.0], PointerPhase::Down, false), side));
    assert_eq!(points, vec![[0.0, 0.0], [0.5, 0.75], [1.0, 1.0]]);
    assert!(control::edit(&mut state, &mut points, pointer([60.0, 100.0], PointerPhase::Drag, false), side));
    assert!((points[1][0] - 0.3).abs() < 1e-6 && points[1][1] == 0.5, "{points:?}");
    assert!(control::edit(&mut state, &mut points, pointer([60.0, 300.0], PointerPhase::Drag, false), side));
    assert_eq!(points, identity());
    assert_eq!(state.dragging, None);
}

#[test]
fn alt_click_removes_the_point_under_the_pointer_but_never_the_last_two() {
    let side = 100.0;
    let mut state = ControlState::default();
    let mut points = vec![[0.0, 0.0], [0.5, 0.5], [1.0, 1.0]];
    assert!(control::edit(&mut state, &mut points, pointer([51.0, 49.0], PointerPhase::Down, true), side));
    assert_eq!(points, identity());
    assert!(!control::edit(&mut state, &mut points, pointer([0.0, 100.0], PointerPhase::Down, true), side));
    assert_eq!(points.len(), 2);
}

#[test]
fn a_dragged_point_stays_between_its_neighbours() {
    let side = 100.0;
    let mut state = ControlState::default();
    let mut points = vec![[0.0, 0.0], [0.4, 0.4], [0.6, 0.6], [1.0, 1.0]];
    control::edit(&mut state, &mut points, pointer([40.0, 60.0], PointerPhase::Down, false), side);
    control::edit(&mut state, &mut points, pointer([90.0, 60.0], PointerPhase::Drag, false), side);
    assert!((points[1][0] - 0.599).abs() < 1e-9, "{points:?}");
}

#[test]
fn the_control_returns_the_edited_value_and_shows_a_channel_popup_reset_button_and_canvas() {
    let input = UiInput { size: [260.0, 200.0], ..Default::default() };
    let mut ui = Ui::new(&input);
    let mut value = Curves::default_text();
    control::draw(&mut ControlState::default(), &mut value, &mut ui);
    let widgets = ui.finish();
    let Widget::Row { children } = &widgets[0] else { panic!("row expected: {widgets:?}") };
    assert!(matches!(&children[0], Widget::Popup { options, .. } if options.len() == 5));
    assert!(matches!(&children[1], Widget::Button { text, .. } if text == "Reset"));
    let Some(Widget::Canvas { id, size, .. }) = widgets.iter().find(|w| matches!(w, Widget::Canvas { .. })) else { panic!("canvas expected") };
    assert_eq!(*size, [252.0, 252.0]);
    let input = UiInput {
        events: vec![UiEvent { id: *id, kind: UiEventKind::Pointer(pointer([126.0, 63.0], PointerPhase::Down, false)) }],
        size: [260.0, 200.0],
        ..Default::default()
    };
    let mut ui = Ui::new(&input);
    control::draw(&mut ControlState::default(), &mut value, &mut ui);
    assert_eq!(Curves::parse(&value).channels[0], vec![[0.0, 0.0], [0.5, 0.75], [1.0, 1.0]]);
}

#[test]
fn thumbnails_the_host_refused_are_not_sent_again_and_accepted_ones_are_sent_once() {
    let sends = std::cell::Cell::new(0);
    let refuse = |_: &str, _: &[u8]| {
        sends.set(sends.get() + 1);
        Err(craft_plugin::Error("no room for images".into()))
    };
    let mut refused = Thumbnails::default();
    refused.send(refuse);
    refused.send(refuse);
    assert_eq!(sends.get(), 1);
    assert!(matches!(&refused, Thumbnails::Refused(why) if why == "no room for images"));
    let accept = |_: &str, rgba: &[u8]| {
        sends.set(sends.get() + 1);
        assert_eq!(rgba.len(), (THUMB * THUMB * 4) as usize);
        Ok(())
    };
    let mut accepted = Thumbnails::default();
    accepted.send(accept);
    accepted.send(accept);
    assert_eq!(sends.get(), 1 + PRESETS.len());
    assert!(matches!(accepted, Thumbnails::Sent));
}

#[test]
fn a_thumbnail_is_opaque_and_draws_the_curve_in_white_where_the_curve_passes() {
    let rgba = thumbnail(&PRESETS[5]);
    assert_eq!(rgba.len(), (THUMB * THUMB * 4) as usize);
    assert!(rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
    let at = |x: u32, y: u32| &rgba[((y * THUMB + x) * 4) as usize..][..3];
    assert_eq!(at(THUMB / 2, THUMB / 2), [240, 240, 240]);
    assert_eq!(at(THUMB / 2 + 10, THUMB / 2 - 10)[0], 32);
}

#[test]
fn arrow_keys_move_the_chosen_point_within_its_neighbours_and_delete_removes_it() {
    let mut points = S_CURVE.to_vec();
    let mut state = ControlState::default();
    let side = 100.0;
    control::edit(&mut state, &mut points, Pointer::new([30.0, 80.0], PointerPhase::Down), side);
    control::edit(&mut state, &mut points, Pointer::new([30.0, 80.0], PointerPhase::Up), side);
    let press = |name: &str, shift: bool| Key { name: name.into(), modifiers: Modifiers { shift, alt: false, command: false } };
    assert!(control::key(&mut state, &mut points, &press("Up", true)));
    assert!(control::key(&mut state, &mut points, &press("Right", false)));
    assert!((points[1][0] - 0.31).abs() < 1e-9 && (points[1][1] - 0.3).abs() < 1e-9, "{:?}", points[1]);
    for _ in 0..100 {
        control::key(&mut state, &mut points, &press("Right", true));
    }
    assert!((points[1][0] - 0.699).abs() < 1e-9, "{:?}", points[1]);
    assert!(control::key(&mut state, &mut points, &press("Delete", false)));
    assert_eq!(points, vec![[0.0, 0.0], [0.7, 0.8], [1.0, 1.0]]);
    assert!(!control::key(&mut state, &mut points, &press("Left", false)));
}

fn shown_channel(effect: &CurvesEffect, instance: u64, events: Vec<UiEvent>) -> (u64, u32) {
    let input = UiInput { events, size: [260.0, 200.0], ..Default::default() };
    let mut ui = Ui::new(&input);
    effect.controls(instance, PARAM, &mut Curves::default_text(), &mut ui);
    let widgets = ui.finish();
    let Widget::Row { children } = &widgets[0] else { panic!("row expected: {widgets:?}") };
    let Widget::Popup { id, selected, .. } = &children[0] else { panic!("popup expected: {children:?}") };
    (*id, *selected)
}

#[test]
fn each_instance_of_the_effect_keeps_its_own_selected_channel() {
    let effect = CurvesEffect::default();
    let (popup, _) = shown_channel(&effect, 1, vec![]);
    assert_eq!(shown_channel(&effect, 1, vec![UiEvent { id: popup, kind: UiEventKind::Number(2.0) }]).1, 2);
    assert_eq!(shown_channel(&effect, 2, vec![]).1, 0);
    assert_eq!(shown_channel(&effect, 1, vec![]).1, 2);
}

#[test]
fn curves_keeps_at_most_256_instance_states() {
    let effect = CurvesEffect::default();
    let (popup, _) = shown_channel(&effect, 1, vec![]);
    for instance in 1..=300 {
        shown_channel(&effect, instance, vec![UiEvent { id: popup, kind: UiEventKind::Number(2.0) }]);
    }
    let kept: Vec<u64> = (1..=300).rev().filter(|instance| shown_channel(&effect, *instance, vec![]).1 == 2).collect();
    assert_eq!(kept, (45..=300).rev().collect::<Vec<_>>());
}

#[test]
fn an_s_curve_on_the_master_and_a_lifted_red_channel_match_the_stored_frame() {
    let plugin = TestPlugin::of(crate::plugin);
    let curves = r#"{"channels":[[[0,0],[0.3,0.2],[0.7,0.8],[1,1]],[[0,0.1],[1,1]],[[0,0],[1,1]],[[0,0],[1,0.8]],[[0,0],[1,1]]]}"#;
    assert_frame!(plugin.render("curves").set(PARAM, curves), "s-curve-red-lift");
}

#[test]
fn the_default_curves_leave_every_pixel_as_it_was() {
    let plugin = TestPlugin::of(crate::plugin);
    let render = plugin.render("curves");
    assert_eq!(render.run().unwrap(), render.source());
}

#[test]
fn every_effect_renders_the_same_in_bands_as_whole_at_an_odd_height() {
    let plugin = craft_plugin_host::testing::TestPlugin::of(crate::plugin);
    for effect in plugin.plugin().contributions().effects.iter().map(|spec| spec.id.clone()) {
        assert_eq!(plugin.render(&effect).size(40, 257).run().err(), None, "{effect}");
    }
}

#[test]
fn the_effect_forgets_the_channel_of_the_instance_it_showed_longest_ago() {
    let effect = CurvesEffect::default();
    let (popup, _) = shown_channel(&effect, 1, vec![]);
    for instance in [1, 2] {
        shown_channel(&effect, instance, vec![UiEvent { id: popup, kind: UiEventKind::Number(2.0) }]);
    }
    shown_channel(&effect, 1, vec![]);
    for instance in 3..=KEPT_CONTROLS as u64 + 1 {
        shown_channel(&effect, instance, vec![]);
    }
    assert_eq!(shown_channel(&effect, 1, vec![]).1, 2);
    assert_eq!(shown_channel(&effect, 2, vec![]).1, 0);
}

fn selected_layer(takes_curves: bool) -> (FakeDoc, LayerId) {
    let mut doc = FakeDoc::new();
    if takes_curves {
        let effect = doc.schema.kinds.iter_mut().find(|kind| kind.name == motion::EFFECT).unwrap();
        effect.props.push(PropSpec::new(PARAM, PropType::Text).writable());
    }
    let layer = doc.add_layer("Solid", LayerKind::Null);
    doc.selection.layers = vec![layer];
    (doc, layer)
}

fn images(widgets: &[Widget]) -> Vec<u64> {
    widgets
        .iter()
        .flat_map(|widget| match widget {
            Widget::Image { id, .. } => vec![*id],
            Widget::Row { children } | Widget::Column { children } | Widget::Group { children, .. } => images(children),
            Widget::Scroll { children, .. } | Widget::Grid { children, .. } => images(children),
            _ => Vec::new(),
        })
        .collect()
}

fn click_preset(panel: &mut PanelTest, name: &str) {
    let at = PRESETS.iter().position(|preset| preset.name == name).unwrap();
    let id = images(panel.widgets())[at];
    panel.input(UiInput { events: vec![UiEvent { id, kind: UiEventKind::Click }], ..Default::default() }).unwrap();
}

fn curves_of(doc: &FakeDoc, layer: LayerId) -> Vec<DocValue> {
    let children = doc.read(&[DocRead::Children { node: NodeRef(layer.0) }]).unwrap();
    let [DocInfo::Nodes(children)] = children.as_slice() else { panic!("{children:?}") };
    children
        .iter()
        .map(|effect| {
            let read = DocRead::Get { node: effect.node, props: vec![PARAM.into()], at: None };
            let answer = doc.read(&[read]).unwrap();
            let [DocInfo::Values(values)] = answer.as_slice() else { panic!("{answer:?}") };
            values[0].clone().unwrap()
        })
        .collect()
}

#[test]
fn a_curves_preset_on_a_layer_without_curves_is_one_undo_step() {
    let (doc, layer) = selected_layer(true);
    let plugin = TestPlugin::of(crate::plugin);
    plugin.set_doc(doc);
    let mut panel = plugin.panel("presets").unwrap();
    let text = |name: &str| DocValue::Text(PRESETS.iter().find(|preset| preset.name == name).unwrap().curves().to_text());
    click_preset(&mut panel, "Lighten");
    assert_eq!(plugin.doc().undo_steps(), ["Curves: Lighten"]);
    assert_eq!(curves_of(&plugin.doc(), layer), [text("Lighten")]);
    click_preset(&mut panel, "Darken");
    assert_eq!(plugin.doc().undo_steps(), ["Curves: Lighten", "Curves: Darken"]);
    assert_eq!(curves_of(&plugin.doc(), layer), [text("Darken")], "the layer keeps its one Curves effect");
    assert!(plugin.commands().is_empty(), "{:?}", plugin.commands());
}

#[test]
fn a_refused_curve_adds_no_effect() {
    let (doc, _) = selected_layer(false);
    let plugin = TestPlugin::of(crate::plugin);
    plugin.set_doc(doc.clone());
    let mut panel = plugin.panel("presets").unwrap();
    click_preset(&mut panel, "Lighten");
    assert!(panel.texts().iter().any(|text| text.contains("curves")), "{:?}", panel.texts());
    assert_eq!(plugin.doc(), doc);
}

#[test]
fn a_preset_without_a_selected_layer_asks_for_one() {
    let plugin = TestPlugin::of(crate::plugin);
    let mut panel = plugin.panel("presets").unwrap();
    click_preset(&mut panel, "Lighten");
    assert!(panel.texts().contains(&"select a layer first".to_string()), "{:?}", panel.texts());
    assert!(plugin.doc().undo_steps().is_empty());
}
