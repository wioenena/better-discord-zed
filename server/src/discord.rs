//! Discord IPC sink backed by `discord-rich-presence`.

use crate::presence::Presence;
use crate::publisher::PresenceSink;
use crate::relay::{relay_exe, RelayClient};
use anyhow::{anyhow, Result};
use discord_rich_presence::activity::{Activity, Assets, Button, Timestamps};
use discord_rich_presence::{DiscordIpc, DiscordIpcClient};
use serde_json::{json, Value};
use tracing::debug;

/// Accepts only a READY dispatch; surfaces Discord's own message otherwise.
fn check_handshake_reply(reply: &Value) -> Result<()> {
    if reply.get("evt").and_then(Value::as_str) == Some("READY") {
        return Ok(());
    }
    let msg = reply
        .get("message")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| reply.to_string());
    Err(anyhow!("discord handshake rejected: {msg}"))
}

type Client = Box<dyn DiscordIpc + Send>;

/// Opens the IPC connection and completes the handshake, closing `c` on failure.
fn handshake(mut c: Client, app_id: &str) -> Result<Client> {
    c.connect_ipc().map_err(|e| anyhow!("discord connect: {e}"))?;
    let reply = c
        .send(json!({ "v": 1, "client_id": app_id }), 0)
        .and_then(|()| c.recv())
        .map_err(|e| anyhow!("discord handshake: {e}"))
        .and_then(|(_, reply)| check_handshake_reply(&reply));
    match reply {
        Ok(()) => Ok(c),
        Err(e) => {
            let _ = c.close();
            Err(e)
        }
    }
}

pub struct DiscordSink {
    app_id: String,
    client: Option<Client>,
}

impl DiscordSink {
    pub fn new(application_id: String) -> Self {
        Self {
            app_id: application_id,
            client: None,
        }
    }

    fn client(&mut self) -> Result<&mut Client> {
        self.client
            .as_mut()
            .ok_or_else(|| anyhow!("not connected to Discord"))
    }
}

impl PresenceSink for DiscordSink {
    /// Connects to Discord directly, else (inside WSL) through the Windows relay.
    fn connect(&mut self) -> Result<()> {
        let native = handshake(Box::new(DiscordIpcClient::new(&self.app_id)), &self.app_id);
        let c = match (native, relay_exe()) {
            (Ok(c), _) => c,
            (Err(e), None) => return Err(e),
            (Err(native_err), Some(exe)) => {
                debug!(%native_err, relay = %exe.display(), "trying discord relay");
                handshake(Box::new(RelayClient::new(&self.app_id, exe)), &self.app_id)
                    .map_err(|e| anyhow!("{e} (via WSL relay; direct: {native_err})"))?
            }
        };
        self.client = Some(c);
        Ok(())
    }

    fn set(&mut self, p: &Presence) -> Result<()> {
        let mut assets = Assets::new();
        if let Some(v) = &p.large_image {
            assets = assets.large_image(v.as_str());
        }
        if let Some(v) = &p.large_text {
            assets = assets.large_text(v.as_str());
        }
        if let Some(v) = &p.small_image {
            assets = assets.small_image(v.as_str());
        }
        if let Some(v) = &p.small_text {
            assets = assets.small_text(v.as_str());
        }
        let mut activity = Activity::new().assets(assets);
        if let Some(start) = p.start_unix_ms {
            activity = activity.timestamps(Timestamps::new().start(start));
        }
        if !p.buttons.is_empty() {
            activity = activity.buttons(
                p.buttons
                    .iter()
                    .take(2)
                    .map(|b| Button::new(&b.label, &b.url))
                    .collect(),
            );
        }
        if let Some(v) = &p.details {
            activity = activity.details(v.as_str());
        }
        if let Some(v) = &p.state {
            activity = activity.state(v.as_str());
        }
        let buttons: Vec<String> = p
            .buttons
            .iter()
            .take(2)
            .map(|b| format!("{} -> {}", b.label, b.url))
            .collect();
        debug!(
            details = ?p.details,
            state = ?p.state,
            large_image = ?p.large_image,
            large_text = ?p.large_text,
            small_image = ?p.small_image,
            small_text = ?p.small_text,
            start_unix_ms = ?p.start_unix_ms,
            buttons = ?buttons,
            "discord set_activity"
        );
        self.client()?
            .set_activity(activity)
            .map_err(|e| anyhow!("set_activity: {e}"))
    }

    fn clear(&mut self) -> Result<()> {
        debug!("discord clear_activity");
        self.client()?
            .clear_activity()
            .map_err(|e| anyhow!("clear_activity: {e}"))
    }

    fn close(&mut self) {
        if let Some(mut c) = self.client.take() {
            let _ = c.close();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ready_is_accepted() {
        assert!(check_handshake_reply(&json!({"cmd":"DISPATCH","evt":"READY"})).is_ok());
    }

    #[test]
    fn error_frame_includes_discord_message() {
        let e = check_handshake_reply(&json!({"code":4000,"message":"Invalid Client ID"})).unwrap_err();
        assert!(e.to_string().contains("Invalid Client ID"), "{e}");
    }
}
