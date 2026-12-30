//! What the cards ask teams to prove. The Decision worker, the GPS and honor
//! checks and the Gamemaster's review queue all decide proof through here, so
//! an approval pays out and clears locks exactly as **Mark complete** does.
use super::{
    evidence::open_checkpoint,
    prompt::{on_the_clock, require_appeal_in_time, require_in_time},
    standing::require_playable,
    *,
};
use async_trait::async_trait;
use flow::{
    gps::Position,
    server::{
        rules::{After, Tx as SavedTx},
        Flow,
    },
};
use proof::{
    server::{Ask, Asker, Decision, Outcome, To, Verdict},
    Spec,
};
use sqlx::SqliteConnection;
use std::sync::Arc;

type Publish = dyn Fn(&Flow, i64, i64, Changes) + Send + Sync;

/// Asks for proof of what cards want done. A [`Subject`](proof::model::Subject)
/// is a card a team has and a step of it, as `api::submissions::card_step` says.
#[derive(Clone)]
pub(crate) struct CardAsker {
    rules: Arc<dyn CardRules>,
    /// Told what a team's proof changed, once that's saved.
    publish: Arc<Publish>,
}

impl CardAsker {
    pub fn new(rules: Arc<dyn CardRules>) -> Self {
        let told = rules.clone();
        Self::telling(rules, move |flow, game, team, changes| publish(flow, &*told, game, team, &changes))
    }

    /// One that says what proof changed to `publish` instead of to pages.
    fn telling(rules: Arc<dyn CardRules>, publish: impl Fn(&Flow, i64, i64, Changes) + Send + Sync + 'static) -> Self {
        Self { rules, publish: Arc::new(publish) }
    }

    fn after(&self, ask: &Ask, changes: Changes) -> After {
        let (publish, game, team) = (self.publish.clone(), ask.game, ask.team);
        Box::new(move |flow| publish(flow, game, team, changes))
    }
}

#[async_trait]
impl Asker for CardAsker {
    async fn open(&self, conn: &mut SqliteConnection, ask: &Ask, to: To) -> Result<Spec> {
        let (game, team, instance) = (ask.game, ask.team, ask.subject.id);
        let spec = open_checkpoint(conn, game, team, instance, &ask.subject.step).await?;
        match to {
            To::Send(now) => {
                require_in_time(conn, instance, now).await?;
                require_playable(&*self.rules, conn, game, team, instance, now).await?;
            }
            To::Land => {}
            To::Appeal { submission, now } => require_appeal_in_time(conn, submission, now).await?,
        }
        Ok(spec)
    }

    async fn asked(&self, conn: &mut SqliteConnection, ask: &Ask, sent_at: i64) -> Result<Spec> {
        let held = Held::load(conn, ask.game, ask.team, ask.subject.id).await?;
        let vars = vars_at(conn, &held, ask.game, sent_at).await?;
        held.card
            .asks(&ask.subject.step, &vars)
            .ok_or_else(|| ServerFnError::new("The card has no such checkpoint"))
    }

    async fn waiting(&self, tx: &mut SavedTx, ask: &Ask) -> Result<After> {
        bump(tx, ask.game).await?;
        Ok(self.after(ask, Changes { changed: true, ..Changes::default() }))
    }

    async fn decided(&self, tx: &mut SavedTx, ask: &Ask, decision: Decision) -> Result<Outcome> {
        let (note, changes) = decided_tx(&*self.rules, tx, &mut StdRng::from_os_rng(), ask, decision).await?;
        Ok(Outcome { note, after: self.after(ask, changes) })
    }

    async fn locate(&self, flow: &Flow, name: &str) -> Option<(Position, i64)> {
        if name != held_thing() {
            return None;
        }
        self.rules.thing_at(flow).await
    }

    /// Proof a card shared with another team, or that's theirs to look back on.
    async fn shown_to(&self, conn: &mut SqliteConnection, submission: i64, team: i64) -> Result<bool> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM team_intel_reports r JOIN submissions s ON s.id = r.submission_id
             WHERE s.id = ? AND r.game_id = s.game_id AND r.team_id = ?)",
        )
        .bind(submission)
        .bind(team)
        .fetch_one(conn)
        .await?)
    }
}

