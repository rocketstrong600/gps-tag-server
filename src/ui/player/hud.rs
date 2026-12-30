//! The running game's heads-up display, above the card table: your team, role,
//! time and cash; who holds The Box and whether it can be claimed; your cards
//! that are running, each opening its card; and effects on your team that
//! aren't on a card.
//! A Hunter team's own claim lock is the notice above its table, with the card
//! that lifts it. The scores and the history ledger are in the side drawers.
use card_studio::{
    card_table::{InstanceId, TableState},
    hand::{ActiveCards, LiveTable},
};
use leptos::prelude::*;

use crate::{
    api::auth::PlayerLogout,
    duration::format_duration,
    models::{BoxScore, BoxScores, Game, GameStatus, Player, Scoreboard, TimedEffectView},
    ui::{
        game_log::{effect_timer, EffectRules},
        live_game::LiveGame,
    },
};

/// Whether The Box can be claimed off its holder right now.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ClaimState {
    /// Nothing counts down, so any immunity left waits for the resume.
    Paused(i64),
    Immune(i64),
    Open,
}

#[component]
pub fn GameHud(
    locked: Signal<bool>,
    hunted: Signal<bool>,
    game: Game,
    player: Player,
    live: LiveGame,
    logout: ServerAction<PlayerLogout>,
    /// The team's table, whose running cards the HUD lists.
    table: Option<LiveTable<TableState>>,
    /// Opens a held card.
    reveal: RwSignal<Option<InstanceId>>,
    /// Opens the player map focused on an indicator ID.
    map_focus: RwSignal<Option<String>>,
) -> impl IntoView {
    let team_id = player.team_id;
    let game_id = game.id;
    let summary = move || {
        live.scores.get().map(|result| match result {
            Ok(scores) => {
                view! { <TeamSummary locked=locked scores=scores team_id=team_id now=live.now /> }
                    .into_any()
            }
            Err(_) => {
                view! { <p class="alert-warning">"Could not load the scores."</p> }.into_any()
            }
        })
    };
    let effects = move || {
        live.log.get().and_then(Result::ok).map(|log| {
            let server_now = log.server_now;
            log.active_effects
                .into_iter()
                .filter(|e| !e.on_card && team_id.is_some() && e.target_team_id == team_id)
                .map(|effect| view! { <EffectChip effect=effect now=live.now server_now=server_now /> })
                .collect_view()
        })
    };
    view! {
        <header class="game-hud">
            <Transition fallback=|| view! { <p class="loading-text">"Checking the holder…"</p> }>
                {summary}
            </Transition>
            <AccountMenu game=game player=player logout=logout />
            {team_id.map(|team_id| view! { <crate::ui::map::PlayerMap game_id=game_id team_id=team_id focus_indicator=map_focus /> })}
            <div class="hud-effects">
                {table.map(|table| view! { <ActiveCards table=table holder=hunted now=live.now reveal=reveal /> })}
                <Transition fallback=|| ()>{effects}</Transition>
            </div>
        </header>
    }
}

