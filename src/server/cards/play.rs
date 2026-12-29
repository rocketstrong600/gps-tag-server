//! Playing a curse or power-up from the hand.
//!
//! A card with a lasting effect stays on the table while it works: on the
//! player's own table for a power-up that only helps them, otherwise in the
//! target team's hand as an incoming card (one per Hunter for *Radar*). A card
//! that answers at once is spent. Its effects become `timed_effects` rows (see
//! `effect.rs`), and anything a power-up learns is kept as an intel report for
//! the player's team.
use std::collections::BTreeMap;

use super::*;
use box_proto::BoxCurseKind;
use card_studio::{
    card_table::{format_duration, PlayRequest},
    card_view::interpolate_vars,
    decision::CheckOutcome,
    gps::{self, Position, Spoof},
    schema::{ActionHook, CardEffectSpec, NumberOrInput, TargetKind},
};

use super::{
    actions::Hook,
    standing,
    effect::{self, BoxCurse, Charges, Clock, NewEffect},
    waits::Waits,
};
use crate::{
    models::{range_label, GameSession, TimedEffectKind},
    server::places::Found,
};

/// What the server knows beyond the database when a card is played, looked up
/// before its transaction: The Box's position and, for *Take-Out*, the
/// nearest place to the signature.
#[derive(Clone, Debug, Default)]
pub struct Field {
    pub box_fix: Option<BoxFix>,
    pub place: Option<Place>,
}

/// Where The Box last said it was, and when its receiver took that fix.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoxFix {
    pub position: Position,
    pub fixed_at: i64,
}

/// What a location power-up reads: the signature, and when The Box took the
/// fix behind it. The Box can go a while without a fix (indoors, or deep in a
/// bag), so a reading says how old its fix was. Under a spoof the age is
/// still the real fix's, so it can't give the spoof away.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Signature {
    pub position: Position,
    pub fixed_at: i64,
}

impl Signature {
    /// `summary`, then how old The Box's fix was at `now`.
    pub fn aged(&self, summary: &str, now: i64) -> String {
        format!("{summary} Based on where The Box was {} ago.", age_text(now - self.fixed_at))
    }
}

/// "8 s", "3 min" or "1 h 5 min". At least a second: The Box's receiver and
/// the server keep slightly different clocks.
fn age_text(secs: i64) -> String {
    match secs.max(1) {
        s @ ..60 => format!("{s} s"),
        s @ 60..3600 => format!("{} min", s / 60),
        s => format!("{} h {} min", s / 3600, s % 3600 / 60),
    }
}

/// *Take-Out*'s answer, looked up from an outside service.
#[derive(Clone, Debug)]
pub struct Place {
    pub found: Found,
    /// The signature it was looked up for.
    pub near: Position,
}

/// How far the signature may move while *Take-Out* looks up a place, as a
/// *Decoy* walks: a *Projection* that started meanwhile moves it further.
const PLACE_DRIFT_M: f64 = 30.0;

/// An effect stays on the table while it works; the rest answer at once.
fn lasts(effect: &CardEffectSpec, card: &CardDef) -> bool {
    use CardEffectSpec::*;
    match effect {
        BoxFragile { .. } | BoxDontMove { .. } | BoxSpeedLimit { .. } => true,
        BoxProjection { .. } | BoxDecoy { .. } | Bearing { .. } => true,
        Lethargy { .. } | Stranded { .. } | ReplaceHandCardBlocker { .. } => true,
        HotterColder { .. } => card.usage.as_ref().is_some_and(|u| u.charges > 1),
        Sector {} | WithinRadius { .. } | NearestPlace { .. } | SwapHands {} => false,
        AssignChallenge { .. } | Custom { .. } => false,
    }
}

/// Whether the card works by putting a challenge on the clock, as *Not It*
/// does. Its deadline sits on that challenge, and nobody holds the card.
fn assigns_challenge(card: &CardDef) -> bool {
    card.effects
        .iter()
        .any(|e| matches!(e, CardEffectSpec::AssignChallenge { .. }))
}

/// Whether the card asks its targets for proof against the clock.
fn asks_proof(card: &CardDef) -> bool {
    card.asks_target_for_proof() && !assigns_challenge(card)
}

/// Where The Box reads as being: its fix, moved by the newest *Projection*
/// or *Decoy* the holder of The Box has running.
pub(crate) async fn signature(
    conn: &mut sqlx::SqliteConnection,
    game: &GameSession,
    box_fix: Option<BoxFix>,
    now: i64,
) -> Result<Signature> {
    let real = box_fix
        .filter(|f| f.position.is_valid())
        .ok_or_else(|| ServerFnError::new("The Box hasn't reported its position yet"))?;
    let spoof: Option<(String, i64, i64, Option<i64>)> = sqlx::query_as(
        "SELECT params_json, duration_secs, remaining_secs, started_at FROM timed_effects
         WHERE game_id = ? AND status = 'active' AND source_team_id IS ?
         AND effect_type IN ('box_projection', 'box_decoy')
         AND (started_at IS NULL OR started_at + remaining_secs > ?)
         ORDER BY id DESC LIMIT 1",
    )
    .bind(game.id)
    .bind(game.hunted_team_id)
    .bind(now)
    .fetch_optional(conn)
    .await?;
    let position = match spoof {
        Some((json, duration, remaining, started)) => effect::params::<Spoof>(&json)?
            .signature(real.position, effect::running_secs(duration, remaining, started, now)),
        None => real.position,
    };
    Ok(Signature {
        position,
        fixed_at: real.fixed_at,
    })
}

/// Why a team under *Lethargy* can't use its card.
pub(super) fn lethargy(kind: CardKind) -> ServerFnError {
    ServerFnError::new(format!("Lethargy: your team can't use {} yet", kind.many()))
}

/// Whether *Lethargy* stops `team` using the cards that help it at `now`, by
/// its own clock rather than by whether the sweep has ended it yet.
pub(super) async fn lethargic(conn: &mut sqlx::SqliteConnection, game: i64, team: i64, now: i64) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM timed_effects WHERE game_id = ? AND target_team_id = ?
         AND status = 'active' AND effect_type = ?
         AND (started_at IS NULL OR started_at + remaining_secs > ?))",
    )
    .bind(game)
    .bind(team)
    .bind(effect::LETHARGY)
    .bind(now)
    .fetch_one(conn)
    .await?)
}

