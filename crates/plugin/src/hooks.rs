use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use craft_plugin::{Form, PickFile};
use craft_plugin_adapter::AccessTable;
use craft_plugin_host::{Access, Answer, CoreCallHost, CoreHost, FrameRequest, HookKind, HookReply, Permission, Pixels, Place, TimeReadsHost};
use effectcraft_engine::Session;
use effectcraft_engine::plugin_hooks::{PluginHook, PluginVeto};
use serde_json::Value;

use crate::manage::running_plugins;

/// What a hook sees of the session about to write: it reads the project, renders frames and
/// runs commands that only read; it changes nothing.
pub(crate) struct ReadHost<'a> {
    session: &'a Session,
    access: &'a AccessTable,
    reader: Option<Session>,
}

impl<'a> ReadHost<'a> {
    pub(crate) fn new(session: &'a Session, access: &'a AccessTable) -> Self {
        ReadHost { session, access, reader: None }
    }

    fn reader(&mut self) -> &mut Session {
        let session = self.session;
        self.reader.get_or_insert_with(|| Session {
            project: session.project.clone(),
            state: session.state.clone(),
            path: session.path.clone(),
            prefs: session.prefs.clone(),
            services: session.services.clone(),
            footage: session.footage.clone(),
            expr: session.expr.clone(),
            accel: session.accel.clone(),
            layer_cache: session.layer_cache.clone(),
            ..Session::default()
        })
    }
}

impl CoreHost for ReadHost<'_> {
    fn access(&self, id: &str, params: &Value) -> Access {
        let mut needs = BTreeSet::new();
        match crate::gate::needed(self.access, id, params, &mut needs) {
            Ok(()) if needs.iter().all(|need| *need == Permission::DocumentRead) => Access::Needs(needs.into_iter().collect()),
            Ok(()) => Access::Refused(format!("`{id}` changes the project or files, and a hook may only read")),
            Err(why) => Access::Refused(why),
        }
    }

    fn command(&mut self, id: &str, params: Value) -> Answer<Value> {
        if let Access::Refused(why) = self.access(id, &params) {
            return Answer::Refused(why);
        }
        Answer::from(self.reader().execute_checked(id, params).map_err(|e| e.to_string()))
    }

    fn notify(&mut self, _message: &str) {}

    fn pick_file(&mut self, _request: &PickFile) -> Answer<Option<PathBuf>> {
        Answer::Refused("a hook cannot open a file dialog".into())
    }

    fn form(&mut self, _form: &Form) -> Answer<Option<BTreeMap<String, craft_plugin::Value>>> {
        Answer::Refused("a hook cannot open a form".into())
    }

    fn command_state(&mut self, _command: &str, _enabled: bool, _checked: Option<bool>) -> Result<(), String> {
        Err("a hook may only read".into())
    }

    fn panel(&mut self, _panel: &str, _instance: Option<&str>, _open: bool) -> Result<(), String> {
        Err("a hook cannot open or close panels".into())
    }

    fn project_closed(&self) -> Option<Arc<AtomicBool>> {
        Some(self.session.project_closed.clone())
    }

    fn cancel(&self) -> Option<Arc<AtomicBool>> {
        None
    }

    fn clipboard(&mut self) -> Result<String, String> {
        Err("a hook cannot use the clipboard".into())
    }

    fn set_clipboard(&mut self, _text: &str) -> Result<(), String> {
        Err("a hook cannot use the clipboard".into())
    }

    fn data(&mut self, plugin: &str, place: Place, key: &str) -> Result<Option<Vec<u8>>, String> {
        crate::gate::read_data(&self.session.project, plugin, place, key)
    }

    fn set_data(&mut self, _plugin: &str, _place: Place, _key: &str, _value: Option<Vec<u8>>) -> Result<(), String> {
        Err("a hook may only read".into())
    }

    fn revision(&self) -> u64 {
        self.session.revision
    }
}

impl TimeReadsHost for ReadHost<'_> {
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
        crate::gate::frame_job(self.session, request).map(|render| render())
    }

    fn audio(&mut self, _request: &craft_plugin::AudioRequest) -> Result<craft_plugin_host::Samples, String> {
        Err("a hook reads no audio".into())
    }
}

impl CoreCallHost for ReadHost<'_> {
    fn doc(&mut self) -> Option<&mut dyn craft_plugin_host::DocHost> {
        None
    }

    fn time(&mut self) -> Option<&mut dyn TimeReadsHost> {
        Some(self)
    }
}

pub(crate) fn ask(session: &Session, hook: PluginHook, path: &str, files: &[String]) -> Vec<PluginVeto> {
    let kind = match hook {
        PluginHook::BeforeSave => HookKind::BeforeSave,
        PluginHook::BeforeExport => HookKind::BeforeExport,
        PluginHook::AfterOpen => HookKind::AfterOpen,
        PluginHook::BeforeClose => HookKind::BeforeClose,
        PluginHook::AfterRender => HookKind::AfterRender,
    };
    let access = match crate::manage::access() {
        Ok(access) => access,
        Err(error) => {
            log::warn!("no plug-in was asked about {path}: {error}");
            return Vec::new();
        }
    };
    running_plugins()
        .iter()
        .filter_map(|loaded| match loaded.plugin.hook_files(&mut ReadHost::new(session, access), kind, path, files) {
            Ok(HookReply::Continue) => None,
            Ok(HookReply::Veto { reason }) => Some(PluginVeto { plugin: loaded.bundle.manifest.name.clone(), reason }),
            Err(error) => {
                log::warn!("plugin `{}` failed its {kind:?} hook for {path}: {error}", loaded.bundle.manifest.id);
                None
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use craft_plugin_host::{Access, Answer, CoreHost};
    use effectcraft_engine::Session;
    use serde_json::json;

    use super::ReadHost;

    #[test]
    fn a_hook_reads_the_project_and_cannot_change_it() {
        let mut s = Session::default();
        s.execute("comp.new", json!({"name": "Spot", "width": 16, "height": 16, "frameRate": 24, "duration": 1})).unwrap();
        s.execute("layer.newSolid", json!({"name": "Watermark", "color": "#ffffff"})).unwrap();
        let revision = s.revision;
        let ec = crate::manage::Ec::new();
        let mut host = ReadHost::new(&s, ec.access().unwrap());
        let Answer::Now(layers) = host.command("layer.tree", json!({})) else { panic!("an answer now") };
        assert!(layers.to_string().contains("Watermark"), "{layers}");
        assert!(matches!(host.access("layer.newSolid", &json!({})), Access::Refused(_)));
        assert!(matches!(host.command("layer.newSolid", json!({"name": "Sneaky"})), Answer::Refused(_)));
        drop(host);
        assert_eq!(s.revision, revision);
        assert_eq!(s.active_comp().unwrap().layers.len(), 1);
    }
}
