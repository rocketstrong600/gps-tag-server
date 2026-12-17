use std::collections::BTreeSet;

use leptos::prelude::*;
use leptos_router::components::A;

use crate::{
    api::packs::{
        admin_get_game_pack_snapshot, admin_get_game_packs_setup,
        AdminResetGameChannelOverride, AdminSaveGameChannelOverride, AdminToggleGamePack,
    },
    card_packs::ChannelScope,
    models::{GameChannelConfig, GameStatus},
    ui::{
        card_view::{safe_css_color, CardView, PackFontsStyle},
        events::use_live_events,
    },
};

fn scope_label(scope: ChannelScope) -> &'static str {
    match scope {
        ChannelScope::Hunted => "Hunted only",
        ChannelScope::All => "All teams",
        ChannelScope::None => "Off (no cap)",
    }
}

fn scope_to_value(scope: ChannelScope) -> &'static str {
    match scope {
        ChannelScope::Hunted => "hunted",
        ChannelScope::All => "all",
        ChannelScope::None => "none",
    }
}

fn scope_from_value(val: &str) -> ChannelScope {
    match val {
        "all" => ChannelScope::All,
        "none" => ChannelScope::None,
        _ => ChannelScope::Hunted,
    }
}

#[component]
pub fn AdminGamePacksPanel(game_id: i64, status: GameStatus) -> impl IntoView {
    if status == GameStatus::Setup {
        view! { <AdminGamePacksSetup game_id=game_id /> }.into_any()
    } else {
        view! { <AdminGamePackSnapshotView game_id=game_id /> }.into_any()
    }
}

