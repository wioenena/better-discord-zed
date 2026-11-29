# better-discord Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Zed extension + native LSP server that shows accurate Discord Rich Presence across all Zed windows, with a single leader process owning the Discord connection and a single tick-based idle decision.

**Architecture:** Cargo workspace with `extension/` (WASM, launches the server) and `server/` (native). Every server process speaks LSP to Zed and elects a leader over a local socket; followers forward `Message`s to the leader; the leader's `Aggregator` renders one `Presence` per second and a `Publisher` sends it to Discord with throttling and reconnect.

**Tech Stack:** Rust 1.100 (stable), `zed_extension_api` (latest), `tower-lsp` 0.20, `tokio` (full), `interprocess` (tokio local sockets), `discord-rich-presence`, `serde`/`serde_json`, `regex`, `uuid` (v4), `anyhow`, `tokio-util` (`CancellationToken`), `rand`, `tracing` → stderr. Exact versions: builder picks latest compatible.

**Spec:** `docs/superpowers/specs/2026-11-30-zed-discord-presence-design.md` (read it; this plan argues from it).

## Global Constraints

- Language server id / settings key: `better-discord`. Server binary name: `better-discord-server`. Extension id: `better-discord`.
- Extension target: `wasm32-wasip2`. Server targets Windows (primary), macOS, Linux.
- No code copied from xhyrom/zed-discord-presence (GPL-3). Only `assets/icons/*.png`, `assets/languages.json`, `assets/LICENSE`, `assets/NOTICE.md` are copied unchanged (MIT, from vscord). Reference clone: `C:\Users\wioen\AppData\Local\Temp\claude\b727479cb6739421\68b53560-6901-48f2-b2b2-dabb38d5b3d5\scratchpad\ref`.
- Defaults: `idle_timeout_secs = 300`, `idle_action = "show_idle"`, `show_file_name = true`, `show_workspace = true`, `base_icons_url = "https://raw.githubusercontent.com/xhyrom/zed-discord-presence/main/assets/icons/"`.
- Timing: aggregator tick 1 s; Discord min send interval 2 s (newest wins); reconnect backoff 1 s doubling to 30 s cap; parent-process watchdog every 5 s.
- All timestamps are Unix **milliseconds** (`i64`). Field `session_start_unix_ms` replaces the spec's `session_start_unix`.
- Socket name: env `BETTER_DISCORD_SOCKET` if set, else `better-discord-<username>`.
- `PROTOCOL_VERSION = 1`.
- Logging only to stderr (stdout is the LSP channel — never `println!` in the server).
- Every task ends with `cargo test -p better-discord-server` (and `cargo clippy --workspace -- -D warnings` where server code changed) green.

## Review Focus

1. Discord not running when Zed starts, launched later → presence must appear without restarting Zed. (Task 5: `publisher_connects_after_discord_appears`.)
2. Paths with spaces / non-ASCII (`file:///C:/Users/wioen/Masa%C3%BCst%C3%BC/proje%20x/ğüş.rs`) → file name shown decoded (`ğüş.rs`). (Task 3: `file_name_from_uri_decodes`.)
3. Discord rejects `details`/`state` outside 2..=128 chars → long names truncated to 128 chars (char-safe, with `…`), never sent shorter than 2. (Task 4: `render_truncates_long_fields`.)
4. Malformed or unknown-type line from a follower of another version → leader ignores that line and keeps the connection. (Task 6: `leader_ignores_garbage_line`.)
5. Leader window closes while a follower is active → follower becomes leader and presence reappears with the same file within ~3 s. (Task 6: `follower_promotes_when_leader_dies`.)

---

### Task 1: Workspace scaffold, Zed extension crate, assets

**Files:**
- Create: `Cargo.toml` (workspace: members `extension`, `server`; `resolver = "2"`), `.gitignore` (`target/`, `*.wasm`), `extension.toml`, `extension/Cargo.toml`, `extension/src/lib.rs`, `server/Cargo.toml`, `server/src/main.rs` (placeholder `fn main() {}`), `rust-toolchain.toml` is NOT added.
- Copy: `assets/icons/*.png`, `assets/languages.json`, `assets/LICENSE`, `assets/NOTICE.md` from the reference clone.
- Create: `LICENSE` (MIT, copyright "2026 wioenena").

