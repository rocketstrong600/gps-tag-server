//! The live card table. A game's catalog is fetched once and provided to the
//! tables below it; [`LiveTable`] keeps one team's table in step with the
//! server; [`PlayerHand`] is the player's Hand pane. The Gamemaster's panel
//! reuses the first two with its own actions.
use std::{borrow::Cow, future::Future, time::Duration};

use card_studio::card_table::{
    CardCatalog, CatalogFonts, Countdown, HandOrder, HandTable, InPlay, InstanceId, PlayRequest, PlayShape, SealKind,
    TableActions, TableCard, TableSelection, TableState, Throw,
};
use card_studio::card_type::{CardKind, CardType};
use card_studio::{
    events::CardEvent,
    role::{held_thing, Role},
    schema::SINGLE_STEP_CHECKPOINT,
};
use leptos::{context::Provider, prelude::*};

use crate::{
    api::{
        hand::{
            buy_card, buy_unseen, discard_card, draw_card, get_card_catalog, get_team_table,
            pick_mandatory_challenge, preview_odds, put_away_card, GmTable,
        },
        play::play_card,
        submissions::appeal_submission,
    },
    models::{FlowEvent, IntelReport, LiveEvent},
    ui::{
        error_note, error_text,
        camera::{locate, EvidenceRequest, EvidenceSheet},
        compass::allow,
        events::{use_live_events, CardFeed, FlowFeed, LiveEvents},
        intel::{show_outcome, InPlayReading, RevealedCard},
        play::{asks_choices, InPlayButtons, PlayTray, Rival},
        ClientOnly,
    },
};

/// The page a link to a team's hand opens: the card if given, or else the
/// choice of mandatory challenge the team owes.
pub fn hand_link(card: Option<InstanceId>) -> String {
    match card {
        Some(id) => format!("/?hand={id}"),
        None => "/?hand".into(),
    }
}

/// Fetches a started game's card catalog, then renders `children` with it in
/// context, as `HandTable` expects. It's fetched again when the packs feed
/// changes, which includes every resync; only a catalog that differs, after
/// the Gamemaster refreshes the packs, redraws the tables. Until it arrives
/// the old one stays. The table is client-only: the server renders the page
/// around it and the browser deals it after hydrating.
#[component]
pub fn CatalogScope(game_id: i64, children: ChildrenFn) -> impl IntoView {
    let stored = StoredValue::new(CardCatalog::default());
    let live = use_live_events();
    let catalog = LocalResource::new(move || {
        live.version(CardFeed::Packs(game_id));
        get_card_catalog(game_id)
    });
    let shown = RwSignal::new(None);
    Effect::new(move |_| {
        if let Some(fetched) = catalog.get() {
            if shown.with_untracked(|shown| shown.as_ref() != Some(&fetched)) {
                shown.set(Some(fetched));
            }
        }
    });
    let dealing = || view! { <p class="loading-text">"Dealing…"</p> };
    // A `Provider`, not `provide_context`: a component has no owner of its
    // own, so a plain context would reach its siblings too, and the Live
    // tab's review queue would draw from the Cards tab's catalog, which may
    // not have arrived yet.
    view! {
        <Provider value=stored>
        <ClientOnly fallback=dealing>
            {
                let children = children.clone();
                move || match shown.get() {
                    None => dealing().into_any(),
                    Some(Ok(catalog)) => {
                        stored.set_value(catalog);
                        view! { <CatalogFonts /> {children()} }.into_any()
                    }
                    Some(Err(e)) => error_note(&e),
                }
            }
        </ClientOnly>
        </Provider>
    }
}

/// A table as one viewer receives it: the player's [`TableState`], or the
/// Gamemaster's [`GmTable`] with the definitions behind it.
pub trait TableView: Clone + Send + Sync + 'static {
    fn table(&self) -> &TableState;
}

impl TableView for TableState {
    fn table(&self) -> &TableState {
        self
    }
}

impl TableView for GmTable {
    fn table(&self) -> &TableState {
        &self.table
    }
}

/// One team's table as the server last confirmed it. It refetches when that
/// team's hand or the game's decks change, and takes an action's reply at
/// once. A refetch under a new resync generation becomes a new `baseline`,
/// so the table shows its cards at rest instead of replaying their arrival.
pub struct LiveTable<T: 'static> {
    pub view: RwSignal<Option<T>>,
    pub baseline: RwSignal<u64>,
    pub error: RwSignal<String>,
    /// A request is in flight; the table's controls wait for it.
    pub busy: RwSignal<bool>,
    /// Bumped to fetch the table again after a failure.
    reload: RwSignal<u64>,
    /// A purchase is waiting for its reply, which brings the new card and
    /// closes the shop. A refetch with the card that lands first waits in
    /// `held`, or the card would make its entrance behind the shop.
    buying: StoredValue<bool>,
    held: StoredValue<Option<(u64, T)>>,
    live: LiveEvents,
}

impl<T> Clone for LiveTable<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for LiveTable<T> {}

