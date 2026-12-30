//! *Stranded*: whether The Box has crossed a road. An experiment, on for a
//! card with `get_back_secs`; without it the Gamemaster is the judge.
//!
//! Streets cut the map into blocks. The team starts in one, or in any its
//! first fix may be in, and has crossed once a fix's whole circle of error is
//! clear of it: the edge nearest home has passed the road. The middle passing
//! isn't enough, as GPS drifts over a road beside someone who stays on the
//! footpath. Then The Box beeps while they have `get_back_secs` to go back,
//! and the curse is broken if they don't. Any fix that may be home again
//! will do.
//!
//! Only fixes are judged, so a Box out of reception or without GPS costs
//! nobody anything. Nor does one whose ribbon is out, as the Hunters have
//! their hands on it. The streets come from OpenStreetMap and are saved ahead,
//! as the free services are slow. Only The Box's position to the nearest
//! kilometre leaves the server.

use std::{
    collections::{BTreeSet, HashMap},
    time::Duration,
};

use flow::gps::{distance_m, Position};
use map::server::places::{answer, client, hundredth};
use rand::{rngs::StdRng, SeedableRng};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

use super::{
    cards::{self, CardRules, Changes, Ending},
    config::USER_AGENT,
    gps_tag::latest_box_fix,
    state::AppState,
    unix_now,
};

/// The effect's id in `card-game.toml`.
pub(crate) const STRANDED: &str = "stranded";

/// How far around The Box streets are saved, and how close to the edge it may
/// get before they're saved again.
const SAVED_M: f64 = 3000.0;
const ROOM_M: f64 = 500.0;
const FRESH_SECS: i64 = 30 * 24 * 60 * 60;
/// Nobody waits on it, and a town's streets can take a minute.
const SAVE_TIMEOUT: Duration = Duration::from_secs(90);
const CHECK_EVERY: Duration = Duration::from_secs(30);
const LONGEST_WAIT: Duration = Duration::from_secs(10 * 60);

/// Blocks are worked out this far around where the curse starts, on a grid of
/// cells this wide.
const REACH_M: f64 = 1000.0;
const CELL_M: f64 = 2.0;
const SIDE: i32 = (2.0 * REACH_M / CELL_M) as i32;
/// No fix is trusted closer than this, whatever the receiver says.
const LEAST_M: f64 = 5.0;
/// Fixes in a row that must be clear of every other block to settle which one
/// is home, when the first fix left it open.
const SURE: u8 = 3;

type Road = Vec<[f64; 2]>;

/// The blocks around a point: which one each cell of the grid is in.
struct Blocks {
    centre: Position,
    /// `ROAD`, or the block's number.
    cells: Vec<u32>,
    /// Blocks that run off the grid.
    open: BTreeSet<u32>,
}

const ROAD: u32 = 0;
/// Beyond the grid, which may be more of any block in [`Blocks::open`].
const BEYOND: u32 = u32::MAX;

impl Blocks {
    fn around(centre: Position, roads: &[Road]) -> Self {
        const UNSEEN: u32 = u32::MAX;
        let mut blocks = Self { centre, cells: vec![UNSEEN; (SIDE * SIDE) as usize], open: BTreeSet::new() };
        for road in roads {
            for ends in road.windows(2) {
                let [from, to] = [ends[0], ends[1]].map(|[lat, lon]| blocks.cell(lat, lon));
                // Half a cell at a time leaves no gap to leak through.
                let steps = ((to.0 - from.0).abs().max((to.1 - from.1).abs()) * 2.0).ceil().max(1.0);
                // A road that never comes near needs no drawing.
                let side = f64::from(SIDE);
                if from.0.max(to.0) < 0.0 || from.1.max(to.1) < 0.0 || from.0.min(to.0) > side || from.1.min(to.1) > side {
                    continue;
                }
                for step in 0..=steps as i64 {
                    let along = step as f64 / steps;
                    let (x, y) = (from.0 + (to.0 - from.0) * along, from.1 + (to.1 - from.1) * along);
                    if let Some(i) = index(x.floor() as i32, y.floor() as i32) {
                        blocks.cells[i] = ROAD;
                    }
                }
            }
        }
        let mut next = ROAD;
        let mut spread = Vec::new();
        for start in 0..blocks.cells.len() {
            if blocks.cells[start] != UNSEEN {
                continue;
            }
            next += 1;
            blocks.cells[start] = next;
            spread.push((start as i32 % SIDE, start as i32 / SIDE));
            while let Some((x, y)) = spread.pop() {
                for (x, y) in [(x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)] {
                    match index(x, y) {
                        Some(i) if blocks.cells[i] == UNSEEN => {
                            blocks.cells[i] = next;
                            spread.push((x, y));
                        }
                        Some(_) => {}
                        None => {
                            blocks.open.insert(next);
                        }
                    }
                }
            }
        }
        blocks
    }

