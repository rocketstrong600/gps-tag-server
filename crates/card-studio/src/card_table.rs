//! The card table: the draw piles, the hand fan, the shops and the card
//! inspector. It renders a [`TableState`] and reports taps through
//! [`TableActions`]. It never calls the server or keeps game state, so the
//! game, the GM view and the Card Lab drive the same UI from their own data.
//!
//! Later features plug in rather than adding flags here: per-card buttons go
//! in `card_actions`, what a card in play tells its team in `reading`, extra
//! inspector content in `inspector_extra`, and new checkpoint or seal states
//! in the [model](model).
mod face;
pub mod model;

pub use flow::duration::format_duration;
pub use model::*;

use leptos::prelude::*;
use std::collections::BTreeSet;

use crate::{
    card_drawing::CardDrawing,
    card_motion::{centre, hop, Arrival, CardAnchor, CardFan, CardInspection, CardSlot, FanDots, SwipeUp},
    card_type::{one_of, sentence_start, CardKind, CardType},
    card_view::{build_pack_fonts_css, region_font_vars, CardView},
    rules::OddsBands,
    schema::{CaptureMode, SINGLE_STEP_CHECKPOINT},
};

/// What the inspector is showing.
#[derive(Clone, Copy)]
pub enum TableSelection {
    Card(InstanceId, CardAnchor),
    /// Buying one of a type unseen.
    Mystery(CardKind, CardAnchor),
    /// Buying one of a type face up.
    Shop(CardKind, CardAnchor),
    /// The team's cards to prove, to lock in the one that lets it claim again.
    Mandatory,
}

/// What the table's viewer can ask for. The caller runs each request and
/// answers with a new [`TableState`] or a message in the table's `error`
/// signal. A pile without its action only shows its count, and a shop is only
/// there with `buy`, so the Gamemaster's view of a team leaves them out.
#[derive(Clone, Copy)]
pub struct TableActions {
    pub draw: Option<Callback<CardKind>>,
    /// A mystery type, and the spend the player chose.
    pub buy_unseen: Option<Callback<(CardKind, i64)>>,
    /// The `card_id` of a [`ShopOffer`].
    pub buy: Option<Callback<String>>,
    /// A checkpoint's ID on a held card: `"default"` for a card's single
    /// proof, which only the player's table lists.
    pub checkpoint: Callback<(InstanceId, String)>,
    /// Appeal a rejected attempt, by submission ID. Rejected steps offer it
    /// only when this is set and the card allows appeals.
    pub appeal: Option<Callback<i64>>,
    /// A held card swiped up to play. The host plays it, or
    /// first asks what to play it on, and reports where the card is through
    /// the table's `throw`. A card that came back with an answer
    /// ([`TableCard::returned`]) is swiped up to trash it.
    pub play: Option<Callback<InstanceId>>,
    /// Lock in a card as the one that lets the team claim again, for the
    /// [`ClaimLock::id`] the choice opened for. The host opens the choice with
    /// [`TableSelection::Mandatory`]. Once the team has made it, that gives way
    /// to the card, or closes if a teammate did.
    pub lock_in: Option<Callback<(InstanceId, i64)>>,
}

/// Renders a card face from the catalog, or nothing while `face` is `None`.
#[component]
pub fn CardFaceView(
    #[prop(into)] face: Signal<Option<CardFace>>,
    #[prop(default = None)] back: Option<Signal<bool>>,
    /// Turn to the template's details face, filled with `details_content`.
    #[prop(default = None)]
    details: Option<Signal<bool>>,
    #[prop(default = None)] details_content: Option<ViewFn>,
    /// What the card tells its team, drawn over its art.
    #[prop(default = None)]
    drawing: Option<CardDrawing>,
) -> impl IntoView {
    let catalog = expect_context::<StoredValue<CardCatalog>>();
    move || {
        face.get()
            .map(|face| render_face(catalog, face, back, details, details_content.clone(), drawing.clone()))
    }
}

fn render_face(
    catalog: StoredValue<CardCatalog>,
    face: CardFace,
    back: Option<Signal<bool>>,
    details: Option<Signal<bool>>,
    details_content: Option<ViewFn>,
    drawing: Option<CardDrawing>,
) -> AnyView {
    let CardFace { pack_id, card } = face;
    catalog.with_value(|catalog| {
        let Some(style) = catalog.style(&pack_id) else {
            return ().into_any();
        };
        let Some(template) = style.templates.get(&card.template).cloned() else {
            return ().into_any();
        };
        let channel = card
            .channel
            .as_ref()
            .and_then(|key| style.channels.get(key).cloned());
        view! {
            <CardView pack_id=pack_id card=card template=template fonts=style.fonts.clone()
                channel=channel asset_base_url=style.asset_base_url.clone()
                show_back=back show_details=details details_content=details_content drawing=drawing />
        }
        .into_any()
    })
}

/// The `@font-face` rules for every pack in the catalog.
#[component]
pub fn CatalogFonts() -> impl IntoView {
    let catalog = expect_context::<StoredValue<CardCatalog>>();
    let css = catalog.with_value(|catalog| {
        catalog
            .packs
            .iter()
            .map(|(id, style)| {
                build_pack_fonts_css(id, &style.fonts, style.asset_base_url.as_deref())
            })
            .collect::<String>()
    });
    (!css.is_empty()).then(move || view! { <style>{css}</style> })
}

/// Which way the open card is turned, besides over.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Side {
    #[default]
    Front,
    /// Its checkpoints, or its proof.
    Steps,
    /// What it tells the team while it's in play.
    Reading,
}

/// Everything the table's parts share. Cheap to copy.
#[derive(Clone, Copy)]
struct Table {
    catalog: StoredValue<CardCatalog>,
    state: Signal<TableState>,
    actions: TableActions,
    selection: RwSignal<Option<TableSelection>>,
    error: RwSignal<String>,
    paused: Signal<bool>,
    now: Signal<i64>,
    spend: RwSignal<i64>,
    /// The mystery type `spend` is for.
    spend_on: StoredValue<Option<CardKind>>,
    quote: Option<Signal<Option<OddsQuote>>>,
    balance: Signal<Option<i64>>,
    gm: bool,
    reveal: Option<RwSignal<Option<InstanceId>>>,
    on_close: Option<Callback<()>>,
    side: RwSignal<Side>,
    reading: Option<Callback<InstanceId, AnyView>>,
    throw: Signal<Option<Throw>>,
    choice_front: RwSignal<Option<InstanceId>>,
    /// Never mounted, so a card opened from it is simply there, without
    /// travelling from the hand and back.
    in_place: CardAnchor,
}

impl Table {
    fn open(self, selection: TableSelection) {
        self.error.set(String::new());
        // The amount is for one type's prices, so another starts again.
        if let TableSelection::Mystery(kind, _) = selection {
            if self.spend_on.get_value() != Some(kind) {
                self.spend_on.set_value(Some(kind));
                let least = self.state.with_untracked(|s| s.supply(kind).spends().0);
                if self.spend.get_untracked() != least {
                    self.spend.set(least);
                }
            }
        }
        // A card in play opens at what it has to tell, and one whose proof
        // was turned down at why.
        let tells = matches!(selection, TableSelection::Card(id, _) if self.reading_label(id).is_some());
        let refused = matches!(selection, TableSelection::Card(id, _) if self.refused(id));
        self.side.set(match (refused, tells) {
            (true, _) => Side::Steps,
            (_, true) => Side::Reading,
            _ => Side::Front,
        });
        self.selection.set(Some(selection));
    }

    /// Whether the card's single proof was turned down, and is still to do.
    fn refused(self, id: InstanceId) -> bool {
        !self.gm && self.state.with_untracked(|s| {
            s.card(id).is_some_and(|c| {
                !c.face.card.standing && c.face.card.checkpoints.is_empty() && c.status.mark(SINGLE_STEP_CHECKPOINT) == Mark::Refused
            })
        })
    }

