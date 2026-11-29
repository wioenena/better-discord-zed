use std::time::Duration;

#[derive(Debug, Clone, PartialEq)]
pub enum IdleAction {
    ShowIdle,
    Clear,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub application_id: Option<String>,
    pub idle_timeout: Duration,
    pub idle_action: IdleAction,
    pub show_file_name: bool,
    pub show_workspace: bool,
    pub base_icons_url: String,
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
                "https://raw.githubusercontent.com/xhyrom/zed-discord-presence/main/assets/icons/"
                    .to_string(),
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
}