    /// Where a point is on the grid, in cells.
    fn cell(&self, lat: f64, lon: f64) -> (f64, f64) {
        const M_PER_DEG: f64 = 111_195.0;
        let x = (lon - self.centre.lon) * M_PER_DEG * self.centre.lat.to_radians().cos();
        let y = (lat - self.centre.lat) * M_PER_DEG;
        ((x + REACH_M) / CELL_M, (y + REACH_M) / CELL_M)
    }

    /// The blocks a fix may be in: all that its circle of error touches.
    fn touched(&self, fix: Position) -> BTreeSet<u32> {
        let (x, y) = self.cell(fix.lat, fix.lon);
        // A wilder fix than this says nothing about roads.
        let reach = fix.accuracy_m.clamp(LEAST_M, 100.0) / CELL_M;
        let mut touched = BTreeSet::new();
        for row in (y - reach).floor() as i32..=(y + reach).ceil() as i32 {
            for col in (x - reach).floor() as i32..=(x + reach).ceil() as i32 {
                let away = (f64::from(col) + 0.5 - x).hypot(f64::from(row) + 0.5 - y);
                if away <= reach {
                    touched.insert(index(col, row).map_or(BEYOND, |i| self.cells[i]));
                }
            }
        }
        touched.remove(&ROAD);
        touched
    }
}

fn index(x: i32, y: i32) -> Option<usize> {
    ((0..SIDE).contains(&x) && (0..SIDE).contains(&y)).then(|| (y * SIDE + x) as usize)
}

/// What a fix changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Verdict {
    Home,
    /// Just crossed: the time to get back starts now.
    Crossed,
    Across,
    Back,
    /// Still across when the time was up.
    Broken,
}

/// One curse being watched.
pub(crate) struct Watch {
    blocks: Blocks,
    home: BTreeSet<u32>,
    settling: u8,
    /// When the time to get back runs out, once they've crossed.
    back_by: Option<i64>,
    /// When the last fix judged was taken.
    seen: i64,
}

impl Watch {
    /// From a fix taken as the curse began.
    fn new(roads: &[Road], fix: Position, at: i64) -> Self {
        let blocks = Blocks::around(fix, roads);
        let home = blocks.touched(fix);
        Self { blocks, home, settling: 0, back_by: None, seen: at }
    }

    /// `at` is when `fix` was taken, and `now` when it's judged: the time to
    /// get back starts as The Box beeps, and only a fix taken after it ends
    /// can say that they didn't.
    fn judge(&mut self, fix: Position, at: i64, now: i64, get_back_secs: i64) -> Verdict {
        self.seen = at;
        let mut touched = self.blocks.touched(fix);
        if touched.contains(&BEYOND) {
            touched.extend(&self.blocks.open);
        }
        let home = touched.intersection(&self.home).next().is_some();
        if home && self.home.len() > 1 {
            let settled = touched.len() == 1;
            self.settling = if settled { self.settling + 1 } else { 0 };
            if self.settling >= SURE {
                self.home = touched;
            }
        }
        match self.back_by {
            None if home || self.home.is_empty() => Verdict::Home,
            None => {
                self.back_by = Some(now + get_back_secs);
                Verdict::Crossed
            }
            Some(_) if home => {
                self.back_by = None;
                Verdict::Back
            }
            Some(by) if at >= by => Verdict::Broken,
            Some(_) => Verdict::Across,
        }
    }
}

