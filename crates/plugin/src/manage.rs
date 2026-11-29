use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use craft_ext_core::catalogue::Revocation;
use craft_ext_core::version::Version;
use craft_ext_store::location;
use craft_plugin::{Read, Trigger};
use craft_plugin_adapter::AccessTable;
use craft_plugin_host::PluginImage;
use craft_plugin_host::forward::AppQueue;
use craft_plugin_host::lifecycle::{AppAdapter, AppId, Changed, Lifecycle, Options, POLL_INTERVAL, StoreAt};
use craft_plugin_host::ui::PanelPlace;
use craft_plugin_host::{App, Bundle, Offer, RasterRegistry, TaskState};
use effectcraft_engine::docs::SchemaCache;
use effectcraft_engine::effects::Effects;
use effectcraft_engine::effects::dynamic::Registered;
use effectcraft_engine::plugin_hooks::{PluginHook, PluginPreset, PluginSide, PluginVeto};
use effectcraft_engine::project::PluginUse;
use effectcraft_engine::{EngineError, PluginContext, PluginItem, Session};
use serde::Serialize;
use serde_json::{Value, json};

use crate::data_only;
use crate::effects;
use crate::forms::Forms;
use crate::gate::{FilePicker, SessionHost};
use crate::panels::Clipboard;

pub use craft_plugin_host::lifecycle::{Loaded, PluginInfo, PluginState};

pub const APP_ID: &str = "effectcraft";
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
const APP_NAME: &str = "EffectCraft";

pub fn app() -> App {
    App::new(APP_ID, APP_NAME, APP_VERSION)
}

fn cached_revocations(suite: &Path) -> Vec<Revocation> {
    craft_ext_market::cached_revocations(suite).unwrap_or_else(|error| {
        log::warn!("the cached plug-in catalogue could not be read, so its revocations are not applied: {error}");
        Vec::new()
    })
}

pub(crate) struct Ec {
    access: Result<AccessTable, String>,
    clipboard: OnceLock<Box<dyn Clipboard>>,
    file_picker: OnceLock<FilePicker>,
    locale: Mutex<Option<String>>,
    forms: Arc<Forms>,
    effects: Arc<Effects>,
    presets: Mutex<Vec<PluginPreset>>,
}

impl Ec {
    pub(crate) fn new() -> Ec {
        let access = AccessTable::from_tsv(include_str!("gate/census.tsv")).map_err(|error| format!("the plug-in command table is broken: {error}"));
        if let Err(error) = &access {
            log::error!("{error}");
        }
        Ec {
            access,
            clipboard: OnceLock::new(),
            file_picker: OnceLock::new(),
            locale: Mutex::new(None),
            forms: Arc::default(),
            effects: Arc::default(),
            presets: Mutex::default(),
        }
    }

    pub(crate) fn access(&self) -> Result<&AccessTable, String> {
        self.access.as_ref().map_err(String::clone)
    }
}

impl Offer for Ec {
    fn offers(&self, read: &Read) -> bool {
        effects::Engine.offers(read)
    }
}

impl RasterRegistry for Ec {
    fn supports(&self, _kind: &craft_plugin_host::ParamKind) -> bool {
        true
    }

    fn register(&self, loaded: &Arc<Loaded>) {
        effects::register(&self.effects, loaded);
    }

    fn unregister(&self, plugin: &str) {
        self.effects.unregister(plugin);
    }
}

impl AppAdapter for Ec {
    fn app(&self) -> AppId {
        let part = |text: &str| text.parse().unwrap_or_default();
        let version = Version::new(part(env!("CARGO_PKG_VERSION_MAJOR")), part(env!("CARGO_PKG_VERSION_MINOR")), part(env!("CARGO_PKG_VERSION_PATCH")));
        AppId { id: APP_ID, name: APP_NAME, version }
    }

    fn raster(&self) -> Option<&dyn RasterRegistry> {
        Some(self)
    }

    fn time_reads(&self) -> Option<&dyn Offer> {
        Some(self)
    }

    fn scene(&self) -> Option<&dyn Offer> {
        Some(self)
    }

    fn doc(&self) -> Option<&dyn Offer> {
        Some(self)
    }

    fn check_data(&self, bundle: &Bundle) -> Result<(), String> {
        data_only::check(bundle, &self.effects).map(|_| ())
    }

