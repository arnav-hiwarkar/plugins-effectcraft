use craft_plugin::{HookKind, HookReply};
use craft_plugin_adapter::Guarded;

use crate::Session;

/// When the app tells or asks its plugins about a project or the files it writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PluginHook {
    BeforeSave,
    BeforeExport,
    AfterOpen,
    BeforeClose,
    AfterRender,
}

/// A plugin's reason not to go ahead with a save or an export.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginVeto {
    pub plugin: String,
    pub reason: String,
}

impl std::fmt::Display for PluginVeto {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.plugin, self.reason)
    }
}

/// A preset a running plugin brings for an effect, its own or another's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginPreset {
    pub plugin: String,
    pub effect: String,
    pub name: String,
}

/// The app's plugins, as the session reaches them (set by the host that loads plugins).
pub trait PluginSide: Send + Sync {
    /// Runs the `plugin.*` command `id`.
    fn command(&self, session: &mut Session, id: &str, params: &serde_json::Value) -> crate::Result<serde_json::Value>;

    /// Asks every running plugin that declared `hook` about `path` (the project, or the file about to be written) and,
    /// after a render, the `files` it wrote, from the session, which the plugins may read, and returns their vetoes.
    fn hook(&self, session: &Session, hook: PluginHook, path: &str, files: &[String]) -> Vec<PluginVeto>;

    /// The running plugin `id` as a project saves it: its version, the digest of its build and its name.
    fn installed(&self, id: &str) -> Option<effectcraft_project::PluginUse>;

    /// The presets the running plugins bring in their bundles, for the catalogue of what the app can run.
    fn presets(&self) -> Vec<PluginPreset> {
        Vec::new()
    }

    /// This value as itself, for the host that set it to find its own type again.
    fn into_any(self: std::sync::Arc<Self>) -> std::sync::Arc<dyn std::any::Any + Send + Sync>;
}

#[cfg(test)]
pub(crate) struct Asks(pub(crate) fn(&Session, PluginHook, &str, &[String]) -> Vec<PluginVeto>);

#[cfg(test)]
impl Asks {
    pub(crate) fn side(ask: fn(&Session, PluginHook, &str, &[String]) -> Vec<PluginVeto>) -> Option<std::sync::Arc<dyn PluginSide>> {
        Some(std::sync::Arc::new(Asks(ask)))
    }
}

#[cfg(test)]
impl PluginSide for Asks {
    fn command(&self, _: &mut Session, id: &str, _: &serde_json::Value) -> crate::Result<serde_json::Value> {
        Err(crate::EngineError::UnknownCommand(id.to_string()))
    }

    fn hook(&self, session: &Session, hook: PluginHook, path: &str, files: &[String]) -> Vec<PluginVeto> {
        (self.0)(session, hook, path, files)
    }

    fn installed(&self, _: &str) -> Option<effectcraft_project::PluginUse> {
        None
    }

    fn into_any(self: std::sync::Arc<Self>) -> std::sync::Arc<dyn std::any::Any + Send + Sync> {
        self
    }
}

impl Session {
    /// The one writer of a file the plugins are asked about first: an export a plugin vetoes writes nothing, and a
    /// save goes ahead and answers the objections, one to a line.
    pub(crate) fn guarded(&self) -> Guarded<impl FnMut(HookKind, &str) -> HookReply + '_, impl FnMut(&str, &[u8]) -> Result<(), String> + '_> {
        let ask = move |kind: HookKind, path: &str| {
            let hook = match kind {
                HookKind::BeforeSave => PluginHook::BeforeSave,
                HookKind::BeforeExport => PluginHook::BeforeExport,
                HookKind::AfterOpen => PluginHook::AfterOpen,
                HookKind::BeforeClose => PluginHook::BeforeClose,
                HookKind::AfterRender => PluginHook::AfterRender,
            };
            let vetoes: Vec<String> = self.plugin_vetoes(hook, [path]).iter().map(ToString::to_string).collect();
            if vetoes.is_empty() { HookReply::Continue } else { HookReply::Veto { reason: vetoes.join("\n") } }
        };
        let write = move |path: &str, bytes: &[u8]| self.services.write_file(path, bytes).map_err(|e| format!("cannot write {path}: {e}"));
        Guarded::new(ask, write)
    }

