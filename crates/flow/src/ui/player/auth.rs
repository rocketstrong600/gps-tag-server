//! Signing up, signing in and confirming a phone number.
use leptos::prelude::*;

use crate::{
    api::{
        auth::{
            ChangeNumber, ConfirmPlayerPhone, CreatePlayer, PlayerLogin, PlayerLogout,
            ResendConfirmationCode,
        },
        games::EnterInvite,
    },
    model::{Game, Player},
    ui::{screens::{screens, words}, GameStatusBadge, PlayerHeader},
};
use ui_kit::{alert, error_note, failure};

#[component]
pub fn LoggedOutUI(
    /// Which game it is, for a browser with its invite.
    game: Option<Game>,
    /// New players can still sign up.
    open: bool,
    /// The invite it has doesn't work.
    wrong_invite: bool,
    login: ServerAction<PlayerLogin>,
    invite: ServerAction<EnterInvite>,
    signup: ServerAction<CreatePlayer>,
) -> impl IntoView {
    let show_signup = RwSignal::new(open);
    let game_id = game.as_ref().map(|g| g.id);
    let (title, status) = match game {
        Some(game) => (game.game_name, Some(game.status)),
        None if open => ("Join the game".into(), None),
        None => ("Sign in".into(), None),
    };

    view! {
        <div class="pt-6 space-y-6">
            <header class="page-header">
                <div class="min-w-0">
                    <p class="eyebrow">{words().game}</p>
                    <h1 class="truncate page-title">{title}</h1>
                </div>
                {status.map(|status| view! { <GameStatusBadge status=status /> })}
            </header>

            <section class="card space-y-5">
                {if open {
                    view! {
                        <div class="tab-bar" role="tablist">
                            <button
                                type="button"
                                role="tab"
                                class=move || if show_signup.get() { "tab-active" } else { "tab" }
                                on:click=move |_| show_signup.set(true)
                            >
                                "New player"
                            </button>
                            <button
                                type="button"
                                role="tab"
                                class=move || if !show_signup.get() { "tab-active" } else { "tab" }
                                on:click=move |_| show_signup.set(false)
                            >
                                "Sign in"
                            </button>
                        </div>

                        {move || {
                            match (show_signup.get(), game_id) {
                                (true, Some(id)) => view! { <PlayerCreationUI game_id=id signup=signup /> }.into_any(),
                                (true, None) => view! { <InviteUI wrong=wrong_invite invite=invite /> }.into_any(),
                                (false, _) => view! { <LoginUI login=login /> }.into_any(),
                            }
                        }}
                    }
                        .into_any()
                } else {
                    view! {
                        <div class="alert-info">
                            "This game is already underway — sign in with your existing account."
                        </div>
                        <LoginUI login=login />
                    }
                        .into_any()
                }}
            </section>
        </div>
    }
}

/// Asks for the invite's code. Its link does the same without any typing.
#[component]
fn InviteUI(wrong: bool, invite: ServerAction<EnterInvite>) -> impl IntoView {
    let pending = invite.pending();
    view! {
        <ActionForm action=invite attr:class="space-y-4">
            {wrong.then(|| alert("Your invite doesn’t work for this game. Ask the Gamemaster for a new one."))}
            <label class="field-label">
                "Invite code"
                <input
                    type="text"
                    name="code"
                    required
                    autocomplete="off"
                    autocapitalize="characters"
                    spellcheck="false"
                    placeholder="K7M2P9QX"
                    class="input-code uppercase"
                />
                <span class="field-hint">"New players need an invite. Open the Gamemaster’s link, or type its code."</span>
            </label>

            {failure(invite.value())}

            <button type="submit" disabled=pending class="btn-primary">
                {move || if pending.get() { "Checking…" } else { "Continue" }}
            </button>
        </ActionForm>
    }
}

#[component]
pub fn PlayerCreationUI(game_id: i64, signup: ServerAction<CreatePlayer>) -> impl IntoView {
    let pending = signup.pending();

    view! {
        <ActionForm action=signup attr:class="space-y-4">
            <input type="hidden" name="game_id" value=game_id.to_string() />
            <label class="field-label">
                "Player name"
                <input
                    type="text"
                    name="player_name"
                    required
                    autocomplete="nickname"
                    maxlength="40"
                    placeholder="e.g. Alex"
                    class="input"
                />
            </label>

            <label class="field-label">
                "Phone number"
                <input
                    type="tel"
                    name="phone_contact"
                    required
                    autocomplete="tel"
                    placeholder="0412 345 678"
                    class="input"
                />
                <span class="field-hint">{screens().phone_hint()}</span>
            </label>

            <label class="field-label">
                "PIN"
                <input
                    type="password"
                    name="pin"
                    inputmode="numeric"
                    pattern="[0-9]{4,12}"
                    title="Use at least 4 digits, and only digits."
                    maxlength="12"
                    required
                    autocomplete="new-password"
                    placeholder="••••"
                    class="input"
                />
                <span class="field-hint">
                    "At least 4 digits. You’ll need it to sign in again."
                </span>
            </label>

            {failure(signup.value())}

            <button type="submit" disabled=pending class="btn-primary">
                {move || if pending.get() { "Joining…" } else { "Join game" }}
            </button>
        </ActionForm>
    }
}

