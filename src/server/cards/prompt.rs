//! Cards that ask a team for proof against the clock: a curse or power-up
//! played on the team (*Scrying*), and a challenge *Not It* forced on it.
//! The proof goes through the same submissions as a challenge's. Its clock
//! waits until the team has been told, and doing it in time ends the
//! deadline instead of letting it run out. A card that shares its proof with
//! whoever played it then goes back to their hand with the proof on it.
use super::*;
use card_studio::schema::{EvidenceShareMode, VerifySpec};

use super::{effect, end::Ending};

/// What a card takes proof for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Proof {
    /// A challenge in the hand, done for its reward.
    Challenge,
    /// A card played on the team, done before its deadline.
    Prompt,
    /// A standing card in the hand, played by sending its proof.
    Play,
}

impl Held {
    /// Whether the card can take proof now: a held challenge, a held
    /// standing card, or a card in play on this team that's waiting for its
    /// proof.
    pub(super) async fn provable(&self, conn: &mut sqlx::SqliteConnection) -> Result<Proof> {
        if self.closed.is_none() && self.location == "held" && self.card.kind == CardKind::Challenge {
            return Ok(Proof::Challenge);
        }
        if self.closed.is_none() && self.location == "held" && self.card.proof_to_play() {
            return Ok(Proof::Play);
        }
        if self.closed.is_none() && self.location == "active" && self.card.asks_target_for_proof() {
            let waiting: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM timed_effects WHERE card_instance_id = ?
                 AND target_team_id = ? AND effect_type = ? AND status = 'active')",
            )
            .bind(self.id)
            .bind(self.team)
            .bind(effect::DEADLINE)
            .fetch_one(conn)
            .await?;
            if waiting {
                return Ok(Proof::Prompt);
            }
        }
        Err(ServerFnError::new("This card isn't waiting for proof"))
    }
}

impl Turn<'_, '_> {
    /// The team did what `held` asked in time: end its deadlines, and show
    /// each step's approved proof to whoever that step shares it with.
    /// `verify` is the step just finished, with the `submission` that did it
    /// if it isn't a step's approval (a whole card approved at once).
    pub(super) async fn fulfil(
        &mut self,
        held: &Held,
        verify: Option<&VerifySpec>,
        submission: Option<i64>,
    ) -> Result<()> {
        let deadlines: Vec<(i64, Option<i64>, String)> = sqlx::query_as(
            "SELECT id, source_team_id, params_json FROM timed_effects
             WHERE game_id = ? AND card_instance_id = ? AND status = 'active' AND effect_type IN (?, ?)",
        )
        .bind(self.game)
        .bind(held.id)
        .bind(effect::DEADLINE)
        .bind(effect::ASSIGNED)
        .fetch_all(&mut **self.tx)
        .await?;
        if deadlines.is_empty() {
            return Ok(());
        }
        let ids: Vec<i64> = deadlines.iter().map(|(id, ..)| *id).collect();
        self.end(&ids, Ending::Fulfilled).await?;

        // Who played it, and the card in their hand that it was.
        let mut casters = BTreeMap::new();
        for (_, caster, json) in &deadlines {
            if let Some(caster) = caster {
                casters.insert(*caster, effect::params::<effect::Deadline>(json)?.played);
            }
        }
        let approved: Vec<(String, Option<i64>)> = sqlx::query_as(
            "SELECT checkpoint_id, submission_id FROM checkpoint_approvals WHERE instance_id = ?
             ORDER BY approved_at, rowid",
        )
        .bind(held.id)
        .fetch_all(&mut **self.tx)
        .await?;
        let mut proofs: Vec<(Option<&VerifySpec>, Option<i64>, Option<&str>)> = approved
            .iter()
            .filter_map(|(step, submission)| {
                let label = (held.card.checkpoints.len() > 1)
                    .then(|| held.card.checkpoints.iter().find(|c| &c.id == step))
                    .flatten()
                    .map(|c| c.label.as_str());
                submission.map(|s| (held.card.verify_step(step), Some(s), label))
            })
            .collect();
        // Done without proof, it's still news to whoever would have seen it.
        if proofs.is_empty() || submission.is_some_and(|s| !proofs.iter().any(|p| p.1 == Some(s))) {
            proofs.push((verify, submission, None));
        }
        let name: String = sqlx::query_scalar("SELECT team_name FROM teams WHERE id = ?")
            .bind(self.team)
            .fetch_one(&mut **self.tx)
            .await?;
        for (verify, submission, step) in proofs {
            let share = verify.map(|v| v.share_evidence_with).unwrap_or_default();
            // Only proof meant for its caster brings the card back.
            let returns = share == EvidenceShareMode::Caster && submission.is_some();
            let mut shown: BTreeSet<i64> = match share {
                EvidenceShareMode::None => BTreeSet::new(),
                EvidenceShareMode::Caster => casters.keys().copied().collect(),
                EvidenceShareMode::AllHunters => sqlx::query_scalar(
                    "SELECT t.id FROM teams t JOIN game_sessions g ON g.id = t.game_id
                     WHERE t.game_id = ? AND t.id IS NOT g.hunted_team_id",
                )
                .bind(self.game)
                .fetch_all(&mut **self.tx)
                .await?
                .into_iter()
                .collect(),
            };
            shown.remove(&self.team);
            let summary = match step {
                Some(step) => format!("{name} did {} · {step} in time.", held.card.title),
                None => format!("{name} did {} in time.", held.card.title),
            };
            for team in shown {
                let played = casters.get(&team).copied().flatten().filter(|_| returns);
                sqlx::query(
                    "INSERT INTO team_intel_reports(game_id, team_id, card_instance_id, submission_id, kind, title, summary,
                        created_at, hand_instance_id)
                     VALUES (?, ?, ?, ?, 'shared_evidence', ?, ?, ?, ?)",
                )
                .bind(self.game)
                .bind(team)
                .bind(held.id)
                .bind(submission)
                .bind(&held.card.title)
                .bind(&summary)
                .bind(self.now)
                .bind(played)
                .execute(&mut **self.tx)
                .await?;
                self.changes.intel.insert(team);
                if played.is_some() {
                    self.changes.teams.insert(team);
                }
            }
        }
        Ok(())
    }
}

