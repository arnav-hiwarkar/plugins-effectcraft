use craft_plugin::UiEventKind;
use craft_plugin::doc_core::{DocEdit, DocInfo, DocMade, DocOp, DocRead, DocValue, NodeRef, Ref, motion};
use craft_plugin_host::doc_check::check_edit;
use craft_plugin_host::testing::{FakeDoc, TestPlugin};
use serde_json::Value;

use crate::project::{self, Reader};
use crate::{duplicate, organise};

const ID: &str = "org.craftkit.organiser";

fn applied(doc: &mut FakeDoc, edit: &DocEdit) -> Vec<DocMade> {
    doc.apply_edit(edit, |_, _| Ok(Value::Null)).unwrap()
}

fn create(kind: &str, parent: impl Into<Ref>, name: &str, mut props: Vec<(&str, DocValue)>) -> DocOp {
    props.push(("name", DocValue::Text(name.into())));
    let props = props.into_iter().map(|(prop, value)| (prop.into(), value)).collect();
    DocOp::Create { kind: kind.into(), parent: parent.into(), index: None, props }
}

fn layer(parent: Ref, name: &str, shows: Ref) -> DocOp {
    let kind = ("kind", DocValue::Enum("footage".into()));
    create(motion::LAYER, parent, name, vec![kind, ("source", DocValue::Node(Some(shows)))])
}

fn file(path: &str) -> (&'static str, DocValue) {
    ("file", DocValue::Struct([("path".to_string(), DocValue::Text(path.into()))].into()))
}

fn answer(doc: &FakeDoc, read: DocRead) -> DocInfo {
    doc.read(&[read]).unwrap().remove(0)
}

fn new_project() -> (FakeDoc, NodeRef) {
    let doc = FakeDoc::new();
    let DocInfo::Node(Some(root)) = answer(&doc, DocRead::Root) else { panic!("a project") };
    (doc, root.node)
}

fn name(doc: &FakeDoc, node: NodeRef) -> String {
    let read = DocRead::Get { node, props: vec!["name".into()], at: None };
    let DocInfo::Values(values) = answer(doc, read) else { panic!("a name") };
    match values.into_iter().next() {
        Some(Some(DocValue::Text(name))) => name,
        other => panic!("{other:?}"),
    }
}

fn filed(doc: &FakeDoc) -> Vec<(String, String)> {
    let read = |reads: Vec<DocRead>| doc.read(&reads);
    let project = project::load(&read).unwrap();
    let folder = |parent: NodeRef| if parent == project.root { String::new() } else { name(doc, parent) };
    let mut found: Vec<_> = project.items.iter().filter(|item| item.kind != motion::FOLDER).map(|item| (item.name.clone(), folder(item.parent))).collect();
    found.sort();
    found
}

fn untidy() -> FakeDoc {
    let (mut doc, root) = new_project();
    let mut edit = DocEdit::new("Set Up");
    let old = edit.step(create(motion::FOLDER, root, "Old", vec![]));
    edit.step(create(motion::COMP, root, "Main", vec![]));
    edit.step(create(motion::COMP, old, "Inner", vec![]));
    edit.step(create(motion::FOOTAGE, root, "Clip", vec![file("/media/clip.mov")]));
    edit.step(create(motion::FOOTAGE, old, "Black Solid", vec![]));
    edit.step(create(motion::FOOTAGE, root, "Lost", vec![file("/media/lost.mov"), ("missing", DocValue::Bool(true))]));
    applied(&mut doc, &edit);
    doc
}

fn nested() -> (FakeDoc, [NodeRef; 3]) {
    let (mut doc, root) = new_project();
    let mut edit = DocEdit::new("Set Up");
    let clip = edit.step(create(motion::FOOTAGE, root, "Clip", vec![file("/media/clip.mov")]));
    let inner = edit.step(create(motion::COMP, root, "Inner", vec![]));
    let mid = edit.step(create(motion::COMP, root, "Mid", vec![]));
    let main = edit.step(create(motion::COMP, root, "Main", vec![]));
    edit.step(layer(inner, "Plate", clip));
    edit.step(layer(mid, "Inside", inner));
    edit.step(layer(main, "Middle", mid));
    edit.step(layer(main, "Again", inner));
    edit.step(layer(main, "Footage", clip));
    let made = applied(&mut doc, &edit);
    let node = |step: usize| match made.get(step) {
        Some(DocMade::Node(node)) => *node,
        other => panic!("{other:?}"),
    };
    (doc, [node(3), node(2), node(1)])
}

