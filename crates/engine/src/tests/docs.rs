//! The open project read as the plugin kit's document protocol reads it.

use std::collections::BTreeSet;

use craft_plugin::doc_core::motion;
use craft_plugin::doc_core::{CatalogueKind, DocInfo, DocRead, DocValue, Filter, NodeInfo, NodeRef, PropType, Time};
use effectcraft_project::LayerId;
use serde_json::json;

use crate::Session;
use crate::docs::{self, ROOT};

struct Doc {
    s: Session,
    comp: NodeRef,
    solid: NodeRef,
    null: NodeRef,
}

fn doc() -> Doc {
    let mut s = Session::default();
    let comp =
        s.execute_checked("comp.new", json!({"name": "Main", "width": 64, "height": 36, "frameRate": 30, "duration": 4})).unwrap()["comp"].as_u64().unwrap();
    let solid = s.execute_checked("layer.newSolid", json!({"name": "Box", "color": "#ff0000"})).unwrap()["layer"].as_u64().unwrap();
    let control = s.execute_checked("layer.newNull", json!({"name": "Control"})).unwrap()["layer"].as_u64().unwrap();
    s.execute_checked("layer.setParent", json!({"layers": [solid], "parent": control})).unwrap();
    s.execute_checked("effect.apply", json!({"layer": solid, "effect": "ec.blur.gaussian"})).unwrap();
    s.execute_checked("layer.addMask", json!({"layer": solid, "shape": "ellipse", "rect": [8, 4, 40, 26]})).unwrap();
    for (time, value) in [(0, 0), (2, 100)] {
        s.execute_checked("prop.addKey", json!({"layer": solid, "path": "transform/opacity", "time": time, "value": value})).unwrap();
    }
    let rotation = s.active_comp().unwrap().layer(LayerId(solid)).unwrap().props.prop("transform/rotation").unwrap().uid;
    s.execute_checked("prop.setExpression", json!({"layer": solid, "prop": rotation, "expression": "time * 10"})).unwrap();
    s.execute_checked("layer.select", json!({"layers": [solid]})).unwrap();
    Doc { s, comp: NodeRef(comp), solid: NodeRef(solid), null: NodeRef(control) }
}

fn read(doc: &mut Doc, read: DocRead) -> DocInfo {
    docs::read(&mut doc.s, None, &read).unwrap_or_else(|error| panic!("{read:?}: {error}"))
}

fn nodes(doc: &mut Doc, asked: DocRead) -> Vec<NodeInfo> {
    match read(doc, asked) {
        DocInfo::Nodes(nodes) => nodes,
        other => panic!("{other:?}"),
    }
}

fn of_kind(nodes: &[NodeInfo], kind: &str) -> Vec<NodeRef> {
    nodes.iter().filter(|node| node.kind == kind).map(|node| node.node).collect()
}

fn values(doc: &mut Doc, node: NodeRef, props: &[&str], at: Option<f64>) -> Vec<Option<DocValue>> {
    match read(doc, DocRead::Get { node, props: props.iter().map(|prop| (*prop).into()).collect(), at: at.map(Time::Seconds) }) {
        DocInfo::Values(values) => values,
        other => panic!("{other:?}"),
    }
}

fn text(text: &str) -> Option<DocValue> {
    Some(DocValue::Text(text.into()))
}

#[test]
fn the_root_is_the_project_and_the_active_node_is_the_open_comp() {
    let mut doc = doc();
    let root = NodeInfo { node: ROOT, kind: motion::PROJECT.into() };
    assert_eq!(read(&mut doc, DocRead::Root), DocInfo::Node(Some(root.clone())));
    assert_eq!(read(&mut doc, DocRead::Active), DocInfo::Node(Some(NodeInfo { node: doc.comp, kind: motion::COMP.into() })));
    let comp = doc.comp;
    assert_eq!(read(&mut doc, DocRead::Parent { node: comp }), DocInfo::Node(Some(root)));
    assert_eq!(read(&mut doc, DocRead::Own), DocInfo::Node(None), "a command or a panel is no effect instance");
    assert_eq!(docs::read(&mut Session::default(), None, &DocRead::Active), Ok(DocInfo::Node(None)));
}

#[test]
fn children_and_parents_walk_from_the_project_down_to_an_effect_and_back() {
    let mut doc = doc();
    let (comp, solid, null) = (doc.comp, doc.solid, doc.null);
    let top = nodes(&mut doc, DocRead::Children { node: ROOT });
    assert!(of_kind(&top, motion::COMP).contains(&comp), "{top:?}");
    let in_comp = nodes(&mut doc, DocRead::Children { node: comp });
    assert_eq!(of_kind(&in_comp, motion::LAYER).iter().collect::<BTreeSet<_>>(), BTreeSet::from([&solid, &null]));
    let in_layer = nodes(&mut doc, DocRead::Children { node: solid });
    let (effects, masks, expressions) = (of_kind(&in_layer, motion::EFFECT), of_kind(&in_layer, motion::MASK), of_kind(&in_layer, motion::EXPRESSION));
    assert_eq!((effects.len(), masks.len(), expressions.len()), (1, 1, 1), "{in_layer:?}");
    for under in [effects[0], masks[0], expressions[0]] {
        assert_eq!(read(&mut doc, DocRead::Parent { node: under }), DocInfo::Node(Some(NodeInfo { node: solid, kind: motion::LAYER.into() })));
    }
    assert_eq!(read(&mut doc, DocRead::Parent { node: solid }), DocInfo::Node(Some(NodeInfo { node: comp, kind: motion::COMP.into() })));
    let every: BTreeSet<u64> = top.iter().chain(&in_comp).chain(&in_layer).map(|node| node.node.0).collect();
    assert_eq!(every.len(), top.len() + in_comp.len() + in_layer.len(), "one number names one node, whatever its kind");
    for node in top.iter().chain(&in_comp).chain(&in_layer) {
        assert_eq!(docs::kind_of(&doc.s.project, node.node), Some(node.kind.as_str()));
    }
    assert_eq!(docs::kind_of(&doc.s.project, NodeRef(u64::MAX >> 4)), None);
    assert!(docs::read(&mut doc.s, None, &DocRead::Children { node: NodeRef(999_999) }).is_err());
}

#[test]
fn a_comp_and_a_layer_answer_the_motion_familys_reads() {
    let mut doc = doc();
    let (comp, solid, null) = (doc.comp, doc.solid, doc.null);
    let answer = read(&mut doc, motion::comp_read(comp));
    let info = motion::comp_info(comp, &answer).unwrap();
    assert_eq!((info.name.as_str(), info.size, info.frame_rate, info.duration), ("Main", [64, 36], 30.0, 4.0));
    let answer = read(&mut doc, motion::layer_read(solid));
    let info = motion::layer_info(solid, &answer).unwrap();
    assert_eq!((info.name.as_str(), info.kind.as_str(), info.parent.map(|parent| parent.0), info.selected), ("Box", "solid", Some(null.0), true));
    let other = motion::layer_info(null, &read(&mut doc, motion::layer_read(null))).unwrap();
    assert_eq!((other.kind.as_str(), other.parent, other.selected), ("null", None, false));
    assert_ne!(info.index, other.index);
}

#[test]
fn a_property_is_read_as_it_stands_and_at_another_time() {
    let mut doc = doc();
    let solid = doc.solid;
    let opacity = |doc: &mut Doc, at| match values(doc, solid, &["transform/opacity"], at).pop().flatten() {
        Some(DocValue::Number(opacity)) => opacity,
        other => panic!("{other:?}"),
    };
    let (start, middle, end) = (opacity(&mut doc, Some(0.0)), opacity(&mut doc, Some(1.0)), opacity(&mut doc, Some(2.0)));
    assert!(start < middle && middle < end, "the keys carry opacity from {start} through {middle} to {end}");
    assert_eq!(
        values(&mut doc, solid, &["transform/position"], None).pop().flatten().map(|value| matches!(value, DocValue::Point(point) if point.len() == 3)),
        Some(true)
    );
    assert_eq!(values(&mut doc, solid, &["transform/nope", "name"], None), vec![None, text("Box")]);
}

