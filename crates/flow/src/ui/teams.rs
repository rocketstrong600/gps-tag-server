use std::collections::BTreeMap;

use leptos::prelude::*;

use crate::api::teams::get_team_bubbles;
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
