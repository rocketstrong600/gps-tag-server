use leptos::prelude::*;
use leptos_router::{
    components::A,
    hooks::use_params_map,
};

use crate::{
    api::{
        auth::PlayerLogin,
        ledger::{get_claim_page_state, ClaimBoxWithCode},
    },
    duration::format_duration,
    models::ClaimPageState,
    ui::{
        alert, error_note, failure,
        events::{use_live_events, Feed},
        hand::hand_link,
        live_game::server_clock,
        player::auth::LoginUI,
        GameStatusBadge,
    },
};

/// Mobile NFC landing page (`/claim/:code`).
/// Uses an explicit confirm button so browser/OS URL prefetching can never accidentally claim The Box.
#[component]
pub fn ClaimPage() -> impl IntoView {
    let params = use_params_map();
    let code = move || params.read().get("code").unwrap_or_default();

    let claim = ServerAction::<ClaimBoxWithCode>::new();
    let login = ServerAction::<PlayerLogin>::new();
    let live = use_live_events();
    let recheck_tick = RwSignal::new(0u64);
    live.watch_auth(login.value(), |success| *success);

    Effect::new(move |_| {
        if let Some(Err(_)) = claim.value().get() {
            recheck_tick.update(|tick| *tick += 1);
        }
    });

    // Only a sign-in that worked reloads the page's state: a wrong PIN leaves
    // the form as it was typed.
    let signed_in = Memo::new(move |_| login.value().with(|v| matches!(v, Some(Ok(true)))));
    let state = Resource::new(
        move || (code(), live.version(Feed::Claim), recheck_tick.get(), signed_in.get()),
        |(c, ..)| get_claim_page_state(c),
    );
    // The claim uses up the link, so from here the page stops asking about it.
    let claimed = Memo::new(move |_| claim.value().with(|v| matches!(v, Some(Ok(_)))));

    view! {
        <div class="page-narrow pt-8">
            <Transition fallback=|| view! { <p class="loading-text">"Checking box NFC tag…"</p> }>
                {move || {
                    if claimed.get() {
                        return Some(view! {
                            <section class="card-hunted space-y-4" role="status">
                                <h1 class="page-title">"The Box is yours"</h1>
                                <p class="section-subtitle">
                                    "Take it from the other team and put the pin back in. Your time is running."
                                </p>
                                <A href="/" attr:class="btn-primary text-center">"Open your game"</A>
                            </section>
                        }.into_any());
                    }
                    state.get().map(|res| match res {
                        Ok(ClaimPageState::ReadyToClaim {
                            game_name,
                            team_name,
                            code,
                        }) => view! {
                            <section class="card space-y-5">
                                <div class="space-y-1">
                                    <p class="eyebrow text-cyan-400">{game_name}</p>
                                    <h1 class="page-title">"Claim The Box"</h1>
                                    <p class="section-subtitle">
                                        "You're claiming for "
                                        <span class="font-semibold text-slate-100">{team_name}</span>
                                        ". Keep The Box still until it goes through."
                                    </p>
                                </div>

                                {failure(claim.value())}

                                <ActionForm action=claim attr:class="space-y-3">
                                    <input type="hidden" name="code" value=code />
                                    <button
                                        type="submit"
                                        disabled=claim.pending()
                                        class="btn-primary py-3 text-base"
                                    >
                                        {move || {
                                            if claim.pending().get() {
                                                "Claiming…"
                                            } else {
                                                "Confirm claim"
                                            }
                                        }}
                                    </button>
                                </ActionForm>

                                <div class="card-footer justify-end">
                                    <A href="/" attr:class="btn-ghost">"Back to game"</A>
                                </div>
                            </section>
                        }
                        .into_any(),
                        Ok(ClaimPageState::NeedLogin { game_name }) => view! {
                            <section class="card space-y-4">
                                <div class="space-y-1">
                                    <p class="eyebrow">{game_name}</p>
                                    <h1 class="page-title">"Sign in to claim The Box"</h1>
                                </div>
                                <LoginUI login=login />
                            </section>
                        }
                        .into_any(),
                        Ok(ClaimPageState::NeedPhoneConfirm) => view! {
                            <section class="card space-y-4">
                                <h1 class="section-title">"Confirm your phone first"</h1>
                                <p class="section-subtitle">
                                    "Enter the code we texted you, then tap the tag on The Box again."
                                </p>
                                <A href="/" attr:class="btn-primary text-center">"Go to verification"</A>
                            </section>
                        }
                        .into_any(),
                        Ok(ClaimPageState::NotOnTeam) => view! {
                            <section class="card space-y-4">
                                <h1 class="section-title">"Not on a team"</h1>
                                <p class="section-subtitle">
                                    "You need a team before you can claim The Box. Ask the Gamemaster to put you on one."
                                </p>
                                <A href="/" attr:class="btn-secondary text-center">"Back to game"</A>
                            </section>
                        }
                        .into_any(),
                        Ok(ClaimPageState::AlreadyHunted { team_name }) => view! {
                            <section class="card-hunted space-y-4">
                                <h1 class="section-title">"Your team already holds The Box"</h1>
                                <p class="section-subtitle">
                                    <span class="font-semibold text-amber-300">{team_name}</span>
                                    " is currently Hunted. Any curses on your team are on your game screen."
                                </p>
                                <A href="/" attr:class="btn-secondary text-center">"Back to game"</A>
                            </section>
                        }
                        .into_any(),
                        Ok(ClaimPageState::ChallengeLocked { card, reason }) => view! {
                            <section class="card space-y-4">
                                <h1 class="section-title">{match &reason {
                                    Some(name) => format!("Complete {name} first"),
                                    None => "Challenge required".to_string(),
                                }}</h1>
                                <p class="section-subtitle">{match &reason {
                                    Some(name) => format!("Your team must complete {name} before claiming The Box."),
                                    None if card.is_none() => {
                                        "Choose a mandatory challenge in your hand and finish it before claiming The Box.".to_string()
                                    }
                                    None => "Finish your team's mandatory challenge before claiming The Box.".to_string(),
                                }}</p>
                                <A href=hand_link(card) attr:class="btn-secondary text-center">
                                    {match &reason {
                                        Some(name) => format!("Show {name}"),
                                        None if card.is_none() => "Choose a challenge".to_string(),
                                        None => "Show the challenge".to_string(),
                                    }}
                                </A>
                            </section>
                        }.into_any(),
                        Ok(ClaimPageState::ImmunityActive { remaining_secs, server_now }) => view! {
                            <ImmunityCountdownCard
                                initial_secs=remaining_secs server_now=server_now
                                on_expired=Callback::new(move |()| recheck_tick.update(|n| *n += 1))
                            />
                        }
                        .into_any(),
                        Ok(ClaimPageState::GameNotRunning { game_name, status }) => view! {
                            <section class="card space-y-4">
                                <div class="flex items-center gap-2">
                                    <h1 class="section-title">{game_name}</h1>
                                    <GameStatusBadge status=status />
                                </div>
                                <p class="section-subtitle">
                                    "The Box can only be claimed while the game is live."
                                </p>
                                <A href="/" attr:class="btn-secondary text-center">"Back to game"</A>
                            </section>
                        }
                        .into_any(),
                        Ok(ClaimPageState::InvalidOrExpired) => view! {
                            <section class="card space-y-4">
                                {alert("This link has expired or been used. Tap the tag on The Box again for a new one.")}
                                <A href="/" attr:class="btn-secondary text-center">"Back to game"</A>
                            </section>
                        }
                        .into_any(),
                        Err(e) => error_note(&e),
                    })
                }}
            </Transition>
        </div>
    }
}

/// Counts the holder's immunity down, then checks again whether The Box can
/// be claimed. It never sends the claim by itself.
#[component]
fn ImmunityCountdownCard(
    initial_secs: i64,
    server_now: i64,
    on_expired: Callback<()>,
) -> impl IntoView {
    let clock = server_clock();
    clock.sync(server_now);
    let remaining =
        Memo::new(move |_| (initial_secs - (clock.seconds.get() - server_now).max(0)).max(0));
    Effect::new(move |_| {
        if remaining.get() == 0 {
            on_expired.run(());
        }
    });

    view! {
        <section class="card space-y-4">
            <h1 class="section-title">"The holder is immune"</h1>
            <p class="timer text-amber-300" role="timer">{move || format_duration(remaining.get())}</p>
            <p class="section-subtitle">"You can claim The Box when this runs out. Keep this page open."</p>
            <A href="/" attr:class="btn-secondary text-center">"Back to game"</A>
        </section>
    }
}