#[test]
fn every_property_of_a_layer_comes_as_one_struct_with_effects_by_their_number() {
    let mut doc = doc();
    let solid = doc.solid;
    let effect = of_kind(&nodes(&mut doc, DocRead::Children { node: solid }), motion::EFFECT)[0];
    let Some(Some(DocValue::Struct(all))) = values(&mut doc, solid, &[], None).pop() else { panic!("a struct of every property") };
    let Some(DocValue::Struct(transform)) = all.get("transform") else { panic!("{:?}", all.keys()) };
    assert!(transform.contains_key("opacity") && transform.contains_key("position"), "{:?}", transform.keys());
    let Some(DocValue::Struct(effects)) = all.get("effects") else { panic!("{:?}", all.keys()) };
    assert_eq!(effects.keys().collect::<Vec<_>>(), [&format!("@{}", effect.0)]);
    let Some(DocValue::Struct(masks)) = all.get("masks") else { panic!("{:?}", all.keys()) };
    assert_eq!(masks.keys().collect::<Vec<_>>(), ["#1"]);
}

#[test]
fn keys_come_back_as_the_motion_family_reads_them() {
    let mut doc = doc();
    let solid = doc.solid;
    let DocInfo::Keys(keys) = read(&mut doc, DocRead::Keys { node: solid, prop: "transform/opacity".into() }) else { panic!("keys") };
    let read_back: Vec<_> = keys.iter().map(|key| motion::motion_key(key).expect("a motion key")).collect();
    assert_eq!(read_back.iter().map(|key| key.time).collect::<Vec<_>>(), [0.0, 2.0]);
    assert_eq!(read_back.iter().map(|key| key.value.clone()).collect::<Vec<_>>(), [0.0.into(), 100.0.into()]);
    assert_eq!(read(&mut doc, DocRead::Keys { node: solid, prop: "transform/scale".into() }), DocInfo::Keys(Vec::new()));
    assert!(docs::read(&mut doc.s, None, &DocRead::Keys { node: solid, prop: "transform/nope".into() }).is_err());
}

#[test]
fn find_reaches_an_effect_by_its_number_and_an_expression_by_the_property_it_drives() {
    let mut doc = doc();
    let solid = doc.solid;
    let effect = of_kind(&nodes(&mut doc, DocRead::Children { node: solid }), motion::EFFECT)[0];
    let by_number = |uid: i64| DocRead::Find {
        kind: Some(motion::EFFECT.into()),
        under: Some(solid),
        where_: Some(Filter { prop: "uid".into(), equals: DocValue::Int(uid) }),
    };
    assert_eq!(of_kind(&nodes(&mut doc, by_number(effect.0 as i64)), motion::EFFECT), [effect]);
    assert_eq!(nodes(&mut doc, by_number(1)), []);
    assert_eq!(values(&mut doc, effect, &["effect", "uid"], None), vec![text("ec.blur.gaussian"), Some(DocValue::Int(effect.0 as i64))]);

    let expressions = nodes(&mut doc, DocRead::Find { kind: Some(motion::EXPRESSION.into()), under: Some(solid), where_: None });
    assert_eq!(expressions.len(), 1);
    assert_eq!(values(&mut doc, expressions[0].node, &["prop", "text"], None), vec![text("transform/rotation"), text("time * 10")]);
    let layers = nodes(
        &mut doc,
        DocRead::Find { kind: Some(motion::LAYER.into()), under: None, where_: Some(Filter { prop: "name".into(), equals: DocValue::Text("Control".into()) }) },
    );
    assert_eq!(of_kind(&layers, motion::LAYER), [doc.null]);
}

#[test]
fn the_selection_and_a_markers_values_are_read() {
    let mut doc = doc();
    assert_eq!(of_kind(&nodes(&mut doc, DocRead::Selection), motion::LAYER), [doc.solid]);
    doc.s.execute_checked("time.set", json!({"time": 1.5})).unwrap();
    doc.s.execute_checked("markers.set", json!({"new": true, "time": 1.5, "comment": "Hit"})).unwrap();
    let comp = doc.comp;
    let markers = of_kind(&nodes(&mut doc, DocRead::Children { node: comp }), motion::MARKER);
    assert_eq!(markers.len(), 1, "a comp marker is a child of its comp");
    assert_eq!(values(&mut doc, markers[0], &["time", "comment"], None), vec![Some(DocValue::Number(1.5)), text("Hit")]);
    assert_eq!(values(&mut doc, comp, &["time"], None), vec![Some(DocValue::Number(1.5))]);
}

#[test]
fn plugin_data_is_read_from_the_project_and_from_a_layer_under_the_plugins_id() {
    let mut doc = doc();
    let solid = doc.solid;
    let project = std::sync::Arc::make_mut(&mut doc.s.project);
    project.plugin_data.entry("acme.glow".into()).or_default().insert("look".into(), vec![1, 2, 3].into());
    let asked = |node, key: &str| DocRead::Data { node, key: key.into() };
    assert_eq!(read(&mut doc, asked(None, "acme.glow/look")), DocInfo::Data(Some(vec![1, 2, 3])));
    assert_eq!(read(&mut doc, asked(None, "acme.blur/look")), DocInfo::Data(None));
    assert_eq!(read(&mut doc, asked(Some(solid), "acme.glow/look")), DocInfo::Data(None));
    assert!(docs::read(&mut doc.s, None, &asked(Some(doc.comp), "acme.glow/look")).is_err());
}

#[test]
fn the_catalogue_lists_the_effects_and_commands_the_app_can_run() {
    let mut doc = doc();
    let listed = |doc: &mut Doc, kinds: &[CatalogueKind]| match read(doc, DocRead::Catalogue { kinds: kinds.iter().copied().collect() }) {
        DocInfo::Catalogue(items) => items,
        other => panic!("{other:?}"),
    };
    let effects = listed(&mut doc, &[CatalogueKind::Effect]);
    assert!(effects.iter().any(|item| item.id == "ec.blur.gaussian" && item.owner.is_none() && !item.name.is_empty()));
    assert!(effects.iter().all(|item| item.kind == CatalogueKind::Effect));
    let both = listed(&mut doc, &[CatalogueKind::Effect, CatalogueKind::Command]);
    assert!(both.len() > effects.len() && both.iter().any(|item| item.kind == CatalogueKind::Command && item.id == "layer.newNull"));
    assert_eq!(listed(&mut doc, &[]), []);
}

#[test]
fn the_schema_covers_the_motion_family_and_names_a_layers_transform_and_effect_parameters() {
    let schema = docs::SchemaCache::default().schema();
    assert_eq!(schema.covers(&motion::family()), Ok(()));
    let kind = |name: &str| schema.kind(name).unwrap_or_else(|| panic!("no kind {name}"));
    assert!(kind(motion::LAYER).prop("transform").is_some_and(|transform| transform.writable));
    let blurriness = effectcraft_effects::find("ec.blur.gaussian").unwrap().params[0].id;
    assert!(kind(motion::EFFECT).prop(blurriness).is_some_and(|param| param.animatable), "{blurriness}");
}

