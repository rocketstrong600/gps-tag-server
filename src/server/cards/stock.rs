use super::*;
use card_studio::{
    card_view::interpolate_vars,
    rules::{roll_vars, CurseDraw, DeckEntry, ShopError},
    schema::CardEffectSpec,
};
use rand::seq::{IndexedRandom, SliceRandom};

pub(super) enum CurseOrder {
    Purchase(i64),
    Reward {
        risk_free: bool,
        min: Option<u8>,
        max: Option<u8>,
    },
}

/// Called in the same transaction as the immutable pack snapshot.
pub(crate) async fn deal_tx(tx: &mut Tx<'_>, game: i64, now: i64, rng: &mut StdRng) -> Result<()> {
    sqlx::query(
        "WITH RECURSIVE stock(id,kind,n) AS (
           SELECT id,kind,copies FROM game_cards WHERE game_id = ? AND kind IN ('challenge','curse')
           UNION ALL SELECT id,kind,n-1 FROM stock WHERE n > 1
         )
         INSERT INTO game_card_copies(game_id, game_card_id, kind, location)
         SELECT ?,id,kind,'deck' FROM stock",
    )
    .bind(game)
    .bind(game)
    .execute(&mut **tx)
    .await?;
    let count: i64 =
        sqlx::query_scalar("SELECT starting_challenges FROM game_sessions WHERE id = ?")
            .bind(game)
            .fetch_one(&mut **tx)
            .await?;
    let mut teams: Vec<i64> =
        sqlx::query_scalar("SELECT id FROM teams t WHERE game_id = ? AND EXISTS (
                SELECT 1 FROM players p WHERE p.game_id = t.game_id AND p.team_id = t.id AND p.number_confirmed = 1
            ) ORDER BY id")
            .bind(game)
            .fetch_all(&mut **tx)
            .await?;
    teams.shuffle(rng);
    // One round at a time, including when the pack is smaller than the deal.
    'deal: for _ in 0..count {
        for &team in &teams {
            if Turn::new(tx, rng, game, team, now)
                .draw("challenge", "deal")
                .await?
                .is_none()
            {
                break 'deal;
            }
        }
    }
    bump(tx, game).await
}

impl Turn<'_, '_> {
    pub(super) async fn definition(&mut self, id: i64) -> Result<CardDef> {
        let json: String = sqlx::query_scalar(
            "SELECT definition_json FROM game_cards WHERE game_id = ? AND id = ?",
        )
        .bind(self.game)
        .bind(id)
        .fetch_optional(&mut **self.tx)
        .await?
        .ok_or_else(|| ServerFnError::new("Unknown game card"))?;
        Ok(serde_json::from_str(&json)?)
    }

    async fn refill(&mut self, kind: &str) -> Result<()> {
        let moved = sqlx::query(
            "UPDATE game_card_copies SET location = 'deck'
             WHERE game_id = ? AND kind = ? AND location = 'discard'
             AND NOT EXISTS (SELECT 1 FROM game_card_copies WHERE game_id = ? AND kind = ? AND location = 'deck')"
        ).bind(self.game).bind(kind).bind(self.game).bind(kind).execute(&mut **self.tx).await?;
        self.changes.stock |= moved.rows_affected() > 0;
        Ok(())
    }

    /// Each remaining physical copy has the same chance of being drawn.
    pub(super) async fn draw(&mut self, kind: &str, via: &str) -> Result<Option<i64>> {
        self.refill(kind).await?;
        let copies: Vec<(i64,i64)> = sqlx::query_as(
            "SELECT id, game_card_id FROM game_card_copies WHERE game_id = ? AND kind = ? AND location = 'deck' ORDER BY id"
        ).bind(self.game).bind(kind).fetch_all(&mut **self.tx).await?;
        let Some(&(copy, definition)) = copies.choose(self.rng) else {
            return Ok(None);
        };
        let card = self.definition(definition).await?;
        self.acquire(copy, &card, via).await.map(Some)
    }

    pub(super) async fn grant_specific(&mut self, id: i64) -> Result<()> {
        let card = self.definition(id).await?;
        let kind = match card.kind {
            CardKind::Powerup => return self.power(id, &card, "gm").await.map(|_| ()),
            CardKind::Challenge => "challenge",
            CardKind::Curse => "curse",
        };
        self.refill(kind).await?;
        let copy = self.available_copy(id).await?;
        self.acquire(copy, &card, "gm").await?;
        Ok(())
    }

    async fn available_copy(&mut self, definition: i64) -> Result<i64> {
        sqlx::query_scalar("SELECT id FROM game_card_copies WHERE game_id = ? AND game_card_id = ? AND location = 'deck' ORDER BY id LIMIT 1")
            .bind(self.game).bind(definition).fetch_optional(&mut **self.tx).await?
            .ok_or_else(|| ServerFnError::new("No copy of this card is available"))
    }

    pub(super) async fn power(&mut self, id: i64, card: &CardDef, via: &str) -> Result<i64> {
        let copy = sqlx::query("INSERT INTO game_card_copies(game_id,game_card_id,kind,location) VALUES (?,?,'powerup','held')")
            .bind(self.game).bind(id).execute(&mut **self.tx).await?.last_insert_rowid();
        self.acquire(copy, card, via).await
    }