    /// Open a card at its checkpoints or verdict, or turn it there if it's
    /// already open. It never takes the place of another card, whose camera
    /// may be open: the mark on it in the hand says there's news.
    fn open_steps(self, id: InstanceId, anchor: CardAnchor) {
        match self.selection.get_untracked() {
            None => self.open(TableSelection::Card(id, anchor)),
            Some(TableSelection::Card(open, _)) if open == id => {}
            Some(_) => return,
        }
        self.side.set(Side::Steps);
    }

    /// What a held card has to show for being in play, as its button says it.
    fn reading_label(self, id: InstanceId) -> Option<&'static str> {
        self.reading?;
        self.state
            .with_untracked(|s| s.card(id)?.status.in_play.as_ref()?.reading())
    }

    /// Whether the card is back with an answer. One never turns into the
    /// other while it's in the hand: a card leaves it to be played.
    fn returned(self, id: InstanceId) -> bool {
        self.state.with_untracked(|s| s.card(id).is_some_and(TableCard::returned))
    }

    fn close(self) {
        self.selection.set(None);
        if let Some(on_close) = self.on_close {
            on_close.run(());
        }
    }

    fn face(self, id: InstanceId) -> Memo<Option<CardFace>> {
        Memo::new(move |_| self.state.with(|s| s.card(id).map(|c| c.face.clone())))
    }

    fn status(self, id: InstanceId) -> Memo<CardStatus> {
        Memo::new(move |_| {
            self.state
                .with(|s| s.card(id).map(|c| c.status.clone()))
                .unwrap_or_default()
        })
    }

    fn supply(self, kind: CardKind) -> Memo<Supply> {
        Memo::new(move |_| self.state.with(|s| s.supply(kind)))
    }

    /// The artwork on top of a pile.
    fn pile_back(self, kind: CardKind) -> String {
        self.catalog.with_value(|c| c.backs.get(&kind).cloned().unwrap_or_default())
    }

    fn claim_lock(self, id: InstanceId) -> Memo<bool> {
        Memo::new(move |_| self.state.with(|s| s.is_claim_lock(id)))
    }
}

/// A team's table. `selection` and `error` belong to the caller so it can
/// close a shop after a purchase or report a refused request. `now` is the
/// game clock in server seconds. Provide one `StoredValue<CardCatalog>` in
/// the parent and render [CatalogFonts] once alongside the table.
#[component]
pub fn HandTable(
    #[prop(into)] state: Signal<TableState>,
    actions: TableActions,
    selection: RwSignal<Option<TableSelection>>,
    error: RwSignal<String>,
    #[prop(into)] paused: Signal<bool>,
    #[prop(into)] now: Signal<i64>,
    /// A missing balance prevents purchases until the scoreboard loads.
    #[prop(optional, into)]
    balance: Signal<Option<i64>>,
    #[prop(optional)] gm: bool,
    /// Buttons for a held card, shown under it in the inspector.
    #[prop(optional)]
    card_actions: Option<Callback<InstanceId, AnyView>>,
    /// What a card in play tells the team, drawn on the card itself: a
    /// compass, or the readings so far. The card opens at it. Asked for only
    /// while [`InPlay::reading`] names one.
    #[prop(optional)]
    reading: Option<Callback<InstanceId, AnyView>>,
    /// Content after a card's buttons in the inspector.
    #[prop(optional, into)]
    inspector_extra: ViewFn,
    /// Runs after the inspector closes, however it closed.
    #[prop(optional)]
    on_close: Option<Callback<()>>,
    /// The card the fan opens on.
    #[prop(optional)]
    initial: usize,
    /// The resync generation `state` was fetched under. When it changes, the
    /// cards in that state are taken as already in hand instead of arriving,
    /// so a reconnect or resync doesn't replay them. Change it no later than
    /// the state it describes.
    #[prop(optional, into)]
    baseline: Signal<u64>,
    /// The spend a mystery shop is at, for a host that previews it against the
    /// live deck. The table starts it at the minimum of the type it opens.
    #[prop(optional)]
    spend: Option<RwSignal<i64>>,
    /// The host's latest quote of the open shop's odds against the live deck. The
    /// shop shows a quote, and sells, only while it matches the spend and the
    /// shop revision. Without a quoting host it shows the formula's bands.
    #[prop(optional)]
    odds: Option<Signal<Option<OddsQuote>>>,
    /// Set to a held card to open it in the inspector, as a link to it would.
    /// The table clears it once the card is open.
    #[prop(optional)]
    reveal: Option<RwSignal<Option<InstanceId>>>,
    /// How the fan lays out the hand, for a host that remembers the choice.
    /// Starts at the dealt order when the table owns it.
    #[prop(optional)]
    order: Option<RwSignal<HandOrder>>,
    /// The card being played, from the swipe until the server answers.
    #[prop(optional, into)]
    throw: Signal<Option<Throw>>,
    /// Follows the card in front in the choice of mandatory card, for a
    /// host that needs to know when the team has seen one.
    #[prop(optional)]
    choice_front: RwSignal<Option<InstanceId>>,
) -> impl IntoView {
    let catalog = expect_context::<StoredValue<CardCatalog>>();
    let order = order.unwrap_or_default();
    let table = Table {
        catalog,
        state,
        actions,
        selection,
        error,
        paused,
        now,
        spend: spend.unwrap_or_default(),
        spend_on: StoredValue::new(None),
        quote: odds,
        balance,
        gm,
        reveal,
        on_close,
        side: RwSignal::new(Side::Front),
        reading,
        throw,
        choice_front,
        in_place: CardAnchor::new(),
    };
    // Cards on the first render, or in the first state of a new baseline, are
    // already in hand; only later ones arrive.
    let in_hand = move || state.with_untracked(|s| s.ids().into_iter().collect::<BTreeSet<_>>());
    let seen = StoredValue::new(in_hand());
    let generation = StoredValue::new(baseline.get_untracked());
    let rebaseline = move || {
        let current = baseline.get_untracked();
        if generation.get_value() != current {
            generation.set_value(current);
            seen.set_value(in_hand());
        }
    };
    // Eagerly, for a new baseline that brings no new cards, and from `arrival`,
    // which can run first when it does.
    Effect::new(move |_| {
        baseline.track();
        rebaseline();
    });
    let arrival = move |id: InstanceId| {
        rebaseline();
        if !seen
            .try_update_value(|seen| seen.insert(id))
            .unwrap_or(false)
        {
            return Arrival::Resting;
        }
        state.with_untracked(|s| s.card(id).map_or(Arrival::Resting, TableCard::arrival))
    };
    // A card that left the hand arrives again if it comes back.
    Effect::new(move |_| {
        let ids = state.with(TableState::ids);
        seen.update_value(|seen| seen.retain(|id| ids.contains(id)));
    });
    // A card that leaves the hand takes its inspector with it.
    Effect::new(move |_| {
        if let Some(TableSelection::Card(id, _)) = selection.get() {
            if state.with(|s| s.card(id).is_none()) {
                table.close();
            }
        }
    });
    view! {
        <section class="table-piles" aria-label="Decks and shop" style=format!("--piles: {}", CardKind::all().len())>
            {CardKind::all().map(|kind| match kind.has_pile() {
                true => view! { <Pile table=table kind=kind /> }.into_any(),
                false => view! { <ShopPile table=table kind=kind /> }.into_any(),
            }).collect_view()}
        </section>
        <CardFan initial=initial tools=move || view! { <SortToggle state=state order=order /> }>
            <For each=move || state.with(|s| s.ordered_ids(order.get())) key=|id| *id
                children=move |id| view! { <HandCard table=table id=id arrival=arrival(id) /> } />
        </CardFan>
        {move || selection.get().map(|selected| match selected {
            TableSelection::Card(id, origin) => view! {
                <CardInspector table=table id=id origin=origin card_actions=card_actions
                    extra=inspector_extra.clone() />
            }.into_any(),
            TableSelection::Mystery(kind, origin) => view! {
                <CardInspection label=format!("Mystery {}", kind.one()) origin=Some(origin)
                    on_close=Callback::new(move |()| table.close())>
                    <MysteryShop table=table kind=kind />
                </CardInspection>
            }.into_any(),
            TableSelection::Shop(kind, origin) => view! {
                <CardInspection label=kind.plural.clone() origin=Some(origin)
                    on_close=Callback::new(move |()| table.close())>
                    <FaceUpShop table=table kind=kind />
                </CardInspection>
            }.into_any(),
            TableSelection::Mandatory => view! {
                <CardInspection label=mandatory_label()
                    on_close=Callback::new(move |()| table.close())>
                    <MandatoryPick table=table />
                </CardInspection>
            }.into_any(),
        })}
    }
    .into_any()
}