**Interfaces:**
- Produces: `extension.toml` with `[language_servers.better-discord]`, `name = "Better Discord Presence"`, `languages = [...]`.

- [ ] **Step 1:** `rustup target add wasm32-wasip2`.
- [ ] **Step 2:** Write `extension.toml` (`id = "better-discord"`, `schema_version = 1`, version `0.1.0`, authors `["wioenena"]`). Languages: Zed built-ins (Rust, TypeScript, TSX, JavaScript, JSDoc, Python, Go, Go Mod, Go Work, C, C++, CSS, JSON, JSONC, YAML, TOML, Markdown, Markdown-Inline, HTML, Shell Script, Plain Text, Diff, Regex, Git Commit) plus the extension-language names from the reference `extension.toml` (copy the names list, it is data, not code). Deduplicate.
- [ ] **Step 3:** Implement `extension/src/lib.rs`: `struct BetterDiscord;` implementing `zed::Extension` with
  - `language_server_command`: binary = `LspSettings::for_worktree("better-discord", wt)?.binary.and_then(|b| b.path)`, else `wt.which("better-discord-server")`, else `Err("better-discord-server not found. Install it with `cargo install --path server` or set lsp.better-discord.binary.path")`. Args/env from `binary.arguments` / `wt.shell_env()`.
  - `language_server_initialization_options`: returns `LspSettings::for_worktree("better-discord", wt)?.initialization_options`.
  - `zed::register_extension!(BetterDiscord);` `crate-type = ["cdylib"]`.
- [ ] **Step 4:** Verify: `cargo build -p better_discord --target wasm32-wasip2` succeeds; `cargo build -p better-discord-server` succeeds.
- [ ] **Step 5:** Commit `chore: scaffold workspace, zed extension and assets`.

---

### Task 2: Protocol, config, icon resolution (pure modules)

**Files:**
- Create: `server/src/protocol.rs`, `server/src/config.rs`, `server/src/icons.rs`, `server/build.rs` (emits list of icon names from `../assets/icons` into `OUT_DIR/icon_names.rs` as `pub const ICON_NAMES: &[&str]`), `server/src/lib.rs` (declares modules; `main.rs` uses the lib).

**Interfaces — Produces:**
```rust
// protocol.rs
pub const PROTOCOL_VERSION: u32 = 1;
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Message {
    Hello { protocol: u32, window_id: String, workspace_name: String, workspace_path: String, session_start_unix_ms: i64 },
    Activity { window_id: String, file_name: Option<String>, language_id: Option<String>, at_unix_ms: i64 },
    Bye { window_id: String },
}
pub fn encode(msg: &Message) -> String;              // JSON + "\n"
pub fn decode(line: &str) -> Option<Message>;        // None on garbage / unknown type

// config.rs
#[derive(Debug, Clone, PartialEq)] pub enum IdleAction { ShowIdle, Clear }
#[derive(Debug, Clone, PartialEq)]
pub struct Config { pub application_id: Option<String>, pub idle_timeout: Duration, pub idle_action: IdleAction,
                    pub show_file_name: bool, pub show_workspace: bool, pub base_icons_url: String }
impl Default for Config { /* Global Constraints defaults, application_id None */ }
impl Config { pub fn from_init_options(v: Option<&serde_json::Value>) -> Config; } // unknown/invalid fields → default for that field

// icons.rs
pub fn icon_key(file_name: &str, language_id: Option<&str>) -> String;
pub fn icon_url(base: &str, key: &str) -> String;   // joins with exactly one '/', appends ".png"
pub fn language_display(language_id: Option<&str>, key: &str) -> String; // "rust" -> "Rust"; None -> key capitalised
```
`icon_key` order: inspect `assets/languages.json` format (exact filenames, `regex:` keys, extension keys such as `.rs`) and match file name against it (exact → regex → longest extension); then lower-cased `language_id` if in `ICON_NAMES`; else `"text"`. Compile regexes once (`LazyLock`), case-insensitive.

