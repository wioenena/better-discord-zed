# better-discord — Zed Discord Rich Presence (Design)

Date: 2026-11-30
Status: Draft (awaiting approval)

## 1. Intent / Why

The user runs Zed with the existing `xhyrom/zed-discord-presence` extension. After a while
Discord shows Zed as "Idling" even while the user is actively coding: presence is not in sync
with reality.

Root causes found in the upstream code (reference only; we do **not** copy code, upstream is GPL-3):

1. `presence_service.rs:116` creates a **new `IdleManager` on every update**, so previous idle
   timers are never cancelled. Every edit spawns an independent 5-minute timer; the first one
   fires 5 minutes after the first edit regardless of later activity → false "Idle".
2. Only `didOpen/didChange/didSave/documentHighlight` count as activity.
3. **Each Zed window/worktree spawns its own LSP process**, each with its own Discord IPC
   connection using the same app ID. A background window going idle overwrites the
   foreground window's presence.
4. Discord disconnects are only noticed when an update fails; no proactive reconnect.

Goal: a from-scratch extension whose presence **always reflects what the user is doing right now,
across all Zed windows**, with a single place that decides "active vs. idle".

## 2. Goals / Non-goals / Anti-goals

Goals (MVP)
- Show in Discord: current file name, workspace (project) name, language, elapsed time.
- Correct idle: idle only when there has been **no activity in any Zed window** for
  `idle_timeout` (default 300 s). Any activity immediately restores the active presence.
- Multiple Zed windows: exactly one Discord connection; presence shows the most recently
  active window.
