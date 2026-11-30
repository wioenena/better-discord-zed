use better_discord_server::config::Config;
use better_discord_server::election::{elect, Role};
use better_discord_server::node::{run_node, SinkFactory};
use better_discord_server::presence::Presence;
use better_discord_server::protocol::{encode, Message, PROTOCOL_VERSION};
use better_discord_server::publisher::PresenceSink;
use interprocess::local_socket::tokio::{prelude::*, Stream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc::{unbounded_channel, UnboundedSender};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

struct RecordingSink {
    rec: Arc<Mutex<Vec<String>>>,
}

impl PresenceSink for RecordingSink {
    fn connect(&mut self) -> anyhow::Result<()> {
        Ok(())
    }
    fn set(&mut self, p: &Presence) -> anyhow::Result<()> {
        self.rec.lock().unwrap().push(p.details.clone().unwrap_or_default());
        Ok(())
    }
    fn clear(&mut self) -> anyhow::Result<()> {
        Ok(())
    }
    fn close(&mut self) {}
}

struct TestNode {
    tx: UnboundedSender<Message>,
    token: CancellationToken,
    handle: JoinHandle<()>,
    rec: Arc<Mutex<Vec<String>>>,
    sinks_created: Arc<AtomicUsize>,
}

fn unique_socket() -> String {
    format!("bd-test-{}", uuid::Uuid::new_v4())
}

fn spawn_node(socket: &str) -> TestNode {
    spawn_node_with(socket, Config::default())
}

fn spawn_node_with(socket: &str, config: Config) -> TestNode {
    let (tx, rx) = unbounded_channel();
    let token = CancellationToken::new();
    let rec = Arc::new(Mutex::new(Vec::new()));
    let sinks_created = Arc::new(AtomicUsize::new(0));
    let (r, c) = (rec.clone(), sinks_created.clone());
    let factory: SinkFactory = Arc::new(move |_cfg: &Config| {
        c.fetch_add(1, Ordering::SeqCst);
        Box::new(RecordingSink { rec: r.clone() }) as Box<dyn PresenceSink>
    });
    let handle = tokio::spawn(run_node(socket.to_string(), config, rx, factory, token.clone()));
    TestNode { tx, token, handle, rec, sinks_created }
}

fn hello(id: &str) -> Message {
    Message::Hello {
        protocol: PROTOCOL_VERSION,
        window_id: id.into(),
        workspace_name: "proj".into(),
        workspace_path: "C:/proj".into(),
        session_start_unix_ms: 1_700_000_000_000,
        display_options: None,
    }
}

fn activity(id: &str, file: &str) -> Message {
    Message::Activity {
        window_id: id.into(),
        file_name: Some(file.into()),
        language_id: Some("rust".into()),
        at_unix_ms: 0,
        file_path: None,
        line: None,
        column: None,
        line_count: None,
    }
}

async fn wait_until(what: &str, timeout: Duration, mut f: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + timeout;
    while !f() {
        assert!(tokio::time::Instant::now() < deadline, "timed out waiting for: {what}");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

fn has(rec: &Arc<Mutex<Vec<String>>>, s: &str) -> bool {
    rec.lock().unwrap().iter().any(|d| d == s)
}

fn last_is(rec: &Arc<Mutex<Vec<String>>>, s: &str) -> bool {
    rec.lock().unwrap().last().is_some_and(|d| d == s)
}

const T5: Duration = Duration::from_secs(5);

#[tokio::test]
async fn single_node_publishes_its_activity() {
    let sock = unique_socket();
    let a = spawn_node(&sock);
    a.tx.send(hello("a")).unwrap();
    a.tx.send(activity("a", "main.rs")).unwrap();
    wait_until("Editing main.rs", T5, || has(&a.rec, "Editing main.rs")).await;
    a.token.cancel();
    tokio::time::timeout(Duration::from_secs(2), a.handle).await.expect("run_node returns promptly").unwrap();
}

#[tokio::test]
async fn follower_activity_reaches_leader() {
    let sock = unique_socket();
    let a = spawn_node(&sock);
    a.tx.send(hello("a")).unwrap();
    a.tx.send(activity("a", "a.rs")).unwrap();
    wait_until("Editing a.rs", T5, || has(&a.rec, "Editing a.rs")).await;

    let b = spawn_node(&sock);
    b.tx.send(hello("b")).unwrap();
    b.tx.send(activity("b", "b.rs")).unwrap();
    wait_until("leader records Editing b.rs", T5, || has(&a.rec, "Editing b.rs")).await;

    assert_eq!(a.sinks_created.load(Ordering::SeqCst), 1);
    assert_eq!(b.sinks_created.load(Ordering::SeqCst), 0);
    assert!(b.rec.lock().unwrap().is_empty());
    a.token.cancel();
    b.token.cancel();
    tokio::time::timeout(Duration::from_secs(2), b.handle).await.expect("follower returns promptly").unwrap();
    tokio::time::timeout(Duration::from_secs(2), a.handle).await.expect("leader returns promptly").unwrap();
}

#[tokio::test]
async fn follower_promotes_when_leader_dies() {
    let sock = unique_socket();
    let a = spawn_node(&sock);
    a.tx.send(hello("a")).unwrap();
    a.tx.send(activity("a", "a.rs")).unwrap();
    wait_until("a leads", T5, || has(&a.rec, "Editing a.rs")).await;

    let b = spawn_node(&sock);
    b.tx.send(hello("b")).unwrap();
    b.tx.send(activity("b", "b.rs")).unwrap();
    wait_until("b forwarded", T5, || has(&a.rec, "Editing b.rs")).await;

    a.token.cancel();
    tokio::time::timeout(Duration::from_secs(2), a.handle).await.expect("leader returns promptly").unwrap();
    wait_until("b promoted and publishes", Duration::from_secs(3), || has(&b.rec, "Editing b.rs")).await;
    assert_eq!(b.sinks_created.load(Ordering::SeqCst), 1);
    b.token.cancel();
    tokio::time::timeout(Duration::from_secs(2), b.handle).await.expect("returns promptly").unwrap();
}

#[tokio::test]
async fn leader_ignores_garbage_line() {
    let sock = unique_socket();
    let a = spawn_node(&sock);
    a.tx.send(hello("a")).unwrap();
    // Make sure the leader is listening before connecting a raw client.
    wait_until("a leads", T5, || a.sinks_created.load(Ordering::SeqCst) == 1).await;

    let name = better_discord_server::election::to_name(&sock).unwrap();
    let mut raw = Stream::connect(name).await.unwrap();
    raw.write_all(b"garbage\n").await.unwrap();
    raw.write_all(encode(&hello("raw")).as_bytes()).await.unwrap();
    raw.write_all(encode(&activity("raw", "raw.rs")).as_bytes()).await.unwrap();
    raw.flush().await.unwrap();
    wait_until("Editing raw.rs", T5, || has(&a.rec, "Editing raw.rs")).await;
    a.token.cancel();
    tokio::time::timeout(Duration::from_secs(2), a.handle).await.expect("returns promptly").unwrap();
}

#[tokio::test]
async fn disconnect_removes_follower_window() {
    let sock = unique_socket();
    let a = spawn_node(&sock);
    a.tx.send(hello("a")).unwrap();
    a.tx.send(activity("a", "a.rs")).unwrap();
    wait_until("Editing a.rs", T5, || has(&a.rec, "Editing a.rs")).await;

    let b = spawn_node(&sock);
    b.tx.send(hello("b")).unwrap();
    b.tx.send(activity("b", "b.rs")).unwrap();
    wait_until("Editing b.rs", T5, || has(&a.rec, "Editing b.rs")).await;

    b.token.cancel();
    wait_until("falls back to a.rs", T5, || last_is(&a.rec, "Editing a.rs") && has(&a.rec, "Editing b.rs")).await;
    a.token.cancel();
    tokio::time::timeout(Duration::from_secs(2), a.handle).await.expect("returns promptly").unwrap();
}

#[tokio::test]
async fn second_elect_on_same_name_is_follower() {
    let sock = unique_socket();
    let first = elect(&sock).await.unwrap();
    assert!(matches!(first, Role::Leader(_)));
    let second = elect(&sock).await.unwrap();
    assert!(matches!(second, Role::Follower(_)));
}

#[tokio::test]
async fn oversized_line_drops_connection() {
    let sock = unique_socket();
    let a = spawn_node(&sock);
    a.tx.send(hello("a")).unwrap();
    wait_until("a leads", T5, || a.sinks_created.load(Ordering::SeqCst) == 1).await;

    let name = better_discord_server::election::to_name(&sock).unwrap();
    let mut raw = Stream::connect(name).await.unwrap();
    raw.write_all(encode(&hello("raw")).as_bytes()).await.unwrap();
    raw.write_all(encode(&activity("raw", "raw.rs")).as_bytes()).await.unwrap();
    raw.flush().await.unwrap();
    wait_until("Editing raw.rs", T5, || has(&a.rec, "Editing raw.rs")).await;

    // 70 KiB with no newline: the leader must drop this connection.
    let _ = raw.write_all(&vec![b'a'; 70 * 1024]).await;
    let _ = raw.flush().await;
    // The leader closes the socket, which the client observes as EOF/error.
    let mut buf = [0u8; 16];
    let closed = tokio::time::timeout(T5, tokio::io::AsyncReadExt::read(&mut raw, &mut buf))
        .await
        .expect("leader should drop the oversized connection");
    assert!(matches!(closed, Ok(0) | Err(_)));
    // The leader keeps serving other peers.
    let name = better_discord_server::election::to_name(&sock).unwrap();
    let mut raw2 = Stream::connect(name).await.unwrap();
    raw2.write_all(encode(&hello("raw2")).as_bytes()).await.unwrap();
    raw2.write_all(encode(&activity("raw2", "raw2.rs")).as_bytes()).await.unwrap();
    raw2.flush().await.unwrap();
    wait_until("Editing raw2.rs", T5, || has(&a.rec, "Editing raw2.rs")).await;
    a.token.cancel();
    tokio::time::timeout(Duration::from_secs(2), a.handle).await.expect("returns promptly").unwrap();
}

#[tokio::test]
async fn git_message_reaches_leader() {
    let sock = unique_socket();
    let cfg = Config::from_init_options(Some(&serde_json::json!({"details": "on {git_branch}"})));
    let a = spawn_node_with(&sock, cfg);
    a.tx.send(hello("a")).unwrap();
    wait_until("a leads", T5, || a.sinks_created.load(Ordering::SeqCst) == 1).await;

    let name = better_discord_server::election::to_name(&sock).unwrap();
    let mut raw = Stream::connect(name).await.unwrap();
    raw.write_all(encode(&hello("f")).as_bytes()).await.unwrap();
    raw.write_all(
        encode(&Message::Git { window_id: "f".into(), branch: Some("main".into()), repository_url: None })
            .as_bytes(),
    )
    .await
    .unwrap();
    raw.write_all(encode(&activity("f", "f.rs")).as_bytes()).await.unwrap();
    raw.flush().await.unwrap();
    wait_until("on main", T5, || has(&a.rec, "on main")).await;
    a.token.cancel();
    tokio::time::timeout(Duration::from_secs(2), a.handle).await.expect("returns promptly").unwrap();
}
