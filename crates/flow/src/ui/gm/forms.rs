//! The forms in a team's sheet. Each acts on the one team the sheet is open
//! for, and keeps its inputs mounted while the live rows refresh.
use leptos::prelude::*;
use ui_kit::{alert, error_note};

use super::gm_words;
use crate::{
    api::{ledger::AdminAdjustTeamLedger, timers::AdminCreateTimedEffect},
    duration::parse_minutes,
    events::FlowEvent,
    live::use_live_events,
    model::{LedgerAdjustment, LedgerCurrency},
    ui::screens::{screens, Screens},
};

/// Adds to or takes from the team's cash or score.
#[component]
pub fn AdjustForm(game_id: i64, team_id: i64) -> impl IntoView {
    let live = use_live_events();
    let action = ServerAction::<AdminAdjustTeamLedger>::new();
    live.after_write(action.value(), FlowEvent::ScoresChanged { game_id });
    let pending = action.pending();
    let game = StoredValue::new(screens());
    let words = gm_words();
    let currency = RwSignal::new(LedgerCurrency::Cash);
    let amount = RwSignal::new(String::new());
    let reason = RwSignal::new(String::new());
    let error = RwSignal::new(None::<String>);
    Effect::new(move |_| {
        if matches!(action.value().get(), Some(Ok(_))) {
            amount.set(String::new());
            reason.set(String::new());
        }
    });
    let size = move || {
        let text = amount.get();
        match currency.get() {
            LedgerCurrency::Cash => text.trim().parse::<i64>().ok().filter(|n| *n > 0),
            LedgerCurrency::Score => game.with_value(|game| game.read_score(&text)).filter(|n| *n > 0),
        }
    };
    let apply = move |sign: i64| {
        let Some(size) = size() else {
            error.set(Some(match currency.get_untracked() {
                LedgerCurrency::Cash => "Enter a whole number of dollars.".into(),
                LedgerCurrency::Score => words.score_wrong.into(),
            }));
            return;
        };
        error.set(None);
        action.dispatch(AdminAdjustTeamLedger {
            game_id,
            team_id,
            currency: currency.get_untracked(),
            delta: sign * size,
            reason: reason.get_untracked(),
        });
    };
    let clear = move || {
        action.value().set(None);
        error.set(None);
    };
    let ready = move || !pending.get() && size().is_some() && reason.with(|r| !r.trim().is_empty());
    let choice = move |c: LedgerCurrency, label: String| view! {
        <button type="button" role="radio" aria-checked=move || (currency.get() == c).to_string()
            class=move || if currency.get() == c { "tab-active" } else { "tab" }
            on:click=move |_| { currency.set(c); clear(); }>{label}</button>
    };

    view! {
        <form class="space-y-3" on:submit=|ev| ev.prevent_default()>
            <div role="radiogroup" aria-label="Balance" class="tab-bar">
                {choice(LedgerCurrency::Cash, "Cash".to_string())}
                {choice(LedgerCurrency::Score, capitalised(game.with_value(|game| game.words()).score))}
            </div>
            <div class="form-grid">
                <label class="field-label">
                    {move || if currency.get() == LedgerCurrency::Cash { "Dollars" } else { words.score_unit }}
                    <input type="text" class="input font-mono"
                        inputmode=move || if currency.get() == LedgerCurrency::Cash { "numeric" } else { "decimal" }
                        placeholder=move || if currency.get() == LedgerCurrency::Cash { "e.g. 50" } else { words.score_example }
                        prop:value=amount on:input=move |ev| { clear(); amount.set(event_target_value(&ev)); } />
                </label>
                <label class="field-label">
                    "Reason"
                    <input type="text" class="input" placeholder=words.reason
                        prop:value=reason on:input=move |ev| { clear(); reason.set(event_target_value(&ev)); } />
                </label>
            </div>
            {move || error.get().map(alert)}
            {move || action.value().get().map(|result| match result {
                Ok(adj) => view! { <p class="alert-success" role="status">{adjustment_message(adj, &*screens())}</p> }.into_any(),
                Err(e) => error_note(&e),
            })}
            <div class="grid grid-cols-2 gap-2">
                <button type="button" class="btn-primary" disabled=move || !ready() on:click=move |_| apply(1)>"Add"</button>
                <button type="button" class="btn-danger" disabled=move || !ready() on:click=move |_| apply(-1)>"Take away"</button>
            </div>
        </form>
    }
}