impl<T: TableView> LiveTable<T> {
    pub fn new<Fut>(game_id: i64, team_id: i64, fetch: impl Fn() -> Fut + 'static) -> Self
    where
        Fut: Future<Output = Result<Option<T>, ServerFnError>> + 'static,
    {
        let live = use_live_events();
        let this = Self {
            view: RwSignal::new(None),
            baseline: RwSignal::new(0),
            error: RwSignal::new(String::new()),
            busy: RwSignal::new(false),
            reload: RwSignal::new(0),
            buying: StoredValue::new(false),
            held: StoredValue::new(None),
            live,
        };
        let fetched = LocalResource::new(move || {
            this.reload.track();
            live.version(CardFeed::Hand { game_id, team_id });
            live.version(CardFeed::Decks(game_id));
            // A team that joins is another to play a card on.
            live.version(FlowFeed::Roster(game_id));
            let generation = live.resync_generation();
            let request = fetch();
            async move { (generation, request.await) }
        });
        Effect::new(move |_| match fetched.get() {
            Some((generation, Ok(Some(next)))) if this.buying.get_value() && this.is_news(&next) => {
                this.held.set_value(Some((generation, next)));
            }
            Some((generation, Ok(next))) => this.show(generation, next),
            Some((_, Err(e))) => this.error.set(error_text(&e)),
            None => {}
        });
        this
    }

    fn show(self, generation: u64, next: Option<T>) {
        let Some(next) = next else {
            return self.view.set(None);
        };
        if self.baseline.get_untracked() != generation {
            self.baseline.set(generation);
        }
        self.accept(next);
    }

    /// Stop holding news back for a purchase, and show what waited.
    fn release(self) {
        self.buying.set_value(false);
        if let Some((generation, next)) = self.held.try_update_value(Option::take).flatten() {
            self.show(generation, Some(next));
        }
    }

    fn is_news(self, next: &T) -> bool {
        self.view.with_untracked(|view| {
            view.as_ref().is_some_and(|current| !current.table().supersedes(next.table()))
        })
    }

    /// Keep `next` unless a newer state has already arrived.
    fn accept(self, next: T) {
        self.view.update(|view| match view {
            Some(current) if !next.table().supersedes(current.table()) => {}
            _ => *view = Some(next),
        });
    }

    /// Refetch after a write that doesn't return the table, such as an upload.
    pub fn wrote(self, events: Vec<LiveEvent>) {
        for event in events {
            self.live.written(event);
        }
    }

    /// Take a table a request returned, unless a newer one has arrived.
    pub fn take(self, next: T) {
        self.accept(next);
    }

    /// Fetch the table again, as after a failed first load.
    pub fn retry(self) {
        self.error.set(String::new());
        self.reload.update(|n| *n += 1);
    }

    /// What stands in for the table until its first state lands: `loading`,
    /// or why the fetch failed, with a way to try again.
    pub fn placeholder(self, loading: &'static str) -> impl IntoView {
        move || {
            let error = self.error.get();
            if error.is_empty() {
                return view! { <p class="loading-text">{loading}</p> }.into_any();
            }
            view! {
                <div class="table-failed" role="alert">
                    <p>{format!("Couldn't load the cards. {error}")}</p>
                    <button type="button" class="btn-secondary" on:click=move |_| self.retry()>
                        "Retry"
                    </button>
                </div>
            }
            .into_any()
        }
    }

    /// The table's state, or an empty one until the first fetch lands.
    pub fn state(self) -> Memo<TableState> {
        Memo::new(move |_| {
            self.view
                .with(|v| v.as_ref().map(|v| v.table().clone()))
                .unwrap_or_default()
        })
    }

    /// Send one request and show the table it returns, or its refusal in
    /// `error`. `events` describe the write, so the rest of the page refreshes
    /// even while the live stream is down.
    pub fn run<R: 'static>(
        self,
        request: impl Future<Output = Result<R, ServerFnError>> + 'static,
        reply: impl FnOnce(R) -> T + 'static,
        events: Vec<LiveEvent>,
    ) {
        self.busy.set(true);
        self.error.set(String::new());
        leptos::task::spawn_local(async move {
            let result = request.await;
            // The page may have gone while the request was out.
            if self.view.is_disposed() {
                return;
            }
            self.busy.set(false);
            match result {
                Ok(value) => {
                    self.accept(reply(value));
                    for event in events {
                        self.live.written(event);
                    }
                }
                Err(e) => {
                    self.error.set(error_text(&e));
                    self.reload.update(|n| *n += 1);
                }
            }
            // Once the bought card is on the table, so that a new generation
            // doesn't take it as already in hand.
            leptos::task::tick().await;
            if !self.view.is_disposed() {
                self.release();
            }
        });
    }

    /// Send a purchase from an open shop, as [`Self::run`] does.
    pub fn buy(
        self,
        request: impl Future<Output = Result<T, ServerFnError>> + 'static,
        reply: impl FnOnce(T) -> T + 'static,
        events: Vec<LiveEvent>,
    ) {
        self.buying.set_value(true);
        self.run(request, reply, events);
    }
}

/// `value`, once it has stopped changing for `delay`.
fn debounced<T: Clone + Send + Sync + 'static>(value: Signal<T>, delay: Duration) -> Signal<T> {
    let settled = RwSignal::new(value.get_untracked());
    let pending = StoredValue::new_local(None::<TimeoutHandle>);
    Effect::new(move |_| {
        let next = value.get();
        pending.update_value(|handle| {
            if let Some(handle) = handle.take() {
                handle.clear();
            }
            *handle = set_timeout_with_handle(move || settled.set(next), delay).ok();
        });
    });
    settled.into()
}

