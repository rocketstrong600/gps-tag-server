//! The server's side of a game with cards. [`Cards`] is what it needs to run;
//! the app makes one beside its [`Flow`], keeps it in its own state and
//! provides it as Leptos context.
//!
//! Actions are transactional, and only snapshot rows are read during play. The
//! API supplies a session token, never a price, role, balance or roll.

/// SQL for whether the copy `c` (a `game_card_copies` row) is in its kind's
/// draw pile: the deck, or the discard pile once the deck is out, since the
/// next draw or grant of that kind reshuffles it first (`Stock::refill`). For
/// reads that must agree with what a draw or grant can take. A literal, so
/// queries built with `concat!` stay static SQL.
macro_rules! in_draw_pile {
    () => {
        "c.location = CASE WHEN EXISTS (
            SELECT 1 FROM game_card_copies p
            WHERE p.game_id = c.game_id AND p.kind = c.kind AND p.location = 'deck'
        ) THEN 'deck' ELSE 'discard' END"
    };
}

mod actions;
pub mod asker;
pub mod channels;
pub mod effect;
mod end;
pub mod evidence;
mod in_play;
mod intel;
mod locks;
pub mod log;
mod play;
pub mod prompt;
mod review;
mod rewards;
mod rules;
pub mod settings;
pub mod snapshot;
pub mod spots;
pub mod standing;
pub mod stock;
mod studio;
mod table;
mod waits;

use crate::{
    card_game::card_game,
    card_type::{one_of, sentence_start, CardType},
    events::CardEvent,
    model::{CardSettings, CardTypeSettings},
    role::held_thing,
    rules::{CardGrant, Payout},
    schema::{CardActionSpec, CardDef, CardKind, Role},
};
use leptos::prelude::{use_context, ServerFnError};
use rand::{rngs::StdRng, SeedableRng};
use std::{collections::{BTreeMap, BTreeSet}, fmt, sync::Arc};
use sqlx::{migrate::Migrator, Sqlite, SqlitePool, Transaction};

use flow::{
    events::FlowEvent,
    model::{GameStatus, LedgerCurrency},
    server::{cookies::SESSION_MAX_AGE_SECS, ledger::{self, Entry}, unix_now, Flow},
};
use proof::events::ProofEvent;

use locks::open_lock_row;
pub use locks::{claim_block, handoff_tx, open_lock, Lock};
pub use stock::{deal_standing_tx, deal_tx};
pub use end::{end, end_by_hand, expire_due, games_due, next_due, run_hook, Ending, Hooked};
pub use in_play::{live, Live};
pub use intel::reports;
pub use crate::card_table::PlayRequest;
pub use play::Playing;
pub use play::require_unblocked;
pub use review::queued;
pub use rules::{Areas, CardRules, Found, Message, Session};
pub use prompt::{
    notice, notice_tx, Notice,
};
pub use table::{backfires, catalog, definitions, game_cards, mystery_preview, table};

/// The tables this crate reads and writes. They go after Flow's and Proof's.
pub fn tables() -> Migrator {
    flow::server::tables::of("cards", sqlx::migrate!())
}

pub type Tx<'a> = Transaction<'a, Sqlite>;
pub type Result<T> = std::result::Result<T, ServerFnError>;

/// What the ledger says took cash for a card bought, and for one thrown away.
/// What a card itself gives or takes says the card's type.
pub const SHOP: &str = "shop";
pub const DISCARD: &str = "discard";

/// IDs name game snapshot rows for purchases and grants, draw instances for
/// everything done to a held card. The server function chooses the action.
#[derive(Debug)]
pub enum Action {
    /// Draw one of a type for free.
    Draw(CardKind),
    /// Buy one of a type unseen, at the odds quoted.
    BuyUnseen(crate::card_table::OddsQuote),
    /// Buy a card face up.
    Buy {
        game_card_id: i64,
    },
    Discard {
        instance_id: i64,
    },
    PickMandatory {
        instance_id: i64,
        /// The lock the choice was made for.
        lock_id: i64,
    },
    Grant {
        game_card_id: i64,
    },
    Remove {
        instance_id: i64,
    },
    Approve {
        instance_id: i64,
        checkpoint: Option<String>,
        checkpoint_option: Option<String>,
        completion_option: Option<String>,
    },
    /// Play a card from the hand, with what the game looked up for it.
    Play(PlayRequest, Found),
    /// Press a card with charges again.
    Press {
        instance_id: i64,
        fix: flow::gps::Position,
        found: Found,
    },
    /// Pay to clear a blocker out of the hand.
    ClearBlocker {
        instance_id: i64,
    },
    /// Put away a card that came back with an answer.
    PutAway {
        instance_id: i64,
    },
}