/// Cards a team holds that can change hands or go on the clock: not its
/// mandatory one and none already on the clock.
pub(super) async fn loose_cards(conn: &mut sqlx::SqliteConnection, game: i64, team: i64) -> Result<Vec<i64>> {
    Ok(sqlx::query_scalar(
        "SELECT i.id FROM game_card_instances i JOIN game_card_copies c ON c.id = i.copy_id
         WHERE i.game_id = ? AND i.team_id = ? AND i.closed_at IS NULL
         AND c.kind IN (SELECT value FROM json_each(?)) AND c.location = 'held'
         AND NOT EXISTS (SELECT 1 FROM timed_effects e WHERE e.card_instance_id = i.id AND e.status = 'active')
         AND NOT EXISTS (SELECT 1 FROM team_challenge_locks l WHERE l.instance_id = i.id AND l.cleared_at IS NULL)
         ORDER BY i.id",
    )
    .bind(game)
    .bind(team)
    .bind(kinds_like(|t| t.can_pass))
    .fetch_all(conn)
    .await?)
}

/// Every team with a confirmed player.
pub(super) async fn playing_teams(conn: &mut sqlx::SqliteConnection, game: i64) -> Result<Vec<i64>> {
    Ok(sqlx::query_scalar(
        "SELECT t.id FROM teams t WHERE t.game_id = ? AND EXISTS (
            SELECT 1 FROM players p WHERE p.game_id = t.game_id AND p.team_id = t.id
            AND p.number_confirmed = 1)
         ORDER BY t.id",
    )
    .bind(game)
    .fetch_all(conn)
    .await?)
}

/// Every other playing team, which a backfire can pick.
pub(super) async fn other_teams(conn: &mut sqlx::SqliteConnection, game: i64, team: i64) -> Result<Vec<i64>> {
    let mut teams = playing_teams(conn, game).await?;
    teams.retain(|&other| other != team);
    Ok(teams)
}

/// The bearing from `fix` to the signature, as a player reads it.
pub(crate) fn bearing_text(fix: Position, signature: Position) -> (f64, String) {
    let bearing = gps::bearing_deg(fix, signature);
    // Rounded before it's wrapped, so 359.7° reads as 0°, not 360°.
    let text = format!("{}° {}", bearing.round() as i64 % 360, gps::compass_point(bearing));
    (bearing, text)
}

impl Turn<'_, '_> {
    pub(super) async fn play(&mut self, req: &PlayRequest, field: &Field, role: Role) -> Result<()> {
        let held = self.held(req.instance_id).await?;
        if held.closed.is_some() || held.location != "held" {
            return Err(ServerFnError::new("This card can't be played now"));
        }
        let card = held.card.clone();
        if card.proof_to_play() {
            return Err(ServerFnError::new("This card is played by sending its proof"));
        }
        let kind = card.kind;
        if !kind.is_played() {
            return Err(ServerFnError::new(format!("{} are done, not played", kind.plural)));
        }
        if kind.is_helpful() && self.lethargic().await? {
            return Err(lethargy(kind));
        }
        if kind.by_role && !card.usable_by(role) {
            return Err(ServerFnError::new(format!("Your team can't use this {} in its current role", kind.one())));
        }
        let session = self.session().await?;
        let targets = self.targets(&card, req.target_team_id, &session).await?;
        let waits = Waits::load(self.tx, &session, self.team, self.now).await?;
        if let Some(block) = targets.iter().find_map(|&team| waits.landing(&card, team)) {
            return Err(ServerFnError::new(block.message(self.now)));
        }
        let fix = req.fix.filter(|f| f.is_valid());
        let mut play = Playing {
            card: &card,
            held: &held,
            caster: Some(held.team),
            rival: single(&targets).or(req.target_team_id),
            req,
            field,
            fix,
            session: &session,
            body: interpolate_vars(&card.body, &held.vars),
            seats: Vec::new(),
            notices: BTreeMap::new(),
            messages: Vec::new(),
        };

        // Validate any chosen map locations (must lie inside a drawn game
        // sector) and store them in the delivered card's vars.
        let mut extra_vars = BTreeMap::new();
        let mut location_sectors = BTreeMap::new();
        let location_inputs: Vec<_> = card
            .play_inputs
            .iter()
            .filter(|i| i.input_type == card_studio::schema::PlayInputType::Location)
            .collect();
        if !location_inputs.is_empty() {
            let sectors = crate::server::sectors::list(self.tx, self.game).await?;
            if sectors.is_empty() {
                return Err(ServerFnError::new(format!(
                    "{} needs the Gamemaster to draw at least one sector first",
                    card.title
                )));
            }
            for input in location_inputs {
                let raw = req
                    .inputs
                    .get(&input.key)
                    .ok_or_else(|| ServerFnError::new(format!("Choose {} on the map", input.label)))?;
                let pos = Position::parse_lat_lon(raw)
                    .ok_or_else(|| ServerFnError::new(format!("Choose a valid spot for {}", input.label)))?;
                let Some(sector) = crate::server::sectors::on_top(&sectors, pos) else {
                    return Err(ServerFnError::new(
                        "Choose a location inside the game's sectors",
                    ));
                };
                location_sectors.insert(input.key.clone(), sector.name.clone());
                extra_vars.insert(input.key.clone(), pos.format_lat_lon());
            }
        }

        // Put the card where it will work, or spend it.
        let lasting = card.effects.iter().any(|e| lasts(e, &card)) || asks_proof(&card);
        if !lasting {
            self.leave_play(&held).await?;
        } else if targets.is_empty() {
            self.set_location(held.copy, "active").await?;
            play.seats.push((self.team, held.id));
        } else {
            for (i, &team) in targets.iter().enumerate() {
                let instance = self.deliver(&held, team, i == 0, &extra_vars).await?;
                play.seats.push((team, instance));
            }
        }
        self.work(&mut play, &targets, &location_sectors).await?;
        let message = match play.messages.is_empty() {
            true => format!("Played {}.", card.title),
            false => play.messages.join(" "),
        };
        self.changes.played = Some(message);
        self.changes.teams.extend(targets.iter().filter(|&&t| t != self.team));
        Ok(())
    }