fn mandatory_label() -> String {
    format!("Mandatory {}", one_of(CardType::is_proved))
}

/// The team's own cards that a play can hand to another team, in a fan as in
/// the shop. Swiping one up sends it off.
#[component]
pub fn HandOver(
    #[prop(into)] state: Signal<TableState>,
    /// The cards to choose from.
    #[prop(into)]
    cards: Signal<Vec<InstanceId>>,
    /// Why nothing can go now, such as "Paused".
    #[prop(into)]
    blocked: Signal<Option<String>>,
    /// The chosen card is on its way.
    #[prop(into)]
    sending: Signal<bool>,
    #[prop(into)] now: Signal<i64>,
    on_send: Callback<InstanceId>,
) -> impl IntoView {
    let marks = Callback::new(move |id: InstanceId| {
        let marks = move || state.with(|s| {
            let card = s.card(id)?;
            let steps = card.face.card.checkpoints.iter();
            Some(steps.map(|step| card.status.mark(&step.id)).collect::<Vec<_>>()).filter(|m| !m.is_empty())
        });
        (move || marks().map(|marks| view! {
            <span class="card-lock">
                {marks.into_iter().map(|mark| view! { <CheckMark mark=mark /> }).collect_view()}
            </span>
        })).into_any()
    });
    view! {
        <ChoiceFan label=format!("{} to pass on", sentence_start(&one_of(|t| t.can_pass))) verb="Pass on" state=state cards=cards blocked=blocked
            sending=sending thrown=sending now=now marks=marks on_send=on_send />
    }
}

/// The team's cards to prove, to lock in the one that lets it claim again. It's
/// for good and binds the whole team, so no card is chosen to start with, and
/// one swipe is never enough.
#[component]
fn MandatoryPick(table: Table) -> impl IntoView {
    let cards = Memo::new(move |_| table.state.with(TableState::pickable));
    let sent = RwSignal::new(None::<InstanceId>);
    let sending = Signal::derive(move || sent.with(Option::is_some));
    let asked = move |s: &TableState| s.pick_pending().then_some(s.claim_lock?.id);
    // A new holder asks anew, even if the team has answered in
    // between, so what was chosen here never carries over.
    let lock = table.state.with_untracked(asked);
    Effect::new(move |_| {
        if lock.is_some() && table.state.with(asked) == lock {
            // Refused: the card can go again.
            if !table.paused.get() {
                sent.set(None);
            }
            return;
        }
        match sent.get_untracked().filter(|&id| table.state.with_untracked(|s| s.is_claim_lock(id))) {
            // It stays up, now with its padlock and the tab for its proof.
            Some(id) => table.open(TableSelection::Card(id, table.in_place)),
            // A teammate chose first, or the choice is no longer this one.
            None => table.close(),
        }
    });
    let blocked = Signal::derive(move || match (sending.get(), table.paused.get()) {
        (true, _) => Some("Locking in…".to_string()),
        (false, true) => Some("Paused".to_string()),
        (false, false) => None,
    });
    let lock_in = Callback::new(move |id: InstanceId| {
        if let (Some(lock_in), Some(lock)) = (table.actions.lock_in, lock) {
            sent.set(Some(id));
            lock_in.run((id, lock));
        }
    });
    let marks = Callback::new(move |id: InstanceId| {
        view! { <Markers table=table id=id front=Signal::stored(true) fan=true /> }.into_any()
    });
    view! {
        <div class="inspection-face power-market mandatory-pick">
            // A refusal takes the heading's place: it's on screen however the phone is held.
            <p class="fan-head" hidden=move || table.error.with(|e| !e.is_empty())>"Only the one you lock in unlocks claims."</p>
            <p class="fan-head refused" role="alert">{move || table.error.get()}</p>
            <ChoiceFan label=mandatory_label() verb="Lock in" choose_first=true state=table.state cards=cards
                blocked=blocked sending=sending now=table.now marks=marks on_send=lock_in front=table.choice_front />
        </div>
    }
}

/// Some of the team's cards in a fan as in the shop, to swipe one up.
#[component]
fn ChoiceFan(
    label: String,
    /// What swiping one up does, as its tab says it.
    verb: &'static str,
    /// For a choice that can't be taken back: only the chosen card names what
    /// a swipe does, and a swipe on any other chooses it, as a tap would.
    #[prop(optional)]
    choose_first: bool,
    state: Signal<TableState>,
    #[prop(into)] cards: Signal<Vec<InstanceId>>,
    /// Why nothing can go now, such as "Paused".
    blocked: Signal<Option<String>>,
    /// The chosen card's request is on its way.
    #[prop(into)]
    sending: Signal<bool>,
    /// Throw the chosen card off the top, as it leaves the hand.
    #[prop(optional, into)]
    thrown: Signal<bool>,
    now: Signal<i64>,
    /// What's marked on a card, over its art.
    marks: Callback<InstanceId, AnyView>,
    on_send: Callback<InstanceId>,
    /// Follows the card in front.
    #[prop(optional)]
    front: RwSignal<Option<InstanceId>>,
) -> impl IntoView {
    let dots = RwSignal::new(FanDots::default());
    Effect::new(move |_| {
        // The dots lag the cards for a moment when one comes or goes.
        front.set(dots.with(|d| cards.with(|c| c.get(d.current).filter(|_| c.len() == d.count).copied())));
    });
    on_cleanup(move || {
        front.try_set(None);
    });
    let chosen = RwSignal::new(None::<InstanceId>);
    let armed = move || chosen.with(Option::is_some);
    // One a teammate has just used can't stay chosen.
    Effect::new(move |_| {
        if chosen.get().is_some_and(|id| cards.with(|c| !c.contains(&id))) {
            chosen.set(None);
        }
    });
    view! {
        // A tap beside the cards lets go of the chosen one, or is the host's.
        <div class="market-browse" class:choose-first=choose_first data-disarm=move || armed().then_some("") on:click=move |ev| if within(&ev, ".swipe-up, .fan-nav") {
            ev.stop_propagation();
        } else if chosen.with_untracked(Option::is_some) {
            ev.stop_propagation();
            if !sending.get_untracked() {
                chosen.set(None);
            }
        }>
            <CardFan label=label locked=Some(Signal::derive(armed)) dots=dots>
                <For each=move || cards.get() key=|id| *id children=move |id| {
                    let face = Memo::new(move |_| state.with(|s| s.card(id).map(|c| c.face.clone())));
                    let anchor = CardAnchor::new();
                    let picked = Memo::new(move |_| chosen.get() == Some(id));
                    // Focus on another would scroll the chosen one away.
                    let skipped = move || (armed() && !picked.get()).then_some("-1");
                    // Any card swipes until one is chosen; then only that one.
                    let action = Signal::derive(move || (picked.get() || !armed()).then(|| verb.to_string()));
                    let send = Callback::new(move |()| {
                        if choose_first && !picked.get_untracked() {
                            // One beside the centre may be mostly off the screen.
                            centre(anchor);
                            chosen.set(Some(id));
                            return;
                        }
                        chosen.set(Some(id));
                        if blocked.with_untracked(Option::is_none) && !sending.get_untracked() {
                            on_send.run(id);
                        }
                    });
                    view! {
                        <CardSlot anchor=anchor>
                            <SwipeUp action=action blocked=blocked chosen=picked
                                thrown=Signal::derive(move || picked.get() && thrown.get()) on_commit=send>
                                <div aria-hidden="true">
                                    <CardFaceView face=face />
                                    {marks.run(id)}
                                </div>
                                <button type="button" class="hand-pick" data-center-on-pick
                                    aria-label=move || state.with(|s| s.spoken(id, now.get()))
                                    aria-pressed=move || picked.get().to_string()
                                    tabindex=skipped
                                    on:click=move |ev| {
                                        ev.stop_propagation();
                                        if !sending.get_untracked() {
                                            chosen.update(|c| *c = if c.is_some() { None } else { Some(id) });
                                        }
                                    }></button>
                            </SwipeUp>
                        </CardSlot>
                    }
                } />
            </CardFan>
        </div>
    }
}

