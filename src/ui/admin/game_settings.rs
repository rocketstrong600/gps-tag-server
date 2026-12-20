use card_studio::rules::ShopSettings;
use leptos::prelude::*;

use crate::{
    api::games::{AdminUpdateGameSettings, MAX_HAND_LIMIT},
    models::{GameSettings, ServerEvent},
    ui::events::use_live_events,
};

/// A numeric setting keeps its input text while the GM edits it, including a
/// temporarily empty field or a partially typed decimal.
#[derive(Clone, Copy)]
struct Field {
    label: &'static str,
    text: RwSignal<String>,
}

impl Field {
    fn new(label: &'static str, value: impl ToString) -> Self {
        Self {
            label,
            text: RwSignal::new(value.to_string()),
        }
    }

    fn parse<T: std::str::FromStr>(self) -> Result<T, String> {
        self.text.with_untracked(|v| {
            v.trim()
                .parse()
                .map_err(|_| format!("Check {}", self.label))
        })
    }
}

#[component]
fn NumberSetting(
    field: Field,
    setup: bool,
    #[prop(default = 0)] min: i64,
    #[prop(optional)] max: Option<i64>,
    #[prop(optional)] decimal: bool,
    #[prop(optional)] placeholder: Option<&'static str>,
    /// How a locked value reads, such as "$20" for a fee.
    #[prop(optional)]
    show: Option<fn(&str) -> String>,
) -> impl IntoView {
    let text = field.text;
    if !setup {
        let value = text.get_untracked();
        let value = match (tidy(value.trim()).as_str(), show) {
            ("", _) => placeholder.unwrap_or("—").to_string(),
            (v, Some(show)) => show(v),
            (v, None) => v.to_string(),
        };
        return view! { <Locked label=field.label value=value /> }.into_any();
    }
    view! {
        <label class="field-label">
            {field.label}
            <input type="number" min=min max=max step=if decimal { "any" } else { "1" }
                required=placeholder.is_none() placeholder=placeholder class="input font-mono"
                prop:value=move || text.get() on:input=move |ev| text.set(event_target_value(&ev)) />
        </label>
    }
    .into_any()
}

/// A setting once the game has started: its name over its value. The units
/// move from the label onto the value.
#[component]
fn Locked(label: &'static str, value: String) -> impl IntoView {
    let label = label.trim_end_matches(" ($)").trim_end_matches(" (%)");
    view! {
        <div class="setting-tile">
            <span class="setting-label">{label}</span>
            <span class="setting-value">{value}</span>
        </div>
    }
}

/// A locked value without float noise: 0.07 × 100 reads 7, not
/// 7.000000000000001. Only for display: an editable field keeps the stored
/// value, so saving another setting can't change this one.
fn tidy(text: &str) -> String {
    match text.parse::<f64>() {
        Ok(x) if text.contains('.') => {
            // Twelve places: float noise sits near 1e-15, real values above.
            let short = format!("{x:.12}");
            short.trim_end_matches('0').trim_end_matches('.').to_string()
        }
        _ => text.to_string(),
    }
}

fn dollars(v: &str) -> String {
    format!("${v}")
}

fn percent(v: &str) -> String {
    format!("{v}%")
}

fn fee_text(v: &str) -> String {
    match v {
        "0" => "Free".into(),
        "-1" => "Off".into(),
        v => format!("${v}"),
    }
}

