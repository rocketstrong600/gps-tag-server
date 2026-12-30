//! What holds a team's cards back from being played: which side each team is
//! on, tag immunity (`targeting.not_during_tag_immunity`) and the curse
//! channels. The hand shows it before a swipe, and every play asks again.
use super::*;
use card_studio::{
    card_table::{Countdown, PlayBlock, Wait, WaitKind},
    card_type::sentence_start,
    schema::TargetKind,
};
use sqlx::SqliteConnection;

use super::{channels::ChannelWaits, play::other_teams};

pub(super) struct Waits<'a> {
    session: Session<'a>,
    team: i64,
    rivals: Vec<i64>,
    /// What protects the team that took the thing last, while it runs.
    immunity: Option<Wait>,
    channels: ChannelWaits,
    now: i64,
}

impl<'a> Waits<'a> {
    pub(super) async fn load(conn: &mut SqliteConnection, session: &Session<'a>, team: i64, now: i64) -> Result<Self> {
        let immune = session.rules.immunity(conn, session.id, now).await?;
        Ok(Self {
            session: session.clone(),
            team,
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
            channels: ChannelWaits::load(conn, session, now).await?,
            now,
        })
    }

    /// Why `card` can't land on `on` yet, if it can't. Immunity and a channel
    /// can both be in the way, and the longer wait is the one that counts.
    pub(super) fn landing(&self, card: &CardDef, on: i64) -> Option<PlayBlock> {
        let immunity = self
            .immunity
            .filter(|_| card.waits_out_immunity() && self.session.holder == Some(on))
            .map(|wait| PlayBlock {
                reason: immunity_name(),
                wait: Some(wait),
            });
        let key = card.channel.as_deref().filter(|_| card.kind.channels);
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
            TargetKind::Role(role) if !role.is_holder() => {
                let on_side = |&team: &i64| self.session.role_of(team) == role;
                Some(self.rivals.iter().copied().filter(on_side).collect())
            }
            TargetKind::AnyTeam => Some(self.rivals.clone()),
            TargetKind::None | TargetKind::Role(_) | TargetKind::Every(_) => None,
        }
    }

    /// Why the team can't play `card` on anyone, if it can't: with several
    /// teams to choose from, the shortest wait among them.
    pub(super) fn blocked(&self, card: &CardDef) -> Option<PlayBlock> {
        if card.target().is_holder() {
            return match self.session.holder {
                None => Some(PlayBlock::new(format!("Nobody holds {}", held_thing()))),
                Some(holder) if holder == self.team => {
                    Some(PlayBlock::new(format!("Your team holds {}", held_thing())))
                }
                Some(holder) => self.landing(card, holder),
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

/// "Tag immunity": what protects the holder for a while after it takes over.
fn immunity_name() -> String {
    sentence_start(&Role::holder().and_then(|role| role.immunity.clone()).unwrap_or_default())
}
