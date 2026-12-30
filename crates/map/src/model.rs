//! The map as pages and the server know it.
use flow::gps::{LonLat, Position};
use serde::{Deserialize, Serialize};

/// A named part of the game's map, drawn by the Gamemaster.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sector {
    pub id: i64,
    pub name: String,
    /// `[lon, lat]` corners; the last joins back to the first.
    pub outline: Vec<LonLat>,
    /// Goes up with each change, so an edit made from an older copy is
    /// refused.
    #[serde(default)]
    pub revision: i64,
    /// Stacking order: where sectors overlap, the higher one is on top.
    #[serde(default)]
    pub layer: i64,
}

/// The longest a sector's name may be.
pub const MAX_SECTOR_NAME: usize = 40;

/// Everything one viewer may see on the game map right now.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MapView {
    pub sectors: Vec<Sector>,
    pub indicators: Vec<Indicator>,
    /// Something on it moves, ages or runs out, so an open map asks again every
    /// few seconds.
    pub live: bool,
    /// What the Gamemaster should know isn't on it.
    pub missing: Option<String>,
}

/// Something drawn over the map, and the button that jumps to it. The server
/// works each out for one viewer, so nothing restricted leaks.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Indicator {
    pub id: String,
    pub label: String,
    /// A CSS colour.
    pub colour: String,
    /// How big its dot is, in pixels from the middle.
    pub size: f64,
    /// How solid its area is, from 0 to 1.
    pub fill: f64,
    /// Its area has a dashed edge.
    pub dashed: bool,
    /// Where its button goes: the lowest is first.
    pub order: u8,
    /// What its button says after the label, such as the time left.
    pub note: Option<String>,
    /// More about it, for a pointer or a screen reader.
    pub title: Option<String>,
    /// It was last seen a while ago, so it may not be there now.
    pub stale: bool,
    /// Only for whoever has a role now: it goes as soon as roles change.
    pub role_only: bool,
    pub shape: IndicatorShape,
}

impl Indicator {
    /// A plain one, for a game to change what it likes of.
    pub fn new(id: impl Into<String>, label: impl Into<String>, colour: &str, shape: IndicatorShape) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            colour: colour.into(),
            size: 8.0,
            fill: 0.14,
            dashed: false,
            order: 0,
            note: None,
            title: None,
            stale: false,
            role_only: false,
            shape,
        }
    }
}

/// How long ago something was seen, short enough for an indicator's button.
pub fn age(secs: i64) -> String {
    let secs = secs.max(0);
    if secs < 5 {
        "just now".to_string()
    } else if secs < 60 {
        format!("{secs}s ago")
    } else if secs < 3600 {
        format!("{}m ago", secs / 60)
    } else {
        format!("{}h ago", secs / 3600)
    }
}

/// Geometry of an [`Indicator`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum IndicatorShape {
    /// A single point, with optional GPS accuracy circle in metres.
    Point {
        at: Position,
        #[serde(default)]
        accuracy_m: f64,
    },
    /// A line or ray with a highlighted point, such as where something is on
    /// its track.
    Path {
        points: Vec<LonLat>,
        marker: Position,
    },
    /// A polygon or circle outline with an optional centre dot.
    Area {
        outline: Vec<LonLat>,
        #[serde(default)]
        centre: Option<Position>,
    },
}

/// A place as Google Maps has it, to show with its credit and never keep.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GooglePlace {
    pub name: String,
    /// Whoever else's data it came from, to credit beside Google Maps.
    pub providers: Vec<String>,
}
