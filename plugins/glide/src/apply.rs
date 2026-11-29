use std::collections::BTreeMap;
use std::collections::btree_map::Entry;

use craft_plugin::KeyTarget;
use craft_plugin::doc::{self, Interp};
use craft_plugin::doc_core::{self, DocEdit, DocOp, DocValue, Key, motion};

use crate::curve::{Curve, Ease};
use crate::selection::{self, Pair, PropertyKeys};
use crate::spatial;

pub const APPLY_LABEL: &str = "Glide: Apply Curve";
const NOTHING_SELECTED: &str = "Select two or more neighbouring keyframes on a property.";
const ONLY_SINGLE_KEYS: &str = "Each property has only one selected keyframe: select two or more neighbouring keyframes.";
const NO_NEIGHBOURS: &str = "The selected keyframes are not neighbours: select keyframes that follow each other.";
const NO_CURVE: &str = "The first selected keyframes hold or keep the same value, so there is no curve to read.";
const UNSHAPED: &str = "Glide cannot read the interpolation of a selected keyframe.";
const UNSET_INFLUENCE: f64 = 100.0 / 6.0;
const PERCENT: f64 = 100.0;
const IN: usize = 0;
const OUT: usize = 1;

struct Segment<'a> {
    pair: Pair<'a>,
    deltas: Vec<f64>,
}

struct Gathered<'a> {
    eased: Vec<(&'a PropertyKeys, Vec<Segment<'a>>)>,
    single: usize,
    apart: usize,
}

impl<'a> Segment<'a> {
    fn new(pair: Pair<'a>) -> Result<Segment<'a>, String> {
        Ok(Segment { deltas: deltas(&pair)?, pair })
    }
}

fn plural(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

fn gather(properties: &[PropertyKeys]) -> Result<Gathered<'_>, String> {
    let mut gathered = Gathered { eased: Vec::new(), single: 0, apart: 0 };
    for property in properties {
        if property.selected.indices.len() < 2 {
            gathered.single += 1;
            continue;
        }
        let pairs = property.pairs();
        if pairs.is_empty() {
            gathered.apart += 1;
        }
        let segments = pairs.into_iter().map(Segment::new).collect::<Result<Vec<_>, String>>()?;
        if !segments.is_empty() {
            gathered.eased.push((property, segments));
        }
    }
    Ok(gathered)
}

fn missing_pairs(gathered: &Gathered) -> &'static str {
    match (gathered.single, gathered.apart) {
        (_, apart) if apart > 0 => NO_NEIGHBOURS,
        (single, _) if single > 0 => ONLY_SINGLE_KEYS,
        _ => NOTHING_SELECTED,
    }
}

fn deltas(pair: &Pair) -> Result<Vec<f64>, String> {
    if spatial::is_spatial(&pair.property.selected.prop, &pair.property.keys) {
        let length = spatial::path_length(pair.start, pair.end).ok_or_else(|| format!("Could not measure the motion path of {}.", pair.property.name()))?;
        return Ok(vec![length]);
    }
    Ok(pair.component_deltas().unwrap_or_else(|| vec![1.0]))
}

fn shape(key: &Key) -> Result<doc::Key, String> {
    let valueless = Key { value: DocValue::Number(0.0), ..key.clone() };
    motion::motion_key(&valueless).ok_or_else(|| UNSHAPED.to_string())
}

fn resize(shape: &mut doc::Key, dims: usize) {
    if shape.ease.len() != dims {
        let unset = doc::Ease { speed: 0.0, influence: UNSET_INFLUENCE };
        shape.ease = (0..dims).map(|dim| shape.ease.get(dim).or(shape.ease.first()).copied().unwrap_or([unset; 2])).collect();
    }
}

fn set_side(shape: &mut doc::Key, side: usize, dim: usize, ease: Ease) {
    if let Some(sides) = shape.ease.get_mut(dim) {
        sides[side] = doc::Ease { speed: ease.speed, influence: ease.influence * PERCENT };
        shape.interp[side] = Interp::Bezier;
    }
}

fn release(shape: &mut doc::Key) {
    if shape.auto_bezier {
        shape.interp = [Interp::Bezier; 2];
    }
    (shape.auto_bezier, shape.continuous, shape.roving) = (false, false, false);
}

