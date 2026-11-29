use std::sync::atomic::{AtomicU32, Ordering};

use craft_plugin::Invoke;
use craft_plugin::prelude::*;

static HEARD: AtomicU32 = AtomicU32::new(0);
static TICKS: AtomicU32 = AtomicU32::new(0);

fn record(file: &str, text: &str) -> Result<()> {
    host::write_file(Root::Data, file, text.as_bytes())
}

fn plugin() -> Plugin {
    Plugin::new()
        .command_on("who", "Who Is It", |invoke: &Invoke| {
            let seen = serde_json::to_string(invoke).map_err(|error| error.to_string())?;
            record("who.json", &seen)?;
            Ok(invoke.clone())
        })
        .context(Context::Layers)
        .shortcut("Cmd+Alt+Shift+I")
        .on(&[Topic::Selection], |_| record("heard.txt", &(HEARD.fetch_add(1, Ordering::SeqCst) + 1).to_string()))
        .every("tick", 100, |_| record("ticks.txt", &(TICKS.fetch_add(1, Ordering::SeqCst) + 1).to_string()))
}

craft_plugin::export!(plugin);
