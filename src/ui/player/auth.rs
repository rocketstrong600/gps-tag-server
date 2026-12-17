use leptos::prelude::*;

use crate::{
    api::auth::{
        ChangeNumber, ConfirmPlayerPhone, CreatePlayer, PlayerLogin, PlayerLogout,
        ResendConfirmationCode,
    },
    models::{GameSession, GameStatus, Player},
    ui::{GameStatusBadge, PlayerHeader},
};

#[component]
pub fn LoggedOutUI(
    game: GameSession,
    login: ServerAction<PlayerLogin>,
    signup: ServerAction<CreatePlayer>,
) -> impl IntoView {
    let allow_signup = game.status == GameStatus::Setup;
    let show_signup = RwSignal::new(allow_signup);

    view! {
        <div class="pt-6 space-y-6">
            <header class="page-header">
                <div class="min-w-0">
                    <p class="eyebrow">"GPS Tag"</p>
                    <h1 class="truncate page-title">{game.game_name}</h1>
                </div>
                <GameStatusBadge status=game.status />
            </header>

            <section class="card space-y-5">
                {if allow_signup {
                    view! {
                        <div class="tab-bar" role="tablist">
                            <button
                                type="button"
                                role="tab"
                                class=move || if show_signup.get() { "tab-active" } else { "tab" }
                                on:click=move |_| show_signup.set(true)
                            >
                                "New Player"
                            </button>
                            <button
                                type="button"
                                role="tab"
                                class=move || if !show_signup.get() { "tab-active" } else { "tab" }
                                on:click=move |_| show_signup.set(false)
                            >
                                "Sign In"
                            </button>
                        </div>

                        {move || {
                            if show_signup.get() {
                                view! { <PlayerCreationUI game_id=game.id signup=signup /> }.into_any()
                            } else {
                                view! { <LoginUI login=login /> }.into_any()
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
                <span class="field-hint">
                    "Used for SMS verification and in-game alerts."
                </span>
            </label>

            <label class="field-label">
                "PIN"
                <input
                    type="password"
                    name="pin"
                    inputmode="numeric"
                    minlength="4"
                    maxlength="32"
                    required
                    autocomplete="new-password"
                    placeholder="••••"
                    class="input"
                />
                <span class="field-hint">
                    "Use 4–32 characters. You’ll need this PIN to sign in again."
                </span>
            </label>

            {move || match signup.value().get() {
                Some(Err(e)) => {
                    view! { <div class="alert-error">{format!("Could not create player: {e}")}</div> }
                        .into_any()
                }
                _ => ().into_any(),
            }}

            <button type="submit" disabled=pending class="btn-primary">
                {move || if pending.get() { "Joining..." } else { "Join Game" }}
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
                <div class="alert-error">"Incorrect name, phone number, or PIN."</div>
            </Show>

            {move || match login.value().get() {
                Some(Err(e)) => {
                    view! { <div class="alert-error">{format!("Login failed: {e}")}</div> }
                        .into_any()
                }
                _ => ().into_any(),
            }}

            <button type="submit" disabled=pending class="btn-primary">
                {move || if pending.get() { "Signing in..." } else { "Sign In" }}
            </button>
        </ActionForm>
    }
}

#[component]
pub fn PhoneConfirmUI(
    game: GameSession,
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
                    <p class="eyebrow">"Phone Verification"</p>
                    <h2 class="mt-1 section-title">"Confirm your number"</h2>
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
                        <div class="alert-error">"Incorrect code. Please check and try again."</div>
                    </Show>

                    {move || match confirm_phone.value().get() {
                        Some(Err(e)) => {
                            view! { <div class="alert-error">{format!("Verification failed: {e}")}</div> }
                                .into_any()
                        }
                        _ => ().into_any(),
                    }}

                    <button type="submit" disabled=confirm_pending class="btn-primary">
                        {move || if confirm_pending.get() { "Verifying..." } else { "Verify Phone" }}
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
                        {move || if resend_pending.get() { "Sending..." } else { "Resend Code" }}
                    </button>
                </div>

                {move || match resend.value().get() {
                    Some(Ok(())) => view! {
                        <div class="alert-success">"Verification SMS re-queued."</div>
                    }
                    .into_any(),
                    Some(Err(e)) => view! {
                        <div class="alert-error">{format!("{e}")}</div>
                    }
                    .into_any(),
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
                                        Some(Err(e)) => {
                                            view! {
                                                <div class="alert-error">
                                                    {format!("Could not update number: {e}")}
                                                </div>
                                            }
                                                .into_any()
                                        }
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
                                                    "Saving..."
                                                } else {
                                                    "Update Number"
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
                                        "Change Number"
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