/// Starts a timer on the team, for something the rules don't run themselves.
#[component]
pub fn TimerForm(
    game_id: i64,
    team_id: i64,
    /// The other teams, which it can come from.
    others: Signal<Vec<(i64, String)>>,
) -> impl IntoView {
    let live = use_live_events();
    let action = ServerAction::<AdminCreateTimedEffect>::new();
    live.after_write(action.value(), FlowEvent::EffectsChanged { game_id });
    let pending = action.pending();
    let words = gm_words();
    let kind = RwSignal::new(words.timer_kinds.first().map_or("other", |(kind, _)| kind));
    let label = RwSignal::new(String::new());
    let duration = RwSignal::new("3".to_string());
    let source = RwSignal::new(None::<i64>);
    let instructions = RwSignal::new(String::new());
    let consequence = RwSignal::new(String::new());
    Effect::new(move |_| {
        if matches!(action.value().get(), Some(Ok(_))) {
            label.set(String::new());
            instructions.set(String::new());
            consequence.set(String::new());
        }
    });
    let secs = move || parse_minutes(&duration.get()).filter(|s| (1..=86_400).contains(s));
    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let Some(duration_secs) = secs() else { return };
        let optional = |text: RwSignal<String>| Some(text.get_untracked()).filter(|t| !t.trim().is_empty());
        action.dispatch(AdminCreateTimedEffect {
            game_id,
            kind: kind.get_untracked().into(),
            label: label.get_untracked(),
            instructions: optional(instructions),
            consequence: optional(consequence),
            target_team_id: Some(team_id),
            source_team_id: source.get_untracked(),
            duration_secs,
        });
    };

    view! {
        <form class="space-y-3" on:submit=submit on:input=move |_| action.value().set(None)>
            <div role="radiogroup" aria-label="Effect type" class="tab-bar">
                {words.timer_kinds.iter().map(|&(k, text)| view! {
                    <button type="button" role="radio" aria-checked=move || (kind.get() == k).to_string()
                        class=move || if kind.get() == k { "tab-active" } else { "tab" }
                        on:click=move |_| kind.set(k)>{text}</button>
                }).collect_view()}
            </div>
            <div class="form-grid">
                <label class="field-label">
                    "Name"
                    <input type="text" required class="input" placeholder=words.timer_name
                        prop:value=label on:input=move |ev| label.set(event_target_value(&ev)) />
                </label>
                <label class="field-label">
                    "Minutes"
                    <input type="text" inputmode="decimal" required class="input font-mono" placeholder="e.g. 3 or 1:30"
                        prop:value=duration on:input=move |ev| duration.set(event_target_value(&ev)) />
                </label>
                <label class="field-label">
                    {words.timer_by}
                    <select class="input" on:change=move |ev| source.set(event_target_value(&ev).parse().ok())>
                        <option value="">"Gamemaster"</option>
                        <For each=move || others.get() key=|(id, _)| *id let:team>
                            <option value=team.0.to_string()>{team.1}</option>
                        </For>
                    </select>
                </label>
                <label class="field-label">
                    "What they must do (optional)"
                    <textarea rows="2" class="input" placeholder=words.timer_rule
                        prop:value=instructions on:input=move |ev| instructions.set(event_target_value(&ev)) />
                </label>
                <label class="field-label">
                    "If they break it (optional)"
                    <textarea rows="2" class="input" placeholder=words.timer_broken
                        prop:value=consequence on:input=move |ev| consequence.set(event_target_value(&ev)) />
                </label>
            </div>
            <p class="field-hint">{words.timer_hint}</p>
            {move || action.value().get().map(|result| match result {
                Ok(_) => view! { <p class="alert-success" role="status">"Timer started. It's in the Log."</p> }.into_any(),
                Err(e) => error_note(&e),
            })}
            <div class="form-actions">
                <button type="submit" class="btn-primary"
                    disabled=move || pending.get() || secs().is_none() || label.with(|l| l.trim().is_empty())>
                    {move || if pending.get() { "Starting…" } else { "Start timer" }}
                </button>
            </div>
        </form>
    }
}

/// What the Gamemaster sees after an adjustment, including when the rules
/// capped it because a score can't go below 0.
fn adjustment_message(adj: LedgerAdjustment, game: &dyn Screens) -> String {
    let what = |n: i64| match adj.currency {
        LedgerCurrency::Cash => format!("${}", n.abs()),
        LedgerCurrency::Score => game.score(n.abs()),
    };
    if adj.applied == adj.requested {
        let verb = if adj.applied > 0 { "Added" } else { "Took away" };
        format!("{verb} {}.", what(adj.applied))
    } else if adj.applied == 0 {
        format!("No {} taken: the team's score is already 0.", game.words().score)
    } else {
        format!("Only {} taken: a score can't go below 0.", game.score(adj.applied.abs()))
    }
}

/// `word` as the start of a sentence.
fn capitalised(word: &str) -> String {
    let mut letters = word.chars();
    letters.next().map_or_else(String::new, |first| first.to_uppercase().chain(letters).collect())
}
