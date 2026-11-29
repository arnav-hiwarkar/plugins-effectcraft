use craft_plugin::doc::LayerKind;
use craft_plugin::doc_core::{CatalogueItem, CatalogueKind, DocRead, PropSpec, PropType, motion};
use craft_plugin::{Invoke, NodeRef, Trigger};
use craft_plugin_host::doc_check::{check_edit, check_read};
use craft_plugin_host::testing::{FakeDoc, PanelTest, TestPlugin};

use crate::panel::HINT;
use crate::{PANEL, run};

const ID: &str = "org.craftkit.palette";
/// What this test app calls the effect property that takes a preset's name. The palette knows no such name of
/// its own: it has this one from the catalogue entry of the preset.
const APPLY_PROP: &str = "take_preset";

fn item(kind: CatalogueKind, id: &str, name: &str, category: &str, owner: Option<&str>) -> CatalogueItem {
    CatalogueItem { id: id.into(), name: name.into(), category: category.into(), kind, owner: owner.map(str::to_string), apply_prop: None }
}

fn effect_preset(id: &str, name: &str, owner: Option<&str>, apply_prop: Option<&str>) -> CatalogueItem {
    let effect = id.split_once('/').unwrap().0;
    CatalogueItem { apply_prop: apply_prop.map(str::to_string), ..item(CatalogueKind::Preset, id, name, effect, owner) }
}

fn catalogue() -> Vec<CatalogueItem> {
    use CatalogueKind::{Command, Effect, Preset};
    vec![
        item(Effect, "ec.blur.box", "Fast Box Blur", "Blur & Sharpen", None),
        item(Effect, "ec.blur.gaussian", "Gaussian Blur", "Blur & Sharpen", None),
        item(Effect, "ec.stylize.glow", "Glow", "Stylize", None),
        item(Effect, "org.craftkit.lumen.glow", "Lumen Glow", "Stylize", Some("org.craftkit.lumen")),
        item(Command, "layer.newNull", "New Null Object", "Layer", None),
        item(Command, "file.save", "Save", "File", None),
        item(Command, "org.craftkit.pulse.analyse", "Analyse Audio", "Pulse", Some("org.craftkit.pulse")),
        item(Preset, "fade-in", "Fade In", "Transitions", None),
        effect_preset("ec.blur.gaussian/Soft", "Soft", Some("org.craftkit.looks"), Some(APPLY_PROP)),
    ]
}

/// A project with two layers and the catalogue above, and the palette opened from its shortcut on `selected`.
fn opened(selected: &[usize]) -> (TestPlugin, Vec<NodeRef>) {
    let plugin = TestPlugin::of(super::plugin);
    let mut doc = FakeDoc::new();
    let layers: Vec<NodeRef> = ["Plate", "Title"].iter().map(|name| NodeRef(doc.add_layer(name, LayerKind::Null).0)).collect();
    doc.catalogue = catalogue();
    plugin.set_doc(doc);
    let selected = selected.iter().map(|at| layers[*at]).collect();
    plugin.run("open", Invoke { from: Trigger::Shortcut, selected, ..Default::default() }).unwrap();
    (plugin, layers)
}

fn rows(panel: &PanelTest<'_>) -> Vec<Vec<String>> {
    let (_, rows) = panel.rows(0).unwrap();
    rows.iter().map(|row| row.split('\t').map(str::to_string).collect()).collect()
}

fn names(panel: &PanelTest<'_>) -> Vec<String> {
    rows(panel).into_iter().filter_map(|row| row.into_iter().next()).collect()
}

