//! Document edits applied to the open project: the engine's commands where one does the step, and the
//! project's own keys and mask shapes where none does, all as one undo step that is rolled back on failure.

use craft_plugin::doc_core::motion;
use craft_plugin::doc_core::{DocEdit, DocMade, DocOp, DocValue, Key, NodeRef, PropPath, Ref, Time};
use effectcraft_keyframe::{Ease, Interp, Keyframe, ShapePath, Value};
use effectcraft_project::{GroupKind, ItemId, LayerId, MaskMode, Node, Project, PropGroup, Property};
use effectcraft_time::Tick;
use serde_json::{Value as Json, json};
use sha2::{Digest, Sha256};

use super::{EXPRESSION, Found, find, layers, marker_node, property};
use crate::{EngineError, Session};

/// Writes one value of a plugin's data on a layer, or on the project with `None`: the key the kit gave it, and
/// the bytes or `None` to remove it.
pub type DataWriter<'a> = &'a mut dyn FnMut(&mut Session, Option<LayerId>, &str, Option<&[u8]>) -> Result<(), String>;

enum Target {
    Project,
    Item(ItemId, &'static str),
    Layer(ItemId, LayerId),
    Effect(ItemId, LayerId, u64),
    Mask(ItemId, LayerId, u64),
    Expression(LayerId, u64),
    Marker,
    Shape(ItemId, LayerId, u64),
}

fn target(project: &Project, node: NodeRef) -> Result<Target, String> {
    let comp_of = |layer: LayerId| layers(project).find(|(_, found)| found.id == layer).map(|(comp, _)| comp).ok_or("the layer left the project");
    Ok(match find(project, node).ok_or_else(|| format!("node {} is not in the project", node.0))? {
        Found::Project => Target::Project,
        found @ (Found::Folder(item) | Found::Footage(item) | Found::Comp(item)) => Target::Item(item.id, found.kind()),
        Found::Layer(comp, layer) => Target::Layer(comp, layer.id),
        Found::Effect(layer, effect) => Target::Effect(comp_of(layer.id)?, layer.id, effect.uid),
        Found::Mask(layer, mask) => Target::Mask(comp_of(layer.id)?, layer.id, mask.uid),
        Found::Expression(layer, driven) => Target::Expression(layer.id, driven.uid),
        Found::Marker(..) => Target::Marker,
        Found::Shape(layer, shape, _) => Target::Shape(comp_of(layer.id)?, layer.id, shape.uid),
    })
}

fn node(made: &[DocMade], node: &Ref) -> Result<NodeRef, String> {
    match *node {
        Ref::Node(node) => Ok(node),
        Ref::Made { made: step } => match usize::try_from(step).ok().and_then(|step| made.get(step)) {
            Some(DocMade::Node(node)) => Ok(*node),
            _ => Err(format!("step {step} made no node")),
        },
    }
}

fn run(session: &mut Session, id: &str, params: Json) -> Result<Json, String> {
    session.execute_checked(id, params).map_err(|error| error.to_string())
}

fn change<T>(session: &mut Session, label: &str, change: impl FnOnce(&mut Project) -> Result<T, String>) -> Result<T, String> {
    session.edit(label, None, |project, _| change(project).map_err(EngineError::Other)).map_err(|error| error.to_string())
}

fn layer_mut(project: &mut Project, comp: ItemId, layer: LayerId) -> Result<&mut effectcraft_project::Layer, String> {
    project.comp_mut(comp).and_then(|comp| comp.layer_mut(layer)).ok_or_else(|| format!("no layer {}", layer.0))
}

fn given<'a>(props: &'a [(PropPath, DocValue)], name: &str) -> Option<&'a DocValue> {
    props.iter().find(|(path, _)| *path == PropPath::from(name)).map(|(_, value)| value)
}

fn word(value: Option<&DocValue>) -> Option<&str> {
    match value {
        Some(DocValue::Text(text) | DocValue::Enum(text)) => Some(text),
        _ => None,
    }
}

fn amount(value: Option<&DocValue>) -> Option<f64> {
    match value {
        Some(DocValue::Number(number)) => Some(*number),
        _ => None,
    }
}

fn seconds(time: Time) -> Result<Tick, String> {
    match time {
        Time::Seconds(seconds) if seconds.is_finite() => Ok(Tick::from_seconds_f64(seconds)),
        other => Err(format!("EffectCraft counts time in seconds, not {other:?}")),
    }
}

