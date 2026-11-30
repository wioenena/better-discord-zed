use crate::config::{Config, IdleAction};
use crate::icons::{icon_key, icon_url, language_display};
use crate::protocol::Message;
use std::collections::HashMap;

pub use crate::presence::Presence;

const MAX_FIELD_CHARS: usize = 128;

#[derive(Debug, Clone)]
struct WindowState {
    workspace_name: String,
    session_start_unix_ms: i64,
    file_name: Option<String>,
    language_id: Option<String>,
    last_activity: i64,
}

pub struct Aggregator {
    config: Config,
    windows: HashMap<String, WindowState>,
}

impl Aggregator {
    pub fn new(config: Config) -> Self {
        Aggregator {
            config,
            windows: HashMap::new(),
        }
    }

    pub fn apply(&mut self, msg: Message, now_ms: i64) {
        match msg {
            Message::Hello {
                window_id,
                workspace_name,
                session_start_unix_ms,
                ..
            } => {
                let w = self
                    .windows
                    .entry(window_id)
                    .or_insert_with(|| WindowState {
                        workspace_name: String::new(),
                        session_start_unix_ms,
                        file_name: None,
                        language_id: None,
                        last_activity: now_ms,
                    });
                w.workspace_name = workspace_name;
                w.session_start_unix_ms = session_start_unix_ms;
                w.last_activity = now_ms;
            }
            Message::Activity {
                window_id,
                file_name,
                language_id,
                ..
            } => {
                if let Some(w) = self.windows.get_mut(&window_id) {
                    w.last_activity = now_ms;
                    if file_name.is_some() {
                        w.file_name = file_name;
                        w.language_id = language_id;
                    }
                }
            }
            Message::Bye { window_id } => {
                self.windows.remove(&window_id);
            }
        }
    }

    pub fn window_count(&self) -> usize {
        self.windows.len()
    }

    pub fn render(&self, now_ms: i64) -> Option<Presence> {
        let w = self.windows.values().max_by_key(|w| w.last_activity)?;
        let idle_ms = i64::try_from(self.config.idle_timeout.as_millis()).unwrap_or(i64::MAX);
        let idle = now_ms.saturating_sub(w.last_activity) >= idle_ms;
        if idle && self.config.idle_action == IdleAction::Clear {
            return None;
        }
        let base = &self.config.base_icons_url;
        let zed = icon_url(base, "zed");
        let state = self
            .config
            .show_workspace
            .then(|| format!("Workspace: {}", w.workspace_name));

        let (details, large_image, large_text, small_image, small_text);
        if idle {
            details = "Idle".to_string();
            large_image = zed;
            large_text = "Zed".to_string();
            small_image = icon_url(base, "idle");
            small_text = "Idle".to_string();
        } else {
            match w.file_name.as_deref() {
                Some(file) => {
                    let key = icon_key(file, w.language_id.as_deref());
                    large_image = icon_url(base, &key);
                    large_text = language_display(w.language_id.as_deref(), &key);
                    details = if self.config.show_file_name {
                        format!("Editing {file}")
                    } else {
                        "In Zed".to_string()
                    };
                }
                None => {
                    details = "In Zed".to_string();
                    large_image = zed.clone();
                    large_text = "Zed".to_string();
                }
            }
            small_image = zed;
            small_text = "Zed".to_string();
        }

        Some(Presence {
            details: clamp_field(details),
            state: state.and_then(clamp_field),
            large_image: Some(large_image),
            large_text: Some(large_text),
            small_image: Some(small_image),
            small_text: Some(small_text),
            start_unix_ms: w.session_start_unix_ms,
        })
    }
}

