//! Local simulations only. Keep fixture rules and time separate from the reusable fan.
use crate::lab::LIMIT;
use card_studio::{
    card_table::{
        AcquiredVia, CardFace, CardStatus, CheckpointState, ClaimLock, Countdown, InstanceId, Seal,
        SealKind, ShopOffer, Supply, TableActions, TableCard, TableSelection, TableState,
    },
    card_type::CardType,
    card_view::interpolate_vars,
    rules::{CardGrant, Payout},
    schema::{CardDef, CardEffectSpec, CardKind, LoadedPack},
};
use leptos::prelude::*;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy)]
pub(crate) struct LabClock {
    pub seconds: RwSignal<i64>,
    #[cfg(feature = "hydrate")]
    offset: StoredValue<i64>,
}

impl LabClock {
    pub fn sync(self, now: i64) {
        #[cfg(feature = "hydrate")]
        self.offset.set_value(now - local_seconds());
        self.seconds.set(now);
    }
}

#[cfg(feature = "hydrate")]
fn local_seconds() -> i64 {
    (js_sys::Date::now() / 1000.0) as i64
}

fn lab_clock() -> LabClock {
    let seconds = RwSignal::new(0i64);
    #[cfg(feature = "hydrate")]
    let offset = StoredValue::new(0i64);
    #[cfg(feature = "hydrate")]
    if let Ok(timer) = set_interval_with_handle(
        move || {
            seconds.set(local_seconds() + offset.get_value());
        },
        std::time::Duration::from_secs(1),
    ) {
        on_cleanup(move || timer.clear());
    }
    LabClock {
        seconds,
        #[cfg(feature = "hydrate")]
        offset,
    }
}

const START: usize = 3;
const CURSE_STOCK: usize = 4;
pub(crate) const CITY: InstanceId = 1;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Sample {
    Triangle,
    Monument,
    Postbox,
    Umbrella,
    Gym,
    Sprint,
    Clothes,
    Stranded,
    /// A card straight from the pack: what the shop sells, and the piles the
    /// lab has no script for.
    Pack(usize),
    Assigned,
    NotIt,
    SlowDown,
}
use Sample::*;
pub(crate) const DEALS: [Sample; 6] = [Monument, Triangle, Gym, Postbox, Umbrella, Clothes];

/// The type the lab's own script deals: free, and proved for a reward.
fn dealt() -> CardKind {
    CardKind::first_or_any(|kind: &CardType| kind.is_drawn() && kind.is_proved())
}

/// The type it sells unseen, with its backfires.
fn mystery() -> Option<CardKind> {
    CardKind::first(CardType::is_mystery)
}

impl Sample {
    // Ordinary challenges do not have acceptance deadlines in the pack yet.
    fn acceptance_minutes(self) -> Option<u32> {
        (self == Sprint).then_some(3)
    }

    pub(crate) fn card(self, lab: Lab) -> CardDef {
        let id = match self {
            Triangle => "city-triangle",
            Postbox | Umbrella => "scavenger-find",
            Monument => "monument",
            Gym => "public-gym",
            Sprint => "quick-snap",
            Clothes => "new-clothes",
            Stranded => "stranded",
            SlowDown => "slow-down",
            Pack(i) => return lab.pack.with_value(|p| p.cards[i].clone()),
            Assigned => "dihydrogen-monoxide",
            NotIt => "not-it",
        };
        lab.pack.with_value(|p| {
            p.cards
                .iter()
                .find(|c| c.id == id)
                .expect("lab fixture")
                .clone()
        })
    }

