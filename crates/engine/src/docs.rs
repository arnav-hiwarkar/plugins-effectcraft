//! The open project as the plugin kit's document protocol sees it: a tree of nodes (project, folders, footage,
//! comps, layers, effects, masks, markers, expressions, shape groups, paths, fills and strokes) whose numbers
//! are the project's own ids, read from the project and edited through the engine's commands as one batch.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError};

use craft_plugin::KeyTarget;
use craft_plugin::doc::BezierPath;
use craft_plugin::doc_core::motion;
use craft_plugin::doc_core::{
    CatalogueItem, CatalogueKind, DocInfo, DocRead, DocValue, Filter, Key, NodeInfo, NodeRef, PropPath, PropSpec, PropType, Schema, Seg, Time, Unit,
};
use effectcraft_keyframe::{Interp, Value};
use effectcraft_project::{GroupKind, Item, ItemId, ItemKind, Layer, LayerId, LayerSource, Marker, ParamUi, Project, PropGroup, Property};

use crate::Session;

mod edit;

pub use edit::{DataWriter, edit};

/// The project itself. Every other node carries the id the project gave it, and ids start above zero.
pub const ROOT: NodeRef = NodeRef(0);
const MARKER: u64 = 1 << 62;
const EXPRESSION: u64 = 1 << 61;
const PLACE_BITS: u32 = 16;

fn marker_node(owner: u64, place: usize) -> NodeRef {
    NodeRef(MARKER | owner << PLACE_BITS | place as u64 & ((1 << PLACE_BITS) - 1))
}

fn number(unit: Unit) -> PropType {
    PropType::Number { unit }
}

/// Written on an effect, the name of one of its presets (the `<name>` of a catalogue preset `<effect>/<name>`):
/// the effect's parameters take the preset's values. It is never read back. A plugin does not copy this name: the
/// catalogue gives it as the `apply_prop` of every such preset.
pub const APPLY_PRESET: &str = "apply_preset";
/// How the catalogue's id of a text animator preset starts. What follows is the preset `layer.applyTextPreset`
/// takes; an animation preset, which `anim.applyBuiltinPreset` takes, has its plain id.
pub const TEXT_PRESET: &str = "text:";
const TRANSFORM: [(&str, u8); 3] = [("anchor", 3), ("position", 3), ("scale", 3)];
const SEPARATED: [&str; 3] = ["positionX", "positionY", "positionZ"];
const ANGLES: [&str; 5] = ["rotation", "rotationX", "rotationY", "skew", "skewAxis"];

/// A property path as the project writes it: ids joined by `/`, a listed child as `#<its place>`.
fn id_path(path: &PropPath) -> String {
    let step = |seg: &Seg| match seg {
        Seg::Name(name) => name.clone(),
        Seg::Index(place) => format!("#{place}"),
    };
    path.0.iter().map(step).collect::<Vec<_>>().join("/")
}

/// Where the property `uid` is under `group`, as [`id_path`] writes it.
fn place_of(group: &PropGroup, uid: u64) -> Option<String> {
    let listed = group.groups().any(|child| matches!(child.kind, GroupKind::Indexed | GroupKind::Mask { .. } | GroupKind::Effect { .. }));
    group.children.iter().enumerate().find_map(|(place, node)| match node {
        effectcraft_project::Node::Prop(prop) => (prop.uid == uid).then(|| prop.match_id.clone()),
        effectcraft_project::Node::Group(child) => {
            let rest = place_of(child, uid)?;
            Some(if listed { format!("#{}/{rest}", place + 1) } else { format!("{}/{rest}", child.match_id) })
        }
    })
}

/// The type the document protocol gives a parameter drawn as `ui`; `None` for one it cannot carry.
fn param_type(ui: &ParamUi, value: &Value) -> Option<PropType> {
    Some(match (ui, value) {
        (ParamUi::Popup { .. }, _) | (_, Value::Enum(_)) => PropType::Int,
        (_, Value::Scalar(_)) => number(Unit::Plain),
        (_, Value::Vec2(_)) => PropType::Point(2),
        (_, Value::Vec3(_)) => PropType::Point(3),
        (_, Value::Color(_)) => PropType::Color,
        (_, Value::Bool(_)) => PropType::Bool,
        (_, Value::Str(_)) => PropType::Text,
        (_, Value::Path(_)) => PropType::Path,
        (_, Value::Layer(_)) => PropType::Ref(motion::LAYER.into()),
        (_, Value::Text(_) | Value::Gradient(_)) => return None,
    })
}

#[derive(Clone, Default)]
pub struct SchemaCache(Arc<Mutex<Option<((u64, u64), Arc<Schema>)>>>);