/// The countdown The Box plays: a beep a second, two for the last ten, and
/// four for the last three.
fn countdown(secs: i64) -> String {
    let second = |left: i64| match left {
        ..=3 => "32g,32p,32g,32p,32g,32p,32g,32p",
        4..=10 => "32e,16p.,32e,16p.",
        _ => "32c,8p.,32p",
    };
    let beats: Vec<_> = (1..=secs).rev().map(second).collect();
    format!("back:d=16,o=7,b=60:{}", beats.join(","))
}

/// A curse against crossing a road (*Stranded*).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RoadRule {
    /// How long a team that crosses has to go back. 0: only the Gamemaster
    /// says a road was crossed.
    #[serde(default)]
    pub get_back_secs: u32,
    /// When that time runs out, while they're across.
    #[serde(default)]
    pub back_by: Option<i64>,
}

/// A running curse that The Box watches the roads for.
#[derive(sqlx::FromRow)]
struct Curse {
    id: i64,
    game_id: i64,
    target_team_id: i64,
    started_at: i64,
    params_json: String,
}

/// What a round of judging asks of the rest of the server.
#[derive(Default)]
pub(crate) struct Round {
    /// A tune or a built-in sound for The Box.
    pub tune: Option<String>,
    pub sound: Option<&'static str>,
    pub changed: Vec<(i64, Changes)>,
}

/// Judge the newest fix against every running curse that asks.
pub(crate) async fn judge(
    rules: &dyn CardRules,
    pool: &SqlitePool,
    watches: &mut HashMap<i64, Watch>,
    newest: Option<(Position, i64)>,
    ribbon_out: bool,
    now: i64,
) -> Result<Round, sqlx::Error> {
    let curses: Vec<Curse> = sqlx::query_as(
        "SELECT e.id, e.game_id, e.target_team_id, e.started_at, e.params_json
         FROM timed_effects e JOIN game_sessions g ON g.id = e.game_id
         WHERE g.is_active = 1 AND g.status = 'running' AND e.status = 'active' AND e.effect_type = ?
         AND e.started_at IS NOT NULL AND e.target_team_id = g.hunted_team_id
         AND json_extract(e.params_json, '$.get_back_secs') > 0",
    )
    .bind(STRANDED)
    .fetch_all(pool)
    .await?;
    // A pause forgets where home was, so nobody is chased for what they did in it.
    watches.retain(|id, _| curses.iter().any(|c| c.id == *id));
    let mut round = Round::default();
    let Some((fix, at)) = newest else { return Ok(round) };
    for curse in curses {
        let Ok(mut rule) = serde_json::from_str::<RoadRule>(&curse.params_json) else { continue };
        let was = rule.back_by;
        if ribbon_out {
            watches.remove(&curse.id);
            rule.back_by = None;
        } else if let Some(watch) = watches.get_mut(&curse.id) {
            if at <= watch.seen {
                continue;
            }
            let verdict = watch.judge(fix, at, now, i64::from(rule.get_back_secs));
            println!("Road check {}: {verdict:?}, ±{:.0} m", curse.id, fix.accuracy_m);
            rule.back_by = watch.back_by;
            match verdict {
                Verdict::Home | Verdict::Across => {}
                Verdict::Crossed => round.tune = Some(countdown(i64::from(rule.get_back_secs))),
                Verdict::Back => round.sound = Some("success"),
                Verdict::Broken => {
                    watches.remove(&curse.id);
                    round.sound = Some("error");
                    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
                    let mut rng = StdRng::from_os_rng();
                    match cards::end(rules, &mut tx, &mut rng, curse.game_id, now, &[curse.id], Ending::Violated).await {
                        Ok(changes) => {
                            tx.commit().await?;
                            round.changed.push((curse.game_id, changes));
                        }
                        Err(e) => eprintln!("Couldn't end curse {}: {e}", curse.id),
                    }
                    continue;
                }
            }
        } else if at >= curse.started_at {
            rule.back_by = None;
            match saved(pool, fix, REACH_M, 0).await? {
                Some(roads) => {
                    let watch = Watch::new(&roads, fix, at);
                    println!("Road check {}: starts in {} block(s), ±{:.0} m", curse.id, watch.home.len(), fix.accuracy_m);
                    watches.insert(curse.id, watch);
                }
                None => println!("Road check {}: no streets saved here yet", curse.id),
            }
        }
        if rule.back_by != was {
            sqlx::query("UPDATE timed_effects SET params_json = json_set(params_json, '$.back_by', ?) WHERE id = ?")
                .bind(rule.back_by)
                .bind(curse.id)
                .execute(pool)
                .await?;
            let teams = [curse.target_team_id].into();
            round.changed.push((curse.game_id, Changes { teams, ..Changes::default() }));
        }
    }
    Ok(round)
}

