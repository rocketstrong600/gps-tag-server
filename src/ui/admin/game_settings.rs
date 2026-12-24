use card_studio::rules::{CurseStep, ShopSettings, MAX_CURSE_STEPS};
use leptos::{html, prelude::*};

use crate::{
    api::games::{AdminUpdateGameSettings, MAX_HAND_LIMIT},
    models::{GameSettings, ServerEvent},
    ui::{
        admin::unsaved::{Edit, SaveButton, Unsaved},
        alert, error_text,
        events::use_live_events,
    },
};

/// A numeric setting keeps its input text while the GM edits it, including a
/// temporarily empty field or a partially typed decimal.
#[derive(Clone, Copy)]
struct Field {
    label: &'static str,
    text: Edit<String>,
}

impl Field {
    fn new(label: &'static str, settings: Memo<GameSettings>, text: fn(&GameSettings) -> String) -> Self {
        Self {
            label,
            text: Edit::new(move || settings.with(text)),
        }
    }

    fn parse<T: std::str::FromStr>(self) -> Result<T, String> {
        self.text.value.with(|v| parse(self.label, v))
    }
}

fn parse<T: std::str::FromStr>(label: &str, text: &str) -> Result<T, String> {
    text.trim().parse().map_err(|_| format!("Check {label}"))
}

const STEP_COLUMNS: [&str; 3] = ["Spend ($)", "Rarity", "Backfire (%)"];

/// One step of the Curse Shop's odds as the GM types it, in the order of
/// [`STEP_COLUMNS`].
type StepText = [String; 3];

fn step_text(step: &CurseStep) -> StepText {
    [
        step.spend.to_string(),
        tidy(&step.rarity.to_string()),
        tidy(&(step.backfire * 100.0).to_string()),
    ]
}

