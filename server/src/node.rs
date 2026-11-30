//! A presence node: elects itself leader (owns Discord) or follower (forwards to leader).

use crate::aggregator::{Aggregator, Presence};
use crate::config::Config;
use crate::election::{elect, Role};
use crate::protocol::{decode, encode, Message, PROTOCOL_VERSION};
use crate::publisher::{PresenceSink, Publisher};
use crate::util::now_unix_ms;
use interprocess::local_socket::tokio::{prelude::*, Listener, Stream};
use rand::Rng;
use std::collections::HashSet;
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio::sync::watch;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;
use tracing::{debug, warn};

pub type SinkFactory = Arc<dyn Fn(&Config) -> Box<dyn PresenceSink> + Send + Sync>;

impl PresenceSink for Box<dyn PresenceSink> {
    fn connect(&mut self) -> anyhow::Result<()> {
        (**self).connect()
    }
    fn set(&mut self, p: &Presence) -> anyhow::Result<()> {
        (**self).set(p)
    }
    fn clear(&mut self) -> anyhow::Result<()> {
        (**self).clear()
    }
    fn close(&mut self) {
        (**self).close()
    }
}

const PUBLISH_TICK: Duration = Duration::from_millis(250);
/// Longest accepted peer line; longer ones drop the connection.
const MAX_LINE_BYTES: u64 = 64 * 1024;
const RENDER_TICK: Duration = Duration::from_secs(1);

#[derive(Default)]
struct Remembered {
    hello: Option<Message>,
    git: Option<Message>,
    activity: Option<Message>,
}

impl Remembered {
    fn note(&mut self, msg: &Message) {
        match msg {
            Message::Hello { .. } => self.hello = Some(msg.clone()),
            Message::Activity { .. } => self.activity = Some(msg.clone()),
            Message::Bye { .. } => *self = Remembered::default(),
            Message::Git { .. } => self.git = Some(msg.clone()),
        }
    }

    fn replay(&self) -> impl Iterator<Item = &Message> {
        [&self.hello, &self.git, &self.activity].into_iter().flatten()
    }
}

enum Next {
    Shutdown,
    Reelect,
}

pub async fn run_node(
    socket: String,
    config: Config,
    mut local_rx: UnboundedReceiver<Message>,
    sink_factory: SinkFactory,
    shutdown: CancellationToken,
) {
    let mut mem = Remembered::default();
    loop {
        let role = tokio::select! {
            _ = shutdown.cancelled() => return,
            r = elect(&socket) => r,
        };
        let next = match role {
            Ok(Role::Leader(listener)) => {
                run_leader(listener, &config, &mut local_rx, &mut mem, &sink_factory, &shutdown).await
            }
            Ok(Role::Follower(stream)) => run_follower(stream, &mut local_rx, &mut mem, &shutdown).await,
            Err(e) => {
                warn!("election failed: {e}");
                Next::Reelect
            }
        };
        if matches!(next, Next::Shutdown) {
            return;
        }
        let ms = rand::rng().random_range(50..=300u64);
        tokio::select! {
            _ = shutdown.cancelled() => return,
            _ = tokio::time::sleep(Duration::from_millis(ms)) => {}
        }
    }
}

async fn run_follower(
    stream: Stream,
    local_rx: &mut UnboundedReceiver<Message>,
    mem: &mut Remembered,
    shutdown: &CancellationToken,
) -> Next {
    let (mut rd, mut wr) = (&stream, &stream);
    for m in mem.replay() {
        if wr.write_all(encode(m).as_bytes()).await.is_err() {
            return Next::Reelect;
        }
    }
    let mut buf = [0u8; 256];
    loop {
        tokio::select! {
            _ = shutdown.cancelled() => return Next::Shutdown,
            // The leader never writes; any read result means the connection ended.
            _ = rd.read(&mut buf) => return Next::Reelect,
            msg = local_rx.recv() => {
                let Some(msg) = msg else { return Next::Shutdown };
                mem.note(&msg);
                if wr.write_all(encode(&msg).as_bytes()).await.is_err() {
                    return Next::Reelect;
                }
            }
        }
    }
}

fn spawn_publisher(
    sink: Box<dyn PresenceSink>,
    desired: watch::Receiver<Option<Presence>>,
) -> (Sender<()>, std::thread::JoinHandle<()>) {
    let (stop_tx, stop_rx) = channel::<()>();
    let handle = std::thread::spawn(move || {
        let mut publisher = Publisher::new(sink);
        loop {
            match stop_rx.recv_timeout(PUBLISH_TICK) {
                Err(RecvTimeoutError::Timeout) => {
                    let d = desired.borrow().clone();
                    publisher.tick(d, Instant::now());
                }
                Ok(()) | Err(RecvTimeoutError::Disconnected) => {
                    publisher.shutdown();
                    return;
                }
            }
        }
    });
    (stop_tx, handle)
}

