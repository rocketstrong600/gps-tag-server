use leptos::prelude::*;

use crate::models::{GameLogSnapshot, TimedEffectKind, TimedEffectStatus, ViewerMode};

#[cfg(feature = "ssr")]
use std::collections::HashMap;

#[cfg(feature = "ssr")]
use crate::{
    api::{
        auth::{active_player_on, is_admin_on, require_admin},
        db, effects_mgr, events,
        games::game_on,
        ledger::unix_now,
        spectator::is_spectator_of_with_code,
    },
    models::{
        BoxHold, GameLogCategory, GameLogEntry, GameStatus, HoldEndReason, HoldStartReason,
        LedgerCurrency, LedgerSourceType, ServerEvent, Team, TeamLedgerEntry, TimedEffectView,
    },
    server::effects::{effect_hidden, project_effect_view, EffectViewer, TimedEffectRow},
};

#[cfg(feature = "ssr")]
fn hold_start_verb(reason: HoldStartReason) -> &'static str {
    match reason {
        HoldStartReason::GameStart => "started holding The Box",
        HoldStartReason::Claim => "claimed The Box",
        HoldStartReason::Resume => "resumed holding The Box",
        HoldStartReason::AdminOverride => "was assigned The Box by GM",
    }
}

#[cfg(feature = "ssr")]
fn hold_end_verb(reason: HoldEndReason) -> &'static str {
    match reason {
        HoldEndReason::Claimed => "tagged",
        HoldEndReason::Paused => "paused",
        HoldEndReason::Completed => "game ended",
        HoldEndReason::AdminOverride => "GM swap",
    }
}

#[cfg(feature = "ssr")]
fn source_type_badge(src: LedgerSourceType) -> &'static str {
    match src {
        LedgerSourceType::StartingCash => "Start",
        LedgerSourceType::Challenge => "Challenge",
        LedgerSourceType::Curse => "Curse",
        LedgerSourceType::Powerup => "Power-Up",
        LedgerSourceType::Radar => "Radar",
        LedgerSourceType::Shop => "Shop",
        LedgerSourceType::Discard => "Discard",
        LedgerSourceType::Admin => "GM",
    }
}

#[cfg(feature = "ssr")]
fn kind_label(kind: TimedEffectKind) -> &'static str {
    match kind {
        TimedEffectKind::Curse => "Curse",
        TimedEffectKind::Powerup => "Power-Up",
        TimedEffectKind::ChannelCooldown => "Cooldown",
        TimedEffectKind::Immunity => "Reminder",
        TimedEffectKind::Other => "Effect",
    }
}

#[cfg(feature = "ssr")]
fn format_secs_short(secs: i64) -> String {
    let s = secs.max(0);
    let m = s / 60;
    let rem = s % 60;
    if m > 0 {
        format!("{m}m {rem:02}s")
    } else {
        format!("{rem}s")
    }
}

/// Resolve the requested role and membership in the same snapshot as the visible data.
#[cfg(feature = "ssr")]
pub(crate) async fn game_view(
    conn: &mut sqlx::SqliteConnection,
    game_id: i64,
    viewer_mode: ViewerMode,
    spectator_code: Option<&str>,
) -> Result<(crate::models::GameSession, EffectViewer), ServerFnError> {
    let game = game_on(&mut *conn, game_id)
        .await?
        .ok_or_else(|| ServerFnError::new("Game not found"))?;

    // Explicitly authorize only the requested presentation role (S1).
    let viewer = match viewer_mode {
        ViewerMode::Admin => {
            if !is_admin_on(&mut *conn).await? {
                return Err(ServerFnError::new("Unauthorized"));
            }
            EffectViewer::Admin
        }
        ViewerMode::Spectator => {
            let ok = is_spectator_of_with_code(&mut *conn, game_id, spectator_code).await?
                || game.status == GameStatus::Completed;
            if !ok {
                return Err(ServerFnError::new("Unauthorized"));
            }
            if game.status == GameStatus::Completed {
                EffectViewer::PublicCompleted
            } else {
                EffectViewer::Spectator
            }
        }
        ViewerMode::Player => {
            if game.status == GameStatus::Completed {
                EffectViewer::PublicCompleted
            } else {
                let player = active_player_on(&mut *conn).await?;
                let Some(p) = player.filter(|p| p.number_confirmed && p.game_id == game_id) else {
                    return Err(ServerFnError::new("Unauthorized"));
                };
                EffectViewer::Player { team_id: p.team_id }
            }
        }
    };
    Ok((game, viewer))
}