/// The steps as typed, cheapest first whatever order they were added in.
fn read_steps(rows: &[StepText]) -> Result<Vec<CurseStep>, String> {
    let mut steps = rows
        .iter()
        .map(|[spend, rarity, backfire]| {
            Ok(CurseStep {
                spend: parse(STEP_COLUMNS[0], spend)?,
                rarity: parse(STEP_COLUMNS[1], rarity)?,
                backfire: parse::<f64>(STEP_COLUMNS[2], backfire)? / 100.0,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    steps.sort_by_key(|s| s.spend);
    Ok(steps)
}

/// The Curse Shop's odds as a small table: what each spend is worth.
#[component]
fn CurseSteps(rows: RwSignal<Vec<StepText>>, setup: bool) -> impl IntoView {
    let count = Memo::new(move |_| rows.with(Vec::len));
    let cell = move |row: usize, column: usize| {
        rows.with(|rows| rows.get(row).map(|r| r[column].clone()).unwrap_or_default())
    };
    view! {
        <table class="curse-steps" aria-label="Curse Shop odds">
            <thead><tr>
                {STEP_COLUMNS.map(|column| view! {
                    <th scope="col">{if setup { column } else { without_unit(column) }}</th>
                }).collect_view()}
                {setup.then(|| view! { <td></td> })}
            </tr></thead>
            <tbody>
                <For each=move || 0..count.get() key=|row| *row let:row>
                    <tr>{if setup {
                        view! {
                            {STEP_COLUMNS.iter().enumerate().map(|(column, name)| view! {
                                <td><input type="number" class="input font-mono" required
                                    aria-label=format!("{name}, step {}", row + 1)
                                    min=if column == 1 { 1 } else { 0 }
                                    max=(column > 0).then_some(100)
                                    step=if column == 0 { "1" } else { "any" }
                                    prop:value=move || cell(row, column)
                                    on:input=move |ev| rows.update(|rows| if let Some(r) = rows.get_mut(row) {
                                        r[column] = event_target_value(&ev);
                                    }) /></td>
                            }).collect_view()}
                            <td><button type="button" class="btn-ghost" aria-label=format!("Remove step {}", row + 1)
                                disabled=move || count.get() == 1
                                on:click=move |_| rows.update(|rows| { rows.remove(row); })>"✕"</button></td>
                        }.into_any()
                    } else {
                        view! {
                            <td>{move || dollars(&cell(row, 0))}</td>
                            <td>{move || cell(row, 1)}</td>
                            <td>{move || percent(&cell(row, 2))}</td>
                        }.into_any()
                    }}</tr>
                </For>
            </tbody>
        </table>
        {setup.then(|| view! {
            <button type="button" class="btn-ghost text-xs" disabled={move || count.get() >= MAX_CURSE_STEPS}
                on:click=move |_| rows.update(|rows| {
                    let [_, rarity, backfire] = rows.last().cloned().unwrap_or_default();
                    rows.push([String::new(), rarity, backfire]);
                })>"Add a step"</button>
        })}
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
    let text = field.text.value;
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
    view! {
        <div class="setting-tile">
            <span class="setting-label">{without_unit(label)}</span>
            <span class="setting-value">{value}</span>
        </div>
    }
}

/// A label for a value that shows its own unit.
fn without_unit(label: &str) -> &str {
    label.trim_end_matches(" ($)").trim_end_matches(" (%)")
}

/// A number without float noise: 0.07 × 100 reads 7, not 7.000000000000001.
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
pub fn AdminGameSettingsPanel(game_id: i64, setup: bool, settings: Memo<GameSettings>) -> impl IntoView {
    let live = use_live_events();
    let save = ServerAction::<AdminUpdateGameSettings>::new();
    live.after_write(save.value(), ServerEvent::GameChanged { game_id });

    let field = |label, text| Field::new(label, settings, text);
    let challenge = field("Challenge hand limit", |s| s.challenge_hand_limit.to_string());
    let curse = field("Curse hand limit", |s| s.curse_hand_limit.to_string());
    let powerup = field("Power-up limit", |s| s.powerup_hand_limit.map(|n| n.to_string()).unwrap_or_default());
    let zone = field("Time zone", |s| s.time_zone.clone().unwrap_or_default());
    let time_zone = zone.text.value;
    let starting = field("Starting challenges", |s| s.starting_challenges.to_string());
    let fee = field("Challenge discard fee ($)", |s| s.challenge_discard_fee.to_string());
    let curse_fee = field("Curse discard fee ($)", |s| s.curse_discard_fee.to_string());
    let spread = field("Rarity spread", |s| s.shop.curse_rarity_sigma.to_string());
    let steps = Edit::new(move || settings.with(|s| s.shop.curse_steps.iter().map(step_text).collect::<Vec<_>>()));
    let parse_err = RwSignal::new(None::<String>);

    let read = move || -> Result<GameSettings, String> {
        let shop = ShopSettings {
            curse_steps: steps.value.with(|rows| read_steps(rows))?,
            curse_rarity_sigma: spread.parse()?,
        };
        shop.validate()?;
        Ok(GameSettings {
            challenge_hand_limit: challenge.parse()?,
            curse_hand_limit: curse.parse()?,
            powerup_hand_limit: if powerup.text.value.get().is_empty() {
                None
            } else {
                Some(powerup.parse()?)
            },
            time_zone: Some(time_zone.get().trim().to_string()).filter(|zone| !zone.is_empty()),
            starting_challenges: starting.parse()?,
            challenge_discard_fee: fee.parse()?,
            curse_discard_fee: curse_fee.parse()?,
            shop,
        })
    };
    let draft = Memo::new(move |_| read());
    // What was sent counts as saved from the server's yes until the settings
    // come back, unless they beat it here.
    let saved = RwSignal::new(settings.get_untracked());
    let sent = StoredValue::new(None::<GameSettings>);
    Effect::new(move |_| {
        sent.set_value(None);
        saved.set(settings.get());
    });
    let fields = [challenge, curse, powerup, zone, starting, fee, curse_fee, spread];
    Effect::new(move |_| match save.value().get() {
        Some(Ok(())) => {
            if let Some(sent) = sent.try_update_value(Option::take).flatten() {
                saved.set(sent);
            }
        }
        Some(Err(_)) => {
            fields.into_iter().for_each(|field| field.text.refused());
            steps.refused();
        }
        None => {}
    });
    let changed = Memo::new(move |_| draft.with(|draft| saved.with(|saved| draft.as_ref() != Ok(saved))));
    if setup {
        Unsaved::track("Game settings".into(), changed);
    }
    let on_submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        if !setup || save.pending().get_untracked() {
            return;
        }
        match draft.get_untracked() {
            Ok(settings) => {
                parse_err.set(None);
                sent.set_value(Some(settings.clone()));
                fields.into_iter().for_each(|field| field.text.sent());
                steps.sent();
                save.dispatch(AdminUpdateGameSettings { game_id, settings });
            }
            Err(e) => parse_err.set(Some(e)),
        }
    };

    // A browser can't point at a bad field in a closed section: it would
    // refuse to save and say nothing.
    let shop_section = NodeRef::<html::Details>::new();
    let show_bad_field = move |_| {
        #[cfg(feature = "hydrate")]
        if let Some(section) = shop_section.get_untracked() {
            if matches!(section.query_selector(":invalid"), Ok(Some(_))) {
                section.set_open(true);
            }
        }
    };

    view! {
        <section id="settings" class="card space-y-4">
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
                    <NumberSetting field=curse_fee setup=setup min=-1 show=fee_text />
                </div>
                <p class="text-xs text-slate-400">
                    {if setup {
                        "Rewards can exceed hand limits. Set a discard fee to 0 for free discards or −1 to disable them."
                    } else {
                        "Rewards can exceed hand limits."
                    }}
                </p>
                <details class="space-y-3" node_ref=shop_section>
                    <summary class="disclosure">"Curse Shop"</summary>
                    <CurseSteps rows=steps.value setup=setup />
                    <p class="text-xs text-slate-400" hidden=!setup>
                        "The lowest spend is the minimum. Odds change evenly between steps and stay the same after the last one."
                    </p>
                    <div class="grid grid-cols-2 gap-3 sm:grid-cols-4">
                        <NumberSetting field=spread setup=setup decimal=true />
                    </div>
                    <p class="text-xs text-slate-400" hidden=!setup>
                        "How far a draw can stray from its rarity. Higher gives more surprises."
                    </p>
                </details>
                {setup.then(|| view! {
                    {move || {
                        let error = parse_err.get().or_else(|| save.value().get()?.err().map(|e| error_text(&e)));
                        error.map(alert)
                    }}
                    <div class="form-actions">
                        <SaveButton label="Save settings" changed=changed pending=save.pending()
                            on:click=show_bad_field />
                    </div>
                })}
            </form>
        </section>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curse_steps_read_back_as_they_were_typed() {
        let steps = ShopSettings::default().curse_steps;
        let mut rows: Vec<_> = steps.iter().map(step_text).collect();
        assert_eq!(rows[0], ["50", "20", "40"]);
        assert_eq!(read_steps(&rows), Ok(steps));
        // 0.07 × 100 has float noise, which neither shows nor sticks.
        let odd = CurseStep {
            spend: 75,
            rarity: 33.5,
            backfire: 0.07,
        };
        assert_eq!(step_text(&odd), ["75", "33.5", "7"]);
        // A step added last still lands in order.
        rows.push(step_text(&odd));
        assert_eq!(read_steps(&rows).unwrap()[1], odd);
        rows[2][0].clear();
        assert_eq!(read_steps(&rows), Err("Check Spend ($)".into()));
    }
}
