//! What The Box's signature tells a team beyond what its cards keep: the live
//! bearing on a *Dowsing* in play, and a place's name from Google Maps.
use card_studio::card_table::InstanceId;
use flow::gps::Position;
use leptos::prelude::*;
use map::model::GooglePlace;

use crate::models::BearingReading;

#[cfg(feature = "ssr")]
use crate::{
    api::{app_state, auth::seat, db, events},
    server::{games::game_on, gps_tag, unix_now},
};
#[cfg(feature = "ssr")]
use card_studio::events::CardEvent;
#[cfg(feature = "ssr")]
use map::server::places;

/// *Dowsing*: which way the signature is from `fix`, while it lasts.
#[server(input = leptos::server_fn::codec::Json)]
pub async fn read_bearing(instance_id: InstanceId, fix: Position) -> Result<BearingReading, ServerFnError> {
    let seat = seat().await?;
    let box_fix = gps_tag::box_fix(&app_state()?.boxes);
    let mut tx = db()?.begin_with("BEGIN IMMEDIATE").await?;
    let game = game_on(&mut *tx, seat.game)
        .await?
        .ok_or_else(|| ServerFnError::new("Game not found"))?;
    let reading = gps_tag::dowse(&mut tx, &game, seat.team, instance_id, fix, box_fix, unix_now()).await?;
    tx.commit().await?;
    events()?.emit_team_and_admins(
        seat.game,
        seat.team,
        CardEvent::IntelChanged {
            game_id: seat.game,
            team_id: seat.team,
        },
    );
    Ok(reading)
}

/// The place one of the calling team's reports found on Google Maps, asked for
/// again since the game can't keep its name.
#[server]
pub async fn get_google_place(report: i64) -> Result<GooglePlace, ServerFnError> {
    let seat = seat().await?;
    let mut conn = db()?.acquire().await?;
    let id = gps_tag::google_place_id(&mut conn, seat.game, seat.team, report)
        .await?
        .ok_or_else(|| ServerFnError::new("Report not found"))?;
    drop(conn);
    places::google::place(&app_state()?.server_config.places(), &id).await.map_err(|e| {
        eprintln!("Couldn't get a place's name from Google Maps: {e}");
        ServerFnError::new("Google Maps isn't answering.")
    })
}
