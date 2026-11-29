use std::sync::{Arc, Mutex, MutexGuard};

use craft_plugin::KeyTarget;

use crate::curve::Curve;

#[derive(Default)]
struct State {
    curve: Curve,
    selected: Vec<KeyTarget>,
}

#[derive(Clone, Default)]
pub struct Shared(Arc<Mutex<State>>);

impl Shared {
    fn state(&self) -> Result<MutexGuard<'_, State>, String> {
        self.0.lock().map_err(|_| "The Glide state is unavailable; reload the plugin.".to_string())
    }

    pub fn publish(&self, curve: Curve) -> Result<(), String> {
        self.state()?.curve = curve;
        Ok(())
    }

    pub fn curve(&self) -> Result<Curve, String> {
        Ok(self.state()?.curve)
    }

    pub fn select(&self, keys: &[KeyTarget]) -> Result<(), String> {
        self.state()?.selected = keys.to_vec();
        Ok(())
    }

    pub fn selected(&self) -> Result<Vec<KeyTarget>, String> {
        Ok(self.state()?.selected.clone())
    }
}
