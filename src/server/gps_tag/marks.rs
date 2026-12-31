//! What GPS Tag puts on the live map, for players and for the Gamemaster.
//!
//! Each viewer only receives what the game rules allow:
//! - **Gamemaster**: sectors, The Box's live fix, active *Decoy* / *Projection*
//!   spoofs, and every team's active or persistent intel indicators.
//! - **Hunted team**: sectors, The Box's live fix, its own active *Decoy* /
//!   *Projection* spoofs, and its own team's intel (such as *Radar* pins).
//! - **Hunter team**: sectors and its own team's intel (*Echo*, *Farsighted* /
//!   *Nearsighted*, *Dowsing*, *Thermometer*, shared proof) — never The Box,
//!   never spoofs, and never a Hunted team's phone GPS.
//!
//! Temporary vs persistent lifetime comes from the card itself:
//! - Effect-backed indicators (*Decoy*, *Projection*, live *Dowsing*) live for
//!   the active effect's duration and vanish on expiry or handoff.
//! - Intel-backed indicators honour `CardDef::map_indicator_secs` (`None` =
//!   persistent for the current Box hold / game, `Some(0)` = hidden from the
//!   map, `Some(n)` = temporary for `n` seconds).
use std::collections::{BTreeMap, HashMap, HashSet};

use async_trait::async_trait;
use card_studio::{card_table::Heat, schema::CardDef};
use flow::{
    gps::{self, Position},
    server::view::Viewer,
};
use leptos::prelude::ServerFnError;
use map::{
    model::{age as seen_ago, Indicator, IndicatorShape, Sector},
    server::{MapRules, Marks},
};
use proof::decision::CheckOutcome;
use serde::Deserialize;
use sqlx::SqliteConnection;

use super::{latest_box_fix, BearingState, BoxFix, GpsTag, Spoof, BEARING};
use crate::{
    duration::format_duration,
    models::GameStatus,
    server::{
        cards::{
            effect,
            spots::{card_gps_targets, target_spot_expires_at},
        },
        games::game_on,
    },
};

/// Length of a *Dowsing* bearing ray drawn on the map, in metres.
const BEARING_RAY_M: f64 = 2_000.0;

/// A Box fix older than this is flagged stale on live maps so a disconnected
/// Box doesn't look current indefinitely.
const BOX_STALE_SECS: i64 = 120;

#[async_trait]
impl MapRules for GpsTag {
    async fn marks(&self, conn: &mut SqliteConnection, game: i64, viewer: Viewer, now: i64) -> super::Result<Marks> {
        let box_fix = super::box_fix(&self.boxes);
        let seen = match viewer {
            Viewer::Admin => for_admin(conn, game, box_fix, now).await?,
            Viewer::Player { team_id: Some(team) } => for_player(conn, game, team, box_fix, now).await?,
            _ => Seen::default(),
        };
        Ok(seen.marks(now))
    }

    /// The Box is likely in the town the game is in.
    async fn near(&self) -> Option<Position> {
        latest_box_fix(&self.boxes).map(|(at, _)| at)
    }

    async fn places_to_save(&self, conn: &mut SqliteConnection) -> super::Result<Vec<String>> {
        super::readings::places_to_save(conn).await
    }
}

/// What one viewer may see on the map beside its sectors.
#[derive(Debug, Default)]
pub struct Seen {
    pub indicators: Vec<MapIndicator>,
    /// The Box or an active *Decoy* / *Projection* is among them, and moves.
    pub live_tracking: bool,
    /// The Gamemaster looks for The Box, and it hasn't said where it is.
    no_box_fix: bool,
}

impl Seen {
    /// How the map draws these, `now`.
    fn marks(self, now: i64) -> Marks {
        let timed = self.indicators.iter().any(|i| i.expires_at.is_some() || i.at_unix.is_some());
        Marks {
            live: self.live_tracking || timed,
            missing: self.no_box_fix.then(|| "No Box fix".to_string()),
            indicators: self.indicators.into_iter().map(|i| i.drawn(now)).collect(),
        }
    }
}

/// One indicator over the game map: The Box, a spoof, a Radar pin, or card
/// intel.
#[derive(Clone, Debug, PartialEq)]
pub struct MapIndicator {
    pub id: String,
    pub kind: IndicatorKind,
    pub label: String,
    pub detail: String,
    /// Unix timestamp when a temporary indicator disappears (`None` = persistent
    /// for the hold/game, or frozen while paused).
    pub expires_at: Option<i64>,
    /// Unix timestamp when the fix or reading was recorded.
    pub at_unix: Option<i64>,
    pub shape: IndicatorShape,
}

impl MapIndicator {
    /// How the map draws it, `now`.
    fn drawn(self, now: i64) -> Indicator {
        use IndicatorKind::*;
        let kind = self.kind;
        Indicator {
            colour: indicator_colour(kind).to_string(),
            size: match kind {
                Box => 9.0,
                Spoof | TeamPin => 8.0,
                TargetSpot => 7.5,
                Heat(_) => 7.0,
                Bearing => 6.0,
                Echo | RadiusIn | RadiusOut | RadiusUnsure => 5.5,
            },
            fill: match kind {
                Echo => 0.24,
                TargetSpot => 0.18,
                RadiusIn => 0.14,
                _ => 0.06,
            },
            dashed: matches!(kind, RadiusOut | RadiusUnsure),
            order: indicator_priority(kind),
            note: indicator_meta(&self, now),
            title: indicator_detail_title(&self, now),
            stale: indicator_stale(&self, now),
            role_only: matches!(kind, Box | Spoof),
            id: self.id,
            label: self.label,
            shape: self.shape,
        }
    }
}

/// What a [`MapIndicator`] is of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IndicatorKind {
    /// The Box's live position (Hunted + Gamemaster only).
    Box,
    /// Active *Projection* or *Decoy* signature (Hunted + Gamemaster only).
    Spoof,
    /// *Radar* or other shared team location pin.
    TeamPin,
    /// *Echo* sector highlight.
    Echo,
    /// *Farsighted* / *Nearsighted* — inside the radius.
    RadiusIn,
    /// *Farsighted* / *Nearsighted* — outside the radius.
    RadiusOut,
    /// *Farsighted* / *Nearsighted* — too close to call.
    RadiusUnsure,
    /// *Dowsing* bearing ray.
    Bearing,
    /// *Thermometer* reading dot.
    Heat(Heat),
    /// Required GPS destination for an active card (e.g. a map-pinned curse).
    TargetSpot,
}