/// A curse effect still in play: card instance, target and caster.
#[cfg(feature = "ssr")]
type LiveCurse = (i64, Option<i64>, Option<i64>);

/// What a ledger entry may show a viewer.
#[cfg(feature = "ssr")]
#[derive(Debug, PartialEq, Eq)]
enum CurseEntry {
    Shown,
    /// It hit a cursed team: say so, but not with what.
    Anonymous,
    /// It went to someone else, who would give the caster away.
    Hidden,
}

/// Curse anonymity for the ledger: while a curse is in play, only the
/// caster and the Gamemasters see what its time and cash entries were for,
/// and the cursed team sees its own. Anyone else sees that a cursed team
/// was charged, and nothing that went to another team.
#[cfg(feature = "ssr")]
fn curse_entry(row: &TeamLedgerEntry, live: &[LiveCurse], viewer: EffectViewer) -> CurseEntry {
    let effects: Vec<&LiveCurse> = live
        .iter()
        .filter(|(card, _, _)| row.source_type == LedgerSourceType::Curse && row.source_id == Some(*card))
        .collect();
    let viewer_team = match viewer {
        EffectViewer::Admin | EffectViewer::PublicCompleted => return CurseEntry::Shown,
        EffectViewer::Spectator => None,
        EffectViewer::Player { team_id } => team_id,
    };
    if effects.is_empty() || effects.iter().any(|(_, _, caster)| caster.is_some() && *caster == viewer_team) {
        return CurseEntry::Shown;
    }
    match effects.iter().any(|(_, target, _)| *target == Some(row.team_id)) {
        true if viewer_team == Some(row.team_id) => CurseEntry::Shown,
        true => CurseEntry::Anonymous,
        false => CurseEntry::Hidden,
    }
}

