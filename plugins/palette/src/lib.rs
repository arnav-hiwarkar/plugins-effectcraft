mod fuzzy;
mod items;
mod panel;
mod run;
mod shared;

#[cfg(test)]
mod tests;

use craft_plugin::prelude::*;

use crate::panel::PalettePanel;
use crate::shared::Shared;

pub(crate) const PANEL: &str = "palette";

fn plugin() -> Plugin {
    let shared = Shared::default();
    let opened = shared.clone();
    Plugin::new()
        .panel(PANEL, "Command Palette", PalettePanel::new(shared))
        .keys(&["Enter", "Down", "Up"])
        .command_on("open", "Open Command Palette", move |invoke| {
            opened.open(&invoke.selected)?;
            host::show_panel(PANEL)
        })
        .shortcut("Ctrl+Shift+P")
}

craft_plugin::export!(plugin);