/// A document value as the project keeps it in a property that holds `like`.
fn held(value: &DocValue, like: &Value, made: &[DocMade]) -> Result<Value, String> {
    Ok(match (value, like) {
        (DocValue::Number(number), Value::Scalar(_)) => Value::Scalar(*number),
        (DocValue::Int(choice), Value::Enum(_)) => Value::Enum(u32::try_from(*choice).map_err(|_| "a choice is counted from 0")?),
        (DocValue::Int(number), Value::Scalar(_)) => Value::Scalar(*number as f64),
        (DocValue::Bool(flag), Value::Bool(_)) => Value::Bool(*flag),
        (DocValue::Text(text), Value::Str(_)) => Value::Str(text.clone()),
        (DocValue::Color(color), Value::Color(_)) => Value::Color(color.map(f64::from)),
        (DocValue::Point(point), Value::Vec2(_)) if point.len() >= 2 => Value::Vec2([point[0], point[1]]),
        (DocValue::Point(point), Value::Vec3(_)) if point.len() >= 2 => Value::Vec3([point[0], point[1], point.get(2).copied().unwrap_or(0.0)]),
        (DocValue::Path(path), Value::Path(old)) => Value::Path(ShapePath {
            vertices: path.vertices.clone(),
            in_tangents: if path.ins.len() == path.vertices.len() { path.ins.clone() } else { vec![[0.0; 2]; path.vertices.len()] },
            out_tangents: if path.outs.len() == path.vertices.len() { path.outs.clone() } else { vec![[0.0; 2]; path.vertices.len()] },
            closed: path.closed,
            feather: old.feather.clone(),
        }),
        (DocValue::Node(None), Value::Layer(_)) => Value::Layer(None),
        (DocValue::Node(Some(layer)), Value::Layer(_)) => Value::Layer(Some(node(made, layer)?.0)),
        (value, like) => return Err(format!("{value:?} does not fit a property that holds {like:?}")),
    })
}

fn interp(value: &DocValue) -> Option<Interp> {
    match value {
        DocValue::Enum(name) => match name.as_str() {
            "linear" => Some(Interp::Linear),
            "bezier" => Some(Interp::Bezier),
            "hold" => Some(Interp::Hold),
            _ => None,
        },
        _ => None,
    }
}

fn both(value: Option<&DocValue>) -> Option<(&DocValue, &DocValue)> {
    match value {
        Some(DocValue::List(list)) => match list.as_slice() {
            [first, second] => Some((first, second)),
            _ => None,
        },
        _ => None,
    }
}

/// The keyframe `key` asks for at the layer time `time`, on a layer whose seconds pass `pace` to one of the
/// composition's, so a speed given per composition second is kept per layer second. `was` is the key the property has there now: what the
/// motion family does not carry (its label, its mute, how its tangents join) stays as it is, and so do its
/// spatial tangents when `key` gives none.
fn keyframe(key: &Key, (time, pace): (Tick, f64), like: &Value, made: &[DocMade], was: Option<&Keyframe>) -> Result<Keyframe, String> {
    let mut frame = Keyframe::new(time, held(&key.value, like, made)?);
    if let Some(was) = was {
        (frame.label, frame.muted, frame.spatial_continuous) = (was.label, was.muted, was.spatial_continuous);
        (frame.spatial_in, frame.spatial_out, frame.spatial_auto) = (was.spatial_in, was.spatial_out, was.spatial_auto);
    }
    if let Some((coming, going)) = both(key.more.get("interp")) {
        (frame.in_interp, frame.out_interp) = (interp(coming).unwrap_or_default(), interp(going).unwrap_or_default());
    }
    let ease = |value: &DocValue| match value {
        DocValue::Point(point) if point.len() == 2 => Some(Ease { speed: point[0] / pace, influence: point[1] / 100.0 }),
        _ => None,
    };
    if let Some(DocValue::List(eases)) = key.more.get("ease") {
        for sides in eases {
            let (coming, going) =
                both(Some(sides)).and_then(|(coming, going)| ease(coming).zip(ease(going))).ok_or("a key's ease is a pair of speed and influence")?;
            frame.in_ease.push(coming);
            frame.out_ease.push(going);
        }
    }
    let tangent = |value: &DocValue| match value {
        DocValue::Point(point) => <[f64; 3]>::try_from(point.as_slice()).ok(),
        _ => None,
    };
    if let Some((coming, going)) = both(key.more.get("spatial")).and_then(|(coming, going)| tangent(coming).zip(tangent(going))) {
        (frame.spatial_in, frame.spatial_out, frame.spatial_auto) = (coming, going, false);
    }
    let on = |name: &str| matches!(key.more.get(name), Some(DocValue::Bool(true)));
    (frame.continuous, frame.auto_bezier, frame.roving) = (on("continuous"), on("auto_bezier"), on("roving"));
    Ok(frame)
}

/// A key whose ease was automatic plays eases the app computed, not the ones it stores. When `frame` releases such a
/// held key and gives back a side's stored ease unchanged, that side keeps the ease it played, so only the sides the
/// edit changed play differently.
fn keep_played(held: &[Keyframe], spatial: bool, frame: &mut Keyframe) {
    let Ok(at) = held.binary_search_by(|key| key.time.cmp(&frame.time)) else { return };
    let was = &held[at];
    if !was.auto_bezier || frame.auto_bezier {
        return;
    }
    let spatial = spatial && matches!(was.value, Value::Vec2(_) | Value::Vec3(_));
    let same = |a: &Ease, b: &Ease| (a.speed - b.speed).abs() <= 1e-9 * a.speed.abs().max(1.0) && (a.influence - b.influence).abs() <= 1e-9;
    for (out, given, stored) in [(false, &mut frame.in_ease, &was.in_ease), (true, &mut frame.out_ease, &was.out_ease)] {
        for (dimension, side) in given.iter_mut().enumerate() {
            if stored.get(dimension).is_some_and(|stored| same(side, stored)) {
                *side = effectcraft_keyframe::effective_ease(held, at, dimension, spatial, out);
            }
        }
    }
}

