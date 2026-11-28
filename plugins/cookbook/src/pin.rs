use craft_plugin::prelude::*;

#[derive(Default)]
pub struct Pin {
    pins: Vec<[f64; 2]>,
}

fn add_null(name: &str, at: [f64; 2]) -> Result<()> {
    let steps = json!([
        { "command": "layer.newNull", "params": { "name": name } },
        { "command": "prop.set", "params": { "layer": "$1.layer", "path": "transform/position", "value": [at[0], at[1], 0.0] } },
    ]);
    host::command("engine.batch", json!({ "label": "Add Pin", "steps": steps }))?;
    Ok(())
}

impl Tool for Pin {
    fn event(&mut self, event: &ToolEvent, overlay: &mut Overlay) -> Result<()> {
        if event.kind == ToolEventKind::Down {
            add_null(&format!("Pin {}", self.pins.len() + 1), event.comp)?;
            self.pins.push(event.comp);
        }
        for pin in &self.pins {
            overlay.circle(*pin, 4.0);
        }
        overlay.circle(event.comp, 8.0);
        Ok(())
    }
}