#[test]
fn the_schema_names_skew_and_separated_position_and_follows_the_effect_registry() {
    use effectcraft_effects::dynamic::{self, DynamicEffect, DynamicParam};
    use effectcraft_keyframe::Value;
    use effectcraft_project::ParamUi;

    let cache = docs::SchemaCache::default();
    let first = cache.schema();
    let Some(PropType::Struct(transform)) = first.kind(motion::LAYER).unwrap().prop("transform").map(|transform| transform.ty.clone()) else {
        panic!("a layer's transform is a struct")
    };
    for name in ["skew", "skewAxis", "positionX", "positionY", "positionZ"] {
        assert!(transform.iter().any(|field| field.name == name && field.animatable), "{name}");
    }
    assert!(first.kind(motion::EFFECT).unwrap().prop("doc_reach").is_none());
    assert!(std::sync::Arc::ptr_eq(&first, &cache.schema()), "the schema is built once while the effects stay the same");

    dynamic::register(DynamicEffect {
        owner: "test.docs".into(),
        owner_name: "Test Plug-in".into(),
        version: "1.0.0".into(),
        id: "test.docs.reach".into(),
        name: "Reach".into(),
        category: "Test".into(),
        params: vec![DynamicParam { id: "doc_reach".into(), name: "Reach".into(), default: Value::Scalar(1.0), ui: ParamUi::default() }],
        render: Box::new(|ctx, buf| ctx.unchanged(buf)),
        shader: None,
        gpu: None,
        time_dependent: false,
        reads_other_frames: false,
        reads_comp_scene: false,
        reads_masks: false,
        reads_param_history: false,
        presets: Vec::new(),
        revision: 1,
        files: None,
        margin: None,
        state_version: 0,
        migrate: None,
        param_state: None,
        aux: Vec::new(),
        identity: None,
    });
    assert!(cache.schema().kind(motion::EFFECT).unwrap().prop("doc_reach").is_some_and(|reach| reach.animatable), "an effect installed later is in");
    dynamic::unregister("test.docs");
    assert!(cache.schema().kind(motion::EFFECT).unwrap().prop("doc_reach").is_none(), "and out again when its plug-in leaves");
}

#[test]
fn shape_content_is_read_under_its_layer_and_its_group() {
    let mut doc = doc();
    let shape = doc.s.execute_checked("layer.newShape", json!({"name": "Mark"})).unwrap()["layer"].as_u64().unwrap();
    let add = |doc: &mut Doc, kind: &str, group: Option<NodeRef>| {
        let mut params = json!({"layer": shape, "kind": kind});
        if let Some(group) = group {
            params["group"] = json!(group.0);
        }
        NodeRef(doc.s.execute_checked("layer.addShapeItem", params).unwrap()["uid"].as_u64().unwrap())
    };
    let group = add(&mut doc, "group", None);
    let (path, fill, stroke) = (add(&mut doc, "path", Some(group)), add(&mut doc, "fill", Some(group)), add(&mut doc, "stroke", Some(group)));
    let trim = add(&mut doc, "trim", None);

    let under_layer = nodes(&mut doc, DocRead::Children { node: NodeRef(shape) });
    assert!(of_kind(&under_layer, motion::SHAPE_GROUP).contains(&group), "{under_layer:?}");
    assert_eq!(docs::kind_of(&doc.s.project, trim), None, "the motion family names groups, paths, fills and strokes only");
    let under_group = nodes(&mut doc, DocRead::Children { node: group });
    let kinds: Vec<(NodeRef, &str)> = under_group.iter().map(|node| (node.node, node.kind.as_str())).collect();
    assert_eq!(kinds, [(path, motion::SHAPE_PATH), (fill, motion::SHAPE_FILL), (stroke, motion::SHAPE_STROKE)]);
    let parent = |doc: &mut Doc, node| match read(doc, DocRead::Parent { node }) {
        DocInfo::Node(parent) => parent.map(|parent| (parent.node, parent.kind)),
        other => panic!("{other:?}"),
    };
    assert_eq!(parent(&mut doc, fill), Some((group, motion::SHAPE_GROUP.to_string())));
    assert_eq!(parent(&mut doc, group), Some((NodeRef(shape), motion::LAYER.to_string())));

    assert!(matches!(values(&mut doc, fill, &["name", "color"], None).as_slice(), [Some(DocValue::Text(_)), Some(DocValue::Color(_))]));
    assert!(matches!(values(&mut doc, stroke, &["width"], None).as_slice(), [Some(DocValue::Number(width))] if *width > 0.0));
    assert!(matches!(values(&mut doc, path, &["path"], None).as_slice(), [Some(DocValue::Path(_))]));
    let fills = nodes(&mut doc, DocRead::Find { kind: Some(motion::SHAPE_FILL.into()), under: Some(NodeRef(shape)), where_: None });
    assert_eq!(of_kind(&fills, motion::SHAPE_FILL), [fill]);
}

mod catalogue {
    use std::sync::Arc;

    use craft_plugin::doc_core::{CatalogueItem, CatalogueKind, DocInfo, DocRead};
    use effectcraft_effects::dynamic::{self, DynamicEffect, DynamicParam};
    use effectcraft_keyframe::Value;
    use effectcraft_project::ParamUi;

    use craft_plugin::doc_core::motion;

    use super::{Doc, doc, read};
    use crate::docs;
    use crate::plugin_hooks::{PluginHook, PluginPreset, PluginSide, PluginVeto};
    use crate::plugin_presets::{PresetValues, UserPresets};
    use crate::{PluginItem, Session};

    const PROBE: &str = "test.cat";
    const GLOW: &str = "test.cat.glow";

    fn listed(doc: &mut Doc, kinds: &[CatalogueKind]) -> Vec<CatalogueItem> {
        match read(doc, DocRead::Catalogue { kinds: kinds.iter().copied().collect() }) {
            DocInfo::Catalogue(items) => items,
            other => panic!("{other:?}"),
        }
    }