impl Action {
    /// What the game looked up for it.
    pub fn found(&self) -> Option<&Found> {
        match self {
            Self::Play(_, found) | Self::Press { found, .. } => Some(found),
            _ => None,
        }
    }
}

/// Who approved a checkpoint, and the submission that earned it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Approver {
    /// `gm`, `ai`, `gps` or `honor`, as `submissions.decided_by` names them.
    pub by: &'static str,
    pub submission: Option<i64>,
}

impl Approver {
    /// The Gamemaster's Mark complete, with no submission behind it.
    pub const GM: Self = Self {
        by: "gm",
        submission: None,
    };
}

/// Internal receipt for post-commit invalidation and GM feedback. Never forward
/// it to players: deferred actions may contain private pack instructions.
#[derive(Default, Debug)]
pub struct Changes {
    pub changed: bool,
    pub stock: bool,
    pub scores: bool,
    pub effects: bool,
    /// The Gamemasters' review queue gained or lost an entry.
    pub queue: bool,
    pub backfires: Vec<i64>,
    pub shortfalls: Vec<(CardGrant, u16)>,
    pub deferred: Vec<CardActionSpec>,
    /// Messages were queued for phones.
    pub comms: bool,
    /// Effects cards began and ended, in order.
    pub ran: Vec<Ran>,
    /// Other teams whose hands changed.
    pub teams: BTreeSet<i64>,
    /// Teams with new intel reports.
    pub intel: BTreeSet<i64>,
    /// What a play did, in words for the player.
    pub played: Option<String>,
    /// The report of what the play learned, if it learned something.
    pub learned: Option<i64>,
}

/// An effect that began or ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ran {
    Began { id: i64, effect_type: String },
    Ended { id: i64, effect_type: String },
}

/// One team's change in progress.
pub struct Turn<'a, 'db> {
    pub rules: &'a dyn CardRules,
    pub tx: &'a mut Tx<'db>,
    pub rng: &'a mut StdRng,
    pub game: i64,
    pub team: i64,
    pub now: i64,
    pub changes: Changes,
    /// Teams a card has taken cards to do from, settled by `finish`.
    robbed: BTreeSet<i64>,
}

/// A card a team has or had.
pub struct Held {
    pub id: i64,
    pub team: i64,
    copy: i64,
    pub card: CardDef,
    vars: BTreeMap<String, String>,
    location: String,
    closed: Option<String>,
}

/// What the server needs to run a game's cards. Cheap to clone.
#[derive(Clone)]
pub struct Cards {
    pub flow: Flow,
    pub rules: Arc<dyn CardRules>,
    /// Where the packs are kept.
    pub packs_dir: String,
}

/// Give a new game its card types' own numbers, and every pack that's on by
/// default.
pub async fn new_game_tx(tx: &mut Transaction<'_, Sqlite>, game: i64, packs_dir: &str) -> Result<()> {
    settings::store(tx, game, CardKind::all().map(CardTypeSettings::new)).await?;
    Ok(snapshot::seed_default_enabled_packs_tx(tx, game, packs_dir).await?)
}

/// The request's [`Cards`].
pub fn cards() -> Result<Cards> {
    use_context().ok_or_else(|| ServerFnError::new("Cards missing from context"))
}

impl fmt::Debug for Cards {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Cards")
    }
}

impl Cards {
    pub fn new(flow: Flow, rules: impl CardRules, packs_dir: impl Into<String>) -> Self {
        Self { flow, rules: Arc::new(rules), packs_dir: packs_dir.into() }
    }

    /// Tell every viewer what a saved change touched, when no one team made it.
    pub fn publish(&self, game: i64, changes: &Changes) {
        publish_game(&self.flow, &*self.rules, game, changes);
    }

    /// Make one of `team`'s changes, for whoever `token` belongs to, and tell
    /// every viewer.
    pub async fn execute(&self, token: &str, game: i64, team: i64, action: Action) -> Result<Changes> {
        let rng = &mut StdRng::from_os_rng();
        let changes = execute_with_rng(&*self.rules, &self.flow.pool, token, game, team, action, rng).await?;
        publish(&self.flow, &*self.rules, game, team, &changes);
        Ok(changes)
    }

