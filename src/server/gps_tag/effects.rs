//! GPS Tag's own card effects. `card-game.toml` names each one and the fields
//! a pack fills in, and this has what they do. The card engine runs the rest
//! (`Does`).
use box_proto::BoxCurseKind;
use card_studio::{
    card_table::{Countdown, InPlay, Seal, SealKind},
    effect::NumberOrInput,
    schema::{CardDef, CardEffectSpec},
};
use leptos::prelude::ServerFnError;
use serde::Deserialize;

use super::{
    box_curses::{self, Watch},
    readings::{self, Charges, HeatScale, BEARING, HOTTER_COLDER},
    signature::{self, Spoof},
    Field, Result,
};
use crate::{
    models::TimedEffectKind,
    server::{
        cards::{
            effect::{self, Clock},
            Playing, Turn,
        },
        roads::{RoadRule, STRANDED},
    },
};

/// Walking pace, the speed a *Decoy* travels at unless its card says otherwise.
const WALKING_MPS: f64 = 1.4;

/// An effect with what its card filled in.
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Effect {
    BoxFragile {
        max_accel_mg: u16,
        max_gyro_dps: u16,
        #[serde(flatten)]
        watch: Watch,
    },
    BoxDontMove {
        max_accel_mg: u16,
        max_gyro_dps: u16,
        #[serde(flatten)]
        watch: Watch,
    },
    BoxSpeedLimit {
        max_speed_mps: f32,
        window_secs: u32,
        #[serde(flatten)]
        watch: Watch,
    },
    BoxProjection {
        duration_secs: u32,
        bearing_deg: NumberOrInput,
        distance_m: NumberOrInput,
    },
    BoxDecoy {
        duration_secs: u32,
        bearing_deg: NumberOrInput,
        distance_m: NumberOrInput,
        speed_mps: Option<f64>,
    },
    Bearing {
        duration_secs: u32,
    },
    Sector {},
    WithinRadius {
        radius_m: f64,
    },
    HotterColder(HeatScale),
    NearestPlace {
        place_type: String,
    },
    Stranded {
        duration_secs: u32,
        get_back_secs: u32,
    },
}

/// Whether the effect stays on the table while it works. The rest answer at
/// once.
pub(super) fn lasts(spec: &CardEffectSpec, card: &CardDef) -> Result<bool> {
    use Effect::*;
    Ok(match spec.read()? {
        BoxFragile { .. } | BoxDontMove { .. } | BoxSpeedLimit { .. } => true,
        BoxProjection { .. } | BoxDecoy { .. } | Bearing { .. } | Stranded { .. } => true,
        HotterColder(_) => readings::reads_again(card),
        Sector {} | WithinRadius { .. } | NearestPlace { .. } => false,
    })
}

/// Start an effect of the card in `play`.
pub(super) async fn start(turn: &mut Turn<'_, '_>, play: &mut Playing<'_>, spec: &CardEffectSpec) -> Result<()> {
    use Effect::*;
    let id = &spec.kind.id;
    match spec.read()? {
        BoxFragile { max_accel_mg, max_gyro_dps, watch } => {
            let rule = BoxCurseKind::FragileBox { max_accel_mg, max_gyro_dps };
            box_curses::start(turn, play, id, rule, watch).await
        }
        BoxDontMove { max_accel_mg, max_gyro_dps, watch } => {
            let rule = BoxCurseKind::DontMove { accel_mg: max_accel_mg, gyro_dps: max_gyro_dps };
            box_curses::start(turn, play, id, rule, watch).await
        }
        BoxSpeedLimit { max_speed_mps, window_secs, watch } => {
            let rule = BoxCurseKind::SpeedLimit { max_speed_mps, window_secs };
            box_curses::start(turn, play, id, rule, watch).await
        }
        BoxProjection { duration_secs, bearing_deg, distance_m } => {
            let spoof = Spoof::Projection {
                bearing_deg: play.direction(&bearing_deg)?,
                distance_m: play.distance(&distance_m)?,
            };
            signature::spoof(turn, play, id, spoof, duration_secs).await
        }
        BoxDecoy { duration_secs, bearing_deg, distance_m, speed_mps } => {
            let origin = Field::of(play.found)
                .box_fix
                .map(|f| f.position)
                .filter(|p| p.is_valid())
                .ok_or_else(|| ServerFnError::new("The Box hasn't reported its position yet"))?;
            let spoof = Spoof::Decoy {
                origin,
                bearing_deg: play.direction(&bearing_deg)?,
                distance_m: play.distance(&distance_m)?,
                speed_mps: speed_mps.unwrap_or(WALKING_MPS),
            };
            signature::spoof(turn, play, id, spoof, duration_secs).await
        }
        Bearing { duration_secs } => readings::bearing(turn, play, duration_secs).await,
        Sector {} => readings::sector(turn, play).await,
        WithinRadius { radius_m } => readings::within_radius(turn, play, radius_m).await,
        HotterColder(scale) => readings::hotter_colder(turn, play, scale).await,
        NearestPlace { place_type } => readings::nearest_place(turn, play, &place_type).await,
        Stranded { duration_secs, get_back_secs } => {
            for (team, instance) in play.seats.clone() {
                let clock = Clock::Runs(i64::from(duration_secs));
                let mut e = play.effect(TimedEffectKind::of(play.card.kind), id, clock);
                e.target = Some(team);
                e.instance = Some(instance);
                e.params = serde_json::to_value(RoadRule { get_back_secs, back_by: None })?;
                turn.start(e).await?;
            }
            play.messages.push(play.in_effect(duration_secs));
            Ok(())
        }
    }
}

/// The seal on a card one of these effects sits on, when there's more to say
/// than its clock. Only while it runs: a pause forgets that they crossed.
pub(super) fn seal(effect_type: &str, params: &str) -> Result<Option<Seal>> {
    if effect_type != STRANDED {
        return Ok(None);
    }
    let back_by = effect::params::<RoadRule>(params)?.back_by;
    Ok(back_by.map(|ends_at| Seal::new(SealKind::GetBack, Countdown::Running { ends_at })))
}

/// What the holder can still do with a card one of these effects sits on.
/// `next` is how long until it can be pressed again.
pub(super) fn in_play(effect_type: &str, params: &str, next: Option<Countdown>) -> Option<InPlay> {
    match effect_type {
        BEARING => Some(InPlay::Bearing),
        HOTTER_COLDER => {
            let charges: Charges = effect::params(params).ok()?;
            Some(InPlay::Charges {
                used: charges.used,
                total: charges.total,
                next,
                heats: charges.heats,
                said: charges.said,
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use card_studio::{effect::EffectKind, registry};

    #[test]
    fn every_effect_the_card_engine_leaves_to_the_game_has_code() {
        crate::card_packs::install_card_game();
        for (kind, entry) in EffectKind::all().zip(registry::effects()).filter(|(kind, _)| kind.does.is_none()) {
            let spec: CardEffectSpec = serde_json::from_value(entry.start.clone()).unwrap();
            if let Err(e) = spec.read::<Effect>() {
                panic!("card-game.toml's {} can't be played: {e}", kind.id);
            }
        }
    }
}