/// The property a path names under a layer, effect or mask node, as the ids an edit needs.
fn place(project: &Project, node: NodeRef, path: &PropPath) -> Result<(ItemId, LayerId, u64), String> {
    let (layer, prop) = property(project, node, path).ok_or_else(|| format!("node {} has no such property", node.0))?;
    let comp = layers(project).find(|(_, found)| found.id == layer.id).map(|(comp, _)| comp).ok_or("the layer left the project")?;
    Ok((comp, layer.id, prop.uid))
}

fn prop_mut(project: &mut Project, (comp, layer, uid): (ItemId, LayerId, u64)) -> Result<&mut Property, String> {
    layer_mut(project, comp, layer)?.props.find_mut(uid).ok_or_else(|| "the property left the layer".to_string())
}

fn set_value(session: &mut Session, at: (ItemId, LayerId, u64), value: &DocValue, made: &[DocMade]) -> Result<(), String> {
    let json = match value {
        DocValue::Number(number) => json!(number),
        DocValue::Int(number) => json!(number),
        DocValue::Bool(flag) => json!(flag),
        DocValue::Text(text) => json!(text),
        DocValue::Point(point) => json!(point),
        DocValue::Color(color) => json!(color),
        DocValue::Node(None) => Json::Null,
        DocValue::Node(Some(layer)) => json!(node(made, layer)?.0),
        _ => {
            let made = made.to_vec();
            let value = value.clone();
            return change(session, "Set Value", move |project| {
                let prop = prop_mut(project, at)?;
                prop.value = held(&value, &prop.value, &made)?;
                Ok(())
            });
        }
    };
    run(session, "prop.set", json!({"comp": at.0.0, "layer": at.1.0, "prop": at.2, "value": json})).map(drop)
}

fn group_mut(project: &mut Project, comp: ItemId, layer: LayerId, group: u64) -> Result<&mut PropGroup, String> {
    layer_mut(project, comp, layer)?.props.find_group_mut(group).ok_or_else(|| format!("layer {} has no group {group}", layer.0))
}

/// The layer, and the shape group in it if any, that a shape item under `parent` goes into.
fn shape_holder(parent: &Target) -> Result<(ItemId, LayerId, Option<u64>), String> {
    match *parent {
        Target::Layer(comp, layer) => Ok((comp, layer, None)),
        Target::Shape(comp, layer, group) => Ok((comp, layer, Some(group))),
        _ => Err("shape content goes in a shape layer or a shape group".into()),
    }
}

fn contents_mut(project: &mut Project, (comp, layer, group): (ItemId, LayerId, Option<u64>)) -> Result<&mut PropGroup, String> {
    let contents = layer_mut(project, comp, layer)?.props.sub_mut("contents").ok_or_else(|| format!("layer {} is not a shape layer", layer.0))?;
    match group {
        None => Ok(contents),
        Some(group) => {
            contents.find_group_mut(group).and_then(|group| group.sub_mut("contents")).ok_or_else(|| format!("layer {} has no shape group {group}", layer.0))
        }
    }
}

fn take(group: &mut PropGroup, uid: u64) -> Option<Node> {
    if let Some(at) = group.children.iter().position(|child| matches!(child, Node::Group(found) if found.uid == uid)) {
        return Some(group.children.remove(at));
    }
    group.children.iter_mut().find_map(|child| match child {
        Node::Group(inner) => take(inner, uid),
        Node::Prop(_) => None,
    })
}

fn made_item(result: &Json, key: &str, command: &str) -> Result<u64, String> {
    result.get(key).and_then(Json::as_u64).ok_or_else(|| format!("`{command}` did not say what it made"))
}

fn comp_setting(params: &mut Json, name: &str, value: &DocValue) -> Result<(), String> {
    match (name, value) {
        ("name", DocValue::Text(name)) => params["name"] = json!(name),
        ("size", DocValue::Point(size)) if size.len() == 2 => {
            (params["width"], params["height"]) = (json!(size[0].round() as u32), json!(size[1].round() as u32))
        }
        ("frame_rate", DocValue::Number(rate)) => params["frameRate"] = json!(rate),
        ("duration", DocValue::Number(seconds)) => params["duration"] = json!(seconds),
        ("background", DocValue::Color(colour)) => params["background"] = json!(&colour[..3]),
        (name, value) => return Err(format!("a composition's `{name}` cannot be set to {value:?}")),
    }
    Ok(())
}

fn move_items(session: &mut Session, item: ItemId, folder: Option<ItemId>) -> Result<(), String> {
    run(session, "project.move", json!({"items": [item.0], "folder": folder.map(|folder| folder.0)})).map(drop)
}

fn folder_of(parent: &Target) -> Result<Option<ItemId>, String> {
    match *parent {
        Target::Project => Ok(None),
        Target::Item(folder, motion::FOLDER) => Ok(Some(folder)),
        _ => Err("project items sit in the project or in a folder".into()),
    }
}

