use regex::{Regex, RegexBuilder};
use std::collections::HashMap;
use std::sync::LazyLock;

mod generated {
    include!(concat!(env!("OUT_DIR"), "/icon_names.rs"));
}
use generated::ICON_NAMES;

struct LanguageMap {
    exact: HashMap<String, String>,
    regexes: Vec<(Regex, String)>,
    /// extension keys including the leading dot, lower-cased
    extensions: Vec<(String, String)>,
}

static MAP: LazyLock<LanguageMap> = LazyLock::new(|| {
    let raw: std::collections::BTreeMap<String, String> =
        serde_json::from_str(include_str!("../../assets/languages.json"))
            .expect("languages.json is valid");
    let mut m = LanguageMap {
        exact: HashMap::new(),
        regexes: Vec::new(),
        extensions: Vec::new(),
    };
    for (k, v) in raw {
        let v = v.to_lowercase();
        if let Some(pat) = k.strip_prefix("regex:") {
            if let Ok(re) = RegexBuilder::new(pat).case_insensitive(true).build() {
                m.regexes.push((re, v));
            }
        } else if k.starts_with('.') {
            m.extensions.push((k.to_lowercase(), v));
        } else {
            m.exact.insert(k.to_lowercase(), v);
        }
    }
    m
});

fn known(name: &str) -> bool {
    ICON_NAMES.contains(&name)
}

pub fn icon_key(file_name: &str, language_id: Option<&str>) -> String {
    let lower = file_name.to_lowercase();
    let map = &*MAP;
    if let Some(v) = map.exact.get(&lower).filter(|v| known(v)) {
        return v.clone();
    }
    for (re, v) in &map.regexes {
        if known(v) && re.is_match(file_name) {
            return v.clone();
        }
    }
    let best = map
        .extensions
        .iter()
        .filter(|(ext, v)| lower.ends_with(ext.as_str()) && known(v))
        .max_by_key(|(ext, _)| ext.len());
    if let Some((_, v)) = best {
        return v.clone();
    }
    if let Some(l) = language_id.map(str::to_lowercase) {
        if known(&l) {
            return l;
        }
    }
    "text".to_string()
}

pub fn icon_url(base: &str, key: &str) -> String {
    format!("{}/{}.png", base.trim_end_matches('/'), key)
}

fn capitalise(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

pub fn language_display(language_id: Option<&str>, key: &str) -> String {
    capitalise(language_id.filter(|l| !l.is_empty()).unwrap_or(key))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_key_by_extension() {
        assert_eq!(icon_key("main.rs", None), "rust");
        assert_eq!(icon_key("index.ts", Some("typescript")), "typescript");
    }

    #[test]
    fn icon_key_by_exact_name() {
        assert_eq!(icon_key("package.json", None), "npm");
        // languages.json maps Cargo.toml through a regex key to "cargo"
        assert_eq!(icon_key("Cargo.toml", None), "cargo");
    }

    #[test]
    fn icon_key_fallback_text() {
        assert_eq!(icon_key("weird.zzzz", None), "text");
    }

    #[test]
    fn icon_url_joins() {
        assert_eq!(icon_url("https://x/", "rust"), "https://x/rust.png");
        assert_eq!(icon_url("https://x", "rust"), "https://x/rust.png");
    }

    #[test]
    fn language_display_cases() {
        assert_eq!(language_display(Some("rust"), "rust"), "Rust");
        assert_eq!(language_display(None, "cargo"), "Cargo");
    }
}