/// Watch the roads for as long as the server runs, and keep the streets
/// around The Box saved for it. Call once, after the state is built.
pub fn watch(state: AppState) {
    let saver = state.clone();
    tokio::spawn(async move {
        let mut wait = CHECK_EVERY;
        loop {
            tokio::time::sleep(wait).await;
            let Some((at, _)) = latest_box_fix(&saver.boxes) else { continue };
            wait = match save_around(&saver.flow.pool, &saver.server_config.places_api_urls, at, unix_now()).await {
                Ok(()) => CHECK_EVERY,
                Err(e) => {
                    let next = (wait * 2).min(LONGEST_WAIT);
                    eprintln!("Couldn't save the streets, trying again in {} s: {e}", next.as_secs());
                    next
                }
            };
        }
    });
    tokio::spawn(async move {
        let mut watches = HashMap::new();
        let mut every = tokio::time::interval(Duration::from_secs(1));
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            every.tick().await;
            let ribbon_out = state.boxes.list_boxes().iter().any(|b| b.telemetry.as_ref().is_some_and(|t| t.ribbon_pulled));
            let round = match judge(&*state.cards.rules, &state.flow.pool, &mut watches, latest_box_fix(&state.boxes), ribbon_out, unix_now()).await {
                Ok(round) => round,
                Err(e) => {
                    eprintln!("Road check failed: {e}");
                    continue;
                }
            };
            for (game, changes) in &round.changed {
                state.cards.publish(*game, changes);
            }
            if let Some(tune) = round.tune {
                state.boxes.play_rtttl_all(&tune);
            }
            // Last, so it's heard over whatever the curse's end plays.
            if let Some(sound) = round.sound {
                state.boxes.play_sound_all(sound);
            }
        }
    });
}

/// The streets saved since `since` that cover `reach_m` around `at`, if any.
async fn saved(pool: &SqlitePool, at: Position, reach_m: f64, since: i64) -> Result<Option<Vec<Road>>, sqlx::Error> {
    let areas: Vec<(i64, f64, f64, f64)> =
        sqlx::query_as("SELECT id, lat, lon, radius_m FROM saved_roads WHERE saved_at >= ? ORDER BY saved_at DESC, id DESC")
            .bind(since)
            .fetch_all(pool)
            .await?;
    let covers = |&(_, lat, lon, radius_m): &(i64, f64, f64, f64)| {
        distance_m(at, Position { lat, lon, accuracy_m: 0.0 }) + reach_m <= radius_m
    };
    let Some((id, ..)) = areas.into_iter().find(covers) else { return Ok(None) };
    let json: String =
        sqlx::query_scalar("SELECT roads_json FROM saved_roads WHERE id = ?").bind(id).fetch_one(pool).await?;
    Ok(serde_json::from_str(&json).ok())
}

