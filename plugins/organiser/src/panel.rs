use craft_plugin::doc_core::{self, DocInfo, DocRead, NodeRef};
use craft_plugin::{Panel, Topic, Ui};

use crate::project::{Project, load};
use crate::{duplicate, organise};

fn ask(reads: Vec<DocRead>) -> Result<Vec<DocInfo>, String> {
    doc_core::read(reads).map_err(|error| error.0)
}

fn send(edit: craft_plugin::doc_core::DocEdit) -> Result<(), String> {
    doc_core::edit(edit).map(drop).map_err(|error| error.0)
}

fn organised() -> Result<String, String> {
    let Some((edit, moved)) = organise::edit(&ask)? else { return Ok("Everything is already in its folder.".into()) };
    send(edit)?;
    Ok(format!("Moved {moved} {}. One undo puts them back.", if moved == 1 { "item" } else { "items" }))
}

fn duplicated(comp: NodeRef, name: &str) -> Result<String, String> {
    let (edit, count) = duplicate::edit(&ask, comp)?;
    send(edit)?;
    let nested = count.saturating_sub(1);
    let compositions = if nested == 1 { "composition" } else { "compositions" };
    Ok(format!("Duplicated {name} and {nested} nested {compositions}. One undo removes the copies."))
}

#[derive(Default)]
pub struct OrganiserPanel {
    picked: usize,
    said: Option<Result<String, String>>,
}

impl OrganiserPanel {
    fn duplicate_section(&mut self, ui: &mut Ui, project: &Project) {
        let compositions: Vec<(NodeRef, &str)> = project.compositions().map(|item| (item.node, item.name.as_str())).collect();
        if compositions.is_empty() {
            ui.label("This project has no composition.");
            return;
        }
        let names: Vec<&str> = compositions.iter().map(|(_, name)| *name).collect();
        self.picked = self.picked.min(names.len() - 1);
        ui.popup("Composition", &mut self.picked, &names);
        if ui.button(duplicate::LABEL)
            && let Some((comp, name)) = compositions.get(self.picked)
        {
            self.said = Some(duplicated(*comp, name));
        }
    }
}

impl Panel for OrganiserPanel {
    fn ui(&mut self, ui: &mut Ui) {
        ui.on(Topic::Project);
        ui.on(Topic::Edit);
        ui.heading("Project Organiser");
        if ui.button(organise::LABEL) {
            self.said = Some(organised());
        }
        ui.separator();
        match load(&ask) {
            Ok(project) => self.duplicate_section(ui, &project),
            Err(why) => ui.error(&why),
        }
        match &self.said {
            Some(Ok(done)) => ui.label(done),
            Some(Err(why)) => ui.error(why),
            None => {}
        }
    }
}
