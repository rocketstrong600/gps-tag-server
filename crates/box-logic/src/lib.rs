//! Hot-swappable WASM game-logic guest for `gps-tag-box`.
//!
//! Pure deterministic state machine: `BoxLogic::handle(GuestInput) -> Vec<HostAction>`.
//! Exported to `wasmi` via 4 tiny C ABI functions (`abi_version`, `alloc`, `free`, `handle`)
//! with `postcard` binary serialization over linear memory.

use std::collections::VecDeque;
use std::sync::Mutex;

use box_proto::{
    wasm_abi::{decode_postcard, encode_postcard, GuestInput, HostAction, WASM_ABI_VERSION},
    BoxCommand, BoxCurseKind, BoxEvent, BoxLedMode, CommandAck, CurseJob, GuardKind,
    GuardThreshold,
};

/// Least time between two violations one curse counts, and between two
/// pull-ribbon alarm reports. The board reports motion up to once a second,
/// so without it a few seconds of rough handling would cost a penalty each.
const VIOLATION_HOLDOFF_SECS: i64 = 5;
/// How long the Box has to lie still before its pose is taken as settled.
const SETTLE_SECS: i64 = 2;
const GNSS_STALE_SECS: i64 = 30;
/// How loud the buzzer is, set on load. The board can't report its volume, so
/// this is what makes it known.
const VOLUME_PERCENT: u8 = 100;
/// How long the countdown and an early end keep quiet after another sound,
/// since a new sound cuts off the one playing. The longest lasts about a second.
const SOUND_SECS: i64 = 2;
/// A curse called off this soon after the Box broke it ended because of that,
/// which is nothing to celebrate. It leaves the server time to answer.
const BROKEN_SECS: i64 = 10;

// Embedded piezo RTTTL tunes live directly inside `box_logic.wasm` (~60 bytes each)
// so game jingles can be tweaked via WASM OTA, while voice-call WAV packs live on the server.

/// The countdown to a curse: a beep, a higher double beep for the last few
/// seconds, and a long tone, higher again, when the sensors start checking.
pub const RTTTL_COUNTDOWN: &str = "count:d=16,o=7,b=150:c";
pub const RTTTL_COUNTDOWN_LAST: &str = "last:d=32,o=7,b=100:e,p,e";
pub const RTTTL_CURSE_ARMED: &str = "armed:d=2,o=7,b=200:g";
/// The alarm for a Box that moves when it mustn't: a buzz that drops in pitch,
/// like a game show's wrong answer. Chopping the notes about 50 times a second
/// makes it rasp. Keep the gaps and the falling pitch: one continuous warble
/// near 3 kHz is louder, but sounds like a personal attack alarm, and the game
/// is played in public. Each buzz and its gap last 197 ms.
pub const RTTTL_MOVED: &str = "moved:d=64,o=7,b=400:g,p,g,p,g,p,g,p,d#,p,d#,p,d#,p,d#,16p.";
/// Five buzzes, about a second. The board reports movement once a second, so
/// they keep coming until the Box is still.
const MOVED_REPEATS: u8 = 4;
/// The last curse is over: a quick run up the scale, like a spell lifting. No
/// other sound runs. An octave up is louder, but too shrill.
pub const RTTTL_CURSE_CLEAR: &str = "clear:d=32,o=6,b=150:c,d,e,f,g,a,b,4c7";
/// The Box is turning off: three slow notes down.
pub const RTTTL_POWER_OFF: &str = "off:d=8,o=6,b=150:g,e,4c";

/// Imperative action builder passed through guest handlers.
struct Ctx {
    now_unix: i64,
    actions: Vec<HostAction>,
}

impl Ctx {
    fn new(now_unix: i64) -> Self {
        Self {
            now_unix,
            actions: Vec::new(),
        }
    }

    fn play_sound(&mut self, name: &str, repeat: u8) {
        self.actions.push(HostAction::PlaySound {
            name: name.to_string(),
            repeat,
        });
    }

    fn made_sound(&self) -> bool {
        self.actions
            .iter()
            .any(|a| matches!(a, HostAction::PlaySound { .. } | HostAction::PlayRtttl { .. }))
    }

    fn play_rtttl(&mut self, tune: &str, repeat: u8) {
        self.actions.push(HostAction::PlayRtttl {
            tune: tune.to_string(),
            repeat,
        });
    }

    fn set_guard(&mut self, check: GuardKind, levels: Vec<GuardThreshold>) {
        self.actions.push(HostAction::SetGuard {
            check,
            levels,
            debounce_ms: None,
            window_ms: None,
            holdoff_ms: None,
        });
    }

    fn set_led(&mut self, mode: BoxLedMode) {
        self.actions.push(HostAction::SetLed(mode));
    }

    fn emit_event(&mut self, event: BoxEvent) {
        self.actions.push(HostAction::EmitEvent {
            occurred_at_unix: self.now_unix,
            event,
        });
    }

    fn ack_ok(&mut self, req_id: String, message: Option<String>) {
        self.actions.push(HostAction::SendAck(CommandAck {
            req_id,
            ok: true,
            message,
            rtt_ms: None,
        }));
    }

    fn ack_err(&mut self, req_id: String, message: impl Into<String>) {
        self.actions.push(HostAction::SendAck(CommandAck {
            req_id,
            ok: false,
            message: Some(message.into()),
            rtt_ms: None,
        }));
    }

    fn log(&mut self, msg: impl Into<String>) {
        self.actions.push(HostAction::Log(msg.into()));
    }
}

#[derive(Clone, Debug)]
struct RibbonLockConfig {
    enabled: bool,
    accel_mg: u16,
    gyro_dps: u16,
}

impl Default for RibbonLockConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            accel_mg: 300,
            gyro_dps: 60,
        }
    }
}

#[derive(Clone, Debug)]
struct ActiveCurse {
    job: CurseJob,
    arm_at_unix: i64,
    armed: bool,
    violation_count: u32,
    last_violation_unix: Option<i64>,
}

impl ActiveCurse {
    /// Whether a violation at `now_unix` counts, given the last one this curse counted.
    fn past_holdoff(&self, now_unix: i64) -> bool {
        past_holdoff(self.last_violation_unix, now_unix)
    }
}

/// What the board's `move` guard measures from. The board takes the Box's pose
/// the moment the guard is armed. A pose taken while the Box is being carried
/// is wrong, and once the Box is put down it reads as movement for good. So
/// the pose is taken again, by arming the guard again, until it's one the Box
/// has lain still in.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Pose {
    /// The guard is off.
    #[default]
    Off,
    /// Taken at `taken_unix`, perhaps while the Box was moving. `moved` is
    /// whether the guard has tripped since then.
    Settling { since_unix: i64, taken_unix: i64, moved: bool },
    /// Taken while the Box lay still, and it hasn't moved since.
    Settled,
}

impl Pose {
    /// Whether the guard tripping at `now_unix` means the Box really moved. A
    /// pose that hasn't settled may be the wrong one, until the Box has gone
    /// so long without lying still that it must be moving.
    fn shows_movement(self, now_unix: i64) -> bool {
        match self {
            Pose::Off => false,
            Pose::Settling { since_unix, .. } => {
                has_passed(since_unix, now_unix, VIOLATION_HOLDOFF_SECS)
            }
            Pose::Settled => true,
        }
    }

    /// The pose after the guard trips.
    fn tripped(self, now_unix: i64) -> Self {
        match self {
            Pose::Off => Pose::Off,
            Pose::Settling { since_unix, taken_unix, .. } => {
                Pose::Settling { since_unix, taken_unix, moved: true }
            }
            Pose::Settled => {
                Pose::Settling { since_unix: now_unix, taken_unix: now_unix, moved: true }
            }
        }
    }
}

#[derive(Default)]
pub struct BoxLogic {
    stm32_link_up: bool,
    mqtt_connected: bool,
    last_fix_unix: Option<i64>,
    ribbon_pulled: bool,
    ribbon_cfg: RibbonLockConfig,
    curses: Vec<ActiveCurse>,
    speed_samples: VecDeque<(i64, f32)>,
    manual_move_guard: Vec<GuardThreshold>,
    manual_shock_guard: Vec<GuardThreshold>,
    last_move_guard: Option<Vec<GuardThreshold>>,
    move_pose: Pose,
    last_shock_guard: Option<Vec<GuardThreshold>>,
    last_led: Option<BoxLedMode>,
    manual_led_override: Option<BoxLedMode>,
    /// When the last pull-ribbon alarm was reported, if one has been.
    last_ribbon_violation_unix: Option<i64>,
    /// When anything but the countdown last made a sound.
    last_sound_unix: Option<i64>,
}

