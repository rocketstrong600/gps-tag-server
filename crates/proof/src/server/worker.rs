//! The Decision worker. It takes pending submissions in order, rules on each
//! one (the Decision Model for what it reviews, the GPS rule for `auto_gps`,
//! straight approval for honor checks), stores what the model answered, and
//! settles the submission.
//!
//! The worker runs inside the server. A claim leases a submission by pushing
//! its `next_attempt_at` forward, so nothing is decided twice. After a restart
//! every pending submission is due again at once. Transient API failures are
//! retried with backoff, then sent to the Gamemaster. Everything the worker
//! can't settle with confidence goes to the Gamemaster's queue.
use std::{collections::BTreeMap, future::Future, path::Path, sync::Arc, time::Duration};

use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use flow::{
    gps::Position,
    server::{unix_now, Result},
};
use leptos::prelude::ServerFnError;
use sqlx::SqlitePool;
use tokio::{sync::Notify, task::JoinSet};

use super::{
    gemini::{Api, Failure},
    settle::{settle_tx, NOT_RUNNING},
    Ask, Config, Proof, Settle, Settled,
};
use crate::{
    capture::{decision_mime, MediaKind},
    decision::{
        evaluate, input, notes, questions, rejection_reason, text_input, CheckOutcome, DecisionAnswer,
        DecisionRequest, Evaluation, MediaSource, Verdict, CHOICE_QUESTION_KEY,
    },
    gps::judge,
    model::Subject,
    spec::{CaptureMode, Near, Place, ReviewerMode, Spec},
};

/// Submissions decided at once. Each holds its evidence in memory.
const MAX_IN_FLIGHT: usize = 3;
/// How long a claimed submission is held before another claim may take it.
/// Covers a Files API upload, its processing and the decision.
const LEASE_SECS: i64 = 300;
/// Attempts before a failing call goes to the Gamemaster instead.
const MAX_ATTEMPTS: i64 = 4;
/// The wait before loading a submission that wouldn't load again.
const RELOAD_SECS: i64 = 15;
/// The longest the worker sleeps, as a backstop for missed wake-ups.
const IDLE_POLL: Duration = Duration::from_secs(60);
/// One HTTP request to the Gemini API, including an upload.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(180);
/// The whole ruling, counted from the claim, so it ends inside its lease with
/// time left to store the result.
const RULING_TIMEOUT: Duration = Duration::from_secs(LEASE_SECS as u64 - 60);
/// Largest request body sent inline. The API's guides allow 20 MB inline.
const INLINE_LIMIT_BYTES: usize = 20_000_000;
/// Room in an inline request for the questions and context around the media.
const INLINE_SLACK_BYTES: usize = 256_000;
/// Where a moving place was must be known this close in time to the team's fix.
const PLACE_MAX_GAP_SECS: i64 = 120;

/// Handle for waking the worker. Cheap to clone.
#[derive(Clone, Debug, Default)]
pub struct Worker {
    wake: Arc<Notify>,
}

impl Worker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Wake the worker: a submission arrived, or a game resumed.
    pub fn notify(&self) {
        self.wake.notify_one();
    }

    /// Start the worker. [`Proof::start`] calls this once.
    pub(crate) fn start(&self, proof: Proof) {
        let wake = self.wake.clone();
        tokio::spawn(async move {
            let client = match reqwest::Client::builder().timeout(REQUEST_TIMEOUT).build() {
                Ok(client) => client,
                Err(e) => return eprintln!("Decision worker couldn't start: {e}"),
            };
            if let Err(e) = recover(&proof.flow.pool, unix_now()).await {
                eprintln!("Decision worker recovery failed: {e}");
            }
            let mut running = JoinSet::new();
            loop {
                let free = MAX_IN_FLIGHT.saturating_sub(running.len());
                if free > 0 {
                    match claim_due(&proof.flow.pool, unix_now(), free).await {
                        Ok(ids) => {
                            let deadline = tokio::time::Instant::now() + RULING_TIMEOUT;
                            for id in ids {
                                running.spawn(decide(proof.clone(), client.clone(), id, deadline));
                            }
                        }
                        Err(e) => eprintln!("Decision worker claim failed: {e}"),
                    }
                }
                let wait = match next_due(&proof.flow.pool).await {
                    Ok(Some(at)) => Duration::from_secs((at - unix_now()).clamp(1, 60) as u64),
                    Ok(None) => IDLE_POLL,
                    Err(e) => {
                        eprintln!("Decision worker schedule failed: {e}");
                        Duration::from_secs(5)
                    }
                };
                tokio::select! {
                    _ = wake.notified() => {}
                    _ = tokio::time::sleep(wait) => {}
                    Some(_) = running.join_next(), if !running.is_empty() => {}
                }
            }
        });
    }
}