/// Sorts the hand by type and back to the dealt order, once there is more
/// than one card to sort. The fan slides each card to its new place.
#[component]
fn SortToggle(state: Signal<TableState>, order: RwSignal<HandOrder>) -> impl IntoView {
    let sortable = move || state.with(|s| s.cards.len() > 1);
    view! {
        <button type="button" class="hand-sort" hidden=move || !sortable() aria-label="Sort by type"
            aria-pressed=move || (order.get() == HandOrder::Type).to_string()
            on:click=move |_| order.update(|o| *o = o.flipped())>
            <svg aria-hidden="true" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor"
                stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round">
                <path d="M7 20V4M3 8l4-4 4 4M17 4v16M13 16l4 4 4-4"/>
            </svg>
            "Type"
        </button>
    }
}

#[component]
fn LockIcon() -> impl IntoView {
    view! { <svg aria-hidden="true" width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4">
        <rect x="4" y="10" width="16" height="12" rx="3"/>
        <path d="M7 10V7a5 5 0 0 1 10 0v3"/>
    </svg> }
}

/// The capture a checkpoint asks for.
#[component]
fn CaptureIcon(capture: CaptureMode) -> impl IntoView {
    let path = match capture {
        CaptureMode::Photo => "M3 7h4l2-3h6l2 3h4v13H3ZM15.5 13a3.5 3.5 0 1 1-7 0 3.5 3.5 0 0 1 7 0",
        CaptureMode::Video => "M3 6h12v12H3ZM15 10l6-3v10l-6-3",
        CaptureMode::Audio => "M9 3h6v11H9ZM5 11a7 7 0 0 0 14 0M12 18v3",
        CaptureMode::Gps => "M12 21s7-6.2 7-12a7 7 0 0 0-14 0c0 5.8 7 12 7 12ZM14.5 9a2.5 2.5 0 1 1-5 0 2.5 2.5 0 0 1 5 0",
        CaptureMode::Text => "M4 20h4L19 9l-4-4L4 16ZM13 7l4 4",
        CaptureMode::None => "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18M8 12.5l2.7 2.7L16 9.5",
    };
    view! { <Icon path=path /> }
}

const LIST: &str = "M9 6h11M9 12h11M9 18h11M4 6h.01M4 12h.01M4 18h.01";

/// Proof that's being checked: on the swipe's tab it quietens the words too.
#[component]
fn WaitsIcon() -> impl IntoView {
    view! { <span class="waits"><Icon path="M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18M12 7v5l3.5 2" /></span> }
}

#[component]
fn Icon(path: &'static str) -> impl IntoView {
    view! { <svg class="capture" aria-hidden="true" viewBox="0 0 24 24" fill="none" stroke="currentColor"
    stroke-width="2.2" stroke-linejoin="round" stroke-linecap="round"><path d=path/></svg> }
}

/// The seal and checkpoint rings laid over a card, and in the fan how long the
/// one in front still has to wait.
#[component]
fn Markers(
    table: Table,
    id: InstanceId,
    #[prop(into)] front: Signal<bool>,
    /// In the fan, where there's no tab to say how its proof is going.
    #[prop(optional)]
    fan: bool,
) -> impl IntoView {
    let status = table.status(id);
    let locked = table.claim_lock(id);
    let steps = checkpoint_ids(table, id);
    let multi = !steps.is_empty();
    let seal = Memo::new(move |_| status.with(|s| s.seal.clone()));
    // How its proof is going, where there are no rings to say.
    let news = {
        let steps = if multi { steps.clone() } else { vec![SINGLE_STEP_CHECKPOINT.to_string()] };
        Memo::new(move |_| {
            let marks = status.with(|s| steps.iter().map(|step| s.mark(step)).collect::<Vec<_>>());
            [Mark::Refused, Mark::Waiting].into_iter().find(|mark| fan && marks.contains(mark))
        })
    };
    let news_mark = move || news.get().map(|mark| view! { <CheckMark mark=mark /> });
    let marked = Memo::new(move |_| multi || locked.get() || news.with(Option::is_some));
    let wait = Memo::new(move |_| {
        if !fan || marked.get() || table.actions.play.is_none() {
            return None;
        }
        let now = table.now.get();
        let block = table.state.with(|s| s.play_check(id, now))?.err()?;
        Some(block.wait?.short(now))
    });
    view! {
        {table.returned(id).then(|| view! {
            <Show when=move || front.get()><span class="active-seal benefit">"Answered"</span></Show>
        })}
        {move || seal.get().map(|seal| {
            let countdown = seal.countdown;
            view! {
                <span class="active-seal" class:benefit=seal.kind == SealKind::Benefit
                    class:deadline=seal.kind == SealKind::Deadline>
                    {matches!(seal.kind, SealKind::Assigned { .. }).then(|| view! { <LockIcon /> })}
                    {news_mark}
                    {if countdown == Countdown::AwaitingVerdict {
                        view! { <span>"Sent in time"</span> }.into_any()
                    } else {
                        view! {
                            {seal.kind.label()}" "
                            <span role="timer">{move || countdown.text(table.now.get())}</span>
                        }.into_any()
                    }}
                </span>
            }
        })}
        {move || wait.get().map(|wait| view! {
            <span class="card-lock wait" hidden=move || !front.get() aria-hidden="true">
                <Icon path="M6 3h12M6 21h12M8 3v3c0 3 4 4 4 6s-4 3-4 6v3M16 3v3c0 3-4 4-4 6s4 3 4 6v3" />{wait}
            </span>
        })}
        <span class="card-lock" hidden=move || !front.get() || seal.with(Option::is_some) || !marked.get()
            aria-hidden="true">
            {(!multi).then_some(news_mark)}
            <Show when=move || locked.get()>
                <LockIcon />
            </Show>
            {steps.into_iter().map(|step| {
                view! { <CheckMark mark=Signal::derive(move || status.with(|s| s.mark(&step))) /> }
            }).collect_view()}
        </span>
    }
}

/// A step's ring: a clock while its proof is checked, a tick once it's done.
/// The same mark in the checkpoint list and on the card's progress pill.
#[component]
fn CheckMark(#[prop(into)] mark: Signal<Mark>) -> impl IntoView {
    let drawn = move || match mark.get() {
        Mark::Open => ("check-mark", ""),
        Mark::Locked => ("check-mark locked", ""),
        Mark::Waiting => ("check-mark waiting", "M12 5v7l4.5 2.5"),
        Mark::Refused => ("check-mark refused", "M12 5v8M12 18.5v.01"),
        Mark::Done => ("check-mark done", "M6 12.5 10.2 16.5 18 8"),
    };
    view! {
        <span class=move || drawn().0 aria-hidden="true">
            <svg viewBox="0 0 24 24"><path d=move || drawn().1/></svg>
        </span>
    }
}

fn checkpoint_ids(table: Table, id: InstanceId) -> Vec<String> {
    table.state.with_untracked(|s| {
        s.card(id)
            .map(|c| {
                c.face
                    .card
                    .checkpoints
                    .iter()
                    .map(|c| c.id.clone())
                    .collect()
            })
            .unwrap_or_default()
    })
}

/// Whether a click landed on a control, or on a checkpoint row (whose button
/// may be disabled), rather than the card around them.
fn on_control(ev: &leptos::ev::MouseEvent) -> bool {
    within(ev, "button, a, input, select, textarea, audio, video, [data-control], .checkpoint-list li, .rejection")
}

/// Whether a click landed inside anything `selector` matches.
fn within(ev: &leptos::ev::MouseEvent, selector: &str) -> bool {
    use leptos::wasm_bindgen::JsCast;
    ev.target()
        .and_then(|t| t.dyn_into::<leptos::web_sys::Element>().ok())
        .and_then(|el| el.closest(selector).ok())
        .flatten()
        .is_some()
}

