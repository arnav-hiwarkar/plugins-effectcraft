use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use craft_plugin_host::{Form, Ticket, Tickets, Value};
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
    tickets: Tickets,
    ticket: Ticket,
}

static PENDING: Mutex<Vec<Pending>> = Mutex::new(Vec::new());
static NEXT: AtomicU64 = AtomicU64::new(0);

fn pending() -> std::sync::MutexGuard<'static, Vec<Pending>> {
    PENDING.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Shows `form` for the plugin waiting on `ticket`; answering it answers the ticket.
pub(crate) fn ask(plugin: &str, project: Arc<AtomicBool>, form: &Form, tickets: Tickets, ticket: Ticket) -> u64 {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let asked = AskedForm { id, plugin: plugin.to_string(), values: form.defaults(), form: form.clone() };
    pending().push(Pending { project, asked, tickets, ticket });
    id
}

pub fn asked_form<T>(session: &Session, look: impl FnOnce(&mut AskedForm) -> T) -> Option<T> {
    let mut forms = pending();
    forms.retain(|form| !form.project.load(Ordering::Acquire));
    forms.iter_mut().find(|form| Arc::ptr_eq(&form.project, &session.project_closed)).map(|form| look(&mut form.asked))
}

pub fn answer_form(session: &Session, id: u64, values: Option<Values>) -> Result<(), String> {
    let mut forms = pending();
    let Some(at) = forms.iter().position(|form| form.asked.id == id && Arc::ptr_eq(&form.project, &session.project_closed)) else { return Ok(()) };
    let answer = match values {
        Some(values) => {
            let asked = &forms[at].asked;
            Some(asked.form.answer_over(&asked.values, values)?)
        }
        None => None,
    };
    let answered = forms.remove(at);
    answered.tickets.answer(answered.ticket, serde_json::to_value(answer).map_err(|e| e.to_string()));
    Ok(())
}
