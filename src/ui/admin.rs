//! What GPS Tag puts on the Gamemaster's pages.
pub mod boxes;
pub mod dev;
pub mod packs;

use card_studio::gm::{hand_address, hands_tab, AdminGamePacksPanel, AdminGameSettingsPanel, AdminReviewPanel};
use flow::{
    gps::circle_outline,
    ui::{CreateGameFields, GmPage, GmScreens, LiveGame, SetupLinks, SheetParts, SheetTeam, Tab},
};
use leptos::prelude::*;
use leptos_router::{
    components::A,
    hooks::{use_location, use_navigate},
    NavigateOptions,
};
use map::{
    model::Sector,
    ui::{GmLiveMap, SectorEditor, SectorMap, SectorWords},
};
use messages::ui::{QueuePanel, TeamForm};
use proof::model::ReviewFix;
use serde_json::{Map, Value};
use ui_kit::{error_note, failure, plural, ClientOnly, Confirm};

use crate::{
    api::{
        dev::get_dev_mode,
        games::{AdminRotateClaimCode, CreateGame},
        ledger::AdminSetHunted,
    },
    duration::{self, parse_minutes},
    models::{from_extra, BoxGame, BoxScore, FlowEvent, Game, GameStatus, GmOnly, ServerEvent},
    ui::{
        admin::{
            boxes::AdminBoxPanel, dev::AdminDevDiagnosticsPanel,
        },
        events::{use_live_events, CardFeed, Feed, ProofFeed},
    },
};

/// What texts and calls come from.
const SIM: &str = "The Box's SIM";

/// Whether the server is in `dev_mode`. False until it answers.
fn dev_mode() -> Signal<bool> {
    let dev_mode = Resource::new(|| (), |_| get_dev_mode());
    Signal::derive(move || matches!(dev_mode.get(), Some(Ok(true))))
}

/// The sections beside the list of games.
pub fn home_tabs() -> Vec<Tab<()>> {
    vec![
        Tab::new("boxes", "Boxes", |()| view! { <AdminBoxPanel /> }.into_any()),
        Tab::new("messages", "Messages", |()| view! { <QueuePanel from=SIM /> }.into_any()),
        Tab::new("dev", "Dev", |()| view! { <AdminDevDiagnosticsPanel /> }.into_any()).only_if(dev_mode()),
    ]
}

/// The form that makes a new game.
#[component]
pub fn NewGame() -> impl IntoView {
    let live = use_live_events();
    let create_game = ServerAction::<CreateGame>::new();
    let pending = create_game.pending();
    let immunity = RwSignal::new(String::new());
    Effect::new(move |_| {
        if let Some(Ok(game)) = create_game.value().get() {
            live.written(FlowEvent::GameCreated { game_id: game.id });
        }
    });

    view! {
        <section class="card space-y-5">
            <div>
                <h2 class="section-title">"Create new game"</h2>
                <p class="section-subtitle">
                    "Then set it up and make it active, so players can join."
                </p>
            </div>

            <ActionForm action=create_game attr:class="space-y-4">
                <CreateGameFields>
                    <label class="field-label">
                        "Tag immunity (minutes)"
                        <input
                            type="text"
                            inputmode="decimal"
                            pattern=r"\s*\d+([.:]\d+)?\s*"
                            title="Minutes, like 5 or 1:30."
                            placeholder="Off"
                            class="input font-mono"
                            on:input=move |ev| immunity.set(event_target_value(&ev))
                        />
                        <input type="hidden" name="tag_immunity_secs"
                            prop:value=move || parse_minutes(&immunity.get()).unwrap_or(0).to_string() />
                    </label>
                </CreateGameFields>

                <button type="submit" disabled=pending class="btn-primary">
                    {move || {
                        if pending.get() { "Creating…" } else { "Create game" }
                    }}
                </button>

                {move || match create_game.value().get() {
                    None => ().into_any(),
                    Some(Ok(game)) => {
                        view! {
                            <div class="alert-success">
                                {format!("Created {}.", game.game_name)}
                            </div>
                        }
                            .into_any()
                    }
                    Some(Err(e)) => error_note(&e),
                }}
            </ActionForm>
        </section>
    }
}

/// GPS Tag's part of the page for one game.
pub struct GpsTagGm {
    dev: Signal<bool>,
    rotate_claim: ServerAction<AdminRotateClaimCode>,
    give_box: ServerAction<AdminSetHunted>,
}