impl SchemaCache {
    /// What EffectCraft's documents are made of: the motion family, a layer's transform, and every parameter of
    /// every effect the app can run now. Two effects that give one parameter name different types keep the first.
    /// It is built again when an effect is registered or leaves, so a plug-in's effect is in it once it is loaded.
    pub fn schema(&self, effects: &effectcraft_effects::Effects) -> Arc<Schema> {
        let now = (effects.id(), effects.generation());
        let mut built = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        match &*built {
            Some((at, schema)) if *at == now => schema.clone(),
            _ => {
                let schema = Arc::new(build_schema(effects));
                *built = Some((now, schema.clone()));
                schema
            }
        }
    }
}

fn build_schema(effects: &effectcraft_effects::Effects) -> Schema {
    let mut schema = motion::schema("effectcraft");
    let animated = |name: &str, ty: PropType| PropSpec::new(name, ty).animatable();
    let mut transform: Vec<PropSpec> = TRANSFORM.iter().map(|(name, size)| animated(name, PropType::Point(*size))).collect();
    transform.extend(SEPARATED.iter().map(|name| animated(name, number(Unit::Pixels))));
    transform.extend(ANGLES.iter().map(|name| animated(name, number(Unit::Degrees))));
    transform.extend([animated("orientation", PropType::Point(3)), animated("opacity", number(Unit::Percent))]);
    let mut params: Vec<PropSpec> = Vec::new();
    for spec in effects.all() {
        for param in &spec.params {
            let Some(ty) = param_type(&param.ui, &param.default) else { continue };
            if !params.iter().any(|known| known.name == param.id) {
                params.push(animated(param.id, ty));
            }
        }
    }
    for kind in &mut schema.kinds {
        match kind.name.as_str() {
            motion::LAYER => kind.props.push(PropSpec::new("transform", PropType::Struct(transform.clone())).writable()),
            motion::EFFECT => {
                kind.props.push(PropSpec::new(APPLY_PRESET, PropType::Text).writable());
                kind.props.extend(params.iter().filter(|param| !matches!(param.name.as_str(), "effect" | "uid" | APPLY_PRESET)).cloned());
            }
            _ => {}
        }
    }
    schema
}

/// A node of the open project.
pub(crate) enum Found<'a> {
    Project,
    Folder(&'a Item),
    Footage(&'a Item),
    Comp(&'a Item),
    Layer(ItemId, &'a Layer),
    Effect(&'a Layer, &'a PropGroup),
    Mask(&'a Layer, &'a PropGroup),
    Expression(&'a Layer, &'a Property),
    Marker(Option<(ItemId, &'a Layer)>, &'a Marker),
    Shape(&'a Layer, &'a PropGroup, &'static str),
}

impl Found<'_> {
    pub(crate) fn kind(&self) -> &'static str {
        match self {
            Found::Project => motion::PROJECT,
            Found::Folder(_) => motion::FOLDER,
            Found::Footage(_) => motion::FOOTAGE,
            Found::Comp(_) => motion::COMP,
            Found::Layer(..) => motion::LAYER,
            Found::Effect(..) => motion::EFFECT,
            Found::Mask(..) => motion::MASK,
            Found::Expression(..) => motion::EXPRESSION,
            Found::Marker(..) => motion::MARKER,
            Found::Shape(_, _, kind) => kind,
        }
    }
}

/// The kind of a shape layer's content item, for the four the motion family names.
fn shape_kind(item: &PropGroup) -> Option<&'static str> {
    Some(match item.match_id.as_str() {
        "group" => motion::SHAPE_GROUP,
        "path" => motion::SHAPE_PATH,
        "fill" => motion::SHAPE_FILL,
        "stroke" => motion::SHAPE_STROKE,
        _ => return None,
    })
}

fn shapes(contents: Option<&PropGroup>) -> impl Iterator<Item = NodeInfo> {
    contents.into_iter().flat_map(|contents| contents.groups()).filter_map(|item| Some(info(NodeRef(item.uid), shape_kind(item)?)))
}

/// The shape group that holds the item `uid` under `contents`: `Some(None)` when the contents hold it themselves.
fn holder(contents: &PropGroup, uid: u64) -> Option<Option<u64>> {
    contents.groups().find_map(|item| {
        if item.uid == uid {
            return Some(None);
        }
        let inner = holder(item.sub("contents")?, uid)?;
        Some(Some(inner.unwrap_or(item.uid)))
    })
}

fn layers(project: &Project) -> impl Iterator<Item = (ItemId, &Layer)> {
    project.comps().flat_map(|(comp, found)| found.layers.iter().map(move |layer| (*comp, layer)))
}

fn item(found: &Item) -> Found<'_> {
    match found.kind {
        ItemKind::Folder => Found::Folder(found),
        ItemKind::Comp(_) => Found::Comp(found),
        ItemKind::Footage(_) | ItemKind::Solid(_) => Found::Footage(found),
    }
}

pub(crate) fn find(project: &Project, node: NodeRef) -> Option<Found<'_>> {
    if node == ROOT {
        return Some(Found::Project);
    }
    if node.0 & MARKER != 0 {
        let (owner, place) = ((node.0 & !MARKER) >> PLACE_BITS, (node.0 & ((1 << PLACE_BITS) - 1)) as usize);
        if let Some(ItemKind::Comp(comp)) = project.items.get(&ItemId(owner)).map(|item| &item.kind) {
            return comp.markers.get(place).map(|marker| Found::Marker(None, marker));
        }
        let (comp, layer) = layers(project).find(|(_, layer)| layer.id.0 == owner)?;
        return layer.markers.get(place).map(|marker| Found::Marker(Some((comp, layer)), marker));
    }
    if node.0 & EXPRESSION != 0 {
        let uid = node.0 & !EXPRESSION;
        return layers(project).find_map(|(_, layer)| {
            let driven = layer.props.find(uid).filter(|prop| prop.expr.is_some())?;
            Some(Found::Expression(layer, driven))
        });
    }
    if let Some(found) = project.items.get(&ItemId(node.0)) {
        return Some(item(found));
    }
    layers(project).find_map(|(comp, layer)| {
        if layer.id.0 == node.0 {
            return Some(Found::Layer(comp, layer));
        }
        let group = layer.props.find_group(node.0)?;
        match group.kind {
            GroupKind::Effect { .. } => Some(Found::Effect(layer, group)),
            GroupKind::Mask { .. } => Some(Found::Mask(layer, group)),
            GroupKind::Indexed => {
                holder(layer.props.sub("contents")?, group.uid)?;
                Some(Found::Shape(layer, group, shape_kind(group)?))
            }
            _ => None,
        }
    })
}

