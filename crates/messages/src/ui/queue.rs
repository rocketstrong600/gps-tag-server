use flow::{duration::ago, live::use_live_events, ui::server_clock};
use leptos::prelude::*;
use ui_kit::{error_note, failure};

use crate::{
    api::{admin_list_audio_clips, admin_list_comms, AdminPlaceCall, AdminRetryComms, AdminSendSms},
    events::{MessageEvent, MessageFeed},
    model::{Channel, Entry, Status, CODE_NOT_NEEDED},
};

/// Send a text or a call to any number, and see how the newest ones went.
#[component]
pub fn QueuePanel(
    /// Whose number they come from, such as "the office phone".
    from: &'static str,
) -> impl IntoView {
    let live = use_live_events();
    let send_sms = ServerAction::<AdminSendSms>::new();
    let place_call = ServerAction::<AdminPlaceCall>::new();
    let retry = ServerAction::<AdminRetryComms>::new();
    let show_call = RwSignal::new(false);

    live.after_write(send_sms.value(), MessageEvent::CommsChanged);
    live.after_write(place_call.value(), MessageEvent::CommsChanged);
    live.after_write(retry.value(), MessageEvent::CommsChanged);
    let recent = Resource::new(move || live.version(MessageFeed::Comms), |_| admin_list_comms());
    let clock = server_clock();
    Effect::new(move |_| {
        if let Some(now) = recent.with(|r| r.as_ref()?.as_ref().ok().map(|list| list.now)) {
            clock.sync(now);
        }
    });
    let clips = Resource::new(|| (), |_| admin_list_audio_clips());

    view! {
        <section class="card space-y-5">
            <div class="flex flex-wrap items-center justify-between gap-2">
                <div>
                    <h2 class="section-title">"Texts and calls"</h2>
                    <p class="section-subtitle">{format!("Sent from {from}.")}</p>
                </div>
                <div class="tab-bar w-auto">
                    <button
                        type="button"
                        class=move || if !show_call.get() { "tab-active px-3 py-1 text-xs" } else { "tab px-3 py-1 text-xs" }
                        on:click=move |_| show_call.set(false)
                    >
                        "Text"
                    </button>
                    <button
                        type="button"
                        class=move || if show_call.get() { "tab-active px-3 py-1 text-xs" } else { "tab px-3 py-1 text-xs" }
                        on:click=move |_| show_call.set(true)
                    >
                        "Call"
                    </button>
                </div>
            </div>

            {move || {
                if !show_call.get() {
                    view! {
                        <ActionForm action=send_sms attr:class="space-y-3">
                            <div class="form-grid">
                                <label class="field-label">
                                    "Phone number"
                                    <input
                                        type="tel"
                                        name="to_number"
                                        required
                                        placeholder="0412 345 678"
                                        class="input font-mono"
                                    />
                                </label>
                                <label class="field-label">
                                    "Message"
                                    <input
                                        type="text"
                                        name="text"
                                        required
                                        placeholder="e.g. Head back to the station by 4:30."
                                        class="input"
                                    />
                                </label>
                            </div>
                            {move || match send_sms.value().get() {
                                Some(Ok(_)) => view! {
                                    <p class="alert-success" role="status">"Sending the text."</p>
                                }
                                .into_any(),
                                Some(Err(e)) => error_note(&e),
                                None => ().into_any(),
                            }}
                            <div class="form-actions">
                                <button type="submit" disabled=send_sms.pending() class="btn-secondary">
                                    {move || if send_sms.pending().get() { "Sending…" } else { "Send text" }}
                                </button>
                            </div>
                        </ActionForm>
                    }
                    .into_any()
                } else {
                    view! {
                        <Transition fallback=|| view! { <p class="loading-text">"Loading voice clips…"</p> }>
                            {move || {
                                let available = clips
                                    .get()
                                    .and_then(|r| r.ok())
                                    .unwrap_or_default();

                                let no_clips = available.is_empty();
                                view! {
                                    <ActionForm action=place_call attr:class="space-y-3">
                                        <div class="form-grid">
                                            <label class="field-label">
                                                "Phone number"
                                                <input
                                                    type="tel"
                                                    name="to_number"
                                                    required
                                                    placeholder="0412 345 678"
                                                    class="input font-mono"
                                                />
                                            </label>
                                            <label class="field-label">
                                                "Voice clip"
                                                <select name="clip_name" required disabled=no_clips class="input">
                                                    {no_clips.then(|| view! {
                                                        <option value="">"No voice clips installed"</option>
                                                    })}
                                                    {available
                                                        .into_iter()
                                                        .map(|clip| {
                                                            let label = clip.trim_end_matches(".wav").to_string();
                                                            view! { <option value=clip>{label}</option> }
                                                        })
                                                        .collect_view()}
                                                </select>
                                            </label>
                                        </div>
                                        <label class="field-label">
                                            "Text to send if nobody answers (optional)"
                                            <input
                                                type="text"
                                                name="fallback_sms"
                                                class="input"
                                            />
                                        </label>
                                        {move || match place_call.value().get() {
                                            Some(Ok(_)) => view! {
                                                <p class="alert-success" role="status">"Making the call."</p>
                                            }
                                            .into_any(),
                                            Some(Err(e)) => error_note(&e),
                                            None => ().into_any(),
                                        }}
                                        <div class="form-actions">
                                            <button type="submit" disabled=move || no_clips || place_call.pending().get() class="btn-secondary">
                                                {move || if place_call.pending().get() { "Calling…" } else { "Call" }}
                                            </button>
                                        </div>
                                    </ActionForm>
                                }
                            }}
                        </Transition>
                    }
                    .into_any()
                }
            }}

            <div class="divider pt-4 space-y-2">
                <p class="field-label">"Recent"</p>
                {failure(retry.value())}
                <Transition fallback=|| view! { <p class="loading-text">"Loading messages…"</p> }>
                    {move || {
                        recent.get().map(|res| match res {
                            Ok(list) if list.entries.is_empty() => view! {
                                <p class="empty-state">"No texts or calls yet."</p>
                            }
                            .into_any(),
                            Ok(list) => view! {
                                <ul class="space-y-2">
                                    {list.entries
                                        .into_iter()
                                        .map(|entry| view! { <Row entry=entry now=clock.seconds loaded=list.now retry=retry /> })
                                        .collect_view()}
                                </ul>
                            }
                            .into_any(),
                            Err(e) => error_note(&e),
                        })
                    }}
                </Transition>
            </div>
        </section>
    }
}

