//! Kimbo 1's session format (`session.json`): the types the app reads and
//! writes it with, through `DataPaths`.

use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TabSession {
    /// Kimbo 1 stores `null` for a tab with no known directory; read as "".
    #[serde(default, deserialize_with = "null_as_empty")]
    pub cwd: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowSession {
    pub tabs: Vec<TabSession>,
    pub active_index: usize,
    pub saved_at: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BridgeSession {
    pub version: u32,
    pub windows: BTreeMap<String, WindowSession>,
}

fn null_as_empty<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(Option::<String>::deserialize(d)?.unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_null_cwd_reads_as_empty() {
        let tab: TabSession = serde_json::from_str(r#"{"cwd":null,"name":"zsh"}"#).unwrap();
        assert_eq!(tab.cwd, "");
        assert_eq!(tab.name, "zsh");
        assert_eq!(tab.user_name, None);
    }

    #[test]
    fn a_session_round_trips_in_camel_case() {
        let json = r#"{"version":1,"windows":{"main":{"tabs":[{"cwd":"/tmp","name":"a","userName":"build"}],"activeIndex":0,"savedAt":7}}}"#;
        let session: BridgeSession = serde_json::from_str(json).unwrap();
        assert_eq!(
            session.windows["main"].tabs[0].user_name.as_deref(),
            Some("build")
        );
        assert_eq!(serde_json::to_string(&session).unwrap(), json);
    }
}