/// The calling player's team table.
pub fn player_table(game_id: i64, team_id: i64) -> LiveTable<TableState> {
    LiveTable::new(game_id, team_id, get_team_table)
}

/// The player's Hand pane: piles, fan and shops, with discards as card
/// buttons. A challenge's checkpoints, or its single proof, open the
/// [camera](crate::ui::camera); a curse or power-up is swiped up to
/// [play](crate::ui::play).
#[component]
pub fn PlayerHand(
    game_id: i64,
    team_id: i64,
    table: LiveTable<TableState>,
    balance: Signal<Option<i64>>,
    hunted: Signal<bool>,
    /// The other teams, to play cards on.
    #[prop(into)]
    rivals: Signal<Vec<Rival>>,
    #[prop(into)] paused: Signal<bool>,
    #[prop(into)] now: Signal<i64>,
    /// Set to open a held card, as the claim page's link does.
    reveal: RwSignal<Option<InstanceId>>,
    /// Set to open the choice of mandatory challenge, if the team owes one.
    choose: RwSignal<bool>,
    /// A report whose card is held up with its answer on it.
    revealed: RwSignal<Option<IntelReport>>,
    /// Opens the player map focused on a specific indicator ID.
    map_focus: RwSignal<Option<String>>,
) -> impl IntoView {
    let ready = move || table.view.with(Option::is_some);
    view! {
        <div class="hand-pane">
            <CatalogScope game_id=game_id>
                <Show when=ready fallback=move || table.placeholder("Dealing…")>
                    <PlayerTable game_id=game_id team_id=team_id table=table paused=paused now=now balance=balance hunted=hunted
                        rivals=rivals reveal=reveal choose=choose revealed=revealed map_focus=map_focus />
                </Show>
            </CatalogScope>
        </div>
    }
}