fn is_hostile(status: Memo<CardStatus>) -> impl Fn() -> bool + Copy {
    move || status.with(|s| s.seal.as_ref().is_some_and(|seal| seal.kind.is_hostile()))
}

#[component]
fn HandCard(table: Table, id: InstanceId, arrival: Arrival) -> impl IntoView {
    let anchor = CardAnchor::new();
    if let Some(reveal) = table.reveal {
        Effect::new(move |_| {
            if reveal.get() == Some(id) {
                reveal.set(None);
                table.open(TableSelection::Card(id, anchor));
            }
        });
    }
    let face = table.face(id);
    let status = table.status(id);
    // A photo that came back is on the card in the fan as well.
    let photo = table
        .reading
        .filter(|_| status.with_untracked(|s| s.in_play.as_ref().is_some_and(InPlay::shows_in_hand)))
        .map(|read| CardDrawing {
            shown: Signal::stored(true),
            content: ViewFn::from(move || read.run(id)),
        });
    let drawn = photo.is_some();
    // A player whose step is refused is shown the card at its checkpoints,
    // or verdict, which says why. Refusals already there on arrival aren't news.
    if !table.gm {
        let refused = move |s: &CardStatus| {
            // A standing card's approval is news too: it says how the play went.
            s.attempts
                .values()
                .filter(|a| matches!(a.stage, AttemptStage::Rejected { .. } | AttemptStage::Approved { .. }))
                .map(|a| a.submission_id)
                .collect::<BTreeSet<_>>()
        };
        let seen = StoredValue::new(status.with_untracked(refused));
        Effect::new(move |_| {
            let now = status.with(refused);
            let fresh = !now.is_subset(&seen.get_value());
            seen.set_value(now);
            if fresh {
                table.open_steps(id, anchor);
            }
        });
    }
    let spoken = move || table.state.with(|s| s.spoken(id, table.now.get()));
    view! {
        <CardSlot anchor=anchor arrival=arrival>
            <div aria-hidden="true" inert=drawn class:active-hostile=is_hostile(status)>
                <CardFaceView face=face drawing=photo />
                <Markers table=table id=id front=Signal::stored(!drawn) fan=true />
            </div>
            <button class="hand-pick" aria-label=spoken
                on:click=move |_| table.open(TableSelection::Card(id, anchor))></button>
        </CardSlot>
    }
}

#[component]
fn Pile(table: Table, kind: CardKind) -> impl IntoView {
    let mystery = kind.is_mystery();
    let anchor = CardAnchor::new();
    let pile = table.supply(kind);
    let left = move || pile.with(|p| p.left.unwrap_or(0));
    let usable = if mystery {
        table.actions.buy_unseen.is_some()
    } else {
        table.actions.draw.is_some()
    };
    // "Draw" says enough while there's one pile to draw from.
    let named = mystery || CardKind::all().filter(|kind| kind.is_drawn()).count() > 1;
    let title = move || match (pile.with(Supply::state), usable) {
        (PileState::Empty, _) => "Empty",
        (PileState::AtLimit, _) => "Full",
        (PileState::Ready, true) if named => kind.card_type().name.as_str(),
        (PileState::Ready, true) => "Draw",
        (PileState::Ready, false) => kind.card_type().plural.as_str(),
    };
    let label = move || {
        let held = pile.with(Supply::spoken_count);
        let said = match (mystery, pile.with(|p| p.limit)) {
            (false, _) => format!("{held} {}", kind.many()),
            (true, Some(_)) => format!("Mystery {}, {held} held", kind.one()),
            (true, None) => format!("Mystery {}", kind.one()),
        };
        format!("{} · {said}, {} left", title(), left())
    };
    let url = table.pile_back(kind);
    view! {
        <div class="pile" class:empty=move || left() == 0>
            <div class="pile-art" node_ref=anchor id=kind.pile_id()>
                <div aria-hidden="true" class="pile-edges">
                    {move || (1..left().min(5)).rev().map(|n| view! {
                        <i style=format!("--layer:{n}")></i>
                    }).collect_view()}
                </div>
                <img class="pile-back" src=url alt="" />
            </div>
            <button class="pile-action" aria-label=label
                disabled=move || !usable || pile.with(Supply::state) != PileState::Ready || table.paused.get()
                on:click=move |_| if mystery {
                    table.open(TableSelection::Mystery(kind, anchor));
                } else if let Some(draw) = table.actions.draw {
                    draw.run(kind);
                }>
                <span>{title}</span>
                <span class="pile-value">{move || pile.with(|p| match p.limit {
                    None if mystery => format!("${}+", p.spends().0),
                    _ => p.count(),
                })}</span>
            </button>
        </div>
    }
}

/// The way into a type's face-up shop, while it has anything for this team.
#[component]
fn ShopPile(table: Table, kind: CardKind) -> impl IntoView {
    let anchor = CardAnchor::new();
    let shop = table.supply(kind);
    let offers = Memo::new(move |_| shop.with(|s| s.offers.clone()));
    let full = move || shop.with(Supply::state) == PileState::AtLimit;
    view! {
        <Show when=move || table.actions.buy.is_some() && offers.with(|o| !o.is_empty())>
            <div class="pile market-pile">
                <div class="market-faces" node_ref=anchor id=kind.pile_id() aria-hidden="true">
                    {move || offers.get().into_iter().take(3).rev().map(|offer| {
                        render_face(table.catalog, offer.face, None, None, None, None)
                    }).collect_view()}
                </div>
                <button class="pile-action" aria-label=move || shop.with(|s| match s.limit {
                    Some(_) => format!("Shop for {} · {}", kind.many(), s.spoken_count()),
                    None => format!("Shop for {}", kind.many()),
                })
                    disabled=move || full() || table.paused.get()
                    on:click=move |_| table.open(TableSelection::Shop(kind, anchor))>
                    <span>{move || if full() { "Full" } else { kind.card_type().plural.as_str() }}</span>
                    {move || shop.with(|s| s.limit.is_some().then(|| view! {
                        <span class="pile-value">{s.count()}</span>
                    }))}
                </button>
            </div>
        </Show>
    }
}

