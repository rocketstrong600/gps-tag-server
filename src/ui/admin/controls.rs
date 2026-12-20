//! The forms in a team's sheet. Each acts on the one team the sheet is open
//! for, and keeps its inputs mounted while the live rows refresh.
use leptos::prelude::*;

use crate::{
    api::{
        comms::{
            admin_team_messages, AdminMessageTeam, AdminRetryComms, TEAM_MESSAGE_MAX,
            TEAM_MESSAGE_PREFIX,
        },
        effects::AdminCreateTimedEffect,
        ledger::AdminAdjustTeamLedger,
        teams::get_admin_roster,
    },
    models::{CommsStatus, LedgerAdjustment, LedgerCurrency, ServerEvent, TimedEffectKind},
    ui::{
        error_text,
        events::{use_live_events, Feed},
    },
};

/// Reads "5" as five minutes, "1.5" as a minute and a half, and "1:30" as
/// minutes and seconds. Phone keypads have no minus sign, so it's never
/// negative: the buttons say which way the time goes.
pub fn parse_minutes(text: &str) -> Option<i64> {
    let text = text.trim();
    let secs = match text.split_once(':') {
        Some((m, s)) => {
            let s: i64 = s.parse().ok().filter(|s| (0..60).contains(s))?;
            m.parse::<i64>().ok()?.checked_mul(60)?.checked_add(s)?
        }
        None => {
            let minutes: f64 = text.parse().ok().filter(|m: &f64| m.is_finite())?;
            (minutes * 60.0).round() as i64
        }
    };
    (secs > 0).then_some(secs)
}

