//! The Decision worker. It takes pending submissions in order, rules on each
//! one (the Decision Model for AI-reviewed cards, the card's GPS rule for
//! `auto_gps`, straight approval for honor cards), stores what the model
//! answered, and settles the submission through the card service.
//!
//! The worker runs inside the server. A claim leases a submission by pushing
//! its `next_attempt_at` forward, so nothing is decided twice. After a restart
//! every pending submission is due again at once. Transient API failures are
//! retried with backoff, then sent to the Gamemaster. Everything the worker
//! can't settle with confidence goes to the Gamemaster's queue.
use std::{collections::BTreeMap, path::Path, sync::Arc, time::Duration};

use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use card_studio::{
    capture::{decision_mime, MediaKind},
    decision::{
        self as decision, evaluate, input, questions, rejection_reason, text_input, CheckOutcome,
        DecisionAnswer, DecisionRequest, DecisionResponse, Evaluation, MediaSource, Verdict,
        CHOICE_QUESTION_KEY,
    },
    gps::{judge, Position},
    schema::{CardDef, GpsRuleSpec, RelativeGpsKind, ReviewerMode, VerifySpec},
};
use leptos::prelude::ServerFnError;
use rand::{rngs::StdRng, SeedableRng};
use serde_json::json;
use sqlx::SqlitePool;
use tokio::{sync::Notify, task::JoinSet};

