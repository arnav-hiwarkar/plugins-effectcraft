use std::sync::atomic::{AtomicU32, Ordering};

use craft_plugin::{Invoke, Trigger};
use craft_plugin::prelude::*;

static HEARD: AtomicU32 = AtomicU32::new(0);
static TICKS: AtomicU32 = AtomicU32::new(0);

fn record(file: &str, text: &str) -> Result<()> {
    host::write_file(Root::Data, file, text.as_bytes())
}

fn heard_time(invoke: &Invoke) -> Result<()> {
    while host::read_file(Root::Data, "hold.txt").is_ok() {}
    let Trigger::Event(AppEvent::Time { time, .. }) = &invoke.from else { return Ok(()) };
    let mut heard = host::read_file(Root::Data, "times.txt").unwrap_or_default();
    heard.extend_from_slice(format!("{time}\n").as_bytes());
    host::write_file(Root::Data, "times.txt", &heard)
}

fn plugin() -> Plugin {
    Plugin::new()
        .command_on("who", "Who Is It", |invoke: &Invoke| {
            let seen = serde_json::to_string(invoke).map_err(|error| error.to_string())?;
            record("who.json", &seen)?;
            Ok(invoke.clone())
        })
        .context(Context::Layers)
        .context(Context::Viewer)
        .shortcut("Cmd+Alt+Shift+I")
        .on(&[Topic::Selection], |_| record("heard.txt", &(HEARD.fetch_add(1, Ordering::SeqCst) + 1).to_string()))
        .on(&[Topic::Time], heard_time)
        .every("tick", 100, |_| record("ticks.txt", &(TICKS.fetch_add(1, Ordering::SeqCst) + 1).to_string()))
}

craft_plugin::export!(plugin);