/// Nothing was in flight before the server started, so every pending
/// submission is due now, leased or backing off.
pub async fn recover(pool: &SqlitePool, now: i64) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE submissions SET next_attempt_at = ?
         WHERE status = 'pending' AND (next_attempt_at IS NULL OR next_attempt_at > ?)",
    )
    .bind(now)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(())
}

/// Lease up to `limit` due submissions from running games.
pub async fn claim_due(pool: &SqlitePool, now: i64, limit: usize) -> sqlx::Result<Vec<i64>> {
    sqlx::query_scalar(
        "UPDATE submissions SET attempts = attempts + 1, next_attempt_at = ?
         WHERE id IN (
            SELECT s.id FROM submissions s JOIN game_sessions g ON g.id = s.game_id
            WHERE s.status = 'pending' AND s.next_attempt_at <= ?
            AND g.is_active = 1 AND g.status = 'running'
            ORDER BY s.next_attempt_at, s.id LIMIT ?)
         RETURNING id",
    )
    .bind(now + LEASE_SECS)
    .bind(now)
    .bind(limit as i64)
    .fetch_all(pool)
    .await
}

async fn next_due(pool: &SqlitePool) -> sqlx::Result<Option<i64>> {
    sqlx::query_scalar(
        "SELECT MIN(s.next_attempt_at) FROM submissions s JOIN game_sessions g ON g.id = s.game_id
         WHERE s.status = 'pending' AND g.is_active = 1 AND g.status = 'running'",
    )
    .fetch_one(pool)
    .await
}

async fn decide(
    proof: Proof,
    client: reqwest::Client,
    id: i64,
    deadline: tokio::time::Instant,
) {
    let loaded = tokio::time::timeout_at(deadline, Job::load(&proof, id))
        .await
        .unwrap_or_else(|_| Err(ServerFnError::new("Loading it took too long")));
    let job = match loaded {
        Ok(Some(job)) => job,
        Ok(None) => return,
        Err(e) => {
            eprintln!("Decision worker couldn't load submission {id}: {e}");
            match unreadable(&proof, id, &message(&e), unix_now()).await {
                Ok(Some(settled)) => proof.publish(settled),
                Ok(None) => {}
                Err(e) => eprintln!("Decision worker couldn't hand submission {id} over: {e}"),
            }
            return;
        }
    };
    let ruling = tokio::time::timeout_at(
        deadline,
        rule(&client, &proof.config, &job, locate(&proof, &job)),
    )
    .await
    .unwrap_or_else(|_| {
        failed(
            &job,
            Failure::Transient("The Decision Model took too long".into()),
        )
    });
    match apply(&proof, &job, ruling, unix_now()).await {
        Ok(Some(settled)) => proof.publish(settled),
        Ok(None) => {}
        Err(e) => eprintln!("Decision worker couldn't settle submission {id}: {e}"),
    }
}

/// Where the moving place this job must be near is, if it has one.
async fn locate(proof: &Proof, job: &Job) -> Option<(Position, i64)> {
    let Some(Near { place: Place::Moving(name), .. }) = &job.spec.near else { return None };
    proof.asker(&job.ask).ok()?.locate(&proof.flow, name).await
}

/// A submission that wouldn't load is tried again soon, like a failed call,
/// then goes to the Gamemaster.
pub async fn unreadable(
    proof: &Proof,
    id: i64,
    error: &str,
    now: i64,
) -> Result<Option<Settled>> {
    let retried = sqlx::query(
        "UPDATE submissions SET next_attempt_at = ?, last_error = ?
         WHERE id = ? AND status = 'pending' AND attempts < ?",
    )
    .bind(now + RELOAD_SECS)
    .bind(error)
    .bind(id)
    .bind(MAX_ATTEMPTS)
    .execute(&proof.flow.pool)
    .await?
    .rows_affected();
    if retried > 0 {
        return Ok(None);
    }
    let note = Settle::Review {
        note: Some(format!("The game couldn't read this one: {error}")),
    };
    settle_with(proof, id, "ai", note, None, now).await
}

