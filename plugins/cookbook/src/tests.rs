use craft_plugin::doc::{DocValue as MotionValue, PropPath};
use craft_plugin::doc_core::{NodeRef, OpKind, PropType, motion};
use craft_plugin::prelude::*;
use craft_plugin::{AppEvent, Shape, ToolEventKind};
use craft_plugin_host::assert_frame;
use craft_plugin_host::testing::{FakeDoc, Pattern, TestPlugin, json, pointer};

pub struct Smear;

impl Effect for Smear {
    fn spec(&self) -> EffectSpec {
        EffectSpec::new("smear", "Smear", "Cookbook")
    }

    fn layout(&self, _cx: &Cx) -> Layout {
        Layout::pointwise()
    }

    fn render(&self, _cx: &Cx, frame: &mut Frame) -> Result<()> {
        let (left, input) = (frame.origin[0], frame.input);
        for (y, row) in frame.rows_mut() {
            for (x, pixel) in row.iter_mut().enumerate() {
                *pixel = input.at((left + x) as isize, y as isize - 3);
            }
        }
        Ok(())
    }
}

pub struct Crash;

impl Effect for Crash {
    fn spec(&self) -> EffectSpec {
        EffectSpec::new("crash", "Crash", "Cookbook")
    }

    fn render(&self, _cx: &Cx, frame: &mut Frame) -> Result<()> {
        let past_the_end = frame.pixels.len();
        frame.pixels[past_the_end] = [1.0; 4];
        Ok(())
    }
}

#[test]
fn a_panic_reaches_the_test_and_the_log_with_its_file_and_line() {
    let plugin = TestPlugin::of(crate::plugin);
    let error = plugin.render("crash").size(4, 2).run().unwrap_err();
    assert_eq!(error, "the plugin panicked at src/tests.rs:39:9: index out of bounds: the len is 8 but the index is 8");
    assert!(plugin.logs().contains(&format!("render of effect `crash` failed: {error}")), "{:?}", plugin.logs());
}

#[test]
fn tint_matches_its_stored_frame() {
    let plugin = TestPlugin::of(crate::plugin);
    assert_frame!(plugin.render("tint").set("amount", 100.0), "tint");
}

#[test]
fn tint_offers_a_cold_preset() {
    let plugin = TestPlugin::of(crate::plugin);
    let spec = plugin.plugin().contributions().effects.iter().find(|spec| spec.id == "tint").unwrap().clone();
    assert_eq!(spec.presets[0].name, "Cold");
}

#[test]
fn a_test_renders_on_a_chosen_image_and_compares_with_a_stored_frame() {
    let plugin = TestPlugin::of(crate::plugin);
    let render = plugin.render("blur").on(Pattern::Checker).size(160, 90).set("radius", 6.0);
    assert_frame!(render, "blur-checker");
}

#[test]
fn blur_turns_the_edge_between_two_checker_cells_grey() {
    let plugin = TestPlugin::of(crate::plugin);
    let blurred = plugin.render("blur").on(Pattern::Checker).size(160, 90).set("radius", 6.0).run().unwrap();
    let edge = blurred.at(11, 5)[0];
    assert!((0.3..0.7).contains(&edge), "{edge}");
}

#[test]
fn glow_pads_the_layer_by_its_radius() {
    let plugin = TestPlugin::of(crate::plugin);
    let glow = plugin.render("glow").set("radius", 24.0).run().unwrap();
    assert_eq!([glow.width, glow.height], [320 + 48, 180 + 48]);
    assert_frame!(plugin.render("glow").set("radius", 24.0), "glow");
}

#[test]
fn posterize_runs_its_cpu_pass_and_its_plan_passes_the_app_check() {
    let plugin = TestPlugin::of(crate::plugin);
    let render = plugin.render("posterize").on(Pattern::Gradient).set("levels", 2.0);
    let poster = render.run().unwrap();
    assert_eq!(poster.at(10, 10), [0.0, 0.0, 1.0, 1.0]);
    assert_eq!(render.layout().unwrap().gpu.unwrap().validate([320, 180]), Ok(()));
}

#[test]
fn matte_darkens_where_the_matte_layer_is_dark() {
    let plugin = TestPlugin::of(crate::plugin);
    let white = Pattern::Checker.picture(320, 180);
    let matted = plugin.render("matte").on(Pattern::Shapes).layer("matte", white).run().unwrap();
    assert_eq!(matted.at(0, 0), [0.0; 4]);
    let untouched = plugin.render("matte").on(Pattern::Shapes).run().unwrap();
    assert_eq!(untouched, plugin.render("matte").on(Pattern::Shapes).source());
}

#[test]
fn edges_reads_its_neighbours_within_the_reach_it_declares() {
    let plugin = TestPlugin::of(crate::plugin);
    assert_frame!(plugin.render("edges").set("width", 3.0), "edges");
}

