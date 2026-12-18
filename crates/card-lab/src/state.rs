//! Local simulations only. Keep fixture rules and time separate from the reusable fan.
use crate::lab::LIMIT;
use card_studio::{
    card_motion::{Arrival, CardAnchor},
    card_view::interpolate_vars,
    schema::{CardActionSpec, CardDef, CardEffectSpec, CardKind, LoadedPack},
};
use leptos::prelude::*;
use std::collections::{BTreeMap, BTreeSet};

pub(crate) fn format_duration(total_secs: i64) -> String {
    let s = total_secs.max(0);
    let hours = s / 3600;
    let mins = (s % 3600) / 60;
    let secs = s % 60;
    if hours > 0 {
        format!("{hours}:{mins:02}:{secs:02}")
    } else {
        format!("{mins:02}:{secs:02}")
    }
}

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
pub(crate) const CITY: usize = 1;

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
    Power(usize),
    Assigned,
    NotIt,
    SlowDown,
}
use Sample::*;
pub(crate) const DEALS: [Sample; 6] = [Monument, Triangle, Gym, Postbox, Umbrella, Clothes];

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
            Power(i) => return lab.pack.with_value(|p| p.cards[i].clone()),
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
    pub id: usize,
    pub sample: Sample,
    pub arrival: Arrival,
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
        }
        card
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Selection {
    Inspect(Held, CardAnchor),
    Curse(CardAnchor),
    Power(CardAnchor),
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
    pub mandatory: Option<usize>,
    pub approved: BTreeMap<usize, BTreeSet<String>>,
    pub timers: BTreeMap<usize, Timer>,
}

impl TeamProgress {
    fn example() -> Self {
        Self {
            mandatory: Some(CITY),
            approved: BTreeMap::from([(CITY, BTreeSet::from(["clock".into(), "library".into()]))]),
            timers: BTreeMap::new(),
        }
    }