fn move_node(session: &mut Session, moved: Target, parent: Target, index: Option<u32>) -> Result<(), String> {
    let place = move |len: usize| index.and_then(|index| usize::try_from(index).ok()).map_or(len, |index| index.min(len));
    match (moved, parent) {
        (Target::Item(item, _), parent @ (Target::Project | Target::Item(_, motion::FOLDER))) => move_items(session, item, folder_of(&parent)?),
        (Target::Layer(comp, layer), Target::Item(into, motion::COMP)) => change(session, "Move Layer", move |project| {
            let shown = project.comp(comp).and_then(|from| from.layer(layer)).ok_or("the layer left the composition")?.source.item();
            if comp != into && shown.is_some_and(|shown| project.comp_contains(shown, into)) {
                return Err("a composition cannot contain itself".into());
            }
            let from = &mut project.comp_mut(comp).ok_or("the composition left the project")?.layers;
            let at = from.iter().position(|found| found.id == layer).ok_or("the layer left the composition")?;
            let moved = from.remove(at);
            let layers = &mut project.comp_mut(into).ok_or("the composition left the project")?.layers;
            layers.insert(place(layers.len()), moved);
            Ok(())
        }),
        (Target::Layer(..), _) => Err("a layer moves into a composition".into()),
        (Target::Shape(comp, layer, shape), parent) => {
            let into = shape_holder(&parent)?;
            change(session, "Move Shape", move |project| {
                let item = take(&mut layer_mut(project, comp, layer)?.props, shape).ok_or("the shape item left the layer")?;
                let contents = contents_mut(project, into).map_err(|_| "a shape group cannot move into itself".to_string())?;
                contents.children.insert(place(contents.children.len()), item);
                Ok(())
            })
        }
        _ => Err("EffectCraft cannot move that node there through the document API".into()),
    }
}

/// After layers moved between compositions, a layer follows, or is matted by, a layer of its own composition
/// only: a link that now reaches into another composition is dropped. Layers that moved together keep theirs.
fn unlink_strays(session: &mut Session) -> Result<(), String> {
    let mut strays = Vec::new();
    for (comp, found) in session.project.comps() {
        let gone = |other: LayerId| found.layer(other).is_none();
        let stray = |layer: &effectcraft_project::Layer| layer.parent.is_some_and(gone) || layer.track_matte.is_some_and(|matte| gone(matte.layer));
        strays.extend(found.layers.iter().filter(|layer| stray(layer)).map(|layer| (*comp, layer.id)));
    }
    if strays.is_empty() {
        return Ok(());
    }
    change(session, "Move Layer", move |project| {
        for (comp, layer) in strays {
            let here: Vec<LayerId> = project.comp(comp).map(|comp| comp.layers.iter().map(|layer| layer.id).collect()).unwrap_or_default();
            let layer = layer_mut(project, comp, layer)?;
            layer.parent = layer.parent.filter(|parent| here.contains(parent));
            layer.track_matte = layer.track_matte.filter(|matte| here.contains(&matte.layer));
        }
        Ok(())
    })
}

/// The path a footage node's `file` names, once the file there is the one the plugin was given: the same
/// SHA-256, and the same size when the reference says one.
fn checked_file(session: &Session, file: &DocValue) -> Result<String, String> {
    let DocValue::Struct(file) = file else { return Err("a footage file is its `path`, `digest` and `size`".into()) };
    let Some(DocValue::Text(path)) = file.get("path") else { return Err("a footage file names its `path`".into()) };
    let Some(DocValue::Bytes(digest)) = file.get("digest") else { return Err(format!("{path}: a footage file carries the `digest` of the file it names")) };
    let bytes = session.services.read_file(path).map_err(|why| format!("{path}: {why}"))?;
    let sized = match file.get("size") {
        Some(DocValue::Int(size)) => u64::try_from(*size).ok() == u64::try_from(bytes.len()).ok(),
        _ => true,
    };
    if !sized || Sha256::digest(&bytes).as_slice() != digest.as_slice() {
        return Err(format!("{path} is not the file the plugin was given: its digest is another"));
    }
    Ok(path.clone())
}

fn set_mask(session: &mut Session, (comp, layer, mask): (ItemId, LayerId, u64), name: &str, value: &DocValue, made: &[DocMade]) -> Result<(), String> {
    let part = |session: &Session, id: &str| {
        let found = session.project.comp(comp).and_then(|comp| comp.layer(layer)).and_then(|layer| layer.props.find_group(mask)).and_then(|mask| mask.get(id));
        found.map(|prop| (comp, layer, prop.uid)).ok_or_else(|| format!("the mask has no `{id}`"))
    };
    match (name, value) {
        ("name", DocValue::Text(name)) => {
            let name = name.clone();
            change(session, "Rename Mask", move |project| {
                group_mut(project, comp, layer, mask)?.name = name;
                Ok(())
            })
        }
        ("inverted" | "mode", value) => {
            let value = value.clone();
            change(session, "Mask Mode", move |project| {
                let GroupKind::Mask { mode, inverted, .. } = &mut group_mut(project, comp, layer, mask)?.kind else { return Err("not a mask".into()) };
                match &value {
                    DocValue::Bool(flag) => *inverted = *flag,
                    DocValue::Enum(name) => {
                        let modes =
                            [MaskMode::None, MaskMode::Add, MaskMode::Subtract, MaskMode::Intersect, MaskMode::Lighten, MaskMode::Darken, MaskMode::Difference];
                        *mode =
                            modes.into_iter().find(|mode| format!("{mode:?}").eq_ignore_ascii_case(name)).ok_or_else(|| format!("no mask mode `{name}`"))?;
                    }
                    other => return Err(format!("{other:?} is not a mask mode")),
                }
                Ok(())
            })
        }
        ("points", DocValue::List(points)) => {
            let vertices: Vec<[f64; 2]> =
                points.iter().filter_map(|point| if let DocValue::Point(point) = point { <[f64; 2]>::try_from(point.as_slice()).ok() } else { None }).collect();
            let at = part(session, "path")?;
            change(session, "Mask Path", move |project| {
                let prop = prop_mut(project, at)?;
                if let Value::Path(path) = &mut prop.value
                    && path.vertices.is_empty()
                {
                    let still = vec![[0.0; 2]; vertices.len()];
                    (path.in_tangents, path.out_tangents, path.vertices) = (still.clone(), still, vertices);
                }
                Ok(())
            })
        }
        ("path", value) => {
            let at = part(session, "path")?;
            let closed = matches!(value, DocValue::Path(path) if path.closed);
            set_value(session, at, value, made)?;
            change(session, "Mask Path", move |project| {
                if let Value::Path(path) = &mut prop_mut(project, at)?.value {
                    path.closed = closed;
                }
                Ok(())
            })
        }
        ("opacity", DocValue::Number(opacity)) => set_value(session, part(session, "opacity")?, &DocValue::Number(opacity * 100.0), made),
        ("feather" | "expansion", value) => set_value(session, part(session, name)?, value, made),
        (name, value) => Err(format!("a mask's `{name}` cannot be set to {value:?}")),
    }
}

