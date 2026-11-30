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
pub struct Config {
    pub application_id: Option<String>,
    pub idle_timeout: Duration,
    pub idle_action: IdleAction,
    pub show_file_name: bool,
    pub show_workspace: bool,
    pub base_icons_url: String,
    pub templates: Templates,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            application_id: None,
            idle_timeout: Duration::from_secs(300),
            idle_action: IdleAction::ShowIdle,
            show_file_name: true,
            show_workspace: true,
            base_icons_url:
                "https://raw.githubusercontent.com/wioenena/better-discord-zed/main/assets/icons/"
                    .to_string(),
            templates: default_templates(),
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
        if let Some(b) = obj.get("show_file_name").and_then(|v| v.as_bool()) {
            c.show_file_name = b;
        }
        if let Some(b) = obj.get("show_workspace").and_then(|v| v.as_bool()) {
            c.show_workspace = b;
        }
        if let Some(s) = obj.get("base_icons_url").and_then(|v| v.as_str()) {
            if !s.is_empty() {
                c.base_icons_url = s.to_string();
            }
        }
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
        assert!(!c.show_file_name);
        assert!(!c.show_workspace);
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
        let t = Config::from_init_options(None).templates;
        assert_eq!(t, default_templates());
        assert_eq!(t.details, "Editing {file_name}");
        assert_eq!(t.idle_details, "Idle");
    }

    #[test]
    fn templates_parse_all() {
        let v = json!({"details":"d","state":"s","large_text":"l","small_text":"m","idle":{"details":"id","state":"is"}});
        let t = Config::from_init_options(Some(&v)).templates;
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
            Config::from_init_options(Some(&v)).templates,
            default_templates()
        );
        let v = json!({"idle":"x"});
        assert_eq!(
            Config::from_init_options(Some(&v)).templates,
            default_templates()
        );
    }

    #[test]
    fn templates_empty_string_kept() {
        let v = json!({"state":"","idle":{"state":""}});
        let t = Config::from_init_options(Some(&v)).templates;
        assert_eq!(t.state, "");
        assert_eq!(t.idle_state, "");
    }
}