/// How long a deadline waits for a clip that began sending in time.
pub(crate) const UPLOAD_GRACE_SECS: i64 = 10 * 60;
/// How long a deadline waits for the team to appeal when proof it sent in
/// time is turned down automatically.
pub(crate) const APPEAL_SECS: i64 = 2 * 60;

/// Proof for `instance` sent at `sent_at` holds each deadline it's in time
/// for until `until`, so the deadline can't run out while the proof is still
/// arriving or can still be appealed.
pub(crate) async fn hold(conn: &mut sqlx::SqliteConnection, instance: i64, sent_at: i64, until: i64) -> Result<()> {
    sqlx::query(
        "UPDATE timed_effects SET hold_until = max(coalesce(hold_until, 0), ?)
         WHERE card_instance_id = ? AND status = 'active' AND effect_type IN (?, ?)
         AND (started_at IS NULL OR ? <= started_at + remaining_secs)",
    )
    .bind(until)
    .bind(instance)
    .bind(effect::DEADLINE)
    .bind(effect::ASSIGNED)
    .bind(sent_at)
    .execute(conn)
    .await?;
    Ok(())
}

/// Refuse a new attempt at `instance`'s proof once its deadline has passed.
/// An attempt already sent in time can still be finished or appealed.
pub(crate) async fn require_in_time(conn: &mut sqlx::SqliteConnection, instance: i64, at: i64) -> Result<()> {
    let late: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM timed_effects WHERE card_instance_id = ? AND status = 'active'
         AND effect_type IN (?, ?) AND started_at IS NOT NULL AND ? > started_at + remaining_secs)",
    )
    .bind(instance)
    .bind(effect::DEADLINE)
    .bind(effect::ASSIGNED)
    .bind(at)
    .fetch_one(conn)
    .await?;
    match late {
        true => Err(ServerFnError::new("Time's up: this card's deadline has passed")),
        false => Ok(()),
    }
}

/// Refuse an appeal once `instance`'s deadline has run out at `at`, its
/// appeal window included, even if the sweep hasn't ended it yet.
pub(crate) async fn require_appeal_in_time(conn: &mut sqlx::SqliteConnection, instance: i64, at: i64) -> Result<()> {
    let late: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM timed_effects WHERE card_instance_id = ? AND status = 'active'
         AND effect_type IN (?, ?) AND started_at IS NOT NULL
         AND ? >= max(started_at + remaining_secs, coalesce(hold_until, 0)))",
    )
    .bind(instance)
    .bind(effect::DEADLINE)
    .bind(effect::ASSIGNED)
    .bind(at)
    .fetch_one(conn)
    .await?;
    match late {
        true => Err(ServerFnError::new("Time's up: it's too late to appeal")),
        false => Ok(()),
    }
}

/// How a team was told about a deadline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Notice {
    /// A text or call about deadline `effect` got through.
    Delivered { effect: i64 },
    /// A player on `team` has card `instance` on screen.
    OnScreen { team: i64, instance: i64 },
}

/// Start the clock of every deadline the notice covers that was waiting for
/// one. A paused game's clock starts when it resumes.
pub(crate) async fn notice_tx(tx: &mut Tx<'_>, game: i64, notice: Notice, now: i64) -> Result<Changes> {
    macro_rules! start_clock {
        ($which:literal) => {
            concat!(
                "UPDATE timed_effects SET awaiting_notice = 0,
                    started_at = CASE WHEN EXISTS(SELECT 1 FROM game_sessions g WHERE g.id = timed_effects.game_id
                        AND g.is_active = 1 AND g.status = 'running') THEN ? END
                 WHERE game_id = ? AND status = 'active' AND awaiting_notice = 1 AND ",
                $which,
                " RETURNING target_team_id"
            )
        };
    }
    let started: Vec<Option<i64>> = match notice {
        Notice::Delivered { effect } => sqlx::query_scalar(start_clock!("id = ?"))
            .bind(now)
            .bind(game)
            .bind(effect)
            .fetch_all(&mut **tx)
            .await?,
        Notice::OnScreen { team, instance } => {
            sqlx::query_scalar(start_clock!("card_instance_id = ? AND target_team_id = ?"))
                .bind(now)
                .bind(game)
                .bind(instance)
                .bind(team)
                .fetch_all(&mut **tx)
                .await?
        }
    };
    let mut changes = Changes::default();
    if !started.is_empty() {
        bump(tx, game).await?;
        changes.effects = true;
        changes.teams.extend(started.into_iter().flatten());
    }
    Ok(changes)
}

/// [`notice_tx`] in its own transaction, told to every viewer.
pub(crate) async fn notice(state: &AppState, game: i64, notice: Notice) -> Result<()> {
    let mut tx = state.pool.begin_with("BEGIN IMMEDIATE").await?;
    let changes = notice_tx(&mut tx, game, notice, unix_now()).await?;
    tx.commit().await?;
    publish_game(state, game, &changes);
    Ok(())
}