/// Only bands reach players; the draw itself uses the exact odds.
#[component]
fn MysteryShop(table: Table, kind: CardKind) -> impl IntoView {
    let shop = table.supply(kind);
    let spend = table.spend;
    // The odds for this spend: `None` while a quote is on its way, then the
    // odds (or `None` when nothing is left).
    let quoted = Memo::new(move |_| match table.quote {
        None => Some(shop.with(|s| Some(s.odds.as_ref()?.odds(spend.get())))),
        Some(quote) => quote
            .get()
            .filter(|q| {
                q.kind == kind && q.spend == spend.get() && q.revision == table.state.with(|s| s.shop_revision)
            })
            .map(|q| q.odds),
    });
    // While the next quote is on its way, the last odds stay up, dimmed.
    let shown = Memo::new(move |last: Option<&Option<OddsBands>>| match quoted.get() {
        Some(odds) => odds,
        None => last.copied().flatten(),
    });
    let min = move || shop.with(Supply::spends).0;
    let max = move || shop.with(Supply::spends).1;
    // No quote is asked for below the minimum, so there is nothing to wait for.
    let checking = move || {
        quoted.with(Option::is_none) && table.error.with(String::is_empty) && spend.get() >= min()
    };
    let cash = move || table.balance.get().unwrap_or(0);
    let top = move || max().min(cash());
    let valid = move || (min()..=top()).contains(&spend.get());
    // The last price stays up until the team can't meet it, then drops to what
    // they can. Only the cash moves it: an amount being typed is left alone.
    let most = Memo::new(move |_| table.balance.get().map(|_| top().max(min())));
    Effect::new(move |_| {
        if let Some(most) = most.get().filter(|&most| spend.get_untracked() > most) {
            spend.set(most);
        }
    });
    let range = move || match (min(), max()) {
        (min, max) if min == max => format!("${min}"),
        (min, max) => format!("${min} to ${max}"),
    };
    let url = table.pile_back(kind);
    view! {
        <div class="inspection-face mystery">
            <img class="pile-back" src=url alt=format!("{} deck", kind.name) />
        </div>
        <div class="purchase wager">
            <div class="odds" class:stale=move || checking() || !valid() aria-busy=move || checking().to_string()>
                {move || match (shown.get(), checking()) {
                    (Some(odds), _) => view! {
                        <span>{odds.rarity.label()}</span>
                        <span>{format!("{} backfire risk", odds.risk.label())}</span>
                    }.into_any(),
                    (None, true) => view! { <span>"Checking the odds…"</span> }.into_any(),
                    (None, false) if spend.get() < min() || table.error.with(|e| !e.is_empty()) => ().into_any(),
                    (None, false) => view! { <span>{format!("No {} left", kind.many())}</span> }.into_any(),
                }}
            </div>
            <label class="spend-amount">
                <span>{move || format!("Available ${} · {}", cash(), range())}</span>
                <input aria-label="Dollar amount" type="number" inputmode="numeric" min=min max=top step="1"
                    prop:value=move || if spend.get() < 0 { String::new() } else { spend.get().to_string() }
                    on:input=move |ev| {
                        spend.set(event_target_value(&ev).parse().unwrap_or(-1));
                        table.error.set(String::new());
                    } />
            </label>
            <input aria-label="Spend" type="range" min=min max=move || top().max(min()) step="1" disabled=move || top() <= min()
                aria-valuetext=move || format!("${}", spend.get())
                prop:value=move || spend.get().to_string()
                on:input=move |ev| {
                    spend.set(event_target_value(&ev).parse().unwrap_or_else(|_| min()));
                    table.error.set(String::new());
                } />
            <button disabled=move || !valid() || table.paused.get() || quoted.with(|q| !matches!(q, Some(Some(_))))
                    || shop.with(Supply::state) != PileState::Ready
                on:click=move |_| if let Some(buy) = table.actions.buy_unseen { buy.run((kind, spend.get_untracked())); }>
                {move || if cash() < min() { "Not enough cash".into() }
                    else if spend.get() > max() { format!("The most is ${}", max()) }
                    else if !valid() { "Enter a valid whole-dollar amount".into() }
                    else { format!("Draw for ${}", spend.get()) }}
            </button>
            <p role="alert">{move || table.error.get()}</p>
        </div>
    }
}

#[component]
fn FaceUpShop(table: Table, kind: CardKind) -> impl IntoView {
    let chosen = RwSignal::new(None::<String>);
    // The chosen card flies off while its purchase is on its way, and falls
    // back if it's refused.
    let buying = RwSignal::new(false);
    let cancel = move || {
        chosen.set(None);
        table.error.set(String::new());
    };
    let shop = table.supply(kind);
    let offers = Memo::new(move |_| shop.with(|s| s.offers.clone()));
    Effect::new(move |_| {
        if chosen.with(|id| {
            id.as_ref()
                .is_some_and(|id| !offers.with(|o| o.iter().any(|offer| &offer.card_id == id)))
        }) {
            cancel();
        }
    });
    Effect::new(move |_| {
        if !table.paused.get() {
            buying.set(false);
        }
    });
    view! {
        <div class="inspection-face power-market"
            data-disarm=move || chosen.with(Option::is_some).then_some("")
            on:click=move |_| if chosen.with_untracked(Option::is_some) { cancel(); }>
            <div class="market-browse">
                <CardFan label=kind.plural.clone() locked=Some(Signal::derive(move || chosen.with(Option::is_some)))>
                    {move || offers.get().into_iter().map(|offer| {
                        let ShopOffer { card_id, face, price } = offer;
                        let card = &face.card;
                        let label = format!("Choose {}. {} · ${price}", card.title, card.body);
                        let too_dear = Memo::new(move |_| table.balance.get().is_none_or(|cash| cash < price));
                        let picked = {
                            let id = card_id.clone();
                            Memo::new(move |_| chosen.with(|c| c.as_ref() == Some(&id)))
                        };
                        let pick = card_id.clone();
                        // Any card swipes until one is chosen; then only that one.
                        let action = Signal::derive(move || {
                            (picked.get() || chosen.with(Option::is_none)).then(|| "Buy".to_string())
                        });
                        let reason = Memo::new(move |_| {
                            if shop.with(Supply::state) == PileState::AtLimit {
                                Some(format!("Your {} are full", kind.many()))
                            } else if too_dear.get() {
                                Some("Not enough cash".to_string())
                            } else if table.paused.get() && !buying.get() {
                                Some("Paused".to_string())
                            } else {
                                None
                            }
                        });
                        let buy = Callback::new({
                            let id = card_id.clone();
                            move |()| {
                                chosen.set(Some(id.clone()));
                                if let (None, Some(buy)) = (reason.get_untracked(), table.actions.buy) {
                                    buying.set(true);
                                    buy.run(id.clone());
                                }
                            }
                        });
                        view! {
                            <CardSlot anchor=CardAnchor::new()>
                                <SwipeUp action=action blocked=reason chosen=picked
                                    thrown=Signal::derive(move || picked.get() && buying.get()) on_commit=buy>
                                    <div class:too-dear=too_dear>{render_face(table.catalog, face, None, None, None, None)}</div>
                                    <button class="hand-pick" data-center-on-pick
                                        aria-label=move || if too_dear.get() { format!("{label}. Not enough cash") } else { label.clone() }
                                        aria-pressed=move || picked.get().to_string()
                                        tabindex=move || (chosen.with(Option::is_some) && !picked.get()).then_some("-1")
                                        on:click=move |ev| {
                                            ev.stop_propagation();
                                            if chosen.with_untracked(Option::is_some) { cancel(); }
                                            else { chosen.set(Some(pick.clone())); }
                                        }></button>
                                </SwipeUp>
                                <Show when=move || picked.get()>
                                    <p class="power-error" role="alert" on:click=|ev| ev.stop_propagation()>{move || table.error.get()}</p>
                                </Show>
                            </CardSlot>
                        }
                    }).collect_view()}
                </CardFan>
            </div>
        </div>
    }
}

