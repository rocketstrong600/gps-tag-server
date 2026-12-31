//! The Gamemasters' review queue, with the card each attempt is for.
use super::{asker::vars_at, *};
use crate::{card_table::CardFace, card_view::interpolate_vars, model::CardReview, proving::CARD};
use proof::server::{review::queue, Proof};

/// The attempts at cards in `game`'s queue, oldest first.
pub async fn queued(rules: &dyn CardRules, proof: &Proof, game: i64) -> Result<Vec<CardReview>> {
    let mut tx = proof.flow.pool.begin().await?;
    let mut items = Vec::new();
    for attempt in queue(proof, &mut tx, game).await? {
        if attempt.subject.asked_by != CARD {
            continue;
        }
        let held = Held::load(&mut tx, game, attempt.team_id, attempt.subject.id).await?;
        let holder = rules.holder(&mut tx, game, Some(attempt.sent_at)).await?;
        let pack: String = sqlx::query_scalar(
            "SELECT d.pack_id FROM game_card_instances i
             JOIN game_card_copies c ON c.id = i.copy_id
             JOIN game_cards d ON d.id = c.game_card_id
             WHERE i.id = ?",
        )
        .bind(held.id)
        .fetch_one(&mut *tx)
        .await?;
        // What the Decision Model was asked, with the time it was given.
        let vars = vars_at(&mut tx, &held, game, attempt.sent_at).await?;
        let step = held.card.checkpoints.iter().find(|c| c.id == attempt.subject.step);
        items.push(CardReview {
            card_title: interpolate_vars(&held.card.title, &vars),
            step: step.map(|c| interpolate_vars(&c.label, &vars)),
            face: CardFace::new(pack, held.card, held.vars),
            holder,
            attempt,
        });
    }
    Ok(items)
}
