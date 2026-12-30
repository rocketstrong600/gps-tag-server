//! Reading the Gamemaster's review queue and settling its entries. Rulings go
//! through `cards::settle_tx`, like the Decision worker's.
use std::collections::BTreeMap;

use card_studio::{
    card_table::CardFace,
    card_view::interpolate_vars,
    decision::{
        decision_checks, fail_confidence, pass_confidence, CheckOutcome, CHOICE_QUESTION_KEY,
        DEFAULT_CHOICE_MIN_CONFIDENCE,
    },
    schema::{CardDef, GpsRuleSpec, ReviewerMode, VerifySpec},
};
use flow::gps::Position;
use leptos::prelude::ServerFnError;
use rand::{rngs::StdRng, SeedableRng};
use sqlx::SqlitePool;

use super::{
    ai::clock_time,
    cards::{settle_tx, Settle, Settled},
};
use crate::api::review::{
    GmRuling, ReviewCheck, ReviewChoice, ReviewFix, ReviewItem, ReviewOption,
};

type Result<T> = std::result::Result<T, ServerFnError>;

/// Longest reason the Gamemaster can give the team.
const MAX_REASON_CHARS: usize = 200;
/// What the team sees when the Gamemaster rejects without saying why.
const DEFAULT_REASON: &str = "The Gamemaster didn't accept this.";

#[derive(sqlx::FromRow)]
struct QueueRow {
    id: i64,
    team_id: i64,
    team_name: String,
    hunted_team_id: Option<i64>,
    player_name: Option<String>,
    checkpoint_id: String,
    status: String,
    created_at: i64,
    mime_type: Option<String>,
    text_answer: Option<String>,
    label: Option<String>,
    lat: Option<f64>,
    lon: Option<f64>,
    accuracy_m: Option<f64>,
    last_error: Option<String>,
    reason: Option<String>,
    vars_json: String,
    pack_id: String,
    definition_json: String,
    time_zone: String,
}

#[derive(sqlx::FromRow)]
struct AnswerRow {
    submission_id: i64,
    question_key: String,
    p_yes: Option<f32>,
    pass_confidence: Option<f32>,
    fail_confidence: Option<f32>,
    choice: Option<String>,
    probabilities_json: Option<String>,
    confidence: f32,
    outcome: String,
}

/// The game's queue, oldest first.
pub async fn queue(pool: &SqlitePool, game: i64) -> Result<Vec<ReviewItem>> {
    let mut tx = pool.begin().await?;
    let rows: Vec<QueueRow> = sqlx::query_as(
        "SELECT s.id, s.team_id, t.team_name, p.player_name, s.checkpoint_id,
            s.status, s.created_at, s.mime_type, s.text_answer, s.label, s.lat, s.lon,
            s.accuracy_m, s.last_error, s.reason, i.vars_json, d.pack_id, d.definition_json,
            g.time_zone,
            (SELECT h.team_id FROM box_holds h
             WHERE h.game_id = s.game_id AND h.started_at <= s.created_at
               AND (h.ended_at IS NULL OR h.ended_at > s.created_at)
             ORDER BY h.started_at DESC, h.id DESC LIMIT 1) AS hunted_team_id
         FROM submissions s
         JOIN game_sessions g ON g.id = s.game_id
         JOIN teams t ON t.id = s.team_id
         LEFT JOIN players p ON p.id = s.player_id
         JOIN game_card_instances i ON i.id = s.instance_id
         JOIN game_card_copies c ON c.id = i.copy_id
         JOIN game_cards d ON d.id = c.game_card_id
         WHERE s.game_id = ? AND s.status IN ('needs_review', 'appealed')
         ORDER BY s.created_at, s.id",
    )
    .bind(game)
    .fetch_all(&mut *tx)
    .await?;
    let answers: Vec<AnswerRow> = sqlx::query_as(
        "SELECT a.submission_id, a.question_key, a.p_yes, a.pass_confidence, a.fail_confidence,
            a.choice, a.probabilities_json, a.confidence, a.outcome
         FROM decision_answers a JOIN submissions s ON s.id = a.submission_id
         WHERE s.game_id = ? AND s.status IN ('needs_review', 'appealed')",
    )
    .bind(game)
    .fetch_all(&mut *tx)
    .await?;
    let mut by_submission = BTreeMap::<i64, BTreeMap<String, AnswerRow>>::new();
    for answer in answers {
        by_submission
            .entry(answer.submission_id)
            .or_default()
            .insert(answer.question_key.clone(), answer);
    }
    rows.into_iter()
        .map(|row| {
            let answers = by_submission.remove(&row.id).unwrap_or_default();
            item(row, &answers)
        })
        .collect()
}