#[component]
fn PlayerTable(
    game_id: i64,
    team_id: i64,
    table: LiveTable<TableState>,
    balance: Signal<Option<i64>>,
    hunted: Signal<bool>,
    rivals: Signal<Vec<Rival>>,
    paused: Signal<bool>,
    now: Signal<i64>,
    reveal: RwSignal<Option<InstanceId>>,
    choose: RwSignal<bool>,
    revealed: RwSignal<Option<IntelReport>>,
    map_focus: RwSignal<Option<String>>,
) -> impl IntoView {
    let state = table.state();
    let selection = RwSignal::new(None::<TableSelection>);
    Effect::new(move |_| {
        if choose.get() {
            choose.set(false);
            if state.with_untracked(TableState::pick_pending) {
                table.error.set(String::new());
                selection.set(Some(TableSelection::Mandatory));
            }
        }
    });
    // Whoever leaves the shop before the reply has nothing in the way.
    let shopping = |s: &Option<TableSelection>| {
        matches!(s, Some(TableSelection::Mystery(..) | TableSelection::Shop(..)))
    };
    Effect::new(move |_| {
        if !selection.with(shopping) && table.busy.get_untracked() {
            table.release();
        }
    });
    let choice_front = RwSignal::new(None::<InstanceId>);
    acknowledge_on_screen(state, selection, choice_front, Signal::derive(move || revealed.with(Option::is_some)));
    refocus_notice(selection);
    let order = remembered_order();
    let hand = LiveEvent::from(CardEvent::HandChanged { game_id, team_id });
    let decks = LiveEvent::from(CardEvent::DecksChanged { game_id });
    let scores = LiveEvent::from(FlowEvent::ScoresChanged { game_id });
    let close = move |table: TableState| {
        selection.set(None);
        table
    };
    // They may have a card open by the time it comes.
    let leave_shop = move |table: TableState| {
        if selection.with_untracked(shopping) {
            selection.set(None);
        }
        table
    };
    let quote = RwSignal::new(None::<card_studio::card_table::OddsQuote>);
    let evidence = RwSignal::new(None::<EvidenceRequest>);

    // A swiped card holds up while its choices are asked, then flies while
    // the play is on its way. It lands once the server answers: gone from
    // the hand, in play on the team, or back where it was with the refusal.
    let throw = RwSignal::new(None::<Throw>);
    // What the last play did, in words, when it isn't an answer to show on the
    // card.
    let note = RwSignal::new(String::new());
    Effect::new(move |_| {
        if !table.busy.get() && matches!(throw.get_untracked(), Some(Throw::Flying(_))) {
            throw.set(None);
        }
    });
    Effect::new(move |_| {
        if selection.with(Option::is_some) {
            note.set(String::new());
        }
    });
    // What a curse just did to a challenge in the hand, unless it's held up
    // and says so itself.
    Effect::new(move |before: Option<TableState>| {
        let now = state.get();
        if let Some((id, told)) = before.and_then(|before| now.news(&before)) {
            if !matches!(selection.get_untracked(), Some(TableSelection::Card(open, _)) if open == id) {
                note.set(told);
            }
        }
        now
    });
    // Once a card is back with an answer, "sent" is old news.
    let answers = Memo::new(move |_| state.with(|s| s.cards.iter().filter(|c| c.returned()).count()));
    Effect::new(move |before: Option<usize>| {
        let now = answers.get();
        if before.is_some_and(|before| now > before) {
            note.set(String::new());
        }
        now
    });
    let send = Callback::new({
        let events = vec![hand.clone(), scores.clone(), FlowEvent::EffectsChanged { game_id }.into()];
        move |mut req: PlayRequest| {
            let Some(shape) = state.with_untracked(|s| s.card(req.instance_id)?.face.card().play.clone()) else {
                return;
            };
            let id = req.instance_id;
            throw.set(Some(Throw::Flying(id)));
            note.set(String::new());
            // Asked in the swipe, which some phones insist on, and answered
            // before the play goes, so the question doesn't use up the card's
            // time. Whatever the answer, the card is played.
            let compass = shape.compass.then(allow);
            let request = async move {
                if let Some(answer) = compass {
                    answer.await;
                }
                if shape.reads_position {
                    req.fix = Some(locate().await.map_err(ServerFnError::new)?);
                }
                play_card(req).await
            };
            table.run(
                request,
                move |outcome| show_outcome(outcome, id, note, revealed),
                events.clone(),
            );
        }
    });
    let hand_events = vec![hand.clone()];
    let play = Callback::new(move |id: InstanceId| {
        // Back with an answer, there's nothing left to do but put it away.
        if state.with_untracked(|s| s.card(id).is_some_and(TableCard::returned)) {
            throw.set(Some(Throw::Flying(id)));
            return table.run(put_away_card(id), |t| t, hand_events.clone());
        }
        let Some(choices) = state.with_untracked(|s| s.card(id).map(|c| asks_choices(c.face.card()))) else {
            return;
        };
        if choices {
            table.error.set(String::new());
            throw.set(Some(Throw::Aiming(id)));
        } else {
            send.run(PlayRequest {
                instance_id: id,
                ..PlayRequest::default()
            });
        }
    });
    let actions = TableActions {
        draw: Some(Callback::new({
            let events = vec![hand.clone(), decks.clone()];
            move |kind| table.run(draw_card(kind), |t| t, events.clone())
        })),
        buy_unseen: Some(Callback::new({
            let events = vec![hand.clone(), decks.clone(), scores.clone()];
            move |(kind, spend)| {
                if let Some(current) = quote.get_untracked().filter(|q| (q.kind, q.spend) == (kind, spend)) {
                    table.buy(buy_unseen(current), leave_shop, events.clone());
                }
            }
        })),
        buy: Some(Callback::new({
            let events = vec![hand.clone(), scores.clone()];
            move |card_id| table.buy(buy_card(card_id), leave_shop, events.clone())
        })),
        checkpoint: Callback::new(move |(id, key): (InstanceId, String)| {
            match state.with_untracked(|s| evidence_for(s, id, &key)) {
                Some(request) => evidence.set(Some(request)),
                None => table
                    .error
                    .set("That step is no longer on the card.".into()),
            }
        }),
        appeal: Some(Callback::new({
            let events = vec![hand.clone()];
            move |submission| table.run(appeal_submission(submission), |t| t, events.clone())
        })),
        play: Some(play),
        lock_in: Some(Callback::new({
            let events = vec![hand.clone()];
            move |(id, lock)| table.run(pick_mandatory_challenge(id, lock), |t| t, events.clone())
        })),
    };

    // The shop's odds come from the live deck, quoted once the spend settles
    // and again whenever the table moves on; the shop shows only a quote that
    // matches both.
    let least = move |kind| state.with_untracked(|s| s.supply(kind).spends().0);
    let spend = RwSignal::new(CardKind::first(CardType::is_mystery).map_or(0, least));
    let settled = debounced(spend.into(), Duration::from_millis(250));
    let shop_open = move || match selection.get() {
        Some(TableSelection::Mystery(kind, _)) => Some(kind),
        _ => None,
    };
    let shop_revision = Memo::new(move |_| state.with(|s| s.shop_revision));
    let preview = LocalResource::new(move || {
        shop_revision.track();
        let asked = shop_open()
            .map(|kind| (kind, settled.get()))
            .filter(|&(kind, amount)| amount >= least(kind));
        async move {
            match asked {
                Some((kind, spend)) => Some(preview_odds(kind, spend).await),
                None => None,
            }
        }
    });
    Effect::new(move |_| match preview.get().flatten() {
        Some(Ok(next)) => {
            if next.revision > shop_revision.get_untracked() {
                table.reload.update(|n| *n += 1);
            }
            quote.set(Some(next));
        }
        Some(Err(e)) => {
            quote.set(None);
            table.error.set(format!(
                "Couldn't check the odds. Change the amount or reopen the shop to retry. {}",
                error_text(&e)
            ));
        }
        None => {}
    });

    let confirm_discard = RwSignal::new(None::<InstanceId>);
    let blocked = Signal::derive(move || paused.get() || table.busy.get());
    let card_actions = Callback::new(move |id: InstanceId| {
        let in_play = move || state.with(|s| s.card(id).and_then(|c| c.status.in_play.clone()));
        let in_play = move || {
            in_play().map(|p| {
                let events = vec![
                    CardEvent::HandChanged { game_id, team_id }.into(),
                    FlowEvent::ScoresChanged { game_id }.into(),
                ];
                view! {
                    <InPlayButtons table=table id=id in_play=p now=now blocked=blocked note=note
                        revealed=revealed confirm=confirm_discard hand_events=events />
                }
            })
        };
        let destination = move || state.with(|s| s.card(id).and_then(|c| c.status.destination.clone()));
        let price = move || state.with(|s| s.discard_price(id));
        let short = move |fee: i64| fee > 0 && balance.get().is_none_or(|cash| cash < fee);
        let events = vec![
            CardEvent::HandChanged { game_id, team_id }.into(),
            CardEvent::DecksChanged { game_id }.into(),
            FlowEvent::ScoresChanged { game_id }.into(),
        ];
        view! {
            {move || destination().and_then(|dest| {
                let ind_id = dest.live_indicator(now.get())?.to_string();
                let label = dest.label();
                let aria = format!("Show {label} on map");
                Some(view! {
                    <button type="button" class="inspect-dest"
                        aria-label=aria
                        on:click=move |_| map_focus.set(Some(ind_id.clone()))>
                        <svg aria-hidden="true" width="16" height="16" viewBox="0 0 24 24" fill="none"
                            stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                            <path d="M12 21s-6-5.4-6-10a6 6 0 1 1 12 0c0 4.6-6 10-6 10Z" />
                            <circle cx="12" cy="11" r="2.2" />
                        </svg>
                        <span>{label}</span>
                        <span aria-hidden="true">"›"</span>
                    </button>
                })
            })}
            {in_play}
            {move || price().map(|fee| {
                let events = events.clone();
                let confirming = move || confirm_discard.get() == Some(id);
                view! {
                    <button class:confirm=confirming
                        disabled=move || paused.get() || table.busy.get() || short(fee)
                        on:click=move |_| if confirming() {
                            confirm_discard.set(None);
                            table.run(discard_card(id), close, events.clone());
                        } else {
                            confirm_discard.set(Some(id));
                        }>
                        {move || match (confirming(), fee) {
                            (true, 0) => "Confirm discard".to_string(),
                            (true, fee) => format!("Pay ${fee} to discard"),
                            (false, 0) => "Discard".to_string(),
                            (false, fee) => format!("Discard · ${fee}"),
                        }}
                    </button>
                }
            })}
        }
        .into_any()
    });
    let reading = Callback::new(move |id: InstanceId| view! { <InPlayReading game_id=game_id state=state id=id paused=paused /> }.into_any());
    let hint = move || {
        let Some(TableSelection::Card(id, _)) = selection.get() else {
            return None;
        };
        let now = now.get();
        state.with(|s| card_hint(s, s.card(id)?, now))
    };
    let hands_over = move |id: InstanceId| {
        state.with_untracked(|s| s.card(id)?.face.card().play.as_ref().map(PlayShape::hands_over)) == Some(true)
    };
    // The card being handed over flies from the tray's last step, so that
    // stays until the server answers.
    let aiming = Memo::new(move |before: Option<&Option<InstanceId>>| match throw.get() {
        Some(Throw::Aiming(id)) => Some(id),
        Some(Throw::Flying(id)) if before == Some(&Some(id)) && hands_over(id) => Some(id),
        _ => None,
    });
    let sending = Signal::derive(move || matches!(throw.get(), Some(Throw::Flying(_))));
    // The table can move on while the player chooses: a teammate finishes the
    // last challenge there was to pass on. The card then says what's wrong.
    Effect::new(move |_| {
        if let Some(Throw::Aiming(id)) = throw.get() {
            if state.with(|s| !matches!(s.play_check(id, now.get()), Some(Ok(())))) {
                throw.set(None);
            }
        }
    });
    let tray = move || {
        let id = aiming.get()?;
        let card = state.with_untracked(|s| s.card(id).map(|c| c.face.card().clone()))?;
        let shape = card.play.clone()?;
        Some(view! {
            <PlayTray game_id=game_id id=id card=card shape=shape state=state rivals=rivals now=now busy=blocked sending=sending
                on_play=send on_cancel=Callback::new(move |()| throw.set(None)) />
        })
    };
    let inspector_extra = move || {
        view! {
            {hint}
            <p class="inspect-note" role="status">{move || note.get()}</p>
            <p class="inspect-error" role="alert">{move || table.error.get()}</p>
            {tray}
        }
    };

    view! {
        <ClaimLockNotice hunted=hunted state=state now=now on_show=Callback::new(move |card| match card {
            Some(_) => reveal.set(card),
            None => choose.set(true),
        }) />
        <HandTable balance=balance state=state actions=actions selection=selection error=table.error
            paused=Signal::derive(move || paused.get() || table.busy.get())
            now=now baseline=table.baseline spend=spend odds=quote.into() reveal=reveal
            card_actions=card_actions reading=reading inspector_extra=inspector_extra order=order throw=throw
            choice_front=choice_front
            on_close=Callback::new(move |()| {
                confirm_discard.set(None);
                if matches!(throw.get_untracked(), Some(Throw::Aiming(_))) {
                    throw.set(None);
                }
            }) />
        <p class="table-note" role="status"
            hidden=move || selection.with(Option::is_some) || note.with(String::is_empty)>
            {move || note.get()}
        </p>
        <p class="table-error" role="alert"
            hidden=move || selection.with(Option::is_some) || table.error.with(String::is_empty)>
            {move || table.error.get()}
        </p>
        <RevealedCard game_id=game_id revealed=revealed now=now />
        <EvidenceSheet request=evidence table=table game_id=game_id team_id=team_id now=now />
    }
}