async fn run_leader(
    listener: Listener,
    config: &Config,
    local_rx: &mut UnboundedReceiver<Message>,
    mem: &mut Remembered,
    sink_factory: &SinkFactory,
    shutdown: &CancellationToken,
) -> Next {
    let mut agg = Aggregator::new(config.clone());
    for m in mem.replay() {
        agg.apply(m.clone(), now_unix_ms());
    }
    let (watch_tx, watch_rx) = watch::channel(agg.render(now_unix_ms()));
    let (stop_tx, thread) = spawn_publisher(sink_factory(config), watch_rx);

    let (net_tx, mut net_rx) = unbounded_channel::<Message>();
    let mut conns: JoinSet<()> = JoinSet::new();
    let mut ticker = tokio::time::interval(RENDER_TICK);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    let next = loop {
        tokio::select! {
            _ = shutdown.cancelled() => break Next::Shutdown,
            _ = ticker.tick() => {
                watch_tx.send_replace(agg.render(now_unix_ms()));
            }
            conn = listener.accept() => match conn {
                Ok(stream) => { conns.spawn(serve_connection(stream, net_tx.clone())); }
                Err(e) => {
                    warn!("accept failed: {e}");
                    break Next::Reelect;
                }
            },
            Some(msg) = net_rx.recv() => agg.apply(msg, now_unix_ms()),
            msg = local_rx.recv() => {
                let Some(msg) = msg else { break Next::Shutdown };
                mem.note(&msg);
                agg.apply(msg, now_unix_ms());
            }
            Some(_) = conns.join_next() => {}
        }
    };

    // Drop connections and the listener first so followers re-elect right away.
    conns.shutdown().await;
    drop(listener);
    let _ = stop_tx.send(());
    let _ = tokio::task::spawn_blocking(move || thread.join()).await;
    next
}

async fn serve_connection(stream: Stream, tx: UnboundedSender<Message>) {
    let mut reader = BufReader::new(stream);
    let mut seen: HashSet<String> = HashSet::new();
    let mut line = Vec::new();
    loop {
        line.clear();
        // `take` bounds the buffer: a line may be at most MAX_LINE_BYTES long.
        match (&mut reader).take(MAX_LINE_BYTES + 1).read_until(b'\n', &mut line).await {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        if line.last() != Some(&b'\n') && line.len() as u64 > MAX_LINE_BYTES {
            warn!("peer line exceeds {MAX_LINE_BYTES} bytes; dropping connection");
            break;
        }
        let text = String::from_utf8_lossy(&line);
        match decode(&text) {
            Some(msg) => {
                match &msg {
                    Message::Hello { protocol, window_id, .. } => {
                        if *protocol != PROTOCOL_VERSION {
                            warn!("peer protocol {protocol} differs from {PROTOCOL_VERSION}; accepting");
                        }
                        seen.insert(window_id.clone());
                    }
                    Message::Activity { window_id, .. } => {
                        seen.insert(window_id.clone());
                    }
                    Message::Bye { window_id } => {
                        seen.remove(window_id);
                    }
                    Message::Git { .. } => {}
                }
                if tx.send(msg).is_err() {
                    return;
                }
            }
            None => warn!("ignoring undecodable line from peer"),
        }
    }
    debug!("peer disconnected; removing {} window(s)", seen.len());
    for window_id in seen {
        let _ = tx.send(Message::Bye { window_id });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg_kind(m: &Message) -> &'static str {
        match m {
            Message::Hello { .. } => "hello",
            Message::Git { .. } => "git",
            Message::Activity { .. } => "activity",
            Message::Bye { .. } => "bye",
        }
    }

    #[test]
    fn remembered_replays_git() {
        let mut mem = Remembered::default();
        mem.note(&Message::Activity {
            window_id: "a".into(),
            file_name: None,
            language_id: None,
            at_unix_ms: 0,
            file_path: None,
            line: None,
            column: None,
            line_count: None,
        });
        mem.note(&Message::Git {
            window_id: "a".into(),
            branch: Some("main".into()),
            repository_url: None,
        });
        mem.note(&Message::Hello {
            protocol: PROTOCOL_VERSION,
            window_id: "a".into(),
            workspace_name: "p".into(),
            workspace_path: "/p".into(),
            session_start_unix_ms: 0,
            display_options: None,
        });
        let kinds: Vec<_> = mem.replay().map(msg_kind).collect();
        assert_eq!(kinds, ["hello", "git", "activity"]);
        mem.note(&Message::Bye { window_id: "a".into() });
        assert_eq!(mem.replay().count(), 0);
    }
}
