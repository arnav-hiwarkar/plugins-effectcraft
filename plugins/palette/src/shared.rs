use std::sync::{Arc, Mutex, MutexGuard};

use craft_plugin::{NodeRef, Result};

#[derive(Default)]
struct State {
    targets: Vec<NodeRef>,
    opened: u64,
}

/// What the Open command leaves for the panel: the nodes that were selected when it ran, and how often it ran.
#[derive(Clone, Default)]
pub struct Shared(Arc<Mutex<State>>);

impl Shared {
    fn state(&self) -> Result<MutexGuard<'_, State>> {
        self.0.lock().map_err(|_| "The palette's state is unavailable; reload the plugin.".into())
    }

    pub fn open(&self, selected: &[NodeRef]) -> Result<()> {
        let mut state = self.state()?;
        state.targets = selected.to_vec();
        state.opened += 1;
        Ok(())
    }

    pub fn targets(&self) -> Result<Vec<NodeRef>> {
        Ok(self.state()?.targets.clone())
    }

    pub fn opened(&self) -> Result<u64> {
        Ok(self.state()?.opened)
    }
}
