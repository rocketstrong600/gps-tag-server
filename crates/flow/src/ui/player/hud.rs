//! A running game's heads-up display: your team, score and cash, what the game
//! puts beside them, and the timers on your team.
use leptos::prelude::*;

use super::Playing;
use crate::{
    api::auth::PlayerLogout,
    model::{Game, Player, Scoreboard, TeamScore, TimerView},
    ui::{
        effect_timer,
        screens::{screens, words},
        EffectRules,
    },
};

/// What the game puts with the team's score.
#[derive(Default)]
pub struct HudParts {
    /// Before the team's name, such as which side it's on.
    pub badge: Option<AnyView>,
    /// Under it: what matters to the team right now.
    pub panel: Option<AnyView>,
}

#[component]
pub fn GameHud<F>(
    play: Playing,
    /// Asked whenever the scores change, with the team's own line and a clock.
    parts: F,
    /// Said while the scores load.
    #[prop(default = "Loading…")]
    loading: &'static str,
    /// Buttons beside the account's.
    #[prop(optional_no_strip)]
    tools: Option<AnyView>,
    /// What the team has going, before the timers on it.
    #[prop(optional_no_strip)]
    going: Option<AnyView>,
) -> impl IntoView
where
    F: Fn(&Scoreboard, &TeamScore, Signal<i64>) -> HudParts + Send + Sync + 'static,
{
    let Playing { game, player, live, logout } = play;
    let team_id = player.team_id;
    let summary = move || {
        live.scores.get().map(|result| match result {
            Ok(board) => {
                let Some(me) = board.teams.iter().find(|t| Some(t.team_id) == team_id) else {
                    return view! {
                        <p class="hud-row alert-info">"Ask the Gamemaster to assign you to a team."</p>
                    }
                    .into_any();
                };
                let snapshot_now = board.server_now;
                let now = Signal::derive(move || live.now.get().max(snapshot_now));
                let HudParts { badge, panel } = parts(&board, me, now);
                view! {
                    <div class="hud-row">
                        {badge}
                        <TeamLine team=me.clone() now=now />
                    </div>
                    {panel}
                }
                .into_any()
            }
            Err(_) => view! { <p class="alert-warning">"Could not load the scores."</p> }.into_any(),
        })
    };
    let effects = move || {
        live.log.get().and_then(Result::ok).map(|log| {
            let server_now = log.server_now;
            log.active_effects
                .into_iter()
                .filter(|e| !e.elsewhere && team_id.is_some() && e.target_team_id == team_id)
                .map(|effect| view! { <EffectChip effect=effect now=live.now server_now=server_now /> })
                .collect_view()
        })
    };
    view! {
        <header class="game-hud">
            <Transition fallback=move || view! { <p class="loading-text">{loading}</p> }>{summary}</Transition>
            <AccountMenu game=game player=player logout=logout />
            {tools}
            <div class="hud-effects">
                {going}
                <Transition fallback=|| ()>{effects}</Transition>
            </div>
        </header>
    }
}

/// The team's name, score and cash.
#[component]
fn TeamLine(team: TeamScore, now: Signal<i64>) -> impl IntoView {
    let screens = screens();
    let (name, cash, icon) = (team.team_name.clone(), team.cash, screens.score_icon());
    view! {
        <strong class="hud-team">{name}</strong>
        <span class="hud-stat">
            {icon}
            <span class="sr-only">{format!("Your {}", words().score)}</span>
            {move || screens.score(team.total(now.get()))}
        </span>
        {cash.map(|cash| view! {
            <span class="hud-stat hud-cash"><span class="sr-only">"Team cash"</span>{format!("${cash}")}</span>
        })}
    }
}

/// A timer on the team that nothing else on the page shows, such as one the
/// Gamemaster set.
#[component]
fn EffectChip(effect: TimerView, now: RwSignal<i64>, server_now: i64) -> impl IntoView {
    let TimerView {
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
pub fn AccountMenu(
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
