//! The data a card table renders. The server builds these from the database
//! and sends them to the client as they are; the Card Lab builds them from its
//! local samples. Fields added later take `#[serde(default)]`, so older
//! payloads keep deserializing.
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use flow::gps::Position;

use crate::{
    card_motion::Arrival,
    card_type::{one_of, CardKind, CardType, Source},
    card_view::resolve_asset_url,
    rules::{MysteryOdds, OddsBands},
    schema::{
        CaptureMode, CardDef, CardTemplateDef, ChannelDef, CheckpointMode, LoadedPack,
        PackFontDef, SINGLE_STEP_CHECKPOINT,
    },
};

/// A mystery buy's odds for one spend, quoted against the live deck at one
/// shop revision. The shop shows a quote, and lets the team buy, only while
/// both still match, so a slider move or a deck change never shows old odds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OddsQuote {
    pub team_id: i64,
    pub kind: CardKind,
    pub spend: i64,
    pub revision: u64,
    /// `None` when nothing is left to draw.
    pub odds: Option<OddsBands>,
}

/// One draw of a card. A copy reshuffled into the deck comes back as a new
/// instance, with fresh vars and no progress.
pub type InstanceId = i64;

/// Everything needed to draw a game's faces. It changes only when the
/// Gamemaster refreshes a running game's packs.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CardCatalog {
    pub packs: BTreeMap<String, PackStyle>,
    /// The artwork on top of each pile whose cards are unseen.
    pub backs: BTreeMap<CardKind, String>,
}

impl CardCatalog {
    /// Whether the catalog has the artwork `face` is printed on.
    pub fn draws(&self, face: &CardFace) -> bool {
        self.style(&face.pack_id)
            .is_some_and(|style| style.templates.contains_key(&face.card().template))
    }

    /// Prefer the template named after a pile's type, then a template in use by that kind.
    pub fn from_pack(pack: &LoadedPack, asset_base_url: Option<String>) -> Self {
        let id = pack.manifest.pack.id.clone();
        let style = PackStyle {
            asset_base_url,
            fonts: pack.manifest.fonts.clone(),
            channels: pack.manifest.effective_channels(),
            templates: pack.manifest.templates.clone(),
        };
        let back = |kind: CardKind| {
            style
                .back_url(&id, &kind.id)
                .or_else(|| {
                    pack.cards
                        .iter()
                        .filter(|c| c.kind == kind)
                        .find_map(|c| style.back_url(&id, &c.template))
                })
                .or_else(|| style.back_url(&id, &format!("{}_default", kind.id)))
                .unwrap_or_default()
        };
        let backs = CardKind::all()
            .filter(|kind| kind.has_pile())
            .map(|kind| (kind, back(kind)))
            .collect();
        Self {
            packs: BTreeMap::from([(id, style)]),
            backs,
        }
    }

    pub fn style(&self, pack_id: &str) -> Option<&PackStyle> {
        self.packs.get(pack_id)
    }
}

/// How one pack's cards are drawn.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PackStyle {
    /// Where the pack's `assets/` folder is served; `None` uses the Card
    /// Studio's pack asset route.
    pub asset_base_url: Option<String>,
    pub fonts: BTreeMap<String, PackFontDef>,
    /// Built-in channels merged with the pack's own.
    pub channels: BTreeMap<String, ChannelDef>,
    pub templates: BTreeMap<String, CardTemplateDef>,
}

impl PackStyle {
    pub fn back_url(&self, pack_id: &str, template: &str) -> Option<String> {
        let template = self.templates.get(template)?;
        Some(resolve_asset_url(
            pack_id,
            &template.back_image,
            self.asset_base_url.as_deref(),
        ))
    }
}

pub use super::face::*;

/// How the fan lays out the hand. Only the viewer's view changes; the server
/// keeps cards in the order they were dealt.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HandOrder {
    /// The order the cards reached the hand, with the cards every team
    /// always holds at the end.
    #[default]
    Dealt,
    /// In the order the game lists its types, each in dealt order.
    Type,
}

impl HandOrder {
    pub const ALL: [Self; 2] = [Self::Dealt, Self::Type];

    /// The other order.
    pub fn flipped(self) -> Self {
        match self {
            Self::Dealt => Self::Type,
            Self::Type => Self::Dealt,
        }
    }

    /// The name a device stores the choice under.
    pub fn key(self) -> &'static str {
        match self {
            Self::Dealt => "dealt",
            Self::Type => "type",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|order| order.key() == key)
    }
}

/// How a team stands with one of the game's types: its pile or shop on the
/// table, and the game's numbers for it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Supply {
    pub kind: CardKind,
    /// How many places in the hand the team's cards of the type take up.
    pub held: u32,
    /// How many there are. `None` means no hand limit.
    #[serde(default)]
    pub limit: Option<u32>,
    /// Cards left to draw, or `None` for a type that never runs out.
    #[serde(default)]
    pub left: Option<u32>,
    /// What throwing one away costs, or `None` when they can't be thrown away.
    #[serde(default)]
    pub discard_fee: Option<i64>,
    /// The effect that stops the team using these, while it runs.
    #[serde(default)]
    pub blocked: Option<String>,
    /// What each spend is worth, for a mystery type.
    #[serde(default)]
    pub odds: Option<MysteryOdds>,
    /// What's for sale face up.
    #[serde(default)]
    pub offers: Vec<ShopOffer>,
}

impl Supply {
    /// None held and none left, with the numbers the type starts a game with.
    pub fn new(kind: CardKind) -> Self {
        Self {
            kind,
            held: 0,
            limit: kind.hand_limit.and_then(|n| n.try_into().ok()),
            left: kind.runs_out().then_some(0),
            discard_fee: kind.discard_fee,
            blocked: None,
            odds: kind.odds.clone(),
            offers: Vec::new(),
        }
    }

    pub fn state(&self) -> PileState {
        if self.left == Some(0) {
            PileState::Empty
        } else if self.limit.is_some_and(|limit| self.held >= limit) {
            PileState::AtLimit
        } else {
            PileState::Ready
        }
    }

    /// The count against the limit, such as `3/5`.
    pub fn count(&self) -> String {
        match self.limit {
            Some(limit) => format!("{}/{limit}", self.held),
            None => self.held.to_string(),
        }
    }

    /// The same for a screen reader: "3 of 5".
    pub fn spoken_count(&self) -> String {
        match self.limit {
            Some(limit) => format!("{} of {limit}", self.held),
            None => self.held.to_string(),
        }
    }

    /// The least and the most a mystery buy can cost.
    pub fn spends(&self) -> (i64, i64) {
        self.odds.as_ref().map_or((0, 0), |odds| (odds.min_spend(), odds.max_spend()))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PileState {
    Ready,
    AtLimit,
    Empty,
}

/// A card for sale face up. It never runs out.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ShopOffer {
    pub card_id: String,
    pub face: CardFace,
    pub price: i64,
}

/// One team's cards, piles and shops.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TableState {
    /// Bumped by every write to the team's table. A client ignores a response
    /// older than the state it shows.
    #[serde(default)]
    pub revision: u64,
    #[serde(default)]
    pub shop_revision: u64,
    pub cards: Vec<TableCard>,
    /// One for each of the game's types, in its order.
    #[serde(default = "no_supplies")]
    pub supplies: Vec<Supply>,
    /// A mandatory card blocking the team's claims.
    #[serde(default)]
    pub claim_lock: Option<ClaimLock>,
    /// An active card that stops this team from claiming what the
    /// holder has until it's completed or cleared.
    #[serde(default)]
    pub claim_blocked_by: Option<InstanceId>,
}

fn no_supplies() -> Vec<Supply> {
    CardKind::all().map(Supply::new).collect()
}

/// An empty hand and empty piles.
impl Default for TableState {
    fn default() -> Self {
        Self {
            revision: 0,
            shop_revision: 0,
            cards: Vec::new(),
            supplies: no_supplies(),
            claim_lock: None,
            claim_blocked_by: None,
        }
    }
}

impl TableState {
    /// Whether this state may replace `current`. An action's reply and a
    /// refresh can each arrive after a newer state, which they must not undo.
    pub fn supersedes(&self, current: &Self) -> bool {
        self.revision >= current.revision
    }

    /// The table's pile or shop of `kind`, and its numbers.
    pub fn supply(&self, kind: CardKind) -> Supply {
        self.supplies.iter().find(|s| s.kind == kind).cloned().unwrap_or_else(|| Supply::new(kind))
    }

