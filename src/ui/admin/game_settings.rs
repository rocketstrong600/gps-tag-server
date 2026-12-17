use leptos::prelude::*;

use crate::{
    api::games::{AdminUpdateGameSettings, MAX_HAND_LIMIT},
    models::ServerEvent,
    ui::events::use_live_events,
};

/// The settings shown in the game settings panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GameSettings {
    pub challenge_hand_limit: i64,
    pub curse_hand_limit: i64,
    pub powerup_hand_limit: Option<i64>,
    pub time_zone: Option<String>,
}

fn time_zone_label(tz: &Option<String>) -> String {
    tz.clone().unwrap_or_else(|| "Server default".to_string())
}

/// Hand limits and the game clock's time zone. Editable during setup, then locked.
#[component]
pub fn AdminGameSettingsPanel(game_id: i64, setup: bool, settings: GameSettings) -> impl IntoView {
    view! {
        <section class="card space-y-4">
            <div>
                <h2 class="section-title">"Game settings"</h2>
                <p class="section-subtitle">
                    {if setup {
                        "Hand limits and the game clock. These lock when the game starts."
                    } else {
                        "Locked when the game started."
                    }}
                </p>
            </div>
            {if setup {
                view! { <GameSettingsForm game_id=game_id settings=settings /> }.into_any()
            } else {
                let powerups = settings
                    .powerup_hand_limit
                    .map(|n| n.to_string())
                    .unwrap_or_else(|| "No limit".to_string());
                view! {
                    <dl class="grid grid-cols-2 gap-3 text-sm sm:grid-cols-4">
                        <div>
                            <dt class="meta-text">"Challenge hand"</dt>
                            <dd class="font-mono">{settings.challenge_hand_limit}</dd>
                        </div>
                        <div>
                            <dt class="meta-text">"Curse hand"</dt>
                            <dd class="font-mono">{settings.curse_hand_limit}</dd>
                        </div>
                        <div>
                            <dt class="meta-text">"Power-ups"</dt>
                            <dd class="font-mono">{powerups}</dd>
                        </div>
                        <div>
                            <dt class="meta-text">"Time zone"</dt>
                            <dd class="font-mono">{time_zone_label(&settings.time_zone)}</dd>
                        </div>
                    </dl>
                }
                    .into_any()
            }}
        </section>
    }
}

#[component]
fn GameSettingsForm(game_id: i64, settings: GameSettings) -> impl IntoView {
    let live = use_live_events();
    let save = ServerAction::<AdminUpdateGameSettings>::new();
    live.after_write(save.value(), ServerEvent::GameChanged { game_id });

    let challenge = RwSignal::new(settings.challenge_hand_limit.to_string());
    let curse = RwSignal::new(settings.curse_hand_limit.to_string());
    let powerup = RwSignal::new(
        settings
            .powerup_hand_limit
            .map(|n| n.to_string())
            .unwrap_or_default(),
    );
    let time_zone = RwSignal::new(settings.time_zone.clone().unwrap_or_default());
    let parse_err = RwSignal::new(None::<String>);
    let max = MAX_HAND_LIMIT.to_string();

    let on_submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        parse_err.set(None);
        let limit = |raw: String, what: &str| {
            raw.trim()
                .parse::<i64>()
                .map_err(|_| format!("Enter a number for the {what} hand limit"))
        };
        let parsed = (|| {
            let challenge_hand_limit = limit(challenge.get_untracked(), "challenge")?;
            let curse_hand_limit = limit(curse.get_untracked(), "curse")?;
            let raw_powerup = powerup.get_untracked();
            let powerup_hand_limit = if raw_powerup.trim().is_empty() {
                None
            } else {
                Some(limit(raw_powerup, "power-up")?)
            };
            Ok::<_, String>((challenge_hand_limit, curse_hand_limit, powerup_hand_limit))
        })();
        match parsed {
            Ok((challenge_hand_limit, curse_hand_limit, powerup_hand_limit)) => {
                save.dispatch(AdminUpdateGameSettings {
                    game_id,
                    challenge_hand_limit,
                    curse_hand_limit,
                    powerup_hand_limit,
                    time_zone: time_zone.get_untracked(),
                });
            }
            Err(e) => parse_err.set(Some(e)),
        }
    };

    view! {
        <form class="space-y-3" on:submit=on_submit>
            <div class="grid grid-cols-1 gap-3 sm:grid-cols-4">
                <label class="field-label">
                    "Challenge hand limit"
                    <input
                        type="number"
                        min="1"
                        max=max.clone()
                        required
                        class="input font-mono"
                        prop:value=move || challenge.get()
                        on:input=move |ev| challenge.set(event_target_value(&ev))
                    />
                </label>
                <label class="field-label">
                    "Curse hand limit"
                    <input
                        type="number"
                        min="1"
                        max=max.clone()
                        required
                        class="input font-mono"
                        prop:value=move || curse.get()
                        on:input=move |ev| curse.set(event_target_value(&ev))
                    />
                </label>
                <label class="field-label">
                    "Power-up limit"
                    <input
                        type="number"
                        min="1"
                        max=max
                        placeholder="No limit"
                        class="input font-mono"
                        prop:value=move || powerup.get()
                        on:input=move |ev| powerup.set(event_target_value(&ev))
                    />
                </label>
                <label class="field-label">
                    "Time zone"
                    <input
                        type="text"
                        placeholder="Server default"
                        title="An IANA time zone such as Australia/Brisbane. Used for {{current_time}} on cards."
                        class="input font-mono"
                        prop:value=move || time_zone.get()
                        on:input=move |ev| time_zone.set(event_target_value(&ev))
                    />
                </label>
            </div>
            <p class="text-xs text-slate-400">
                "Cards and rewards can still push a hand past its limit. The team then can't draw, or buy curses, of that type until it is back below the limit."
            </p>

            {move || parse_err.get().map(|e| view! { <div class="alert-error text-xs">{e}</div> })}
            {move || match save.value().get() {
                Some(Err(e)) => view! { <div class="alert-error text-xs">{format!("{e}")}</div> }.into_any(),
                _ => ().into_any(),
            }}

            <div class="form-actions">
                <button type="submit" disabled=save.pending() class="btn-secondary py-1.5 text-xs">
                    {move || if save.pending().get() { "Saving..." } else { "Save Settings" }}
                </button>
            </div>
        </form>
    }
}