fn new_layer(session: &mut Session, comp: ItemId, props: &[(PropPath, DocValue)], made: &[DocMade]) -> Result<DocMade, String> {
    let mut params = json!({"comp": comp.0});
    let name = word(given(props, "name"));
    let kind = word(given(props, "kind")).unwrap_or("null");
    if let Some(name) = name.filter(|_| kind != "footage") {
        params["name"] = json!(name);
    }
    let command = match kind {
        "null" => "layer.newNull",
        "solid" => {
            if let Some(DocValue::Color(colour)) = given(props, "solid_colour") {
                params["color"] = json!(&colour[..3]);
            }
            if let Some(DocValue::Point(size)) = given(props, "solid_size")
                && let [width, height] = size.as_slice()
            {
                (params["width"], params["height"]) = (json!(width.round() as u32), json!(height.round() as u32));
            }
            "layer.newSolid"
        }
        "shape" => "layer.newShape",
        "text" => "layer.newText",
        "adjustment" => "layer.newAdjustment",
        "camera" => "layer.newCamera",
        "light" => "layer.newLight",
        "footage" => {
            let item = match (given(props, "source"), given(props, "footage")) {
                (Some(DocValue::Node(Some(source))), _) => node(made, source)?.0,
                (_, Some(DocValue::Int(item))) => u64::try_from(*item).map_err(|_| "a footage item's number is not negative")?,
                _ => return Err("a footage layer names its `source`".into()),
            };
            params["item"] = json!(item);
            "layer.addItem"
        }
        other => return Err(format!("EffectCraft has no `{other}` layer")),
    };
    let result = run(session, command, params)?;
    let layer = result.get("layer").and_then(Json::as_u64).ok_or_else(|| format!("`{command}` did not say which layer it made"))?;
    if session.project.comp(comp).and_then(|comp| comp.layer(LayerId(layer))).is_none() {
        return Err("EffectCraft makes a layer in the open composition only".into());
    }
    if let Some(name) = name.filter(|_| kind == "footage") {
        run(session, "layer.rename", json!({"comp": comp.0, "layer": layer, "name": name}))?;
    }
    Ok(DocMade::Node(NodeRef(layer)))
}

fn apply_preset(session: &mut Session, (comp, layer, effect): (ItemId, LayerId, u64), preset: &str) -> Result<(), String> {
    run(session, "effect.applyPreset", json!({"comp": comp.0, "layer": layer.0, "effect": effect, "preset": preset})).map(drop)
}

