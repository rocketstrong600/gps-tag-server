//! Timed effects that cards start, and the state each kind keeps.
//!
//! `effect_type` is the card effect's `type_name()` (`box_fragile`,
//! `lethargy`, …) or one of the engine's own kinds below. A kind with state
//! keeps it in `params_json` as one of the typed structs here.
use super::*;
use box_proto::{BoxCurseKind, CurseJob};
use card_studio::{
    gps::{self, Heat, HeatChange, HeatScale, Position},
    schema::CardUsageSpec,
};
use serde::{Deserialize, Serialize};

use crate::models::TimedEffectKind;

/// Proof a played card asks its target for, against the clock.
pub(crate) const DEADLINE: &str = "deadline";
/// *Not It*: a challenge passed to the target, against the clock.
pub(crate) const ASSIGNED: &str = "assign_challenge";
/// The wait between two presses of a power-up with charges.
pub(crate) const CHARGE_COOLDOWN: &str = "charge_cooldown";
/// The wait after a channel's last curse on a team ends.
pub(crate) const CHANNEL_COOLDOWN: &str = "channel_cooldown";
pub(crate) const BLOCKER: &str = "replace_hand_card_blocker";
pub(crate) const HOTTER_COLDER: &str = "hotter_colder";
pub(crate) const BEARING: &str = "bearing";
pub(crate) const LETHARGY: &str = "lethargy";
/// A timer the Gamemaster started by hand. It only counts down.
pub(crate) const MANUAL_TIMER: &str = "manual_timer";
/// Run on The Box itself.
pub(crate) const BOX_CURSES: [&str; 3] = ["box_fragile", "box_dont_move", "box_speed_limit"];
/// Move the signature The Box reports to Hunters.
pub(crate) const SPOOFS: [&str; 2] = ["box_projection", "box_decoy"];

/// A curse The Box enforces.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct BoxCurse {
    pub rule: BoxCurseKind,
    pub warmup_secs: u32,
    pub ends_on_violation: bool,
    #[serde(default)]
    pub violations: u32,
}

impl BoxCurse {
    /// The job for The Box, ending `remaining_secs` after `now`. A curse with
    /// less time left than its warm-up still warms up first.
    pub fn job(&self, curse_id: i64, remaining_secs: i64, now: i64) -> CurseJob {
        let remaining = remaining_secs.max(1);
        CurseJob {
            curse_id,
            kind: self.rule.clone(),
            warmup_secs: self.warmup_secs.min(remaining as u32),
            duration_secs: (remaining as u32).saturating_sub(self.warmup_secs).max(1),
            expires_at_unix: now + remaining,
        }
    }
}

/// A curse against crossing a road (*Stranded*), as `server::roads` judges it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RoadRule {
    /// How long a team that crosses has to go back. 0: only the Gamemaster
    /// says a road was crossed.
    #[serde(default)]
    pub get_back_secs: u32,
    /// When that time runs out, while they're across.
    #[serde(default)]
    pub back_by: Option<i64>,
}

/// The latest reading from an active *Dowsing* card, so the map can draw its ray.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct BearingState {
    pub at: Position,
    pub bearing_deg: f64,
    pub read_at: i64,
}

/// A power-up used a press at a time (*Thermometer*).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Charges {
    pub used: u16,
    pub total: u16,
    pub cooldown_secs: u32,
    /// The scale this card rolled at its first press. It stays on the server.
    #[serde(default)]
    pub scale: HeatScale,
    /// The distance to the signature at the last press, and how sure it was.
    pub last_m: f64,
    pub last_accuracy_m: f64,
    /// Every reading so far, and the last one in words, for the card to show.
    #[serde(default)]
    pub heats: Vec<Heat>,
    /// Where each reading was taken, in the same order as `heats`.
    #[serde(default)]
    pub points: Vec<Position>,
    #[serde(default)]
    pub said: String,
}

impl Charges {
    /// Before the first press. `scale` is this card's own from here on.
    pub fn new(usage: &CardUsageSpec, scale: HeatScale) -> Self {
        Self {
            used: 0,
            total: usage.charges,
            cooldown_secs: usage.cooldown_secs,
            scale,
            last_m: 0.0,
            last_accuracy_m: 0.0,
            heats: Vec::new(),
            points: Vec::new(),
            said: String::new(),
        }
    }

    /// Take the next reading, from `fix`, and give it in words.
    pub fn read(&mut self, fix: Position, signature: Position) -> String {
        let distance_m = gps::distance_m(fix, signature);
        let accuracy_m = fix.accuracy_m + signature.accuracy_m;
        // Never hotter than the two fixes can be sure of together.
        let heat = self.scale.heat(distance_m.max(fix.accuracy_m.hypot(signature.accuracy_m)));
        let change = match self.heats.last() {
            _ if self.used == 0 => None,
            Some(&last) if heat > last => Some(HeatChange::Warmer),
            Some(&last) if heat < last => Some(HeatChange::Colder),
            _ => Some(HeatChange::between(self.last_m, distance_m, accuracy_m.max(self.last_accuracy_m))),
        };
        self.used += 1;
        self.last_m = distance_m;
        self.last_accuracy_m = accuracy_m;
        self.heats.push(heat);
        self.points.push(fix);
        let than_last = change.map(|c| format!(", {}", c.than_last())).unwrap_or_default();
        format!("{}: reading {} of {}{than_last}.", heat.label(), self.used, self.total)
    }

    /// The readings so far, for the report of the latest.
    pub fn payload(&self, box_fixed_at: i64) -> serde_json::Value {
        serde_json::json!({
            "heats": self.heats,
            "points": self.points,
            "total": self.total,
            "box_fixed_at": box_fixed_at,
        })
    }
}

