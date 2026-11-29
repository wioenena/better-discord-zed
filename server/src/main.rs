use better_discord_server::lsp::{Backend, InitInfo};
use better_discord_server::protocol::Message;
use tower_lsp::{LspService, Server};
use tracing::info;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() {
    let filter = EnvFilter::try_from_env("BETTER_DISCORD_LOG").unwrap_or_else(|_| EnvFilter::new("debug"));
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .with_env_filter(filter)
        .init();

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Message>();
    let (init_tx, init_rx) = tokio::sync::oneshot::channel::<InitInfo>();
    tokio::spawn(async move {
        if let Ok(i) = init_rx.await {
            info!(window_id = %i.window_id, parent_pid = ?i.parent_pid, "initialized");
        }
    });
    tokio::spawn(async move {
        while let Some(m) = rx.recv().await {
            info!(message = ?m, "message");
        }
    });

    let (service, socket) = LspService::new(|client| Backend::new(client, tx, init_tx));
    Server::new(tokio::io::stdin(), tokio::io::stdout(), socket).serve(service).await;
}