    /// The same, to change.
    pub fn supply_mut(&mut self, kind: CardKind) -> &mut Supply {
        let at = self.supplies.iter().position(|s| s.kind == kind).unwrap_or_else(|| {
            self.supplies.push(Supply::new(kind));
            self.supplies.len() - 1
        });
        &mut self.supplies[at]
    }

    pub fn card(&self, id: InstanceId) -> Option<&TableCard> {
        self.cards.iter().find(|c| c.instance_id == id)
    }

    pub fn ids(&self) -> Vec<InstanceId> {
        self.cards.iter().map(|c| c.instance_id).collect()
    }

    /// The hand's cards in `order`. By type, the cards another team's play put
    /// on the holder (the ones in effect, and what they force) lead their
    /// type. Sorting is stable, so each group keeps the order its cards were
    /// dealt in.
    pub fn ordered_ids(&self, order: HandOrder) -> Vec<InstanceId> {
        let mut cards: Vec<&TableCard> = self.cards.iter().collect();
        cards.sort_by_key(|c| {
            let by_type = order == HandOrder::Type;
            let forced = c.status.seal.as_ref().is_some_and(|s| s.kind.is_hostile());
            // Every team has one, so it never stands ahead of a team's own.
            let standing = c.face.card().standing && c.status.seal.is_none();
            (by_type.then_some(c.face.card().kind), by_type && !forced, standing)
        });
        cards.into_iter().map(|c| c.instance_id).collect()
    }

    /// A held card for a screen reader: what it says, and everything the table
    /// marks on it.
    pub fn spoken(&self, id: InstanceId, now: i64) -> String {
        let Some(held) = self.card(id) else {
            return String::new();
        };
        let (card, status) = (&held.face.card, &held.status);
        let mut text = format!("{}. {} {}", card.title, card.body, card.badge.as_deref().unwrap_or_default());
        let mut add = |part: String| {
            text.push_str(". ");
            text.push_str(&part);
        };
        if let Some(dest) = &status.destination {
            add(format!("Destination: {}", dest.label()));
        }
        if let Some(seal) = &status.seal {
            add(seal.kind.spoken(card.kind));
            add(match seal.countdown.remaining(now) {
                Some(secs) => format!("{} remaining", format_duration(secs)),
                None => seal.countdown.text(now),
            });
        }
        if held.returned() {
            add("Back with an answer".into());
        }
        if self.is_claim_lock(id) {
            add("Mandatory".into());
        }
        for attempt in status.attempts.values().filter(|a| !matches!(a.stage, AttemptStage::Approved { .. })) {
            add(attempt.stage.label().into());
        }
        if let Some(block) = status.block(now) {
            add(block.message(now));
        }
        if !card.checkpoints.is_empty() {
            let done = status.checkpoints.values().filter(|&&state| state == CheckpointState::Approved).count();
            add(format!("{done} of {} checkpoints", card.checkpoints.len()));
        }
        text
    }

    /// Whether this card is the one the team has to finish before claiming.
    pub fn is_claim_lock(&self, id: InstanceId) -> bool {
        self.claim_lock
            .as_ref()
            .is_some_and(|lock| lock.instance_id == Some(id))
    }

    /// The team must choose a mandatory challenge before it can claim again.
    pub fn pick_pending(&self) -> bool {
        matches!(self.claim_lock, Some(ClaimLock { instance_id: None, .. }))
    }

    /// What throwing this card away costs now, or `None` if it can't go: only
    /// a card to play that the team hasn't, or one to do that it doesn't have
    /// to, and that never while a mandatory pick is pending.
    pub fn discard_price(&self, id: InstanceId) -> Option<i64> {
        let card = self.card(id)?;
        let kind = card.face.card.kind;
        let fee = self.supply(kind).discard_fee?;
        if kind.is_played() {
            let unplayed = !card.face.card.standing && card.status.seal.is_none() && card.status.in_play.is_none();
            return unplayed.then_some(fee);
        }
        let assigned = card
            .status
            .seal
            .as_ref()
            .is_some_and(|seal| matches!(seal.kind, SealKind::Assigned { .. }));
        let free = !assigned
            && !self.is_claim_lock(id)
            && !self.pick_pending();
        free.then_some(fee)
    }

    /// The cards the team can choose its mandatory one from: any it holds that
    /// is done by proving it, even one on the clock.
    pub fn pickable(&self) -> Vec<InstanceId> {
        self.cards
            .iter()
            .filter(|c| c.face.card.kind.is_proved())
            .map(|c| c.instance_id)
            .collect()
    }

    /// The team's cards a play can hand over: none it has to do itself.
    pub fn passable(&self) -> Vec<InstanceId> {
        self.cards
            .iter()
            .filter(|c| {
                c.face.card.kind.can_pass && c.status.seal.is_none() && !self.is_claim_lock(c.instance_id)
            })
            .map(|c| c.instance_id)
            .collect()
    }

    /// Whether the held card `id` can be played from the hand at `now`:
    /// `None` for a card that isn't played (one that's proved, or already in
    /// play), else why it can't go now. A card that came back with an answer
    /// goes the same way, to the trash.
    pub fn play_check(&self, id: InstanceId, now: i64) -> Option<Result<(), PlayBlock>> {
        let card = self.card(id)?;
        if card.returned() {
            return Some(Ok(()));
        }
        let kind = card.face.card.kind;
        let loose = card.status.seal.is_none() && card.status.in_play.is_none();
        if !kind.is_played() || !loose {
            return None;
        }
        // A standing card is played by sending its proof, one at a time.
        let judged = card.face.card.standing && card.status.attempts.values().any(|a| a.stage.in_flight());
        let hands_over = card.face.card.play.as_ref().is_some_and(PlayShape::hands_over);
        Some(match card.status.block(now) {
            _ if judged => Err(PlayBlock::new("Waiting for a decision")),
            _ if hands_over && self.pick_pending() => {
                Err(PlayBlock::new(format!("Pick your mandatory {} first", one_of(CardType::is_proved))))
            }
            _ if hands_over && self.passable().is_empty() => {
                Err(PlayBlock::new(format!("No {} to pass on", one_of(|t| t.can_pass))))
            }
            block => match (self.supply(kind).blocked, block) {
                (Some(by), _) => Err(PlayBlock::new(format!("{by}: {} are blocked", kind.many()))),
                (None, Some(block)) => Err(block),
                (None, None) => Ok(()),
            },
        })
    }

    /// What another card has just done to one the team already held, which the
    /// card alone wouldn't make clear: put it on the clock because it
    /// backfired, or run out. `before` is the table it's compared with.
    pub fn news(&self, before: &Self) -> Option<(InstanceId, String)> {
        self.cards.iter().find_map(|card| {
            let was = &before.card(card.instance_id)?.status;
            let title = &card.face.card.title;
            let told = match (&card.status.missed, &card.status.seal) {
                (Some(missed), _) if was.missed.as_ref() != Some(missed) => match &missed.lost {
                    Some(lost) => format!("Time's up on {title}: you lost {lost}. You can still finish it."),
                    None => format!("Time's up on {title}. You can still finish it."),
                },
                (_, Some(Seal { kind: SealKind::Assigned { by, backfired: true, .. }, .. })) if was.seal.is_none() => {
                    format!("{by} backfired: {title} is on the clock.")
                }
                _ => return None,
            };
            Some((card.instance_id, told))
        })
    }
}

/// A card on its way out of the hand, swiped up to be played.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Throw {
    /// Held up while the player chooses what to play it on.
    Aiming(InstanceId),
    /// Its play is on its way to the server.
    Flying(InstanceId),
}

impl Throw {
    pub fn card(self) -> InstanceId {
        match self {
            Self::Aiming(id) | Self::Flying(id) => id,
        }
    }
}

/// A held card.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TableCard {
    pub instance_id: InstanceId,
    pub face: CardFace,
    pub acquired_via: AcquiredVia,
    #[serde(default)]
    pub status: CardStatus,
}

impl TableCard {
    /// The team has played it, and it came back with an answer.
    pub fn returned(&self) -> bool {
        matches!(self.status.in_play, Some(InPlay::Returned { .. }))
    }

