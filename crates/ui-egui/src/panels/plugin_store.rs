use std::path::PathBuf;

use craft_ext_manager::ui::{self, Theme};
use craft_ext_manager::{Action, Effect, Model, Runner, Scope, StoreBackend, Word};
use effectcraft_plugin::PluginState;
use egui::RichText;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::EffectcraftApp;
use crate::i18n::{tr, tr_args};
use crate::theme::Tokens;

#[derive(Deserialize, Clone)]
pub(crate) struct Listed {
    pub id: String,
    pub name: String,
    pub state: PluginState,
    pub error: Option<String>,
}

struct Manager {
    model: Model,
    runner: Runner,
}

impl Manager {
    fn start(session: &effectcraft_engine::Session, ctx: &egui::Context) -> Result<Manager, String> {
        let suite = effectcraft_plugin::suite_root(session).ok_or("plug-ins are running from a private store, so the shared plug-in store is not available")?;
        let backend = StoreBackend::open(suite, vec![effectcraft_plugin::app()])?;
        let scope = Scope::App { id: effectcraft_plugin::APP_ID.to_string(), version: effectcraft_plugin::APP_VERSION.to_string() };
        let wake = {
            let ctx = ctx.clone();
            move || ctx.request_repaint()
        };
        Ok(Manager { model: Model::new(scope), runner: Runner::start(Box::new(backend), wake)? })
    }
}

#[derive(Default)]
pub(crate) struct PluginStore {
    open: bool,
    manager: Option<Result<Manager, String>>,
    queued: Vec<Action>,
}

impl PluginStore {
    pub(crate) fn open_manager(&mut self) {
        self.open = true;
    }

    pub(crate) fn find(&mut self, id: &str) {
        self.open = true;
        self.queued.push(Action::Find(id.to_string()));
    }

    pub(crate) fn install_file(&mut self, path: PathBuf) {
        self.open = true;
        self.queued.push(Action::InstallFile(path));
    }
}

impl EffectcraftApp {
    pub fn open_plugin_packages(&mut self, paths: &[String]) {
        paths.iter().for_each(|path| self.plugin_store.install_file(PathBuf::from(path)));
    }
}

pub(crate) fn install_packages(app: &mut EffectcraftApp, paths: &[String]) {
    app.open_plugin_packages(paths);
}

pub(crate) fn listed(app: &mut EffectcraftApp) -> Vec<Listed> {
    const LIST_AGE: std::time::Duration = std::time::Duration::from_secs(1);
    if let Some((read, listed)) = &app.plugin_ui.listed
        && read.elapsed() < LIST_AGE
    {
        return listed.clone();
    }
    let listed: Vec<Listed> = app.session.execute("plugin.list", json!({})).ok().and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default();
    app.plugin_ui.listed = Some((std::time::Instant::now(), listed.clone()));
    listed
}

fn theme(t: &Tokens) -> Theme {
    Theme {
        text: t.text,
        muted: t.text_dim,
        accent: t.accent,
        warn: t.warning,
        error: t.danger,
        official: t.accent,
        verified: t.cache_green,
        community: t.text_dim,
        local: t.text_faint,
    }
}

fn words(word: Word) -> String {
    tr(word.english()).to_string()
}