/// The kind of `node`, or `None` when the open project has no such node.
pub fn kind_of(project: &Project, node: NodeRef) -> Option<&'static str> {
    find(project, node).map(|found| found.kind())
}

fn info(node: NodeRef, kind: &str) -> NodeInfo {
    NodeInfo { node, kind: kind.into() }
}

fn groups<'a>(layer: &'a Layer, of: &str) -> impl Iterator<Item = &'a PropGroup> {
    layer.props.sub(of).into_iter().flat_map(|group| group.groups())
}

fn expressions(under: &PropGroup, into: &mut Vec<NodeInfo>) {
    under.walk("", &mut |_, prop| {
        if prop.expr.is_some() {
            into.push(info(NodeRef(EXPRESSION | prop.uid), motion::EXPRESSION));
        }
    });
}

fn children(project: &Project, node: NodeRef) -> Option<Vec<NodeInfo>> {
    let items = |parent: Option<ItemId>| {
        project.items.values().filter(move |found| found.parent == parent).map(|found| info(NodeRef(found.id.0), item(found).kind())).collect()
    };
    let markers = |owner: u64, markers: &[Marker]| (0..markers.len()).map(move |place| info(marker_node(owner, place), motion::MARKER)).collect::<Vec<_>>();
    Some(match find(project, node)? {
        Found::Project => items(None),
        Found::Folder(folder) => items(Some(folder.id)),
        Found::Comp(found) => {
            let ItemKind::Comp(comp) = &found.kind else { return None };
            let mut under: Vec<NodeInfo> = comp.layers.iter().map(|layer| info(NodeRef(layer.id.0), motion::LAYER)).collect();
            under.extend(markers(found.id.0, &comp.markers));
            under
        }
        Found::Layer(_, layer) => {
            let mut under: Vec<NodeInfo> = groups(layer, "effects").map(|effect| info(NodeRef(effect.uid), motion::EFFECT)).collect();
            under.extend(groups(layer, "masks").map(|mask| info(NodeRef(mask.uid), motion::MASK)));
            under.extend(markers(layer.id.0, &layer.markers));
            under.extend(shapes(layer.props.sub("contents")));
            let effects = layer.props.sub("effects").map(|effects| effects.uid);
            for group in layer.props.groups().filter(|group| Some(group.uid) != effects) {
                expressions(group, &mut under);
            }
            layer.props.props().filter(|prop| prop.expr.is_some()).for_each(|prop| under.push(info(NodeRef(EXPRESSION | prop.uid), motion::EXPRESSION)));
            under
        }
        Found::Effect(_, effect) => {
            let mut under = Vec::new();
            expressions(effect, &mut under);
            under
        }
        Found::Shape(_, shape, _) => shapes(shape.sub("contents")).collect(),
        Found::Footage(_) | Found::Mask(..) | Found::Expression(..) | Found::Marker(..) => Vec::new(),
    })
}

