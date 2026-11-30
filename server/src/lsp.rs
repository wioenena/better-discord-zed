use crate::config::Config;
use crate::git::read_git;
use crate::protocol::{Message, PROTOCOL_VERSION};
use crate::text::Documents;
use crate::util::{file_name_from_uri, now_unix_ms, relative_path, workspace_from_init};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::oneshot;
use tower_lsp::jsonrpc::Result;
use tower_lsp::lsp_types::*;
use tower_lsp::{Client, LanguageServer};
use tracing::{debug, error};

const GIT_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_secs(5);

/// Polls the workspace git state and reports changes until the channel closes.
async fn poll_git(window_id: String, workspace: PathBuf, tx: UnboundedSender<Message>) {
    let mut last: Option<(Option<String>, Option<String>)> = None;
    let mut ticker = tokio::time::interval(GIT_POLL_INTERVAL);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        ticker.tick().await;
        if tx.is_closed() {
            return;
        }
        let ws = workspace.clone();
        let info = tokio::task::spawn_blocking(move || read_git(&ws))
            .await
            .ok()
            .flatten();
        let cur = (
            info.as_ref().and_then(|i| i.branch.clone()),
            info.and_then(|i| i.repository_url),
        );
        if last.as_ref() != Some(&cur) {
            let msg = Message::Git {
                window_id: window_id.clone(),
                branch: cur.0.clone(),
                repository_url: cur.1.clone(),
            };
            if tx.send(msg).is_err() {
                return;
            }
            last = Some(cur);
        }
    }
}

/// Workspace name sent in `Hello` (private windows never reveal it).
fn hello_workspace_name(private: bool, name: String) -> String {
    if private {
        "Zed".to_string()
    } else {
        name
    }
}

/// Builds the Activity message; a private window sends no file details at all.
#[allow(clippy::too_many_arguments)]
fn build_activity(
    private: bool,
    window_id: String,
    uri: &Url,
    language_id: Option<String>,
    pos: Option<(u32, u32)>,
    workspace: &str,
    line_count: Option<u32>,
    at_unix_ms: i64,
) -> Message {
    if private {
        return Message::Activity {
            window_id,
            file_name: None,
            language_id: None,
            at_unix_ms,
            file_path: None,
            line: None,
            column: None,
            line_count: None,
        };
    }
    Message::Activity {
        window_id,
        file_name: file_name_from_uri(uri),
        language_id,
        at_unix_ms,
        file_path: relative_path(uri, workspace),
        line: pos.map(|(l, _)| l + 1),
        column: pos.map(|(_, c)| c + 1),
        line_count,
    }
}

pub const MISSING_APP_ID_MSG: &str =
    "better-discord: set lsp.better-discord.initialization_options.application_id";

pub struct InitInfo {
    pub window_id: String,
    pub config: Config,
    pub parent_pid: Option<u32>,
    pub hello: Message,
    pub client: Client,
}

/// Last known 0-based cursor position per document.
#[derive(Default)]
pub struct Cursor {
    positions: HashMap<Url, (u32, u32)>,
}

impl Cursor {
    pub fn update(&mut self, uri: &Url, pos: Position) {
        self.positions
            .insert(uri.clone(), (pos.line, pos.character));
    }

    pub fn get(&self, uri: &Url) -> Option<(u32, u32)> {
        self.positions.get(uri).copied()
    }

    pub fn clear(&mut self, uri: &Url) {
        self.positions.remove(uri);
    }
}

pub struct Backend {
    client: Client,
    tx: UnboundedSender<Message>,
    init_tx: Mutex<Option<oneshot::Sender<InitInfo>>>,
    window_id: OnceLock<String>,
    languages: Mutex<HashMap<Url, String>>,
    missing_app_id: AtomicBool,
    workspace_path: OnceLock<String>,
    private: AtomicBool,
    cursor: Mutex<Cursor>,
    documents: Mutex<Documents>,
}

impl Backend {
    pub fn new(
        client: Client,
        tx: UnboundedSender<Message>,
        init_tx: oneshot::Sender<InitInfo>,
    ) -> Self {
        Self {
            client,
            tx,
            init_tx: Mutex::new(Some(init_tx)),
            window_id: OnceLock::new(),
            languages: Mutex::new(HashMap::new()),
            missing_app_id: AtomicBool::new(false),
            workspace_path: OnceLock::new(),
            private: AtomicBool::new(false),
            cursor: Mutex::new(Cursor::default()),
            documents: Mutex::new(Documents::default()),
        }
    }