#[component]
fn AdminGamePacksSetup(game_id: i64) -> impl IntoView {
    let live = use_live_events();
    let toggle_pack = ServerAction::<AdminToggleGamePack>::new();
    let save_channel = ServerAction::<AdminSaveGameChannelOverride>::new();
    let reset_channel = ServerAction::<AdminResetGameChannelOverride>::new();

    let setup = Resource::new(
        move || {
            (
                game_id,
                toggle_pack.version().get(),
                save_channel.version().get(),
                reset_channel.version().get(),
                live.game_tick.get(),
            )
        },
        |(gid, ..)| admin_get_game_packs_setup(gid),
    );

    view! {
        <section class="card space-y-5">
            <div class="flex flex-wrap items-center justify-between gap-2">
                <div>
                    <p class="eyebrow">"Card Packs & Curse Channels"</p>
                    <h3 class="mt-0.5 section-title">"Game Pack Setup"</h3>
                    <p class="section-subtitle">
                        "Choose packs and tune Curse Channel limits before starting — everything snapshots into SQLite on launch."
                    </p>
                </div>
                <A href="/admin/packs" attr:class="btn-ghost">
                    "Open Card Studio →"
                </A>
            </div>

            {move || match toggle_pack.value().get() {
                Some(Err(e)) => view! { <div class="alert-error">{format!("{e}")}</div> }.into_any(),
                _ => ().into_any(),
            }}
            {move || match save_channel.value().get() {
                Some(Err(e)) => view! { <div class="alert-error">{format!("{e}")}</div> }.into_any(),
                _ => ().into_any(),
            }}
            {move || match reset_channel.value().get() {
                Some(Err(e)) => view! { <div class="alert-error">{format!("{e}")}</div> }.into_any(),
                _ => ().into_any(),
            }}

            <Transition fallback=|| view! { <p class="loading-text">"Loading pack configuration..."</p> }>
                {move || {
                    setup.get().map(|res| match res {
                        Ok(state) => {
                            let enabled_set: BTreeSet<String> =
                                state.enabled_pack_ids.iter().cloned().collect();
                            let available_ids: BTreeSet<String> = state
                                .available_packs
                                .iter()
                                .map(|p| p.id.clone())
                                .collect();
                            // B8: Show missing/broken enabled packs so GM can remove them and unblock Start.
                            let missing_enabled_ids: Vec<String> = state
                                .enabled_pack_ids
                                .into_iter()
                                .filter(|id| !available_ids.contains(id))
                                .collect();

                            view! {
                                <div class="space-y-5">
                                    // 1. Installed Packs toggle list
                                    <div class="space-y-2">
                                        <div class="flex items-center justify-between">
                                            <p class="field-label">"Enabled Packs"</p>
                                            <span class="meta-text">
                                                {format!(
                                                    "{} / {} enabled",
                                                    enabled_set.len(),
                                                    state.available_packs.len()
                                                )}
                                            </span>
                                        </div>

                                        {(!missing_enabled_ids.is_empty()).then(|| view! {
                                            <div class="space-y-2">
                                                {missing_enabled_ids
                                                    .into_iter()
                                                    .map(|missing_id| {
                                                        let mid_remove = missing_id.clone();
                                                        view! {
                                                            <div class="alert-error flex flex-wrap items-center justify-between gap-2">
                                                                <div class="min-w-0">
                                                                    <p class="font-semibold">
                                                                        {format!("Missing or unreadable pack: {missing_id}")}
                                                                    </p>
                                                                    <p class="text-xs opacity-90">
                                                                        "This pack is enabled for this game but could not be loaded from disk. Remove it or restore it in Card Studio before starting."
                                                                    </p>
                                                                </div>
                                                                <button
                                                                    type="button"
                                                                    disabled=toggle_pack.pending()
                                                                    class="btn-danger-sm shrink-0"
                                                                    on:click=move |_| {
                                                                        toggle_pack.dispatch(AdminToggleGamePack {
                                                                            game_id,
                                                                            pack_id: mid_remove.clone(),
                                                                            enabled: false,
                                                                        });
                                                                    }
                                                                >
                                                                    "Remove"
                                                                </button>
                                                            </div>
                                                        }
                                                    })
                                                    .collect_view()}
                                            </div>
                                        })}

                                        {if state.available_packs.is_empty() {
                                            view! {
                                                <p class="empty-state">"No card packs installed in packs_dir."</p>
                                            }
                                                .into_any()
                                        } else {
                                            view! {
                                                <div class="space-y-2">
                                                    {state
                                                        .available_packs
                                                        .into_iter()
                                                        .map(|pack| {
                                                            let is_enabled = enabled_set.contains(&pack.id);
                                                            let pid = pack.id.clone();
                                                            let has_errors = pack.error_count > 0;
                                                            let row_cls = if is_enabled {
                                                                "list-item-active"
                                                            } else {
                                                                "list-item"
                                                            };

                                                            view! {
                                                                <div class=row_cls>
                                                                    <div class="min-w-0 space-y-0.5">
                                                                        <div class="flex flex-wrap items-center gap-2">
                                                                            <span class="truncate font-semibold text-slate-100">
                                                                                {pack.name}
                                                                            </span>
                                                                            <span class="badge-muted font-mono">
                                                                                {format!("v{}", pack.version)}
                                                                            </span>
                                                                            {if has_errors {
                                                                                view! {
                                                                                    <span class="badge-rose">
                                                                                        {format!("{} errors", pack.error_count)}
                                                                                    </span>
                                                                                }
                                                                                    .into_any()
                                                                            } else {
                                                                                view! { <span class="badge-emerald">"Valid"</span> }.into_any()
                                                                            }}
                                                                        </div>
                                                                        <p class="meta-text">
                                                                            {format!(
                                                                                "{} cards ({} Challenges · {} Curses · {} Power-Ups)",
                                                                                pack.card_count,
                                                                                pack.challenge_count,
                                                                                pack.curse_count,
                                                                                pack.powerup_count
                                                                            )}
                                                                        </p>
                                                                    </div>

                                                                    <button
                                                                        type="button"
                                                                        disabled=toggle_pack.pending()
                                                                        class=if is_enabled { "btn-secondary shrink-0" } else { "btn-primary w-auto shrink-0" }
                                                                        on:click=move |_| {
                                                                            toggle_pack.dispatch(AdminToggleGamePack {
                                                                                game_id,
                                                                                pack_id: pid.clone(),
                                                                                enabled: !is_enabled,
                                                                            });
                                                                        }
                                                                    >
                                                                        {if is_enabled { "Enabled ✓" } else { "Enable" }}
                                                                    </button>
                                                                </div>
                                                            }
                                                        })
                                                        .collect_view()}
                                                </div>
                                            }
                                                .into_any()
                                        }}
                                    </div>

                                    // 2. Per-game Curse Channel overrides
                                    <div class="divider pt-4 space-y-3">
                                        <div>
                                            <p class="field-label">"Curse Channel Rules (Per-Game)"</p>
                                            <p class="field-hint">
                                                "Adjust for small or large games — e.g. disable Hunted limits or shorten cooldowns for a 2–3 team game."
                                            </p>
                                        </div>

                                        <div class="space-y-2.5">
                                            {
                                                let all_channels_snapshot = state.channels.clone();
                                                state
                                                    .channels
                                                    .into_iter()
                                                    .map(|ch| {
                                                        view! {
                                                            <ChannelOverrideRow
                                                                game_id=game_id
                                                                channel=ch
                                                                all_channels=all_channels_snapshot.clone()
                                                                save_channel=save_channel
                                                                reset_channel=reset_channel
                                                            />
                                                        }
                                                    })
                                                    .collect_view()
                                            }
                                        </div>
                                    </div>
                                </div>
                            }
                                .into_any()
                        }
                        Err(e) => view! {
                            <div class="alert-error">{format!("Could not load pack setup: {e}")}</div>
                        }
                        .into_any(),
                    })
                }}
            </Transition>
        </section>
    }
}

