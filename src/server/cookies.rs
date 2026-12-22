use axum::http::{header::SET_COOKIE, HeaderValue};
use axum_extra::extract::{
    cookie::{Cookie, SameSite},
    CookieJar,
};
use leptos::{reactive::owner::expect_context, server_fn::ServerFnError};
use leptos_axum::{extract, ResponseOptions};

pub const PLAYER_COOKIE: &str = "player_session";
pub const ADMIN_COOKIE: &str = "admin_session";
pub const SPECTATOR_COOKIE: &str = "spectator_session";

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

pub async fn get_cookie(name: &str) -> Result<Option<String>, ServerFnError> {
    let jar: CookieJar = extract().await?;
    Ok(jar.get(name).map(|c| c.value().to_string()))
}

pub fn set_cookie(name: &'static str, value: String) -> Result<(), ServerFnError> {
    let secure = leptos::prelude::use_context::<crate::server::state::AppState>()
        .is_some_and(|s| s.server_config.effective_secure_cookies());

    let mut builder = Cookie::build((name, value))
        .path("/")
        .http_only(true)
        .same_site(SameSite::Lax);
    if secure {
        builder = builder.secure(true);
    }
    let cookie = builder.build();

    let header_str = format!("{cookie}; Max-Age={SESSION_MAX_AGE_SECS}");
    let res = expect_context::<ResponseOptions>();
    res.append_header(SET_COOKIE, HeaderValue::from_str(&header_str)?);
    Ok(())
}

pub fn clear_cookie(name: &'static str) -> Result<(), ServerFnError> {
    let cookie = Cookie::build((name, "")).path("/").removal().build();

    let res = expect_context::<ResponseOptions>();
    res.append_header(SET_COOKIE, HeaderValue::from_str(&cookie.to_string())?);
    Ok(())
}
