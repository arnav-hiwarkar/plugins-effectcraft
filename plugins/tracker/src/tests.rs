use craft_plugin::doc::{DocValue as MotionValue, Key, LayerId, LayerInfo, LayerKind, PropPath};
use craft_plugin::doc_core::{DocEdit, DocOp, DocRead, DocValue, NodeRef, OpKind, PropSpec, PropType, Time, Unit, motion};
use craft_plugin::{AppEvent, FrameRequest, Place};
use craft_plugin_host::testing::{FakeDoc, FakeProp, Picture, TestPlugin, json};
use serde_json::Value;

use crate::document::{Placed, box_read, require_flat};
use crate::panel::APPLY_LABEL;
use crate::track::{KEY, Track};

const FPS: f64 = 10.0;
const FRAMES: usize = 12;
const SIDE: f64 = 16.0;
const COMP: u64 = 2;
const LAYER: u64 = 3;
const TARGET: u64 = 4;
const NOT_FLAT: &str = "the target layer must be a 2D layer with no parent and one Position property";
const NOT_MAPPABLE: &str = "the tracked layer must not be scaled, rotated, skewed or animated, so its pixels map to the composition by one offset";

fn truth(frame: f64) -> [f64; 2] {
    [60.0 + 2.3 * frame, 50.0 + 1.7 * frame]
}

fn cover(low: f64, high: f64, pixel: f64) -> f64 {
    (high.min(pixel + 1.0) - low.max(pixel)).clamp(0.0, 1.0)
}

fn square_at(time: f64) -> Picture {
    let centre = truth(time * FPS);
    let [left, top] = centre.map(|c| c - SIDE / 2.0);
    let (width, height) = (160, 120);
    let pixels = (0..width * height)
        .map(|i| {
            let (x, y) = (f64::from(i % width), f64::from(i / width));
            let v = (0.1 + 0.8 * cover(left, left + SIDE, x) * cover(top, top + SIDE, y)) as f32;
            [v, v, v, 1.0]
        })
        .collect();
    Picture { width, height, pixels }
}

fn square(request: &FrameRequest) -> Result<Picture, String> {
    let pinned = request.ids && request.source && request.scope == Some(NodeRef(COMP)) && request.layer == Some(LAYER.to_string());
    if !pinned {
        return Err(format!("the tracker must read layer {LAYER} of comp {COMP} by id before its effects, not {request:?}"));
    }
    Ok(square_at(request.time))
}

fn args() -> Value {
    let [x, y] = truth(0.0);
    json!({"comp": COMP, "layer": LAYER, "min": [x - 12.0, y - 12.0], "max": [x + 12.0, y + 12.0], "search": 6.0, "first": 0, "frames": FRAMES, "fps": FPS})
}

fn tracked() -> (TestPlugin, Track) {
    let plugin = TestPlugin::of(super::plugin);
    plugin.frames(square);
    let track: Track = serde_json::from_value(plugin.task("track", args()).unwrap()).unwrap();
    (plugin, track)
}

fn centroid(picture: &Picture) -> [f64; 2] {
    let mut sum = [0.0; 3];
    for (i, pixel) in picture.pixels.iter().enumerate() {
        let weight = (f64::from(pixel[0]) - 0.1).max(0.0);
        let (x, y) = ((i as u32 % picture.width) as f64 + 0.5, (i as u32 / picture.width) as f64 + 0.5);
        sum = [sum[0] + weight * x, sum[1] + weight * y, sum[2] + weight];
    }
    [sum[0] / sum[2], sum[1] / sum[2]]
}

fn old_track() -> Vec<u8> {
    serde_json::to_vec(&Track { version: 1, start: 0.0, fps: FPS, points: vec![[1.0, 2.0]] }).unwrap()
}

#[test]
fn a_moving_square_is_tracked_within_a_quarter_pixel_and_stored_on_the_layer() {
    let (plugin, track) = tracked();
    assert_eq!(track.points.len(), FRAMES);
    for (frame, point) in track.points.iter().enumerate() {
        let error = (0..2).map(|i| (point[i] - truth(frame as f64)[i]).abs()).fold(0.0, f64::max);
        assert!(error < 0.25, "frame {frame}: tracked {point:?}, truth {:?}", truth(frame as f64));
    }
    assert_eq!(plugin.data(Place::Layer(LAYER), KEY), Some(serde_json::to_vec(&track).unwrap()));
}

#[test]
fn cancel_or_a_failed_frame_keeps_the_saved_track() {
    let plugin = TestPlugin::of(super::plugin);
    plugin.set_data(Place::Layer(LAYER), KEY, &old_track()).unwrap();
    plugin.frames(square);
    let started = plugin.start("track", args()).unwrap();
    assert!(plugin.cancel(started));
    assert_eq!(plugin.wait(started), Err(format!("task {started} was cancelled")));
    assert_eq!(plugin.data(Place::Layer(LAYER), KEY), Some(old_track()));
    plugin.frames(|request| if request.time > 0.25 { Err("the layer is gone".into()) } else { square(request) });
    assert_eq!(plugin.task("track", args()), Err("the layer is gone".into()));
    assert_eq!(plugin.data(Place::Layer(LAYER), KEY), Some(old_track()));
}

