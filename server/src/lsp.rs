use crate::config::Config;
use crate::protocol::{Message, PROTOCOL_VERSION};
use crate::util::{file_name_from_uri, now_unix_ms, workspace_from_init};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::oneshot;
use tower_lsp::jsonrpc::Result;
use tower_lsp::lsp_types::*;
use tower_lsp::{Client, LanguageServer};
use tracing::{debug, error};

pub const MISSING_APP_ID_MSG: &str =
    "better-discord: set lsp.better-discord.initialization_options.application_id";

pub struct InitInfo {
    pub window_id: String,
    pub config: Config,
    pub parent_pid: Option<u32>,
    pub hello: Message,
    pub client: Client,
}

pub struct Backend {
    client: Client,
    tx: UnboundedSender<Message>,
    init_tx: Mutex<Option<oneshot::Sender<InitInfo>>>,
    window_id: OnceLock<String>,
    languages: Mutex<HashMap<Url, String>>,
    missing_app_id: AtomicBool,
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
        }
    }

    fn window_id(&self) -> String {
        self.window_id.get().cloned().unwrap_or_default()
    }

    fn activity(&self, uri: &Url) {
        let language_id = self.languages.lock().unwrap().get(uri).cloned();
        let _ = self.tx.send(Message::Activity {
            window_id: self.window_id(),
            file_name: file_name_from_uri(uri),
            language_id,
            at_unix_ms: now_unix_ms(),
            file_path: None,
            line: None,
            column: None,
        });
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
        let hello = Message::Hello {
            protocol: PROTOCOL_VERSION,
            window_id: window_id.clone(),
            workspace_name,
            workspace_path,
            session_start_unix_ms: started,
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
        self.activity(&uri);
    }

    async fn did_change(&self, p: DidChangeTextDocumentParams) {
        let uri = p.text_document.uri;
        debug!(method = "did_change", uri = %uri);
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
        let _ = self.tx.send(Message::Activity {
            window_id: self.window_id(),
            file_name: None,
            language_id: None,
            at_unix_ms: now_unix_ms(),
            file_path: None,
            line: None,
            column: None,
        });
    }

    async fn document_highlight(
        &self,
        p: DocumentHighlightParams,
    ) -> Result<Option<Vec<DocumentHighlight>>> {
        let uri = p.text_document_position_params.text_document.uri;
        debug!(method = "document_highlight", uri = %uri);
        self.activity(&uri);
        Ok(None)
    }

    async fn hover(&self, p: HoverParams) -> Result<Option<Hover>> {
        let uri = p.text_document_position_params.text_document.uri;
        debug!(method = "hover", uri = %uri);
        self.activity(&uri);
        Ok(None)
    }

    async fn code_action(&self, p: CodeActionParams) -> Result<Option<CodeActionResponse>> {
        let uri = p.text_document.uri;
        debug!(method = "code_action", uri = %uri);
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