    /// What the game needs from outside the database before `team` plays
    /// `card`, or uses the one it's playing again when there's none.
    pub async fn look_up(&self, game: i64, team: i64, card: Option<&CardDef>) -> Result<Found> {
        self.rules.look_up(&self.flow, game, team, card).await
    }
}

impl Changes {
    /// Fold in what an ending outside any team's turn changed.
    pub fn absorb_ending(&mut self, ending: Changes) {
        self.absorb(None, ending);
    }

    /// Fold in what else changed in the same transaction: another team's
    /// turn (whose hand it changed), or an ending.
    fn absorb(&mut self, team: Option<i64>, other: Changes) {
        match team {
            Some(team) if other.changed => {
                self.teams.insert(team);
            }
            _ => self.changed |= other.changed,
        }
        self.stock |= other.stock;
        self.scores |= other.scores;
        self.effects |= other.effects;
        self.queue |= other.queue;
        self.comms |= other.comms;
        self.backfires.extend(other.backfires);
        self.shortfalls.extend(other.shortfalls);
        self.deferred.extend(other.deferred);
        self.ran.extend(other.ran);
        self.teams.extend(other.teams);
        self.intel.extend(other.intel);
    }
}

/// Tell every viewer what a committed card change by `team` touched.
pub fn publish(flow: &Flow, rules: &dyn CardRules, game: i64, team: i64, changes: &Changes) {
    if changes.changed {
        let event = CardEvent::HandChanged {
            game_id: game,
            team_id: team,
        };
        flow.events.emit_team_and_admins(game, team, event);
    }
    publish_game(flow, rules, game, changes);
}

/// Tell every viewer what a committed change touched, when no one team made
/// it, such as a clock running out.
pub fn publish_game(flow: &Flow, rules: &dyn CardRules, game: i64, changes: &Changes) {
    if changes.scores {
        flow.events
            .emit_game(game, FlowEvent::ScoresChanged { game_id: game });
    }
    for &other in &changes.teams {
        let event = CardEvent::HandChanged {
            game_id: game,
            team_id: other,
        };
        flow.events.emit_team_and_admins(game, other, event);
    }
    for &with in &changes.intel {
        let event = CardEvent::IntelChanged {
            game_id: game,
            team_id: with,
        };
        flow.events.emit_team_and_admins(game, with, event);
    }
    if !changes.deferred.is_empty() || !changes.shortfalls.is_empty() {
        flow.events
            .emit_admins(CardEvent::CardNoticesChanged { game_id: game });
    }
    if changes.queue {
        flow.events
            .emit_admins(ProofEvent::ReviewQueueChanged { game_id: game });
    }
    if changes.stock {
        flow.events
            .emit_game(game, CardEvent::DecksChanged { game_id: game });
    }
    if changes.effects {
        // The GM's live effects feed shows the full backfire and instructions.
        // The same feed leaves out what's working on other teams.
        flow.timers_changed(game);
    }
    rules.changed(flow, game, changes);
}

