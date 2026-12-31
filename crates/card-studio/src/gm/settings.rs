//! What the Gamemaster sets for a game before it starts: the numbers for each
//! type of card, and the time zone cards tell the time in.
use flow::{events::FlowEvent, live::use_live_events};
use leptos::{html, prelude::*};
use ui_kit::{alert, error_text, Edit, SaveButton, Unsaved};

use crate::{
    api::settings::AdminUpdateGameSettings,
    model::{CardTypeSettings, GameSettings, MAX_HAND_LIMIT},
    rules::{MysteryOdds, MysteryStep, MAX_MYSTERY_STEPS},
    schema::CardKind,
};

/// A numeric setting keeps its input text while the GM edits it, including a
/// temporarily empty field or a partially typed decimal.
#[derive(Clone)]
struct Field {
    label: String,
    text: Edit<String>,
}

impl Field {
    /// A number in the game's settings for `kind`.
    fn new(label: String, settings: Memo<GameSettings>, kind: CardKind, text: fn(&CardTypeSettings) -> String) -> Self {
        Self {
            label,
            text: Edit::new(move || settings.with(|s| text(&s.cards.of(kind)))),
        }
    }

    fn parse<T: std::str::FromStr>(&self) -> Result<T, String> {
        self.text.value.with(|v| parse(&self.label, v))
    }
}

/// The boxes for one card type's numbers. A type has only those it uses.
#[derive(Clone)]
struct TypeFields {
    kind: CardKind,
    limit: Field,
    starting: Option<Field>,
    fee: Option<Field>,
    shop: Option<ShopFields>,
}

/// The odds of a type bought unseen.
#[derive(Clone)]
struct ShopFields {
    steps: Edit<Vec<StepText>>,
    spread: Field,
}

impl TypeFields {
    fn new(kind: CardKind, settings: Memo<GameSettings>) -> Self {
        let field = |label, text| Field::new(label, settings, kind, text);
        let limit = if kind.runs_out() { "hand limit" } else { "limit" };
        Self {
            kind,
            limit: field(format!("{} {limit}", kind.name), |s| {
                s.hand_limit.map(|n| n.to_string()).unwrap_or_default()
            }),
            starting: kind
                .is_drawn()
                .then(|| field(format!("Starting {}", kind.many()), |s| s.starting.to_string())),
            fee: kind.discard_fee.map(|_| {
                field(format!("{} discard fee ($)", kind.name), |s| {
                    s.discard_fee.map(|n| n.to_string()).unwrap_or_default()
                })
            }),
            shop: kind.is_mystery().then(|| ShopFields {
                steps: Edit::new(move || {
                    settings.with(|s| s.cards.of(kind).odds.iter().flat_map(|odds| &odds.steps).map(step_text).collect())
                }),
                spread: field("Rarity spread".into(), |s| {
                    s.odds.as_ref().map(|odds| odds.rarity_sigma.to_string()).unwrap_or_default()
                }),
            }),
        }
    }

    /// What a type may go without: only one that never runs out can be held
    /// without limit.
    fn no_limit(&self) -> Option<&'static str> {
        (!self.kind.runs_out()).then_some("No limit")
    }

    fn read(&self) -> Result<CardTypeSettings, String> {
        let odds = self.shop.as_ref().map(ShopFields::read).transpose()?;
        if let Some(odds) = &odds {
            odds.validate(&self.kind)?;
        }
        let limitless = self.no_limit().is_some() && self.limit.text.value.with(String::is_empty);
        Ok(CardTypeSettings {
            kind: self.kind,
            hand_limit: if limitless { None } else { Some(self.limit.parse()?) },
            starting: self.starting.as_ref().map_or(Ok(0), Field::parse)?,
            discard_fee: self.fee.as_ref().map(Field::parse).transpose()?,
            odds,
        })
    }

    fn texts(&self) -> impl Iterator<Item = Edit<String>> {
        let spread = self.shop.as_ref().map(|shop| &shop.spread);
        let fields = [Some(&self.limit), self.starting.as_ref(), self.fee.as_ref(), spread];
        fields.into_iter().flatten().map(|field| field.text).collect::<Vec<_>>().into_iter()
    }

    fn sent(&self) {
        self.texts().for_each(Edit::sent);
        self.shop.iter().for_each(|shop| shop.steps.sent());
    }

    fn refused(&self) {
        self.texts().for_each(Edit::refused);
        self.shop.iter().for_each(|shop| shop.steps.refused());
    }
}