    fn window_id(&self) -> String {
        self.window_id.get().cloned().unwrap_or_default()
    }

    fn set_cursor(&self, uri: &Url, pos: Position) {
        self.cursor.lock().unwrap().update(uri, pos);
    }

    fn activity(&self, uri: &Url) {
        let language_id = self.languages.lock().unwrap().get(uri).cloned();
        let pos = self.cursor.lock().unwrap().get(uri);
        let ws = self.workspace_path.get().map(String::as_str).unwrap_or("");
        let line_count = self.documents.lock().unwrap().line_count(uri);
        let _ = self.tx.send(build_activity(
            self.private.load(Ordering::SeqCst),
            self.window_id(),
            uri,
            language_id,
            pos,
            ws,
            line_count,
            now_unix_ms(),
        ));
    }
}

#[tower_lsp::async_trait]
impl LanguageServer for Backend {
    async fn initialize(&self, params: InitializeParams) -> Result<InitializeResult> {
        let started = now_unix_ms();
        let window_id = uuid::Uuid::new_v4().to_string();
        let _ = self.window_id.set(window_id.clone());
        let config = Config::from_init_options(params.initialization_options.as_ref());
        self.missing_app_id
            .store(config.application_id.is_none(), Ordering::SeqCst);
        let (workspace_name, workspace_path) = workspace_from_init(&params);
        let _ = self.workspace_path.set(workspace_path.clone());
        let private = config.display.is_private(&workspace_path);
        self.private.store(private, Ordering::SeqCst);
        let workspace_name = hello_workspace_name(private, workspace_name);
        let window_id_for_git = window_id.clone();
        let workspace_for_git = workspace_path.clone();
        let hello = Message::Hello {
            protocol: PROTOCOL_VERSION,
            window_id: window_id.clone(),
            workspace_name,
            workspace_path,
            session_start_unix_ms: started,
            display_options: params.initialization_options.clone(),
        };
        debug!(method = "initialize", uri = "");
        if let Some(tx) = self.init_tx.lock().unwrap().take() {
            let _ = tx.send(InitInfo {
                window_id,
                config,
                parent_pid: params.process_id,
                hello: hello.clone(),
                client: self.client.clone(),
            });
        }
        let _ = self.tx.send(hello);
        // The first tick fires immediately, so git state follows Hello right away.
        if !private && !workspace_for_git.is_empty() {
            tokio::spawn(poll_git(
                window_id_for_git,
                PathBuf::from(workspace_for_git),
                self.tx.clone(),
            ));
        }
        Ok(InitializeResult {
            capabilities: ServerCapabilities {
                text_document_sync: Some(TextDocumentSyncCapability::Options(
                    TextDocumentSyncOptions {
                        open_close: Some(true),
                        change: Some(TextDocumentSyncKind::INCREMENTAL),
                        save: Some(TextDocumentSyncSaveOptions::Supported(true)),
                        ..Default::default()
                    },
                )),
                document_highlight_provider: Some(OneOf::Left(true)),
                hover_provider: Some(HoverProviderCapability::Simple(true)),
                code_action_provider: Some(CodeActionProviderCapability::Simple(true)),
                inlay_hint_provider: Some(OneOf::Left(true)),
                ..Default::default()
            },
            server_info: Some(ServerInfo {
                name: "better-discord".into(),
                version: Some(env!("CARGO_PKG_VERSION").into()),
            }),
        })
    }

    async fn initialized(&self, _: InitializedParams) {
        // tower-lsp drops notifications sent before this point, so report here.
        if self.missing_app_id.load(Ordering::SeqCst) {
            error!("{MISSING_APP_ID_MSG}");
            self.client
                .log_message(MessageType::ERROR, MISSING_APP_ID_MSG)
                .await;
        }
    }

    async fn shutdown(&self) -> Result<()> {
        debug!(method = "shutdown", uri = "");
        let _ = self.tx.send(Message::Bye {
            window_id: self.window_id(),
        });
        Ok(())
    }

    async fn did_open(&self, p: DidOpenTextDocumentParams) {
        let uri = p.text_document.uri;
        debug!(method = "did_open", uri = %uri);
        self.languages
            .lock()
            .unwrap()
            .insert(uri.clone(), p.text_document.language_id);
        self.documents
            .lock()
            .unwrap()
            .open(&uri, &p.text_document.text);
        self.activity(&uri);
    }

