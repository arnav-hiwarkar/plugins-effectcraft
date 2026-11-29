use std::collections::BTreeMap;

use craft_plugin::{Root, doc, host};
use serde::Deserialize;

pub const FOLDER: &str = "assets/presets";

/// A value as a preset file writes it.
#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(untagged)]
pub enum Amount {
    Flag(bool),
    Number(f64),
    Text(String),
    Point(Vec<f64>),
}

impl Amount {
    pub fn motion(&self) -> doc::DocValue {
        match self {
            Amount::Flag(flag) => doc::DocValue::Bool(*flag),
            Amount::Number(number) => doc::DocValue::Number(*number),
            Amount::Text(text) => doc::DocValue::Text(text.clone()),
            Amount::Point(point) => doc::DocValue::List(point.clone()),
        }
    }
}

/// One key of a preset, `time` seconds after the in-point of the layer it is applied to.
#[derive(Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct PresetKey {
    pub time: f64,
    pub value: Amount,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct Preset {
    pub name: String,
    pub effect: String,
    #[serde(default)]
    pub params: BTreeMap<String, Amount>,
    #[serde(default)]
    pub keys: BTreeMap<String, Vec<PresetKey>>,
}

impl Preset {
    pub fn parse(bytes: &[u8]) -> Result<Preset, String> {
        let preset: Preset = serde_json::from_slice(bytes).map_err(|error| error.to_string())?;
        if preset.name.trim().is_empty() || preset.effect.trim().is_empty() {
            return Err("a preset needs a name and an effect".into());
        }
        let late = |key: &PresetKey| key.time.is_finite() && key.time >= 0.0;
        match preset.keys.iter().find(|(_, keys)| keys.is_empty() || !keys.iter().all(late)) {
            Some((param, _)) => Err(format!("`{param}` needs keys at 0 seconds or later")),
            None => Ok(preset),
        }
    }
}

/// The presets the pack ships, and why any file of it could not be read.
#[derive(Default)]
pub struct Library {
    pub presets: Vec<Preset>,
    pub problems: Vec<String>,
}

fn read(file: &str) -> Result<Preset, String> {
    let bytes = host::read_file(Root::Bundle, &format!("{FOLDER}/{file}")).map_err(|error| error.message)?;
    Preset::parse(&bytes)
}

impl Library {
    pub fn load() -> Library {
        let mut library = Library::default();
        let files = match host::list_files(Root::Bundle, FOLDER) {
            Ok(files) => files,
            Err(error) => {
                library.problems.push(format!("The presets could not be listed: {error}"));
                return library;
            }
        };
        for file in files.iter().filter(|file| file.ends_with(".json")) {
            match read(file) {
                Ok(preset) => library.presets.push(preset),
                Err(why) => library.problems.push(format!("{file}: {why}")),
            }
        }
        library
    }
}