#[test]
fn an_effect_that_reads_rows_it_did_not_declare_is_caught_by_the_test_render() {
    let plugin = TestPlugin::of(crate::plugin);
    let error = plugin.render("smear").run().unwrap_err();
    assert!(error.starts_with("effect `smear` declares that each row reads rows at most 0 away, but rendering in bands changed pixel"), "{error}");
}

#[test]
fn gamma_remembers_its_table_between_frames() {
    let plugin = TestPlugin::of(crate::plugin);
    let first = plugin.render("gamma").set("gamma", 2.0).run().unwrap();
    assert!(plugin.plugin().cached("1/table/2").is_some());
    assert_eq!(plugin.render("gamma").set("gamma", 2.0).run().unwrap(), first);
}

#[test]
fn spotlight_draws_a_point_handle_and_a_radius_handle() {
    let plugin = TestPlugin::of(crate::plugin);
    let overlay = plugin.render("spotlight").set("centre", [100.0, 50.0]).set("radius", 30.0).overlay().unwrap();
    let handles: Vec<[f64; 2]> = overlay.handles.iter().map(|handle| handle.at).collect();
    assert_eq!(handles, [[100.0, 50.0], [130.0, 50.0]]);
}

fn doc_taking_pins() -> FakeDoc {
    let mut doc = FakeDoc::new();
    let layer = doc.schema.kinds.iter_mut().find(|kind| kind.name == motion::LAYER).unwrap();
    let transform = layer.props.iter_mut().find(|prop| prop.name == "transform").unwrap();
    if let PropType::Struct(fields) = &mut transform.ty {
        for field in fields.iter_mut().filter(|field| field.name == "position") {
            field.ty = PropType::Point(3);
        }
    }
    doc
}

fn named(doc: &FakeDoc) -> Vec<String> {
    doc.layers().into_iter().map(|layer| layer.name).collect()
}

#[test]
fn the_rig_button_adds_two_nulls_in_one_undo_step_and_logs_where() {
    let plugin = TestPlugin::of(crate::plugin);
    plugin.panel("rig").unwrap().click("Add Rig").unwrap();
    assert_eq!(plugin.doc().undo_steps(), ["Add Rig"]);
    assert_eq!(named(&plugin.doc()), ["Rig Root", "Rig Aim"]);
    assert_eq!(plugin.logs(), ["src/nulls.rs:19: added a rig of two nulls"]);
    plugin.command("add-rig").unwrap();
    assert_eq!(plugin.doc().layers().len(), 4);
}

#[test]
fn follow_shows_the_selection_and_the_time() {
    let plugin = TestPlugin::of(crate::plugin);
    let mut panel = plugin.panel("follow").unwrap();
    panel.app_event(AppEvent::Selection { layers: [1, 2, 3].map(NodeRef).to_vec(), properties: vec![], keyframes: 0 }).unwrap();
    panel.app_event(AppEvent::Time { comp: NodeRef(1), time: 1.5 }).unwrap();
    assert_eq!(panel.texts(), ["3 layers selected at 1.50 s"]);
}

fn at_frame_rate(frame_rate: f64) -> TestPlugin {
    let plugin = TestPlugin::of(crate::plugin);
    let mut doc = FakeDoc::new();
    doc.comp.frame_rate = frame_rate;
    plugin.set_doc(doc);
    plugin
}

#[test]
fn the_measure_task_reports_the_average_brightness() {
    let plugin = at_frame_rate(24.0);
    let brightness = plugin.task("measure", json!({ "frames": 2 })).unwrap()["brightness"].as_f64().unwrap();
    assert!((0.3..0.6).contains(&brightness), "{brightness}");
    let mut meter = plugin.panel("meter").unwrap();
    meter.click("Measure").unwrap();
    meter.timer("progress").unwrap();
    assert!(!meter.texts().contains(&"Measure".to_string()), "{:?}", meter.texts());
}

#[test]
fn the_measure_task_samples_one_frame_per_frame_of_the_comp() {
    assert_eq!(at_frame_rate(0.0).task("measure", json!({ "frames": 3 })).unwrap_err(), "the composition has no frame rate");
    let plugin = at_frame_rate(25.0);
    let comp = NodeRef(plugin.doc().comp.id.0);
    let times = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let asked = times.clone();
    plugin.frames(move |request| {
        assert_eq!(request.scope, Some(comp));
        asked.lock().unwrap().push(request.time);
        Ok(Pattern::Photo.picture(80, 45))
    });
    plugin.task("measure", json!({ "frames": 3 })).unwrap();
    let times = times.lock().unwrap();
    assert_eq!(times.len(), 3);
    assert!(times.windows(2).all(|pair| (pair[1] - pair[0] - 1.0 / 25.0).abs() < 1e-9), "{times:?}");
}