/// Texts the team's confirmed phones and lists what was sent to them.
#[component]
pub fn MessageForm(game_id: i64, team_id: i64) -> impl IntoView {
    let live = use_live_events();
    let send = ServerAction::<AdminMessageTeam>::new();
    let retry = ServerAction::<AdminRetryComms>::new();
    live.after_write(send.value(), ServerEvent::CommsChanged);
    live.after_write(retry.value(), ServerEvent::CommsChanged);
    let roster = Resource::new(move || live.version(Feed::Roster(game_id)), move |_| get_admin_roster(game_id));
    let history = Resource::new(
        move || live.version(Feed::Comms),
        move |_| admin_team_messages(game_id, team_id),
    );
    // Who gets it, and who doesn't because their number isn't confirmed.
    let recipients = Memo::new(move |_| {
        roster.with(|r| match r {
            Some(Ok(roster)) => roster
                .players
                .iter()
                .filter(|p| p.team_id == Some(team_id))
                .map(|p| (p.player_name.clone(), p.number_confirmed))
                .collect::<Vec<_>>(),
            _ => Vec::new(),
        })
    });
    let phones = move || recipients.with(|r| r.iter().filter(|r| r.1).count());
    let text = RwSignal::new(String::new());
    let length = move || text.with(|t| t.trim().chars().count());
    Effect::new(move |_| {
        if matches!(send.value().get(), Some(Ok(_))) {
            text.set(String::new());
        }
    });
    let pending = send.pending();
    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        send.dispatch(AdminMessageTeam { game_id, team_id, text: text.get_untracked() });
    };

    view! {
        <form class="space-y-3" on:submit=submit>
            <p class="meta-text">{move || {
                let (to, unconfirmed): (Vec<_>, Vec<_>) = recipients.get().into_iter().partition(|r| r.1);
                let names = |list: Vec<(String, bool)>| list.into_iter().map(|r| r.0).collect::<Vec<_>>().join(", ");
                let mut line = if to.is_empty() {
                    "No one on this team has a confirmed phone yet.".to_string()
                } else {
                    format!("To {}.", names(to))
                };
                if !unconfirmed.is_empty() {
                    line.push_str(&format!(" Not confirmed, so not texted: {}.", names(unconfirmed)));
                }
                line
            }}</p>
            <label class="field-label">
                "Text message"
                <textarea rows="3" class="input" required maxlength=TEAM_MESSAGE_MAX.to_string()
                    placeholder="e.g. Head back to the station by 4:30."
                    prop:value=text
                    on:input=move |ev| {
                        send.value().set(None);
                        text.set(event_target_value(&ev));
                    } />
                <span class="field-hint">{move || format!(
                    "Sent by SMS from the Box's SIM, starting “{}”. {}/{TEAM_MESSAGE_MAX}",
                    TEAM_MESSAGE_PREFIX.trim_end(), length()
                )}</span>
            </label>
            {move || send.value().get().map(|result| match result {
                Ok(n) => view! { <p class="alert-success" role="status">{plural(n as usize, "text", "texts") + " queued."}</p> }.into_any(),
                Err(e) => view! { <p class="alert-error" role="alert">{error_text(&e)}</p> }.into_any(),
            })}
            <div class="form-actions">
                <button type="submit" class="btn-primary"
                    disabled=move || pending.get() || length() == 0 || phones() == 0>
                    {move || if pending.get() {
                        "Queueing…".to_string()
                    } else {
                        format!("Text {}", plural(phones(), "phone", "phones"))
                    }}
                </button>
            </div>
        </form>
        <div class="divider space-y-2 pt-4">
            <p class="field-label">"Sent to this team"</p>
            <Transition fallback=|| view! { <p class="loading-text">"Loading…"</p> }>
                {move || history.get().map(|result| match result {
                    Ok(list) if list.is_empty() => view! { <p class="empty-state">"Nothing sent yet."</p> }.into_any(),
                    Ok(list) => view! {
                        <ul class="space-y-2">
                            {list.into_iter().map(|message| view! {
                                <li class="panel-row block space-y-1.5 py-2.5">
                                    <p class="text-sm text-slate-100 whitespace-pre-line">
                                        {message.body.strip_prefix(TEAM_MESSAGE_PREFIX).unwrap_or(&message.body).to_string()}
                                    </p>
                                    <div class="flex flex-wrap items-center gap-1.5">
                                        {message.recipients.into_iter().map(|r| {
                                            let (class, label) = match r.status {
                                                CommsStatus::Pending => ("badge-muted", "waiting"),
                                                CommsStatus::Sending => ("badge-amber", "sending"),
                                                CommsStatus::Sent => ("badge-emerald", "sent"),
                                                CommsStatus::Failed => ("badge-rose", "failed"),
                                            };
                                            let failed = r.status == CommsStatus::Failed;
                                            let id = r.comms_id;
                                            view! {
                                                <span class=class title=r.last_error.unwrap_or_default()>
                                                    {format!("{} · {label}", r.player_name)}
                                                </span>
                                                {failed.then(|| view! {
                                                    <button type="button" class="btn-ghost py-0.5 text-xs" disabled=retry.pending()
                                                        on:click=move |_| { retry.dispatch(AdminRetryComms { id }); }>"Retry"</button>
                                                })}
                                            }
                                        }).collect_view()}
                                    </div>
                                </li>
                            }).collect_view()}
                        </ul>
                    }.into_any(),
                    Err(e) => view! { <p class="alert-error">{error_text(&e)}</p> }.into_any(),
                })}
            </Transition>
        </div>
    }
}