impl GpsTagGm {
    pub fn new(game: Signal<Option<i64>>) -> Self {
        let live = use_live_events();
        let rotate_claim = ServerAction::<AdminRotateClaimCode>::new();
        let give_box = ServerAction::<AdminSetHunted>::new();
        Effect::new(move |_| {
            if let Some(game_id) = game.get() {
                live.after_write(rotate_claim.value(), ServerEvent::ClaimCodeChanged { game_id });
                live.after_write(give_box.value(), ServerEvent::Handoff { game_id });
            }
        });
        Self { dev: dev_mode(), rotate_claim, give_box }
    }
}

impl GmScreens for GpsTagGm {
    fn play_tabs(&self) -> Vec<Tab<GmPage>> {
        vec![
            // The Box, spoofs, sectors, Radar and team intel.
            Tab::new("map", "Map", live_map),
            hands_tab(),
        ]
    }

    /// Test links and diagnostics, with `dev_mode` only.
    fn more_tabs(&self) -> Vec<Tab<GmPage>> {
        vec![Tab::new("dev", "Dev", |page: GmPage| view! { <DevTab page=page /> }.into_any()).only_if(self.dev)]
    }

    fn failures(&self) -> Option<AnyView> {
        Some(failure(self.rotate_claim.value()).into_any())
    }

    fn note(&self, game: &Game) -> Option<String> {
        let immunity = from_extra::<BoxGame>(&game.extra).tag_immunity_secs;
        (immunity > 0).then(|| format!("{} tag immunity", duration::short(immunity)))
    }

    fn codes(&self, game: i64, private: &Map<String, Value>, shown: Signal<bool>) -> Option<AnyView> {
        let rotate_claim = self.rotate_claim;
        let GmOnly { claim_code, .. } = GmOnly::of(private)?;
        let row = view! {
            <span class="meta-text">"NFC claim code"</span>
            <code class="gm-code text-amber-300">
                {move || if shown.get() { claim_code.clone() } else { "••••••••••".to_string() }}
            </code>
            <div class="flex flex-wrap gap-2">
                <Confirm label=Signal::derive(move || if rotate_claim.pending().get() { "Changing…" } else { "New code" }.to_string())
                    class="btn-ghost" title="Make a new claim code?".to_string()
                    text="The Box writes it to its NFC tag. Until it has, nobody can claim, and links already open stop working."
                    action="Make a new code" disabled=rotate_claim.pending()
                    on_confirm=move |()| { rotate_claim.dispatch(AdminRotateClaimCode { game_id: game }); } />
            </div>
        };
        Some(row.into_any())
    }

    fn above_scores(&self, game: LiveGame, waiting: RwSignal<usize>) -> Option<AnyView> {
        Some(view! { <AdminReviewPanel game=game waiting=waiting map=Callback::new(map_of_fix) /> }.into_any())
    }

    fn setup_links(&self) -> SetupLinks {
        SetupLinks {
            before_teams: &[("settings", "Settings"), ("packs", "Packs")],
            after_teams: &[("sectors", "Sectors")],
        }
    }

    fn before_teams(&self, page: GmPage) -> Option<AnyView> {
        let read = move || page.private.with(GmOnly::of).map(|private| private.settings);
        let first = untrack(read)?;
        let settings = Memo::new(move |_| read().unwrap_or_else(|| first.clone()));
        // A running or paused game can take Card Studio edits.
        let refreshable = Signal::derive(move || {
            page.game.with(|game| matches!(game.status, GameStatus::Running | GameStatus::Paused))
        });
        let panels = view! {
            <AdminGameSettingsPanel game_id=page.id setup=page.setup settings=settings />
            <ClientOnly>
                <AdminGamePacksPanel game_id=page.id setup=page.setup refreshable=refreshable />
            </ClientOnly>
        };
        Some(panels.into_any())
    }

    fn after_teams(&self, page: GmPage) -> Option<AnyView> {
        let finished = Signal::derive(move || page.game.with(|game| game.status == GameStatus::Completed));
        Some(view! { <SectorEditor game_id=page.id open=page.open locked=finished words=SECTORS /> }.into_any())
    }