/// [`Cards::execute`] with its rolls from `rng`, telling nobody.
pub async fn execute_with_rng(
    rules: &dyn CardRules,
    pool: &SqlitePool,
    token: &str,
    game: i64,
    team: i64,
    action: Action,
    rng: &mut StdRng,
) -> Result<Changes> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let now = unix_now();
    let admin = matches!(
        action,
        Action::Grant { .. } | Action::Remove { .. } | Action::Approve { .. }
    );
    let allowed: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM auth_sessions s JOIN teams t ON t.id = ? AND t.game_id = ?
         LEFT JOIN players p ON p.id = s.player_id
         WHERE s.token = ? AND s.is_admin = ? AND s.created_at > ? AND
         (s.is_admin OR (p.game_id = t.game_id AND p.team_id = t.id AND p.number_confirmed = 1)))",
    )
    .bind(team)
    .bind(game)
    .bind(token)
    .bind(admin)
    .bind(now - SESSION_MAX_AGE_SECS)
    .fetch_one(&mut *tx)
    .await?;
    if !allowed {
        return Err(ServerFnError::new("Unauthorized card action"));
    }
    let session = Session::load(rules, &mut tx, game).await?;
    if !session.is_active || session.status != GameStatus::Running {
        return Err(ServerFnError::new(
            "Cards can only change while the active game is running",
        ));
    }
    let settings = settings::load(&mut tx, game).await?;
    let role = session.role_of(team);
    let mut turn = Turn::new(rules, &mut tx, rng, game, team, now);
    use Action::*;
    match action {
        Draw(kind) => {
            if !kind.is_drawn() {
                return Err(ServerFnError::new(format!("{} aren't drawn", kind.plural)));
            }
            turn.capacity(kind, &settings).await?;
            turn.draw(kind, "draw")
                .await?
                .ok_or_else(|| ServerFnError::new(format!("No {} left to draw", kind.many())))?;
        }
        BuyUnseen(quote) => {
            let (kind, spend) = (quote.kind, quote.spend);
            let odds = settings.of(kind).odds.ok_or_else(|| ServerFnError::new("Not bought unseen"))?;
            // The writer lock covers validation, draw and debit. Compare the
            // whole quote, including the team and shop revision, even when
            // two different decks happen to have the same displayed bands.
            if quote != mystery_preview(turn.tx, &session, team, kind, spend).await? {
                return Err(ServerFnError::new(
                    "The shop changed. Check the new odds and tap Draw again.",
                ));
            }
            turn.capacity(kind, &settings).await?;
            if spend < odds.min_spend() {
                return Err(ServerFnError::new(format!("Below the minimum {} price", kind.one())));
            }
            turn.require_cash(spend).await?;
            // The draw pays for the card before a backfire's hooks run.
            turn.unseen(kind, &odds, role, stock::Order::Purchase(spend))
                .await?
                .ok_or_else(|| ServerFnError::new(format!("No {} left to draw", kind.many())))?;
        }
        Buy { game_card_id } => {
            let card = turn.definition(game_card_id).await?;
            let kind = card.kind;
            turn.capacity(kind, &settings).await?;
            if !kind.is_sold() || !card.usable_by(role) {
                return Err(ServerFnError::new(format!("This team cannot buy that {}", kind.one())));
            }
            let price = card
                .economy
                .as_ref()
                .and_then(|e| e.cost_cash)
                .filter(|n| *n >= 0)
                .ok_or_else(|| ServerFnError::new(format!("Missing {} price", kind.one())))?;
            turn.require_cash(price).await?;
            let id = turn.new_copy(game_card_id, &card, "shop").await?;
            turn.charge(id, price, &kind.name, SHOP)
                .await?;
        }
        PickMandatory { instance_id, lock_id } => turn.pick(instance_id, lock_id).await?,
        Discard { instance_id } => {
            turn.discard(instance_id, &settings).await?
        }
        Grant { game_card_id } => turn.grant_specific(game_card_id).await?,
        Remove { instance_id } => turn.remove(instance_id).await?,
        Play(request, found) => turn.play(&request, &found, role).await?,
        Press { instance_id, fix, found } => rules.press(&mut turn, instance_id, fix, &found).await?,
        ClearBlocker { instance_id } => turn.clear_blocker(instance_id).await?,
        PutAway { instance_id } => turn.put_away(instance_id).await?,
        Approve {
            instance_id,
            checkpoint,
            checkpoint_option,
            completion_option,
        } => {
            turn.approve(
                instance_id,
                checkpoint.as_deref(),
                checkpoint_option.as_deref(),
                completion_option.as_deref(),
                Approver::GM,
                &settings,
                role,
            )
            .await?;
        }
    }
    let changes = turn.finish().await?;
    if changes.changed {
        bump(&mut tx, game).await?;
    }
    tx.commit().await?;
    Ok(changes)
}

/// The ids of the game's card types like this, as JSON for a query to match
/// with `kind IN (SELECT value FROM json_each(?))`.
fn kinds_like(like: impl Fn(&CardType) -> bool) -> String {
    let ids: Vec<_> = CardKind::all().filter(|kind| like(kind)).map(|kind| &kind.card_type().id).collect();
    serde_json::json!(ids).to_string()
}

/// The type whose places in the hand a blocker fills: the first a team has to
/// do.
fn blocked_kind() -> Option<CardKind> {
    CardKind::first(CardType::is_proved)
}

/// Mark every team's table as changed, so a reply read before this write can't
/// replace one read after it.
pub async fn bump(conn: &mut sqlx::SqliteConnection, game: i64) -> Result<()> {
    sqlx::query("UPDATE game_sessions SET card_revision = card_revision + 1 WHERE id = ?")
        .bind(game)
        .execute(conn)
        .await?;
    Ok(())
}