/// A card played on the team may wait for the team to see it before its
/// clock starts. Tell the server when such a card is on screen: the page is
/// visible, and nothing modal covers the hand (a drawer, the camera sheet, the
/// shop, another card held up), or the card is the one held up or in front in
/// the choice of mandatory challenge. A failed call is tried again the next
/// time any of that changes.
fn acknowledge_on_screen(
    state: Memo<TableState>,
    selection: RwSignal<Option<TableSelection>>,
    choice_front: RwSignal<Option<InstanceId>>,
    // A card that has left the hand is held up over it.
    revealed: Signal<bool>,
) {
    #[cfg(feature = "hydrate")]
    {
        use std::collections::BTreeSet;

        use card_studio::card_table::Countdown;
        use wasm_bindgen::{closure::Closure, JsCast};
        use web_sys::{MutationObserver, MutationObserverInit, VisibilityState};

        use crate::api::play::acknowledge_card;

        // Every table change reruns this, so a failed call is tried again.
        let unseen = move || {
            state.with(|s| {
                s.cards
                    .iter()
                    .filter(|c| {
                        c.status
                            .seal
                            .as_ref()
                            .is_some_and(|seal| matches!(seal.countdown, Countdown::WaitingForNotice { .. }))
                    })
                    .map(|c| c.instance_id)
                    .collect::<Vec<_>>()
            })
        };
        let document = web_sys::window().and_then(|w| w.document());
        let shown = |doc: &Option<web_sys::Document>| {
            doc.as_ref()
                .is_some_and(|d| d.visibility_state() == VisibilityState::Visible)
        };
        // The card inspector follows `selection`; any other open dialog is
        // over the hand.
        let covered = |doc: &Option<web_sys::Document>| {
            doc.as_ref()
                .is_some_and(|d| d.query_selector("dialog[open]:not(.card-inspection)").ok().flatten().is_some())
        };
        let visible = RwSignal::new(shown(&document));
        let modal = RwSignal::new(covered(&document));

        /// Stops listening with the table. The callbacks drop after.
        struct Watch {
            document: Option<web_sys::Document>,
            on_change: Closure<dyn FnMut()>,
            observer: Option<MutationObserver>,
            _on_dialog: Closure<dyn FnMut()>,
        }
        impl Drop for Watch {
            fn drop(&mut self) {
                if let Some(doc) = &self.document {
                    let _ = doc.remove_event_listener_with_callback("visibilitychange", self.on_change.as_ref().unchecked_ref());
                }
                if let Some(observer) = &self.observer {
                    observer.disconnect();
                }
            }
        }
        let on_change = Closure::<dyn FnMut()>::new({
            let document = document.clone();
            move || visible.set(shown(&document))
        });
        if let Some(doc) = &document {
            let _ = doc.add_event_listener_with_callback("visibilitychange", on_change.as_ref().unchecked_ref());
        }
        // A dialog opening or closing changes its `open` attribute.
        let on_dialog = Closure::<dyn FnMut()>::new({
            let document = document.clone();
            move || modal.set(covered(&document))
        });
        let observer = document.as_ref().and_then(|doc| {
            let observer = MutationObserver::new(on_dialog.as_ref().unchecked_ref()).ok()?;
            let options = MutationObserverInit::new();
            options.set_subtree(true);
            options.set_attribute_filter(&js_sys::Array::of1(&"open".into()));
            let root: web_sys::Node = doc.document_element()?.into();
            observer.observe_with_options(&root, &options).ok()?;
            Some(observer)
        });
        let _watch = StoredValue::new_local(Watch {
            document,
            on_change,
            observer,
            _on_dialog: on_dialog,
        });

        let sent = StoredValue::new(BTreeSet::<InstanceId>::new());
        Effect::new(move |_| {
            _watch.with_value(|_| ());
            if !visible.get() || modal.get() || revealed.get() {
                return;
            }
            for id in unseen() {
                let on_screen = selection.with(|s| match s {
                    None => true,
                    Some(TableSelection::Card(held, _)) => *held == id,
                    // One dealt while the team chooses may be off the side.
                    Some(TableSelection::Mandatory) => choice_front.get() == Some(id),
                    Some(TableSelection::Mystery(..) | TableSelection::Shop(..)) => false,
                });
                if !on_screen {
                    continue;
                }
                if !sent.try_update_value(|s| s.insert(id)).unwrap_or(false) {
                    continue;
                }
                leptos::task::spawn_local(async move {
                    if acknowledge_card(id).await.is_err() {
                        sent.try_update_value(|s| {
                            s.remove(&id);
                        });
                    }
                });
            }
        });
    }
    #[cfg(not(feature = "hydrate"))]
    let _ = (state, selection, choice_front, revealed);
}

