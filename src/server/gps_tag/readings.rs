//! The location power-ups: what each tells the team about where The Box is,
//! by its signature.
use card_studio::{card_table::Heat, schema::{CardDef, CardUsageSpec}};
use proof::{decision::CheckOutcome, gps::judge};
use flow::gps::{self, Position};
use leptos::prelude::ServerFnError;
use map::{
    model::{GooglePlace, Sector},
    server::{
        magnetic,
        places::{self, NoPlace},
        sectors,
    },
};
use rand::Rng;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::SqliteConnection;

use super::{
    signature::{signature, BoxFix},
    Field, Result,
};
use crate::{
    models::{range_label, BearingReading, Finding, GameSession, GameStatus, TimedEffectKind},
    server::{
        cards::{
            effect::{self, Clock, CHARGE_COOLDOWN},
            live, require_unblocked, Ending, Found, Live, Playing, Turn,
        },
    },
};

/// *Dowsing* while it's running.
pub(crate) const BEARING: &str = "bearing";
/// *Thermometer* while it has readings left.
pub(super) const HOTTER_COLDER: &str = "hotter_colder";

/// The latest reading from an active *Dowsing* card, so the map can draw its ray.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct BearingState {
    pub at: Position,
    pub bearing_deg: f64,
    pub read_at: i64,
}

/// A power-up used a press at a time (*Thermometer*).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Charges {
    pub used: u16,
    pub total: u16,
    pub cooldown_secs: u32,
    /// The scale this card rolled at its first press. It stays on the server.
    #[serde(default)]
    pub scale: HeatScale,
    /// The distance to the signature at the last press, and how sure it was.
    pub last_m: f64,
    pub last_accuracy_m: f64,
    /// Every reading so far, and the last one in words, for the card to show.
    #[serde(default)]
    pub heats: Vec<Heat>,
    #[serde(default)]
    pub said: String,
}

impl Charges {
    /// Before the first press. `scale` is this card's own from here on.
    pub fn new(usage: &CardUsageSpec, scale: HeatScale) -> Self {
        Self {
            used: 0,
            total: usage.charges,
            cooldown_secs: usage.cooldown_secs,
            scale,
            last_m: 0.0,
            last_accuracy_m: 0.0,
            heats: Vec::new(),
            said: String::new(),
        }
    }

    /// Take the next reading, from `fix`, and give it in words.
    pub fn read(&mut self, fix: Position, signature: Position) -> String {
        let distance_m = gps::distance_m(fix, signature);
        let accuracy_m = fix.accuracy_m + signature.accuracy_m;
        // Never hotter than the two fixes can be sure of together.
        let heat = self.scale.heat(distance_m.max(fix.accuracy_m.hypot(signature.accuracy_m)));
        let change = match self.heats.last() {
            _ if self.used == 0 => None,
            Some(&last) if heat > last => Some(HeatChange::Warmer),
            Some(&last) if heat < last => Some(HeatChange::Colder),
            _ => Some(HeatChange::between(self.last_m, distance_m, accuracy_m.max(self.last_accuracy_m))),
        };
        self.used += 1;
        self.last_m = distance_m;
        self.last_accuracy_m = accuracy_m;
        self.heats.push(heat);
        let than_last = change.map(|c| format!(", {}", c.than_last())).unwrap_or_default();
        format!("{}: reading {} of {}{than_last}.", heat.label(), self.used, self.total)
    }

    /// The readings so far, plus where this press was taken (`at`), for the report.
    pub fn payload(&self, at: Position, box_fixed_at: i64) -> serde_json::Value {
        serde_json::json!({
            "at": at,
            "heats": self.heats,
            "total": self.total,
            "box_fixed_at": box_fixed_at,
        })
    }
}

/// The distances a *Thermometer*'s levels are spread between. Each level in
/// between ends the same fraction closer than the one before, so the words
/// change more often as you close in.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct HeatScale {
    /// On fire at this distance or nearer.
    pub hottest_m: f64,
    /// Really cold beyond this one.
    pub coldest_m: f64,
    /// How much further or nearer both can be on any one card, in percent, so
    /// a level doesn't give away an exact distance. See [`HeatScale::rolled`].
    pub vary_pct: u8,
}

