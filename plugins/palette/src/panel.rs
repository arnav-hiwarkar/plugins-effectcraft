use craft_plugin::ListOptions;
use craft_plugin::doc_core::CatalogueItem;
use craft_plugin::prelude::*;

use crate::shared::Shared;
use crate::{items, run};

pub const HINT: &str = "Type a name";
const NOTHING: &str = "Nothing matches.";

#[derive(Default)]
pub struct PalettePanel {
    shared: Shared,
    opened: Option<u64>,
    query: String,
    items: Vec<CatalogueItem>,
    recent: Vec<String>,
    shown: Vec<usize>,
    picked: Option<usize>,
    done: String,
    refused: Option<String>,
}

impl PalettePanel {
    pub fn new(shared: Shared) -> PalettePanel {
        PalettePanel { shared, ..Default::default() }
    }

    fn reload(&mut self) -> Result<()> {
        let opened = self.shared.opened()?;
        if self.opened == Some(opened) {
            return Ok(());
        }
        (self.items, self.recent) = (items::load()?, items::recent());
        (self.opened, self.refused) = (Some(opened), None);
        self.done.clear();
        self.query.clear();
        self.rank();
        Ok(())
    }

    fn rank(&mut self) {
        self.shown = items::matching(&self.items, &self.recent, &self.query);
        self.picked = (!self.shown.is_empty()).then_some(0);
    }

    fn step(&mut self, by: isize) {
        let last = self.shown.len().saturating_sub(1);
        self.picked = self.picked.map(|row| row.saturating_add_signed(by).min(last));
    }

    fn run(&mut self, row: usize) {
        let Some(item) = self.shown.get(row).and_then(|at| self.items.get(*at)).cloned() else { return };
        let ran = self.shared.targets().and_then(|targets| run::run(&item, &targets));
        let kept = ran.and_then(|done| items::remember(&mut self.recent, &item).map(|()| done));
        match kept {
            Ok(done) => (self.done, self.refused) = (done, None),
            Err(refused) => (self.done, self.refused) = (String::new(), Some(refused.0)),
        }
        self.rank();
    }

    fn row(&self, row: usize) -> Item {
        let item = self.shown.get(row).and_then(|at| self.items.get(*at));
        let cells = item.map(|item| [item.name.as_str(), item.category.as_str(), item.owner.as_deref().unwrap_or_default()]);
        Item::cells(&cells.unwrap_or_default())
    }
}

impl Panel for PalettePanel {
    fn ui(&mut self, ui: &mut Ui) {
        let fresh = self.opened;
        if let Err(error) = self.reload() {
            return ui.error(&error.0);
        }
        if fresh != self.opened {
            ui.focus();
        }
        if ui.text_edit("query", &mut self.query, HINT) {
            self.rank();
        }
        if ui.key("Down") {
            self.step(1);
        }
        if ui.key("Up") {
            self.step(-1);
        }
        let options = ListOptions { columns: &["Name", "Category", "Plug-in"], rows: 12, ..Default::default() };
        let mut picked = self.picked;
        let chosen = ui.list_with("items", &options, self.shown.len(), &mut picked, |row| self.row(row));
        self.picked = picked;
        let entered = if ui.key("Enter") { self.picked } else { None };
        if let Some(row) = chosen.activated.or(entered) {
            self.run(row);
        }
        match &self.refused {
            Some(refused) => ui.error(refused),
            None if !self.done.is_empty() => ui.label(&self.done),
            None if self.shown.is_empty() => ui.weak(NOTHING),
            None => {}
        }
    }
}
