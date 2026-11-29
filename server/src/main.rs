use better_discord_server::config::Config;
use better_discord_server::discord::DiscordSink;
use better_discord_server::election::socket_name;
use better_discord_server::lsp::{Backend, InitInfo};
use better_discord_server::node::{run_node, SinkFactory};
use better_discord_server::protocol::Message;
use better_discord_server::watchdog::spawn_parent_watchdog;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio_util::sync::CancellationToken;
use tower_lsp::lsp_types::MessageType;
use tower_lsp::{LspService, Server};
use tracing::{info, warn};
use tracing_subscriber::EnvFilter;

const NODE_SHUTDOWN_GRACE: Duration = Duration::from_secs(2);

async fn start_node(
    init_rx: tokio::sync::oneshot::Receiver<InitInfo>,
    rx: UnboundedReceiver<Message>,
    token: CancellationToken,
) {
    let Ok(init) = init_rx.await else { return };
    info!(window_id = %init.window_id, parent_pid = ?init.parent_pid, "initialized");
    let Some(app_id) = init.config.application_id.clone() else {
        init.client
            .log_message(
                MessageType::ERROR,
                "better-discord: set lsp.better-discord.initialization_options.application_id",
            )
            .await;
        // Dropping `rx` here keeps the LSP channel from growing without bound.
        return;
    };
    if let Some(pid) = init.parent_pid {
        spawn_parent_watchdog(pid, token.clone());
    }
    let factory: SinkFactory = Arc::new(move |_cfg: &Config| Box::new(DiscordSink::new(app_id.clone())));
    run_node(socket_name(), init.config, rx, factory, token).await;
}

#[tokio::main]
async fn main() {
    let filter = EnvFilter::try_from_env("BETTER_DISCORD_LOG").unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .with_env_filter(filter)
        .init();

    let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<Message>();
    let (init_tx, init_rx) = tokio::sync::oneshot::channel::<InitInfo>();
    let token = CancellationToken::new();
    let mut node = tokio::spawn(start_node(init_rx, rx, token.clone()));

    let (service, socket) = LspService::new(|client| Backend::new(client, tx, init_tx));
    tokio::select! {
        _ = Server::new(tokio::io::stdin(), tokio::io::stdout(), socket).serve(service) => {}
        _ = token.cancelled() => {}
    }

    token.cancel();
    if tokio::time::timeout(NODE_SHUTDOWN_GRACE, &mut node).await.is_err() {
        warn!("node did not stop within {:?}", NODE_SHUTDOWN_GRACE);
    }
    std::process::exit(0);
}
