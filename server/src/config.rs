use std::time::Duration;

#[derive(Debug, Clone, PartialEq)]
pub enum IdleAction {
    ShowIdle,
    Clear,
}

/// User-configurable presence text templates (`""` hides the field).
#[derive(Debug, Clone, PartialEq)]
pub struct Templates {
    pub details: String,
    pub state: String,
    pub large_text: String,
    pub small_text: String,
    pub idle_details: String,
    pub idle_state: String,
}

pub fn default_templates() -> Templates {
    Templates {
        details: "Editing {file_name}".into(),
        state: "Workspace: {workspace}".into(),
        large_text: "{language}".into(),
        small_text: "Zed".into(),
        idle_details: "Idle".into(),
        idle_state: "Workspace: {workspace}".into(),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Timer {
    Workspace,
    File,
    None,
}

/// Per-window display settings (each window sends its own).
#[derive(Debug, Clone, PartialEq)]
pub struct DisplayConfig {
    pub templates: Templates,
    pub show_file_name: bool,
    pub show_workspace: bool,
    pub show_repository_button: bool,
    pub buttons: Vec<crate::presence::Button>,
    pub timer: Timer,
    pub private: bool,
    pub private_workspaces: Vec<String>,
}

impl Default for DisplayConfig {
    fn default() -> Self {
        DisplayConfig {
            templates: default_templates(),
            show_file_name: true,
            show_workspace: true,
            show_repository_button: false,
            buttons: Vec::new(),
            timer: Timer::Workspace,
            private: false,
            private_workspaces: Vec::new(),
        }
    }
}

impl DisplayConfig {
    /// Parses display keys from `initializationOptions`; invalid fields keep their default.
    pub fn from_init_options(v: Option<&serde_json::Value>) -> DisplayConfig {
        let mut c = DisplayConfig::default();
        let Some(obj) = v.and_then(|v| v.as_object()) else {
            return c;
        };
        if let Some(b) = obj.get("show_file_name").and_then(|v| v.as_bool()) {
            c.show_file_name = b;
        }
        if let Some(b) = obj.get("show_workspace").and_then(|v| v.as_bool()) {
            c.show_workspace = b;
        }
        if let Some(b) = obj.get("show_repository_button").and_then(|v| v.as_bool()) {
            c.show_repository_button = b;
        }
        if let Some(b) = obj.get("private").and_then(|v| v.as_bool()) {
            c.private = b;
        }
        if let Some(a) = obj.get("private_workspaces").and_then(|v| v.as_array()) {
            c.private_workspaces = a
                .iter()
                .filter_map(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(String::from)
                .collect();
        }
        if let Some(a) = obj.get("buttons").and_then(|v| v.as_array()) {
            c.buttons = a
                .iter()
                .filter_map(|b| {
                    let label = b.get("label")?.as_str()?.trim();
                    let url = b.get("url")?.as_str()?.trim();
                    if label.is_empty()
                        || !(url.starts_with("http://") || url.starts_with("https://"))
                    {
                        return None;
                    }
                    Some(crate::presence::Button {
                        label: label.chars().take(32).collect(),
                        url: url.to_string(),
                    })
                })
                .collect();
        }
        c.timer = match obj.get("timer").and_then(|v| v.as_str()) {
            Some("file") => Timer::File,
            Some("none") => Timer::None,
            _ => Timer::Workspace,
        };
        let str_of = |o: &serde_json::Map<String, serde_json::Value>, k: &str, d: &mut String| {
            if let Some(s) = o.get(k).and_then(|v| v.as_str()) {
                *d = s.to_string();
            }
        };
        str_of(obj, "details", &mut c.templates.details);
        str_of(obj, "state", &mut c.templates.state);
        str_of(obj, "large_text", &mut c.templates.large_text);
        str_of(obj, "small_text", &mut c.templates.small_text);
        if let Some(idle) = obj.get("idle").and_then(|v| v.as_object()) {
            str_of(idle, "details", &mut c.templates.idle_details);
            str_of(idle, "state", &mut c.templates.idle_state);
        }
        c
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub application_id: Option<String>,
    pub idle_timeout: Duration,
    pub idle_action: IdleAction,
    pub base_icons_url: String,
    pub display: DisplayConfig,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            application_id: None,
            idle_timeout: Duration::from_secs(300),
            idle_action: IdleAction::ShowIdle,
            base_icons_url:
                "https://raw.githubusercontent.com/wioenena/better-discord-zed/main/assets/icons/"
                    .to_string(),
            display: DisplayConfig::default(),
        }
    }
}

impl Config {
    /// Builds a config from LSP `initializationOptions`; invalid fields keep their default.
    pub fn from_init_options(v: Option<&serde_json::Value>) -> Config {
        let mut c = Config::default();
        let Some(obj) = v.and_then(|v| v.as_object()) else {
            return c;
        };
        if let Some(s) = obj.get("application_id").and_then(|v| v.as_str()) {
            if !s.is_empty() {
                c.application_id = Some(s.to_string());
            }
        }
        if let Some(n) = obj.get("idle_timeout_secs").and_then(|v| v.as_u64()) {
            c.idle_timeout = Duration::from_secs(n);
        }
        match obj.get("idle_action").and_then(|v| v.as_str()) {
            Some("clear") => c.idle_action = IdleAction::Clear,
            Some("show_idle") => c.idle_action = IdleAction::ShowIdle,
            _ => {}
        }
        if let Some(s) = obj.get("base_icons_url").and_then(|v| v.as_str()) {
            if !s.is_empty() {
                c.base_icons_url = s.to_string();
            }
        }
        c.display = DisplayConfig::from_init_options(v);
        c
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn config_defaults_when_none() {
        assert_eq!(Config::from_init_options(None), Config::default());
        assert_eq!(Config::default().idle_timeout, Duration::from_secs(300));
    }

    #[test]
    fn config_parses_all_fields() {
        let v = json!({"application_id":"123","idle_timeout_secs":60,"idle_action":"clear","show_file_name":false,"show_workspace":false,"base_icons_url":"https://x/"});
        let c = Config::from_init_options(Some(&v));
        assert_eq!(c.application_id.as_deref(), Some("123"));
        assert_eq!(c.idle_timeout, Duration::from_secs(60));
        assert_eq!(c.idle_action, IdleAction::Clear);
        assert!(!c.display.show_file_name);
        assert!(!c.display.show_workspace);
        assert_eq!(c.base_icons_url, "https://x/");
    }

    #[test]
    fn config_invalid_values_fall_back() {
        let v = json!({"idle_action":"weird","idle_timeout_secs":"abc"});
        let c = Config::from_init_options(Some(&v));
        assert_eq!(c.idle_action, IdleAction::ShowIdle);
        assert_eq!(c.idle_timeout, Duration::from_secs(300));
    }

    #[test]
    fn templates_default() {
        let t = Config::from_init_options(None).display.templates;
        assert_eq!(t, default_templates());
        assert_eq!(t.details, "Editing {file_name}");
        assert_eq!(t.idle_details, "Idle");
    }

    #[test]
    fn templates_parse_all() {
        let v = json!({"details":"d","state":"s","large_text":"l","small_text":"m","idle":{"details":"id","state":"is"}});
        let t = Config::from_init_options(Some(&v)).display.templates;
        assert_eq!(
            t,
            Templates {
                details: "d".into(),
                state: "s".into(),
                large_text: "l".into(),
                small_text: "m".into(),
                idle_details: "id".into(),
                idle_state: "is".into(),
            }
        );
    }

    #[test]
    fn templates_non_string_falls_back() {
        let v = json!({"details":5,"state":null,"idle":{"details":true},"large_text":[]});
        assert_eq!(
            Config::from_init_options(Some(&v)).display.templates,
            default_templates()
        );
        let v = json!({"idle":"x"});
        assert_eq!(
            Config::from_init_options(Some(&v)).display.templates,
            default_templates()
        );
    }

    #[test]
    fn templates_empty_string_kept() {
        let v = json!({"state":"","idle":{"state":""}});
        let t = Config::from_init_options(Some(&v)).display.templates;
        assert_eq!(t.state, "");
        assert_eq!(t.idle_state, "");
    }

    #[test]
    fn display_defaults() {
        let d = DisplayConfig::from_init_options(None);
        assert_eq!(d, DisplayConfig::default());
        assert!(!d.private && !d.show_repository_button);
        assert!(d.buttons.is_empty() && d.private_workspaces.is_empty());
        assert_eq!(d.timer, Timer::Workspace);
    }

    #[test]
    fn display_parses_new_keys() {
        let v = json!({"show_repository_button":true,"private":true,"timer":"file",
            "private_workspaces":["C:/Work","", 5],
            "buttons":[{"label":"Site","url":"https://x.io"}]});
        let d = DisplayConfig::from_init_options(Some(&v));
        assert!(d.show_repository_button && d.private);
        assert_eq!(d.timer, Timer::File);
        assert_eq!(d.private_workspaces, vec!["C:/Work".to_string()]);
        assert_eq!(
            d.buttons,
            vec![crate::presence::Button {
                label: "Site".into(),
                url: "https://x.io".into()
            }]
        );
        let v = json!({"timer":"none"});
        assert_eq!(
            DisplayConfig::from_init_options(Some(&v)).timer,
            Timer::None
        );
    }

    #[test]
    fn invalid_timer_is_workspace() {
        let v = json!({"timer":"weird"});
        assert_eq!(
            DisplayConfig::from_init_options(Some(&v)).timer,
            Timer::Workspace
        );
    }

    #[test]
    fn invalid_buttons_skipped_and_label_truncated() {
        let long = "x".repeat(40);
        let v = json!({"buttons":[
            {"label":"","url":"https://a.io"},
            {"label":"NoScheme","url":"ftp://a.io"},
            {"label":"Missing"},
            "str",
            {"label":long,"url":"http://ok.io"}]});
        let d = DisplayConfig::from_init_options(Some(&v));
        assert_eq!(d.buttons.len(), 1);
        assert_eq!(d.buttons[0].label.chars().count(), 32);
        assert_eq!(d.buttons[0].url, "http://ok.io");
    }

    #[test]
    fn config_display_filled() {
        let v = json!({"show_file_name":false,"timer":"none"});
        let c = Config::from_init_options(Some(&v));
        assert!(!c.display.show_file_name);
        assert_eq!(c.display.timer, Timer::None);
    }
}