/// Whether a violation at `now_unix` is far enough from the last one counted
/// to count too.
fn past_holdoff(last_unix: Option<i64>, now_unix: i64) -> bool {
    last_unix.is_none_or(|last| has_passed(last, now_unix, VIOLATION_HOLDOFF_SECS))
}

/// Whether `secs` have passed since `then_unix`. If the clock went backwards
/// they have, rather than wait for it to catch up.
fn has_passed(then_unix: i64, now_unix: i64, secs: i64) -> bool {
    now_unix < then_unix || now_unix - then_unix >= secs
}

impl BoxLogic {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn handle(&mut self, input: GuestInput) -> Vec<HostAction> {
        let now = input_now(&input);
        let mut ctx = Ctx::new(now);
        let tick = matches!(input, GuestInput::Tick { .. });

        match input {
            GuestInput::Init {
                now_unix: _,
                ribbon_pulled,
                stm32_link_up,
                mqtt_connected,
            } => {
                self.ribbon_pulled = ribbon_pulled;
                self.stm32_link_up = stm32_link_up;
                self.mqtt_connected = mqtt_connected;
                self.last_move_guard = None;
                self.last_shock_guard = None;
                self.last_led = None;
                ctx.log(format!(
                    "box-logic initialized (abi v{WASM_ABI_VERSION}, ribbon_pulled={ribbon_pulled})"
                ));
                // `ec21-boardd` keeps it, and sends it again if the STM32 restarts.
                ctx.actions.push(HostAction::SetVolume { percent: VOLUME_PERCENT });
                self.sync_guards(&mut ctx, true);
                self.sync_led(&mut ctx, true);
                self.emit_active_curses(&mut ctx);
            }
            GuestInput::Tick { now_unix } => {
                self.on_tick(now_unix, &mut ctx);
            }
            GuestInput::GnssFix { now_unix, fix } => {
                let first = self.last_fix_unix.is_none();
                self.last_fix_unix = Some(now_unix);
                if first {
                    ctx.play_sound("ok", 0);
                }
                if let Some(speed) = fix.speed_mps {
                    self.on_speed_sample(now_unix, speed, &mut ctx);
                }
                self.sync_led(&mut ctx, false);
            }
            GuestInput::ImuMoved {
                now_unix,
                level: _,
                accel_mg,
                gyro_dps,
            } => {
                self.on_imu_moved(now_unix, accel_mg, gyro_dps, &mut ctx);
            }
            GuestInput::ImuShock {
                now_unix,
                level: _,
                accel_mg,
                gyro_dps,
            } => {
                self.on_imu_shock(now_unix, accel_mg, gyro_dps, &mut ctx);
            }
            GuestInput::Pin3Changed {
                now_unix: _,
                pulled,
            } => {
                self.ribbon_pulled = pulled;
                ctx.emit_event(BoxEvent::RibbonLockChanged { pulled });
                if self.ribbon_cfg.enabled {
                    ctx.play_sound(if pulled { "alert" } else { "ok" }, 0);
                }
                self.sync_guards(&mut ctx, false);
                self.sync_led(&mut ctx, false);
            }
            GuestInput::NfcWritten {
                now_unix: _,
                summary,
            } => {
                ctx.play_sound("success", 0);
                ctx.emit_event(BoxEvent::NfcWritten { summary });
            }
            GuestInput::LinkState {
                now_unix: _,
                stm32_link_up,
                mqtt_connected,
            } => {
                let stm32_came_up = !self.stm32_link_up && stm32_link_up;
                self.stm32_link_up = stm32_link_up;
                self.mqtt_connected = mqtt_connected;
                if stm32_came_up {
                    // Re-push guards & LED after an STM32 link drop.
                    self.sync_guards(&mut ctx, true);
                    self.sync_led(&mut ctx, true);
                } else {
                    self.sync_led(&mut ctx, false);
                }
            }
            GuestInput::Command {
                now_unix,
                req_id,
                cmd,
            } => {
                self.on_command(now_unix, req_id, cmd, &mut ctx);
            }
        }

        if ctx.made_sound() {
            self.last_sound_unix = Some(now);
        } else if tick {
            self.count_down(&mut ctx);
        }

        ctx.actions
    }

    fn on_tick(&mut self, now_unix: i64, ctx: &mut Ctx) {
        let mut guards_dirty = false;
        let mut curses_changed = false;

        // 1. Expire finished curses FIRST so a delayed tick never arms an already-expired job.
        let mut i = 0;
        while i < self.curses.len() {
            if now_unix >= self.curses[i].job.expires_at_unix {
                let finished = self.curses.remove(i);
                guards_dirty = true;
                curses_changed = true;
                ctx.emit_event(BoxEvent::CurseFinished {
                    curse_id: finished.job.curse_id,
                    violation_count: finished.violation_count,
                });
                ctx.log(format!(
                    "curse #{} finished ({} violations)",
                    finished.job.curse_id, finished.violation_count
                ));
            } else {
                i += 1;
            }
        }

        if curses_changed {
            self.sound_curse_over(ctx);
        }

        // 2. Arm remaining curses whose warmup window has elapsed.
        for curse in &mut self.curses {
            if !curse.armed && now_unix >= curse.arm_at_unix {
                curse.armed = true;
                guards_dirty = true;
                ctx.play_rtttl(RTTTL_CURSE_ARMED, 0);
                ctx.emit_event(BoxEvent::CurseArmed {
                    curse_id: curse.job.curse_id,
                });
                ctx.log(format!("curse #{} armed", curse.job.curse_id));
            }
        }

        if guards_dirty {
            self.sync_guards(ctx, false);
        }
        self.settle_pose(ctx);
        // Always check LED on tick so stale GNSS fixes flip the status LED accurately.
        self.sync_led(ctx, false);
        if curses_changed {
            self.emit_active_curses(ctx);
        }
    }

    /// Whether the last sound may still be playing. Countdown beeps don't count.
    fn is_sounding(&self, now_unix: i64) -> bool {
        self.last_sound_unix.is_some_and(|last| !has_passed(last, now_unix, SOUND_SECS))
    }

    /// Says that a curse is over. The tune waits for the last one, so nobody
    /// takes it to mean they can move while another is still on.
    fn sound_curse_over(&self, ctx: &mut Ctx) {
        match self.curses.is_empty() {
            true => ctx.play_rtttl(RTTTL_CURSE_CLEAR, 0),
            false => ctx.play_sound("ok", 0),
        }
    }

    /// Beeps on each tick towards the next curse to arm: every five seconds,
    /// then every second for the last ten.
    fn count_down(&self, ctx: &mut Ctx) {
        let waiting = self.curses.iter().filter(|c| !c.armed);
        let Some(left) = waiting.map(|c| c.arm_at_unix - ctx.now_unix).min() else {
            return;
        };
        if self.is_sounding(ctx.now_unix) {
            return;
        }
        match left {
            ..=3 => ctx.play_rtttl(RTTTL_COUNTDOWN_LAST, 0),
            4..=10 => ctx.play_rtttl(RTTTL_COUNTDOWN, 0),
            _ if left % 5 == 0 => ctx.play_rtttl(RTTTL_COUNTDOWN, 0),
            _ => {}
        }
    }

    /// Whether the ribbon is out and holding the Box where it is. The Hunters
    /// pulled it, so whatever happens to the Box then breaks no curse. The
    /// ribbon's own alarm still sounds.
    fn ribbon_lock_on(&self) -> bool {
        self.ribbon_pulled && self.ribbon_cfg.enabled
    }

    fn on_imu_moved(&mut self, now_unix: i64, accel_mg: u16, gyro_dps: u16, ctx: &mut Ctx) {
        let mut alarm = false;
        let really_moved = self.move_pose.shows_movement(now_unix);
        self.move_pose = self.move_pose.tripped(now_unix);

        let ribbon_lock = self.ribbon_lock_on();
        if ribbon_lock {
            let tripped = (self.ribbon_cfg.accel_mg > 0 && accel_mg >= self.ribbon_cfg.accel_mg)
                || (self.ribbon_cfg.gyro_dps > 0 && gyro_dps >= self.ribbon_cfg.gyro_dps);
            if tripped {
                // The alarm sounds every time, so it's heard until the Box is
                // still. The report waits out the holdoff so a Box carried off
                // doesn't flood its outbox.
                alarm = true;
                if really_moved && past_holdoff(self.last_ribbon_violation_unix, now_unix) {
                    self.last_ribbon_violation_unix = Some(now_unix);
                    ctx.emit_event(BoxEvent::RibbonViolation { accel_mg, gyro_dps });
                }
            }
        }

        for curse in &mut self.curses {
            if !curse.armed || now_unix >= curse.job.expires_at_unix {
                continue;
            }
            if let BoxCurseKind::DontMove {
                accel_mg: max_a,
                gyro_dps: max_g,
            } = curse.job.kind
            {
                let tripped =
                    (max_a > 0 && accel_mg >= max_a) || (max_g > 0 && gyro_dps >= max_g);
                if tripped && really_moved && !ribbon_lock && curse.past_holdoff(now_unix) {
                    alarm = true;
                    curse.violation_count += 1;
                    curse.last_violation_unix = Some(now_unix);
                    ctx.emit_event(BoxEvent::CurseViolation {
                        curse_id: curse.job.curse_id,
                        accel_mg: Some(accel_mg),
                        gyro_dps: Some(gyro_dps),
                        speed_mps: None,
                    });
                }
            }
        }

        if alarm {
            ctx.play_rtttl(RTTTL_MOVED, MOVED_REPEATS);
        }
    }

