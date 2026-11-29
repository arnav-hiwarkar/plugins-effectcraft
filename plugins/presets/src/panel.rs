use craft_plugin::{Panel, Ui, host};

use crate::apply::apply;
use crate::preset::Library;
use crate::thumbnail::{HEIGHT, WIDTH, draw};

const COLUMNS: u32 = 3;

pub fn thumbnail_key(preset: usize) -> String {
    format!("preset-{preset}")
}

#[derive(Default)]
pub struct PresetsPanel {
    library: Option<Library>,
    said: Option<Result<String, String>>,
}

/// Reads the pack and sends each preset's thumbnail to the app, once.
fn open() -> Library {
    let mut library = Library::load();
    for (at, preset) in library.presets.iter().enumerate() {
        if let Err(error) = host::upload_image(&thumbnail_key(at), WIDTH, HEIGHT, &draw(preset)) {
            library.problems.push(format!("No thumbnail for {}: {error}", preset.name));
        }
    }
    library
}

impl Panel for PresetsPanel {
    fn ui(&mut self, ui: &mut Ui) {
        let library = self.library.get_or_insert_with(open);
        ui.heading("Preset Pack");
        ui.weak("Click a preset to apply it to the selected layers.");
        let mut chosen = None;
        ui.grid(COLUMNS, |ui| {
            for (at, preset) in library.presets.iter().enumerate() {
                ui.keyed(&thumbnail_key(at), |ui| {
                    ui.column(|ui| {
                        let picture = ui.image(&thumbnail_key(at), [WIDTH as f32, HEIGHT as f32]);
                        if ui.button(&preset.name) || picture {
                            chosen = Some(at);
                        }
                    });
                });
            }
        });
        if let Some(preset) = chosen.and_then(|at| library.presets.get(at)) {
            self.said = Some(apply(preset));
        }
        match &self.said {
            Some(Ok(done)) => ui.label(done),
            Some(Err(why)) => ui.error(why),
            None => {}
        }
        if library.presets.is_empty() {
            ui.label("This pack has no presets.");
        }
        for problem in &library.problems {
            ui.error(problem);
        }
    }
}