/// Adds to or takes from the team's cash or time.
#[component]
pub fn AdjustForm(game_id: i64, team_id: i64) -> impl IntoView {
    let live = use_live_events();
    let action = ServerAction::<AdminAdjustTeamLedger>::new();
    live.after_write(action.value(), ServerEvent::ScoresChanged { game_id });
    let pending = action.pending();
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
            LedgerCurrency::TimeSecs => parse_minutes(&text),
        }
    };
    let apply = move |sign: i64| {
        let Some(size) = size() else {
            error.set(Some(match currency.get_untracked() {
                LedgerCurrency::Cash => "Enter a whole number of dollars.".into(),
                LedgerCurrency::TimeSecs => "Enter minutes, like 5 or 1:30.".into(),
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
    let choice = move |c: LedgerCurrency, label: &'static str| view! {
        <button type="button" role="radio" aria-checked=move || (currency.get() == c).to_string()
            class=move || if currency.get() == c { "tab-active" } else { "tab" }
            on:click=move |_| { currency.set(c); clear(); }>{label}</button>
    };

    view! {
        <form class="space-y-3" on:submit=|ev| ev.prevent_default()>
            <div role="radiogroup" aria-label="Balance" class="tab-bar">
                {choice(LedgerCurrency::Cash, "Cash")}
                {choice(LedgerCurrency::TimeSecs, "Time")}
            </div>
            <div class="form-grid">
                <label class="field-label">
                    {move || if currency.get() == LedgerCurrency::Cash { "Dollars" } else { "Minutes" }}
                    <input type="text" class="input font-mono"
                        inputmode=move || if currency.get() == LedgerCurrency::Cash { "numeric" } else { "decimal" }
                        placeholder=move || if currency.get() == LedgerCurrency::Cash { "e.g. 50" } else { "e.g. 5 or 1:30" }
                        prop:value=amount on:input=move |ev| { clear(); amount.set(event_target_value(&ev)); } />
                </label>
                <label class="field-label">
                    "Reason"
                    <input type="text" class="input" placeholder="e.g. Challenge reward"
                        prop:value=reason on:input=move |ev| { clear(); reason.set(event_target_value(&ev)); } />
                </label>
            </div>
            {move || error.get().map(|e| view! { <p class="alert-error" role="alert">{e}</p> })}
            {move || action.value().get().map(|result| match result {
                Ok(adj) => view! { <p class="alert-success" role="status">{adjustment_message(adj)}</p> }.into_any(),
                Err(e) => view! { <p class="alert-error" role="alert">{error_text(&e)}</p> }.into_any(),
            })}
            <div class="grid grid-cols-2 gap-2">
                <button type="button" class="btn-primary" disabled=move || !ready() on:click=move |_| apply(1)>"Add"</button>
                <button type="button" class="btn-danger" disabled=move || !ready() on:click=move |_| apply(-1)>"Take away"</button>
            </div>
        </form>
    }
}

/// Starts a timer on the team: a curse or power-up the cards don't run, or a
/// house rule.
#[component]
pub fn TimerForm(
    game_id: i64,
    team_id: i64,
    /// The other teams, which can be named as the caster.
    others: Signal<Vec<(i64, String)>>,
) -> impl IntoView {
    let live = use_live_events();
    let action = ServerAction::<AdminCreateTimedEffect>::new();
    live.after_write(action.value(), ServerEvent::EffectsChanged { game_id });
    let pending = action.pending();
    let kind = RwSignal::new(TimedEffectKind::Curse);
    let label = RwSignal::new(String::new());
    let duration = RwSignal::new("3".to_string());
    let caster = RwSignal::new(None::<i64>);
    let instructions = RwSignal::new(String::new());
    let consequence = RwSignal::new(String::new());
    Effect::new(move |_| {
        if matches!(action.value().get(), Some(Ok(_))) {
            label.set(String::new());
            instructions.set(String::new());
            consequence.set(String::new());
        }
    });
    let secs = move || parse_minutes(&duration.get()).filter(|s| *s <= 86_400);
    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let Some(duration_secs) = secs() else { return };
        let optional = |text: RwSignal<String>| Some(text.get_untracked()).filter(|t| !t.trim().is_empty());
        action.dispatch(AdminCreateTimedEffect {
            game_id,
            kind: kind.get_untracked(),
            label: label.get_untracked(),
            instructions: optional(instructions),
            consequence: optional(consequence),
            channel_key: None,
            target_team_id: Some(team_id),
            source_team_id: caster.get_untracked(),
            duration_secs,
        });
    };
    let kinds = [
        (TimedEffectKind::Curse, "Curse"),
        (TimedEffectKind::Powerup, "Power-up"),
        (TimedEffectKind::Other, "Other"),
    ];

    view! {
        <form class="space-y-3" on:submit=submit on:input=move |_| action.value().set(None)>
            <div role="radiogroup" aria-label="Effect type" class="tab-bar">
                {kinds.into_iter().map(|(k, text)| view! {
                    <button type="button" role="radio" aria-checked=move || (kind.get() == k).to_string()
                        class=move || if kind.get() == k { "tab-active" } else { "tab" }
                        on:click=move |_| kind.set(k)>{text}</button>
                }).collect_view()}
            </div>
            <div class="form-grid">
                <label class="field-label">
                    "Name"
                    <input type="text" required class="input" placeholder="e.g. Fragile Box"
                        prop:value=label on:input=move |ev| label.set(event_target_value(&ev)) />
                </label>
                <label class="field-label">
                    "Minutes"
                    <input type="text" inputmode="decimal" required class="input font-mono" placeholder="e.g. 3 or 1:30"
                        prop:value=duration on:input=move |ev| duration.set(event_target_value(&ev)) />
                </label>
                <label class="field-label">
                    "Cast by"
                    <select class="input" on:change=move |ev| caster.set(event_target_value(&ev).parse().ok())>
                        <option value="">"Gamemaster"</option>
                        <For each=move || others.get() key=|(id, _)| *id let:team>
                            <option value=team.0.to_string()>{team.1}</option>
                        </For>
                    </select>
                </label>
                <label class="field-label">
                    "What they must do (optional)"
                    <textarea rows="2" class="input" placeholder="e.g. Walk only while carrying The Box."
                        prop:value=instructions on:input=move |ev| instructions.set(event_target_value(&ev)) />
                </label>
                <label class="field-label">
                    "If they break it (optional)"
                    <textarea rows="2" class="input" placeholder="e.g. Lose a minute for running."
                        prop:value=consequence on:input=move |ev| consequence.set(event_target_value(&ev)) />
                </label>
            </div>
            <p class="field-hint">"Apply any penalty by hand, from Cash & time. Only the game's tag immunity blocks claims."</p>
            {move || action.value().get().map(|result| match result {
                Ok(_) => view! { <p class="alert-success" role="status">"Timer started. It's in the Log."</p> }.into_any(),
                Err(e) => view! { <p class="alert-error" role="alert">{error_text(&e)}</p> }.into_any(),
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

pub fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// What the Gamemaster sees after an adjustment, including when "no time debt" capped it.
fn adjustment_message(adj: LedgerAdjustment) -> String {
    let mmss = |s: i64| format!("{}:{:02}", s.abs() / 60, s.abs() % 60);
    let what = |n: i64| match adj.currency {
        LedgerCurrency::Cash => format!("${}", n.abs()),
        LedgerCurrency::TimeSecs => mmss(n),
    };
    if adj.applied == adj.requested {
        let verb = if adj.applied > 0 { "Added" } else { "Took away" };
        format!("{verb} {}.", what(adj.applied))
    } else if adj.applied == 0 {
        "No time taken: the team's score is already 0.".to_string()
    } else {
        format!("Only {} taken: a score can't go below 0.", mmss(adj.applied))
    }
}

#[cfg(test)]
mod tests {
    use super::parse_minutes;

    #[test]
    fn minutes_read_as_whole_decimal_or_clock() {
        assert_eq!(parse_minutes("5"), Some(300));
        assert_eq!(parse_minutes(" 1.5 "), Some(90));
        assert_eq!(parse_minutes("1:30"), Some(90));
        assert_eq!(parse_minutes("0:45"), Some(45));
        for bad in ["", "0", "-2", "1:75", "abc", "1:", "inf"] {
            assert_eq!(parse_minutes(bad), None, "{bad:?}");
        }
    }
}
