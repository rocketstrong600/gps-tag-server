//! One event can change several snapshots. Record the change atomically so a
//! resource observing several of them still sees just one new source key.
use crate::models::ServerEvent;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Feed {
    Session,
    Spectator,
    Claim,
    GameList,
    AdminGame(i64),
    Phase(i64),
    Play(i64),
    /// Box holder or role changes (handoff, team change, game status change)
    /// that invalidate privileged Hunted map indicators immediately.
    Holder(i64),
    Roster(i64),
    Packs(i64),
    /// One team's cards. The GM view keys each team panel on its own team.
    Hand {
        game_id: i64,
        team_id: i64,
    },
    /// Anything every table in a game reads: the shared piles, roles, locks,
    /// card-backed effects and the game phase.
    Decks(i64),
    CardNotices(i64),
    /// What one team has learned from its cards.
    Intel {
        game_id: i64,
        team_id: i64,
    },
    /// Any team's intel in a game, for the Gamemaster's live map.
    GameIntel(i64),
    /// Evidence waiting for the Gamemaster.
    ReviewQueue(i64),
    /// The game's *Echo* sectors.
    Sectors(i64),
    Boxes,
    Comms,
}

#[derive(Default)]
pub(super) struct Changes {
    sequence: u64,
    resync: u64,
    revisions: BTreeMap<Feed, u64>,
}

impl Changes {
    /// Changes at each resync, so a table can show the refetched state as it is
    /// instead of animating cards that only look new.
    pub fn resync_generation(&self) -> u64 {
        self.resync
    }

    pub fn version(&self, feed: Feed) -> u64 {
        self.revisions
            .get(&feed)
            .copied()
            .unwrap_or(0)
            .max(self.resync)
    }