/// The choice of mandatory challenge goes as soon as the team has made it, and
/// takes with it whatever had focus. Once it's closed, and the card it may lead
/// to, focus goes to the notice, which says how the team stands now.
fn refocus_notice(selection: RwSignal<Option<TableSelection>>) {
    #[cfg(feature = "hydrate")]
    {
        use wasm_bindgen::JsCast;
        let chose = StoredValue::new(false);
        Effect::new(move |_| match selection.get() {
            Some(TableSelection::Mandatory) => chose.set_value(true),
            None if chose.get_value() => {
                chose.set_value(false);
                request_animation_frame(|| {
                    let Some(doc) = web_sys::window().and_then(|w| w.document()) else {
                        return;
                    };
                    let lost = doc.active_element().is_none_or(|el| el.tag_name() == "BODY");
                    let notice = doc.query_selector(".claim-lock-notice button").ok().flatten();
                    if let Some(button) = notice.filter(|_| lost).and_then(|el| el.dyn_into::<web_sys::HtmlElement>().ok()) {
                        let _ = button.focus();
                    }
                });
            }
            _ => {}
        });
    }
    #[cfg(not(feature = "hydrate"))]
    let _ = selection;
}

/// How the player sorts their hand, kept on this device so the fan opens the
/// same way next time. The table renders in the browser only, so the saved
/// choice is in place before the fan first lays out.
fn remembered_order() -> RwSignal<HandOrder> {
    let order = RwSignal::new(HandOrder::default());
    #[cfg(feature = "hydrate")]
    {
        const KEY: &str = "gps-tag.hand-order";
        let storage = || web_sys::window()?.local_storage().ok().flatten();
        if let Some(saved) = storage()
            .and_then(|s| s.get_item(KEY).ok().flatten())
            .and_then(|key| HandOrder::from_key(&key))
        {
            order.set(saved);
        }
        Effect::new(move |_| {
            let key = order.get().key();
            if let Some(s) = storage() {
                let _ = s.set_item(KEY, key);
            }
        });
    }
    order
}