impl<'a, 'db> Turn<'a, 'db> {
    fn new(rules: &'a dyn CardRules, tx: &'a mut Tx<'db>, rng: &'a mut StdRng, game: i64, team: i64, now: i64) -> Self {
        Self {
            rules,
            tx,
            rng,
            game,
            team,
            now,
            changes: Changes::default(),
            robbed: BTreeSet::new(),
        }
    }

    /// What the turn changed, once each team it took cards to do from has one
    /// to do. That waits until now because the turn may yet deal them more.
    async fn finish(mut self) -> Result<Changes> {
        for team in std::mem::take(&mut self.robbed) {
            self.repick(team).await?;
        }
        Ok(self.changes)
    }

    pub async fn held(&mut self, id: i64) -> Result<Held> {
        Held::load(self.tx, self.game, self.team, id).await
    }

    /// Take a card out of its hand and out of play.
    async fn close(&mut self, held: &Held, reason: &str) -> Result<()> {
        self.close_instance(held, reason).await?;
        // A standing card's played copy is its own, so it isn't stock either.
        let location = if held.card.kind.runs_out() && !held.card.standing {
            "discard"
        } else {
            "spent"
        };
        // Another card it put on someone's clock keeps the copy in play until
        // that ends (`settle_source_card`).
        sqlx::query(
            "UPDATE game_card_copies SET location = CASE WHEN EXISTS (
                 SELECT 1 FROM timed_effects e JOIN game_card_instances i ON i.id = e.source_instance_id
                 WHERE e.status = 'active' AND i.copy_id = game_card_copies.id) THEN 'active' ELSE ? END
             WHERE id = ?",
        )
        .bind(location)
        .bind(held.copy)
        .execute(&mut **self.tx)
        .await?;
        self.changes.stock |= location == "discard";
        Ok(())
    }

    /// Close a card's instance in its hand, leaving its copy where it is.
    async fn close_instance(&mut self, held: &Held, reason: &str) -> Result<()> {
        // Closing cancels the card's open attempts (`close_card_submissions`),
        // so the queue loses any it holds.
        let queued: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM submissions
             WHERE asked_by = 'card' AND subject_id = ? AND status IN ('needs_review', 'appealed'))",
        )
        .bind(held.id)
        .fetch_one(&mut **self.tx)
        .await?;
        self.changes.queue |= queued;
        let rows = sqlx::query(
            "UPDATE game_card_instances SET closed_at = ?, closed_reason = ?
            WHERE id = ? AND game_id = ? AND team_id = ? AND closed_at IS NULL",
        )
        .bind(self.now)
        .bind(reason)
        .bind(held.id)
        .bind(self.game)
        .bind(held.team)
        .execute(&mut **self.tx)
        .await?
        .rows_affected();
        if rows != 1 {
            return Err(ServerFnError::new("Card already left the hand"));
        }
        self.changes.changed = true;
        if held.team != self.team {
            self.changes.teams.insert(held.team);
        }
        Ok(())
    }

    async fn session(&mut self) -> Result<Session<'a>> {
        Session::load(self.rules, self.tx, self.game).await
    }

    async fn role(&mut self) -> Result<Role> {
        Ok(self.session().await?.role_of(self.team))
    }

    /// Every playing team in `role`.
    async fn teams_in(&mut self, role: Role) -> Result<Vec<i64>> {
        let session = self.session().await?;
        let mut teams = play::playing_teams(self.tx, self.game).await?;
        teams.retain(|&team| session.role_of(team) == role);
        Ok(teams)
    }

    async fn capacity(&mut self, kind: CardKind, settings: &CardSettings) -> Result<()> {
        let Some(limit) = settings.of(kind).hand_limit else { return Ok(()) };
        let count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM game_card_instances i JOIN game_card_copies c ON c.id = i.copy_id
             JOIN game_cards g ON g.id = c.game_card_id
             WHERE i.game_id = ? AND i.team_id = ? AND i.closed_at IS NULL AND c.kind = ? AND c.location = 'held'
             AND NOT g.standing"
        ).bind(self.game).bind(self.team).bind(&kind.id).fetch_one(&mut **self.tx).await?;
        let blockers: i64 = match blocked_kind() == Some(kind) {
            true => sqlx::query_scalar(
                "SELECT count(*) FROM timed_effects WHERE game_id = ? AND target_team_id = ?
                 AND status = 'active' AND effect_type = ?",
            )
            .bind(self.game)
            .bind(self.team)
            .bind(effect::BLOCKER)
            .fetch_one(&mut **self.tx)
            .await?,
            false => 0,
        };
        if count + blockers >= limit {
            return Err(ServerFnError::new("Hand limit reached"));
        }
        Ok(())
    }

    async fn require_cash(&mut self, price: i64) -> Result<()> {
        let cash: i64 = sqlx::query_scalar(
            "SELECT coalesce(sum(delta),0) FROM team_ledger WHERE game_id = ? AND team_id = ? AND currency = 'cash'"
        ).bind(self.game).bind(self.team).fetch_one(&mut **self.tx).await?;
        if price > 0 && cash < price {
            return Err(ServerFnError::new("Not enough cash"));
        }
        Ok(())
    }

    async fn charge(
        &mut self,
        id: i64,
        price: i64,
        label: &str,
        source: &str,
    ) -> Result<()> {
        match price {
            0 => Ok(()),
            _ => self.record(self.team, LedgerCurrency::Cash, -price, label, source, id).await,
        }
    }

    /// Give or take cash or score for card `id`.
    async fn record(
        &mut self,
        team: i64,
        currency: LedgerCurrency,
        delta: i64,
        reason: &str,
        source: &str,
        id: i64,
    ) -> Result<()> {
        let (game, source_id, now) = (self.game, Some(id), self.now);
        let entry = Entry { game, team, currency, delta, reason, source, source_id, now };
        match currency {
            LedgerCurrency::Cash => {
                ledger::record(self.tx, entry).await?;
            }
            LedgerCurrency::Score => {
                ledger::change_score(self.rules, self.tx, entry).await?;
            }
        }
        self.changes.scores = true;
        Ok(())
    }
}