fn indicator_colour(kind: IndicatorKind) -> &'static str {
    match kind {
        IndicatorKind::Box => "#a855f7",
        IndicatorKind::Spoof => "#f472b6",
        IndicatorKind::TeamPin => "#34d399",
        IndicatorKind::Echo => "#fbbf24",
        IndicatorKind::RadiusIn => "#22c55e",
        IndicatorKind::RadiusOut => "#f43f5e",
        IndicatorKind::RadiusUnsure => "#fbbf24",
        IndicatorKind::Bearing => "#38bdf8",
        IndicatorKind::TargetSpot => "#f97316",
        IndicatorKind::Heat(heat) => match heat {
            Heat::ReallyCold => "#60a5fa",
            Heat::Cold => "#38bdf8",
            Heat::Lukewarm => "#2dd4bf",
            Heat::Warm => "#facc15",
            Heat::Hot => "#fb923c",
            Heat::ReallyHot => "#f97316",
            Heat::Burning => "#ef4444",
            Heat::OnFire => "#dc2626",
        },
    }
}

/// Active objectives come first so compulsory spots are never pushed off-screen
/// by secondary intel chips.
fn indicator_priority(kind: IndicatorKind) -> u8 {
    match kind {
        IndicatorKind::TargetSpot => 0,
        IndicatorKind::Box => 1,
        IndicatorKind::Spoof => 2,
        IndicatorKind::Bearing => 3,
        IndicatorKind::TeamPin => 4,
        IndicatorKind::Echo => 5,
        IndicatorKind::RadiusIn | IndicatorKind::RadiusOut | IndicatorKind::RadiusUnsure => 6,
        IndicatorKind::Heat(_) => 7,
    }
}

fn indicator_stale(ind: &MapIndicator, server_now: i64) -> bool {
    ind.kind == IndicatorKind::Box
        && ind.at_unix.is_some_and(|at| server_now - at >= BOX_STALE_SECS)
}

/// Concise primary metadata shown on the chip for quick outdoor scanning.
fn indicator_meta(ind: &MapIndicator, server_now: i64) -> Option<String> {
    let age = ind.at_unix.map(|at| (server_now - at).max(0));
    match ind.kind {
        IndicatorKind::Box => age.map(|secs| {
            if secs >= BOX_STALE_SECS {
                format!("stale · {}", seen_ago(secs))
            } else {
                seen_ago(secs)
            }
        }),
        IndicatorKind::TeamPin => age.map(seen_ago).or_else(|| {
            ind.expires_at
                .map(|exp| format_duration((exp - server_now).max(0)))
        }),
        IndicatorKind::TargetSpot => ind
            .expires_at
            .map(|exp| format_duration((exp - server_now).max(0)))
            .or_else(|| (!ind.detail.is_empty()).then(|| ind.detail.clone())),
        IndicatorKind::Spoof => ind
            .expires_at
            .map(|exp| format_duration((exp - server_now).max(0))),
        _ => ind
            .expires_at
            .map(|exp| format_duration((exp - server_now).max(0)))
            .or_else(|| age.map(seen_ago)),
    }
}

