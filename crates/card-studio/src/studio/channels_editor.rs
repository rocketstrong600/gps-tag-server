use leptos::prelude::*;

use crate::{
    api::StudioSavePackManifest,
    card_view::safe_css_color,
    schema::{ChannelScope, CurseChannelDef, LoadedPack},
};

fn scope_to_str(s: ChannelScope) -> &'static str {
    match s {
        ChannelScope::Hunted => "hunted",
        ChannelScope::All => "all",
        ChannelScope::None => "none",
    }
}

fn scope_from_str(s: &str) -> ChannelScope {
    match s {
        "all" => ChannelScope::All,
        "none" => ChannelScope::None,
        _ => ChannelScope::Hunted,
    }
}

#[component]
pub fn PackMetaAndChannelsEditor(
    pack: LoadedPack,
    on_saved: Callback<LoadedPack>,
    dirty: RwSignal<bool>,
) -> impl IntoView {
    let initial_manifest = StoredValue::new(pack.manifest.clone());
    let pack_rev = RwSignal::new(pack.revision.clone());
    let manifest_sig = RwSignal::new(pack.manifest.clone());
    let save_manifest = ServerAction::<StudioSavePackManifest>::new();
    let save_pending = save_manifest.pending();
    let saved_banner = RwSignal::new(Option::<(bool, String)>::None);
    let ch_key_err = RwSignal::new(Option::<String>::None);

    // New channel form
    let new_ch_key = RwSignal::new(String::new());
    let new_ch_name = RwSignal::new(String::new());
    let new_ch_color = RwSignal::new("#06b6d4".to_string());

    Effect::new(move |_| {
        dirty.set(manifest_sig.get() != initial_manifest.get_value());
    });

    Effect::new(move |_| {
        if let Some(Ok(updated)) = save_manifest.value().get() {
            initial_manifest.set_value(updated.manifest.clone());
            pack_rev.set(updated.revision.clone());
            manifest_sig.set(updated.manifest.clone());
            dirty.set(false);
            let err_n = updated.validation.errors.len();
            if err_n == 0 {
                saved_banner.set(Some((true, "Saved pack.toml cleanly.".to_string())));
            } else {
                saved_banner.set(Some((
                    false,
                    format!(
                        "Saved pack.toml with {err_n} validation error(s) — check banner above."
                    ),
                )));
            }
            on_saved.run(updated);
        }
    });

    let trigger_save = move || {
        saved_banner.set(None);
        save_manifest.dispatch(StudioSavePackManifest {
            manifest: manifest_sig.get_untracked(),
            expected_rev: Some(pack_rev.get_untracked()),
        });
    };

    view! {
        <div class="space-y-6">
            {move || match save_manifest.value().get() {
                Some(Err(e)) => view! { <div class="alert-error">{format!("{e}")}</div> }.into_any(),
                _ => ().into_any(),
            }}
            {move || ch_key_err.get().map(|e| view! { <div class="alert-error text-xs">{e}</div> })}
            {move || saved_banner.get().map(|(ok, msg)| {
                let cls = if ok { "alert-success" } else { "alert-warning" };
                view! { <div class=cls>{msg}</div> }
            })}

            // 1. Pack Metadata ([pack])
            <section class="card space-y-4">
                <div class="flex flex-wrap items-center justify-between gap-2">
                    <div>
                        <p class="eyebrow">"pack.toml · [pack]"</p>
                        <h3 class="mt-0.5 section-title">"Pack Metadata"</h3>
                    </div>
                    <button
                        type="button"
                        disabled=save_pending
                        class="btn-primary w-auto"
                        on:click=move |_| trigger_save()
                    >
                        {move || if save_pending.get() { "Saving..." } else { "Save pack.toml" }}
                    </button>
                </div>

                <div class="grid grid-cols-1 gap-4 sm:grid-cols-3">
                    <label class="field-label">
                        "Pack ID (folder)"
                        <input
                            type="text"
                            disabled
                            class="input font-mono"
                            prop:value=move || manifest_sig.get().pack.id
                        />
                    </label>
                    <label class="field-label">
                        "Display Name"
                        <input
                            type="text"
                            class="input"
                            prop:value=move || manifest_sig.get().pack.name
                            on:input=move |ev| {
                                let v = event_target_value(&ev);
                                manifest_sig.update(|m| m.pack.name = v);
                            }
                        />
                    </label>
                    <label class="field-label">
                        "Version"
                        <input
                            type="text"
                            class="input font-mono"
                            prop:value=move || manifest_sig.get().pack.version
                            on:input=move |ev| {
                                let v = event_target_value(&ev);
                                manifest_sig.update(|m| m.pack.version = v);
                            }
                        />
                    </label>
                </div>

                <div class="grid grid-cols-1 gap-4 sm:grid-cols-3">
                    <label class="field-label">
                        "Author"
                        <input
                            type="text"
                            class="input"
                            prop:value=move || manifest_sig.get().pack.author
                            on:input=move |ev| {
                                let v = event_target_value(&ev);
                                manifest_sig.update(|m| m.pack.author = v);
                            }
                        />
                    </label>
                    <label class="field-label sm:col-span-2">
                        "Description"
                        <input
                            type="text"
                            class="input"
                            prop:value=move || manifest_sig.get().pack.description
                            on:input=move |ev| {
                                let v = event_target_value(&ev);
                                manifest_sig.update(|m| m.pack.description = v);
                            }
                        />
                    </label>
                </div>

                <label class="inline-flex items-center gap-2 text-sm text-slate-300 cursor-pointer">
                    <input
                        type="checkbox"
                        prop:checked=move || manifest_sig.get().pack.enabled_by_default
                        on:change=move |ev| {
                            let checked = event_target_checked(&ev);
                            manifest_sig.update(|m| m.pack.enabled_by_default = checked);
                        }
                    />
                    "Enable this pack by default when creating new games"
                </label>
            </section>

            // 2. Curse Channels ([channels.*])
            <section class="card space-y-5">
                <div class="flex flex-wrap items-center justify-between gap-2">
                    <div>
                        <p class="eyebrow">"pack.toml · [channels.*]"</p>
                        <h3 class="mt-0.5 section-title">"Curse Channels"</h3>
                        <p class="section-subtitle">
                            "Define user-friendly channel names, colors, and default per-channel cooldowns shown on curse cards and the Cast Modal."
                        </p>
                    </div>
                    <button
                        type="button"
                        disabled=save_pending
                        class="btn-primary w-auto"
                        on:click=move |_| trigger_save()
                    >
                        {move || if save_pending.get() { "Saving..." } else { "Save Channels" }}
                    </button>
                </div>

                // Existing channels list
                <div class="space-y-3">
                    {move || {
                        let keys: Vec<String> = manifest_sig
                            .get()
                            .channels
                            .keys()
                            .cloned()
                            .collect();
                        if keys.is_empty() {
                            view! {
                                <p class="empty-state">
                                    "No custom channels declared in pack.toml (built-in defaults: box_movement, task_prompt, disruption apply automatically)."
                                </p>
                            }
                            .into_any()
                        } else {
                            view! {
                                <div class="space-y-3">
                                    {keys
                                        .into_iter()
                                        .map(|ck| {
                                            let k_name_r = ck.clone();
                                            let k_name_w = ck.clone();
                                            let k_desc_r = ck.clone();
                                            let k_desc_w = ck.clone();
                                            let k_color_r = ck.clone();
                                            let k_color_w = ck.clone();
                                            let k_color_txt_r = ck.clone();
                                            let k_color_txt_w = ck.clone();
                                            let k_scope_r = ck.clone();
                                            let k_scope_w = ck.clone();
                                            let k_max_r = ck.clone();
                                            let k_max_w = ck.clone();
                                            let k_cd_r = ck.clone();
                                            let k_cd_w = ck.clone();
                                            let k_del = ck.clone();
                                            let k_prev = ck.clone();
                                            let k_disp = ck.clone();

                                            view! {
                                                <div class="card-subtle space-y-3">
                                                    <div class="flex flex-wrap items-center justify-between gap-2">
                                                        <div class="flex flex-wrap items-center gap-2">
                                                            <span
                                                                class="inline-flex items-center gap-1.5 rounded-full border border-slate-700 bg-slate-900 px-2.5 py-0.5 text-xs font-semibold text-slate-100"
                                                                style=move || {
                                                                    let raw = manifest_sig.get().channels.get(&k_prev).map(|c| c.color.clone()).unwrap_or_else(|| "#ef4444".into());
                                                                    let col = safe_css_color(&raw, "#ef4444");
                                                                    format!("border-color: {col}66;")
                                                                }
                                                            >
                                                                <span
                                                                    class="h-2 w-2 rounded-full"
                                                                    style=move || {
                                                                        let raw = manifest_sig.get().channels.get(&ck).map(|c| c.color.clone()).unwrap_or_else(|| "#ef4444".into());
                                                                        let col = safe_css_color(&raw, "#ef4444");
                                                                        format!("background-color: {col};")
                                                                    }
                                                                ></span>
                                                                {move || manifest_sig.get().channels.get(&k_disp).map(|c| c.name.clone()).unwrap_or_default()}
                                                            </span>
                                                            <code class="meta-text">{k_del.clone()}</code>
                                                        </div>

                                                        <button
                                                            type="button"
                                                            class="btn-danger-ghost py-1 text-xs"
                                                            on:click=move |_| {
                                                                manifest_sig.update(|m| {
                                                                    m.channels.remove(&k_del);
                                                                });
                                                            }
                                                        >
                                                            "Remove"
                                                        </button>
                                                    </div>

                                                    <div class="grid grid-cols-1 gap-3 sm:grid-cols-3">
                                                        <label class="field-label">
                                                            "Friendly Name"
                                                            <input
                                                                type="text"
                                                                class="input py-2 text-xs"
                                                                prop:value=move || manifest_sig.get().channels.get(&k_name_r).map(|c| c.name.clone()).unwrap_or_default()
                                                                on:input=move |ev| {
                                                                    let v = event_target_value(&ev);
                                                                    manifest_sig.update(|m| {
                                                                        if let Some(c) = m.channels.get_mut(&k_name_w) {
                                                                            c.name = v;
                                                                        }
                                                                    });
                                                                }
                                                            />
                                                        </label>

                                                        <label class="field-label sm:col-span-2">
                                                            "Description (shown in Cast Modal)"
                                                            <input
                                                                type="text"
                                                                class="input py-2 text-xs"
                                                                prop:value=move || manifest_sig.get().channels.get(&k_desc_r).map(|c| c.description.clone()).unwrap_or_default()
                                                                on:input=move |ev| {
                                                                    let v = event_target_value(&ev);
                                                                    manifest_sig.update(|m| {
                                                                        if let Some(c) = m.channels.get_mut(&k_desc_w) {
                                                                            c.description = v;
                                                                        }
                                                                    });
                                                                }
                                                            />
                                                        </label>
                                                    </div>

                                                    <div class="grid grid-cols-1 gap-3 sm:grid-cols-4">
                                                        <label class="field-label">
                                                            "Badge Color"
                                                            <div class="mt-1.5 flex items-center gap-2">
                                                                <input
                                                                    type="color"
                                                                    class="h-9 w-11 cursor-pointer rounded border border-slate-700 bg-slate-950 p-0.5"
                                                                    prop:value=move || manifest_sig.get().channels.get(&k_color_r).map(|c| c.color.clone()).unwrap_or_else(|| "#ef4444".into())
                                                                    on:input=move |ev| {
                                                                        let v = event_target_value(&ev);
                                                                        manifest_sig.update(|m| {
                                                                            if let Some(c) = m.channels.get_mut(&k_color_w) {
                                                                                c.color = v;
                                                                            }
                                                                        });
                                                                    }
                                                                />
                                                                <input
                                                                    type="text"
                                                                    class="input mt-0 py-2 text-xs font-mono"
                                                                    prop:value=move || manifest_sig.get().channels.get(&k_color_txt_r).map(|c| c.color.clone()).unwrap_or_default()
                                                                    on:input=move |ev| {
                                                                        let v = event_target_value(&ev);
                                                                        manifest_sig.update(|m| {
                                                                            if let Some(c) = m.channels.get_mut(&k_color_txt_w) {
                                                                                c.color = v;
                                                                            }
                                                                        });
                                                                    }
                                                                />
                                                            </div>
                                                        </label>

                                                        <label class="field-label">
                                                            "Default Applies To"
                                                            <select
                                                                class="input py-2 text-xs"
                                                                prop:value=move || manifest_sig.get().channels.get(&k_scope_r).map(|c| scope_to_str(c.applies_to)).unwrap_or("hunted")
                                                                on:change=move |ev| {
                                                                    let v = scope_from_str(&event_target_value(&ev));
                                                                    manifest_sig.update(|m| {
                                                                        if let Some(c) = m.channels.get_mut(&k_scope_w) {
                                                                            c.applies_to = v;
                                                                        }
                                                                    });
                                                                }
                                                            >
                                                                <option value="hunted">"Hunted only"</option>
                                                                <option value="all">"All teams"</option>
                                                                <option value="none">"Off (no cap)"</option>
                                                            </select>
                                                        </label>

                                                        <label class="field-label">
                                                            "Max Active"
                                                            <input
                                                                type="number"
                                                                min="0"
                                                                max="10"
                                                                class="input py-2 text-xs font-mono"
                                                                prop:value=move || manifest_sig.get().channels.get(&k_max_r).map(|c| c.max_active.to_string()).unwrap_or_else(|| "1".into())
                                                                on:input=move |ev| {
                                                                    if let Ok(v) = event_target_value(&ev).parse::<u8>() {
                                                                        manifest_sig.update(|m| {
                                                                            if let Some(c) = m.channels.get_mut(&k_max_w) {
                                                                                c.max_active = v;
                                                                            }
                                                                        });
                                                                    }
                                                                }
                                                            />
                                                        </label>

                                                        <label class="field-label">
                                                            "Cooldown (sec)"
                                                            <input
                                                                type="number"
                                                                min="0"
                                                                class="input py-2 text-xs font-mono"
                                                                prop:value=move || manifest_sig.get().channels.get(&k_cd_r).map(|c| c.cooldown_secs.to_string()).unwrap_or_else(|| "120".into())
                                                                on:input=move |ev| {
                                                                    if let Ok(v) = event_target_value(&ev).parse::<u32>() {
                                                                        manifest_sig.update(|m| {
                                                                            if let Some(c) = m.channels.get_mut(&k_cd_w) {
                                                                                c.cooldown_secs = v;
                                                                            }
                                                                        });
                                                                    }
                                                                }
                                                            />
                                                        </label>
                                                    </div>
                                                </div>
                                            }
                                        })
                                        .collect_view()}
                                </div>
                            }
                            .into_any()
                        }
                    }}
                </div>

                // Add new channel row
                <div class="divider pt-4 space-y-3">
                    <p class="field-label">"Add Custom Channel"</p>
                    <div class="grid grid-cols-1 gap-3 sm:grid-cols-4 items-end">
                        <label class="field-label">
                            "Channel Key"
                            <input
                                type="text"
                                placeholder="e.g. stealth_intel"
                                class="input py-2 text-xs font-mono"
                                prop:value=move || new_ch_key.get()
                                on:input=move |ev| new_ch_key.set(event_target_value(&ev))
                            />
                        </label>
                        <label class="field-label sm:col-span-2">
                            "Friendly Name"
                            <input
                                type="text"
                                placeholder="e.g. Stealth & Intel"
                                class="input py-2 text-xs"
                                prop:value=move || new_ch_name.get()
                                on:input=move |ev| new_ch_name.set(event_target_value(&ev))
                            />
                        </label>
                        <div class="flex items-center gap-2">
                            <input
                                type="color"
                                class="h-9 w-11 cursor-pointer rounded border border-slate-700 bg-slate-950 p-0.5"
                                prop:value=move || new_ch_color.get()
                                on:input=move |ev| new_ch_color.set(event_target_value(&ev))
                            />
                            <button
                                type="button"
                                class="btn-secondary flex-1 py-2 text-xs"
                                on:click=move |_| {
                                    ch_key_err.set(None);
                                    let key = new_ch_key
                                        .get_untracked()
                                        .trim()
                                        .to_ascii_lowercase()
                                        .replace(' ', "_");
                                    let name = new_ch_name.get_untracked().trim().to_string();
                                    if key.is_empty() || name.is_empty() {
                                        return;
                                    }
                                    if manifest_sig.get_untracked().channels.contains_key(&key) {
                                        ch_key_err.set(Some(format!(
                                            "Channel '{key}' already exists — edit it above instead of re-adding."
                                        )));
                                        return;
                                    }
                                    let color = new_ch_color.get_untracked();
                                    manifest_sig.update(|m| {
                                        m.channels.insert(
                                            key,
                                            CurseChannelDef {
                                                name,
                                                description: String::new(),
                                                icon: None,
                                                color,
                                                applies_to: ChannelScope::Hunted,
                                                max_active: 1,
                                                cooldown_secs: 120,
                                            },
                                        );
                                    });
                                    new_ch_key.set(String::new());
                                    new_ch_name.set(String::new());
                                }
                            >
                                "+ Add Channel"
                            </button>
                        </div>
                    </div>
                </div>
            </section>
        </div>
    }
}