    /// The absence of a grant means a paid shop draw. A reward can narrow
    /// the eligible rarity range without changing the rest of the draw pile.
    pub(super) async fn curse(
        &mut self,
        shop: ShopSettings,
        role: TeamRole,
        order: CurseOrder,
    ) -> Result<Option<i64>> {
        self.refill("curse").await?;
        let (spend, min, max, risk_free, source) = match order {
            CurseOrder::Purchase(spend) => (spend, None, None, false, "shop"),
            CurseOrder::Reward {
                risk_free,
                min,
                max,
            } => (shop.min_curse_cost, min, max, risk_free, "reward"),
        };
        let rows: Vec<(i64, String, u32)> = sqlx::query_as(
            "SELECT d.id, d.definition_json, count(*) FROM game_card_copies c
             JOIN game_cards d ON d.id = c.game_card_id
             WHERE c.game_id = ? AND c.kind = 'curse' AND c.location = 'deck'
             AND d.rarity BETWEEN ? AND ? GROUP BY d.id ORDER BY d.id",
        )
        .bind(self.game)
        .bind(min.unwrap_or(1))
        .bind(max.unwrap_or(100))
        .fetch_all(&mut **self.tx)
        .await?;
        let cards = rows
            .into_iter()
            .map(|(id, json, n)| Ok((id, serde_json::from_str::<CardDef>(&json)?, n)))
            .collect::<Result<Vec<_>>>()?;
        let deck = cards
            .iter()
            .map(|(id, card, n)| DeckEntry {
                key: (*id, card),
                card,
                copies_left: *n,
            })
            .collect::<Vec<_>>();
        let shop = if risk_free { shop.risk_free() } else { shop };
        let (id, card, via) = match shop.draw_curse(spend, role, &deck, self.rng) {
            Ok(CurseDraw::Curse((id, card))) => (id, card, source),
            Ok(CurseDraw::Backfire((id, card))) => (id, card, "backfire"),
            Err(ShopError::OutOfStock) => return Ok(None),
            Err(e) => return Err(ServerFnError::new(e)),
        };
        let copy = self.available_copy(id).await?;
        self.acquire(copy, card, via).await.map(Some)
    }

    async fn acquire(&mut self, copy: i64, card: &CardDef, via: &str) -> Result<i64> {
        let vars = roll_vars(card, self.rng).map_err(ServerFnError::new)?;
        let backfire = via == "backfire";
        if card.kind != CardKind::Powerup {
            let updated = sqlx::query("UPDATE game_card_copies SET location = ? WHERE id = ? AND game_id = ? AND location = 'deck'")
                .bind(if backfire { "active" } else { "held" }).bind(copy).bind(self.game)
                .execute(&mut **self.tx).await?;
            if updated.rows_affected() != 1 {
                return Err(ServerFnError::new("Card no longer available"));
            }
            self.changes.stock = true;
        }
        let id = sqlx::query(
            "INSERT INTO game_card_instances(game_id,copy_id,team_id,vars_json,acquired_via,acquired_at)
             VALUES (?,?,?,?,?,?)"
        ).bind(self.game).bind(copy).bind(self.team).bind(serde_json::to_string(&vars)?)
            .bind(via).bind(self.now).execute(&mut **self.tx).await?.last_insert_rowid();
        if backfire {
            let duration = duration(card);
            let mut terms = card_studio::card_table::effect_details(card);
            if let Some(secs) = card.deadline_secs() {
                terms.push(format!(
                    "GM to time {secs} s from delivery of the proof request."
                ));
            }
            let consequence = (!terms.is_empty()).then(|| terms.join(". "));
            sqlx::query(
                "INSERT INTO timed_effects(game_id,card_instance_id,kind,effect_type,label,instructions,
                 consequence,channel_key,target_team_id,duration_secs,remaining_secs,started_at,created_at)
                 VALUES (?,?,'curse','backfire',?,?,?,?,?,?,?,?,?)"
            ).bind(self.game).bind(id).bind(&card.title).bind(interpolate_vars(&card.body,&vars))
                .bind(consequence).bind(&card.channel).bind(self.team).bind(duration).bind(duration)
                .bind((duration > 0).then_some(self.now)).bind(self.now).execute(&mut **self.tx).await?;
            self.changes.effects = true;
            self.changes.backfires.push(id);
        }
        self.changes.changed = true;
        Ok(id)
    }
}

/// Until the effect engine lands, the GM enforces one card for the lifetime
/// of its longest clock. A card without a clock waits for manual resolution.
fn duration(card: &CardDef) -> i64 {
    use CardEffectSpec::*;
    card.effects
        .iter()
        .filter_map(|effect| match *effect {
            BoxFragile {
                warmup_secs,
                duration_secs,
                ..
            }
            | BoxDontMove {
                warmup_secs,
                duration_secs,
                ..
            }
            | BoxSpeedLimit {
                warmup_secs,
                duration_secs,
                ..
            } => Some(i64::from(warmup_secs) + i64::from(duration_secs)),
            BoxProjection { duration_secs, .. }
            | BoxDecoy { duration_secs, .. }
            | Bearing { duration_secs }
            | Lethargy { duration_secs }
            | Stranded { duration_secs } => Some(i64::from(duration_secs)),
            _ => None,
        })
        // Proof deadlines start on delivery, which M4 cannot yet observe.
        .max()
        .unwrap_or(0)
}