/// A pending submission with everything needed to rule on it.
#[derive(Clone, Debug)]
pub struct Job {
    pub id: i64,
    pub attempts: i64,
    pub ask: Ask,
    pub spec: Spec,
    pub media: Option<(String, String)>,
    pub duration_ms: Option<i64>,
    pub text: Option<String>,
    pub fix: Option<(Position, i64)>,
    /// Text sent with the evidence: the task, the team's label, the context.
    pub notes: Vec<String>,
}

#[derive(sqlx::FromRow)]
struct JobRow {
    game_id: i64,
    team_id: i64,
    asked_by: String,
    subject_id: i64,
    step_id: String,
    attempts: i64,
    created_at: i64,
    media_path: Option<String>,
    mime_type: Option<String>,
    duration_ms: Option<i64>,
    text_answer: Option<String>,
    label: Option<String>,
    lat: Option<f64>,
    lon: Option<f64>,
    accuracy_m: Option<f64>,
    located_at: Option<i64>,
}

impl Job {
    pub async fn load(proof: &Proof, id: i64) -> Result<Option<Self>> {
        let mut conn = proof.flow.pool.acquire().await?;
        let row: Option<JobRow> = sqlx::query_as(
            "SELECT game_id, team_id, asked_by, subject_id, step_id, attempts, created_at,
                media_path, mime_type, duration_ms, text_answer, label, lat, lon, accuracy_m,
                located_at
             FROM submissions WHERE id = ? AND status = 'pending'",
        )
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        let ask = Ask {
            game: row.game_id,
            team: row.team_id,
            subject: Subject { asked_by: row.asked_by, id: row.subject_id, step: row.step_id },
        };
        let spec = proof.asker(&ask)?.asked(&mut conn, &ask, row.created_at).await?;
        let fix = match (row.lat, row.lon, row.located_at) {
            (Some(lat), Some(lon), Some(at)) => Some((
                Position {
                    lat,
                    lon,
                    accuracy_m: row.accuracy_m.unwrap_or(0.0),
                },
                at,
            )),
            _ => None,
        };
        Ok(Some(Self {
            id,
            attempts: row.attempts,
            ask,
            notes: notes(&spec, row.label.as_deref()),
            spec,
            media: row.media_path.zip(row.mime_type),
            duration_ms: row.duration_ms,
            text: row.text_answer,
            fix,
        }))
    }
}

/// What the worker decided to do with a submission.
#[derive(Clone, Debug, PartialEq)]
pub enum Ruling {
    Settle {
        by: &'static str,
        settle: Settle,
        record: Option<Record>,
    },
    /// A failure worth another try.
    Retry { error: String },
}

impl Ruling {
    fn review(note: impl Into<String>, record: Option<Record>) -> Self {
        Self::Settle {
            by: "ai",
            settle: Settle::Review {
                note: Some(note.into()),
            },
            record,
        }
    }
}