#[test]
fn a_box_that_rounds_to_nothing_or_leaves_the_layer_is_refused() {
    let plugin = TestPlugin::of(super::plugin);
    plugin.frames(square);
    for (min, max) in [([60.2, 40.0], [60.4, 60.0]), ([150.0, 40.0], [170.0, 60.0])] {
        let error = plugin.task("track", json!({"comp": COMP, "layer": LAYER, "min": min, "max": max, "search": 6.0, "first": 0, "frames": 3, "fps": FPS}));
        assert!(error.unwrap_err().contains("at least one pixel wide and tall inside the 160×120 layer"));
    }
    assert_eq!(plugin.data(Place::Layer(LAYER), KEY), None);
}

#[test]
fn the_stabilised_sequence_holds_the_square_within_half_a_pixel() {
    let (plugin, track) = tracked();
    plugin.set_data(Place::OwnLayer, KEY, &serde_json::to_vec(&track).unwrap()).unwrap();
    let still = centroid(&square_at(0.0));
    for frame in 0..FRAMES {
        let time = frame as f64 / FPS;
        let held = centroid(&plugin.render("stabilise").input(square_at(time)).time(time).run().unwrap());
        let error = (0..2).map(|i| (held[i] - still[i]).abs()).fold(0.0, f64::max);
        assert!(error < 0.5, "frame {frame}: square at {held:?}, first frame {still:?}");
    }
}

fn transform_value(doc: &mut FakeDoc, layer: u64, prop: &str, value: MotionValue) {
    let prop_value = FakeProp { value: Some(value), ..FakeProp::default() };
    doc.set_prop(LayerId(layer), PropPath::from(format!("transform/{prop}").as_str()), prop_value).unwrap();
}

fn scene() -> FakeDoc {
    let mut doc = FakeDoc::new();
    doc.comp.frame_rate = FPS;
    let number = PropType::Number { unit: Unit::Plain };
    for kind in &mut doc.schema.kinds {
        if kind.name == motion::LAYER {
            let transform = kind.props.iter_mut().find(|prop| prop.name == "transform").unwrap();
            let point = |name: &str| PropSpec::new(name, PropType::Point(3)).animatable();
            let one = |name: &str| PropSpec::new(name, number.clone()).animatable();
            transform.ty = PropType::Struct(vec![point("anchor"), point("position"), point("scale"), one("rotation")]);
        }
        if kind.name == motion::EFFECT {
            let corner = |name: &str| PropSpec::new(name, PropType::Point(2)).animatable();
            kind.props.extend([corner("min"), corner("max"), PropSpec::new("search", number.clone()).animatable()]);
        }
    }
    for (layer, name) in [(LAYER, "Tracked"), (TARGET, "Target")] {
        assert_eq!(doc.add_layer(name, LayerKind::Null), LayerId(layer));
        transform_value(&mut doc, layer, "anchor", [80.0, 60.0, 0.0].into());
        transform_value(&mut doc, layer, "position", [90.0, 55.0, 0.0].into());
        transform_value(&mut doc, layer, "scale", [100.0, 100.0, 100.0].into());
        transform_value(&mut doc, layer, "rotation", 0.0.into());
    }
    doc
}

fn apply_with(doc: FakeDoc) -> (TestPlugin, Track, Vec<String>) {
    let (plugin, track) = tracked();
    plugin.set_doc(doc);
    let mut panel = plugin.panel("tracker").unwrap();
    panel.app_event(AppEvent::Selection { layers: vec![NodeRef(LAYER), NodeRef(TARGET)], properties: vec![], keyframes: 0 }).unwrap();
    panel.click("Apply to Layer").unwrap();
    let texts = panel.texts();
    drop(panel);
    (plugin, track, texts)
}

fn edited(mut doc: FakeDoc, op: DocOp) -> FakeDoc {
    let edit = DocEdit { label: "Setup".into(), ops: vec![op] };
    doc.apply_edit(&edit, |_, _| Ok(Value::Null)).unwrap();
    doc
}

fn position(doc: &FakeDoc) -> Vec<Key> {
    doc.prop(LayerId(TARGET), &PropPath::from("transform/position")).map(|prop| prop.keys.clone()).unwrap_or_default()
}

#[test]
fn tracker_apply_track_is_one_undo_step() {
    let (plugin, track, texts) = apply_with(scene());
    let doc = plugin.doc();
    assert_eq!(doc.undo_steps(), [APPLY_LABEL]);
    assert!(plugin.commands().is_empty(), "{:?}", plugin.commands());
    let keys = position(&doc);
    assert_eq!(keys.len(), FRAMES);
    for (frame, (key, point)) in keys.iter().zip(&track.points).enumerate() {
        assert_eq!(key.time, frame as f64 / FPS);
        assert_eq!(key.value, MotionValue::List(vec![point[0] + 10.0, point[1] - 5.0, 0.0]));
    }
    assert!(texts.contains(&format!("Wrote {FRAMES} position keyframes. One undo removes them.")), "{texts:?}");

    let mut refusing = scene();
    refusing.schema.kinds.iter_mut().find(|kind| kind.name == motion::LAYER).unwrap().ops.remove(&OpKind::SetKeys);
    let (plugin, _, texts) = apply_with(refusing.clone());
    assert_eq!(plugin.doc(), refusing);
    assert!(texts.iter().any(|text| text.contains("SetKeys")), "{texts:?}");
}

