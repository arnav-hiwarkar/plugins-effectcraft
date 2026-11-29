use craft_plugin::doc::LayerKind;
use craft_plugin::doc_core::{self, DocEdit, DocOp, DocValue, motion};
use craft_plugin::prelude::*;

use crate::nulls::open_comp;

#[derive(Default)]
pub struct Pin {
    pins: Vec<[f64; 2]>,
}

fn add_null(name: &str, at: [f64; 2]) -> Result<()> {
    let comp = open_comp()?;
    let mut edit = DocEdit::new("Add Pin");
    let null = edit.step(motion::new_layer(comp.into(), &LayerKind::Null, name));
    let position = DocValue::Point(vec![at[0], at[1], 0.0]);
    edit.step(DocOp::Set { node: null, prop: "transform/position".into(), value: position });
    doc_core::edit(edit)?;
    Ok(())
}

impl Tool for Pin {
    fn event(&mut self, event: &ToolEvent, overlay: &mut Overlay) -> Result<()> {
        if event.kind == ToolEventKind::Down {
            add_null(&format!("Pin {}", self.pins.len() + 1), event.comp)?;
            self.pins.push(event.comp);
        }
        for pin in &self.pins {
            overlay.circle(*pin, 4.0);
        }
        overlay.circle(event.comp, 8.0);
        Ok(())
    }
}