/// Resolve a channel's full merge chain and effective terminal rule summary (U9).
fn describe_effective_channel(
    channel: &GameChannelConfig,
    all_channels: &[GameChannelConfig],
) -> String {
    let mut visited = BTreeSet::new();
    let mut chain_names = vec![channel.name.clone()];
    let mut cur = channel;
    while let Some(next_key) = cur.merge_into.as_deref() {
        if !visited.insert(cur.channel_key.as_str()) {
            return format!("{} · Merge cycle detected!", chain_names.join(" → "));
        }
        if let Some(next_ch) = all_channels.iter().find(|c| c.channel_key == next_key) {
            chain_names.push(next_ch.name.clone());
            cur = next_ch;
        } else {
            return format!(
                "{} → {next_key} (missing target — reset or re-enable pack)",
                chain_names.join(" → ")
            );
        }
    }
    let rule = match cur.applies_to {
        ChannelScope::None => "Unlimited (limits disabled)".to_string(),
        scope => format!(
            "{} · {} active · {}s cooldown",
            scope_label(scope),
            cur.max_active,
            cur.cooldown_secs
        ),
    };
    if chain_names.len() > 1 {
        format!("{} · {rule}", chain_names.join(" → "))
    } else {
        rule
    }
}

#[component]
fn ChannelOverrideRow(
    game_id: i64,
    channel: GameChannelConfig,
    all_channels: Vec<GameChannelConfig>,
    save_channel: ServerAction<AdminSaveGameChannelOverride>,
    reset_channel: ServerAction<AdminResetGameChannelOverride>,
) -> impl IntoView {
    let key = channel.channel_key.clone();
    let key_reset = channel.channel_key.clone();
    let is_overridden = channel.is_overridden;
    let source_packs = channel.source_packs.clone();
    let effective_summary = describe_effective_channel(&channel, &all_channels);
    let safe_dot_color = safe_css_color(&channel.color, "#ef4444");

    let scope_sig = RwSignal::new(scope_to_value(channel.applies_to).to_string());
    let max_sig = RwSignal::new(channel.max_active.to_string());
    let cd_sig = RwSignal::new(channel.cooldown_secs.to_string());
    let merge_sig = RwSignal::new(channel.merge_into.clone().unwrap_or_default());
    let parse_err = RwSignal::new(Option::<String>::None);

    let other_channels: Vec<(String, String)> = all_channels
        .into_iter()
        .filter(|c| c.channel_key != channel.channel_key)
        .map(|c| (c.channel_key, c.name))
        .collect();
    let target_name_lookup = other_channels.clone();

    view! {
        <div class="card-subtle space-y-3">
            <div class="flex flex-wrap items-center justify-between gap-2">
                <div class="flex flex-wrap items-center gap-2">
                    <span
                        class="h-2.5 w-2.5 rounded-full shrink-0"
                        style=format!("background-color: {};", safe_dot_color)
                    ></span>
                    <span class="font-semibold text-slate-100">{channel.name}</span>
                    <code class="meta-text">{channel.channel_key}</code>
                    {(!source_packs.is_empty()).then(|| {
                        let label = if source_packs.len() == 1 {
                            source_packs[0].clone()
                        } else {
                            format!("{} packs", source_packs.len())
                        };
                        let title = format!("Used by: {}", source_packs.join(", "));
                        view! {
                            <span class="badge-muted" title=title>{label}</span>
                        }
                    })}
                    {is_overridden.then(|| {
                        if let Some(target_key) = &channel.merge_into {
                            let target_friendly = target_name_lookup
                                .iter()
                                .find(|(k, _)| k == target_key)
                                .map(|(_, n)| n.clone())
                                .unwrap_or_else(|| target_key.clone());
                            view! {
                                <span class="badge-amber">
                                    {format!("Merged → {target_friendly}")}
                                </span>
                            }
                            .into_any()
                        } else {
                            view! { <span class="badge-cyan">"Overridden"</span> }.into_any()
                        }
                    })}
                </div>
                <span class="meta-text">{effective_summary}</span>
            </div>

            {(!channel.description.is_empty()).then(|| view! {
                <p class="text-xs text-slate-400">{channel.description}</p>
            })}

            {(!other_channels.is_empty()).then(|| view! {
                <label class="field-label">
                    "Merge Into Another Channel (Optional)"
                    <select
                        class="input py-2 text-xs"
                        prop:value=move || merge_sig.get()
                        on:change=move |ev| merge_sig.set(event_target_value(&ev))
                    >
                        <option value="">"Keep separate (own channel)"</option>
                        {other_channels
                            .into_iter()
                            .map(|(ck, cname)| {
                                view! {
                                    <option value=ck.clone()>
                                        {format!("Merge into {cname} ({ck})")}
                                    </option>
                                }
                            })
                            .collect_view()}
                    </select>
                </label>
            })}

            <Show
                when=move || merge_sig.get().is_empty()
                fallback=|| view! {
                    <p class="alert-info text-xs">
                        "All cards on this channel will be rewritten onto the target channel when the game starts, sharing its limit, cooldown, and friendly name."
                    </p>
                }
            >
                <div class="grid grid-cols-1 gap-3 sm:grid-cols-3">
                    <label class="field-label">
                        "Applies To"
                        <select
                            class="input py-2 text-xs"
                            prop:value=move || scope_sig.get()
                            on:change=move |ev| scope_sig.set(event_target_value(&ev))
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
                            prop:value=move || max_sig.get()
                            on:input=move |ev| max_sig.set(event_target_value(&ev))
                        />
                    </label>

                    <label class="field-label">
                        "Cooldown (sec)"
                        <input
                            type="number"
                            min="0"
                            class="input py-2 text-xs font-mono"
                            prop:value=move || cd_sig.get()
                            on:input=move |ev| cd_sig.set(event_target_value(&ev))
                        />
                    </label>
                </div>
            </Show>

            {move || parse_err.get().map(|e| view! { <div class="alert-error text-xs">{e}</div> })}

            <div class="flex items-center justify-end gap-2 pt-1">
                {is_overridden.then(|| view! {
                    <button
                        type="button"
                        disabled=reset_channel.pending()
                        class="btn-ghost py-1.5 text-xs"
                        on:click=move |_| {
                            parse_err.set(None);
                            reset_channel.dispatch(AdminResetGameChannelOverride {
                                game_id,
                                channel_key: key_reset.clone(),
                            });
                        }
                    >
                        "Reset to Pack Default"
                    </button>
                })}
                <button
                    type="button"
                    disabled=save_channel.pending()
                    class="btn-secondary py-1.5 text-xs"
                    on:click=move |_| {
                        parse_err.set(None);
                        let raw_merge = merge_sig.get_untracked();
                        let merge_into = (!raw_merge.trim().is_empty()).then_some(raw_merge);
                        let applies_to = scope_from_value(&scope_sig.get_untracked());
                        let (max_active, cooldown_secs) = if merge_into.is_some() {
                            (1, 0)
                        } else {
                            let Ok(ma) = max_sig.get_untracked().trim().parse::<u8>() else {
                                parse_err.set(Some("Max Active must be a whole number (0–255).".to_string()));
                                return;
                            };
                            if ma == 0 && applies_to != ChannelScope::None {
                                parse_err.set(Some("Max Active must be >= 1 (or set Applies To = Off).".to_string()));
                                return;
                            }
                            let Ok(cd) = cd_sig.get_untracked().trim().parse::<u32>() else {
                                parse_err.set(Some("Cooldown (sec) must be a whole number >= 0.".to_string()));
                                return;
                            };
                            (ma, cd)
                        };
                        save_channel.dispatch(AdminSaveGameChannelOverride {
                            game_id,
                            channel_key: key.clone(),
                            applies_to,
                            max_active,
                            cooldown_secs,
                            merge_into,
                        });
                    }
                >
                    "Save Override"
                </button>
            </div>
        </div>
    }
}