/// Unified chronological Game Log + Active Timed Effects snapshot.
/// Applies role-based DTO redaction:
/// - Active curses follow **Curse Anonymity Until Expiry** (`project_effect_view`).
/// - Opposing teams' `cash` ledger entries are hidden from other player teams while the game isn't Completed.
#[server]
pub async fn get_game_log(
    game_id: i64,
    viewer_mode: ViewerMode,
    spectator_code: Option<String>,
    limit: Option<i64>,
) -> Result<GameLogSnapshot, ServerFnError> {
    let mut tx = db()?.begin().await?;
    let (game, viewer) =
        game_view(&mut tx, game_id, viewer_mode, spectator_code.as_deref()).await?;
    let can_see_all_cash = matches!(
        viewer,
        EffectViewer::Admin | EffectViewer::Spectator | EffectViewer::PublicCompleted
    );
    let viewer_team_id = match viewer {
        EffectViewer::Player { team_id } => team_id,
        _ => None,
    };

    let max_entries = limit.unwrap_or(60).clamp(10, 200) as usize;
    let now = unix_now();

    let teams: Vec<Team> = sqlx::query_as(
        "SELECT id, game_id, team_name FROM teams WHERE game_id = ? ORDER BY id ASC",
    )
    .bind(game_id)
    .fetch_all(&mut *tx)
    .await?;
    let team_names: HashMap<i64, String> =
        teams.iter().map(|t| (t.id, t.team_name.clone())).collect();

    let holds: Vec<BoxHold> = sqlx::query_as(
        "SELECT id, game_id, team_id, started_at, ended_at, start_reason, end_reason
         FROM box_holds
         WHERE game_id = ?
         ORDER BY started_at DESC, id DESC
         LIMIT ?",
    )
    .bind(game_id)
    .bind(max_entries as i64)
    .fetch_all(&mut *tx)
    .await?;

    // Apply cash visibility predicate BEFORE LIMIT so hidden opponent cash never starves history (B3).
    let ledger_rows: Vec<TeamLedgerEntry> = if can_see_all_cash {
        sqlx::query_as(
            "SELECT id, game_id, team_id, currency, delta, reason, source_type, source_id, created_at
             FROM team_ledger
             WHERE game_id = ?
             ORDER BY created_at DESC, id DESC
             LIMIT ?",
        )
        .bind(game_id)
        .bind(max_entries as i64)
        .fetch_all(&mut *tx)
        .await?
    } else {
        sqlx::query_as(
            "SELECT id, game_id, team_id, currency, delta, reason, source_type, source_id, created_at
             FROM team_ledger
             WHERE game_id = ?
               AND (currency != 'cash' OR team_id = ?)
             ORDER BY created_at DESC, id DESC
             LIMIT ?",
        )
        .bind(game_id)
        .bind(viewer_team_id.unwrap_or(-1))
        .bind(max_entries as i64)
        .fetch_all(&mut *tx)
        .await?
    };

    // Curses still in play, so their ledger entries stay as anonymous as they are.
    let live_curses: Vec<LiveCurse> = sqlx::query_as(
        "SELECT card_instance_id, target_team_id, source_team_id FROM timed_effects
         WHERE game_id = ? AND status = 'active' AND kind = 'curse' AND card_instance_id IS NOT NULL",
    )
    .bind(game_id)
    .fetch_all(&mut *tx)
    .await?;

    // Query ALL currently active effects independently of history LIMIT so long curses never vanish (B3).
    let active_effect_rows: Vec<TimedEffectRow> = sqlx::query_as(
        "SELECT id, game_id, kind, effect_type, label, instructions, consequence, channel_key,
                target_team_id, source_team_id, duration_secs, remaining_secs,
                started_at, status, created_at, ended_at,
                (SELECT i.team_id FROM game_card_instances i WHERE i.id = timed_effects.card_instance_id
                 AND i.closed_at IS NULL) AS card_team_id
         FROM timed_effects
         WHERE game_id = ? AND status = 'active'
         ORDER BY created_at DESC, id DESC",
    )
    .bind(game_id)
    .fetch_all(&mut *tx)
    .await?;

    let active_effects: Vec<TimedEffectView> = active_effect_rows
        .iter()
        .filter(|row| !effect_hidden(row, viewer))
        .map(|row| project_effect_view(row, &team_names, viewer))
        .collect();

    let effect_rows: Vec<TimedEffectRow> = sqlx::query_as(
        "SELECT id, game_id, kind, effect_type, label, instructions, consequence, channel_key,
                target_team_id, source_team_id, duration_secs, remaining_secs,
                started_at, status, created_at, ended_at,
                (SELECT i.team_id FROM game_card_instances i WHERE i.id = timed_effects.card_instance_id
                 AND i.closed_at IS NULL) AS card_team_id
         FROM timed_effects
         WHERE game_id = ?
         ORDER BY COALESCE(ended_at, created_at) DESC, id DESC
         LIMIT ?",
    )
    .bind(game_id)
    .bind(max_entries as i64)
    .fetch_all(&mut *tx)
    .await?;

    tx.commit().await?;
    let projected_effects: Vec<TimedEffectView> = effect_rows
        .iter()
        .filter(|row| !effect_hidden(row, viewer))
        .map(|row| project_effect_view(row, &team_names, viewer))
        .collect();

    let mut entries: Vec<GameLogEntry> = Vec::with_capacity(max_entries);

    // 1. Box Hold ledger entries
    for h in &holds {
        let tname = team_names
            .get(&h.team_id)
            .cloned()
            .unwrap_or_else(|| format!("Team #{}", h.team_id));
        let verb = hold_start_verb(h.start_reason);
        let detail = match (h.ended_at, h.end_reason) {
            (Some(end), Some(reason)) => format!(
                "Held {} ({})",
                format_secs_short((end - h.started_at).max(0)),
                hold_end_verb(reason)
            ),
            _ => "Currently holding The Box".to_string(),
        };
        entries.push(GameLogEntry {
            key: format!("hold-{}", h.id),
            timestamp: h.started_at,
            category: GameLogCategory::Hold,
            badge: "Box".to_string(),
            title: format!("{tname} {verb}"),
            detail,
            tone: "amber".to_string(),
        });
    }

    // 2. Economy & points ledger entries
    for row in &ledger_rows {
        if row.currency == LedgerCurrency::Cash
            && !can_see_all_cash
            && viewer_team_id != Some(row.team_id)
        {
            continue;
        }
        let detail = match curse_entry(row, &live_curses, viewer) {
            CurseEntry::Shown => row.reason.clone(),
            CurseEntry::Anonymous => "Active Curse".to_string(),
            CurseEntry::Hidden => continue,
        };
        let tname = team_names
            .get(&row.team_id)
            .cloned()
            .unwrap_or_else(|| format!("Team #{}", row.team_id));
        let amount = match row.currency {
            LedgerCurrency::Cash => {
                if row.delta >= 0 {
                    format!("+${}", row.delta)
                } else {
                    format!("-${}", row.delta.abs())
                }
            }
            // A penalty waived by the no-time-debt cap.
            LedgerCurrency::TimeSecs if row.delta == 0 => "no change".to_string(),
            LedgerCurrency::TimeSecs => {
                if row.delta > 0 {
                    format!("+{}", format_secs_short(row.delta))
                } else {
                    format!("-{}", format_secs_short(row.delta.abs()))
                }
            }
        };
        let tone = match row.delta {
            0 => "muted",
            d if d > 0 => "emerald",
            _ => "rose",
        };
        entries.push(GameLogEntry {
            key: format!("ledger-{}", row.id),
            timestamp: row.created_at,
            category: GameLogCategory::Economy,
            badge: source_type_badge(row.source_type).to_string(),
            title: format!("{tname} {amount}"),
            detail,
            tone: tone.to_string(),
        });
    }

    // 3. Timed effects (start + end/reveal events)
    for eff in &projected_effects {
        let target_label = eff
            .target_team_name
            .clone()
            .unwrap_or_else(|| "All teams".to_string());
        let caster_suffix = match &eff.source_team_name {
            Some(src) if !eff.is_caster_redacted => format!(" · from {src}"),
            Some(_) => " · caster hidden".to_string(),
            None => String::new(),
        };
        let channel_suffix = eff
            .channel_key
            .as_ref()
            .map(|c| format!(" [{c}]"))
            .unwrap_or_default();

        entries.push(GameLogEntry {
            key: format!("eff-start-{}", eff.id),
            timestamp: eff.created_at,
            category: GameLogCategory::Effect,
            badge: kind_label(eff.kind).to_string(),
            title: format!("{} on {target_label}", eff.label),
            detail: format!(
                "{}{}{}",
                if eff.duration_secs == 0 {
                    "Until cleared".into()
                } else {
                    format_secs_short(eff.duration_secs)
                },
                channel_suffix,
                caster_suffix
            ),
            tone: if eff.kind == TimedEffectKind::Curse {
                "rose".to_string()
            } else {
                "cyan".to_string()
            },
        });

        if let Some(ended_at) = eff.ended_at {
            let status_verb = match eff.status {
                TimedEffectStatus::Expired => "expired",
                TimedEffectStatus::Violated => "violated",
                TimedEffectStatus::Cancelled => "cancelled",
                TimedEffectStatus::Active => "active",
            };
            let reveal_note = if eff.kind == TimedEffectKind::Curse {
                match &eff.source_team_name {
                    Some(src) => format!("Revealed: cast by {src}"),
                    None => "Curse ended".to_string(),
                }
            } else {
                format!("Ended ({status_verb})")
            };
            entries.push(GameLogEntry {
                key: format!("eff-end-{}", eff.id),
                timestamp: ended_at,
                category: GameLogCategory::Effect,
                badge: status_verb.to_string(),
                title: format!("{} {status_verb} ({target_label})", eff.label),
                detail: reveal_note,
                tone: match eff.status {
                    TimedEffectStatus::Violated => "rose".to_string(),
                    _ => "muted".to_string(),
                },
            });
        }
    }

    entries.sort_by(|a, b| {
        b.timestamp
            .cmp(&a.timestamp)
            .then_with(|| b.key.cmp(&a.key))
    });
    entries.truncate(max_entries);

    Ok(GameLogSnapshot {
        game_id: game.id,
        status: game.status,
        server_now: now,
        teams,
        active_effects,
        entries,
    })
}

