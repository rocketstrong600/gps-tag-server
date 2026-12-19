use box_proto::{BoxEvent, BoxOnlineStatus};
use leptos::prelude::*;

use crate::{
    api::{
        boxes::{
            admin_box_wasm_info, admin_list_box_keys, admin_list_boxes, AdminBeepBox,
            AdminPingBox, AdminRegisterBoxKey, AdminRemoveBoxKey, AdminSyncBoxNfc,
            AdminUpdateBoxWasm,
        },
        comms::AdminPrefetchBoxAudio,
    },
    ui::events::{use_live_events, Feed},
};

fn short_sha(sha: &str) -> &str {
    sha.get(..8).unwrap_or(sha)
}

fn format_box_event(ev: &BoxEvent) -> String {
    match ev {
        BoxEvent::CurseArmed { curse_id } => format!("Curse #{curse_id} armed"),
        BoxEvent::CurseViolation {
            curse_id,
            accel_mg,
            speed_mps,
            ..
        } => {
            if let Some(a) = accel_mg {
                format!("Curse #{curse_id} violation ({a} mg)")
            } else if let Some(s) = speed_mps {
                format!("Curse #{curse_id} speed violation ({s:.1} m/s)")
            } else {
                format!("Curse #{curse_id} violation")
            }
        }
        BoxEvent::CurseFinished {
            curse_id,
            violation_count,
        } => format!("Curse #{curse_id} finished ({violation_count} violations)"),
        BoxEvent::RibbonLockChanged { pulled } => {
            if *pulled {
                "Pin 3 pulled — Do Not Move active".to_string()
            } else {
                "Pin 3 reinserted — Do Not Move cleared".to_string()
            }
        }
        BoxEvent::RibbonViolation { accel_mg, gyro_dps } => {
            format!("Moved while Pin 3 pulled ({accel_mg} mg, {gyro_dps} dps)")
        }
        BoxEvent::NfcWritten { summary } => format!("NFC written: {summary}"),
        BoxEvent::SmsReceived { from, text } => format!("SMS from {from}: {text}"),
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

    let boxes = Resource::new(move || live.version(Feed::Boxes), |_| admin_list_boxes());
    let server_wasm = Resource::new(move || ota.version().get(), |_| admin_box_wasm_info());

    view! {
        <section class="card space-y-4">
            <div class="flex flex-wrap items-center justify-between gap-2">
                <div>
                    <h2 class="section-title">"Hardware Boxes"</h2>
                    <p class="section-subtitle">"Live MQTT link to EC21 game boxes"</p>
                </div>
                <span class="meta-text">"MQTT, token login"</span>
            </div>

            {move || match ping.value().get() {
                Some(Ok(ack)) if ack.ok => {
                    let msg = ack
                        .rtt_ms
                        .map(|ms| format!("Ping OK ({ms} ms)"))
                        .unwrap_or_else(|| "Ping OK".to_string());
                    view! { <div class="alert-success">{msg}</div> }.into_any()
                }
                Some(Ok(ack)) => {
                    let msg = ack.message.unwrap_or_else(|| "Box rejected ping".to_string());
                    view! { <div class="alert-error">{msg}</div> }.into_any()
                }
                Some(Err(e)) => {
                    view! { <div class="alert-error">{format!("Ping failed: {e}")}</div> }.into_any()
                }
                None => ().into_any(),
            }}

            {move || match beep.value().get() {
                Some(Ok(ack)) if ack.ok => {
                    view! { <div class="alert-success">"Beep sent."</div> }.into_any()
                }
                Some(Ok(ack)) => {
                    let msg = ack.message.unwrap_or_else(|| "Beep failed".to_string());
                    view! { <div class="alert-error">{msg}</div> }.into_any()
                }
                Some(Err(e)) => {
                    view! { <div class="alert-error">{format!("Beep failed: {e}")}</div> }.into_any()
                }
                None => ().into_any(),
            }}

            {move || match sync_nfc.value().get() {
                Some(Ok(ack)) if ack.ok => {
                    let msg = ack
                        .message
                        .unwrap_or_else(|| "NFC claim tag synced.".to_string());
                    view! { <div class="alert-success">{msg}</div> }.into_any()
                }
                Some(Ok(ack)) => {
                    let msg = ack.message.unwrap_or_else(|| "NFC sync rejected".to_string());
                    view! { <div class="alert-error">{msg}</div> }.into_any()
                }
                Some(Err(e)) => {
                    view! { <div class="alert-error">{format!("NFC sync failed: {e}")}</div> }.into_any()
                }
                None => ().into_any(),
            }}

            {move || match prefetch_audio.value().get() {
                Some(Ok(n)) => view! {
                    <div class="alert-success">{format!("Queued prefetch of {n} audio clip(s).")}</div>
                }
                .into_any(),
                Some(Err(e)) => view! {
                    <div class="alert-error">{format!("Audio prefetch failed: {e}")}</div>
                }
                .into_any(),
                None => ().into_any(),
            }}

            {move || match ota.value().get() {
                Some(Ok(ack)) if ack.ok => {
                    let msg = ack
                        .message
                        .unwrap_or_else(|| "WASM OTA applied.".to_string());
                    view! { <div class="alert-success">{msg}</div> }.into_any()
                }
                Some(Ok(ack)) => {
                    let msg = ack.message.unwrap_or_else(|| "WASM OTA rejected".to_string());
                    view! { <div class="alert-error">{msg}</div> }.into_any()
                }
                Some(Err(e)) => {
                    view! { <div class="alert-error">{format!("WASM OTA failed: {e}")}</div> }.into_any()
                }
                None => ().into_any(),
            }}

            <Transition fallback=|| view! { <p class="loading-text">"Loading boxes..."</p> }>
                {move || {
                    let wasm_info = server_wasm.get().and_then(|r| r.ok()).flatten();
                    let wasm_banner = match &wasm_info {
                        Some(info) => format!(
                            "Server WASM {} ({} KiB)",
                            short_sha(&info.sha256),
                            (info.size_bytes + 1023) / 1024
                        ),
                        None => "No box_logic.wasm built".to_string(),
                    };
                    let server_sha = wasm_info.map(|i| i.sha256);

                    boxes.get().map(|res| match res {
                        Ok(list) if list.is_empty() => view! {
                            <div class="space-y-2">
                                <p class="meta-text font-mono">{wasm_banner}</p>
                                <p class="empty-state">
                                    "No boxes connected yet — waiting for MQTT connection."
                                </p>
                            </div>
                        }
                            .into_any(),
                        Ok(list) => {
                            view! {
                            <div class="space-y-3">
                                <p class="meta-text font-mono">{wasm_banner}</p>
                                {list
                                    .into_iter()
                                    .map(|b| {
                                        let id_ping = b.box_id.clone();
                                        let id_beep = b.box_id.clone();
                                        let id_nfc = b.box_id.clone();
                                        let id_audio = b.box_id.clone();
                                        let id_ota = b.box_id.clone();
                                        let telem = b.telemetry;
                                        let events = b.recent_events;
                                        let box_wasm_sha = match &b.status {
                                            Some(BoxOnlineStatus::Online { wasm_sha256, .. }) => {
                                                wasm_sha256.clone()
                                            }
                                            _ => None,
                                        };
                                        let wasm_matches = match (&server_sha, &box_wasm_sha) {
                                            (Some(s), Some(b_sha)) => Some(s == b_sha),
                                            _ => None,
                                        };
                                        let has_server_wasm = server_sha.is_some();

                                        view! {
                                            <div class="card-subtle space-y-3">
                                                <div class="flex flex-wrap items-center justify-between gap-2">
                                                    <div class="flex flex-wrap items-center gap-2">
                                                        <span class="font-mono text-sm font-semibold text-slate-100">
                                                            {b.box_id}
                                                        </span>
                                                        {if b.online {
                                                            view! {
                                                                <span class="badge-emerald">
                                                                    <span class="status-dot-emerald animate-pulse"></span>
                                                                    "Online"
                                                                </span>
                                                            }
                                                                .into_any()
                                                        } else {
                                                            view! {
                                                                <span class="badge-rose">
                                                                    <span class="status-dot-rose"></span>
                                                                    "Offline"
                                                                </span>
                                                            }
                                                                .into_any()
                                                        }}
                                                        {telem.as_ref().is_some_and(|t| t.ribbon_pulled).then(|| {
                                                            view! { <span class="badge-amber">"Pin Pulled"</span> }
                                                        })}
                                                        {match wasm_matches {
                                                            Some(true) => view! {
                                                                <span class="badge-emerald">"WASM Current"</span>
                                                            }.into_any(),
                                                            Some(false) => view! {
                                                                <span class="badge-amber">"WASM Outdated"</span>
                                                            }.into_any(),
                                                            None => ().into_any(),
                                                        }}
                                                    </div>

                                                    <div class="flex items-center gap-2">
                                                        <button
                                                            type="button"
                                                            disabled=ping.pending()
                                                            class="btn-ghost"
                                                            on:click=move |_| {
                                                                ping.dispatch(AdminPingBox {
                                                                    box_id: id_ping.clone(),
                                                                });
                                                            }
                                                        >
                                                            "Ping"
                                                        </button>
                                                        <button
                                                            type="button"
                                                            disabled=beep.pending()
                                                            class="btn-secondary py-1.5 text-xs"
                                                            on:click=move |_| {
                                                                beep.dispatch(AdminBeepBox {
                                                                    box_id: id_beep.clone(),
                                                                });
                                                            }
                                                        >
                                                            "Beep"
                                                        </button>
                                                        <button
                                                            type="button"
                                                            disabled=sync_nfc.pending()
                                                            class="btn-secondary py-1.5 text-xs"
                                                            on:click=move |_| {
                                                                sync_nfc.dispatch(AdminSyncBoxNfc {
                                                                    box_id: id_nfc.clone(),
                                                                });
                                                            }
                                                        >
                                                            "Sync NFC"
                                                        </button>
                                                        <button
                                                            type="button"
                                                            disabled=prefetch_audio.pending()
                                                            class="btn-secondary py-1.5 text-xs"
                                                            on:click=move |_| {
                                                                prefetch_audio.dispatch(AdminPrefetchBoxAudio {
                                                                    box_id: id_audio.clone(),
                                                                });
                                                            }
                                                        >
                                                            "Sync Audio"
                                                        </button>
                                                        <button
                                                            type="button"
                                                            disabled=move || !has_server_wasm || ota.pending().get()
                                                            class="btn-secondary py-1.5 text-xs"
                                                            on:click=move |_| {
                                                                ota.dispatch(AdminUpdateBoxWasm {
                                                                    box_id: id_ota.clone(),
                                                                });
                                                            }
                                                        >
                                                            "Push WASM"
                                                        </button>
                                                    </div>
                                                </div>

                                                {box_wasm_sha.map(|sha| view! {
                                                    <p class="meta-text font-mono">
                                                        {format!("Logic WASM: {}", short_sha(&sha))}
                                                    </p>
                                                })}

                                                {telem.map(|t| {
                                                    let fix_str = match t.fix {
                                                        Some(f) => format!(
                                                            "{:.5}, {:.5}{}",
                                                            f.latitude,
                                                            f.longitude,
                                                            f.accuracy_m
                                                                .map(|a| format!(" (±{a:.0} m)"))
                                                                .unwrap_or_default()
                                                        ),
                                                        None => "No GNSS fix".to_string(),
                                                    };
                                                    let net_str = match (t.operator, t.rsrp_dbm) {
                                                        (Some(op), Some(r)) => format!("{op} {r} dBm"),
                                                        (Some(op), None) => op,
                                                        (None, Some(r)) => format!("{r} dBm"),
                                                        (None, None) => "No signal info".to_string(),
                                                    };

                                                    view! {
                                                        <div class="meta-text space-y-0.5">
                                                            <p>{format!("GNSS: {fix_str}")}</p>
                                                            <p>
                                                                {format!(
                                                                    "Cell: {net_str} · STM32: {}",
                                                                    if t.stm32_link_up { "up" } else { "down" }
                                                                )}
                                                            </p>
                                                        </div>
                                                    }
                                                })}

                                                {(!events.is_empty()).then(|| {
                                                    view! {
                                                        <div class="divider pt-2 space-y-1">
                                                            <p class="field-label">"Recent Box Events"</p>
                                                            {events
                                                                .into_iter()
                                                                .take(5)
                                                                .map(|ev| {
                                                                    view! {
                                                                        <p class="text-xs text-slate-300">
                                                                            {format_box_event(&ev.event)}
                                                                        </p>
                                                                    }
                                                                })
                                                                .collect_view()}
                                                        </div>
                                                    }
                                                })}
                                            </div>
                                        }
                                    })
                                    .collect_view()}
                            </div>
                        }
                            .into_any()
                        },
                        Err(e) => view! {
                            <div class="alert-error">{format!("Could not load boxes: {e}")}</div>
                        }
                            .into_any(),
                    })
                }}
            </Transition>

            <RegisteredBoxes />
        </section>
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

            {move || register.value().get().and_then(Result::err).map(|e| view! {
                <div class="alert-error">{e.to_string()}</div>
            })}
            {move || remove.value().get().and_then(Result::err).map(|e| view! {
                <div class="alert-error">{e.to_string()}</div>
            })}

            <Transition fallback=|| view! { <p class="loading-text">"Loading registered boxes..."</p> }>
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
                                            <button
                                                type="button"
                                                class="btn-danger-sm"
                                                disabled=remove.pending()
                                                on:click=move |_| {
                                                    remove.dispatch(AdminRemoveBoxKey { box_id: box_id.clone() });
                                                }
                                            >
                                                "Remove"
                                            </button>
                                        </li>
                                    }
                                })
                                .collect_view()}
                        </ul>
                    }
                        .into_any(),
                    Err(e) => view! {
                        <div class="alert-error">{format!("Could not load registered boxes: {e}")}</div>
                    }
                        .into_any(),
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