    fn on_imu_shock(&mut self, now_unix: i64, accel_mg: u16, gyro_dps: u16, ctx: &mut Ctx) {
        if self.ribbon_lock_on() {
            return;
        }
        let mut alarm = false;

        for curse in &mut self.curses {
            if !curse.armed || now_unix >= curse.job.expires_at_unix {
                continue;
            }
            if let BoxCurseKind::FragileBox {
                max_accel_mg,
                max_gyro_dps,
            } = curse.job.kind
            {
                let tripped = (max_accel_mg > 0 && accel_mg >= max_accel_mg)
                    || (max_gyro_dps > 0 && gyro_dps >= max_gyro_dps);
                if tripped && curse.past_holdoff(now_unix) {
                    alarm = true;
                    curse.violation_count += 1;
                    curse.last_violation_unix = Some(now_unix);
                    ctx.emit_event(BoxEvent::CurseViolation {
                        curse_id: curse.job.curse_id,
                        accel_mg: Some(accel_mg),
                        gyro_dps: Some(gyro_dps),
                        speed_mps: None,
                    });
                }
            }
        }

        if alarm {
            ctx.play_sound("error", 0);
        }
    }

    fn on_speed_sample(&mut self, now_unix: i64, speed_mps: f32, ctx: &mut Ctx) {
        if self.ribbon_lock_on() {
            return;
        }
        // Ignore backward clock jump samples relative to the newest recorded sample.
        if self
            .speed_samples
            .back()
            .is_some_and(|(ts, _)| now_unix < *ts)
        {
            self.speed_samples.clear();
        }
        self.speed_samples.push_back((now_unix, speed_mps));
        // Retain at most 5 minutes of rolling speed history.
        while self
            .speed_samples
            .front()
            .is_some_and(|(ts, _)| now_unix - *ts > 300)
        {
            self.speed_samples.pop_front();
        }

        let mut alarm = false;
        for curse in &mut self.curses {
            if !curse.armed || now_unix >= curse.job.expires_at_unix {
                continue;
            }
            if let BoxCurseKind::SpeedLimit {
                max_speed_mps,
                window_secs,
            } = curse.job.kind
            {
                let win = window_secs.max(1) as i64;
                // Only count samples recorded AFTER the curse armed (never pre-curse travel!).
                let (sum, count) = self
                    .speed_samples
                    .iter()
                    .filter(|(ts, _)| *ts >= curse.arm_at_unix && *ts <= now_unix && now_unix - *ts <= win)
                    .fold((0.0f32, 0u32), |(acc, n), (_, v)| (acc + *v, n + 1));

                // Require at least 2 samples so a single GPS jump doesn't false-trip.
                if count >= 2 {
                    let avg = sum / count as f32;
                    if avg > max_speed_mps && curse.past_holdoff(now_unix) {
                        alarm = true;
                        curse.violation_count += 1;
                        curse.last_violation_unix = Some(now_unix);
                        ctx.emit_event(BoxEvent::CurseViolation {
                            curse_id: curse.job.curse_id,
                            accel_mg: None,
                            gyro_dps: None,
                            speed_mps: Some(avg),
                        });
                    }
                }
            }
        }

        if alarm {
            ctx.play_sound("error", 0);
        }
    }

    fn on_command(&mut self, now_unix: i64, req_id: String, cmd: BoxCommand, ctx: &mut Ctx) {
        match cmd {
            BoxCommand::StartCurse(job) => {
                if now_unix >= job.expires_at_unix {
                    ctx.ack_err(req_id, "curse already expired");
                } else {
                    self.start_curse(now_unix, job, ctx);
                    ctx.ack_ok(req_id, None);
                }
            }
            BoxCommand::CancelCurse { curse_id } => {
                if let Some(i) = self.curses.iter().position(|c| c.job.curse_id == curse_id) {
                    let ended = self.curses.remove(i);
                    let broken = ended.last_violation_unix.is_some_and(|at| !has_passed(at, now_unix, BROKEN_SECS));
                    // A claim ends curses too, and has its own sound.
                    if !broken && !self.is_sounding(now_unix) {
                        self.sound_curse_over(ctx);
                    }
                    self.sync_guards(ctx, false);
                    self.sync_led(ctx, false);
                    self.emit_active_curses(ctx);
                }
                ctx.ack_ok(req_id, None);
            }
            BoxCommand::SyncCurses { active } => {
                // Reconcile by curse_id without wiping already-running curses so warmups
                // and violation counters survive reconnects cleanly, while shifting
                // deadlines forward after server-side pauses.
                let valid_jobs: Vec<CurseJob> = active
                    .into_iter()
                    .filter(|j| j.expires_at_unix > now_unix)
                    .collect();
                self.curses.retain(|existing| {
                    existing.job.expires_at_unix > now_unix
                        && valid_jobs
                            .iter()
                            .any(|j| j.curse_id == existing.job.curse_id)
                });
                for job in valid_jobs {
                    if let Some(existing) = self
                        .curses
                        .iter_mut()
                        .find(|c| c.job.curse_id == job.curse_id)
                    {
                        existing.job.expires_at_unix = job.expires_at_unix;
                        existing.job.duration_secs = job.duration_secs;
                    } else {
                        self.start_curse(now_unix, job, ctx);
                    }
                }
                self.sync_guards(ctx, false);
                self.sync_led(ctx, false);
                self.emit_active_curses(ctx);
                ctx.ack_ok(req_id, None);
            }
            BoxCommand::SetRibbonLock {
                enabled,
                accel_mg,
                gyro_dps,
            } => {
                self.ribbon_cfg = RibbonLockConfig {
                    enabled,
                    accel_mg,
                    gyro_dps,
                };
                self.sync_guards(ctx, false);
                self.sync_led(ctx, false);
                ctx.ack_ok(req_id, None);
            }
            BoxCommand::SetClaimNfc { uri, code } => {
                ctx.actions.push(HostAction::SetClaimNfc { uri, code });
                ctx.ack_ok(req_id, None);
            }
            BoxCommand::SetGnss {
                enabled,
                interval_ms,
            } => {
                ctx.actions.push(HostAction::SetGnss {
                    enabled,
                    interval_ms,
                });
                ctx.ack_ok(req_id, None);
            }
            BoxCommand::SetGuard {
                check,
                levels,
                debounce_ms: _,
                window_ms: _,
                holdoff_ms: _,
            } => {
                match check {
                    GuardKind::Move => self.manual_move_guard = levels,
                    GuardKind::Shock => self.manual_shock_guard = levels,
                }
                self.sync_guards(ctx, true);
                ctx.ack_ok(req_id, None);
            }
            BoxCommand::SetLed(mode) => {
                self.manual_led_override = if mode == BoxLedMode::Off {
                    None
                } else {
                    Some(mode)
                };
                self.sync_led(ctx, true);
                ctx.ack_ok(req_id, None);
            }
            BoxCommand::PlaySound { name, repeat } => {
                ctx.play_sound(&name, repeat);
                ctx.ack_ok(req_id, None);
            }
            BoxCommand::PlayRtttl { tune, repeat } => {
                ctx.actions.push(HostAction::PlayRtttl { tune, repeat });
                ctx.ack_ok(req_id, None);
            }
            BoxCommand::BuzzerStop => {
                ctx.actions.push(HostAction::BuzzerStop);
                ctx.ack_ok(req_id, None);
            }
            BoxCommand::SetVolume { percent } => {
                ctx.actions.push(HostAction::SetVolume { percent });
                ctx.ack_ok(req_id, None);
            }
            BoxCommand::PowerOff { .. } => {
                ctx.play_rtttl(RTTTL_POWER_OFF, 0);
                ctx.actions.push(HostAction::PowerOff);
                // Last, so that the host can answer that it didn't work.
                ctx.ack_ok(req_id, None);
            }
            // Safety/infra commands (`Ping`, `SendSms`, `PlaceCall`, `PrefetchAudio`, `AckEvent`, `UpdateWasm`) are handled by host directly.
            BoxCommand::Ping
            | BoxCommand::SendSms { .. }
            | BoxCommand::PlaceCall { .. }
            | BoxCommand::PrefetchAudio { .. }
            | BoxCommand::AckEvent { .. }
            | BoxCommand::UpdateWasm { .. } => {
                ctx.ack_ok(req_id, Some("handled by host".into()));
            }
        }
    }