    /// A standing card's proof, sent at `sent`, was approved: play it on the
    /// team holding The Box, if the play still lands. The player's own copy
    /// stays in the hand, and the target gets a copy of its own. Returns what
    /// the team is told, which the card shows with the approved attempt.
    pub(super) async fn play_proved(&mut self, held: &Held, sent: i64) -> Result<String> {
        let card = held.card.clone();
        let session = self.session().await?;
        let waits = Waits::load(self.tx, &session, self.team, self.now).await?;
        let mut late = waits.blocked(&card).map(|block| block.outcome());
        if let (None, Some(holder)) = (&late, gps_tag::holder(&session)) {
            late = standing::too_late(self.tx, self.game, &card, holder, sent, self.now).await?;
        }
        if let Some(reason) = late {
            return Ok(format!("Approved, but it didn't land: {reason}."));
        }
        let req = PlayRequest {
            instance_id: held.id,
            ..PlayRequest::default()
        };
        let field = Field::default();
        let targets = self.targets(&card, None, &session).await?;
        let mut play = Playing {
            card: &card,
            held,
            caster: Some(held.team),
            rival: single(&targets).or(req.target_team_id),
            req: &req,
            field: &field,
            fix: None,
            session: &session,
            body: interpolate_vars(&card.body, &held.vars),
            seats: Vec::new(),
            notices: BTreeMap::new(),
            messages: Vec::new(),
        };
        if card.effects.iter().any(|e| lasts(e, &card)) {
            let no_extra = BTreeMap::new();
            for &team in &targets {
                let instance = self.deliver(held, team, false, &no_extra).await?;
                play.seats.push((team, instance));
            }
        }
        let no_sectors = BTreeMap::new();
        self.work(&mut play, &targets, &no_sectors).await?;
        self.changes.teams.extend(targets.iter().filter(|&&t| t != self.team));
        let names: Vec<String> = sqlx::query_scalar(
            "SELECT team_name FROM teams WHERE game_id = ? AND id IN (SELECT value FROM json_each(?)) ORDER BY id",
        )
        .bind(self.game)
        .bind(serde_json::to_string(&targets)?)
        .fetch_all(&mut **self.tx)
        .await?;
        Ok(format!("{} landed on {}.", card.title, names.join(", ")))
    }

    /// A Curse Shop backfire: the curse just bought, already in play on the
    /// buyer's table, works on the buyer as if another team had cast it.
    ///
    /// With no caster to choose, the backfire makes the curse's choices at
    /// random. The shop only backfires a curse whose choices it can make.
    pub(super) async fn backfire(&mut self, instance: i64) -> Result<()> {
        let held = self.held(instance).await?;
        let card = held.card.clone();
        let session = self.session().await?;
        let req = self.random_choices(&card, instance).await?;
        let field = Field::default();
        let mut play = Playing {
            card: &card,
            held: &held,
            caster: None,
            rival: req.target_team_id,
            req: &req,
            field: &field,
            fix: None,
            session: &session,
            body: interpolate_vars(&card.body, &held.vars),
            seats: vec![(self.team, instance)],
            notices: BTreeMap::new(),
            messages: Vec::new(),
        };
        let lasting = card.effects.iter().any(|e| lasts(e, &card)) || asks_proof(&card);
        if !lasting {
            self.leave_play(&held).await?;
        }
        let no_sectors = BTreeMap::new();
        self.work(&mut play, &[self.team], &no_sectors).await
    }

    /// Take a played card that stays on nobody's table out of its hand. One
    /// that put a challenge on the clock isn't back in the deck until that
    /// clock ends, when the `settle_source_card` trigger discards it.
    async fn leave_play(&mut self, held: &Held) -> Result<()> {
        if !assigns_challenge(&held.card) {
            return self.close(held, "completed").await;
        }
        self.close_instance(held, "completed").await?;
        self.set_location(held.copy, "active").await
    }

    /// A play of `card` with each of its choices made at random.
    async fn random_choices(&mut self, card: &CardDef, instance: i64) -> Result<PlayRequest> {
        use rand::{seq::IndexedRandom, Rng};
        let picks = card
            .backfire_picks()
            .ok_or_else(|| ServerFnError::new(format!("This {} can't backfire", card.kind.one())))?;
        let challenge = match picks.own_card {
            true => loose_cards(self.tx, self.game, self.team).await?.choose(self.rng).copied(),
            false => None,
        };
        let rival = match picks.other_team {
            true => other_teams(self.tx, self.game, self.team).await?.choose(self.rng).copied(),
            false => None,
        };
        let mut req = PlayRequest {
            instance_id: instance,
            target_team_id: rival,
            ..PlayRequest::default()
        };
        for input in &card.play_inputs {
            use card_studio::schema::PlayInputType::*;
            let value = match input.input_type {
                Direction => {
                    let (min, max) = (input.min.unwrap_or(0.0).max(0.0), input.max.unwrap_or(360.0).min(360.0));
                    let deg = if max > min { self.rng.random_range(min..max) } else { min };
                    format!("{:.0}", deg.floor().min(359.0))
                }
                Distance => {
                    let max = input.max.unwrap_or(1.0);
                    let min = input.min.unwrap_or(1.0).clamp(1.0, max);
                    format!("{:.0}", self.rng.random_range(min..=max))
                }
                TargetTeam => rival.map(|t| t.to_string()).unwrap_or_default(),
                OwnHandCard => challenge.map(|c| c.to_string()).unwrap_or_default(),
                Text | Location => return Err(ServerFnError::new(format!("This {} can't backfire", card.kind.one()))),
            };
            req.inputs.insert(input.key.clone(), value);
        }
        Ok(req)
    }

