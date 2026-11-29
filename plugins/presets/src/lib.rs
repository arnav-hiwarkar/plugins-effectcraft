mod apply;
mod panel;
mod preset;
mod thumbnail;

#[cfg(test)]
mod tests;

use craft_plugin::Plugin;

use crate::panel::PresetsPanel;

fn plugin() -> Plugin {
    Plugin::new().panel("presets", "Preset Pack", PresetsPanel::default())
}

craft_plugin::export!(plugin);