    fn named<'a>(items: &'a [CatalogueItem], id: &str) -> Vec<&'a CatalogueItem> {
        items.iter().filter(|item| item.id == id).collect()
    }

    fn register_glow() {
        dynamic::register(DynamicEffect {
            owner: PROBE.into(),
            owner_name: "Catalogue Probe".into(),
            version: "1.0.0".into(),
            id: GLOW.into(),
            name: "Glow".into(),
            category: "Test".into(),
            params: vec![DynamicParam { id: "amount".into(), name: "Amount".into(), default: Value::Scalar(1.0), ui: ParamUi::default() }],
            render: Box::new(|ctx, buf| ctx.unchanged(buf)),
            shader: None,
            gpu: None,
            time_dependent: false,
            reads_other_frames: false,
            reads_comp_scene: false,
            reads_masks: false,
            reads_param_history: false,
            presets: vec![("Calm".into(), vec![("amount".into(), Value::Scalar(2.0))])],
            revision: 1,
            files: None,
            margin: None,
            state_version: 0,
            migrate: None,
            param_state: None,
            aux: Vec::new(),
            identity: None,
        });
    }

    struct Packs;

    impl PluginSide for Packs {
        fn command(&self, _: &mut Session, id: &str, _: &serde_json::Value) -> crate::Result<serde_json::Value> {
            Err(crate::EngineError::UnknownCommand(id.to_string()))
        }

        fn hook(&self, _: &Session, _: PluginHook, _: &str, _: &[String]) -> Vec<PluginVeto> {
            Vec::new()
        }

        fn installed(&self, _: &str) -> Option<effectcraft_project::PluginUse> {
            None
        }

        fn presets(&self) -> Vec<PluginPreset> {
            vec![PluginPreset { plugin: "test.pack".into(), effect: "ec.blur.gaussian".into(), name: "Soft".into() }]
        }

        fn into_any(self: Arc<Self>) -> Arc<dyn std::any::Any + Send + Sync> {
            self
        }
    }

    struct Saved;

    impl UserPresets for Saved {
        fn list(&self, effect: &str) -> Vec<(String, PresetValues)> {
            if effect == GLOW { vec![("Mine".into(), Vec::new())] } else { Vec::new() }
        }

        fn save(&self, _: &str, _: &str, _: &PresetValues) -> Result<(), String> {
            Ok(())
        }

        fn delete(&self, _: &str, _: &str) -> Result<(), String> {
            Ok(())
        }
    }

    #[test]
    fn catalogue_lists_built_in_and_plugin_effects_once() {
        let mut doc = doc();
        register_glow();
        let effects = listed(&mut doc, &[CatalogueKind::Effect]);
        let (built_in, brought) = (named(&effects, "ec.blur.gaussian"), named(&effects, GLOW));
        assert!(built_in.len() == 1 && built_in[0].owner.is_none(), "{built_in:?}");
        assert!(brought.len() == 1 && brought[0].owner.as_deref() == Some(PROBE) && brought[0].name == "Glow", "{brought:?}");
        let mut ids: Vec<&str> = effects.iter().map(|item| item.id.as_str()).collect();
        let count = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), count, "no effect is listed twice");
        dynamic::unregister(PROBE);
        assert!(named(&listed(&mut doc, &[CatalogueKind::Effect]), GLOW).is_empty(), "an effect leaves with its plugin");
    }

    #[test]
    fn the_catalogue_names_plugin_commands_and_presets_with_their_owner() {
        let mut doc = doc();
        register_glow();
        doc.s.plugins = Some(Arc::new(Packs));
        doc.s.user_presets = Some(Arc::new(Saved));
        let item = |id: &str, title: &str, panel: bool| PluginItem {
            plugin: PROBE.into(),
            plugin_name: "Catalogue Probe".into(),
            id: id.into(),
            title: title.into(),
            panel,
            ..Default::default()
        };
        doc.s.set_plugin_items(vec![item("export", "Export Frames", false), item("notes", "Notes", true)]);

        let commands = listed(&mut doc, &[CatalogueKind::Command]);
        let export = named(&commands, "test.cat.export");
        assert!(export.len() == 1 && export[0].owner.as_deref() == Some(PROBE) && export[0].name == "Export Frames", "{export:?}");
        assert!(named(&commands, "test.cat.notes").is_empty(), "a panel is not a command");
        let own = named(&commands, "layer.newNull");
        assert!(own.len() == 1 && own[0].owner.is_none());

        let presets = listed(&mut doc, &[CatalogueKind::Preset]);
        assert!(presets.iter().all(|item| item.kind == CatalogueKind::Preset));
        let owner_of = |id: &str| match named(&presets, id).as_slice() {
            [one] => one.owner.clone(),
            found => panic!("{id} is listed {} times", found.len()),
        };
        assert_eq!(owner_of("test.cat.glow/Calm"), Some(PROBE.to_string()), "a preset an effect comes with is its plugin's");
        assert_eq!(owner_of("ec.blur.gaussian/Soft"), Some("test.pack".to_string()), "a preset a plugin brings for another's effect is that plugin's");
        assert_eq!(owner_of("test.cat.glow/Mine"), None, "a preset the user saved is nobody's");
        assert!(named(&presets, "test.cat.glow/Calm")[0].category == GLOW);
        assert!(
            presets.iter().any(|item| item.owner.is_none() && !item.id.contains('/') && !item.category.is_empty()),
            "the app's own animation presets are listed"
        );
        dynamic::unregister(PROBE);
    }

    #[test]
    fn a_catalogue_preset_of_one_effect_is_applied_with_its_effect_in_one_undo_step() {
        use craft_plugin::doc_core::{DocEdit, DocMade, DocOp, DocValue, NodeRef};

        let mut doc = doc();
        register_glow();
        let (solid, null) = (doc.solid, doc.null);
        let presets = listed(&mut doc, &[CatalogueKind::Preset]);
        let calm = named(&presets, "test.cat.glow/Calm")[0].clone();
        let (effect, preset) = calm.id.split_once('/').unwrap();
        let apply_prop = calm.apply_prop.clone().expect("the entry names the property that applies it");
        let text = |text: &str| DocValue::Text(text.into());
        let with_preset = |layer: NodeRef, preset: &str| DocOp::Create {
            kind: motion::EFFECT.into(),
            parent: layer.into(),
            index: None,
            props: vec![("effect".into(), text(effect)), (apply_prop.as_str().into(), text(preset))],
        };
        let mut no_data = |_: &mut Session, _: Option<effectcraft_project::LayerId>, _: &str, _: Option<&[u8]>| Err("no plugin data in this test".to_string());
        let mut apply = |doc: &mut Doc, label: &str, ops: Vec<DocOp>| docs::edit(&mut doc.s, &DocEdit { label: label.into(), ops }, &mut no_data);
        let amount = |doc: &mut Doc, effect: NodeRef| match read(doc, DocRead::Get { node: effect, props: vec!["amount".into()], at: None }) {
            DocInfo::Values(values) => values,
            other => panic!("{other:?}"),
        };
        let steps = doc.s.history.undo.len();

        let made = apply(&mut doc, "Apply Calm", vec![with_preset(solid, preset), with_preset(null, preset)]).unwrap();
        let [DocMade::Node(on_solid), DocMade::Node(on_null)] = made[..] else { panic!("{made:?}") };
        for effect in [on_solid, on_null] {
            assert_eq!(amount(&mut doc, effect), vec![Some(DocValue::Number(2.0))], "the effect starts with the preset's values");
        }
        assert_eq!(doc.s.history.undo.len(), steps + 1, "both effects and their preset are one undo step");
        assert_eq!(doc.s.history.undo.last().map(|(label, _)| label.as_str()), Some("Apply Calm"));

        let plain = DocOp::Create { kind: motion::EFFECT.into(), parent: null.into(), index: None, props: vec![("effect".into(), text(effect))] };
        let again = DocOp::Set { node: craft_plugin::doc_core::Ref::Made { made: 0 }, prop: apply_prop.as_str().into(), value: text(preset) };
        let made = apply(&mut doc, "Calm Later", vec![plain, again]).unwrap();
        let DocMade::Node(later) = made[0] else { panic!("{made:?}") };
        assert_eq!(amount(&mut doc, later), vec![Some(DocValue::Number(2.0))], "an effect already there takes a preset too");

        let before = (doc.s.project.clone(), doc.s.history.undo.len());
        let refused = apply(&mut doc, "Apply Nothing", vec![with_preset(solid, "No Such Preset")]).unwrap_err();
        assert!(refused.contains("No Such Preset"), "{refused}");
        assert!(Arc::ptr_eq(&doc.s.project, &before.0) && doc.s.history.undo.len() == before.1, "an unknown preset leaves no effect behind");

        doc.s.execute("edit.undo", serde_json::json!({})).unwrap();
        doc.s.execute("edit.undo", serde_json::json!({})).unwrap();
        assert_eq!(docs::kind_of(&doc.s.project, on_solid), None, "one undo takes the effects of that edit off both layers");
        dynamic::unregister(PROBE);
    }

    #[test]
    fn a_catalogue_preset_of_one_effect_names_the_schema_property_that_applies_it() {
        let mut doc = doc();
        register_glow();
        let presets = listed(&mut doc, &[CatalogueKind::Preset]);
        let schema = docs::SchemaCache::default().schema();
        let effect = schema.kind(motion::EFFECT).unwrap();
        let calm = named(&presets, "test.cat.glow/Calm")[0];
        assert_eq!(calm.apply_prop.as_deref(), Some(docs::APPLY_PRESET), "the entry carries the engine's own name for it");
        let named_props: Vec<&str> = presets.iter().filter_map(|item| item.apply_prop.as_deref()).collect();
        assert!(!named_props.is_empty());
        for prop in named_props {
            assert!(effect.prop(prop).is_some_and(|prop| prop.writable && !prop.animatable), "`{prop}` is a writable property of an effect in the schema");
        }
        for item in &presets {
            assert_eq!(item.apply_prop.is_some(), item.id.contains('/'), "only a preset of one effect is applied by a property: {item:?}");
        }
        let others = listed(&mut doc, &[CatalogueKind::Effect, CatalogueKind::Command]);
        assert!(others.iter().all(|item| item.apply_prop.is_none()), "an effect or a command names none");
        dynamic::unregister(PROBE);
    }

    #[test]
    fn a_text_preset_in_the_catalogue_says_it_is_one_and_its_command_takes_the_rest_of_its_id() {
        let mut doc = doc();
        let presets = listed(&mut doc, &[CatalogueKind::Preset]);
        let text: Vec<&CatalogueItem> = presets.iter().filter(|item| item.category == "Text").collect();
        assert_eq!(text.len(), crate::commands::text_preset_list().len(), "every text animator preset is listed");
        assert!(text.iter().all(|item| item.id.starts_with(docs::TEXT_PRESET)), "{text:?}");
        assert!(presets.iter().all(|item| item.id.starts_with(docs::TEXT_PRESET) == (item.category == "Text")), "no other preset is marked as one");
        let typewriter = named(&presets, "text:typewriter")[0];
        let preset = typewriter.id.strip_prefix(docs::TEXT_PRESET).unwrap();

        let refused = doc.s.execute("anim.applyBuiltinPreset", serde_json::json!({"preset": preset})).unwrap_err().to_string();
        assert!(refused.contains("no animation preset"), "a text preset is not an animation preset: {refused}");
        let title = doc.s.execute("layer.newText", serde_json::json!({"text": "Title"})).unwrap()["layer"].as_u64().unwrap();
        doc.s.execute("layer.select", serde_json::json!({"layers": [title]})).unwrap();
        let animators =
            |doc: &Doc| doc.s.active_comp().unwrap().layer(effectcraft_project::LayerId(title)).unwrap().props.group("text/animators").unwrap().children.len();
        let before = animators(&doc);
        doc.s.execute("layer.applyTextPreset", serde_json::json!({"preset": preset})).unwrap();
        assert!(animators(&doc) > before, "the selected text layer has the preset's animators");
    }

    #[test]
    fn transitions_are_an_empty_list() {
        let mut doc = doc();
        assert_eq!(listed(&mut doc, &[CatalogueKind::Transition]), []);
        let with_effects = listed(&mut doc, &[CatalogueKind::Transition, CatalogueKind::Effect]);
        assert!(!with_effects.is_empty() && with_effects.iter().all(|item| item.kind == CatalogueKind::Effect));
    }
}

