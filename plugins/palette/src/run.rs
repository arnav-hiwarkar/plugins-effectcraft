use craft_plugin::NodeRef;
use craft_plugin::doc_core::{self, CatalogueItem, CatalogueKind, DocEdit, motion};
use craft_plugin::prelude::*;

pub const NO_LAYERS: &str = "Select the layers to apply it to, then open the palette again.";

/// Runs `item` and says what happened. An effect goes onto every one of `targets` as one edit, so one undo
/// takes it off them all. A command runs as the app allows; what the app refuses comes back as its own reason.
pub fn run(item: &CatalogueItem, targets: &[NodeRef]) -> Result<String> {
    match item.kind {
        CatalogueKind::Effect => {
            if targets.is_empty() {
                return Err(NO_LAYERS.into());
            }
            let mut edit = DocEdit::new(&format!("Apply {}", item.name));
            for layer in targets {
                edit.step(motion::apply_effect((*layer).into(), &item.id));
            }
            doc_core::edit(edit)?;
            Ok(format!("Applied {} to {}.", item.name, layers(targets.len())))
        }
        CatalogueKind::Command => {
            match item.owner.as_deref().and_then(|owner| Some((owner, item.id.strip_prefix(owner)?.strip_prefix('.')?))) {
                Some((plugin, command)) => host::command("plugin.run", json!({"plugin": plugin, "command": command}))?,
                None => host::command(&item.id, json!({}))?,
            };
            Ok(format!("Ran {}.", item.name))
        }
        CatalogueKind::Preset => {
            host::command("anim.applyBuiltinPreset", json!({"preset": item.id}))?;
            Ok(format!("Applied {}.", item.name))
        }
        CatalogueKind::Transition => Err("This app has no transitions to apply.".into()),
    }
}

fn layers(count: usize) -> String {
    if count == 1 { "1 layer".into() } else { format!("{count} layers") }
}