fn parent(project: &Project, node: NodeRef) -> Option<NodeInfo> {
    let of_item = |found: &Item| match found.parent {
        Some(folder) => info(NodeRef(folder.0), motion::FOLDER),
        None => info(ROOT, motion::PROJECT),
    };
    let layer = |layer: &Layer| info(NodeRef(layer.id.0), motion::LAYER);
    Some(match find(project, node)? {
        Found::Project => return None,
        Found::Folder(found) | Found::Footage(found) | Found::Comp(found) => of_item(found),
        Found::Layer(comp, _) => info(NodeRef(comp.0), motion::COMP),
        Found::Marker(Some((_, owner)), _) => layer(owner),
        Found::Marker(None, _) => info(NodeRef((node.0 & !MARKER) >> PLACE_BITS), motion::COMP),
        Found::Effect(owner, _) | Found::Mask(owner, _) => layer(owner),
        Found::Expression(owner, driven) => {
            let effect = groups(owner, "effects").find(|effect| effect.find(driven.uid).is_some());
            effect.map_or_else(|| layer(owner), |effect| info(NodeRef(effect.uid), motion::EFFECT))
        }
        Found::Shape(owner, shape, _) => match holder(owner.props.sub("contents")?, shape.uid)? {
            Some(group) => info(NodeRef(group), motion::SHAPE_GROUP),
            None => layer(owner),
        },
    })
}

fn path_value(path: &effectcraft_keyframe::ShapePath) -> DocValue {
    DocValue::Path(BezierPath { vertices: path.vertices.clone(), ins: path.in_tangents.clone(), outs: path.out_tangents.clone(), closed: path.closed })
}

/// A property value as the document protocol carries it; `None` for text documents and gradients.
pub(crate) fn doc_value(value: &Value) -> Option<DocValue> {
    Some(match value {
        Value::Scalar(number) => DocValue::Number(*number),
        Value::Vec2(point) => DocValue::Point(point.to_vec()),
        Value::Vec3(point) => DocValue::Point(point.to_vec()),
        Value::Color(color) => DocValue::Color(color.map(|part| part as f32)),
        Value::Bool(flag) => DocValue::Bool(*flag),
        Value::Enum(choice) => DocValue::Int(i64::from(*choice)),
        Value::Path(path) => path_value(path),
        Value::Layer(layer) => DocValue::Node(layer.map(|layer| NodeRef(layer).into())),
        Value::Str(text) => DocValue::Text(text.clone()),
        Value::Text(_) | Value::Gradient(_) => return None,
    })
}

fn point(x: f64, y: f64) -> DocValue {
    DocValue::Point(vec![x, y])
}

fn text(text: &str) -> DocValue {
    DocValue::Text(text.into())
}

/// The value of `prop` at `at`: what it holds, or what its keys or expression give at that time.
fn value_at(session: &mut Session, layer: LayerId, prop: &Property, at: Option<f64>) -> Option<DocValue> {
    if prop.keys.is_empty() && prop.expr.is_none() {
        return doc_value(&prop.value);
    }
    let mut params = serde_json::json!({"layer": layer.0, "prop": prop.uid});
    if let Some(at) = at {
        params["time"] = serde_json::json!(at);
    }
    let answered = session.execute("prop.get", params).ok()?;
    let shown = answered.get("value")?;
    Some(match (&prop.value, shown) {
        (Value::Scalar(_), shown) => DocValue::Number(shown.as_f64()?),
        (Value::Bool(_), shown) => DocValue::Bool(shown.as_bool()?),
        (Value::Enum(_), shown) => DocValue::Int(shown.as_i64()?),
        (Value::Color(_), shown) => {
            let parts: Vec<f32> = shown.as_array()?.iter().filter_map(|part| part.as_f64()).map(|part| part as f32).collect();
            DocValue::Color(<[f32; 4]>::try_from(parts).ok()?)
        }
        (Value::Vec2(_) | Value::Vec3(_), shown) => DocValue::Point(shown.as_array()?.iter().filter_map(serde_json::Value::as_f64).collect()),
        (held, _) => return doc_value(held),
    })
}

/// Every property under `group` as one struct: a property by its id, a group as a nested struct, an effect as
/// `@<its number>` and any other listed child as `#<its place>`.
fn tree(session: &mut Session, layer: LayerId, group: &PropGroup, at: Option<f64>) -> BTreeMap<String, DocValue> {
    let mut all = BTreeMap::new();
    let listed = group.groups().any(|child| matches!(child.kind, GroupKind::Indexed | GroupKind::Mask { .. } | GroupKind::Effect { .. }));
    for (place, node) in group.children.iter().enumerate() {
        match node {
            effectcraft_project::Node::Prop(prop) => {
                if let Some(value) = value_at(session, layer, prop, at) {
                    all.insert(prop.match_id.clone(), value);
                }
            }
            effectcraft_project::Node::Group(child) => {
                let key = match child.kind {
                    GroupKind::Effect { .. } => format!("@{}", child.uid),
                    _ if listed => format!("#{}", place + 1),
                    _ => child.match_id.clone(),
                };
                all.insert(key, DocValue::Struct(tree(session, layer, child, at)));
            }
        }
    }
    all
}

