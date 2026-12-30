use box_proto::{BoxEvent, BoxOnlineStatus, BoxSnapshot, CommandAck};
use leptos::{prelude::*, reactive::signal::MappedSignal};

use crate::{
    api::{
        boxes::{
            admin_box_wasm_info, admin_list_box_keys, admin_list_boxes, AdminBeepBox,
            AdminPingBox, AdminPowerOffBox, AdminRegisterBoxKey, AdminRemoveBoxKey, AdminSyncBoxNfc,
            AdminUpdateBoxWasm,
        },
        comms::AdminPrefetchBoxAudio,
    },
    ui::{admin::controls::plural, events::{use_live_events, Feed}},
};
use ui_kit::{alert, error_note, failure, Confirm};

/// A Box's event in words, for the Gamemaster and for spectators, who are only
/// sent the ones they may see.
pub(crate) fn describe_event(ev: &BoxEvent) -> String {
    match ev {
        BoxEvent::CurseArmed { curse_id } => format!("Curse {curse_id} is on"),
        BoxEvent::CurseViolation { curse_id, speed_mps: Some(s), .. } => {
            format!("Curse {curse_id} broken at {:.0} km/h", s * 3.6)
        }
        BoxEvent::CurseViolation { curse_id, accel_mg: Some(_), .. } => format!("Curse {curse_id} broken by moving The Box"),
        BoxEvent::CurseViolation { curse_id, .. } => format!("Curse {curse_id} broken"),
        BoxEvent::CurseFinished { curse_id, violation_count: 0 } => format!("Curse {curse_id} is over, never broken"),
        BoxEvent::CurseFinished { curse_id, violation_count } => {
            format!("Curse {curse_id} is over, broken {}", plural(*violation_count as usize, "time", "times"))
        }
        BoxEvent::RibbonLockChanged { pulled: true } => "Pin 3 pulled: The Box mustn't move".to_string(),
        BoxEvent::RibbonLockChanged { pulled: false } => "Pin 3 back in: The Box can move".to_string(),
        BoxEvent::RibbonViolation { .. } => "The Box moved while Pin 3 was pulled".to_string(),
        BoxEvent::NfcWritten { .. } => "Claim tag written".to_string(),
        BoxEvent::SmsReceived { from, text } => format!("Text from {from}: {text}"),
    }
}
fn done(text: String) -> AnyView {
    view! { <p class="alert-success" role="status">{text}</p> }.into_any()
}

const REFUSED: &str = "The Box refused.";

/// What a Box said to a command: `ok` when it worked, its own words if not.
fn ack_note(
    result: MappedSignal<Option<Result<CommandAck, ServerFnError>>>,
    ok: &'static str,
) -> impl Fn() -> Option<AnyView> {
    move || {
        result.with(|result| {
            Some(match result.as_ref()? {
                Ok(ack) if ack.ok => done(ok.into()),
                Ok(ack) => alert(ack.message.clone().unwrap_or_else(|| REFUSED.into())),
                Err(e) => error_note(e),
            })
        })
    }
}

#[component]
pub fn AdminBoxPanel() -> impl IntoView {
    let live = use_live_events();
    let ping = ServerAction::<AdminPingBox>::new();
    let beep = ServerAction::<AdminBeepBox>::new();
    let sync_nfc = ServerAction::<AdminSyncBoxNfc>::new();
    let prefetch_audio = ServerAction::<AdminPrefetchBoxAudio>::new();
    let ota = ServerAction::<AdminUpdateBoxWasm>::new();
    let power_off = ServerAction::<AdminPowerOffBox>::new();

    let actions = BoxActions { ping, beep, sync_nfc, prefetch_audio, update: ota, power_off };

    let boxes = Resource::new(move || live.version(Feed::Boxes), |_| admin_list_boxes());
    let server_wasm = Resource::new(move || ota.version().get(), |_| admin_box_wasm_info());

    view! {
        <section class="card space-y-4">
            <div>
                <h2 class="section-title">"Boxes"</h2>
                <p class="section-subtitle">"The hardware connected to this server."</p>
            </div>

            {move || match ping.value().get()? {
                // It adds a message when it can't reach its controller.
                Ok(ack) if ack.ok && ack.message.is_some() => {
                    Some(alert("The Box answered, but the controller inside it didn't."))
                }
                Ok(ack) if ack.ok => Some(done(match ack.rtt_ms {
                    Some(ms) => format!("The Box answered in {ms} ms."),
                    None => "The Box answered.".into(),
                })),
                Ok(ack) => Some(alert(ack.message.unwrap_or_else(|| REFUSED.into()))),
                Err(e) => Some(error_note(&e)),
            }}
            {ack_note(beep.value(), "The Box beeped.")}
            {ack_note(sync_nfc.value(), "The claim tag is up to date.")}
            {move || match prefetch_audio.value().get() {
                Some(Ok(0)) => done("There are no voice clips to send.".into()),
                Some(Ok(1)) => done("Sending 1 voice clip.".into()),
                Some(Ok(n)) => done(format!("Sending {n} voice clips.")),
                Some(Err(e)) => error_note(&e),
                None => ().into_any(),
            }}
            {ack_note(ota.value(), "The Box is running the new software.")}
            {ack_note(power_off.value(), "The Box is turning off. Give it two minutes before you wake it.")}

            <Transition fallback=|| view! { <p class="loading-text">"Loading Boxes…"</p> }>
                {move || {
                    let latest = server_wasm.get().and_then(Result::ok).flatten().map(|info| info.sha256);
                    boxes.get().map(|res| match res {
                        Ok(list) if list.is_empty() => view! {
                            <p class="empty-state">"No Box has connected yet."</p>
                        }
                            .into_any(),
                        Ok(list) => view! {
                            <div class="space-y-3">
                                {list
                                    .into_iter()
                                    .map(|b| view! { <BoxCard state=b latest=latest.clone() actions=actions /> })
                                    .collect_view()}
                            </div>
                        }
                            .into_any(),
                        Err(e) => error_note(&e),
                    })
                }}
            </Transition>

            <RegisteredBoxes />
        </section>
    }
}

