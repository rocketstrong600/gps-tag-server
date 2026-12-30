//! What each live message makes stale on a page of this app.
pub use flow::live::{provide_live_events, use_live_events, ConnectionState, FlowFeed, LiveEvents};
pub use card_studio::events::CardFeed;
use card_studio::events::CardEvent;
use flow::live::FeedKey;
use proof::events::ProofEvent;

use crate::models::{FlowEvent, LiveEvent, ServerEvent};

/// What GPS Tag's pages read, beside what [`FlowFeed`] and [`CardFeed`] list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Feed {
    Claim,
    /// Box holder or role changes (handoff, team change, game status change)
    /// that invalidate privileged Hunted map indicators immediately.
    Holder(i64),
    /// Evidence waiting for the Gamemaster.
    ReviewQueue(i64),
    /// The game's *Echo* sectors.
    Sectors(i64),
    Boxes,
    Comms,
}

impl From<Feed> for FeedKey {
    fn from(feed: Feed) -> Self {
        match feed {
            Feed::Claim => Self("claim", 0, 0),
            Feed::Holder(game) => Self("holder", game, 0),
            Feed::ReviewQueue(game) => Self("review_queue", game, 0),
            Feed::Sectors(game) => Self("sectors", game, 0),
            Feed::Boxes => Self("boxes", 0, 0),
            Feed::Comms => Self("comms", 0, 0),
        }
    }
}

/// What `event` makes stale, beside what Flow says of its own.
pub fn stale(event: &LiveEvent) -> Vec<FeedKey> {
    let ours = event.read().map(ours).unwrap_or_default();
    let of_flows = event.read().map(of_flows).unwrap_or_default();
    let of_proof = event.read().map(of_proof).unwrap_or_default();
    let of_cards = event.read().map(of_cards).unwrap_or_default();
    [ours, of_flows, of_proof, of_cards, card_studio::events::stale(event)].concat()
}

fn ours(event: ServerEvent) -> Vec<FeedKey> {
    use {CardFeed::Decks, Feed::*, FlowFeed::*};
    match event {
        ServerEvent::Handoff { game_id: id } => {
            vec![AdminGame(id).into(), Play(id).into(), Holder(id).into(), Claim.into(), Decks(id).into()]
        }
        ServerEvent::ClaimCodeChanged { game_id } => vec![AdminGame(game_id).into(), Claim.into()],
        ServerEvent::SectorsChanged { game_id } => vec![Sectors(game_id).into()],
        ServerEvent::BoxUpdated { .. } => vec![Boxes.into()],
        ServerEvent::CommsChanged => vec![Comms.into()],
    }
}

fn of_proof(event: ProofEvent) -> Vec<FeedKey> {
    match event {
        ProofEvent::ReviewQueueChanged { game_id } => vec![Feed::ReviewQueue(game_id).into()],
    }
}

/// What else on this app's pages the cards' messages make stale.
fn of_cards(event: CardEvent) -> Vec<FeedKey> {
    match event {
        // Finishing or picking a mandatory challenge can unblock a claim.
        CardEvent::HandChanged { .. } => vec![Feed::Claim.into()],
        _ => vec![],
    }
}

/// What else on this app's pages Flow's messages make stale.
fn of_flows(event: FlowEvent) -> Vec<FeedKey> {
    use Feed::*;
    match event {
        FlowEvent::ActiveGameChanged { previous, current } => {
            let games = [previous, current].into_iter().flatten();
            [Claim].into_iter().chain(games.map(Holder)).map(FeedKey::from).collect()
        }
        FlowEvent::GameChanged { game_id } => vec![Claim.into(), Holder(game_id).into()],
        FlowEvent::PlayerChanged => vec![Claim.into()],
        FlowEvent::TeamsChanged { game_id } | FlowEvent::RosterChanged { game_id } => vec![Holder(game_id).into()],
        _ => vec![],
    }
}