fn seconds(time: Option<Time>) -> Option<f64> {
    match time {
        Some(Time::Seconds(seconds)) => Some(seconds),
        _ => None,
    }
}

fn layer_kind(layer: &Layer) -> &'static str {
    match layer.source {
        _ if layer.switches.adjustment => "adjustment",
        LayerSource::Null => "null",
        LayerSource::Solid { .. } => "solid",
        LayerSource::Shape => "shape",
        LayerSource::Text => "text",
        LayerSource::Camera => "camera",
        LayerSource::Light { .. } => "light",
        LayerSource::Primitive { .. } => "shape",
        LayerSource::Footage { .. } | LayerSource::Comp { .. } | LayerSource::Model { .. } => "footage",
    }
}

/// The colour and size of the solid a solid layer shows.
fn solid(project: &Project, layer: &Layer) -> Option<([f32; 3], u32, u32)> {
    let LayerSource::Solid { item } = layer.source else { return None };
    match &project.items.get(&item)?.kind {
        ItemKind::Solid(solid) => Some((solid.color, solid.width, solid.height)),
        _ => None,
    }
}

fn mask_value(session: &mut Session, layer: &Layer, mask: &PropGroup, name: &str) -> Option<DocValue> {
    let GroupKind::Mask { mode, inverted, .. } = mask.kind else { return None };
    let held = |id: &str| mask.get(id);
    Some(match name {
        "name" => text(&mask.name),
        "inverted" => DocValue::Bool(inverted),
        "mode" => DocValue::Enum(format!("{mode:?}").to_lowercase()),
        "path" => value_at(session, layer.id, held("path")?, None)?,
        "points" => match &held("path")?.value {
            Value::Path(path) => DocValue::List(path.vertices.iter().map(|vertex| point(vertex[0], vertex[1])).collect()),
            _ => return None,
        },
        "feather" => value_at(session, layer.id, held("feather")?, None)?,
        "expansion" => value_at(session, layer.id, held("expansion")?, None)?,
        "opacity" => match value_at(session, layer.id, held("opacity")?, None)? {
            DocValue::Number(percent) => DocValue::Number(percent / 100.0),
            other => other,
        },
        _ => return None,
    })
}

/// One property of a node, by the name the schema gives it; a longer path steps into a layer's or an effect's
/// own property tree by property and group ids.
fn get(session: &mut Session, node: NodeRef, path: &PropPath, at: Option<f64>) -> Option<DocValue> {
    let project = session.project.clone();
    let full = id_path(path);
    let name = full.split('/').next()?;
    match find(&project, node)? {
        Found::Project => (name == "path").then(|| session.path.as_deref().map(text)).flatten(),
        Found::Folder(found) => (name == "name").then(|| text(&found.name)),
        Found::Footage(found) => match (name, &found.kind) {
            ("name", _) => Some(text(&found.name)),
            ("missing", _) => Some(DocValue::Bool(found.has_missing_footage())),
            ("file", ItemKind::Footage(footage)) => Some(DocValue::Struct(BTreeMap::from([("path".to_string(), text(&footage.path))]))),
            _ => None,
        },
        Found::Comp(found) => {
            let ItemKind::Comp(comp) = &found.kind else { return None };
            Some(match name {
                "name" => text(&found.name),
                "size" => point(f64::from(comp.width), f64::from(comp.height)),
                "pixel_aspect" => DocValue::Number(comp.pixel_aspect),
                "frame_rate" => DocValue::Number(comp.frame_rate.as_f64()),
                "duration" => DocValue::Number(comp.duration.seconds()),
                "work_area" => point(comp.work_area.0.seconds(), comp.work_area.1.seconds()),
                "time" => DocValue::Number(session.time_of(found.id).seconds()),
                "background" => DocValue::Color([comp.background[0], comp.background[1], comp.background[2], 1.0]),
                _ => return None,
            })
        }
        Found::Layer(comp, layer) => Some(match name {
            "name" => text(&layer.name),
            "index" => DocValue::Int(project.comp(comp)?.layers.iter().position(|other| other.id == layer.id)? as i64 + 1),
            "kind" => DocValue::Enum(layer_kind(layer).into()),
            "span" => point(layer.in_point.seconds(), layer.out_point.seconds()),
            "parent" => DocValue::Node(layer.parent.map(|parent| NodeRef(parent.0).into())),
            "selected" => DocValue::Bool(session.state.selected_layers.contains(&layer.id)),
            "three_d" => DocValue::Bool(layer.switches.three_d),
            "solid_colour" => {
                let colour = solid(&project, layer)?.0;
                DocValue::Color([colour[0], colour[1], colour[2], 1.0])
            }
            "solid_size" => {
                let (_, width, height) = solid(&project, layer)?;
                point(f64::from(width), f64::from(height))
            }
            "source" => match layer.source {
                LayerSource::Footage { item } | LayerSource::Comp { item } | LayerSource::Solid { item } => DocValue::Node(Some(NodeRef(item.0).into())),
                _ => DocValue::Node(None),
            },
            _ => value_at(session, layer.id, layer.props.prop(&full)?, at)?,
        }),
        Found::Effect(layer, effect) => Some(match (name, &effect.kind) {
            ("effect", GroupKind::Effect { effect }) => text(effect),
            ("uid", _) => DocValue::Int(i64::try_from(effect.uid).ok()?),
            _ => value_at(session, layer.id, effect.prop(&full)?, at)?,
        }),
        Found::Mask(layer, mask) => mask_value(session, layer, mask, name),
        Found::Expression(layer, driven) => match name {
            "text" => driven.expr.as_ref().map(|expression| text(&expression.text)),
            "prop" => prop_place(layer, driven.uid).map(|place| text(&place)),
            _ => None,
        },
        Found::Marker(_, marker) => Some(match name {
            "time" => DocValue::Number(marker.time.seconds()),
            "duration" => DocValue::Number(marker.duration.seconds()),
            "comment" => text(&marker.comment),
            _ => return None,
        }),
        Found::Shape(layer, shape, _) => match name {
            "name" => Some(text(&shape.name)),
            _ => value_at(session, layer.id, shape.get(name)?, at),
        },
    }
}

