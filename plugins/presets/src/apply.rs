use craft_plugin::doc::{self, LayerInfo};
use craft_plugin::doc_core::{self, CatalogueKind, DocEdit, DocInfo, DocOp, DocRead, NodeRef, motion};

use crate::preset::Preset;

const NOTHING_SELECTED: &str = "Select the layers to apply the preset to.";

fn read(reads: Vec<DocRead>) -> Result<Vec<DocInfo>, String> {
    doc_core::read(reads).map_err(|error| error.0)
}

fn selected_layers() -> Result<Vec<LayerInfo>, String> {
    let answers = read(vec![DocRead::Selection])?;
    let Some(DocInfo::Nodes(selected)) = answers.first() else { return Err("the app did not say what is selected".into()) };
    let layers: Vec<NodeRef> = selected.iter().filter(|found| found.kind == motion::LAYER).map(|found| found.node).collect();
    if layers.is_empty() {
        return Err(NOTHING_SELECTED.into());
    }
    let answers = read(layers.iter().map(|layer| motion::layer_read(*layer)).collect())?;
    layers.iter().zip(&answers).map(|(layer, answer)| motion::layer_info(*layer, answer)).collect()
}

fn offered(effect: &str) -> Result<bool, String> {
    let answers = read(vec![DocRead::Catalogue { kinds: [CatalogueKind::Effect].into() }])?;
    let Some(DocInfo::Catalogue(items)) = answers.first() else { return Err("the app did not list its effects".into()) };
    Ok(items.iter().any(|item| item.id == effect))
}

/// One edit that applies `preset` to every one of `layers`, each key counted from its layer's in-point.
pub fn edit(preset: &Preset, layers: &[LayerInfo]) -> DocEdit {
    let mut edit = DocEdit::new(&format!("Apply Preset {}", preset.name));
    for layer in layers {
        let effect = edit.step(motion::apply_effect(NodeRef(layer.id.0).into(), &preset.effect));
        for (param, value) in &preset.params {
            edit.step(DocOp::Set { node: effect, prop: param.as_str().into(), value: motion::value(&value.motion()) });
        }
        for (param, keys) in &preset.keys {
            let start = layer.span[0];
            let keys: Vec<doc::Key> = keys.iter().map(|key| doc::Key { time: start + key.time, value: key.value.motion(), ..doc::Key::default() }).collect();
            edit.step(motion::set_keys(effect, param.as_str().into(), &keys, true));
        }
    }
    edit
}

/// Applies `preset` to the selected layers, or says why nothing was changed.
pub fn apply(preset: &Preset) -> Result<String, String> {
    let layers = selected_layers()?;
    if !offered(&preset.effect)? {
        return Err(format!("{} was not applied: this app has no effect `{}`.", preset.name, preset.effect));
    }
    doc_core::edit(edit(preset, &layers)).map_err(|error| error.0)?;
    let count = layers.len();
    Ok(format!("Applied {} to {count} {}. One undo removes it.", preset.name, if count == 1 { "layer" } else { "layers" }))
}