impl Default for HeatScale {
    fn default() -> Self {
        Self { hottest_m: 40.0, coldest_m: 2000.0, vary_pct: 50 }
    }
}

impl HeatScale {
    /// The scale for one card, to keep for all its readings. Both ends move
    /// by the same share, up to `vary_pct`, so the levels stay in step.
    fn rolled(self, rng: &mut impl Rng) -> Self {
        let most = 1.0 + f64::from(self.vary_pct) / 100.0;
        let stretch = most.powf(rng.random_range(-1.0..=1.0));
        Self {
            hottest_m: self.hottest_m * stretch,
            coldest_m: self.coldest_m * stretch,
            vary_pct: 0,
        }
    }

    fn heat(self, distance_m: f64) -> Heat {
        let edges = Heat::ALL.len() - 1;
        let ratio = self.coldest_m / self.hottest_m;
        // The furthest each level reaches, hottest first.
        let reaches = |i: usize| self.hottest_m * ratio.powf(i as f64 / (edges - 1) as f64);
        let level = (0..edges).find(|&i| distance_m <= reaches(i)).unwrap_or(edges);
        Heat::ALL[edges - level]
    }
}

/// A *Thermometer* reading against the one before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HeatChange {
    /// Closer to the signature than last time.
    Warmer,
    Colder,
    /// Too small a change for the fixes to tell apart.
    Same,
}

impl HeatChange {
    /// Compare two distances to the signature. A change smaller than the
    /// fixes' accuracy (and never less than 5 m) is too small to call.
    fn between(previous_m: f64, current_m: f64, accuracy_m: f64) -> Self {
        let change = current_m - previous_m;
        let doubt = accuracy_m.max(5.0);
        if change < -doubt {
            Self::Warmer
        } else if change > doubt {
            Self::Colder
        } else {
            Self::Same
        }
    }

    fn than_last(self) -> &'static str {
        match self {
            Self::Warmer => "warmer than the last one",
            Self::Colder => "colder than the last one",
            Self::Same => "about the same as the last one",
        }
    }
}

/// *Take-Out*'s answer, looked up from an outside service.
#[derive(Clone, Debug)]
pub struct Place {
    pub found: places::Found,
    /// The signature it was looked up for.
    pub near: Position,
}

/// Why *Take-Out* found no `kind`, for the player. The card stays in their hand.
pub(super) fn no_place(why: NoPlace, kind: &str) -> String {
    match why {
        NoPlace::NoOrigin => "The Box hasn't said where it is yet.".to_string(),
        NoPlace::Busy => {
            "The map service is too busy to answer. Your card is still in your hand, so try again in a few minutes.".to_string()
        }
        NoPlace::NoneNear => {
            format!("There's no {} within {} km of The Box.", kind.replace('_', " "), places::REACH_M / 1000.0)
        }
    }
}

/// The kinds of place the active game's cards may ask for.
pub(super) async fn places_to_save(conn: &mut SqliteConnection) -> Result<Vec<String>> {
    Ok(sqlx::query_scalar(
        "SELECT DISTINCT json_extract(e.value, '$.place_type')
         FROM game_sessions g JOIN game_cards c ON c.game_id = g.id, json_each(c.definition_json, '$.effects') e
         WHERE g.is_active = 1 AND g.status <> 'completed' AND json_extract(e.value, '$.type') = 'nearest_place'",
    )
    .fetch_all(conn)
    .await?)
}

/// How far the signature may move while *Take-Out* looks up a place, as a
/// *Decoy* walks: a *Projection* that started meanwhile moves it further.
const PLACE_DRIFT_M: f64 = 30.0;

/// The bearing from `fix` to the signature, as a player reads it.
fn bearing_text(fix: Position, signature: Position) -> (f64, String) {
    let bearing = gps::bearing_deg(fix, signature);
    // Rounded before it's wrapped, so 359.7° reads as 0°, not 360°.
    let text = format!("{}° {}", bearing.round() as i64 % 360, gps::compass_point(bearing));
    (bearing, text)
}

