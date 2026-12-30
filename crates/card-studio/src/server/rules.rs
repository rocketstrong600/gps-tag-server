//! What a game's rules decide about its cards.
use std::{any::Any, ops::Deref, sync::Arc};

use async_trait::async_trait;
use crate::{
    card_table::{Countdown, InPlay, Seal},
    schema::{CardDef, CardEffectSpec, Role},
};
use flow::{
    gps::Position,
    model::Game,
    server::{games::game_on, Flow, Rules},
};
use leptos::prelude::ServerFnError;
use serde_json::Value;
use sqlx::SqliteConnection;

use super::{Changes, Playing, Result, Turn};

/// The game being played, as its cards see it. Each has a plain answer already,
/// so a game only writes the ones it has a rule for. Those about the thing one
/// team holds are for a game with a role that `holds` something.
///
/// The card engine runs inside other changes, such as a clock running out, so
/// it's given these rules rather than a [`Flow`].
#[async_trait]
pub trait CardRules: Rules {
    /// The team with the thing one team holds, if anyone has it.
    async fn holder(&self, _conn: &mut SqliteConnection, _game: i64) -> Result<Option<i64>> {
        Ok(None)
    }

    /// Who had it at `at`.
    async fn holder_at(&self, conn: &mut SqliteConnection, game: i64, _at: i64) -> Result<Option<i64>> {
        self.holder(conn, game).await
    }

    /// Who took it last, and when.
    async fn last_taken(&self, _conn: &mut SqliteConnection, _game: i64) -> Result<Option<(i64, i64)>> {
        Ok(None)
    }

    /// Where it is, and when it was there, to check a player's location
    /// against.
    async fn thing_at(&self, _flow: &Flow) -> Option<(Position, i64)> {
        None
    }

    /// Seconds the holder has left of being safe from cards that wait for it
    /// (`targeting.not_during_tag_immunity`).
    async fn immunity(&self, _conn: &mut SqliteConnection, _game: i64, _now: i64) -> Result<i64> {
        Ok(0)
    }

    /// How long play went on between `since` and `now`. A game that can pause
    /// leaves the pauses out.
    async fn secs_played(&self, _conn: &mut SqliteConnection, _game: i64, since: i64, now: i64) -> Result<i64> {
        Ok(now - since)
    }

    /// Where a player can choose a spot for a card that needs one.
    async fn areas(&self, _conn: &mut SqliteConnection, _game: i64) -> Result<Areas> {
        Ok(Areas::Anywhere)
    }

    /// Send `message` to `team`'s phones: whether it went to any. Once a message
    /// with a `notice` gets through, call [`notice_tx`](super::notice_tx) with
    /// it. By default nothing is sent, and a team reads its cards on screen.
    async fn send(
        &self,
        _conn: &mut SqliteConnection,
        _game: i64,
        _team: i64,
        _message: Message<'_>,
        _notice: Option<i64>,
    ) -> Result<bool> {
        Ok(false)
    }

    /// Whether one of the game's own effects stays on the table while it works.
    /// The rest answer at once.
    fn lasts(&self, effect: &CardEffectSpec, _card: &CardDef) -> Result<bool> {
        Err(no_code(effect))
    }

    /// What the game's own effects need from outside the database when `team`
    /// plays `card`, or uses the one it's playing again when there's none. It's
    /// looked up before the play, which checks everything itself.
    async fn look_up(&self, _flow: &Flow, _game: i64, _team: i64, _card: Option<&CardDef>) -> Result<Found> {
        Ok(Found::default())
    }

    /// Start one of the game's own effects, from the card in `play`.
    async fn start(&self, _turn: &mut Turn<'_, '_>, _play: &mut Playing<'_>, effect: &CardEffectSpec) -> Result<()> {
        Err(no_code(effect))
    }

    /// Use another of the charges of card `instance`, from `fix`.
    async fn press(&self, _turn: &mut Turn<'_, '_>, _instance: i64, _fix: Position, _found: &Found) -> Result<()> {
        Err(ServerFnError::new("This card has nothing left to use"))
    }

    /// Effects that end when the team that played them has to hand the thing
    /// over.
    fn end_with_the_hold(&self) -> &'static [&'static str] {
        &[]
    }

    /// The seal on a card one of the game's own effects is running on, when
    /// there's more to say than its clock.
    fn seal(&self, _effect_type: &str, _params: &str) -> Result<Option<Seal>> {
        Ok(None)
    }

    /// What the team can do with a card one of the game's own effects sits on.
    /// `next` is how long until it can use the next charge.
    fn in_play(&self, _effect_type: &str, _params: &str, _next: Option<Countdown>) -> Option<InPlay> {
        None
    }

    /// What pages may see of a report of `kind` that kept `payload`, to draw it
    /// with. `found` is what was looked up, right after the play that made it.
    fn finding(&self, _kind: &str, _payload: Value, _found: Option<&Found>) -> Value {
        Value::Null
    }

    /// `changes` in `game` are saved, and pages have been told.
    fn changed(&self, _flow: &Flow, _game: i64, _changes: &Changes) {}
}

fn no_code(effect: &CardEffectSpec) -> ServerFnError {
    ServerFnError::new(format!("This game has no code for {}", effect.kind.id))
}

/// What a game looked up for a play, in a type of its own.
#[derive(Clone, Debug, Default)]
pub struct Found(Option<Arc<dyn Any + Send + Sync>>);

impl Found {
    pub fn new(found: impl Any + Send + Sync) -> Self {
        Self(Some(Arc::new(found)))
    }

    pub fn get<T: Any>(&self) -> Option<&T> {
        self.0.as_deref()?.downcast_ref()
    }
}

/// A message to a team's phones.
#[derive(Clone, Copy, Debug)]
pub enum Message<'a> {
    Sms(&'a str),
    /// A voice clip, texting `fallback` if nobody answers.
    Call { clip: &'a str, fallback: Option<&'a str> },
}

/// Where on a game's map a player can choose a spot.
pub enum Areas {
    Anywhere,
    /// Only in the sectors, and the Gamemaster hasn't drawn any yet.
    NoneDrawn,
    /// Only in a sector. This gives the name of the one a spot is in.
    Sectors(Box<dyn Fn(Position) -> Option<String> + Send + Sync>),
}

impl Areas {
    /// The name of the sector `spot` is in.
    pub fn name(&self, spot: Position) -> Option<String> {
        match self {
            Self::Sectors(name) => name(spot),
            Self::Anywhere | Self::NoneDrawn => None,
        }
    }
}

/// A game as it is in one transaction, with who's on which side.
#[derive(Clone)]
pub struct Session<'a> {
    pub rules: &'a dyn CardRules,
    pub game: Game,
    /// The team with the thing one team holds.
    pub holder: Option<i64>,
}

impl<'a> Session<'a> {
    pub async fn load(rules: &'a dyn CardRules, conn: &mut SqliteConnection, game: i64) -> Result<Self> {
        let holder = rules.holder(conn, game).await?;
        let game = game_on(conn, game).await?.ok_or_else(|| ServerFnError::new("Game not found"))?;
        Ok(Self { rules, game, holder })
    }

    /// The side `team` is on.
    pub fn role_of(&self, team: i64) -> Role {
        Role::of_team(self.holder == Some(team))
    }
}

impl Deref for Session<'_> {
    type Target = Game;
    fn deref(&self) -> &Game {
        &self.game
    }
}