/// Where the property `uid` is under its owner, as an expression node names it: under its effect when it is an
/// effect's parameter, else under its layer; ids joined by `/`.
fn prop_place(layer: &Layer, uid: u64) -> Option<String> {
    place_of(groups(layer, "effects").find(|effect| effect.find(uid).is_some()).unwrap_or(&layer.props), uid)
}

/// The keys selected in the active composition as the document names them: the effect or layer that owns each
/// key's property, the property's path under it, and the key's place among that property's keys.
pub fn selected_keys(session: &Session) -> Vec<KeyTarget> {
    let Some(comp) = session.active_comp_id().and_then(|comp| session.project.comp(comp)) else { return Vec::new() };
    let target = |selected: &crate::KeyRef| {
        let layer = comp.layer(selected.layer)?;
        let prop = layer.props.find(selected.prop)?;
        let index = prop.keys.iter().position(|key| key.time == selected.time)?;
        let effect = groups(layer, "effects").find(|effect| effect.find(selected.prop).is_some());
        let node = effect.map_or(NodeRef(layer.id.0), |effect| NodeRef(effect.uid));
        Some(KeyTarget { node, prop: PropPath::from(prop_place(layer, selected.prop)?.as_str()), index: u32::try_from(index).ok()? })
    };
    session.state.selected_keys.iter().filter_map(target).collect()
}

fn every(session: &mut Session, node: NodeRef, at: Option<f64>) -> Option<DocValue> {
    let project = session.project.clone();
    let all = match find(&project, node)? {
        Found::Layer(_, layer) => tree(session, layer.id, &layer.props, at),
        Found::Effect(layer, effect) => tree(session, layer.id, effect, at),
        found => {
            let kind = found.kind();
            let named: Vec<String> = motion::family().into_iter().filter(|spec| spec.name == kind).flat_map(|spec| spec.props).map(|prop| prop.name).collect();
            named.into_iter().filter_map(|name| get(session, node, &PropPath::from(name.as_str()), at).map(|value| (name, value))).collect()
        }
    };
    Some(DocValue::Struct(all))
}

fn interp(interp: Interp) -> DocValue {
    DocValue::Enum(match interp {
        Interp::Linear => "linear".into(),
        Interp::Bezier => "bezier".into(),
        Interp::Hold => "hold".into(),
    })
}

/// How many of a layer's own seconds pass in one second of its composition: speeds the project keeps per layer
/// second are multiplied by it to be per composition second.
pub(crate) fn pace(layer: &Layer) -> f64 {
    100.0 / layer.effective_stretch()
}

