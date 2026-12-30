//! Shared wire protocol for `gps-tag-server` <-> EC21 Box (over MQTT) and
//! Box Host <-> `wasmi` game-logic guest.

#[cfg(feature = "auth")]
pub mod auth;
pub mod wasm_abi;

use serde::{Deserialize, Serialize};

pub const PROTOCOL_VERSION: u32 = 1;
pub const TOPIC_PREFIX: &str = "gpstag/v1/box";

/// Parsed MQTT topic under `gpstag/v1/box/{box_id}/{channel}`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoxChannel {
    Status,
    Telemetry,
    Event,
    Cmd,
    Ack,
}

impl BoxChannel {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Status => "status",
            Self::Telemetry => "telemetry",
            Self::Event => "event",
            Self::Cmd => "cmd",
            Self::Ack => "ack",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "status" => Some(Self::Status),
            "telemetry" => Some(Self::Telemetry),
            "event" => Some(Self::Event),
            "cmd" => Some(Self::Cmd),
            "ack" => Some(Self::Ack),
            _ => None,
        }
    }
}

pub fn topic_for(box_id: &str, channel: BoxChannel) -> String {
    format!("{TOPIC_PREFIX}/{box_id}/{}", channel.as_str())
}

pub fn filter_for(channel: BoxChannel) -> String {
    format!("{TOPIC_PREFIX}/+/{}", channel.as_str())
}

pub fn parse_topic(topic: &str) -> Option<(&str, BoxChannel)> {
    let rest = topic.strip_prefix(TOPIC_PREFIX)?.strip_prefix('/')?;
    let (box_id, channel_str) = rest.split_once('/')?;
    if box_id.is_empty() || channel_str.contains('/') {
        return None;
    }
    Some((box_id, BoxChannel::parse(channel_str)?))
}

/// Published on `gpstag/v1/box/{box_id}/status` (QoS 1, retained; `Offline` used as MQTT LWT).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BoxOnlineStatus {
    Online {
        #[serde(default)]
        protocol_version: u32,
        #[serde(default)]
        firmware: Option<String>,
        #[serde(default)]
        imei: Option<String>,
        #[serde(default)]
        power_on: Option<String>,
        #[serde(default)]
        stm32_link_up: bool,
        #[serde(default)]
        wasm_sha256: Option<String>,
    },
    Offline {
        #[serde(default)]
        reason: Option<String>,
    },
}

/// GNSS position snapshot matching `ec21-proto::GnssFix`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BoxGnssFix {
    pub latitude: f64,
    pub longitude: f64,
    #[serde(default)]
    pub accuracy_m: Option<f32>,
    #[serde(default)]
    pub altitude_m: Option<f32>,
    #[serde(default)]
    pub speed_mps: Option<f32>,
    #[serde(default)]
    pub heading_deg: Option<f32>,
    #[serde(default)]
    pub satellites_used: Option<u8>,
    #[serde(default)]
    pub utc_ms: Option<u64>,
}

/// Published periodically on `gpstag/v1/box/{box_id}/telemetry` (QoS 0).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BoxTelemetry {
    pub ts_unix: i64,
    #[serde(default)]
    pub fix: Option<BoxGnssFix>,
    #[serde(default)]
    pub rsrp_dbm: Option<i16>,
    #[serde(default)]
    pub operator: Option<String>,
    #[serde(default)]
    pub stm32_link_up: bool,
    #[serde(default)]
    pub stm32_uptime_s: Option<u32>,
    /// EC21 Pin 3 (GPIO 42) pull-ribbon switch: true = pulled (Do Not Move active).
    #[serde(default)]
    pub ribbon_pulled: bool,
    #[serde(default)]
    pub active_curse_ids: Vec<i64>,
}

/// IMU motion guard check kind (mirrors `ec21-proto::GuardCheck`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GuardKind {
    Move,
    Shock,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuardThreshold {
    pub accel_mg: u16,
    pub gyro_dps: u16,
}

/// LED pattern (mirrors `ec21-proto::LedParams`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BoxLedMode {
    Off,
    On,
    Blink { on_ms: u16, off_ms: u16 },
}