    /// Start the card's effects on its seats, ask for proof, and announce it.
    async fn work(
        &mut self,
        play: &mut Playing<'_>,
        targets: &[i64],
        location_sectors: &BTreeMap<String, String>,
    ) -> Result<()> {
        let card = play.card;
        for spec in &card.effects {
            self.apply(play, spec).await?;
        }
        if asks_proof(card) {
            let blocks_claim = card.blocks_claim();
            let clock = match card.deadline_secs() {
                Some(s) => Clock::OnNotice(i64::from(s)),
                None if blocks_claim => Clock::Open,
                None => Clock::OnNotice(180),
            };
            let target_sector = if card.checkpoints.is_empty() && card.map_indicator_secs != Some(0) {
                match card.verify.as_ref().and_then(|v| v.gps_rule.as_ref()) {
                    Some(card_studio::schema::GpsRuleSpec::ChosenPoint { input, .. }) => {
                        location_sectors.get(input).map(String::as_str)
                    }
                    _ => None,
                }
            } else {
                None
            };
            let note = if blocks_claim {
                let thing = held_thing();
                Some(match target_sector {
                    Some(sector) => format!("Go to the marked spot in {sector} (open Map to see it) before claiming {thing}."),
                    None => format!("Complete this card before claiming {thing}."),
                })
            } else {
                None
            };
            for &(team, instance) in &play.seats.clone() {
                let mut deadline = play.effect(TimedEffectKind::of(card.kind), effect::DEADLINE, clock);
                deadline.target = Some(team);
                deadline.instance = Some(instance);
                if let Some(ref text) = note {
                    deadline.instructions = Some(text);
                }
                deadline.params = serde_json::to_value(effect::Deadline {
                    played: Some(play.held.id),
                    blocks_claim,
                })?;
                let id = self.start(deadline).await?;
                play.notices.insert(team, id);
            }
            let back = match card.returns_with_proof() {
                true => " The card comes back to you with what they send.",
                false => "",
            };
            let thing = held_thing();
            play.messages.push(match (targets.len(), clock) {
                (1, Clock::Open) => format!("{} sent. They can't claim {thing} until they complete it.{back}", card.title),
                (n, Clock::Open) => format!("{} sent to {n} teams. They can't claim {thing} until they complete it.{back}", card.title),
                (1, _) => format!("{} sent. Their clock starts once they've seen it.{back}", card.title),
                (n, _) => format!("{} sent to {n} teams. Each clock starts once that team has seen it.{back}", card.title),
            });
        }
        self.announce(play, targets).await?;
        self.changes.changed = true;
        self.changes.stock |= card.kind.runs_out();
        Ok(())
    }

    /// Run `on_play` for each target, and make sure each target with a
    /// deadline hears about it.
    async fn announce(&mut self, play: &Playing<'_>, targets: &[i64]) -> Result<()> {
        let card = play.card;
        let recipients: Vec<Option<i64>> = match targets {
            [] => vec![None],
            _ => targets.iter().copied().map(Some).collect(),
        };
        for target in recipients {
            let notice = target.and_then(|t| play.notices.get(&t).copied());
            let hook = Hook {
                hook: ActionHook::OnPlay,
                target_kind: card.target(),
                player: play.caster,
                target,
                source: LedgerSourceType::Card(card.kind),
                source_id: play.held.id,
                notice,
                title: &card.title,
                vars: &play.held.vars,
            };
            let messaged = self.run_actions(&hook, &card.on_play).await?;
            if let (Some(team), Some(effect)) = (target, notice) {
                if !messaged.contains(&team) {
                    let game = &card_game().name;
                    let text = match (card.deadline_secs(), card.blocks_claim()) {
                        (None, true) => format!(
                            "{game} · {}: open the game — you can't claim {} until you complete it.",
                            card.title,
                            held_thing()
                        ),
                        (secs, _) => format!(
                            "{game} · {}: open the game and send your proof within {}.",
                            card.title,
                            format_duration(i64::from(secs.unwrap_or(180)))
                        ),
                    };
                    self.queue(team, crate::server::comms::Outgoing::Sms(&text), Some(effect))
                        .await?;
                }
            }
        }
        Ok(())
    }