/// *Dowsing*: the bearing to the signature, for as long as the card runs.
pub(super) async fn bearing(turn: &mut Turn<'_, '_>, play: &mut Playing<'_>, duration_secs: u32) -> Result<()> {
    let card = play.card;
    let (_, instance) = play.seat()?;
    let reading = match play.fix {
        Some(fix) => {
            let signature = signature(turn.tx, turn.game, Field::of(play.found).box_fix, turn.now).await?;
            let (deg, text) = bearing_text(fix, signature.position);
            Some((fix, signature, deg, text))
        }
        None => None,
    };
    let mut e = play.effect(TimedEffectKind::of(card.kind), BEARING, Clock::Runs(i64::from(duration_secs)));
    e.target = Some(turn.team);
    e.instance = Some(instance);
    if let Some((fix, _, deg, _)) = reading {
        e.params = serde_json::to_value(BearingState { at: fix, bearing_deg: deg, read_at: turn.now })?;
    }
    turn.start(e).await?;
    match reading {
        Some((fix, signature, deg, text)) => {
            let summary = signature.aged(&format!("The Box is {text} from you."), turn.now);
            let payload = serde_json::json!({
                "at": fix,
                "bearing_deg": deg,
                "box_fixed_at": signature.fixed_at,
            });
            turn.intel(Some(instance), "bearing", &card.title, &summary, payload).await?;
            play.messages.push(summary);
        }
        None => play.messages.push(format!("{} is live. Open it to read the bearing.", card.title)),
    }
    Ok(())
}

/// *Farsighted* and *Nearsighted*: whether the signature is within a radius.
pub(super) async fn within_radius(turn: &mut Turn<'_, '_>, play: &mut Playing<'_>, radius_m: f64) -> Result<()> {
    let fix = play.need_fix()?;
    let signature = signature(turn.tx, turn.game, Field::of(play.found).box_fix, turn.now).await?;
    let outcome = judge(fix, signature.position, radius_m).outcome;
    let away = match outcome {
        CheckOutcome::Pass => format!("within {radius_m:.0} m of you"),
        CheckOutcome::Fail => format!("more than {radius_m:.0} m from you"),
        CheckOutcome::Unsure => format!("about {radius_m:.0} m from you"),
    };
    let summary = signature.aged(&format!("{}: The Box is {away}.", range_label(outcome)), turn.now);
    let payload = serde_json::json!({
        "at": fix,
        "radius_m": radius_m,
        "outcome": outcome,
        "box_fixed_at": signature.fixed_at,
    });
    turn.intel(Some(play.held.id), "within_radius", &play.card.title, &summary, payload).await?;
    play.messages.push(summary);
    Ok(())
}

/// Whether a *Thermometer* has readings to come after the one it's played with.
pub(super) fn reads_again(card: &CardDef) -> bool {
    card.usage.as_ref().is_some_and(|u| u.charges > 1)
}

/// *Thermometer*'s first reading.
pub(super) async fn hotter_colder(turn: &mut Turn<'_, '_>, play: &mut Playing<'_>, scale: HeatScale) -> Result<()> {
    let card = play.card;
    let fix = play.need_fix()?;
    let signature = signature(turn.tx, turn.game, Field::of(play.found).box_fix, turn.now).await?;
    let usage = card.usage.clone().unwrap_or(CardUsageSpec {
        charges: 1,
        cooldown_secs: 0,
        expires_after_secs: None,
    });
    let mut charges = Charges::new(&usage, scale.rolled(turn.rng));
    let summary = signature.aged(&charges.read(fix, signature.position), turn.now);
    charges.said = summary.clone();
    let instance = match reads_again(card) {
        true => {
            let (_, instance) = play.seat()?;
            let clock = usage.expires_after_secs.map_or(Clock::Open, |s| Clock::Runs(i64::from(s)));
            let mut e = play.effect(TimedEffectKind::of(card.kind), HOTTER_COLDER, clock);
            e.target = Some(turn.team);
            e.instance = Some(instance);
            e.params = serde_json::to_value(&charges)?;
            turn.start(e).await?;
            turn.charge_cooldown(card, instance, usage.cooldown_secs).await?;
            instance
        }
        false => play.held.id,
    };
    let payload = charges.payload(fix, signature.fixed_at);
    turn.intel(Some(instance), "temperature", &card.title, &summary, payload).await?;
    play.messages.push(summary);
    Ok(())
}

/// The kind of place the card asks for, which has to be looked up before it's
/// played (`Field::place`).
pub(super) fn place_type(card: &CardDef) -> Option<&str> {
    card.effects.iter().find(|e| e.kind.id == "nearest_place")?.text("place_type")
}

