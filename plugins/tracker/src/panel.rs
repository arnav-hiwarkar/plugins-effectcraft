use craft_plugin::doc::Key;
use craft_plugin::doc_core::{self, DocEdit, NodeRef, motion};
use craft_plugin::prelude::*;

use crate::document::{effect_on, layer_to_comp, open_comp, placed, require_flat, tracking_box};
use crate::stabilise::ID;
use crate::track::{KEY, Request, Track, frame_grid};

const PLUGIN: &str = "org.craftkit.tracker";
pub const APPLY_LABEL: &str = "Tracker: Apply Track";

#[derive(Default)]
pub struct TrackerPanel {
    selected: Vec<NodeRef>,
    running: Option<u64>,
    status: String,
}

fn request(layer: NodeRef) -> Result<Request> {
    let comp = open_comp()?;
    let answers = doc_core::read(vec![motion::comp_read(comp)])?;
    let info = motion::comp_info(comp, answers.first().ok_or("the app did not describe the composition")?)?;
    let fps = info.frame_rate;
    let [from, to] = info.work_area;
    let (first, frames) = frame_grid(from, to, fps);
    let effect = effect_on(layer, &format!("{PLUGIN}.{ID}"))?.ok_or("add Track and Stabilise to the layer first")?;
    let (min, max, search) = tracking_box(effect, first as f64 / fps)?;
    Ok(Request { comp, layer, min, max, search, first, frames, fps })
}

pub fn apply(source: NodeRef, target: NodeRef) -> Result<usize> {
    let bytes = host::data(Place::Layer(source.0), KEY)?.ok_or("the first selected layer has no track: track it first")?;
    let track: Track = serde_json::from_slice(&bytes)?;
    let tracked = placed(source, track.start)?;
    require_flat(&tracked, "tracked")?;
    require_flat(&placed(target, track.start)?, "target")?;
    let offset = layer_to_comp(source, &tracked)?;
    let keys: Vec<Key> = (track.points.iter().enumerate())
        .map(|(frame, at)| {
            let value = [at[0] + offset[0], at[1] + offset[1], 0.0];
            Key { time: track.start + frame as f64 / track.fps, value: value.into(), ..Key::default() }
        })
        .collect();
    let mut edit = DocEdit::new(APPLY_LABEL);
    edit.step(motion::set_keys(target.into(), "transform/position".into(), &keys, false));
    doc_core::edit(edit)?;
    Ok(keys.len())
}

impl TrackerPanel {
    fn track(&mut self) -> Result<String> {
        let layer = *self.selected.first().ok_or("select the layer to track")?;
        self.running = Some(host::start("track", request(layer)?)?);
        Ok("Tracking".into())
    }

    fn apply(&self) -> Result<String> {
        let [source, target] = self.selected[..] else { return Err("select the tracked layer, then the layer to move".into()) };
        Ok(format!("Wrote {} position keyframes. One undo removes them.", apply(source, target)?))
    }

    fn poll(&mut self) {
        let Some(state) = self.running.and_then(|id| host::task(id).ok()) else { return };
        self.status = match state.status {
            TaskStatus::Running => format!("{:.0}% {}", state.progress * 100.0, state.message),
            TaskStatus::Done => "Track saved.".into(),
            TaskStatus::Failed => state.error.unwrap_or_default(),
            TaskStatus::Cancelled => "Cancelled".into(),
        };
        if state.status != TaskStatus::Running {
            self.running = None;
        }
    }
}

impl Panel for TrackerPanel {
    fn ui(&mut self, ui: &mut Ui) {
        if let Some(AppEvent::Selection { layers, .. }) = ui.on(Topic::Selection) {
            self.selected = layers.clone();
        }
        self.poll();
        if self.running.is_some() {
            ui.every("progress", 100);
        }
        ui.heading("Tracker");
        ui.row(|ui| {
            if ui.button_enabled("Track", self.running.is_none()) {
                self.status = self.track().unwrap_or_else(|e| e.0);
            }
            if ui.button_enabled("Cancel", self.running.is_some()) {
                let _ = self.running.map(host::cancel);
            }
            if ui.button_enabled("Apply to Layer", self.running.is_none()) {
                self.status = self.apply().unwrap_or_else(|e| e.0);
            }
        });
        ui.weak(&self.status);
    }
}