/// The step a swipe or a row's tap names: one of the card's checkpoints, or
/// else its single proof for [`SINGLE_STEP_CHECKPOINT`].
fn evidence_for(state: &TableState, id: InstanceId, key: &str) -> Option<EvidenceRequest> {
    let card = state.card(id)?.face.card();
    let step = card
        .checkpoints
        .iter()
        .find(|step| step.id == key)
        .or(card.proof.as_ref().filter(|_| key == SINGLE_STEP_CHECKPOINT))
        .cloned()?;
    // Not what the card shows already.
    let reward = Some(step.reward.as_str()).filter(|r| !r.is_empty() && card.badge.as_deref() != Some(*r));
    let brief: Vec<&str> = step.needs().into_iter().chain(reward).collect();
    Some(EvidenceRequest {
        instance: id,
        title: card.title.clone(),
        brief: (!brief.is_empty()).then(|| brief.join(" · ")),
        step,
    })
}

/// Leave the work to the card, its clock and its controls. Keep their
/// explanation for screen readers, and show anything the face can't say.
fn card_hint(state: &TableState, card: &TableCard, now: i64) -> Option<AnyView> {
    let def = card.face.card();
    let seal = card.status.seal.as_ref();
    let active = seal.is_some() || card.status.in_play.is_some();
    let asks_proof = (def.proof.is_some() || !def.checkpoints.is_empty()) && !def.standing;
    let visible = "inspect-hint";
    let spoken = "sr-only";
    let uncounted = (def.kind.is_proved() && state.pick_pending())
        .then(|| view! { <p class=visible>"This won't unlock claims unless you lock it in."</p> });
    // If a GPS destination has no live map indicator (hidden or expired),
    // still surface its sector and radius right on the card.
    let static_dest = card.status.destination.as_ref().and_then(|dest| {
        dest.live_indicator(now)
            .is_none()
            .then(|| view! { <p class=visible>{format!("Destination: {}.", dest.label())}</p> })
    });
    let story = match (&card.status.missed, seal) {
        (Some(missed), _) => Some(missed.story()),
        (_, Some(seal)) if seal.countdown != Countdown::AwaitingVerdict => seal.kind.story(),
        _ => None,
    };
    if let Some(story) = story {
        return Some(view! { {static_dest}<p class=visible>{story}</p>{uncounted} }.into_any());
    }
    let kind = def.kind;
    let (class, text): (_, Cow<str>) = match &card.status.in_play {
        _ if seal.is_some_and(|s| s.countdown == Countdown::AwaitingVerdict) => {
            (spoken, "Your proof is being checked. The clock waits for the verdict.".into())
        }
        Some(InPlay::Blocker { .. }) => {
            let slot = CardKind::first_or_any(CardType::is_proved).one();
            (visible, format!("This {} fills a {slot} slot until you pay to clear it.", kind.one()).into())
        }
        Some(InPlay::Returned { .. }) => (visible, "A copy stays in your Log.".into()),
        Some(InPlay::Bearing | InPlay::Charges { .. }) => return None,
        None if kind.is_proved() => match (def.checkpoints.is_empty(), &def.proof) {
            (false, _) => (spoken, "Send each checkpoint's proof as you finish it.".into()),
            (true, Some(_)) => (spoken, "Send your proof when it's done to collect the reward.".into()),
            (true, None) => (visible, "Show the Gamemaster when it's done to collect the reward.".into()),
        },
        None if active && asks_proof => (spoken, "Send your proof before the clock runs out.".into()),
        None if active && kind.hostile => {
            (spoken, format!("This {} is on your team. Stick to it until it ends.", kind.one()).into())
        }
        None if active => (spoken, format!("This {} is working for your team.", kind.one()).into()),
        None if def.standing => (visible, "This card stays in your hand.".into()),
        None if kind.hostile && def.play.as_ref().is_some_and(|p| p.target.is_holder()) => {
            // The card may say so already, as its category.
            let said = Role::holder().is_some_and(|role| def.category == role.name);
            (if said { spoken } else { visible }, format!("It plays on the team with {}.", held_thing()).into())
        }
        None => return None,
    };
    Some(view! { {static_dest}<p class=class>{text}</p>{uncounted} }.into_any())
}