    fn start_curse(&mut self, now_unix: i64, job: CurseJob, ctx: &mut Ctx) {
        if now_unix >= job.expires_at_unix {
            return;
        }
        if self.curses.iter().any(|c| c.job.curse_id == job.curse_id) {
            return;
        }
        let arm_at_unix = now_unix + job.warmup_secs as i64;
        let armed = job.warmup_secs == 0;
        let curse_id = job.curse_id;

        self.curses.push(ActiveCurse {
            job,
            arm_at_unix,
            armed,
            violation_count: 0,
            last_violation_unix: None,
        });

        if armed {
            ctx.play_rtttl(RTTTL_CURSE_ARMED, 0);
            ctx.emit_event(BoxEvent::CurseArmed { curse_id });
        } else {
            ctx.play_sound("alert", 0);
        }
        self.sync_guards(ctx, false);
        self.sync_led(ctx, false);
        self.emit_active_curses(ctx);
    }

    /// Reconciles the tightest required STM32 `Move` and `Shock` guard across
    /// Pin 3 pull-ribbon lock and all armed curses.
    fn sync_guards(&mut self, ctx: &mut Ctx, force: bool) {
        let mut move_accel: Option<u16> = None;
        let mut move_gyro: Option<u16> = None;

        if self.ribbon_pulled && self.ribbon_cfg.enabled {
            merge_min_nonzero(&mut move_accel, self.ribbon_cfg.accel_mg);
            merge_min_nonzero(&mut move_gyro, self.ribbon_cfg.gyro_dps);
        }

        for lvl in &self.manual_move_guard {
            merge_min_nonzero(&mut move_accel, lvl.accel_mg);
            merge_min_nonzero(&mut move_gyro, lvl.gyro_dps);
        }

        let mut shock_accel: Option<u16> = None;
        let mut shock_gyro: Option<u16> = None;

        for lvl in &self.manual_shock_guard {
            merge_min_nonzero(&mut shock_accel, lvl.accel_mg);
            merge_min_nonzero(&mut shock_gyro, lvl.gyro_dps);
        }

        for curse in &self.curses {
            if !curse.armed {
                continue;
            }
            match curse.job.kind {
                BoxCurseKind::DontMove { accel_mg, gyro_dps } => {
                    merge_min_nonzero(&mut move_accel, accel_mg);
                    merge_min_nonzero(&mut move_gyro, gyro_dps);
                }
                BoxCurseKind::FragileBox {
                    max_accel_mg,
                    max_gyro_dps,
                } => {
                    merge_min_nonzero(&mut shock_accel, max_accel_mg);
                    merge_min_nonzero(&mut shock_gyro, max_gyro_dps);
                }
                BoxCurseKind::SpeedLimit { .. } => {}
            }
        }

        let want_move = match (move_accel, move_gyro) {
            (None, None) => Vec::new(),
            (a, g) => vec![GuardThreshold {
                accel_mg: a.unwrap_or(0),
                gyro_dps: g.unwrap_or(0),
            }],
        };
        if force || self.last_move_guard.as_ref() != Some(&want_move) {
            self.move_pose = if want_move.is_empty() {
                Pose::Off
            } else {
                Pose::Settling { since_unix: ctx.now_unix, taken_unix: ctx.now_unix, moved: false }
            };
            self.last_move_guard = Some(want_move.clone());
            ctx.set_guard(GuardKind::Move, want_move);
        }

        let want_shock = match (shock_accel, shock_gyro) {
            (None, None) => Vec::new(),
            (a, g) => vec![GuardThreshold {
                accel_mg: a.unwrap_or(0),
                gyro_dps: g.unwrap_or(0),
            }],
        };
        if force || self.last_shock_guard.as_ref() != Some(&want_shock) {
            self.last_shock_guard = Some(want_shock.clone());
            ctx.set_guard(GuardKind::Shock, want_shock);
        }
    }

    /// Takes the pose again while the Box is on the move, and once more when
    /// it has lain still, since a pose taken on the way down can be close
    /// enough not to trip the guard and still be off.
    fn settle_pose(&mut self, ctx: &mut Ctx) {
        let Pose::Settling { since_unix, taken_unix, moved } = self.move_pose else {
            return;
        };
        self.move_pose = if moved {
            Pose::Settling { since_unix, taken_unix: ctx.now_unix, moved: false }
        } else if has_passed(taken_unix, ctx.now_unix, SETTLE_SECS) {
            Pose::Settled
        } else {
            return;
        };
        // Off first, so that the board arms afresh.
        ctx.set_guard(GuardKind::Move, Vec::new());
        ctx.set_guard(GuardKind::Move, self.last_move_guard.clone().unwrap_or_default());
    }

    fn sync_led(&mut self, ctx: &mut Ctx, force: bool) {
        let enforcing = !self.curses.is_empty() || (self.ribbon_pulled && self.ribbon_cfg.enabled);
        let has_fresh_fix = self
            .last_fix_unix
            .is_some_and(|ts| ctx.now_unix >= ts && ctx.now_unix - ts <= GNSS_STALE_SECS);

        // Active enforcement (Pin 3 or curses) always takes priority over manual LED overrides.
        let want = if enforcing {
            BoxLedMode::Blink {
                on_ms: 120,
                off_ms: 120,
            }
        } else if let Some(manual) = self.manual_led_override {
            manual
        } else if !self.mqtt_connected {
            BoxLedMode::Blink {
                on_ms: 500,
                off_ms: 500,
            }
        } else if !has_fresh_fix {
            BoxLedMode::Blink {
                on_ms: 100,
                off_ms: 1900,
            }
        } else {
            BoxLedMode::Blink {
                on_ms: 30,
                off_ms: 2970,
            }
        };

        if force || self.last_led != Some(want) {
            self.last_led = Some(want);
            ctx.set_led(want);
        }
    }

    fn emit_active_curses(&self, ctx: &mut Ctx) {
        let ids = self.curses.iter().map(|c| c.job.curse_id).collect();
        ctx.actions.push(HostAction::SetActiveCurses(ids));
    }
}

fn merge_min_nonzero(slot: &mut Option<u16>, candidate: u16) {
    if candidate == 0 {
        return;
    }
    *slot = Some(match *slot {
        Some(existing) => existing.min(candidate),
        None => candidate,
    });
}

fn input_now(input: &GuestInput) -> i64 {
    match input {
        GuestInput::Init { now_unix, .. }
        | GuestInput::Tick { now_unix }
        | GuestInput::GnssFix { now_unix, .. }
        | GuestInput::ImuMoved { now_unix, .. }
        | GuestInput::ImuShock { now_unix, .. }
        | GuestInput::Pin3Changed { now_unix, .. }
        | GuestInput::NfcWritten { now_unix, .. }
        | GuestInput::LinkState { now_unix, .. }
        | GuestInput::Command { now_unix, .. } => *now_unix,
    }
}

// ============================================================================
// WASM C ABI Exports (4 tiny functions: abi_version, alloc, dealloc, handle)
// ============================================================================

static STATE: Mutex<Option<BoxLogic>> = Mutex::new(None);

#[no_mangle]
pub extern "C" fn abi_version() -> u32 {
    WASM_ABI_VERSION
}

/// Allocate a zeroed byte buffer of `len` bytes in linear memory for the host.
#[no_mangle]
pub extern "C" fn alloc(len: u32) -> u32 {
    let mut buf = vec![0u8; len as usize].into_boxed_slice();
    let ptr = buf.as_mut_ptr();
    std::mem::forget(buf);
    ptr as u32
}

/// Free a buffer previously allocated by `alloc` or returned from `handle`.
#[no_mangle]
pub extern "C" fn dealloc(ptr: u32, len: u32) {
    if ptr == 0 || len == 0 {
        return;
    }
    unsafe {
        let slice = std::ptr::slice_from_raw_parts_mut(ptr as *mut u8, len as usize);
        drop(Box::from_raw(slice));
    }
}