#[component]
pub fn AdminGameSettingsPanel(game_id: i64, setup: bool, settings: GameSettings) -> impl IntoView {
    let live = use_live_events();
    let save = ServerAction::<AdminUpdateGameSettings>::new();
    live.after_write(save.value(), ServerEvent::GameChanged { game_id });

    let challenge = Field::new("Challenge hand limit", settings.challenge_hand_limit);
    let curse = Field::new("Curse hand limit", settings.curse_hand_limit);
    let powerup = Field::new(
        "Power-up limit",
        settings
            .powerup_hand_limit
            .map(|n| n.to_string())
            .unwrap_or_default(),
    );
    let time_zone = RwSignal::new(settings.time_zone.unwrap_or_default());
    let starting = Field::new("Starting challenges", settings.starting_challenges);
    let fee = Field::new("Discard fee ($)", settings.challenge_discard_fee);
    let shop = settings.shop;
    let minimum = Field::new("Minimum spend ($)", shop.min_curse_cost);
    let scale = Field::new("Spend scale ($)", shop.curse_spend_scale);
    let floor = Field::new("Starting rarity", shop.curse_rarity_floor);
    let spread = Field::new("Rarity spread", shop.curse_rarity_sigma);
    let base = Field::new("Initial backfire (%)", shop.curse_backfire_base * 100.0);
    let cap = Field::new("Maximum backfire (%)", shop.curse_backfire_max * 100.0);
    let growth = Field::new("Backfire growth", shop.curse_backfire_rate);
    let parse_err = RwSignal::new(None::<String>);

    let read = move || -> Result<GameSettings, String> {
        let shop = ShopSettings {
            min_curse_cost: minimum.parse()?,
            curse_spend_scale: scale.parse()?,
            curse_rarity_floor: floor.parse()?,
            curse_rarity_sigma: spread.parse()?,
            curse_backfire_base: base.parse::<f64>()? / 100.0,
            curse_backfire_max: cap.parse::<f64>()? / 100.0,
            curse_backfire_rate: growth.parse()?,
        };
        shop.validate()?;
        Ok(GameSettings {
            challenge_hand_limit: challenge.parse()?,
            curse_hand_limit: curse.parse()?,
            powerup_hand_limit: if powerup.text.get_untracked().is_empty() {
                None
            } else {
                Some(powerup.parse()?)
            },
            time_zone: Some(time_zone.get_untracked()),
            starting_challenges: starting.parse()?,
            challenge_discard_fee: fee.parse()?,
            shop,
        })
    };
    let on_submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        if !setup || save.pending().get_untracked() {
            return;
        }
        match read() {
            Ok(settings) => {
                parse_err.set(None);
                save.dispatch(AdminUpdateGameSettings { game_id, settings });
            }
            Err(e) => parse_err.set(Some(e)),
        }
    };

    view! {
        <section class="card space-y-4">
            <div>
                <h2 class="section-title">"Game settings"</h2>
                <p class="section-subtitle">
                    {if setup { "These settings lock when the game starts." } else { "Locked when the game started." }}
                </p>
            </div>
            <form class="space-y-3" on:submit=on_submit>
                <div class="grid grid-cols-2 gap-3 sm:grid-cols-4">
                    <NumberSetting field=challenge setup=setup min=1 max=MAX_HAND_LIMIT />
                    <NumberSetting field=curse setup=setup min=1 max=MAX_HAND_LIMIT />
                    <NumberSetting field=powerup setup=setup min=1 max=MAX_HAND_LIMIT placeholder="No limit" />
                    {if setup {
                        view! {
                            <label class="field-label">
                                "Time zone"
                                <input type="text" placeholder="Server default"
                                    title="An IANA time zone such as Australia/Brisbane. Used for {{current_time}} on cards."
                                    class="input font-mono" prop:value=move || time_zone.get()
                                    on:input=move |ev| time_zone.set(event_target_value(&ev)) />
                            </label>
                        }.into_any()
                    } else {
                        let zone = time_zone.get_untracked();
                        let zone = if zone.is_empty() { "Server default".into() } else { zone.replace('_', " ") };
                        view! { <Locked label="Time zone" value=zone /> }.into_any()
                    }}
                    <NumberSetting field=starting setup=setup max=MAX_HAND_LIMIT />
                    <NumberSetting field=fee setup=setup min=-1 show=fee_text />
                </div>
                <p class="text-xs text-slate-400">
                    {if setup {
                        "Rewards can exceed hand limits. Set the discard fee to 0 for free discards or −1 to disable them."
                    } else {
                        "Rewards can exceed hand limits."
                    }}
                </p>
                <details class="space-y-3">
                    <summary class="cursor-pointer text-sm font-semibold">"Curse Shop"</summary>
                    <div class="grid grid-cols-2 gap-3 sm:grid-cols-4">
                        <NumberSetting field=minimum setup=setup show=dollars />
                        <NumberSetting field=scale setup=setup min=1 show=dollars />
                        <NumberSetting field=floor setup=setup min=1 max=100 decimal=true />
                        <NumberSetting field=spread setup=setup decimal=true />
                        <NumberSetting field=base setup=setup max=100 decimal=true show=percent />
                        <NumberSetting field=cap setup=setup max=100 decimal=true show=percent />
                        <NumberSetting field=growth setup=setup decimal=true />
                    </div>
                    <p class="text-xs text-slate-400" hidden=!setup>
                        "A larger spend scale makes rarity and risk rise more slowly. A wider spread gives more variety. Set growth to 0 to keep backfire risk constant."
                    </p>
                </details>
                {setup.then(|| view! {
                    {move || {
                        let error = parse_err.get().or_else(|| save.value().get()?.err().map(|e| e.to_string()));
                        error.map(|e| view! { <div class="alert-error text-xs" role="alert">{e}</div> })
                    }}
                    <div class="form-actions">
                        <button type="submit" disabled=save.pending() class="btn-secondary py-1.5 text-xs">
                            {move || if save.pending().get() { "Saving..." } else { "Save Settings" }}
                        </button>
                    </div>
                })}
            </form>
        </section>
    }
}
