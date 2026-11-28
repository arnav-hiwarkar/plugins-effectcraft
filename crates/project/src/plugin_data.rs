use std::collections::BTreeMap;
use std::sync::Arc;

use craft_mime::base64::STANDARD;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

pub type PluginData = BTreeMap<String, BTreeMap<String, Arc<[u8]>>>;

pub fn serialize<S: Serializer>(data: &PluginData, serializer: S) -> Result<S::Ok, S::Error> {
    let text: BTreeMap<&str, BTreeMap<&str, String>> =
        data.iter().map(|(plugin, keys)| (plugin.as_str(), keys.iter().map(|(key, value)| (key.as_str(), STANDARD.encode(value))).collect())).collect();
    text.serialize(serializer)
}

pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<PluginData, D::Error> {
    let text = BTreeMap::<String, BTreeMap<String, String>>::deserialize(deserializer)?;
    text.into_iter()
        .map(|(plugin, keys)| {
            let keys = keys
                .into_iter()
                .map(|(key, value)| STANDARD.decode(&value).map(|bytes| (key, Arc::from(bytes))))
                .collect::<Result<_, _>>()
                .map_err(|_| serde::de::Error::custom(format!("plug-in data of `{plugin}` is not base64")))?;
            Ok((plugin, keys))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    #[test]
    fn cloning_a_project_shares_plugin_data_bytes() {
        let mut project = crate::Project::default();
        project.plugin_data.entry("acme.track".into()).or_default().insert("points".into(), Arc::from([1u8, 2, 3]));
        let copy = project.clone();
        let bytes = |project: &crate::Project| project.plugin_data.get("acme.track").and_then(|keys| keys.get("points")).cloned().unwrap();
        assert!(Arc::ptr_eq(&bytes(&project), &bytes(&copy)));
    }
}