/// What the model said, for `decision_answers` and the submission.
#[derive(Clone, Debug, PartialEq)]
pub struct Record {
    pub model: String,
    pub input_tokens: Option<u64>,
    pub answers: Vec<AnswerRow>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AnswerRow {
    pub key: String,
    pub kind: &'static str,
    pub p_yes: Option<f32>,
    pub pass_confidence: Option<f32>,
    pub fail_confidence: Option<f32>,
    pub choice: Option<String>,
    pub probabilities_json: Option<String>,
    pub min_confidence: Option<f32>,
    pub confidence: f32,
    pub outcome: &'static str,
}

/// Rule on a job. `locate` finds the moving place it must be near, and is only
/// waited for when there is one.
pub async fn rule(
    client: &reqwest::Client,
    config: &Config,
    job: &Job,
    locate: impl Future<Output = Option<(Position, i64)>>,
) -> Ruling {
    let spec = &job.spec;
    match spec.reviewer {
        ReviewerMode::Honor => Ruling::Settle {
            by: "honor",
            settle: Settle::Approve { option: None },
            record: None,
        },
        ReviewerMode::AutoGps => rule_gps(spec, job.fix, locate).await,
        ReviewerMode::GmOnly => Ruling::review("Reviewed by the Gamemaster", None),
        ReviewerMode::AiWithGmFallback => {
            let ruling = ask(client, config, job, spec).await;
            far_from_place(spec, job.fix, locate, ruling).await
        }
    }
}

/// A photo the model approves goes to the Gamemaster instead when the player
/// had to be near something that moves and the location sent with it clearly
/// puts them elsewhere: the photo may be old, or of something else. The two
/// fixes must be close enough in time to trust, as for `auto_gps`; otherwise
/// the model's word stands.
async fn far_from_place(
    spec: &Spec,
    fix: Option<(Position, i64)>,
    locate: impl Future<Output = Option<(Position, i64)>>,
    ruling: Ruling,
) -> Ruling {
    let Some(Near { place: Place::Moving(name), radius_m }) = &spec.near else {
        return ruling;
    };
    let Ruling::Settle {
        settle: Settle::Approve { .. },
        record,
        ..
    } = &ruling
    else {
        return ruling;
    };
    let (Some((here, located_at)), Some((target, at))) = (fix, locate.await) else {
        return ruling;
    };
    if (at - located_at).abs() > PLACE_MAX_GAP_SECS || judge(here, target, *radius_m).outcome != CheckOutcome::Fail {
        return ruling;
    }
    Ruling::review(
        format!(
            "The model approved it, but the player's location was more than {} m from {name}",
            radius_m.round() as i64
        ),
        record.clone(),
    )
}

async fn rule_gps(
    spec: &Spec,
    fix: Option<(Position, i64)>,
    locate: impl Future<Output = Option<(Position, i64)>>,
) -> Ruling {
    let Some((fix, located_at)) = fix else {
        return Ruling::review("No location was sent", None);
    };
    // Sometimes only a location is wanted: any fresh fix passes.
    let Some(Near { place, radius_m: radius }) = &spec.near else {
        return Ruling::Settle {
            by: "gps",
            settle: Settle::Approve { option: None },
            record: None,
        };
    };
    let (target, moving) = match place {
        Place::At(target) => (*target, None),
        Place::Unrecorded => {
            return Ruling::review(format!("No target location was recorded on this {}", spec.noun), None)
        }
        Place::Moving(name) => match locate.await {
            Some((target, at)) if (at - located_at).abs() <= PLACE_MAX_GAP_SECS => (target, Some(name)),
            _ => return Ruling::review(format!("{name}'s location at that time isn't known"), None),
        },
    };
    let radius = *radius;
    let reading = judge(fix, target, radius);
    let metres = |m: f64| m.round() as i64;
    match reading.outcome {
        CheckOutcome::Pass => Ruling::Settle {
            by: "gps",
            settle: Settle::Approve { option: None },
            record: None,
        },
        // Never tell a team how far they are from something that moves.
        CheckOutcome::Fail => Ruling::Settle {
            by: "gps",
            settle: Settle::Reject {
                option: None,
                reason: match moving {
                    Some(name) => format!("You weren't within {} m of {name}.", metres(radius)),
                    None => format!(
                        "You were about {} m from the spot. Get within {} m and send again.",
                        metres(reading.distance_m),
                        metres(radius)
                    ),
                },
            },
            record: None,
        },
        CheckOutcome::Unsure => Ruling::review(
            format!(
                "GPS couldn't tell: {} m from the target, ±{} m",
                metres(reading.distance_m),
                metres(fix.accuracy_m + target.accuracy_m)
            ),
            None,
        ),
    }
}

/// Ask the Decision Model, and judge its answers.
async fn ask(
    client: &reqwest::Client,
    config: &Config,
    job: &Job,
    spec: &Spec,
) -> Ruling {
    let questions = questions(spec);
    let model = config.decision_model.clone();
    // A spec with nothing to ask (no checks, no choice, no live-capture
    // check) passes on the evidence alone.
    if questions.is_empty() {
        return verdict(spec, evaluate(spec, &BTreeMap::new()), None);
    }
    let judged = |answers: BTreeMap<String, DecisionAnswer>, input_tokens| {
        let evaluation = evaluate(spec, &answers);
        let record = Record {
            model: model.clone(),
            input_tokens,
            answers: answer_rows(&evaluation, &answers),
        };
        verdict(spec, evaluation, Some(record))
    };
    let Some(key) = config.decision_api_key.as_deref() else {
        return Ruling::review("No Decision Model is configured", None);
    };
    let api = Api {
        client,
        base: config.decision_api_base.trim_end_matches('/'),
        key,
    };
    let notes = job.notes.clone();
    // Held until the ruling ends, then deleted however it ended.
    let mut _uploaded = None;
    let input = match (&job.media, &job.text) {
        (Some((path, mime)), _) => {
            let kind = match spec.capture {
                CaptureMode::Photo => MediaKind::Image,
                CaptureMode::Video => MediaKind::Video,
                CaptureMode::Audio => MediaKind::Audio,
                _ => return Ruling::review(format!("The {}'s capture doesn't match the upload", spec.noun), None),
            };
            let Some(mime) = decision_mime(kind, mime) else {
                return Ruling::review(format!("The Decision Model can't read {mime}"), None);
            };
            let full = Path::new(&config.uploads_dir).join(path);
            let bytes = match tokio::fs::read(&full).await {
                Ok(bytes) => bytes,
                Err(e) => return Ruling::review(format!("The recording is missing: {e}"), None),
            };
            let source = if bytes.len().div_ceil(3) * 4 + INLINE_SLACK_BYTES <= INLINE_LIMIT_BYTES {
                MediaSource::Data(BASE64.encode(&bytes))
            } else {
                match api.upload(bytes, mime).await {
                    Ok(file) => {
                        let uri = file.uri.clone();
                        _uploaded = Some(file);
                        MediaSource::Uri(uri)
                    }
                    Err(failure) => return failed(job, failure),
                }
            };
            let secs = job.duration_ms.unwrap_or(0) as f32 / 1000.0;
            input(kind, mime, source, secs, notes)
        }
        (None, Some(text)) => text_input(text, notes),
        (None, None) => return Ruling::review("Nothing for the Decision Model to check", None),
    };
    let request = DecisionRequest {
        model: &config.decision_model,
        input,
        questions,
    };
    let response = api.decide(&request).await;
    match response {
        Err(failure) => failed(job, failure),
        Ok(response) => {
            let tokens = response.usage.as_ref().and_then(|u| u.total_input_tokens);
            if let Some(reason) = response.blocked() {
                let record = Record {
                    model: model.clone(),
                    input_tokens: tokens,
                    answers: Vec::new(),
                };
                return Ruling::review(
                    format!("Blocked by the Decision Model: {reason}"),
                    Some(record),
                );
            }
            judged(response.answers(), tokens)
        }
    }
}

fn failed(job: &Job, failure: Failure) -> Ruling {
    match failure {
        Failure::Transient(error) if job.attempts < MAX_ATTEMPTS => Ruling::Retry { error },
        Failure::Transient(error) => {
            Ruling::review(format!("The Decision Model kept failing: {error}"), None)
        }
        Failure::Permanent(error) => Ruling::review(
            format!("The Decision Model refused the request: {error}"),
            None,
        ),
    }
}

fn verdict(
    spec: &Spec,
    evaluation: Evaluation,
    record: Option<Record>,
) -> Ruling {
    let settle = match &evaluation.verdict {
        Verdict::Approve { option } => Settle::Approve {
            option: option.clone(),
        },
        Verdict::Reject { option } => Settle::Reject {
            option: option.clone(),
            reason: rejection_reason(spec, &evaluation),
        },
        Verdict::Review => Settle::Review {
            note: Some("The Decision Model wasn't sure".into()),
        },
    };
    Ruling::Settle {
        by: "ai",
        settle,
        record,
    }
}

fn answer_rows(
    evaluation: &Evaluation,
    answers: &BTreeMap<String, DecisionAnswer>,
) -> Vec<AnswerRow> {
    let outcome = |o: CheckOutcome| match o {
        CheckOutcome::Pass => "pass",
        CheckOutcome::Fail => "fail",
        CheckOutcome::Unsure => "unsure",
    };
    let checks = evaluation.checks.iter().filter_map(|check| {
        let Some(DecisionAnswer::Noul { noul, confidence }) = answers.get(&check.id) else {
            return None;
        };
        Some(AnswerRow {
            key: check.id.clone(),
            kind: "noul",
            p_yes: Some(*noul),
            pass_confidence: Some(check.pass_confidence),
            fail_confidence: Some(check.fail_confidence),
            choice: None,
            probabilities_json: None,
            min_confidence: None,
            confidence: *confidence,
            outcome: outcome(check.outcome),
        })
    });
    let choice = evaluation.choice.as_ref().and_then(|result| {
        let Some(DecisionAnswer::Choice { probabilities, .. }) = answers.get(CHOICE_QUESTION_KEY)
        else {
            return None;
        };
        Some(AnswerRow {
            key: CHOICE_QUESTION_KEY.into(),
            kind: "choice",
            p_yes: None,
            pass_confidence: None,
            fail_confidence: None,
            choice: Some(result.option.clone()),
            probabilities_json: serde_json::to_string(probabilities).ok(),
            min_confidence: Some(result.min_confidence),
            confidence: result.confidence,
            outcome: if result.confident { "pass" } else { "unsure" },
        })
    });
    checks.chain(choice).collect()
}

/// Store the ruling and settle the submission in one transaction. `None` when
/// the submission was settled elsewhere or called off first.
pub async fn apply(
    proof: &Proof,
    job: &Job,
    ruling: Ruling,
    now: i64,
) -> Result<Option<Settled>> {
    let (by, settle, record) = match ruling {
        Ruling::Retry { error } => {
            let backoff = 15 * (1 << (job.attempts.clamp(1, 5) - 1));
            sqlx::query(
                "UPDATE submissions SET next_attempt_at = ?, last_error = ?
                 WHERE id = ? AND status = 'pending'",
            )
            .bind(now + backoff)
            .bind(error)
            .bind(job.id)
            .execute(&proof.flow.pool)
            .await?;
            return Ok(None);
        }
        Ruling::Settle { by, settle, record } => (by, settle, record),
    };
    match settle_with(proof, job.id, by, settle, record.as_ref(), now).await {
        Err(e) if message(&e) == NOT_RUNNING => {
            // Paused mid-call. Decide again once the game runs.
            sqlx::query(
                "UPDATE submissions SET next_attempt_at = ?, attempts = MAX(attempts - 1, 0)
                 WHERE id = ? AND status = 'pending'",
            )
            .bind(now)
            .bind(job.id)
            .execute(&proof.flow.pool)
            .await?;
            Ok(None)
        }
        Err(e) => {
            // The verdict couldn't be applied (say, a payout that can't be
            // made): keep the answers and let the Gamemaster finish it.
            let note = Settle::Review {
                note: Some(format!("Couldn't apply the decision: {}", message(&e))),
            };
            settle_with(proof, job.id, by, note, record.as_ref(), now).await
        }
        settled => settled,
    }
}

async fn settle_with(
    proof: &Proof,
    id: i64,
    by: &'static str,
    settle: Settle,
    record: Option<&Record>,
    now: i64,
) -> Result<Option<Settled>> {
    let mut tx = proof.flow.pool.begin_with("BEGIN IMMEDIATE").await?;
    if let Some(record) = record {
        let open = sqlx::query(
            "UPDATE submissions SET decision_model = ?, input_tokens = ?
             WHERE id = ? AND status = 'pending'",
        )
        .bind(&record.model)
        .bind(record.input_tokens.map(|n| n as i64))
        .bind(id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if open == 0 {
            return Ok(None);
        }
        sqlx::query("DELETE FROM decision_answers WHERE submission_id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        for a in &record.answers {
            sqlx::query(
                "INSERT INTO decision_answers (submission_id, question_key, kind, p_yes,
                    pass_confidence, fail_confidence, choice, probabilities_json, min_confidence,
                    confidence, outcome)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(id)
            .bind(&a.key)
            .bind(a.kind)
            .bind(a.p_yes)
            .bind(a.pass_confidence)
            .bind(a.fail_confidence)
            .bind(&a.choice)
            .bind(&a.probabilities_json)
            .bind(a.min_confidence)
            .bind(a.confidence)
            .bind(a.outcome)
            .execute(&mut *tx)
            .await?;
        }
    }
    let settled = settle_tx(proof, &mut tx, id, by, settle, now).await?;
    if settled.is_some() {
        tx.commit().await?;
    }
    Ok(settled)
}

fn message(e: &ServerFnError) -> String {
    match e {
        ServerFnError::ServerError(message) => message.clone(),
        other => other.to_string(),
    }
}
