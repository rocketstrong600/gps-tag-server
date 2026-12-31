//! GPS Tag's part of the heads-up display above the card table: your side, who
//! holds The Box and whether it can be claimed, the map, and your cards that
//! are running, each opening its card.
//! A Hunter team's own claim lock is the notice above its table, with the card
//! that lifts it. The scores and the log are in the side drawers.
use card_studio::{
    card_table::{InstanceId, TableState},
    hand::{ActiveCards, LiveTable},
};
use flow::ui::{GameHud, HudParts, Playing};
use leptos::prelude::*;
use map::ui::PlayerMap;

use crate::{
    duration::format_duration,
    models::{BoxScore, BoxScores, GameStatus, Scoreboard, TeamScore},
    ui::events::{CardFeed, Feed},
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
pub fn BoxHud(
    play: Playing,
    locked: Signal<bool>,
    hunted: Signal<bool>,
    /// The team's table, whose running cards the HUD lists.
    table: Option<LiveTable<TableState>>,
    /// Opens a held card.
    reveal: RwSignal<Option<InstanceId>>,
    /// Opens the player map focused on an indicator ID.
    map_focus: RwSignal<Option<String>>,
) -> impl IntoView {
    let (game_id, now) = (play.game.id, play.live.now);
    let map = play.player.team_id.map(|team_id| {
        let watch = vec![CardFeed::Packs(game_id).into(), CardFeed::Intel { game_id, team_id }.into()];
        view! {
            <PlayerMap game_id=game_id role=Some(Feed::Holder(game_id).into()) watch=watch focus_indicator=map_focus />
        }
        .into_any()
    });
    let running =
        table.map(|table| view! { <ActiveCards table=table holder=hunted now=now reveal=reveal /> }.into_any());
    view! {
        <GameHud play=play loading="Checking the holder…" tools=map going=running
            parts=move |board: &Scoreboard, me: &TeamScore, now| parts(board, me, now, locked) />
    }
}

/// The team's side, and whether The Box can be claimed.
fn parts(board: &Scoreboard, me: &TeamScore, now: Signal<i64>, locked: Signal<bool>) -> HudParts {
    let hunted = BoxScore::of(me).is_hunted;
    let immunity_secs = BoxScores::of(board).immunity_remaining_secs;
    let paused = board.status == GameStatus::Paused;
    let holder = board
        .teams
        .iter()
        .find(|t| BoxScore::of(t).is_hunted)
        .map(|t| t.team_name.clone());
    let asked_at = board.server_now;
    let immunity = move || {
        let elapsed = if paused {
            0
        } else {
            (now.get() - asked_at).max(0)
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
    let side = if hunted { "badge-amber" } else { "badge-cyan" };
    let badge = view! { <span class=side>{if hunted { "Hunted" } else { "Hunter" }}</span> };
    let panel = view! {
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
    };
    HudParts { badge: Some(badge.into_any()), panel: Some(panel.into_any()) }
}
