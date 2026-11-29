use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};

use craft_plugin_host::testing::{Pattern, Render, TestPlugin, check_frame};
use effectcraft_engine::render::{RenderOpts, Renderer};
use effectcraft_engine::time::Tick;
use serde_json::{Value, json};

use crate::{App, app};

const INSTALLED: &str = "plasma-beam";
const CURVES: &str = r#"{"channels":[[[0,0],[0.3,0.2],[0.7,0.8],[1,1]],[[0,0.1],[1,1]],[[0,0],[1,1]],[[0,0],[1,0.8]],[[0,0],[1,1]]]}"#;

fn plugins_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins")
}

fn reference_plugins() -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(plugins_dir())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|dir| dir.join("plugin.json").is_file())
        .map(|dir| dir.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().map(Result::unwrap) {
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

struct Built {
    _dir: tempfile::TempDir,
    folder: PathBuf,
    id: String,
}

fn built(name: &str) -> Built {
    let source = plugins_dir().join(name);
    let manifest: Value = serde_json::from_slice(&std::fs::read(source.join("plugin.json")).unwrap()).unwrap();
    let id = manifest["id"].as_str().unwrap().to_string();
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join(&id);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::copy(source.join("plugin.json"), folder.join("plugin.json")).unwrap();
    let wasm = crate::build_plugin::wasm(&source, name);
    std::fs::copy(wasm, folder.join(manifest["entry"]["wasm"].as_str().unwrap())).unwrap();
    if source.join("assets").is_dir() {
        copy_tree(&source.join("assets"), &folder.join("assets"));
    }
    Built { _dir: dir, folder, id }
}

fn package(folder: &Path, file: &Path) {
    let mut writer = zip::ZipWriter::new(std::fs::File::create(file).unwrap());
    let mut pending = vec![folder.to_path_buf()];
    while let Some(next) = pending.pop() {
        for path in std::fs::read_dir(next).unwrap().map(|entry| entry.unwrap().path()) {
            if path.is_dir() {
                pending.push(path);
            } else {
                let name = path.strip_prefix(folder).unwrap().to_string_lossy().replace('\\', "/");
                writer.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
                writer.write_all(&std::fs::read(&path).unwrap()).unwrap();
            }
        }
    }
    writer.finish().unwrap();
}

fn run(app: &mut App, command: &str, params: Value) -> Value {
    app.session.execute(command, params.clone()).unwrap_or_else(|error| panic!("{command} {params}: {error}"))
}

fn load(app: &mut App, name: &str) -> Built {
    let plugin = built(name);
    run(app, "plugin.load", json!({"path": plugin.folder}));
    plugin
}

fn frame(app: &App, seconds: f64) -> effectcraft_engine::raster::Image {
    let session = &app.session;
    let comp = session.active_comp_id().expect("an active comp");
    let mut renderer = Renderer::new(&session.project, session.footage.as_ref(), RenderOpts::default());
    renderer.effects = &session.effects;
    renderer.expr = session.expr.as_deref();
    renderer.comp_frame(comp, Tick::from_seconds_f64(seconds))
}

#[test]
fn every_reference_plugin_installs_or_loads_runs_and_draws() {
    let mut app = crate::app("test.reference", &[]);
    let names = reference_plugins();
    assert!(names.iter().any(|name| name == INSTALLED), "{names:?}");
    let mut loaded = Vec::new();
    for name in &names {
        if name != INSTALLED {
            loaded.push(load(&mut app, name));
            continue;
        }
        let plugin = built(name);
        let file = plugin.folder.with_extension("craftplugin");
        package(&plugin.folder, &file);
        let installed = run(&mut app, "plugin.install", json!({"path": file}));
        let approval = json!({"id": installed["id"], "digest": installed["digest"], "installation": installed["installation"]});
        run(&mut app, "plugin.approve", approval);
        loaded.push(plugin);
    }
    let listed = run(&mut app, "plugin.list", json!({}));
    for plugin in &loaded {
        let found = listed.as_array().unwrap().iter().find(|entry| entry["id"] == plugin.id.as_str()).expect(&plugin.id);
        assert_eq!(found["state"], "running", "{}: {}", plugin.id, found["error"]);
    }

    let comp = json!({"name": "E2E", "width": 960, "height": 540, "duration": 2});
    for (effect, command, layer) in [
        ("org.craftkit.plasma-beam.beam", "layer.newSolid", json!({"name": "Dark", "color": "#05060a"})),
        ("org.craftkit.lumen-glow.glow", "layer.newText", json!({"text": "GLOW", "size": 160})),
    ] {
        run(&mut app, "comp.new", comp.clone());
        run(&mut app, command, layer);
        let plain = frame(&app, 0.5);
        run(&mut app, "effect.apply", json!({"effect": effect}));
        assert!(frame(&app, 0.5).data != plain.data, "{effect} left the frame as it was");
    }
}

#[test]
fn the_curves_effect_maps_a_solid_through_its_curves() {
    let mut app = app("test.reference-curves", &[]);
    let _curves = load(&mut app, "curves");
    let line = json!([[0.0, 0.0], [1.0, 1.0]]);
    let s_curve = json!([[0.0, 0.0], [0.3, 0.2], [0.7, 0.8], [1.0, 1.0]]);
    let half = json!([[0.0, 0.0], [1.0, 0.5]]);
    let master = json!([s_curve, line, line, line, line]);
    let red = json!([line, half, line, line, line]);
    for (grey, curves, wanted) in [(64u8, &master, [39, 39, 39]), (192, &master, [217, 217, 217]), (200, &red, [100, 200, 200])] {
        run(&mut app, "comp.new", json!({"name": "T", "width": 64, "height": 64, "duration": 1}));
        run(&mut app, "layer.newSolid", json!({"name": "S", "color": format!("#{grey:02x}{grey:02x}{grey:02x}")}));
        let centre = |app: &App| {
            let image = frame(app, 0.0);
            let pixel = image.data[(image.height / 2 * image.width + image.width / 2) as usize];
            [0, 1, 2].map(|channel| (pixel[channel] * 255.0).round() as i32)
        };
        assert_eq!(centre(&app), [i32::from(grey); 3], "the solid before the effect");
        run(&mut app, "effect.apply", json!({"effect": "org.craftkit.curves.curves"}));
        run(&mut app, "prop.set", json!({"path": "effects/#1/curves", "value": json!({"channels": curves}).to_string()}));
        let found = centre(&app);
        assert!(found.iter().zip(wanted).all(|(found, wanted)| (found - wanted).abs() <= 1), "grey {grey}: {found:?}, not {wanted:?}");
    }
}

type Stored = (&'static str, &'static str, for<'a> fn(&'a TestPlugin) -> Render<'a>);

const STORED_FRAMES: [Stored; 19] = [
    ("cookbook", "tint", |p| p.render("tint").set("amount", 100.0)),
    ("cookbook", "blur-checker", |p| p.render("blur").on(Pattern::Checker).size(160, 90).set("radius", 6.0)),
    ("cookbook", "glow", |p| p.render("glow").set("radius", 24.0)),
    ("cookbook", "edges", |p| p.render("edges").set("width", 3.0)),
    ("curves", "s-curve-red-lift", |p| p.render("curves").set("curves", CURVES)),
    ("ember", "fountain", |p| p.render("ember").time(1.0).set("Physics/turbulence", 300.0)),
    ("ember", "sparks", |p| {
        let render = p.render("ember").time(0.8).set("Emitter/type", "box").set("Emitter/emission", "burst");
        render.set("Emitter/rate", 4000.0).set("Particle/shape", "spark")
    }),
    ("forge-3d", "layer-only", |p| p.render("forge")),
    ("generate", "ramp-linear", |p| p.render("ramp").size(160, 90)),
    ("generate", "ramp-radial", |p| p.render("ramp").size(160, 90).set("shape", "radial")),
    ("generate", "field", |p| p.render("field").size(160, 90).set("scale", 24.0)),
    ("generate", "dots", |p| p.render("dots").size(160, 90).set("columns", 3.0).set("rows", 2.0).set("spacing", 40.0).set("radius", 12.0)),
    ("halo", "sun", |p| p.render("flare").set("look", "sun")),
    ("halo", "anamorphic", |p| p.render("flare").set("look", "anamorphic-blue").set("light", [200.0, 60.0]).set("Streak/size", 150.0)),
    ("plasma-beam", "default", |p| p.render("beam").set("preset", "default")),
    ("plasma-beam", "electric-distorted", |p| p.render("beam").time(1.25).set("preset", "electric").set("Distortion/amount", 250.0)),
    ("retro", "crt-default", |p| p.render("crt").set("Screen/curvature", 0.1).set("Signal/noise", 0.0)),
    ("retro", "crt-slot-wide-glow", |p| p.render("crt").set("Mask/mask", "slot-mask").set("Phosphor Glow/glow_radius", 45.0).set("Signal/noise", 0.0)),
    ("retro", "neon", |p| p.render("neon").set("Bloom/intensity", 3.0)),
];

#[test]
fn every_stored_frame_matches_a_render_of_the_sandboxed_build() {
    let kept: BTreeSet<(String, String)> = reference_plugins()
        .into_iter()
        .flat_map(|plugin| {
            let frames = std::fs::read_dir(plugins_dir().join(&plugin).join("tests/frames")).into_iter().flatten();
            let pictures = frames.map(|entry| entry.unwrap().path()).filter(|path| path.extension().is_some_and(|kind| kind == "png"));
            pictures.map(move |path| (plugin.clone(), path.file_stem().unwrap().to_string_lossy().into_owned()))
        })
        .collect();
    let listed: BTreeSet<(String, String)> = STORED_FRAMES.iter().map(|(plugin, name, _)| (plugin.to_string(), name.to_string())).collect();
    assert_eq!(kept, listed, "every stored frame is listed here, and every listed frame is stored");

    let mut running: Option<(&str, Built, TestPlugin)> = None;
    for (plugin, name, render) in STORED_FRAMES {
        if running.as_ref().is_none_or(|(held, ..)| *held != plugin) {
            let folder = built(plugin);
            let bundle = craft_plugin_host::Bundle::open(&folder.folder).unwrap();
            let loaded = TestPlugin::load(&bundle).unwrap();
            running = Some((plugin, folder, loaded));
        }
        let (_, _, loaded) = running.as_ref().unwrap();
        check_frame(&plugins_dir().join(plugin), name, &render(loaded)).unwrap_or_else(|error| panic!("{plugin} {name}: {error}"));
    }
}

type Step = (&'static str, Value);

fn steps(app: &mut App, list: impl IntoIterator<Item = Step>) -> Result<Vec<Value>, String> {
    list.into_iter().map(|(command, params)| app.session.execute(command, params).map_err(|error| error.to_string())).collect()
}

fn glide(list: impl IntoIterator<Item = Step>) -> Result<Vec<Value>, String> {
    let mut app = app("test.reference-glide", &[]);
    run(&mut app, "comp.new", json!({"name": "T", "width": 640, "height": 360, "duration": 6}));
    run(&mut app, "layer.newSolid", json!({"name": "S"}));
    let _glide = load(&mut app, "glide");
    steps(&mut app, list)
}

const DEFAULT: [f64; 4] = [0.42, 0.0, 0.58, 1.0];
const EASY: [f64; 4] = [1.0 / 3.0, 0.0, 2.0 / 3.0, 1.0];
const EASE_IN: [f64; 4] = [0.42, 0.0, 1.0, 1.0];
const LINEAR: [f64; 4] = [1.0 / 6.0, 1.0 / 6.0, 5.0 / 6.0, 5.0 / 6.0];
const SAMPLES: usize = 16;

fn ease([x1, y1, x2, y2]: [f64; 4], t: f64) -> f64 {
    let at = |p1: f64, p2: f64, u: f64| 3.0 * (1.0 - u) * (1.0 - u) * u * p1 + 3.0 * (1.0 - u) * u * u * p2 + u * u * u;
    let (mut low, mut high) = (0.0, 1.0);
    for _ in 0..100 {
        let middle = (low + high) / 2.0;
        if at(x1, x2, middle) < t {
            low = middle;
        } else {
            high = middle;
        }
    }
    at(y1, y2, (low + high) / 2.0)
}

fn key(path: &str, time: f64, value: Value) -> Step {
    ("prop.addKey", json!({"path": path, "time": time, "value": value}))
}

fn select(path: &str, times: &[f64]) -> Step {
    let keys: Vec<Value> = times.iter().map(|time| json!({"layer": "S", "prop": path, "time": time})).collect();
    ("keys.select", json!({"keys": keys}))
}

fn apply(command: &str) -> Step {
    ("plugin.run", json!({"plugin": "org.craftkit.glide", "command": command}))
}

fn info() -> Step {
    ("keys.info", json!({}))
}

fn times(from: f64, to: f64, count: usize) -> Vec<f64> {
    (0..=count).map(|k| from + (to - from) * k as f64 / count as f64).collect()
}

fn samples(path: &str, from: f64, to: f64, count: usize) -> Vec<Step> {
    times(from, to, count).into_iter().map(|time| ("prop.get", json!({"path": path, "time": time}))).collect()
}

fn values(results: &[Value]) -> Vec<Value> {
    results.iter().map(|result| result["value"].clone()).collect()
}

fn number(value: &Value) -> f64 {
    value.as_f64().unwrap_or_else(|| panic!("{value} is not a number"))
}

fn point(value: &Value) -> [f64; 2] {
    [number(&value[0]), number(&value[1])]
}

fn key_times(info: &Value, path: &str) -> Vec<f64> {
    let mut found: Vec<f64> = info.as_array().unwrap().iter().filter(|key| key["path"] == path).map(|key| number(&key["compTime"])).collect();
    found.sort_by(f64::total_cmp);
    found
}

fn worst(errors: impl IntoIterator<Item = f64>) -> f64 {
    errors.into_iter().reduce(f64::max).unwrap_or(f64::INFINITY)
}

fn progress_error(found: &[f64], [from, to]: [f64; 2], sampled: &[f64], [start, end]: [f64; 2], curve: [f64; 4]) -> f64 {
    worst(found.iter().zip(sampled).map(|(value, t)| ((value - from) / (to - from) - ease(curve, (t - start) / (end - start))).abs()))
}

#[test]
fn glide_eases_one_and_two_dimensions_along_its_curves_as_one_undo_step() {
    let rotation = "transform/rotation";
    for (command, curve, tolerance) in [("apply", DEFAULT, 1e-6), ("easy-ease", EASY, 1e-6), ("linear", LINEAR, 1e-9), ("ease-in", EASE_IN, 1e-3)] {
        let mut list = vec![key(rotation, 0.0, json!(0)), key(rotation, 2.0, json!(90)), select(rotation, &[0.0, 2.002]), apply(command), info()];
        list.extend(samples(rotation, 0.0, 2.002, SAMPLES));
        let r = glide(list).unwrap();
        let keys = key_times(&r[4], rotation);
        let found: Vec<f64> = values(&r[5..]).iter().map(number).collect();
        let error = progress_error(&found, [0.0, 90.0], &times(0.0, 2.002, SAMPLES), [keys[0], keys[1]], curve);
        assert!(error < tolerance, "{command}: progress error {error:e}");
        assert!(r[4][0]["out"] == "bezier" && r[4][1]["in"] == "bezier", "{command}: {}", r[4]);
    }

    let opacity = "transform/opacity";
    let r = glide([
        key(opacity, 0.0, json!(10)),
        key(opacity, 1.5, json!(80)),
        select(opacity, &[0.0, 1.5015]),
        info(),
        apply("apply"),
        info(),
        ("edit.undo", json!({})),
        info(),
    ])
    .unwrap();
    assert_ne!(r[5], r[3], "the eases changed");
    assert_eq!((&r[7], &r[6]), (&r[3], &json!({"undone": "Glide: Apply Curve"})));

    let scale = "transform/scale";
    let mut list = vec![key(scale, 0.0, json!([100, 50])), key(scale, 3.0, json!([160, 250])), select(scale, &[0.0, 3.003]), apply("easy-ease"), info()];
    list.extend(samples(scale, 0.0, 3.003, SAMPLES));
    let r = glide(list).unwrap();
    let keys = key_times(&r[4], scale);
    for (axis, ends) in [(0, [100.0, 160.0]), (1, [50.0, 250.0])] {
        let found: Vec<f64> = values(&r[5..]).iter().map(|value| point(value)[axis]).collect();
        let error = progress_error(&found, ends, &times(0.0, 3.003, SAMPLES), [keys[0], keys[1]], EASY);
        assert!(error < 1e-6, "scale axis {axis}: progress error {error:e}");
    }
}

#[test]
fn glide_eases_spatial_position_along_straight_and_curved_paths() {
    let position = "transform/position";
    let mut list = vec![key(position, 0.0, json!([100, 100])), key(position, 2.0, json!([500, 300])), select(position, &[0.0, 2.002]), apply("apply"), info()];
    list.extend(samples(position, 0.0, 2.002, SAMPLES));
    let r = glide(list).unwrap();
    let keys = key_times(&r[4], position);
    let distance = |a: [f64; 2], b: [f64; 2]| (a[0] - b[0]).hypot(a[1] - b[1]);
    let chord = distance([100.0, 100.0], [500.0, 300.0]);
    let found: Vec<f64> = values(&r[5..]).iter().map(|value| distance(point(value), [100.0, 100.0])).collect();
    let error = progress_error(&found, [0.0, chord], &times(0.0, 2.002, SAMPLES), [keys[0], keys[1]], DEFAULT);
    assert!(error < 1e-6, "straight path: progress error {error:e}");

    let fine = 512;
    let mut list = vec![
        key(position, 0.0, json!([100, 100])),
        key(position, 1.0, json!([300, 260])),
        key(position, 2.0, json!([520, 120])),
        select(position, &[0.0, 1.001, 2.002]),
        info(),
        apply("apply"),
        info(),
    ];
    list.extend(samples(position, 0.0, 1.001, fine));
    list.extend(samples(position, 1.001, 2.002, fine));
    list.extend([("edit.undo", json!({})), info()]);
    let r = glide(list).unwrap();
    let (before, applied) = (&r[4], &r[6]);
    let keys = key_times(applied, position);
    for (found, keys, [from, to]) in [(&r[7..8 + fine], &keys[0..2], [0.0, 1.001]), (&r[8 + fine..9 + 2 * fine], &keys[1..3], [1.001, 2.002])] {
        let path: Vec<[f64; 2]> = values(found).iter().map(point).collect();
        let mut travelled = vec![0.0];
        for pair in path.windows(2) {
            travelled.push(travelled[travelled.len() - 1] + distance(pair[0], pair[1]));
        }
        let length = travelled[travelled.len() - 1];
        let error = worst((0..=fine).step_by(32).map(|k| {
            let t = from + (to - from) * k as f64 / fine as f64;
            (travelled[k] / length - ease(DEFAULT, (t - keys[0]) / (keys[1] - keys[0]))).abs()
        }));
        assert!(error < 1e-4, "curved path from {from}: progress error {error:e}");
    }
    assert_eq!((&applied[1]["in"], &applied[1]["out"]), (&json!("bezier"), &json!("bezier")), "the middle key");
    assert_eq!((&r[10 + 2 * fine], &r[9 + 2 * fine]), (before, &json!({"undone": "Glide: Apply Curve"})));
}

#[test]
fn glide_leaves_the_neighbours_of_a_selection_alone_and_eases_each_side_of_a_continuous_key() {
    let rotation = "transform/rotation";
    let three = [key(rotation, 0.0, json!(0)), key(rotation, 1.0, json!(40)), key(rotation, 2.0, json!(100))];
    let outer = || [samples(rotation, 0.0, 1.001, SAMPLES), samples(rotation, 2.002, 3.003, SAMPLES)].concat();
    let mut list = three.to_vec();
    list.extend([key(rotation, 3.0, json!(110)), ("keys.selectAll", json!({})), ("keys.interpolation", json!({"interpolation": "autoBezier"}))]);
    list.extend(outer());
    list.extend([select(rotation, &[1.001, 2.002]), apply("apply")]);
    list.extend(outer());
    list.push(info());
    let r = glide(list).unwrap();
    let width = 2 * (SAMPLES + 1);
    let before = values(&r[6..6 + width]);
    let after = values(&r[8 + width..8 + 2 * width]);
    let drift = worst(before.iter().zip(&after).map(|(a, b)| (number(a) - number(b)).abs()));
    assert!(drift < 1e-9, "the neighbours drifted by {drift:e}");
    let selected = &r[8 + 2 * width];
    assert_eq!(selected.as_array().map(Vec::len), Some(2), "{selected}");
    assert_eq!(selected[0]["out"], "bezier");
    assert!((number(&selected[0]["outEase"][0]["influence"]) - 42.0).abs() < 1e-9, "{selected}");

    let mut list = three.to_vec();
    list.extend([("keys.selectAll", json!({})), ("keys.interpolation", json!({"interpolation": "continuousBezier"})), apply("apply"), info()]);
    list.extend(samples(rotation, 0.0, 1.001, SAMPLES));
    list.extend(samples(rotation, 1.001, 2.002, SAMPLES));
    let r = glide(list).unwrap();
    let keys = key_times(&r[6], rotation);
    let first: Vec<f64> = values(&r[7..8 + SAMPLES]).iter().map(number).collect();
    let second: Vec<f64> = values(&r[8 + SAMPLES..9 + 2 * SAMPLES]).iter().map(number).collect();
    let errors = [
        progress_error(&first, [0.0, 40.0], &times(0.0, 1.001, SAMPLES), [keys[0], keys[1]], DEFAULT),
        progress_error(&second, [40.0, 100.0], &times(1.001, 2.002, SAMPLES), [keys[1], keys[2]], DEFAULT),
    ];
    assert!(worst(errors) < 1e-6, "continuous keys: {errors:?}");
}

#[test]
fn glide_says_what_to_select_when_the_selection_cannot_be_eased() {
    let rotation = "transform/rotation";
    let two = [key(rotation, 0.0, json!(0)), key(rotation, 2.0, json!(90))];
    let one = glide(two.iter().cloned().chain([select(rotation, &[0.0]), apply("apply")])).unwrap_err();
    assert!(one.contains("select two or more neighbouring keyframes"), "{one}");
    let middle = [key(rotation, 1.0, json!(30)), select(rotation, &[0.0, 2.002]), apply("apply")];
    let apart = glide(two.iter().cloned().chain(middle)).unwrap_err();
    assert!(apart.contains("not neighbours"), "{apart}");
    let none = glide([apply("easy-ease")]).unwrap_err();
    assert!(none.contains("Select two or more neighbouring keyframes"), "{none}");
}

const PULSE: &str = "org.craftkit.pulse";
const PULSE_SECONDS: u32 = 60;
const PULSE_FRAMES: usize = 1800;

fn beat() -> (App, Built) {
    let mut app = app("test.reference-pulse", &[]);
    run(&mut app, "comp.new", json!({"name": "T", "width": 320, "height": 180, "duration": PULSE_SECONDS, "frameRate": 30}));
    run(&mut app, "layer.newSolid", json!({"name": "Beat"}));
    run(&mut app, "effect.apply", json!({"layers": ["Beat"], "effect": "ec.audio.tone"}));
    run(&mut app, "layer.setSwitch", json!({"layers": ["Beat"], "switch": "audio", "value": true}));
    for (frequency, value) in [(1, 100), (2, 0), (3, 0), (4, 0), (5, 0)] {
        run(&mut app, "prop.set", json!({"layer": "Beat", "path": format!("effects/#1/frequency{frequency}"), "value": value}));
    }
    for (time, level) in [(0, 0), (PULSE_SECONDS, 100)] {
        run(&mut app, "prop.addKey", json!({"layer": "Beat", "path": "effects/#1/level", "time": time, "value": level}));
    }
    let pulse = load(&mut app, "pulse");
    (app, pulse)
}

fn analyse(app: &mut App, write: bool) -> Value {
    let comp = run(app, "comp.info", json!({}))["id"].clone();
    let args = json!({"comp": comp, "layer": "Beat", "low": 60, "high": 250, "fps": 30, "duration": PULSE_SECONDS, "write": write});
    run(app, "plugin.startTask", json!({"plugin": PULSE, "task": "analyse", "args": args}))
}

fn finished(app: &mut App, task: &Value) -> Value {
    let tasks = run(app, "plugin.tasks", json!({"wait": true, "timeout": 300}));
    let found = tasks.as_array().unwrap().iter().rev().find(|entry| entry["plugin"] == PULSE && entry["id"] == *task);
    found.unwrap_or_else(|| panic!("no task {task} in {tasks}")).clone()
}

#[test]
fn pulse_writes_the_band_energy_as_one_undoable_keyframe_per_frame_and_can_be_cancelled() {
    let (mut app, _pulse) = beat();
    let task = analyse(&mut app, false);
    let read = finished(&mut app, &task);
    assert_eq!(read["status"], "done", "{}", read["error"]);
    assert_eq!(read["result"]["values"].as_array().map(Vec::len), Some(PULSE_FRAMES));

    let target = "Pulse 60-250 Hz";
    let task = analyse(&mut app, true);
    let wrote = finished(&mut app, &task);
    assert_eq!((&wrote["status"], &wrote["result"]["keys"]), (&json!("done"), &json!(PULSE_FRAMES)), "{}", wrote["error"]);
    let slider = |app: &mut App, time: u32| number(&run(app, "prop.get", json!({"layer": target, "path": "effects/#1/slider", "time": time}))["value"]);
    for time in [15, 30, 45] {
        let expected = f64::from(time) / f64::from(PULSE_SECONDS) * 100.0;
        let found = slider(&mut app, time);
        assert!((found - expected).abs() < 3.0, "at {time} s the slider is {found}, the tone's level is {expected}");
    }
    assert_eq!(run(&mut app, "edit.undo", json!({})), json!({"undone": target}));
    let gone = app.session.execute("prop.get", json!({"layer": target, "path": "effects/#1/slider", "time": 30}));
    assert!(gone.is_err(), "one undo removes the layer Pulse made and every keyframe on it: {gone:?}");

    let task = analyse(&mut app, false);
    run(&mut app, "plugin.cancelTask", json!({"plugin": PULSE, "id": task}));
    assert_eq!(finished(&mut app, &task)["status"], "cancelled");
}