/// Gamemaster helper to create a timed effect / curse / cooldown in a running or paused game.
#[server]
pub async fn admin_create_timed_effect(
    game_id: i64,
    kind: TimedEffectKind,
    label: String,
    instructions: Option<String>,
    consequence: Option<String>,
    channel_key: Option<String>,
    target_team_id: Option<i64>,
    source_team_id: Option<i64>,
    duration_secs: i64,
) -> Result<i64, ServerFnError> {
    require_admin().await?;
    if kind == TimedEffectKind::Immunity {
        return Err(ServerFnError::new(
            "Tag immunity comes from the game settings and starts on capture",
        ));
    }
    if kind == TimedEffectKind::Curse && target_team_id.is_none() {
        return Err(ServerFnError::new("Select a team for this curse"));
    }
    let clean_label = label.trim();
    if clean_label.is_empty() {
        return Err(ServerFnError::new("Enter an effect label"));
    }
    if duration_secs <= 0 || duration_secs > 86_400 {
        return Err(ServerFnError::new(
            "Duration must be between 1 and 86400 seconds",
        ));
    }

    let pool = db()?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;

    // Check game lifecycle status inside the write transaction (C2).
    let game_status: Option<GameStatus> =
        sqlx::query_scalar("SELECT status FROM game_sessions WHERE id = ? LIMIT 1")
            .bind(game_id)
            .fetch_optional(&mut *tx)
            .await?;
    let Some(game_status) = game_status else {
        return Err(ServerFnError::new("Game not found"));
    };
    if !matches!(game_status, GameStatus::Running | GameStatus::Paused) {
        return Err(ServerFnError::new(
            "Effects can only be started while a game is running or paused",
        ));
    }

    for tid in [target_team_id, source_team_id].into_iter().flatten() {
        let valid: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM teams WHERE id = ? AND game_id = ?)")
                .bind(tid)
                .bind(game_id)
                .fetch_one(&mut *tx)
                .await?;
        if !valid {
            return Err(ServerFnError::new(
                "Selected team does not belong to this game",
            ));
        }
    }

    let now = unix_now();
    let effect_type: String = clean_label
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    let clean_channel = channel_key
        .map(|c| c.trim().to_string())
        .filter(|c| !c.is_empty());
    let started_at = (game_status == GameStatus::Running).then_some(now);

    let id: i64 = sqlx::query_scalar(
        "INSERT INTO timed_effects
             (game_id, kind, effect_type, label, instructions, consequence, channel_key, target_team_id, source_team_id,
              duration_secs, remaining_secs, started_at, status, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'active', ?)
         RETURNING id",
    )
    .bind(game_id)
    .bind(kind)
    .bind(effect_type)
    .bind(clean_label)
    .bind(instructions.as_deref().map(str::trim).filter(|s| !s.is_empty()))
    .bind(consequence.as_deref().map(str::trim).filter(|s| !s.is_empty()))
    .bind(clean_channel)
    .bind(target_team_id)
    .bind(source_team_id)
    .bind(duration_secs)
    .bind(duration_secs)
    .bind(started_at)
    .bind(now)
    .fetch_one(&mut *tx)
    .await?;

    tx.commit().await?;

    effects_mgr()?.notify();
    let bus = events()?;
    bus.emit_game(game_id, ServerEvent::EffectsChanged { game_id });
    Ok(id)
}