/// Discord requires 2..=128 chars: truncate char-safely, drop too-short fields.
fn clamp_field(s: String) -> Option<String> {
    let n = s.chars().count();
    if n < 2 {
        None
    } else if n > MAX_FIELD_CHARS {
        let mut t: String = s.chars().take(MAX_FIELD_CHARS - 1).collect();
        t.push('…');
        Some(t)
    } else {
        Some(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> Config {
        Config {
            base_icons_url: "https://i/".into(),
            ..Config::default()
        }
    }
    fn hello(id: &str, ws: &str, start: i64) -> Message {
        Message::Hello {
            protocol: 1,
            window_id: id.into(),
            workspace_name: ws.into(),
            workspace_path: format!("/{ws}"),
            session_start_unix_ms: start,
        }
    }
    fn act(id: &str, file: Option<&str>, lang: Option<&str>, at: i64) -> Message {
        Message::Activity {
            window_id: id.into(),
            file_name: file.map(Into::into),
            language_id: lang.map(Into::into),
            at_unix_ms: at,
            file_path: None,
            line: None,
            column: None,
        }
    }
    fn s(x: &str) -> Option<String> {
        Some(x.to_string())
    }

    #[test]
    fn no_windows_renders_none() {
        assert_eq!(Aggregator::new(cfg()).render(0), None);
    }

    #[test]
    fn active_presence_fields() {
        let mut a = Aggregator::new(cfg());
        a.apply(hello("a", "proj", 1000), 1000);
        a.apply(act("a", Some("main.rs"), Some("rust"), 2000), 2000);
        assert_eq!(
            a.render(3000),
            Some(Presence {
                details: s("Editing main.rs"),
                state: s("Workspace: proj"),
                large_image: s("https://i/rust.png"),
                large_text: s("Rust"),
                small_image: s("https://i/zed.png"),
                small_text: s("Zed"),
                start_unix_ms: 1000,
            })
        );
    }

    #[test]
    fn idle_after_timeout() {
        let mut a = Aggregator::new(cfg());
        a.apply(hello("a", "proj", 1000), 0);
        a.apply(act("a", Some("main.rs"), Some("rust"), 0), 0);
        assert_eq!(a.render(299_999).unwrap().details, s("Editing main.rs"));
        let p = a.render(300_000).unwrap();
        assert_eq!(p.details, s("Idle"));
        assert_eq!(p.small_image, s("https://i/idle.png"));
        assert_eq!(p.large_image, s("https://i/zed.png"));
        assert_eq!(p.start_unix_ms, 1000);
    }

    fn two_windows() -> Aggregator {
        let mut a = Aggregator::new(cfg());
        a.apply(hello("a", "pa", 1), 0);
        a.apply(hello("b", "pb", 2), 0);
        a.apply(act("a", Some("a.rs"), Some("rust"), 0), 0);
        a.apply(act("b", Some("b.py"), Some("python"), 200_000), 200_000);
        a
    }

    #[test]
    fn activity_in_other_window_prevents_idle() {
        let a = two_windows();
        let p = a.render(350_000).unwrap();
        assert_eq!(p.details, s("Editing b.py"));
        assert_eq!(p.start_unix_ms, 2);
    }

    #[test]
    fn most_recent_window_wins() {
        let mut a = two_windows();
        a.apply(act("a", Some("a.rs"), Some("rust"), 360_000), 360_000);
        assert_eq!(a.render(361_000).unwrap().details, s("Editing a.rs"));
    }

    #[test]
    fn idle_clear_action_renders_none() {
        let mut a = Aggregator::new(Config {
            idle_action: IdleAction::Clear,
            ..cfg()
        });
        a.apply(hello("a", "p", 1), 0);
        assert!(a.render(299_999).is_some());
        assert_eq!(a.render(300_000), None);
    }

    #[test]
    fn bye_removes_window_and_last_clears() {
        let mut a = two_windows();
        assert_eq!(a.window_count(), 2);
        a.apply(
            Message::Bye {
                window_id: "b".into(),
            },
            1,
        );
        assert_eq!(a.window_count(), 1);
        a.apply(
            Message::Bye {
                window_id: "a".into(),
            },
            1,
        );
        assert_eq!(a.window_count(), 0);
        assert_eq!(a.render(2), None);
    }

    #[test]
    fn unknown_window_activity_ignored() {
        let mut a = Aggregator::new(cfg());
        a.apply(act("zz", Some("x.rs"), None, 5), 5);
        assert_eq!(a.window_count(), 0);
        assert_eq!(a.render(6), None);
    }

    #[test]
    fn close_keeps_last_file() {
        let mut a = Aggregator::new(cfg());
        a.apply(hello("a", "p", 1), 0);
        a.apply(act("a", Some("x.rs"), Some("rust"), 0), 0);
        a.apply(act("a", None, None, 250_000), 250_000);
        let p = a.render(400_000).unwrap();
        assert_eq!(p.details, s("Editing x.rs"));
        assert_eq!(p.large_image, s("https://i/rust.png"));
        assert_eq!(a.render(550_000).unwrap().details, s("Idle"));
    }

    #[test]
    fn render_truncates_long_fields() {
        let mut a = Aggregator::new(cfg());
        a.apply(hello("a", "p", 1), 0);
        a.apply(act("a", Some(&"ğ".repeat(300)), None, 0), 0);
        let d = a.render(1).unwrap().details.unwrap();
        assert_eq!(d.chars().count(), 128);
        assert!(d.ends_with('…'));
    }

    #[test]
    fn hide_options() {
        let mut a = Aggregator::new(Config {
            show_file_name: false,
            show_workspace: false,
            ..cfg()
        });
        a.apply(hello("a", "p", 1), 0);
        a.apply(act("a", Some("x.rs"), Some("rust"), 0), 0);
        let p = a.render(1).unwrap();
        assert_eq!(p.details, s("In Zed"));
        assert_eq!(p.state, None);
    }
}