    pub fn apply(&mut self, event: &ServerEvent) -> &'static str {
        use Feed::*;
        self.sequence += 1;
        let mut changed = |feeds: &[Feed]| {
            for &feed in feeds {
                self.revisions.insert(feed, self.sequence);
            }
        };
        match *event {
            ServerEvent::ActiveGameChanged { previous, current } => {
                changed(&[GameList, Session, Spectator, Claim]);
                for id in [previous, current].into_iter().flatten() {
                    changed(&[AdminGame(id), Phase(id), Decks(id), Holder(id)]);
                }
                "active_game_changed"
            }
            ServerEvent::GameCreated { game_id } => {
                changed(&[GameList, AdminGame(game_id)]);
                "game_created"
            }
            ServerEvent::GameChanged { game_id: id } => {
                changed(&[
                    GameList,
                    Session,
                    Spectator,
                    Claim,
                    AdminGame(id),
                    Phase(id),
                    Decks(id),
                    Holder(id),
                ]);
                "game_changed"
            }
            ServerEvent::PlayerChanged => {
                changed(&[Session, Claim]);
                "player_changed"
            }
            ServerEvent::ClaimCodeChanged { game_id: id } => {
                changed(&[AdminGame(id), Claim]);
                "claim_code_changed"
            }
            ServerEvent::SpectatorCodeChanged { game_id: id } => {
                changed(&[AdminGame(id), Spectator]);
                "spectator_code_changed"
            }
            ServerEvent::Handoff { game_id: id } => {
                changed(&[AdminGame(id), Play(id), Holder(id), Claim, Decks(id)]);
                "handoff"
            }
            ServerEvent::PacksChanged { game_id } => {
                changed(&[Packs(game_id)]);
                "packs_changed"
            }
            ServerEvent::TeamsChanged { game_id } => {
                changed(&[Roster(game_id), Play(game_id), Holder(game_id)]);
                "teams_changed"
            }
            ServerEvent::RosterChanged { game_id } => {
                changed(&[Roster(game_id), Holder(game_id)]);
                "roster_changed"
            }
            ServerEvent::ScoresChanged { game_id } => {
                changed(&[Play(game_id)]);
                "scores_changed"
            }
            ServerEvent::EffectsChanged { game_id } => {
                // Active curse counts and effect history belong to the same read cycle.
                // A card-backed effect ending also takes its card off the table.
                changed(&[Play(game_id), Decks(game_id)]);
                "effects_changed"
            }
            ServerEvent::HandChanged { game_id, team_id } => {
                // Finishing or picking a mandatory challenge can unblock a claim.
                changed(&[Hand { game_id, team_id }, Claim]);
                "hand_changed"
            }
            ServerEvent::IntelChanged { game_id, team_id } => {
                changed(&[Intel { game_id, team_id }, GameIntel(game_id)]);
                "intel_changed"
            }
            ServerEvent::CardNoticesChanged { game_id } => {
                changed(&[CardNotices(game_id)]);
                "card_notices_changed"
            }
            ServerEvent::ReviewQueueChanged { game_id } => {
                changed(&[ReviewQueue(game_id)]);
                "review_queue_changed"
            }
            ServerEvent::DecksChanged { game_id } => {
                changed(&[Decks(game_id)]);
                "decks_changed"
            }
            ServerEvent::SectorsChanged { game_id } => {
                changed(&[Sectors(game_id)]);
                "sectors_changed"
            }
            ServerEvent::BoxUpdated { .. } => {
                changed(&[Boxes]);
                "box_updated"
            }
            ServerEvent::CommsChanged => {
                changed(&[Comms]);
                "comms_changed"
            }
            ServerEvent::DevPing { .. } => "dev_ping",
            ServerEvent::Resync => {
                self.resync = self.sequence;
                self.revisions.clear();
                "resync"
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Changes, Feed::*, ServerEvent::*};

    #[test]
    fn scoped_updates_leave_unrelated_resources_alone() {
        let mut changes = Changes::default();
        changes.apply(&ClaimCodeChanged { game_id: 7 });
        assert_eq!(changes.version(Claim), changes.version(AdminGame(7)));
        assert_eq!(changes.version(Play(7)), 0);
        changes.apply(&Handoff { game_id: 7 });
        assert_eq!(changes.version(Claim), changes.version(Play(7)));
        assert_eq!(changes.version(Play(7)), 2);
        changes.apply(&EffectsChanged { game_id: 7 });
        assert_eq!(changes.version(Play(7)), 3);
        assert_eq!(changes.version(Claim), 2);
        for feed in [
            Play(4),
            AdminGame(4),
            Phase(7),
            Roster(7),
            Packs(7),
            Session,
            Spectator,
        ] {
            assert_eq!(changes.version(feed), 0, "{feed:?}");
        }
    }

    #[test]
    fn telemetry_and_queue_updates_are_independent_until_resync() {
        let mut changes = Changes::default();
        changes.apply(&CommsChanged);
        assert_eq!(changes.version(Boxes), 0);
        changes.apply(&BoxUpdated {
            box_id: "unit".into(),
        });
        assert_eq!(changes.version(Comms), 1);
        assert_eq!(changes.version(Boxes), 2);
        changes.apply(&Resync);
        for feed in [Boxes, Comms, Play(7), Roster(1), Session, Claim] {
            assert_eq!(changes.version(feed), 3);
        }
    }

    #[test]
    fn a_hand_change_reaches_only_that_team_and_the_claim_page() {
        let mut changes = Changes::default();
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
        });
        assert_eq!(changes.version(red), 1);
        assert_eq!(changes.version(Claim), 1);
        for feed in [blue, Decks(7), Play(7)] {
            assert_eq!(changes.version(feed), 0, "{feed:?}");
        }
        // Shared piles, roles and card-backed effects refresh every table in the game.
        for (sequence, event) in [
            DecksChanged { game_id: 7 },
            Handoff { game_id: 7 },
            EffectsChanged { game_id: 7 },
            GameChanged { game_id: 7 },
        ]
        .into_iter()
        .enumerate()
        {
            changes.apply(&event);
            assert_eq!(changes.version(Decks(7)), sequence as u64 + 2, "{event:?}");
        }
        assert_eq!(changes.version(Decks(8)), 0);
        assert_eq!(changes.version(blue), 0);
    }

    #[test]
    fn a_resync_refreshes_every_hand_and_starts_a_new_generation() {
        let mut changes = Changes::default();
        changes.apply(&HandChanged {
            game_id: 7,
            team_id: 1,
        });
        assert_eq!(changes.resync_generation(), 0);
        changes.apply(&Resync);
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
        });
        assert_eq!(
            changes.resync_generation(),
            2,
            "an ordinary change is not a resync"
        );
    }
}
