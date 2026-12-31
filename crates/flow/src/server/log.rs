//! What happened in a game: every change to a team's cash and points, every
//! timer, and what the rules add.
use std::collections::BTreeMap;

use sqlx::SqliteConnection;

use super::{ledger, view::Viewer, Result, Rules};
use crate::{
    duration::short,
    model::{Game, GameLog, LedgerCurrency, LogEntry, TimerStatus, TimerView, Tone, ECONOMY, EFFECT},
};

/// The log while it's being put together, for the rules to add to and take
/// from. See [`Rules::log`].
#[derive(Clone, Debug, Default)]
pub struct Log {
    /// How many entries the page asked for. There's no use for more of a kind.
    pub limit: i64,
    /// The rules' own.
    pub entries: Vec<LogEntry>,
    pub ledger: Vec<LoggedChange>,
    pub timers: Vec<LoggedTimer>,
    teams: BTreeMap<i64, String>,
}

/// A change to a team's cash or points.
#[derive(Clone, Debug, sqlx::FromRow)]
pub struct LoggedChange {
    pub id: i64,
    pub team_id: i64,
    pub currency: LedgerCurrency,
    pub delta: i64,
    pub reason: String,
    /// What did it, and which one of those, as in [`ledger::Entry`].
    pub source: String,
    pub source_id: Option<i64>,
    pub created_at: i64,
    /// What did it, for people.
    #[sqlx(skip)]
    pub badge: String,
}

/// A timer, and what the log says where it starts and ends.
#[derive(Clone, Debug)]
pub struct LoggedTimer {
    pub timer: TimerView,
    /// The colour of its start.
    pub tone: Tone,
    /// Said after how long it's for.
    pub start_note: Option<String>,
    pub end_note: String,
}

impl Log {
    pub fn team(&self, id: i64) -> String {
        self.teams.get(&id).cloned().unwrap_or_else(|| format!("Team #{id}"))
    }

    async fn load(conn: &mut SqliteConnection, game: i64, viewer: Viewer, limit: i64) -> Result<Self> {
        let teams: Vec<(i64, String)> = sqlx::query_as("SELECT id, team_name FROM teams WHERE game_id = ?")
            .bind(game)
            .fetch_all(&mut *conn)
            .await?;
        let (sees_all_cash, own_team) = match viewer {
            Viewer::Player { team_id } => (false, team_id),
            Viewer::Admin | Viewer::Spectator | Viewer::PublicCompleted => (true, None),
        };
        // Leave out cash that isn't for them before counting to the limit, or
        // it would push out what is.
        let mut ledger: Vec<LoggedChange> = sqlx::query_as(
            "SELECT id, team_id, currency, delta, reason, source_type AS source, source_id, created_at
             FROM team_ledger WHERE game_id = ? AND (? OR currency != 'cash' OR team_id = ?)
             ORDER BY created_at DESC, id DESC LIMIT ?",
        )
        .bind(game)
        .bind(sees_all_cash)
        .bind(own_team)
        .bind(limit)
        .fetch_all(&mut *conn)
        .await?;
        for change in &mut ledger {
            change.badge = match change.source.as_str() {
                ledger::STARTING_CASH => "Start".into(),
                ledger::ADMIN => "Gamemaster".into(),
                source => named(source),
            };
        }
        // Everything still going, however long ago it started.
        let timers: Vec<TimerView> = sqlx::query_as(
            "SELECT id, kind, effect_type, label, instructions, consequence, target_team_id,
                    (SELECT team_name FROM teams WHERE id = target_team_id) AS target_team_name,
                    source_team_id, duration_secs, remaining_secs, started_at, status, created_at, ended_at
             FROM timed_effects WHERE game_id = ?1 AND (status = 'active' OR id IN (
                 SELECT id FROM timed_effects WHERE game_id = ?1
                 ORDER BY coalesce(ended_at, created_at) DESC, id DESC LIMIT ?2))
             ORDER BY created_at DESC, id DESC",
        )
        .bind(game)
        .bind(limit)
        .fetch_all(conn)
        .await?;
        let mut log = Self { limit, ledger, teams: teams.into_iter().collect(), ..Self::default() };
        log.timers = timers.into_iter().map(|timer| log.timer(timer)).collect();
        Ok(log)
    }

