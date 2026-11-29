use craft_plugin::doc_core::{DocInfo, DocRead, DocValue, NodeRef, PropPath, motion};

pub type Reader<'a> = &'a dyn Fn(Vec<DocRead>) -> Result<Vec<DocInfo>, String>;

pub struct Item {
    pub node: NodeRef,
    pub kind: String,
    pub parent: NodeRef,
    pub name: String,
}

pub struct Project {
    pub root: NodeRef,
    pub items: Vec<Item>,
}

impl Project {
    pub fn compositions(&self) -> impl Iterator<Item = &Item> {
        self.items.iter().filter(|item| item.kind == motion::COMP)
    }
}

pub fn children(read: Reader, nodes: &[NodeRef]) -> Result<Vec<Vec<(NodeRef, String)>>, String> {
    let answers = read(nodes.iter().map(|node| DocRead::Children { node: *node }).collect())?;
    let listed = |answer: DocInfo| match answer {
        DocInfo::Nodes(found) => Ok(found.into_iter().map(|info| (info.node, info.kind)).collect()),
        other => Err(format!("the app answered {other:?} where children were asked for")),
    };
    answers.into_iter().map(listed).collect()
}

pub fn values(read: Reader, nodes: &[NodeRef], props: &[&str]) -> Result<Vec<Vec<Option<DocValue>>>, String> {
    let paths: Vec<PropPath> = props.iter().map(|prop| PropPath::from(*prop)).collect();
    let answers = read(nodes.iter().map(|node| DocRead::Get { node: *node, props: paths.clone(), at: None }).collect())?;
    let listed = |answer: DocInfo| match answer {
        DocInfo::Values(values) => Ok(values),
        other => Err(format!("the app answered {other:?} where values were asked for")),
    };
    answers.into_iter().map(listed).collect()
}

pub fn load(read: Reader) -> Result<Project, String> {
    let answers = read(vec![DocRead::Root])?;
    let Some(DocInfo::Node(Some(root))) = answers.first() else { return Err("there is no open project".into()) };
    let root = root.node;
    let (mut items, mut folders) = (Vec::new(), vec![root]);
    while !folders.is_empty() {
        let inside = children(read, &folders)?;
        let mut deeper = Vec::new();
        for (folder, found) in folders.iter().zip(inside) {
            for (node, kind) in found {
                if ![motion::FOLDER, motion::COMP, motion::FOOTAGE].contains(&kind.as_str()) {
                    continue;
                }
                if kind == motion::FOLDER {
                    deeper.push(node);
                }
                items.push(Item { node, kind, parent: *folder, name: String::new() });
            }
        }
        folders = deeper;
    }
    let nodes: Vec<NodeRef> = items.iter().map(|item| item.node).collect();
    for (item, named) in items.iter_mut().zip(values(read, &nodes, &["name"])?) {
        if let Some(Some(DocValue::Text(name))) = named.into_iter().next() {
            item.name = name;
        }
    }
    Ok(Project { root, items })
}