impl ShopFields {
    fn read(&self) -> Result<MysteryOdds, String> {
        Ok(MysteryOdds {
            steps: self.steps.value.with(|rows| read_steps(rows))?,
            rarity_sigma: self.spread.parse()?,
        })
    }
}

fn parse<T: std::str::FromStr>(label: &str, text: &str) -> Result<T, String> {
    text.trim().parse().map_err(|_| format!("Check {label}"))
}

const STEP_COLUMNS: [&str; 3] = ["Spend ($)", "Rarity", "Backfire (%)"];

/// One step of a mystery shop's odds as the GM types it, in the order of
/// [`STEP_COLUMNS`].
type StepText = [String; 3];

fn step_text(step: &MysteryStep) -> StepText {
    [
        step.spend.to_string(),
        tidy(&step.rarity.to_string()),
        tidy(&(step.backfire * 100.0).to_string()),
    ]
}

/// The steps as typed, cheapest first whatever order they were added in.
fn read_steps(rows: &[StepText]) -> Result<Vec<MysteryStep>, String> {
    let mut steps = rows
        .iter()
        .map(|[spend, rarity, backfire]| {
            Ok(MysteryStep {
                spend: parse(STEP_COLUMNS[0], spend)?,
                rarity: parse(STEP_COLUMNS[1], rarity)?,
                backfire: parse::<f64>(STEP_COLUMNS[2], backfire)? / 100.0,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    steps.sort_by_key(|s| s.spend);
    Ok(steps)
}

/// A mystery shop's odds as a small table: what each spend is worth.
#[component]
fn OddsSteps(kind: CardKind, rows: RwSignal<Vec<StepText>>, setup: bool) -> impl IntoView {
    let count = Memo::new(move |_| rows.with(Vec::len));
    let cell = move |row: usize, column: usize| {
        rows.with(|rows| rows.get(row).map(|r| r[column].clone()).unwrap_or_default())
    };
    view! {
        <table class="odds-steps" aria-label=format!("{} Shop odds", kind.name)>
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
            <button type="button" class="btn-ghost text-xs" disabled={move || count.get() >= MAX_MYSTERY_STEPS}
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
    #[prop(default = None)] placeholder: Option<&'static str>,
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
fn Locked(#[prop(into)] label: String, value: String) -> impl IntoView {
    view! {
        <div class="setting-tile">
            <span class="setting-label">{without_unit(&label).to_string()}</span>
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
    live.after_write(save.value(), FlowEvent::GameChanged { game_id });

    let types: Vec<_> = CardKind::all().map(|kind| TypeFields::new(kind, settings)).collect();
    let zone = Edit::new(move || settings.with(|s| s.time_zone.clone().unwrap_or_default()));
    let time_zone = zone.value;
    let parse_err = RwSignal::new(None::<String>);

    let read = {
        let types = types.clone();
        move || -> Result<GameSettings, String> {
            Ok(GameSettings {
                time_zone: Some(time_zone.get().trim().to_string()).filter(|zone| !zone.is_empty()),
                cards: types.iter().map(TypeFields::read).collect::<Result<_, _>>()?,
            })
        }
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
    Effect::new({
        let types = types.clone();
        move |_| match save.value().get() {
            Some(Ok(())) => {
                if let Some(sent) = sent.try_update_value(Option::take).flatten() {
                    saved.set(sent);
                }
            }
            Some(Err(_)) => {
                types.iter().for_each(TypeFields::refused);
                zone.refused();
            }
            None => {}
        }
    });
    let changed = Memo::new(move |_| draft.with(|draft| saved.with(|saved| draft.as_ref() != Ok(saved))));
    if setup {
        Unsaved::track("Game settings".into(), changed);
    }
    let on_submit = {
        let types = types.clone();
        move |ev: leptos::ev::SubmitEvent| {
            ev.prevent_default();
            if !setup || save.pending().get_untracked() {
                return;
            }
            match draft.get_untracked() {
                Ok(settings) => {
                    parse_err.set(None);
                    sent.set_value(Some(settings.clone()));
                    types.iter().for_each(TypeFields::sent);
                    zone.sent();
                    save.dispatch(AdminUpdateGameSettings { game_id, settings });
                }
                Err(e) => parse_err.set(Some(e)),
            }
        }
    };

    let shops = types.iter().filter_map(|t| Some((t.kind, t.shop.clone()?))).collect::<Vec<_>>();
    // A browser can't point at a bad field in a closed section: it would
    // refuse to save and say nothing.
    let sections: Vec<_> = shops.iter().map(|_| NodeRef::<html::Details>::new()).collect();
    let show_bad_field = {
        let sections = sections.clone();
        move |_| {
            #[cfg(feature = "hydrate")]
            for section in sections.iter().filter_map(|section| section.get_untracked()) {
                if matches!(section.query_selector(":invalid"), Ok(Some(_))) {
                    section.set_open(true);
                }
            }
            #[cfg(not(feature = "hydrate"))]
            let _ = &sections;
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
                    {types.iter().map(|t| view! {
                        <NumberSetting field=t.limit.clone() setup=setup min=1 max=MAX_HAND_LIMIT placeholder=t.no_limit() />
                    }).collect_view()}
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
                    {types.iter().filter_map(|t| t.starting.clone()).map(|field| view! {
                        <NumberSetting field=field setup=setup max=MAX_HAND_LIMIT />
                    }).collect_view()}
                    {types.iter().filter_map(|t| t.fee.clone()).map(|field| view! {
                        <NumberSetting field=field setup=setup min=-1 show=fee_text />
                    }).collect_view()}
                </div>
                <p class="text-xs text-slate-400">
                    {if setup {
                        "Rewards can exceed hand limits. Set a discard fee to 0 for free discards or −1 to disable them."
                    } else {
                        "Rewards can exceed hand limits."
                    }}
                </p>
                {shops.into_iter().zip(sections).map(|((kind, shop), section)| view! {
                    <details class="space-y-3" node_ref=section>
                        <summary class="disclosure">{format!("{} Shop", kind.name)}</summary>
                        <OddsSteps kind=kind rows=shop.steps.value setup=setup />
                        <p class="text-xs text-slate-400" hidden=!setup>
                            "The lowest spend is the minimum. Odds change evenly between steps and stay the same after the last one."
                        </p>
                        <div class="grid grid-cols-2 gap-3 sm:grid-cols-4">
                            <NumberSetting field=shop.spread setup=setup decimal=true />
                        </div>
                        <p class="text-xs text-slate-400" hidden=!setup>
                            "How far a draw can stray from its rarity. Higher gives more surprises."
                        </p>
                    </details>
                }).collect_view()}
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
    fn odds_read_back_as_they_were_typed() {
        let curses = CardKind::first(|kind| kind.is_mystery()).unwrap();
        let steps = curses.odds.clone().unwrap().steps;
        let mut rows: Vec<_> = steps.iter().map(step_text).collect();
        assert_eq!(rows[0], ["50", "20", "40"]);
        assert_eq!(read_steps(&rows), Ok(steps));
        // 0.07 × 100 has float noise, which neither shows nor sticks.
        let odd = MysteryStep {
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
