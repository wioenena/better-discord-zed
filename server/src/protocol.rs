use serde::{Deserialize, Serialize};

pub const PROTOCOL_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Message {
    Hello {
        protocol: u32,
        window_id: String,
        workspace_name: String,
        workspace_path: String,
        session_start_unix_ms: i64,
        /// This window's raw `initialization_options` (display settings are per window).
        #[serde(default)]
        display_options: Option<serde_json::Value>,
    },
    Activity {
        window_id: String,
        file_name: Option<String>,
        language_id: Option<String>,
        at_unix_ms: i64,
        /// Path relative to the workspace root, `/`-separated.
        #[serde(default)]
        file_path: Option<String>,
        /// 1-based cursor line.
        #[serde(default)]
        line: Option<u32>,
        /// 1-based cursor column.
        #[serde(default)]
        column: Option<u32>,
        /// Number of lines in the document.
        #[serde(default)]
        line_count: Option<u32>,
    },
    /// Git state of a window's workspace; re-sent when it changes.
    Git {
        window_id: String,
        branch: Option<String>,
        repository_url: Option<String>,
    },
    Bye {
        window_id: String,
    },
}

/// Encodes a message as one JSON line terminated by `\n`.
pub fn encode(msg: &Message) -> String {
    let mut s = serde_json::to_string(msg).expect("message serializes");
    s.push('\n');
    s
}

/// Decodes one line; `None` on garbage or unknown message type.
pub fn decode(line: &str) -> Option<Message> {
    serde_json::from_str(line.trim()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn samples() -> Vec<Message> {
        vec![
            Message::Hello {
                protocol: PROTOCOL_VERSION,
                window_id: "w1".into(),
                workspace_name: "proj".into(),
                workspace_path: "C:/x/proj".into(),
                session_start_unix_ms: 1_700_000_000_000,
                display_options: None,
            },
            Message::Activity {
                window_id: "w1".into(),
                file_name: Some("main.rs".into()),
                language_id: Some("rust".into()),
                at_unix_ms: 5,
                file_path: None,
                line: None,
                column: None,
                line_count: None,
            },
            Message::Activity {
                window_id: "w1".into(),
                file_name: None,
                language_id: None,
                at_unix_ms: 6,
                file_path: None,
                line: None,
                column: None,
                line_count: None,
            },
            Message::Bye {
                window_id: "w1".into(),
            },
        ]
    }

    #[test]
    fn encode_decode_roundtrip() {
        for m in samples() {
            let line = encode(&m);
            assert!(line.ends_with('\n'));
            assert_eq!(decode(&line), Some(m));
        }
    }

    #[test]
    fn decode_rejects_garbage() {
        assert_eq!(decode("not json"), None);
        assert_eq!(decode(r#"{"type":"nope"}"#), None);
    }

    #[test]
    fn decode_ignores_unknown_fields() {
        let line = r#"{"type":"hello","protocol":1,"window_id":"a","workspace_name":"n","workspace_path":"p","session_start_unix_ms":1,"foo":1}"#;
        assert!(matches!(decode(line), Some(Message::Hello { .. })));
    }
}
