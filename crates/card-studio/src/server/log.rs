//! Cards in the game's log: what each viewer may know of a card played against
//! a team, and what cards' effects are called there.
use std::collections::HashMap;

use flow::{
    model::{TimerStatus, TimerView, Tone},
    server::{
        log::{Log, LoggedChange, LoggedTimer},
        view::Viewer,
    },
};
use sqlx::SqliteConnection;

use super::Result;
use crate::{card_type::CardKind, effect::EffectKind, model::TimedEffectKind};

/// An effect of a card played against a team, still going: the card, the team
/// it's on and the team that played it.
type Secret = (i64, Option<i64>, Option<i64>);

/// Put the cards' names on what they did in `log`. Who played a card against
/// another team stays secret until it ends, as [`show_change`] and
/// [`show_timer`] say.
pub async fn show(conn: &mut SqliteConnection, game: i64, viewer: Viewer, log: &mut Log) -> Result<()> {
    let secrets: Vec<Secret> = sqlx::query_as(
        "SELECT card_instance_id, target_team_id, source_team_id FROM timed_effects
         WHERE game_id = ? AND status = 'active' AND kind = ? AND card_instance_id IS NOT NULL",
    )
    .bind(game)
    .bind(TimedEffectKind::Hostile)
    .fetch_all(&mut *conn)
    .await?;
    log.ledger.retain_mut(|change| show_change(change, &secrets, viewer));

    let holders: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT e.id, i.team_id FROM timed_effects e
         JOIN game_card_instances i ON i.id = e.card_instance_id AND i.closed_at IS NULL
         WHERE e.game_id = ? AND e.status = 'active'",
    )
    .bind(game)
    .fetch_all(conn)
    .await?;
    let holders: HashMap<i64, i64> = holders.into_iter().collect();
    let mut timers = std::mem::take(&mut log.timers);
    for logged in &mut timers {
        let source = logged.timer.source_team_id.map(|team| log.team(team));
        show_timer(logged, source, holders.get(&logged.timer.id).copied(), viewer);
    }
    log.timers = timers;
    Ok(())
}

/// What an effect that `viewer` may only know the target of is called.
fn unnamed() -> String {
    format!("Active {}", TimedEffectKind::Hostile.label())
}

/// Whether `viewer` may see `change` at all. While a card played against a team
/// is going, only the team that played it and the Gamemasters see what its
/// cash and points were for, and the team it's on sees its own. Anyone else
/// sees that team was charged, but not for what, and nothing that went to
/// another team, who would give away who played it.
fn show_change(change: &mut LoggedChange, secrets: &[Secret], viewer: Viewer) -> bool {
    let Some(kind) = CardKind::find(&change.source) else { return true };
    change.badge = kind.card_type().name.clone();
    let viewer = match viewer {
        Viewer::Admin | Viewer::PublicCompleted => return true,
        Viewer::Spectator => None,
        Viewer::Player { team_id } => team_id,
    };
    let from_card = |secret: &&Secret| kind.hostile && change.source_id == Some(secret.0);
    let secrets: Vec<&Secret> = secrets.iter().filter(from_card).collect();
    if secrets.is_empty() || secrets.iter().any(|(_, _, by)| by.is_some() && *by == viewer) {
        return true;
    }
    let on_target = secrets.iter().any(|(_, target, _)| *target == Some(change.team_id));
    if on_target && viewer != Some(change.team_id) {
        change.reason = unnamed();
    }
    on_target
}

/// Name `logged` after what it does, and hide who played it, if it was played
/// against a team and is still going. The Gamemasters and the team that played
/// it see everything. The team it's on sees what it is, but not who played it.
/// Anyone else only sees that there's something on that team, and its clock.
/// `source` is who played it, and `holder` has the card it sits on.
fn show_timer(logged: &mut LoggedTimer, source: Option<String>, holder: Option<i64>, viewer: Viewer) {
    let timer = &mut logged.timer;
    let Some(kind) = TimedEffectKind::find(&timer.kind) else { return };
    timer.badge = kind.label().into();
    timer.tone = match kind {
        TimedEffectKind::Hostile => Tone::Rose,
        TimedEffectKind::Helpful => Tone::Cyan,
        TimedEffectKind::ChannelCooldown => Tone::Amber,
        TimedEffectKind::Immunity => Tone::Emerald,
        TimedEffectKind::Other => Tone::Muted,
    };
    timer.breakable = EffectKind::find(&timer.effect_type).is_some_and(|effect| effect.breakable);
    timer.elsewhere = matches!(viewer, Viewer::Player { team_id: Some(team) } if holder == Some(team));
    if kind != TimedEffectKind::Hostile {
        return;
    }
    logged.tone = Tone::Rose;
    logged.end_note = match source {
        Some(source) => format!("Revealed: cast by {source}"),
        None => format!("{} ended", kind.label()),
    };
    let viewer = match viewer {
        Viewer::Admin | Viewer::PublicCompleted => return,
        Viewer::Spectator => None,
        Viewer::Player { team_id } => team_id,
    };
    if timer.status != TimerStatus::Active || viewer.is_some() && viewer == timer.source_team_id {
        return;
    }
    if timer.source_team_id.take().is_some() {
        timer.origin = Some("caster hidden until expiry".into());
        logged.start_note = Some("caster hidden".into());
    }
    if viewer.is_none() || viewer != timer.target_team_id {
        hide(timer);
    }
}

