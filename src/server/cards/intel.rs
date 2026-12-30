//! What a team has learned from its cards, as the team reads it back: each
//! report with the card it came from and what there is to draw on it. Proof
//! sent back to the team that asked for it is also on that card in its hand.
use std::collections::BTreeMap;

use card_studio::{
    card_table::{AcquiredVia, CardFace, CardStatus, InPlay, ReturnedProof, SharedProof, TableCard},
    schema::{CardDef, CaptureMode},
};
use flow::gps::Position;
use sqlx::SqliteConnection;

use super::Result;
use crate::models::{Finding, IntelReport};

#[derive(sqlx::FromRow)]
struct Row {
    id: i64,
    kind: String,
    title: String,
    summary: String,
    created_at: i64,
    payload_json: String,
    pack_id: Option<String>,
    definition_json: Option<String>,
    vars_json: Option<String>,
    submission_id: Option<i64>,
    /// What the submission recorded, if it recorded anything.
    recorded: Option<String>,
    answer: Option<String>,
    lat: Option<f64>,
    lon: Option<f64>,
    accuracy_m: Option<f64>,
    /// The proof's team held The Box when it was sent, so its phone was where
    /// The Box was.
    held_box: bool,
    /// The team that did what the card asked, if it was played on one.
    by_team: Option<String>,
    /// The card it's on in the team's hand.
    hand_instance_id: Option<i64>,
}

impl Row {
    fn finding(&self) -> Finding {
        if self.kind == "shared_evidence" {
            return Finding::SharedEvidence(SharedProof {
                media: self.submission_id.zip(self.recorded.as_deref().and_then(capture)),
                answer: self.answer.clone().filter(|a| !a.trim().is_empty()),
                fix: match (self.lat, self.lon) {
                    (Some(lat), Some(lon)) if !self.held_box => Some(Position {
                        lat,
                        lon,
                        accuracy_m: self.accuracy_m.unwrap_or_default(),
                    }),
                    _ => None,
                },
            });
        }
        let mut payload: serde_json::Value = serde_json::from_str(&self.payload_json).unwrap_or_default();
        if let Some(payload) = payload.as_object_mut() {
            payload.insert("kind".into(), self.kind.clone().into());
        }
        serde_json::from_value(payload).unwrap_or(Finding::Words)
    }

    fn face(&self) -> Option<CardFace> {
        let card: CardDef = serde_json::from_str(self.definition_json.as_deref()?).ok()?;
        let vars: BTreeMap<String, String> = serde_json::from_str(self.vars_json.as_deref()?).ok()?;
        Some(CardFace::new(self.pack_id.clone()?, card, vars))
    }
}

fn capture(raw: &str) -> Option<CaptureMode> {
    serde_json::from_value(raw.into()).ok()
}

/// The team's reports, newest first: just the one `only` names, or just those
/// on cards `in_hand`.
async fn rows(conn: &mut SqliteConnection, game: i64, team: i64, only: Option<i64>, in_hand: bool) -> Result<Vec<Row>> {
    Ok(sqlx::query_as(
        "SELECT r.id, r.kind, r.title, r.summary, r.created_at, r.payload_json,
                d.pack_id, d.definition_json, i.vars_json, p.id AS submission_id,
                CASE WHEN p.media_path IS NOT NULL THEN p.capture END AS recorded,
                p.text_answer AS answer, p.lat, p.lon, p.accuracy_m,
                EXISTS(SELECT 1 FROM box_holds h WHERE h.game_id = p.game_id AND h.team_id = p.team_id
                    AND h.started_at <= coalesce(p.located_at, p.created_at)
                    AND coalesce(h.ended_at, 9e18) > coalesce(p.located_at, p.created_at)) AS held_box,
                t.team_name AS by_team, r.hand_instance_id
         FROM team_intel_reports r
         LEFT JOIN game_card_instances i ON i.id = r.card_instance_id
         LEFT JOIN teams t ON t.id = i.team_id
         LEFT JOIN game_card_copies c ON c.id = i.copy_id
         LEFT JOIN game_cards d ON d.id = c.game_card_id
         -- Approved proof shown to this team, as media_for allows its recording.
         LEFT JOIN submissions p ON p.id = r.submission_id AND r.kind = 'shared_evidence' AND p.status = 'approved'
         WHERE r.game_id = ?1 AND r.team_id = ?2 AND (?3 IS NULL OR r.id = ?3)
         AND (NOT ?4 OR r.hand_instance_id IS NOT NULL) ORDER BY r.id DESC",
    )
    .bind(game)
    .bind(team)
    .bind(only)
    .bind(in_hand)
    .fetch_all(conn)
    .await?)
}

