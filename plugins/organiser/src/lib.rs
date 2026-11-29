mod duplicate;
mod organise;
mod panel;
mod project;

#[cfg(test)]
mod tests;

use craft_plugin::Plugin;

use crate::panel::OrganiserPanel;

fn plugin() -> Plugin {
    Plugin::new().panel("organiser", "Project Organiser", OrganiserPanel::default())
}

craft_plugin::export!(plugin);