/// Card `id`, if it's in `team`'s hand or in play.
pub async fn in_hand(conn: &mut sqlx::SqliteConnection, game: i64, team: i64, id: i64) -> Result<Option<CardDef>> {
    let json: Option<String> = sqlx::query_scalar(
        "SELECT d.definition_json FROM game_card_instances i
         JOIN game_card_copies c ON c.id = i.copy_id JOIN game_cards d ON d.id = c.game_card_id
         WHERE i.game_id = ? AND i.team_id = ? AND i.id = ? AND i.closed_at IS NULL",
    )
    .bind(game)
    .bind(team)
    .bind(id)
    .fetch_optional(conn)
    .await?;
    Ok(json.map(|json| serde_json::from_str(&json)).transpose()?)
}

impl Held {
    async fn load(
        conn: &mut sqlx::SqliteConnection,
        game: i64,
        team: i64,
        id: i64,
    ) -> Result<Self> {
        let (copy, location, json, vars, closed): (i64, String, String, String, Option<String>) = sqlx::query_as(
            "SELECT c.id, c.location, d.definition_json, i.vars_json, i.closed_reason
             FROM game_card_instances i JOIN game_card_copies c ON i.copy_id = c.id
             JOIN game_cards d ON c.game_card_id = d.id
             WHERE i.game_id = ? AND i.team_id = ? AND i.id = ?",
        )
        .bind(game)
        .bind(team)
        .bind(id)
        .fetch_optional(conn)
        .await?
        .ok_or_else(|| ServerFnError::new("Card not found in this hand"))?;
        Ok(Self {
            id,
            team,
            copy,
            location,
            card: serde_json::from_str(&json)?,
            vars: serde_json::from_str(&vars)?,
            closed,
        })
    }

    /// A card in the hand for the team to do.
    fn require_to_do(&self) -> Result<()> {
        if self.closed.is_some() || self.location != "held" || !self.card.kind.is_proved() {
            return Err(ServerFnError::new(format!("Expected a held {}", one_of(CardType::is_proved))));
        }
        Ok(())
    }

    /// A card the team could still play. One in play on the team isn't its to
    /// throw away, nor is one that every team holds all game.
    fn require_unplayed(&self) -> Result<()> {
        if self.closed.is_some() || self.location != "held" || !self.card.kind.is_played() || self.card.standing {
            return Err(ServerFnError::new(format!("Expected a {} to play", self.card.kind.one())));
        }
        Ok(())
    }
}
