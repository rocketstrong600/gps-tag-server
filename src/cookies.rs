use axum::http::{header::SET_COOKIE, HeaderValue};
use axum_extra::extract::{
    cookie::{Cookie, SameSite},
    CookieJar,
};
use leptos::{reactive::owner::expect_context, server_fn::ServerFnError};
use leptos_axum::{extract, ResponseOptions};

pub const PLAYER_COOKIE: &str = "player_session";
pub const ADMIN_COOKIE: &str = "admin_session";

pub const SESSION_MAX_AGE_SECS: i64 = 604_800;

pub async fn get_cookie(name: &str) -> Result<Option<String>, ServerFnError> {
    let jar: CookieJar = extract().await?;
    Ok(jar.get(name).map(|c| c.value().to_string()))
}

pub fn set_cookie(name: &'static str, value: String) -> Result<(), ServerFnError> {
    let cookie = Cookie::build((name, value))
        .path("/")
        .http_only(true)
        .same_site(SameSite::Lax)
        .build();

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