/// *Take-Out*: the nearest place of a type to the signature.
pub(super) async fn nearest_place(turn: &mut Turn<'_, '_>, play: &mut Playing<'_>, place_type: &str) -> Result<()> {
    let place = Field::of(play.found)
        .place
        .ok_or_else(|| ServerFnError::new("Couldn't find a place near The Box. Try again shortly."))?;
    // The place must be near the signature now, not as it was.
    let signature = signature(turn.tx, turn.game, Field::of(play.found).box_fix, turn.now).await?;
    if gps::distance_m(signature.position, place.near) > PLACE_DRIFT_M {
        return Err(ServerFnError::new("The Box's signature moved while finding a place. Try again."));
    }
    let nearest = format!("The nearest {} to The Box", place_type.replace('_', " "));
    let mut payload = serde_json::json!({ "place_type": place_type, "box_fixed_at": signature.fixed_at });
    let (kind, summary) = match &place.found {
        places::Found::Osm(name) => {
            payload["name"] = name.as_str().into();
            ("nearest_place", format!("{nearest} is {name}."))
        }
        // Google's name for it can't be kept, here or in the words.
        places::Found::Google { id, .. } => {
            payload["google_id"] = id.as_str().into();
            ("google_place", format!("{nearest}."))
        }
    };
    let summary = signature.aged(&summary, turn.now);
    turn.intel(Some(play.held.id), kind, &play.card.title, &summary, payload).await?;
    play.messages.push(summary);
    Ok(())
}

/// *Echo*: the sector of the game's map that holds the signature.
pub(super) async fn sector(turn: &mut Turn<'_, '_>, play: &mut Playing<'_>) -> Result<()> {
    let card = play.card;
    let drawn = sectors::list(turn.tx, turn.game).await?;
    if drawn.len() < 2 {
        return Err(ServerFnError::new(format!(
            "{} needs the Gamemaster to draw at least two sectors first",
            card.title
        )));
    }
    let signature = signature(turn.tx, turn.game, Field::of(play.found).box_fix, turn.now).await?;
    // Where sectors overlap, the one on top holds the signature.
    let top = sectors::on_top(&drawn, signature.position);
    let summary = signature.aged(&sector_answer(top), turn.now);
    // Every sector as it was drawn, so the report's map still shows
    // what Echo looked at if the Gamemaster redraws them.
    let payload = serde_json::json!({
        "sectors": top.into_iter().collect::<Vec<_>>(),
        "drawn": drawn,
        "box_fixed_at": signature.fixed_at,
    });
    turn.intel(Some(play.held.id), "sector", &card.title, &summary, payload).await?;
    play.messages.push(summary);
    Ok(())
}

/// *Echo*'s answer, in words for the Hunters.
fn sector_answer(on_top: Option<&Sector>) -> String {
    match on_top {
        Some(sector) => format!("The Box is in {}.", sector.name),
        None => "The Box is outside every sector.".to_string(),
    }
}

/// What a report of `kind` shows, to draw it. The report doesn't keep Google's
/// name for a place, so one just played gets it from what was looked up.
pub(super) fn finding(kind: &str, mut payload: Value, found: Option<&Found>) -> Value {
    if let Some(payload) = payload.as_object_mut() {
        payload.insert("kind".into(), kind.into());
    }
    let mut finding = serde_json::from_value(payload).unwrap_or(Finding::Words);
    if let (Finding::GooglePlace { place }, Some(found)) = (&mut finding, found) {
        *place = Field::of(found).place.and_then(|place| google_place(place.found));
    }
    serde_json::to_value(finding).unwrap_or_default()
}

fn google_place(found: places::Found) -> Option<GooglePlace> {
    match found {
        places::Found::Google { place, .. } => Some(place),
        places::Found::Osm(_) => None,
    }
}

/// Google's ID for the place one of the team's reports found, if it has one.
pub async fn google_place_id(conn: &mut SqliteConnection, game: i64, team: i64, report: i64) -> Result<Option<String>> {
    Ok(sqlx::query_scalar(
        "SELECT json_extract(payload_json, '$.google_id') FROM team_intel_reports
         WHERE game_id = ? AND team_id = ? AND id = ? AND kind = 'google_place'",
    )
    .bind(game)
    .bind(team)
    .bind(report)
    .fetch_optional(conn)
    .await?
    .flatten())
}

