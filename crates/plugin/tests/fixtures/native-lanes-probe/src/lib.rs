use craft_plugin::prelude::*;
use serde_json::json;

struct Aim;

impl Effect for Aim {
    fn spec(&self) -> EffectSpec {
        EffectSpec::new("aim", "Aim", "Probe")
    }

    fn overlay(&self, _cx: &Cx, overlay: &mut Overlay) {
        overlay.circle([1.0, 2.0], 1.0);
    }
}

struct Stamp;

impl Tool for Stamp {
    fn event(&mut self, event: &ToolEvent, overlay: &mut Overlay) -> Result<()> {
        let [x, y] = event.comp;
        overlay.text([x, y], &format!("{:?} {x:.1} {y:.1}", event.kind));
        Ok(())
    }
}

#[derive(Default)]
struct Relay {
    said: String,
}

fn held() {
    while host::read_file(Root::Data, "hold").is_ok() {
        host::notify("held");
    }
}

impl Panel for Relay {
    fn ui(&mut self, ui: &mut Ui) {
        if ui.button("Relay") {
            held();
            self.said = match host::command("comp.info", json!({})) {
                Ok(_) => "relayed".into(),
                Err(error) => error.to_string(),
            };
        }
        ui.label(&self.said);
    }
}

struct Later;

impl Effect for Later {
    fn spec(&self) -> EffectSpec {
        EffectSpec::new("later", "Later", "Probe").param(Param::checkbox("fail", "Fail", false)).reads_other_frames()
    }

    fn render(&self, cx: &Cx, _frame: &mut Frame) -> Result<()> {
        if cx.f("fail") > 0.5 {
            return Err("asked to fail".into());
        }
        let later = cx.at(0.75).ok_or("no parameters at 0.75 s")?;
        let time = cx.time.ok_or("no time")?;
        let seen = json!({
            "comp_time_at_0_75": later.time.ok_or("no time at 0.75 s")?.comp_time,
            "seed": cx.seed,
            "pixel_aspect": cx.pixel_aspect.0,
            "span": time.span,
            "comp_duration": time.comp_duration,
        });
        host::write_file(Root::Data, "later.json", seen.to_string().as_bytes())
    }
}

struct Unplanned;

impl Effect for Unplanned {
    fn spec(&self) -> EffectSpec {
        EffectSpec::new("unplanned", "Unplanned", "Probe").param(Param::checkbox("fail", "Fail", false))
    }

    fn layout(&self, cx: &Cx) -> Layout {
        if cx.f("fail") > 0.5 {
            panic!("no layout at these settings");
        }
        Layout::whole_frame()
    }
}

fn plugin() -> Plugin {
    Plugin::new()
        .effect(Aim)
        .effect(Later)
        .effect(Unplanned)
        .tool("stamp", "Stamp", Stamp)
        .panel("relay", "Relay", Relay::default())
        .command("greet", "Greet", || {
            host::notify("3 layers renamed");
            Ok(())
        })
        .command("hold", "Hold", || {
            held();
            Ok(())
        })
        .command("edit-twice", "Edit Twice", || {
            host::command("layer.newNull", json!({"name": "One"}))?;
            held();
            host::command("layer.newNull", json!({"name": "Two"})).map(drop)
        })
}

craft_plugin::export!(plugin);