#[component]
fn TeamSummary(
    locked: Signal<bool>,
    scores: Scoreboard,
    team_id: Option<i64>,
    now: RwSignal<i64>,
) -> impl IntoView {
    let Some(me) = scores
        .teams
        .iter()
        .find(|t| Some(t.team_id) == team_id)
        .cloned()
    else {
        return view! {
            <p class="hud-row alert-info">"Ask the Gamemaster to assign you to a team."</p>
        }
        .into_any();
    };
    let hunted = BoxScore::of(&me).is_hunted;
    let immunity_secs = BoxScores::of(&scores).immunity_remaining_secs;
    let paused = scores.status == GameStatus::Paused;
    let holder = scores
        .teams
        .iter()
        .find(|t| BoxScore::of(t).is_hunted)
        .map(|t| t.team_name.clone());
    let now = move || now.get().max(scores.server_now);
    let immunity = move || {
        let elapsed = if paused {
            0
        } else {
            (now() - scores.server_now).max(0)
        };
        (immunity_secs - elapsed).max(0)
    };
    let state = move || match immunity() {
        secs if paused => ClaimState::Paused(secs),
        0 => ClaimState::Open,
        secs => ClaimState::Immune(secs),
    };
    let (title, title_sr) = match (hunted, holder) {
        (true, _) => ("You hold".to_string(), " The Box"),
        (false, Some(name)) => (format!("{name} holds"), " The Box"),
        (false, None) => ("Find The Box".to_string(), ""),
    };
    let how = if paused {
        "Time, claims and plays resume with the game."
    } else if hunted {
        "When you're tagged, stay still until the claim goes through. Then hand over The Box and put the pin back in."
    } else {
        "Pull the ribbon, tap the NFC tag and press Confirm claim. Once it goes through, take The Box and put the pin back in."
    };
    let score = me.clone();
    view! {
        <div class="hud-row">
            <span class=if hunted { "badge-amber" } else { "badge-cyan" }>
                {if hunted { "Hunted" } else { "Hunter" }}
            </span>
            <strong class="hud-team">{me.team_name}</strong>
            <span class="hud-stat">
                <svg aria-hidden="true" width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
                    <circle cx="12" cy="12" r="9" /><path d="M12 6v6l4 2" />
                </svg>
                <span class="sr-only">"Your time"</span>
                {move || format_duration(score.total(now()))}
            </span>
            {me.cash.map(|cash| view! {
                <span class="hud-stat hud-cash"><span class="sr-only">"Team cash"</span>{format!("${cash}")}</span>
            })}
        </div>
        <details class="hud-box">
            <summary>
                <svg aria-hidden="true" class="shrink-0" width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linejoin="round">
                    <path d="M12 2 2.5 7v10L12 22l9.5-5V7L12 2Zm0 10L2.5 7m9.5 5 9.5-5M12 12v10M7.25 4.5l9.5 5" />
                </svg>
                <span class="hud-holder">{title}{(!title_sr.is_empty()).then(|| view! { <span class="sr-only">{title_sr}</span> })}</span>
                <span class=move || match state() {
                    ClaimState::Open if !hunted && locked.get() => "hud-claim",
                    ClaimState::Open => "hud-claim open",
                    ClaimState::Paused(_) | ClaimState::Immune(_) => "hud-claim",
                }>
                    {move || match (state(), hunted) {
                        (ClaimState::Paused(0), _) => "Paused".to_string(),
                        (ClaimState::Paused(secs), _) => format!("Paused · {}", format_duration(secs)),
                        (ClaimState::Immune(secs), _) => format!("Immune {}", format_duration(secs)),
                        (ClaimState::Open, true) => "Can be claimed".to_string(),
                        (ClaimState::Open, false) if locked.get() => "Claim locked".to_string(),
                        (ClaimState::Open, false) => "Open to claims".to_string(),
                    }}
                </span>
            </summary>
            <p>{move || match state() {
                ClaimState::Immune(_) if !hunted => "Nobody can claim The Box until the immunity runs out.",
                ClaimState::Open if !hunted && locked.get() => "Clear the claim lock below before you claim The Box.",
                _ => how,
            }}</p>
        </details>
    }
    .into_any()
}

/// An effect on the team that no card shows, such as one the Gamemaster set.
#[component]
fn EffectChip(effect: TimedEffectView, now: RwSignal<i64>, server_now: i64) -> impl IntoView {
    let TimedEffectView {
        label,
        instructions,
        consequence,
        duration_secs,
        remaining_secs,
        started_at,
        ..
    } = effect;
    let timer = move || match duration_secs {
        0 => "Until cleared".to_string(),
        _ => effect_timer(remaining_secs, started_at, now.get().max(server_now)),
    };
    view! {
        <details class="hud-effect">
            <summary>
                <span>{format!("ϟ {label}")}</span>
                <span class="timer">{timer}</span>
            </summary>
            <EffectRules instructions=instructions consequence=consequence />
        </details>
    }
}

/// The game and player names and logging out, out of the way of play.
#[component]
fn AccountMenu(
    game: Game,
    player: Player,
    logout: ServerAction<PlayerLogout>,
) -> impl IntoView {
    view! {
        <div class="hud-menu">
            <button type="button" aria-label="Account" popovertarget="account-panel">
                <svg aria-hidden="true" width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8">
                    <circle cx="12" cy="8" r="4" /><path d="M4 21c1.5-4 4.5-6 8-6s6.5 2 8 6" />
                </svg>
            </button>
            <div id="account-panel" popover="auto" class="hud-menu-panel">
                <p class="font-semibold text-slate-100">{player.player_name}</p>
                <p class="meta-text">{game.game_name}</p>
                <ActionForm action=logout>
                    <button type="submit" disabled=logout.pending() class="btn-danger-ghost w-full">"Log out"</button>
                </ActionForm>
            </div>
        </div>
    }
}
