//! Disk storage, TOML loader/writer, safe asset serving, and `.zip` import/export
//! re-exported from the shared `card-studio` crate, paired with `gps-tag-server`'s
//! SQLite `admin_session` authorizer.

use std::sync::Arc;

use axum::http::HeaderMap;
use axum_extra::extract::CookieJar;
use sqlx::SqlitePool;

pub use card_studio::storage::*;

use crate::server::cookies;

/// Give a new installation GPS Tag's starter pack.
pub fn ensure_starter_pack(packs_dir: &str) {
    let starter = StarterPack {
        manifest: include_str!("../starter_pack/pack.toml").into(),
        cards: include_str!("../starter_pack/cards.toml").into(),
    };
    card_studio::storage::ensure_starter_pack(packs_dir, &starter);
}

struct AdminSessionAuthorizer {
    pool: SqlitePool,
}

impl CardStudioAuthorizer for AdminSessionAuthorizer {
    fn authorize<'a>(&'a self, headers: &'a HeaderMap) -> AuthFuture<'a> {
        Box::pin(async move {
            let jar = CookieJar::from_headers(headers);
            let Some(token) = jar.get(cookies::ADMIN_COOKIE).map(|c| c.value()) else {
                return Err("Admin authorization required".to_string());
            };
            if cookies::is_admin_session(&self.pool, token).await.unwrap_or(false) {
                Ok(())
            } else {
                Err("Admin authorization required".to_string())
            }
        })
    }
}

/// Build the `CardStudioState` router extension backed by `gps-tag-server`'s admin sessions.
pub fn build_studio_state(packs_dir: &str, pool: SqlitePool) -> CardStudioState {
    CardStudioState::with_authorizer(packs_dir, Arc::new(AdminSessionAuthorizer { pool }))
}
