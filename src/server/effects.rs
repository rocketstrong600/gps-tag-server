//! Timed effects as GPS Tag uses them: ending them with their cards' hooks, and
//! what each viewer may know of them. `flow::server::timers` keeps their clocks.
use std::collections::HashMap;

use flow::server::view::Viewer;
use leptos::prelude::ServerFnError;
use rand::{rngs::StdRng, SeedableRng};

use crate::{
    models::{TimedEffectKind, TimedEffectStatus, TimedEffectView},
    server::{
        cards::{self, Changes},
        gps_tag::SPOOFS,
    },
};

/// Settle any running effects in `game_id` whose deadline has already elapsed
/// at `now`, running their hooks. Publish the changes after commit.
pub async fn expire_due_game_effects_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    game_id: i64,
    now: i64,
) -> Result<Changes, ServerFnError> {
    cards::expire_due(tx, &mut StdRng::from_os_rng(), game_id, now).await
}

/// As `game_id` resumes at `now`, give each appeal window back the time the
/// pause took: it stopped with the game. A recording still arriving kept
/// arriving, so it gets none.
pub async fn extend_appeals_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    game_id: i64,
    now: i64,
) -> Result<(), ServerFnError> {
    sqlx::query(
        "UPDATE submissions SET appeal_until = appeal_until + ?1 - (SELECT max(ended_at) FROM box_holds
             WHERE game_id = ?2 AND end_reason = 'paused')
         WHERE game_id = ?2 AND status = 'rejected' AND appeal_until > (SELECT max(ended_at) FROM box_holds
             WHERE game_id = ?2 AND end_reason = 'paused')",
    )
    .bind(now)
    .bind(game_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

#[derive(Clone, Debug, sqlx::FromRow)]
pub struct TimedEffectRow {
    pub id: i64,
    pub game_id: i64,
    pub kind: TimedEffectKind,
    pub effect_type: String,
    pub label: String,
    pub instructions: Option<String>,
    pub consequence: Option<String>,
    pub channel_key: Option<String>,
    pub target_team_id: Option<i64>,
    pub source_team_id: Option<i64>,
    pub duration_secs: i64,
    pub remaining_secs: i64,
    pub started_at: Option<i64>,
    pub status: TimedEffectStatus,
    pub created_at: i64,
    pub ended_at: Option<i64>,
    pub card_team_id: Option<i64>,
}

/// Whether `viewer` may see effect `row` at all. A *Projection* or *Decoy*
/// is the Hunted's secret for the whole game: knowing where the signature
/// was moved to tells a Hunter where The Box really was. Only its team and
/// the Gamemasters see it until the game is over.
pub fn effect_hidden(row: &TimedEffectRow, viewer: Viewer) -> bool {
    SPOOFS.contains(&row.effect_type.as_str())
        && match viewer {
            Viewer::Admin | Viewer::PublicCompleted => false,
            Viewer::Spectator => true,
            Viewer::Player { team_id } => team_id.is_none() || team_id != row.target_team_id,
        }
}

/// Project a raw `timed_effects` row into a viewer-safe `TimedEffectView`.
///
/// Enforces **Curse Anonymity Until Expiry**:
/// - While `kind == Curse && status == Active`:
///   - `Admin`: sees full curse identity and caster.
///   - `Caster` (`viewer_team_id == source_team_id`): sees full curse identity and caster.
///   - `Target` (`viewer_team_id == target_team_id`): sees curse identity, **caster is redacted**.
///   - Everyone else (other player teams & spectators): **both curse identity and caster are redacted**
///     (they only see that the target has an active curse, plus channel/timer).
/// - Once `status != Active` (`Expired`, `Violated`, `Cancelled`): full curse identity & caster are revealed.
pub fn project_effect_view(
    row: &TimedEffectRow,
    team_names: &HashMap<i64, String>,
    viewer: Viewer,
) -> TimedEffectView {
    let target_team_name = row
        .target_team_id
        .and_then(|id| team_names.get(&id).cloned());
    let raw_source_name = row
        .source_team_id
        .and_then(|id| team_names.get(&id).cloned());

    let is_active_curse =
        row.kind == TimedEffectKind::Hostile && row.status == TimedEffectStatus::Active;

    let (redact_identity, redact_caster) = if !is_active_curse {
        (false, false)
    } else {
        match viewer {
            Viewer::Admin | Viewer::PublicCompleted => (false, false),
            Viewer::Spectator => (true, true),
            Viewer::Player { team_id } => {
                let is_caster = team_id.is_some() && team_id == row.source_team_id;
                let is_target = team_id.is_some() && team_id == row.target_team_id;
                if is_caster {
                    (false, false)
                } else if is_target {
                    (false, true)
                } else {
                    (true, true)
                }
            }
        }
    };

    TimedEffectView {
        id: row.id,
        game_id: row.game_id,
        kind: row.kind,
        effect_type: if redact_identity {
            "active_curse".to_string()
        } else {
            row.effect_type.clone()
        },
        label: if redact_identity {
            "Active Curse".to_string()
        } else {
            row.label.clone()
        },
        instructions: if redact_identity {
            None
        } else {
            row.instructions.clone()
        },
        consequence: if redact_identity {
            None
        } else {
            row.consequence.clone()
        },
        channel_key: row.channel_key.clone(),
        target_team_id: row.target_team_id,
        target_team_name,
        source_team_id: if redact_caster {
            None
        } else {
            row.source_team_id
        },
        source_team_name: if redact_caster {
            row.source_team_id.map(|_| "Anonymous".to_string())
        } else {
            raw_source_name
        },
        duration_secs: row.duration_secs,
        remaining_secs: row.remaining_secs,
        started_at: row.started_at,
        status: row.status,
        created_at: row.created_at,
        ended_at: row.ended_at,
        is_identity_redacted: redact_identity,
        is_caster_redacted: redact_caster,
        on_card: matches!(viewer, Viewer::Player { team_id: Some(id) } if row.card_team_id == Some(id)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_spoof_is_only_seen_by_its_team_until_the_game_is_over() {
        let mut row = sample_curse_row(TimedEffectStatus::Expired);
        row.kind = TimedEffectKind::Helpful;
        row.effect_type = "box_projection".into();
        let player = |team| Viewer::Player { team_id: Some(team) };
        assert!(!effect_hidden(&row, player(100)));
        assert!(effect_hidden(&row, player(200)));
        assert!(effect_hidden(&row, Viewer::Spectator));
        assert!(!effect_hidden(&row, Viewer::Admin));
        assert!(!effect_hidden(&row, Viewer::PublicCompleted));
    }

    #[test]
    fn a_seal_only_replaces_the_hud_notice_for_the_card_holder() {
        let mut row = sample_curse_row(TimedEffectStatus::Active);
        row.card_team_id = Some(30);
        let view = |id| {
            project_effect_view(
                &row,
                &HashMap::new(),
                Viewer::Player { team_id: Some(id) },
            )
        };
        assert!(view(30).on_card);
        assert!(!view(40).on_card);
    }

    fn sample_curse_row(status: TimedEffectStatus) -> TimedEffectRow {
        TimedEffectRow {
            id: 1,
            game_id: 10,
            kind: TimedEffectKind::Hostile,
            effect_type: "box_fragile".to_string(),
            label: "Fragile Box".to_string(),
            instructions: Some("Walk only".into()),
            consequence: Some("Lose 60 seconds".into()),
            channel_key: Some("box_movement".to_string()),
            target_team_id: Some(100),
            source_team_id: Some(200),
            duration_secs: 300,
            remaining_secs: 250,
            started_at: Some(1000),
            status,
            created_at: 950,
            ended_at: (status != TimedEffectStatus::Active).then_some(1250),
            card_team_id: None,
        }
    }

    #[test]
    fn curse_anonymity_redacts_until_expiry() {
        let mut names = HashMap::new();
        names.insert(100, "Red".to_string());
        names.insert(200, "Blue".to_string());
        names.insert(300, "Green".to_string());

        let active = sample_curse_row(TimedEffectStatus::Active);

        // Admin sees everything
        let admin_view = project_effect_view(&active, &names, Viewer::Admin);
        assert_eq!(admin_view.label, "Fragile Box");
        assert_eq!(admin_view.source_team_id, Some(200));
        assert!(!admin_view.is_identity_redacted);
        assert!(!admin_view.is_caster_redacted);

        // Caster (Blue = 200) sees everything
        let caster_view =
            project_effect_view(&active, &names, Viewer::Player { team_id: Some(200) });
        assert_eq!(caster_view.label, "Fragile Box");
        assert_eq!(caster_view.source_team_id, Some(200));
        assert!(!caster_view.is_identity_redacted);
        assert!(!caster_view.is_caster_redacted);

        // Cursed Target (Red = 100) sees what curse it is, but NOT who cast it
        let target_view =
            project_effect_view(&active, &names, Viewer::Player { team_id: Some(100) });
        assert_eq!(target_view.label, "Fragile Box");
        assert_eq!(target_view.source_team_id, None);
        assert_eq!(target_view.source_team_name.as_deref(), Some("Anonymous"));
        assert!(!target_view.is_identity_redacted);
        assert!(target_view.is_caster_redacted);

        // Other Team (Green = 300) sees only that Red is cursed — neither identity nor caster
        let other_view =
            project_effect_view(&active, &names, Viewer::Player { team_id: Some(300) });
        assert_eq!(other_view.label, "Active Curse");
        assert_eq!(other_view.effect_type, "active_curse");
        assert_eq!(other_view.source_team_id, None);
        assert_eq!(other_view.instructions, None);
        assert_eq!(other_view.consequence, None);
        assert_eq!(target_view.instructions, active.instructions);
        assert_eq!(target_view.consequence, active.consequence);
        assert!(other_view.is_identity_redacted);
        assert!(other_view.is_caster_redacted);

        // Once expired, everyone sees both curse identity and caster
        let expired = sample_curse_row(TimedEffectStatus::Expired);
        let expired_other = project_effect_view(
            &expired,
            &names,
            Viewer::Player { team_id: Some(300) },
        );
        assert_eq!(expired_other.label, "Fragile Box");
        assert_eq!(expired_other.source_team_id, Some(200));
        assert_eq!(expired_other.source_team_name.as_deref(), Some("Blue"));
        assert!(!expired_other.is_identity_redacted);
        assert!(!expired_other.is_caster_redacted);
    }
}