/// What the Gamemaster can tell a Box to do. Shared, so one answer shows at a
/// time above the list.
#[derive(Clone, Copy)]
struct BoxActions {
    ping: ServerAction<AdminPingBox>,
    beep: ServerAction<AdminBeepBox>,
    sync_nfc: ServerAction<AdminSyncBoxNfc>,
    prefetch_audio: ServerAction<AdminPrefetchBoxAudio>,
    update: ServerAction<AdminUpdateBoxWasm>,
    power_off: ServerAction<AdminPowerOffBox>,
}

#[component]
fn BoxCard(
    state: BoxSnapshot,
    /// The checksum of the Box software this server has, if any.
    latest: Option<String>,
    actions: BoxActions,
) -> impl IntoView {
    let BoxSnapshot { box_id, online, status, telemetry, recent_events, .. } = state;
    let BoxActions { ping, beep, sync_nfc, prefetch_audio, update, power_off } = actions;
    let (link_up, running) = match status {
        Some(BoxOnlineStatus::Online { stm32_link_up, wasm_sha256, .. }) => (Some(stm32_link_up), wasm_sha256),
        _ => (None, None),
    };
    // Telemetry is the newer of the two while the Box is connected.
    let link_down = online && telemetry.as_ref().map(|t| t.stm32_link_up).or(link_up) == Some(false);
    let outdated = matches!((&latest, &running), (Some(latest), Some(running)) if latest != running);
    let id = StoredValue::new(box_id.clone());

    view! {
        <div class="card-subtle space-y-3">
            <div class="flex flex-wrap items-center gap-2">
                <span class="font-mono text-sm font-semibold text-slate-100">{box_id}</span>
                {if online {
                    view! { <span class="badge-emerald"><span class="status-dot-emerald animate-pulse"></span>"Online"</span> }.into_any()
                } else {
                    view! { <span class="badge-rose"><span class="status-dot-rose"></span>"Offline"</span> }.into_any()
                }}
                {telemetry.as_ref().is_some_and(|t| t.ribbon_pulled)
                    .then(|| view! { <span class="badge-amber">"Pin 3 pulled"</span> })}
                {outdated.then(|| view! { <span class="badge-amber">"Update available"</span> })}
            </div>

            {link_down.then(|| view! {
                <p class="alert-error">
                    "Its controller isn't answering, so its buzzer, lights, claim tag and movement sensor don't work. Check the board inside The Box."
                </p>
            })}

            {telemetry.map(|t| {
                let place = match t.fix {
                    Some(f) => format!(
                        "{:.5}, {:.5}{}",
                        f.latitude,
                        f.longitude,
                        f.accuracy_m.map(|a| format!(" (±{a:.0} m)")).unwrap_or_default()
                    ),
                    None => "Not found yet".to_string(),
                };
                let signal = match (t.operator, t.rsrp_dbm) {
                    (Some(op), Some(r)) => format!("{op}, {r} dBm"),
                    (Some(op), None) => op,
                    (None, Some(r)) => format!("{r} dBm"),
                    (None, None) => "Unknown".to_string(),
                };
                view! {
                    <div class="meta-text space-y-0.5">
                        <p>"Location: "{place}</p>
                        <p>"Signal: "{signal}</p>
                    </div>
                }
            })}

            <div class="flex flex-wrap gap-2">
                <button type="button" class="btn-secondary" disabled=ping.pending()
                    on:click=move |_| { ping.dispatch(AdminPingBox { box_id: id.get_value() }); }>
                    "Ping"
                </button>
                <button type="button" class="btn-secondary" disabled=beep.pending()
                    on:click=move |_| { beep.dispatch(AdminBeepBox { box_id: id.get_value() }); }>
                    "Beep"
                </button>
                <button type="button" class="btn-secondary" disabled=sync_nfc.pending()
                    title="Writes the active game's claim link to The Box's NFC tag."
                    on:click=move |_| { sync_nfc.dispatch(AdminSyncBoxNfc { box_id: id.get_value() }); }>
                    "Write claim tag"
                </button>
                <button type="button" class="btn-secondary" disabled=prefetch_audio.pending()
                    title="Sends the voice clips now, so calls don't wait for a download."
                    on:click=move |_| { prefetch_audio.dispatch(AdminPrefetchBoxAudio { box_id: id.get_value() }); }>
                    "Send voice clips"
                </button>
                {latest.is_some().then(|| view! {
                    <button type="button" class="btn-secondary" disabled=update.pending()
                        on:click=move |_| { update.dispatch(AdminUpdateBoxWasm { box_id: id.get_value() }); }>
                        {move || if update.pending().get() { "Updating…" } else { "Update Box software" }}
                    </button>
                })}
                // Its controller is what turns it back on.
                {(online && !link_down).then(|| view! {
                    <Confirm label="Turn off" title=format!("Turn off {}?", id.get_value())
                        text="While it's off, it can't share its location, check curses, send texts or make calls. To turn it back on, write anything to its NFC tag with a phone app such as NFC Tools. Just tapping the tag won't wake it."
                        action="Turn off" disabled=power_off.pending()
                        on_confirm=move |()| { power_off.dispatch(AdminPowerOffBox { box_id: id.get_value() }); } />
                })}
            </div>

            {(!recent_events.is_empty()).then(|| view! {
                <div class="divider pt-2 space-y-1">
                    <p class="field-label">"Recent events"</p>
                    {recent_events
                        .into_iter()
                        .take(5)
                        .map(|ev| view! { <p class="text-xs text-slate-300">{describe_event(&ev.event)}</p> })
                        .collect_view()}
                </div>
            })}
        </div>
    }
}