mod edits {
    use std::collections::BTreeMap;

    use craft_plugin::doc::BezierPath;
    use craft_plugin::doc_core::motion;
    use craft_plugin::doc_core::{DocEdit, DocInfo, DocMade, DocOp, DocRead, DocValue, Key, NodeRef, PropPath, Ref, Time};
    use effectcraft_keyframe::Keyframe;
    use effectcraft_project::{ItemId, LayerId};
    use effectcraft_time::Tick;
    use serde_json::json;

    use super::{Doc, doc, nodes, of_kind, values};
    use crate::docs::{self, ROOT};

    fn apply(doc: &mut Doc, label: &str, ops: Vec<DocOp>) -> Result<Vec<DocMade>, String> {
        let mut no_data = |_: &mut crate::Session, _: Option<LayerId>, _: &str, _: Option<&[u8]>| Err("no plugin data in this test".to_string());
        docs::edit(&mut doc.s, &DocEdit { label: label.into(), ops }, &mut no_data)
    }

    fn create(kind: &str, parent: impl Into<Ref>, props: Vec<(&str, DocValue)>) -> DocOp {
        DocOp::Create {
            kind: kind.into(),
            parent: parent.into(),
            index: None,
            props: props.into_iter().map(|(name, value)| (PropPath::from(name), value)).collect(),
        }
    }

    fn set(node: impl Into<Ref>, prop: &str, value: DocValue) -> DocOp {
        DocOp::Set { node: node.into(), prop: prop.into(), value }
    }

    fn text(text: &str) -> DocValue {
        DocValue::Text(text.into())
    }

    fn made(step: u32) -> Ref {
        Ref::Made { made: step }
    }

    fn key(time: f64, value: f64) -> Key {
        Key { time: Time::Seconds(time), value: DocValue::Number(value), more: BTreeMap::new() }
    }

    fn held(doc: &Doc, layer: NodeRef, prop: &str) -> Vec<Keyframe> {
        doc.s.active_comp().unwrap().layer(LayerId(layer.0)).unwrap().props.prop(prop).unwrap().keys.clone()
    }

    fn read_keys(doc: &mut Doc, node: NodeRef, prop: &str) -> Vec<Key> {
        match super::read(doc, DocRead::Keys { node, prop: prop.into() }) {
            DocInfo::Keys(keys) => keys,
            other => panic!("{other:?}"),
        }
    }

    fn in_layer(doc: &mut Doc, layer: NodeRef, change: impl FnOnce(&mut effectcraft_project::Layer)) {
        let comp = ItemId(doc.comp.0);
        doc.s
            .edit("Test", None, |project, _| {
                change(project.comp_mut(comp).unwrap().layer_mut(LayerId(layer.0)).unwrap());
                Ok(())
            })
            .unwrap();
    }

    fn layer_count(doc: &Doc) -> usize {
        doc.s.active_comp().unwrap().layers.len()
    }