    fn timer(&self, mut timer: TimerView) -> LoggedTimer {
        timer.badge = named(&timer.kind);
        timer.origin = timer.source_team_id.map(|team| format!("from {}", self.team(team)));
        LoggedTimer {
            tone: Tone::Cyan,
            start_note: timer.origin.clone(),
            end_note: format!("Ended ({})", timer.status.as_str()),
            timer,
        }
    }

    fn change(&self, change: LoggedChange, rules: &dyn Rules) -> LogEntry {
        let amount = change.delta.abs();
        let amount = match change.currency {
            LedgerCurrency::Cash => format!("${amount}"),
            LedgerCurrency::Score => rules.points(amount),
        };
        let amount = match (change.currency, change.delta) {
            // A penalty the team had no points for.
            (LedgerCurrency::Score, 0) => "no change".to_string(),
            (_, 0..) => format!("+{amount}"),
            (_, _) => format!("-{amount}"),
        };
        LogEntry {
            key: format!("ledger-{}", change.id),
            timestamp: change.created_at,
            category: ECONOMY.into(),
            team_id: Some(change.team_id),
            badge: change.badge,
            title: format!("{} {amount}", self.team(change.team_id)),
            detail: change.reason,
            tone: match change.delta {
                0 => Tone::Muted,
                1.. => Tone::Emerald,
                _ => Tone::Rose,
            },
        }
    }
}

/// `word` as a badge: "starting_cash" is "Starting cash".
fn named(word: &str) -> String {
    let word = word.replace('_', " ");
    let mut letters = word.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
}

/// Where a timer starts, and where it ended if it has.
fn starts_and_ends(LoggedTimer { timer, tone, start_note, end_note }: LoggedTimer) -> Vec<LogEntry> {
    let target = timer.target_team_name.as_deref().unwrap_or("All teams");
    let entry = |key: &str, timestamp, badge, title, detail, tone| LogEntry {
        key: format!("eff-{key}-{}", timer.id),
        timestamp,
        category: EFFECT.into(),
        team_id: timer.target_team_id,
        badge,
        title,
        detail,
        tone,
    };
    let length = match timer.duration_secs {
        0 => "Until cleared".to_string(),
        secs => short(secs),
    };
    let detail = [Some(length), start_note].into_iter().flatten().collect::<Vec<_>>().join(" · ");
    let title = format!("{} on {target}", timer.label);
    let start = entry("start", timer.created_at, timer.badge.clone(), title, detail, tone);
    let end = timer.ended_at.map(|at| {
        let ending = timer.status.as_str();
        let title = format!("{} {ending} ({target})", timer.label);
        let tone = if timer.status == TimerStatus::Violated { Tone::Rose } else { Tone::Muted };
        entry("end", at, ending.into(), title, end_note, tone)
    });
    [Some(start), end].into_iter().flatten().collect()
}

/// The newest `limit` things that happened in `game` by `now`, and the timers
/// going, as `viewer` may see them.
pub async fn game_log(
    rules: &dyn Rules,
    conn: &mut SqliteConnection,
    game: &Game,
    viewer: Viewer,
    limit: i64,
    now: i64,
) -> Result<GameLog> {
    let mut log = Log::load(conn, game.id, viewer, limit).await?;
    rules.log(conn, game, viewer, &mut log).await?;
    let going = log.timers.iter().map(|logged| &logged.timer).filter(|timer| timer.status == TimerStatus::Active);
    let active_effects = going.cloned().collect();
    let mut entries = std::mem::take(&mut log.entries);
    for change in std::mem::take(&mut log.ledger) {
        entries.push(log.change(change, rules));
    }
    entries.extend(std::mem::take(&mut log.timers).into_iter().flat_map(starts_and_ends));
    entries.sort_by(|a, b| (b.timestamp, &b.key).cmp(&(a.timestamp, &a.key)));
    entries.truncate(limit as usize);
    Ok(GameLog { game_id: game.id, status: game.status, server_now: now, active_effects, entries })
}
