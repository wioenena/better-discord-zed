use percent_encoding::percent_decode_str;
use std::time::{SystemTime, UNIX_EPOCH};
use tower_lsp::lsp_types::{InitializeParams, Url};

pub fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Percent-decoded last path segment of the URI.
pub fn file_name_from_uri(uri: &Url) -> Option<String> {
    let seg = uri.path_segments()?.next_back()?;
    if seg.is_empty() {
        return None;
    }
    Some(percent_decode_str(seg).decode_utf8_lossy().into_owned())
}

fn folder_info(uri: &Url) -> (String, String) {
    let path = uri
        .to_file_path()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| uri.path().to_string());
    let name = file_name_from_uri(uri).unwrap_or_else(|| "Zed".to_string());
    (name, path)
}

/// Workspace (name, path): first workspace folder, else root_uri, else ("Zed", "").
#[allow(deprecated)]
pub fn workspace_from_init(params: &InitializeParams) -> (String, String) {
    if let Some(f) = params.workspace_folders.as_ref().and_then(|f| f.first()) {
        return folder_info(&f.uri);
    }
    if let Some(u) = &params.root_uri {
        return folder_info(u);
    }
    ("Zed".to_string(), String::new())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tower_lsp::lsp_types::WorkspaceFolder;

    #[test]
    fn file_name_from_uri_decodes() {
        let u = Url::parse("file:///C:/Users/wioen/Masa%C3%BCst%C3%BC/proje%20x/%C4%9F%C3%BC%C5%9F.rs").unwrap();
        assert_eq!(file_name_from_uri(&u).as_deref(), Some("ğüş.rs"));
    }

    #[test]
    fn file_name_from_uri_unix() {
        let u = Url::parse("file:///home/a/b/main.rs").unwrap();
        assert_eq!(file_name_from_uri(&u).as_deref(), Some("main.rs"));
    }

    #[test]
    #[allow(deprecated)]
    fn workspace_from_init_prefers_folders() {
        let folder = Url::parse("file:///C:/code/proj").unwrap();
        let p = InitializeParams {
            workspace_folders: Some(vec![WorkspaceFolder { uri: folder.clone(), name: "ignored".into() }]),
            root_uri: Some(Url::parse("file:///C:/other/root").unwrap()),
            ..Default::default()
        };
        let expected = folder.to_file_path().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| folder.path().to_string());
        assert_eq!(workspace_from_init(&p), ("proj".to_string(), expected));
        assert_eq!(workspace_from_init(&InitializeParams::default()), ("Zed".to_string(), String::new()));
    }
}
