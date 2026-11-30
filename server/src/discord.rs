//! Discord IPC sink backed by `discord-rich-presence`.

use crate::presence::Presence;
use crate::publisher::PresenceSink;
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

pub struct DiscordSink {
    app_id: String,
    client: Option<DiscordIpcClient>,
}

impl DiscordSink {
    pub fn new(application_id: String) -> Self {
        Self {
            app_id: application_id,
            client: None,
        }
    }

    fn client(&mut self) -> Result<&mut DiscordIpcClient> {
        self.client
            .as_mut()
            .ok_or_else(|| anyhow!("not connected to Discord"))
    }
}

impl PresenceSink for DiscordSink {
    fn connect(&mut self) -> Result<()> {
        let mut c = DiscordIpcClient::new(&self.app_id);
        c.connect_ipc().map_err(|e| anyhow!("discord connect: {e}"))?;
        let handshake = c
            .send(json!({ "v": 1, "client_id": self.app_id }), 0)
            .and_then(|()| c.recv());
        match handshake {
            Ok((_, reply)) => {
                if let Err(e) = check_handshake_reply(&reply) {
                    let _ = c.close();
                    return Err(e);
                }
            }
            Err(e) => {
                let _ = c.close();
                return Err(anyhow!("discord handshake: {e}"));
            }
        }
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