    fn register_data(&self, bundle: &Bundle) -> Result<(), String> {
        let manifest = &bundle.manifest;
        data_only::register(&self.effects, &manifest.id, data_only::check(bundle, &self.effects)?);
        let brought = manifest.contributes.presets.iter();
        let brought = brought.map(|preset| PluginPreset { plugin: manifest.id.clone(), effect: preset.effect.clone(), name: preset.name.clone() });
        let mut presets = self.presets.lock().unwrap_or_else(PoisonError::into_inner);
        presets.retain(|preset| preset.plugin != manifest.id);
        presets.extend(brought);
        Ok(())
    }

    fn unregister_data(&self, plugin: &str) {
        data_only::unregister(&self.effects, plugin);
        self.presets.lock().unwrap_or_else(PoisonError::into_inner).retain(|preset| preset.plugin != plugin);
    }
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct PluginTask {
    pub plugin: String,
    #[serde(flatten)]
    pub state: TaskState,
}

pub struct Plugins {
    lifecycle: Lifecycle<Ec>,
    queue: Arc<AppQueue<Session>>,
    schemas: SchemaCache,
    loaded_since_listed: std::sync::atomic::AtomicBool,
}

impl Plugins {
    pub(crate) fn access(&self) -> Result<&AccessTable, String> {
        self.lifecycle.app().access()
    }

    pub fn adapter(&self) -> &dyn AppAdapter {
        self.lifecycle.app()
    }

    pub(crate) fn clipboard(&self) -> Result<&dyn Clipboard, String> {
        self.lifecycle.app().clipboard.get().map(|clipboard| clipboard.as_ref()).ok_or_else(|| "this app has no clipboard".into())
    }

    pub(crate) fn file_picker(&self) -> Option<&FilePicker> {
        self.lifecycle.app().file_picker.get()
    }

    pub(crate) fn forms(&self) -> &Arc<Forms> {
        &self.lifecycle.app().forms
    }

    pub(crate) fn effects(&self) -> &Arc<Effects> {
        &self.lifecycle.app().effects
    }

    pub(crate) fn schemas(&self) -> &SchemaCache {
        &self.schemas
    }

    pub(crate) fn changes_locale(&self, locale: &str) -> bool {
        let mut applied = self.lifecycle.app().locale.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let changed = applied.as_deref().is_some_and(|current| current != locale);
        if applied.as_deref() != Some(locale) {
            *applied = Some(locale.to_string());
        }
        changed
    }

    pub(crate) fn running(&self) -> Vec<Arc<Loaded>> {
        self.lifecycle.running()
    }

    pub(crate) fn running_plugin(&self, plugin: &str) -> Result<Arc<Loaded>, String> {
        self.get(plugin).ok_or_else(|| format!("plugin `{plugin}` is not running"))
    }

    pub(crate) fn effect_owner(&self, effect_id: &str) -> Result<(String, Arc<Loaded>, String), String> {
        let (loaded, local) = self.lifecycle.effect_owner(effect_id)?;
        Ok((loaded.bundle.manifest.id.clone(), loaded, local))
    }

    pub(crate) fn queue(&self) -> &Arc<AppQueue<Session>> {
        &self.queue
    }

    /// The table a form or other answer the window gives later is ticketed in.
    pub fn tickets(&self) -> &craft_plugin_host::Tickets {
        self.lifecycle.tickets()
    }

    pub fn open(root: &Path, safe_mode: bool, effects: Arc<Effects>) -> Plugins {
        Self::at(StoreAt::Private(root.to_path_buf()), safe_mode, SchemaCache::default(), effects)
    }

    fn at(store: StoreAt, safe_mode: bool, schemas: SchemaCache, effects: Arc<Effects>) -> Plugins {
        let lifecycle =
            Lifecycle::open(Ec { effects, ..Ec::new() }, Options { store, safe_mode, revocations: cached_revocations, poll_interval: POLL_INTERVAL });
        Plugins { lifecycle, queue: AppQueue::new(), schemas, loaded_since_listed: Default::default() }
    }

    pub fn store_generation(&self) -> u64 {
        self.lifecycle.generation()
    }

    pub fn poll_store(&self, session: &mut Session) {
        let before = self.effects().snapshot();
        let loaded = self.loaded_since_listed.swap(false, std::sync::atomic::Ordering::AcqRel);
        if self.lifecycle.poll() != Changed::default() || loaded {
            self.refresh_session(session, &before);
        }
    }

