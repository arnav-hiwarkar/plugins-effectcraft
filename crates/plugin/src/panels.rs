use std::collections::HashMap;
use std::mem::{Discriminant, discriminant};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
use std::time::{Duration, Instant};

use craft_plugin::{CoreCall, EffectSpec, Invoke, NodeRef, RasterCall, Trigger};
use craft_plugin_host::forward::{AppQueue, Lanes, Queued, Waker, merges};
use craft_plugin_host::ui::{AppEvent, ControlsReply, PanelReply, Topic, UiEvent, UiInput, Widget};
use craft_plugin_host::viewer::Overlay;
use craft_plugin_host::{
    Access, Answer, AudioRequest, Call, CallHost, CoreCallHost, CoreHost, Form, FrameRequest, PickFile, Pixels, Place, RasterCallHost, RasterHost, Retained,
    Samples, SceneHost, TimeReadsHost,
};
use effectcraft_engine::project::{ItemId, Project};
use effectcraft_engine::{History, Session};
use serde_json::{Value, json};

use crate::gate::SessionHost;
use crate::manage::{Loaded, Plugins, plugins, running, running_plugins};
use crate::viewer::{Shown as Drawn, capped};

const WAIT: Duration = Duration::from_millis(4);
const POLL: Duration = Duration::from_micros(500);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub fn invoke_of(session: &Session, from: Trigger, clicked: Option<NodeRef>, args: Value) -> Invoke {
    let comp = session.active_comp_id();
    let selected: Vec<NodeRef> = session.state.selected_layers.iter().map(|layer| NodeRef(layer.0)).collect();
    let selected = match clicked {
        Some(clicked) if !selected.contains(&clicked) => vec![clicked],
        _ => selected,
    };
    Invoke {
        from,
        scope: comp.map(|comp| NodeRef(comp.0)),
        selected,
        keys: effectcraft_engine::docs::selected_keys(session),
        time: comp.map_or(0.0, |comp| session.time_of(comp).seconds()),
        args,
    }
}

pub(crate) fn run_command(session: &mut Session, loaded: Arc<Loaded>, command: &str, invoke: Invoke, deadline: Instant) -> Result<Value, String> {
    loaded.runnable(command)?;
    let asking = Arc::new(());
    let plugin = loaded.bundle.manifest.id.clone();
    let gesture = Some(Gesture::command(&loaded, command));
    let bound = bound(loaded, session, Arc::downgrade(&asking));
    let call = Call::Core(CoreCall::Command { command: command.to_string(), invoke });
    match run_now(session, Request { key: Key::Command(plugin), bound, call, edit: None, gesture }, deadline)? {
        Reply::Answer(value) => Ok(value),
        _ => Ok(Value::Null),
    }
}

pub(crate) fn press_now(session: &mut Session, layer: u64, prop: u64, deadline: Instant) -> Result<(), String> {
    let asking = Arc::new(());
    let request = press_request(session, layer, prop, Arc::downgrade(&asking))?;
    run_now(session, request, deadline).map(drop)
}

fn run_now(session: &mut Session, request: Request, deadline: Instant) -> Result<Reply, String> {
    let plugins = plugins(session).ok_or("plugins are not available")?;
    let asked = request.bound.clone();
    let wake: Waker = Arc::new(|| {});
    let queue = plugins.queue().clone();
    queue.run_blocking(session, &asked, deadline, move || run(&request, &wake, false, &plugins))?
}

pub trait Clipboard: Send + Sync {
    fn text(&self) -> Result<String, String>;
    fn set_text(&self, text: &str) -> Result<(), String>;
}

pub(crate) type Bound = craft_plugin_host::forward::Bound<Loaded>;

pub(crate) fn bound(loaded: Arc<Loaded>, session: &Session, surface: Weak<()>) -> Bound {
    Bound::new(loaded, session.project_closed.clone(), surface)
}

#[derive(Clone)]
struct Pressed {
    comp: ItemId,
    layer: u64,
    prop: u64,
}

struct Press {
    effect: String,
    param: String,
    instance: u64,
    name: String,
}

fn pressable(session: &Session, &Pressed { comp, layer, prop }: &Pressed) -> Result<Press, String> {
    use effectcraft_engine::commands::expr_tools::{effect_param, eval_ctx, param_state_in};
    let found = session.project.comp(comp).ok_or("its composition was closed or deleted")?;
    let on = found.layer(effectcraft_engine::project::LayerId(layer)).ok_or_else(|| format!("layer {layer} was deleted"))?;
    let (root, param) = effect_param(on, prop).ok_or_else(|| format!("its effect was removed from layer {layer}"))?;
    let button = on.props.find(prop).filter(|pr| matches!(pr.ui, effectcraft_engine::project::ParamUi::Button));
    let name = button.ok_or_else(|| format!("@{prop} is not a plug-in button"))?.name.clone();
    match param_state_in(&session.effects, &eval_ctx(session, comp, found, session.time_of(comp)), on, root, &param) {
        [true, true] => Ok(Press { effect: root.match_id.clone(), param, instance: root.uid, name }),
        _ => Err(format!("the button `{name}` is hidden or turned off by another control")),
    }
}

fn press_request(session: &Session, layer: u64, prop: u64, surface: Weak<()>) -> Result<Request, String> {
    let pressed = Pressed { comp: session.active_comp_id().ok_or("no composition is open")?, layer, prop };
    let Press { effect, param, instance, name } = pressable(session, &pressed)?;
    let (plugin, loaded, local) = crate::manage::effect_owner(session, &effect)?;
    let gesture = Gesture { kind: GestureKind::Press(pressed), ..Gesture::new(&name) };
    let bound = bound(loaded, session, surface);
    Ok(Request {
        key: Key::Command(plugin),
        bound,
        call: Call::Raster(RasterCall::Button { effect: local, param, instance, layer }),
        edit: None,
        gesture: Some(gesture),
    })
}

#[derive(Clone)]
enum GestureKind {
    Held,
    Command,
    Press(Pressed),
}