/// The key at `at` of `prop` on `layer` as the motion family reads it back. Its time is in the composition's
/// seconds and its speeds are per composition second, an ease's influence is in percent, and its spatial tangents
/// are given only when they are its own. With it comes what the app knows of the key: whether the property is
/// spatial, the length of the path to the next key, and the eases that play while its ease is automatic.
pub(crate) fn key(layer: &Layer, prop: &Property, at: usize) -> Option<Key> {
    let key = prop.keys.get(at)?;
    let pace = pace(layer);
    let pair = |first: DocValue, second: DocValue| DocValue::List(vec![first, second]);
    let ease = |side: &effectcraft_keyframe::Ease| point(side.speed * pace, side.influence * 100.0);
    let mut more = BTreeMap::from([("interp".to_string(), pair(interp(key.in_interp), interp(key.out_interp)))]);
    let eases: Vec<DocValue> = key.in_ease.iter().zip(&key.out_ease).map(|(coming, going)| pair(ease(coming), ease(going))).collect();
    if !eases.is_empty() {
        more.insert("ease".into(), DocValue::List(eases));
    }
    if !key.spatial_auto {
        more.insert("spatial".into(), pair(DocValue::Point(key.spatial_in.to_vec()), DocValue::Point(key.spatial_out.to_vec())));
    }
    for (name, on) in [("continuous", key.continuous), ("auto_bezier", key.auto_bezier), ("roving", key.roving)] {
        if on {
            more.insert(name.into(), DocValue::Bool(true));
        }
    }
    let spatial = prop.spatial && matches!(key.value, Value::Vec2(_) | Value::Vec3(_));
    let between = at > 0 && at + 1 < prop.keys.len();
    let played = |dimension: usize, out: bool| {
        let side = effectcraft_keyframe::effective_ease(&prop.keys, at, dimension, spatial, out);
        craft_plugin::doc::Ease { speed: side.speed * pace, influence: side.influence * 100.0 }
    };
    let dimensions = if spatial { 1 } else { key.value.components().len() };
    let info = motion::KeyInfo {
        spatial,
        path_length: (spatial && at + 1 < prop.keys.len()).then(|| effectcraft_keyframe::spatial_segment_length(&prop.keys, at)),
        auto_ease: (key.auto_bezier && between).then(|| (0..dimensions).map(|dimension| [played(dimension, false), played(dimension, true)]).collect()),
    };
    let told = Key { time: Time::Seconds(layer.comp_time(key.time).seconds()), value: doc_value(&key.value)?, more };
    Some(motion::with_info(told, &info))
}

/// The property a path names under a layer or an effect node.
pub(crate) fn property<'a>(project: &'a Project, node: NodeRef, path: &PropPath) -> Option<(&'a Layer, &'a Property)> {
    let full = id_path(path);
    match find(project, node)? {
        Found::Layer(_, layer) => Some((layer, layer.props.prop(&full)?)),
        Found::Effect(layer, effect) => Some((layer, effect.prop(&full)?)),
        Found::Mask(layer, mask) => Some((layer, mask.prop(&full)?)),
        Found::Shape(layer, shape, _) => Some((layer, shape.prop(&full)?)),
        _ => None,
    }
}

fn descendants(project: &Project, under: NodeRef, into: &mut Vec<NodeInfo>) {
    for child in children(project, under).unwrap_or_default() {
        let node = child.node;
        into.push(child);
        descendants(project, node, into);
    }
}

/// Everything of the asked kinds the app can run now, each once: effects and commands, the app's own and the
/// running plugins', and presets (animation presets, the presets an effect comes with, the ones plugins bring
/// and the user's own). A preset of an effect is `<effect>/<name>` in the effect's category, applied by writing
/// its name to the effect's [`APPLY_PRESET`], which its entry names as `apply_prop`; a text animator preset is
/// [`TEXT_PRESET`] and its id, as the two kinds of preset run through different commands; a plugin's command is
/// `<plugin>.<command>`. EffectCraft has no transitions to list.
fn catalogue(session: &Session, kinds: &BTreeSet<CatalogueKind>) -> Vec<CatalogueItem> {
    let item = |id: String, name: &str, category: &str, kind: CatalogueKind, owner: Option<&str>| CatalogueItem {
        id,
        name: name.to_string(),
        category: category.to_string(),
        kind,
        owner: owner.map(str::to_string),
        apply_prop: None,
    };
    let brought = session.effects.snapshot();
    let bringer = |effect: &str| brought.iter().find(|registered| registered.spec.id == effect).map(|registered| &registered.effect);
    let mut items = Vec::new();
    if kinds.contains(&CatalogueKind::Effect) {
        for spec in session.effects.all() {
            let owner = bringer(spec.id).map(|effect| effect.owner.as_str());
            items.push(item(spec.id.to_string(), spec.name, spec.category, CatalogueKind::Effect, owner));
        }
    }
    if kinds.contains(&CatalogueKind::Command) {
        for spec in crate::commands::command_specs() {
            let menu = spec.menu.first().copied().unwrap_or_default();
            items.push(item(spec.id.to_string(), spec.label, menu, CatalogueKind::Command, None));
        }
        for command in session.plugin_items.iter().filter(|command| !command.panel) {
            let menu = command.menu.as_deref().unwrap_or(&command.plugin_name);
            items.push(item(format!("{}.{}", command.plugin, command.id), &command.title, menu, CatalogueKind::Command, Some(&command.plugin)));
        }
    }
    if kinds.contains(&CatalogueKind::Preset) {
        let preset = |effect: &str, name: &str, owner: Option<&str>| CatalogueItem {
            apply_prop: Some(APPLY_PRESET.to_string()),
            ..item(format!("{effect}/{name}"), name, effect, CatalogueKind::Preset, owner)
        };
        for (id, name, category) in crate::commands::builtin_preset_list() {
            items.push(item(id, &name, &category, CatalogueKind::Preset, None));
        }
        for (id, name) in crate::commands::text_preset_list() {
            items.push(item(format!("{TEXT_PRESET}{id}"), &name, "Text", CatalogueKind::Preset, None));
        }
        for registered in &brought {
            let (effect, owner) = (registered.spec.id, registered.effect.owner.as_str());
            items.extend(registered.effect.presets.iter().map(|(name, _)| preset(effect, name, Some(owner))));
        }
        let contributed = session.plugins.as_ref().map(|plugins| plugins.presets()).unwrap_or_default();
        items.extend(contributed.iter().map(|brought| preset(&brought.effect, &brought.name, Some(&brought.plugin))));
        if let Some(user) = &session.user_presets {
            for registered in &brought {
                items.extend(user.list(registered.spec.id).iter().map(|(name, _)| preset(registered.spec.id, name, None)));
            }
        }
    }
    let mut listed = BTreeSet::new();
    items.retain(|item| listed.insert((item.kind, item.id.clone())));
    items
}