- [ ] **Step 1: Failing tests** (in each module's `#[cfg(test)]`):
  - `encode_decode_roundtrip` for all three variants; `encode` ends with `'\n'`.
  - `decode_rejects_garbage`: `decode("not json")`, `decode(r#"{"type":"nope"}"#)` → `None`.
  - `decode_ignores_unknown_fields`: Hello JSON with extra `"foo":1` decodes.
  - `config_defaults_when_none`: `Config::from_init_options(None) == Config::default()`; timeout 300 s.
  - `config_parses_all_fields`: `{"application_id":"123","idle_timeout_secs":60,"idle_action":"clear","show_file_name":false,"show_workspace":false,"base_icons_url":"https://x/"}`.
  - `config_invalid_values_fall_back`: `{"idle_action":"weird","idle_timeout_secs":"abc"}` → ShowIdle, 300 s.
  - `icon_key_by_extension`: `("main.rs", None) == "rust"`; `("index.ts", Some("typescript")) == "typescript"`.
  - `icon_key_by_exact_name`: `("package.json", None) == "npm"`; `("Cargo.toml", None)` == whatever languages.json maps (assert `"cargo"` if the map has it — check the file).
  - `icon_key_fallback_text`: `("weird.zzzz", None) == "text"`.
  - `icon_url_joins`: base with and without trailing `/` both give `"https://x/rust.png"`.
- [ ] **Step 2:** Run `cargo test -p better-discord-server` → FAIL (not defined).
- [ ] **Step 3:** Implement the signatures above.
- [ ] **Step 4:** Run tests → PASS; clippy clean.
- [ ] **Step 5:** Commit `feat(server): protocol, config and icon resolution`.

---

### Task 3: LSP front-end emitting local Messages (+ signal spike)

**Files:**
- Create: `server/src/lsp.rs`, `server/src/util.rs`
- Modify: `server/src/main.rs`

**Interfaces:**
- Consumes: `Message`, `Config`.
- Produces:
```rust
// util.rs
pub fn now_unix_ms() -> i64;
pub fn file_name_from_uri(uri: &Url) -> Option<String>;   // percent-decoded last path segment
pub fn workspace_from_init(params: &InitializeParams) -> (String /*name*/, String /*path*/); // workspace_folders[0] → root_uri → ("Zed","")
// lsp.rs
pub struct InitInfo { pub window_id: String, pub config: Config, pub parent_pid: Option<u32>, pub hello: Message }
pub struct Backend { /* client, tx, language cache */ }
impl Backend { pub fn new(client: Client, tx: UnboundedSender<Message>, init_tx: oneshot::Sender<InitInfo>) -> Self; }
```
Behaviour: `initialize` builds `window_id` (uuid v4), `Config::from_init_options`, sends `InitInfo` on `init_tx` (once), sends `Hello` on `tx`, advertises `text_document_sync` (open/close, INCREMENTAL change, save), `document_highlight_provider`, `hover_provider`. `did_open` caches `language_id` per URI. `did_open`/`did_change`/`did_save`/`document_highlight`/`hover` → `Activity{file_name, language_id (from cache), at_unix_ms: now}`; `did_close` → `Activity{file_name: None, language_id: None, ..}`. `document_highlight` returns `Ok(None)`, `hover` returns `Ok(None)`. `shutdown` sends `Bye`. Every handled method logs `debug!(method, uri)`.
`main.rs` (temporary for this task): init tracing to stderr (env `BETTER_DISCORD_LOG`, default `info`, this task `debug`), run tower-lsp on stdio, spawn a task that logs every received `Message` at `info`.

- [ ] **Step 1: Failing tests** in `util.rs`:
  - `file_name_from_uri_decodes`: `file:///C:/Users/wioen/Masa%C3%BCst%C3%BC/proje%20x/%C4%9F%C3%BC%C5%9F.rs` → `"ğüş.rs"`.
  - `file_name_from_uri_unix`: `file:///home/a/b/main.rs` → `"main.rs"`.
  - `workspace_from_init_prefers_folders`: folders `[file:///C:/code/proj]` + root_uri other → `("proj", <path of C:/code/proj>)`; no folders/root → `("Zed","")`.
- [ ] **Step 2:** Run → FAIL.
- [ ] **Step 3:** Implement util + lsp + temporary main.
- [ ] **Step 4:** Tests PASS; `cargo install --path server` succeeds.
- [ ] **Step 5:** Commit `feat(server): LSP front-end emitting activity messages`.
- [ ] **Step 6 (MANUAL CHECKPOINT — supervisor + user):** Install the dev extension in Zed (Extensions → Install Dev Extension → repo root), open a project, and in Zed's LSP log for `better-discord` record which methods arrive on: typing, cursor move with keyboard, mouse click, switching tabs between two already-open files, hover, switching Zed windows. Supervisor amends Task 7 if extra signals are needed (spec §7.4). Do not start Task 7 before this.

---

### Task 4: Aggregator (single source of truth)

**Files:** Create `server/src/aggregator.rs`

**Interfaces:**
- Consumes: `Message`, `Config`, `icon_key`, `icon_url`, `language_display`.
- Produces:
```rust
#[derive(Debug, Clone, PartialEq)]
pub struct Presence { pub details: Option<String>, pub state: Option<String>,
  pub large_image: Option<String>, pub large_text: Option<String>,
  pub small_image: Option<String>, pub small_text: Option<String>, pub start_unix_ms: i64 }
pub struct Aggregator { /* config, windows: HashMap<String, WindowState> */ }
impl Aggregator {
  pub fn new(config: Config) -> Self;
  pub fn apply(&mut self, msg: Message, now_ms: i64);
  pub fn render(&self, now_ms: i64) -> Option<Presence>;
  pub fn window_count(&self) -> usize;
}
```
Rules (spec §5.5, §5.8): `Hello` inserts/updates a window with `last_activity = now_ms`. `Activity` for unknown window is ignored; with `file_name: None` refreshes `last_activity` only. `Bye` removes. Displayed = max `last_activity`. Idle when `now - max >= idle_timeout`. Strings: active details `Editing {file}` (or `In Zed` if no file / `show_file_name=false`); state `Workspace: {name}` unless `show_workspace=false`; large = language icon + `language_display`, small = `zed.png` + `Zed`. Idle (ShowIdle): details `Idle`, state as active, large `zed.png`/`Zed`, small `idle.png`/`Idle`. Idle+Clear or no windows → `None`. `start_unix_ms` = displayed window's `session_start_unix_ms`. details/state: truncate to 128 chars (127 + `…`); a field shorter than 2 chars becomes `None`.

- [ ] **Step 1: Failing tests** (helper `hello(id, ws, start)` and `act(id, file, lang, at)`, `Config::default()` with `base_icons_url = "https://i/"`):
  - `no_windows_renders_none`.
  - `active_presence_fields`: hello("a","proj",1000) + act("a","main.rs","rust",2000); render(3000) == `Presence{details:"Editing main.rs", state:"Workspace: proj", large_image:"https://i/rust.png", large_text:"Rust", small_image:"https://i/zed.png", small_text:"Zed", start_unix_ms:1000}`.
  - `idle_after_timeout`: act at 0; render(299_999) active; render(300_000) details `Idle`, small_image `https://i/idle.png`, start still 1000.
  - `activity_in_other_window_prevents_idle`: windows a,b; a active at 0, b active at 200_000; render(350_000) not idle and shows b's file.
  - `most_recent_window_wins`: then a acts at 360_000 → shows a.
  - `idle_clear_action_renders_none`.
  - `bye_removes_window_and_last_clears`.
  - `unknown_window_activity_ignored`.
  - `close_keeps_last_file`: act(file None) after act("x.rs") keeps `Editing x.rs` and refreshes idle timer.
  - `render_truncates_long_fields`: 300-char file name → details len (chars) == 128, ends with `…`.
  - `hide_options`: show_file_name=false → `In Zed`; show_workspace=false → state None.
- [ ] **Step 2:** Run → FAIL.  - [ ] **Step 3:** Implement.  - [ ] **Step 4:** PASS + clippy.
- [ ] **Step 5:** Commit `feat(server): presence aggregator with tick-based idle`.

---

### Task 5: Publisher (throttle, reconnect) and Discord sink

**Files:** Create `server/src/publisher.rs`, `server/src/discord.rs`

**Interfaces:**
- Consumes: `Presence`.
- Produces:
```rust
// publisher.rs
pub trait PresenceSink: Send {
  fn connect(&mut self) -> anyhow::Result<()>;
  fn set(&mut self, p: &Presence) -> anyhow::Result<()>;
  fn clear(&mut self) -> anyhow::Result<()>;
  fn close(&mut self);
}
pub struct Publisher<S: PresenceSink> { /* sink, connected, last_sent: Option<Option<Presence>>, last_send_at, next_retry_at, backoff */ }
impl<S: PresenceSink> Publisher<S> {
  pub fn new(sink: S) -> Self;
  pub fn tick(&mut self, desired: Option<Presence>, now: Instant);   // desired None = clear
  pub fn shutdown(&mut self);                                        // clear (best effort) + close
  pub fn is_connected(&self) -> bool;
}
// discord.rs
pub struct DiscordSink { /* app_id, Option<DiscordIpcClient> */ }
impl DiscordSink { pub fn new(application_id: String) -> Self; }
impl PresenceSink for DiscordSink { ... }   // set(): Activity with details/state/assets/timestamps.start(start_unix_ms)
```
`tick` logic: if disconnected and `now >= next_retry_at` → `connect()`; on failure backoff 1→2→4…→30 s; on success reset backoff and force resend (`last_sent = None`). If connected and `desired != last_sent` and `now - last_send_at >= 2 s` → send (`set` or `clear`); on error → disconnected, `close()`, schedule retry at backoff. Never sends more than once per 2 s.

- [ ] **Step 1: Failing tests** with `FakeSink { fail_connects: u32, fail_next_set: bool, log: Arc<Mutex<Vec<String>>> }` (log entries `"connect"`, `"set:<details>"`, `"clear"`, `"close"`) and a manual `Instant` base `t0 + Duration`:
  - `sends_on_first_tick_after_connect`.
  - `does_not_resend_identical`.
  - `throttles_to_one_send_per_2s`: three different presences at t0, t0+0.5 s, t0+1 s → only first sent; at t0+2 s the third is sent (newest wins), second never.
  - `publisher_connects_after_discord_appears`: fail_connects=3 → retries at t0, +1 s, +3 s, +7 s; 4th attempt succeeds and presence is sent.
  - `backoff_caps_at_30s`.
  - `set_error_triggers_reconnect_and_resend`: after failure, the next successful connect resends the current presence.
  - `none_clears`: desired None after a set → `"clear"`.
  - `shutdown_clears_and_closes`.
- [ ] **Step 2:** FAIL.  - [ ] **Step 3:** Implement publisher; then `DiscordSink` (not unit-tested; compile only).  - [ ] **Step 4:** PASS + clippy.
- [ ] **Step 5:** Commit `feat(server): throttled reconnecting presence publisher`.

---

### Task 6: Leader election and node

**Files:** Create `server/src/election.rs`, `server/src/node.rs`; Test: `server/tests/node.rs`

**Interfaces:**
- Consumes: `Message`, `encode/decode`, `Aggregator`, `Publisher`, `PresenceSink`, `Config`.
- Produces:
```rust
// election.rs
pub fn socket_name() -> String;   // BETTER_DISCORD_SOCKET or "better-discord-<username>" (username via env USERNAME / USER, sanitized to [A-Za-z0-9_-])
pub enum Role { Leader(Listener), Follower(Connection) }  // interprocess tokio local socket types (wrap if needed)
pub async fn elect(name: &str) -> std::io::Result<Role>;   // try bind; on AddrInUse try connect; on Unix, if connect is refused, remove stale socket and bind
// node.rs
pub type SinkFactory = Arc<dyn Fn(&Config) -> Box<dyn PresenceSink> + Send + Sync>;
pub async fn run_node(socket: String, config: Config, local_rx: UnboundedReceiver<Message>, sink_factory: SinkFactory, shutdown: CancellationToken);
```
`run_node` loop: remember own last `Hello` and last `Activity`. `elect`:
- **Leader:** owns `Aggregator::new(config)` and `Publisher::new(sink_factory(&config))` (publisher runs on a dedicated `std::thread`, fed latest `Option<Presence>` via `tokio::sync::watch`; the thread ticks every 250 ms). Accept connections; each connection reads lines, `decode` → `apply` (garbage lines: `warn!` and continue); on disconnect applies `Bye` for every window_id seen on that connection. Own `local_rx` messages applied directly. Hello with `protocol != PROTOCOL_VERSION` → `warn!` and accept. Every 1 s: `watch.send(aggregator.render(now))`. On `shutdown`: publisher `shutdown()`, return.
- **Follower:** send own last `Hello` (and last `Activity`, if any) first, then forward each `local_rx` message as `encode`d line. If the connection breaks: sleep random 50–300 ms, loop back to `elect`.
- Box<dyn PresenceSink> must itself implement `PresenceSink` (blanket impl) so `Publisher<Box<dyn PresenceSink>>` works.

- [ ] **Step 1: Failing tests** in `server/tests/node.rs` (each test uses unique `socket = format!("bd-test-{}", uuid)`, a `RecordingSink` that pushes every `set` presence's details into `Arc<Mutex<Vec<String>>>` and always connects; poll with timeout ≤ 5 s):
  - `single_node_publishes_its_activity`: Hello + Activity("main.rs") → recorded `Editing main.rs`.
  - `follower_activity_reaches_leader`: node A (leader) then node B; B sends Activity("b.rs") later than A's → leader sink records `Editing b.rs`; only A's sink is ever connected (B's factory never called).
  - `follower_promotes_when_leader_dies`: cancel A's token; within 3 s B's sink records `Editing b.rs`.
  - `leader_ignores_garbage_line`: raw client connects to socket, writes `"garbage\n"` then a valid Hello+Activity → recorded.
  - `disconnect_removes_follower_window`: B dies → leader presence falls back to A's file.
  - (unit, `election.rs`) `socket_name_respects_env` and `#[cfg(unix)] stale_socket_is_reclaimed`.
- [ ] **Step 2:** FAIL.  - [ ] **Step 3:** Implement.  - [ ] **Step 4:** PASS (run 3× to check flakiness: `cargo test -p better-discord-server --test node` ×3) + clippy.
- [ ] **Step 5:** Commit `feat(server): leader election and presence node`.

---

### Task 7: Wire main, lifecycle, README

**Files:** Modify `server/src/main.rs`, `server/src/lsp.rs`; Create `server/src/watchdog.rs`, `README.md`

**Interfaces:**
- Consumes: everything above.
- Produces: `pub fn spawn_parent_watchdog(pid: u32, token: CancellationToken)` (checks every 5 s; process liveness via `sysinfo` or platform API; cancels when gone).

Wiring: main creates `tx/rx` and `init` oneshot, starts tower-lsp; on `InitInfo`: if `config.application_id` is `None` → `client.log_message(ERROR, "better-discord: set lsp.better-discord.initialization_options.application_id")` and do not start the node (keep serving LSP); else spawn `run_node(socket_name(), config, rx, discord factory, token)` and the watchdog if `parent_pid` is `Some`. LSP `exit` / stdin EOF (server future returns) / watchdog → cancel token, wait for node to finish (≤ 2 s), `std::process::exit(0)`. Apply any extra activity signals found in the Task 3 checkpoint. Default log level back to `info`.

README (English): what it is, why (accurate idle across windows), install (`cargo install --path server`, Zed → Install Dev Extension), create Discord application → copy Application ID, settings snippet from spec §5.7, troubleshooting (Zed LSP log, `BETTER_DISCORD_LOG=debug`), icon credits (vscord, MIT).

- [ ] **Step 1: Failing test** `watchdog_fires_for_dead_pid`: spawn a short-lived child (`cmd /C exit` on Windows, `true` elsewhere), wait for it, run watchdog with a 100 ms test interval (make interval a parameter of an inner fn) → token cancelled within 1 s. `watchdog_keeps_alive_for_self`: own pid → not cancelled after 300 ms.
- [ ] **Step 2:** FAIL. - [ ] **Step 3:** Implement watchdog + wiring + README. - [ ] **Step 4:** All tests PASS, clippy clean, `cargo build -p better_discord --target wasm32-wasip2` OK, `cargo install --path server` OK.
- [ ] **Step 5:** Commit `feat(server): wire node, lifecycle and watchdog; add README`.
- [ ] **Step 6 (MANUAL E2E — supervisor + user):** With the user's Application ID: two Zed windows, work >10 min switching between them → never shows Idle while working; stop touching Zed 5 min → Idle; quit Discord and restart it → presence returns; close the leader window → presence continues from the other window; quit Zed → presence cleared and no `better-discord-server` processes remain (`Get-Process better-discord-server`).
