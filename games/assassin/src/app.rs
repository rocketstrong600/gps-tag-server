//! Assassin's pages: Flow's, with who a team is after, its cards, and what only
//! the Gamemaster may know.
use std::sync::Arc;

use card_studio::{
    card_game::CardGameData,
    gm::{hands_tab, AdminGamePacksPanel, AdminGameSettingsPanel, AdminPacksPage},
    hand::{player_table, HandScreen, PlayerHand, Rival, TeamIntel},
    model::GameSettings,
    role::Role,
};
use flow::{
    events::{FlowEvent, LiveEvent},
    live::{provide_live_events, use_live_events, FlowFeed},
    model::{from_extra, GameStatus, Scoreboard, TeamPhotoStatus, TeamScore},
    ui::{
        provide_screens, AdminGamePage, AdminHome, ConnectionWarning, CreateGameFields, GameHud, GameLogUI, GmPage,
        GmScreens, HomePage, HudParts, LiveGame, Playing, ScoreboardUI, Screens, SpectatorPage, Tab, TeamBubble, Words,
    },
};
use leptos::prelude::*;
use leptos_meta::{provide_meta_context, HashedStylesheet, MetaTags, Title};
use leptos_router::{
    components::{Route, Router, Routes},
    path, SsrMode,
};
use proof::{
    events::ProofFeed,
    model::{ReviewItem, Subject},
    review::{ReviewQueue, Reviewed},
    sheet::{Answer, ProofRequest, ProofSheet, Sending, TeamCamera},
    spec::CaptureMode,
};
use ui_kit::{error_note, ClientOnly, Side, SideDrawer};

use crate::api::{get_hunt, get_hunts, get_review_queue, hunts, stale, CreateGame, Hunt, HuntEvent, ToReview, CATCH, PHOTO};

pub fn shell(options: LeptosOptions) -> impl IntoView {
    view! {
        <!DOCTYPE html>
        <html lang="en">
            <head>
                <meta charset="utf-8" />
                <meta name="viewport" content="width=device-width, initial-scale=1" />
                <meta name="theme-color" content="#020617" />
                <link rel="icon" href="data:," />
                <AutoReload options=options.clone() />
                <HashedStylesheet id="leptos" options=options.clone() />
                <CardGameData />
                <HydrationScripts options />
                <MetaTags />
            </head>
            <body class="bg-slate-950 text-cyan-200">
                <App />
            </body>
        </html>
    }
}

#[component]
pub fn App() -> impl IntoView {
    provide_meta_context();
    provide_live_events(stale);
    provide_screens(AssassinScreens);
    view! {
        <Title text="Assassin" />
        <Router>
            <main>
                <ConnectionWarning />
                <Routes fallback=|| "Page not found">
                    <Route path=path!("/") view=HomePage ssr=SsrMode::Async />
                    <Route path=path!("/spectate") view=SpectatorPage ssr=SsrMode::Async />
                    <Route path=path!("/spectate/:code") view=SpectatorPage ssr=SsrMode::Async />
                    <Route path=path!("/admin") view=AdminHome ssr=SsrMode::Async />
                    <Route path=path!("/admin/packs") view=AdminPacksPage ssr=SsrMode::Async />
                    <Route path=path!("/admin/game/:id") view=AdminGamePage ssr=SsrMode::Async />
                </Routes>
            </main>
        </Router>
    }
}

struct AssassinScreens;

impl Screens for AssassinScreens {
    fn words(&self) -> Words {
        Words { game: "Assassin", scores: "Catches", score: "catches" }
    }

    fn playing(&self, play: Playing) -> AnyView {
        view! { <Table play=play /> }.into_any()
    }

    /// So everyone knows who they're looking for.
    fn team_camera(&self, photo: RwSignal<Option<TeamPhotoStatus>>) -> Option<AnyView> {
        Some(view! { <TeamCamera request=photo /> }.into_any())
    }

    fn gm_links(&self) -> &'static [(&'static str, &'static str)] {
        &[("/admin/packs", "Card Studio")]
    }

    fn new_game(&self) -> AnyView {
        view! { <NewGame /> }.into_any()
    }

    fn gamemaster(&self, _game: Signal<Option<i64>>) -> Arc<dyn GmScreens> {
        Arc::new(AssassinGm)
    }
}

