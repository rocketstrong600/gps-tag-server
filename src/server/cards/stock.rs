use super::*;
use card_studio::rules::{roll_vars, DeckEntry, MysteryDraw, MysteryOdds, ShopError};
use rand::seq::{IndexedRandom, SliceRandom};
use std::collections::BTreeSet;

use super::{play, waits::Waits};

/// What a backfire could do to the buyer as things stand.
pub(super) struct Buyer<'a> {
    /// Cards already in play on the buyer, by snapshot card.
    under: BTreeSet<i64>,
    /// What would hold a cast on the buyer back.
    waits: Waits<'a>,
    team: i64,
    has_card_to_pass: bool,
}

impl<'a> Buyer<'a> {
    pub(super) async fn load(
        rules: &'a dyn CardRules,
        conn: &mut sqlx::SqliteConnection,
        game: i64,
        team: i64,
    ) -> Result<Self> {
        // A card in play is one of the buyer's, or put another on the buyer's
        // clock (*Not It*) and is held by nobody.
        let under: Vec<i64> = sqlx::query_scalar(
            "SELECT c.game_card_id FROM game_card_instances i
             JOIN game_card_copies c ON c.id = i.copy_id
             WHERE i.game_id = ? AND i.team_id = ? AND i.closed_at IS NULL
             AND c.location = 'active'
             UNION
             SELECT c.game_card_id FROM timed_effects e
             JOIN game_card_instances i ON i.id = e.source_instance_id
             JOIN game_card_copies c ON c.id = i.copy_id
             WHERE e.game_id = ? AND e.target_team_id = ? AND e.status = 'active'",
        )
        .bind(game)
        .bind(team)
        .bind(game)
        .bind(team)
        .fetch_all(&mut *conn)
        .await?;
        let session = Session::load(rules, conn, game).await?;
        Ok(Self {
            under: under.into_iter().collect(),
            waits: Waits::load(conn, &session, team, unix_now()).await?,
            team,
            has_card_to_pass: !play::loose_cards(conn, game, team).await?.is_empty(),
        })
    }

    /// Whether a backfire of `card` could work on the buyer: never the same
    /// card twice, never into a channel that's full or cooling down on the
    /// buyer, never one that waits out the buyer's tag immunity, and only if
    /// what it picks at random exists.
    pub(super) fn can_take(&self, game_card: i64, card: &CardDef) -> bool {
        let Some(picks) = card.backfire_picks() else {
            return false;
        };
        !self.under.contains(&game_card)
            && self.waits.landing(card, self.team).is_none()
            && (!picks.own_card || self.has_card_to_pass)
            && (!picks.other_team || self.waits.has_rival())
    }
}

/// How a team comes by a card it can't see.
pub(super) enum Order {
    Purchase(i64),
    Reward {
        risk_free: bool,
        min: Option<u8>,
        max: Option<u8>,
    },
}

/// Called in the same transaction as the immutable pack snapshot.
pub(crate) async fn deal_tx(rules: &dyn CardRules, tx: &mut Tx<'_>, game: i64, now: i64, rng: &mut StdRng) -> Result<()> {
    sqlx::query(
        "WITH RECURSIVE stock(id,kind,n) AS (
           SELECT id,kind,copies FROM game_cards
           WHERE game_id = ? AND NOT unlimited AND NOT standing
           UNION ALL SELECT id,kind,n-1 FROM stock WHERE n > 1
         )
         INSERT INTO game_card_copies(game_id, game_card_id, kind, location)
         SELECT ?,id,kind,'deck' FROM stock",
    )
    .bind(game)
    .bind(game)
    .execute(&mut **tx)
    .await?;
    deal_standing_tx(tx, game, now).await?;
    let mut teams: Vec<i64> =
        sqlx::query_scalar("SELECT id FROM teams t WHERE game_id = ? AND EXISTS (
                SELECT 1 FROM players p WHERE p.game_id = t.game_id AND p.team_id = t.id AND p.number_confirmed = 1
            ) ORDER BY id")
            .bind(game)
            .fetch_all(&mut **tx)
            .await?;
    teams.shuffle(rng);
    for set in settings::load(tx, game).await? {
        // One round at a time, including when the pack is smaller than the deal.
        'deal: for _ in 0..set.starting {
            for &team in &teams {
                if Turn::new(rules, tx, rng, game, team, now)
                    .draw(set.kind, "deal")
                    .await?
                    .is_none()
                {
                    break 'deal;
                }
            }
        }
    }
    bump(tx, game).await
}

