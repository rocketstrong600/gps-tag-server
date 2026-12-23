//! What holds a team's cards back from being played: who holds The Box, tag
//! immunity (`targeting.not_during_tag_immunity`) and the curse channels. The
//! hand shows it before a swipe, and every play asks again.
use super::*;
use card_studio::{
    card_table::{Countdown, PlayBlock, Wait, WaitKind},
    schema::TargetKind,
};
use sqlx::SqliteConnection;

use super::{channels::ChannelWaits, play::other_teams};
use crate::{models::GameSession, server::ledger::immunity_secs};

pub(super) struct Waits {
    team: i64,
    hunted: Option<i64>,
    rivals: Vec<i64>,
    /// The Hunted's tag immunity, while it runs.
    immunity: Option<Wait>,
    channels: ChannelWaits,
    now: i64,
}

impl Waits {
    pub(super) async fn load(conn: &mut SqliteConnection, session: &GameSession, team: i64, now: i64) -> Result<Self> {
        let immune = immunity_secs(conn, session, now).await?;
        Ok(Self {
            team,
            hunted: session.hunted_team_id,
            rivals: other_teams(conn, session.id, team).await?,
            immunity: (immune > 0).then_some(Wait {
                kind: WaitKind::Immunity,
                // It counts down only while the game runs.
                ends: Some(match session.status {
                    GameStatus::Running => Countdown::Running { ends_at: now + immune },
                    _ => Countdown::Paused { remaining_secs: immune },
                }),
                then_secs: 0,
            }),
            channels: ChannelWaits::load(conn, session.id, session.hunted_team_id, now).await?,
            now,
        })
    }

    /// Why `card` can't land on `on` yet, if it can't. Immunity and a channel
    /// can both be in the way, and the longer wait is the one that counts.
    pub(super) fn landing(&self, card: &CardDef, on: i64) -> Option<PlayBlock> {
        let immunity = self
            .immunity
            .filter(|_| card.waits_out_tag_immunity() && self.hunted == Some(on))
            .map(|wait| PlayBlock {
                reason: "Tag immunity".into(),
                wait: Some(wait),
            });
        // Channels only limit curses.
        let key = card.channel.as_deref().filter(|_| card.kind == CardKind::Curse);
        let channel = self.channels.on(key, on);
        immunity.into_iter().chain(channel).max_by_key(|block| self.length(block))
    }

    /// Whether there's another team to play on.
    pub(super) fn has_rival(&self) -> bool {
        !self.rivals.is_empty()
    }

    /// The teams a player can choose for `card`, or `None` if it doesn't ask.
    fn choices(&self, card: &CardDef) -> Option<Vec<i64>> {
        match card.target() {
            TargetKind::None | TargetKind::AllHunters | TargetKind::Hunted => None,
            TargetKind::Hunter => Some(self.rivals.iter().copied().filter(|&t| self.hunted != Some(t)).collect()),
            TargetKind::AnyTeam => Some(self.rivals.clone()),
        }
    }

    /// Why the team can't play `card` on anyone, if it can't: with several
    /// teams to choose from, the shortest wait among them.
    pub(super) fn blocked(&self, card: &CardDef) -> Option<PlayBlock> {
        if card.target() == TargetKind::Hunted {
            return match self.hunted {
                None => Some(PlayBlock::new("Nobody holds The Box")),
                Some(hunted) if hunted == self.team => Some(PlayBlock::new("Your team holds The Box")),
                Some(hunted) => self.landing(card, hunted),
            };
        }
        let teams = self.choices(card)?;
        if teams.is_empty() {
            return Some(PlayBlock::new("No team to play it on"));
        }
        let blocks: Vec<_> = teams.into_iter().map(|team| self.landing(card, team)).collect::<Option<_>>()?;
        blocks.into_iter().min_by_key(|block| self.length(block))
    }

    /// The teams a player could choose for `card` but has to wait for.
    pub(super) fn by_team(&self, card: &CardDef) -> Vec<(i64, Wait)> {
        self.choices(card)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|team| Some((team, self.landing(card, team)?.wait?)))
            .collect()
    }

    /// For comparing waits: one nobody can time is the longest.
    fn length(&self, block: &PlayBlock) -> i64 {
        block.wait.and_then(|wait| wait.secs(self.now)).unwrap_or(i64::MAX)
    }
}