fn effects_on(plugin: &TestPlugin, layer: NodeRef) -> Vec<String> {
    let doc = plugin.doc();
    let found = doc.read(&[DocRead::Find { kind: Some(motion::EFFECT.into()), under: Some(layer), where_: None }]).unwrap().remove(0);
    let craft_plugin::doc_core::DocInfo::Nodes(found) = found else { panic!("{found:?}") };
    let effect = |node: NodeRef| match doc.read(&[DocRead::Get { node, props: vec!["effect".into()], at: None }]).unwrap().remove(0) {
        craft_plugin::doc_core::DocInfo::Values(mut values) => match values.pop() {
            Some(Some(craft_plugin::doc_core::DocValue::Text(effect))) => effect,
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    };
    found.into_iter().map(|found| effect(found.node)).collect()
}

#[test]
fn the_palette_finds_an_effect_by_a_fuzzy_name_and_applies_it_in_one_undo_step() {
    let (plugin, layers) = opened(&[0, 1]);
    assert_eq!(plugin.panel_requests().len(), 1, "the shortcut opens the panel");
    let steps = plugin.doc().undo_steps().len();
    let mut panel = plugin.panel(PANEL).unwrap();
    assert_eq!(names(&panel).len(), catalogue().len(), "everything the app can run is listed before a letter is typed: {:?}", panel.texts());
    let lumen = rows(&panel).into_iter().find(|row| row[0] == "Lumen Glow").unwrap();
    assert_eq!(lumen[1..], ["Stylize", "org.craftkit.lumen"], "a row shows the category and, for a plugin's item, who brings it");
    let own = rows(&panel).into_iter().find(|row| row[0] == "Glow").unwrap();
    assert_eq!(own[2], "", "the app's own item names no plugin");

    panel.type_text(HINT, "gsblr").unwrap();
    assert_eq!(names(&panel), ["Gaussian Blur"], "the letters are in the name, in order, with gaps");
    panel.type_text(HINT, "styl").unwrap();
    assert_eq!(names(&panel), ["Glow", "Lumen Glow"], "a category finds what is in it");
    panel.type_text(HINT, "glo").unwrap();
    assert_eq!(names(&panel).first().map(String::as_str), Some("Glow"), "the name that starts with the letters comes first");

    panel.press("Enter").unwrap();
    for layer in &layers {
        assert_eq!(effects_on(&plugin, *layer), ["ec.stylize.glow"], "Enter runs the top item on every selected layer");
    }
    let doc = plugin.doc();
    assert_eq!(doc.undo_steps().len(), steps + 1, "{:?}", doc.undo_steps());
    assert_eq!(doc.undo_steps().last().map(String::as_str), Some("Apply Glow"));
    assert!(panel.texts().contains(&"Applied Glow to 2 layers.".to_string()), "{:?}", panel.texts());

    let schema = motion::schema("effectcraft");
    let asked = DocRead::Catalogue { kinds: [CatalogueKind::Effect, CatalogueKind::Command, CatalogueKind::Preset].into_iter().collect() };
    assert!(check_read(&schema, ID, &asked, |node| doc.kind_of(node)).is_ok(), "the catalogue read needs no permission and passes the app's check");
}

#[test]
fn a_preset_of_one_effect_is_applied_with_its_effect_in_one_undo_step() {
    let (plugin, layers) = opened(&[0, 1]);
    let mut doc = plugin.doc();
    let plain = doc.schema.clone();
    let effect = doc.schema.kinds.iter_mut().find(|kind| kind.name == motion::EFFECT).unwrap();
    effect.props.push(PropSpec::new(APPLY_PROP, PropType::Text).writable());
    plugin.set_doc(doc);
    let steps = plugin.doc().undo_steps().len();
    let mut panel = plugin.panel(PANEL).unwrap();
    panel.type_text(HINT, "soft").unwrap();
    let soft = rows(&panel).into_iter().next().unwrap();
    assert_eq!(soft, ["Soft", "ec.blur.gaussian", "org.craftkit.looks"], "a preset shows the effect it is for and who brings it");
    panel.press("Enter").unwrap();
    for layer in &layers {
        assert_eq!(effects_on(&plugin, *layer), ["ec.blur.gaussian"], "the preset's effect is on every selected layer");
    }
    let doc = plugin.doc();
    assert_eq!(doc.undo_steps().len(), steps + 1, "{:?}", doc.undo_steps());
    assert_eq!(doc.undo_steps().last().map(String::as_str), Some("Apply Soft"));
    assert!(panel.texts().contains(&"Applied Soft to 2 layers.".to_string()), "{:?}", panel.texts());

    let sent = run::preset_edit("Apply Soft", APPLY_PROP, "ec.blur.gaussian", "Soft", &layers);
    assert_eq!(sent.ops.len(), layers.len(), "one step a layer, so the app applies them all or none");
    assert!(check_edit(&doc.schema, ID, &sent, |node| doc.kind_of(node)).is_ok(), "the app's check takes the edit, as its schema names the preset property");
    assert!(check_edit(&plain, ID, &sent, |node| doc.kind_of(node)).is_err(), "an app without that property refuses it whole");
}

#[test]
fn a_preset_is_applied_through_the_property_its_catalogue_entry_names() {
    const REASON: &str = "no animation preset ec.stylize.glow/Bare";
    let (plugin, layers) = opened(&[0]);
    let mut doc = plugin.doc();
    let effect = doc.schema.kinds.iter_mut().find(|kind| kind.name == motion::EFFECT).unwrap();
    assert!(effect.prop("apply_preset").is_none(), "this app has no property of EffectCraft's name");
    effect.props.push(PropSpec::new(APPLY_PROP, PropType::Text).writable());
    doc.catalogue.push(effect_preset("ec.blur.box/Wide", "Wide", None, Some("not_in_the_schema")));
    doc.catalogue.push(effect_preset("ec.stylize.glow/Bare", "Bare", None, None));
    plugin.set_doc(doc);
    plugin.run("open", Invoke { from: Trigger::Shortcut, selected: vec![layers[0]], ..Default::default() }).unwrap();
    plugin.reply("anim.applyBuiltinPreset", |_| Err(REASON.to_string()));
    let mut panel = plugin.panel(PANEL).unwrap();

    panel.type_text(HINT, "soft").unwrap();
    panel.press("Enter").unwrap();
    assert!(panel.texts().contains(&"Applied Soft to 1 layer.".to_string()), "{:?}", panel.texts());
    assert_eq!(effects_on(&plugin, layers[0]), ["ec.blur.gaussian"], "the app's check passes only an edit that writes the property the entry names");

    let steps = plugin.doc().undo_steps().len();
    panel.type_text(HINT, "wide").unwrap();
    panel.press("Enter").unwrap();
    assert!(
        panel.texts().iter().any(|text| text.contains("not_in_the_schema")),
        "the palette wrote the name its entry gave, and the app refused it: {:?}",
        panel.texts()
    );

    panel.type_text(HINT, "bare").unwrap();
    panel.press("Enter").unwrap();
    assert!(panel.texts().iter().any(|text| text.contains(REASON)), "a preset whose entry names no property is left to the app: {:?}", panel.texts());
    assert_eq!(plugin.commands().iter().filter(|(id, _)| id == "anim.applyBuiltinPreset").count(), 1);
    assert_eq!(effects_on(&plugin, layers[0]), ["ec.blur.gaussian"], "neither put an effect on the layer");
    assert_eq!(plugin.doc().undo_steps().len(), steps);
}

#[test]
fn a_text_preset_runs_through_the_text_preset_command_and_an_animation_preset_through_its_own() {
    let (plugin, layers) = opened(&[0]);
    let mut doc = plugin.doc();
    doc.catalogue.push(item(CatalogueKind::Preset, "text:typewriter", "Typewriter", "Text", None));
    plugin.set_doc(doc);
    plugin.run("open", Invoke { from: Trigger::Shortcut, selected: vec![layers[0]], ..Default::default() }).unwrap();
    plugin.answer("layer.applyTextPreset", serde_json::Value::Null);
    plugin.answer("anim.applyBuiltinPreset", serde_json::Value::Null);
    let mut panel = plugin.panel(PANEL).unwrap();

    panel.type_text(HINT, "typewriter").unwrap();
    panel.press("Enter").unwrap();
    assert!(panel.texts().contains(&"Applied Typewriter.".to_string()), "{:?}", panel.texts());
    let ran = plugin.commands();
    assert_eq!(ran.last(), Some(&("layer.applyTextPreset".to_string(), serde_json::json!({"preset": "typewriter"}))), "{ran:?}");
    assert!(!ran.iter().any(|(id, _)| id == "anim.applyBuiltinPreset"), "{ran:?}");

    panel.type_text(HINT, "fade in").unwrap();
    panel.press("Enter").unwrap();
    assert_eq!(plugin.commands().last(), Some(&("anim.applyBuiltinPreset".to_string(), serde_json::json!({"preset": "fade-in"}))));
}

#[test]
fn a_run_stays_done_when_the_recent_list_cannot_be_kept() {
    let (plugin, layers) = opened(&[0]);
    std::fs::create_dir_all(plugin.data_dir().join("recent.json")).unwrap();
    let steps = plugin.doc().undo_steps().len();
    let mut panel = plugin.panel(PANEL).unwrap();

    panel.type_text(HINT, "glow").unwrap();
    panel.press("Enter").unwrap();
    let texts = panel.texts();
    assert!(texts.contains(&"Applied Glow to 1 layer.".to_string()), "the effect went on, and the panel says so: {texts:?}");
    assert!(texts.iter().any(|text| text.starts_with(crate::panel::RECENT_NOT_KEPT)), "what went wrong with the list is said apart: {texts:?}");
    assert_eq!(effects_on(&plugin, layers[0]), ["ec.stylize.glow"]);
    assert_eq!(plugin.doc().undo_steps().len(), steps + 1, "it ran once");
    assert_eq!(names(&panel).first().map(String::as_str), Some("Glow"), "this opening still ranks what just ran first");

    panel.type_text(HINT, "save").unwrap();
    plugin.reply("file.save", |_| Err("file.save is not offered to plugins".to_string()));
    panel.press("Enter").unwrap();
    let texts = panel.texts();
    assert!(texts.iter().any(|text| text.contains("not offered")) && !texts.iter().any(|text| text.starts_with(crate::panel::RECENT_NOT_KEPT)), "{texts:?}");
}

#[test]
fn an_effect_with_no_layer_selected_asks_for_one_and_changes_nothing() {
    let (plugin, layers) = opened(&[]);
    let steps = plugin.doc().undo_steps().len();
    let mut panel = plugin.panel(PANEL).unwrap();
    panel.type_text(HINT, "glow").unwrap();
    panel.press("Enter").unwrap();
    assert!(panel.texts().contains(&run::NO_LAYERS.to_string()), "{:?}", panel.texts());
    assert!(effects_on(&plugin, layers[0]).is_empty() && plugin.doc().undo_steps().len() == steps);
}

#[test]
fn a_refused_command_shows_the_apps_reason() {
    const REASON: &str = "file.save is not offered to plugins";
    let (plugin, _) = opened(&[0]);
    plugin.reply("file.save", |_| Err(REASON.to_string()));
    plugin.answer("layer.newNull", serde_json::json!({"layer": 9}));
    plugin.answer("plugin.run", serde_json::Value::Null);
    let mut panel = plugin.panel(PANEL).unwrap();

    panel.type_text(HINT, "save").unwrap();
    panel.press("Enter").unwrap();
    assert!(panel.texts().iter().any(|text| text.contains(REASON)), "{:?}", panel.texts());
    assert_eq!(plugin.commands().iter().filter(|(id, _)| id == "file.save").count(), 1, "a refused command is not tried again");

    panel.type_text(HINT, "null").unwrap();
    panel.press("Enter").unwrap();
    assert!(panel.texts().contains(&"Ran New Null Object.".to_string()) && !panel.texts().iter().any(|text| text.contains(REASON)), "{:?}", panel.texts());

    panel.type_text(HINT, "analyse").unwrap();
    panel.press("Enter").unwrap();
    let ran = plugin.commands();
    let (id, params) = ran.last().unwrap();
    assert_eq!(
        (id.as_str(), params),
        ("plugin.run", &serde_json::json!({"plugin": "org.craftkit.pulse", "command": "analyse"})),
        "a plugin's command runs through its plugin"
    );
}

#[test]
fn recent_items_come_first() {
    let (plugin, _) = opened(&[0]);
    plugin.answer("layer.newNull", serde_json::Value::Null);
    let mut panel = plugin.panel(PANEL).unwrap();
    let before = names(&panel);
    assert_eq!(before.first().map(String::as_str), Some("Fast Box Blur"), "with nothing run yet the app's order stands");

    panel.type_text(HINT, "lumen").unwrap();
    panel.press("Enter").unwrap();
    panel.type_text(HINT, "new null").unwrap();
    panel.press("Enter").unwrap();
    panel.type_text(HINT, "").unwrap();
    assert_eq!(names(&panel)[..3], ["New Null Object", "Lumen Glow", "Fast Box Blur"], "what ran last is first, then what ran before it");
    panel.type_text(HINT, "glow").unwrap();
    assert_eq!(names(&panel), ["Lumen Glow", "Glow"], "among the matches the one run before comes first");

    plugin.run("open", Invoke { from: Trigger::Shortcut, ..Default::default() }).unwrap();
    let reopened = plugin.panel(PANEL).unwrap();
    assert_eq!(names(&reopened)[..2], ["New Null Object", "Lumen Glow"], "the palette remembers them when it opens again");
}