    async fn apply(&mut self, play: &mut Playing<'_>, spec: &CardEffectSpec) -> Result<()> {
        use CardEffectSpec::*;
        let card = play.card;
        let kind = TimedEffectKind::of(card.kind);
        match spec {
            BoxFragile { warmup_secs, duration_secs, max_accel_mg, max_gyro_dps, ends_on_violation } => {
                let rule = BoxCurseKind::FragileBox { max_accel_mg: *max_accel_mg, max_gyro_dps: *max_gyro_dps };
                self.box_curse(play, spec, rule, *warmup_secs, *duration_secs, *ends_on_violation).await?;
            }
            BoxDontMove { warmup_secs, duration_secs, max_accel_mg, max_gyro_dps, ends_on_violation } => {
                let rule = BoxCurseKind::DontMove { accel_mg: *max_accel_mg, gyro_dps: *max_gyro_dps };
                self.box_curse(play, spec, rule, *warmup_secs, *duration_secs, *ends_on_violation).await?;
            }
            BoxSpeedLimit { warmup_secs, duration_secs, max_speed_mps, window_secs, ends_on_violation } => {
                let rule = BoxCurseKind::SpeedLimit {
                    max_speed_mps: *max_speed_mps,
                    window_secs: u32::from(*window_secs),
                };
                self.box_curse(play, spec, rule, *warmup_secs, *duration_secs, *ends_on_violation).await?;
            }
            Lethargy { duration_secs } | Stranded { duration_secs, .. } => {
                for (team, instance) in play.seats.clone() {
                    let mut e = play.effect(kind, spec.type_name(), Clock::Runs(i64::from(*duration_secs)));
                    e.target = Some(team);
                    e.instance = Some(instance);
                    if let Stranded { get_back_secs, .. } = spec {
                        e.params = serde_json::to_value(effect::RoadRule { get_back_secs: *get_back_secs, back_by: None })?;
                    }
                    self.start(e).await?;
                }
                play.messages.push(format!("{} is in effect for {}.", card.title, format_duration(i64::from(*duration_secs))));
            }
            ReplaceHandCardBlocker { remove_cost_cash } => {
                for (team, instance) in play.seats.clone() {
                    self.replace_random_challenge(team).await?;
                    let mut e = play.effect(kind, effect::BLOCKER, Clock::Open);
                    e.target = Some(team);
                    e.instance = Some(instance);
                    e.params = serde_json::to_value(effect::Blocker { remove_cost_cash: *remove_cost_cash })?;
                    self.start(e).await?;
                }
                play.messages.push(format!("{} is blocking a slot in their hand.", card.title));
            }
            BoxProjection { duration_secs, bearing_deg, distance_m } => {
                let spoof = Spoof::Projection {
                    bearing_deg: bearing(card, bearing_deg, &play.req.inputs)?,
                    distance_m: distance(card, distance_m, &play.req.inputs)?,
                };
                self.spoof(play, spec, spoof, *duration_secs).await?;
            }
            BoxDecoy { duration_secs, bearing_deg, distance_m, speed_mps } => {
                let origin = play
                    .field
                    .box_fix
                    .map(|f| f.position)
                    .filter(|p| p.is_valid())
                    .ok_or_else(|| ServerFnError::new("The Box hasn't reported its position yet"))?;
                let spoof = Spoof::Decoy {
                    origin,
                    bearing_deg: bearing(card, bearing_deg, &play.req.inputs)?,
                    distance_m: distance(card, distance_m, &play.req.inputs)?,
                    speed_mps: speed_mps.map_or(gps::WALKING_MPS, f64::from),
                };
                self.spoof(play, spec, spoof, *duration_secs).await?;
            }
            Bearing { duration_secs } => {
                let (_, instance) = play.seat()?;
                let reading = match play.fix {
                    Some(fix) => {
                        let signature = signature(self.tx, play.session, play.field.box_fix, self.now).await?;
                        let (deg, text) = bearing_text(fix, signature.position);
                        Some((fix, signature, deg, text))
                    }
                    None => None,
                };
                let mut e = play.effect(kind, effect::BEARING, Clock::Runs(i64::from(*duration_secs)));
                e.target = Some(self.team);
                e.instance = Some(instance);
                if let Some((fix, _, deg, _)) = reading {
                    e.params = serde_json::to_value(effect::BearingState {
                        at: fix,
                        bearing_deg: deg,
                        read_at: self.now,
                    })?;
                }
                self.start(e).await?;
                match reading {
                    Some((fix, signature, deg, text)) => {
                        let summary = signature.aged(&format!("The Box is {text} from you."), self.now);
                        let payload = serde_json::json!({
                            "at": fix,
                            "bearing_deg": deg,
                            "box_fixed_at": signature.fixed_at,
                        });
                        self.intel(Some(instance), "bearing", &card.title, &summary, payload).await?;
                        play.messages.push(summary);
                    }
                    None => play.messages.push(format!("{} is live. Open it to read the bearing.", card.title)),
                }
            }
            WithinRadius { radius_m } => {
                let fix = play.need_fix()?;
                let signature = signature(self.tx, play.session, play.field.box_fix, self.now).await?;
                let outcome = gps::judge(fix, signature.position, *radius_m).outcome;
                let away = match outcome {
                    CheckOutcome::Pass => format!("within {radius_m:.0} m of you"),
                    CheckOutcome::Fail => format!("more than {radius_m:.0} m from you"),
                    CheckOutcome::Unsure => format!("about {radius_m:.0} m from you"),
                };
                let summary = signature.aged(&format!("{}: The Box is {away}.", range_label(outcome)), self.now);
                let payload = serde_json::json!({
                    "at": fix,
                    "radius_m": radius_m,
                    "outcome": outcome,
                    "box_fixed_at": signature.fixed_at,
                });
                self.intel(Some(play.held.id), "within_radius", &card.title, &summary, payload).await?;
                play.messages.push(summary);
            }
            HotterColder { scale } => {
                let fix = play.need_fix()?;
                let signature = signature(self.tx, play.session, play.field.box_fix, self.now).await?;
                let usage = card.usage.clone().unwrap_or(card_studio::schema::CardUsageSpec {
                    charges: 1,
                    cooldown_secs: 0,
                    expires_after_secs: None,
                });
                let mut charges = Charges::new(&usage, scale.rolled(self.rng));
                let summary = signature.aged(&charges.read(fix, signature.position), self.now);
                charges.said = summary.clone();
                let instance = match lasts(spec, card) {
                    true => {
                        let (_, instance) = play.seat()?;
                        let clock = usage.expires_after_secs.map_or(Clock::Open, |s| Clock::Runs(i64::from(s)));
                        let mut e = play.effect(kind, effect::HOTTER_COLDER, clock);
                        e.target = Some(self.team);
                        e.instance = Some(instance);
                        e.params = serde_json::to_value(&charges)?;
                        self.start(e).await?;
                        self.charge_cooldown(card, instance, usage.cooldown_secs).await?;
                        instance
                    }
                    false => play.held.id,
                };
                let payload = charges.payload(fix, signature.fixed_at);
                self.intel(Some(instance), "temperature", &card.title, &summary, payload).await?;
                play.messages.push(summary);
            }
            NearestPlace { place_type } => {
                let place = play
                    .field
                    .place
                    .as_ref()
                    .ok_or_else(|| ServerFnError::new("Couldn't find a place near The Box. Try again shortly."))?;
                // The place must be near the signature now, not as it was.
                let signature = signature(self.tx, play.session, play.field.box_fix, self.now).await?;
                if gps::distance_m(signature.position, place.near) > PLACE_DRIFT_M {
                    return Err(ServerFnError::new("The Box's signature moved while finding a place. Try again."));
                }
                let nearest = format!("The nearest {} to The Box", place_type.replace('_', " "));
                let mut payload = serde_json::json!({ "place_type": place_type, "box_fixed_at": signature.fixed_at });
                let (kind, summary) = match &place.found {
                    Found::Osm(name) => {
                        payload["name"] = name.as_str().into();
                        ("nearest_place", format!("{nearest} is {name}."))
                    }
                    // Google's name for it can't be kept, here or in the words.
                    Found::Google { id, .. } => {
                        payload["google_id"] = id.as_str().into();
                        ("google_place", format!("{nearest}."))
                    }
                };
                let summary = signature.aged(&summary, self.now);
                self.intel(Some(play.held.id), kind, &card.title, &summary, payload).await?;
                play.messages.push(summary);
            }
            Sector {} => {
                let sectors = crate::server::sectors::list(self.tx, self.game).await?;
                if sectors.len() < 2 {
                    return Err(ServerFnError::new(format!(
                        "{} needs the Gamemaster to draw at least two sectors first",
                        card.title
                    )));
                }
                let signature = signature(self.tx, play.session, play.field.box_fix, self.now).await?;
                // Where sectors overlap, the one on top holds the signature.
                let top = crate::server::sectors::on_top(&sectors, signature.position);
                let summary = signature.aged(&crate::server::sectors::answer(top), self.now);
                // Every sector as it was drawn, so the report's map still shows
                // what Echo looked at if the Gamemaster redraws them.
                let payload = serde_json::json!({
                    "sectors": top.into_iter().collect::<Vec<_>>(),
                    "drawn": sectors,
                    "box_fixed_at": signature.fixed_at,
                });
                self.intel(Some(play.held.id), "sector", &card.title, &summary, payload).await?;
                play.messages.push(summary);
            }
            SwapHands {} => {
                let other = play.only_target()?;
                self.swap_challenges(other).await?;
                self.intel(Some(play.held.id), "swap_hands", &card.title, "You swapped challenges with another team.", serde_json::json!({}))
                    .await?;
                play.messages.push("Challenges swapped.".to_string());
            }
            AssignChallenge { input } => self.pass_challenge(play, input).await?,
            Custom { handler, params } => {
                // The Gamemaster runs a bespoke effect by hand.
                self.changes.deferred.push(CardActionSpec::Custom {
                    handler: handler.clone(),
                    params: params.clone(),
                });
            }
        }
        Ok(())
    }