/// Leave only that there's something on the team, and its clock.
fn hide(timer: &mut TimerView) {
    timer.effect_type = "hidden".into();
    timer.label = unnamed();
    timer.instructions = None;
    timer.consequence = None;
    timer.breakable = false;
}

#[cfg(test)]
mod tests {
    use flow::model::LedgerCurrency;

    use super::*;

    const RED: i64 = 1;
    const BLUE: i64 = 2;
    const GREEN: i64 = 3;

    fn player(team: i64) -> Viewer {
        Viewer::Player { team_id: Some(team) }
    }

    #[test]
    fn a_curse_in_play_keeps_its_ledger_entries_anonymous() {
        // Red cursed Blue with card 7; it pays Red for each break.
        let live = [(7, Some(BLUE), Some(RED))];
        let shown = |team, live: &[Secret], viewer| {
            let mut change = LoggedChange {
                id: 1,
                team_id: team,
                currency: LedgerCurrency::Score,
                delta: -30,
                reason: "Fragile Box shock violation".into(),
                source: "curse".into(),
                source_id: Some(7),
                created_at: 0,
                badge: String::new(),
            };
            show_change(&mut change, live, viewer).then_some(change.reason)
        };
        let known = Some("Fragile Box shock violation".to_string());

        for viewer in [Viewer::Admin, player(RED)] {
            assert_eq!(shown(BLUE, &live, viewer), known);
            assert_eq!(shown(RED, &live, viewer), known);
        }
        // Blue knows the curse, not the caster.
        assert_eq!(shown(BLUE, &live, player(BLUE)), known);
        assert_eq!(shown(RED, &live, player(BLUE)), None);
        // Everyone else only learns Blue is cursed.
        for viewer in [player(GREEN), Viewer::Spectator] {
            assert_eq!(shown(BLUE, &live, viewer).unwrap(), "Active Curse");
            assert_eq!(shown(RED, &live, viewer), None);
        }
        // Once it's over, everything shows.
        assert_eq!(shown(RED, &[], player(GREEN)), known);
    }

    /// Blue's curse on Red, as `viewer` sees it.
    fn curse(status: TimerStatus, holder: Option<i64>, viewer: Viewer) -> LoggedTimer {
        let mut logged = LoggedTimer {
            timer: TimerView {
                id: 1,
                kind: "curse".into(),
                effect_type: "box_fragile".into(),
                label: "Fragile Box".into(),
                instructions: Some("Walk only".into()),
                consequence: Some("Lose 60 seconds".into()),
                target_team_id: Some(RED),
                target_team_name: Some("Red".into()),
                source_team_id: Some(BLUE),
                duration_secs: 300,
                remaining_secs: 250,
                started_at: Some(1000),
                status,
                created_at: 950,
                ended_at: (status != TimerStatus::Active).then_some(1250),
                badge: String::new(),
                tone: Tone::Muted,
                origin: Some("from Blue".into()),
                breakable: false,
                elsewhere: false,
            },
            tone: Tone::Cyan,
            start_note: Some("from Blue".into()),
            end_note: "Ended (expired)".into(),
        };
        show_timer(&mut logged, Some("Blue".into()), holder, viewer);
        logged
    }

    #[test]
    fn a_seal_only_replaces_the_hud_notice_for_the_card_holder() {
        let elsewhere = |team| curse(TimerStatus::Active, Some(30), player(team)).timer.elsewhere;
        assert!(elsewhere(30));
        assert!(!elsewhere(40));
    }

    #[test]
    fn curse_anonymity_redacts_until_expiry() {
        // The Gamemaster and the caster see everything.
        for viewer in [Viewer::Admin, player(BLUE)] {
            let seen = curse(TimerStatus::Active, None, viewer);
            assert_eq!(seen.timer.label, "Fragile Box");
            assert_eq!(seen.timer.source_team_id, Some(BLUE));
            assert_eq!(seen.timer.origin.as_deref(), Some("from Blue"));
            assert_eq!(seen.start_note.as_deref(), Some("from Blue"));
        }

        // The cursed team sees what curse it is, but NOT who cast it.
        let target = curse(TimerStatus::Active, None, player(RED));
        assert_eq!(target.timer.label, "Fragile Box");
        assert_eq!(target.timer.source_team_id, None);
        assert_eq!(target.timer.origin.as_deref(), Some("caster hidden until expiry"));
        assert_eq!(target.start_note.as_deref(), Some("caster hidden"));
        assert_eq!(target.timer.instructions.as_deref(), Some("Walk only"));
        assert_eq!(target.timer.consequence.as_deref(), Some("Lose 60 seconds"));

        // Everyone else sees only that Red is cursed: neither identity nor caster.
        for viewer in [player(GREEN), Viewer::Spectator, Viewer::Player { team_id: None }] {
            let other = curse(TimerStatus::Active, None, viewer).timer;
            assert_eq!((other.label.as_str(), other.badge.as_str()), ("Active Curse", "Curse"));
            assert_eq!((other.source_team_id, &other.instructions, &other.consequence), (None, &None, &None));
            assert_eq!(other.origin.as_deref(), Some("caster hidden until expiry"));
            assert!(other.effect_type != "box_fragile" && !other.breakable);
        }

        // Once it's over, everyone sees both.
        let over = curse(TimerStatus::Expired, None, player(GREEN));
        assert_eq!(over.timer.label, "Fragile Box");
        assert_eq!(over.timer.source_team_id, Some(BLUE));
        assert_eq!(over.start_note.as_deref(), Some("from Blue"));
        assert_eq!(over.end_note, "Revealed: cast by Blue");
    }
}