#[derive(Clone)]
pub(crate) struct Gesture {
    label: String,
    kind: GestureKind,
    last: Arc<Mutex<Option<Arc<Project>>>>,
}

impl Gesture {
    pub(crate) fn new(label: &str) -> Gesture {
        Gesture { label: label.to_string(), kind: GestureKind::Held, last: Arc::default() }
    }

    fn command(loaded: &Loaded, command: &str) -> Gesture {
        let commands = &loaded.plugin.contributions().commands;
        let title = commands.iter().find(|spec| spec.id == command).map_or(command, |spec| spec.title.as_str());
        Gesture { kind: GestureKind::Command, ..Gesture::new(title) }
    }

    fn admits(&self, session: &Session) -> Result<(), String> {
        let what = match &self.kind {
            GestureKind::Held => return Ok(()),
            GestureKind::Command => "command",
            GestureKind::Press(_) => "press of",
        };
        let stopped = |why: String| format!("the {what} `{}` stopped: {why}", self.label);
        if let GestureKind::Press(pressed) = &self.kind {
            pressable(session, pressed).map_err(stopped)?;
        }
        match &*lock(&self.last) {
            Some(after) if !Arc::ptr_eq(after, &session.project) => {
                Err(stopped("another edit changed the project while it ran, so its later edits are dropped to keep it one undo step".into()))
            }
            _ => Ok(()),
        }
    }

    fn fold(&self, session: &mut Session, before: &Arc<Project>, earlier: History) {
        if Arc::ptr_eq(&session.project, before) {
            return;
        }
        let mut last = lock(&self.last);
        let joined = last.as_ref().is_some_and(|after| Arc::ptr_eq(after, before));
        let made: Vec<_> = session.history.undo.iter().filter(|(_, state)| !earlier.undo.iter().any(|(_, old)| Arc::ptr_eq(old, state))).collect();
        let own = !matches!(self.kind, GestureKind::Held) && !joined && matches!(made.as_slice(), [(_, state)] if Arc::ptr_eq(state, before));
        if own {
            session.history.merge_key = None;
            *last = Some(session.project.clone());
            return;
        }
        session.history = earlier;
        if !joined {
            let levels = session.prefs.general.undo_levels.max(1) as usize;
            session.history.record(&self.label, before.clone(), levels);
        } else if let Some((label, _)) = session.history.undo.last_mut() {
            label.clone_from(&self.label);
        }
        session.history.merge_key = None;
        *last = Some(session.project.clone());
    }
}

struct Remote {
    bound: Bound,
    queue: Arc<AppQueue<Session>>,
    tickets: craft_plugin_host::Tickets,
    asked: Arc<crate::forms::Forms>,
    schemas: effectcraft_engine::docs::SchemaCache,
    effects: Arc<effectcraft_engine::effects::Effects>,
    wake: Waker,
    gesture: Option<Gesture>,
    forms: bool,
    spec: EffectSpec,
    schema: Arc<craft_plugin::doc_core::Schema>,
}

impl Remote {
    fn on_app<T: Send + 'static>(&self, run: impl FnOnce(&mut SessionHost) -> T + Send + 'static) -> Result<T, String> {
        let (loaded, gesture) = (self.bound.loaded.clone(), self.gesture.clone());
        self.queue.ask(&self.bound, &self.wake, move |session: &mut Session| {
            let Some(gesture) = gesture else { return Ok(run(&mut SessionHost::new(session, &loaded))) };
            gesture.admits(session).inspect_err(|why| loaded.plugin.warn(why.clone()))?;
            let (before, earlier) = (session.project.clone(), session.history.clone());
            let answered = run(&mut SessionHost::new(session, &loaded));
            gesture.fold(session, &before, earlier);
            Ok(answered)
        })?
    }
}

impl CoreHost for Remote {
    fn access(&self, command: &str, params: &Value) -> Access {
        let (command, params) = (command.to_string(), params.clone());
        self.on_app(move |host| host.access(&command, &params)).unwrap_or_else(Access::Refused)
    }

    fn command(&mut self, id: &str, params: Value) -> Answer<Value> {
        let id = id.to_string();
        self.on_app(move |host| host.command(&id, params)).unwrap_or_else(Answer::Refused)
    }

    fn notify(&mut self, message: &str) {
        let message = message.to_string();
        let _ = self.on_app(move |host| host.notify(&message));
    }

    fn panel(&mut self, panel: &str, instance: Option<&str>, open: bool) -> Result<(), String> {
        let (panel, instance) = (panel.to_string(), instance.map(str::to_string));
        self.on_app(move |host| host.panel(&panel, instance.as_deref(), open))?
    }

    fn command_state(&mut self, command: &str, enabled: bool, checked: Option<bool>) -> Result<(), String> {
        let command = command.to_string();
        self.on_app(move |host| host.command_state(&command, enabled, checked))?
    }

    fn pick_file(&mut self, request: &PickFile) -> Answer<Option<PathBuf>> {
        let request = request.clone();
        self.on_app(move |host| host.pick_file(&request)).unwrap_or_else(Answer::Refused)
    }

    /// A form on a lane: the app shows it and the lane waits on its ticket until the user answers.
    fn form(&mut self, form: &Form) -> Answer<Option<crate::Values>> {
        if !self.forms {
            return Answer::Refused("a form opens only when the command runs in the app's window, from its menus, shortcuts or `ui.menu.invoke`".into());
        }
        let ticket = self.tickets.issue();
        self.asked.ask(self.bound.plugin(), self.bound.project().clone(), form, ticket);
        (self.wake)();
        Answer::Later(ticket)
    }

    fn project_closed(&self) -> Option<Arc<AtomicBool>> {
        Some(self.bound.project().clone())
    }

    fn cancel(&self) -> Option<Arc<AtomicBool>> {
        None
    }

    fn clipboard(&mut self) -> Result<String, String> {
        self.on_app(|host| host.clipboard())?
    }