/// The hand draws everything these cards need by itself.
struct PlainHand;

impl HandScreen for PlainHand {}

/// A player's page while the game runs: who to catch, the team's cards, and the
/// scores and log in drawers.
#[component]
fn Table(play: Playing) -> impl IntoView {
    let (game, live, my_team) = (play.game.id, play.live, play.player.team_id);
    let paused = play.game.status == GameStatus::Paused;
    let events = use_live_events();
    let hunt = Resource::new(move || events.version(hunts(game)), |_| get_hunt());
    let photo = RwSignal::new(None::<ProofRequest>);
    let revealed = RwSignal::new(None);

    let team = move |mine: bool| {
        let scores = live.scores.get().and_then(Result::ok).map(|board| board.teams).unwrap_or_default();
        scores.into_iter().filter(move |team| (Some(team.team_id) == my_team) == mine)
    };
    let balance = Signal::derive(move || team(true).next().and_then(|team| team.cash));
    let rivals = Memo::new(move |_| {
        let rival = |team: TeamScore| Rival { id: team.team_id, name: team.team_name, role: Role::of_team(false) };
        team(false).map(rival).collect::<Vec<_>>()
    });
    let hand = my_team.map(|team| {
        view! {
            <PlayerHand game_id=game team_id=team table=player_table(game, team) paused=paused balance=balance
                holder=Signal::stored(false) rivals=rivals now=live.now reveal=RwSignal::new(None)
                choose=RwSignal::new(false) revealed=revealed map_focus=RwSignal::new(None) screen=Arc::new(PlainHand) />
        }
    });
    let intel = move || my_team.map(|team| view! { <TeamIntel game_id=game team_id=team now=live.now revealed=revealed /> });

    let parts = move |_: &Scoreboard, _: &TeamScore, _| HudParts {
        badge: None,
        panel: Some(view! { <Target hunt=hunt photo=photo paused=paused /> }.into_any()),
    };
    let only_photos = Callback::new(|_: Answer| -> Sending {
        Box::pin(async { Err(ServerFnError::new("Send a photo of them")) })
    });
    view! {
        <div class="game-screen">
            <GameHud play=play parts=parts />
            {hand}
            <ProofSheet request=photo due=Signal::stored(None) on_answer=only_photos
                on_recorded=Callback::new(move |_| events.written(HuntEvent::HuntChanged { game_id: game })) />
            <SideDrawer side=Side::Left label="Scoreboard">
                <ScoreboardUI game=live my_team_id=my_team />
            </SideDrawer>
            <SideDrawer side=Side::Right label="Log">
                {intel}
                <GameLogUI game=live active_effects=false />
            </SideDrawer>
        </div>
    }
}

/// Who the team is after, and the button to say they've been caught.
#[component]
fn Target(
    hunt: Resource<Result<Hunt, ServerFnError>>,
    /// Opens the camera.
    photo: RwSignal<Option<ProofRequest>>,
    paused: bool,
) -> impl IntoView {
    move || {
        hunt.get().map(|hunt| match hunt {
            Ok(Hunt { id, target_id, target, waiting, refused }) => {
                let title = format!("Catch {target}");
                let note = match refused {
                    _ if waiting => "The Gamemaster is checking your photo.".into(),
                    Some(reason) => format!("Not that one: {reason}"),
                    None => "Get a photo of them. Don't tell anyone.".to_string(),
                };
                let request = ProofRequest {
                    subject: Subject { asked_by: CATCH.into(), id, step: PHOTO.into() },
                    capture: CaptureMode::Photo,
                    require_gps: false,
                    label_prompt: None,
                    title: title.clone(),
                    step: None,
                    brief: Some("The Gamemaster checks that it's them.".into()),
                };
                view! {
                    <section class="panel-row" aria-label="Your target">
                        <TeamBubble team_id=target_id />
                        <div class="min-w-0 flex-1">
                            <h2 class="font-semibold text-slate-100">{title}</h2>
                            <p class="meta-text">{note}</p>
                        </div>
                        <button type="button" class="btn-primary w-auto shrink-0" disabled=paused || waiting
                            on:click=move |_| photo.set(Some(request.clone()))>"Photo"</button>
                    </section>
                }
                .into_any()
            }
            Err(e) => error_note(&e),
        })
    }
}