/// Another *Thermometer* reading.
pub(super) async fn press(
    turn: &mut Turn<'_, '_>,
    instance: i64,
    fix: Position,
    box_fix: Option<BoxFix>,
) -> Result<()> {
    if !fix.is_valid() {
        return Err(ServerFnError::new("Share your location to take a reading"));
    }
    let Live { id, label, state, kind } = live(turn.tx, turn.game, turn.team, instance, HOTTER_COLDER, turn.now)
        .await?
        .ok_or_else(|| ServerFnError::new("This card has no readings left"))?;
    require_unblocked(turn.tx, turn.game, turn.team, kind, turn.now).await?;
    if live(turn.tx, turn.game, turn.team, instance, CHARGE_COOLDOWN, turn.now).await?.is_some() {
        return Err(ServerFnError::new("Wait for the next reading"));
    }
    let mut charges: Charges = effect::params(&state)?;
    let signature = signature(turn.tx, turn.game, box_fix, turn.now).await?;
    let summary = signature.aged(&charges.read(fix, signature.position), turn.now);
    charges.said = summary.clone();
    let payload = charges.payload(fix, signature.fixed_at);
    sqlx::query("UPDATE timed_effects SET params_json = ? WHERE id = ?")
        .bind(serde_json::to_string(&charges)?)
        .bind(id)
        .execute(&mut **turn.tx)
        .await?;
    turn.intel(Some(instance), "temperature", &label, &summary, payload).await?;
    if charges.used >= charges.total {
        turn.end(&[id], Ending::Spent).await?;
    } else {
        let card = turn.held(instance).await?.card;
        turn.charge_cooldown(&card, instance, charges.cooldown_secs).await?;
    }
    turn.changes.played = Some(summary);
    turn.changes.changed = true;
    turn.changes.effects = true;
    Ok(())
}