/// Deserialize `GuestInput` (postcard), run `BoxLogic::handle`, and return
/// packed `(out_ptr << 32) | out_len` pointing to postcard-encoded `Vec<HostAction>`.
/// The host must release the returned slice by calling `dealloc(out_ptr, out_len)`.
#[no_mangle]
pub extern "C" fn handle(ptr: u32, len: u32) -> u64 {
    let input_bytes = unsafe { std::slice::from_raw_parts(ptr as *const u8, len as usize) };
    let Ok(input) = decode_postcard::<GuestInput>(input_bytes) else {
        return 0;
    };

    let actions = {
        let mut guard = STATE.lock().unwrap();
        let logic = guard.get_or_insert_with(BoxLogic::new);
        logic.handle(input)
    };

    let Ok(out) = encode_postcard(&actions) else {
        return 0;
    };
    let mut boxed = out.into_boxed_slice();
    let out_ptr = boxed.as_mut_ptr() as u64;
    let out_len = boxed.len() as u64;
    std::mem::forget(boxed);
    (out_ptr << 32) | out_len
}

#[cfg(test)]
mod tests {
    use super::*;
    use box_proto::BoxGnssFix;

    #[test]
    fn pin3_pull_arms_and_reinsert_disarms_unless_curse_active() {
        let mut logic = BoxLogic::new();
        logic.handle(GuestInput::Init {
            now_unix: 1000,
            ribbon_pulled: false,
            stm32_link_up: true,
            mqtt_connected: true,
        });

        // Pull Pin 3 -> arms move guard
        let acts = logic.handle(GuestInput::Pin3Changed {
            now_unix: 1005,
            pulled: true,
        });
        assert!(acts.iter().any(|a| matches!(
            a,
            HostAction::SetGuard { check: GuardKind::Move, levels, .. } if !levels.is_empty()
        )));

        // Start a DontMove curse with 0 warmup while pin is pulled
        logic.handle(GuestInput::Command {
            now_unix: 1010,
            req_id: "r1".into(),
            cmd: BoxCommand::StartCurse(CurseJob {
                curse_id: 9,
                kind: BoxCurseKind::DontMove {
                    accel_mg: 200,
                    gyro_dps: 40,
                },
                warmup_secs: 0,
                duration_secs: 60,
                expires_at_unix: 1070,
            }),
        });

        // Reinsert Pin 3 -> Move guard MUST remain armed for the active DontMove curse!
        let acts = logic.handle(GuestInput::Pin3Changed {
            now_unix: 1020,
            pulled: false,
        });
        assert!(!acts.iter().any(|a| matches!(
            a,
            HostAction::SetGuard { check: GuardKind::Move, levels, .. } if levels.is_empty()
        )));

        // Advance past curse deadline offline -> auto-disarms Move guard & emits CurseFinished
        let acts = logic.handle(GuestInput::Tick { now_unix: 1070 });
        assert!(acts.iter().any(|a| matches!(
            a,
            HostAction::SetGuard { check: GuardKind::Move, levels, .. } if levels.is_empty()
        )));
        assert!(acts.iter().any(|a| matches!(
            a,
            HostAction::EmitEvent { event: BoxEvent::CurseFinished { curse_id: 9, .. }, .. }
        )));
    }

    #[test]
    fn fragile_box_warmup_violation_and_offline_expiry() {
        let mut logic = BoxLogic::new();
        logic.handle(GuestInput::Init {
            now_unix: 2000,
            ribbon_pulled: false,
            stm32_link_up: true,
            mqtt_connected: false,
        });

        // Start FragileBox with 10s warmup
        let acts = logic.handle(GuestInput::Command {
            now_unix: 2000,
            req_id: "c1".into(),
            cmd: BoxCommand::StartCurse(CurseJob {
                curse_id: 3,
                kind: BoxCurseKind::FragileBox {
                    max_accel_mg: 1200,
                    max_gyro_dps: 0,
                },
                warmup_secs: 10,
                duration_secs: 60,
                expires_at_unix: 2070,
            }),
        });
        // Not armed yet during warmup
        assert!(!acts.iter().any(|a| matches!(
            a,
            HostAction::SetGuard { check: GuardKind::Shock, levels, .. } if !levels.is_empty()
        )));

        // Shock during warmup should NOT count as violation
        let acts = logic.handle(GuestInput::ImuShock {
            now_unix: 2005,
            level: 0,
            accel_mg: 2000,
            gyro_dps: 0,
        });
        assert!(acts.is_empty());

        // Tick at t=2010 arms shock guard
        let acts = logic.handle(GuestInput::Tick { now_unix: 2010 });
        assert!(acts.iter().any(|a| matches!(
            a,
            HostAction::SetGuard { check: GuardKind::Shock, levels, .. } if !levels.is_empty()
        )));

        // Shock after arming records CurseViolation
        let acts = logic.handle(GuestInput::ImuShock {
            now_unix: 2015,
            level: 0,
            accel_mg: 1800,
            gyro_dps: 10,
        });
        assert!(acts.iter().any(|a| matches!(
            a,
            HostAction::EmitEvent { event: BoxEvent::CurseViolation { curse_id: 3, .. }, .. }
        )));

        // Tick at expiry disarms shock guard & reports violation_count = 1
        let acts = logic.handle(GuestInput::Tick { now_unix: 2070 });
        assert!(acts.iter().any(|a| matches!(
            a,
            HostAction::EmitEvent {
                event: BoxEvent::CurseFinished {
                    curse_id: 3,
                    violation_count: 1
                },
                ..
            }
        )));
        assert!(acts.iter().any(|a| matches!(
            a,
            HostAction::SetGuard { check: GuardKind::Shock, levels, .. } if levels.is_empty()
        )));
    }

    #[test]
    fn speed_limit_uses_rolling_average() {
        let mut logic = BoxLogic::new();
        logic.handle(GuestInput::Init {
            now_unix: 3000,
            ribbon_pulled: false,
            stm32_link_up: true,
            mqtt_connected: true,
        });
        logic.handle(GuestInput::Command {
            now_unix: 3000,
            req_id: "s1".into(),
            cmd: BoxCommand::StartCurse(CurseJob {
                curse_id: 5,
                kind: BoxCurseKind::SpeedLimit {
                    max_speed_mps: 2.0,
                    window_secs: 10,
                },
                warmup_secs: 0,
                duration_secs: 60,
                expires_at_unix: 3060,
            }),
        });

        let fix = |speed: f32| BoxGnssFix {
            latitude: -33.86,
            longitude: 151.20,
            accuracy_m: Some(5.0),
            altitude_m: None,
            speed_mps: Some(speed),
            heading_deg: None,
            satellites_used: Some(8),
            utc_ms: None,
        };

        // Single high sample shouldn't trip (requires >= 2 samples)
        let acts = logic.handle(GuestInput::GnssFix {
            now_unix: 3001,
            fix: fix(3.5),
        });
        assert!(!acts.iter().any(|a| matches!(
            a,
            HostAction::EmitEvent { event: BoxEvent::CurseViolation { .. }, .. }
        )));

        // Second high sample brings rolling average > 2.0 -> triggers violation
        let acts = logic.handle(GuestInput::GnssFix {
            now_unix: 3003,
            fix: fix(3.1),
        });
        assert!(acts.iter().any(|a| matches!(
            a,
            HostAction::EmitEvent { event: BoxEvent::CurseViolation { curse_id: 5, .. }, .. }
        )));
    }

    #[test]
    fn speed_limit_ignores_pre_curse_samples_and_expires_first() {
        let mut logic = BoxLogic::new();
        logic.handle(GuestInput::Init {
            now_unix: 4000,
            ribbon_pulled: false,
            stm32_link_up: true,
            mqtt_connected: true,
        });
        let fix = |speed: f32| BoxGnssFix {
            latitude: -33.86,
            longitude: 151.20,
            accuracy_m: Some(5.0),
            altitude_m: None,
            speed_mps: Some(speed),
            heading_deg: None,
            satellites_used: Some(8),
            utc_ms: None,
        };

        // High speed BEFORE the curse is armed
        logic.handle(GuestInput::GnssFix {
            now_unix: 4001,
            fix: fix(8.0),
        });
        logic.handle(GuestInput::GnssFix {
            now_unix: 4002,
            fix: fix(8.0),
        });

        // Start SpeedLimit at t=4005 (arm_at_unix = 4005)
        logic.handle(GuestInput::Command {
            now_unix: 4005,
            req_id: "sl-pre".into(),
            cmd: BoxCommand::StartCurse(CurseJob {
                curse_id: 11,
                kind: BoxCurseKind::SpeedLimit {
                    max_speed_mps: 2.0,
                    window_secs: 30,
                },
                warmup_secs: 0,
                duration_secs: 20,
                expires_at_unix: 4025,
            }),
        });

        // Slow compliant sample after arming must NOT be penalized by pre-curse 8.0 m/s samples!
        let acts = logic.handle(GuestInput::GnssFix {
            now_unix: 4007,
            fix: fix(1.0),
        });
        assert!(!acts.iter().any(|a| matches!(
            a,
            HostAction::EmitEvent { event: BoxEvent::CurseViolation { .. }, .. }
        )));

        // Delayed tick past expiry on a warmup curse must expire without arming
        logic.handle(GuestInput::Command {
            now_unix: 4010,
            req_id: "sl-exp".into(),
            cmd: BoxCommand::StartCurse(CurseJob {
                curse_id: 12,
                kind: BoxCurseKind::FragileBox {
                    max_accel_mg: 1000,
                    max_gyro_dps: 0,
                },
                warmup_secs: 5,
                duration_secs: 10,
                expires_at_unix: 4025,
            }),
        });
        let acts = logic.handle(GuestInput::Tick { now_unix: 4030 });
        assert!(!acts.iter().any(|a| matches!(
            a,
            HostAction::EmitEvent { event: BoxEvent::CurseArmed { curse_id: 12 }, .. }
        )));
        assert!(acts.iter().any(|a| matches!(
            a,
            HostAction::EmitEvent { event: BoxEvent::CurseFinished { curse_id: 12, .. }, .. }
        )));
    }