fn create(session: &mut Session, kind: &str, parent: Target, props: &[(PropPath, DocValue)], made: &[DocMade]) -> Result<DocMade, String> {
    let group_made = |session: &Session, comp: ItemId, layer: LayerId, of: &str| {
        let found = session.project.comp(comp).and_then(|comp| comp.layer(layer)).and_then(|layer| layer.props.sub(of)).and_then(|group| group.groups().last());
        found.map(|group| group.uid).ok_or_else(|| format!("the layer has no new {of}"))
    };
    if let Some(item) = kind.strip_prefix("shape-") {
        let (comp, layer, group) = shape_holder(&parent)?;
        let mut params = json!({"comp": comp.0, "layer": layer.0, "kind": item});
        if let Some(group) = group {
            params["group"] = json!(group);
        }
        let uid = made_item(&run(session, "layer.addShapeItem", params)?, "uid", "layer.addShapeItem")?;
        for (path, value) in props {
            set(session, Target::Shape(comp, layer, uid), NodeRef(uid), path, value, made)?;
        }
        return Ok(DocMade::Node(NodeRef(uid)));
    }
    match (kind, parent) {
        (motion::COMP, parent @ (Target::Project | Target::Item(_, motion::FOLDER))) => {
            let mut params = json!({"open": false});
            props.iter().try_for_each(|(path, value)| comp_setting(&mut params, &motion::prop_text(path)?, value))?;
            let comp = made_item(&run(session, "comp.new", params)?, "comp", "comp.new")?;
            if let Some(folder) = folder_of(&parent)? {
                move_items(session, ItemId(comp), Some(folder))?;
            }
            Ok(DocMade::Node(NodeRef(comp)))
        }
        (motion::FOLDER, parent @ (Target::Project | Target::Item(_, motion::FOLDER))) => {
            let mut params = json!({"name": word(given(props, "name")).unwrap_or("Folder")});
            if let Some(folder) = folder_of(&parent)? {
                params["parent"] = json!(folder.0);
            }
            Ok(DocMade::Node(NodeRef(made_item(&run(session, "project.newFolder", params)?, "item", "project.newFolder")?)))
        }
        (motion::FOOTAGE, parent @ (Target::Project | Target::Item(_, motion::FOLDER))) => {
            let path = checked_file(session, given(props, "file").ok_or("new footage names its `file`")?)?;
            let imported = run(session, "file.import", json!({"paths": [path], "importAs": "footage"}))?;
            let item = imported.get("items").and_then(|items| items.get(0)).and_then(Json::as_u64).map(ItemId);
            let item = item.filter(|item| matches!(find(&session.project, NodeRef(item.0)), Some(Found::Footage(_))));
            let item = item.ok_or_else(|| match imported.get("errors").and_then(|errors| errors.get(0)).and_then(Json::as_str) {
                Some(why) => why.to_string(),
                None => format!("{path} did not import as footage"),
            })?;
            if let Some(name) = word(given(props, "name")) {
                run(session, "project.rename", json!({"item": item.0, "name": name}))?;
            }
            if let Some(folder) = folder_of(&parent)? {
                move_items(session, item, Some(folder))?;
            }
            Ok(DocMade::Node(NodeRef(item.0)))
        }
        (motion::LAYER, Target::Item(comp, motion::COMP)) => new_layer(session, comp, props, made),
        (motion::EFFECT, Target::Layer(comp, layer)) => {
            let effect = word(given(props, "effect")).ok_or("a new effect names its `effect`")?;
            run(session, "effect.apply", json!({"comp": comp.0, "layer": layer.0, "effect": effect}))?;
            let uid = group_made(session, comp, layer, "effects")?;
            if let Some(preset) = word(given(props, super::APPLY_PRESET)) {
                apply_preset(session, (comp, layer, uid), preset)?;
            }
            let own = |path: &PropPath| *path != PropPath::from("effect") && *path != PropPath::from(super::APPLY_PRESET);
            for (path, value) in props.iter().filter(|(path, _)| own(path)) {
                let at = place(&session.project, NodeRef(uid), path)?;
                set_value(session, at, value, made)?;
            }
            Ok(DocMade::Node(NodeRef(uid)))
        }
        (motion::MASK, Target::Layer(comp, layer)) => {
            run(session, "layer.addMask", json!({"comp": comp.0, "layer": layer.0, "shape": "rect"}))?;
            let uid = group_made(session, comp, layer, "masks")?;
            if let Some(DocValue::Path(path)) = given(props, "path")
                && path.vertices.is_empty()
            {
                change(session, "Mask Path", move |project| {
                    if let Some(Value::Path(shape)) = group_mut(project, comp, layer, uid)?.get_mut("path").map(|prop| &mut prop.value) {
                        (shape.vertices, shape.in_tangents, shape.out_tangents) = (Vec::new(), Vec::new(), Vec::new());
                    }
                    Ok(())
                })?;
            }
            let order = ["path", "points", "name", "inverted", "mode", "feather", "expansion", "opacity"];
            for name in order {
                let Some(value) = given(props, name) else { continue };
                let empty_path = matches!((name, value), ("path", DocValue::Path(path)) if path.vertices.is_empty());
                if !empty_path {
                    set_mask(session, (comp, layer, uid), name, value, made)?;
                }
            }
            Ok(DocMade::Node(NodeRef(uid)))
        }
        (motion::MARKER, owner @ (Target::Item(_, motion::COMP) | Target::Layer(..))) => {
            let time = amount(given(props, "time")).unwrap_or_default();
            let mut params = json!({"new": true, "time": time, "duration": amount(given(props, "duration")).unwrap_or_default(), "comment": word(given(props, "comment")).unwrap_or_default()});
            let (owner, comp) = match owner {
                Target::Layer(comp, layer) => {
                    params["layer"] = json!(layer.0);
                    (layer.0, comp)
                }
                Target::Item(comp, _) => (comp.0, comp),
                _ => return Err("a marker sits on a composition or a layer".into()),
            };
            params["comp"] = json!(comp.0);
            run(session, "markers.set", params)?;
            let markers = match find(&session.project, NodeRef(owner)) {
                Some(Found::Layer(_, layer)) => layer.markers.len(),
                Some(Found::Comp(item)) => match &item.kind {
                    effectcraft_project::ItemKind::Comp(comp) => comp.markers.len(),
                    _ => 0,
                },
                _ => 0,
            };
            Ok(DocMade::Node(marker_node(owner, markers.saturating_sub(1))))
        }
        (motion::EXPRESSION, owner @ (Target::Layer(..) | Target::Effect(..))) => {
            let under = match owner {
                Target::Layer(_, layer) => NodeRef(layer.0),
                Target::Effect(_, _, effect) => NodeRef(effect),
                _ => return Err("an expression drives a property of a layer or an effect".into()),
            };
            let driven = motion::prop_from_text(word(given(props, "prop")).ok_or("a new expression names the `prop` it drives")?);
            let (comp, layer, uid) = place(&session.project, under, &driven)?;
            let text = word(given(props, "text")).unwrap_or_default();
            run(session, "prop.setExpression", json!({"comp": comp.0, "layer": layer.0, "prop": uid, "expression": text}))?;
            Ok(DocMade::Node(NodeRef(EXPRESSION | uid)))
        }
        (kind, _) => Err(format!("EffectCraft cannot make a {kind} there through the document API")),
    }
}

