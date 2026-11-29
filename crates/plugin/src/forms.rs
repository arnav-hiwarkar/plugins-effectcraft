use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use craft_plugin_host::{Form, Ticket, Value};
use effectcraft_engine::Session;

pub type Values = BTreeMap<String, Value>;

#[derive(Clone)]
pub struct AskedForm {
    pub id: u64,
    pub plugin: String,
    pub form: Form,
    pub values: Values,
}

struct Pending {
    project: Arc<AtomicBool>,
    asked: AskedForm,
    ticket: Ticket,
}

#[derive(Default)]
pub(crate) struct Forms(Mutex<Vec<Pending>>);

impl Forms {
    fn pending(&self) -> MutexGuard<'_, Vec<Pending>> {
        self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(crate) fn ask(&self, plugin: &str, project: Arc<AtomicBool>, form: &Form, ticket: Ticket) {
        let asked = AskedForm { id: ticket.0, plugin: plugin.to_string(), values: form.defaults(), form: form.clone() };
        self.pending().push(Pending { project, asked, ticket });
    }
}

pub fn asked_form<T>(session: &Session, look: impl FnOnce(&mut AskedForm) -> T) -> Option<T> {
    let plugins = crate::plugins(session)?;
    let mut forms = plugins.forms().pending();
    forms.retain(|form| !form.project.load(Ordering::Acquire));
    forms.iter_mut().find(|form| Arc::ptr_eq(&form.project, &session.project_closed)).map(|form| look(&mut form.asked))
}

pub fn answer_form(session: &Session, id: u64, values: Option<Values>) -> Result<(), String> {
    let Some(plugins) = crate::plugins(session) else { return Ok(()) };
    let answered = {
        let mut forms = plugins.forms().pending();
        let Some(at) = forms.iter().position(|form| form.asked.id == id && Arc::ptr_eq(&form.project, &session.project_closed)) else { return Ok(()) };
        let answer = match (values, forms.get(at)) {
            (Some(values), Some(pending)) => Some(pending.asked.form.answer_over(&pending.asked.values, values)?),
            _ => None,
        };
        (forms.remove(at).ticket, answer)
    };
    plugins.tickets().answer(answered.0, serde_json::to_value(answered.1).map_err(|e| e.to_string()));
    Ok(())
}