    #[test]
    fn sync_curses_reconciles_by_id_without_resetting_warmup_or_counters() {
        let mut logic = BoxLogic::new();
        logic.handle(GuestInput::Init {
            now_unix: 5000,
            ribbon_pulled: false,
            stm32_link_up: true,
            mqtt_connected: true,
        });

        let job = CurseJob {
            curse_id: 77,
            kind: BoxCurseKind::FragileBox {
                max_accel_mg: 900,
                max_gyro_dps: 0,
            },
            warmup_secs: 10,
            duration_secs: 60,
            expires_at_unix: 5060,
        };

        // Start curse at t=5000 (arms at t=5010)
        logic.handle(GuestInput::Command {
            now_unix: 5000,
            req_id: "start-77".into(),
            cmd: BoxCommand::StartCurse(job.clone()),
        });
        // Tick at t=5010 -> curse #77 becomes armed
        let acts = logic.handle(GuestInput::Tick { now_unix: 5010 });
        assert!(acts.iter().any(|a| matches!(
            a,
            HostAction::EmitEvent { event: BoxEvent::CurseArmed { curse_id: 77 }, .. }
        )));

        // Reconnect SyncCurses at t=5055 (only 5s left, < original 10s warmup!)
        // Must preserve armed state without re-arming or resetting warmup!
        let sync_acts = logic.handle(GuestInput::Command {
            now_unix: 5055,
            req_id: "sync-77".into(),
            cmd: BoxCommand::SyncCurses { active: vec![job] },
        });
        assert!(!sync_acts.iter().any(|a| matches!(
            a,
            HostAction::EmitEvent { event: BoxEvent::CurseArmed { curse_id: 77 }, .. }
        )));
        assert!(logic.curses[0].armed);
        assert_eq!(logic.curses[0].arm_at_unix, 5010);

        // Starting an already-expired curse must ACK ok=false
        let exp_acts = logic.handle(GuestInput::Command {
            now_unix: 6000,
            req_id: "exp-99".into(),
            cmd: BoxCommand::StartCurse(CurseJob {
                curse_id: 99,
                kind: BoxCurseKind::FragileBox {
                    max_accel_mg: 900,
                    max_gyro_dps: 0,
                },
                warmup_secs: 0,
                duration_secs: 10,
                expires_at_unix: 5999,
            }),
        });
        assert!(exp_acts.iter().any(|a| matches!(
            a,
            HostAction::SendAck(ack) if ack.req_id == "exp-99" && !ack.ok
        )));
    }

    #[test]
    fn sync_curses_updates_expiry_after_pause_and_rearms_expired_curse() {
        let mut logic = BoxLogic::new();
        logic.handle(GuestInput::Init {
            now_unix: 1000,
            ribbon_pulled: false,
            stm32_link_up: true,
            mqtt_connected: true,
        });
        let job = CurseJob {
            curse_id: 55,
            kind: BoxCurseKind::FragileBox {
                max_accel_mg: 1200,
                max_gyro_dps: 0,
            },
            warmup_secs: 10,
            duration_secs: 60,
            expires_at_unix: 1070,
        };
        logic.handle(GuestInput::Command {
            now_unix: 1000,
            req_id: "start".into(),
            cmd: BoxCommand::StartCurse(job.clone()),
        });
        logic.handle(GuestInput::Tick { now_unix: 1010 });
        assert!(logic.curses[0].armed);
        logic.handle(GuestInput::ImuShock {
            now_unix: 1020,
            level: 1,
            accel_mg: 1500,
            gyro_dps: 0,
        });
        assert_eq!(logic.curses[0].violation_count, 1);

        // Server shifted expiry forward by 100s after a pause while box stayed armed.
        let shifted = CurseJob {
            duration_secs: 160,
            expires_at_unix: 1170,
            ..job.clone()
        };
        logic.handle(GuestInput::Command {
            now_unix: 1040,
            req_id: "sync-shift".into(),
            cmd: BoxCommand::SyncCurses {
                active: vec![shifted.clone()],
            },
        });
        assert!(logic.curses[0].armed);
        assert_eq!(logic.curses[0].arm_at_unix, 1010);
        assert_eq!(logic.curses[0].violation_count, 1);
        assert_eq!(logic.curses[0].job.expires_at_unix, 1170);
        assert_eq!(logic.curses[0].job.duration_secs, 160);

        // Box went offline and finished the curse locally at t=1170.
        logic.handle(GuestInput::Tick { now_unix: 1170 });
        assert!(logic.curses.is_empty());

        // On reconnect after a longer pause, server re-sends it with a later deadline.
        let rearmed = CurseJob {
            warmup_secs: 10,
            duration_secs: 50,
            expires_at_unix: 1250,
            ..job
        };
        logic.handle(GuestInput::Command {
            now_unix: 1200,
            req_id: "sync-rearm".into(),
            cmd: BoxCommand::SyncCurses {
                active: vec![rearmed],
            },
        });
        assert_eq!(logic.curses.len(), 1);
        assert!(!logic.curses[0].armed);
        assert_eq!(logic.curses[0].arm_at_unix, 1210);
        assert_eq!(logic.curses[0].job.expires_at_unix, 1250);
    }

    fn violations(acts: &[HostAction]) -> usize {
        acts.iter()
            .filter(|a| matches!(a, HostAction::EmitEvent { event: BoxEvent::CurseViolation { .. }, .. }))
            .count()
    }

    #[test]
    fn a_curse_counts_one_violation_per_holdoff() {
        let mut logic = BoxLogic::new();
        logic.handle(GuestInput::Init {
            now_unix: 6000,
            ribbon_pulled: false,
            stm32_link_up: true,
            mqtt_connected: true,
        });
        for (curse_id, kind) in [
            (21, BoxCurseKind::FragileBox { max_accel_mg: 1200, max_gyro_dps: 0 }),
            (22, BoxCurseKind::DontMove { accel_mg: 250, gyro_dps: 0 }),
        ] {
            logic.handle(GuestInput::Command {
                now_unix: 6000,
                req_id: format!("h{curse_id}"),
                cmd: BoxCommand::StartCurse(CurseJob {
                    curse_id,
                    kind,
                    warmup_secs: 0,
                    duration_secs: 120,
                    expires_at_unix: 6120,
                }),
            });
        }
        let shock = |logic: &mut BoxLogic, now_unix| {
            logic.handle(GuestInput::ImuShock { now_unix, level: 0, accel_mg: 2000, gyro_dps: 0 })
        };
        let moved = |logic: &mut BoxLogic, now_unix| {
            logic.handle(GuestInput::ImuMoved { now_unix, level: 0, accel_mg: 400, gyro_dps: 0 })
        };

        // The board reports once a second while the Box is handled roughly.
        assert_eq!(violations(&shock(&mut logic, 6010)), 1);
        assert_eq!(violations(&moved(&mut logic, 6010)), 1);
        for now in 6011..6015 {
            let acts = shock(&mut logic, now);
            assert_eq!(violations(&acts), 0, "shock at {now}");
            assert!(acts.is_empty(), "a bump that doesn't count doesn't sound either");
            assert_eq!(violations(&moved(&mut logic, now)), 0, "move at {now}");
        }
        assert_eq!(violations(&shock(&mut logic, 6015)), 1);
        assert_eq!(violations(&moved(&mut logic, 6015)), 1);
        assert_eq!(logic.curses.iter().map(|c| c.violation_count).collect::<Vec<_>>(), [2, 2]);

        // A clock set back doesn't hold violations off until it catches up.
        assert_eq!(violations(&shock(&mut logic, 5000)), 1);
    }

