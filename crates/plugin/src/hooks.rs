use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use craft_plugin_host::{Access, FrameRequest, HookKind, HookReply, Host, Permission, Pixels, Place};
use effectcraft_engine::Session;
use effectcraft_engine::plugin_hooks::{PluginHook, PluginVeto};
use serde_json::Value;

use crate::manage::running_plugins;

/// What a hook sees of the session about to write: it reads the project, renders frames and
/// runs commands that only read; it changes nothing.
pub(crate) struct ReadHost<'a> {
    session: &'a Session,
    reader: Option<Session>,
}

impl<'a> ReadHost<'a> {
    pub(crate) fn new(session: &'a Session) -> Self {
        ReadHost { session, reader: None }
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

impl Host for ReadHost<'_> {
    fn access(&self, id: &str, params: &Value) -> Access {
        let mut needs = BTreeSet::new();
        match crate::gate::needed(id, params, &mut needs) {
            Ok(()) if needs.iter().all(|need| *need == Permission::DocumentRead) => Access::Needs(needs.into_iter().collect()),
            Ok(()) => Access::Refused(format!("`{id}` changes the project or files, and a hook may only read")),
            Err(why) => Access::Refused(why),
        }
    }

    fn command(&mut self, id: &str, params: Value) -> Result<Value, String> {
        if let Access::Refused(why) = self.access(id, &params) {
            return Err(why);
        }
        self.reader().execute_checked(id, params).map_err(|e| e.to_string())
    }

    fn frame(&mut self, request: &FrameRequest) -> Result<Pixels, String> {
        crate::gate::frame_job(self.session, request).map(|render| render())
    }

    fn data(&mut self, plugin: &str, place: Place, key: &str) -> Result<Option<Vec<u8>>, String> {
        crate::gate::read_data(&self.session.project, plugin, place, key)
    }

    fn project_closed(&self) -> Option<Arc<AtomicBool>> {
        Some(self.session.project_closed.clone())
    }
}

pub(crate) fn ask(session: &Session, hook: PluginHook, path: &str) -> Vec<PluginVeto> {
    let kind = match hook {
        PluginHook::BeforeSave => HookKind::BeforeSave,
        PluginHook::BeforeExport => HookKind::BeforeExport,
    };
    running_plugins()
        .iter()
        .filter_map(|loaded| match loaded.plugin.hook(&mut ReadHost::new(session), kind, path) {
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
    use craft_plugin_host::{Access, Host};
    use effectcraft_engine::Session;
    use serde_json::json;

    use super::ReadHost;

    #[test]
    fn a_hook_reads_the_project_and_cannot_change_it() {
        let mut s = Session::default();
        s.execute("comp.new", json!({"name": "Spot", "width": 16, "height": 16, "frameRate": 24, "duration": 1})).unwrap();
        s.execute("layer.newSolid", json!({"name": "Watermark", "color": "#ffffff"})).unwrap();
        let revision = s.revision;
        let mut host = ReadHost::new(&s);
        let layers = host.command("layer.tree", json!({})).unwrap();
        assert!(layers.to_string().contains("Watermark"), "{layers}");
        assert!(matches!(host.access("layer.newSolid", &json!({})), Access::Refused(_)));
        assert!(host.command("layer.newSolid", json!({"name": "Sneaky"})).is_err());
        drop(host);
        assert_eq!(s.revision, revision);
        assert_eq!(s.active_comp().unwrap().layers.len(), 1);
    }
}
