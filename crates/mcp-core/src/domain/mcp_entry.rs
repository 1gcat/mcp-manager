use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Map;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Transport {
    Stdio,
    Sse,
    Http,
    Other,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct McpEntry {
    pub name: String,
    pub transport: Transport,
    pub command: Option<String>,
    pub args: Option<Vec<String>>,
    pub url: Option<String>,
    #[serde(default)]
    pub headers: Option<BTreeMap<String, String>>,
    pub env: Option<BTreeMap<String, String>>,
    /// Unmapped native fields stored as a JSON object.
    #[serde(default)]
    pub extras: Map<String, serde_json::Value>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_entry_deserializes_v1_without_headers_and_roundtrips_with_headers() {
        let v1 = r#"{"name":"s","transport":"http","command":null,"args":null,"url":"https://a/mcp","env":null,"extras":{}}"#;
        let mut e: McpEntry = serde_json::from_str(v1).unwrap();
        assert!(e.headers.is_none());
        e.headers = Some(BTreeMap::from([(
            "Authorization".into(),
            "Bearer tok".into(),
        )]));
        let back: McpEntry = serde_json::from_str(&serde_json::to_string(&e).unwrap()).unwrap();
        assert_eq!(back, e);
    }

    #[test]
    fn mcp_entry_serde_roundtrip() {
        let mut extras = Map::new();
        extras.insert("customFlag".into(), serde_json::Value::Bool(true));

        let entry = McpEntry {
            name: "test-server".into(),
            transport: Transport::Stdio,
            command: Some("npx".into()),
            args: Some(vec![
                "-y".into(),
                "@modelcontextprotocol/server-filesystem".into(),
            ]),
            url: None,
            headers: None,
            env: Some(BTreeMap::from([("API_KEY".into(), "secret".into())])),
            extras,
        };

        let json = serde_json::to_string(&entry).expect("serialize");
        let back: McpEntry = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(entry, back);
    }
}