#[component]
fn NewGame() -> impl IntoView {
    let live = use_live_events();
    let create = ServerAction::<CreateGame>::new();
    Effect::new(move |_| {
        if let Some(Ok(game)) = create.value().get() {
            live.written(FlowEvent::GameCreated { game_id: game.id });
        }
    });
    view! {
        <section class="card space-y-5">
            <h2 class="section-title">"Create new game"</h2>
            <ActionForm action=create attr:class="space-y-4">
                <CreateGameFields />
                <button type="submit" class="btn-primary" disabled=create.pending()>"Create game"</button>
                {move || create.value().get().and_then(Result::err).map(|e| error_note(&e))}
            </ActionForm>
        </section>
    }
}

/// Assassin's part of the Gamemaster's page for one game.
struct AssassinGm;

impl GmScreens for AssassinGm {
    fn play_tabs(&self) -> Vec<Tab<GmPage>> {
        vec![Tab::new("targets", "Targets", |page: GmPage| view! { <Targets game=page.id /> }.into_any()), hands_tab()]
    }

    fn above_scores(&self, game: LiveGame, waiting: RwSignal<usize>) -> Option<AnyView> {
        let live = use_live_events();
        let queue = LocalResource::new(move || {
            live.version(ProofFeed::ReviewQueue(game.id));
            get_review_queue(game.id)
        });
        Some(view! { <ReviewQueue game=game queue=queue waiting=Some(waiting) /> }.into_any())
    }

    fn before_teams(&self, page: GmPage) -> Option<AnyView> {
        let read = move || page.private.with(from_extra::<Option<GameSettings>>);
        let first = untrack(read)?;
        let settings = Memo::new(move |_| read().unwrap_or_else(|| first.clone()));
        let panels = view! {
            <AdminGameSettingsPanel game_id=page.id setup=page.setup settings=settings />
            <ClientOnly>
                <AdminGamePacksPanel game_id=page.id setup=page.setup refreshable=Signal::stored(!page.setup) />
            </ClientOnly>
        };
        Some(panels.into_any())
    }
}

/// Who every team is after.
#[component]
fn Targets(game: i64) -> impl IntoView {
    let live = use_live_events();
    let all = LocalResource::new(move || {
        live.version(hunts(game));
        // A team added now is given a target.
        live.version(FlowFeed::Roster(game));
        get_hunts(game)
    });
    let row = |(team, target)| view! { <li class="panel-row">{format!("{team} is after {target}")}</li> };
    view! {
        <section class="card space-y-4">
            <h2 class="section-title">"Targets"</h2>
            {move || all.get().map(|all| match all {
                Ok(all) => view! { <ul class="space-y-2">{all.into_iter().map(row).collect_view()}</ul> }.into_any(),
                Err(e) => error_note(&e),
            })}
        </section>
    }
}

/// A catch shows its photo, and a card what the card asked for.
impl Reviewed for ToReview {
    fn attempt(&self) -> &ReviewItem {
        match self {
            Self::Catch(item) => item,
            Self::Card(card) => card.attempt(),
        }
    }

    fn title(&self) -> String {
        match self {
            Self::Catch(_) => "Catch".into(),
            Self::Card(card) => card.title(),
        }
    }

    fn step(&self) -> Option<String> {
        match self {
            Self::Catch(_) => None,
            Self::Card(card) => card.step(),
        }
    }

    fn asked(&self) -> Option<AnyView> {
        match self {
            Self::Catch(_) => None,
            Self::Card(card) => card.asked(),
        }
    }

    fn within(game: i64, list: ChildrenFn) -> AnyView {
        card_studio::model::CardReview::within(game, list)
    }

    fn changes(&self, game_id: i64) -> Vec<LiveEvent> {
        match self {
            Self::Catch(_) => vec![HuntEvent::HuntChanged { game_id }.into()],
            Self::Card(card) => card.changes(game_id),
        }
    }
}