#[component]
fn AdminGamePackSnapshotView(game_id: i64) -> impl IntoView {
    let show_cards = RwSignal::new(false);
    let snapshot = Resource::new(move || game_id, admin_get_game_pack_snapshot);

    view! {
        <section class="card space-y-4">
            <div class="flex flex-wrap items-center justify-between gap-2">
                <div>
                    <p class="eyebrow">"Immutable SQLite Snapshot"</p>
                    <h3 class="mt-0.5 section-title">"Frozen Card Packs & Channels"</h3>
                </div>
                <span class="badge-emerald">"Locked at Start"</span>
            </div>

            <Transition fallback=|| view! { <p class="loading-text">"Loading frozen pack snapshot..."</p> }>
                {move || {
                    snapshot.get().map(|res| match res {
                        Ok(snap) => {
                            let total_cards = snap.cards.len();
                            let pack_list = if snap.pack_ids.is_empty() {
                                "None".to_string()
                            } else {
                                snap.pack_ids.join(", ")
                            };
                            let cards = snap.cards;

                            view! {
                                <div class="space-y-4">
                                    <p class="meta-text">
                                        {format!(
                                            "Packs: {pack_list} · {total_cards} cards ({} Challenges · {} Curses · {} Power-Ups)",
                                            snap.challenge_count, snap.curse_count, snap.powerup_count
                                        )}
                                    </p>

                                    {(!snap.channels.is_empty()).then(|| view! {
                                        <div class="flex flex-wrap gap-2">
                                            {snap
                                                .channels
                                                .into_iter()
                                                .map(|ch| {
                                                    let summary = if ch.applies_to == ChannelScope::None {
                                                        format!("{}: Off", ch.name)
                                                    } else {
                                                        format!(
                                                            "{}: {} · max {} · {}s cd",
                                                            ch.name,
                                                            scope_label(ch.applies_to),
                                                            ch.max_active,
                                                            ch.cooldown_secs
                                                        )
                                                    };
                                                    view! {
                                                        <span class="badge-muted">
                                                            <span
                                                                class="h-2 w-2 rounded-full"
                                                                style=format!("background-color: {};", ch.color)
                                                            ></span>
                                                            {summary}
                                                        </span>
                                                    }
                                                })
                                                .collect_view()}
                                        </div>
                                    })}

                                    {(total_cards > 0).then(|| view! {
                                        <div class="space-y-3">
                                            <button
                                                type="button"
                                                class="btn-ghost"
                                                on:click=move |_| show_cards.update(|v| *v = !*v)
                                            >
                                                {move || {
                                                    if show_cards.get() {
                                                        "Hide Snapshotted Cards"
                                                    } else {
                                                        "Preview Snapshotted Cards"
                                                    }
                                                }}
                                            </button>

                                            <Show when=move || show_cards.get()>
                                                <div class="flex flex-wrap gap-4 pt-1">
                                                    {cards
                                                        .iter()
                                                        .map(|item| {
                                                            let asset_base = format!(
                                                                "/api/games/{}/pack-assets/{}",
                                                                game_id, item.pack_id
                                                            );
                                                            view! {
                                                                <div class="w-40 space-y-1">
                                                                    <PackFontsStyle
                                                                        pack_id=item.pack_id.clone()
                                                                        fonts=item.fonts.clone()
                                                                        asset_base_url=asset_base.clone()
                                                                    />
                                                                    <CardView
                                                                        pack_id=item.pack_id.clone()
                                                                        card=item.card.clone()
                                                                        template=item.template.clone()
                                                                        fonts=item.fonts.clone()
                                                                        channel=item.channel.clone()
                                                                        asset_base_url=Some(asset_base)
                                                                        interactive_flip=true
                                                                    />
                                                                </div>
                                                            }
                                                        })
                                                        .collect_view()}
                                                </div>
                                            </Show>
                                        </div>
                                    })}
                                </div>
                            }
                                .into_any()
                        }
                        Err(e) => view! {
                            <div class="alert-error">{format!("Could not load snapshot: {e}")}</div>
                        }
                        .into_any(),
                    })
                }}
            </Transition>
        </section>
    }
}