    fn blurriness() -> &'static str {
        effectcraft_effects::find("ec.blur.gaussian").unwrap().params[0].id
    }

    #[test]
    fn a_doc_edit_is_one_undo_step() {
        let mut doc = doc();
        let (comp, solid) = (doc.comp, doc.solid);
        let (steps, layers) = (doc.s.history.undo.len(), layer_count(&doc));
        let ops = vec![
            create(motion::LAYER, comp, vec![("name", text("Pulse")), ("kind", DocValue::Enum("null".into()))]),
            create(motion::EFFECT, made(0), vec![("effect", text("ec.blur.gaussian"))]),
            DocOp::SetKeys { node: made(1), prop: blurriness().into(), keys: vec![key(0.0, 0.0), key(1.0, 20.0)], replace: true },
            set(made(0), "name", text("Pulse Rig")),
            set(solid, "parent", DocValue::Node(Some(made(0)))),
            set(solid, "transform/scale", DocValue::Point(vec![50.0, 50.0, 100.0])),
            create(motion::MARKER, comp, vec![("time", DocValue::Number(1.0)), ("comment", text("Hit"))]),
            create(motion::EXPRESSION, made(0), vec![("prop", text("transform/opacity")), ("text", text("50"))]),
            DocOp::Command { id: "comp.info".into(), params: json!({}) },
        ];
        let results = apply(&mut doc, "Pulse: Keyframes", ops).unwrap();
        let (DocMade::Node(rig), DocMade::Node(blur)) = (&results[0], &results[1]) else { panic!("{results:?}") };
        assert!(matches!(results[8], DocMade::Command(_)) && results[3] == DocMade::Nothing && results.len() == 9, "{results:?}");
        assert_eq!(docs::kind_of(&doc.s.project, *blur), Some(motion::EFFECT));
        assert_eq!(values(&mut doc, *rig, &["name"], None), vec![Some(text("Pulse Rig"))]);
        assert_eq!(values(&mut doc, solid, &["parent"], None), vec![Some(DocValue::Node(Some((*rig).into())))]);
        let DocInfo::Keys(keys) = super::read(&mut doc, DocRead::Keys { node: *blur, prop: blurriness().into() }) else { panic!("keys") };
        assert_eq!(keys.iter().map(|key| key.value.clone()).collect::<Vec<_>>(), [DocValue::Number(0.0), DocValue::Number(20.0)]);
        let under_rig = nodes(&mut doc, DocRead::Children { node: *rig });
        assert_eq!((of_kind(&under_rig, motion::EFFECT), of_kind(&under_rig, motion::EXPRESSION).len()), (vec![*blur], 1));
        assert_eq!(layer_count(&doc), layers + 1);

        assert_eq!(doc.s.history.undo.len(), steps + 1, "nine steps are one undo step");
        assert_eq!(doc.s.history.undo.last().map(|(label, _)| label.as_str()), Some("Pulse: Keyframes"));
        doc.s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(layer_count(&doc), layers);
        assert_eq!(docs::kind_of(&doc.s.project, *rig), None, "one undo takes the layer, its effect, the keys, the marker and the expression");
        assert_ne!(values(&mut doc, solid, &["parent"], None), vec![Some(DocValue::Node(Some((*rig).into())))]);
    }

    #[test]
    fn a_failing_step_rolls_back_and_leaves_no_layer() {
        let mut doc = doc();
        let (comp, solid) = (doc.comp, doc.solid);
        let before = (doc.s.project.clone(), doc.s.history.undo.len(), layer_count(&doc));
        let ops = vec![
            create(motion::LAYER, comp, vec![("name", text("Half Made")), ("kind", DocValue::Enum("null".into()))]),
            set(solid, "name", text("Renamed")),
            set(NodeRef(987_654), "name", text("Ghost")),
        ];
        let error = apply(&mut doc, "Half", ops).unwrap_err();
        assert!(error.starts_with("step 2:"), "{error}");
        assert!(std::sync::Arc::ptr_eq(&doc.s.project, &before.0), "the project is the one from before the edit");
        assert_eq!((doc.s.history.undo.len(), layer_count(&doc)), (before.1, before.2));
        assert_eq!(values(&mut doc, solid, &["name"], None), vec![Some(text("Box"))]);
    }

    #[test]
    fn schema_round_trips_get_after_set_for_every_writable_prop() {
        const SET_WHEN_MADE: [&str; 4] = ["kind", "solid_colour", "solid_size", "footage"];
        let mut doc = doc();
        let (comp, solid, null) = (doc.comp, doc.solid, doc.null);
        let under = nodes(&mut doc, DocRead::Children { node: solid });
        let (effect, mask, expression) = (of_kind(&under, motion::EFFECT)[0], of_kind(&under, motion::MASK)[0], of_kind(&under, motion::EXPRESSION)[0]);
        let curve = BezierPath { vertices: vec![[4.0, 4.0], [40.0, 4.0], [22.0, 30.0]], ins: vec![[-3.0, 0.0]; 3], outs: vec![[3.0, 0.0]; 3], closed: true };
        let sample = |name: &str, kind: &str| match (kind, name) {
            (_, "name") => text("Renamed"),
            (motion::LAYER, "parent") => DocValue::Node(Some(null.into())),
            (motion::MASK, "path") => DocValue::Path(curve.clone()),
            (motion::MASK, "points") => DocValue::List(curve.vertices.iter().map(|vertex| DocValue::Point(vertex.to_vec())).collect()),
            (motion::MASK, "inverted") => DocValue::Bool(true),
            (motion::MASK, "mode") => DocValue::Enum("subtract".into()),
            (motion::MASK, "feather") => DocValue::Point(vec![6.0, 2.0]),
            (motion::MASK, "expansion") => DocValue::Number(3.0),
            (motion::MASK, "opacity") => DocValue::Number(0.5),
            (motion::EXPRESSION, "text") => text("time * 20"),
            (motion::EXPRESSION, "prop") => text("transform/rotation"),
            (motion::COMP, "size") => DocValue::Point(vec![80.0, 40.0]),
            (motion::COMP, "frame_rate") => DocValue::Number(24.0),
            (motion::COMP, "duration") => DocValue::Number(3.0),
            (motion::COMP, "background") => DocValue::Color([0.25, 0.5, 0.75, 1.0]),
            other => panic!("no sample for {other:?}"),
        };
        let schema = docs::SchemaCache::default().schema();
        let mut checked = 0;
        for (node, kind) in [(solid, motion::LAYER), (mask, motion::MASK), (expression, motion::EXPRESSION), (comp, motion::COMP)] {
            let props = schema.kind(kind).unwrap().props.clone();
            for prop in props.iter().filter(|prop| prop.writable && prop.name != "transform" && !SET_WHEN_MADE.contains(&prop.name.as_str())) {
                let made_with = [(motion::EXPRESSION, "prop"), (motion::MASK, "points"), (motion::LAYER, "source")];
                if made_with.contains(&(kind, prop.name.as_str())) {
                    continue;
                }
                let value = sample(&prop.name, kind);
                apply(&mut doc, "Set", vec![set(node, &prop.name, value.clone())]).unwrap_or_else(|error| panic!("{kind}.{}: {error}", prop.name));
                assert_eq!(values(&mut doc, node, &[prop.name.as_str()], None), vec![Some(value)], "{kind}.{}", prop.name);
                checked += 1;
            }
        }
        let transform = [("anchor", vec![1.0, 2.0, 0.0]), ("position", vec![10.0, 20.0, 0.0]), ("scale", vec![50.0, 60.0, 100.0])];
        for (name, point) in transform {
            let path = format!("transform/{name}");
            apply(&mut doc, "Set", vec![set(null, &path, DocValue::Point(point.clone()))]).unwrap();
            assert_eq!(values(&mut doc, null, &[path.as_str()], None), vec![Some(DocValue::Point(point))], "{path}");
            checked += 1;
        }
        apply(&mut doc, "Set", vec![set(null, "transform/opacity", DocValue::Number(40.0))]).unwrap();
        assert_eq!(values(&mut doc, null, &["transform/opacity"], None), vec![Some(DocValue::Number(40.0))]);
        let Some(Some(DocValue::Struct(params))) = values(&mut doc, effect, &[], None).pop() else { panic!("the effect's parameters") };
        for (name, held) in params {
            let Some(spec) = schema.kind(motion::EFFECT).unwrap().prop(&name) else { continue };
            let value = match held {
                DocValue::Number(number) => DocValue::Number(number + 7.0),
                DocValue::Bool(flag) => DocValue::Bool(!flag),
                DocValue::Int(choice) => DocValue::Int(1 - choice.min(1)),
                other => other,
            };
            assert!(spec.writable);
            apply(&mut doc, "Set", vec![set(effect, &name, value.clone())]).unwrap_or_else(|error| panic!("effect.{name}: {error}"));
            assert_eq!(values(&mut doc, effect, &[name.as_str()], None), vec![Some(value)], "effect.{name}");
            checked += 1;
        }
        assert!(checked > 16, "{checked} properties were set and read back");
        let made_with = vec![
            ("kind", DocValue::Enum("solid".into())),
            ("solid_colour", DocValue::Color([0.25, 0.5, 0.75, 1.0])),
            ("solid_size", DocValue::Point(vec![20.0, 10.0])),
        ];
        let plate = apply(&mut doc, "Plate", vec![create(motion::LAYER, comp, made_with.clone())]).unwrap();
        let DocMade::Node(plate) = plate[0] else { panic!("{plate:?}") };
        let names: Vec<&str> = made_with.iter().map(|(name, _)| *name).collect();
        assert_eq!(values(&mut doc, plate, &names, None), made_with.into_iter().map(|(_, value)| Some(value)).collect::<Vec<_>>());
        for fixed in SET_WHEN_MADE {
            assert!(apply(&mut doc, "Set", vec![set(solid, fixed, text("x"))]).is_err(), "`{fixed}` is set when the layer is made, and says so");
        }
    }

    #[test]
    fn keys_are_added_replaced_and_removed_and_a_layer_is_duplicated_and_deleted() {
        let mut doc = doc();
        let solid = doc.solid;
        let opacity = |doc: &mut Doc| match super::read(doc, DocRead::Keys { node: solid, prop: "transform/opacity".into() }) {
            DocInfo::Keys(keys) => keys.iter().filter_map(motion::motion_key).map(|key| key.time).collect::<Vec<_>>(),
            other => panic!("{other:?}"),
        };
        let keys = |keys: Vec<Key>, replace| DocOp::SetKeys { node: solid.into(), prop: "transform/opacity".into(), keys, replace };
        apply(&mut doc, "Add", vec![keys(vec![key(1.0, 50.0)], false)]).unwrap();
        assert_eq!(opacity(&mut doc), [0.0, 1.0, 2.0]);
        apply(&mut doc, "Remove", vec![DocOp::RemoveKeys { node: solid.into(), prop: "transform/opacity".into(), times: vec![Time::Seconds(2.0)] }]).unwrap();
        assert_eq!(opacity(&mut doc), [0.0, 1.0]);
        assert!(
            apply(&mut doc, "Remove", vec![DocOp::RemoveKeys { node: solid.into(), prop: "transform/opacity".into(), times: vec![Time::Seconds(9.0)] }])
                .is_err()
        );
        apply(&mut doc, "Replace", vec![keys(vec![key(3.0, 10.0)], true)]).unwrap();
        assert_eq!(opacity(&mut doc), [3.0]);

        let layers = layer_count(&doc);
        let copied = apply(&mut doc, "Copy", vec![DocOp::Duplicate { node: solid.into(), deep: true }]).unwrap();
        let DocMade::Node(copy) = copied[0] else { panic!("{copied:?}") };
        assert_eq!((layer_count(&doc), docs::kind_of(&doc.s.project, copy)), (layers + 1, Some(motion::LAYER)));
        let null = doc.null;
        apply(&mut doc, "Delete", vec![DocOp::Delete { node: copy.into() }, DocOp::Select { nodes: vec![null.into()] }]).unwrap();
        assert_eq!((layer_count(&doc), docs::kind_of(&doc.s.project, copy)), (layers, None));
        assert_eq!(of_kind(&nodes(&mut doc, DocRead::Selection), motion::LAYER), [doc.null]);
    }

    #[test]
    fn shape_content_is_made_keyed_moved_and_deleted() {
        let mut doc = doc();
        let comp = doc.comp;
        let curve = BezierPath { vertices: vec![[0.0, 0.0], [30.0, 0.0], [15.0, 20.0]], ins: vec![[0.0; 2]; 3], outs: vec![[0.0; 2]; 3], closed: true };
        let blue = DocValue::Color([0.0, 0.5, 1.0, 1.0]);
        let ops = vec![
            create(motion::LAYER, comp, vec![("name", text("Mark")), ("kind", DocValue::Enum("shape".into()))]),
            create(motion::SHAPE_GROUP, made(0), vec![("name", text("Badge"))]),
            create(motion::SHAPE_PATH, made(1), vec![("path", DocValue::Path(curve.clone()))]),
            create(motion::SHAPE_FILL, made(1), vec![("color", blue.clone())]),
            create(motion::SHAPE_STROKE, made(0), vec![("width", DocValue::Number(6.0))]),
            DocOp::SetKeys { node: made(4), prop: "width".into(), keys: vec![key(0.0, 2.0), key(1.0, 8.0)], replace: true },
            DocOp::Move { node: made(4), parent: made(1), index: Some(0) },
        ];
        let results = apply(&mut doc, "Badge", ops).unwrap();
        let [DocMade::Node(layer), DocMade::Node(group), DocMade::Node(path), DocMade::Node(fill), DocMade::Node(stroke), ..] = results[..] else {
            panic!("{results:?}")
        };
        let inside: Vec<NodeRef> = nodes(&mut doc, DocRead::Children { node: group }).iter().map(|node| node.node).collect();
        assert_eq!(inside, [stroke, path, fill], "the stroke moved to the front of the group");
        assert_eq!(values(&mut doc, group, &["name"], None), vec![Some(text("Badge"))]);
        assert_eq!(values(&mut doc, path, &["path"], None), vec![Some(DocValue::Path(curve))]);
        assert_eq!(values(&mut doc, fill, &["color"], None), vec![Some(blue)]);
        let DocInfo::Keys(keys) = super::read(&mut doc, DocRead::Keys { node: stroke, prop: "width".into() }) else { panic!("keys") };
        assert_eq!(keys.len(), 2);

        assert!(apply(&mut doc, "Loop", vec![DocOp::Move { node: group.into(), parent: group.into(), index: None }]).is_err());
        assert_eq!(docs::kind_of(&doc.s.project, group), Some(motion::SHAPE_GROUP), "a refused move leaves the group where it was");
        apply(&mut doc, "Clear", vec![DocOp::Delete { node: group.into() }]).unwrap();
        assert_eq!((docs::kind_of(&doc.s.project, group), docs::kind_of(&doc.s.project, fill)), (None, None));
        assert_eq!(docs::kind_of(&doc.s.project, layer), Some(motion::LAYER));
    }

    #[test]
    fn folders_and_compositions_are_made_and_moved_and_a_layer_takes_another_source() {
        let mut doc = doc();
        let (comp, solid) = (doc.comp, doc.solid);
        let inner = vec![
            ("name", text("Inner")),
            ("size", DocValue::Point(vec![32.0, 18.0])),
            ("frame_rate", DocValue::Number(24.0)),
            ("duration", DocValue::Number(2.0)),
        ];
        let ops = vec![
            create(motion::FOLDER, ROOT, vec![("name", text("Shots"))]),
            create(motion::COMP, made(0), inner.clone()),
            DocOp::Move { node: comp.into(), parent: made(0), index: None },
            set(solid, "source", DocValue::Node(Some(made(1)))),
        ];
        let results = apply(&mut doc, "Organise", ops).unwrap();
        let (DocMade::Node(folder), DocMade::Node(nested)) = (&results[0], &results[1]) else { panic!("{results:?}") };
        let (folder, nested) = (*folder, *nested);
        let held = of_kind(&nodes(&mut doc, DocRead::Children { node: folder }), motion::COMP);
        assert!(held.contains(&comp) && held.contains(&nested) && held.len() == 2, "{held:?}");
        assert!(nodes(&mut doc, DocRead::Children { node: ROOT }).iter().all(|node| node.kind != motion::COMP));
        let names: Vec<&str> = inner.iter().map(|(name, _)| *name).collect();
        assert_eq!(values(&mut doc, nested, &names, None), inner.into_iter().map(|(_, value)| Some(value)).collect::<Vec<_>>());
        assert_eq!(values(&mut doc, solid, &["source"], None), vec![Some(DocValue::Node(Some(nested.into())))]);
        assert_eq!(of_kind(&nodes(&mut doc, DocRead::Find { kind: Some(motion::COMP.into()), under: None, where_: None }), motion::COMP).len(), 2);
        let DocInfo::Node(Some(active)) = super::read(&mut doc, DocRead::Active) else { panic!("active") };
        assert_eq!(active.node, comp, "making a composition does not open it");

        let copied = apply(&mut doc, "Copy", vec![DocOp::Duplicate { node: nested.into(), deep: true }]).unwrap();
        let DocMade::Node(copy) = copied[0] else { panic!("{copied:?}") };
        assert_eq!(docs::kind_of(&doc.s.project, copy), Some(motion::COMP));
        let ops = vec![DocOp::Move { node: comp.into(), parent: ROOT.into(), index: None }, DocOp::Delete { node: folder.into() }];
        apply(&mut doc, "Tidy", ops).unwrap();
        assert_eq!((docs::kind_of(&doc.s.project, folder), docs::kind_of(&doc.s.project, nested)), (None, None), "a folder goes with what it holds");
        assert_eq!(docs::kind_of(&doc.s.project, comp), Some(motion::COMP));
    }

    #[test]
    fn a_layer_moves_within_its_composition_and_not_into_another() {
        let mut doc = doc();
        let (solid, null) = (doc.solid, doc.null);
        let comp = doc.comp;
        let index = |doc: &mut Doc, node| match values(doc, node, &["index"], None).pop() {
            Some(Some(DocValue::Int(index))) => index,
            other => panic!("{other:?}"),
        };
        apply(&mut doc, "Front", vec![DocOp::Move { node: solid.into(), parent: comp.into(), index: Some(0) }]).unwrap();
        assert!(index(&mut doc, solid) < index(&mut doc, null));
        apply(&mut doc, "Back", vec![DocOp::Move { node: solid.into(), parent: comp.into(), index: None }]).unwrap();
        assert!(index(&mut doc, solid) > index(&mut doc, null));
        assert_eq!(index(&mut doc, solid), layer_count(&doc) as i64);

        let made = apply(&mut doc, "Other", vec![create(motion::COMP, ROOT, vec![("name", text("Other"))])]).unwrap();
        let DocMade::Node(other) = made[0] else { panic!("{made:?}") };
        assert!(apply(&mut doc, "Across", vec![DocOp::Move { node: solid.into(), parent: other.into(), index: None }]).is_err());
        assert_eq!(index(&mut doc, solid), layer_count(&doc) as i64);
    }

    #[test]
    fn a_keys_ease_influence_is_percent() {
        let mut doc = doc();
        let solid = doc.solid;
        let pair = |first: DocValue, second: DocValue| DocValue::List(vec![first, second]);
        let mut eased = key(1.0, 50.0);
        eased.more.insert("interp".into(), pair(DocValue::Enum("bezier".into()), DocValue::Enum("bezier".into())));
        eased.more.insert("ease".into(), DocValue::List(vec![pair(DocValue::Point(vec![0.0, 75.0]), DocValue::Point(vec![0.0, 25.0]))]));
        let keys = DocOp::SetKeys { node: solid.into(), prop: "transform/opacity".into(), keys: vec![eased.clone()], replace: false };
        apply(&mut doc, "Ease", vec![keys]).unwrap();

        let stored = held(&doc, solid, "transform/opacity").into_iter().find(|key| key.time == Tick::from_seconds_f64(1.0)).unwrap();
        let (coming, going) = (stored.in_ease[0].influence, stored.out_ease[0].influence);
        assert!((coming - 0.75).abs() < 1e-9 && (going - 0.25).abs() < 1e-9, "the project keeps a fraction: {coming} {going}");
        let read = read_keys(&mut doc, solid, "transform/opacity").into_iter().find(|key| key.time == Time::Seconds(1.0)).unwrap();
        assert_eq!(read.more.get("ease"), eased.more.get("ease"), "and it is read back in percent");
    }

    #[test]
    fn key_times_are_composition_seconds_whatever_the_layers_start() {
        let mut doc = doc();
        let solid = doc.solid;
        in_layer(&mut doc, solid, |layer| layer.start_time = Tick::from_seconds_f64(1.0));
        let read = |doc: &mut Doc| read_keys(doc, solid, "transform/opacity").iter().map(|key| key.time).collect::<Vec<_>>();
        let own = |doc: &Doc| held(doc, solid, "transform/opacity").iter().map(|key| key.time.seconds()).collect::<Vec<_>>();
        assert_eq!(read(&mut doc), [Time::Seconds(1.0), Time::Seconds(3.0)], "a layer that starts a second in has its keys a second later");

        let keys = DocOp::SetKeys { node: solid.into(), prop: "transform/opacity".into(), keys: vec![key(2.0, 50.0)], replace: false };
        apply(&mut doc, "Add", vec![keys]).unwrap();
        assert_eq!(own(&doc), [0.0, 1.0, 2.0], "a key asked for at two seconds of the composition is one second into the layer");
        assert_eq!(read(&mut doc), [Time::Seconds(1.0), Time::Seconds(2.0), Time::Seconds(3.0)]);
        let gone = DocOp::RemoveKeys { node: solid.into(), prop: "transform/opacity".into(), times: vec![Time::Seconds(3.0)] };
        apply(&mut doc, "Remove", vec![gone]).unwrap();
        assert_eq!(own(&doc), [0.0, 1.0]);
    }

    #[test]
    fn rewritten_keys_keep_their_roving_label_mute_and_spatial_tangents() {
        let mut doc = doc();
        let solid = doc.solid;
        for (time, x) in [(0, 10), (1, 30), (2, 50)] {
            doc.s.execute_checked("prop.addKey", json!({"layer": solid.0, "path": "transform/position", "time": time, "value": [x, 18, 0]})).unwrap();
        }
        in_layer(&mut doc, solid, |layer| {
            let middle = &mut layer.props.find_mut(layer.props.prop("transform/position").unwrap().uid).unwrap().keys[1];
            (middle.roving, middle.label, middle.muted) = (true, 3, true);
            (middle.spatial_in, middle.spatial_out, middle.spatial_auto) = ([-4.0, 2.0, 0.0], [4.0, -2.0, 0.0], false);
        });
        let kept = |doc: &Doc| {
            let middle = held(doc, solid, "transform/position").remove(1);
            (middle.roving, middle.label, middle.muted, middle.spatial_in, middle.spatial_out, middle.spatial_auto)
        };
        let before = kept(&doc);

        let mut keys = read_keys(&mut doc, solid, "transform/position");
        assert!(keys[1].more.contains_key("spatial") && keys[1].more.get("roving") == Some(&DocValue::Bool(true)), "{:?}", keys[1].more);
        assert!(!keys[0].more.contains_key("spatial"), "tangents the app works out are not given as the key's own");
        for key in &mut keys {
            key.value = DocValue::Point(vec![64.0, 18.0, 0.0]);
        }
        let rewrite = |keys: Vec<Key>| DocOp::SetKeys { node: solid.into(), prop: "transform/position".into(), keys, replace: true };
        apply(&mut doc, "Rewrite", vec![rewrite(keys.clone())]).unwrap();
        assert_eq!(kept(&doc), before);
        assert!(held(&doc, solid, "transform/position").iter().all(|key| key.value == effectcraft_keyframe::Value::Vec3([64.0, 18.0, 0.0])));

        keys[1].more.remove("spatial");
        apply(&mut doc, "Rewrite", vec![rewrite(keys)]).unwrap();
        assert_eq!(kept(&doc), before, "a key written without tangents keeps the ones it had");
    }

    #[test]
    fn a_key_on_a_stretched_offset_layer_is_read_per_composition_second_with_what_the_app_knows_of_it() {
        let mut doc = doc();
        let solid = doc.solid;
        for (time, x) in [(0, 10), (1, 30), (2, 50)] {
            doc.s.execute_checked("prop.addKey", json!({"layer": solid.0, "path": "transform/position", "time": time, "value": [x, 18, 0]})).unwrap();
        }
        in_layer(&mut doc, solid, |layer| {
            let keys = &mut layer.props.find_mut(layer.props.prop("transform/position").unwrap().uid).unwrap().keys;
            keys[1].auto_bezier = true;
            (keys[0].out_interp, keys[0].in_ease, keys[0].out_ease) =
                (effectcraft_keyframe::Interp::Bezier, vec![Default::default()], vec![Default::default()]);
            keys[0].out_ease[0].speed = 12.0;
        });
        let stored = held(&doc, solid, "transform/position");
        let seconds = |key: &Key| match key.time {
            Time::Seconds(seconds) => seconds,
            other => panic!("{other:?}"),
        };
        let out_speed = |key: &Key| motion::motion_key(key).unwrap().ease[0][1].speed;
        let plain = read_keys(&mut doc, solid, "transform/position");
        let plain_info: Vec<motion::KeyInfo> = plain.iter().map(motion::key_info).collect();
        assert!(plain_info.iter().all(|info| info.spatial), "position moves along a path");
        assert!(plain_info[0].path_length.is_some_and(|length| length > 0.0) && plain_info[2].path_length.is_none(), "{plain_info:?}");
        assert!(plain_info[0].auto_ease.is_none() && plain_info[2].auto_ease.is_none(), "only a key between two others plays an automatic ease");
        let auto = plain_info[1].auto_ease.clone().expect("the middle key's ease is automatic");
        assert_eq!(auto.len(), 1, "one ease for the whole path");
        assert!(auto[0][0].speed > 0.0 && auto[0][0].influence > 1.0, "{auto:?}");
        assert!(read_keys(&mut doc, solid, "transform/opacity").iter().all(|key| motion::key_info(key) == motion::KeyInfo::default()));

        in_layer(&mut doc, solid, |layer| (layer.start_time, layer.stretch) = (Tick::from_seconds_f64(1.0), 200.0));
        let slow = read_keys(&mut doc, solid, "transform/position");
        let slow_info: Vec<motion::KeyInfo> = slow.iter().map(motion::key_info).collect();
        for (slow, plain) in slow.iter().zip(&plain) {
            assert!((seconds(slow) - (1.0 + 2.0 * seconds(plain))).abs() < 1e-9, "a key is where the stretched layer plays it");
        }
        let slow_auto = slow_info[1].auto_ease.clone().unwrap();
        assert!((slow_auto[0][1].speed - auto[0][1].speed / 2.0).abs() < 1e-9, "at half the pace the path is crossed at half the speed");
        assert!((slow_auto[0][1].influence - auto[0][1].influence).abs() < 1e-9);
        assert!((out_speed(&slow[0]) - out_speed(&plain[0]) / 2.0).abs() < 1e-9);
        assert_eq!(slow_info[0].path_length, plain_info[0].path_length, "the path is as long as it was");

        let rewrite = DocOp::SetKeys { node: solid.into(), prop: "transform/position".into(), keys: slow, replace: true };
        apply(&mut doc, "Rewrite", vec![rewrite]).unwrap();
        let after = held(&doc, solid, "transform/position");
        assert_eq!(after.iter().map(|key| key.time).collect::<Vec<_>>(), stored.iter().map(|key| key.time).collect::<Vec<_>>());
        assert!((after[0].out_ease[0].speed - stored[0].out_ease[0].speed).abs() < 1e-9, "keys written back as read are the keys the layer had");
    }
}