    fn refresh_session(&self, session: &mut Session, effects_before: &[Arc<Registered>]) {
        session.set_plugin_items(self.items());
        let changed = self.effects().changed_since(effects_before);
        if !changed.is_empty() {
            let upgraded = session.upgrade_plugin_effects(&changed);
            upgraded.lost.iter().for_each(|lost| log::warn!("{lost} lost its animation when its plug-in started"));
            upgraded.kept.into_iter().for_each(|kept| session.toast(kept));
        }
    }

    pub fn end_run(&self) {
        self.lifecycle.end_run();
    }

    pub fn list(&self) -> Result<Vec<PluginInfo>, String> {
        self.lifecycle.list()
    }

    pub fn get(&self, id: &str) -> Option<Arc<Loaded>> {
        self.lifecycle.get(id)
    }

    pub fn tasks(&self) -> Vec<PluginTask> {
        let of = |loaded: &Arc<Loaded>| {
            let plugin = loaded.bundle.manifest.id.clone();
            loaded.plugin.tasks().into_iter().map(move |state| PluginTask { plugin: plugin.clone(), state })
        };
        self.lifecycle.running().iter().flat_map(of).collect()
    }

    pub fn render_error(&self, effect_id: &str) -> Option<String> {
        let (loaded, local) = self.lifecycle.effect_owner(effect_id).ok()?;
        loaded.render_error(&local)
    }

    pub fn designer(&self, effect_id: &str) -> Option<PluginItem> {
        let (loaded, local) = self.lifecycle.effect_owner(effect_id).ok()?;
        let found = loaded.plugin.contributions();
        let panel = found.effects.iter().find(|e| e.id == local)?.designer.as_ref()?;
        let title = &found.panels.iter().find(|p| &p.id == panel)?.title;
        Some(PluginItem {
            plugin: loaded.bundle.manifest.id.clone(),
            plugin_name: loaded.bundle.manifest.name.clone(),
            id: panel.clone(),
            title: title.clone(),
            panel: true,
            ..Default::default()
        })
    }

    pub fn install(&self, source: &Path) -> Result<PluginInfo, String> {
        self.lifecycle.install(source).map(|(info, _)| info)
    }

    pub fn approve(&self, id: &str, digest: &str, installation: &str) -> Result<PluginInfo, String> {
        self.lifecycle.approve(id, digest, installation).map(|(info, _)| info)
    }

    pub fn set_sandboxed(&self, id: &str, sandboxed: bool) -> Result<PluginInfo, String> {
        self.lifecycle.set_sandboxed(id, sandboxed).map(|(info, _)| info)
    }

    pub fn disable(&self, id: &str) -> Result<(), String> {
        self.lifecycle.disable(id).map(|_| ())
    }

    pub fn uninstall(&self, id: &str) -> Result<(), String> {
        self.lifecycle.uninstall(id).map(|_| ())
    }

    /// Loads the plug-in in `dir` for this run. The session lists what it adds at its next [`pump`].
    pub fn load_for_session(&self, dir: &Path) -> Result<PluginInfo, String> {
        let (info, _) = self.lifecycle.load_for_session(dir)?;
        self.loaded_since_listed.store(true, std::sync::atomic::Ordering::Release);
        Ok(info)
    }

    pub fn reload(&self) {
        self.lifecycle.reload();
    }

