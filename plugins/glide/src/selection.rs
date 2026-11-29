use craft_plugin::KeyTarget;
use craft_plugin::doc_core::{self, DocInfo, DocRead, DocValue, Key, NodeRef, PropPath, Seg, Time};

#[derive(Clone, Debug, PartialEq)]
pub struct SelectedProp {
    pub node: NodeRef,
    pub prop: PropPath,
    pub indices: Vec<usize>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PropertyKeys {
    pub selected: SelectedProp,
    pub keys: Vec<Key>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pair<'a> {
    pub property: &'a PropertyKeys,
    pub index: usize,
    pub start: &'a Key,
    pub end: &'a Key,
}

pub fn group(targets: &[KeyTarget]) -> Vec<SelectedProp> {
    let mut props: Vec<SelectedProp> = Vec::new();
    for target in targets {
        let index = target.index as usize;
        match props.iter_mut().find(|found| found.node == target.node && found.prop == target.prop) {
            Some(found) => found.indices.push(index),
            None => props.push(SelectedProp { node: target.node, prop: target.prop.clone(), indices: vec![index] }),
        }
    }
    for found in &mut props {
        found.indices.sort_unstable();
        found.indices.dedup();
    }
    props
}

pub fn read(targets: &[KeyTarget]) -> Result<Vec<PropertyKeys>, String> {
    let selected = group(targets);
    if selected.is_empty() {
        return Ok(Vec::new());
    }
    let reads = selected.iter().map(|found| DocRead::Keys { node: found.node, prop: found.prop.clone() }).collect();
    let answers = doc_core::read(reads).map_err(|error| error.0)?;
    selected.into_iter().zip(answers).map(|(selected, answer)| PropertyKeys::new(selected, answer)).collect()
}

fn seconds(key: &Key) -> Result<f64, String> {
    match key.time {
        Time::Seconds(seconds) => Ok(seconds),
        Time::Count(_) => Err("Glide eases keys timed in seconds.".into()),
    }
}

fn components(value: &DocValue) -> Option<Vec<f64>> {
    match value {
        DocValue::Number(number) => Some(vec![*number]),
        DocValue::Int(number) => Some(vec![*number as f64]),
        DocValue::Point(point) => Some(point.clone()),
        DocValue::Color(color) => Some(color.iter().map(|part| f64::from(*part)).collect()),
        _ => None,
    }
}

impl PropertyKeys {
    fn new(selected: SelectedProp, answer: DocInfo) -> Result<PropertyKeys, String> {
        let DocInfo::Keys(keys) = answer else { return Err(format!("the app answered {answer:?} where keyframes were asked for")) };
        if selected.indices.iter().any(|index| *index >= keys.len()) {
            return Err("The selected keyframes have changed: select them again.".into());
        }
        Ok(PropertyKeys { selected, keys })
    }

    pub fn name(&self) -> String {
        let last = self.selected.prop.0.iter().rev().find_map(|seg| match seg {
            Seg::Name(name) => Some(name.replace('_', " ")),
            Seg::Index(_) => None,
        });
        let name = last.unwrap_or_default();
        let mut letters = name.chars();
        letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
    }

    pub fn pairs(&self) -> Vec<Pair<'_>> {
        let neighbours = self.selected.indices.windows(2).filter(|window| window[1] == window[0] + 1);
        neighbours
            .filter_map(|window| Some(Pair { property: self, index: window[0], start: self.keys.get(window[0])?, end: self.keys.get(window[1])? }))
            .collect()
    }
}

impl Pair<'_> {
    pub fn duration(&self) -> Result<f64, String> {
        Ok(seconds(self.end)? - seconds(self.start)?)
    }

    pub fn component_deltas(&self) -> Option<Vec<f64>> {
        match (components(&self.start.value), components(&self.end.value)) {
            (Some(a), Some(b)) if a.len() == b.len() => Some(a.iter().zip(&b).map(|(a, b)| b - a).collect()),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_plugin::doc::BezierPath;
    use std::collections::BTreeMap;

    fn target(prop: &str, index: u32) -> KeyTarget {
        KeyTarget { node: NodeRef(4), prop: prop.into(), index }
    }

    fn key(time: f64) -> Key {
        Key { time: Time::Seconds(time), value: DocValue::Number(time), more: BTreeMap::new() }
    }

    #[test]
    fn selected_keys_group_by_property_in_key_order() {
        let grouped = group(&[target("transform/opacity", 1), target("transform/position", 0), target("transform/opacity", 0), target("transform/opacity", 1)]);
        let summary: Vec<_> = grouped.into_iter().map(|found| (found.prop, found.indices)).collect();
        assert_eq!(summary, vec![("transform/opacity".into(), vec![0, 1]), ("transform/position".into(), vec![0])]);
    }

    #[test]
    fn non_numeric_values_are_eased_as_overall_progress() {
        assert_eq!(components(&DocValue::Path(BezierPath::default())), None);
        assert_eq!(components(&DocValue::Text("x".into())), None);
        assert_eq!(components(&DocValue::Number(3.5)), Some(vec![3.5]));
        assert_eq!(components(&DocValue::Color([1.0, 0.0, 0.5, 1.0])), Some(vec![1.0, 0.0, 0.5, 1.0]));
    }

    #[test]
    fn only_neighbouring_selected_keys_form_pairs() {
        let selected = SelectedProp { node: NodeRef(1), prop: "transform/rotation".into(), indices: vec![0, 1, 3, 4] };
        let property = PropertyKeys { selected, keys: (0..5).map(|time| key(f64::from(time))).collect() };
        let spans: Vec<_> = property.pairs().iter().map(|pair| (pair.start.time, pair.end.time)).collect();
        assert_eq!(spans, vec![(Time::Seconds(0.0), Time::Seconds(1.0)), (Time::Seconds(3.0), Time::Seconds(4.0))]);
        assert_eq!(property.name(), "Rotation");
    }
}