- Survive Discord restarts: auto-reconnect and re-send current state.
- Clear presence when the last Zed window closes.
- Basic config through Zed settings.
- Works on Windows (primary — user's platform), macOS and Linux.

- Per-language icons (see §5.9).

Non-goals (MVP; possible later phases)
- Git branch / "View Repository" button. Phase 2.
- Customisable text templates, per-workspace rules/overrides.
- Publishing to the Zed extension registry / GitHub-release auto-download (MVP: dev extension
  + locally installed binary).

Anti-goals (failure even if it "works")
- Showing "Idle" while the user is actively typing/navigating in any window.
- Windows fighting each other (presence flickering between projects).
- Leftover orphan background processes after Zed is fully closed.
- Hitting Discord's rate limit (≈5 `SET_ACTIVITY` per 20 s) and getting updates dropped.

## 3. Constraints

- Zed extensions are Rust → `wasm32-wasip2` (`zed_extension_api`). They cannot open Discord's
  IPC pipe and get no editor events. The only viable channel is a **language server** that Zed
  launches; Zed sends it LSP notifications for files of the languages the extension registers.
- Zed launches **one LSP process per worktree** (per window/project). We cannot control that.
- Zed only starts the LSP for languages listed in `extension.toml`; the list must be broad
  (built-in languages + common extension languages + Plain Text).
- Discord Rich Presence requires an **Application ID** created by the user in the Discord
  Developer Portal (the app name is what Discord shows, e.g. "Playing Zed"). Images are https
  URLs (§5.9), so no Art Asset upload is needed.
- Original code (GPL-3, no reuse).

## 4. Approaches considered

1. **Fork upstream and patch** — fast, but keeps GPL-3 and the per-window-process design, so
   anti-goal "windows fighting" remains.
2. **From scratch, single Discord owner via leader election (chosen by user)** — every LSP
   process tries to become leader by binding a local socket; the leader owns the Discord
   connection and aggregates activity from all windows; followers forward their events to the
   leader. Fixes all four root causes.
3. **Upstream one-line PR** — fixes cause 1 only.

Within approach 2, "leader election among LSP processes" was chosen over "spawn a detached
daemon" because a detached daemon would outlive Zed (anti-goal: orphan processes) and needs
its own lifecycle management. With leader election, when all windows close, all processes exit
and presence is cleared.

## 5. Architecture

Cargo workspace, two crates:

```
better-discord/
  Cargo.toml                (workspace)
  extension.toml            (Zed manifest; languages list; language_servers.better-discord)
  extension/                crate `better_discord` — cdylib, wasm32-wasip2, zed_extension_api
  server/                   crate `better-discord-server` — native binary
```

### 5.1 Zed extension (WASM)
- `language_server_command`: resolve binary in this order:
  1. `lsp.better-discord.binary.path` from Zed settings (`LspSettings::for_worktree`),
  2. `worktree.which("better-discord-server")` (PATH, e.g. after `cargo install --path server`),
  3. error with a clear message telling the user how to install.
- Pass `initialization_options` from settings through unchanged.

### 5.2 Server binary — roles
Each process: speaks LSP to Zed over stdio (tower-lsp or equivalent), and is either
**Leader** or **Follower**.

- On `initialize`, the process gets a `window_id` (random UUID), workspace path + name.
- Election: try to bind local socket name `better-discord-<user-scope>` (`interprocess` crate:
  named pipe on Windows, Unix domain socket elsewhere; stale socket file cleanup on Unix).
  - Bind OK → **Leader**: owns Discord IPC client + aggregator; also feeds its own events
    into the aggregator directly.
  - Bind fails → **Follower**: connect as client, send events as newline-delimited JSON.
- If a follower's connection to the leader breaks (leader window closed), it retries election
  (with small random jitter) and either becomes the new leader or reconnects to whoever won.
  It then re-sends its current state (`Hello` + last `Activity`).

### 5.3 Messages (follower → leader, NDJSON)
```
Hello    { window_id, workspace_name, workspace_path, session_start_unix }
Activity { window_id, file_name, language, at_unix_ms }
Bye      { window_id }
```
Leader treats a dropped connection as `Bye`.

### 5.4 Activity sources (LSP)
Count as activity: `didOpen`, `didChange`, `didSave`, `didClose` (only refreshes timestamp),
`documentHighlight` (fires on cursor movement — capability must be advertised; return empty).
Also advertise `hoverProvider` and treat hover requests as activity (returning `null`) so mouse
reading counts. Language derived from `languageId` in `didOpen` (cached per URI) with a file
extension fallback.

### 5.5 Aggregator (leader) — the single source of truth
State: `windows: Map<window_id, WindowState { workspace, file, language, last_activity, session_start }>`.

- **Displayed window** = window with the greatest `last_activity`.
- **Idle** = `now - max(last_activity) >= idle_timeout`. Evaluated by **one** ticker (every
  1 s) — no per-event timers, so the upstream bug class cannot exist.
- Presence is a pure function `render(state, now, config) -> Option<Presence>`; the ticker
  compares it with the last-sent presence and sends only on change.
- Elapsed timestamp: `session_start` of the displayed window's workspace (stable across idle,
  does not reset on file switch).
- Idle action (config): `show_idle` (default: "Idle" state text, same start time) or `clear`.
- No windows left → clear activity.

