//! Card Studio in a game, where the Gamemaster edits its packs.
use std::sync::Arc;

use axum::http::HeaderMap;
use flow::server::cookies::is_from_admin;
use sqlx::SqlitePool;

use super::Cards;
use crate::storage::{AuthFuture, CardStudioAuthorizer, CardStudioState};

struct Gamemasters(SqlitePool);

impl CardStudioAuthorizer for Gamemasters {
    fn authorize<'a>(&'a self, headers: &'a HeaderMap) -> AuthFuture<'a> {
        Box::pin(async move {
            match is_from_admin(&self.0, headers).await {
                Ok(true) => Ok(()),
                _ => Err("Admin authorization required".to_string()),
            }
        })
    }
}

impl Cards {
    /// What Card Studio needs to edit the game's packs, for its Gamemasters
    /// only. Give it to the web server as an Axum extension.
    pub fn studio(&self) -> CardStudioState {
        CardStudioState::with_authorizer(&self.packs_dir, Arc::new(Gamemasters(self.flow.pool.clone())))
    }
}
