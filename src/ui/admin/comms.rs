use leptos::prelude::*;

use crate::{
    api::comms::{
        admin_list_audio_clips, admin_list_comms, AdminPlaceCall, AdminRetryComms, AdminSendSms,
    },
    models::{CommsChannel, CommsStatus},
    ui::events::{use_live_events, Feed},
};

#[component]
pub fn AdminCommsPanel() -> impl IntoView {
    let live = use_live_events();
    let send_sms = ServerAction::<AdminSendSms>::new();
    let place_call = ServerAction::<AdminPlaceCall>::new();
    let retry = ServerAction::<AdminRetryComms>::new();
    let show_call = RwSignal::new(false);

    use crate::models::ServerEvent;
    live.after_write(send_sms.value(), ServerEvent::CommsChanged);
    live.after_write(place_call.value(), ServerEvent::CommsChanged);
    live.after_write(retry.value(), ServerEvent::CommsChanged);
    let queue = Resource::new(move || live.version(Feed::Comms), |_| admin_list_comms());
    let clips = Resource::new(|| (), |_| admin_list_audio_clips());

    view! {
        <section class="card space-y-5">
            <div class="flex flex-wrap items-center justify-between gap-2">
                <div>
                    <h2 class="section-title">"SMS & Voice Calls"</h2>
                    <p class="section-subtitle">
                        "Queued outbound texts and VoLTE audio calls via the box SIM"
                    </p>
                </div>
                <div class="tab-bar w-auto">
                    <button
                        type="button"
                        class=move || if !show_call.get() { "tab-active px-3 py-1 text-xs" } else { "tab px-3 py-1 text-xs" }
                        on:click=move |_| show_call.set(false)
                    >
                        "SMS"
                    </button>
                    <button
                        type="button"
                        class=move || if show_call.get() { "tab-active px-3 py-1 text-xs" } else { "tab px-3 py-1 text-xs" }
                        on:click=move |_| show_call.set(true)
                    >
                        "Voice Call"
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
                                        placeholder="Test SMS from GPS Tag box"
                                        class="input"
                                    />
                                </label>
                            </div>
                            {move || match send_sms.value().get() {
                                Some(Ok(id)) => view! {
                                    <div class="alert-success">{format!("Queued SMS #{id}.")}</div>
                                }
                                .into_any(),
                                Some(Err(e)) => view! {
                                    <div class="alert-error">{format!("{e}")}</div>
                                }
                                .into_any(),
                                None => ().into_any(),
                            }}
                            <div class="form-actions">
                                <button type="submit" disabled=send_sms.pending() class="btn-secondary">
                                    {move || if send_sms.pending().get() { "Queueing..." } else { "Queue SMS" }}
                                </button>
                            </div>
                        </ActionForm>
                    }
                    .into_any()
                } else {
                    view! {
                        <Transition fallback=|| view! { <p class="loading-text">"Loading audio clips..."</p> }>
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
                                                "Audio clip (WAV)"
                                                <select name="clip_name" required disabled=no_clips class="input">
                                                    {no_clips.then(|| view! {
                                                        <option value="">"No audio clips available"</option>
                                                    })}
                                                    {available
                                                        .into_iter()
                                                        .map(|c| {
                                                            let label = format!(
                                                                "{} ({} KiB)",
                                                                c.name,
                                                                (c.size_bytes + 1023) / 1024
                                                            );
                                                            view! {
                                                                <option value=c.name>{label}</option>
                                                            }
                                                        })
                                                        .collect_view()}
                                                </select>
                                            </label>
                                        </div>
                                        <label class="field-label">
                                            "Fallback SMS if unanswered (optional)"
                                            <input
                                                type="text"
                                                name="fallback_sms"
                                                placeholder="Sent automatically if the call isn't answered"
                                                class="input"
                                            />
                                        </label>
                                        {move || match place_call.value().get() {
                                            Some(Ok(id)) => view! {
                                                <div class="alert-success">{format!("Queued Voice Call #{id}.")}</div>
                                            }
                                            .into_any(),
                                            Some(Err(e)) => view! {
                                                <div class="alert-error">{format!("{e}")}</div>
                                            }
                                            .into_any(),
                                            None => ().into_any(),
                                        }}
                                        <div class="form-actions">
                                            <button type="submit" disabled=move || no_clips || place_call.pending().get() class="btn-secondary">
                                                {move || if place_call.pending().get() { "Queueing..." } else { "Queue Voice Call" }}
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
                <p class="field-label">"Recent Queue"</p>
                <Transition fallback=|| view! { <p class="loading-text">"Loading comms queue..."</p> }>
                    {move || {
                        queue.get().map(|res| match res {
                            Ok(items) if items.is_empty() => view! {
                                <p class="empty-state">"No SMS or calls queued yet."</p>
                            }
                            .into_any(),
                            Ok(items) => view! {
                                <div class="scroll-list max-h-64">
                                    {items
                                        .into_iter()
                                        .map(|item| {
                                            let id = item.id;
                                            let ch_badge = match item.channel {
                                                CommsChannel::Sms => ("badge-cyan", "SMS"),
                                                CommsChannel::Call => ("badge-amber", "Call"),
                                            };
                                            let st_badge = match item.status {
                                                CommsStatus::Pending => ("badge-muted", "Pending"),
                                                CommsStatus::Sending => ("badge-amber", "Sending"),
                                                CommsStatus::Sent => ("badge-emerald", "Sent"),
                                                CommsStatus::Failed => ("badge-rose", "Failed"),
                                            };
                                            let can_retry = item.status == CommsStatus::Failed && !item.is_verification;

                                            view! {
                                                <div class="panel-row flex-wrap gap-2 py-2.5">
                                                    <div class="min-w-0 space-y-1">
                                                        <div class="flex flex-wrap items-center gap-1.5">
                                                            <span class=ch_badge.0>{ch_badge.1}</span>
                                                            <span class=st_badge.0>{st_badge.1}</span>
                                                            <span class="font-mono text-xs text-slate-200">
                                                                {item.to_number}
                                                            </span>
                                                            <span class="meta-text">
                                                                {format!("({}/{})", item.attempts, item.max_attempts)}
                                                            </span>
                                                        </div>
                                                        <p class="truncate text-xs text-slate-300">
                                                            {item.body}
                                                        </p>
                                                        {item.last_error.map(|err| view! {
                                                            <p class="text-xs text-rose-400">{err}</p>
                                                        })}
                                                    </div>
                                                    {can_retry.then(|| view! {
                                                        <button
                                                            type="button"
                                                            disabled=retry.pending()
                                                            class="btn-ghost py-1 text-xs shrink-0"
                                                            on:click=move |_| {
                                                                retry.dispatch(AdminRetryComms { id });
                                                            }
                                                        >
                                                            "Retry"
                                                        </button>
                                                    })}
                                                </div>
                                            }
                                        })
                                        .collect_view()}
                                </div>
                            }
                            .into_any(),
                            Err(e) => view! {
                                <div class="alert-error">{format!("Could not load queue: {e}")}</div>
                            }
                            .into_any(),
                        })
                    }}
                </Transition>
            </div>
        </section>
    }
}