    #[test]
    fn nothing_breaks_a_curse_while_the_ribbon_is_out() {
        let mut logic = BoxLogic::new();
        logic.handle(GuestInput::Init {
            now_unix: 9000,
            ribbon_pulled: false,
            stm32_link_up: true,
            mqtt_connected: true,
        });
        for (curse_id, kind) in [
            (31, BoxCurseKind::FragileBox { max_accel_mg: 1200, max_gyro_dps: 0 }),
            (32, BoxCurseKind::DontMove { accel_mg: 250, gyro_dps: 0 }),
            (33, BoxCurseKind::SpeedLimit { max_speed_mps: 2.0, window_secs: 5 }),
        ] {
            logic.handle(GuestInput::Command {
                now_unix: 9000,
                req_id: format!("r{curse_id}"),
                cmd: BoxCommand::StartCurse(CurseJob {
                    curse_id,
                    kind,
                    warmup_secs: 0,
                    duration_secs: 120,
                    expires_at_unix: 9120,
                }),
            });
        }
        // Bumped, moved and carried off at a run, for long enough to count.
        let handled = |logic: &mut BoxLogic, from: i64| -> usize {
            (from..from + 8)
                .flat_map(|now_unix| {
                    let fix = BoxGnssFix {
                        latitude: 0.0,
                        longitude: 0.0,
                        accuracy_m: None,
                        altitude_m: None,
                        speed_mps: Some(5.0),
                        heading_deg: None,
                        satellites_used: None,
                        utc_ms: None,
                    };
                    [
                        logic.handle(GuestInput::ImuShock { now_unix, level: 0, accel_mg: 2000, gyro_dps: 0 }),
                        logic.handle(GuestInput::ImuMoved { now_unix, level: 0, accel_mg: 400, gyro_dps: 0 }),
                        logic.handle(GuestInput::GnssFix { now_unix, fix }),
                    ]
                })
                .map(|acts| violations(&acts))
                .sum()
        };
        logic.handle(GuestInput::Pin3Changed { now_unix: 9010, pulled: true });
        assert_eq!(handled(&mut logic, 9011), 0);
        logic.handle(GuestInput::Pin3Changed { now_unix: 9030, pulled: false });
        assert!(handled(&mut logic, 9031) >= 3);
        let counts: Vec<_> = logic.curses.iter().map(|c| c.violation_count > 0).collect();
        assert_eq!(counts, [true, true, true]);
    }

    #[test]
    fn the_ribbon_alarm_sounds_every_time_but_reports_once_per_holdoff() {
        let mut logic = BoxLogic::new();
        logic.handle(GuestInput::Init {
            now_unix: 7000,
            ribbon_pulled: true,
            stm32_link_up: true,
            mqtt_connected: true,
        });
        let reports = |acts: &[HostAction]| {
            acts.iter()
                .filter(|a| matches!(a, HostAction::EmitEvent { event: BoxEvent::RibbonViolation { .. }, .. }))
                .count()
        };
        let sounds = |acts: &[HostAction]| {
            acts.iter()
                .filter(|a| matches!(a, HostAction::PlayRtttl { tune, .. } if tune == RTTTL_MOVED))
                .count()
        };
        let mut total = 0;
        for now in 7001..=7012 {
            let acts = logic.handle(GuestInput::ImuMoved { now_unix: now, level: 0, accel_mg: 500, gyro_dps: 0 });
            assert_eq!(sounds(&acts), 1, "alarm at {now}");
            total += reports(&acts);
        }
        // Reported at 7005 and 7010: until then the Box may only have been
        // moving when the guard was armed.
        assert_eq!(total, 2);
    }

    #[test]
    fn turning_off_plays_a_tune_and_answers_last() {
        let acts = BoxLogic::new().handle(GuestInput::Command {
            now_unix: 1000,
            req_id: "off".into(),
            cmd: BoxCommand::PowerOff { wake_on_nfc: true },
        });
        assert!(
            matches!(&acts[..], [HostAction::PlayRtttl { tune, .. }, HostAction::PowerOff, HostAction::SendAck(ack)]
                if tune == RTTTL_POWER_OFF && ack.ok && ack.req_id == "off"),
            "{acts:?}"
        );
    }

    #[test]
    fn loading_sets_the_volume_even_with_the_board_down() {
        for stm32_link_up in [true, false] {
            let acts = BoxLogic::new().handle(GuestInput::Init {
                now_unix: 8000,
                ribbon_pulled: false,
                stm32_link_up,
                mqtt_connected: true,
            });
            assert!(acts.contains(&HostAction::SetVolume { percent: 100 }));
        }
    }

    /// What sounds in each second from `from` to `to`, on ticks alone.
    fn sounds(logic: &mut BoxLogic, from: i64, to: i64) -> Vec<(i64, String)> {
        (from..=to)
            .flat_map(|now_unix| {
                let acts = logic.handle(GuestInput::Tick { now_unix });
                acts.into_iter().filter_map(move |a| match a {
                    HostAction::PlayRtttl { tune, .. } => {
                        Some((now_unix, tune.split(':').next().unwrap().to_string()))
                    }
                    HostAction::PlaySound { name, .. } => Some((now_unix, name)),
                    _ => None,
                })
            })
            .collect()
    }

    fn warned_curse(curse_id: i64, now_unix: i64, warmup_secs: u32) -> GuestInput {
        GuestInput::Command {
            now_unix,
            req_id: format!("w{curse_id}"),
            cmd: BoxCommand::StartCurse(CurseJob {
                curse_id,
                kind: BoxCurseKind::DontMove { accel_mg: 250, gyro_dps: 0 },
                warmup_secs,
                duration_secs: 60,
                expires_at_unix: now_unix + i64::from(warmup_secs) + 60,
            }),
        }
    }

    #[test]
    fn a_curse_counts_down_to_its_start() {
        let mut logic = BoxLogic::new();
        logic.handle(warned_curse(41, 100, 15));
        let mut expected: Vec<_> = (105..=111).map(|t| (t, "count".to_string())).collect();
        expected.extend((112..=114).map(|t| (t, "last".to_string())));
        expected.push((115, "armed".to_string()));
        // The alert that announces it plays out, and nothing beeps once it's on.
        assert_eq!(sounds(&mut logic, 100, 130), expected);

        // A long warning beeps every five seconds until the last ten.
        let mut logic = BoxLogic::new();
        logic.handle(warned_curse(42, 200, 30));
        let early: Vec<_> = sounds(&mut logic, 200, 219).into_iter().map(|(t, _)| t).collect();
        assert_eq!(early, [205, 210, 215]);
    }

    #[test]
    fn the_countdown_stops_with_its_curse_and_yields_to_other_sounds() {
        let mut logic = BoxLogic::new();
        logic.handle(warned_curse(43, 100, 15));
        assert_eq!(sounds(&mut logic, 101, 106).len(), 2);
        logic.handle(GuestInput::Command {
            now_unix: 106,
            req_id: "c".into(),
            cmd: BoxCommand::CancelCurse { curse_id: 43 },
        });
        assert_eq!(sounds(&mut logic, 107, 130), []);

        // The movement alarm isn't cut off by a beep.
        let mut logic = BoxLogic::new();
        logic.handle(GuestInput::Pin3Changed { now_unix: 190, pulled: true });
        logic.handle(warned_curse(44, 200, 15));
        sounds(&mut logic, 200, 206);
        logic.handle(GuestInput::ImuMoved { now_unix: 206, level: 0, accel_mg: 900, gyro_dps: 0 });
        assert_eq!(sounds(&mut logic, 207, 208), [(208, "count".to_string())]);

        // One curse arming is heard over another counting down.
        let mut logic = BoxLogic::new();
        logic.handle(warned_curse(45, 300, 10));
        logic.handle(warned_curse(46, 300, 14));
        let end: Vec<_> = sounds(&mut logic, 301, 314).into_iter().filter(|(t, _)| *t >= 309).collect();
        let end: Vec<_> = end.iter().map(|(t, name)| (*t, name.as_str())).collect();
        assert_eq!(end, [(309, "last"), (310, "armed"), (312, "last"), (313, "last"), (314, "armed")]);
    }