#[test]
fn apply_refuses_separated_or_parented_targets_before_writing() {
    let mut separated = scene();
    transform_value(&mut separated, TARGET, "positionX", 0.0.into());
    let parent = DocValue::Node(Some(NodeRef(LAYER).into()));
    let parented = edited(scene(), DocOp::Set { node: NodeRef(TARGET).into(), prop: "parent".into(), value: parent });
    for target in [separated, parented] {
        let (plugin, _, texts) = apply_with(target.clone());
        assert_eq!(plugin.doc(), target);
        assert!(texts.iter().any(|text| text == NOT_FLAT), "{texts:?}");
    }
}

#[test]
fn a_3d_layer_is_not_flat() {
    let info = |three_d| LayerInfo {
        id: LayerId(TARGET),
        name: "Target".into(),
        index: 1,
        kind: "null".into(),
        span: [0.0, 1.0],
        parent: None,
        selected: false,
        three_d,
    };
    let placed = |three_d| Placed { layer: info(three_d), transform: Default::default() };
    let flat = |three_d| require_flat(&placed(three_d), "target").map_err(|error| error.0);
    assert_eq!(flat(false), Ok(()));
    assert_eq!(flat(true), Err(NOT_FLAT.to_string()));
}

#[test]
fn apply_refuses_a_tracked_layer_that_does_not_map_to_the_comp_by_one_offset() {
    let mut scaled = scene();
    transform_value(&mut scaled, LAYER, "scale", [50.0, 50.0, 100.0].into());
    let mut animated = scene();
    let keyed = FakeProp { value: Some([90.0, 55.0, 0.0].into()), keys: vec![Key::default()], ..FakeProp::default() };
    animated.set_prop(LayerId(LAYER), PropPath::from("transform/position"), keyed).unwrap();
    let driven = [("prop", "transform/position"), ("text", "time")].map(|(name, text)| (name.into(), DocValue::Text(text.into())));
    let expression = DocOp::Create { kind: motion::EXPRESSION.into(), parent: NodeRef(LAYER).into(), index: None, props: driven.to_vec() };
    for source in [scaled, animated, edited(scene(), expression)] {
        let (plugin, _, texts) = apply_with(source.clone());
        assert_eq!(plugin.doc(), source);
        assert!(texts.iter().any(|text| text == NOT_MAPPABLE), "{texts:?}");
    }
}

#[test]
fn track_samples_the_comp_frame_grid_and_reads_the_box_of_its_own_effect_by_id() {
    let plugin = TestPlugin::of(super::plugin);
    let own = format!("{}.{}", plugin.plugin().manifest().id, plugin.plugin().contributions().effects[0].id);
    let mut doc = scene();
    doc.comp.work_area = [0.06, 0.24];
    for (effect, min, max) in [("other.blur", [1.0, 1.0], [5.0, 5.0]), (own.as_str(), [50.3, 39.7], [74.3, 63.7])] {
        let (_, path) = doc.add_effect(LayerId(LAYER), effect).unwrap();
        for (param, value) in [("min", MotionValue::from(min)), ("max", max.into()), ("search", 6.0.into())] {
            let value = FakeProp { value: Some(value), ..FakeProp::default() };
            doc.set_prop(LayerId(LAYER), path.join(&PropPath::from(param)), value).unwrap();
        }
    }
    plugin.set_doc(doc);
    plugin.frames(square);
    let mut panel = plugin.panel("tracker").unwrap();
    panel.app_event(AppEvent::Selection { layers: vec![NodeRef(LAYER)], properties: vec![], keyframes: 0 }).unwrap();
    panel.click("Track").unwrap();
    let track: Track = serde_json::from_value(plugin.wait(1).unwrap()).unwrap();
    assert_eq!((track.start, track.points.len()), (0.1, 2));
    assert_eq!(track.points[0], [62.0, 52.0]);
    assert!(matches!(box_read(NodeRef(1), track.start), DocRead::Get { at: Some(Time::Seconds(at)), .. } if at == track.start));
    assert!(plugin.commands().is_empty(), "{:?}", plugin.commands());
}

#[test]
fn tracking_a_layer_without_the_effect_asks_for_it() {
    let plugin = TestPlugin::of(super::plugin);
    plugin.set_doc(scene());
    let mut panel = plugin.panel("tracker").unwrap();
    panel.app_event(AppEvent::Selection { layers: vec![NodeRef(LAYER)], properties: vec![], keyframes: 0 }).unwrap();
    panel.click("Track").unwrap();
    assert!(panel.texts().contains(&"add Track and Stabilise to the layer first".to_string()), "{:?}", panel.texts());
}
