//! Where The Box reads as being. Location power-ups measure its **signature**,
//! the position it reports to Hunters, which *Projection* and *Decoy* can move
//! ([`Spoof`]).
use card_studio::card_table::format_duration;
use flow::gps::{self, destination, Position};
use leptos::prelude::ServerFnError;
use serde::{Deserialize, Serialize};

use super::Result;
use crate::{
    models::TimedEffectKind,
    server::cards::{
        effect::{self, Clock},
        Playing, Turn,
    },
};

/// The effects that move the signature. Each is the secret of the team that
/// played it, and ends when that team loses The Box.
pub(crate) const SPOOFS: [&str; 2] = ["box_projection", "box_decoy"];

/// Where The Box last said it was, and when its receiver took that fix.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoxFix {
    pub position: Position,
    pub fixed_at: i64,
}

/// What a location power-up reads: the signature, and when The Box took the
/// fix behind it. The Box can go a while without a fix (indoors, or deep in a
/// bag), so a reading says how old its fix was. Under a spoof the age is
/// still the real fix's, so it can't give the spoof away.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Signature {
    pub position: Position,
    pub fixed_at: i64,
}

impl Signature {
    /// `summary`, then how old The Box's fix was at `now`.
    pub fn aged(&self, summary: &str, now: i64) -> String {
        format!("{summary} Based on where The Box was {} ago.", age_text(now - self.fixed_at))
    }
}

/// "8 s", "3 min" or "1 h 5 min". At least a second: The Box's receiver and
/// the server keep slightly different clocks.
fn age_text(secs: i64) -> String {
    match secs.max(1) {
        s @ ..60 => format!("{s} s"),
        s @ 60..3600 => format!("{} min", s / 60),
        s => format!("{} h {} min", s / 3600, s % 3600 / 60),
    }
}

/// A Hunted power-up that moves The Box's signature away from The Box.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Spoof {
    /// *Projection*: the signature stays `distance_m` from The Box along
    /// `bearing_deg`, wherever The Box goes.
    Projection { bearing_deg: f64, distance_m: f64 },
    /// *Decoy*: the signature leaves `origin` along `bearing_deg` at
    /// `speed_mps` and stops after `distance_m`.
    Decoy {
        origin: Position,
        bearing_deg: f64,
        distance_m: f64,
        speed_mps: f64,
    },
}

impl Spoof {
    /// The signature The Box reports from `real` after `running_secs` of the
    /// effect's own (pause-aware) running time.
    pub fn signature(&self, real: Position, running_secs: i64) -> Position {
        match *self {
            Self::Projection {
                bearing_deg,
                distance_m,
            } => destination(real, bearing_deg, distance_m.max(0.0)),
            Self::Decoy {
                origin,
                bearing_deg,
                distance_m,
                speed_mps,
            } => {
                let travelled = running_secs.max(0) as f64 * speed_mps.max(0.0);
                destination(origin, bearing_deg, travelled.min(distance_m.max(0.0)))
            }
        }
    }
}

/// Where The Box reads as being: its fix, moved by the newest *Projection*
/// or *Decoy* the holder of The Box has running.
pub(crate) async fn signature(
    conn: &mut sqlx::SqliteConnection,
    game: i64,
    box_fix: Option<BoxFix>,
    now: i64,
) -> Result<Signature> {
    let real = box_fix
        .filter(|f| f.position.is_valid())
        .ok_or_else(|| ServerFnError::new("The Box hasn't reported its position yet"))?;
    let spoof: Option<(String, i64, i64, Option<i64>)> = sqlx::query_as(
        "SELECT params_json, duration_secs, remaining_secs, started_at FROM timed_effects
         WHERE game_id = ?1 AND status = 'active'
         AND source_team_id IS (SELECT hunted_team_id FROM game_sessions WHERE id = ?1)
         AND effect_type IN ('box_projection', 'box_decoy')
         AND (started_at IS NULL OR started_at + remaining_secs > ?2)
         ORDER BY id DESC LIMIT 1",
    )
    .bind(game)
    .bind(now)
    .fetch_optional(conn)
    .await?;
    let position = match spoof {
        Some((json, duration, remaining, started)) => effect::params::<Spoof>(&json)?
            .signature(real.position, effect::running_secs(duration, remaining, started, now)),
        None => real.position,
    };
    Ok(Signature {
        position,
        fixed_at: real.fixed_at,
    })
}

/// Move the signature for as long as the card in `play` says.
pub(super) async fn spoof(
    turn: &mut Turn<'_, '_>,
    play: &mut Playing<'_>,
    effect_type: &str,
    spoof: Spoof,
    duration_secs: u32,
) -> Result<()> {
    let (_, instance) = play.seat()?;
    let (bearing, metres) = match spoof {
        Spoof::Projection { bearing_deg, distance_m } | Spoof::Decoy { bearing_deg, distance_m, .. } => {
            (bearing_deg, distance_m)
        }
    };
    let summary = format!(
        "{}: the signature heads {:.0} m {} ({:.0}°) for {}.",
        play.card.title,
        metres,
        gps::compass_point(bearing),
        bearing,
        format_duration(i64::from(duration_secs))
    );
    let mut e = play.effect(TimedEffectKind::Helpful, effect_type, Clock::Runs(i64::from(duration_secs)));
    e.target = Some(turn.team);
    e.instance = Some(instance);
    e.instructions = Some(&summary);
    e.params = serde_json::to_value(&spoof)?;
    turn.start(e).await?;
    play.messages.push(summary);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAGOON: Position = Position { lat: -16.9186, lon: 145.7781, accuracy_m: 5.0 };

    #[test]
    fn ages_read_in_seconds_minutes_then_hours() {
        assert_eq!(age_text(-3), "1 s");
        assert_eq!(age_text(0), "1 s");
        assert_eq!(age_text(59), "59 s");
        assert_eq!(age_text(60), "1 min");
        assert_eq!(age_text(3599), "59 min");
        assert_eq!(age_text(3900), "1 h 5 min");
    }

    #[test]
    fn projection_follows_the_box_and_a_decoy_walks_then_stops() {
        let projection = Spoof::Projection {
            bearing_deg: 90.0,
            distance_m: 300.0,
        };
        let moved = Position { accuracy_m: 8.0, ..gps::destination(LAGOON, 0.0, 200.0) };
        let shown = projection.signature(moved, 0);
        assert!((gps::distance_m(moved, shown) - 300.0).abs() < 0.5);
        assert_eq!(shown.accuracy_m, 8.0);

        let decoy = Spoof::Decoy {
            origin: LAGOON,
            bearing_deg: 180.0,
            distance_m: 100.0,
            speed_mps: 2.0,
        };
        // The Box's own position no longer matters.
        assert!(gps::distance_m(LAGOON, decoy.signature(moved, 0)) < 0.1);
        assert!((gps::distance_m(LAGOON, decoy.signature(moved, 30)) - 60.0).abs() < 0.5);
        assert!((gps::distance_m(LAGOON, decoy.signature(moved, 600)) - 100.0).abs() < 0.5);
    }
}
