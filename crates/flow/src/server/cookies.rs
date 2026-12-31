use axum::http::{header::SET_COOKIE, HeaderMap, HeaderValue};
use axum_extra::extract::{
    cookie::{Cookie, SameSite},
    CookieJar,
};
use leptos::{reactive::owner::expect_context, server_fn::ServerFnError};
use leptos_axum::{extract, ResponseOptions};

pub const PLAYER_COOKIE: &str = "player_session";
pub const ADMIN_COOKIE: &str = "admin_session";
pub const SPECTATOR_COOKIE: &str = "spectator_session";
/// The code of the last invite opened.
pub const INVITE_COOKIE: &str = "game_invite";

pub const SESSION_MAX_AGE_SECS: i64 = 604_800;

/// Whether `token` is a Gamemaster's session that is still good.
pub async fn is_admin_session<'e>(
    conn: impl sqlx::Executor<'e, Database = sqlx::Sqlite>,
    token: &str,
) -> sqlx::Result<bool> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM auth_sessions
         WHERE token = ? AND is_admin = 1 AND created_at > unixepoch() - ?)",
    )
    .bind(token)
    .bind(SESSION_MAX_AGE_SECS)
    .fetch_one(conn)
    .await
}

/// Whether a request with these `headers` comes from a Gamemaster.
pub async fn is_from_admin(pool: &sqlx::SqlitePool, headers: &HeaderMap) -> sqlx::Result<bool> {
    let jar = CookieJar::from_headers(headers);
    match jar.get(ADMIN_COOKIE) {
        Some(session) => is_admin_session(pool, session.value()).await,
        None => Ok(false),
    }
}

pub async fn get_cookie(name: &str) -> Result<Option<String>, ServerFnError> {
    let jar: CookieJar = extract().await?;
    Ok(jar.get(name).map(|c| c.value().to_string()))
}

/// The header that has a browser keep a cookie for as long as a sign-in lasts.
/// `secure` is whether to only send it back over HTTPS.
pub(super) fn header(name: &'static str, value: &str, secure: bool) -> Result<HeaderValue, ServerFnError> {
    let cookie = Cookie::build((name, value)).path("/").http_only(true).same_site(SameSite::Lax).secure(secure).build();
    Ok(HeaderValue::from_str(&format!("{cookie}; Max-Age={SESSION_MAX_AGE_SECS}"))?)
}

pub fn set_cookie(name: &'static str, value: String) -> Result<(), ServerFnError> {
    let header = header(name, &value, super::flow()?.config.secure_cookies)?;
    expect_context::<ResponseOptions>().append_header(SET_COOKIE, header);
    Ok(())
}

pub fn clear_cookie(name: &'static str) -> Result<(), ServerFnError> {
    let cookie = Cookie::build((name, "")).path("/").removal().build();

    let res = expect_context::<ResponseOptions>();
    res.append_header(SET_COOKIE, HeaderValue::from_str(&cookie.to_string())?);
    Ok(())
}

/// Delete sign-ins too old to use, every hour for as long as the server runs.
pub(super) async fn forget_old_sessions(pool: sqlx::SqlitePool) {
    let mut hourly = tokio::time::interval(std::time::Duration::from_secs(60 * 60));
    loop {
        hourly.tick().await;
        let old = sqlx::query("DELETE FROM auth_sessions WHERE created_at < unixepoch() - ?");
        if let Err(e) = old.bind(SESSION_MAX_AGE_SECS).execute(&pool).await {
            eprintln!("Session cleanup failed: {e}");
        }
    }
}