#[component]
fn CardInspector(
    table: Table,
    id: InstanceId,
    origin: CardAnchor,
    card_actions: Option<Callback<InstanceId, AnyView>>,
    extra: ViewFn,
) -> impl IntoView {
    let face = table.face(id);
    let Some(CardFace { pack_id, card, .. }) = face.get_untracked() else {
        return ().into_any();
    };
    let status = table.status(id);
    let back = RwSignal::new(false);
    let side = table.side;
    let details = Signal::derive(move || side.get() == Side::Steps);
    // Checkpoints and readings open on the front, however they're opened: the
    // button, or a refusal arriving while the card is flipped.
    Effect::new(move |_| {
        if side.get() != Side::Front {
            back.set(false);
        }
    });
    let toggle = move |to: Side| side.update(|s| *s = if *s == to { Side::Front } else { to });
    // A card just played turns to what it tells the team, and again with each
    // new reading, and turns back when it has nothing more to say.
    let reads = table.reading.filter(|_| card.kind.is_played());
    let reading_label = Memo::new(move |_| {
        reads?;
        status.with(|s| s.in_play.as_ref()?.reading())
    });
    let readings = Memo::new(move |_| {
        reading_label.get()?;
        status.with(|s| s.in_play.as_ref().map(InPlay::readings))
    });
    Effect::new(move |last: Option<Option<usize>>| {
        let now = readings.get();
        if last.is_some_and(|last| now > last) {
            side.set(Side::Reading);
        } else if now.is_none() && side.get_untracked() == Side::Reading {
            side.set(Side::Front);
        }
        now
    });
    let drawing = reads.map(|read| CardDrawing {
        shown: Signal::derive(move || side.get() == Side::Reading),
        content: ViewFn::from(move || read.run(id)),
    });
    let multi = !card.checkpoints.is_empty();
    // A played card asks for proof only while it's in play on this team, not
    // in the hand of the team that plays it, unless the proof is
    // how it's played: a standing card.
    let standing = card.standing;
    let standing_capture = card.proof.as_ref().filter(|_| standing).map(|proof| proof.capture);
    let sealed = status.with_untracked(|s| s.seal.is_some());
    let provable = match standing {
        // The player's own copy; the one in play on the holder asks nothing.
        true => !sealed,
        false => card.kind.is_proved() || sealed,
    };
    let verb = match table.returned(id) {
        true => "Trash".to_string(),
        false => card.play.as_ref().map_or_else(|| "Play".to_string(), |p| p.verb.clone()),
    };
    // A card's single proof is the player's to send; the Gamemaster completes
    // it from the card's own actions.
    let steps = if !provable {
        Vec::new()
    } else if multi {
        card.checkpoints
    } else {
        card.proof.into_iter().filter(|_| !table.gm).collect()
    };
    let has_steps = !steps.is_empty();
    // A single proof is sent from the front, so it has a side of its own only
    // once there's a verdict to read there.
    let steps_side = Memo::new(move |_| has_steps && (multi || status.with(CardStatus::verdict)));
    Effect::new(move |_| {
        if !steps_side.get() && side.get_untracked() == Side::Steps {
            side.set(Side::Front);
        }
    });
    let steps_label = if multi { "Checkpoints" } else { "Verdict" };
    let ask = Memo::new(move |_| (!table.gm).then(|| table.state.with(|s| s.card(id)?.ask())).flatten());
    let (fonts, on_face) = table.catalog.with_value(|c| {
        c.style(&pack_id)
            .and_then(|style| {
                let template = style.templates.get(&card.template)?;
                Some((
                    region_font_vars(&pack_id, template, &style.fonts),
                    template.details_face().is_some(),
                ))
            })
            .unwrap_or_default()
    });
    // A template with a details face draws the steps on the card itself;
    // otherwise they sit on a panel over the art.
    let checklist = move || {
        let steps = steps.clone();
        view! { <Checklist table=table id=id steps=steps multi=multi /> }
    };
    let (face_steps, panel_steps) = if !has_steps {
        (None, None)
    } else if on_face {
        (Some(ViewFn::from(checklist)), None)
    } else {
        (None, Some(checklist))
    };
    let surface = move || {
        view! {
            <CardFaceView face=face back=Some(back.into()) details=Some(details)
                details_content=face_steps drawing=drawing />
            {panel_steps.map(|checklist| move || steps_side.get().then(|| view! {
                <div class="card-extra" style=fonts.clone() inert=move || !details.get()
                    aria-hidden=move || (!details.get()).to_string()>
                    {checklist()}
                </div>
            }))}
            {has_steps.then(|| view! {
                <button class="hand-pick" hidden=move || details.get() || back.get() || !steps_side.get() aria-label=steps_label
                    aria-pressed=move || details.get().to_string() on:click=move |_| toggle(Side::Steps)></button>
            })}
            {(!has_steps).then(|| view! {
                <Show when=move || side.get() == Side::Front && !back.get() && reading_label.get().is_some()>
                    <button class="hand-pick" aria-label=move || reading_label.get()
                        on:click=move |_| toggle(Side::Reading)></button>
                </Show>
            })}
            <Markers table=table id=id front=Signal::derive(move || !back.get() && side.get() == Side::Front) />
        }
    };
    // A held card is played by swiping it up, face up. A
    // standing card's swipe opens the camera for the proof that plays it, as
    // any other card's does for the proof it asks for.
    let inspected = match table.actions.play {
        Some(play) if table.state.with_untracked(|s| s.play_check(id, 0).is_some()) => {
            let check = Memo::new(move |_| {
                let now = table.now.get();
                table.state.with(|s| s.play_check(id, now))
            });
            let action = Signal::derive(move || (check.get().is_some() && !back.get()).then(|| verb.clone()));
            let block = move || check.get().and_then(Result::err);
            let blocked = Signal::derive(move || match block() {
                Some(block) => Some(block.reason),
                None => table.paused.get().then(|| "Paused".to_string()),
            });
            let wait = Signal::derive(move || Some(block()?.wait?.text(table.now.get())));
            let throw = table.throw;
            let commit = move |()| match standing {
                true => table.actions.checkpoint.run((id, SINGLE_STEP_CHECKPOINT.to_string())),
                false => play.run(id),
            };
            view! {
                <SwipeUp action=action blocked=blocked wait=wait taps=standing
                    icon=move || standing_capture.map(|capture| match status.with(|s| s.mark(SINGLE_STEP_CHECKPOINT)) {
                        Mark::Waiting => view! { <WaitsIcon /> }.into_any(),
                        _ => check.with(|c| matches!(c, Some(Ok(())))).then(|| view! { <CaptureIcon capture=capture /> }).into_any(),
                    })
                    raised=Signal::derive(move || throw.get() == Some(Throw::Aiming(id)))
                    thrown=Signal::derive(move || throw.get() == Some(Throw::Flying(id)))
                    on_commit=Callback::new(commit)>
                    {surface()}
                </SwipeUp>
            }
            .into_any()
        }
        // Any card to prove, as one can show what it asks for only once it's
        // accepted. Without a tab it doesn't swipe.
        _ if !table.gm && (has_steps || card.kind.is_proved()) => {
            // On the list of steps, each has its own row.
            let action = Signal::derive(move || {
                if back.get() || (multi && details.get()) {
                    return None;
                }
                Some(match ask.get()? {
                    Ask::Proof { word, .. } => word,
                    Ask::Steps => "Steps".to_string(),
                    Ask::Waiting(_) => "Proof".to_string(),
                })
            });
            // Past its deadline a card may still be held open for an appeal,
            // but no new proof counts.
            let late = Memo::new(move |_| status.with(|s| s.late(table.now.get())));
            let blocked = Signal::derive(move || match ask.get() {
                Some(Ask::Waiting(stage)) => Some(stage.to_string()),
                _ if table.paused.get() => Some("Paused".to_string()),
                _ if late.get() => Some("Time's up".to_string()),
                _ => None,
            });
            let appeal = Signal::derive(move || {
                let left = status.with(|s| s.seal.as_ref()?.appeal_until)? - table.now.get();
                (late.get() && left > 0 && !matches!(ask.get(), Some(Ask::Waiting(_))))
                    .then(|| format!("Appeal · {}", format_duration(left)))
            });
            let commit = move |()| match ask.get_untracked() {
                Some(Ask::Proof { key, .. }) => table.actions.checkpoint.run((id, key)),
                Some(Ask::Steps) => side.set(Side::Steps),
                Some(Ask::Waiting(_)) | None => {}
            };
            view! {
                <SwipeUp action=action blocked=blocked wait=appeal taps=true on_commit=Callback::new(commit)
                    icon=move || ask.get().map(|ask| match ask {
                        Ask::Proof { capture, .. } => view! { <CaptureIcon capture=capture /> }.into_any(),
                        Ask::Steps => view! { <Icon path=LIST /> }.into_any(),
                        Ask::Waiting(_) => view! { <WaitsIcon /> }.into_any(),
                    })>
                    {surface()}
                </SwipeUp>
            }
            .into_any()
        }
        _ => surface().into_any(),
    };
    view! {
        <CardInspection label=card.title origin=Some(origin) on_close=Callback::new(move |()| table.close())>
            <div class="inspection-face" class:show-details=move || details.get()
                class:active-hostile=is_hostile(status)
                on:click=move |ev| {
                    if !on_control(&ev) {
                        if back.get_untracked() {
                            back.set(false);
                        } else if side.get_untracked() != Side::Front {
                            side.set(Side::Front);
                        } else {
                            hop(&ev);
                        }
                    }
                }>
                {inspected}
            </div>
            <div class="inspect-actions">
                // Not beside a tab that opens the same list.
                <Show when=move || steps_side.get() && (details.get() || ask.with(|a| *a != Some(Ask::Steps)))>
                    <button on:click=move |_| toggle(Side::Steps)>
                        {move || if details.get() { "Front" } else { steps_label }}
                    </button>
                </Show>
                {move || reading_label.get().map(|label| view! {
                    <button on:click=move |_| toggle(Side::Reading)>
                        {move || if side.get() == Side::Reading { "Front" } else { label }}
                    </button>
                })}
                <Show when=move || !back.get()>
                    {move || card_actions.map(|actions| actions.run(id))}
                </Show>
                <button class:card-turn=!table.gm aria-label="Flip" title="Flip"
                    aria-pressed=move || back.get().to_string() on:click=move |_| {
                        side.set(Side::Front);
                        back.update(|v| *v = !*v);
                    }>
                    {if table.gm {
                        "Flip".into_any()
                    } else {
                        view! {
                            <svg aria-hidden="true" width="24" height="24" viewBox="0 0 24 24" fill="none"
                                stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
                                <rect x="6" y="2" width="12" height="20" rx="2" />
                                <path d="M3 9C-1 12 3 15 12 15s13-3 9-6M9 12l3 3-3 3" />
                            </svg>
                        }.into_any()
                    }}
                </button>
            </div>
            {extra.run()}
        </CardInspection>
    }
    .into_any()
}