    fn sheet(&self, team: SheetTeam) -> SheetParts {
        let (give_box, game_id, team_id) = (self.give_box, team.game.id, team.id);
        // An answer about the last team isn't about this one.
        Effect::new(move |_| give_box.value().set(None));
        let score = Signal::derive(move || team.score.with(|score| score.as_ref().map(BoxScore::of)));
        let hunted = move || score.get().is_some_and(|score| score.is_hunted);
        let marks = view! {
            <span class="badge-amber" hidden=move || !hunted() || team.status.get() == Some(GameStatus::Completed)>"Hunted"</span>
            {move || score.get().map(|score| score.active_curse_count).filter(|n| *n > 0)
                .map(|n| view! { <span class="badge-rose">{plural(n as usize, "curse", "curses")}</span> })}
        };
        let note = Signal::derive(move || score.get().map(|score| plural(score.hold_count as usize, "hold", "holds")));
        let can_give = Signal::derive(move || team.in_play() && !hunted());
        SheetParts {
            marks: Some(marks.into_any()),
            note: Some(note),
            actions: Some(view! { <SheetActions team=team can_give=can_give give_box=give_box /> }.into_any()),
            failure: Some(failure(give_box.value()).into_any()),
            forms: vec![("Message", (move || view! { <TeamForm game_id=game_id team_id=team_id from=SIM /> }).into())],
        }
    }
}

/// Hand The Box over, or go to the team's cards.
#[component]
fn SheetActions(team: SheetTeam, can_give: Signal<bool>, give_box: ServerAction<AdminSetHunted>) -> impl IntoView {
    let (game_id, team_id) = (team.game.id, team.id);
    let confirming = RwSignal::new(false);
    let navigate = use_navigate();
    let path = use_location().pathname;
    let open_hand = move |_| {
        team.close.run(());
        navigate(
            &hand_address(&path.get_untracked(), team_id),
            NavigateOptions { replace: true, scroll: false, ..Default::default() },
        );
    };

    view! {
        {move || can_give.get().then(|| view! {
            {move || if confirming.get() {
                view! {
                    <button type="button" class="btn-warning" disabled=give_box.pending()
                        on:click=move |_| {
                            confirming.set(false);
                            give_box.dispatch(AdminSetHunted { game_id, team_id });
                        }>"Yes, give them The Box"</button>
                    <button type="button" class="btn-ghost" on:click=move |_| confirming.set(false)>"Cancel"</button>
                }.into_any()
            } else {
                view! {
                    <button type="button" class="btn-secondary" disabled=give_box.pending()
                        on:click=move |_| confirming.set(true)>"Give them The Box"</button>
                }.into_any()
            }}
        })}
        <button type="button" class="btn-secondary" on:click=open_hand>"Hand & grant →"</button>
    }
}

/// The Map tab: The Box, active spoofs, and every team's Radar and card intel.
fn live_map(page: GmPage) -> AnyView {
    let game = page.id;
    let watch = vec![
        CardFeed::Packs(game).into(),
        CardFeed::GameIntel(game).into(),
        Feed::Boxes.into(),
        ProofFeed::ReviewQueue(game).into(),
    ];
    view! { <GmLiveMap game_id=game open=page.open watch=watch /> }.into_any()
}

/// What *Echo* and the cards that ask for a spot do with sectors.
const SECTORS: SectorWords = SectorWords {
    about: "Used by Echo to name which sector holds The Box, and by location-picking cards to bound chosen spots. \
            Where sectors overlap, the top one wins (newest unless reordered). Echo needs at least two.",
    overlap: "Where sectors overlap, Echo names the one on top.",
    none: "No sectors yet, so Echo can't be played.",
    one: Some("One sector so far. Echo needs at least two."),
};

/// Where a team was, on the game's map with the place its card asked for.
fn map_of_fix(ReviewFix { at, target, radius_m }: ReviewFix) -> AnyView {
    let area = Vec::from_iter(target.zip(radius_m).map(|(target, radius)| Sector {
        id: 0,
        name: "Target".into(),
        outline: circle_outline(target, radius),
        revision: 0,
        layer: 0,
    }));
    view! { <SectorMap sectors=Vec::new() answer=area spots=vec![at.into()] /> }.into_any()
}

#[component]
fn DevTab(page: GmPage) -> impl IntoView {
    let claim_href = move || page.private.with(GmOnly::of).map(|private| format!("/claim/{}", private.claim_code)).unwrap_or_default();
    view! {
        <div class="space-y-6">
            <section class="card space-y-3">
                <h2 class="section-title">"Test links"</h2>
                <p class="text-sm text-slate-400">
                    "Opens the page an NFC tap on The Box opens, as if this browser claimed it."
                </p>
                <A href=claim_href attr:class="btn-ghost w-fit">"Test claim link ↗"</A>
            </section>
            // Mounted when the tab opens, so its read happens after any sign-in
            // on this page.
            {move || page.open.get().then(|| view! { <AdminDevDiagnosticsPanel /> })}
        </div>
    }
}