#[component]
pub fn LoginUI(login: ServerAction<PlayerLogin>) -> impl IntoView {
    let pending = login.pending();
    let invalid = move || matches!(login.value().get(), Some(Ok(false)));

    view! {
        <ActionForm action=login attr:class="space-y-4">
            <label class="field-label">
                "Player name or phone number"
                <input
                    type="text"
                    name="identifier"
                    required
                    autocomplete="username"
                    placeholder="Alex or 0412 345 678"
                    class="input"
                />
            </label>

            <label class="field-label">
                "PIN"
                <input
                    type="password"
                    name="pin"
                    inputmode="numeric"
                    required
                    autocomplete="current-password"
                    placeholder="••••"
                    class="input"
                />
            </label>

            <Show when=invalid>
                {alert("Incorrect name, phone number, or PIN.")}
            </Show>

            {failure(login.value())}

            <button type="submit" disabled=pending class="btn-primary">
                {move || if pending.get() { "Signing in…" } else { "Sign in" }}
            </button>
        </ActionForm>
    }
}

#[component]
pub fn PhoneConfirmUI(
    game: Game,
    player: Player,
    confirm_phone: ServerAction<ConfirmPlayerPhone>,
    change_num: ServerAction<ChangeNumber>,
    logout: ServerAction<PlayerLogout>,
) -> impl IntoView {
    let editing_number = RwSignal::new(false);
    let resend = ServerAction::<ResendConfirmationCode>::new();
    let confirm_pending = confirm_phone.pending();
    let change_pending = change_num.pending();
    let resend_pending = resend.pending();
    let wrong_code = move || matches!(confirm_phone.value().get(), Some(Ok(false)));
    let current_phone = player.phone_number.clone();

    view! {
        <div class="space-y-6">
            <PlayerHeader game=game player=player logout=logout />

            <section class="card space-y-5">
                <div>
                    <h2 class="section-title">"Confirm your number"</h2>
                    <p class="section-subtitle">
                        "Enter the 6-digit code sent to "
                        <span class="font-mono text-slate-200">{current_phone.clone()}</span>
                        "."
                    </p>
                </div>

                <ActionForm action=confirm_phone attr:class="space-y-4">
                    <label class="field-label">
                        "Verification code"
                        <input
                            type="text"
                            name="code"
                            inputmode="numeric"
                            autocomplete="one-time-code"
                            pattern="[0-9]{6}"
                            title="Enter the six digits from the SMS."
                            maxlength="6"
                            required
                            placeholder="000000"
                            class="input-code"
                        />
                    </label>

                    <Show when=wrong_code>
                        {alert("Incorrect code. Please check and try again.")}
                    </Show>

                    {failure(confirm_phone.value())}

                    <button type="submit" disabled=confirm_pending class="btn-primary">
                        {move || if confirm_pending.get() { "Verifying…" } else { "Verify phone" }}
                    </button>
                </ActionForm>

                <div class="flex flex-wrap items-center justify-between gap-2 pt-1">
                    <span class="text-xs text-slate-400">"Didn't get the text?"</span>
                    <button
                        type="button"
                        disabled=resend_pending
                        class="btn-ghost text-xs"
                        on:click=move |_| {
                            resend.dispatch(ResendConfirmationCode {});
                        }
                    >
                        {move || if resend_pending.get() { "Sending…" } else { "Resend code" }}
                    </button>
                </div>

                {move || match resend.value().get() {
                    Some(Ok(())) => view! {
                        <div class="alert-success">"A new code is on its way."</div>
                    }
                    .into_any(),
                    Some(Err(e)) => error_note(&e),
                    None => ().into_any(),
                }}

                <div class="divider pt-4">
                    {move || {
                        if editing_number.get() {
                            let phone_val = current_phone.clone();
                            view! {
                                <ActionForm action=change_num attr:class="space-y-3">
                                    <label class="field-label">
                                        "New phone number"
                                        <input
                                            type="tel"
                                            name="phone_contact"
                                            autocomplete="tel"
                                            required
                                            value=phone_val
                                            placeholder="0412 345 678"
                                            class="input"
                                        />
                                    </label>

                                    {move || match change_num.value().get() {
                                        Some(Ok(())) => {
                                            view! {
                                                <div class="alert-success">
                                                    "Phone number updated."
                                                </div>
                                            }
                                                .into_any()
                                        }
                                        Some(Err(e)) => error_note(&e),
                                        None => ().into_any(),
                                    }}

                                    <div class="flex items-center gap-2">
                                        <button
                                            type="submit"
                                            disabled=change_pending
                                            class="btn-secondary"
                                        >
                                            {move || {
                                                if change_pending.get() {
                                                    "Saving…"
                                                } else {
                                                    "Update number"
                                                }
                                            }}
                                        </button>
                                        <button
                                            type="button"
                                            class="btn-ghost"
                                            on:click=move |_| editing_number.set(false)
                                        >
                                            "Cancel"
                                        </button>
                                    </div>
                                </ActionForm>
                            }
                                .into_any()
                        } else {
                            view! {
                                <div class="flex items-center justify-between gap-2">
                                    <span class="text-xs text-slate-400">"Entered the wrong number?"</span>
                                    <button
                                        type="button"
                                        class="btn-ghost"
                                        on:click=move |_| editing_number.set(true)
                                    >
                                        "Change number"
                                    </button>
                                </div>
                            }
                                .into_any()
                        }
                    }}
                </div>
            </section>
        </div>
    }
}