fn matches(session: &mut Session, node: NodeRef, filter: &Filter) -> bool {
    get(session, node, &filter.prop, None).as_ref() == Some(&filter.equals)
}

/// Answers one read of the open project. `own` is the effect whose call asks, when an effect asks.
pub fn read(session: &mut Session, own: Option<NodeRef>, read: &DocRead) -> Result<DocInfo, String> {
    let project = session.project.clone();
    let gone = |node: NodeRef| format!("node {} is not in the project", node.0);
    Ok(match read {
        DocRead::Root => DocInfo::Node(Some(info(ROOT, motion::PROJECT))),
        DocRead::Active => DocInfo::Node(session.active_comp_id().map(|comp| info(NodeRef(comp.0), motion::COMP))),
        DocRead::Own => DocInfo::Node(own.and_then(|own| kind_of(&project, own).map(|kind| info(own, kind)))),
        DocRead::Children { node } => DocInfo::Nodes(children(&project, *node).ok_or_else(|| gone(*node))?),
        DocRead::Parent { node } => {
            find(&project, *node).ok_or_else(|| gone(*node))?;
            DocInfo::Node(parent(&project, *node))
        }
        DocRead::Get { node, props, at } => {
            find(&project, *node).ok_or_else(|| gone(*node))?;
            let at = seconds(*at);
            match props.as_slice() {
                [] => DocInfo::Values(vec![every(session, *node, at)]),
                props => DocInfo::Values(props.iter().map(|path| get(session, *node, path, at)).collect()),
            }
        }
        DocRead::Keys { node, prop } => {
            let (layer, found) = property(&project, *node, prop).ok_or_else(|| format!("node {} has no such property", node.0))?;
            DocInfo::Keys((0..found.keys.len()).filter_map(|at| key(layer, found, at)).collect())
        }
        DocRead::Find { kind, under, where_ } => {
            let mut found = Vec::new();
            descendants(&project, under.unwrap_or(ROOT), &mut found);
            found.retain(|node| kind.as_deref().is_none_or(|kind| node.kind == kind));
            if let Some(filter) = where_ {
                found.retain(|node| matches(session, node.node, filter));
            }
            DocInfo::Nodes(found)
        }
        DocRead::Selection => DocInfo::Nodes(session.state.selected_layers.iter().map(|layer| info(NodeRef(layer.0), motion::LAYER)).collect()),
        DocRead::Data { node, key } => {
            let (plugin, key) = key.split_once('/').ok_or("a data key names its plugin")?;
            let held = match node {
                Some(node) => match find(&project, *node).ok_or_else(|| gone(*node))? {
                    Found::Layer(_, layer) => &layer.plugin_data,
                    _ => return Err(format!("EffectCraft keeps plugin data on the project and on layers, not on node {}", node.0)),
                },
                None => &project.plugin_data,
            };
            DocInfo::Data(held.get(plugin).and_then(|keys| keys.get(key)).map(|value| value.to_vec()))
        }
        DocRead::Catalogue { kinds } => DocInfo::Catalogue(catalogue(session, kinds)),
    })
}