/// Proof asked of another team.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Deadline {
    /// The card as it was in the hand it was played from, where it goes back
    /// with the proof.
    #[serde(default)]
    pub played: Option<i64>,
}

/// A curse that fills a hand slot until it's paid off.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Blocker {
    pub remove_cost_cash: i64,
}

/// When a new effect's clock starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Clock {
    /// Counts down from now, or from the resume if the game is paused.
    Runs(i64),
    /// Waits until its team has been told (`notice`).
    OnNotice(i64),
    /// No clock: it lasts until something ends it.
    Open,
}

/// A new `timed_effects` row.
pub(crate) struct NewEffect<'a> {
    pub kind: TimedEffectKind,
    pub effect_type: &'a str,
    pub label: &'a str,
    pub instructions: Option<&'a str>,
    pub consequence: Option<&'a str>,
    pub channel: Option<&'a str>,
    pub target: Option<i64>,
    pub source: Option<i64>,
    /// The card the effect sits on, in its holder's hand.
    pub instance: Option<i64>,
    /// The played card whose hooks the effect runs, when it isn't `instance`.
    pub played: Option<i64>,
    pub clock: Clock,
    pub params: serde_json::Value,
}

impl<'a> NewEffect<'a> {
    pub fn new(kind: TimedEffectKind, effect_type: &'a str, label: &'a str, clock: Clock) -> Self {
        Self {
            kind,
            effect_type,
            label,
            instructions: None,
            consequence: None,
            channel: None,
            target: None,
            source: None,
            instance: None,
            played: None,
            clock,
            params: serde_json::json!({}),
        }
    }

    /// Insert the effect. `running` is whether the game's clock is running now.
    pub async fn insert(self, tx: &mut Tx<'_>, game: i64, now: i64, running: bool) -> Result<i64> {
        let (duration, awaiting) = match self.clock {
            Clock::Runs(secs) => (secs.max(1), false),
            Clock::OnNotice(secs) => (secs.max(1), true),
            Clock::Open => (0, false),
        };
        let started = (duration > 0 && !awaiting && running).then_some(now);
        Ok(sqlx::query_scalar(
            "INSERT INTO timed_effects(game_id, kind, effect_type, label, instructions, consequence,
             channel_key, target_team_id, source_team_id, card_instance_id, source_instance_id,
             params_json, duration_secs, remaining_secs, started_at, awaiting_notice, created_at)
             VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?) RETURNING id",
        )
        .bind(game)
        .bind(self.kind)
        .bind(self.effect_type)
        .bind(self.label)
        .bind(self.instructions)
        .bind(self.consequence)
        .bind(self.channel)
        .bind(self.target)
        .bind(self.source)
        .bind(self.instance)
        .bind(self.played)
        .bind(self.params.to_string())
        .bind(duration)
        .bind(duration)
        .bind(started)
        .bind(awaiting)
        .bind(now)
        .fetch_one(&mut **tx)
        .await?)
    }
}

/// Read an effect's typed state.
pub(crate) fn params<T: serde::de::DeserializeOwned>(json: &str) -> Result<T> {
    serde_json::from_str(json).map_err(|e| ServerFnError::new(format!("Bad effect state: {e}")))
}

/// Seconds an effect has actually run: its duration less what's left now.
pub(crate) fn running_secs(duration: i64, remaining: i64, started: Option<i64>, now: i64) -> i64 {
    let left = match started {
        Some(started) => remaining - (now - started).max(0),
        None => remaining,
    };
    (duration - left.max(0)).max(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const THE_BOX: Position = Position { lat: -16.92, lon: 145.7781, accuracy_m: 5.0 };

    fn south(distance_m: f64, accuracy_m: f64) -> Position {
        Position { accuracy_m, ..gps::destination(THE_BOX, 180.0, distance_m) }
    }

    #[test]
    fn a_reading_says_how_hot_and_which_way_it_went() {
        let usage = CardUsageSpec { charges: 6, cooldown_secs: 0, expires_after_secs: None };
        let mut charges = Charges::new(&usage, HeatScale::default());
        let mut read = |distance_m, accuracy_m| charges.read(south(distance_m, accuracy_m), THE_BOX);
        assert_eq!(read(500.0, 5.0), "Warm: reading 1 of 6.");
        assert_eq!(read(400.0, 5.0), "Warm: reading 2 of 6, warmer than the last one.");
        assert_eq!(read(396.0, 5.0), "Warm: reading 3 of 6, about the same as the last one.");
        assert_eq!(read(20.0, 30.0), "You're on fire: reading 4 of 6, warmer than the last one.");
        // Standing on it with a fix this poor can't say it's that close.
        assert_eq!(read(0.0, 100.0), "Really hot: reading 5 of 6, colder than the last one.");
        assert_eq!(read(3000.0, 5.0), "Really cold: reading 6 of 6, colder than the last one.");
        use Heat::*;
        assert_eq!(charges.heats, [Warm, Warm, Warm, OnFire, ReallyHot, ReallyCold]);
    }

    #[test]
    fn a_thermometer_from_before_the_scale_carries_on() {
        let mut charges: Charges = params(
            r#"{"used":1,"total":4,"cooldown_secs":0,"last_m":300.0,"last_accuracy_m":10.0,"trail":["start"],"said":"Starting reading taken."}"#,
        )
        .unwrap();
        assert_eq!(charges.read(south(200.0, 5.0), THE_BOX), "Hot: reading 2 of 4, warmer than the last one.");
        assert_eq!(charges.heats, [Heat::Hot]);
    }
}