/// The Boxes allowed to connect, by the public key each prints when it starts.
#[component]
fn RegisteredBoxes() -> impl IntoView {
    let live = use_live_events();
    let register = ServerAction::<AdminRegisterBoxKey>::new();
    let remove = ServerAction::<AdminRemoveBoxKey>::new();
    let keys = Resource::new(
        move || (live.version(Feed::Boxes), register.version().get(), remove.version().get()),
        |_| admin_list_box_keys(),
    );

    view! {
        <div class="divider pt-4 space-y-3">
            <div>
                <p class="field-label">"Registered Boxes"</p>
                <p class="meta-text">
                    "A Box connects only with a registered key. It prints its key when it starts, or run "
                    <code>"gps-tag-box public-key"</code>
                    " on it. Removing a Box stops the server listening to it."
                </p>
            </div>

            {failure(register.value())}
            {failure(remove.value())}

            <Transition fallback=|| view! { <p class="loading-text">"Loading registered boxes…"</p> }>
                {move || keys.get().map(|res| match res {
                    Ok(list) if list.is_empty() => view! {
                        <p class="empty-state">"No boxes registered yet."</p>
                    }
                        .into_any(),
                    Ok(list) => view! {
                        <ul class="space-y-2">
                            {list
                                .into_iter()
                                .map(|key| {
                                    let box_id = key.box_id.clone();
                                    view! {
                                        <li class="card-subtle flex flex-wrap items-center justify-between gap-2">
                                            <div class="min-w-0">
                                                <p class="font-mono text-sm font-semibold text-slate-100">
                                                    {key.box_id}
                                                </p>
                                                <p class="meta-text font-mono break-all">{key.public_key}</p>
                                            </div>
                                            <Confirm label="Remove" title=format!("Remove {box_id}?")
                                                text="The server stops listening to it at once. To use it again, register its key."
                                                action="Remove" disabled=remove.pending()
                                                on_confirm=move |()| { remove.dispatch(AdminRemoveBoxKey { box_id: box_id.clone() }); } />
                                        </li>
                                    }
                                })
                                .collect_view()}
                        </ul>
                    }
                        .into_any(),
                    Err(e) => error_note(&e),
                })}
            </Transition>

            <ActionForm action=register attr:class="grid gap-2 sm:grid-cols-[10rem_1fr_auto] sm:items-end">
                <label class="field-label">
                    "Box id"
                    <input class="input font-mono" name="box_id" required placeholder="box-1"
                        pattern="[a-z0-9_-]{1,64}" autocomplete="off" />
                </label>
                <label class="field-label">
                    "Public key"
                    <input class="input font-mono" name="public_key" required minlength="43"
                        maxlength="43" autocomplete="off" spellcheck="false" />
                </label>
                <button type="submit" class="btn-primary" disabled=register.pending()>
                    "Register"
                </button>
            </ActionForm>
        </div>
    }
}