/// Pay out approved proof, or let a deadline that waited for rejected proof
/// run out. Returns what the team is told about an approval, if anything.
async fn decided_tx(
    rules: &dyn CardRules,
    tx: &mut Tx<'_>,
    rng: &mut StdRng,
    ask: &Ask,
    decision: Decision,
) -> Result<(Option<String>, Changes)> {
    let (game, team, instance) = (ask.game, ask.team, ask.subject.id);
    let Verdict::Approved { option } = decision.verdict else {
        let effects = on_the_clock(tx, instance).await?;
        bump(tx, game).await?;
        return Ok((None, Changes { changed: true, effects, ..Changes::default() }));
    };
    let session = Session::load(rules, tx, game).await?;
    let settings = settings::load(tx, game).await?;
    let role = session.role_of(team);
    let mut turn = Turn::new(rules, tx, rng, game, team, decision.now);
    let held = turn.held(instance).await?;
    let mut note = None;
    if held.card.proof_to_play() {
        // A standing card's proof is a play: it stays in the hand, and the
        // attempt shows how the play went.
        note = Some(turn.play_proved(&held, decision.sent_at).await?);
    } else {
        let (step, step_option, completion_option) = match held.card.checkpoints.is_empty() {
            true => (None, None, option.as_deref()),
            false => (Some(ask.subject.step.as_str()), option.as_deref(), None),
        };
        let approver = Approver { by: decision.by, submission: Some(decision.submission) };
        turn.approve(instance, step, step_option, completion_option, approver, &settings, role).await?;
    }
    let mut changes = turn.finish().await?;
    changes.changed = true;
    bump(tx, game).await?;
    Ok((note, changes))
}

/// `held`'s variables for proof sent at `sent_at`: its own, and
/// `{{current_time}}`, which is when the team sent it on the game's clock.
pub(super) async fn vars_at(
    conn: &mut SqliteConnection,
    held: &Held,
    game: i64,
    sent_at: i64,
) -> Result<BTreeMap<String, String>> {
    let zone: Option<String> = sqlx::query_scalar("SELECT time_zone FROM game_sessions WHERE id = ?")
        .bind(game)
        .fetch_one(conn)
        .await?;
    let mut vars = held.vars.clone();
    vars.insert("current_time".into(), clock_time(sent_at, zone.as_deref().unwrap_or_default()));
    Ok(vars)
}

fn clock_time(at: i64, time_zone: &str) -> String {
    let zone = jiff::tz::db()
        .get(time_zone)
        .unwrap_or(jiff::tz::TimeZone::UTC);
    jiff::Timestamp::from_second(at)
        .map(|t| t.to_zoned(zone).strftime("%H:%M").to_string())
        .unwrap_or_default()
}

/// Proof for cards in a test, which keeps what each piece changed instead of
/// telling pages.
#[cfg(test)]
pub(crate) struct TestProof {
    pub proof: proof::server::Proof,
    changes: Arc<std::sync::Mutex<Vec<Changes>>>,
}

#[cfg(test)]
impl TestProof {
    pub fn new(rules: impl CardRules, pool: &SqlitePool, config: proof::server::Config) -> Self {
        use flow::server::{EventBus, Rules};

        struct Plain;
        impl Rules for Plain {}

        let changes = Arc::<std::sync::Mutex<Vec<Changes>>>::default();
        let keep = changes.clone();
        let asker = CardAsker::telling(Arc::new(rules), move |_, _, _, changed| keep.lock().unwrap().push(changed));
        let flow = Flow::new(pool.clone(), EventBus::new(), Default::default(), Plain);
        let proof = proof::server::Proof::new(flow, config, Default::default())
            .asked_by(crate::api::submissions::CARD, asker);
        Self { proof, changes }
    }

    /// Settle `submission` and save it: what that changed.
    pub async fn settle(
        &self,
        submission: i64,
        by: &'static str,
        settle: proof::server::Settle,
        now: i64,
    ) -> Changes {
        let mut tx = self.proof.flow.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
        let settled = proof::server::settle::settle_tx(&self.proof, &mut tx, submission, by, settle, now)
            .await
            .unwrap()
            .unwrap();
        tx.commit().await.unwrap();
        self.changed(settled)
    }

    /// What `settled` changed, the review queue included.
    pub fn changed(&self, settled: proof::server::Settled) -> Changes {
        (settled.after)(&self.proof.flow);
        let mut changes = self.changes.lock().unwrap().pop().unwrap();
        changes.queue |= settled.queue;
        changes
    }
}