use super::{
    cards::{self, Settle, Settled},
    config::ServerConfig,
    state::AppState,
    unix_now,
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
/// Deleting a Files API upload, which happens after the ruling.
const CLEANUP_TIMEOUT: Duration = Duration::from_secs(15);
/// Largest request body sent inline. The API's guides allow 20 MB inline.
const INLINE_LIMIT_BYTES: usize = 20_000_000;
/// Room in an inline request for the questions and context around the media.
const INLINE_SLACK_BYTES: usize = 256_000;
/// How long a Files API upload may take to become usable.
const FILE_READY_TIMEOUT: Duration = Duration::from_secs(90);
/// The Box's fix must be this close in time to the team's for `within_box_m`.
const BOX_FIX_MAX_GAP_SECS: i64 = 120;

/// Handle for waking the worker. Cheap to clone.
#[derive(Clone, Debug, Default)]
pub struct Decisions {
    wake: Arc<Notify>,
}

impl Decisions {
    pub fn new() -> Self {
        Self::default()
    }

    /// Wake the worker: a submission arrived, or a game resumed.
    pub fn notify(&self) {
        self.wake.notify_one();
    }

    /// Start the worker. Call once, after the state is built.
    pub fn start(&self, state: AppState) {
        let wake = self.wake.clone();
        tokio::spawn(async move {
            let client = match reqwest::Client::builder().timeout(REQUEST_TIMEOUT).build() {
                Ok(client) => client,
                Err(e) => return eprintln!("Decision worker couldn't start: {e}"),
            };
            if let Err(e) = recover(&state.pool, unix_now()).await {
                eprintln!("Decision worker recovery failed: {e}");
            }
            let mut running = JoinSet::new();
            loop {
                let free = MAX_IN_FLIGHT.saturating_sub(running.len());
                if free > 0 {
                    match claim_due(&state.pool, unix_now(), free).await {
                        Ok(ids) => {
                            let deadline = tokio::time::Instant::now() + RULING_TIMEOUT;
                            for id in ids {
                                running.spawn(decide(state.clone(), client.clone(), id, deadline));
                            }
                        }
                        Err(e) => eprintln!("Decision worker claim failed: {e}"),
                    }
                }
                let wait = match next_due(&state.pool).await {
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
pub(crate) async fn recover(pool: &SqlitePool, now: i64) -> sqlx::Result<()> {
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
pub(crate) async fn claim_due(pool: &SqlitePool, now: i64, limit: usize) -> sqlx::Result<Vec<i64>> {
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
    state: AppState,
    client: reqwest::Client,
    id: i64,
    deadline: tokio::time::Instant,
) {
    let loaded = tokio::time::timeout_at(deadline, Job::load(&state.pool, id))
        .await
        .unwrap_or_else(|_| Err(ServerFnError::new("Loading it took too long")));
    let job = match loaded {
        Ok(Some(job)) => job,
        Ok(None) => return,
        Err(e) => {
            eprintln!("Decision worker couldn't load submission {id}: {e}");
            match unreadable(&state.pool, id, &message(&e), unix_now()).await {
                Ok(Some(settled)) => {
                    cards::publish(&state, settled.game, settled.team, &settled.changes)
                }
                Ok(None) => {}
                Err(e) => eprintln!("Decision worker couldn't hand submission {id} over: {e}"),
            }
            return;
        }
    };
    let box_fix = || latest_box_fix(&state);
    let ruling = tokio::time::timeout_at(
        deadline,
        rule(&client, &state.server_config, &job, box_fix),
    )
    .await
    .unwrap_or_else(|_| {
        failed(
            &job,
            Failure::Transient("The Decision Model took too long".into()),
        )
    });
    match apply(&state.pool, &job, ruling, unix_now()).await {
        Ok(Some(settled)) => cards::publish(&state, settled.game, settled.team, &settled.changes),
        Ok(None) => {}
        Err(e) => eprintln!("Decision worker couldn't settle submission {id}: {e}"),
    }
}

/// A submission that wouldn't load is tried again soon, like a failed call,
/// then goes to the Gamemaster.
pub(crate) async fn unreadable(
    pool: &SqlitePool,
    id: i64,
    error: &str,
    now: i64,
) -> Result<Option<Settled>, ServerFnError> {
    let retried = sqlx::query(
        "UPDATE submissions SET next_attempt_at = ?, last_error = ?
         WHERE id = ? AND status = 'pending' AND attempts < ?",
    )
    .bind(now + RELOAD_SECS)
    .bind(error)
    .bind(id)
    .bind(MAX_ATTEMPTS)
    .execute(pool)
    .await?
    .rows_affected();
    if retried > 0 {
        return Ok(None);
    }
    let note = Settle::Review {
        note: Some(format!("The game couldn't read this one: {error}")),
    };
    settle_with(pool, id, "ai", note, None, now).await
}

/// A pending submission with everything needed to rule on it.
#[derive(Clone, Debug)]
pub(crate) struct Job {
    pub id: i64,
    pub attempts: i64,
    pub spec: Option<VerifySpec>,
    pub vars: BTreeMap<String, String>,
    pub media: Option<(String, String)>,
    pub duration_ms: Option<i64>,
    pub text: Option<String>,
    pub fix: Option<(Position, i64)>,
    /// Text sent with the evidence: the task, the team's label, the context.
    pub notes: Vec<String>,
}

#[derive(sqlx::FromRow)]
struct JobRow {
    checkpoint_id: String,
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
    vars_json: String,
    definition_json: String,
    time_zone: String,
}

impl Job {
    pub(crate) async fn load(pool: &SqlitePool, id: i64) -> Result<Option<Self>, ServerFnError> {
        let row: Option<JobRow> = sqlx::query_as(
            "SELECT s.checkpoint_id, s.attempts, s.created_at, s.media_path, s.mime_type,
                s.duration_ms, s.text_answer, s.label, s.lat, s.lon, s.accuracy_m, s.located_at,
                i.vars_json, d.definition_json, g.time_zone
             FROM submissions s
             JOIN game_card_instances i ON i.id = s.instance_id
             JOIN game_card_copies c ON c.id = i.copy_id
             JOIN game_cards d ON d.id = c.game_card_id
             JOIN game_sessions g ON g.id = s.game_id
             WHERE s.id = ? AND s.status = 'pending'",
        )
        .bind(id)
        .fetch_optional(pool)
        .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        let card: CardDef = serde_json::from_str(&row.definition_json)?;
        let mut vars: BTreeMap<String, String> = serde_json::from_str(&row.vars_json)?;
        vars.insert(
            "current_time".into(),
            clock_time(row.created_at, &row.time_zone),
        );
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
        let spec = card.verify_step(&row.checkpoint_id).cloned();
        let notes = spec.as_ref().map_or_else(Vec::new, |spec| {
            decision::notes(&card, &row.checkpoint_id, spec, row.label.as_deref(), &vars)
        });
        Ok(Some(Self {
            id,
            attempts: row.attempts,
            spec,
            notes,
            vars,
            media: row.media_path.zip(row.mime_type),
            duration_ms: row.duration_ms,
            text: row.text_answer,
            fix,
        }))
    }
}

/// `{{current_time}}`: when the team sent the evidence, on the game's clock.
pub(crate) fn clock_time(at: i64, time_zone: &str) -> String {
    let zone = jiff::tz::db()
        .get(time_zone)
        .unwrap_or(jiff::tz::TimeZone::UTC);
    jiff::Timestamp::from_second(at)
        .map(|t| t.to_zoned(zone).strftime("%H:%M").to_string())
        .unwrap_or_default()
}

/// What the worker decided to do with a submission.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Ruling {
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
pub(crate) struct Record {
    pub model: String,
    pub input_tokens: Option<u64>,
    pub answers: Vec<AnswerRow>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct AnswerRow {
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

/// Rule on a job. `box_fix` is asked only for `within_box_m` cards.
pub(crate) async fn rule(
    client: &reqwest::Client,
    config: &ServerConfig,
    job: &Job,
    box_fix: impl FnOnce() -> Option<(Position, i64)>,
) -> Ruling {
    let Some(spec) = &job.spec else {
        return Ruling::review("The card has no such checkpoint", None);
    };
    match spec.reviewer {
        ReviewerMode::Honor => Ruling::Settle {
            by: "honor",
            settle: Settle::Approve { option: None },
            record: None,
        },
        ReviewerMode::AutoGps => rule_gps(spec, job.fix, &job.vars, box_fix),
        ReviewerMode::GmOnly => Ruling::review("Reviewed by the Gamemaster", None),
        ReviewerMode::AiWithGmFallback => {
            let ruling = ask(client, config, job, spec).await;
            far_from_box(spec, job.fix, box_fix, ruling)
        }
    }
}

/// A photo the model approves goes to the Gamemaster instead when its card
/// wants the player near The Box (`within_box_m`) and the location sent with
/// it clearly puts them elsewhere: the photo may be old, or of something
/// else. The two fixes must be close enough in time to trust, as for
/// `auto_gps`; otherwise the model's word stands.
fn far_from_box(
    spec: &VerifySpec,
    fix: Option<(Position, i64)>,
    box_fix: impl FnOnce() -> Option<(Position, i64)>,
    ruling: Ruling,
) -> Ruling {
    let Some(GpsRuleSpec::Relative {
        kind: RelativeGpsKind::WithinBoxM,
        radius_m,
    }) = &spec.gps_rule
    else {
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
    let (Some((here, located_at)), Some((the_box, at))) = (fix, box_fix()) else {
        return ruling;
    };
    if (at - located_at).abs() > BOX_FIX_MAX_GAP_SECS || judge(here, the_box, *radius_m).outcome != CheckOutcome::Fail {
        return ruling;
    }
    Ruling::review(
        format!(
            "The model approved it, but the player's location was more than {} m from The Box",
            radius_m.round() as i64
        ),
        record.clone(),
    )
}

fn rule_gps(
    spec: &VerifySpec,
    fix: Option<(Position, i64)>,
    vars: &BTreeMap<String, String>,
    box_fix: impl FnOnce() -> Option<(Position, i64)>,
) -> Ruling {
    let Some((fix, located_at)) = fix else {
        return Ruling::review("No location was sent", None);
    };
    let (target, radius, at_box) = match &spec.gps_rule {
        Some(GpsRuleSpec::Point { lat, lon, radius_m }) => (
            Position {
                lat: *lat,
                lon: *lon,
                accuracy_m: 0.0,
            },
            *radius_m,
            false,
        ),
        Some(GpsRuleSpec::ChosenPoint { input, radius_m }) => {
            let Some(pos) = vars.get(input).and_then(|s| Position::parse_lat_lon(s)) else {
                return Ruling::review("No target location was recorded on this card", None);
            };
            (pos, *radius_m, false)
        }
        Some(GpsRuleSpec::Relative {
            kind: RelativeGpsKind::WithinBoxM,
            radius_m,
        }) => match box_fix() {
            Some((target, at)) if (at - located_at).abs() <= BOX_FIX_MAX_GAP_SECS => {
                (target, *radius_m, true)
            }
            _ => return Ruling::review("The Box's location at that time isn't known", None),
        },
        // Some cards only want a location (Radar): any fresh fix passes.
        None => {
            return Ruling::Settle {
                by: "gps",
                settle: Settle::Approve { option: None },
                record: None,
            }
        }
    };
    let reading = judge(fix, target, radius);
    let metres = |m: f64| m.round() as i64;
    match reading.outcome {
        CheckOutcome::Pass => Ruling::Settle {
            by: "gps",
            settle: Settle::Approve { option: None },
            record: None,
        },
        // Never tell a team how far they are from The Box.
        CheckOutcome::Fail => Ruling::Settle {
            by: "gps",
            settle: Settle::Reject {
                option: None,
                reason: if at_box {
                    format!("You weren't within {} m of The Box.", metres(radius))
                } else {
                    format!(
                        "You were about {} m from the spot. Get within {} m and send again.",
                        metres(reading.distance_m),
                        metres(radius)
                    )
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

/// The freshest fix any box has reported, with its time.
pub(crate) fn latest_box_fix(state: &AppState) -> Option<(Position, i64)> {
    state
        .boxes
        .list_boxes()
        .into_iter()
        .filter_map(|b| {
            let telemetry = b.telemetry?;
            let fix = telemetry.fix?;
            // A fix without its accuracy can't be judged, and one without the
            // receiver's time may be old (a packet can repeat it), so either
            // sends the attempt to review.
            let position = Position {
                lat: fix.latitude,
                lon: fix.longitude,
                accuracy_m: f64::from(fix.accuracy_m?),
            };
            let at = (fix.utc_ms? / 1000) as i64;
            Some((position, at))
        })
        .max_by_key(|(_, at)| *at)
}

/// Why a call failed, and whether it's worth trying again.
enum Failure {
    Transient(String),
    Permanent(String),
}

impl From<reqwest::Error> for Failure {
    fn from(e: reqwest::Error) -> Self {
        // Timeouts and dropped connections are worth another go; a request
        // that couldn't be built won't be any better next time.
        if e.is_builder() {
            Self::Permanent(e.to_string())
        } else {
            Self::Transient(e.without_url().to_string())
        }
    }
}

/// Ask the Decision Model, and judge its answers.
async fn ask(
    client: &reqwest::Client,
    config: &ServerConfig,
    job: &Job,
    spec: &VerifySpec,
) -> Ruling {
    let questions = questions(spec, &job.vars);
    let model = config.decision_model.clone();
    // A card with nothing to ask (no checks, no choice, no live-capture
    // check) passes on the evidence alone.
    if questions.is_empty() {
        return verdict(spec, &job.vars, evaluate(spec, &BTreeMap::new()), None);
    }
    let judged = |answers: BTreeMap<String, DecisionAnswer>, input_tokens| {
        let evaluation = evaluate(spec, &answers);
        let record = Record {
            model: model.clone(),
            input_tokens,
            answers: answer_rows(&evaluation, &answers),
        };
        verdict(spec, &job.vars, evaluation, Some(record))
    };
    let Some(key) = config.decision_key() else {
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
                card_studio::schema::CaptureMode::Photo => MediaKind::Image,
                card_studio::schema::CaptureMode::Video => MediaKind::Video,
                card_studio::schema::CaptureMode::Audio => MediaKind::Audio,
                _ => return Ruling::review("The card's capture doesn't match the upload", None),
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
    spec: &VerifySpec,
    vars: &BTreeMap<String, String>,
    evaluation: Evaluation,
    record: Option<Record>,
) -> Ruling {
    let settle = match &evaluation.verdict {
        Verdict::Approve { option } => Settle::Approve {
            option: option.clone(),
        },
        Verdict::Reject { option } => Settle::Reject {
            option: option.clone(),
            reason: rejection_reason(spec, &evaluation, vars),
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
/// the submission was settled elsewhere or its card left the hand first.
pub(crate) async fn apply(
    pool: &SqlitePool,
    job: &Job,
    ruling: Ruling,
    now: i64,
) -> Result<Option<Settled>, ServerFnError> {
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
            .execute(pool)
            .await?;
            return Ok(None);
        }
        Ruling::Settle { by, settle, record } => (by, settle, record),
    };
    match settle_with(pool, job.id, by, settle, record.as_ref(), now).await {
        Err(e) if message(&e) == cards::NOT_RUNNING => {
            // Paused mid-call. Decide again once the game runs.
            sqlx::query(
                "UPDATE submissions SET next_attempt_at = ?, attempts = MAX(attempts - 1, 0)
                 WHERE id = ? AND status = 'pending'",
            )
            .bind(now)
            .bind(job.id)
            .execute(pool)
            .await?;
            Ok(None)
        }
        Err(e) => {
            // The verdict couldn't be applied (say, a payout the card can't
            // make): keep the answers and let the Gamemaster finish it.
            let note = Settle::Review {
                note: Some(format!("Couldn't apply the decision: {}", message(&e))),
            };
            settle_with(pool, job.id, by, note, record.as_ref(), now).await
        }
        settled => settled,
    }
}

async fn settle_with(
    pool: &SqlitePool,
    id: i64,
    by: &'static str,
    settle: Settle,
    record: Option<&Record>,
    now: i64,
) -> Result<Option<Settled>, ServerFnError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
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
    let mut rng = StdRng::from_os_rng();
    let settled = cards::settle_tx(&mut tx, &mut rng, id, by, settle, now).await?;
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

/// The Gemini API, for one ruling.
struct Api<'a> {
    client: &'a reqwest::Client,
    base: &'a str,
    key: &'a str,
}

/// A Files API upload.
#[derive(serde::Deserialize)]
struct GeminiFile {
    name: String,
    uri: String,
    #[serde(default)]
    state: Option<String>,
}

#[derive(serde::Deserialize)]
struct Uploaded {
    file: GeminiFile,
}

impl Api<'_> {
    async fn decide(&self, request: &DecisionRequest<'_>) -> Result<DecisionResponse, Failure> {
        let response = self
            .client
            .post(format!("{}/v1beta/decisions", self.base))
            .header("x-goog-api-key", self.key)
            .json(request)
            .send()
            .await?;
        let response = checked(response).await?;
        response
            .json()
            .await
            .map_err(|e| Failure::Permanent(format!("Unreadable response: {e}")))
    }

    /// Upload through the Files API's resumable protocol and wait until the
    /// file can be used.
    async fn upload(&self, bytes: Vec<u8>, mime: &str) -> Result<RemoteFile, Failure> {
        let start = self
            .client
            .post(format!("{}/upload/v1beta/files", self.base))
            .header("x-goog-api-key", self.key)
            .header("X-Goog-Upload-Protocol", "resumable")
            .header("X-Goog-Upload-Command", "start")
            .header("X-Goog-Upload-Header-Content-Length", bytes.len())
            .header("X-Goog-Upload-Header-Content-Type", mime)
            .json(&json!({ "file": { "display_name": "evidence" } }))
            .send()
            .await?;
        let start = checked(start).await?;
        let url = start
            .headers()
            .get("x-goog-upload-url")
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| Failure::Permanent("The Files API gave no upload URL".into()))?
            .to_owned();
        let done = self
            .client
            .post(url)
            .header("X-Goog-Upload-Offset", "0")
            .header("X-Goog-Upload-Command", "upload, finalize")
            .body(bytes)
            .send()
            .await?;
        let file = checked(done)
            .await?
            .json::<Uploaded>()
            .await
            .map_err(|e| Failure::Permanent(format!("Unreadable upload response: {e}")))?
            .file;
        let mut remote = RemoteFile {
            client: self.client.clone(),
            url: format!("{}/v1beta/{}", self.base, file.name),
            key: self.key.to_owned(),
            uri: String::new(),
        };
        remote.uri = self.ready(file).await?.uri;
        Ok(remote)
    }

    /// Wait until an uploaded file can be used.
    async fn ready(&self, mut file: GeminiFile) -> Result<GeminiFile, Failure> {
        let deadline = tokio::time::Instant::now() + FILE_READY_TIMEOUT;
        loop {
            match file.state.as_deref() {
                Some("ACTIVE") | None => return Ok(file),
                Some("FAILED") => {
                    return Err(Failure::Permanent(
                        "The Files API couldn't process it".into(),
                    ));
                }
                _ if tokio::time::Instant::now() >= deadline => {
                    return Err(Failure::Transient("The Files API took too long".into()));
                }
                _ => tokio::time::sleep(Duration::from_secs(2)).await,
            }
            let polled = self
                .client
                .get(format!("{}/v1beta/{}", self.base, file.name))
                .header("x-goog-api-key", self.key)
                .send()
                .await?;
            file = checked(polled)
                .await?
                .json()
                .await
                .map_err(|e| Failure::Permanent(format!("Unreadable file status: {e}")))?;
        }
    }
}

/// A Files API upload, deleted when dropped: after the ruling, when it fails,
/// or when its deadline cuts it short. The delete runs on its own so it
/// doesn't hold up the ruling, and is best effort: uploads expire on their
/// own after two days.
struct RemoteFile {
    client: reqwest::Client,
    url: String,
    key: String,
    uri: String,
}

impl Drop for RemoteFile {
    fn drop(&mut self) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let request = self
            .client
            .delete(std::mem::take(&mut self.url))
            .header("x-goog-api-key", std::mem::take(&mut self.key))
            .timeout(CLEANUP_TIMEOUT);
        runtime.spawn(async move {
            let _ = request.send().await;
        });
    }
}

/// A response that succeeded, or why it didn't. Rate limits and server
/// errors are worth retrying; any other refusal won't change.
async fn checked(response: reqwest::Response) -> Result<reqwest::Response, Failure> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let body = response.text().await.unwrap_or_default();
    let detail = serde_json::from_str::<serde_json::Value>(&body)
        .ok()
        .and_then(|v| v["error"]["message"].as_str().map(str::to_owned))
        .unwrap_or(body);
    let detail: String = detail.chars().take(300).collect();
    let error = format!("HTTP {}: {detail}", status.as_u16());
    if status.as_u16() == 429 || status.is_server_error() {
        Err(Failure::Transient(error))
    } else {
        Err(Failure::Permanent(error))
    }
}
