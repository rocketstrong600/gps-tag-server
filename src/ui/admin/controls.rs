//! Manual game controls. Keep form inputs mounted while the live rows refresh.
use leptos::prelude::*;

use crate::{
    api::{effects::AdminCreateTimedEffect, ledger::AdminAdjustTeamLedger},
    models::LedgerAdjustment,
};

pub type TeamOptions = Signal<Vec<(i64, String)>>;

#[component]
fn TeamSelect(
    teams: TeamOptions,
    name: &'static str,
    label: &'static str,
    #[prop(into)] empty: Signal<String>,
    #[prop(into, default = Signal::stored(false))] required: Signal<bool>,
) -> impl IntoView {
    view! {
        <label class="field-label">
            {label}
            <select class="input" name=name required=required>
                <option value="">{empty}</option>
                <For each=move || teams.get() key=|(id, _)| *id let:team>
                    <option value=team.0.to_string()>{team.1}</option>
                </For>
            </select>
        </label>
    }
}

#[component]
pub fn AdjustmentForm(
    game_id: i64,
    teams: TeamOptions,
    action: ServerAction<AdminAdjustTeamLedger>,
) -> impl IntoView {
    let pending = action.pending();
    let amount = RwSignal::new(String::new());
    let reason = RwSignal::new(String::new());
    Effect::new(move |_| {
        if matches!(action.value().get(), Some(Ok(_))) {
            amount.set(String::new());
            reason.set(String::new());
        }
    });

    view! {
        <ActionForm action=action attr:class="divider pt-4 space-y-3">
            <input type="hidden" name="game_id" value=game_id.to_string() />
            <fieldset disabled=pending on:input=move |_| action.value().set(None)>
                <legend class="field-label mb-3">"Adjust cash or time"</legend>
                <div class="form-grid">
                    <TeamSelect teams=teams name="team_id" label="Team" empty="Select a team".to_string() required=true />
                    <label class="field-label">
                        "Balance"
                        <select name="currency" class="input">
                            <option value="cash">"Cash ($)"</option>
                            <option value="time_secs">"Time (seconds)"</option>
                        </select>
                    </label>
                    <label class="field-label">
                        "Amount"
                        <input
                            type="number" name="delta" step="1" required
                            class="input font-mono" placeholder="e.g. 50 or -120"
                            prop:value=amount on:input=move |ev| amount.set(event_target_value(&ev))
                            aria-describedby="amount-hint"
                        />
                        <span class="field-hint" id="amount-hint">"Use a negative number to deduct."</span>
                    </label>
                    <label class="field-label">
                        "Reason"
                        <input
                            type="text" name="reason" required class="input" placeholder="e.g. Challenge reward"
                            prop:value=reason on:input=move |ev| reason.set(event_target_value(&ev))
                        />
                    </label>
                </div>
            </fieldset>
            {move || action.value().get().map(|result| match result {
                Ok(adj) => view! { <p class="alert-success" role="status">{adjustment_message(adj)}</p> }.into_any(),
                Err(e) => view! { <p class="alert-error" role="alert">{e.to_string()}</p> }.into_any(),
            })}
            <div class="form-actions">
                <button type="submit" disabled=pending class="btn-secondary">
                    {move || if pending.get() { "Saving…" } else { "Apply adjustment" }}
                </button>
            </div>
        </ActionForm>
    }
}

#[component]
pub fn TimerForm(
    game_id: i64,
    teams: TeamOptions,
    action: ServerAction<AdminCreateTimedEffect>,
) -> impl IntoView {
    let pending = action.pending();
    let label = RwSignal::new(String::new());
    let instructions = RwSignal::new(String::new());
    let consequence = RwSignal::new(String::new());
    let curse = RwSignal::new(true);
    Effect::new(move |_| {
        if matches!(action.value().get(), Some(Ok(_))) {
            label.set(String::new());
            instructions.set(String::new());
            consequence.set(String::new());
        }
    });

    view! {
        <ActionForm action=action attr:class="divider pt-4 space-y-3">
            <input type="hidden" name="game_id" value=game_id.to_string() />
            <fieldset disabled=pending on:input=move |_| action.value().set(None)>
                <legend class="field-label mb-3">"Start a manual timer"</legend>
                <div class="form-grid">
                    <label class="field-label">
                        "Effect type"
                        <select name="kind" class="input" on:change=move |e| curse.set(event_target_value(&e) == "curse")>
                            <option value="curse">"Curse"</option>
                            <option value="powerup">"Power-Up"</option>
                            <option value="channel_cooldown">"Cooldown"</option>
                            <option value="other">"Other"</option>
                        </select>
                    </label>
                    <label class="field-label">
                        "Duration (seconds)"
                        <input type="number" name="duration_secs" min="1" max="86400" step="1"
                            required value="180" class="input font-mono" />
                    </label>
                    <label class="field-label">
                        "Effect name"
                        <input type="text" name="label" required class="input" placeholder="e.g. Fragile Box"
                            prop:value=label on:input=move |ev| label.set(event_target_value(&ev)) />
                    </label>
                    <label class="field-label">
                        "Channel (optional)"
                        <input type="text" name="channel_key" class="input font-mono" placeholder="e.g. box_movement" />
                    </label>
                    <TeamSelect teams=teams name="target_team_id" label="Target" required=curse
                        empty=Signal::derive(move || if curse.get() { "Select a team".to_string() } else { "All teams".to_string() }) />
                    <TeamSelect teams=teams name="source_team_id" label="Caster" empty="Gamemaster".to_string() />
                    <label class="field-label">
                        "Instructions (optional)"
                        <textarea name="instructions" rows="2" class="input" placeholder="e.g. Walk only while carrying The Box."
                            prop:value=instructions on:input=move |ev| instructions.set(event_target_value(&ev)) />
                    </label>
                    <label class="field-label">
                        "Consequence (optional)"
                        <textarea name="consequence" rows="2" class="input" placeholder="e.g. Lose 60 seconds for running."
                            prop:value=consequence on:input=move |ev| consequence.set(event_target_value(&ev)) />
                    </label>
                </div>
                <p class="field-hint">"Apply any penalties manually. Only the game’s tag immunity blocks claims."</p>
            </fieldset>
            {move || action.value().get().map(|result| match result {
                Ok(_) => view! { <p class="alert-success" role="status">"Timer added."</p> }.into_any(),
                Err(e) => view! { <p class="alert-error" role="alert">{e.to_string()}</p> }.into_any(),
            })}
            <div class="form-actions">
                <button type="submit" disabled=pending class="btn-secondary">
                    {move || if pending.get() { "Starting…" } else { "Start timer" }}
                </button>
            </div>
        </ActionForm>
    }
}

/// What the Gamemaster sees after an adjustment, including when "no time debt" capped it.
fn adjustment_message(adj: LedgerAdjustment) -> String {
    let mmss = |s: i64| format!("{}:{:02}", s.abs() / 60, s.abs() % 60);
    if adj.applied == adj.requested {
        "Adjustment saved.".to_string()
    } else if adj.applied == 0 {
        "No time taken: the team's score is already 0.".to_string()
    } else {
        format!(
            "Only {} taken: a score can't go below 0.",
            mmss(adj.applied)
        )
    }
}