    fn set_clipboard(&mut self, text: &str) -> Result<(), String> {
        let text = text.to_string();
        self.on_app(move |host| host.set_clipboard(&text))?
    }

    fn data(&mut self, plugin: &str, place: Place, key: &str) -> Result<Option<Vec<u8>>, String> {
        let (plugin, key) = (plugin.to_string(), key.to_string());
        self.on_app(move |host| host.data(&plugin, place, &key))?
    }

    fn set_data(&mut self, plugin: &str, place: Place, key: &str, value: Option<Vec<u8>>) -> Result<(), String> {
        let (plugin, key) = (plugin.to_string(), key.to_string());
        self.on_app(move |host| host.set_data(&plugin, place, &key, value))?
    }

    fn revision(&self) -> u64 {
        self.on_app(|host| host.revision()).unwrap_or_default()
    }
}

impl TimeReadsHost for Remote {
    fn layer_at(&mut self, _param: &str, _comp_time: f64) -> Option<Pixels> {
        None
    }

    fn source(&mut self, _layer_time: f64) -> Option<Pixels> {
        None
    }

    fn params_at(&mut self, _layer_time: f64) -> Option<craft_plugin::ParamsAt> {
        None
    }

    fn frame(&mut self, request: &FrameRequest) -> Result<Pixels, String> {
        let request = request.clone();
        let render = self.on_app(move |host| host.frame_job(&request))??;
        let pixels = render();
        self.bound.check().map(|()| pixels)
    }

    fn audio(&mut self, request: &AudioRequest) -> Result<Samples, String> {
        let request = request.clone();
        let mix = self.on_app(move |host| host.audio_job(&request))??;
        let samples = mix();
        self.bound.check().map(|()| samples)
    }
}

/// An overlay, drag or button call of an effect reaches no pixels: it reads the effect's spec and nothing else.
impl RasterHost for Remote {
    fn effect(&self) -> &EffectSpec {
        &self.spec
    }

    fn layer(&mut self, _param: &str) -> Option<Pixels> {
        None
    }

    fn file(&mut self, _param: &str) -> Result<Vec<u8>, String> {
        Err("an overlay, drag or button reads no file".into())
    }

    fn masks(&mut self) -> Vec<craft_plugin::MaskPath> {
        Vec::new()
    }

    fn mask_coverage(&mut self, _mask: Option<u32>, _rows: Option<[u32; 2]>, _size: Option<[u32; 2]>) -> Result<Option<craft_plugin_host::Coverage>, String> {
        Ok(None)
    }

    fn aux(
        &mut self,
        _channels: &[craft_plugin::Channel],
        _rows: Option<[u32; 2]>,
        _size: Option<[u32; 2]>,
    ) -> Result<Option<craft_plugin_host::AuxPlanes>, String> {
        Ok(None)
    }

    fn read_key(&mut self, _read: &craft_plugin::Read) -> u64 {
        0
    }

    fn finish(&mut self, _written: &mut [craft_plugin::Pixel]) {}

    fn finish_writes(&self) -> bool {
        false
    }
}

impl SceneHost for Remote {
    fn scene(&mut self) -> Option<craft_plugin::Scene> {
        None
    }

    fn scene_at(&mut self, _comp_time: f64) -> Option<craft_plugin::Scene> {
        None
    }

    fn placement(&mut self, _param: &str, _comp_time: Option<f64>) -> Option<craft_plugin::LayerPlacement> {
        None
    }
}

/// The document on a lane: each read and edit is answered on the app's thread by the session's own host. The
/// schema is the one the effect registry gives when the call starts.
impl craft_plugin_host::DocHost for Remote {
    fn schema(&self) -> &craft_plugin::doc_core::Schema {
        &self.schema
    }

    fn kind_of(&self, node: NodeRef) -> Option<String> {
        self.on_app(move |host| craft_plugin_host::DocHost::kind_of(host, node)).ok().flatten()
    }

    fn read(&mut self, reads: &[craft_plugin::doc_core::DocRead]) -> Result<Vec<craft_plugin::doc_core::DocInfo>, String> {
        let reads = reads.to_vec();
        self.on_app(move |host| craft_plugin_host::DocHost::read(host, &reads))?
    }

    fn edit(&mut self, edit: &craft_plugin::doc_core::DocEdit) -> Result<Vec<craft_plugin::doc_core::DocMade>, String> {
        let edit = edit.clone();
        self.on_app(move |host| craft_plugin_host::DocHost::edit(host, &edit))?
    }
}

impl CoreCallHost for Remote {
    fn doc(&mut self) -> Option<&mut dyn craft_plugin_host::DocHost> {
        self.schema = self.schemas.schema(&self.effects);
        Some(self)
    }

    fn time(&mut self) -> Option<&mut dyn TimeReadsHost> {
        Some(self)
    }
}

impl RasterCallHost for Remote {
    fn time(&mut self) -> Option<&mut dyn TimeReadsHost> {
        Some(self)
    }

