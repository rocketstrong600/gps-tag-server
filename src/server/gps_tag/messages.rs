//! The Box's SIM, which GPS Tag's messages are sent with.
use std::time::Duration;

use async_trait::async_trait;
use box_proto::BoxCommand;
use flow::server::rules::{After, Tx};
use messages::server::Carrier;

use super::{GpsTag, Result};
use crate::server::{
    audio,
    cards::{self, Notice},
};

const SMS_TIMEOUT: Duration = Duration::from_secs(95);
// Must exceed audio download (30s) + ring timeout (30s) + max WAV play (120s) + margin.
const CALL_TIMEOUT: Duration = Duration::from_secs(210);
const DEFAULT_RING_TIMEOUT_SECS: u16 = 30;

impl GpsTag {
    /// The first Box that's connected.
    fn online_box(&self) -> Option<String> {
        self.boxes.list_boxes().into_iter().find(|b| b.online).map(|b| b.box_id)
    }

    /// Have the SIM do `command`, and wait for it to say it did.
    async fn sim(&self, command: BoxCommand, timeout: Duration) -> std::result::Result<(), String> {
        let box_id = self.online_box().ok_or("The Box isn't connected")?;
        let ack = self.boxes.send_command(&box_id, command, timeout).await?;
        match ack.ok {
            true => Ok(()),
            false => Err(ack.message.unwrap_or_else(|| "Box rejected command".to_string())),
        }
    }

    /// Where The Box downloads `clip` from, and its hash.
    async fn clip(&self, clip: &str) -> std::result::Result<(String, String), String> {
        let cfg = &self.server_config;
        audio::resolve_clip(&cfg.audio_dir, cfg.effective_box_base_url(), clip).await
    }
}

#[async_trait]
impl Carrier for GpsTag {
    fn ready(&self) -> bool {
        self.online_box().is_some()
    }

    async fn text(&self, to: &str, text: &str) -> std::result::Result<(), String> {
        self.sim(BoxCommand::SendSms { to: to.into(), text: text.into() }, SMS_TIMEOUT).await
    }

    fn code_text(&self, code: &str) -> String {
        format!("GPS Tag verification code: {code}")
    }

    async fn call(&self, to: &str, clip: &str) -> std::result::Result<(), String> {
        let (clip_url, clip_sha256) = self.clip(clip).await?;
        let call =
            BoxCommand::PlaceCall { to: to.into(), clip_url, clip_sha256, ring_timeout_secs: DEFAULT_RING_TIMEOUT_SECS };
        self.sim(call, CALL_TIMEOUT).await
    }

    async fn clips(&self) -> Vec<String> {
        audio::list_clips(&self.server_config.audio_dir).await.into_iter().map(|clip| clip.name).collect()
    }

    async fn check_clip(&self, clip: &str) -> std::result::Result<(), String> {
        self.clip(clip).await.map(|_| ())
    }

    /// The team knows about its curse or challenge, so its deadline starts.
    async fn delivered(&self, tx: &mut Tx, game: i64, timer: i64, now: i64) -> Result<After> {
        let changes = cards::notice_tx(tx, game, Notice::Delivered { effect: timer }, now).await?;
        Ok(self.publish(game, changes))
    }
}
