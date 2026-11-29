use craft_plugin::doc_core::{DocEdit, DocOp, DocValue, NodeRef, Ref, motion};

use crate::project::{Item, Project, Reader, load, values};

pub const LABEL: &str = "Organise Project";
pub const FOLDERS: [&str; 4] = ["Comps", "Footage", "Solids", "Missing"];
const COMPS: usize = 0;
const FOOTAGE: usize = 1;
const SOLIDS: usize = 2;
const MISSING: usize = 3;

fn homes<'a>(read: Reader, project: &'a Project) -> Result<Vec<(&'a Item, usize)>, String> {
    let mut homes: Vec<(&Item, usize)> = project.compositions().map(|item| (item, COMPS)).collect();
    let footage: Vec<&Item> = project.items.iter().filter(|item| item.kind == motion::FOOTAGE).collect();
    let nodes: Vec<NodeRef> = footage.iter().map(|item| item.node).collect();
    for (item, found) in footage.into_iter().zip(values(read, &nodes, &["missing", "file"])?) {
        let home = match found.as_slice() {
            [Some(DocValue::Bool(true)), _] => MISSING,
            [_, Some(_)] => FOOTAGE,
            _ => SOLIDS,
        };
        homes.push((item, home));
    }
    Ok(homes)
}

pub fn edit(read: Reader) -> Result<Option<(DocEdit, usize)>, String> {
    let project = load(read)?;
    let existing = |name: &str| {
        let top = |item: &&Item| item.kind == motion::FOLDER && item.parent == project.root && item.name == name;
        project.items.iter().find(top).map(|item| item.node)
    };
    let folders = FOLDERS.map(existing);
    let astray: Vec<(&Item, usize)> =
        homes(read, &project)?.into_iter().filter(|(item, home)| folders.get(*home).copied().flatten() != Some(item.parent)).collect();
    if astray.is_empty() {
        return Ok(None);
    }
    let mut edit = DocEdit::new(LABEL);
    let mut targets: Vec<Option<Ref>> = Vec::new();
    for (home, (name, found)) in FOLDERS.iter().zip(folders).enumerate() {
        let target = match found {
            Some(node) => Some(Ref::from(node)),
            None if astray.iter().any(|(_, wanted)| *wanted == home) => Some(edit.step(DocOp::Create {
                kind: motion::FOLDER.into(),
                parent: project.root.into(),
                index: None,
                props: vec![("name".into(), DocValue::Text((*name).into()))],
            })),
            None => None,
        };
        targets.push(target);
    }
    for (item, home) in &astray {
        let parent = targets.get(*home).copied().flatten().ok_or("a folder to move into was not made")?;
        edit.step(DocOp::Move { node: item.node.into(), parent, index: None });
    }
    Ok(Some((edit, astray.len())))
}