    async fn box_curse(
        &mut self,
        play: &mut Playing<'_>,
        spec: &CardEffectSpec,
        rule: BoxCurseKind,
        warmup_secs: u32,
        duration_secs: u32,
        ends_on_violation: bool,
    ) -> Result<()> {
        let (team, instance) = play.seat()?;
        let total = i64::from(warmup_secs) + i64::from(duration_secs);
        let curse = BoxCurse { rule, warmup_secs, ends_on_violation, violations: 0 };
        let mut e = play.effect(TimedEffectKind::Hostile, spec.type_name(), Clock::Runs(total));
        e.target = Some(team);
        e.instance = Some(instance);
        e.params = serde_json::to_value(&curse)?;
        let id = self.start(e).await?;
        self.changes.boxes.push(BoxOp::Start(id));
        play.messages.push(format!(
            "{} is on The Box: {} to settle, then {}.",
            play.card.title,
            format_duration(i64::from(warmup_secs)),
            format_duration(i64::from(duration_secs))
        ));
        Ok(())
    }

    async fn spoof(&mut self, play: &mut Playing<'_>, spec: &CardEffectSpec, spoof: Spoof, duration_secs: u32) -> Result<()> {
        let (_, instance) = play.seat()?;
        let (bearing, metres) = match spoof {
            Spoof::Projection { bearing_deg, distance_m } | Spoof::Decoy { bearing_deg, distance_m, .. } => {
                (bearing_deg, distance_m)
            }
        };
        let summary = format!(
            "{}: the signature heads {:.0} m {} ({:.0}°) for {}.",
            play.card.title,
            metres,
            gps::compass_point(bearing),
            bearing,
            format_duration(i64::from(duration_secs))
        );
        let mut e = play.effect(TimedEffectKind::Helpful, spec.type_name(), Clock::Runs(i64::from(duration_secs)));
        e.target = Some(self.team);
        e.instance = Some(instance);
        e.instructions = Some(&summary);
        e.params = serde_json::to_value(&spoof)?;
        self.start(e).await?;
        play.messages.push(summary);
        Ok(())
    }

    /// *Not It*: the chosen challenge goes to the target with a deadline.
    async fn pass_challenge(&mut self, play: &mut Playing<'_>, input: &str) -> Result<()> {
        let chosen: i64 = play
            .req
            .inputs
            .get(input)
            .and_then(|v| v.trim().parse().ok())
            .ok_or_else(|| ServerFnError::new("Choose a challenge from your hand to pass on"))?;
        if play.caster.is_none() {
            return self.clock_own_challenge(play, chosen).await;
        }
        let target = play.only_target()?;
        match open_lock(self.tx, self.game, self.team).await? {
            Some(Lock::Pending) => return Err(ServerFnError::new("Pick your mandatory challenge first")),
            Some(Lock::Picked(id)) if id == chosen => {
                return Err(ServerFnError::new("You can't pass on your mandatory challenge"))
            }
            _ => {}
        }
        let challenge = self.held(chosen).await?;
        challenge.require_to_do()?;
        if self.sealed(chosen).await? {
            return Err(ServerFnError::new("That challenge is already on the clock"));
        }
        let passed = self.move_card(&challenge, target).await?;
        let secs = i64::from(play.card.deadline_secs().unwrap_or(600));
        let instructions = format!("Complete \"{}\" before the time runs out.", challenge.card.title);
        let mut e = play.effect(TimedEffectKind::Hostile, effect::ASSIGNED, Clock::OnNotice(secs));
        e.target = Some(target);
        e.instance = Some(passed);
        e.played = Some(play.held.id);
        e.instructions = Some(&instructions);
        let id = self.start(e).await?;
        play.notices.insert(target, id);
        let team: String = sqlx::query_scalar("SELECT team_name FROM teams WHERE id = ?")
            .bind(target)
            .fetch_one(&mut **self.tx)
            .await?;
        play.messages.push(format!("Passed {} to {team}. Their clock starts once they've seen it.", challenge.card.title));
        Ok(())
    }

