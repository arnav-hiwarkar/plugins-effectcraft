use craft_plugin::ListOptions;
use craft_plugin::doc_core::CatalogueItem;
use craft_plugin::prelude::*;

use crate::shared::Shared;
use crate::{items, run};

pub const HINT: &str = "Type a name";
const NOTHING: &str = "Nothing matches.";
/// How the note starts that says a run was done but could not be put among the recent ones.
pub const RECENT_NOT_KEPT: &str = "It will not be listed first next time:";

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
    /// Why the last run, though done, is not among the recent ones.
    not_kept: Option<String>,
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
        (self.opened, self.refused, self.not_kept) = (Some(opened), None, None);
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
        // A run that went through stays done whatever becomes of the recent list: shown as refused, it would be
        // run a second time.
        match self.shared.targets().and_then(|targets| run::run(&item, &targets)) {
            Ok(done) => {
                let kept = items::remember(&mut self.recent, &item);
                (self.done, self.refused) = (done, None);
                self.not_kept = kept.err().map(|error| format!("{RECENT_NOT_KEPT} {}", error.0));
            }
            Err(refused) => (self.done, self.refused, self.not_kept) = (String::new(), Some(refused.0), None),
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
            None if !self.done.is_empty() => {
                ui.label(&self.done);
                if let Some(not_kept) = &self.not_kept {
                    ui.weak(not_kept);
                }
            }
            None if self.shown.is_empty() => ui.weak(NOTHING),
            None => {}
        }
    }
}
