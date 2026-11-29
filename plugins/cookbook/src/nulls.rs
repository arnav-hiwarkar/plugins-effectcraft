use craft_plugin::doc::LayerKind;
use craft_plugin::doc_core::{self, DocEdit, DocInfo, DocRead, NodeRef, motion};
use craft_plugin::prelude::*;

pub fn open_comp() -> Result<NodeRef> {
    match doc_core::read(vec![DocRead::Active])?.pop() {
        Some(DocInfo::Node(Some(comp))) => Ok(comp.node),
        _ => Err("open a composition first".into()),
    }
}

pub fn add_rig() -> Result<()> {
    let comp = open_comp()?;
    let mut edit = DocEdit::new("Add Rig");
    for name in ["Rig Root", "Rig Aim"] {
        edit.step(motion::new_layer(comp.into(), &LayerKind::Null, name));
    }
    doc_core::edit(edit)?;
    log!(info, "added a rig of two nulls");
    Ok(())
}

#[derive(Default)]
pub struct Rig {
    error: Option<String>,
}

impl Panel for Rig {
    fn ui(&mut self, ui: &mut Ui) {
        if ui.button("Add Rig") {
            self.error = add_rig().err().map(|error| error.to_string());
        }
        if let Some(error) = &self.error {
            ui.error(error);
        }
    }
}