    /// What the card waits for this team to send: one in the hand to do, or a
    /// card played on the team. A standing card's proof is its play
    /// ([`TableState::play_check`]).
    pub fn ask(&self) -> Option<Ask> {
        let card = &self.face.card;
        if card.standing || (!card.kind.is_proved() && self.status.seal.is_none()) {
            return None;
        }
        let single = card.checkpoints.is_empty();
        let steps = if single { card.proof.as_slice() } else { card.checkpoints.as_slice() };
        let stage = |step: &PlayerCheckpoint| self.status.attempt(&step.id).map(|a| &a.stage);
        let (sent, ready): (Vec<_>, Vec<_>) = steps
            .iter()
            .filter(|step| self.status.checkpoint(&step.id) == CheckpointState::Open)
            .partition(|step| stage(step).is_some_and(AttemptStage::in_flight));
        match ready.as_slice() {
            [] => Some(Ask::Waiting(stage(sent.first()?)?.label())),
            [step] => {
                let refused = matches!(stage(step), Some(AttemptStage::Rejected { .. }));
                Some(Ask::Proof {
                    key: step.id.clone(),
                    capture: step.capture,
                    word: match (single, refused) {
                        (true, true) => "Retry".into(),
                        (true, false) => step.capture.word().into(),
                        (false, true) => format!("Retry {}", step.label),
                        (false, false) => step.label.clone(),
                    },
                })
            }
            _ => Some(Ask::Steps),
        }
    }

    /// How the card enters the hand the first time the table sees it.
    pub fn arrival(&self) -> Arrival {
        use AcquiredVia::*;
        let kind = self.face.card.kind;
        match (self.acquired_via, kind.source) {
            (Backfire, _) => Arrival::Lottery { kind, backfire: true },
            (Incoming, _) => Arrival::Incoming,
            (Returned, _) | (_, Source::Given) => Arrival::Returned,
            (Shop, Source::Mystery) => Arrival::Lottery { kind, backfire: false },
            (_, Source::Draw) => Arrival::Deal(kind),
            (_, Source::Mystery) => Arrival::Reveal(kind),
            (_, Source::Shop) => Arrival::FaceUp(kind),
        }
    }
}

/// What a card waits for its team to send, as the tab it's swiped by offers
/// it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ask {
    /// The one step open now. `key` names it for the table's `checkpoint`
    /// action, and `word` for the player.
    Proof { key: String, capture: CaptureMode, word: String },
    /// Several are open, for the team to choose from.
    Steps,
    /// It has all been sent, and this is how the check is going.
    Waiting(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AcquiredVia {
    /// Part of the starting hand.
    Deal,
    Draw,
    /// Granted by a completed card.
    Reward,
    Shop,
    /// Bought unseen, and it landed on the buyer.
    Backfire,
    /// Granted by the gamemaster.
    Gm,
    /// Played on the team by another team.
    Incoming,
    /// Played by this team, and back with the proof it asked for.
    Returned,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CardStatus {
    /// A running effect or deadline.
    #[serde(default)]
    pub seal: Option<Seal>,
    /// Checkpoints by ID. A missing entry is open.
    #[serde(default)]
    pub checkpoints: BTreeMap<String, CheckpointState>,
    /// The latest attempt at each step that isn't approved, by checkpoint ID
    /// (`"default"` for a card's single proof).
    #[serde(default)]
    pub attempts: BTreeMap<String, Attempt>,
    /// What a card in play still lets its holder do.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_play: Option<InPlay>,
    /// Why a held card can't be played on anyone right now, such as while
    /// the holder is immune.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked: Option<PlayBlock>,
    /// For a card whose player chooses the team: the teams it can't land on
    /// yet.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub team_waits: Vec<(i64, Wait)>,
    /// Another card had this one on the clock and the team missed it. It's an
    /// ordinary card again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missed: Option<Missed>,
    /// A GPS spot this card asks the team to visit (e.g. a chosen map point or
    /// fixed target), with its sector name, radius and live map indicator ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination: Option<CardDestination>,
}

/// A GPS destination attached to a held card.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CardDestination {
    /// Sector containing the spot, when inside a drawn sector.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sector: Option<String>,
    /// Required radius in metres.
    pub radius_m: f64,
    /// Live map indicator ID (e.g. `target-42-0`) when visible on the map.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub indicator_id: Option<String>,
    /// Unix timestamp when the map indicator stops showing, if timed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub indicator_expires_at: Option<i64>,
}

impl CardDestination {
    /// Compact label for the card: "Harbour · 30 m" or "Marked spot · 30 m".
    pub fn label(&self) -> String {
        let place = self.sector.as_deref().unwrap_or("Marked spot");
        format!("{place} · {:.0} m", self.radius_m)
    }

    /// The live map indicator ID if still visible at `now`.
    pub fn live_indicator(&self, now: i64) -> Option<&str> {
        let id = self.indicator_id.as_deref()?;
        self.indicator_expires_at
            .is_none_or(|exp| exp > now)
            .then_some(id)
    }
}

/// A deadline another card set, and the team missed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Missed {
    /// That card, by title.
    pub by: String,
    /// What it cost, if anything: "5 min".
    pub lost: Option<String>,
}

impl Missed {
    /// The whole story, under the card.
    pub fn story(&self) -> String {
        match &self.lost {
            Some(lost) => format!("{} ran out and you lost {lost}. You can still finish this.", self.by),
            None => format!("{} ran out. You can still finish this.", self.by),
        }
    }
}

/// Why a card can't be played now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayBlock {
    /// What holds it: a channel's name, "Tag immunity", or how the
    /// game stands, such as "Your team holds The Box".
    pub reason: String,
    /// What it waits for, if waiting helps. Any other block lasts until the
    /// table changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait: Option<Wait>,
}

impl PlayBlock {
    pub fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
            wait: None,
        }
    }

    /// Whether it still stands at `now`.
    pub fn holds(&self, now: i64) -> bool {
        self.wait.is_none_or(|wait| wait.holds(now))
    }

    /// The whole story in a line: "Box Movement is cooling down · 02:56".
    pub fn message(&self, now: i64) -> String {
        let told = self.sentence("is");
        match self.wait.and_then(|wait| wait.time(now)) {
            Some(time) => format!("{told} · {time}"),
            None => told,
        }
    }

    /// Why a play that's over didn't land: "Box Movement was cooling down".
    pub fn outcome(&self) -> String {
        self.sentence("was")
    }

    fn sentence(&self, verb: &str) -> String {
        match self.wait.map(|wait| wait.kind) {
            Some(WaitKind::Busy) => format!("{} {verb} busy", self.reason),
            Some(WaitKind::Cooldown) => format!("{} {verb} cooling down", self.reason),
            Some(WaitKind::Immunity) => format!("{} {verb} running", self.reason),
            None => self.reason.clone(),
        }
    }
}

/// A wait until a card can be played on a team. It never says which card is
/// in the way or who played it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wait {
    pub kind: WaitKind,
    /// The clock it ends with, or `None` when nobody can say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ends: Option<Countdown>,
    /// Seconds more once that clock has run out: a channel's cooldown, after
    /// the card that fills it.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub then_secs: i64,
}

fn is_zero(secs: &i64) -> bool {
    *secs == 0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaitKind {
    /// The channel is full.
    Busy,
    /// The channel's cooldown is running.
    Cooldown,
    /// The holder's immunity is running.
    Immunity,
}

impl Wait {
    /// How long a card may outstay its clock before its end is anyone's
    /// guess: time for the server to end it and say so.
    const GRACE_SECS: i64 = 5;

    /// Whether it still stands at `now`. A cooldown or immunity lifts with its
    /// clock. A full channel opens only once the server says so: the card
    /// may be waiting on a proof that's being checked.
    pub fn holds(&self, now: i64) -> bool {
        self.kind == WaitKind::Busy || !matches!(self.ends, Some(Countdown::Running { ends_at }) if ends_at <= now)
    }

    /// Seconds until the card can be played, as far as anyone can say.
    pub fn secs(&self, now: i64) -> Option<i64> {
        let ends = self.ends?;
        if matches!(ends, Countdown::Running { ends_at } if now > ends_at + Self::GRACE_SECS) {
            return None;
        }
        Some(ends.remaining(now)? + self.then_secs).filter(|secs| *secs > 0)
    }

    /// The time left: "02:56", or "about 05:00" behind a card, which can
    /// end early.
    fn time(&self, now: i64) -> Option<String> {
        let time = format_duration(self.secs(now)?);
        Some(match self.kind {
            WaitKind::Busy => format!("about {time}"),
            WaitKind::Cooldown | WaitKind::Immunity => time,
        })
    }

    /// The wait in full, beside or under what holds the card: "Busy · about
    /// 05:00", "Cooldown · 02:56", "Busy for now".
    pub fn text(&self, now: i64) -> String {
        let word = match self.kind {
            _ if matches!(self.ends, Some(Countdown::Paused { .. })) => "Paused",
            WaitKind::Busy => "Busy",
            WaitKind::Cooldown => "Cooldown",
            WaitKind::Immunity => "",
        };
        match self.time(now) {
            Some(time) if word.is_empty() => time,
            Some(time) => format!("{word} · {time}"),
            None => "Busy for now".into(),
        }
    }

    /// The wait in a few characters, for a card in the fan: "~05:00",
    /// "02:56", "Busy".
    pub fn short(&self, now: i64) -> String {
        match self.secs(now).map(format_duration) {
            Some(time) if self.kind == WaitKind::Busy => format!("~{time}"),
            Some(time) => time,
            None => "Busy".into(),
        }
    }
}

/// How near a reading says something is, coldest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Heat {
    ReallyCold,
    Cold,
    Lukewarm,
    Warm,
    Hot,
    ReallyHot,
    Burning,
    OnFire,
}