#[test]
fn posterize_reads_the_source_at_the_column_its_output_starts_at() {
    let source: Vec<craft_plugin::Pixel> = (0..4).map(|x| [x as f32 / 4.0, 0.0, 1.0, 1.0]).collect();
    let src = Rows { width: 4, height: 1, first_row: 0, pixels: &source };
    let pass = Pass { kernel: "posterize", f: &[4.0], u: &[], src, aux: None, out_size: [4, 1] };
    let mut right_half = [[0.0; 4]; 2];
    let mut out = Frame::new(2, 1, [2, 0], &mut right_half, Rows { width: 2, height: 0, first_row: 0, pixels: &[] });
    crate::kernel::Posterize.pass(&Cx::new(Default::default()), &pass, &mut out).unwrap();
    assert_eq!(right_half, source[2..]);
}

#[test]
fn the_pin_tool_adds_a_null_where_it_is_clicked_in_one_undo_step_and_rings_the_pointer() {
    let plugin = TestPlugin::of(crate::plugin);
    plugin.set_doc(doc_taking_pins());
    let overlay = plugin.tool("pin", pointer(ToolEventKind::Down, [10.0, 20.0])).unwrap();
    let doc = plugin.doc();
    assert_eq!(doc.undo_steps(), ["Add Pin"]);
    assert_eq!(named(&doc), ["Pin 1"]);
    let position = doc.prop(doc.layers()[0].id, &PropPath::from("transform/position")).and_then(|prop| prop.value.clone());
    assert_eq!(position, Some(MotionValue::List(vec![10.0, 20.0, 0.0])));
    let Shape::Circle { center, radius, .. } = &overlay.marks[1].shape else { panic!("{:?}", overlay.marks) };
    assert_eq!((*center, *radius), ([10.0, 20.0], 8.0));
}

#[test]
fn cookbook_pin_and_rig_are_one_undo_step_each() {
    let plugin = TestPlugin::of(crate::plugin);
    plugin.set_doc(doc_taking_pins());
    plugin.tool("pin", pointer(ToolEventKind::Down, [10.0, 20.0])).unwrap();
    assert_eq!(plugin.doc().undo_steps().len(), 1);
    plugin.command("add-rig").unwrap();
    assert_eq!(plugin.doc().undo_steps().len(), 2);
    assert!(plugin.commands().is_empty(), "{:?}", plugin.commands());

    let refusing_position = FakeDoc::new();
    plugin.set_doc(refusing_position.clone());
    let error = plugin.tool("pin", pointer(ToolEventKind::Down, [1.0, 1.0])).unwrap_err();
    assert!(error.contains("transform/position"), "{error}");
    assert_eq!(plugin.doc(), refusing_position, "the null of a refused pin is not left behind");
    let overlay = plugin.tool("pin", pointer(ToolEventKind::Move, [1.0, 1.0])).unwrap();
    assert_eq!(overlay.marks.len(), 2, "a refused pin is not recorded: {:?}", overlay.marks);

    let mut refusing_layers = FakeDoc::new();
    refusing_layers.schema.kinds.iter_mut().find(|kind| kind.name == motion::LAYER).unwrap().ops.remove(&OpKind::Create);
    plugin.set_doc(refusing_layers.clone());
    assert!(plugin.command("add-rig").is_err());
    assert_eq!(plugin.doc(), refusing_layers);
}

pub struct Reversed;

impl Effect for Reversed {
    fn spec(&self) -> EffectSpec {
        EffectSpec::new("reversed", "Reversed", "Cookbook").param(Param::slider("gain", "Gain", 1.0, 10.0..=1.0))
    }
}

#[test]
fn an_effect_with_a_reversed_range_is_refused_when_it_loads() {
    let error = TestPlugin::in_process(|| Plugin::new().effect(Reversed)).err();
    let expected = "the plugin could not be loaded: effect `reversed`: parameter `gain` has the range 10..=1; give the smaller end first";
    assert_eq!(error.as_deref(), Some(expected));
}

#[test]
fn two_harnesses_in_one_test_each_have_their_own_plugin_and_data_folder() {
    let (first, second) = (TestPlugin::of(crate::plugin), TestPlugin::of(crate::plugin));
    for plugin in [&first, &second] {
        plugin.set_doc(doc_taking_pins());
        plugin.tool("pin", pointer(ToolEventKind::Down, [1.0, 1.0])).unwrap();
    }
    assert_eq!((named(&first.doc()), named(&second.doc())), (vec!["Pin 1".to_string()], vec!["Pin 1".to_string()]));
    assert_ne!(first.data_dir(), second.data_dir());
}

#[test]
fn every_effect_renders_the_same_in_bands_as_whole_at_an_odd_height() {
    let plugin = craft_plugin_host::testing::TestPlugin::of(crate::plugin);
    for effect in plugin.plugin().contributions().effects.iter().map(|spec| spec.id.clone()).filter(|id| !["smear", "crash"].contains(&id.as_str())) {
        assert_eq!(plugin.render(&effect).size(40, 257).run().err(), None, "{effect}");
    }
}