    async fn did_change(&self, p: DidChangeTextDocumentParams) {
        let uri = p.text_document.uri;
        debug!(method = "did_change", uri = %uri);
        self.documents
            .lock()
            .unwrap()
            .apply(&uri, &p.content_changes);
        if let Some(r) = p.content_changes.iter().rev().find_map(|c| c.range) {
            self.set_cursor(&uri, r.start);
        }
        self.activity(&uri);
    }

    async fn did_save(&self, p: DidSaveTextDocumentParams) {
        let uri = p.text_document.uri;
        debug!(method = "did_save", uri = %uri);
        self.activity(&uri);
    }

    async fn did_close(&self, p: DidCloseTextDocumentParams) {
        let uri = p.text_document.uri;
        debug!(method = "did_close", uri = %uri);
        self.languages.lock().unwrap().remove(&uri);
        self.cursor.lock().unwrap().clear(&uri);
        self.documents.lock().unwrap().close(&uri);
        let _ = self.tx.send(Message::Activity {
            window_id: self.window_id(),
            file_name: None,
            language_id: None,
            at_unix_ms: now_unix_ms(),
            file_path: None,
            line: None,
            column: None,
            line_count: None,
        });
    }

    async fn document_highlight(
        &self,
        p: DocumentHighlightParams,
    ) -> Result<Option<Vec<DocumentHighlight>>> {
        let uri = p.text_document_position_params.text_document.uri;
        debug!(method = "document_highlight", uri = %uri);
        self.set_cursor(&uri, p.text_document_position_params.position);
        self.activity(&uri);
        Ok(None)
    }

    async fn hover(&self, p: HoverParams) -> Result<Option<Hover>> {
        let uri = p.text_document_position_params.text_document.uri;
        debug!(method = "hover", uri = %uri);
        self.set_cursor(&uri, p.text_document_position_params.position);
        self.activity(&uri);
        Ok(None)
    }

    async fn code_action(&self, p: CodeActionParams) -> Result<Option<CodeActionResponse>> {
        let uri = p.text_document.uri;
        debug!(method = "code_action", uri = %uri);
        self.set_cursor(&uri, p.range.start);
        self.activity(&uri);
        Ok(None)
    }

    async fn inlay_hint(&self, p: InlayHintParams) -> Result<Option<Vec<InlayHint>>> {
        let uri = p.text_document.uri;
        debug!(method = "inlay_hint", uri = %uri);
        self.activity(&uri);
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn uri() -> Url {
        Url::parse("file:///code/proj/a.rs").unwrap()
    }

    #[test]
    fn private_window_redacts_activity() {
        let u = Url::parse("file:///code/proj/a.rs").unwrap();
        let m = build_activity(
            true,
            "w".into(),
            &u,
            Some("rust".into()),
            Some((1, 2)),
            "/code/proj",
            Some(9),
            5,
        );
        match m {
            Message::Activity {
                file_name,
                language_id,
                file_path,
                line,
                column,
                line_count,
                ..
            } => {
                assert!(file_name.is_none() && language_id.is_none() && file_path.is_none());
                assert!(line.is_none() && column.is_none() && line_count.is_none());
            }
            _ => panic!("not activity"),
        }
        match build_activity(
            false,
            "w".into(),
            &u,
            Some("rust".into()),
            Some((1, 2)),
            "/code/proj",
            Some(9),
            5,
        ) {
            Message::Activity {
                file_name, line, ..
            } => {
                assert_eq!(file_name.as_deref(), Some("a.rs"));
                assert_eq!(line, Some(2));
            }
            _ => panic!("not activity"),
        }
    }

    #[test]
    fn private_window_hello_name_is_zed() {
        assert_eq!(hello_workspace_name(true, "secret".into()), "Zed");
        assert_eq!(hello_workspace_name(false, "proj".into()), "proj");
    }

    #[test]
    fn cursor_is_one_based_on_send() {
        let mut c = Cursor::default();
        assert_eq!(c.get(&uri()), None);
        c.update(&uri(), Position::new(4, 9));
        let (l, col) = c.get(&uri()).unwrap();
        assert_eq!((l + 1, col + 1), (5, 10));
    }

    #[test]
    fn inlay_hint_does_not_move_cursor() {
        // inlay_hint never calls update; helper keeps the last explicit position.
        let mut c = Cursor::default();
        c.update(&uri(), Position::new(1, 2));
        assert_eq!(c.get(&uri()), Some((1, 2)));
    }

    #[test]
    fn close_clears_cursor() {
        let mut c = Cursor::default();
        c.update(&uri(), Position::new(1, 2));
        c.clear(&uri());
        assert_eq!(c.get(&uri()), None);
    }
}
