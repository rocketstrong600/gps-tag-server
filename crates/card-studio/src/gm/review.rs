//! Proof's review queue, with the card each attempt is for.
use flow::{events::LiveEvent, live::use_live_events, ui::LiveGame};
use leptos::prelude::*;
use proof::{
    events::ProofFeed,
    model::{ReviewFix, ReviewItem},
    review::{ReviewQueue, Reviewed},
};

use crate::{
    api::review::admin_review_queue,
    card_table::CardFaceView,
    events::CardEvent,
    hand::CatalogScope,
    model::CardReview,
    role::{held_thing, Role},
};

impl Reviewed for CardReview {
    fn attempt(&self) -> &ReviewItem {
        &self.attempt
    }

    fn title(&self) -> String {
        self.card_title.clone()
    }

    fn step(&self) -> Option<String> {
        self.step.clone()
    }

    fn asked(&self) -> Option<AnyView> {
        Some(view! { <CardFaceView face=Signal::stored(Some(self.face.clone())) /> }.into_any())
    }

    /// A face is drawn from the game's catalog.
    fn within(game_id: i64, list: ChildrenFn) -> AnyView {
        view! { <CatalogScope game_id=game_id>{list()}</CatalogScope> }.into_any()
    }

    fn mark(&self) -> Option<(i64, &'static str)> {
        Some((self.holder?, Role::holder()?.name()))
    }

    fn moving(&self) -> &'static str {
        held_thing()
    }

    fn changes(&self, game_id: i64) -> Vec<LiveEvent> {
        let team_id = self.attempt.team_id;
        vec![
            CardEvent::HandChanged { game_id, team_id }.into(),
            CardEvent::DecksChanged { game_id }.into(),
            CardEvent::CardNoticesChanged { game_id }.into(),
        ]
    }
}

/// What the cards asked for and nothing could judge, for the Gamemaster to.
/// *Mark complete* on the team's hand stays as the override.
#[component]
pub fn AdminReviewPanel(
    game: LiveGame,
    /// Told how many attempts wait, for a badge elsewhere on the page.
    #[prop(optional)]
    waiting: Option<RwSignal<usize>>,
    /// Where a team was, on the game's map.
    #[prop(optional)]
    map: Option<Callback<ReviewFix, AnyView>>,
) -> impl IntoView {
    let live = use_live_events();
    let game_id = game.id;
    let queue = LocalResource::new(move || {
        live.version(ProofFeed::ReviewQueue(game_id));
        admin_review_queue(game_id)
    });
    view! { <ReviewQueue game=game queue=queue waiting=waiting map=map /> }
}