/// The team's reports, newest first, or just the one `only` names.
pub async fn reports(conn: &mut SqliteConnection, game: i64, team: i64, only: Option<i64>) -> Result<Vec<IntelReport>> {
    Ok(rows(conn, game, team, only, false)
        .await?
        .into_iter()
        .map(|row| IntelReport {
            finding: row.finding(),
            face: row.face(),
            id: row.id,
            title: row.title,
            summary: row.summary,
            created_at: row.created_at,
        })
        .collect())
}

/// Google's ID for the place one of the team's reports found, if it has one.
pub async fn google_place_id(conn: &mut SqliteConnection, game: i64, team: i64, report: i64) -> Result<Option<String>> {
    Ok(sqlx::query_scalar(
        "SELECT json_extract(payload_json, '$.google_id') FROM team_intel_reports
         WHERE game_id = ? AND team_id = ? AND id = ? AND kind = 'google_place'",
    )
    .bind(game)
    .bind(team)
    .bind(report)
    .fetch_optional(conn)
    .await?
    .flatten())
}

/// The cards back in the team's hand with the proof they asked for. One played
/// on several teams is one card with what each has sent so far.
pub(super) async fn returned(conn: &mut SqliteConnection, game: i64, team: i64) -> Result<Vec<TableCard>> {
    let mut cards = BTreeMap::<i64, (CardFace, Vec<ReturnedProof>)>::new();
    for row in rows(conn, game, team, None, true).await?.into_iter().rev() {
        let (Some(id), Finding::SharedEvidence(proof), Some(face)) = (row.hand_instance_id, row.finding(), row.face()) else {
            continue;
        };
        let (_, proofs) = cards.entry(id).or_insert((face, Vec::new()));
        proofs.push(ReturnedProof {
            team: row.by_team.unwrap_or_default(),
            proof,
        });
    }
    Ok(cards
        .into_iter()
        .map(|(instance_id, (face, proofs))| TableCard {
            instance_id,
            face,
            acquired_via: AcquiredVia::Returned,
            status: CardStatus {
                in_play: Some(InPlay::Returned { proofs }),
                ..CardStatus::default()
            },
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use card_studio::card_table::Heat;
    use proof::decision::CheckOutcome;

    fn row(kind: &str, payload: serde_json::Value) -> Row {
        Row {
            id: 1,
            kind: kind.into(),
            title: "Card".into(),
            summary: "Words.".into(),
            created_at: 0,
            payload_json: payload.to_string(),
            pack_id: None,
            definition_json: None,
            vars_json: None,
            submission_id: None,
            recorded: None,
            answer: None,
            lat: None,
            lon: None,
            accuracy_m: None,
            held_box: false,
            by_team: None,
            hand_instance_id: None,
        }
    }

    #[test]
    fn a_payload_becomes_something_to_draw_or_just_words() {
        use serde_json::json;
        let finding = |kind: &str, payload| row(kind, payload).finding();
        assert_eq!(finding("bearing", json!({"bearing_deg": 90.5, "box_fixed_at": 4})), Finding::Bearing { bearing_deg: 90.5 });
        assert_eq!(
            finding("within_radius", json!({"radius_m": 50.0, "outcome": "fail"})),
            Finding::WithinRadius { radius_m: 50.0, outcome: Some(CheckOutcome::Fail) }
        );
        // An answer from before outcomes were kept still draws its ring.
        assert_eq!(
            finding("within_radius", json!({"radius_m": 50.0})),
            Finding::WithinRadius { radius_m: 50.0, outcome: None }
        );
        assert_eq!(
            finding("temperature", json!({"heats": ["warm", "really_cold"], "total": 4})),
            Finding::Temperature { heats: vec![Heat::Warm, Heat::ReallyCold], total: 4 }
        );
        // Readings from before they had levels are only words now.
        for (kind, payload) in [("temperature", json!({"trail": ["start", "hotter"], "total": 4})), ("swap_hands", json!({})), ("nearest_place", json!([]))] {
            assert_eq!(finding(kind, payload), Finding::Words, "{kind}");
        }
    }

    #[test]
    fn shared_proof_hides_where_a_team_with_the_box_was() {
        let proof = |held_box| {
            let mut row = row("shared_evidence", serde_json::json!({}));
            row.submission_id = Some(7);
            row.recorded = Some("photo".into());
            row.answer = Some(" ".into());
            (row.lat, row.lon, row.accuracy_m, row.held_box) = (Some(-16.9), Some(145.7), Some(8.0), held_box);
            match row.finding() {
                Finding::SharedEvidence(proof) => proof,
                other => panic!("{other:?}"),
            }
        };
        let shown = proof(false);
        assert_eq!(shown.media, Some((7, CaptureMode::Photo)));
        assert_eq!(shown.answer, None);
        assert_eq!(shown.fix.map(|f| f.accuracy_m), Some(8.0));
        assert_eq!(proof(true).fix, None);
    }
}
