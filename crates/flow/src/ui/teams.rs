//! Teams, wherever a page shows them.
use std::collections::BTreeMap;

use leptos::prelude::*;

use crate::{
    api::teams::get_team_photos,
    live::{use_live_events, FlowFeed},
    model::TeamAllocRule,
};
use ui_kit::{ClientOnly, Photo};

/// The game's team photos, on the pages of its players. Everyone else sees none.
#[derive(Clone, Copy)]
struct TeamPhotos {
    game: i64,
    versions: LocalResource<Result<BTreeMap<i64, i64>, ServerFnError>>,
}

impl TeamPhotos {
    /// Where `team`'s photo is, if it has one.
    fn of(self, team: i64) -> Memo<Option<String>> {
        Memo::new(move |_| self.versions.with(|versions| {
            let version = versions.as_ref()?.as_ref().ok()?.get(&team)?;
            Some(format!("/api/team-photo/{}/{team}/{version}", self.game))
        }))
    }
}

/// Have [`TeamPicture`] and [`TeamBubble`] show photos below here.
pub fn provide_team_photos(game: i64) {
    let live = use_live_events();
    let versions = LocalResource::new(move || {
        live.version(FlowFeed::Roster(game));
        get_team_photos(game)
    });
    provide_context(TeamPhotos { game, versions });
}

/// The team's photo, if it has one. Tapping it fills the screen.
#[component]
pub fn TeamPicture(team_id: i64, name: String) -> impl IntoView {
    use_context::<TeamPhotos>().map(|photos| view! {
        <ClientOnly>
            {
                let (photo, name) = (photos.of(team_id), name.clone());
                move || photo.get().map(|src| view! {
                    <Photo small=format!("{src}/small") src=src alt=format!("Team photo of {name}") class="team-picture" />
                })
            }
        </ClientOnly>
    }.into_any())
}

/// A small round copy of it, for beside the team's name inside something else.
/// Decorative, so a button it's in is still called by the team's name.
#[component]
pub fn TeamBubble(team_id: i64) -> impl IntoView {
    use_context::<TeamPhotos>().map(|photos| view! {
        <ClientOnly>
            {
                let photo = photos.of(team_id);
                move || photo.get().map(|src| view! {
                    <img class="team-bubble" src=format!("{src}/small") alt="" draggable="false" />
                })
            }
        </ClientOnly>
    }.into_any())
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
