use std::collections::{BTreeMap, BTreeSet};

use craft_plugin::{PluginRef, Saved};
use craft_plugin_adapter::{Missing, SavedRefs};
use effectcraft_effects::Effects;
use effectcraft_project::{GroupKind, ItemId, Node, ParamUi, PluginFile, PluginUse, Project, PropGroup, Property};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::plugin_hooks::PluginSide;

fn effect_ids(p: &Project) -> BTreeSet<&str> {
    let groups = p.comps().flat_map(|(_, c)| c.layers.iter()).filter_map(|l| l.effects()).flat_map(|fx| &fx.children);
    groups
        .filter_map(|n| match n {
            Node::Group(g) => match &g.kind {
                GroupKind::Effect { effect } => Some(effect.as_str()),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

fn kit(used: &PluginUse) -> craft_plugin_adapter::PluginUse {
    craft_plugin_adapter::PluginUse { id: used.id.clone(), version: used.version.clone(), digest: used.digest.clone(), name: used.name.clone() }
}

fn ours(used: craft_plugin_adapter::PluginUse) -> PluginUse {
    PluginUse { id: used.id, version: used.version, digest: used.digest, name: used.name }
}

fn saved(p: &Project) -> SavedRefs {
    SavedRefs { plugins: p.plugins.iter().map(kit).collect(), refs: p.plugin_refs.clone() }
}

/// Plugin `id` as it runs now: what the app's plugins say, else what its registered effects say.
fn installed(effects: &Effects, plugins: Option<&dyn PluginSide>, id: &str) -> Option<craft_plugin_adapter::PluginUse> {
    let registered =
        || Some(craft_plugin_adapter::PluginUse { id: id.to_string(), version: effects.plugin_version(id)?, digest: None, name: effects.plugin_name(id) });
    plugins.and_then(|plugins| plugins.installed(id)).as_ref().map(kit).or_else(registered)
}

/// What a save writes as [`Project::plugins`] and [`Project::plugin_refs`]: the plug-ins in use as they run now,
/// or as they were saved while they are missing, one reference per plugin effect in use, and every saved
/// reference this version could not read, unchanged.
pub(crate) fn record(effects: &Effects, p: &Project, plugins: Option<&dyn PluginSide>) -> (Vec<PluginUse>, Vec<String>) {
    let in_use = effect_ids(p).into_iter().filter_map(|effect| effect_ref(effects, p, effect));
    let recorded = saved(p).record(in_use, |id| installed(effects, plugins, id));
    (recorded.plugins.into_iter().map(ours).collect(), recorded.refs)
}

fn status(missing: &Missing) -> &'static str {
    match &missing.installed {
        None => "missing",
        Some(installed) if installed.version != missing.saved.version => "differentVersion",
        Some(_) => "differentBuild",
    }
}

pub(crate) fn on_open(effects: &Effects, p: &Project, plugins: Option<&dyn PluginSide>) -> Vec<Value> {
    let found = saved(p).missing(|id| installed(effects, plugins, id));
    let told = |missing: &Missing| {
        let installed = missing.installed.as_ref().map(|installed| installed.version.as_str());
        json!({"id": missing.saved.id, "version": missing.saved.version, "installed": installed, "status": status(missing)})
    };
    found.iter().map(told).collect()
}

pub(crate) fn open_notice(found: &[Value]) -> Option<String> {
    let text = |f: &Value, key: &str| f[key].as_str().unwrap_or_default().to_string();
    let line = |f: &Value| match (f["status"].as_str(), f["installed"].as_str()) {
        (Some("differentBuild"), _) => format!("{} {} (saved with another build of this version)", text(f, "id"), text(f, "version")),
        (_, Some(installed)) => format!("{} (saved with {}, installed {installed})", text(f, "id"), text(f, "version")),
        (_, None) => format!("{} {} (not installed)", text(f, "id"), text(f, "version")),
    };
    (!found.is_empty())
        .then(|| format!("This project uses plug-ins that are missing or a different version: {}.", found.iter().map(line).collect::<Vec<_>>().join(", ")))
}

/// The plugin effect that effect id `effect` (`"{plugin}.{item}"`) names: the reference the project saved for
/// it, else the id split at the longest plugin id that is registered or recorded in the project. `None` for a
/// built-in effect or an id no plugin claims.
pub fn effect_ref(effects: &Effects, p: &Project, effect: &str) -> Option<PluginRef> {
    let registered = effects.get(effect);
    if registered.is_none() && effects.find(effect).is_some() {
        return None;
    }
    let owners = effects.owners();
    match saved(p).item(effect, owners.iter().map(String::as_str)) {
        Saved::Ref(found) => Some(match registered {
            Some(registered) => PluginRef { version: registered.effect.version.clone(), ..found },
            None => found,
        }),
        Saved::Raw(_) => None,
    }
}

pub fn missing_owner(effects: &Effects, p: &Project, effect: &str) -> Option<String> {
    if effects.find(effect).is_some() {
        return None;
    }
    effect_ref(effects, p, effect).map(|found| found.plugin)
}

/// The display name of plug-in `id`: the running plug-in's, else the one the project saved, else the id.
pub fn plugin_name(effects: &Effects, p: &Project, id: &str) -> String {
    effects.plugin_name(id).unwrap_or_else(|| saved(p).name(id).to_string())
}

fn missing_effects<'a>(effects: &Effects, p: &'a Project) -> BTreeMap<&'a str, Option<String>> {
    let heard = p.heard_layers();
    let reached: Option<BTreeSet<ItemId>> = p.render_queue.iter().filter(|item| item.is_queued()).try_fold(BTreeSet::new(), |mut reached, item| {
        reached.extend(p.pixel_reach(item.comp, &heard).items?);
        Some(reached)
    });
    let rendered = |id: &ItemId| reached.as_ref().is_none_or(|reached| reached.contains(id));
    let groups = p
        .comps()
        .filter(|(id, _)| rendered(id))
        .flat_map(|(_, c)| c.layers.iter())
        .filter(|l| l.switches.effects)
        .filter_map(|l| l.effects())
        .flat_map(|fx| &fx.children);
    groups
        .filter_map(|n| match n {
            Node::Group(g) if g.enabled => match &g.kind {
                GroupKind::Effect { effect } if effects.find(effect).is_none() => Some((effect.as_str(), missing_owner(effects, p, effect))),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

pub(crate) fn render_refusal(effects: &Effects, p: &Project) -> Result<(), String> {
    let missing = missing_effects(effects, p);
    if missing.is_empty() {
        return Ok(());
    }
    let named = missing
        .into_iter()
        .map(|(effect, owner)| match owner {
            Some(plugin) => format!("{effect} (plug-in {plugin})"),
            None => effect.to_owned(),
        })
        .collect::<Vec<_>>();
    Err(format!(
        "Not rendered: this project uses effects whose plug-ins are not installed: {}. Install the plug-ins, or render without these effects (renderQueue.render {{\"withoutMissingPlugins\": true}}, or --without-missing-plugins on the command line).",
        named.join(", ")
    ))
}

#[cfg(test)]
mod tests;

fn plugin_file_props<'a>(effects: &Effects, group: &'a PropGroup, plugin: bool, found: &mut Vec<&'a Property>) {
    let plugin = plugin || matches!(&group.kind, GroupKind::Effect { effect } if effects.get(effect).is_some());
    for child in &group.children {
        match child {
            Node::Prop(prop) if plugin && matches!(prop.ui, ParamUi::File { .. }) => found.push(prop),
            Node::Group(sub) => plugin_file_props(effects, sub, plugin, found),
            Node::Prop(_) => {}
        }
    }
}

fn plugin_file_props_mut(effects: &Effects, group: &mut PropGroup, plugin: bool, visit: &mut impl FnMut(&mut Property)) {
    let plugin = plugin || matches!(&group.kind, GroupKind::Effect { effect } if effects.get(effect).is_some());
    for child in &mut group.children {
        match child {
            Node::Prop(prop) if plugin && matches!(prop.ui, ParamUi::File { .. }) => visit(prop),
            Node::Group(sub) => plugin_file_props_mut(effects, sub, plugin, visit),
            Node::Prop(_) => {}
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The digest and size a [`PluginFile`] keeps for `bytes`.
pub fn file_digest(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// The files the project's plugin file params name, read again now; a file that cannot be read keeps its record.
pub(crate) fn record_files(effects: &Effects, p: &Project, read: impl Fn(&str) -> Option<Vec<u8>>) -> Vec<PluginFile> {
    let mut props = Vec::new();
    for layer in p.comps().flat_map(|(_, comp)| comp.layers.iter()) {
        if let Some(stack) = layer.effects() {
            plugin_file_props(effects, stack, false, &mut props);
        }
    }
    let mut files: BTreeMap<String, PluginFile> = BTreeMap::new();
    for path in props.iter().filter_map(|prop| match &prop.value {
        effectcraft_keyframe::Value::Str(path) if !path.is_empty() => Some(path.clone()),
        _ => None,
    }) {
        let file = match read(&path) {
            Some(bytes) => Some(PluginFile { digest: file_digest(&bytes), size: bytes.len() as u64, path: path.clone() }),
            None => p.plugin_files.iter().find(|kept| kept.path == path).cloned(),
        };
        if let Some(file) = file {
            files.insert(path, file);
        }
    }
    files.into_values().collect()
}

/// Points every plugin file param whose file is gone at a file in `folder` (or a folder inside it) with the same
/// digest, and keeps the new path in the project's record. Returns how many files were found again.
pub(crate) fn relink_files(effects: &Effects, p: &mut Project, folder: &std::path::Path) -> usize {
    let missing: Vec<PluginFile> = p.plugin_files.iter().filter(|file| !std::path::Path::new(&file.path).is_file()).cloned().collect();
    if missing.is_empty() {
        return 0;
    }
    let mut candidates = Vec::new();
    let mut folders = vec![(folder.to_path_buf(), 0)];
    while let Some((dir, depth)) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() && depth < 3 {
                folders.push((path, depth + 1));
            } else if path.is_file() {
                candidates.push(path);
            }
        }
    }
    let mut moved: BTreeMap<String, String> = BTreeMap::new();
    for file in &missing {
        let found = candidates.iter().find(|candidate| {
            std::fs::metadata(candidate).is_ok_and(|meta| meta.len() == file.size)
                && std::fs::read(candidate).is_ok_and(|bytes| file_digest(&bytes) == file.digest)
        });
        if let Some(found) = found {
            moved.insert(file.path.clone(), found.to_string_lossy().into_owned());
        }
    }
    if moved.is_empty() {
        return 0;
    }
    for item in p.items.values_mut() {
        let effectcraft_project::ItemKind::Comp(comp) = &mut item.kind else { continue };
        for layer in std::sync::Arc::make_mut(comp).layers.iter_mut() {
            let Some(stack) = layer.props.sub_mut("effects") else { continue };
            plugin_file_props_mut(effects, stack, false, &mut |prop| {
                if let effectcraft_keyframe::Value::Str(path) = &prop.value
                    && let Some(new) = moved.get(path)
                {
                    prop.value = effectcraft_keyframe::Value::Str(new.clone());
                }
            });
        }
    }
    for file in &mut p.plugin_files {
        if let Some(new) = moved.get(&file.path) {
            file.path.clone_from(new);
        }
    }
    moved.len()
}