fn set(session: &mut Session, at: Target, node_ref: NodeRef, prop: &PropPath, value: &DocValue, made: &[DocMade]) -> Result<(), String> {
    let name = motion::prop_text(prop)?;
    match (at, name.as_str(), value) {
        (Target::Layer(comp, layer), "name", DocValue::Text(name)) => {
            run(session, "layer.rename", json!({"comp": comp.0, "layer": layer.0, "name": name})).map(drop)
        }
        (Target::Layer(comp, layer), "parent", DocValue::Node(parent)) => {
            let parent = parent.as_ref().map(|parent| node(made, parent)).transpose()?;
            run(session, "layer.setParent", json!({"comp": comp.0, "layers": [layer.0], "parent": parent.map(|parent| parent.0)})).map(drop)
        }
        (Target::Layer(comp, layer), "source", DocValue::Node(Some(source))) => {
            let item = node(made, source)?;
            run(session, "layer.replaceSource", json!({"comp": comp.0, "layer": layer.0, "item": item.0})).map(drop)
        }
        (Target::Layer(..), fixed @ ("kind" | "solid_colour" | "solid_size" | "footage" | "source"), _) => {
            Err(format!("a layer's `{fixed}` is set when the layer is made"))
        }
        (Target::Shape(comp, layer, shape), "name", DocValue::Text(name)) => {
            let name = name.clone();
            change(session, "Rename Shape", move |project| {
                group_mut(project, comp, layer, shape)?.name = name;
                Ok(())
            })
        }
        (Target::Effect(comp, layer, effect), super::APPLY_PRESET, DocValue::Text(preset)) => apply_preset(session, (comp, layer, effect), preset),
        (Target::Layer(..) | Target::Effect(..) | Target::Shape(..), _, value) => set_value(session, place(&session.project, node_ref, prop)?, value, made),
        (Target::Mask(comp, layer, mask), name, value) => set_mask(session, (comp, layer, mask), name, value, made),
        (Target::Expression(layer, uid), "text", DocValue::Text(text)) => {
            run(session, "prop.setExpression", json!({"layer": layer.0, "prop": uid, "expression": text})).map(drop)
        }
        (Target::Item(item, _), "name", DocValue::Text(name)) => run(session, "project.rename", json!({"item": item.0, "name": name})).map(drop),
        (Target::Item(item, motion::FOOTAGE), "file", file) => {
            let path = checked_file(session, file)?;
            run(session, "file.replaceFootage", json!({"item": item.0, "path": path})).map(drop)
        }
        (Target::Item(comp, motion::COMP), name, value) => {
            let mut params = json!({"comp": comp.0});
            comp_setting(&mut params, name, value)?;
            run(session, "comp.settings", params).map(drop)
        }
        (_, name, _) => Err(format!("EffectCraft cannot set `{name}` of node {} through the document API", node_ref.0)),
    }
}