    /// A backfired *Not It*: with no caster to pass a challenge on, one of
    /// the buyer's own loose challenges goes on the clock where it is.
    async fn clock_own_challenge(&mut self, play: &mut Playing<'_>, chosen: i64) -> Result<()> {
        let challenge = self.held(chosen).await?;
        challenge.require_to_do()?;
        let secs = i64::from(play.card.deadline_secs().unwrap_or(600));
        let instructions = format!("Complete \"{}\" before the time runs out.", challenge.card.title);
        let mut e = play.effect(TimedEffectKind::Hostile, effect::ASSIGNED, Clock::OnNotice(secs));
        e.target = Some(self.team);
        e.instance = Some(chosen);
        e.played = Some(play.held.id);
        e.instructions = Some(&instructions);
        let id = self.start(e).await?;
        play.notices.insert(self.team, id);
        play.messages.push(format!(
            "\"{}\" is on the clock. It starts once you've seen it.",
            challenge.card.title
        ));
        Ok(())
    }

    async fn targets(&mut self, card: &CardDef, requested: Option<i64>, session: &GameSession) -> Result<Vec<i64>> {
        let chosen = |what: &str| requested.ok_or_else(|| ServerFnError::new(format!("Choose {what} to play it on")));
        let team = match card.target() {
            TargetKind::None => return Ok(Vec::new()),
            TargetKind::Every(role) => {
                let mut teams = self.teams_in(role).await?;
                teams.retain(|&team| team != self.team);
                if teams.is_empty() {
                    return Err(ServerFnError::new(format!("There are no {} to play it on", role.plural)));
                }
                return Ok(teams);
            }
            TargetKind::Role(role) if role.is_holder() => gps_tag::holder(session)
                .ok_or_else(|| ServerFnError::new(format!("Nobody holds {} right now", role.thing())))?,
            TargetKind::Role(role) => {
                let team = chosen(&format!("a {} team", role.name))?;
                let other = gps_tag::role_of(session, team);
                if other != role {
                    return Err(ServerFnError::new(format!("Choose a {} team, not the {}", role.name, other.name)));
                }
                team
            }
            TargetKind::AnyTeam => chosen("a team")?,
        };
        if team == self.team {
            return Err(ServerFnError::new("You can't play this on your own team"));
        }
        let playing: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM players WHERE game_id = ? AND team_id = ? AND number_confirmed = 1)",
        )
        .bind(self.game)
        .bind(team)
        .fetch_one(&mut **self.tx)
        .await?;
        if !playing {
            return Err(ServerFnError::new("That team isn't playing"));
        }
        Ok(vec![team])
    }

    /// Hand the played card to `team` as an incoming card. The first target
    /// takes the player's own copy; further ones (only power-ups can have
    /// several) get a fresh copy each.
    async fn deliver(&mut self, held: &Held, team: i64, first: bool, extra_vars: &BTreeMap<String, String>) -> Result<i64> {
        let copy = if first {
            self.close_instance(held, "completed").await?;
            self.set_location(held.copy, "active").await?;
            held.copy
        } else {
            sqlx::query_scalar(
                "INSERT INTO game_card_copies(game_id, game_card_id, kind, location)
                 SELECT game_id, game_card_id, kind, 'active' FROM game_card_copies WHERE id = ? RETURNING id",
            )
            .bind(held.copy)
            .fetch_one(&mut **self.tx)
            .await?
        };
        let mut vars = held.vars.clone();
        vars.extend(extra_vars.iter().map(|(k, v)| (k.clone(), v.clone())));
        self.insert_instance(copy, team, &vars, "incoming").await
    }

    /// Move a held card to another team's hand, as an incoming card. It
    /// keeps the steps already approved, so they aren't done or paid twice;
    /// the proof behind them stays the old team's.
    async fn move_card(&mut self, held: &Held, team: i64) -> Result<i64> {
        self.close_instance(held, "removed").await?;
        let moved = self.insert_instance(held.copy, team, &held.vars, "incoming").await?;
        sqlx::query(
            "INSERT INTO checkpoint_approvals(instance_id, checkpoint_id, approved_at, approved_by)
             SELECT ?, checkpoint_id, approved_at, approved_by FROM checkpoint_approvals WHERE instance_id = ?",
        )
        .bind(moved)
        .bind(held.id)
        .execute(&mut **self.tx)
        .await?;
        Ok(moved)
    }

    async fn insert_instance(&mut self, copy: i64, team: i64, vars: &BTreeMap<String, String>, via: &str) -> Result<i64> {
        self.changes.teams.insert(team);
        Ok(sqlx::query_scalar(
            "INSERT INTO game_card_instances(game_id, copy_id, team_id, vars_json, acquired_via, acquired_at)
             VALUES (?, ?, ?, ?, ?, ?) RETURNING id",
        )
        .bind(self.game)
        .bind(copy)
        .bind(team)
        .bind(serde_json::to_string(vars)?)
        .bind(via)
        .bind(self.now)
        .fetch_one(&mut **self.tx)
        .await?)
    }

    pub(super) async fn set_location(&mut self, copy: i64, location: &str) -> Result<()> {
        sqlx::query("UPDATE game_card_copies SET location = ? WHERE id = ?")
            .bind(location)
            .bind(copy)
            .execute(&mut **self.tx)
            .await?;
        Ok(())
    }

    /// Whether an active effect sits on the card (a deadline, a curse).
    async fn sealed(&mut self, instance: i64) -> Result<bool> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM timed_effects WHERE card_instance_id = ? AND status = 'active')",
        )
        .bind(instance)
        .fetch_one(&mut **self.tx)
        .await?)
    }

    async fn loose_cards(&mut self, team: i64) -> Result<Vec<i64>> {
        loose_cards(self.tx, self.game, team).await
    }

    /// A blocker takes the place of one of the team's loose challenges.
    async fn replace_random_challenge(&mut self, team: i64) -> Result<()> {
        use rand::seq::IndexedRandom;
        let loose = self.loose_cards(team).await?;
        if let Some(&id) = loose.choose(self.rng) {
            let held = Held::load(self.tx, self.game, team, id).await?;
            self.close(&held, "discarded").await?;
            self.robbed.insert(team);
        }
        Ok(())
    }

    /// *Change of Plans*: the two teams trade their loose challenges.
    async fn swap_challenges(&mut self, other: i64) -> Result<()> {
        let mine = self.loose_cards(self.team).await?;
        let theirs = self.loose_cards(other).await?;
        for (from, to, ids) in [(self.team, other, mine), (other, self.team, theirs)] {
            for id in ids {
                let held = Held::load(self.tx, self.game, from, id).await?;
                self.move_card(&held, to).await?;
            }
        }
        self.robbed.extend([self.team, other]);
        Ok(())
    }

    /// Start the wait before a power-up's next press.
    pub(super) async fn charge_cooldown(&mut self, card: &CardDef, instance: i64, secs: u32) -> Result<()> {
        if secs == 0 {
            return Ok(());
        }
        let label = format!("{}: next press", card.title);
        let mut e = NewEffect::new(TimedEffectKind::Helpful, effect::CHARGE_COOLDOWN, &label, Clock::Runs(i64::from(secs)));
        e.target = Some(self.team);
        e.instance = Some(instance);
        self.start(e).await?;
        Ok(())
    }

    pub(super) async fn start(&mut self, effect: NewEffect<'_>) -> Result<i64> {
        self.changes.effects = true;
        effect.insert(self.tx, self.game, self.now, true).await
    }

    pub(super) async fn intel(
        &mut self,
        instance: Option<i64>,
        kind: &str,
        title: &str,
        summary: &str,
        payload: serde_json::Value,
    ) -> Result<i64> {
        self.changes.intel.insert(self.team);
        let id = sqlx::query_scalar(
            "INSERT INTO team_intel_reports(game_id, team_id, card_instance_id, kind, title, summary, payload_json, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?) RETURNING id",
        )
        .bind(self.game)
        .bind(self.team)
        .bind(instance)
        .bind(kind)
        .bind(title)
        .bind(summary)
        .bind(payload.to_string())
        .bind(self.now)
        .fetch_one(&mut **self.tx)
        .await?;
        self.changes.learned = Some(id);
        Ok(id)
    }

    /// Whether a *Lethargy* is in effect on the team.
    pub(super) async fn lethargic(&mut self) -> Result<bool> {
        lethargic(self.tx, self.game, self.team, self.now).await
    }

}