/// Save the streets around `at`, if the active game has a card that needs
/// them and they aren't saved already.
async fn save_around(pool: &SqlitePool, urls: &[String], at: Position, now: i64) -> Result<(), String> {
    let needed: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM game_sessions g JOIN game_cards c ON c.game_id = g.id,
             json_each(c.definition_json, '$.effects') e
         WHERE g.is_active = 1 AND g.status <> 'completed' AND json_extract(e.value, '$.get_back_secs') > 0)",
    )
    .fetch_one(pool)
    .await
    .map_err(|e| e.to_string())?;
    if !needed || saved(pool, at, REACH_M + ROOM_M, now - FRESH_SECS).await.map_err(|e| e.to_string())?.is_some() {
        return Ok(());
    }
    let centre = Position { lat: hundredth(at.lat), lon: hundredth(at.lon), accuracy_m: 0.0 };
    let mut failures = Vec::new();
    for url in urls {
        match fetch(url, centre).await {
            // A service missing its map says there's nothing there.
            Ok(roads) if roads.is_empty() => failures.push(format!("{url}: no streets there")),
            Ok(roads) => {
                sqlx::query("INSERT INTO saved_roads(lat, lon, radius_m, roads_json, saved_at) VALUES (?, ?, ?, ?, ?)")
                    .bind(centre.lat)
                    .bind(centre.lon)
                    .bind(SAVED_M)
                    .bind(serde_json::to_string(&roads).map_err(|e| e.to_string())?)
                    .bind(now)
                    .execute(pool)
                    .await
                    .map_err(|e| e.to_string())?;
                println!("Saved {} streets for road checks", roads.len());
                return Ok(());
            }
            Err(e) => failures.push(format!("{url}: {e}")),
        }
    }
    Err(failures.join("; "))
}