### 5.6 Discord sink
- Trait `PresenceSink { set(Presence), clear() }` so aggregator is testable with a fake.
- Real impl wraps `discord-rich-presence` crate on a dedicated task/thread (it's blocking).
- Rate limiting: at most 1 send per 2 s; newest pending presence wins (coalesce).
- Connection loop: if disconnected, retry with backoff 1 s → 30 s cap; on (re)connect, push
  the current presence immediately. A send error marks disconnected.

### 5.7 Configuration (Zed `settings.json`)
```jsonc
"lsp": {
  "better-discord": {
    "binary": { "path": "optional/absolute/path" },
    "initialization_options": {
      "application_id": "REQUIRED",
      "idle_timeout_secs": 300,
      "idle_action": "show_idle",       // or "clear"
      "show_file_name": true,
      "show_workspace": true,
      "base_icons_url": "https://raw.githubusercontent.com/xhyrom/zed-discord-presence/main/assets/icons/"
    }
  }
}
```
The leader's config wins (documented). Missing `application_id` → server logs an error via
`window/logMessage` and stays alive doing nothing (does not crash Zed's LSP).

### 5.8 Presence layout (default)
- details: `Editing main.rs` (or `In Zed` if no file / `show_file_name=false`)
- state: `Workspace: better-discord` (omitted if `show_workspace=false`)
- large image: language icon URL, large text: language name (e.g. `Rust`)
- small image: `zed.png` URL, small text: `Zed`
- idle: large image `zed.png`, small image `idle.png`, details `Idle`, state as above

### 5.9 Icons (user decision: reuse the icons shipped in xhyrom/zed-discord-presence)
- Those icons and `languages.json` originate from vscord and are **MIT** licensed (not GPL), so
  we copy `assets/icons/*.png`, `assets/languages.json`, `assets/LICENSE` and `assets/NOTICE.md`
  into our `assets/` unchanged (keep the MIT notice + attribution to vscord).
- Discord accepts https image URLs. Config `base_icons_url` (default:
  `https://raw.githubusercontent.com/xhyrom/zed-discord-presence/main/assets/icons/`, which
  serves the same files today); once this repo is public, the default switches to our own raw
  URL. Icon URL = `{base_icons_url}/{icon_key}.png`.
- Icon key resolution: `languages.json` (exact filename → key, `regex:` patterns, extension
  entries — builder inspects the file format) applied to the file name; fallback to the
  lower-cased LSP `languageId` if an icon with that name exists (list of available icon names
  embedded at build time); final fallback `text`.
- `languages.json` is embedded via `include_str!`. With icons, no Discord Art Asset upload is
  required — only the Application ID.

## 6. Testing
- Unit: aggregator with injected clock + fake sink — idle after timeout, activity in any window
  cancels idle, most-recent window wins, last window leaving clears, rate-limit coalescing.
- Unit: message (de)serialisation; language detection.
- Integration: two server processes on a test-only socket name — one becomes leader, follower
  events reach leader; killing the leader promotes the follower.
- Manual: dev-install in Zed on Windows, two windows, verify no false idle over >10 minutes of
  work, Discord restart recovery.

## 7. Decisions made after builder review (supervisor's calls)

1. **initialization_options:** the extension implements `language_server_initialization_options`
   and returns `LspSettings::for_worktree("better-discord", wt).initialization_options`. The
   settings key equals the `[language_servers.better-discord]` id in `extension.toml`.
2. **Leader handover:** a brief gap (≤ ~2 s) is acceptable. The new leader connects to Discord
   and immediately sends the current presence (followers re-send `Hello` + last `Activity`);
   no explicit clear on handover.
3. **Process exit:** on stdin EOF or LSP `exit`, the process exits (leader clears presence
   first). Additionally a parent-process watchdog (`processId` from `initialize`, checked every
   5 s) exits if Zed is gone — mainly for Windows.
4. **Activity signals are an assumption to verify:** first implementation task is a short spike
   logging which LSP messages Zed actually sends on typing, cursor move, tab switch, hover, and
   window focus. If tab switches / cursor moves are not covered, add whatever Zed does send
   (e.g. `codeAction`, `inlayHint`, `semanticTokens`, `documentColor` requests — advertise and
   return empty). Correctness goal stands: no false idle while working.
5. **Socket scope:** name includes the OS username (`better-discord-<username>`); tests use an
   override via env var `BETTER_DISCORD_SOCKET`.
6. **Protocol version:** `Hello` carries `protocol: u32`. Leader logs a warning on mismatch and
   ignores unknown fields (serde defaults); no hard rejection.
7. **Languages:** list includes Zed built-ins (Rust, TypeScript, TSX, JavaScript, Python, Go,
   C, C++, JSON, JSONC, YAML, TOML, Markdown, HTML, CSS, Bash, Plain Text, …) plus common
   extension languages. Files in unlisted languages not triggering the server is accepted for MVP.
8. **Worktrees:** each LSP process = one `window_id` entry even if several share a Zed window;
   `session_start` is per workspace path. Accepted.

## 8. Left to the builder
- Exact crates/versions (tower-lsp vs. tower-lsp-server, `interprocess`, `discord-rich-presence`,
  `tokio`), logging (stderr → Zed LSP log).
- Exact `extension.toml` languages list.
- Socket naming per user, stale-socket handling details, jitter values.
- README with setup steps (create Discord app, upload `zed` asset, settings snippet).