/// Self-contained curse rule executed autonomously on The Box (works offline).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BoxCurseKind {
    FragileBox {
        max_accel_mg: u16,
        #[serde(default)]
        max_gyro_dps: u16,
    },
    DontMove {
        accel_mg: u16,
        gyro_dps: u16,
    },
    SpeedLimit {
        max_speed_mps: f32,
        window_secs: u32,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CurseJob {
    /// Server's `timed_effects.id` (used as idempotency key).
    pub curse_id: i64,
    pub kind: BoxCurseKind,
    /// Pre-arming buzzer countdown (seconds).
    pub warmup_secs: u32,
    /// Active duration (seconds); box auto-disarms locally even if offline.
    pub duration_secs: u32,
    /// Absolute Unix deadline synced against NITZ/SNTP clock.
    pub expires_at_unix: i64,
}

/// Discrete event published on `gpstag/v1/box/{box_id}/event` (QoS 1).
/// Buffered on `/data/` when LTE is down and deduplicated server-side by `event_id`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BoxEventEnvelope {
    pub event_id: String,
    pub occurred_at_unix: i64,
    pub event: BoxEvent,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BoxEvent {
    CurseArmed {
        curse_id: i64,
    },
    CurseViolation {
        curse_id: i64,
        #[serde(default)]
        accel_mg: Option<u16>,
        #[serde(default)]
        gyro_dps: Option<u16>,
        #[serde(default)]
        speed_mps: Option<f32>,
    },
    CurseFinished {
        curse_id: i64,
        violation_count: u32,
    },
    /// EC21 Pin 3 (GPIO 42): `pulled = true` engages local Do Not Move, `false` disarms.
    RibbonLockChanged {
        pulled: bool,
    },
    RibbonViolation {
        accel_mg: u16,
        gyro_dps: u16,
    },
    NfcWritten {
        summary: String,
    },
    SmsReceived {
        from: String,
        text: String,
    },
}

/// Correlated command published on `gpstag/v1/box/{box_id}/cmd` (QoS 1).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CommandEnvelope {
    pub req_id: String,
    pub issued_at_unix: i64,
    pub cmd: BoxCommand,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BoxCommand {
    Ping,
    SetGnss {
        enabled: bool,
        #[serde(default)]
        interval_ms: Option<u32>,
    },
    /// Write the rolling NFC claim URI onto the ST25DV16K (box skips EEPROM write if unchanged).
    SetClaimNfc {
        uri: String,
        code: String,
    },
    /// Configure autonomous Pin 3 pull-ribbon Do Not Move thresholds.
    SetRibbonLock {
        enabled: bool,
        accel_mg: u16,
        gyro_dps: u16,
    },
    StartCurse(CurseJob),
    CancelCurse {
        curse_id: i64,
    },
    /// Reconcile active curses after a reconnect or server restart.
    SyncCurses {
        active: Vec<CurseJob>,
    },
    SetGuard {
        check: GuardKind,
        /// Empty disarms the guard.
        levels: Vec<GuardThreshold>,
        #[serde(default)]
        debounce_ms: Option<u16>,
        #[serde(default)]
        window_ms: Option<u16>,
        #[serde(default)]
        holdoff_ms: Option<u16>,
    },
    SetLed(BoxLedMode),
    PlaySound {
        name: String,
        #[serde(default)]
        repeat: u8,
    },
    PlayRtttl {
        tune: String,
        #[serde(default)]
        repeat: u8,
    },
    BuzzerStop,
    SetVolume {
        percent: u8,
    },
    SendSms {
        to: String,
        text: String,
    },
    /// Place a VoLTE voice call via `ec21d` and play a server-hosted WAV clip on answer.
    PlaceCall {
        to: String,
        clip_url: String,
        clip_sha256: String,
        #[serde(default = "default_ring_timeout")]
        ring_timeout_secs: u16,
    },
    /// Pre-download and verify a WAV clip into `/data/gps-tag-box/audio/<sha256>.wav`.
    PrefetchAudio {
        clip_url: String,
        clip_sha256: String,
    },
    /// Trigger OTA download + verification of a new `wasmi` box logic bundle.
    UpdateWasm {
        url: String,
        sha256: String,
    },
    /// Application-level delivery receipt confirming the server durably committed `event_id`.
    AckEvent {
        event_id: String,
    },
    /// Shut the Box down and cut its power, until a phone writes its NFC tag.
    PowerOff {
        /// The Box always wakes that way so far, so `false` changes nothing.
        #[serde(default = "default_true")]
        wake_on_nfc: bool,
    },
}

fn default_true() -> bool {
    true
}

fn default_ring_timeout() -> u16 {
    30
}

/// Command reply published on `gpstag/v1/box/{box_id}/ack` (QoS 1).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandAck {
    pub req_id: String,
    pub ok: bool,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub rtt_ms: Option<u64>,
}

/// Server-held snapshot of one box, safe to serialize to the Gamemaster UI.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BoxSnapshot {
    pub box_id: String,
    pub online: bool,
    pub last_seen_unix: i64,
    pub status: Option<BoxOnlineStatus>,
    pub telemetry: Option<BoxTelemetry>,
    pub recent_events: Vec<BoxEventEnvelope>,
}

#[cfg(all(test, feature = "json"))]
mod tests {
    use super::*;

    #[test]
    fn topic_helpers_roundtrip() {
        let t = topic_for("box-1", BoxChannel::Telemetry);
        assert_eq!(t, "gpstag/v1/box/box-1/telemetry");
        assert_eq!(parse_topic(&t), Some(("box-1", BoxChannel::Telemetry)));
        assert_eq!(parse_topic("gpstag/v1/box/box-1/unknown"), None);
        assert_eq!(parse_topic("gpstag/v1/box//status"), None);
        assert_eq!(parse_topic("gpstag/v1/box/box-1/status/extra"), None);
    }

    #[test]
    fn command_and_event_json_roundtrip() {
        let cmd = CommandEnvelope {
            req_id: "req-1".into(),
            issued_at_unix: 1_700_000_000,
            cmd: BoxCommand::StartCurse(CurseJob {
                curse_id: 42,
                kind: BoxCurseKind::FragileBox {
                    max_accel_mg: 1200,
                    max_gyro_dps: 180,
                },
                warmup_secs: 15,
                duration_secs: 300,
                expires_at_unix: 1_700_000_315,
            }),
        };
        let encoded = serde_json::to_string(&cmd).unwrap();
        let decoded: CommandEnvelope = serde_json::from_str(&encoded).unwrap();
        assert_eq!(cmd, decoded);

        let ev = BoxEventEnvelope {
            event_id: "boot1:7".into(),
            occurred_at_unix: 1_700_000_050,
            event: BoxEvent::RibbonLockChanged { pulled: true },
        };
        let encoded = serde_json::to_string(&ev).unwrap();
        let decoded: BoxEventEnvelope = serde_json::from_str(&encoded).unwrap();
        assert_eq!(ev, decoded);
    }
}