#[cfg(test)]
mod tests {
    use super::{stale, CardEvent::*, CardFeed::*, Feed::*, FeedKey};
    use crate::models::{FlowEvent::*, LiveEvent, ServerEvent::*};
    use flow::live::{Changes, FlowFeed::*};

    #[test]
    fn scoped_updates_leave_unrelated_resources_alone() {
        let mut changes = Changes::new(stale);
        changes.apply(&ClaimCodeChanged { game_id: 7 }.into());
        assert_eq!(changes.version(Claim), changes.version(AdminGame(7)));
        assert_eq!(changes.version(Play(7)), 0);
        changes.apply(&Handoff { game_id: 7 }.into());
        assert_eq!(changes.version(Claim), changes.version(Play(7)));
        assert_eq!(changes.version(Play(7)), 2);
        changes.apply(&EffectsChanged { game_id: 7 }.into());
        assert_eq!(changes.version(Play(7)), 3);
        assert_eq!(changes.version(Claim), 2);
        let others: [FeedKey; 7] = [
            Play(4).into(),
            AdminGame(4).into(),
            Phase(7).into(),
            Roster(7).into(),
            Packs(7).into(),
            Session.into(),
            Spectator.into(),
        ];
        for feed in others {
            assert_eq!(changes.version(feed), 0, "{feed:?}");
        }
    }

    #[test]
    fn telemetry_and_queue_updates_are_independent_until_resync() {
        let mut changes = Changes::new(stale);
        changes.apply(&CommsChanged.into());
        assert_eq!(changes.version(Boxes), 0);
        changes.apply(&BoxUpdated {
            box_id: "unit".into(),
        }.into());
        assert_eq!(changes.version(Comms), 1);
        assert_eq!(changes.version(Boxes), 2);
        changes.apply(&Resync.into());
        let all: [FeedKey; 6] =
            [Boxes.into(), Comms.into(), Play(7).into(), Roster(1).into(), Session.into(), Claim.into()];
        for feed in all {
            assert_eq!(changes.version(feed), 3);
        }
    }

    #[test]
    fn a_hand_change_reaches_only_that_team_and_the_claim_page() {
        let mut changes = Changes::new(stale);
        let red = Hand {
            game_id: 7,
            team_id: 1,
        };
        let blue = Hand {
            game_id: 7,
            team_id: 2,
        };
        changes.apply(&HandChanged {
            game_id: 7,
            team_id: 1,
        }.into());
        assert_eq!(changes.version(red), 1);
        assert_eq!(changes.version(Claim), 1);
        let others: [FeedKey; 3] = [blue.into(), Decks(7).into(), Play(7).into()];
        for feed in others {
            assert_eq!(changes.version(feed), 0, "{feed:?}");
        }
        // Shared piles, roles and card-backed effects refresh every table in the game.
        let events: [LiveEvent; 4] = [
            DecksChanged { game_id: 7 }.into(),
            Handoff { game_id: 7 }.into(),
            EffectsChanged { game_id: 7 }.into(),
            GameChanged { game_id: 7 }.into(),
        ];
        for (sequence, event) in events.into_iter().enumerate() {
            changes.apply(&event);
            assert_eq!(changes.version(Decks(7)), sequence as u64 + 2, "{event:?}");
        }
        assert_eq!(changes.version(Decks(8)), 0);
        assert_eq!(changes.version(blue), 0);
    }

    #[test]
    fn a_resync_refreshes_every_hand_and_starts_a_new_generation() {
        let mut changes = Changes::new(stale);
        changes.apply(&HandChanged {
            game_id: 7,
            team_id: 1,
        }.into());
        assert_eq!(changes.resync_generation(), 0);
        changes.apply(&Resync.into());
        assert_eq!(changes.resync_generation(), 2);
        for team_id in [1, 2, 3] {
            assert_eq!(
                changes.version(Hand {
                    game_id: 7,
                    team_id
                }),
                2
            );
        }
        changes.apply(&HandChanged {
            game_id: 7,
            team_id: 1,
        }.into());
        assert_eq!(
            changes.resync_generation(),
            2,
            "an ordinary change is not a resync"
        );
    }
}
