use std::collections::BTreeMap;
use std::path::Path;

use craft_plugin::doc::{LayerId, LayerInfo, LayerKind};
use craft_plugin::doc_core::{CatalogueItem, CatalogueKind, DocInfo, DocRead, DocValue, NodeRef, PropSpec, PropType, Schema, Time, Unit, motion};
use craft_plugin_host::doc_check::check_edit;
use craft_plugin_host::testing::{FakeDoc, TestPlugin};
use serde_json::Value;

use crate::apply::edit;
use crate::panel::thumbnail_key;
use crate::preset::{Amount, FOLDER, Preset};
use crate::thumbnail;

const ID: &str = "org.craftkit.presets";

/// The presets in the pack's folder, in the order the panel lists them.
fn shipped() -> Vec<Preset> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join(FOLDER);
    let mut files: Vec<_> = std::fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().path()).collect();
    files.sort();
    files.iter().map(|file| Preset::parse(&std::fs::read(file).unwrap()).unwrap_or_else(|why| panic!("{}: {why}", file.display()))).collect()
}

fn named(name: &str) -> Preset {
    shipped().into_iter().find(|preset| preset.name == name).unwrap()
}

fn kind_of_value(value: &Amount) -> PropType {
    match value {
        Amount::Flag(_) => PropType::Bool,
        Amount::Number(_) => PropType::Number { unit: Unit::Plain },
        Amount::Text(_) => PropType::Text,
        Amount::Point(point) => PropType::Point(point.len() as u8),
    }
}

/// `schema` with the params of the shipped presets on its effects, as an app's schema table lists them.
fn with_preset_params(mut schema: Schema) -> Schema {
    let mut params = BTreeMap::new();
    for preset in shipped() {
        for (name, value) in &preset.params {
            params.entry(name.clone()).or_insert_with(|| PropSpec::new(name, kind_of_value(value)).writable());
        }
        for (name, keys) in &preset.keys {
            params.insert(name.clone(), PropSpec::new(name, kind_of_value(&keys[0].value)).writable().animatable());
        }
    }
    let effect = schema.kinds.iter_mut().find(|kind| kind.name == motion::EFFECT).unwrap();
    effect.props.extend(params.into_values());
    schema
}

fn item(id: &str) -> CatalogueItem {
    CatalogueItem { id: id.into(), name: id.into(), category: "Test".into(), kind: CatalogueKind::Effect, owner: None }
}

/// A document with two selected layers whose app has the effects `offered`.
fn document(offered: &[&str]) -> (FakeDoc, [LayerId; 2]) {
    let mut doc = FakeDoc::new();
    doc.schema = with_preset_params(doc.schema.clone());
    doc.catalogue = offered.iter().map(|id| item(id)).collect();
    let layers = [doc.add_layer("Title", LayerKind::Text), doc.add_layer("Plate", LayerKind::Null)];
    doc.selection.layers = layers.to_vec();
    (doc, layers)
}

fn clicked(doc: FakeDoc, preset: &str) -> (TestPlugin, Vec<String>) {
    let plugin = TestPlugin::of(super::plugin);
    plugin.set_doc(doc);
    let texts = {
        let mut panel = plugin.panel("presets").unwrap();
        panel.click(preset).unwrap();
        panel.texts()
    };
    (plugin, texts)
}

fn effects(doc: &FakeDoc, layer: LayerId) -> Vec<NodeRef> {
    let answers = doc.read(&[DocRead::Children { node: NodeRef(layer.0) }]).unwrap();
    let [DocInfo::Nodes(children)] = answers.as_slice() else { panic!("{answers:?}") };
    children.iter().filter(|child| child.kind == motion::EFFECT).map(|child| child.node).collect()
}

/// The effect's id and the keys of `param` as (seconds, value).
fn keyed(doc: &FakeDoc, effect: NodeRef, param: &str) -> (Option<DocValue>, Vec<(Time, DocValue)>) {
    let reads = [DocRead::Get { node: effect, props: vec!["effect".into()], at: None }, DocRead::Keys { node: effect, prop: param.into() }];
    let mut answers = doc.read(&reads).unwrap().into_iter();
    let (Some(DocInfo::Values(mut id)), Some(DocInfo::Keys(keys))) = (answers.next(), answers.next()) else { panic!("an effect and its keys") };
    (id.remove(0), keys.into_iter().map(|key| (key.time, key.value)).collect())
}