fn shows(doc: &FakeDoc, comp: NodeRef) -> Vec<(String, NodeRef)> {
    let source = |layer: NodeRef| match answer(doc, DocRead::Get { node: layer, props: vec!["source".into()], at: None }) {
        DocInfo::Values(values) => match values.into_iter().next() {
            Some(Some(DocValue::Node(Some(Ref::Node(shown))))) => shown,
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    };
    doc.layers_in(comp).into_iter().map(|info| (info.name, source(NodeRef(info.id.0)))).collect()
}

fn named(doc: &FakeDoc, wanted: &str) -> NodeRef {
    let read = |reads: Vec<DocRead>| doc.read(&reads);
    project::load(&read).unwrap().items.iter().find(|item| item.name == wanted).unwrap_or_else(|| panic!("no {wanted}")).node
}

fn pairs(found: &[(&str, &str)]) -> Vec<(String, String)> {
    found.iter().map(|(name, folder)| (name.to_string(), folder.to_string())).collect()
}

#[test]
fn organising_moves_every_item_into_its_folder_in_one_undo_step() {
    let plugin = TestPlugin::of(super::plugin);
    plugin.set_doc(untidy());
    let mut panel = plugin.panel("organiser").unwrap();
    panel.click(organise::LABEL).unwrap();
    let doc = plugin.doc();
    assert_eq!(doc.undo_steps(), ["Set Up", organise::LABEL], "{:?}", panel.texts());
    let wanted = [("Black Solid", "Solids"), ("Clip", "Footage"), ("Comp 1", "Comps"), ("Inner", "Comps"), ("Lost", "Missing"), ("Main", "Comps")];
    assert_eq!(filed(&doc), pairs(&wanted));
    assert!(plugin.commands().is_empty(), "{:?}", plugin.commands());

    panel.click(organise::LABEL).unwrap();
    assert_eq!(plugin.doc(), doc, "an organised project is left as it is");
    assert!(panel.texts().contains(&"Everything is already in its folder.".to_string()), "{:?}", panel.texts());
}

#[test]
fn a_deep_comp_duplicate_points_its_layers_at_the_copied_precomps() {
    let (before, originals) = nested();
    let plugin = TestPlugin::of(super::plugin);
    plugin.set_doc(before.clone());
    let mut panel = plugin.panel("organiser").unwrap();
    let read = |reads: Vec<DocRead>| before.read(&reads);
    let picked = project::load(&read).unwrap().compositions().position(|item| item.name == "Main").unwrap();
    panel.send("Composition", UiEventKind::Number(picked as f64)).unwrap();
    panel.click(duplicate::LABEL).unwrap();
    let doc = plugin.doc();
    assert_eq!(doc.undo_steps(), ["Set Up", duplicate::LABEL], "{:?}", panel.texts());

    let [main, mid, inner] = originals;
    let (new_main, new_mid, new_inner) = (named(&doc, "Main copy"), named(&doc, "Mid copy"), named(&doc, "Inner copy"));
    let clip = named(&doc, "Clip");
    let shown = |found: &[(&str, NodeRef)]| found.iter().map(|(layer, node)| (layer.to_string(), *node)).collect::<Vec<_>>();
    assert_eq!(shows(&doc, new_main), shown(&[("Middle", new_mid), ("Again", new_inner), ("Footage", clip)]));
    assert_eq!(shows(&doc, new_mid), shown(&[("Inside", new_inner)]));
    assert_eq!(shows(&doc, new_inner), shown(&[("Plate", clip)]));
    for comp in [new_main, new_mid, new_inner] {
        assert!(shows(&doc, comp).iter().all(|(_, node)| !originals.contains(node)), "a copy shows an original");
    }
    for original in [main, mid, inner] {
        assert_eq!(shows(&doc, original), shows(&before, original), "the originals show what they did");
    }
}

#[test]
fn the_document_check_accepts_both_edits() {
    let schema = motion::schema("effectcraft");
    let accepted = |doc: &FakeDoc, edit: &DocEdit| {
        let checked = check_edit(&schema, ID, edit, |node| doc.kind_of(node));
        assert!(checked.is_ok(), "{}: {checked:?}", edit.label);
    };
    let doc = untidy();
    let read: Reader = &|reads| doc.read(&reads);
    accepted(&doc, &organise::edit(read).unwrap().unwrap().0);
    let (doc, [main, ..]) = nested();
    let read: Reader = &|reads| doc.read(&reads);
    accepted(&doc, &duplicate::edit(read, main).unwrap().0);
}