    pub(crate) fn vars(self) -> BTreeMap<String, String> {
        let item = match self {
            Postbox => "red postbox",
            Umbrella => "yellow umbrella",
            _ => return BTreeMap::new(),
        };
        BTreeMap::from([("item".into(), item.into())])
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Held {
    pub id: InstanceId,
    pub sample: Sample,
    pub via: AcquiredVia,
}

impl Held {
    pub fn awaiting_acceptance(self, lab: Lab) -> bool {
        self.sample.acceptance_minutes().is_some() && lab.timer(self.id).is_none()
    }

    /// The face and its accessible name must agree, including during a deal.
    pub fn visible_card(self, lab: Lab) -> CardDef {
        let mut card = self.sample.card(lab);
        if let Some(minutes) = self
            .sample
            .acceptance_minutes()
            .filter(|_| lab.timer(self.id).is_none())
        {
            card.body = format!("Accept to reveal the task. You’ll have {minutes} minutes.");
            card.verify = None;
        }
        card
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum TimerKind {
    Effect,
    Accepted,
    Assigned,
}

#[derive(Clone, Copy)]
pub(crate) struct Timer {
    pub kind: TimerKind,
    pub end: i64,
}

#[derive(Clone)]
pub(crate) struct TeamProgress {
    pub mandatory: Option<InstanceId>,
    /// The team still has to choose its mandatory challenge.
    pub owes_pick: bool,
    pub approved: BTreeMap<InstanceId, BTreeSet<String>>,
    pub timers: BTreeMap<InstanceId, Timer>,
}

impl TeamProgress {
    fn example() -> Self {
        Self {
            mandatory: Some(CITY),
            owes_pick: false,
            approved: BTreeMap::from([(CITY, BTreeSet::from(["clock".into(), "library".into()]))]),
            timers: BTreeMap::new(),
        }
    }

    pub fn done(&self, instance: InstanceId, checkpoint: &str) -> bool {
        self.approved
            .get(&instance)
            .is_some_and(|ids| ids.contains(checkpoint))
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Lab {
    pub pack: StoredValue<LoadedPack>,
    pub hand: RwSignal<Vec<Held>>,
    pub selected: RwSignal<Option<TableSelection>>,
    pub progress: RwSignal<TeamProgress>,
    pub balance: RwSignal<i64>,
    pub bonus: RwSignal<i64>,
    pub notice: RwSignal<String>,
    pub result: RwSignal<String>,
    pub outcome: RwSignal<String>,
    pub error: RwSignal<String>,
    pub pending: RwSignal<bool>,
    pub drawn: RwSignal<usize>,
    /// How many have been drawn from the other piles, by type.
    others: RwSignal<BTreeMap<CardKind, usize>>,
    pub stock: RwSignal<usize>,
    pub clock: LabClock,
    pub paused: RwSignal<Option<i64>>,
    next_id: StoredValue<InstanceId>,
}

impl Lab {
    pub fn new(pack: LoadedPack) -> Self {
        let lab = Self {
            pack: StoredValue::new(pack),
            hand: RwSignal::new(Vec::new()),
            selected: RwSignal::new(None),
            progress: RwSignal::new(TeamProgress::example()),
            balance: RwSignal::new(220),
            bonus: RwSignal::new(0),
            notice: RwSignal::new(String::new()),
            result: RwSignal::new(String::new()),
            outcome: RwSignal::new("success".into()),
            error: RwSignal::new(String::new()),
            pending: RwSignal::new(false),
            drawn: RwSignal::new(START),
            others: RwSignal::new(BTreeMap::new()),
            stock: RwSignal::new(CURSE_STOCK),
            clock: lab_clock(),
            paused: RwSignal::new(None),
            next_id: StoredValue::new(START as InstanceId),
        };
        lab.reset();
        Effect::new(move |_| lab.clock.sync(0));
        Effect::new(move |_| {
            let now = lab.now();
            let expired = lab.progress.with_untracked(|p| {
                p.timers
                    .iter()
                    .filter_map(|(&id, t)| (t.end <= now).then_some((id, t.kind)))
                    .collect::<Vec<_>>()
            });
            for (id, kind) in expired {
                if let Some(item) = lab.remove(id) {
                    let result = if kind == TimerKind::Effect {
                        "expired"
                    } else {
                        "deadline missed"
                    };
                    lab.result
                        .set(format!("{} · {result}", item.sample.card(lab).title));
                }
            }
        });
        lab
    }

    pub fn reset(self) {
        self.hand.set(
            DEALS[..START]
                .iter()
                .enumerate()
                .map(|(id, &sample)| Held {
                    id: id as InstanceId,
                    sample,
                    via: AcquiredVia::Deal,
                })
                .collect(),
        );
        self.drawn.set(START);
        self.others.set(BTreeMap::new());
        self.stock.set(CURSE_STOCK);
        self.balance.set(220);
        self.bonus.set(0);
        self.progress.set(TeamProgress::example());
        self.paused.set(None);
        self.notice.set(String::new());
        self.result.set(String::new());
        self.error.set(String::new());
        self.pending.set(false);
    }

    pub fn now(self) -> i64 {
        self.paused
            .get()
            .unwrap_or_else(|| self.clock.seconds.get())
    }

    pub fn pause(self) {
        if let Some(time) = self.paused.get_untracked() {
            self.clock.sync(time);
            self.paused.set(None);
        } else {
            self.paused.set(Some(self.clock.seconds.get_untracked()));
        }
    }

    pub fn has_city(self) -> bool {
        self.hand.with(|cards| cards.iter().any(|c| c.id == CITY))
    }

    pub fn challenges(self) -> usize {
        self.hand.with(|cards| {
            cards
                .iter()
                .filter(|c| DEALS.contains(&c.sample) || matches!(c.sample, Assigned | Sprint))
                .count()
        })
    }

    /// The pack's cards of `kind`, as many of each as it has copies.
    fn pack_cards(self, kind: CardKind) -> Vec<Sample> {
        self.pack.with_value(|p| {
            let cards = p.cards.iter().enumerate().filter(|(_, c)| c.kind == kind);
            cards.flat_map(|(i, c)| (0..c.copies).map(move |_| Pack(i))).collect()
        })
    }

    /// The top of a pile the lab has no script for.
    fn next_other(self, kind: CardKind) -> Option<Sample> {
        let drawn = self.others.with_untracked(|o| o.get(&kind).copied().unwrap_or_default());
        self.pack_cards(kind).get(drawn).copied()
    }

    fn took_other(self, kind: CardKind) {
        self.others.update(|o| *o.entry(kind).or_default() += 1);
    }

    fn draw_other(self, kind: CardKind) {
        let Some(sample) = self.next_other(kind) else { return };
        self.took_other(kind);
        self.push(sample, AcquiredVia::Draw);
        self.notice.set(format!("Drew {}.", sample.card(self).title));
    }

    fn buy_unseen(self, kind: CardKind, spend: i64) {
        if Some(kind) == mystery() {
            self.buy(Stranded, spend);
        } else if self.next_other(kind).is_some_and(|sample| self.buy(sample, spend)) {
            self.took_other(kind);
        }
    }

    fn push(self, sample: Sample, via: AcquiredVia) -> InstanceId {
        let id = self.next_id.get_value();
        self.next_id.set_value(id + 1);
        self.hand
            .update(|cards| cards.push(Held { id, sample, via }));
        id
    }

    fn remove(self, id: InstanceId) -> Option<Held> {
        let item = self.hand.try_update(|cards| {
            let at = cards.iter().position(|c| c.id == id)?;
            Some(cards.remove(at))
        })??;
        self.progress.update(|p| {
            p.approved.remove(&id);
            p.timers.remove(&id);
            if p.mandatory == Some(id) {
                p.mandatory = None;
            }
        });
        if matches!(self.selected.get_untracked(), Some(TableSelection::Card(c, _)) if c == id) {
            self.close();
        }
        Some(item)
    }

    /// Someone else claims The Box, and the team has to choose a challenge.
    pub fn tagged(self) {
        self.progress.update(|p| {
            p.mandatory = None;
            p.owes_pick = true;
        });
        self.selected.set(Some(TableSelection::Mandatory));
    }

    pub fn draw(self, number: usize, reward: bool) {
        if self.paused.get_untracked().is_some() {
            return;
        }
        let start = self.drawn.get_untracked();
        let count = if reward {
            number
        } else {
            number.min(LIMIT.saturating_sub(self.challenges()))
        };
        let end = (start + count).min(DEALS.len());
        if start >= end {
            return;
        }
        self.drawn.set(end);
        for &sample in &DEALS[start..end] {
            self.push(
                sample,
                if reward {
                    AcquiredVia::Reward
                } else {
                    AcquiredVia::Draw
                },
            );
        }
        self.notice.set(if end == start + 1 {
            let sample = DEALS[start];
            let c = sample.card(self);
            format!(
                "Drew {}. {}",
                c.title,
                interpolate_vars(&c.body, &sample.vars())
            )
        } else {
            format!("Received {} challenges.", end - start)
        });
    }

    pub fn close(self) {
        self.selected.set(None);
        self.after_close();
    }

    /// An incoming curse waits until the inspector closes.
    pub fn after_close(self) {
        if self.pending.get_untracked() {
            self.pending.set(false);
            self.receive();
        }
    }

    pub fn timer(self, id: InstanceId) -> Option<Timer> {
        self.progress.with(|p| p.timers.get(&id).copied())
    }

    fn start(self, id: InstanceId, kind: TimerKind, secs: u32) {
        let end = untrack(|| self.now()) + i64::from(secs);
        self.progress.update(|p| {
            p.timers.entry(id).or_insert(Timer { kind, end });
        });
    }

    pub fn timed_challenge(self) {
        self.push(Sprint, AcquiredVia::Draw);
    }

    pub fn accept(self, item: Held) {
        if let Some(minutes) = item.sample.acceptance_minutes() {
            self.start(item.id, TimerKind::Accepted, minutes * 60);
        }
    }

    pub fn assign(self) {
        let id = self.push(Assigned, AcquiredVia::Incoming);
        self.start(
            id,
            TimerKind::Assigned,
            NotIt.card(self).deadline_secs().unwrap(),
        );
        self.notice
            .set("Not It! Complete the assigned challenge within three minutes.".into());
    }

    fn activate(self, id: InstanceId, sample: Sample) -> bool {
        for effect in sample.card(self).effects {
            if let CardEffectSpec::Lethargy { duration_secs }
            | CardEffectSpec::Bearing { duration_secs } = effect
            {
                self.start(id, TimerKind::Effect, duration_secs);
                return true;
            }
        }
        false
    }

    pub fn use_power(self, item: Held) {
        if !self.activate(item.id, item.sample) {
            self.remove(item.id);
            // Sample answers, no location data is requested in the lab.
            self.result.set(
                if item.sample.card(self).id == "echo" {
                    "Echo · The Box is in Esplanade."
                } else {
                    "The Box is within 500 metres"
                }
                .into(),
            );
        }
    }

    /// A card swiped up from the hand: a helpful one goes to work, a hostile
    /// one leaves as if played on another team.
    pub fn play(self, id: InstanceId) {
        let Some(item) = self.held(id) else { return };
        let card = item.sample.card(self);
        if card.kind.is_helpful() {
            self.use_power(item);
        } else {
            self.remove(id);
            self.notice.set(format!("{} played on another team.", card.title));
        }
    }

    pub fn receive(self) {
        if self.selected.with_untracked(Option::is_some) {
            self.pending.set(true);
            return;
        }
        let id = self.push(SlowDown, AcquiredVia::Incoming);
        self.activate(id, SlowDown);
        self.notice
            .set("Slow Down is active. Walk only for five minutes.".into());
    }

    pub fn approve(self, item: Held, checkpoint: Option<&str>) {
        if self.paused.get_untracked().is_some()
            || item.awaiting_acceptance(self)
            || self.timer(item.id).is_some_and(|t| t.end <= self.now())
        {
            return;
        }
        let card = item.sample.card(self);
        if let Some(key) = checkpoint {
            let status = self
                .progress
                .with_untracked(|p| CardStatus::for_card(&card, None, |key| p.done(item.id, key)));
            if status.checkpoint(key) != CheckpointState::Open {
                return;
            }
            let Ok(payout) = card.checkpoint_payout(key, None) else {
                return;
            };
            self.progress.update(|p| {
                p.approved.entry(item.id).or_default().insert(key.into());
            });
            self.pay(payout);
        }
        if !self
            .progress
            .with_untracked(|p| card.checkpoints.iter().all(|c| p.done(item.id, &c.id)))
        {
            return;
        }
        let Ok(payout) = card.completion_payout(None) else {
            return;
        };
        if self.remove(item.id).is_some() {
            self.pay(payout);
            self.result.set(format!("✓ {} complete", card.title));
        }
    }

    // The fixture deck has a fixed order and one playable curse.
    fn pay(self, payout: Payout) {
        self.balance.update(|b| *b += payout.cash);
        self.bonus.update(|b| *b += payout.time_secs);
        for grant in payout.grants {
            let count = match grant {
                CardGrant::Draw { deck, count } if deck == dealt() => {
                    self.draw(count.into(), true);
                    continue;
                }
                CardGrant::Draw { deck, count } if deck.is_mystery() => count,
                CardGrant::Mystery { .. } => 1,
                CardGrant::Draw { .. } => continue,
            };
            for _ in 0..usize::from(count).min(self.stock.get_untracked()) {
                self.stock.update(|s| *s -= 1);
                self.push(Stranded, AcquiredVia::Reward);
            }
        }
    }

    /// Whether the team could buy it.
    pub fn buy(self, sample: Sample, price: i64) -> bool {
        let outcome = self.outcome.get_untracked();
        if self.paused.get_untracked().is_some()
            || (sample == Stranded && self.stock.get_untracked() == 0)
        {
            return false;
        }
        if self.balance.get_untracked() < price || outcome == "fail" {
            self.error.set(
                if outcome == "fail" {
                    "Purchase declined. Try again."
                } else {
                    "Not enough cash."
                }
                .into(),
            );
            return false;
        }
        self.balance.update(|v| *v -= price);
        if sample == Stranded {
            self.stock.update(|s| *s -= 1);
            let backfire = outcome == "backfire";
            let id = self.push(
                if backfire { SlowDown } else { Stranded },
                if backfire {
                    AcquiredVia::Backfire
                } else {
                    AcquiredVia::Shop
                },
            );
            if backfire {
                self.activate(id, SlowDown);
                self.notice
                    .set("Backfire! Slow Down is active on your team.".into());
            } else {
                self.notice.set("Stranded added to hand.".into());
            }
        } else {
            self.push(sample, AcquiredVia::Shop);
            self.notice
                .set(format!("{} added to hand.", sample.card(self).title));
        }
        self.close();
        true
    }

    pub fn held(self, id: InstanceId) -> Option<Held> {
        self.hand
            .with_untracked(|cards| cards.iter().find(|c| c.id == id).copied())
    }

    pub fn buy_power(self, card_id: &str) {
        let found = self.pack.with_value(|p| {
            p.cards.iter().enumerate().find_map(|(i, c)| {
                (c.id == card_id).then(|| (Pack(i), c.economy.as_ref().and_then(|e| e.cost_cash)))
            })
        });
        if let Some((sample, Some(price))) = found {
            self.buy(sample, price);
        }
    }

    /// What a player would see, built the way the server builds it.
    pub fn table(self) -> TableState {
        let pack_id = self.pack.with_value(|p| p.manifest.pack.id.clone());
        let paused_at = self.paused.get();
        let face = |sample: Sample, card| CardFace::new(pack_id.clone(), card, sample.vars());
        let cards = self
            .hand
            .get()
            .into_iter()
            .map(|held| {
                let card = held.visible_card(self);
                let hostile = card.kind.hostile;
                let seal = self.timer(held.id).map(|timer| {
                    let kind = match timer.kind {
                        TimerKind::Assigned => SealKind::Assigned {
                            by: NotIt.card(self).title,
                            backfired: false,
                            cost: None,
                        },
                        TimerKind::Accepted => SealKind::Deadline,
                        TimerKind::Effect if hostile => SealKind::Hostile,
                        TimerKind::Effect => SealKind::Benefit,
                    };
                    let countdown = match paused_at {
                        Some(at) => Countdown::Paused {
                            remaining_secs: timer.end - at,
                        },
                        None => Countdown::Running { ends_at: timer.end },
                    };
                    Seal::new(kind, countdown)
                });
                let status = self
                    .progress
                    .with(|p| CardStatus::for_card(&card, seal, |id| p.done(held.id, id)));
                TableCard {
                    instance_id: held.id,
                    face: face(held.sample, card),
                    acquired_via: held.via,
                    status,
                }
            })
            .collect::<Vec<_>>();
        let held = |kind: CardKind| {
            let of_kind = cards.iter().filter(|c| c.face.card().kind == kind && c.status.seal.is_none());
            of_kind.count() as u32
        };
        let supply = |kind: CardKind| {
            let supply = Supply { held: held(kind), discard_fee: None, ..Supply::new(kind) };
            if kind == dealt() {
                Supply {
                    left: Some((DEALS.len() - self.drawn.get()) as u32),
                    held: self.challenges() as u32,
                    limit: Some(LIMIT as u32),
                    ..supply
                }
            } else if Some(kind) == mystery() {
                Supply { left: Some(self.stock.get() as u32), limit: None, ..supply }
            } else if kind.has_pile() {
                let drawn = self.others.with(|o| o.get(&kind).copied().unwrap_or_default());
                Supply { left: Some((self.pack_cards(kind).len() - drawn) as u32), ..supply }
            } else {
                let offers = self.pack_cards(kind).into_iter().filter_map(|sample| {
                    let card = sample.card(self);
                    let price = card.economy.as_ref()?.cost_cash?;
                    Some(ShopOffer {
                        card_id: card.id.clone(),
                        price,
                        face: face(sample, card),
                    })
                });
                Supply { offers: offers.collect(), ..supply }
            }
        };
        TableState {
            supplies: CardKind::all().map(supply).collect(),
            claim_lock: self
                .progress
                .with(|p| (p.owes_pick || p.mandatory.is_some()).then_some(ClaimLock { id: 1, instance_id: p.mandatory })),
            cards,
            ..TableState::default()
        }
    }

    pub fn actions(self) -> TableActions {
        TableActions {
            draw: Some(Callback::new(move |kind| match kind == dealt() {
                true => self.draw(1, false),
                false => self.draw_other(kind),
            })),
            buy_unseen: Some(Callback::new(move |(kind, spend)| self.buy_unseen(kind, spend))),
            buy: Some(Callback::new(move |card_id: String| {
                self.buy_power(&card_id)
            })),
            checkpoint: Callback::new(move |(id, key): (InstanceId, String)| {
                if let Some(item) = self.held(id) {
                    // The lab has no camera: sending proof completes the step.
                    let single = key == card_studio::schema::SINGLE_STEP_CHECKPOINT;
                    self.approve(item, (!single).then_some(key.as_str()));
                }
            }),
            appeal: None,
            play: Some(Callback::new(move |id| self.play(id))),
            lock_in: Some(Callback::new(move |(id, _)| {
                self.progress.update(|p| {
                    p.mandatory = Some(id);
                    p.owes_pick = false;
                });
            })),
        }
    }
}
