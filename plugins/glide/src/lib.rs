mod apply;
mod curve;
mod panel;
mod presets;
mod selection;
mod shared;
mod spatial;

#[cfg(test)]
mod tests;

use craft_plugin::{Invoke, Plugin, Result, Topic, host};

use crate::curve::Curve;
use crate::panel::GlidePanel;
use crate::presets::{EASE_IN, EASE_OUT, EASY_EASE, LINEAR};
use crate::shared::Shared;

fn apply_curve(invoke: &Invoke, curve: Curve, label: &str) -> Result<()> {
    let message = apply::apply(&invoke.keys, curve, label)?;
    host::info(message);
    Ok(())
}

fn with_fixed_curve(plugin: Plugin, shared: &Shared, id: &str, title: &str, curve: Curve, label: &'static str) -> Plugin {
    let shared = shared.clone();
    plugin.command_on(id, title, move |invoke| {
        shared.select(&invoke.keys)?;
        apply_curve(invoke, curve, label)
    })
}

fn plugin() -> Plugin {
    let shared = Shared::default();
    let (heard, applied) = (shared.clone(), shared.clone());
    let plugin = Plugin::new()
        .panel("glide", "Glide", GlidePanel::new(shared.clone()))
        .on(&[Topic::Selection], move |invoke| Ok(heard.select(&invoke.keys)?))
        .command_on("apply", "Apply Glide Curve", move |invoke| {
            applied.select(&invoke.keys)?;
            apply_curve(invoke, applied.curve()?, apply::APPLY_LABEL)
        });
    let plugin = with_fixed_curve(plugin, &shared, "easy-ease", "Easy Ease", EASY_EASE, "Glide: Easy Ease");
    let plugin = with_fixed_curve(plugin, &shared, "ease-in", "Ease In", EASE_IN, "Glide: Ease In");
    let plugin = with_fixed_curve(plugin, &shared, "ease-out", "Ease Out", EASE_OUT, "Glide: Ease Out");
    with_fixed_curve(plugin, &shared, "linear", "Linear", LINEAR, "Glide: Linear")
}

craft_plugin::export!(plugin);