    /// Asks the plugins before a save to `path`. A save always goes ahead; each veto shows as a notice.
    pub(crate) fn plugins_before_save(&mut self, path: &str) {
        for veto in self.plugin_vetoes(PluginHook::BeforeSave, [path]) {
            self.toast(veto.to_string());
        }
    }

    /// Asks the plugins before an export writes `paths`. The first veto cancels the export.
    pub(crate) fn plugins_before_export<'a>(&self, paths: impl IntoIterator<Item = &'a str>) -> Result<(), String> {
        match self.plugin_vetoes(PluginHook::BeforeExport, paths).into_iter().next() {
            Some(veto) => Err(format!("Not rendered: {veto}")),
            None => Ok(()),
        }
    }

    fn plugin_vetoes<'a>(&self, hook: PluginHook, paths: impl IntoIterator<Item = &'a str>) -> Vec<PluginVeto> {
        let Some(plugins) = &self.plugins else { return Vec::new() };
        let mut asked = std::collections::BTreeSet::new();
        paths.into_iter().filter(|path| asked.insert(*path)).flat_map(|path| plugins.hook(self, hook, path, &[])).collect()
    }

    /// Tells the plugins a project opened; an objection shows as a notice.
    pub(crate) fn plugins_after_open(&mut self) {
        self.tell_plugins(PluginHook::AfterOpen, &[]);
    }

    /// Tells the plugins the open project is about to close; an objection shows as a notice.
    pub(crate) fn plugins_before_close(&mut self) {
        if self.path.is_some() {
            self.tell_plugins(PluginHook::BeforeClose, &[]);
        }
    }

    /// Tells the plugins a render wrote `files`; an objection shows as a notice.
    pub(crate) fn plugins_after_render(&mut self, files: &[String]) {
        if !files.is_empty() {
            self.tell_plugins(PluginHook::AfterRender, files);
        }
    }

    fn tell_plugins(&mut self, hook: PluginHook, files: &[String]) {
        let Some(plugins) = self.plugins.clone() else { return };
        let path = self.path.clone().unwrap_or_default();
        for veto in plugins.hook(self, hook, &path, files) {
            self.toast(veto.to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn refuse_gif(_: &Session, hook: PluginHook, path: &str, _files: &[String]) -> Vec<PluginVeto> {
        let veto = |reason: &str| vec![PluginVeto { plugin: "Alpha Guard".into(), reason: reason.into() }];
        match hook {
            PluginHook::BeforeSave => veto("the project keeps a temporary matte"),
            PluginHook::BeforeExport if path.ends_with(".gif") => veto("GIF drops the alpha this look needs"),
            _ => Vec::new(),
        }
    }

    #[test]
    fn a_save_veto_is_shown_and_the_save_goes_ahead() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.ecproj").to_string_lossy().into_owned();
        let mut s = Session { plugins: Asks::side(refuse_gif), ..Session::default() };
        s.execute_checked("file.saveAs", json!({"path": path})).unwrap();
        assert!(std::path::Path::new(&path).is_file());
        let toasts: Vec<String> = s
            .drain_events()
            .into_iter()
            .filter_map(|event| match event {
                crate::Event::Toast { message, .. } => Some(message),
                _ => None,
            })
            .collect();
        assert!(toasts.iter().any(|toast| toast == "Alpha Guard: the project keeps a temporary matte"), "{toasts:?}");
    }

    fn refuse_exports(_: &Session, hook: PluginHook, _path: &str, _files: &[String]) -> Vec<PluginVeto> {
        match hook {
            PluginHook::BeforeExport => vec![PluginVeto { plugin: "Watermark Guard".into(), reason: "no watermark yet".into() }],
            _ => Vec::new(),
        }
    }

    #[test]
    fn a_frame_export_veto_writes_no_file() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = Session { plugins: Asks::side(refuse_exports), ..Session::default() };
        s.execute("comp.new", json!({"name": "Spot", "width": 16, "height": 16, "frameRate": 24, "duration": 1})).unwrap();
        for (command, file) in [("comp.saveFrameAs", "f.png"), ("comp.saveFrameAsPsd", "f.psd"), ("comp.saveFrameAsExr", "f.exr")] {
            let path = dir.path().join(file);
            let error = s.execute(command, json!({"path": path.to_string_lossy()})).unwrap_err().to_string();
            assert!(error.contains("Watermark Guard: no watermark yet"), "{command}: {error}");
            assert!(!path.exists(), "{command} wrote the file");
        }
    }

    #[test]
    fn a_timeline_movie_veto_runs_before_the_background_export_starts() {
        fn refuse_movie(_: &Session, hook: PluginHook, path: &str, _files: &[String]) -> Vec<PluginVeto> {
            if hook == PluginHook::BeforeExport && path.ends_with(".mov") {
                vec![PluginVeto { plugin: "Movie Guard".into(), reason: path.into() }]
            } else {
                vec![]
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let timeline = dir.path().join("Edit.otio");
        let mut s = Session { plugins: Asks::side(refuse_movie), ..Session::default() };
        s.execute("comp.new", json!({"name": "Spot", "width": 16, "height": 16, "frameRate": 24, "duration": 1})).unwrap();
        let layer = s.execute("layer.newSolid", json!({"name": "Blue", "color": "#0000ff"})).unwrap()["layer"].as_u64().unwrap();
        let movie = dir.path().join(format!("Edit_Spot_Blue_{layer}.mov"));
        let error = s.execute("file.exportTimeline", json!({"path": timeline, "prerender": "all", "background": true})).unwrap_err().to_string();
        assert_eq!(error, format!("Not rendered: Movie Guard: {}", movie.display()));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn an_export_hook_reads_the_project_it_is_asked_about() {
        fn refuse_unmarked(s: &Session, hook: PluginHook, _path: &str, _files: &[String]) -> Vec<PluginVeto> {
            let marked = s.active_comp().is_some_and(|comp| comp.layers.iter().any(|layer| layer.name == "Watermark"));
            if hook == PluginHook::BeforeExport && !marked {
                vec![PluginVeto { plugin: "Watermark Guard".into(), reason: "no watermark".into() }]
            } else {
                vec![]
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let mut s = Session { plugins: Asks::side(refuse_unmarked), ..Session::default() };
        s.execute("comp.new", json!({"name": "Spot", "width": 16, "height": 16, "frameRate": 24, "duration": 1})).unwrap();
        let path = dir.path().join("f.png");
        assert!(s.execute("comp.saveFrameAs", json!({"path": path.to_string_lossy()})).is_err());
        s.execute("layer.newSolid", json!({"name": "Watermark", "color": "#ffffff"})).unwrap();
        s.execute("comp.saveFrameAs", json!({"path": path.to_string_lossy()})).unwrap();
        assert!(path.is_file());
    }

    #[test]
    fn an_export_veto_names_the_plugin_and_its_reason() {
        let s = Session { plugins: Asks::side(refuse_gif), ..Session::default() };
        assert_eq!(s.plugins_before_export(["/out/a.mov", "/out/b.gif"]), Err("Not rendered: Alpha Guard: GIF drops the alpha this look needs".into()));
        assert_eq!(s.plugins_before_export(["/out/a.mov"]), Ok(()));
        assert_eq!(Session::default().plugins_before_export(["/out/b.gif"]), Ok(()));
    }
}