fn item(row: QueueRow, answers: &BTreeMap<String, AnswerRow>) -> Result<ReviewItem> {
    let card: CardDef = serde_json::from_str(&row.definition_json)?;
    let vars: BTreeMap<String, String> = serde_json::from_str(&row.vars_json)?;
    // What the Decision Model was asked, with the time it was given.
    let mut asked = vars.clone();
    asked.insert(
        "current_time".into(),
        clock_time(row.created_at, &row.time_zone),
    );
    let fill = |s: &str| interpolate_vars(s, &asked);
    let spec = card
        .verify_step(&row.checkpoint_id)
        .ok_or_else(|| ServerFnError::new("The card has no such checkpoint"))?;
    let step = card
        .checkpoints
        .iter()
        .find(|c| c.id == row.checkpoint_id)
        .map(|c| fill(&c.label));
    let appealed = (row.status == "appealed").then(|| row.reason.clone().unwrap_or_default());
    let why = if appealed.is_some() {
        "The team appealed".to_string()
    } else if let Some(note) = row.last_error.clone() {
        note
    } else if spec.reviewer == ReviewerMode::GmOnly {
        "Reviewed by the Gamemaster".to_string()
    } else {
        "Sent to the Gamemaster".to_string()
    };
    let label = spec
        .label_prompt
        .as_deref()
        .zip(row.label.clone())
        .map(|(prompt, label)| (fill(prompt), label));
    Ok(ReviewItem {
        id: row.id,
        team_id: row.team_id,
        team_name: row.team_name,
        hunted_team_id: row.hunted_team_id,
        player_name: row.player_name,
        face: CardFace::new(row.pack_id, card.clone(), vars.clone()),
        card_title: fill(&card.title),
        step,
        sent_at: row.created_at,
        why,
        appealed,
        capture: spec.capture,
        mime_type: row.mime_type,
        label,
        text: row.text_answer,
        gps: fix(spec, &vars, row.lat, row.lon, row.accuracy_m),
        checks: checks(spec, answers, &fill),
        choice: choice(spec, answers.get(CHOICE_QUESTION_KEY), &fill),
        gm_notes: spec.gm_notes.as_deref().map(fill),
    })
}

fn fix(
    spec: &VerifySpec,
    vars: &BTreeMap<String, String>,
    lat: Option<f64>,
    lon: Option<f64>,
    accuracy: Option<f64>,
) -> Option<ReviewFix> {
    let (lat, lon) = lat.zip(lon)?;
    let accuracy_m = accuracy.unwrap_or(0.0);
    let (target, radius_m) = match &spec.gps_rule {
        Some(GpsRuleSpec::Point { lat, lon, radius_m }) => (
            Some(Position {
                lat: *lat,
                lon: *lon,
                accuracy_m: 0.0,
            }),
            Some(*radius_m),
        ),
        Some(GpsRuleSpec::ChosenPoint { input, radius_m }) => (
            vars.get(input).and_then(|s| Position::parse_lat_lon(s)),
            Some(*radius_m),
        ),
        Some(GpsRuleSpec::Relative { radius_m, .. }) => (None, Some(*radius_m)),
        None => (None, None),
    };
    Some(ReviewFix {
        at: Position { lat, lon, accuracy_m },
        target,
        radius_m,
    })
}

/// Every question asked, in the order the card lists them, with its answer.
fn checks(
    spec: &VerifySpec,
    answers: &BTreeMap<String, AnswerRow>,
    fill: &impl Fn(&str) -> String,
) -> Vec<ReviewCheck> {
    if spec.reviewer != ReviewerMode::AiWithGmFallback {
        return Vec::new();
    }
    decision_checks(spec)
        .iter()
        .map(|check| {
            let answer = answers.get(&check.id);
            ReviewCheck {
                question: fill(&check.question),
                required: check.required,
                p_yes: answer.and_then(|a| a.p_yes),
                pass_confidence: answer
                    .and_then(|a| a.pass_confidence)
                    .unwrap_or_else(|| pass_confidence(spec, check)),
                fail_confidence: answer
                    .and_then(|a| a.fail_confidence)
                    .unwrap_or_else(|| fail_confidence(spec, check)),
                outcome: answer.map(|a| match a.outcome.as_str() {
                    "pass" => CheckOutcome::Pass,
                    "fail" => CheckOutcome::Fail,
                    _ => CheckOutcome::Unsure,
                }),
            }
        })
        .collect()
}

fn choice(
    spec: &VerifySpec,
    answer: Option<&AnswerRow>,
    fill: &impl Fn(&str) -> String,
) -> Option<ReviewChoice> {
    let choice = spec.choice.as_ref()?;
    let probabilities: BTreeMap<String, f32> = answer
        .and_then(|a| a.probabilities_json.as_deref())
        .and_then(|json| serde_json::from_str(json).ok())
        .unwrap_or_default();
    Some(ReviewChoice {
        prompt: fill(&choice.prompt),
        options: choice
            .options
            .iter()
            .map(|o| ReviewOption {
                id: o.id.clone(),
                label: fill(&o.label),
                reject: o.reject,
                probability: probabilities.get(&o.id).copied(),
            })
            .collect(),
        chosen: answer.and_then(|a| Some((a.choice.clone()?, a.confidence))),
        min_confidence: choice
            .min_confidence
            .unwrap_or(DEFAULT_CHOICE_MIN_CONFIDENCE),
    })
}

/// Settle a queued attempt in game `game`.
pub(crate) async fn settle(
    pool: &SqlitePool,
    game: i64,
    id: i64,
    ruling: GmRuling,
    now: i64,
) -> Result<Settled> {
    let settle = match ruling {
        GmRuling::Approve { option } => Settle::Approve { option },
        GmRuling::Reject { reason } => {
            let reason = reason.trim();
            if reason.chars().count() > MAX_REASON_CHARS {
                return Err(ServerFnError::new(format!(
                    "Keep the reason under {MAX_REASON_CHARS} characters"
                )));
            }
            let reason = if reason.is_empty() {
                DEFAULT_REASON
            } else {
                reason
            };
            Settle::Reject {
                option: None,
                reason: reason.to_owned(),
            }
        }
    };
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    // Only what's in this game's queue; the worker settles the rest.
    let queued: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM submissions
         WHERE id = ? AND game_id = ? AND status IN ('needs_review', 'appealed'))",
    )
    .bind(id)
    .bind(game)
    .fetch_one(&mut *tx)
    .await?;
    let gone = || ServerFnError::new("This attempt has already been settled");
    if !queued {
        return Err(gone());
    }
    let settled = settle_tx(&mut tx, &mut StdRng::from_os_rng(), id, "gm", settle, now)
        .await?
        .ok_or_else(gone)?;
    tx.commit().await?;
    Ok(settled)
}
