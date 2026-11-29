use craft_plugin::doc_core::{self, CatalogueItem, CatalogueKind, DocInfo, DocRead};
use craft_plugin::prelude::*;

use crate::fuzzy;

const RECENT_FILE: &str = "recent.json";
const MAX_RECENT: usize = 20;
const NAME_WEIGHT: u32 = 4;

/// Everything the palette offers: the app's and the plugins' effects and commands, and the animation presets.
/// A preset of one effect (`<effect>/<name>`) is left out: the catalogue names it, but not the values it sets.
pub fn load() -> Result<Vec<CatalogueItem>> {
    let kinds = [CatalogueKind::Effect, CatalogueKind::Command, CatalogueKind::Preset].into_iter().collect();
    match doc_core::read(vec![DocRead::Catalogue { kinds }])?.into_iter().next() {
        Some(DocInfo::Catalogue(items)) => Ok(items.into_iter().filter(|item| item.kind != CatalogueKind::Preset || !item.id.contains('/')).collect()),
        _ => Err("The app did not list what it can run.".into()),
    }
}

fn key(item: &CatalogueItem) -> String {
    let kind = match item.kind {
        CatalogueKind::Effect => "effect",
        CatalogueKind::Command => "command",
        CatalogueKind::Preset => "preset",
        CatalogueKind::Transition => "transition",
    };
    format!("{kind}:{}", item.id)
}

/// The items run last, newest first, as the plugin keeps them in its own data folder.
pub fn recent() -> Vec<String> {
    host::read_file(Root::Data, RECENT_FILE).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
}

/// Puts `item` first among the recent ones and keeps the list.
pub fn remember(recent: &mut Vec<String>, item: &CatalogueItem) -> Result<()> {
    let key = key(item);
    recent.retain(|known| *known != key);
    recent.insert(0, key);
    recent.truncate(MAX_RECENT);
    host::write_file(Root::Data, RECENT_FILE, json!(recent).to_string().as_bytes())
}

/// The places in `items` that fit `query`, best first: recent items before the others, newest first, then by how
/// well the name fits, with the category as a weaker second chance. An empty query fits everything.
pub fn matching(items: &[CatalogueItem], recent: &[String], query: &str) -> Vec<usize> {
    let fit = |item: &CatalogueItem| {
        let name = fuzzy::score(query, &item.name).map(|score| score * NAME_WEIGHT);
        name.max(fuzzy::score(query, &item.category))
    };
    let age = |item: &CatalogueItem| recent.iter().position(|known| *known == key(item)).unwrap_or(usize::MAX);
    let mut found: Vec<(usize, u32, usize)> = items.iter().enumerate().filter_map(|(at, item)| Some((age(item), fit(item)?, at))).collect();
    found.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)).then(a.2.cmp(&b.2)));
    found.into_iter().map(|(_, _, at)| at).collect()
}
