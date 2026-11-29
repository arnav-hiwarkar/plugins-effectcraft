use std::collections::{BTreeMap, BTreeSet};

use craft_plugin::doc_core::{DocEdit, DocOp, DocValue, NodeRef, Ref, motion};

use crate::project::{Reader, children, load, values};

pub const LABEL: &str = "Duplicate Comp Deep";

#[derive(Clone, Copy)]
struct Nested {
    layer: NodeRef,
    shows: NodeRef,
}

fn nesting(read: Reader, comp: NodeRef, compositions: &BTreeSet<NodeRef>) -> Result<BTreeMap<NodeRef, Vec<Nested>>, String> {
    let mut found: BTreeMap<NodeRef, Vec<Nested>> = BTreeMap::new();
    let mut waiting = vec![comp];
    while let Some(comp) = waiting.pop() {
        if found.contains_key(&comp) {
            continue;
        }
        let inside = children(read, &[comp])?.into_iter().flatten();
        let layers: Vec<NodeRef> = inside.filter(|(_, kind)| kind == motion::LAYER).map(|(node, _)| node).collect();
        let mut nested = Vec::new();
        for (layer, source) in layers.iter().zip(values(read, &layers, &["source"])?) {
            if let Some(Some(DocValue::Node(Some(Ref::Node(shows))))) = source.into_iter().next()
                && compositions.contains(&shows)
            {
                nested.push(Nested { layer: *layer, shows });
                waiting.push(shows);
            }
        }
        found.insert(comp, nested);
    }
    Ok(found)
}

fn innermost_first(comp: NodeRef, nesting: &BTreeMap<NodeRef, Vec<Nested>>, entered: &mut BTreeSet<NodeRef>, order: &mut Vec<NodeRef>) -> Result<(), String> {
    if order.contains(&comp) {
        return Ok(());
    }
    if !entered.insert(comp) {
        return Err("a composition nests itself, so it cannot be duplicated".into());
    }
    for nested in nesting.get(&comp).into_iter().flatten() {
        innermost_first(nested.shows, nesting, entered, order)?;
    }
    order.push(comp);
    Ok(())
}

fn point(edit: &mut DocEdit, layer: NodeRef, shows: Ref) {
    edit.step(DocOp::Set { node: layer.into(), prop: "source".into(), value: DocValue::Node(Some(shows)) });
}

pub fn edit(read: Reader, comp: NodeRef) -> Result<(DocEdit, usize), String> {
    let compositions: BTreeSet<NodeRef> = load(read)?.compositions().map(|item| item.node).collect();
    let nesting = nesting(read, comp, &compositions)?;
    let mut order = Vec::new();
    innermost_first(comp, &nesting, &mut BTreeSet::new(), &mut order)?;
    let mut edit = DocEdit::new(LABEL);
    let mut copies: BTreeMap<NodeRef, Ref> = BTreeMap::new();
    for original in &order {
        let nested = nesting.get(original).map(Vec::as_slice).unwrap_or_default();
        for found in nested {
            let copy = copies.get(&found.shows).ok_or("a nested composition was not duplicated first")?;
            point(&mut edit, found.layer, *copy);
        }
        let copy = edit.step(DocOp::Duplicate { node: (*original).into(), deep: true });
        for found in nested {
            point(&mut edit, found.layer, found.shows.into());
        }
        copies.insert(*original, copy);
    }
    Ok((edit, order.len()))
}