fn eased(curve: Curve, property: &PropertyKeys, segments: &[Segment]) -> Result<Vec<Key>, String> {
    let mut shapes: BTreeMap<usize, doc::Key> = BTreeMap::new();
    for segment in segments {
        let duration = segment.pair.duration()?;
        let ends = [(segment.pair.index, OUT), (segment.pair.index + 1, IN)];
        for (index, side) in ends {
            let key = property.keys.get(index).ok_or(UNSHAPED)?;
            let shape = match shapes.entry(index) {
                Entry::Occupied(found) => found.into_mut(),
                Entry::Vacant(empty) => {
                    let mut shape = shape(key)?;
                    release(&mut shape);
                    empty.insert(shape)
                }
            };
            resize(shape, segment.deltas.len());
            for (dim, delta) in segment.deltas.iter().enumerate() {
                let slope = delta / duration;
                let ease = if side == OUT { curve.outgoing(slope) } else { curve.incoming(slope) };
                set_side(shape, side, dim, ease);
            }
        }
    }
    let rewritten = shapes.into_iter().filter_map(|(index, shape)| {
        let key = property.keys.get(index)?;
        Some(Key { time: key.time, value: key.value.clone(), more: motion::key(&shape).more })
    });
    Ok(rewritten.collect())
}

fn plan(curve: Curve, label: &str, gathered: &Gathered) -> Result<(DocEdit, usize), String> {
    let mut edit = DocEdit::new(label);
    let mut changed = 0;
    for (property, segments) in &gathered.eased {
        let keys = eased(curve, property, segments)?;
        changed += keys.len();
        let (node, prop) = (property.selected.node.into(), property.selected.prop.clone());
        edit.step(DocOp::SetKeys { node, prop, keys, replace: false });
    }
    Ok((edit, changed))
}

fn summary(keys: usize, gathered: &Gathered) -> String {
    let applied = format!("Applied to {} on {}", plural(keys, "key", "keys"), plural(gathered.eased.len(), "property", "properties"));
    let mut skipped = Vec::new();
    if gathered.single > 0 {
        skipped.push(format!("{} with one selected key", plural(gathered.single, "property", "properties")));
    }
    if gathered.apart > 0 {
        skipped.push(format!("{} whose selected keys are not neighbours", plural(gathered.apart, "property", "properties")));
    }
    if skipped.is_empty() { applied } else { format!("{applied}; skipped {}", skipped.join(" and ")) }
}

pub fn apply(selected: &[KeyTarget], curve: Curve, label: &str) -> Result<String, String> {
    let properties = selection::read(selected)?;
    let gathered = gather(&properties)?;
    if gathered.eased.is_empty() {
        return Err(missing_pairs(&gathered).into());
    }
    let (edit, keys) = plan(curve, label, &gathered)?;
    doc_core::edit(edit).map_err(|error| error.0)?;
    Ok(summary(keys, &gathered))
}

fn side_ease(shape: &doc::Key, side: usize, dim: usize, slope: f64) -> Option<Ease> {
    match shape.interp[side] {
        Interp::Hold => None,
        Interp::Linear => Some(Ease { speed: slope, influence: UNSET_INFLUENCE / PERCENT }),
        Interp::Bezier => shape.ease.get(dim).map(|sides| Ease { speed: sides[side].speed, influence: sides[side].influence / PERCENT }),
    }
}

fn curve_of(segment: &Segment) -> Result<Option<Curve>, String> {
    let (start, end, duration) = (shape(segment.pair.start)?, shape(segment.pair.end)?, segment.pair.duration()?);
    Ok(segment.deltas.iter().enumerate().find_map(|(dim, delta)| {
        let slope = delta / duration;
        Curve::from_eases(side_ease(&start, OUT, dim, slope)?, side_ease(&end, IN, dim, slope)?, slope)
    }))
}

pub fn read(selected: &[KeyTarget]) -> Result<(Curve, String), String> {
    let properties = selection::read(selected)?;
    for property in &properties {
        if let Some(pair) = property.pairs().into_iter().next() {
            return curve_of(&Segment::new(pair)?)?.map(|curve| (curve, property.name())).ok_or_else(|| NO_CURVE.to_string());
        }
    }
    Err(if properties.iter().any(|property| property.selected.indices.len() >= 2) {
        NO_NEIGHBOURS
    } else if properties.is_empty() {
        NOTHING_SELECTED
    } else {
        ONLY_SINGLE_KEYS
    }
    .into())
}