/// The team's cards that are running now, each a button that opens it: a
/// curse in effect, a power-up in use, a challenge against the clock. Shown
/// in the HUD, so a sealed card is one tap away wherever the fan has scrolled.
#[component]
pub fn ActiveCards(
    table: LiveTable<TableState>,
    hunted: Signal<bool>,
    #[prop(into)] now: Signal<i64>,
    /// Opens a held card.
    reveal: RwSignal<Option<InstanceId>>,
) -> impl IntoView {
    let state = table.state();
    let active = Memo::new(move |_| {
        let is_hunted = hunted.get();
        state.with(|s| {
            s.cards
                .iter()
                .filter_map(|card| {
                    // For Hunters, ClaimLockNotice already opens the card blocking
                    // claims (and shows any countdown), so don't duplicate it here.
                    if !is_hunted
                        && (s.claim_blocked_by == Some(card.instance_id)
                            || s.is_claim_lock(card.instance_id))
                    {
                        return None;
                    }
                    let seal = card.status.seal.clone()?;
                    let face = card.face.card();
                    Some((card.instance_id, face.title.clone(), face.kind, seal))
                })
                .collect::<Vec<_>>()
        })
    });
    move || {
        active
            .get()
            .into_iter()
            .map(|(id, title, kind, seal)| {
                let countdown = seal.countdown;
                let label = format!("Show {title}, {}", seal.kind.spoken(kind));
                let title = if seal.kind == SealKind::GetBack { "Go back across the road".into() } else { title };
                view! {
                    <button type="button" class="hud-card" aria-label=move || format!("{label}, {}", countdown.text(now.get()))
                        class:curse=seal.kind.is_hostile() class:benefit=seal.kind == SealKind::Benefit
                        on:click=move |_| reveal.set(Some(id))>
                        <span class="hud-card-title">{seal.kind.is_hostile().then_some("ϟ ")}{title}</span>
                        <span class="timer" role="timer">{move || countdown.text(now.get())}</span>
                    </button>
                }
            })
            .collect_view()
    }
}

/// Why the team can't claim The Box, with a button to the card that unlocks
/// it, or to choose one. Grouped in a single container above the table so
/// multiple requirements never collide with the landscape grid.
#[component]
fn ClaimLockNotice(
    hunted: Signal<bool>,
    #[prop(into)] state: Signal<TableState>,
    #[prop(into)] now: Signal<i64>,
    /// Opens the locked-in card, or without one the choice.
    on_show: Callback<Option<InstanceId>>,
) -> impl IntoView {
    let notices = Memo::new(move |_| {
        let is_hunted = hunted.get();
        state.with(|s| {
            let block_card = (!is_hunted)
                .then_some(s.claim_blocked_by)
                .flatten()
                .and_then(|id| s.card(id));
            let lock = s.claim_lock.as_ref();
            let multiple = block_card.is_some() && lock.is_some();
            let timed = |card: &TableCard| {
                card.status
                    .seal
                    .as_ref()
                    .map(|seal| seal.countdown)
                    .filter(|c| !matches!(c, Countdown::UntilCleared))
            };
            let mut out = Vec::new();
            if let Some(card) = block_card {
                let text = if multiple {
                    format!("Complete {}", card.face.card().title)
                } else {
                    format!("Complete {} to claim The Box.", card.face.card().title)
                };
                out.push((text, Some(card.instance_id), timed(card)));
            }
            if let Some(lock) = lock {
                let locked = lock.instance_id.and_then(|id| s.card(id));
                let text = match (locked, is_hunted, multiple) {
                    (Some(card), true, _) => format!("Mandatory for your next claim · {}", card.face.card().title),
                    (Some(card), false, true) => format!("Finish {}", card.face.card().title),
                    (Some(card), false, false) => format!("Finish {} to claim The Box again.", card.face.card().title),
                    (None, true, _) => "Choose the challenge that unlocks your next claim.".into(),
                    (None, false, true) => "Choose mandatory challenge".into(),
                    (None, false, false) => "Choose the challenge that unlocks claims.".into(),
                };
                out.push((text, locked.map(|c| c.instance_id), locked.and_then(timed)));
            }
            out
        })
    });
    move || {
        let items = notices.get();
        if items.is_empty() {
            return None;
        }
        Some(view! {
            <div class="claim-lock-notice" role="status">
                {items.into_iter().map(|(text, card, countdown)| {
                    view! {
                        <button type="button" on:click=move |_| on_show.run(card)>
                            {card.is_some().then(|| view! { <span class="sr-only">"Show card. "</span> })}
                            <span class="min-w-0 flex-1">{text}</span>
                            {countdown.map(|c| view! {
                                <span class="claim-lock-timer" role="timer">{move || c.text(now.get())}</span>
                            })}
                            <span aria-hidden="true">"›"</span>
                        </button>
                    }
                }).collect_view()}
            </div>
        })
    }
}