    /// What sounds when the server calls a curse off.
    fn called_off(logic: &mut BoxLogic, curse_id: i64, now_unix: i64) -> Vec<String> {
        let cmd = BoxCommand::CancelCurse { curse_id };
        let acts = logic.handle(GuestInput::Command { now_unix, req_id: "c".into(), cmd });
        acts.into_iter()
            .filter_map(|a| match a {
                HostAction::PlayRtttl { tune, .. } => Some(tune.split(':').next().unwrap().to_string()),
                HostAction::PlaySound { name, .. } => Some(name),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_last_curse_to_end_gets_the_tune() {
        // One runs out while another is on, and then that one does too.
        let mut logic = BoxLogic::new();
        logic.handle(warned_curse(51, 100, 0));
        logic.handle(warned_curse(52, 120, 0));
        let heard = [(160, "ok".to_string()), (180, "clear".to_string())];
        assert_eq!(sounds(&mut logic, 121, 200), heard);
        // The server's own end to it comes late, and says nothing more.
        assert!(called_off(&mut logic, 52, 201).is_empty());

        // Called off early, even while it's still counting down.
        for warmup in [0, 60] {
            logic.handle(warned_curse(53, 300, warmup));
            sounds(&mut logic, 301, 330);
            assert_eq!(called_off(&mut logic, 53, 330), ["clear"]);
        }
    }

    #[test]
    fn a_broken_curse_or_a_claim_gets_no_tune() {
        // It takes its pose, and then the Box is moved, which ends it.
        let mut logic = BoxLogic::new();
        logic.handle(warned_curse(54, 100, 0));
        sounds(&mut logic, 101, 120);
        let acts = logic.handle(GuestInput::ImuMoved { now_unix: 120, level: 0, accel_mg: 900, gyro_dps: 0 });
        assert!(acts.iter().any(|a| matches!(a, HostAction::EmitEvent { event: BoxEvent::CurseViolation { .. }, .. })));
        assert!(called_off(&mut logic, 54, 125).is_empty());

        // The claim's sound plays out.
        logic.handle(warned_curse(55, 200, 0));
        sounds(&mut logic, 201, 220);
        let cmd = BoxCommand::PlaySound { name: "success".into(), repeat: 0 };
        logic.handle(GuestInput::Command { now_unix: 220, req_id: "s".into(), cmd });
        assert!(called_off(&mut logic, 55, 220).is_empty());

        // One broken a while ago ends like any other.
        logic.handle(warned_curse(56, 300, 0));
        sounds(&mut logic, 301, 320);
        logic.handle(GuestInput::ImuMoved { now_unix: 320, level: 0, accel_mg: 900, gyro_dps: 0 });
        assert_eq!(called_off(&mut logic, 56, 340), ["clear"]);
    }

    /// The board's `move` guard: it takes the Box's pose the moment it's armed,
    /// and reports `moved` once a second for as long as the reading is away from it.
    struct Board {
        logic: BoxLogic,
        /// Quarter seconds since the start.
        quarters: i64,
        guard: Option<(u16, i32)>,
        next_report: i64,
        /// When an alarm sounded, and every event, in seconds since the start.
        alarms: Vec<i64>,
        events: Vec<(i64, BoxEvent)>,
    }

    const START: i64 = 9000;

    impl Board {
        fn new() -> Self {
            let mut board = Self {
                logic: BoxLogic::new(),
                quarters: 0,
                guard: None,
                next_report: 0,
                alarms: Vec::new(),
                events: Vec::new(),
            };
            board.send(
                GuestInput::Init { now_unix: START, ribbon_pulled: false, stm32_link_up: true, mqtt_connected: true },
                0,
            );
            board
        }

        fn now(&self) -> i64 {
            START + self.quarters / 4
        }

        /// `reading` is what the accelerometer shows, in mg along one axis.
        fn send(&mut self, input: GuestInput, reading: i32) {
            let at = self.now() - START;
            for action in self.logic.handle(input) {
                match action {
                    HostAction::SetGuard { check: GuardKind::Move, levels, .. } => {
                        self.guard = levels.first().map(|l| (l.accel_mg, reading));
                    }
                    HostAction::PlayRtttl { tune, .. } if tune == RTTTL_MOVED => self.alarms.push(at),
                    HostAction::EmitEvent { event, .. } => self.events.push((at, event)),
                    _ => {}
                }
            }
        }

        /// A *Don't Move* curse that counts from now.
        fn dont_move(&mut self, reading: i32) {
            let job = CurseJob {
                curse_id: 31,
                kind: BoxCurseKind::DontMove { accel_mg: 250, gyro_dps: 0 },
                warmup_secs: 0,
                duration_secs: 60,
                expires_at_unix: self.now() + 60,
            };
            let cmd = BoxCommand::StartCurse(job);
            self.send(GuestInput::Command { now_unix: self.now(), req_id: "d".into(), cmd }, reading);
        }

        fn pin(&mut self, pulled: bool, reading: i32) {
            self.send(GuestInput::Pin3Changed { now_unix: self.now(), pulled }, reading);
        }

        /// Runs for `secs`, with the reading a function of the quarter second.
        fn run(&mut self, secs: i64, reading: impl Fn(i64) -> i32) {
            for _ in 0..secs * 4 {
                self.quarters += 1;
                let reading = reading(self.quarters);
                if self.quarters % 4 == 0 {
                    self.send(GuestInput::Tick { now_unix: self.now() }, reading);
                }
                let Some((limit, pose)) = self.guard else { continue };
                let accel_mg = reading.abs_diff(pose) as u16;
                if accel_mg >= limit && self.quarters >= self.next_report {
                    self.next_report = self.quarters + 4;
                    let now_unix = self.now();
                    self.send(GuestInput::ImuMoved { now_unix, level: 0, accel_mg, gyro_dps: 0 }, reading);
                }
            }
        }

        fn reports(&self) -> Vec<i64> {
            let ribbon = |e: &BoxEvent| matches!(e, BoxEvent::RibbonViolation { .. });
            self.events.iter().filter(|(_, e)| ribbon(e)).map(|(at, _)| *at).collect()
        }

        fn broken(&self) -> Vec<i64> {
            let curse = |e: &BoxEvent| matches!(e, BoxEvent::CurseViolation { .. });
            self.events.iter().filter(|(_, e)| curse(e)).map(|(at, _)| *at).collect()
        }
    }

    /// Someone running with The Box: the reading swings by more than a g.
    fn running(quarter: i64) -> i32 {
        [900, -700, 1400, -200, 600][quarter.rem_euclid(5) as usize]
    }

    #[test]
    fn a_pin_pulled_on_the_run_stops_beeping_once_the_box_is_still() {
        let mut board = Board::new();
        board.run(3, running);
        board.pin(true, 1400);
        board.run(3, running);
        assert!(!board.alarms.is_empty(), "it sounds while they keep running");

        // Put down at 6 s, on its side.
        board.run(30, |_| 0);
        assert!(board.alarms.iter().all(|at| *at <= 7), "{:?}", board.alarms);
        assert_eq!(board.reports(), [0; 0], "stopping in time isn't reported");

        // Picked up again at 36 s, and put down another way up.
        board.alarms.clear();
        board.run(1, running);
        assert_eq!(board.alarms, [36]);
        assert_eq!(board.reports(), [36]);
        board.run(20, |_| 1000);
        assert!(board.alarms.iter().all(|at| *at <= 38), "{:?}", board.alarms);
        assert_eq!(board.reports(), [36]);
    }

    #[test]
    fn a_box_that_never_stops_is_still_reported() {
        let mut board = Board::new();
        board.pin(true, 1400);
        board.run(17, running);
        assert_eq!(board.reports(), [5, 10, 15]);
    }

    #[test]
    fn dont_move_forgives_a_box_put_down_as_it_starts() {
        let mut board = Board::new();
        board.run(3, running);
        board.dont_move(1400);
        board.run(2, running);
        board.run(20, |_| 0);
        assert_eq!(board.broken(), [0; 0]);
        assert!(board.alarms.is_empty());

        // Picked up at 25 s: that counts straight away.
        board.run(2, running);
        assert_eq!(board.broken(), [25]);

        // Carried on through the start instead.
        let mut board = Board::new();
        board.dont_move(1400);
        board.run(8, running);
        assert_eq!(board.broken(), [5]);
    }

    #[test]
    fn a_pose_taken_on_the_way_down_is_taken_again() {
        let mut board = Board::new();
        // 250 mg off is under the ribbon's 300, so it doesn't trip.
        board.pin(true, 250);
        board.run(5, |_| 0);
        assert_eq!(board.guard, Some((300, 0)));
        // Lying still, it's left alone.
        board.run(5, |_| 20);
        assert_eq!(board.guard, Some((300, 0)));
        assert!(board.alarms.is_empty());

        // The pin goes back in: nothing left to settle.
        board.pin(false, 20);
        board.run(5, running);
        assert_eq!(board.guard, None);
        assert!(board.alarms.is_empty());
    }

    #[test]
    fn the_pose_settles_again_after_the_board_comes_back() {
        let mut board = Board::new();
        board.pin(true, 0);
        board.run(5, |_| 0);
        for stm32_link_up in [false, true] {
            let now_unix = board.now();
            board.send(GuestInput::LinkState { now_unix, stm32_link_up, mqtt_connected: true }, 900);
        }
        board.run(10, |_| 0);
        assert!(board.alarms.iter().all(|at| *at <= 6), "{:?}", board.alarms);
        assert_eq!(board.reports(), [0; 0]);
        assert_eq!(board.guard, Some((300, 0)));
    }
}
