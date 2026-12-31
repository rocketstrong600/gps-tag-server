//! A game's invite. The Gamemaster hands out a link with a code in it, and only a
//! browser that has opened it can sign up or see which game is on. So whoever
//! finds the address can't make accounts, or have codes sent to other people.
use axum::{
    extract::{FromRef, Path, State},
    http::header::SET_COOKIE,
    response::{IntoResponse, Redirect, Response},
    routing::get,
    Router,
};
use sqlx::{Executor, Sqlite};

use super::{
    cookies::{self, INVITE_COOKIE},
    games::generate_code,
    Flow, Result,
};

pub fn generate_invite_code() -> String {
    generate_code(8)
}

/// `raw` as codes are stored. What can't be in one is left out, so the rest is
/// safe to put in a cookie.
pub fn tidy(raw: &str) -> String {
    raw.chars().filter(char::is_ascii_alphanumeric).take(16).map(|c| c.to_ascii_uppercase()).collect()
}

/// Whether `code` is an invite to `game`.
pub async fn is_to<'e>(conn: impl Executor<'e, Database = Sqlite>, game: i64, code: &str) -> Result<bool> {
    let select = "SELECT EXISTS(SELECT 1 FROM game_sessions WHERE id = ? AND invite_code = ? AND invite_code <> '')";
    Ok(sqlx::query_scalar(select).bind(game).bind(code).fetch_one(conn).await?)
}

/// The invite links.
pub fn routes<S: Clone + Send + Sync + 'static>() -> Router<S>
where
    Flow: FromRef<S>,
{
    Router::new().route("/join/{code}", get(join))
}

/// Keep the link's code in the browser, and go on to the player's page. That says
/// if the code is wrong.
async fn join(State(flow): State<Flow>, Path(code): Path<String>) -> Response {
    let on = Redirect::to("/");
    match cookies::header(INVITE_COOKIE, &tidy(&code), flow.config.secure_cookies) {
        Ok(cookie) => ([(SET_COOKIE, cookie)], on).into_response(),
        Err(_) => on.into_response(),
    }
}