impl Heat {
    pub const ALL: [Self; 8] = [
        Self::ReallyCold,
        Self::Cold,
        Self::Lukewarm,
        Self::Warm,
        Self::Hot,
        Self::ReallyHot,
        Self::Burning,
        Self::OnFire,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::ReallyCold => "Really cold",
            Self::Cold => "Cold",
            Self::Lukewarm => "Lukewarm",
            Self::Warm => "Warm",
            Self::Hot => "Hot",
            Self::ReallyHot => "Really hot",
            Self::Burning => "Burning",
            Self::OnFire => "You're on fire",
        }
    }
}

/// The holder's actions on a card that's in play.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum InPlay {
    /// Read the bearing to whatever it points at while it lasts.
    Bearing,
    /// Presses used out of `total`, and the wait before the next one.
    Charges {
        used: u16,
        total: u16,
        #[serde(default)]
        next: Option<Countdown>,
        /// Every reading so far, and the last one in words.
        #[serde(default)]
        heats: Vec<Heat>,
        #[serde(default)]
        said: String,
    },
    /// A card filling a hand slot until the team pays `cost` to clear it.
    Blocker { cost: i64 },
    /// Played, and back with the proof it asked other teams for, until the
    /// team puts it away. It takes no place in the hand.
    Returned { proofs: Vec<ReturnedProof> },
}

/// Approved proof another team sent for a card this team played.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SharedProof {
    /// The recording to play back, by submission, and what it is.
    pub media: Option<(i64, CaptureMode)>,
    /// What they typed.
    pub answer: Option<String>,
    /// Where it was sent from. Never from the team that was the holder
    /// then, whose phone was where the thing it held was.
    pub fix: Option<Position>,
}

/// One team's proof on a card that came back.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ReturnedProof {
    /// The name of the team that sent it.
    pub team: String,
    pub proof: SharedProof,
}

impl ReturnedProof {
    /// A photo and nothing to put on a map.
    fn is_photo(&self) -> bool {
        matches!(self.proof.media, Some((_, CaptureMode::Photo))) && self.proof.fix.is_none()
    }
}

impl InPlay {
    /// What the card has to show its team, as the button that turns to it
    /// says it. `None` when it only has something to do.
    pub fn reading(&self) -> Option<&'static str> {
        match self {
            Self::Charges { .. } => Some("Readings"),
            Self::Bearing => Some("Compass"),
            Self::Returned { .. } if self.shows_in_hand() => Some("Photo"),
            Self::Returned { .. } => Some("Answer"),
            Self::Blocker { .. } => None,
        }
    }

    /// Whether what it has to show is drawn on it in the fan too, before
    /// it's held up. Photos are; a map is too much for every card in a hand.
    pub fn shows_in_hand(&self) -> bool {
        matches!(self, Self::Returned { proofs } if !proofs.is_empty() && proofs.iter().all(ReturnedProof::is_photo))
    }

    /// How many readings it has given, so the card turns to a new one.
    pub fn readings(&self) -> usize {
        match self {
            Self::Charges { used, .. } => usize::from(*used),
            Self::Bearing => 1,
            Self::Returned { proofs } => proofs.len(),
            Self::Blocker { .. } => 0,
        }
    }
}

impl CardStatus {
    /// Why the card can't be played on anyone at `now`. With several teams
    /// to choose from, which comes free first can change as their clocks run.
    pub fn block(&self, now: i64) -> Option<PlayBlock> {
        let mut block = self.blocked.clone()?;
        let left = |wait: &Wait| if wait.holds(now) { wait.secs(now).unwrap_or(i64::MAX) } else { 0 };
        if let Some(first) = self.team_waits.iter().map(|(_, wait)| *wait).min_by_key(left) {
            block.wait = Some(first);
        }
        block.holds(now).then_some(block)
    }

    /// What holds this card back from `team` at `now`.
    pub fn team_wait(&self, team: i64, now: i64) -> Option<Wait> {
        let (_, wait) = self.team_waits.iter().find(|(id, _)| *id == team)?;
        wait.holds(now).then_some(*wait)
    }

    /// Sequential cards expose only the first unfinished checkpoint.
    pub fn for_card(card: &CardDef, seal: Option<Seal>, approved: impl Fn(&str) -> bool) -> Self {
        let mut locked = false;
        let checkpoints = card
            .checkpoints
            .iter()
            .map(|step| {
                let state = if approved(&step.id) {
                    CheckpointState::Approved
                } else if locked {
                    CheckpointState::Locked
                } else {
                    locked = card.checkpoint_mode == CheckpointMode::Sequential;
                    CheckpointState::Open
                };
                (step.id.clone(), state)
            })
            .collect();
        Self {
            seal,
            checkpoints,
            attempts: BTreeMap::new(),
            in_play: None,
            blocked: None,
            team_waits: Vec::new(),
            missed: None,
            destination: None,
        }
    }

    pub fn checkpoint(&self, id: &str) -> CheckpointState {
        self.checkpoints.get(id).copied().unwrap_or_default()
    }

    pub fn attempt(&self, id: &str) -> Option<&Attempt> {
        self.attempts.get(id)
    }

    /// Whether the card's clock has run out while the server still holds it
    /// open, for proof on its way or an appeal. No new proof counts.
    pub fn late(&self, now: i64) -> bool {
        let clock = self.seal.as_ref().map(|seal| seal.countdown);
        matches!(clock, Some(Countdown::Running { ends_at }) if ends_at <= now)
    }

    /// Whether there's a verdict on a single proof to read: why it was turned
    /// down, or how a standing card's play went.
    pub fn verdict(&self) -> bool {
        self.attempt(SINGLE_STEP_CHECKPOINT)
            .is_some_and(|a| matches!(a.stage, AttemptStage::Rejected { .. } | AttemptStage::Approved { note: Some(_) }))
    }

    /// Where a step has got to, as its ring shows it.
    pub fn mark(&self, id: &str) -> Mark {
        match (self.checkpoint(id), self.attempt(id).map(|a| &a.stage)) {
            (CheckpointState::Approved, _) => Mark::Done,
            (CheckpointState::Locked, _) => Mark::Locked,
            (_, Some(AttemptStage::Rejected { .. })) => Mark::Refused,
            (_, Some(stage)) if stage.in_flight() => Mark::Waiting,
            _ => Mark::Open,
        }
    }
}

/// A step's ring: empty until its proof is sent, faint while an earlier step
/// is in the way.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mark {
    #[default]
    Open,
    Locked,
    Waiting,
    Refused,
    Done,
}

/// Evidence sent for a step, and where it is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attempt {
    pub submission_id: i64,
    pub stage: AttemptStage,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "stage", rename_all = "snake_case")]
pub enum AttemptStage {
    /// Waiting for the Decision Model, a GPS check or the honor system.
    Checking,
    /// In the Gamemaster's queue.
    WithGamemaster,
    /// The team appealed a rejection; in the Gamemaster's queue.
    Appealed,
    /// Turned down. The team can send new evidence, and appeal when `appeal`.
    Rejected { reason: Option<String>, appeal: bool },
    /// The proof of a standing card, approved. It stays in the hand, so
    /// `note` says how the play went ("Photo Tag landed on Red.").
    Approved { note: Option<String> },
}

