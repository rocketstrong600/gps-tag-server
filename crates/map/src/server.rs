//! The server's side of the map. [`Map`] is what it needs to run; the app makes
//! one beside its [`Flow`], keeps it in its own state and provides it as Leptos
//! context.
use std::{fmt, sync::Arc};

use async_trait::async_trait;
use flow::{
    gps::Position,
    server::{view::Viewer, Flow, Result},
};
use leptos::prelude::{use_context, ServerFnError};
use sqlx::{migrate::Migrator, SqliteConnection};

use crate::model::{Indicator, MapView};

pub mod magnetic;
pub mod places;
pub mod sectors;

/// The tables this crate reads and writes. They go after Flow's.
pub fn tables() -> Migrator {
    flow::server::tables::of("map", sqlx::migrate!())
}

/// What a game puts on its live map for one viewer, beside the sectors.
#[derive(Clone, Debug, Default)]
pub struct Marks {
    pub indicators: Vec<Indicator>,
    /// See [`MapView::live`].
    pub live: bool,
    /// See [`MapView::missing`].
    pub missing: Option<String>,
}

/// What the map asks the game. Each has a plain answer already: a map with
/// nothing on it but sectors.
#[async_trait]
pub trait MapRules: Send + Sync + 'static {
    /// What `viewer` may see on `game`'s map at `now`. Leave out anything else:
    /// whatever this gives goes to their phone.
    async fn marks(&self, _conn: &mut SqliteConnection, _game: i64, _viewer: Viewer, _now: i64) -> Result<Marks> {
        Ok(Marks::default())
    }

    /// Where the game is being played, if it knows. A new game's map opens there
    /// before it has any sectors, or else over the last game's; and it's where
    /// [`places::keep_saved`] saves places around.
    async fn near(&self) -> Option<Position> {
        None
    }

    /// The kinds of place to keep saved around [`near`](Self::near), such as
    /// `restaurant`: whatever the active game may ask [`places::nearest`] for.
    async fn places_to_save(&self, _conn: &mut SqliteConnection) -> Result<Vec<String>> {
        Ok(vec![])
    }
}

/// Everything the server needs for the map. Cheap to clone.
#[derive(Clone)]
pub struct Map {
    pub flow: Flow,
    pub(crate) rules: Arc<dyn MapRules>,
}

impl fmt::Debug for Map {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Map")
    }
}

impl Map {
    pub fn new(flow: Flow, rules: impl MapRules) -> Self {
        Self { flow, rules: Arc::new(rules) }
    }

    /// Everything `viewer` may see on `game`'s map at `now`.
    pub async fn view(&self, conn: &mut SqliteConnection, game: i64, viewer: Viewer, now: i64) -> Result<MapView> {
        let sectors = sectors::list(conn, game).await?;
        let Marks { indicators, live, missing } = self.rules.marks(conn, game, viewer, now).await?;
        Ok(MapView { sectors, indicators, live, missing })
    }
}

/// The request's [`Map`].
pub fn map() -> Result<Map> {
    use_context().ok_or_else(|| ServerFnError::new("Map missing from context"))
}
