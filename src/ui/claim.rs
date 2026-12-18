use leptos::prelude::*;
use leptos_router::{
    components::A,
    hooks::{use_navigate, use_params_map},
};

use crate::{
    api::ledger::{get_claim_page_state, ClaimBoxWithCode},
    models::ClaimPageState,
    ui::{
        events::{use_live_events, Feed},
        hand::hand_link,
        live_game::server_clock,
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
    let live = use_live_events();
    let navigate = use_navigate();
    let recheck_tick = RwSignal::new(0u64);

    Effect::new(move |_| match claim.value().get() {
        Some(Ok(_)) => navigate("/", Default::default()),
        Some(Err(_)) => recheck_tick.update(|tick| *tick += 1),
        None => {}
    });

    let state = Resource::new(
        move || (code(), live.version(Feed::Claim), recheck_tick.get()),
        |(c, ..)| get_claim_page_state(c),
    );

    view! {
        <div class="page-narrow pt-8">
            <Transition fallback=|| view! { <p class="loading-text">"Checking box NFC tag..."</p> }>
                {move || {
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
                                        "Tap below to transfer The Box to "
                                        <span class="font-semibold text-slate-100">{team_name}</span>
                                        " and start your hold timer."
                                    </p>
                                </div>

                                {move || match claim.value().get() {
                                    Some(Err(e)) => view! {
                                        <div class="alert-error">{format!("{e}")}</div>
                                    }
                                    .into_any(),
                                    _ => ().into_any(),
                                }}

                                <p class="section-subtitle">"Keep The Box still. Once confirmed, take it from the previous team and put the pin back in."</p>
                                <ActionForm action=claim attr:class="space-y-3">
                                    <input type="hidden" name="code" value=code />
                                    <button
                                        type="submit"
                                        disabled=claim.pending()
                                        class="btn-primary py-3 text-base"
                                    >
                                        {move || {
                                            if claim.pending().get() {
                                                "Claiming..."
                                            } else {
                                                "Confirm Claim"
                                            }
                                        }}
                                    </button>
                                </ActionForm>

                                <div class="card-footer justify-end">
                                    <A href="/" attr:class="btn-ghost">"Back to Game"</A>
                                </div>
                            </section>
                        }
                        .into_any(),
                        Ok(ClaimPageState::NeedLogin { game_name }) => view! {
                            <section class="card space-y-4">
                                <p class="eyebrow">{game_name}</p>
                                <h1 class="section-title">"Sign in to claim The Box"</h1>
                                <p class="section-subtitle">
                                    "You need to be logged in to your player account before claiming The Box. Sign in first, then tap the NFC tag again."
                                </p>
                                <A href="/" attr:class="btn-primary text-center">"Go to Player Login"</A>
                            </section>
                        }
                        .into_any(),
                        Ok(ClaimPageState::NeedPhoneConfirm) => view! {
                            <section class="card space-y-4">
                                <h1 class="section-title">"Confirm your phone first"</h1>
                                <p class="section-subtitle">
                                    "Verify your confirmation code on the home screen before claiming The Box."
                                </p>
                                <A href="/" attr:class="btn-primary text-center">"Go to Verification"</A>
                            </section>
                        }
                        .into_any(),
                        Ok(ClaimPageState::NotOnTeam) => view! {
                            <section class="card space-y-4">
                                <h1 class="section-title">"Not on a team"</h1>
                                <p class="section-subtitle">
                                    "Join or be assigned to a team before claiming The Box."
                                </p>
                                <A href="/" attr:class="btn-secondary text-center">"Back to Game"</A>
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
                                <A href="/" attr:class="btn-secondary text-center">"Back to Game"</A>
                            </section>
                        }
                        .into_any(),
                        Ok(ClaimPageState::ChallengeLocked { card }) => view! {
                            <section class="card space-y-4">
                                <h1 class="section-title">"Challenge required"</h1>
                                <p class="section-subtitle">{if card.is_none() {
                                    "Choose a mandatory challenge in your hand and finish it before claiming The Box."
                                } else {
                                    "Finish your team's mandatory challenge before claiming The Box."
                                }}</p>
                                <A href=hand_link(card) attr:class="btn-secondary text-center">
                                    {if card.is_none() { "Choose a Challenge" } else { "Show the Challenge" }}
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
                                <A href="/" attr:class="btn-secondary text-center">"Back to Game"</A>
                            </section>
                        }
                        .into_any(),
                        Ok(ClaimPageState::InvalidOrExpired) => view! {
                            <section class="card space-y-4">
                                <div class="alert-error">
                                    "This NFC claim link has expired or already been used. Tap the NFC tag on The Box again for a new link."
                                </div>
                                <A href="/" attr:class="btn-secondary text-center">"Back to Game"</A>
                            </section>
                        }
                        .into_any(),
                        Err(e) => view! {
                            <div class="alert-error">{format!("Error checking claim link: {e}")}</div>
                        }
                        .into_any(),
                    })
                }}
            </Transition>
        </div>
    }
}

/// Live 1-second immunity countdown on `/claim/:code` that automatically rechecks claim
/// eligibility once the immunity timer hits 0 (never auto-submitting the claim itself) (U2).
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
            <div class="alert-warning space-y-1">
                <p class="font-semibold">"Tag immunity active"</p>
                <p class="text-sm">
                    {move || {
                        let s = remaining.get();
                        if s > 0 {
                            format!("Wait {s}s before claiming The Box — this page will refresh automatically at 0s.")
                        } else {
                            "Immunity expired — rechecking claim eligibility...".to_string()
                        }
                    }}
                </p>
            </div>
            <div class="flex flex-wrap items-center gap-2">
                <button
                    type="button"
                    class="btn-primary flex-1"
                    on:click=move |_| on_expired.run(())
                >
                    "Check Again"
                </button>
                <A href="/" attr:class="btn-secondary text-center">"Back to Game"</A>
            </div>
        </section>
    }
}
