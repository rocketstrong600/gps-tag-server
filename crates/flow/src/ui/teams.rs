//! Teams, wherever a page shows them.
use std::collections::BTreeMap;

use leptos::prelude::*;

use crate::{api::teams::get_team_bubbles, model::TeamAllocRule};
use ui_kit::ClientOnly;

/// Only player pages load thumbnails. In particular, completed scoreboards
/// are public and can also be opened without a player session.
#[derive(Clone, Copy)]
struct TeamBubbles(LocalResource<Result<BTreeMap<i64, String>, ServerFnError>>);

/// Load the photos [`TeamBubble`] shows below here.
pub fn provide_team_bubbles(game_id: i64) {
    provide_context(TeamBubbles(LocalResource::new(move || {
        get_team_bubbles(game_id)
    })));
}

/// A small copy of the team's photo, if it has one. Decorative, so the team name stays the button's accessible name.
/// There is no link to the Gamemaster's full-size reference.
#[component]
pub fn TeamBubble(team_id: i64) -> impl IntoView {
    use_context::<TeamBubbles>().map(|TeamBubbles(photos)| view! {
        <ClientOnly>
            {move || photos.with(|result| {
                let src = result.as_ref()?.as_ref().ok()?.get(&team_id)?.clone();
                Some(view! { <img class="team-bubble" src=src alt="" draggable="false" /> })
            })}
        </ClientOnly>
    })
}

pub fn allocation_label(rule: TeamAllocRule) -> &'static str {
    match rule {
        TeamAllocRule::User => "Players choose teams",
        TeamAllocRule::Admin => "Gamemaster assigns teams",
        TeamAllocRule::Auto => "Random teams",
    }
}

pub fn team_limit_label(limit: Option<i64>) -> String {
    match limit {
        Some(1) => "1 team maximum".to_string(),
        Some(n) => format!("{n} teams maximum"),
        None => "Unlimited teams".to_string(),
    }
}

pub fn team_count_label(count: usize, limit: Option<i64>) -> String {
    match limit {
        Some(max) => format!("{count} / {max}"),
        None if count == 1 => "1 team".to_string(),
        None => format!("{count} teams"),
    }
}

/// Player and GM creation forms use different actions, but accept the same name.
#[component]
pub fn TeamNameField(
    name: RwSignal<String>,
    pending: Memo<bool>,
    at_limit: Signal<bool>,
) -> impl IntoView {
    view! {
        <div class="flex flex-wrap items-end gap-2">
            <label class="field-label flex-1 basis-44">
                "Team name"
                <input
                    type="text"
                    name="team_name"
                    class="input"
                    placeholder="e.g. Night Owls"
                    required
                    disabled=move || at_limit.get() || pending.get()
                    prop:value=name
                    on:input=move |ev| name.set(event_target_value(&ev))
                />
            </label>
            <button
                type="submit"
                class="btn-primary sm:w-auto shrink-0"
                disabled=move || at_limit.get() || pending.get()
            >
                {move || if pending.get() { "Creating…" } else { "Create team" }}
            </button>
        </div>
        <Show when=move || at_limit.get()>
            <p class="field-hint">"Team limit reached."</p>
        </Show>
    }
}

/// Only public identity fields cross the boundary into the shared roster view.
#[component]
pub fn TeamMembers(
    name: String,
    members: Vec<(i64, String)>,
    #[prop(optional)] viewer: Option<i64>,
) -> impl IntoView {
    view! {
        <div class="min-w-0 space-y-1.5">
            <div class="flex flex-wrap items-center gap-2">
                <span class="font-semibold text-slate-100">{name}</span>
                <span class="badge-muted">{members.len()}</span>
            </div>
            <div class="flex flex-wrap gap-1.5">
                {members.is_empty().then(|| view! {
                    <span class="text-xs text-slate-400">"No players yet"</span>
                })}
                {members.into_iter().map(|(id, name)| {
                    let me = viewer == Some(id);
                    view! {
                        <span class=if me { "badge-cyan" } else { "badge-muted" }>
                            {if me { format!("{name} (you)") } else { name }}
                        </span>
                    }
                }).collect_view()}
            </div>
        </div>
    }
}