/// Gamemaster helper to immediately expire, violate, or cancel an active timed effect.
#[server]
pub async fn admin_end_timed_effect(
    game_id: i64,
    effect_id: i64,
    status: TimedEffectStatus,
) -> Result<(), ServerFnError> {
    require_admin().await?;
    if status == TimedEffectStatus::Active {
        return Err(ServerFnError::new("End status cannot be active"));
    }

    let state = crate::api::app_state()?;
    let mut tx = state.pool.begin_with("BEGIN IMMEDIATE").await?;
    let now = unix_now();
    // Settle any already-due effects in this game first so a late manual cancel/violate
    // cannot overwrite a logical expiry deadline (R9).
    let mut changes = crate::server::effects::expire_due_game_effects_tx(&mut tx, game_id, now).await?;
    let ending = match status {
        TimedEffectStatus::Violated => crate::server::cards::Ending::Violated,
        TimedEffectStatus::Expired => crate::server::cards::Ending::Expired,
        _ => crate::server::cards::Ending::Cancelled,
    };
    let mut rng = <rand::rngs::StdRng as rand::SeedableRng>::from_os_rng();
    let ended = crate::server::cards::end(&mut tx, &mut rng, game_id, now, &[effect_id], ending).await?;
    let found = ended.effects;
    changes.absorb_ending(ended);
    if !found {
        return Err(ServerFnError::new("Active effect not found"));
    }
    tx.commit().await?;

    crate::server::cards::publish_game(&state, game_id, &changes);
    Ok(())
}

