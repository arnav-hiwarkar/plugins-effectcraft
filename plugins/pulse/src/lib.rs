mod analyse;
mod dsp;
mod panel;

#[cfg(test)]
mod tests;

use craft_plugin::Plugin;

use crate::panel::PulsePanel;

fn plugin() -> Plugin {
    let plugin = Plugin::new().panel("pulse", "Pulse", PulsePanel::default()).task("analyse", "Analyse Audio", analyse::analyse);
    #[cfg(test)]
    let plugin = plugin.task("write", "Write Keys", tests::write);
    plugin
}

craft_plugin::export!(plugin);