impl AttemptStage {
    /// Waiting on someone else; nothing new can be sent for the step.
    pub fn in_flight(&self) -> bool {
        matches!(self, Self::Checking | Self::WithGamemaster | Self::Appealed)
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Checking => "Checking…",
            Self::WithGamemaster => "With the Gamemaster",
            Self::Appealed => "Appealed to the Gamemaster",
            Self::Rejected { .. } => "Not accepted",
            Self::Approved { .. } => "Approved",
        }
    }

    /// The line a step shows for this attempt: a standing card's note says
    /// how its play went.
    pub fn summary(&self) -> String {
        match self {
            Self::Approved { note: Some(note) } => note.clone(),
            stage => stage.label().to_string(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckpointState {
    #[default]
    Open,
    /// Waiting for an earlier checkpoint of a sequential card.
    Locked,
    Approved,
}

/// The countdown badge on a card in play or on the clock.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Seal {
    pub kind: SealKind,
    pub countdown: Countdown,
    /// Until when the team can appeal proof it sent in time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub appeal_until: Option<i64>,
}

impl Seal {
    pub fn new(kind: SealKind, countdown: Countdown) -> Self {
        Self {
            kind,
            countdown,
            appeal_until: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SealKind {
    /// A card in effect against the holder.
    Hostile,
    /// The holder crossed a road they mustn't, and has this long to go back.
    GetBack,
    /// A card the holder is using.
    Benefit,
    /// A card the holder accepted against the clock.
    Deadline,
    /// A card another one forced on the holder.
    Assigned {
        /// The one that did, by title.
        by: String,
        /// The holder's own purchase did it, not another team.
        #[serde(default)]
        backfired: bool,
        /// What missing it costs the holder, if anything: "5 min".
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cost: Option<String>,
    },
}

impl SealKind {
    /// The short label on the seal.
    pub fn label(&self) -> String {
        match self {
            Self::Hostile => "ϟ Active".into(),
            Self::GetBack => "ϟ Get back".into(),
            Self::Benefit => "Active".into(),
            Self::Deadline => "Due in".into(),
            Self::Assigned { by, .. } => format!("ϟ {by}"),
        }
    }

    /// Where a forced card came from and what missing it costs, neither
    /// of which its own face says.
    pub fn story(&self) -> Option<String> {
        let Self::Assigned { by, backfired, cost } = self else {
            return None;
        };
        let from = match backfired {
            true => format!("Your {by} backfired."),
            false => "Another team passed you this.".into(),
        };
        Some(match cost {
            Some(cost) => format!("{from} Miss it and you lose {cost}."),
            None => from,
        })
    }

    /// What the seal means on a card of `kind`, for a screen reader.
    pub fn spoken(&self, kind: CardKind) -> String {
        match self {
            Self::Hostile | Self::Benefit => format!("Active {}", kind.one()),
            Self::GetBack => "You crossed a road. Go back".into(),
            Self::Deadline => "Deadline".into(),
            Self::Assigned { by, backfired: true, .. } => {
                format!("{by} backfired. Assigned {}", kind.one())
            }
            Self::Assigned { by, .. } => format!("{by}. Assigned {}", kind.one()),
        }
    }

    /// Another team's card glows on the table, whether in effect or forcing
    /// something else.
    pub fn is_hostile(&self) -> bool {
        matches!(self, Self::Hostile | Self::GetBack | Self::Assigned { .. })
    }
}

/// Times are server seconds; read them through the game clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Countdown {
    Running {
        ends_at: i64,
    },
    /// Frozen while the game is paused.
    Paused {
        remaining_secs: i64,
    },
    /// A deadline that starts once its team has seen it: a text got
    /// through, or the card is on screen.
    WaitingForNotice {
        duration_secs: i64,
    },
    /// No clock: the effect lasts until the Gamemaster ends it.
    UntilCleared,
    /// Proof sent in time is being checked, so the deadline can't run out
    /// until it's turned down.
    AwaitingVerdict,
}

impl Countdown {
    /// The countdown of a `timed_effects` row.
    pub fn of_effect(duration_secs: i64, remaining_secs: i64, started_at: Option<i64>, awaiting_notice: bool) -> Self {
        match started_at {
            _ if duration_secs == 0 => Self::UntilCleared,
            _ if awaiting_notice => Self::WaitingForNotice {
                duration_secs: remaining_secs,
            },
            Some(started) => Self::Running {
                ends_at: started + remaining_secs,
            },
            None => Self::Paused { remaining_secs },
        }
    }

    /// Seconds left, or `None` when the effect has no clock.
    pub fn remaining(self, now: i64) -> Option<i64> {
        match self {
            Self::Running { ends_at } => Some((ends_at - now).max(0)),
            Self::Paused { remaining_secs } => Some(remaining_secs.max(0)),
            Self::WaitingForNotice { duration_secs } => Some(duration_secs.max(0)),
            Self::UntilCleared | Self::AwaitingVerdict => None,
        }
    }

    /// The time left as the seal shows it.
    pub fn text(self, now: i64) -> String {
        match self {
            Self::WaitingForNotice { duration_secs } => {
                format!("{} once seen", format_duration(duration_secs))
            }
            Self::AwaitingVerdict => "awaiting verdict".into(),
            _ => self
                .remaining(now)
                .map_or_else(|| "until cleared".into(), format_duration),
        }
    }
}

/// A team that has to finish a card before it can claim what the holder has.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClaimLock {
    /// Tells this lock from the ones before and after it.
    #[serde(default)]
    pub id: i64,
    /// `None` until the team picks the card.
    pub instance_id: Option<InstanceId>,
}

/// `m:ss`, or `h:mm:ss` from an hour.
pub fn format_duration(total_secs: i64) -> String {
    let s = total_secs.max(0);
    let (hours, mins, secs) = (s / 3600, (s % 3600) / 60, s % 60);
    if hours > 0 {
        format!("{hours}:{mins:02}:{secs:02}")
    } else {
        format!("{mins:02}:{secs:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::card_type::tests::kind;
    use crate::rules::test_card;
    use crate::schema::{PlayInputType, SINGLE_STEP_CHECKPOINT};
    use serde_json::json;

    #[test]
    fn faces_omit_private_notes_on_the_card_and_every_checkpoint() {
        let card = test_card(json!({
            "body": "Find {{item}}",
            "vars": { "item": { "pattern": "[A-Z]{6}" } },
            "verify": {"gm_notes": "private"},
            "checkpoints": [
                {"id": "a", "label": "Photo", "verify": {"capture": "photo", "gm_notes": "one"}},
                {"id": "b", "label": "Video", "verify": {"capture": "video", "gm_notes": "two"}}
            ]
        }));
        let face = CardFace::new(
            "p".into(),
            card,
            BTreeMap::from([
                ("item".into(), "a red bench".into()),
                ("unused".into(), "hidden roll".into()),
            ]),
        );
        assert_eq!(face.card().body, "Find a red bench");
        let json = serde_json::to_string(&face).unwrap();
        assert!(!json.contains("gm_notes"));
        assert!(!json.contains("hidden roll") && !json.contains("pattern"));
        assert_eq!(
            face.card().checkpoints[1].evidence.as_deref(),
            Some("Video")
        );
        let from_wire: CardFace = serde_json::from_str(&json).unwrap();
        assert_eq!(from_wire, face);
    }

    #[test]
    fn sequential_cards_open_the_next_unfinished_checkpoint() {
        use CheckpointState::*;
        let mut card = test_card(json!({
            "checkpoint_mode": "sequential",
            "checkpoints": [
                {"id": "a", "label": "First", "verify": {}},
                {"id": "b", "label": "Second", "verify": {}},
                {"id": "c", "label": "Third", "verify": {}}
            ]
        }));
        let status = CardStatus::for_card(&card, None, |id| id == "a");
        assert_eq!(status.checkpoint("a"), Approved);
        assert_eq!(status.checkpoint("b"), Open);
        assert_eq!(status.checkpoint("c"), Locked);
        let next = CardStatus::for_card(&card, None, |id| id != "c");
        assert_eq!(next.checkpoint("c"), Open);
        card.checkpoint_mode = CheckpointMode::AnyOrder;
        assert_eq!(
            CardStatus::for_card(&card, None, |_| false).checkpoint("c"),
            Open
        );
    }

    #[test]
    fn a_standing_card_waits_for_its_photo_and_for_its_block_to_lift() {
        let mut tag = TableCard {
            instance_id: 1,
            face: CardFace::new(
                "p".into(),
                test_card(json!({"kind": "curse", "standing": true,
                    "targeting": {"target": "hunted"}, "verify": {"capture": "photo"}})),
                BTreeMap::new(),
            ),
            acquired_via: AcquiredVia::Deal,
            status: CardStatus::default(),
        };
        let immunity = PlayBlock {
            reason: "Tag immunity".into(),
            wait: Some(wait(WaitKind::Immunity, Some(Countdown::Running { ends_at: 100 }), 0)),
        };
        tag.status.blocked = Some(immunity.clone());
        let mut state = TableState {
            cards: vec![tag],
            ..TableState::default()
        };
        assert_eq!(state.play_check(1, 30), Some(Err(immunity)));
        assert_eq!(state.play_check(1, 100), Some(Ok(())));
        state.cards[0].status.attempts.insert(
            SINGLE_STEP_CHECKPOINT.into(),
            Attempt {
                submission_id: 9,
                stage: AttemptStage::WithGamemaster,
            },
        );
        assert_eq!(state.play_check(1, 100), Some(Err(PlayBlock::new("Waiting for a decision"))));
        // An approved photo leaves the card free to tag again.
        state.cards[0].status.attempts.get_mut(SINGLE_STEP_CHECKPOINT).unwrap().stage =
            AttemptStage::Approved { note: Some("Photo Tag landed on Blue.".into()) };
        assert_eq!(state.play_check(1, 100), Some(Ok(())));
        assert_eq!(state.cards[0].status.attempts[SINGLE_STEP_CHECKPOINT].stage.summary(), "Photo Tag landed on Blue.");
    }

    fn wait(kind: WaitKind, ends: Option<Countdown>, then_secs: i64) -> Wait {
        Wait { kind, ends, then_secs }
    }

    #[test]
    fn a_wait_counts_to_the_next_chance_to_play() {
        let running = Some(Countdown::Running { ends_at: 100 });
        let told = |reason: &str, wait| PlayBlock { reason: reason.into(), wait: Some(wait) };

        // Behind a curse: what's left of it, then the cooldown. It never
        // opens by itself, and a curse that outstays its clock has no time.
        let busy = wait(WaitKind::Busy, running, 180);
        assert_eq!(busy.text(0), "Busy · about 04:40");
        assert_eq!(busy.short(0), "~04:40");
        assert_eq!(told("Box Movement", busy).message(0), "Box Movement is busy · about 04:40");
        assert_eq!(busy.text(103), "Busy · about 03:00");
        assert_eq!((busy.text(106), busy.short(106)), ("Busy for now".into(), "Busy".into()));
        assert!(busy.holds(1_000));
        // Without a cooldown it never counts down to a stale zero.
        assert_eq!(wait(WaitKind::Busy, running, 0).text(100), "Busy for now");
        let unknown = wait(WaitKind::Busy, None, 180);
        assert_eq!(unknown.text(0), "Busy for now");
        assert_eq!(told("Box Movement", unknown).message(0), "Box Movement is busy");

        let cooling = wait(WaitKind::Cooldown, running, 0);
        assert_eq!((cooling.text(1), cooling.short(1)), ("Cooldown · 01:39".into(), "01:39".into()));
        assert_eq!(told("Box Movement", cooling).outcome(), "Box Movement was cooling down");
        assert!(cooling.holds(99) && !cooling.holds(100));

        // What holds the card says it's immunity, so the wait is only a time.
        let immune = wait(WaitKind::Immunity, running, 0);
        assert_eq!(immune.text(30), "01:10");
        assert_eq!(told("Tag immunity", immune).message(30), "Tag immunity is running · 01:10");

        // A paused game freezes every clock, and says so.
        let paused = Some(Countdown::Paused { remaining_secs: 70 });
        assert_eq!(wait(WaitKind::Cooldown, paused, 0).text(9_999), "Paused · 01:10");
        assert_eq!(wait(WaitKind::Busy, paused, 60).text(9_999), "Paused · about 02:10");
        assert!(wait(WaitKind::Cooldown, paused, 0).holds(9_999));
    }

    #[test]
    fn a_wait_serialises_without_naming_a_curse() {
        assert_eq!(serde_json::to_string(&wait(WaitKind::Busy, None, 0)).unwrap(), r#"{"kind":"busy"}"#);
    }

    #[test]
    fn a_curse_waits_while_no_team_can_take_it() {
        let mut curse = TableCard {
            instance_id: 1,
            face: CardFace::new(
                "p".into(),
                test_card(json!({"kind": "curse", "targeting": {"target": "any_team"}})),
                BTreeMap::new(),
            ),
            acquired_via: AcquiredVia::Deal,
            status: CardStatus::default(),
        };
        let cooling = wait(WaitKind::Cooldown, Some(Countdown::Running { ends_at: 100 }), 0);
        curse.status.team_waits = vec![(2, cooling)];
        assert_eq!(curse.status.team_wait(2, 40), Some(cooling));
        assert_eq!(curse.status.team_wait(2, 100), None, "its clock ran out");
        assert_eq!(curse.status.team_wait(3, 40), None);
        let mut state = TableState { cards: vec![curse], ..TableState::default() };
        assert_eq!(state.play_check(1, 40), Some(Ok(())), "another team can still take it");
        let block = PlayBlock { reason: "Photo & Task".into(), wait: Some(cooling) };
        state.cards[0].status.blocked = Some(block.clone());
        assert_eq!(state.play_check(1, 40), Some(Err(block)));
        assert_eq!(state.play_check(1, 100), Some(Ok(())));

        // A curse that outstays its clock leaves the other team first.
        let busy = wait(WaitKind::Busy, Some(Countdown::Running { ends_at: 50 }), 0);
        let status = &mut state.cards[0].status;
        status.team_waits.push((3, busy));
        status.blocked = Some(PlayBlock { reason: "Photo & Task".into(), wait: Some(busy) });
        let first = |now| status.block(now).map(|b| b.wait.unwrap());
        assert_eq!((first(40), first(60), first(100)), (Some(busy), Some(cooling), None));
    }

    #[test]
    fn only_loose_curses_and_power_ups_play_and_lethargy_blocks_power_ups() {
        let card = |id, def: serde_json::Value| TableCard {
            instance_id: id,
            face: CardFace::new("p".into(), test_card(def), BTreeMap::new()),
            acquired_via: AcquiredVia::Deal,
            status: CardStatus::default(),
        };
        let mut sealed = card(4, json!({"kind": "curse"}));
        sealed.status.seal = Some(Seal {
            kind: SealKind::Hostile,
            countdown: Countdown::AwaitingVerdict,
            appeal_until: None,
        });
        let mut state = TableState {
            cards: vec![
                card(1, json!({"kind": "challenge"})),
                card(2, json!({"kind": "curse", "targeting": {"target": "any_team"},
                    "play_inputs": [{"key": "c", "label": "Challenge", "type": "own_hand_card"}]})),
                card(3, json!({"kind": "powerup", "effects": [{"type": "within_radius", "radius_m": 500.0}]})),
                sealed,
            ],
            ..TableState::default()
        };
        assert_eq!(state.play_check(1, 0), None);
        assert_eq!(state.play_check(2, 0), Some(Ok(())));
        assert_eq!(state.play_check(3, 0), Some(Ok(())));
        assert_eq!(state.play_check(4, 0), None, "a card in play isn't played again");
        state.supply_mut(kind("powerup")).blocked = Some("Lethargy".into());
        assert!(matches!(state.play_check(3, 0), Some(Err(_))));
        assert_eq!(state.play_check(2, 0), Some(Ok(())), "Lethargy leaves curses alone");

        let curse = state.card(2).unwrap().face.card().play.clone().unwrap();
        assert!(curse.chooses_team && !curse.reads_position);
        assert_eq!(curse.inputs[0].input_type, PlayInputType::OwnHandCard);
        let radar = state.card(3).unwrap().face.card().play.clone().unwrap();
        assert!(!radar.chooses_team && radar.reads_position && !radar.compass);
        assert_eq!(state.card(1).unwrap().face.card().play, None);
        assert_eq!(Countdown::AwaitingVerdict.remaining(0), None);
        assert_eq!(Countdown::AwaitingVerdict.text(0), "awaiting verdict");
    }

    #[test]
    fn sorting_by_type_puts_cursed_cards_first_and_keeps_dealt_order() {
        let card = |id, kind: &str| TableCard {
            instance_id: id,
            face: CardFace::new("p".into(), test_card(json!({ "kind": kind })), BTreeMap::new()),
            acquired_via: AcquiredVia::Deal,
            status: CardStatus::default(),
        };
        let sealed = |id, kind, seal| TableCard {
            status: CardStatus {
                seal: Some(Seal {
                    kind: seal,
                    countdown: Countdown::Running { ends_at: 9 },
                    appeal_until: None,
                }),
                ..CardStatus::default()
            },
            ..card(id, kind)
        };
        let state = TableState {
            cards: vec![
                card(1, "powerup"),
                card(2, "challenge"),
                card(3, "curse"),
                card(4, "challenge"),
                card(5, "powerup"),
                sealed(6, "curse", SealKind::Hostile),
                sealed(7, "challenge", SealKind::Assigned { by: "Hex".into(), backfired: false, cost: None }),
                sealed(8, "challenge", SealKind::Deadline),
            ],
            ..TableState::default()
        };
        assert_eq!(state.ordered_ids(HandOrder::Dealt), [1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(state.ordered_ids(HandOrder::Type), [7, 2, 4, 8, 6, 3, 1, 5]);
        assert_eq!(HandOrder::from_key(HandOrder::Type.key()), Some(HandOrder::Type));
    }

    #[test]
    fn a_card_every_team_holds_follows_the_dealt_ones() {
        let card = |id, kind: &str, standing: bool| TableCard {
            instance_id: id,
            face: CardFace::new("p".into(), test_card(json!({ "kind": kind, "standing": standing })), BTreeMap::new()),
            acquired_via: AcquiredVia::Deal,
            status: CardStatus::default(),
        };
        let mut state = TableState {
            cards: vec![card(1, "curse", true), card(2, "challenge", false), card(3, "curse", false), card(4, "powerup", false)],
            ..TableState::default()
        };
        assert_eq!(state.ordered_ids(HandOrder::Dealt), [2, 3, 4, 1]);
        assert_eq!(state.ordered_ids(HandOrder::Type), [2, 3, 1, 4]);
        // In effect on this team, it counts like any other curse.
        state.cards[0].status.seal = Some(Seal::new(SealKind::Hostile, Countdown::Running { ends_at: 9 }));
        assert_eq!(state.ordered_ids(HandOrder::Dealt), [1, 2, 3, 4]);
        assert_eq!(state.ordered_ids(HandOrder::Type), [2, 1, 3, 4]);
    }

    #[test]
    fn a_delayed_response_cannot_restore_an_old_hand() {
        let current = TableState {
            revision: 2,
            ..TableState::default()
        };
        let late = TableState {
            revision: 1,
            ..TableState::default()
        };
        assert!(!late.supersedes(&current));
        assert!(
            current.clone().supersedes(&current),
            "a refetch of the same revision is kept"
        );
    }

    #[test]
    fn catalog_resolves_custom_templates_and_unused_deck_defaults() {
        let pack = LoadedPack {
            manifest: serde_json::from_value(json!({
                "pack": {"id": "p", "name": "Example"},
                "templates": {
                    "tour": {"front_image": "front.svg", "back_image": "assets/tour.svg"},
                    "curse_default": {"front_image": "other.svg", "back_image": "curse.svg"}
                }
            }))
            .unwrap(),
            cards: vec![test_card(json!({"template": "tour"}))],
            assets: vec![],
            validation: Default::default(),
            revision: String::new(),
        };
        let catalog = CardCatalog::from_pack(&pack, Some("/game/assets/".into()));
        assert_eq!(catalog.backs[&kind("challenge")], "/game/assets/tour.svg");
        assert_eq!(catalog.backs[&kind("curse")], "/game/assets/curse.svg");
        let json = serde_json::to_string(&catalog).unwrap();
        assert_eq!(serde_json::from_str::<CardCatalog>(&json).unwrap(), catalog);
    }

    #[test]
    fn piles_report_empty_before_full() {
        let pile = |left, held, limit| Supply { left, held, limit, ..Supply::new(kind("challenge")) };
        assert_eq!(pile(Some(0), 5, Some(5)).state(), PileState::Empty);
        assert_eq!(pile(Some(3), 5, Some(5)).state(), PileState::AtLimit);
        assert_eq!(pile(Some(3), 6, Some(5)).state(), PileState::AtLimit);
        assert_eq!(pile(Some(3), 9, None).state(), PileState::Ready);
        assert_eq!(pile(None, 9, None).state(), PileState::Ready, "it never runs out");
        assert_eq!((pile(None, 2, None).count(), pile(None, 2, Some(4)).count()), ("2".into(), "2/4".into()));
    }

    #[test]
    fn countdowns_freeze_while_paused_and_stop_at_zero() {
        assert_eq!(Countdown::Running { ends_at: 100 }.remaining(40), Some(60));
        assert_eq!(Countdown::Running { ends_at: 100 }.remaining(140), Some(0));
        assert_eq!(
            Countdown::Paused { remaining_secs: 30 }.remaining(999),
            Some(30)
        );
        assert_eq!(Countdown::UntilCleared.remaining(0), None);
        assert_eq!(Countdown::UntilCleared.text(0), "until cleared");
        assert_eq!(Countdown::Paused { remaining_secs: 65 }.text(0), "01:05");
        assert_eq!(format_duration(65), "01:05");
        assert_eq!(format_duration(3725), "1:02:05");
    }

    #[test]
    fn a_state_round_trips_and_older_payloads_still_parse() {
        let card = crate::rules::test_card(serde_json::json!({ "kind": "curse" }));
        let state = TableState {
            revision: 4,
            cards: vec![TableCard {
                instance_id: 7,
                face: CardFace {
                    pack_id: "p".into(),
                    card: card.into(),
                },
                acquired_via: AcquiredVia::Backfire,
                status: CardStatus {
                    seal: Some(Seal {
                        appeal_until: Some(9),
                        kind: SealKind::Assigned {
                            by: "Not It".into(),
                            backfired: false,
                            cost: Some("5 min".into()),
                        },
                        countdown: Countdown::Running { ends_at: 9 },
                    }),
                    checkpoints: BTreeMap::from([("a".into(), CheckpointState::Approved)]),
                    attempts: BTreeMap::from([(
                        "b".into(),
                        Attempt {
                            submission_id: 4,
                            stage: AttemptStage::Rejected {
                                reason: Some("Not convinced".into()),
                                appeal: true,
                            },
                        },
                    )]),
                    in_play: Some(InPlay::Charges {
                        used: 1,
                        total: 3,
                        next: Some(Countdown::WaitingForNotice { duration_secs: 60 }),
                        heats: vec![Heat::Warm],
                        said: "Warm: reading 1 of 3.".into(),
                    }),
                    blocked: Some(PlayBlock {
                        reason: "Box Movement".into(),
                        wait: Some(wait(WaitKind::Busy, Some(Countdown::Paused { remaining_secs: 12 }), 180)),
                    }),
                    team_waits: vec![(3, wait(WaitKind::Busy, None, 0))],
                    missed: Some(Missed { by: "Not It".into(), lost: None }),
                    destination: Some(CardDestination {
                        sector: Some("Harbour".into()),
                        radius_m: 30.0,
                        indicator_id: Some("target-1-0".into()),
                        indicator_expires_at: Some(999),
                    }),
                },
            }],
            supplies: vec![Supply { blocked: Some("Lethargy".into()), ..Supply::new(kind("powerup")) }],
            claim_lock: Some(ClaimLock {
                id: 3,
                instance_id: Some(7),
            }),
            ..TableState::default()
        };
        let json = serde_json::to_value(&state).unwrap();
        assert_eq!(
            serde_json::from_value::<TableState>(json.clone()).unwrap(),
            state
        );
        assert_eq!(state.cards[0].arrival_name(), "backfire");

        let mut old = json;
        let fields = old.as_object_mut().unwrap();
        for added in ["revision", "supplies", "claim_lock"] {
            fields.remove(added);
        }
        fields["cards"][0].as_object_mut().unwrap().remove("status");
        let parsed: TableState = serde_json::from_value(old).unwrap();
        assert_eq!(parsed.cards[0].status, CardStatus::default());
        assert!(!parsed.is_claim_lock(7));
    }

    #[test]
    fn a_card_asks_for_the_one_step_its_team_can_send() {
        use AttemptStage::*;
        let card = |def| TableCard {
            instance_id: 1,
            face: CardFace { pack_id: "p".into(), card: test_card(def).into() },
            acquired_via: AcquiredVia::Draw,
            status: CardStatus::default(),
        };
        let stage = |card: &mut TableCard, key: &str, stage| {
            card.status.attempts.insert(key.into(), Attempt { submission_id: 1, stage });
        };
        let refused = || Rejected { reason: None, appeal: false };
        let proof = |key: &str, capture, word: &str| {
            Some(Ask::Proof { key: key.into(), capture, word: word.into() })
        };

        let photo = json!({"capture": "photo", "reviewer": "gm_only"});
        let mut single = card(json!({"kind": "challenge", "verify": photo}));
        assert_eq!(single.ask(), proof("default", CaptureMode::Photo, "Photo"));
        stage(&mut single, "default", WithGamemaster);
        assert_eq!((single.ask(), single.status.verdict()), (Some(Ask::Waiting("With the Gamemaster")), false));
        stage(&mut single, "default", refused());
        assert_eq!((single.ask(), single.status.verdict()), (proof("default", CaptureMode::Photo, "Retry"), true));
        // One finished in person asks for nothing, nor does a card to play
        // until it has been played on the team.
        assert_eq!(card(json!({"kind": "challenge"})).ask(), None);
        let mut scrying = card(json!({"kind": "powerup", "verify": photo}));
        assert_eq!(scrying.ask(), None);
        scrying.status.seal = Some(Seal::new(SealKind::Deadline, Countdown::AwaitingVerdict));
        assert_eq!(scrying.ask(), proof("default", CaptureMode::Photo, "Photo"));

        let steps = |mode: &str| card(json!({"kind": "challenge", "checkpoint_mode": mode, "checkpoints": [
            {"id": "red", "label": "Red", "verify": photo},
            {"id": "bridge", "label": "Bridge", "verify": {"capture": "video", "reviewer": "gm_only"}}]}));
        // In order, there's only ever the next one.
        let mut route = steps("sequential");
        route.status.checkpoints = BTreeMap::from([("bridge".into(), CheckpointState::Locked)]);
        assert_eq!(route.ask(), proof("red", CaptureMode::Photo, "Red"));
        assert_eq!((route.status.mark("red"), route.status.mark("bridge")), (Mark::Open, Mark::Locked));
        stage(&mut route, "red", Checking);
        assert_eq!((route.ask(), route.status.mark("red")), (Some(Ask::Waiting("Checking…")), Mark::Waiting));
        stage(&mut route, "red", refused());
        assert_eq!(route.ask(), proof("red", CaptureMode::Photo, "Retry Red"));
        // In any order the team chooses, until one is left to send.
        let mut free = steps("any_order");
        assert_eq!(free.ask(), Some(Ask::Steps));
        stage(&mut free, "red", Checking);
        assert_eq!(free.ask(), proof("bridge", CaptureMode::Video, "Bridge"));
        free.status.checkpoints = BTreeMap::from([("bridge".into(), CheckpointState::Approved)]);
        assert_eq!(free.ask(), Some(Ask::Waiting("Checking…")));
    }

    #[test]
    fn a_card_back_with_an_answer_is_only_there_to_trash() {
        let proof = |capture, fix| ReturnedProof {
            team: "Blue".into(),
            proof: SharedProof { media: Some((4, capture)), answer: None, fix },
        };
        let table = |proofs| TableState {
            cards: vec![TableCard {
                instance_id: 1,
                face: CardFace {
                    pack_id: "p".into(),
                    card: test_card(json!({ "kind": "powerup" })).into(),
                },
                acquired_via: AcquiredVia::Returned,
                status: CardStatus { in_play: Some(InPlay::Returned { proofs }), ..CardStatus::default() },
            }],
            supplies: vec![Supply { blocked: Some("Lethargy".into()), ..Supply::new(kind("powerup")) }],
            ..TableState::default()
        };
        let photo = table(vec![proof(CaptureMode::Photo, None)]);
        // Lethargy doesn't hold it.
        assert_eq!(photo.play_check(1, 0), Some(Ok(())));
        let shown = |t: &TableState| {
            let in_play = t.cards[0].status.in_play.clone().unwrap();
            (in_play.reading(), in_play.shows_in_hand(), in_play.readings())
        };
        assert_eq!(shown(&photo), (Some("Photo"), true, 1));
        // A map or a clip waits until the card is held up.
        let place = Position { lat: -16.9, lon: 145.7, accuracy_m: 5.0 };
        let both = table(vec![proof(CaptureMode::Photo, None), proof(CaptureMode::Photo, Some(place))]);
        assert_eq!(shown(&both), (Some("Answer"), false, 2));
        assert_eq!(shown(&table(vec![proof(CaptureMode::Video, None)])), (Some("Answer"), false, 1));
    }

    #[test]
    fn arrivals_follow_how_a_card_was_acquired() {
        let held = |kind: &str, via| TableCard {
            instance_id: 1,
            face: CardFace {
                pack_id: "p".into(),
                card: crate::rules::test_card(serde_json::json!({ "kind": kind })).into(),
            },
            acquired_via: via,
            status: CardStatus::default(),
        };
        use AcquiredVia::*;
        let cases = [
            ("challenge", Draw, "deal"),
            ("challenge", Reward, "deal"),
            ("challenge", Incoming, "incoming"),
            ("curse", Shop, "lottery"),
            ("curse", Backfire, "backfire"),
            ("curse", Reward, "reveal"),
            ("curse", Incoming, "incoming"),
            ("powerup", Shop, "face-up"),
            ("powerup", Returned, "returned"),
        ];
        for (kind, via, motion) in cases {
            assert_eq!(held(kind, via).arrival_name(), motion, "{kind} via {via:?}");
        }
    }

    impl TableCard {
        fn arrival_name(&self) -> &'static str {
            self.arrival().motion().0
        }
    }

    #[test]
    fn a_curse_that_passes_a_challenge_on_needs_one_to_pass() {
        let card = |id: i64, extra: serde_json::Value| {
            let mut def = json!({"id": id.to_string(), "category": "x", "title": id.to_string(), "body": "", "template": "t"});
            def.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            TableCard {
                instance_id: id,
                face: CardFace::new("p".into(), serde_json::from_value(def).unwrap(), BTreeMap::new()),
                acquired_via: AcquiredVia::Draw,
                status: CardStatus::default(),
            }
        };
        let mut state = TableState {
            cards: vec![
                card(1, json!({"kind": "curse", "targeting": {"target": "any_team"},
                    "play_inputs": [{"key": "c", "label": "Challenge", "type": "own_hand_card"}]})),
                card(2, json!({"kind": "challenge"})),
                card(3, json!({"kind": "challenge"})),
            ],
            ..TableState::default()
        };
        assert_eq!(state.passable(), [2, 3]);
        assert_eq!(state.play_check(1, 0), Some(Ok(())));
        let refused = |state: &TableState| state.play_check(1, 0).unwrap().unwrap_err().reason;

        // Neither the team's mandatory challenge nor one on the clock can go.
        state.claim_lock = Some(ClaimLock { id: 1, instance_id: Some(2) });
        state.cards[2].status.seal = Some(Seal::new(SealKind::Deadline, Countdown::Running { ends_at: 9 }));
        assert_eq!(state.passable(), [] as [i64; 0]);
        assert_eq!(refused(&state), "No challenge to pass on");
        state.claim_lock = Some(ClaimLock { id: 1, instance_id: None });
        assert_eq!(refused(&state), "Pick your mandatory challenge first");
    }

    #[test]
    fn a_backfire_or_a_missed_deadline_is_news() {
        let face = CardFace::new(
            "p".into(),
            serde_json::from_value(json!({"id": "map", "kind": "challenge", "category": "x", "title": "Navigator",
                "body": "", "template": "t"}))
            .unwrap(),
            BTreeMap::new(),
        );
        let table = |status: CardStatus| TableState {
            cards: vec![TableCard { instance_id: 7, face: face.clone(), acquired_via: AcquiredVia::Draw, status }],
            ..TableState::default()
        };
        let sealed = |backfired| {
            let kind = SealKind::Assigned { by: "Not It".into(), backfired, cost: Some("5 min".into()) };
            table(CardStatus { seal: Some(Seal::new(kind, Countdown::Running { ends_at: 9 })), ..CardStatus::default() })
        };
        let missed = |lost: Option<&str>| {
            let missed = Missed { by: "Not It".into(), lost: lost.map(Into::into) };
            table(CardStatus { missed: Some(missed), ..CardStatus::default() })
        };
        let loose = table(CardStatus::default());
        let told = |now: &TableState, before: &TableState| now.news(before).map(|(_, text)| text);
        assert_eq!(told(&sealed(true), &loose).unwrap(), "Not It backfired: Navigator is on the clock.");
        assert_eq!(told(&sealed(false), &loose), None);
        assert_eq!(
            told(&missed(Some("5 min")), &sealed(true)).unwrap(),
            "Time's up on Navigator: you lost 5 min. You can still finish it."
        );
        assert_eq!(told(&missed(None), &sealed(true)).unwrap(), "Time's up on Navigator. You can still finish it.");
        // Old news, or a card that has only just arrived.
        assert_eq!(told(&missed(None), &missed(None)), None);
        assert_eq!(told(&missed(None), &TableState::default()), None);

        let story = |state: &TableState| state.cards[0].status.seal.as_ref().unwrap().kind.story().unwrap();
        assert_eq!(story(&sealed(false)), "Another team passed you this. Miss it and you lose 5 min.");
        assert_eq!(story(&sealed(true)), "Your Not It backfired. Miss it and you lose 5 min.");
    }
}

/// A card played from the hand, with what the player chose.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PlayRequest {
    pub instance_id: InstanceId,
    #[serde(default)]
    pub target_team_id: Option<i64>,
    /// Answers to the card's `play_inputs`, by key.
    #[serde(default)]
    pub inputs: BTreeMap<String, String>,
    /// The player's position, for power-ups that measure from it.
    #[serde(default)]
    pub fix: Option<Position>,
}