    pub fn done(&self, instance: usize, checkpoint: &str) -> bool {
        self.approved
            .get(&instance)
            .is_some_and(|ids| ids.contains(checkpoint))
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Lab {
    pub pack: StoredValue<LoadedPack>,
    pub hand: RwSignal<Vec<Held>>,
    pub selected: RwSignal<Option<Selection>>,
    pub progress: RwSignal<TeamProgress>,
    pub balance: RwSignal<i64>,
    pub bonus: RwSignal<i64>,
    pub spend: RwSignal<i64>,
    pub notice: RwSignal<String>,
    pub result: RwSignal<String>,
    pub outcome: RwSignal<String>,
    pub error: RwSignal<String>,
    pub pending: RwSignal<bool>,
    pub drawn: RwSignal<usize>,
    pub stock: RwSignal<usize>,
    pub clock: LabClock,
    pub paused: RwSignal<Option<i64>>,
    next_id: StoredValue<usize>,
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
            spend: RwSignal::new(50),
            notice: RwSignal::new(String::new()),
            result: RwSignal::new(String::new()),
            outcome: RwSignal::new("success".into()),
            error: RwSignal::new(String::new()),
            pending: RwSignal::new(false),
            drawn: RwSignal::new(START),
            stock: RwSignal::new(CURSE_STOCK),
            clock: lab_clock(),
            paused: RwSignal::new(None),
            next_id: StoredValue::new(START),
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
                    id,
                    sample,
                    arrival: Arrival::Resting,
                })
                .collect(),
        );
        self.drawn.set(START);
        self.stock.set(CURSE_STOCK);
        self.balance.set(220);
        self.bonus.set(0);
        self.spend.set(50);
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

    pub fn powers(self) -> Vec<Sample> {
        self.pack.with_value(|p| {
            p.cards
                .iter()
                .enumerate()
                .filter_map(|(i, c)| (c.kind == CardKind::Powerup).then_some(Power(i)))
                .collect()
        })
    }

    fn push(self, sample: Sample, arrival: Arrival) -> usize {
        let id = self.next_id.get_value();
        self.next_id.set_value(id + 1);
        self.hand.update(|cards| {
            cards.push(Held {
                id,
                sample,
                arrival,
            })
        });
        id
    }

    fn remove(self, id: usize) -> Option<Held> {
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
        if matches!(self.selected.get_untracked(), Some(Selection::Inspect(c,_)) if c.id == id) {
            self.close();
        }
        Some(item)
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
            self.push(sample, Arrival::Deal("challenge-stack"));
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

    pub fn open(self, view: Selection) {
        self.error.set(String::new());
        self.selected.set(Some(view));
    }

    pub fn close(self) {
        self.selected.set(None);
        if self.pending.get_untracked() {
            self.pending.set(false);
            self.receive();
        }
    }

    pub fn timer(self, id: usize) -> Option<Timer> {
        self.progress.with(|p| p.timers.get(&id).copied())
    }

    fn start(self, id: usize, kind: TimerKind, secs: u32) {
        let end = untrack(|| self.now()) + i64::from(secs);
        self.progress.update(|p| {
            p.timers.entry(id).or_insert(Timer { kind, end });
        });
    }

    pub fn timed_challenge(self) {
        self.push(Sprint, Arrival::Deal("challenge-stack"));
    }

    pub fn accept(self, item: Held) {
        if let Some(minutes) = item.sample.acceptance_minutes() {
            self.start(item.id, TimerKind::Accepted, minutes * 60);
        }
    }

    pub fn assign(self) {
        let id = self.push(Assigned, Arrival::Incoming);
        self.start(
            id,
            TimerKind::Assigned,
            NotIt.card(self).deadline_secs().unwrap(),
        );
        self.notice
            .set("Not It! Complete the assigned challenge within three minutes.".into());
    }

    fn activate(self, id: usize, sample: Sample) -> bool {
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
                    "Echo · Sector 3"
                } else {
                    "The Box is within 500 metres"
                }
                .into(),
            );
        }
    }

    pub fn receive(self) {
        if self.selected.with_untracked(Option::is_some) {
            self.pending.set(true);
            return;
        }
        let id = self.push(SlowDown, Arrival::Incoming);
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
            self.progress.update(|p| {
                p.approved.entry(item.id).or_default().insert(key.into());
            });
        }
        if !self
            .progress
            .with_untracked(|p| card.checkpoints.iter().all(|c| p.done(item.id, &c.id)))
        {
            return;
        }
        if self.remove(item.id).is_none() {
            return;
        }
        let economy = card.economy.unwrap_or_default();
        self.balance.update(|b| *b += economy.reward_cash);
        self.bonus.update(|b| *b += economy.reward_time_secs);
        if card
            .on_complete
            .iter()
            .any(|a| matches!(a, CardActionSpec::GrantCurseCard { .. }))
            && self.stock.get_untracked() > 0
        {
            self.stock.update(|s| *s -= 1);
            self.push(Stranded, Arrival::Reveal("curse-stack"));
        }
        self.result.set(format!("✓ {} complete", card.title));
    }

    pub fn buy(self, sample: Sample, price: i64) {
        let outcome = self.outcome.get_untracked();
        if self.paused.get_untracked().is_some()
            || (sample == Stranded && self.stock.get_untracked() == 0)
        {
            return;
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
            return;
        }
        self.balance.update(|v| *v -= price);
        if sample == Stranded {
            self.stock.update(|s| *s -= 1);
            let backfire = outcome == "backfire";
            let id = self.push(
                if backfire { SlowDown } else { Stranded },
                Arrival::Lottery { backfire },
            );
            if backfire {
                self.activate(id, SlowDown);
                self.notice
                    .set("Backfire! Slow Down is active on your team.".into());
            } else {
                self.notice.set("Stranded added to hand.".into());
            }
        } else {
            self.push(sample, Arrival::FaceUp("power-shop"));
            self.notice
                .set(format!("{} added to hand.", sample.card(self).title));
        }
        self.close();
    }
}
