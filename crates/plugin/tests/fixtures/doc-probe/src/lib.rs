use craft_plugin::doc::{self, DocRead, DocValue, Key, LayerKind, PropPath, PropRef};
use craft_plugin::prelude::*;
use serde_json::json;

const BLUR: &str = "ec.blur.gaussian";
const AMOUNT: &str = "blurriness";

fn key(time: f64, value: f64) -> Key {
    Key { time, value: DocValue::Number(value), ..Default::default() }
}

fn rig() -> Result<()> {
    let ((rig, blur, plate), done) = doc::edit("Pulse Rig", |edit| {
        let rig = edit.new_layer(None, LayerKind::Null, "Rig");
        let blur = edit.apply_effect(rig, BLUR);
        edit.set_keys(blur.at(AMOUNT), vec![key(0.0, 0.0), key(1.0, 20.0)]);
        let plate = edit.new_layer(None, LayerKind::Solid { colour: [0.0, 0.5, 1.0, 1.0], size: [32, 18] }, "Plate");
        edit.parent(plate, Some(rig.into()));
        edit.rename(rig, "Pulse Rig");
        Ok((rig, blur, plate))
    })?;
    let rig = done.layer(rig).ok_or("the edit made no rig")?;
    let plate = done.layer(plate).ok_or("the edit made no plate")?;
    let blur = done.effect(blur).ok_or("the edit applied no effect")?;
    let amount = PropRef { layer: blur.layer, path: blur.path.join(&PropPath::from(AMOUNT)) };
    let report = json!({
        "rig": rig.0,
        "plate": plate.0,
        "keys": doc::keys(&[amount])?,
        "layers": doc::layers(None)?,
        "comp": doc::read(vec![DocRead::Comp { comp: None }])?,
        "selection": doc::selection()?,
    });
    host::write_file(Root::Data, "report.json", report.to_string().as_bytes())
}

fn broken() -> Result<()> {
    doc::edit("Broken", |edit| {
        let half = edit.new_layer(None, LayerKind::Null, "Half Made");
        edit.apply_effect(half, "no.such.effect");
        Ok(())
    })?;
    Ok(())
}

fn plugin() -> Plugin {
    Plugin::new().command("rig", "Build A Rig", rig).command("broken", "Break An Edit", broken)
}

craft_plugin::export!(plugin);
