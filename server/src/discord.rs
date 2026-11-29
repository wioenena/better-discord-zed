//! Discord IPC sink backed by `discord-rich-presence`.

use crate::presence::Presence;
use crate::publisher::PresenceSink;
use anyhow::{anyhow, Result};
use discord_rich_presence::activity::{Activity, Assets, Timestamps};
use discord_rich_presence::{DiscordIpc, DiscordIpcClient};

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
        c.connect().map_err(|e| anyhow!("discord connect: {e}"))?;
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
        let mut activity = Activity::new()
            .assets(assets)
            .timestamps(Timestamps::new().start(p.start_unix_ms));
        if let Some(v) = &p.details {
            activity = activity.details(v.as_str());
        }
        if let Some(v) = &p.state {
            activity = activity.state(v.as_str());
        }
        self.client()?
            .set_activity(activity)
            .map_err(|e| anyhow!("set_activity: {e}"))
    }

    fn clear(&mut self) -> Result<()> {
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