    fn scene(&mut self) -> Option<&mut dyn SceneHost> {
        Some(self)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Key {
    Slot(Owner),
    Effect(String, u64),
    Tool(String, String),
    Command(String),
    Listener(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub comp: u64,
    pub layer: u64,
    pub prop: u64,
    pub time: f64,
    pub merge: String,
}

impl Target {
    fn set(&self, session: &mut Session, value: String) -> Result<(), String> {
        let params =
            json!({"comp": self.comp, "layer": self.layer, "prop": self.prop, "value": value, "merge": self.merge, "time": self.time, "timeBase": "comp"});
        session.execute("prop.set", params).map(drop).map_err(|e| e.to_string())
    }
}

pub(crate) struct Request {
    pub(crate) key: Key,
    pub(crate) bound: Bound,
    pub(crate) call: Call,
    pub(crate) edit: Option<Target>,
    pub(crate) gesture: Option<Gesture>,
}

enum Reply {
    Panel(PanelReply, Option<String>),
    Overlay(Overlay),
    Value(Option<String>),
    Answer(Value),
}

struct Posted {
    order: u64,
    request: Request,
}

impl Queued for Posted {
    type Loaded = Loaded;
    type Key = Key;

    fn key(&self) -> &Key {
        &self.request.key
    }

    fn call(&self) -> &Call {
        &self.request.call
    }

    fn bound(&self) -> &Bound {
        &self.request.bound
    }

    fn replaces(&self, queued: &Posted) -> bool {
        merges(&queued.request.call, &self.request.call) && queued.request.edit == self.request.edit
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum Heard {
    Event(Discriminant<AppEvent>),
    Timer(String),
}

fn heard(request: &Request) -> Option<(String, Heard)> {
    let Key::Listener(plugin) = &request.key else { return None };
    let (Call::Core(CoreCall::Event { invoke }) | Call::Core(CoreCall::Timer { invoke })) = &request.call else { return None };
    let heard = match &invoke.from {
        Trigger::Event(event) => Heard::Event(discriminant(event)),
        Trigger::Timer(name) => Heard::Timer(name.clone()),
        _ => return None,
    };
    Some((plugin.clone(), heard))
}

fn edited_layers(request: &mut Request) -> Option<&mut Vec<NodeRef>> {
    match &mut request.call {
        Call::Core(CoreCall::Event { invoke }) => match &mut invoke.from {
            Trigger::Event(AppEvent::Edit { layers }) => Some(layers),
            _ => None,
        },
        _ => None,
    }
}

fn superseding(waiting: Option<Request>, mut next: Request) -> Request {
    if let Some(mut waiting) = waiting
        && let (Some(earlier), Some(layers)) = (edited_layers(&mut waiting), edited_layers(&mut next))
    {
        for layer in earlier.drain(..) {
            if !layers.contains(&layer) {
                layers.push(layer);
            }
        }
    }
    next
}

#[derive(Clone, Default)]
struct Wake {
    waker: Arc<Mutex<Option<Waker>>>,
    plugins: Arc<OnceLock<Arc<Plugins>>>,
}

impl Wake {
    fn call(&self) {
        if let Some(plugins) = self.plugins.get() {
            plugins.queue().notify();
        }
        let wake = lock(&self.waker).clone();
        if let Some(wake) = wake {
            wake();
        }
    }

    fn waker(&self) -> Waker {
        let wake = self.clone();
        Arc::new(move || wake.call())
    }
}

fn run(request: &Request, wake: &Waker, forms: bool, plugins: &Plugins) -> Result<Reply, String> {
    let (plugin, call) = (&request.bound.loaded.plugin, &request.call);
    let effect = match call {
        Call::Raster(RasterCall::Overlay { effect, .. } | RasterCall::Drag { effect, .. } | RasterCall::Button { effect, .. }) => Some(effect),
        _ => None,
    };
    let spec = effect.and_then(|effect| plugin.contributions().effects.iter().find(|spec| spec.id == *effect)).cloned().unwrap_or_default();
    let schema = plugins.schemas().schema(plugins.effects());
    let tickets = plugins.tickets().clone();
    let mut host = Remote {
        bound: request.bound.clone(),
        queue: plugins.queue().clone(),
        tickets: tickets.clone(),
        asked: plugins.forms().clone(),
        schemas: plugins.schemas().clone(),
        effects: plugins.effects().clone(),
        wake: wake.clone(),
        gesture: request.gesture.clone(),
        forms,
        spec,
        schema,
    };
    if matches!(call, Call::Raster(RasterCall::Button { .. })) {
        host.on_app(|_| ())?;
    }
    match call {
        Call::Core(CoreCall::Panel { .. }) => plugin.call_on_lane(call, None, CallHost::Core(&mut host), &tickets).map(|reply| Reply::Panel(reply, None)),
        Call::Core(CoreCall::Controls { .. }) => plugin
            .call_on_lane(call, None, CallHost::Core(&mut host), &tickets)
            .map(|ControlsReply { widgets, value, topics, timers }| Reply::Panel(PanelReply { widgets, topics, timers, ..Default::default() }, value)),
        Call::Raster(RasterCall::Drag { .. }) => plugin.call_on_lane(call, None, CallHost::Raster(&mut host), &tickets).map(Reply::Value),
        Call::Core(CoreCall::Command { .. }) => plugin.call_on_lane::<Value>(call, None, CallHost::Core(&mut host), &tickets).map(Reply::Answer),
        Call::Raster(RasterCall::Button { .. }) => plugin.call_on_lane(call, None, CallHost::Raster(&mut host), &tickets).map(|()| Reply::Value(None)),
        Call::Core(CoreCall::Event { .. }) => plugin.call_on_lane(call, None, CallHost::Core(&mut host), &tickets).map(|()| Reply::Value(None)),
        Call::Core(CoreCall::Timer { invoke }) => match &invoke.from {
            Trigger::Timer(name) => plugin.timer(&mut host, name, invoke.clone()).map(|_| Reply::Value(None)),
            _ => plugin.call_on_lane(call, None, CallHost::Core(&mut host), &tickets).map(|()| Reply::Value(None)),
        },
        Call::Core(_) => plugin.call_on_lane(call, None, CallHost::Core(&mut host), &tickets).map(Reply::Overlay),
        Call::Raster(_) => plugin.call_on_lane(call, None, CallHost::Raster(&mut host), &tickets).map(Reply::Overlay),
    }
    .map_err(|error| error.to_string())
}

#[derive(Clone, Copy, Debug)]
pub enum Surface<'a> {
    Panel { plugin: &'a str, panel: &'a str, instance: Option<&'a str> },
    Control { effect: &'a str, param: &'a str, instance: u64, value: &'a str, edit: Option<&'a Target> },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Owner {
    Panel { plugin: String, panel: String, instance: Option<String> },
    Control(u64),
}

impl Owner {
    pub fn panel(plugin: &str, panel: &str, instance: Option<&str>) -> Owner {
        Owner::Panel { plugin: plugin.into(), panel: panel.into(), instance: instance.map(str::to_string) }
    }
}

impl Surface<'_> {
    pub fn owner(&self) -> Owner {
        match *self {
            Surface::Panel { plugin, panel, instance } => Owner::panel(plugin, panel, instance),
            Surface::Control { instance, .. } => Owner::Control(instance),
        }
    }
}

struct Slot {
    retained: Retained,
    loaded: Arc<Loaded>,
    project: Arc<AtomicBool>,
    open: Arc<()>,
    shown: bool,
    hidden: bool,
    value: Option<String>,
    held: bool,
    gestures: Vec<(u64, Gesture)>,
}

impl Slot {
    fn new(loaded: &Arc<Loaded>, session: &Session) -> Slot {
        let retained = Retained::with_level(loaded.plugin.contributions().event_level());
        let project = session.project_closed.clone();
        Slot { retained, loaded: loaded.clone(), project, open: Arc::default(), shown: false, hidden: false, value: None, held: false, gestures: Vec::new() }
    }

    fn redraw_for(&mut self, session: &Session) {
        self.retained.reset();
        (self.project, self.open, self.value, self.held) = (session.project_closed.clone(), Arc::default(), None, false);
        self.gestures.clear();
    }

    fn hold(&mut self, held: bool) {
        if held && !self.held {
            self.retained.split();
            self.gestures.push((self.retained.gesture(), Gesture::new(&self.loaded.bundle.manifest.name)));
        }
        self.held = held;
    }

    fn started_gesture(&self) -> Gesture {
        let started = self.retained.started_gesture();
        let held = self.gestures.iter().find(|(gesture, _)| *gesture == started);
        held.map_or_else(|| Gesture::new(&self.loaded.bundle.manifest.name), |(_, gesture)| gesture.clone())
    }

    fn forget_ended_gestures(&mut self) {
        let (current, held, retained) = (self.retained.gesture(), self.held, &self.retained);
        self.gestures.retain(|(gesture, _)| (held && *gesture == current) || retained.pending_in(*gesture));
    }
}

pub(crate) struct Overlaid {
    pub(crate) bound: Bound,
    pub(crate) open: Arc<()>,
    pub(crate) request: Vec<u8>,
    pub(crate) shown: Option<Arc<Drawn>>,
    pub(crate) place: [u64; 2],
}

pub(crate) struct Tooling {
    pub(crate) key: Key,
    pub(crate) loaded: Arc<Loaded>,
    pub(crate) open: Arc<()>,
    pub(crate) overlay: Overlay,
    pub(crate) gesture: Option<Gesture>,
}

pub struct Shown<'a> {
    pub plugin: &'a str,
    pub widgets: &'a [Widget],
    pub error: Option<&'a str>,
    retained: &'a Retained,
}

impl Shown<'_> {
    /// Whether the plugin has yet to answer an event of the widget `id`: one that waits, or rides the call in flight.
    pub fn unanswered(&self, id: u64) -> bool {
        self.retained.unanswered(id)
    }
}

pub struct Panels {
    slots: HashMap<Owner, Slot>,
    pub(crate) overlays: HashMap<(String, u64), Overlaid>,
    pub(crate) tool: Option<Tooling>,
    lanes: Lanes<Posted, Reply>,
    newest: HashMap<Key, u64>,
    listening: HashMap<(String, Heard), Option<Request>>,
    posted: u64,
    wake: Wake,
    seen: Option<Seen>,
    now: Duration,
    deadline: Option<Instant>,
    scheduled: Option<Duration>,
    notice: Option<String>,
    open: Arc<()>,
}

impl Default for Panels {
    fn default() -> Self {
        let wake = Wake::default();
        let held = wake.plugins.clone();
        let waker = wake.waker();
        let answer = waker.clone();
        Panels {
            slots: HashMap::new(),
            overlays: HashMap::new(),
            tool: None,
            lanes: Lanes::new(
                Arc::new(move |posted: &Posted| {
                    let plugins = held.get().ok_or("plugins are not available")?;
                    run(&posted.request, &answer, true, plugins)
                }),
                waker,
            ),
            newest: HashMap::new(),
            listening: HashMap::new(),
            posted: 0,
            wake,
            seen: None,
            now: Duration::ZERO,
            deadline: None,
            scheduled: None,
            notice: None,
            open: Arc::default(),
        }
    }
}

fn find(session: &Session, surface: Surface) -> Result<(Arc<Loaded>, Call), String> {
    let plugins = plugins(session).ok_or("plugins are not available")?;
    match surface {
        Surface::Panel { plugin, panel, instance } => {
            let loaded = plugins.get(plugin).ok_or_else(|| format!("plugin `{plugin}` is not running"))?;
            let input = UiInput { instance: instance.map(str::to_string), ..UiInput::default() };
            Ok((loaded, Call::Core(CoreCall::Panel { panel: panel.to_string(), input })))
        }
        Surface::Control { effect, param, instance, value, .. } => {
            let (_, loaded, local) = plugins.effect_owner(effect)?;
            Ok((
                loaded,
                Call::Core(CoreCall::Controls { effect: local, param: param.to_string(), instance, value: value.to_string(), input: UiInput::default() }),
            ))
        }
    }
}

impl Panels {
    fn attached(&self, session: &Session) -> Option<&Arc<Plugins>> {
        if self.wake.plugins.get().is_none()
            && let Some(plugins) = plugins(session)
        {
            let _ = self.wake.plugins.set(plugins);
        }
        self.wake.plugins.get()
    }

    pub fn has_waker(&self) -> bool {
        lock(&self.wake.waker).is_some()
    }

    pub fn set_waker(&mut self, wake: impl Fn() + Send + Sync + 'static) {
        *lock(&self.wake.waker) = Some(Arc::new(wake));
    }

    pub fn frame(&mut self, session: &mut Session, now: Duration) -> Option<Duration> {
        self.now = now;
        self.deadline = Some(Instant::now() + WAIT);
        self.work(session);
        let live = running_plugins(session);
        let current = |loaded: &Arc<Loaded>| live.iter().any(|running| Arc::ptr_eq(running, loaded));
        self.slots.retain(|_, slot| current(&slot.loaded));
        self.overlays.retain(|_, overlaid| current(&overlaid.bound.loaded));
        self.lanes.retain(current);
        if self.tool.as_ref().is_some_and(|tool| !current(&tool.loaded)) {
            self.tool = None;
        }
        for slot in self.slots.values_mut() {
            if !std::mem::take(&mut slot.shown) {
                slot.retained.hide();
                slot.hidden = true;
            }
        }
        let seen = Seen::of(session);
        for event in self.seen.as_ref().map(|before| before.changes(&seen)).unwrap_or_default() {
            self.tell_listeners(session, &event);
            self.slots.values_mut().for_each(|slot| slot.retained.notify(&event));
        }
        self.seen = Some(seen);
        self.run_timers(session, now);
        let timers = running_plugins(session).iter().filter_map(|loaded| loaded.plugin.next_timer()).min();
        self.scheduled = self.slots.values().filter_map(|slot| slot.retained.next_due()).chain(timers).min();
        self.scheduled.map(|due| due.saturating_sub(now))
    }

    fn run_timers(&mut self, session: &Session, now: Duration) {
        for loaded in running_plugins(session) {
            for name in loaded.plugin.due_timers(now) {
                let plugin = loaded.bundle.manifest.id.clone();
                let invoke = invoke_of(session, Trigger::Timer(name), None, Value::Null);
                let bound = bound(loaded.clone(), session, Arc::downgrade(&self.open));
                self.listen(session, Request { key: Key::Listener(plugin), bound, call: Call::Core(CoreCall::Timer { invoke }), edit: None, gesture: None });
            }
        }
    }

    fn tell_listeners(&mut self, session: &Session, event: &AppEvent) {
        for loaded in running_plugins(session) {
            if !loaded.plugin.contributions().listens.contains(&event.topic()) {
                continue;
            }
            let plugin = loaded.bundle.manifest.id.clone();
            let invoke = invoke_of(session, Trigger::Event(event.clone()), None, Value::Null);
            let bound = bound(loaded, session, Arc::downgrade(&self.open));
            self.listen(session, Request { key: Key::Listener(plugin), bound, call: Call::Core(CoreCall::Event { invoke }), edit: None, gesture: None });
        }
    }

    pub fn submit(&mut self, key: &Owner, events: Vec<UiEvent>, keys: &str) {
        if let Some(slot) = self.slots.get_mut(key) {
            slot.retained.push(events, keys);
        }
    }

    pub fn hold(&mut self, key: &Owner, held: bool) {
        if let Some(slot) = self.slots.get_mut(key) {
            slot.hold(held);
        }
    }

    pub fn press_key(&mut self, key: &Owner, chord: &str) -> bool {
        let Some(slot) = self.slots.get_mut(key) else { return false };
        slot.retained.press(chord);
        true
    }

    pub fn menu(&self, key: &Owner) -> &[craft_plugin_host::ui::MenuItem] {
        self.slots.get(key).map_or(&[], |slot| slot.retained.menu())
    }

    pub fn busy(&self, key: &Owner) -> bool {
        self.slots.get(key).is_some_and(|slot| slot.retained.in_flight())
    }

    pub fn calls(&self, key: &Owner) -> u64 {
        self.slots.get(key).map_or(0, |slot| slot.retained.calls())
    }

    pub fn idle(&self) -> bool {
        self.lanes.idle() && !self.slots.values().any(|slot| slot.retained.in_flight())
    }

    pub fn take_notice(&mut self) -> Option<String> {
        self.notice.take()
    }

    pub fn command(&mut self, session: &Session, plugin: &str, command: &str, invoke: Invoke) -> Result<(), String> {
        let loaded = running(session, plugin)?;
        loaded.runnable(command)?;
        let gesture = Some(Gesture::command(&loaded, command));
        let bound = bound(loaded, session, Arc::downgrade(&self.open));
        self.post(
            session,
            Request {
                key: Key::Command(plugin.to_string()),
                bound,
                call: Call::Core(CoreCall::Command { command: command.to_string(), invoke }),
                edit: None,
                gesture,
            },
        );
        Ok(())
    }

    pub fn press(&mut self, session: &Session, layer: u64, prop: u64) -> Result<(), String> {
        let request = press_request(session, layer, prop, Arc::downgrade(&self.open))?;
        self.post(session, request);
        Ok(())
    }

    pub fn show(&mut self, session: &mut Session, surface: Surface, size: [f32; 2]) -> Result<Shown<'_>, String> {
        let (loaded, call) = find(session, surface)?;
        let owner = surface.owner();
        let key = &owner;
        let slot = self.slots.entry(owner.clone()).or_insert_with(|| Slot::new(&loaded, session));
        if !Arc::ptr_eq(&slot.loaded, &loaded) {
            *slot = Slot::new(&loaded, session);
        } else if !Arc::ptr_eq(&slot.project, &session.project_closed) {
            slot.redraw_for(session);
        }
        slot.shown = true;
        let mut edit = None;
        if let Surface::Control { value, edit: target, .. } = surface {
            edit = target.cloned();
            if slot.value.as_deref() != Some(value) {
                slot.value = Some(value.to_string());
                slot.retained.invalidate();
            }
        }
        let panel = matches!(call, Call::Core(CoreCall::Panel { .. }));
        let bound = bound(loaded, session, Arc::downgrade(&slot.open));
        while let Some((input, gesture)) = self.slots.get_mut(key).and_then(|slot| {
            let input = slot.retained.start(size, self.now)?;
            slot.hidden = false;
            Some((input, panel.then(|| slot.started_gesture())))
        }) {
            let mut call = call.clone();
            if let Call::Core(CoreCall::Panel { input: given, .. }) | Call::Core(CoreCall::Controls { input: given, .. }) = &mut call {
                *given = UiInput { instance: given.instance.take(), ..input };
            }
            self.send(session, Request { key: Key::Slot(owner.clone()), bound: bound.clone(), call, edit: edit.clone(), gesture });
            self.wait(session, |panels| !panels.busy(key));
            if self.busy(key) || edit.is_some() || self.spent() {
                break;
            }
        }
        self.schedule(key);
        let slot = self.slots.get_mut(key).ok_or("the panel closed")?;
        slot.forget_ended_gestures();
        Ok(Shown { plugin: &slot.loaded.bundle.manifest.id, widgets: slot.retained.widgets(), error: slot.retained.error(), retained: &slot.retained })
    }

    pub fn close(&mut self, session: &Session, surface: Surface) {
        self.slots.remove(&surface.owner());
        if let Ok((loaded, Call::Core(CoreCall::Panel { panel, input }))) = find(session, surface) {
            let call = Call::Core(CoreCall::Panel { panel, input: UiInput { closed: true, ..input } });
            let bound = bound(loaded, session, Arc::downgrade(&self.open));
            self.send(session, Request { key: Key::Slot(surface.owner()), bound, call, edit: None, gesture: None });
        }
    }

    fn schedule(&mut self, key: &Owner) {
        let due = self.slots.get(key).and_then(|slot| slot.retained.next_due());
        if let Some(due) = due
            && self.scheduled.is_none_or(|scheduled| due < scheduled)
        {
            self.scheduled = Some(due);
            self.wake.call();
        }
    }

    fn send(&mut self, session: &Session, request: Request) {
        self.attached(session);
        self.lanes.send(Posted { order: 0, request });
    }

    pub(crate) fn post(&mut self, session: &Session, request: Request) {
        self.attached(session);
        self.queue(request);
    }

    fn listen(&mut self, session: &Session, request: Request) {
        let Some(heard) = heard(&request) else { return self.post(session, request) };
        match self.listening.get_mut(&heard) {
            Some(waiting) if self.lanes.busy(&request.key) => *waiting = Some(superseding(waiting.take(), request)),
            _ => {
                let request = superseding(self.listening.remove(&heard).flatten(), request);
                self.listening.insert(heard, None);
                self.post(session, request);
            }
        }
    }

    pub(crate) fn queue(&mut self, request: Request) {
        self.posted += 1;
        self.newest.insert(request.key.clone(), self.posted);
        self.lanes.post(Posted { order: self.posted, request });
    }

    pub(crate) fn waiting(&self, key: &Key) -> bool {
        self.newest.contains_key(key)
    }

    fn spent(&mut self) -> bool {
        Instant::now() >= *self.deadline.get_or_insert_with(|| Instant::now() + WAIT)
    }

    fn answer(&mut self, session: &mut Session) -> bool {
        let Some((Posted { order, request }, reply)) = self.lanes.done() else { return false };
        if let Some(heard) = heard(&request)
            && let Some(waiting) = self.listening.remove(&heard)
            && let Some(next) = waiting
        {
            self.listening.insert(heard, None);
            self.post(session, next);
        }
        if self.lanes.idle() {
            self.newest.clear();
        } else if self.newest.get(&request.key) == Some(&order) {
            self.newest.remove(&request.key);
        }
        self.apply(session, request, reply);
        true
    }

    fn work(&mut self, session: &mut Session) -> bool {
        let queue = self.attached(session).map(|plugins| plugins.queue().clone());
        let mut any = false;
        loop {
            let budget = *self.deadline.get_or_insert_with(|| Instant::now() + WAIT);
            let project = session.project_closed.clone();
            let served = queue.as_ref().is_some_and(|queue| queue.serve(session, &project, budget));
            if !(self.answer(session) || served) {
                break;
            }
            any = true;
            if self.spent() {
                self.wake.call();
                break;
            }
        }
        any
    }

    fn apply(&mut self, session: &mut Session, request: Request, reply: Result<Reply, String>) {
        let stale = request.bound.check().err();
        if let Some(why) = &stale {
            log::info!("plugin `{}`: a reply for {:?} was dropped: {why}", request.bound.plugin(), request.key);
        }
        let Request { key, bound, call, edit, .. } = request;
        if let Key::Slot(slot_key) = &key {
            let Some(slot) = self.slots.get_mut(slot_key).filter(|slot| bound.asked_by(&slot.open)) else { return };
            match (stale, reply) {
                (None, Ok(Reply::Panel(reply, edited))) => {
                    slot.retained.finish(Ok(reply), self.now);
                    for topic in slot.retained.take_new_topics() {
                        let now = self.seen.as_ref().map_or_else(|| Seen::of(session).event(topic), |seen| seen.event(topic));
                        if let Some(event) = now {
                            slot.retained.notify(&event);
                        }
                    }
                    if let (false, Some(value), Some(edit)) = (slot.hidden, edited, &edit)
                        && let Err(error) = edit.set(session, value)
                    {
                        self.notice = Some(error);
                    }
                }
                (None, Err(error)) => slot.retained.finish(Err(error), self.now),
                _ => slot.retained.abandon(),
            }
            if self.slots.get(slot_key).is_some_and(|slot| slot.retained.pending()) {
                self.wake.call();
            }
            return;
        }
        if stale.is_some() {
            return;
        }
        match (call, reply) {
            (Call::Raster(RasterCall::Overlay { effect, cx }), reply) => {
                let overlay = match reply {
                    Ok(Reply::Overlay(overlay)) => capped(overlay, bound.plugin()),
                    Ok(_) => Overlay::default(),
                    Err(error) => {
                        log::debug!("plugin `{}` effect `{effect}` draws no overlay: {error}", bound.plugin());
                        Overlay::default()
                    }
                };
                let Key::Effect(plugin, instance) = key else { return };
                if let Some(slot) = self.overlays.get_mut(&(plugin.clone(), instance)).filter(|slot| bound.asked_by(&slot.open)) {
                    slot.shown = Some(Arc::new(Drawn { overlay, plugin, cx, bound, effect, place: slot.place }));
                }
            }
            (Call::Core(CoreCall::Tool { .. }), Ok(Reply::Overlay(overlay))) => {
                if let Some(tool) = self.tool.as_mut().filter(|tool| bound.asked_by(&tool.open)) {
                    tool.overlay = capped(overlay, bound.plugin());
                }
            }
            (Call::Raster(RasterCall::Drag { .. }), Ok(Reply::Value(Some(value)))) => {
                if let Some(edit) = edit
                    && let Err(error) = edit.set(session, value)
                {
                    self.notice = Some(error);
                }
            }
            (_, Err(error)) => self.notice = Some(error),
            _ => {}
        }
    }

    pub(crate) fn wait(&mut self, session: &mut Session, done: impl Fn(&Panels) -> bool) {
        let Some(queue) = self.attached(session).map(|plugins| plugins.queue().clone()) else { return };
        while !done(self) && !self.spent() {
            if !self.work(session) {
                queue.wait(POLL);
            }
        }
    }
}

struct Seen {
    project_id: usize,
    path: Option<String>,
    comp: Option<ItemId>,
    time: Option<f64>,
    selection: AppEvent,
    keys: Vec<effectcraft_engine::KeyRef>,
    project: Arc<Project>,
}

impl Seen {
    fn of(session: &Session) -> Seen {
        let comp = session.active_comp_id();
        let state = &session.state;
        let selection = AppEvent::Selection {
            layers: state.selected_layers.iter().map(|layer| NodeRef(layer.0)).collect(),
            properties: state.selected_props.iter().map(|(layer, uid)| [layer.0, *uid]).collect(),
            keyframes: state.selected_keys.len() as u32,
        };
        Seen {
            project_id: Arc::as_ptr(&session.project_closed) as usize,
            path: session.path.clone(),
            comp,
            time: comp.map(|comp| session.time_of(comp).seconds()),
            selection,
            keys: state.selected_keys.clone(),
            project: session.project.clone(),
        }
    }

    fn event(&self, topic: Topic) -> Option<AppEvent> {
        match topic {
            Topic::Selection => Some(self.selection.clone()),
            Topic::Time => self.comp.zip(self.time).map(|(comp, time)| AppEvent::Time { comp: NodeRef(comp.0), time }),
            Topic::Comp => Some(AppEvent::Comp { comp: self.comp.map(|comp| NodeRef(comp.0)) }),
            Topic::Project => Some(AppEvent::Project { path: self.path.clone() }),
            Topic::Edit | Topic::Unknown => None,
        }
    }

    fn changes(&self, next: &Seen) -> Vec<AppEvent> {
        let mut events = Vec::new();
        let reopened = self.project_id != next.project_id;
        if reopened || self.path != next.path {
            events.push(AppEvent::Project { path: next.path.clone() });
        }
        if self.comp != next.comp {
            events.push(AppEvent::Comp { comp: next.comp.map(|comp| NodeRef(comp.0)) });
        }
        if let (Some(comp), Some(time)) = (next.comp, next.time)
            && (self.comp != next.comp || self.time != next.time)
        {
            events.push(AppEvent::Time { comp: NodeRef(comp.0), time });
        }
        if self.selection != next.selection || self.keys != next.keys {
            events.push(next.selection.clone());
        }
        if !reopened && !Arc::ptr_eq(&self.project, &next.project) {
            events.push(AppEvent::Edit { layers: changed_layers(&self.project, &next.project, next.comp).into_iter().map(NodeRef).collect() });
        }
        events
    }
}

fn changed_layers(before: &Project, after: &Project, comp: Option<ItemId>) -> Vec<u64> {
    let Some(comp) = comp else { return Vec::new() };
    let layers = |project: &Project| -> Vec<(u64, *const effectcraft_engine::project::Layer)> {
        project.comp(comp).map(|comp| comp.layers.iter().map(|layer| (layer.id.0, layer as *const _)).collect()).unwrap_or_default()
    };
    let (old, new) = (layers(before), layers(after));
    let mut changed: Vec<u64> = new.iter().filter(|layer| !old.contains(layer)).map(|(id, _)| *id).collect();
    changed.extend(old.iter().filter(|(id, _)| !new.iter().any(|(other, _)| other == id)).map(|(id, _)| *id));
    changed.sort_unstable();
    changed.dedup();
    changed
}

pub fn accept_drop(session: &Session, plugin: &str, paths: &[String]) {
    let Some(loaded) = plugins(session).and_then(|plugins| plugins.get(plugin)) else { return };
    for path in paths {
        if let Err(error) = loaded.plugin.accept_drop(std::path::Path::new(path)) {
            log::warn!("{path} was dropped on `{plugin}` but stays closed to it: {error}");
        }
    }
}

pub fn drag_path(session: &Session, plugin: &str, root: craft_plugin_host::ui::Root, path: &str) -> Option<String> {
    use craft_plugin_host::ui::Root;
    let loaded = plugins(session)?.get(plugin)?;
    let relative = std::path::Path::new(path);
    let plain = !path.is_empty() && relative.components().all(|part| matches!(part, std::path::Component::Normal(_)));
    let full = match root {
        Root::Bundle if plain => loaded.bundle.dir.join(relative),
        Root::Data if plain => loaded.data_dir.join(relative),
        Root::User if relative.is_absolute() && loaded.bundle.manifest.permissions.contains(&craft_plugin_host::Permission::FilesRead) => {
            relative.to_path_buf()
        }
        _ => return None,
    };
    full.is_file().then(|| full.to_string_lossy().into_owned())
}

pub fn panel_frame(session: &Session, plugin: &str, request: &FrameRequest) -> Result<crate::gate::Job<Pixels>, String> {
    let loaded = plugins(session).and_then(|plugins| plugins.get(plugin)).ok_or_else(|| format!("the plug-in `{plugin}` is not running"))?;
    if !loaded.plugin.granted(craft_plugin_host::Permission::DocumentRead) {
        return Err("a frame needs the plug-in's \"document.read\" permission; add it to `permissions` in plugin.json".into());
    }
    crate::gate::frame_job(session, request)
}