    pub(crate) fn items(&self) -> Vec<PluginItem> {
        let mut items = Vec::new();
        for loaded in self.lifecycle.running() {
            let found = loaded.plugin.contributions();
            let item = |local: &str, title: &str| PluginItem {
                plugin: loaded.bundle.manifest.id.clone(),
                plugin_name: loaded.bundle.manifest.name.clone(),
                id: local.to_string(),
                title: title.to_string(),
                ..Default::default()
            };
            let docked = found.panels.iter().filter(|p| !matches!(p.place, PanelPlace::Status | PanelPlace::Bar));
            items.extend(docked.map(|p| PluginItem { panel: true, multiple: p.multiple, ..item(&p.id, &p.title) }));
            items.extend(found.commands.iter().map(|c| {
                let (enabled, checked) = loaded.command_state(&c.id);
                PluginItem {
                    disabled: !enabled,
                    checked,
                    shortcut: c.shortcut.clone(),
                    menu: c.menu.clone(),
                    context: c
                        .context
                        .iter()
                        .filter_map(|context| match context {
                            craft_plugin_host::ui::Context::Layers => Some(PluginContext::Layers),
                            craft_plugin_host::ui::Context::Timeline => Some(PluginContext::Timeline),
                            craft_plugin_host::ui::Context::Viewer => Some(PluginContext::Viewer),
                            craft_plugin_host::ui::Context::Unknown => None,
                        })
                        .collect(),
                    toolbar: c.toolbar,
                    icon: c.icon.clone(),
                    ..item(&c.id, &c.title)
                }
            }));
        }
        items
    }
}

/// The plug-ins installed on `session` ([`install`], [`install_shared`]).
pub fn plugins(session: &Session) -> Option<Arc<Plugins>> {
    session.plugins.clone()?.into_any().downcast().ok()
}

fn installed(session: &Session) -> Result<Arc<Plugins>, String> {
    plugins(session).ok_or_else(|| "plugins are not available".into())
}

const PLUGINS_DIR: &str = "Plugins";
const DEVELOPMENT_PATH: &str = "EFFECTCRAFT_PLUGIN_PATH";
const SAFE_MODE_VARIABLE: &str = "EFFECTCRAFT_SAFE_MODE";

pub fn set_clipboard(session: &Session, clipboard: Box<dyn Clipboard>) {
    match plugins(session) {
        Some(plugins) => {
            let _ = plugins.lifecycle.app().clipboard.set(clipboard);
        }
        None => log::warn!("the clipboard was offered before plug-ins were installed, so plug-ins cannot use it"),
    }
}

pub fn set_file_picker(session: &Session, picker: FilePicker) {
    match plugins(session) {
        Some(plugins) => {
            let _ = plugins.lifecycle.app().file_picker.set(picker);
        }
        None => log::warn!("the file dialog was offered before plug-ins were installed, so plug-ins cannot open it"),
    }
}

pub fn end_run(session: &Session) {
    if let Some(plugins) = plugins(session) {
        plugins.end_run();
    }
}

fn resolve_suite_root(private: Option<&Path>, extensions_override: bool) -> Result<PathBuf, String> {
    match private.filter(|_| !extensions_override) {
        Some(root) => Ok(root.to_path_buf()),
        None => location::default_root().map_err(|error| error.to_string()),
    }
}

/// The suite folder the running plug-ins come from, when they come from a shared suite store
/// rather than a private test store.
pub fn suite_root(session: &Session) -> Option<PathBuf> {
    plugins(session)?.lifecycle.suite()
}

enum Store<'a> {
    Shared { legacy: Option<PathBuf>, private: Option<PathBuf> },
    Isolated(&'a Path),
}

fn store_at(store: Store) -> StoreAt {
    match store {
        Store::Isolated(root) => StoreAt::Private(root.to_path_buf()),
        Store::Shared { legacy, private } => match resolve_suite_root(private.as_deref(), std::env::var_os(location::OVERRIDE_VAR).is_some()) {
            Ok(root) => StoreAt::Suite { root, legacy },
            Err(error) => {
                log::warn!("the shared plug-in store could not be opened: {error}");
                StoreAt::Private(legacy.unwrap_or_else(|| std::env::temp_dir().join("effectcraft-plugins")))
            }
        },
    }
}

fn install_store(session: &mut Session, store: Store, safe_mode: bool) -> Arc<Plugins> {
    let safe_mode = safe_mode || std::env::var_os(SAFE_MODE_VARIABLE).is_some_and(|value| value == "1");
    let plugins = Arc::new(Plugins::at(store_at(store), safe_mode, session.schema.clone(), session.effects.clone()));
    let development = std::env::var_os(DEVELOPMENT_PATH).filter(|_| !safe_mode);
    for dir in development.iter().flat_map(std::env::split_paths) {
        if let Err(error) = plugins.load_for_session(&dir) {
            log::warn!("{DEVELOPMENT_PATH}: {}: {error}", dir.display());
        }
    }
    session.plugins = Some(plugins.clone());
    session.user_presets = Some(crate::presets::SuitePresets::open(&plugins.lifecycle.store_root(), plugins.clone()));
    session.set_plugin_items(plugins.items());
    plugins
}

/// Plugins from the suite store shared with the launcher and the other Craft apps, moving the old
/// `<config_dir>/Plugins` folder into it once. `private_suite` replaces the shared suite for a
/// private data folder (tests, agents, a Nightly profile), unless `CRAFT_EXT_DIR` names one.
/// In `safe_mode` no plug-in is started.
pub fn install_shared(session: &mut Session, config_dir: Option<&Path>, private_suite: Option<&Path>, safe_mode: bool) -> Arc<Plugins> {
    let legacy = config_dir.map(|dir| dir.join(PLUGINS_DIR));
    install_store(session, Store::Shared { legacy, private: private_suite.map(Path::to_path_buf) }, safe_mode)
}

/// Plugins from a private store under `config_dir` (or the temporary folder), for tests and
/// embedders that must not touch the shared one.
pub fn install(session: &mut Session, config_dir: Option<&Path>) -> Arc<Plugins> {
    let root = config_dir.map_or_else(|| std::env::temp_dir().join("effectcraft-plugins"), |dir| dir.join(PLUGINS_DIR));
    install_store(session, Store::Isolated(&root), false)
}

pub(crate) fn running(session: &Session, plugin: &str) -> Result<Arc<Loaded>, String> {
    installed(session)?.running_plugin(plugin)
}

pub(crate) fn effect_owner(session: &Session, effect_id: &str) -> Result<(String, Arc<Loaded>, String), String> {
    installed(session)?.effect_owner(effect_id)
}

pub(crate) fn running_plugins(session: &Session) -> Vec<Arc<Loaded>> {
    plugins(session).map(|plugins| plugins.running()).unwrap_or_default()
}

pub fn panel_spec(session: &Session, plugin: &str, panel: &str) -> Option<craft_plugin_host::ui::PanelSpec> {
    plugins(session)?.get(plugin)?.plugin.contributions().panels.iter().find(|spec| spec.id == panel).cloned()
}

pub fn panel_request(session: &Session, plugin: &str, panel: &str, instance: Option<&str>, close: bool) -> Result<craft_plugin_host::ui::PanelSpec, String> {
    let spec = panel_spec(session, plugin, panel).ok_or_else(|| format!("no running plug-in `{plugin}` has a panel `{panel}`"))?;
    if matches!(spec.place, PanelPlace::Status | PanelPlace::Bar) {
        return Err(format!(
            "panel `{panel}` is a status item or an option bar, which the app shows by itself while the plug-in runs or its tool is active; it cannot be opened or closed"
        ));
    }
    match (spec.multiple, instance) {
        (true, None) if close => Err(format!("say which `{panel}` to close: host::close_panel(\"{panel}\", Some(key))")),
        (false, Some(_)) => Err(format!("panel `{panel}` has one instance; declare it with Plugin::panel_each to open one per key")),
        _ => Ok(spec),
    }
}

pub fn placed_panels(session: &Session, place: PanelPlace) -> Vec<(String, craft_plugin_host::ui::PanelSpec)> {
    let at = |loaded: &Arc<Loaded>| {
        let panels = loaded.plugin.contributions().panels.iter().filter(|spec| spec.place == place);
        panels.map(|spec| (loaded.bundle.manifest.id.clone(), spec.clone())).collect::<Vec<_>>()
    };
    running_plugins(session).iter().flat_map(at).collect()
}

pub fn image(session: &Session, plugin: &str, key: &str) -> Option<Arc<PluginImage>> {
    plugins(session)?.get(plugin)?.plugin.image(key)
}

fn deadline(seconds: f64) -> Instant {
    Instant::now() + Duration::from_secs_f64(seconds.clamp(0.0, 86_400.0))
}

pub fn run_command(session: &mut Session, plugin: &str, command: &str) -> Result<(), String> {
    let invoke = crate::panels::invoke_of(session, Trigger::Automation, None, Value::Null);
    crate::panels::run_command(session, running(session, plugin)?, command, invoke, deadline(DEFAULT_WAIT)).map(drop)
}

pub fn pump(session: &mut Session) -> bool {
    let Some(plugins) = plugins(session) else { return false };
    plugins.poll_store(session);
    let mut running = false;
    for loaded in plugins.lifecycle.running() {
        loaded.plugin.pump(&mut SessionHost::new(session, &loaded));
        running |= loaded.plugin.running_tasks() > 0;
    }
    running
}

pub const DEFAULT_WAIT: f64 = 600.0;

pub fn wait_for_tasks(session: &mut Session, timeout: f64) -> bool {
    let until = deadline(timeout);
    while pump(session) {
        if Instant::now() > until {
            return false;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    true
}

pub fn start_task(session: &mut Session, plugin: &str, task: &str, args: Value) -> Result<u64, String> {
    let loaded = running(session, plugin)?;
    loaded.plugin.start(task, args, &SessionHost::new(session, &loaded)).map_err(|e| e.to_string())
}

pub fn cancel_task(session: &Session, plugin: &str, id: u64) -> Result<(), String> {
    match running(session, plugin)?.plugin.cancel(id) {
        true => Ok(()),
        false => Err(format!("plugin `{plugin}` has no task {id}")),
    }
}

fn session_command(session: &mut Session, plugins: &Plugins, id: &str, params: &Value) -> Result<Value, String> {
    let text = |key: &str| params.get(key).and_then(Value::as_str).ok_or_else(|| format!("`{id}` needs a `{key}` string"));
    match id {
        "plugin.press" => {
            let number = |key: &str| params.get(key).and_then(Value::as_u64).ok_or_else(|| format!("`plugin.press` needs a `{key}` number"));
            crate::panels::press_now(session, number("layer")?, number("prop")?, deadline(DEFAULT_WAIT)).map(|()| Value::Null)
        }
        "plugin.run" => {
            let until = deadline(params.get("timeout").and_then(Value::as_f64).unwrap_or(DEFAULT_WAIT));
            let invoke = match params.get("invoke") {
                Some(invoke) => serde_json::from_value(invoke.clone()).map_err(|error| format!("`plugin.run`: `invoke` is not an invocation: {error}"))?,
                None => crate::panels::invoke_of(session, Trigger::Automation, None, params.get("args").cloned().unwrap_or(Value::Null)),
            };
            crate::panels::run_command(session, plugins.running_plugin(text("plugin")?)?, text("command")?, invoke, until)
        }
        "plugin.startTask" => {
            let args = params.get("args").cloned().unwrap_or(Value::Null);
            start_task(session, text("plugin")?, text("task")?, args).map(|id| json!(id))
        }
        "plugin.cancelTask" => {
            let task = params.get("id").and_then(Value::as_u64).ok_or("`plugin.cancelTask` needs an `id` number")?;
            cancel_task(session, text("plugin")?, task).map(|()| Value::Null)
        }
        "plugin.tasks" => {
            let waited = params.get("wait").and_then(Value::as_bool) == Some(true);
            let finished = !waited || wait_for_tasks(session, params.get("timeout").and_then(Value::as_f64).unwrap_or(DEFAULT_WAIT));
            pump(session);
            match finished {
                true => Ok(json!(plugins.tasks())),
                false => Err("plug-in tasks were still running when the wait timed out".into()),
            }
        }
        _ => Err(format!("unknown plugin command `{id}`")),
    }
}

impl Drop for Plugins {
    fn drop(&mut self) {
        for loaded in self.lifecycle.running() {
            loaded.plugin.cancel_all();
            self.lifecycle.app().unregister(&loaded.bundle.manifest.id);
        }
    }
}

impl PluginSide for Plugins {
    fn command(&self, session: &mut Session, id: &str, params: &Value) -> effectcraft_engine::Result<Value> {
        let effects_before = self.effects().snapshot();
        let result = match self.lifecycle.store_command(id, params) {
            Some(answer) => answer.map(|(value, _)| value),
            None => session_command(session, self, id, params),
        };
        if id == "plugin.report"
            && let Ok(Value::Object(report)) = &result
            && let Some(url) = report.get("url").and_then(Value::as_str)
        {
            session.events.push(effectcraft_engine::Event::OpenUrl(url.to_string()));
        }
        self.refresh_session(session, &effects_before);
        result.map_err(EngineError::Other)
    }

    fn hook(&self, session: &Session, hook: PluginHook, path: &str, files: &[String]) -> Vec<PluginVeto> {
        crate::hooks::ask(self, session, hook, path, files)
    }

    fn installed(&self, id: &str) -> Option<PluginUse> {
        let loaded = self.lifecycle.get(id)?;
        let manifest = &loaded.bundle.manifest;
        let digest = loaded.bundle.folder_digest().or_else(|| loaded.bundle.digest().ok());
        Some(PluginUse { id: manifest.id.clone(), version: manifest.version.clone(), digest, name: Some(manifest.name.clone()) })
    }

    fn presets(&self) -> Vec<PluginPreset> {
        self.lifecycle.app().presets.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn into_any(self: Arc<Self>) -> Arc<dyn std::any::Any + Send + Sync> {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_private_suite_is_used_unless_the_extensions_folder_is_set() {
        let private = Path::new("/tmp/ec-config/Extensions");
        assert_eq!(resolve_suite_root(Some(private), false).as_deref(), Ok(private));
        assert_eq!(resolve_suite_root(Some(private), true), resolve_suite_root(None, false));
    }
}
