use super::controls::{ColorField, EditorToolbar, ManifestDraft};
use leptos::prelude::*;

use crate::{
    card_type::{those, CardKind},
    card_view::safe_css_color,
    schema::{ChannelDef, ChannelScope, LoadedPack},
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
    let draft = ManifestDraft::new(&pack, dirty, on_saved);
    let save_pending = draft.action.pending();
    let manifest_sig = draft.value;
    let ch_key_err = RwSignal::new(Option::<String>::None);

    // New channel form
    let new_ch_key = RwSignal::new(String::new());
    let new_ch_name = RwSignal::new(String::new());
    let new_ch_color = RwSignal::new("#06b6d4".to_string());

    let channel_keys =
        Memo::new(move |_| manifest_sig.with(|m| m.channels.keys().cloned().collect::<Vec<_>>()));

    view! {
        <fieldset class="min-w-0 space-y-5" disabled=save_pending>
            <EditorToolbar label="Save settings" dirty=dirty pending=save_pending
                result=draft.action.value() save=draft.save />
            // 1. Pack Metadata ([pack])
            <section class="card space-y-4">
                <div class="flex flex-wrap items-center justify-between gap-2">
                    <div>
                        <h3 class="mt-0.5 section-title">"Pack settings"</h3>
                    </div>
                </div>

                <div class="grid grid-cols-1 gap-4 sm:grid-cols-3">
                    <label class="field-label">
                        "Pack ID"
                        <input form="studio-save"
                            type="text"
                            disabled
                            class="input font-mono"
                            prop:value=move || manifest_sig.get().pack.id
                        />
                    </label>
                    <label class="field-label">
                        "Display name"
                        <input form="studio-save"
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
                        <input form="studio-save"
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
                        <input form="studio-save"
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
                        <input form="studio-save"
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
                    <input form="studio-save"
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

            // 2. Channels ([channels.*])
            <section class="card space-y-5">
                <div class="flex flex-wrap items-center justify-between gap-2">
                    <div>
                        <h3 class="mt-0.5 section-title">{format!("{} channels", CardKind::first_or_any(|t| t.channels).name)}</h3>
                        <p class="section-subtitle">
                            "Set the default limits and cooldowns. The Gamemaster can override them for each game."
                        </p>
                    </div>
                </div>

                // Existing channels list
                <div class="space-y-3">
                    {move || {
                        let keys = channel_keys.get();
                        if keys.is_empty() {
                            view! {
                                <p class="empty-state">
                                    "No custom channels. The default channels apply automatically."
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
                                            let k_scope_r = ck.clone();
                                            let k_scope_w = ck.clone();
                                            let k_limit = ck.clone();
                                            let k_max_r = ck.clone();
                                            let k_max_w = ck.clone();
                                            let k_cd_r = ck.clone();
                                            let k_cd_w = ck.clone();
                                            let k_handoff_r = ck.clone();
                                            let k_handoff_w = ck.clone();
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
                                                            "Channel name"
                                                            <input form="studio-save"
                                                                type="text"
                                                                class="input"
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
                                                            "Description"
                                                            <input form="studio-save"
                                                                type="text"
                                                                class="input"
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

                                                    <div class="form-grid lg:grid-cols-4">
                                                        <ColorField
                                                            label="Badge color"
                                                            color=Signal::derive(move || manifest_sig.with(|m| {
                                                                m.channels.get(&k_color_r).map(|c| c.color.clone()).unwrap_or_default()
                                                            }))
                                                            change=Callback::new(move |color| manifest_sig.update(|m| {
                                                                if let Some(c) = m.channels.get_mut(&k_color_w) {
                                                                    c.color = color;
                                                                }
                                                            }))
                                                        />
                                                        <label class="field-label">
                                                            "Protects"
                                                            <select form="studio-save"
                                                                class="input"
                                                                prop:value=move || manifest_sig.get().channels.get(&k_scope_r).map(|c| scope_to_str(c.applies_to)).unwrap_or("all")
                                                                on:change=move |ev| {
                                                                    let v = scope_from_str(&event_target_value(&ev));
                                                                    manifest_sig.update(|m| {
                                                                        if let Some(c) = m.channels.get_mut(&k_scope_w) {
                                                                            c.applies_to = v;
                                                                        }
                                                                    });
                                                                }
                                                            >
                                                                <option value="all">"Everyone"</option>
                                                                <option value="hunted">"Hunted only"</option>
                                                                <option value="none">"Nobody (no limit)"</option>
                                                            </select>
                                                        </label>

                                                        <label class="field-label">
                                                            "Max active"
                                                            <input form="studio-save"
                                                                type="number"
                                                                min=move || manifest_sig.with(|m| {
                                                                    if m.channels.get(&k_limit).is_some_and(|c| c.applies_to == ChannelScope::None) { "0" } else { "1" }
                                                                })
                                                                max="255" required
                                                                class="input font-mono"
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
                                                            "Cooldown (seconds)"
                                                            <input form="studio-save" required max="4294967295"
                                                                type="number"
                                                                min="0"
                                                                class="input font-mono"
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

                                                    <label class="inline-flex items-center gap-2 text-sm text-slate-300 cursor-pointer">
                                                        <input form="studio-save"
                                                            type="checkbox"
                                                            prop:checked=move || manifest_sig.with(|m| {
                                                                m.channels.get(&k_handoff_r).is_some_and(|c| c.clears_on_handoff)
                                                            })
                                                            on:change=move |ev| {
                                                                let checked = event_target_checked(&ev);
                                                                manifest_sig.update(|m| {
                                                                    if let Some(c) = m.channels.get_mut(&k_handoff_w) {
                                                                        c.clears_on_handoff = checked;
                                                                    }
                                                                });
                                                            }
                                                        />
                                                        {format!("End these {} and reset the cooldown when The Box changes hands", those(|t| t.channels))}
                                                    </label>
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

                {move || ch_key_err.get().map(|e| view! { <div role="alert" class="alert-error">{e}</div> })}
                // Add new channel row
                <form class="divider pt-4 space-y-3"
                    on:submit=move |ev| {
                        ev.prevent_default();
                        ch_key_err.set(None);
                        let key = new_ch_key
                            .get_untracked()
                            .trim()
                            .to_ascii_lowercase()
                            .replace(' ', "_");
                        let name = new_ch_name.get_untracked().trim().to_string();
                        if !crate::schema::is_valid_pack_id(&key) || name.is_empty() {
                        ch_key_err.set(Some("Enter a name and a key of up to 64 lowercase letters, digits, hyphens or underscores.".into()));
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
                                ChannelDef {
                                    name,
                                    description: String::new(),
                                    icon: None,
                                    color,
                                    applies_to: ChannelScope::All,
                                    max_active: 1,
                                    cooldown_secs: 120,
                                    clears_on_handoff: false,
                                },
                            );
                        });
                        new_ch_key.set(String::new());
                        new_ch_name.set(String::new());
                    }
                >
                    <p class="field-label">"Add custom channel"</p>
                    <div class="form-grid items-end lg:grid-cols-4">
                        <label class="field-label">
                            "Channel key"
                            <input required
                                type="text"
                                placeholder="e.g. stealth_intel"
                                class="input font-mono"
                                prop:value=move || new_ch_key.get()
                                on:input=move |ev| new_ch_key.set(event_target_value(&ev))
                            />
                        </label>
                        <label class="field-label lg:col-span-2">
                            "Channel name"
                            <input required
                                type="text"
                                placeholder="e.g. Stealth & Intel"
                                class="input"
                                prop:value=move || new_ch_name.get()
                                on:input=move |ev| new_ch_name.set(event_target_value(&ev))
                            />
                        </label>
                        <div class="flex flex-wrap items-end gap-2">
                            <label class="field-label">
                                "Color"
                                <input
                                    type="color"
                                    class="h-9 w-11 cursor-pointer rounded border border-slate-700 bg-slate-950 p-0.5"
                                    prop:value=move || new_ch_color.get()
                                    on:input=move |ev| new_ch_color.set(event_target_value(&ev))
                                />
                            </label>
                            <button
                                type="submit"
                                class="btn-secondary flex-1 py-2 text-xs"
                            >
                                "+ Add Channel"
                            </button>
                        </div>
                    </div>
                </form>
            </section>
        </fieldset>
    }
}