/// Put each standing card the game includes into every team's hand that
/// doesn't hold it yet: at the start, for a team added later and for a card
/// a pack refresh adds. A standing card has no copies in the deck; each team
/// holds one of its own.
pub(crate) async fn deal_standing_tx(tx: &mut Tx<'_>, game: i64, now: i64) -> Result<()> {
    let missing: Vec<(i64, String, i64)> = sqlx::query_as(
        "SELECT g.id, g.kind, t.id FROM game_cards g JOIN teams t ON t.game_id = g.game_id
         WHERE g.game_id = ? AND g.standing
         AND NOT EXISTS (
             SELECT 1 FROM game_card_instances i JOIN game_card_copies c ON c.id = i.copy_id
             WHERE i.team_id = t.id AND i.closed_at IS NULL AND c.game_card_id = g.id AND c.location = 'held'
         )
         ORDER BY g.id, t.id",
    )
    .bind(game)
    .fetch_all(&mut **tx)
    .await?;
    for (card, kind, team) in &missing {
        let copy = sqlx::query(
            "INSERT INTO game_card_copies(game_id, game_card_id, kind, location) VALUES (?, ?, ?, 'held')",
        )
        .bind(game)
        .bind(card)
        .bind(kind)
        .execute(&mut **tx)
        .await?
        .last_insert_rowid();
        sqlx::query(
            "INSERT INTO game_card_instances(game_id, copy_id, team_id, acquired_via, acquired_at)
             VALUES (?, ?, ?, 'deal', ?)",
        )
        .bind(game)
        .bind(copy)
        .bind(team)
        .bind(now)
        .execute(&mut **tx)
        .await?;
    }
    if !missing.is_empty() {
        bump(tx, game).await?;
    }
    Ok(())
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

    async fn refill(&mut self, kind: CardKind) -> Result<()> {
        let moved = sqlx::query(
            "UPDATE game_card_copies SET location = 'deck'
             WHERE game_id = ? AND kind = ? AND location = 'discard'
             AND NOT EXISTS (SELECT 1 FROM game_card_copies WHERE game_id = ? AND kind = ? AND location = 'deck')"
        ).bind(self.game).bind(&kind.id).bind(self.game).bind(&kind.id).execute(&mut **self.tx).await?;
        self.changes.stock |= moved.rows_affected() > 0;
        Ok(())
    }

    /// Each remaining physical copy has the same chance of being drawn.
    pub(super) async fn draw(&mut self, kind: CardKind, via: &str) -> Result<Option<i64>> {
        self.refill(kind).await?;
        let copies: Vec<(i64,i64)> = sqlx::query_as(
            "SELECT id, game_card_id FROM game_card_copies WHERE game_id = ? AND kind = ? AND location = 'deck' ORDER BY id"
        ).bind(self.game).bind(&kind.id).fetch_all(&mut **self.tx).await?;
        let Some(&(copy, definition)) = copies.choose(self.rng) else {
            return Ok(None);
        };
        let card = self.definition(definition).await?;
        self.acquire(copy, &card, via, 0).await.map(Some)
    }

    pub(super) async fn grant_specific(&mut self, id: i64) -> Result<()> {
        let card = self.definition(id).await?;
        if card.standing {
            return Err(ServerFnError::new("Every team already holds this card"));
        }
        if !card.kind.runs_out() {
            return self.new_copy(id, &card, "gm").await.map(|_| ());
        }
        self.refill(card.kind).await?;
        let copy = self.available_copy(id).await?;
        self.acquire(copy, &card, "gm", 0).await?;
        Ok(())
    }

    async fn available_copy(&mut self, definition: i64) -> Result<i64> {
        sqlx::query_scalar("SELECT id FROM game_card_copies WHERE game_id = ? AND game_card_id = ? AND location = 'deck' ORDER BY id LIMIT 1")
            .bind(self.game).bind(definition).fetch_optional(&mut **self.tx).await?
            .ok_or_else(|| ServerFnError::new("No copy of this card is available"))
    }

    /// Give the team a new copy of a card that never runs out.
    pub(super) async fn new_copy(&mut self, id: i64, card: &CardDef, via: &str) -> Result<i64> {
        let copy = sqlx::query("INSERT INTO game_card_copies(game_id,game_card_id,kind,location) VALUES (?,?,?,'held')")
            .bind(self.game).bind(id).bind(&card.kind.id).execute(&mut **self.tx).await?.last_insert_rowid();
        self.acquire(copy, card, via, 0).await
    }

    /// Draw one of `kind` by rarity, as a mystery shop does. The absence of a
    /// grant means a paid shop draw. A reward can narrow the eligible rarity
    /// range without changing the rest of the draw pile.
    pub(super) async fn unseen(
        &mut self,
        kind: CardKind,
        shop: &MysteryOdds,
        role: Role,
        order: Order,
    ) -> Result<Option<i64>> {
        self.refill(kind).await?;
        let (spend, min, max, risk_free, source) = match order {
            Order::Purchase(spend) => (spend, None, None, false, "shop"),
            Order::Reward {
                risk_free,
                min,
                max,
            } => (shop.min_spend(), min, max, risk_free, "reward"),
        };
        let rows: Vec<(i64, String, u32)> = sqlx::query_as(
            "SELECT d.id, d.definition_json, count(*) FROM game_card_copies c
             JOIN game_cards d ON d.id = c.game_card_id
             WHERE c.game_id = ? AND c.kind = ? AND c.location = 'deck'
             AND d.rarity BETWEEN ? AND ? GROUP BY d.id ORDER BY d.id",
        )
        .bind(self.game)
        .bind(&kind.id)
        .bind(min.unwrap_or(1))
        .bind(max.unwrap_or(100))
        .fetch_all(&mut **self.tx)
        .await?;
        let cards = rows
            .into_iter()
            .map(|(id, json, n)| Ok((id, serde_json::from_str::<CardDef>(&json)?, n)))
            .collect::<Result<Vec<_>>>()?;
        let buyer = Buyer::load(self.rules, self.tx, self.game, self.team).await?;
        let deck = cards
            .iter()
            .map(|(id, card, n)| DeckEntry {
                key: (*id, card),
                card,
                copies_left: *n,
                can_hit_buyer: buyer.can_take(*id, card),
            })
            .collect::<Vec<_>>();
        let drawn = if risk_free {
            shop.risk_free().draw(kind, spend, role, &deck, self.rng)
        } else {
            shop.draw(kind, spend, role, &deck, self.rng)
        };
        let (id, card, via) = match drawn {
            Ok(MysteryDraw::Card((id, card))) => (id, card, source),
            Ok(MysteryDraw::Backfire((id, card))) => (id, card, "backfire"),
            Err(ShopError::OutOfStock(_)) => return Ok(None),
            Err(e) => return Err(ServerFnError::new(e)),
        };
        let copy = self.available_copy(id).await?;
        let paid = match order {
            Order::Purchase(spend) => spend,
            Order::Reward { .. } => 0,
        };
        self.acquire(copy, card, via, paid).await.map(Some)
    }

    /// Put `copy` in the team's hand, paying `paid` for it first, so a
    /// backfire's hooks see what the team has left.
    async fn acquire(&mut self, copy: i64, card: &CardDef, via: &str, paid: i64) -> Result<i64> {
        let vars = roll_vars(card, self.rng).map_err(ServerFnError::new)?;
        let backfire = via == "backfire";
        if card.kind.runs_out() {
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
        self.charge(id, paid, &format!("Mystery {}", card.kind.one()), SHOP).await?;
        if backfire {
            // A backfire's own hooks can draw cards that backfire in turn.
            Box::pin(self.backfire(id)).await?;
            self.changes.backfires.push(id);
        }
        self.changes.changed = true;
        Ok(id)
    }
}