pub fn show(app: &mut EffectcraftApp, ctx: &egui::Context) {
    if !app.plugin_store.open {
        return;
    }
    let mut manager = match app.plugin_store.manager.take() {
        Some(manager) => manager,
        None => {
            app.plugin_store.queued.insert(0, Action::Refresh);
            Manager::start(&app.session, ctx)
        }
    };
    let queued = std::mem::take(&mut app.plugin_store.queued);
    let mut effects: Vec<Effect> = Vec::new();
    if let Ok(manager) = &mut manager {
        effects.extend(queued.into_iter().flat_map(|action| manager.model.apply(action)));
        effects.extend(manager.runner.advance(&mut manager.model));
    }
    let t = app.tokens;
    let mut open = true;
    let mut commands: Vec<(&'static str, Value)> = Vec::new();
    egui::Window::new(tr("Plugins"))
        .id(egui::Id::unique("plugin-store"))
        .order(egui::Order::Middle)
        .collapsible(false)
        .open(&mut open)
        .default_size([760.0, 560.0])
        .frame(egui::Frame::window(&ctx.global_style()).fill(t.panel_bg))
        .show(ctx, |ui| match &mut manager {
            Ok(manager) => {
                tasks(app, ui, &mut commands);
                not_started(app, ui, &mut commands);
                effects.extend(ui::show(&mut manager.model, ui, &theme(&t), &words, &mut |id, response, label| app.auto.add_response(id, response, label)));
            }
            Err(error) => {
                ui.label(RichText::new(error.as_str()).color(t.danger));
            }
        });
    app.plugin_store.open &= open;
    let effects = match &manager {
        Ok(manager) => manager.runner.run(effects),
        Err(_) => effects,
    };
    app.plugin_store.manager = Some(manager);
    commands.into_iter().for_each(|(id, params)| invoke(app, ctx, id, params));
    effects.into_iter().for_each(|effect| carry_out(app, ctx, effect));
}

fn invoke(app: &mut EffectcraftApp, ctx: &egui::Context, id: &str, params: Value) {
    app.plugin_ui.listed = None;
    if let Err(error) = crate::menus::invoke(app, ctx, id, params) {
        app.session.toast(error);
    }
}

fn carry_out(app: &mut EffectcraftApp, ctx: &egui::Context, effect: Effect) {
    match effect {
        Effect::Work(_) => {}
        Effect::OpenSettings { plugin, panel } => invoke(app, ctx, "window.pluginPanel", json!({"plugin": plugin, "panel": panel, "floating": true})),
        Effect::RestartPlugin(plugin) => invoke(app, ctx, "plugin.restart", json!({"id": plugin})),
        Effect::PickFile => invoke(app, ctx, "plugin.installFromFile", json!({})),
        Effect::Notice(text) => app.session.toast(text),
    }
}

fn tasks(app: &mut EffectcraftApp, ui: &mut egui::Ui, commands: &mut Vec<(&'static str, Value)>) {
    let running = effectcraft_plugin::plugins(&app.session).map(|plugins| plugins.tasks()).unwrap_or_default();
    if running.is_empty() {
        return;
    }
    let t = app.tokens;
    ui.label(RichText::new(tr("Tasks")).font(Tokens::semibold(14.0)).color(t.text));
    for effectcraft_plugin::PluginTask { plugin, state: task } in &running {
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("{plugin} · {}", task.task)).color(t.text));
            match task.status {
                effectcraft_plugin::TaskStatus::Running => {
                    let bar = egui::ProgressBar::new(task.progress as f32).desired_width(180.0).text(task.message.as_str()).show_percentage();
                    let response = ui.add(bar);
                    app.auto.add_response(&format!("plugins.{}.task.{}.progress", plugin, task.id), &response, "Task progress");
                    let cancel = ui.button(tr("Cancel"));
                    app.auto.add_response(&format!("plugins.{}.task.{}.cancel", plugin, task.id), &cancel, "Cancel");
                    if cancel.clicked() {
                        commands.push(("plugin.cancelTask", json!({"plugin": plugin, "id": task.id})));
                    }
                }
                effectcraft_plugin::TaskStatus::Done => {
                    ui.label(RichText::new(tr("Finished")).color(t.text_dim));
                }
                effectcraft_plugin::TaskStatus::Cancelled => {
                    ui.label(RichText::new(tr("Cancelled")).color(t.text_dim));
                }
                effectcraft_plugin::TaskStatus::Failed => {
                    ui.label(RichText::new(tr_args("Failed: {}", &[&task.error.clone().unwrap_or_default()])).color(t.danger));
                }
            }
        });
    }
    ui.separator();
}

fn not_started(app: &mut EffectcraftApp, ui: &mut egui::Ui, commands: &mut Vec<(&'static str, Value)>) {
    let failed: Vec<Listed> = listed(app).into_iter().filter(|plugin| matches!(plugin.state, PluginState::Failed | PluginState::Unavailable)).collect();
    if failed.is_empty() {
        return;
    }
    let t = app.tokens;
    for plugin in &failed {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(tr_args("{} did not start: {}", &[&plugin.name, &plugin.error.as_deref().unwrap_or_default()])).color(t.danger));
            if plugin.state == PluginState::Failed {
                let restart = ui.button(tr(Word::FixRestart.english()));
                app.auto.add_response(&format!("plugins.{}.restart", plugin.id), &restart, "Restart");
                if restart.clicked() {
                    commands.push(("plugin.restart", json!({"id": plugin.id})));
                }
            }
        });
    }
    ui.separator();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_opens_the_manager_on_discover_searching_that_plugin() {
        let mut app = EffectcraftApp::new(effectcraft_host::session());
        crate::menus::invoke(&mut app, &egui::Context::default(), "plugin.find", json!({"id": "acme.glow"})).unwrap();
        assert!(app.plugin_store.open);
        assert_eq!(app.plugin_store.queued, vec![Action::Find("acme.glow".into())]);
    }

    #[test]
    fn installing_from_a_picked_file_hands_it_to_the_manager() {
        let mut app = EffectcraftApp::new(effectcraft_host::session());
        crate::menus::invoke(&mut app, &egui::Context::default(), "plugin.installFromFile", json!({"path": "/tmp/glow.craftplugin"})).unwrap();
        assert_eq!(app.plugin_store.queued, vec![Action::InstallFile(PathBuf::from("/tmp/glow.craftplugin"))]);
    }
}
