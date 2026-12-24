use std::collections::BTreeSet;

use leptos::prelude::*;
use leptos_router::components::A;

use crate::{
    api::packs::{
        admin_get_game_pack_snapshot, admin_get_game_packs_setup, AdminRefreshGamePacks,
        AdminResetGameChannelOverride, AdminSaveGameChannelOverride, AdminSetGameCardIncluded,
        AdminToggleGamePack,
    },
    card_packs::ChannelScope,
    duration,
    models::{GameChannelConfig, PackRefresh, ServerEvent, StandingCardSetup},
    ui::{
        alert, error_note, error_text, failure,
        admin::{controls::plural, unsaved::{Edit, SaveButton, Unsaved}},
        buttons::{Confirm, Switch},
        card_view::{safe_css_color, CardView, PackFontsStyle},
        events::{use_live_events, Feed},
    },
};

fn scope_label(scope: ChannelScope) -> &'static str {
    match scope {
        ChannelScope::Hunted => "Hunted only",
        ChannelScope::All => "Everyone",
        ChannelScope::None => "No limit",
    }
}

fn cooldown_text(secs: u32) -> String {
    match secs {
        0 => "no cooldown".into(),
        secs => format!("{} cooldown", duration::short(secs.into())),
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
pub fn AdminGamePacksPanel(
    game_id: i64,
    setup: bool,
    /// The game is running or paused, so it can take Card Studio edits.
    refreshable: Signal<bool>,
) -> impl IntoView {
    if setup {
        view! { <AdminGamePacksSetup game_id=game_id /> }.into_any()
    } else {
        view! { <AdminGamePackSnapshotView game_id=game_id refreshable=refreshable /> }.into_any()
    }
}

/// What a refresh changed, in a sentence.
fn refresh_summary(refresh: &PackRefresh) -> String {
    if refresh.updated == 0 && refresh.added.is_empty() {
        return "Artwork and layouts refreshed. No card changed.".to_string();
    }
    let mut parts = vec![format!(
        "Artwork and layouts refreshed; updated {} card{}",
        refresh.updated,
        if refresh.updated == 1 { "" } else { "s" }
    )];
    if !refresh.added.is_empty() {
        parts.push(format!("added {}", refresh.added.join(", ")));
    }
    format!("{}.", parts.join("; "))
}

/// Brings a game in progress up to date with the packs as Card Studio left
/// them, after a confirmation.
#[component]
fn RefreshPacks(game_id: i64) -> impl IntoView {
    let live = use_live_events();
    let refresh = ServerAction::<AdminRefreshGamePacks>::new();
    live.after_write(refresh.value(), ServerEvent::PacksChanged { game_id });
    view! {
        <div class="space-y-2">
            <Confirm label=Signal::derive(move || if refresh.pending().get() { "Refreshing…" } else { "Refresh from Card Studio" }.to_string())
                class="btn-secondary" safe=true title="Refresh this game's cards?".to_string()
                text="Every card, in the decks and in hands, takes its pack's wording and artwork as they are now in Card Studio. Curse limits and cooldowns stay as the game started."
                action="Refresh cards" disabled=refresh.pending()
                on_confirm=move |()| { refresh.dispatch(AdminRefreshGamePacks { game_id }); } />
            {move || refresh.value().get().map(|result| match result {
                Ok(done) => view! { <p class="alert-success text-sm" role="status">{refresh_summary(&done)}</p> }.into_any(),
                Err(e) => view! { <p class="alert-error text-sm whitespace-pre-line" role="alert">{error_text(&e)}</p> }.into_any(),
            })}
        </div>
    }
}

/// The enabled packs' standing cards, such as *Photo Tag*: each is in every
/// team's hand all game unless it's switched off here.
#[component]
fn StandingCards(
    game_id: i64,
    cards: Vec<StandingCardSetup>,
    set_card: ServerAction<AdminSetGameCardIncluded>,
) -> impl IntoView {
    view! {
        <div class="divider pt-4 space-y-3">
            <div>
                <p class="field-label">"Always in hand"</p>
                <p class="field-hint">"Every team holds these all game. Switch one off to leave it out of this game."</p>
            </div>
            <div class="space-y-2">
                {cards.into_iter().map(|card| {
                    let StandingCardSetup { pack_id, card_id, title, body, included } = card;
                    view! {
                        <div class="panel-row">
                            <div class="min-w-0 space-y-0.5">
                                <span class="font-semibold text-slate-100">{title.clone()}</span>
                                <p class="meta-text">{body}</p>
                            </div>
                            <Switch label=title on=included disabled=set_card.pending()
                                on_toggle=move |included| {
                                    set_card.dispatch(AdminSetGameCardIncluded {
                                        game_id,
                                        pack_id: pack_id.clone(),
                                        card_id: card_id.clone(),
                                        included,
                                    });
                                } />
                        </div>
                    }
                }).collect_view()}
            </div>
        </div>
    }
}

#[component]
fn AdminGamePacksSetup(game_id: i64) -> impl IntoView {
    let live = use_live_events();
    let toggle_pack = ServerAction::<AdminToggleGamePack>::new();
    let save_channel = ServerAction::<AdminSaveGameChannelOverride>::new();
    let reset_channel = ServerAction::<AdminResetGameChannelOverride>::new();
    let set_card = ServerAction::<AdminSetGameCardIncluded>::new();

    live.after_write(toggle_pack.value(), ServerEvent::PacksChanged { game_id });
    live.after_write(set_card.value(), ServerEvent::PacksChanged { game_id });
    live.after_write(save_channel.value(), ServerEvent::PacksChanged { game_id });
    live.after_write(reset_channel.value(), ServerEvent::PacksChanged { game_id });
    let setup = Resource::new(
        move || live.version(Feed::Packs(game_id)),
        move |_| admin_get_game_packs_setup(game_id),
    );

    let channels = Memo::new(move |last: Option<&Vec<GameChannelConfig>>| {
        setup.with(|setup| match setup {
            Some(Ok(setup)) => setup.channels.clone(),
            // A failed refetch leaves what's being edited.
            _ => last.cloned().unwrap_or_default(),
        })
    });

    view! {
        <section id="packs" class="card space-y-5">
            <div class="flex flex-wrap items-center justify-between gap-2">
                <div>
                    <h2 class="section-title">"Card packs"</h2>
                    <p class="section-subtitle">
                        "These lock when the game starts."
                    </p>
                </div>
                <A href="/admin/packs" attr:class="btn-ghost">
                    "Open Card Studio →"
                </A>
            </div>

            {failure(toggle_pack.value())}
            {failure(set_card.value())}

            <Transition fallback=|| view! { <p class="loading-text">"Loading pack configuration…"</p> }>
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
                            // A pack that can't be read blocks the start, so offer to remove it.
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
                                            <p class="field-label">"Enabled packs"</p>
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
                                                            <div class="alert-error flex flex-wrap items-center justify-between gap-2" role="alert">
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
                                                <p class="empty-state">"No card packs installed yet. Make one in Card Studio."</p>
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
                                                            let name = pack.name.clone();

                                                            view! {
                                                                <div class="panel-row">
                                                                    <div class="min-w-0 space-y-0.5">
                                                                        <div class="flex flex-wrap items-center gap-2">
                                                                            <span class="truncate font-semibold text-slate-100">
                                                                                {pack.name}
                                                                            </span>
                                                                            <span class="badge-muted font-mono">
                                                                                {format!("v{}", pack.version)}
                                                                            </span>
                                                                            {(pack.error_count > 0).then(|| view! {
                                                                                <span class="badge-rose">
                                                                                    {format!("{} errors", pack.error_count)}
                                                                                </span>
                                                                            })}
                                                                        </div>
                                                                        <p class="meta-text">
                                                                            {format!(
                                                                                "{} · {} · {} · {}",
                                                                                plural(pack.card_count, "card", "cards"),
                                                                                plural(pack.challenge_count, "challenge", "challenges"),
                                                                                plural(pack.curse_count, "curse", "curses"),
                                                                                plural(pack.powerup_count, "power-up", "power-ups")
                                                                            )}
                                                                        </p>
                                                                    </div>

                                                                    <Switch label=name on=is_enabled disabled=toggle_pack.pending()
                                                                        on_toggle=move |enabled| {
                                                                            toggle_pack.dispatch(AdminToggleGamePack {
                                                                                game_id,
                                                                                pack_id: pid.clone(),
                                                                                enabled,
                                                                            });
                                                                        } />
                                                                </div>
                                                            }
                                                        })
                                                        .collect_view()}
                                                </div>
                                            }
                                                .into_any()
                                        }}
                                    </div>

                                    // 2. Standing cards the game can leave out
                                    {(!state.standing_cards.is_empty()).then(|| view! {
                                        <StandingCards game_id=game_id cards=state.standing_cards.clone() set_card=set_card />
                                    })}
                                </div>
                            }
                                .into_any()
                        }
                        Err(e) => error_note(&e),
                    })
                }}
                <Show when=move || channels.with(|c| !c.is_empty())>
                    <div class="divider pt-4 space-y-3">
                        <div>
                            <p class="field-label">"Curse limits"</p>
                            <p class="field-hint">
                                "How many curses of a kind can run on a team at once. Loosen these for a game of two or three teams."
                            </p>
                        </div>
                        {failure(save_channel.value())}
                        {failure(reset_channel.value())}
                        <div class="space-y-2.5">
                            <For each=move || channels.get() key=channel_key let:channel>
                                <ChannelOverrideRow game_id=game_id channel=channel all_channels=channels
                                    save_channel=save_channel reset_channel=reset_channel />
                            </For>
                        </div>
                    </div>
                </Show>
            </Transition>
        </section>
    }
}

