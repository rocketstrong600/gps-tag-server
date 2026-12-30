//! The Gamemasters' review queue, with the card each attempt is for.
use super::{asker::vars_at, *};
use crate::api::review::ReviewItem;
use card_studio::{card_table::CardFace, card_view::interpolate_vars};
use proof::server::{review::queue, Proof};

/// `game`'s queue, oldest first.
pub async fn queued(proof: &Proof, game: i64) -> Result<Vec<ReviewItem>> {
    let mut tx = proof.flow.pool.begin().await?;
    let mut items = Vec::new();
    for attempt in queue(proof, &mut tx, game).await? {
        let held = Held::load(&mut tx, game, attempt.team_id, attempt.subject.id).await?;
        let (pack, hunted_team_id): (String, Option<i64>) = sqlx::query_as(
            "SELECT d.pack_id,
                (SELECT h.team_id FROM box_holds h
                 WHERE h.game_id = i.game_id AND h.started_at <= ?1
                   AND (h.ended_at IS NULL OR h.ended_at > ?1)
                 ORDER BY h.started_at DESC, h.id DESC LIMIT 1)
             FROM game_card_instances i
             JOIN game_card_copies c ON c.id = i.copy_id
             JOIN game_cards d ON d.id = c.game_card_id
             WHERE i.id = ?2",
        )
        .bind(attempt.sent_at)
        .bind(held.id)
        .fetch_one(&mut *tx)
        .await?;
        // What the Decision Model was asked, with the time it was given.
        let vars = vars_at(&mut tx, &held, game, attempt.sent_at).await?;
        let step = held.card.checkpoints.iter().find(|c| c.id == attempt.subject.step);
        items.push(ReviewItem {
            card_title: interpolate_vars(&held.card.title, &vars),
            step: step.map(|c| interpolate_vars(&c.label, &vars)),
            face: CardFace::new(pack, held.card, held.vars),
            hunted_team_id,
            attempt,
        });
    }
    Ok(items)
}