fn at(keys: &[(f64, f64)]) -> Vec<(Time, DocValue)> {
    keys.iter().map(|(time, value)| (Time::Seconds(*time), DocValue::Number(*value))).collect()
}

#[test]
fn applying_a_preset_with_keys_to_two_layers_is_one_undo_step() {
    let blur = named("Blur In");
    let (doc, layers) = document(&[&blur.effect]);
    let (plugin, texts) = clicked(doc, "Blur In");
    let doc = plugin.doc();
    assert_eq!(doc.undo_steps(), ["Apply Preset Blur In"], "{texts:?}");
    assert!(plugin.commands().is_empty(), "{:?}", plugin.commands());
    for layer in layers {
        let [effect] = effects(&doc, layer)[..] else { panic!("one effect on layer {}", layer.0) };
        let (id, keys) = keyed(&doc, effect, "blurriness");
        assert_eq!(id, Some(DocValue::Text(blur.effect.clone())));
        assert_eq!(keys, at(&[(0.0, 40.0), (0.6, 0.0)]));
    }
    assert!(texts.iter().any(|text| text.starts_with("Applied Blur In to 2 layers")), "{texts:?}");

    // The fake document starts every layer at 0 s, so the in-points are given to the edit here.
    let (mut doc, layers) = document(&[&blur.effect]);
    let infos: Vec<LayerInfo> = doc.layers().into_iter().zip([2.0, 5.5]).map(|(info, start)| LayerInfo { span: [start, 9.0], ..info }).collect();
    doc.apply_edit(&edit(&blur, &infos), |_, _| Ok(Value::Null)).unwrap();
    for (layer, start) in layers.into_iter().zip([2.0, 5.5]) {
        let [effect] = effects(&doc, layer)[..] else { panic!("one effect on layer {}", layer.0) };
        assert_eq!(keyed(&doc, effect, "blurriness").1, at(&[(start, 40.0), (start + 0.6, 0.0)]));
    }
}

#[test]
fn a_preset_for_a_missing_effect_changes_nothing() {
    let (before, _) = document(&["ec.stylize.glow"]);
    let (plugin, texts) = clicked(before.clone(), "Blur In");
    assert_eq!(plugin.doc(), before);
    assert!(texts.iter().any(|text| text.contains("this app has no effect `ec.blur.gaussian`")), "{texts:?}");
}

#[test]
fn a_preset_with_nothing_selected_says_so_and_changes_nothing() {
    let (mut before, _) = document(&["ec.blur.gaussian"]);
    before.selection.layers.clear();
    let (plugin, texts) = clicked(before.clone(), "Blur In");
    assert_eq!(plugin.doc(), before);
    assert!(texts.contains(&"Select the layers to apply the preset to.".to_string()), "{texts:?}");
}

#[test]
fn the_document_check_accepts_every_edit_the_pack_builds() {
    let schema = with_preset_params(motion::schema("effectcraft"));
    let (doc, _) = document(&[]);
    for preset in shipped() {
        let built = edit(&preset, &doc.layers());
        let checked = check_edit(&schema, ID, &built, |node| doc.kind_of(node));
        assert!(checked.is_ok(), "{}: {checked:?}", preset.name);
    }
}

#[test]
fn the_panel_lists_every_preset_with_its_own_thumbnail() {
    let plugin = TestPlugin::of(super::plugin);
    let texts = plugin.panel("presets").unwrap().texts();
    let pictures: Vec<Vec<u8>> = shipped().iter().map(thumbnail::draw).collect();
    for (number, preset) in shipped().iter().enumerate() {
        assert!(texts.contains(&preset.name), "{texts:?}");
        assert!(plugin.plugin().image(&thumbnail_key(number)).is_some(), "no thumbnail for {}", preset.name);
        let size = (thumbnail::WIDTH * thumbnail::HEIGHT * 4) as usize;
        assert!(pictures[number].len() == size && pictures.iter().filter(|other| **other == pictures[number]).count() == 1, "{}", preset.name);
    }
}

#[test]
fn a_preset_with_a_key_before_the_in_point_is_refused() {
    let early = br#"{"name": "Early", "effect": "ec.blur.gaussian", "keys": {"blurriness": [{"time": -1.0, "value": 1.0}]}}"#;
    assert!(Preset::parse(early).unwrap_err().contains("blurriness"));
}
