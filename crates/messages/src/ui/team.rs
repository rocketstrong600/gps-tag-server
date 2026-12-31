//! The form in a team's sheet that texts the team. It keeps its inputs mounted
//! while the live rows refresh.
use flow::{live::use_live_events, ui::AdminRoster};
use leptos::prelude::*;
use ui_kit::{error_note, plural};

use crate::{
    api::{admin_team_messages, AdminMessageTeam, AdminRetryComms},
    events::{MessageEvent, MessageFeed},
    model::{Status, TEAM_MESSAGE_MAX, TEAM_MESSAGE_PREFIX},
};

/// Texts the team's confirmed phones and lists what was sent to them.
#[component]
pub fn TeamForm(
    game_id: i64,
    team_id: i64,
    /// Whose number they come from, such as "the office phone".
    from: &'static str,
) -> impl IntoView {
    let live = use_live_events();
    let send = ServerAction::<AdminMessageTeam>::new();
    let retry = ServerAction::<AdminRetryComms>::new();
    live.after_write(send.value(), MessageEvent::CommsChanged);
    live.after_write(retry.value(), MessageEvent::CommsChanged);
    let roster = expect_context::<AdminRoster>();
    let history = Resource::new(
        move || live.version(MessageFeed::Comms),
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
                    "Sent from {from}, starting “{}”. {}/{TEAM_MESSAGE_MAX}",
                    TEAM_MESSAGE_PREFIX.trim_end(), length()
                )}</span>
            </label>
            {move || send.value().get().map(|result| match result {
                Ok(n) => view! { <p class="alert-success" role="status">{plural(n as usize, "text", "texts") + " on the way."}</p> }.into_any(),
                Err(e) => error_note(&e),
            })}
            <div class="form-actions">
                <button type="submit" class="btn-primary"
                    disabled=move || pending.get() || length() == 0 || phones() == 0>
                    {move || if pending.get() {
                        "Sending…".to_string()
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
                                                Status::Pending => ("badge-muted", "waiting"),
                                                Status::Sending => ("badge-amber", "sending"),
                                                Status::Sent => ("badge-emerald", "sent"),
                                                Status::Failed => ("badge-rose", "failed"),
                                            };
                                            let failed = r.status == Status::Failed;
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
                    Err(e) => error_note(&e),
                })}
            </Transition>
        </div>
    }
}
