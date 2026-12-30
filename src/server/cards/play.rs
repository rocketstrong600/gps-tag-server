//! Playing a curse or power-up from the hand.
//!
//! A card with a lasting effect stays on the table while it works: on the
//! player's own table for a power-up that only helps them, otherwise in the
//! target team's hand as an incoming card (one for each when it's played on a
//! whole side). A card that answers at once is spent. Its effects become
//! `timed_effects` rows (see `effect.rs`), and anything a power-up learns is
//! kept as an intel report for the player's team.
//!
//! The effects that only move cards about run here ([`Does`]). The game's own
//! are `gps_tag`'s.
use std::collections::BTreeMap;

use super::*;
use card_studio::{
    card_table::{format_duration, PlayRequest},
    card_type::those,
    card_view::interpolate_vars,
    effect::{Does, EffectKind, NumberOrInput},
    schema::{ActionHook, CardEffectSpec, TargetKind},
};
use flow::gps::Position;

use super::{
    actions::Hook,
    standing,
    effect::{self, Clock, NewEffect},
    waits::Waits,
};
use crate::{
    models::{GameSession, TimedEffectKind},
    server::gps_tag::Field,
};

/// Whether one of the card's effects stays on the table while it works. The
/// rest answer at once.
fn lasts(card: &CardDef) -> Result<bool> {
    for effect in &card.effects {
        let lasts = match effect.kind.does {
            Some(Does::BlockCards(_) | Does::FillSlot) => true,
            Some(Does::SwapHands | Does::PassCard | Does::ByHand) => false,
            None => gps_tag::lasts(effect, card)?,
        };
        if lasts {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether the card asks its targets for proof against the clock.
fn asks_proof(card: &CardDef) -> bool {
    card.asks_target_for_proof() && card.passes_card().is_none()
}

/// Refuse while an effect stops `team` using cards of `kind` at `now`, by its
/// own clock rather than by whether the sweep has ended it yet.
pub(crate) async fn require_unblocked(
    conn: &mut sqlx::SqliteConnection,
    game: i64,
    team: i64,
    kind: CardKind,
    now: i64,
) -> Result<()> {
    for effect in EffectKind::blocking(kind) {
        let on_team: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM timed_effects WHERE game_id = ? AND target_team_id = ?
             AND status = 'active' AND effect_type = ?
             AND (started_at IS NULL OR started_at + remaining_secs > ?))",
        )
        .bind(game)
        .bind(team)
        .bind(&effect.id)
        .bind(now)
        .fetch_one(&mut *conn)
        .await?;
        if on_team {
            return Err(ServerFnError::new(format!("{}: your team can't use {} yet", effect.label, kind.many())));
        }
    }
    Ok(())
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
        require_unblocked(self.tx, self.game, self.team, kind, self.now).await?;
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
        let lasting = lasts(&card)? || asks_proof(&card);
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
    /// holder, if the play still lands. The player's own copy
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
        if lasts(&card)? {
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
        let lasting = lasts(&card)? || asks_proof(&card);
        if !lasting {
            self.leave_play(&held).await?;
        }
        let no_sectors = BTreeMap::new();
        self.work(&mut play, &[self.team], &no_sectors).await
    }

    /// Take a played card that stays on nobody's table out of its hand. One
    /// that put another card on the clock isn't back in the deck until that
    /// clock ends, when the `settle_source_card` trigger discards it.
    async fn leave_play(&mut self, held: &Held) -> Result<()> {
        if held.card.passes_card().is_none() {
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
        let own_card = match picks.own_card {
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
                OwnHandCard => own_card.map(|c| c.to_string()).unwrap_or_default(),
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
        let Some(does) = &spec.kind.does else {
            return gps_tag::start(self, play, spec).await;
        };
        let card = play.card;
        let kind = TimedEffectKind::of(card.kind);
        match does {
            Does::BlockCards(_) => {
                let secs = spec.whole("duration_secs").unwrap_or_default();
                for (team, instance) in play.seats.clone() {
                    let mut e = play.effect(kind, &spec.kind.id, Clock::Runs(secs));
                    e.target = Some(team);
                    e.instance = Some(instance);
                    self.start(e).await?;
                }
                play.messages.push(play.in_effect(secs));
            }
            Does::FillSlot => {
                let blocker: effect::Blocker = spec.read()?;
                for (team, instance) in play.seats.clone() {
                    self.replace_random_card(team).await?;
                    let mut e = play.effect(kind, effect::BLOCKER, Clock::Open);
                    e.target = Some(team);
                    e.instance = Some(instance);
                    e.params = serde_json::to_value(blocker)?;
                    self.start(e).await?;
                }
                play.messages.push(format!("{} is blocking a slot in their hand.", card.title));
            }
            Does::SwapHands => {
                let other = play.only_target()?;
                self.swap_hands(other).await?;
                let swapped = those(|t| t.can_pass);
                let summary = format!("You swapped {swapped} with another team.");
                self.intel(Some(play.held.id), "swap_hands", &card.title, &summary, serde_json::json!({})).await?;
                play.messages.push(format!("{} swapped.", sentence_start(&swapped)));
            }
            Does::PassCard => self.pass_card(play, spec.text("input").unwrap_or_default()).await?,
            // The Gamemaster runs a bespoke effect by hand.
            Does::ByHand => {
                let ByHand { handler, params } = spec.read()?;
                self.changes.deferred.push(CardActionSpec::Custom { handler, params });
            }
        }
        Ok(())
    }

    /// The chosen card goes to the target with a deadline.
    async fn pass_card(&mut self, play: &mut Playing<'_>, input: &str) -> Result<()> {
        let name = one_of(|t| t.can_pass);
        let chosen: i64 = play
            .req
            .inputs
            .get(input)
            .and_then(|v| v.trim().parse().ok())
            .ok_or_else(|| ServerFnError::new(format!("Choose a {name} from your hand to pass on")))?;
        if play.caster.is_none() {
            return self.clock_own_card(play, chosen).await;
        }
        let target = play.only_target()?;
        match open_lock(self.tx, self.game, self.team).await? {
            Some(Lock::Pending) => return Err(ServerFnError::new(format!("Pick your mandatory {name} first"))),
            Some(Lock::Picked(id)) if id == chosen => {
                return Err(ServerFnError::new(format!("You can't pass on your mandatory {name}")))
            }
            _ => {}
        }
        let own = self.held(chosen).await?;
        own.require_to_do()?;
        if self.sealed(chosen).await? {
            return Err(ServerFnError::new(format!("That {name} is already on the clock")));
        }
        let passed = self.move_card(&own, target).await?;
        let secs = i64::from(play.card.deadline_secs().unwrap_or(600));
        let instructions = format!("Complete \"{}\" before the time runs out.", own.card.title);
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
        play.messages.push(format!("Passed {} to {team}. Their clock starts once they've seen it.", own.card.title));
        Ok(())
    }

    /// The same card backfired: with no caster to pass a card on, one of the
    /// buyer's own loose ones goes on the clock where it is.
    async fn clock_own_card(&mut self, play: &mut Playing<'_>, chosen: i64) -> Result<()> {
        let own = self.held(chosen).await?;
        own.require_to_do()?;
        let secs = i64::from(play.card.deadline_secs().unwrap_or(600));
        let instructions = format!("Complete \"{}\" before the time runs out.", own.card.title);
        let mut e = play.effect(TimedEffectKind::Hostile, effect::ASSIGNED, Clock::OnNotice(secs));
        e.target = Some(self.team);
        e.instance = Some(chosen);
        e.played = Some(play.held.id);
        e.instructions = Some(&instructions);
        let id = self.start(e).await?;
        play.notices.insert(self.team, id);
        play.messages.push(format!(
            "\"{}\" is on the clock. It starts once you've seen it.",
            own.card.title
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

    /// A blocker takes the place of one of the team's loose cards.
    async fn replace_random_card(&mut self, team: i64) -> Result<()> {
        use rand::seq::IndexedRandom;
        let loose = self.loose_cards(team).await?;
        if let Some(&id) = loose.choose(self.rng) {
            let held = Held::load(self.tx, self.game, team, id).await?;
            self.close(&held, "discarded").await?;
            self.robbed.insert(team);
        }
        Ok(())
    }

    /// The two teams trade their loose cards.
    async fn swap_hands(&mut self, other: i64) -> Result<()> {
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

    /// Start the wait before a card's next press.
    pub(crate) async fn charge_cooldown(&mut self, card: &CardDef, instance: i64, secs: u32) -> Result<()> {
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

    pub(crate) async fn start(&mut self, effect: NewEffect<'_>) -> Result<i64> {
        self.changes.effects = true;
        effect.insert(self.tx, self.game, self.now, true).await
    }

    /// Keep what the team learned, for its log.
    pub(crate) async fn intel(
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
}

/// What a [`Does::ByHand`] effect says to do.
#[derive(serde::Deserialize)]
struct ByHand {
    handler: String,
    params: BTreeMap<String, serde_json::Value>,
}

/// One play in progress.
pub(crate) struct Playing<'a> {
    pub card: &'a CardDef,
    pub held: &'a Held,
    /// The team that played it. A backfire has none.
    caster: Option<i64>,
    /// The other team it works against: the one it's played on, or the
    /// player's pick when it isn't played on just one. A backfire's is picked
    /// at random.
    rival: Option<i64>,
    req: &'a PlayRequest,
    /// What the game looked up before the play.
    pub field: &'a Field,
    /// Where the player is, if they shared it.
    pub fix: Option<Position>,
    pub session: &'a GameSession,
    body: String,
    /// Each team the card sits with, and its instance there.
    pub seats: Vec<(i64, i64)>,
    /// Each target's deadline, which its messages announce.
    notices: BTreeMap<i64, i64>,
    /// What the play did, in words for the player.
    pub messages: Vec<String>,
}

impl<'a> Playing<'a> {
    /// A new effect from this card, worded as the card is.
    pub fn effect<'s>(&'s self, kind: TimedEffectKind, effect_type: &'s str, clock: Clock) -> NewEffect<'s> {
        let mut e = NewEffect::new(kind, effect_type, &self.card.title, clock);
        e.instructions = Some(&self.body);
        e.channel = self.card.channel.as_deref().filter(|_| kind == TimedEffectKind::Hostile);
        e.source = self.caster;
        e
    }

    /// The one place the card sits, for effects on a single team.
    pub fn seat(&self) -> Result<(i64, i64)> {
        match self.seats.as_slice() {
            [seat] => Ok(*seat),
            _ => Err(ServerFnError::new("This effect needs a single team")),
        }
    }

    /// Tells the player how long the card works for.
    pub fn in_effect(&self, secs: impl Into<i64>) -> String {
        format!("{} is in effect for {}.", self.card.title, format_duration(secs.into()))
    }

    fn only_target(&self) -> Result<i64> {
        self.rival
            .filter(|&team| team != self.held.team)
            .ok_or_else(|| ServerFnError::new("Choose a team to play it on"))
    }

    pub fn need_fix(&self) -> Result<Position> {
        self.fix
            .ok_or_else(|| ServerFnError::new(format!("Share your location to use this {}", self.card.kind.one())))
    }

    /// A number from the card, or the player's answer to the input it names,
    /// within that input's limits.
    fn number(&self, spec: &NumberOrInput) -> Result<f64> {
        let input = match spec {
            NumberOrInput::Number(n) => return Ok(*n),
            NumberOrInput::Input { input } => input,
        };
        let def = self
            .card
            .play_inputs
            .iter()
            .find(|i| i.key == *input)
            .ok_or_else(|| ServerFnError::new(format!("This card has no input \"{input}\"")))?;
        let value = self
            .req
            .inputs
            .get(input)
            .and_then(|raw| raw.trim().parse::<f64>().ok())
            .filter(|v| v.is_finite())
            .ok_or_else(|| ServerFnError::new(format!("Enter a number for {}", def.label)))?;
        if let Some(min) = def.min.filter(|&min| value < min) {
            return Err(ServerFnError::new(format!("It must be at least {min}")));
        }
        if let Some(max) = def.max.filter(|&max| value > max) {
            return Err(ServerFnError::new(format!("It must be at most {max}")));
        }
        Ok(value)
    }

    /// The bearing a `direction` field comes to.
    pub fn direction(&self, spec: &NumberOrInput) -> Result<f64> {
        let deg = self.number(spec)?;
        match (0.0..360.0).contains(&deg) {
            true => Ok(deg),
            false => Err(ServerFnError::new("Pick a direction from 0° to 359°")),
        }
    }

    /// The metres a `distance` field comes to.
    pub fn distance(&self, spec: &NumberOrInput) -> Result<f64> {
        let metres = self.number(spec)?;
        match metres > 0.0 {
            true => Ok(metres),
            false => Err(ServerFnError::new("The distance must be more than 0 m")),
        }
    }
}

fn single(targets: &[i64]) -> Option<i64> {
    match targets {
        &[team] => Some(team),
        _ => None,
    }
}
