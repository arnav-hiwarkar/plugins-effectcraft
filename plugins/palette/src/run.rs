use craft_plugin::NodeRef;
use craft_plugin::doc_core::{self, CatalogueItem, CatalogueKind, DocEdit, DocOp, DocValue, motion};
use craft_plugin::prelude::*;

pub const NO_LAYERS: &str = "Select the layers to apply it to, then open the palette again.";
/// How the app's id of a text animator preset starts; the rest is the preset its own command takes.
const TEXT_PRESET: &str = "text:";

/// The edit that puts `effect` on every one of `targets` with its preset `preset` applied. `apply_prop` is the
/// effect's property that takes a preset's name, as the app's catalogue entry for the preset names it.
pub fn preset_edit(label: &str, apply_prop: &str, effect: &str, preset: &str, targets: &[NodeRef]) -> DocEdit {
    let text = |text: &str| DocValue::Text(text.into());
    let mut edit = DocEdit::new(label);
    for layer in targets {
        let props = vec![("effect".into(), text(effect)), (apply_prop.into(), text(preset))];
        edit.step(DocOp::Create { kind: motion::EFFECT.into(), parent: (*layer).into(), index: None, props });
    }
    edit
}

/// Runs `item` and says what happened. An effect, or a preset of one effect (`<effect>/<name>`, with the property
/// that applies it named by its entry), goes onto every one of `targets` as one edit, so one undo takes it off
/// them all. A command, a text preset or an animation preset runs as the app allows, each through its own
/// command; what the app refuses comes back as its own reason.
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
        CatalogueKind::Preset => match item.apply_prop.as_deref().zip(item.id.split_once('/')) {
            Some(_) if targets.is_empty() => Err(NO_LAYERS.into()),
            Some((apply_prop, (effect, preset))) => {
                doc_core::edit(preset_edit(&format!("Apply {}", item.name), apply_prop, effect, preset, targets))?;
                Ok(format!("Applied {} to {}.", item.name, layers(targets.len())))
            }
            None => {
                match item.id.strip_prefix(TEXT_PRESET) {
                    Some(preset) => host::command("layer.applyTextPreset", json!({"preset": preset}))?,
                    None => host::command("anim.applyBuiltinPreset", json!({"preset": item.id}))?,
                };
                Ok(format!("Applied {}.", item.name))
            }
        },
        CatalogueKind::Transition => Err("This app has no transitions to apply.".into()),
    }
}

fn layers(count: usize) -> String {
    if count == 1 { "1 layer".into() } else { format!("{count} layers") }
}