/// Full secondary metadata (accuracy and remaining time) exposed on hover/focus
/// and for assistive tech without crowding every chip.
fn indicator_detail_title(ind: &MapIndicator, server_now: i64) -> Option<String> {
    let age = ind.at_unix.map(|at| (server_now - at).max(0));
    let mut parts = Vec::new();
    if let Some(secs) = age {
        if indicator_stale(ind, server_now) {
            parts.push(format!("stale ({})", seen_ago(secs)));
        } else {
            parts.push(seen_ago(secs));
        }
    }
    if let Some(exp) = ind.expires_at {
        parts.push(format!("{} left", format_duration((exp - server_now).max(0))));
    }
    if !ind.detail.is_empty() {
        parts.push(ind.detail.clone());
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

#[derive(Clone, Copy)]
enum Audience {
    Player(i64),
    Admin,
}

impl Audience {
    fn is_admin(self) -> bool {
        matches!(self, Self::Admin)
    }

    fn team(self) -> Option<i64> {
        match self {
            Self::Player(team) => Some(team),
            Self::Admin => None,
        }
    }
}

/// What a player on `team_id` may see in `game_id`.
pub async fn for_player(
    conn: &mut SqliteConnection,
    game_id: i64,
    team_id: i64,
    box_fix: Option<BoxFix>,
    now: i64,
) -> Result<Seen, ServerFnError> {
    build(conn, game_id, Audience::Player(team_id), box_fix, now).await
}

/// What the Gamemaster sees: everything.
pub async fn for_admin(
    conn: &mut SqliteConnection,
    game_id: i64,
    box_fix: Option<BoxFix>,
    now: i64,
) -> Result<Seen, ServerFnError> {
    build(conn, game_id, Audience::Admin, box_fix, now).await
}

async fn build(
    conn: &mut SqliteConnection,
    game_id: i64,
    audience: Audience,
    box_fix: Option<BoxFix>,
    now: i64,
) -> Result<Seen, ServerFnError> {
    let Some(game) = game_on(&mut *conn, game_id).await? else {
        return Ok(Seen::default());
    };

    let team_names: HashMap<i64, String> = sqlx::query_as::<_, (i64, String)>(
        "SELECT id, team_name FROM teams WHERE game_id = ?",
    )
    .bind(game_id)
    .fetch_all(&mut *conn)
    .await?
    .into_iter()
    .collect();

    let is_hunted = audience.team().is_some() && audience.team() == game.hunted_team_id;
    let can_see_box = audience.is_admin()
        || (is_hunted && matches!(game.status, GameStatus::Running | GameStatus::Paused));
    let real_box = box_fix.filter(|f| f.position.is_valid());

    let mut indicators = Vec::new();
    let mut live_tracking = false;

    // 1. Live Box position (Hunted + Gamemaster only).
    if can_see_box {
        if matches!(game.status, GameStatus::Running | GameStatus::Paused) {
            live_tracking = true;
        }
        if let Some(fix) = real_box {
            let label = match (audience.is_admin(), game.hunted_team_id.and_then(|id| team_names.get(&id))) {
                (true, Some(holder)) => format!("The Box ({holder})"),
                _ => "The Box".to_string(),
            };
            indicators.push(MapIndicator {
                id: "box-live".to_string(),
                kind: IndicatorKind::Box,
                label,
                detail: accuracy_detail(fix.position.accuracy_m),
                expires_at: None,
                at_unix: Some(fix.fixed_at),
                shape: IndicatorShape::Point {
                    at: fix.position,
                    accuracy_m: fix.position.accuracy_m,
                },
            });
        }
    }

    // 2. Active spoofs (*Decoy* and *Projection*) — Hunted + Gamemaster only.
    if can_see_box {
        let spoofs = load_active_spoofs(&mut *conn, game_id, game.hunted_team_id, audience, now).await?;
        for row in spoofs {
            let Ok(spoof) = effect::params::<Spoof>(&row.params_json) else {
                continue;
            };
            let running = effect::running_secs(row.duration_secs, row.remaining_secs, row.started_at, now);
            let expires_at = row.started_at.map(|s| s + row.remaining_secs);
            let shape = match spoof {
                Spoof::Projection { .. } => {
                    let Some(real) = real_box else { continue };
                    let target = spoof.signature(real.position, running);
                    IndicatorShape::Path {
                        points: vec![[real.position.lon, real.position.lat], [target.lon, target.lat]],
                        marker: target,
                    }
                }
                Spoof::Decoy {
                    origin,
                    bearing_deg,
                    distance_m,
                    ..
                } => {
                    if !origin.is_valid() {
                        continue;
                    }
                    let current = spoof.signature(origin, running);
                    let end = gps::destination(origin, bearing_deg, distance_m.max(0.0));
                    IndicatorShape::Path {
                        points: vec![[origin.lon, origin.lat], [end.lon, end.lat]],
                        marker: current,
                    }
                }
            };
            live_tracking = true;
            indicators.push(MapIndicator {
                id: format!("spoof-{}", row.id),
                kind: IndicatorKind::Spoof,
                label: row.label,
                detail: "Fake signature".to_string(),
                expires_at,
                at_unix: row.started_at,
                shape,
            });
        }
    }

    // 3. Active *Dowsing* bearing effects (live-updating ray while the card runs).
    let mut live_bearing_instances = HashSet::new();
    let live_bearings = load_active_bearings(&mut *conn, game_id, audience, now).await?;
    for row in live_bearings {
        if let Some(inst) = row.card_instance_id {
            live_bearing_instances.insert(inst);
        }
        let Ok(state) = effect::params::<BearingState>(&row.params_json) else {
            continue;
        };
        if !state.at.is_valid() {
            continue;
        }
        let effect_exp = row.started_at.map(|s| s + row.remaining_secs);
        let expires_at = match row.map_indicator_secs {
            Some(0) => continue,
            Some(secs) if secs > 0 => {
                let reading_exp = state.read_at + secs;
                if reading_exp <= now {
                    continue;
                }
                Some(effect_exp.map_or(reading_exp, |e| e.min(reading_exp)))
            }
            _ => effect_exp,
        };
        let end = gps::destination(state.at, state.bearing_deg, BEARING_RAY_M);
        let dir = format!("{}° {}", state.bearing_deg.round() as i64 % 360, gps::compass_point(state.bearing_deg));
        let label = prefixed(
            audience,
            row.target_team_id.and_then(|id| team_names.get(&id)),
            &format!("{} · {dir}", row.label),
        );
        indicators.push(MapIndicator {
            id: format!("bearing-live-{}", row.id),
            kind: IndicatorKind::Bearing,
            label,
            detail: "Live bearing".to_string(),
            expires_at,
            at_unix: Some(state.read_at),
            shape: IndicatorShape::Path {
                points: vec![[state.at.lon, state.at.lat], [end.lon, end.lat]],
                marker: state.at,
            },
        });
    }

    // 3b. Active GPS target spots (cards asking a team to visit a chosen or
    //     fixed point, such as *Voodoo Doll*). Visible to the target team,
    //     the caster team, and the Gamemaster.
    let target_spots = load_active_target_spots(&mut *conn, game_id, audience, now).await?;
    for row in target_spots {
        let Some(expires_at) = target_spot_expires_at(
            row.duration_secs,
            row.remaining_secs,
            row.started_at,
            row.created_at,
            row.map_indicator_secs,
            now,
        ) else {
            continue;
        };
        let Ok(card) = serde_json::from_str::<CardDef>(&row.definition_json) else {
            continue;
        };
        let vars: BTreeMap<String, String> = serde_json::from_str(&row.vars_json).unwrap_or_default();
        let spots = card_gps_targets(&card, &vars);
        if spots.is_empty() {
            continue;
        }
        let target_name = row.target_team_id.and_then(|id| team_names.get(&id));
        let show_target_prefix = audience.is_admin()
            || (audience.team().is_some()
                && audience.team() == row.source_team_id
                && row.source_team_id != row.target_team_id);
        for (idx, target) in spots.into_iter().enumerate() {
            let base = if target.label.is_empty() {
                card.title.clone()
            } else {
                format!("{} · {}", card.title, target.label)
            };
            let label = match (show_target_prefix, target_name) {
                (true, Some(name)) => format!("{name}: {base}"),
                _ => base,
            };
            indicators.push(MapIndicator {
                id: format!("target-{}-{idx}", row.id),
                kind: IndicatorKind::TargetSpot,
                label,
                detail: format!("{:.0} m", target.radius_m),
                expires_at,
                at_unix: row.started_at,
                shape: IndicatorShape::Area {
                    outline: gps::circle_outline(target.pos, target.radius_m),
                    centre: Some(target.pos),
                },
            });
        }
    }

    // 4. Intel reports (*Radar* / shared proof, *Echo*, *Farsighted*, *Nearsighted*,
    //    *Dowsing* readings, *Thermometer*).
    //    Box-signature intel is scoped to the current Box hold (ignoring pause/resume
    //    splits) while the game is running/paused so a handoff starts a clean hunt.
    let hold_start = if matches!(game.status, GameStatus::Running | GameStatus::Paused) {
        current_hold_started_at(&mut *conn, game_id).await?
    } else {
        None
    };

    let reports = load_intel_rows(&mut *conn, game_id, audience).await?;
    let mut seen_radar_pair = HashSet::<(i64, Option<i64>)>::new();
    let mut seen_echo_team = HashSet::<i64>::new();

    for row in reports {
        // Card-level map visibility & expiry (`None` = persistent, `Some(0)` = hidden).
        let expires_at = match row.map_indicator_secs {
            Some(0) => continue,
            Some(secs) if secs > 0 => {
                let exp = row.created_at + secs;
                if exp <= now {
                    continue;
                }
                Some(exp)
            }
            _ => None,
        };

        let caster_name = team_names.get(&row.team_id);

        match row.kind.as_str() {
            "shared_evidence" => {
                // Never expose a Hunted team's phone GPS to players.
                if !audience.is_admin() && row.held_box {
                    continue;
                }
                let (Some(lat), Some(lon)) = (row.lat, row.lon) else {
                    continue;
                };
                let at = Position {
                    lat,
                    lon,
                    accuracy_m: row.accuracy_m.unwrap_or_default().max(0.0),
                };
                if !at.is_valid() {
                    continue;
                }
                // Keep the freshest pin per (caster, target team) so repeated Radar
                // plays replace old dots cleanly instead of stacking.
                if !seen_radar_pair.insert((row.team_id, row.by_team_id)) {
                    continue;
                }
                let subject = row.by_team.as_deref().unwrap_or("Team");
                let label = if audience.is_admin() {
                    format!("{subject} ({})", row.title)
                } else {
                    format!("{subject} · {}", row.title)
                };
                indicators.push(MapIndicator {
                    id: format!("pin-{}", row.id),
                    kind: IndicatorKind::TeamPin,
                    label,
                    detail: accuracy_detail(at.accuracy_m),
                    expires_at,
                    at_unix: Some(row.located_at.unwrap_or(row.created_at)),
                    shape: IndicatorShape::Point {
                        at,
                        accuracy_m: at.accuracy_m,
                    },
                });
            }
            "sector" => {
                if hold_start.is_some_and(|start| row.created_at < start) {
                    continue;
                }
                if !seen_echo_team.insert(row.team_id) {
                    continue;
                }
                let Ok(payload) = serde_json::from_str::<SectorPayload>(&row.payload_json) else {
                    continue;
                };
                for sector in payload.sectors {
                    if sector.outline.len() < 3 {
                        continue;
                    }
                    let label = prefixed(
                        audience,
                        caster_name,
                        &format!("{}: {}", row.title, sector.name),
                    );
                    indicators.push(MapIndicator {
                        id: format!("echo-{}-{}", row.id, sector.id),
                        kind: IndicatorKind::Echo,
                        label,
                        detail: String::new(),
                        expires_at,
                        at_unix: Some(row.created_at),
                        shape: IndicatorShape::Area {
                            outline: sector.outline,
                            centre: None,
                        },
                    });
                }
            }
            "within_radius" => {
                if hold_start.is_some_and(|start| row.created_at < start) {
                    continue;
                }
                let Ok(payload) = serde_json::from_str::<RadiusPayload>(&row.payload_json) else {
                    continue;
                };
                let Some(at) = payload.at.filter(|p| p.is_valid()) else {
                    continue;
                };
                if !payload.radius_m.is_finite() || payload.radius_m <= 0.0 {
                    continue;
                }
                let (kind, verdict) = match payload.outcome {
                    Some(CheckOutcome::Pass) => (IndicatorKind::RadiusIn, "inside"),
                    Some(CheckOutcome::Fail) => (IndicatorKind::RadiusOut, "outside"),
                    Some(CheckOutcome::Unsure) | None => (IndicatorKind::RadiusUnsure, "unsure"),
                };
                let label = prefixed(
                    audience,
                    caster_name,
                    &format!("{} ({verdict})", row.title),
                );
                indicators.push(MapIndicator {
                    id: format!("radius-{}", row.id),
                    kind,
                    label,
                    detail: format!("{:.0} m", payload.radius_m),
                    expires_at,
                    at_unix: Some(row.created_at),
                    shape: IndicatorShape::Area {
                        outline: gps::circle_outline(at, payload.radius_m),
                        centre: Some(at),
                    },
                });
            }
            "bearing" => {
                if hold_start.is_some_and(|start| row.created_at < start) {
                    continue;
                }
                // Live Dowsing effect already draws the freshest ray for this instance.
                if row.card_instance_id.is_some_and(|id| live_bearing_instances.contains(&id)) {
                    continue;
                }
                let Ok(payload) = serde_json::from_str::<BearingPayload>(&row.payload_json) else {
                    continue;
                };
                let Some(at) = payload.at.filter(|p| p.is_valid()) else {
                    continue;
                };
                let end = gps::destination(at, payload.bearing_deg, BEARING_RAY_M);
                let dir = format!(
                    "{}° {}",
                    payload.bearing_deg.round() as i64 % 360,
                    gps::compass_point(payload.bearing_deg)
                );
                let label = prefixed(audience, caster_name, &format!("{} · {dir}", row.title));
                indicators.push(MapIndicator {
                    id: format!("bearing-{}", row.id),
                    kind: IndicatorKind::Bearing,
                    label,
                    detail: String::new(),
                    expires_at,
                    at_unix: Some(row.created_at),
                    shape: IndicatorShape::Path {
                        points: vec![[at.lon, at.lat], [end.lon, end.lat]],
                        marker: at,
                    },
                });
            }
            "temperature" => {
                if hold_start.is_some_and(|start| row.created_at < start) {
                    continue;
                }
                let Ok(payload) = serde_json::from_str::<TemperaturePayload>(&row.payload_json) else {
                    continue;
                };
                let (Some(at), Some(&heat)) = (
                    payload.at.or_else(|| payload.points.last().copied()).filter(|p| p.is_valid()),
                    payload.heats.last(),
                ) else {
                    continue;
                };
                let label = prefixed(audience, caster_name, heat.label());
                indicators.push(MapIndicator {
                    id: format!("temp-{}", row.id),
                    kind: IndicatorKind::Heat(heat),
                    label,
                    detail: row.title.clone(),
                    expires_at,
                    at_unix: Some(row.created_at),
                    shape: IndicatorShape::Point { at, accuracy_m: 0.0 },
                });
            }
            _ => {}
        }
    }

    Ok(Seen { indicators, live_tracking, no_box_fix: audience.is_admin() && real_box.is_none() })
}

fn prefixed(audience: Audience, team: Option<&String>, text: &str) -> String {
    match (audience.is_admin(), team) {
        (true, Some(name)) => format!("{name}: {text}"),
        _ => text.to_string(),
    }
}

fn accuracy_detail(accuracy_m: f64) -> String {
    if accuracy_m > 0.0 {
        format!("±{accuracy_m:.0} m")
    } else {
        String::new()
    }
}

/// When the current Box holder took possession (ignoring pause/resume splits).
async fn current_hold_started_at(conn: &mut SqliteConnection, game_id: i64) -> Result<Option<i64>, ServerFnError> {
    Ok(sqlx::query_scalar(
        "SELECT started_at FROM box_holds
         WHERE game_id = ? AND start_reason <> 'resume'
         ORDER BY id DESC LIMIT 1",
    )
    .bind(game_id)
    .fetch_optional(conn)
    .await?)
}

#[derive(sqlx::FromRow)]
struct EffectRow {
    id: i64,
    label: String,
    params_json: String,
    duration_secs: i64,
    remaining_secs: i64,
    started_at: Option<i64>,
}

async fn load_active_spoofs(
    conn: &mut SqliteConnection,
    game_id: i64,
    hunted_team_id: Option<i64>,
    audience: Audience,
    now: i64,
) -> Result<Vec<EffectRow>, ServerFnError> {
    let team_filter = audience.team().or(hunted_team_id);
    Ok(sqlx::query_as(
        "SELECT id, label, params_json, duration_secs, remaining_secs, started_at
         FROM timed_effects
         WHERE game_id = ?1 AND status = 'active'
           AND effect_type IN ('box_projection', 'box_decoy')
           AND (?2 IS NULL OR source_team_id = ?2)
           AND (started_at IS NULL OR started_at + remaining_secs > ?3)
         ORDER BY id DESC",
    )
    .bind(game_id)
    .bind(team_filter)
    .bind(now)
    .fetch_all(conn)
    .await?)
}

#[derive(sqlx::FromRow)]
struct BearingEffectRow {
    id: i64,
    label: String,
    params_json: String,
    remaining_secs: i64,
    started_at: Option<i64>,
    target_team_id: Option<i64>,
    card_instance_id: Option<i64>,
    map_indicator_secs: Option<i64>,
}

async fn load_active_bearings(
    conn: &mut SqliteConnection,
    game_id: i64,
    audience: Audience,
    now: i64,
) -> Result<Vec<BearingEffectRow>, ServerFnError> {
    Ok(sqlx::query_as(
        "SELECT e.id, e.label, e.params_json, e.remaining_secs, e.started_at,
                e.target_team_id, e.card_instance_id,
                CAST(json_extract(d.definition_json, '$.map_indicator_secs') AS INTEGER) AS map_indicator_secs
         FROM timed_effects e
         LEFT JOIN game_card_instances i ON i.id = e.card_instance_id
         LEFT JOIN game_card_copies c ON c.id = i.copy_id
         LEFT JOIN game_cards d ON d.id = c.game_card_id
         WHERE e.game_id = ?1 AND e.status = 'active'
           AND e.effect_type = ?2
           AND (?3 IS NULL OR e.target_team_id = ?3)
           AND (e.started_at IS NULL OR e.started_at + e.remaining_secs > ?4)
         ORDER BY e.id DESC",
    )
    .bind(game_id)
    .bind(BEARING)
    .bind(audience.team())
    .bind(now)
    .fetch_all(conn)
    .await?)
}

#[derive(sqlx::FromRow)]
struct TargetSpotRow {
    id: i64,
    duration_secs: i64,
    remaining_secs: i64,
    started_at: Option<i64>,
    created_at: i64,
    source_team_id: Option<i64>,
    target_team_id: Option<i64>,
    vars_json: String,
    definition_json: String,
    map_indicator_secs: Option<i64>,
}

async fn load_active_target_spots(
    conn: &mut SqliteConnection,
    game_id: i64,
    audience: Audience,
    now: i64,
) -> Result<Vec<TargetSpotRow>, ServerFnError> {
    Ok(sqlx::query_as(
        "SELECT e.id, e.duration_secs, e.remaining_secs, e.started_at, e.created_at,
                e.source_team_id, e.target_team_id, i.vars_json, d.definition_json,
                CAST(json_extract(d.definition_json, '$.map_indicator_secs') AS INTEGER) AS map_indicator_secs
         FROM timed_effects e
         JOIN game_card_instances i ON i.id = e.card_instance_id
         JOIN game_card_copies c ON c.id = i.copy_id
         JOIN game_cards d ON d.id = c.game_card_id
         WHERE e.game_id = ?1 AND e.status = 'active'
           AND e.effect_type = ?2
           AND (?3 IS NULL OR e.target_team_id = ?3 OR e.source_team_id = ?3)
           AND (e.started_at IS NULL OR e.started_at + e.remaining_secs > ?4)
         ORDER BY e.id DESC",
    )
    .bind(game_id)
    .bind(effect::DEADLINE)
    .bind(audience.team())
    .bind(now)
    .fetch_all(conn)
    .await?)
}

#[derive(sqlx::FromRow)]
struct IntelRow {
    id: i64,
    team_id: i64,
    card_instance_id: Option<i64>,
    kind: String,
    title: String,
    created_at: i64,
    payload_json: String,
    map_indicator_secs: Option<i64>,
    lat: Option<f64>,
    lon: Option<f64>,
    accuracy_m: Option<f64>,
    located_at: Option<i64>,
    held_box: bool,
    by_team_id: Option<i64>,
    by_team: Option<String>,
}

async fn load_intel_rows(
    conn: &mut SqliteConnection,
    game_id: i64,
    audience: Audience,
) -> Result<Vec<IntelRow>, ServerFnError> {
    Ok(sqlx::query_as(
        "SELECT r.id, r.team_id, r.card_instance_id, r.kind, r.title, r.created_at, r.payload_json,
                CAST(json_extract(d.definition_json, '$.map_indicator_secs') AS INTEGER) AS map_indicator_secs,
                p.lat, p.lon, p.accuracy_m, p.located_at,
                EXISTS(SELECT 1 FROM box_holds h WHERE h.game_id = p.game_id AND h.team_id = p.team_id
                    AND h.started_at <= coalesce(p.located_at, p.created_at)
                    AND coalesce(h.ended_at, 9e18) > coalesce(p.located_at, p.created_at)) AS held_box,
                i.team_id AS by_team_id,
                t.team_name AS by_team
         FROM team_intel_reports r
         LEFT JOIN game_card_instances i ON i.id = r.card_instance_id
         LEFT JOIN teams t ON t.id = i.team_id
         LEFT JOIN game_card_copies c ON c.id = i.copy_id
         LEFT JOIN game_cards d ON d.id = c.game_card_id
         LEFT JOIN submissions p ON p.id = r.submission_id AND r.kind = 'shared_evidence' AND p.status = 'approved'
         WHERE r.game_id = ?1 AND (?2 IS NULL OR r.team_id = ?2)
         ORDER BY r.id DESC",
    )
    .bind(game_id)
    .bind(audience.team())
    .fetch_all(conn)
    .await?)
}

#[derive(Deserialize)]
struct SectorPayload {
    #[serde(default)]
    sectors: Vec<Sector>,
}

#[derive(Deserialize)]
struct RadiusPayload {
    #[serde(default)]
    at: Option<Position>,
    radius_m: f64,
    #[serde(default)]
    outcome: Option<CheckOutcome>,
}

#[derive(Deserialize)]
struct BearingPayload {
    #[serde(default)]
    at: Option<Position>,
    bearing_deg: f64,
}

#[derive(Deserialize)]
struct TemperaturePayload {
    #[serde(default)]
    at: Option<Position>,
    #[serde(default)]
    points: Vec<Position>,
    #[serde(default)]
    heats: Vec<Heat>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::test_pool;

    const BOX_POS: Position = Position {
        lat: -16.9190,
        lon: 145.7781,
        accuracy_m: 8.0,
    };
    const HUNTER_POS: Position = Position {
        lat: -16.9220,
        lon: 145.7750,
        accuracy_m: 12.0,
    };

    async fn setup_game(pool: &sqlx::SqlitePool) {
        sqlx::raw_sql(
            "INSERT INTO game_sessions (id, game_name, status, is_active, spectator_code, claim_code)
                VALUES (1, 'Map Test', 'running', 1, 'SPEC', 'CLAIM');
             INSERT INTO teams (id, game_id, team_name) VALUES (1, 1, 'Red'), (2, 1, 'Blue'), (3, 1, 'Green');
             UPDATE game_sessions SET hunted_team_id = 1 WHERE id = 1;
             INSERT INTO players (id, game_id, team_id, player_name, phone_number, pin, confirmation_code, number_confirmed)
                VALUES (1, 1, 1, 'R1', '0400000001', '1234', '0001', 1),
                       (2, 1, 2, 'B1', '0400000002', '1234', '0002', 1);
             INSERT INTO box_holds (id, game_id, team_id, started_at, start_reason)
                VALUES (1, 1, 1, 1000, 'game_start');
             INSERT INTO game_sectors (id, game_id, name, outline_json, layer)
                VALUES (1, 1, 'Harbour', '[[145.77,-16.92],[145.78,-16.92],[145.78,-16.91]]', 1);",
        )
        .execute(pool)
        .await
        .unwrap();
    }

    async fn seed_card_instance(
        pool: &sqlx::SqlitePool,
        card_id: i64,
        copy_id: i64,
        instance_id: i64,
        team_id: i64,
        def_json: &str,
    ) {
        sqlx::query(
            "INSERT INTO game_cards (id, game_id, pack_id, card_key, kind, category, template_key, definition_json, unlimited)
             VALUES (?, 1, 'cairns', ?, 'powerup', 'Test', 'powerup', ?, 1)",
        )
        .bind(card_id)
        .bind(format!("card-{card_id}"))
        .bind(def_json)
        .execute(pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO game_card_copies (id, game_id, game_card_id, kind, location) VALUES (?, 1, ?, 'powerup', 'spent')")
            .bind(copy_id)
            .bind(card_id)
            .execute(pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO game_card_instances (id, game_id, copy_id, team_id, acquired_via) VALUES (?, 1, ?, ?, 'shop')")
            .bind(instance_id)
            .bind(copy_id)
            .bind(team_id)
            .execute(pool)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn hunted_and_gm_see_box_and_active_spoofs_but_hunters_never_do() {
        let pool = test_pool().await;
        setup_game(&pool).await;
        let decoy = serde_json::to_string(&Spoof::Decoy {
            origin: BOX_POS,
            bearing_deg: 90.0,
            distance_m: 100.0,
            speed_mps: 2.0,
        })
        .unwrap();
        sqlx::query(
            "INSERT INTO timed_effects (id, game_id, kind, effect_type, label, source_team_id, target_team_id, duration_secs, remaining_secs, started_at, status, params_json)
             VALUES (1, 1, 'powerup', 'box_decoy', 'Decoy', 1, 1, 60, 60, 1010, 'active', ?)",
        )
        .bind(decoy)
        .execute(&pool)
        .await
        .unwrap();

        let fix = Some(BoxFix { position: BOX_POS, fixed_at: 1020 });
        let mut conn = pool.acquire().await.unwrap();

        // Hunted (team 1) sees The Box + moving Decoy (after 15s -> 30m east of origin).
        let hunted = for_player(&mut conn, 1, 1, fix, 1025).await.unwrap();
        assert!(hunted.live_tracking);
        assert!(hunted.indicators.iter().any(|i| i.kind == IndicatorKind::Box));
        let decoy_ind = hunted.indicators.iter().find(|i| i.kind == IndicatorKind::Spoof).unwrap();
        assert_eq!(decoy_ind.expires_at, Some(1070));
        if let IndicatorShape::Path { marker, .. } = &decoy_ind.shape {
            assert!((gps::distance_m(BOX_POS, *marker) - 30.0).abs() < 1.0);
        } else {
            panic!("expected Path for Decoy");
        }

        // Hunter (team 2) sees neither The Box nor the Decoy.
        let hunter = for_player(&mut conn, 1, 2, fix, 1025).await.unwrap();
        assert!(!hunter.live_tracking);
        assert!(hunter.indicators.is_empty());

        // Gamemaster sees both The Box (labelled with holder) and Decoy.
        let gm = for_admin(&mut conn, 1, fix, 1025).await.unwrap();
        assert!(gm.live_tracking);
        assert!(gm.indicators.iter().any(|i| i.kind == IndicatorKind::Box && i.label.contains("Red")));
        assert!(gm.indicators.iter().any(|i| i.kind == IndicatorKind::Spoof));

        // Once expired (now = 1075), Decoy vanishes automatically while The Box stays.
        let after = for_player(&mut conn, 1, 1, fix, 1075).await.unwrap();
        assert!(after.indicators.iter().any(|i| i.kind == IndicatorKind::Box));
        assert!(!after.indicators.iter().any(|i| i.kind == IndicatorKind::Spoof));
    }

    #[tokio::test]
    async fn radar_respects_temporary_expiry_and_hides_hunted_phone_fix() {
        let pool = test_pool().await;
        setup_game(&pool).await;
        // Radar card with 300s temporary map indicator.
        seed_card_instance(&pool, 10, 10, 10, 2, r#"{"map_indicator_secs": 300}"#).await;
        seed_card_instance(&pool, 11, 11, 11, 1, r#"{}"#).await;

        // Approved Hunter (team 2) Radar submission shared with Red (team 1).
        sqlx::query(
            "INSERT INTO submissions (asked_by, id, game_id, team_id, player_id, subject_id, step_id, capture, lat, lon, accuracy_m, located_at, status, decided_by, decided_at, created_at)
             VALUES ('card', 1, 1, 2, 2, 10, 'default', 'gps', ?, ?, 10.0, 1050, 'approved', 'gps', 1050, 1050)",
        )
        .bind(HUNTER_POS.lat)
        .bind(HUNTER_POS.lon)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO team_intel_reports (id, game_id, team_id, card_instance_id, submission_id, kind, title, summary, payload_json, created_at)
             VALUES (1, 1, 1, 10, 1, 'shared_evidence', 'Radar', 'Blue reported.', '{}', 1050)",
        )
        .execute(&pool)
        .await
        .unwrap();

        // Approved Hunted (team 1) submission shared with Blue (team 2) — must NOT expose GPS to Blue.
        sqlx::query(
            "INSERT INTO submissions (asked_by, id, game_id, team_id, player_id, subject_id, step_id, capture, media_path, mime_type, bytes, lat, lon, accuracy_m, located_at, status, decided_by, decided_at, created_at)
             VALUES ('card', 2, 1, 1, 1, 11, 'default', 'photo', '1/x.jpg', 'image/jpeg', 123, ?, ?, 8.0, 1060, 'approved', 'ai', 1060, 1060)",
        )
        .bind(BOX_POS.lat)
        .bind(BOX_POS.lon)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO team_intel_reports (id, game_id, team_id, card_instance_id, submission_id, kind, title, summary, payload_json, created_at)
             VALUES (2, 1, 2, 11, 2, 'shared_evidence', 'Scrying', 'Red sent a photo.', '{}', 1060)",
        )
        .execute(&pool)
        .await
        .unwrap();

        let mut conn = pool.acquire().await.unwrap();

        // At t=1100 (within 300s): Red sees Blue's Radar pin, GM sees it too, Green sees nothing.
        let red = for_player(&mut conn, 1, 1, None, 1100).await.unwrap();
        assert_eq!(red.indicators.len(), 1);
        assert_eq!(red.indicators[0].kind, IndicatorKind::TeamPin);
        assert_eq!(red.indicators[0].expires_at, Some(1350));

        let blue = for_player(&mut conn, 1, 2, None, 1100).await.unwrap();
        assert!(blue.indicators.is_empty(), "Hunted phone GPS must never leak to Hunters");

        let gm = for_admin(&mut conn, 1, None, 1100).await.unwrap();
        assert!(gm.indicators.iter().any(|i| i.kind == IndicatorKind::TeamPin && i.label.contains("Blue")));

        // At t=1400 (past 300s): temporary Radar pin has vanished from Red's map.
        let red_late = for_player(&mut conn, 1, 1, None, 1400).await.unwrap();
        assert!(red_late.indicators.is_empty());
    }

    #[tokio::test]
    async fn persistent_hunter_intel_survives_pause_and_clears_on_handoff() {
        let pool = test_pool().await;
        setup_game(&pool).await;
        seed_card_instance(&pool, 20, 20, 20, 2, r#"{}"#).await;
        seed_card_instance(&pool, 21, 21, 21, 2, r#"{"map_indicator_secs": 0}"#).await;

        let radius_payload = serde_json::json!({
            "at": HUNTER_POS,
            "radius_m": 1000.0,
            "outcome": "pass",
        })
        .to_string();
        sqlx::query(
            "INSERT INTO team_intel_reports (id, game_id, team_id, card_instance_id, kind, title, summary, payload_json, created_at)
             VALUES (1, 1, 2, 20, 'within_radius', 'Farsighted', 'Yes.', ?, 1100),
                    (2, 1, 2, 21, 'within_radius', 'Hidden', 'Yes.', ?, 1100)",
        )
        .bind(&radius_payload)
        .bind(&radius_payload)
        .execute(&pool)
        .await
        .unwrap();

        // Pause and resume for same holder (Red) at t=1200 -> indicator survives.
        sqlx::raw_sql(
            "UPDATE box_holds SET ended_at = 1150, end_reason = 'paused' WHERE id = 1;
             INSERT INTO box_holds (id, game_id, team_id, started_at, start_reason) VALUES (2, 1, 1, 1200, 'resume');",
        )
        .execute(&pool)
        .await
        .unwrap();

        let mut conn = pool.acquire().await.unwrap();
        let blue = for_player(&mut conn, 1, 2, None, 2000).await.unwrap();
        assert_eq!(blue.indicators.len(), 1);
        assert_eq!(blue.indicators[0].kind, IndicatorKind::RadiusIn);
        assert_eq!(blue.indicators[0].expires_at, None);

        // Handoff to Green at t=2100 -> old Box-signature intel clears for the new hunt.
        sqlx::raw_sql(
            "UPDATE box_holds SET ended_at = 2100, end_reason = 'claimed' WHERE id = 2;
             INSERT INTO box_holds (id, game_id, team_id, started_at, start_reason) VALUES (3, 1, 3, 2100, 'claim');
             UPDATE game_sessions SET hunted_team_id = 3 WHERE id = 1;",
        )
        .execute(&mut *conn)
        .await
        .unwrap();
        let blue_after = for_player(&mut conn, 1, 2, None, 2110).await.unwrap();
        assert!(blue_after.indicators.is_empty());
    }

    #[tokio::test]
    async fn active_dowsing_persists_readings_and_honours_map_indicator_secs() {
        let pool = test_pool().await;
        setup_game(&pool).await;
        seed_card_instance(&pool, 30, 30, 30, 2, r#"{"map_indicator_secs": 30}"#).await;
        seed_card_instance(&pool, 31, 31, 31, 2, r#"{"map_indicator_secs": 0}"#).await;

        sqlx::query(
            "INSERT INTO timed_effects (id, game_id, kind, effect_type, label, source_team_id, target_team_id, card_instance_id, duration_secs, remaining_secs, started_at, status, params_json)
             VALUES (30, 1, 'powerup', 'bearing', 'Dowsing', 2, 2, 30, 120, 120, 1000, 'active', '{}'),
                    (31, 1, 'powerup', 'bearing', 'Hidden Dowsing', 2, 2, 31, 120, 120, 1000, 'active', '{}')",
        )
        .execute(&pool)
        .await
        .unwrap();

        let fix = Some(BoxFix { position: BOX_POS, fixed_at: 1010 });
        // Simulate read_bearing committing its transaction for both cards.
        {
            let mut tx = pool.begin().await.unwrap();
            let game = game_on(&mut *tx, 1).await.unwrap().unwrap();
            crate::server::gps_tag::dowse(&mut tx, &game, 2, 30, HUNTER_POS, fix, 1020).await.unwrap();
            crate::server::gps_tag::dowse(&mut tx, &game, 2, 31, HUNTER_POS, fix, 1020).await.unwrap();
            tx.commit().await.unwrap();
        }

        let mut conn = pool.acquire().await.unwrap();
        // At t=1030: card 30 shows with expiry capped at 1020 + 30 = 1050 (shorter than 1120),
        // while card 31 (map_indicator_secs = 0) stays hidden.
        let view = for_player(&mut conn, 1, 2, fix, 1030).await.unwrap();
        assert_eq!(view.indicators.len(), 1);
        assert_eq!(view.indicators[0].kind, IndicatorKind::Bearing);
        assert_eq!(view.indicators[0].expires_at, Some(1050));

        // At t=1055 (past reading's 30s map window, though effect runs until 1120): hidden.
        let expired = for_player(&mut conn, 1, 2, fix, 1055).await.unwrap();
        assert!(expired.indicators.is_empty());
    }

    #[tokio::test]
    async fn thermometer_readings_expire_per_press_and_never_resurrect_across_handoff() {
        let pool = test_pool().await;
        setup_game(&pool).await;
        seed_card_instance(&pool, 40, 40, 40, 2, r#"{"map_indicator_secs": 100}"#).await;

        let first = serde_json::json!({ "at": HUNTER_POS, "heats": ["cold"] }).to_string();
        let second = serde_json::json!({ "at": BOX_POS, "heats": ["cold", "hot"] }).to_string();
        sqlx::query(
            "INSERT INTO team_intel_reports (id, game_id, team_id, card_instance_id, kind, title, summary, payload_json, created_at)
             VALUES (40, 1, 2, 40, 'temperature', 'Thermometer', 'Cold.', ?, 1050),
                    (41, 1, 2, 40, 'temperature', 'Thermometer', 'Hot.', ?, 1120)",
        )
        .bind(&first)
        .bind(&second)
        .execute(&pool)
        .await
        .unwrap();

        let mut conn = pool.acquire().await.unwrap();
        // At t=1160: first reading (1050 + 100 = 1150) expired, second (1120 + 100 = 1220) stays.
        let mid = for_player(&mut conn, 1, 2, None, 1160).await.unwrap();
        assert_eq!(mid.indicators.len(), 1);
        assert_eq!(mid.indicators[0].kind, IndicatorKind::Heat(Heat::Hot));
        assert_eq!(mid.indicators[0].expires_at, Some(1220));

        // Handoff at t=1170, then a third press at t=1180: only the post-handoff press shows.
        let third = serde_json::json!({ "at": HUNTER_POS, "heats": ["cold", "hot", "warm"] }).to_string();
        sqlx::raw_sql(
            "UPDATE box_holds SET ended_at = 1170, end_reason = 'claimed' WHERE id = 1;
             INSERT INTO box_holds (id, game_id, team_id, started_at, start_reason) VALUES (2, 1, 3, 1170, 'claim');
             UPDATE game_sessions SET hunted_team_id = 3 WHERE id = 1;",
        )
        .execute(&mut *conn)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO team_intel_reports (id, game_id, team_id, card_instance_id, kind, title, summary, payload_json, created_at)
             VALUES (42, 1, 2, 40, 'temperature', 'Thermometer', 'Warm.', ?, 1180)",
        )
        .bind(&third)
        .execute(&mut *conn)
        .await
        .unwrap();

        let post = for_player(&mut conn, 1, 2, None, 1190).await.unwrap();
        assert_eq!(post.indicators.len(), 1);
        assert_eq!(post.indicators[0].kind, IndicatorKind::Heat(Heat::Warm));
    }

    fn sample(kind: IndicatorKind, detail: &str, expires_at: Option<i64>, at_unix: Option<i64>) -> MapIndicator {
        MapIndicator {
            id: "x".into(),
            kind,
            label: "X".into(),
            detail: detail.into(),
            expires_at,
            at_unix,
            shape: IndicatorShape::Point {
                at: Position { lat: -16.92, lon: 145.77, accuracy_m: 8.0 },
                accuracy_m: 8.0,
            },
        }
    }

    #[test]
    fn indicator_meta_reports_fix_age_and_stale_box() {
        let fresh_box = sample(IndicatorKind::Box, "±8 m", None, Some(1000));
        assert!(!indicator_stale(&fresh_box, 1015));
        assert_eq!(indicator_meta(&fresh_box, 1015).as_deref(), Some("15s ago"));
        assert_eq!(indicator_detail_title(&fresh_box, 1015).as_deref(), Some("15s ago · ±8 m"));

        let stale_box = sample(IndicatorKind::Box, "±8 m", None, Some(1000));
        assert!(indicator_stale(&stale_box, 1250));
        assert_eq!(indicator_meta(&stale_box, 1250).as_deref(), Some("stale · 4m ago"));

        let radar = sample(IndicatorKind::TeamPin, "±10 m", Some(1300), Some(1000));
        assert_eq!(indicator_meta(&radar, 1070).as_deref(), Some("1m ago"));
        assert_eq!(indicator_detail_title(&radar, 1070).as_deref(), Some("1m ago · 03:50 left · ±10 m"));

        let target = sample(IndicatorKind::TargetSpot, "30 m", None, None);
        assert_eq!(indicator_meta(&target, 1070).as_deref(), Some("30 m"));
        assert!(indicator_priority(IndicatorKind::TargetSpot) < indicator_priority(IndicatorKind::Echo));
    }
}