/// *Dowsing*: which way the signature is from `fix`, while the team has a
/// *Dowsing* running on `instance`. Reads only; nothing is recorded, so the
/// card's compass can keep asking.
pub async fn dowse(
    conn: &mut SqliteConnection,
    game: &GameSession,
    team: i64,
    instance: i64,
    fix: Position,
    box_fix: Option<BoxFix>,
    now: i64,
) -> Result<BearingReading> {
    if game.status != GameStatus::Running {
        return Err(ServerFnError::new("The game is paused"));
    }
    if !fix.is_valid() {
        return Err(ServerFnError::new("Share your location to read the bearing"));
    }
    let running = live(conn, game.id, team, instance, BEARING, now)
        .await?
        .ok_or_else(|| ServerFnError::new("Dowsing has run out"))?;
    require_unblocked(conn, game.id, team, running.kind, now).await?;
    let signature = signature(conn, game.id, box_fix, now).await?;
    let (bearing_deg, text) = bearing_text(fix, signature.position);
    let state = BearingState {
        at: fix,
        bearing_deg,
        read_at: now,
    };
    sqlx::query("UPDATE timed_effects SET params_json = ? WHERE id = ?")
        .bind(serde_json::to_string(&state)?)
        .bind(running.id)
        .execute(conn)
        .await?;
    Ok(BearingReading {
        bearing_deg,
        declination_deg: magnetic::declination_deg(fix, now),
        text: signature.aged(&format!("The Box is {text} from you."), now),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::{rngs::StdRng, SeedableRng};

    const THE_BOX: Position = Position { lat: -16.92, lon: 145.7781, accuracy_m: 5.0 };

    fn south(distance_m: f64, accuracy_m: f64) -> Position {
        Position { accuracy_m, ..gps::destination(THE_BOX, 180.0, distance_m) }
    }

    #[test]
    fn a_bearing_just_short_of_north_reads_as_zero() {
        let fix = Position { lat: THE_BOX.lat + 1.0, lon: THE_BOX.lon - 0.002, ..THE_BOX };
        let (_, text) = bearing_text(THE_BOX, fix);
        assert_eq!(text, "0° N");
    }

    #[test]
    fn a_reading_says_how_hot_and_which_way_it_went() {
        let usage = CardUsageSpec { charges: 6, cooldown_secs: 0, expires_after_secs: None };
        let mut charges = Charges::new(&usage, HeatScale::default());
        let mut read = |distance_m, accuracy_m| charges.read(south(distance_m, accuracy_m), THE_BOX);
        assert_eq!(read(500.0, 5.0), "Warm: reading 1 of 6.");
        assert_eq!(read(400.0, 5.0), "Warm: reading 2 of 6, warmer than the last one.");
        assert_eq!(read(396.0, 5.0), "Warm: reading 3 of 6, about the same as the last one.");
        assert_eq!(read(20.0, 30.0), "You're on fire: reading 4 of 6, warmer than the last one.");
        // Standing on it with a fix this poor can't say it's that close.
        assert_eq!(read(0.0, 100.0), "Really hot: reading 5 of 6, colder than the last one.");
        assert_eq!(read(3000.0, 5.0), "Really cold: reading 6 of 6, colder than the last one.");
        use Heat::*;
        assert_eq!(charges.heats, [Warm, Warm, Warm, OnFire, ReallyHot, ReallyCold]);
    }

    #[test]
    fn a_thermometer_from_before_the_scale_carries_on() {
        let mut charges: Charges = effect::params(
            r#"{"used":1,"total":4,"cooldown_secs":0,"last_m":300.0,"last_accuracy_m":10.0,"trail":["start"],"said":"Starting reading taken."}"#,
        )
        .unwrap();
        assert_eq!(charges.read(south(200.0, 5.0), THE_BOX), "Hot: reading 2 of 4, warmer than the last one.");
        assert_eq!(charges.heats, [Heat::Hot]);
    }

    #[test]
    fn a_payload_becomes_something_to_draw_or_just_words() {
        use serde_json::json;
        let finding = |kind: &str, payload| serde_json::from_value::<Finding>(super::finding(kind, payload, None)).unwrap();
        assert_eq!(finding("bearing", json!({"bearing_deg": 90.5, "box_fixed_at": 4})), Finding::Bearing { bearing_deg: 90.5 });
        assert_eq!(
            finding("within_radius", json!({"radius_m": 50.0, "outcome": "fail"})),
            Finding::WithinRadius { radius_m: 50.0, outcome: Some(CheckOutcome::Fail) }
        );
        // An answer from before outcomes were kept still draws its ring.
        assert_eq!(
            finding("within_radius", json!({"radius_m": 50.0})),
            Finding::WithinRadius { radius_m: 50.0, outcome: None }
        );
        assert_eq!(
            finding("temperature", json!({"heats": ["warm", "really_cold"], "total": 4})),
            Finding::Temperature { heats: vec![Heat::Warm, Heat::ReallyCold], total: 4 }
        );
        // Readings from before they had levels are only words now.
        for (kind, payload) in [("temperature", json!({"trail": ["start", "hotter"], "total": 4})), ("swap_hands", json!({})), ("nearest_place", json!([]))] {
            assert_eq!(finding(kind, payload), Finding::Words, "{kind}");
        }
    }

    #[test]
    fn small_changes_read_the_same() {
        use HeatChange::*;
        assert_eq!(HeatChange::between(400.0, 300.0, 10.0), Warmer);
        assert_eq!(HeatChange::between(300.0, 400.0, 10.0), Colder);
        assert_eq!(HeatChange::between(300.0, 292.0, 10.0), Same);
        // Never finer than 5 m, however precise the fixes claim to be.
        assert_eq!(HeatChange::between(300.0, 296.0, 0.0), Same);
        assert_eq!(HeatChange::between(300.0, 294.0, 0.0), Warmer);
    }

    #[test]
    fn it_gets_hotter_all_the_way_in() {
        let scale = HeatScale::default();
        let levels = [5000.0, 1500.0, 800.0, 400.0, 200.0, 100.0, 60.0, 10.0].map(|m| scale.heat(m));
        assert_eq!(levels, Heat::ALL);
        assert!(Heat::ALL.is_sorted());
        // The ends are the card's own distances.
        assert_eq!((scale.heat(40.0), scale.heat(41.0)), (Heat::OnFire, Heat::Burning));
        assert_eq!((scale.heat(1999.0), scale.heat(2001.0)), (Heat::Cold, Heat::ReallyCold));
        let small = HeatScale { hottest_m: 10.0, coldest_m: 200.0, vary_pct: 0 };
        assert_eq!((small.heat(9.0), small.heat(40.0), small.heat(300.0)), (Heat::OnFire, Heat::Hot, Heat::ReallyCold));
    }

    #[test]
    fn each_card_rolls_a_scale_of_its_own() {
        let mut rng = StdRng::seed_from_u64(7);
        let card = HeatScale::default();
        let rolled: Vec<HeatScale> = (0..500).map(|_| card.rolled(&mut rng)).collect();
        for scale in &rolled {
            assert!((40.0 / 1.5..=40.0 * 1.5).contains(&scale.hottest_m), "{scale:?}");
            assert!((scale.coldest_m / scale.hottest_m - 50.0).abs() < 1e-6);
        }
        // It goes both ways, and the same spot reads differently between cards.
        assert!(rolled.iter().any(|s| s.hottest_m < 30.0) && rolled.iter().any(|s| s.hottest_m > 55.0));
        let at_200: std::collections::HashSet<_> = rolled.iter().map(|s| s.heat(200.0).label()).collect();
        assert!(at_200.len() > 1, "{at_200:?}");
        let fixed = HeatScale { vary_pct: 0, ..card };
        assert_eq!(fixed.rolled(&mut rng), fixed);
    }

    #[test]
    fn a_player_hears_why_take_out_found_nothing() {
        let busy = no_place(NoPlace::Busy, "restaurant");
        assert!(busy.contains("too busy") && busy.contains("still in your hand"), "{busy}");
        assert_eq!(no_place(NoPlace::NoneNear, "fast_food"), "There's no fast food within 1.5 km of The Box.");
    }

    #[tokio::test]
    async fn places_are_saved_once_a_game_is_on_with_a_card_that_asks() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new().max_connections(1).connect("sqlite::memory:").await.unwrap();
        crate::server::tables::migrate(&mut *pool.acquire().await.unwrap()).await.unwrap();
        let mut conn = pool.acquire().await.unwrap();
        assert!(places_to_save(&mut conn).await.unwrap().is_empty());
        for sql in [
            "INSERT INTO game_sessions(id, game_name, is_active, status, spectator_code, claim_code)
             VALUES (1, 'Test', 1, 'running', 's', 'c')",
            r#"INSERT INTO game_cards(game_id, pack_id, card_key, kind, category, template_key, definition_json)
               VALUES (1, 'p', 'take-out', 'powerup', 'Hunter', 'powerup',
                       '{"effects": [{"type": "nearest_place", "place_type": "restaurant"}]}')"#,
        ] {
            sqlx::raw_sql(sql).execute(&mut *conn).await.unwrap();
        }
        assert_eq!(places_to_save(&mut conn).await.unwrap(), ["restaurant"]);
    }

    fn sector(id: i64, name: &str, west: f64) -> Sector {
        let d = 0.001;
        Sector {
            id,
            name: name.to_string(),
            outline: vec![[west, 0.0], [west + 2.0 * d, 0.0], [west + 2.0 * d, d], [west, d]],
            revision: 1,
            layer: 0,
        }
    }

    #[test]
    fn where_sectors_overlap_echo_names_the_one_on_top() {
        let mut sectors = vec![sector(1, "Esplanade", 0.0), sector(2, "Lagoon", 0.001), sector(3, "Pier", 0.0015)];
        let at = |lon: f64| Position { lat: 0.0005, lon, accuracy_m: 5.0 };
        let named = |sectors: &[Sector], lon| sector_answer(sectors::on_top(sectors, at(lon)));
        assert_eq!(named(&sectors, 0.0005), "The Box is in Esplanade.");
        // Level, the newer sector is on top.
        assert_eq!(named(&sectors, 0.0012), "The Box is in Lagoon.");
        assert_eq!(named(&sectors, 0.0018), "The Box is in Pier.");
        assert_eq!(named(&sectors, 0.01), "The Box is outside every sector.");
        // Brought to the front, Esplanade covers the others where they overlap.
        sectors[0].layer = 1;
        assert_eq!(named(&sectors, 0.0018), "The Box is in Esplanade.");
        // Outside Esplanade, the order is as it was.
        assert_eq!(named(&sectors, 0.0025), "The Box is in Pier.");
    }
}
