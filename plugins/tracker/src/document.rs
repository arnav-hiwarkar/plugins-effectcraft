use std::collections::BTreeMap;

use craft_plugin::doc::LayerInfo;
use craft_plugin::doc_core::{self, DocInfo, DocRead, DocValue, Filter, NodeRef, Seg, Time, motion};
use craft_plugin::prelude::*;

const POSITION: &str = "position";
const ANCHOR: &str = "anchor";
const SEPARATED: &str = "positionX";
const KEYED: [&str; 4] = [ANCHOR, POSITION, "scale", "rotation"];
const RESTING: [(&str, f64); 3] = [("scale", 100.0), ("rotation", 0.0), ("skew", 0.0)];
const NOT_MAPPABLE: &str = "the tracked layer must not be scaled, rotated, skewed or animated, so its pixels map to the composition by one offset";

pub struct Placed {
    pub layer: LayerInfo,
    pub transform: BTreeMap<String, DocValue>,
}

fn answer(read: DocRead) -> Result<DocInfo> {
    Ok(doc_core::read(vec![read])?.into_iter().next().ok_or("the app gave no answer")?)
}

pub fn open_comp() -> Result<NodeRef> {
    match answer(DocRead::Active)? {
        DocInfo::Node(Some(comp)) => Ok(comp.node),
        _ => Err("there is no active composition".into()),
    }
}

fn values(read: DocRead) -> Result<Vec<Option<DocValue>>> {
    match answer(read)? {
        DocInfo::Values(values) => Ok(values),
        other => Err(format!("the app answered {other:?} where values were asked for").into()),
    }
}

pub fn effect_on(layer: NodeRef, effect: &str) -> Result<Option<NodeRef>> {
    let is_effect = Filter { prop: "effect".into(), equals: DocValue::Text(effect.into()) };
    let find = DocRead::Find { kind: Some(motion::EFFECT.into()), under: Some(layer), where_: Some(is_effect) };
    match answer(find)? {
        DocInfo::Nodes(found) => Ok(found.first().map(|found| found.node)),
        other => Err(format!("the app answered {other:?} where effects were asked for").into()),
    }
}

pub fn box_read(effect: NodeRef, time: f64) -> DocRead {
    let props = ["min", "max", "search"].map(Into::into).to_vec();
    DocRead::Get { node: effect, props, at: Some(Time::Seconds(time)) }
}

pub fn tracking_box(effect: NodeRef, time: f64) -> Result<([f64; 2], [f64; 2], f64)> {
    let found = values(box_read(effect, time))?;
    let corner = |at: usize| match found.get(at) {
        Some(Some(DocValue::Point(point))) => <[f64; 2]>::try_from(point.as_slice()).ok(),
        _ => None,
    };
    let Some(Some(DocValue::Number(search))) = found.get(2) else { return Err("the search range is not a number".into()) };
    Ok((corner(0).ok_or("the box has no top left corner")?, corner(1).ok_or("the box has no bottom right corner")?, *search))
}

pub fn placed(layer: NodeRef, time: f64) -> Result<Placed> {
    let info = answer(motion::layer_read(layer))?;
    let every = DocRead::Get { node: layer, props: Vec::new(), at: Some(Time::Seconds(time)) };
    let Some(Some(DocValue::Struct(mut every))) = values(every)?.into_iter().next() else {
        return Err("the app did not list the properties of the layer".into());
    };
    let Some(DocValue::Struct(transform)) = every.remove("transform") else { return Err("the layer has no transform".into()) };
    Ok(Placed { layer: motion::layer_info(layer, &info)?, transform })
}

pub fn require_flat(placed: &Placed, role: &str) -> Result<()> {
    if placed.layer.parent.is_some() || placed.layer.three_d || placed.transform.contains_key(SEPARATED) {
        return Err(format!("the {role} layer must be a 2D layer with no parent and one Position property").into());
    }
    Ok(())
}

fn numbers(value: &DocValue) -> Vec<f64> {
    match value {
        DocValue::Number(number) => vec![*number],
        DocValue::Point(point) => point.clone(),
        _ => Vec::new(),
    }
}

fn drives_geometry(path: &str) -> bool {
    path.strip_prefix("transform/").is_some_and(|prop| KEYED.contains(&prop) || prop == "skew")
}

fn animated(layer: NodeRef, placed: &Placed) -> Result<bool> {
    for prop in KEYED.iter().filter(|prop| placed.transform.contains_key(**prop)) {
        let path = doc_core::PropPath(vec![Seg::Name("transform".into()), Seg::Name((*prop).into())]);
        match answer(DocRead::Keys { node: layer, prop: path })? {
            DocInfo::Keys(keys) if keys.is_empty() => {}
            _ => return Ok(true),
        }
    }
    let find = DocRead::Find { kind: Some(motion::EXPRESSION.into()), under: Some(layer), where_: None };
    let DocInfo::Nodes(expressions) = answer(find)? else { return Err("the app did not list the expressions of the layer".into()) };
    for expression in expressions {
        let driven = values(DocRead::Get { node: expression.node, props: vec!["prop".into()], at: None })?;
        if matches!(driven.first(), Some(Some(DocValue::Text(path))) if drives_geometry(path)) {
            return Ok(true);
        }
    }
    Ok(false)
}

pub fn layer_to_comp(layer: NodeRef, placed: &Placed) -> Result<[f64; 2]> {
    let moved = RESTING.iter().any(|(prop, rest)| placed.transform.get(*prop).is_some_and(|value| numbers(value).iter().any(|v| (v - rest).abs() >= 1e-9)));
    if moved || animated(layer, placed)? {
        return Err(NOT_MAPPABLE.into());
    }
    let point = |prop: &str, axis: usize| placed.transform.get(prop).and_then(|value| numbers(value).get(axis).copied()).unwrap_or(0.0);
    Ok([0, 1].map(|axis| point(POSITION, axis) - point(ANCHOR, axis)))
}