/// A card's checkpoints, each a button that asks to complete it, with the
/// latest attempt under it, or the verdict on a card's single proof.
#[component]
fn Checklist(
    table: Table,
    id: InstanceId,
    steps: Vec<PlayerCheckpoint>,
    /// The card has checkpoints, rather than a single proof.
    multi: bool,
) -> impl IntoView {
    let status = table.status(id);
    let locked = table.claim_lock(id);
    let refused = steps
        .iter()
        .map(|s| (s.id.clone(), if multi { s.label.clone() } else { s.capture.word().to_string() }))
        .collect();
    if !multi {
        // How a standing card's play went.
        let note = move || {
            status.with(|s| match &s.attempt(SINGLE_STEP_CHECKPOINT)?.stage {
                AttemptStage::Approved { note } => note.clone(),
                _ => None,
            })
        };
        return view! {
            <Rejections table=table id=id steps=refused />
            {move || note().map(|note| view! { <p class="verdict">{note}</p> })}
        }
        .into_any();
    }
    view! {
            <Show when=move || locked.get()>
                <p class="checkpoint-lock"><LockIcon />"Finish to unlock claims"</p>
            </Show>
            <Rejections table=table id=id steps=refused />
            <p class="checkpoint-count">{move || status.with(|s| {
                let remaining = s.checkpoints.values().filter(|&&v| v != CheckpointState::Approved).count();
                format!("{remaining} of {} remaining", s.checkpoints.len())
            })}</p>
            <ol class="checkpoint-list">
                {steps.into_iter().map(|step| view! { <StepRow table=table id=id step=step /> }).collect_view()}
            </ol>
    }
    .into_any()
}

/// A still checklist for the Card Studio preview: the first step done, the
/// rest open.
#[component]
pub fn ChecklistSample(
    steps: Vec<PlayerCheckpoint>,
    /// The card has checkpoints, rather than a single proof.
    multi: bool,
) -> impl IntoView {
    let total = steps.len();
    view! {
        {multi.then(|| view! {
            <p class="checkpoint-count">{format!("{} of {total} remaining", total.saturating_sub(1))}</p>
        })}
        <ol class="checkpoint-list">
            {steps.into_iter().enumerate().map(|(i, step)| {
                let done = i == 0;
                let needs = step.needs().filter(|_| !done).map(str::to_string);
                let reward = step.reward;
                view! {
                    <li class:complete=done>
                        <button type="button" tabindex="-1">
                            <CheckMark mark=if done { Mark::Done } else { Mark::Open } />
                            <CaptureIcon capture=step.capture />
                            <span class="step">
                                <span class="name">{step.label}</span>
                                {needs.map(|n| view! { <span class="evidence">{n}</span> })}
                                {(!reward.is_empty()).then(|| view! { <span class="reward">{reward}</span> })}
                            </span>
                        </button>
                    </li>
                }
            }).collect_view()}
        </ol>
    }
}

/// A note for each refused step: what was refused, why, and the appeal when
/// the card allows one. The card's tab or the step's row sends it again.
#[component]
fn Rejections(table: Table, id: InstanceId, steps: Vec<(String, String)>) -> impl IntoView {
    let status = table.status(id);
    let refused = Memo::new(move |_| {
        status.with(|s| {
            steps
                .iter()
                .filter(|(key, _)| s.checkpoint(key) == CheckpointState::Open)
                .filter_map(|(key, label)| match s.attempt(key)? {
                    Attempt {
                        submission_id,
                        stage: AttemptStage::Rejected { reason, appeal },
                    } => Some((label.clone(), *submission_id, reason.clone(), *appeal)),
                    _ => None,
                })
                .collect::<Vec<_>>()
        })
    });
    move || {
        refused
            .get()
            .into_iter()
            .map(|(label, submission, reason, appeal)| {
                let appeal = table.actions.appeal.filter(|_| appeal).map(|run| view! {
                    <button type="button" data-control="" disabled=move || table.paused.get()
                        on:click=move |_| run.run(submission)>"Appeal to the Gamemaster"</button>
                });
                view! {
                    <div class="rejection" role="alert">
                        <p class="rejection-title">{format!("{label} wasn't accepted")}</p>
                        {reason.map(|r| view! { <p class="rejection-reason">{r}</p> })}
                        {appeal}
                    </div>
                }
            })
            .collect_view()
    }
}

/// One step: its button, what it needs and pays, and the latest attempt.
#[component]
fn StepRow(table: Table, id: InstanceId, step: PlayerCheckpoint) -> impl IntoView {
    let needs = step.needs().map(str::to_string);
    let PlayerCheckpoint {
        id: key,
        label,
        capture,
        evidence,
        reward,
        ..
    } = step;
    let status = table.status(id);
    let state = {
        let key = key.clone();
        Memo::new(move |_| status.with(|s| s.checkpoint(&key)))
    };
    let attempt = {
        let key = key.clone();
        Memo::new(move |_| status.with(|s| s.attempt(&key).cloned()))
    };
    let in_flight = move || attempt.with(|a| a.as_ref().is_some_and(|a| a.stage.in_flight()));
    let rejected = move || {
        attempt.with(|a| a.as_ref().is_some_and(|a| matches!(a.stage, AttemptStage::Rejected { .. })))
    };
    let mut spoken = evidence.unwrap_or_default();
    if table.gm {
        spoken.push_str(" · Approve");
    }
    let name = label.clone();
    let spoken_state = move || match state.get() {
        CheckpointState::Approved => "done".to_string(),
        CheckpointState::Locked => "after the one before".to_string(),
        CheckpointState::Open => match attempt.get() {
            Some(a) => match a.stage {
                AttemptStage::Rejected { reason, .. } => format!(
                    "not accepted{}, tap to try again",
                    reason.map(|r| format!(": {r}")).unwrap_or_default()
                ),
                stage => stage.summary(),
            },
            None => spoken.clone(),
        },
    };
    let mark = {
        let key = key.clone();
        Memo::new(move |_| status.with(|s| s.mark(&key)))
    };
    // The Gamemaster can still approve a step that's waiting; a player waits.
    let waiting = move || !table.gm && in_flight();
    view! {
        <li class:complete=move || state.get() == CheckpointState::Approved
            class:locked=move || state.get() == CheckpointState::Locked>
            <button disabled=move || state.get() != CheckpointState::Open || table.paused.get() || waiting()
                aria-label=move || format!("{name}, {}", spoken_state())
                on:click=move |_| table.actions.checkpoint.run((id, key.clone()))>
                <CheckMark mark=mark />
                <CaptureIcon capture=capture />
                <span class="step">
                    <span class="name">{label}</span>
                    {move || (table.gm && state.get() == CheckpointState::Open).then_some("Approve ›")}
                    {needs.map(|n| view! { <span class="evidence">{n}</span> })}
                    {(!reward.is_empty()).then(|| view! { <span class="reward">{reward}</span> })}
                    // The note above the list says why one was turned down.
                    {move || (state.get() == CheckpointState::Open && !rejected()).then(|| attempt.get()).flatten().map(|a| {
                        let text = a.stage.summary();
                        view! { <span class="attempt">{text}</span> }
                    })}
                </span>
                {(!table.gm).then(|| view! { <span class="go" aria-hidden="true">"›"</span> })}
            </button>
        </li>
    }
}