fn apply(
    session: &mut Session,
    op: &DocOp,
    made: &[DocMade],
    data: &mut dyn FnMut(&mut Session, Option<LayerId>, &str, Option<&[u8]>) -> Result<(), String>,
) -> Result<DocMade, String> {
    match op {
        DocOp::Create { kind, parent, props, .. } => {
            let parent = target(&session.project, node(made, parent)?)?;
            return create(session, kind, parent, props, made);
        }
        DocOp::Delete { node: gone } => match target(&session.project, node(made, gone)?)? {
            Target::Layer(comp, layer) => {
                run(session, "edit.clear", json!({"comp": comp.0, "layers": [layer.0]}))?;
                if session.project.comp(comp).is_some_and(|comp| comp.layer(layer).is_some()) {
                    return Err(format!("layer {} could not be removed", layer.0));
                }
            }
            Target::Effect(comp, layer, effect) => {
                run(session, "effect.remove", json!({"comp": comp.0, "layer": layer.0, "effect": effect}))?;
            }
            Target::Expression(layer, uid) => {
                let comp = layers(&session.project).find(|(_, found)| found.id == layer).map(|(comp, _)| comp).ok_or("the layer left the project")?;
                change(session, "Remove Expression", move |project| {
                    prop_mut(project, (comp, layer, uid))?.expr = None;
                    Ok(())
                })?;
            }
            Target::Shape(comp, layer, shape) => change(session, "Delete Shape", move |project| {
                take(&mut layer_mut(project, comp, layer)?.props, shape).map(drop).ok_or_else(|| "the shape item left the layer".to_string())
            })?,
            Target::Item(folder, motion::FOLDER) => {
                run(session, "project.delete", json!({"items": [folder.0]}))?;
            }
            _ => return Err("EffectCraft deletes layers, effects, expressions, shape content and folders through the document API".into()),
        },
        DocOp::Duplicate { node: copied, .. } => match target(&session.project, node(made, copied)?)? {
            Target::Layer(comp, layer) => {
                let before: Vec<LayerId> = session.project.comp(comp).map(|comp| comp.layers.iter().map(|layer| layer.id).collect()).unwrap_or_default();
                run(session, "edit.duplicate", json!({"comp": comp.0, "layers": [layer.0]}))?;
                let copy = session.project.comp(comp).and_then(|comp| comp.layers.iter().map(|layer| layer.id).find(|id| !before.contains(id)));
                return copy.map(|copy| DocMade::Node(NodeRef(copy.0))).ok_or_else(|| "the layer was not duplicated".into());
            }
            Target::Item(comp, motion::COMP) => {
                let copied = run(session, "project.duplicate", json!({"items": [comp.0]}))?;
                let copy = copied.get("items").and_then(|items| items.get(0)).and_then(Json::as_u64);
                return copy.map(|copy| DocMade::Node(NodeRef(copy))).ok_or_else(|| "the composition was not duplicated".into());
            }
            _ => return Err("EffectCraft duplicates layers and compositions through the document API".into()),
        },
        DocOp::Move { node: moved, parent, index } => {
            let moved = target(&session.project, node(made, moved)?)?;
            let parent = target(&session.project, node(made, parent)?)?;
            move_node(session, moved, parent, *index)?;
        }
        DocOp::Set { node: changed, prop, value } => {
            let changed = node(made, changed)?;
            let at = target(&session.project, changed)?;
            set(session, at, changed, prop, value, made)?;
        }
        DocOp::SetKeys { node: keyed, prop, keys, replace } => {
            let at = place(&session.project, node(made, keyed)?, prop)?;
            let (keys, replace, made) = (keys.clone(), *replace, made.to_vec());
            change(session, "Set Keyframes", move |project| {
                let layer = layer_mut(project, at.0, at.1)?;
                let pace = super::pace(layer);
                let times = keys.iter().map(|key| seconds(key.time).map(|time| layer.layer_time(time))).collect::<Result<Vec<Tick>, String>>()?;
                let prop = layer.props.find_mut(at.2).ok_or("the property left the layer")?;
                let frame = |(key, time): (&Key, Tick)| keyframe(key, (time, pace), &prop.value, &made, prop.keys.iter().find(|was| was.time == time));
                let mut frames = keys.iter().zip(times).map(frame).collect::<Result<Vec<_>, String>>()?;
                let spatial = prop.spatial;
                for frame in &mut frames {
                    keep_played(&prop.keys, spatial, frame);
                }
                if replace {
                    prop.keys.clear();
                }
                for frame in frames {
                    match prop.keys.binary_search_by(|held| held.time.cmp(&frame.time)) {
                        Ok(at) => prop.keys[at] = frame,
                        Err(at) => prop.keys.insert(at, frame),
                    }
                }
                Ok(())
            })?;
        }
        DocOp::RemoveKeys { node: keyed, prop, times } => {
            let at = place(&session.project, node(made, keyed)?, prop)?;
            let times = times.iter().map(|time| seconds(*time)).collect::<Result<Vec<Tick>, String>>()?;
            change(session, "Remove Keyframes", move |project| {
                let layer = layer_mut(project, at.0, at.1)?;
                let held: Vec<Tick> = layer.props.find(at.2).ok_or("the property left the layer")?.keys.iter().map(|key| key.time).collect();
                let mut gone = Vec::with_capacity(times.len());
                for time in times {
                    let own = layer.layer_time(time);
                    let found = held.iter().find(|held| **held == own || layer.comp_time(**held) == time);
                    gone.push(*found.ok_or_else(|| format!("no key at {}", time.seconds()))?);
                }
                layer.props.find_mut(at.2).ok_or("the property left the layer")?.keys.retain(|key| !gone.contains(&key.time));
                Ok(())
            })?;
        }
        DocOp::Select { nodes } => {
            let mut picked = Vec::with_capacity(nodes.len());
            for picked_node in nodes {
                match target(&session.project, node(made, picked_node)?)? {
                    Target::Layer(_, layer) => picked.push(layer.0),
                    _ => return Err("EffectCraft selects layers through the document API".into()),
                }
            }
            run(session, "layer.select", json!({"layers": picked}))?;
        }
        DocOp::SetData { node: owner, key, value } => {
            let layer = match owner {
                Some(owner) => match target(&session.project, node(made, owner)?)? {
                    Target::Layer(_, layer) => Some(layer),
                    Target::Project => None,
                    _ => return Err("EffectCraft keeps plugin data on the project and on layers".into()),
                },
                None => None,
            };
            data(session, layer, key, value.as_deref())?;
        }
        DocOp::Command { id, params } => return run(session, id, params.clone()).map(DocMade::Command),
    }
    Ok(DocMade::Nothing)
}

/// Applies `edit` as one undo step named by its label, or changes nothing when a step fails, and says what each
/// step made. `data` writes a plugin's data; the kit has already checked the edit against [`super::schema`].
pub fn edit(session: &mut Session, edit: &DocEdit, data: DataWriter) -> Result<Vec<DocMade>, String> {
    let applied = crate::cmd::atomic(session, &edit.label, |session| {
        let mut made = Vec::with_capacity(edit.ops.len());
        for (at, op) in edit.ops.iter().enumerate() {
            let step = apply(session, op, &made, data).map_err(|why| EngineError::Other(format!("step {at}: {why}")))?;
            made.push(step);
        }
        if edit.ops.iter().any(|op| matches!(op, DocOp::Move { .. })) {
            unlink_strays(session).map_err(EngineError::Other)?;
        }
        Ok(made)
    });
    applied.map_err(|error| error.to_string())
}
