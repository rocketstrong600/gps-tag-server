//! One event can change several snapshots. Record the change atomically so a
//! resource observing several of them still sees just one new source key.
use std::collections::BTreeMap;

use crate::events::{FlowEvent, LiveEvent};

/// Something a page reads that messages make stale: its name, and the game
/// and team it's of (0 for neither). Each part lists its own in an enum that
/// turns into this.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct FeedKey(pub &'static str, pub i64, pub i64);

/// What pages read about any game.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlowFeed {
    Session,
    Spectator,
    GameList,
    AdminGame(i64),
    Phase(i64),
    /// Scores, cash and timed effects.
    Play(i64),
    Roster(i64),
}

impl From<FlowFeed> for FeedKey {
    fn from(feed: FlowFeed) -> Self {
        match feed {
            FlowFeed::Session => Self("session", 0, 0),
            FlowFeed::Spectator => Self("spectator", 0, 0),
            FlowFeed::GameList => Self("game_list", 0, 0),
            FlowFeed::AdminGame(game) => Self("admin_game", game, 0),
            FlowFeed::Phase(game) => Self("phase", game, 0),
            FlowFeed::Play(game) => Self("play", game, 0),
            FlowFeed::Roster(game) => Self("roster", game, 0),
        }
    }
}

/// What `event` makes stale. Flow's own answers come on top, so an app only
/// says what its messages change, and what else Flow's do.
pub type Listener = fn(&LiveEvent) -> Vec<FeedKey>;

fn stale(event: &FlowEvent) -> Vec<FlowFeed> {
    use FlowFeed::*;
    match *event {
        FlowEvent::ActiveGameChanged { previous, current } => {
            let games = [previous, current].into_iter().flatten();
            [GameList, Session, Spectator].into_iter().chain(games.flat_map(|id| [AdminGame(id), Phase(id)])).collect()
        }
        FlowEvent::GameCreated { game_id } => vec![GameList, AdminGame(game_id)],
        FlowEvent::GameChanged { game_id } => {
            vec![GameList, Session, Spectator, AdminGame(game_id), Phase(game_id)]
        }
        FlowEvent::PlayerChanged => vec![Session],
        FlowEvent::SpectatorCodeChanged { game_id } => vec![AdminGame(game_id), Spectator],
        FlowEvent::TeamsChanged { game_id } => vec![Roster(game_id), Play(game_id)],
        FlowEvent::RosterChanged { game_id } => vec![Roster(game_id)],
        FlowEvent::ScoresChanged { game_id } | FlowEvent::EffectsChanged { game_id } => vec![Play(game_id)],
        FlowEvent::DevPing { .. } | FlowEvent::Resync => vec![],
    }
}

/// How many times each feed has changed.
pub struct Changes {
    listener: Listener,
    sequence: u64,
    resync: u64,
    revisions: BTreeMap<FeedKey, u64>,
}

impl Changes {
    pub fn new(listener: Listener) -> Self {
        Self { listener, sequence: 0, resync: 0, revisions: BTreeMap::new() }
    }

    /// Changes at each resync, so a table can show the refetched state as it is
    /// instead of animating cards that only look new.
    pub fn resync_generation(&self) -> u64 {
        self.resync
    }

    pub fn version(&self, feed: impl Into<FeedKey>) -> u64 {
        self.revisions
            .get(&feed.into())
            .copied()
            .unwrap_or(0)
            .max(self.resync)
    }

    pub fn apply(&mut self, event: &LiveEvent) {
        self.sequence += 1;
        let ours = event.read::<FlowEvent>();
        if ours == Some(FlowEvent::Resync) {
            self.resync = self.sequence;
            self.revisions.clear();
            return;
        }
        let ours = ours.iter().flat_map(stale).map(FeedKey::from);
        for feed in ours.chain((self.listener)(event)) {
            self.revisions.insert(feed, self.sequence);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Changes, FlowEvent::*, FlowFeed::*};

    #[test]
    fn scoped_updates_leave_unrelated_reads_alone() {
        let mut changes = Changes::new(|_| vec![]);
        changes.apply(&SpectatorCodeChanged { game_id: 7 }.into());
        assert_eq!((changes.version(Spectator), changes.version(AdminGame(7))), (1, 1));
        changes.apply(&EffectsChanged { game_id: 7 }.into());
        assert_eq!(changes.version(Play(7)), 2);
        for feed in [Play(4), AdminGame(4), Phase(7), Roster(7), Session, GameList] {
            assert_eq!(changes.version(feed), 0, "{feed:?}");
        }
        changes.apply(&ActiveGameChanged { previous: Some(7), current: Some(4) }.into());
        for feed in [Session, GameList, Phase(7), Phase(4), AdminGame(4)] {
            assert_eq!(changes.version(feed), 3, "{feed:?}");
        }
        changes.apply(&Resync.into());
        assert_eq!((changes.version(Roster(9)), changes.resync_generation()), (4, 4));
    }
}