/// Every street within [`SAVED_M`] of `at`: what cars use and people cross.
/// Driveways, car parks, malls and paths don't count.
async fn fetch(url: &str, at: Position) -> Result<Vec<Road>, String> {
    #[derive(Deserialize)]
    struct Answer {
        #[serde(default)]
        elements: Vec<Way>,
        #[serde(default)]
        remark: Option<String>,
    }
    #[derive(Deserialize)]
    struct Way {
        #[serde(default)]
        geometry: Vec<Point>,
    }
    #[derive(Deserialize)]
    struct Point {
        lat: f64,
        lon: f64,
    }
    let query = format!(
        "[out:json][timeout:{}];way[\"highway\"~\"^((motorway|trunk|primary|secondary|tertiary)(_link)?|unclassified|residential|living_street)$\"](around:{SAVED_M:.0},{},{});out skel geom;",
        SAVE_TIMEOUT.as_secs(), at.lat, at.lon
    );
    let sent = client(USER_AGENT, SAVE_TIMEOUT)?.post(url).form(&[("data", query)]).send().await;
    let found: Answer = answer(sent).await?;
    if let Some(remark) = found.remark.filter(|r| r.contains("error")) {
        return Err(remark);
    }
    Ok(found
        .elements
        .into_iter()
        .map(|way| way.geometry.into_iter().map(|p| [p.lat, p.lon]).collect::<Road>())
        .filter(|road| road.len() > 1)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const CENTRE: Position = Position { lat: -16.92, lon: 145.7781, accuracy_m: 0.0 };

    /// A fix `east` and `north` of the centre in metres.
    fn fix(east: f64, north: f64, accuracy_m: f64) -> Position {
        let [lat, lon] = point(east, north);
        Position { lat, lon, accuracy_m }
    }

    fn point(east: f64, north: f64) -> [f64; 2] {
        const M_PER_DEG: f64 = 111_195.0;
        [CENTRE.lat + north / M_PER_DEG, CENTRE.lon + east / (M_PER_DEG * CENTRE.lat.to_radians().cos())]
    }

    /// A street running north through the centre, and one that crosses it at
    /// an angle 200 m north.
    fn streets() -> Vec<Road> {
        vec![
            vec![point(0.0, -3000.0), point(0.0, 3000.0)],
            vec![point(-3000.0, -400.0), point(3000.0, 800.0)],
        ]
    }

    /// Judges a fix every 5 seconds, from the first one on.
    fn walk(fixes: &[(f64, f64, f64)]) -> Vec<Verdict> {
        let (east, north, accuracy_m) = fixes[0];
        let mut watch = Watch::new(&streets(), fix(east, north, accuracy_m), 0);
        (1..)
            .zip(&fixes[1..])
            .map(|(n, &(east, north, accuracy_m))| watch.judge(fix(east, north, accuracy_m), n * 5, n * 5 + 2, 30))
            .collect()
    }

    #[test]
    fn a_road_is_crossed_once_the_whole_circle_is_past_it() {
        use Verdict::*;
        // Over the middle of the road, with a circle that still reaches home.
        assert_eq!(walk(&[(-15.0, 0.0, 8.0), (-6.0, 0.0, 8.0), (5.0, 0.0, 8.0), (14.0, 0.0, 8.0)]), [Home, Home, Crossed]);
        // Drift over the road beside someone on the footpath, and a wild fix.
        assert_eq!(walk(&[(-12.0, 0.0, 8.0), (4.0, 20.0, 8.0), (30.0, 40.0, 60.0), (-9.0, 60.0, 8.0)]), [Home; 3]);
        // Straight over the corner, into the block across both streets.
        assert_eq!(walk(&[(-20.0, 170.0, 5.0), (25.0, 240.0, 5.0)]), [Crossed]);
        // Along the street for as long as they like, past where it's crossed.
        let along: Vec<_> = (0..30).map(|n| (-12.0, f64::from(n) * -30.0, 6.0)).collect();
        assert!(walk(&along).iter().all(|v| *v == Home));
    }

    #[test]
    fn they_have_the_whole_countdown_to_go_back() {
        use Verdict::*;
        let over = (20.0, 0.0, 6.0);
        let home = (-3.0, 0.0, 6.0);
        // Crossed at 7 s with 30 s to go back: the fix taken at 35 s is too
        // early to say they didn't, and the one at 40 s isn't.
        let mut stays = vec![(-20.0, 0.0, 6.0)];
        stays.extend([over; 8]);
        assert_eq!(walk(&stays), [Crossed, Across, Across, Across, Across, Across, Across, Broken]);
        let returns = [(-20.0, 0.0, 6.0), over, over, home, (-20.0, 0.0, 6.0), over];
        assert_eq!(walk(&returns), [Crossed, Across, Back, Home, Crossed]);
        // Back in time, though the fix that shows it comes late.
        let mut late = vec![(-20.0, 0.0, 6.0)];
        late.extend([over; 7]);
        late.push(home);
        assert_eq!(walk(&late).last(), Some(&Back));
    }

    #[test]
    fn either_side_is_home_until_its_clear_which() {
        use Verdict::*;
        // Standing in the road, so they can go either way. Three clear fixes
        // on the east side settle it, and then the west is across.
        let east = (20.0, 0.0, 6.0);
        let west = (-20.0, 0.0, 6.0);
        assert_eq!(walk(&[(0.0, 0.0, 6.0), west, east]), [Home, Home]);
        assert_eq!(walk(&[(0.0, 0.0, 6.0), east, east, east, west]), [Home, Home, Home, Crossed]);
    }

    #[test]
    fn off_the_grid_they_may_still_be_in_a_block_that_runs_off_it() {
        use Verdict::*;
        let blocks = Blocks::around(CENTRE, &streets());
        assert_eq!(blocks.open.len(), 4);
        // Every block here runs off the edge.
        assert_eq!(walk(&[(-20.0, 0.0, 6.0), (-20.0, -1500.0, 6.0)]), [Home]);
        // A block with streets all round it doesn't.
        let ring = vec![point(-50.0, -50.0), point(50.0, -50.0), point(50.0, 50.0), point(-50.0, 50.0), point(-50.0, -50.0)];
        let mut watch = Watch::new(&[ring], CENTRE, 0);
        assert_eq!(watch.judge(fix(1500.0, 0.0, 6.0), 5, 5, 30), Crossed);
    }

    #[test]
    fn the_countdown_lasts_as_long_as_they_have() {
        for secs in [5, 30] {
            let tune = countdown(secs);
            let notes = tune.rsplit(':').next().unwrap().split(',');
            // At b=60 a whole note is 4 s.
            let total: f64 = notes
                .map(|n| {
                    let digits: String = n.chars().take_while(char::is_ascii_digit).collect();
                    4.0 / digits.parse::<f64>().unwrap() * if n.ends_with('.') { 1.5 } else { 1.0 }
                })
                .sum();
            assert_eq!(total, secs as f64);
        }
    }
}
