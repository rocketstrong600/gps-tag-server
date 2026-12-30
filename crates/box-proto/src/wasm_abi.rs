//! Shared Host <-> WASM Guest (`wasmi`) binary `postcard` ABI types.
//!
//! Guest exports:
//! - `abi_version() -> u32`
//! - `alloc(len: u32) -> u32`
//! - `dealloc(ptr: u32, len: u32)`
//! - `handle(ptr: u32, len: u32) -> u64` (packed `(out_ptr << 32) | out_len`)

use serde::{Deserialize, Serialize};

use crate::{
    BoxCommand, BoxEvent, BoxGnssFix, BoxLedMode, CommandAck, GuardKind, GuardThreshold,
};

/// Incremented only on breaking changes to the guest export signatures or ABI framing.
pub const WASM_ABI_VERSION: u32 = 1;

/// Events pushed from the `gps-tag-box` host into the WASM guest's `handle()`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum GuestInput {
    /// Sent once immediately after instantiation (and after OTA hot-swap).
    Init {
        now_unix: i64,
        ribbon_pulled: bool,
        stm32_link_up: bool,
        mqtt_connected: bool,
    },
    /// 1 Hz monotonic heartbeat from host driving warmups, curse deadlines, and LEDs.
    Tick { now_unix: i64 },
    /// New final GNSS fix from `ec21d`.
    GnssFix { now_unix: i64, fix: BoxGnssFix },
    /// STM32 BMI160 `move` guard tripped.
    ImuMoved {
        now_unix: i64,
        level: u8,
        accel_mg: u16,
        gyro_dps: u16,
    },
    /// STM32 BMI160 `shock` guard tripped.
    ImuShock {
        now_unix: i64,
        level: u8,
        accel_mg: u16,
        gyro_dps: u16,
    },
    /// EC21 Pin 3 (GPIO 42) pull-ribbon changed state (`pulled = true` when LOW).
    Pin3Changed { now_unix: i64, pulled: bool },
    /// Phone wrote the ST25DV16K NFC tag.
    NfcWritten { now_unix: i64, summary: String },
    /// Connectivity state changed (STM32 UART link or MQTT broker link).
    LinkState {
        now_unix: i64,
        stm32_link_up: bool,
        mqtt_connected: bool,
    },
    /// Server MQTT command delegated to the WASM guest.
    Command {
        now_unix: i64,
        req_id: String,
        cmd: BoxCommand,
    },
}

/// Actions returned by the WASM guest for the host to execute asynchronously.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum HostAction {
    /// Arm or disarm an STM32 motion guard (empty `levels` disarms).
    SetGuard {
        check: GuardKind,
        levels: Vec<GuardThreshold>,
        debounce_ms: Option<u16>,
        window_ms: Option<u16>,
        holdoff_ms: Option<u16>,
    },
    /// Update the STM32 status LED pattern.
    SetLed(BoxLedMode),
    /// Play a built-in STM32 sound (`start`, `ok`, `alert`, `error`, `go`, `success`).
    PlaySound { name: String, repeat: u8 },
    /// Play an RTTTL tune on the piezo buzzer.
    PlayRtttl { tune: String, repeat: u8 },
    /// Stop any playing buzzer sound/tune.
    BuzzerStop,
    /// Set buzzer volume (0..=100).
    SetVolume { percent: u8 },
    /// Write rolling NFC claim URI + code to ST25DV16K (host skips write if unchanged).
    SetClaimNfc { uri: String, code: String },
    /// Start/stop GNSS on `ec21d`.
    SetGnss {
        enabled: bool,
        interval_ms: Option<u32>,
    },
    /// Persist and publish a timestamped event via the host's `/data/` outbox.
    EmitEvent {
        occurred_at_unix: i64,
        event: BoxEvent,
    },
    /// Reply to a correlated server command on `gpstag/v1/box/{id}/ack`.
    SendAck(CommandAck),
    /// Inform host of currently active curse IDs (for periodic `BoxTelemetry`).
    SetActiveCurses(Vec<i64>),
    /// Emit a structured log line on the host (`tracing::info!`).
    Log(String),
    /// Shut the Box down and cut its power. It stays off until a phone writes
    /// its NFC tag.
    PowerOff,
}

#[cfg(feature = "postcard")]
pub fn encode_postcard<T: Serialize>(value: &T) -> Result<Vec<u8>, postcard::Error> {
    postcard::to_stdvec(value)
}

#[cfg(feature = "postcard")]
pub fn decode_postcard<'a, T: Deserialize<'a>>(bytes: &'a [u8]) -> Result<T, postcard::Error> {
    postcard::from_bytes(bytes)
}

#[cfg(all(test, feature = "postcard"))]
mod tests {
    use super::*;
    use crate::{BoxCurseKind, CurseJob};

    #[test]
    fn postcard_abi_roundtrip() {
        let input = GuestInput::Command {
            now_unix: 1_700_000_000,
            req_id: "req-99".into(),
            cmd: BoxCommand::StartCurse(CurseJob {
                curse_id: 7,
                kind: BoxCurseKind::DontMove {
                    accel_mg: 250,
                    gyro_dps: 50,
                },
                warmup_secs: 10,
                duration_secs: 120,
                expires_at_unix: 1_700_000_130,
            }),
        };
        let bytes = encode_postcard(&input).unwrap();
        let decoded: GuestInput = decode_postcard(&bytes).unwrap();
        assert_eq!(input, decoded);

        let actions = vec![
            HostAction::PlaySound {
                name: "alert".into(),
                repeat: 0,
            },
            HostAction::SetActiveCurses(vec![7]),
        ];
        let bytes = encode_postcard(&actions).unwrap();
        let decoded: Vec<HostAction> = decode_postcard(&bytes).unwrap();
        assert_eq!(actions, decoded);
    }
}