#[cfg(all(test, feature = "ssr"))]
mod tests {
    use super::*;

    const RED: i64 = 1;
    const BLUE: i64 = 2;
    const GREEN: i64 = 3;

    fn entry(team: i64, card: i64) -> TeamLedgerEntry {
        TeamLedgerEntry {
            id: 1,
            game_id: 1,
            team_id: team,
            currency: LedgerCurrency::TimeSecs,
            delta: -30,
            reason: "Fragile Box shock violation".into(),
            source_type: LedgerSourceType::Curse,
            source_id: Some(card),
            created_at: 0,
        }
    }

    #[test]
    fn a_curse_in_play_keeps_its_ledger_entries_anonymous() {
        // Red cursed Blue with card 7; it pays Red for each break.
        let live = [(7, Some(BLUE), Some(RED))];
        let player = |team| EffectViewer::Player { team_id: Some(team) };
        let (penalty, reward) = (entry(BLUE, 7), entry(RED, 7));

        for viewer in [EffectViewer::Admin, player(RED)] {
            assert_eq!(curse_entry(&penalty, &live, viewer), CurseEntry::Shown);
            assert_eq!(curse_entry(&reward, &live, viewer), CurseEntry::Shown);
        }
        // Blue knows the curse, not the caster.
        assert_eq!(curse_entry(&penalty, &live, player(BLUE)), CurseEntry::Shown);
        assert_eq!(curse_entry(&reward, &live, player(BLUE)), CurseEntry::Hidden);
        // Everyone else only learns Blue is cursed.
        for viewer in [player(GREEN), EffectViewer::Spectator] {
            assert_eq!(curse_entry(&penalty, &live, viewer), CurseEntry::Anonymous);
            assert_eq!(curse_entry(&reward, &live, viewer), CurseEntry::Hidden);
        }
        // Once it's over, everything shows.
        assert_eq!(curse_entry(&reward, &[], player(GREEN)), CurseEntry::Shown);
    }
}