/// A row for each channel as its packs describe it. A row follows its own
/// limits, so a save leaves the rest of what's being edited as it was.
fn channel_key(c: &GameChannelConfig) -> String {
    format!("{} {} {:?}", c.channel_key, c.name, c.source_packs)
}

/// A channel's rule in force, along the chain of channels it's merged into.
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
        ChannelScope::None => "No limit".to_string(),
        scope => format!(
            "{} · {} at a time · {}",
            scope_label(scope),
            cur.max_active,
            cooldown_text(cur.cooldown_secs)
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
    all_channels: Memo<Vec<GameChannelConfig>>,
    save_channel: ServerAction<AdminSaveGameChannelOverride>,
    reset_channel: ServerAction<AdminResetGameChannelOverride>,
) -> impl IntoView {
    let key = channel.channel_key.clone();
    let key_reset = channel.channel_key.clone();
    let source_packs = channel.source_packs.clone();
    let current = {
        let first = channel.clone();
        Memo::new(move |_| {
            all_channels
                .with(|all| all.iter().find(|c| c.channel_key == first.channel_key).cloned())
                .unwrap_or_else(|| first.clone())
        })
    };
    let is_overridden = move || current.with(|c| c.is_overridden);
    let rule = move || all_channels.with(|all| current.with(|c| describe_effective_channel(c, all)));
    let safe_dot_color = safe_css_color(&channel.color, "#ef4444");

    let field = |text: fn(&GameChannelConfig) -> String| Edit::new(move || current.with(text));
    let scope = field(|c| scope_to_value(c.applies_to).to_string());
    let max = field(|c| c.max_active.to_string());
    let cooldown = field(|c| duration::minutes_field(c.cooldown_secs.into()));
    let merge = field(|c| c.merge_into.clone().unwrap_or_default());
    let (scope_sig, max_sig, cd_sig, merge_sig) = (scope.value, max.value, cooldown.value, merge.value);
    let fields = [scope, max, cooldown, merge];
    let sent = move || fields.into_iter().for_each(Edit::sent);
    for result in [save_channel.value(), reset_channel.value()] {
        Effect::new(move |_| {
            if matches!(result.get(), Some(Err(_))) {
                fields.into_iter().for_each(Edit::refused);
            }
        });
    }
    let parse_err = RwSignal::new(Option::<String>::None);

    // A merged channel's own limits don't count.
    let changed = Memo::new(move |_| {
        current.with(|c| {
            merge_sig.with(|merge| *merge != c.merge_into.as_deref().unwrap_or_default())
                || c.merge_into.is_none()
                    && (scope_sig.with(|scope| scope != scope_to_value(c.applies_to))
                        || max_sig.with(|max| max.trim().parse() != Ok(c.max_active))
                        || cd_sig.with(|cd| duration::parse_minutes(cd) != Some(c.cooldown_secs.into())))
        })
    });
    Unsaved::track(channel.name.clone(), changed);

    let own_key = channel.channel_key.clone();
    let others = Memo::new(move |_| {
        all_channels.with(|all| {
            all.iter()
                .filter(|c| c.channel_key != own_key)
                .map(|c| (c.channel_key.clone(), c.name.clone()))
                .collect::<Vec<_>>()
        })
    });
    let merged = move || current.with(|c| c.merge_into.is_some());

    view! {
        <details class="card-subtle">
            <summary class="disclosure">
                <span class="inline-block h-2.5 w-2.5 rounded-full" style=format!("background-color: {safe_dot_color};")></span>
                " "{channel.name}" "
                {move || is_overridden().then(|| view! {
                    <span class="badge-cyan">{if merged() { "Merged" } else { "Changed" }}</span>
                })}
                <span class="mt-0.5 block meta-text">{rule}</span>
            </summary>
            <form
                class="mt-3 space-y-3"
                on:submit=move |ev| {
                    ev.prevent_default();
                    parse_err.set(None);
                    let raw_merge = merge_sig.get_untracked();
                    let merge_into = (!raw_merge.trim().is_empty()).then_some(raw_merge);
                    let applies_to = scope_from_value(&scope_sig.get_untracked());
                    let (max_active, cooldown_secs) = if merge_into.is_some() {
                        (1, 0)
                    } else {
                        let Ok(ma) = max_sig.get_untracked().trim().parse::<u8>() else {
                            parse_err.set(Some("At a time must be a whole number up to 255.".to_string()));
                            return;
                        };
                        if ma == 0 && applies_to != ChannelScope::None {
                            parse_err.set(Some("Allow at least 1 at a time, or switch the limit off.".to_string()));
                            return;
                        }
                        let Some(cd) = duration::parse_minutes(&cd_sig.get_untracked()).and_then(|s| s.try_into().ok()) else {
                            parse_err.set(Some("Enter the cooldown in minutes, like 5 or 1:30.".to_string()));
                            return;
                        };
                        (ma, cd)
                    };
                    sent();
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
                {(!channel.description.is_empty()).then(|| view! {
                    <p class="text-xs text-slate-400">{channel.description}</p>
                })}
                {(!source_packs.is_empty()).then(|| view! {
                    <p class="meta-text">{format!("Used by {}", source_packs.join(", "))}</p>
                })}

                <Show when=move || others.with(|o| !o.is_empty())>
                    <label class="field-label">
                        "Share another channel's limit"
                        <select
                            class="input"
                            prop:value=move || merge_sig.get()
                            on:change=move |ev| merge_sig.set(event_target_value(&ev))
                        >
                            <option value="">"No, keep its own"</option>
                            <For each=move || others.get() key=|c| c.clone() let:c>
                                <option value=c.0.clone() selected=merge_sig.get_untracked() == c.0>{c.1}</option>
                            </For>
                        </select>
                    </label>
                </Show>

                <Show
                    when=move || merge_sig.get().is_empty()
                    fallback=|| view! {
                        <p class="alert-info text-xs">
                            "From the start of the game, these cards count towards that channel's limit and cooldown."
                        </p>
                    }
                >
                    <div class="grid grid-cols-1 gap-3 sm:grid-cols-3">
                        <label class="field-label">
                            "Protects"
                            <select
                                class="input"
                                prop:value=move || scope_sig.get()
                                on:change=move |ev| scope_sig.set(event_target_value(&ev))
                            >
                                <option value="all">"Everyone"</option>
                                <option value="hunted">"Hunted only"</option>
                                <option value="none">"Nobody (no limit)"</option>
                            </select>
                        </label>

                        <label class="field-label">
                            "At a time"
                            <input
                                type="number"
                                min="0"
                                max="255"
                                required
                                class="input font-mono"
                                prop:value=move || max_sig.get()
                                on:input=move |ev| max_sig.set(event_target_value(&ev))
                            />
                        </label>

                        <label class="field-label">
                            "Cooldown (minutes)"
                            <input
                                type="text"
                                inputmode="decimal"
                                required
                                class="input font-mono"
                                prop:value=move || cd_sig.get()
                                on:input=move |ev| cd_sig.set(event_target_value(&ev))
                            />
                        </label>
                    </div>
                </Show>

                {move || parse_err.get().map(alert)}

                <div class="form-actions pt-1">
                    <button
                        type="button"
                        hidden=move || !is_overridden()
                        disabled=reset_channel.pending()
                        class="btn-ghost py-1.5 text-xs"
                        on:click=move |_| {
                            parse_err.set(None);
                            sent();
                            reset_channel.dispatch(AdminResetGameChannelOverride {
                                game_id,
                                channel_key: key_reset.clone(),
                            });
                        }
                    >
                        "Reset to pack default"
                    </button>
                    <SaveButton label="Save" changed=changed pending=save_channel.pending() />
                </div>
            </form>
        </details>
    }
}

#[component]
fn AdminGamePackSnapshotView(game_id: i64, refreshable: Signal<bool>) -> impl IntoView {
    let show_cards = RwSignal::new(false);
    let live = use_live_events();
    let snapshot = Resource::new(
        move || live.version(Feed::Packs(game_id)),
        move |_| admin_get_game_pack_snapshot(game_id),
    );

    view! {
        <section id="packs" class="card space-y-4">
            <div class="flex flex-wrap items-center justify-between gap-2">
                <div>
                    <h2 class="section-title">"Card packs"</h2>
                    <p class="section-subtitle">
                        {move || if refreshable.get() {
                            "Frozen when the game started. Refresh to bring in edits made in Card Studio since."
                        } else {
                            "Frozen when the game started."
                        }}
                    </p>
                </div>
                <A href="/admin/packs" attr:class="btn-ghost">"Open Card Studio →"</A>
            </div>
            <Show when=move || refreshable.get()>
                <RefreshPacks game_id=game_id />
            </Show>

            <Transition fallback=|| view! { <p class="loading-text">"Loading the cards…"</p> }>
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
                                            "{pack_list} · {} · {} · {} · {}",
                                            plural(total_cards, "card", "cards"),
                                            plural(snap.challenge_count as usize, "challenge", "challenges"),
                                            plural(snap.curse_count as usize, "curse", "curses"),
                                            plural(snap.powerup_count as usize, "power-up", "power-ups")
                                        )}
                                    </p>

                                    {(!snap.channels.is_empty()).then(|| view! {
                                        <div class="flex flex-wrap gap-2">
                                            {snap
                                                .channels
                                                .into_iter()
                                                .map(|ch| {
                                                    let summary = if ch.applies_to == ChannelScope::None {
                                                        format!("{}: no limit", ch.name)
                                                    } else {
                                                        format!(
                                                            "{}: {} · {} at a time · {}",
                                                            ch.name,
                                                            scope_label(ch.applies_to),
                                                            ch.max_active,
                                                            cooldown_text(ch.cooldown_secs)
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
                                                        "Hide the cards"
                                                    } else {
                                                        "Show the cards"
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
                        Err(e) => error_note(&e),
                    })
                }}
            </Transition>
        </section>
    }
}