/// One play in progress.
struct Playing<'a> {
    card: &'a CardDef,
    held: &'a Held,
    /// The team that played it. A backfire has none.
    caster: Option<i64>,
    /// The other team it works against: the one it's played on, or the
    /// player's pick when it isn't played on just one. A backfire's is picked
    /// at random.
    rival: Option<i64>,
    req: &'a PlayRequest,
    field: &'a Field,
    fix: Option<Position>,
    session: &'a GameSession,
    body: String,
    /// Each team the card sits with, and its instance there.
    seats: Vec<(i64, i64)>,
    /// Each target's deadline, which its messages announce.
    notices: BTreeMap<i64, i64>,
    messages: Vec<String>,
}

impl<'a> Playing<'a> {
    /// A new effect from this card, worded as the card is.
    fn effect(&self, kind: TimedEffectKind, effect_type: &'static str, clock: Clock) -> NewEffect<'_> {
        let mut e = NewEffect::new(kind, effect_type, &self.card.title, clock);
        e.instructions = Some(&self.body);
        e.channel = self.card.channel.as_deref().filter(|_| kind == TimedEffectKind::Hostile);
        e.source = self.caster;
        e
    }

    /// The one place the card sits, for effects on a single team.
    fn seat(&self) -> Result<(i64, i64)> {
        match self.seats.as_slice() {
            [seat] => Ok(*seat),
            _ => Err(ServerFnError::new("This effect needs a single team")),
        }
    }

    fn only_target(&self) -> Result<i64> {
        self.rival
            .filter(|&team| team != self.held.team)
            .ok_or_else(|| ServerFnError::new("Choose a team to play it on"))
    }

    fn need_fix(&self) -> Result<Position> {
        self.fix
            .ok_or_else(|| ServerFnError::new(format!("Share your location to use this {}", self.card.kind.one())))
    }
}

fn single(targets: &[i64]) -> Option<i64> {
    match targets {
        &[team] => Some(team),
        _ => None,
    }
}

/// A number from the card, or the player's answer to the input it names,
/// within that input's limits.
fn number(card: &CardDef, spec: &NumberOrInput, inputs: &BTreeMap<String, String>) -> Result<f64> {
    let (value, min, max) = match spec {
        NumberOrInput::Number(n) => (*n, None, None),
        NumberOrInput::Input { input } => {
            let def = card
                .play_inputs
                .iter()
                .find(|i| i.key == *input)
                .ok_or_else(|| ServerFnError::new(format!("This card has no input \"{input}\"")))?;
            let value = inputs
                .get(input)
                .and_then(|raw| raw.trim().parse::<f64>().ok())
                .filter(|v| v.is_finite())
                .ok_or_else(|| ServerFnError::new(format!("Enter a number for {}", def.label)))?;
            (value, def.min, def.max)
        }
    };
    if let Some(min) = min.filter(|&min| value < min) {
        return Err(ServerFnError::new(format!("It must be at least {min}")));
    }
    if let Some(max) = max.filter(|&max| value > max) {
        return Err(ServerFnError::new(format!("It must be at most {max}")));
    }
    Ok(value)
}

fn bearing(card: &CardDef, spec: &NumberOrInput, inputs: &BTreeMap<String, String>) -> Result<f64> {
    let deg = number(card, spec, inputs)?;
    match (0.0..360.0).contains(&deg) {
        true => Ok(deg),
        false => Err(ServerFnError::new("Pick a direction from 0° to 359°")),
    }
}

fn distance(card: &CardDef, spec: &NumberOrInput, inputs: &BTreeMap<String, String>) -> Result<f64> {
    let metres = number(card, spec, inputs)?;
    match metres > 0.0 {
        true => Ok(metres),
        false => Err(ServerFnError::new("The distance must be more than 0 m")),
    }
}

#[cfg(test)]
mod tests {
    use super::age_text;

    #[test]
    fn ages_read_in_seconds_minutes_then_hours() {
        assert_eq!(age_text(-3), "1 s");
        assert_eq!(age_text(0), "1 s");
        assert_eq!(age_text(59), "59 s");
        assert_eq!(age_text(60), "1 min");
        assert_eq!(age_text(3599), "59 min");
        assert_eq!(age_text(3900), "1 h 5 min");
    }
}