/// A text or call: who it's to and how it went, then what it said in full.
#[component]
fn Row(
    entry: Entry,
    now: RwSignal<i64>,
    /// The server's time when the list was read, until the clock catches up.
    loaded: i64,
    retry: ServerAction<AdminRetryComms>,
) -> impl IntoView {
    let Entry { item, player_name, team_name } = entry;
    let (id, created_at) = (item.id, item.created_at);
    let dropped = item.last_error.as_deref() == Some(CODE_NOT_NEEDED);
    let (tone, status) = match item.status {
        Status::Failed if dropped => ("badge-muted", "Not needed"),
        Status::Pending => ("badge-muted", "Waiting"),
        Status::Sending => ("badge-amber", "Sending"),
        Status::Sent => ("badge-emerald", "Sent"),
        Status::Failed => ("badge-rose", "Failed"),
    };
    let body = match item.channel {
        Channel::Sms => item.body,
        Channel::Call => format!("Voice clip: {}", item.body),
    };
    let to = match (&player_name, team_name) {
        (Some(_), Some(team)) => Some(format!("{team} · {}", item.to_number)),
        (Some(_), None) => Some(item.to_number.clone()),
        (None, _) => None,
    };
    let can_retry = item.status == Status::Failed && !item.is_verification;
    view! {
        <li class="panel-row flex-wrap items-start gap-2 py-2.5">
            <div class="min-w-0 flex-1 basis-56 space-y-1">
                <div class="flex flex-wrap items-center gap-x-2 gap-y-1">
                    <span class="font-medium text-slate-100">{player_name.unwrap_or(item.to_number)}</span>
                    <span class=tone>{status}</span>
                    <span class="meta-text">{move || ago(now.get().max(loaded) - created_at)}</span>
                </div>
                {to.map(|to| view! { <p class="meta-text">{to}</p> })}
                <p class="whitespace-pre-line text-sm text-slate-300">{body}</p>
                {item.fallback_sms.map(|text| view! {
                    <p class="meta-text">"If nobody answers: "{text}</p>
                })}
                {item.last_error.filter(|_| !dropped).map(|err| view! { <p class="text-xs text-rose-300">{err}</p> })}
            </div>
            {can_retry.then(|| view! {
                <button type="button" disabled=retry.pending() class="btn-ghost shrink-0"
                    on:click=move |_| { retry.dispatch(AdminRetryComms { id }); }>
                    "Try again"
                </button>
            })}
        </li>
    }
}
