use crate::config::{default_templates, Config, IdleAction};
use crate::icons::{icon_key, icon_url, language_display};
use crate::protocol::Message;
use crate::template::{render, Vars};
use std::collections::HashMap;

pub use crate::presence::Presence;

const MAX_FIELD_CHARS: usize = 128;

#[derive(Debug, Clone)]
struct WindowState {
    workspace_name: String,
    session_start_unix_ms: i64,
    file_name: Option<String>,
    file_path: Option<String>,
    language_id: Option<String>,
    line: Option<u32>,
    column: Option<u32>,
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
                        file_path: None,
                        language_id: None,
                        line: None,
                        column: None,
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
                file_path,
                line,
                column,
                ..
            } => {
                if let Some(w) = self.windows.get_mut(&window_id) {
                    w.last_activity = now_ms;
                    if file_name.is_some() {
                        w.file_name = file_name;
                        w.file_path = file_path;
                        w.language_id = language_id;
                        w.line = line;
                        w.column = column;
                    }
                }
            }
            Message::Bye { window_id } => {
                self.windows.remove(&window_id);
            }
            // TODO(tpl-c): store git branch / repository url per window.
            Message::Git { .. } => {}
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
        let tpl = &self.config.templates;
        let show_file = self.config.show_file_name;
        let file = w.file_name.as_deref();
        let key = file.map(|f| icon_key(f, w.language_id.as_deref()));
        let language = file
            .zip(key.as_deref())
            .map(|(_, k)| language_display(w.language_id.as_deref(), k));
        let vars = Vars {
            file_name: file.filter(|_| show_file),
            file_path: w.file_path.as_deref().filter(|_| show_file),
            language: language.as_deref(),
            workspace: self
                .config
                .show_workspace
                .then_some(w.workspace_name.as_str()),
            line_number: w.line,
            column: w.column,
        };
        let defaults = default_templates();

        let (details, state, large_image, large_text, small_image, small_text);
        if idle {
            details = field(&tpl.idle_details, &defaults.idle_details, &vars, None);
            state = field(&tpl.idle_state, &defaults.idle_state, &vars, None);
            large_image = zed;
            large_text = Some("Zed".to_string());
            small_image = icon_url(base, "idle");
            small_text = Some("Idle".to_string());
        } else {
            details = field(&tpl.details, &defaults.details, &vars, Some("In Zed"));
            state = field(&tpl.state, &defaults.state, &vars, None);
            large_text = field(&tpl.large_text, &defaults.large_text, &vars, Some("Zed"));
            large_image = match &key {
                Some(k) => icon_url(base, k),
                None => zed.clone(),
            };
            small_image = zed;
            small_text = field(&tpl.small_text, &defaults.small_text, &vars, None);
        }

        Some(Presence {
            details: details.and_then(clamp_field),
            state: state.and_then(clamp_field),
            large_image: Some(large_image),
            large_text: large_text.and_then(clamp_field),
            small_image: Some(small_image),
            small_text: small_text.and_then(clamp_field),
            start_unix_ms: Some(w.session_start_unix_ms),
            buttons: Vec::new(),
        })
    }
}

/// Renders one field: user template, then default template, then `fallback`.
/// An empty user template hides the field.
fn field(user: &str, default: &str, vars: &Vars, fallback: Option<&str>) -> Option<String> {
    if user.is_empty() {
        return None;
    }
    render(user, vars)
        .or_else(|_| render(default, vars))
        .ok()
        .or_else(|| fallback.map(String::from))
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
            display_options: None,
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
            line_count: None,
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
                start_unix_ms: Some(1000),
                buttons: vec![],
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
        assert_eq!(p.start_unix_ms, Some(1000));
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
        assert_eq!(p.start_unix_ms, Some(2));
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

    fn act_pos(id: &str, file: &str, line: Option<u32>, col: Option<u32>, at: i64) -> Message {
        Message::Activity {
            window_id: id.into(),
            file_name: s(file),
            language_id: s("rust"),
            at_unix_ms: at,
            file_path: s(&format!("src/{file}")),
            line,
            column: col,
            line_count: None,
        }
    }
    fn with_tpl(f: impl FnOnce(&mut crate::config::Templates)) -> Config {
        let mut c = cfg();
        f(&mut c.templates);
        c
    }
    const POS_TPL: &str = "Working on {file_name}:{line_number}@{column}";

    #[test]
    fn custom_details_with_position() {
        let mut a = Aggregator::new(with_tpl(|t| t.details = POS_TPL.into()));
        a.apply(hello("a", "proj", 1), 0);
        a.apply(act_pos("a", "main.rs", Some(42), Some(7), 0), 0);
        assert_eq!(a.render(1).unwrap().details, s("Working on main.rs:42@7"));
    }

    #[test]
    fn missing_position_falls_back_to_default() {
        let mut a = Aggregator::new(with_tpl(|t| t.details = POS_TPL.into()));
        a.apply(hello("a", "proj", 1), 0);
        a.apply(act_pos("a", "main.rs", None, None, 0), 0);
        assert_eq!(a.render(1).unwrap().details, s("Editing main.rs"));
    }

    #[test]
    fn position_kept_without_file_cleared_on_new_file() {
        let mut a = Aggregator::new(with_tpl(|t| t.details = POS_TPL.into()));
        a.apply(hello("a", "proj", 1), 0);
        a.apply(act_pos("a", "main.rs", Some(42), Some(7), 0), 0);
        a.apply(act("a", None, None, 1), 1);
        assert_eq!(a.render(2).unwrap().details, s("Working on main.rs:42@7"));
        a.apply(act_pos("a", "lib.rs", None, None, 3), 3);
        assert_eq!(a.render(4).unwrap().details, s("Editing lib.rs"));
    }

    #[test]
    fn no_file_falls_back_to_in_zed() {
        let mut a = Aggregator::new(cfg());
        a.apply(hello("a", "proj", 1), 0);
        let p = a.render(1).unwrap();
        assert_eq!(p.details, s("In Zed"));
        assert_eq!(p.large_text, s("Zed"));
    }

    #[test]
    fn empty_template_hides_field() {
        let mut a = Aggregator::new(with_tpl(|t| t.state = String::new()));
        a.apply(hello("a", "proj", 1), 0);
        a.apply(act("a", Some("main.rs"), Some("rust"), 0), 0);
        assert_eq!(a.render(1).unwrap().state, None);
    }

    #[test]
    fn idle_template() {
        let mut a = Aggregator::new(with_tpl(|t| t.idle_details = "AFK in {workspace}".into()));
        a.apply(hello("a", "proj", 1), 0);
        a.apply(act("a", Some("main.rs"), Some("rust"), 0), 0);
        assert_eq!(a.render(300_000).unwrap().details, s("AFK in proj"));
    }

    #[test]
    fn show_file_name_false_hides_file_placeholders() {
        let mut a = Aggregator::new(Config {
            show_file_name: false,
            templates: crate::config::Templates {
                details: "{file_name}".into(),
                ..crate::config::default_templates()
            },
            ..cfg()
        });
        a.apply(hello("a", "p", 1), 0);
        a.apply(act("a", Some("x.rs"), Some("rust"), 0), 0);
        assert_eq!(a.render(1).unwrap().details, s("In Zed"));
    }
}
