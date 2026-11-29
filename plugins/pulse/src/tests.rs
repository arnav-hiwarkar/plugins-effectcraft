use std::f64::consts::{PI, TAU};

use craft_plugin::AudioRequest;
use craft_plugin::doc_core::{DocInfo, DocRead, DocValue, NodeRef, PropSpec, PropType, Time, Unit, motion};
use craft_plugin_host::Samples;
use craft_plugin_host::testing::{FakeDoc, TestPlugin, json};

use crate::analyse::{Analysis, Request, audio_request};
use crate::dsp::{WINDOW, band_energy, fft, mono, spectrum, window_at};

const VALUES: [f64; 4] = [0.0, 50.0, 100.0, 25.0];
const FPS: f64 = 10.0;

fn request(comp: u64) -> Request {
    Request { comp: NodeRef(comp), layer: None, low: 60.0, high: 250.0, fps: FPS, duration: VALUES.len() as f64 / FPS, write: true }
}

fn heard(asked: &AudioRequest) -> Result<Samples, String> {
    let rate = f64::from(asked.rate);
    let sample = |at: u32| {
        let seconds = asked.start + f64::from(at) / rate;
        let frame = (seconds * FPS).round();
        let level = VALUES.get(frame as usize).map_or(0.0, |value| value / 100.0);
        let from_centre = ((seconds - frame / FPS) * rate).round();
        (level * (TAU * 6.0 * from_centre / WINDOW as f64).sin()) as f32
    };
    Ok(Samples { channels: 1, rate: asked.rate, samples: (0..(asked.duration * rate).round() as u32).map(sample).collect() })
}

fn with_slider() -> FakeDoc {
    let mut doc = FakeDoc::new();
    let effect = doc.schema.kinds.iter_mut().find(|kind| kind.name == motion::EFFECT).unwrap();
    effect.props.push(PropSpec::new("slider", PropType::Number { unit: Unit::Plain }).animatable());
    doc
}

fn analysed(doc: FakeDoc) -> (TestPlugin, Result<Analysis, String>) {
    let plugin = TestPlugin::of(super::plugin);
    let comp = doc.comp.id.0;
    plugin.set_doc(doc);
    plugin.audio(heard);
    let outcome = plugin.task("analyse", json!(request(comp))).map(|done| serde_json::from_value(done).unwrap());
    (plugin, outcome)
}

#[test]
fn pulse_makes_a_null_effect_and_keys_in_one_undo_step() {
    let (plugin, outcome) = analysed(with_slider());
    let doc = plugin.doc();
    let layers = doc.layers();
    let [null] = layers.as_slice() else { panic!("{layers:?}") };
    assert_eq!((null.kind.as_str(), null.name.as_str()), ("null", "Pulse 60-250 Hz"));
    let analysis = outcome.unwrap();
    assert_eq!((analysis.target, analysis.keys, analysis.values), (Some(NodeRef(null.id.0)), VALUES.len(), VALUES.to_vec()));
    assert_eq!(doc.undo_steps(), ["Pulse 60-250 Hz"]);
    assert!(plugin.commands().is_empty(), "{:?}", plugin.commands());
    let effects = doc.read(&[DocRead::Children { node: NodeRef(null.id.0) }]).unwrap();
    let [DocInfo::Nodes(effects)] = effects.as_slice() else { panic!("{effects:?}") };
    let [slider] = effects.as_slice() else { panic!("{effects:?}") };
    let reads = [DocRead::Get { node: slider.node, props: vec!["effect".into()], at: None }, DocRead::Keys { node: slider.node, prop: "slider".into() }];
    let answers = doc.read(&reads).unwrap();
    let [DocInfo::Values(effect), DocInfo::Keys(keys)] = answers.as_slice() else { panic!("{answers:?}") };
    assert_eq!(effect, &[Some(DocValue::Text("ec.control.slider".into()))]);
    let keys: Vec<(Time, DocValue)> = keys.iter().map(|key| (key.time, key.value.clone())).collect();
    let per_frame = (0..).zip(VALUES).map(|(frame, value)| (Time::Seconds(f64::from(frame) / 10.0), DocValue::Number(value)));
    assert_eq!(keys, per_frame.collect::<Vec<_>>());
}

#[test]
fn a_refused_key_step_leaves_the_document_unchanged() {
    let before = FakeDoc::new();
    let (plugin, outcome) = analysed(before.clone());
    let error = outcome.unwrap_err();
    assert!(error.contains("slider"), "{error}");
    assert_eq!(plugin.doc(), before);
}

#[test]
fn the_audio_is_heard_in_the_comp_the_keys_are_written_to() {
    assert_eq!(audio_request(&request(7), 0.0, 1.0).scope, Some(NodeRef(7)));
}

#[test]
fn analyse_reads_the_open_comp_from_the_document_and_listens_to_it() {
    let plugin = TestPlugin::of(super::plugin);
    plugin.panel("pulse").unwrap().click("Analyse").unwrap();
    assert_eq!(plugin.wait(1), Err("audio is not available here".into()));
    assert!(plugin.commands().is_empty(), "{:?}", plugin.commands());
    assert!(plugin.doc().undo_steps().is_empty());
}

fn tone(freq: f64, rate: f64, n: usize) -> Vec<f32> {
    (0..n).map(|i| (2.0 * PI * freq * i as f64 / rate).sin() as f32).collect()
}

#[test]
fn the_fft_of_an_impulse_is_flat() {
    let mut re = vec![0.0; 8];
    let mut im = vec![0.0; 8];
    re[0] = 1.0;
    fft(&mut re, &mut im);
    assert_eq!(re, vec![1.0; 8]);
    assert!(im.iter().all(|v| v.abs() < 1e-12));
}

#[test]
fn a_tone_peaks_in_the_bin_of_its_frequency_with_its_amplitude() {
    let rate = 48_000.0;
    let bin_hz = rate / WINDOW as f64;
    let freq = 40.0 * bin_hz;
    let found = spectrum(&tone(freq, rate, WINDOW));
    let peak = (0..found.len()).max_by(|a, b| found[*a].total_cmp(&found[*b])).unwrap();
    assert_eq!(peak, 40);
    assert!((found[40] - 1.0).abs() < 1e-6, "{}", found[40]);
}

#[test]
fn band_energy_sees_a_tone_inside_the_band_and_not_outside_it() {
    let rate = 48_000.0;
    let bass = spectrum(&tone(100.0, rate, WINDOW));
    let inside = band_energy(&bass, rate, 60.0, 250.0);
    let outside = band_energy(&bass, rate, 2000.0, 4000.0);
    assert!(inside > 0.9 && outside < 0.01 * inside, "inside {inside} outside {outside}");
}

#[test]
fn windows_past_the_ends_read_silence_and_stereo_becomes_mono() {
    assert_eq!(mono(&[1.0, 0.0, 0.5, 0.5], 2), vec![0.5, 0.5]);
    let w = window_at(&[1.0; 4], 0);
    assert_eq!((w.len(), w[WINDOW / 2 - 1], w[WINDOW / 2], w[WINDOW / 2 + 4]), (WINDOW, 0.0, 1.0, 0.0));
}
