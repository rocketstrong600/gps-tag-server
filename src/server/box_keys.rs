//! The Boxes allowed to connect: each Box's Ed25519 public key, registered by the
//! Gamemaster. A Box proves itself with a token signed by its key
//! (`box_proto::auth`), as its MQTT password and as the `Bearer` token on
//! `/api/box/*`. Keys are few, so they're cached in memory and every check is
//! synchronous; the table is the source of truth.

use std::{
    collections::HashMap,
    sync::{Arc, RwLock},
};

use box_proto::auth::{is_valid_box_id, PublicKey, TokenError, UnverifiedToken};
use sqlx::SqlitePool;

use crate::api::boxes::BoxKeyInfo;

pub struct BoxKeys {
    pool: SqlitePool,
    keys: RwLock<HashMap<String, PublicKey>>,
}

impl BoxKeys {
    pub async fn load(pool: SqlitePool) -> Result<Arc<Self>, sqlx::Error> {
        let rows: Vec<(String, String)> =
            sqlx::query_as("SELECT box_id, public_key FROM box_keys")
                .fetch_all(&pool)
                .await?;
        let mut keys = HashMap::with_capacity(rows.len());
        for (box_id, text) in rows {
            match PublicKey::parse(&text) {
                Ok(key) => {
                    keys.insert(box_id, key);
                }
                // Only `register` writes this table, and it parses first.
                Err(e) => eprintln!("Ignoring the stored key for box '{box_id}': {e}"),
            }
        }
        Ok(Arc::new(Self {
            pool,
            keys: RwLock::new(keys),
        }))
    }

    pub fn is_registered(&self, box_id: &str) -> bool {
        self.keys.read().unwrap().contains_key(box_id)
    }

    /// The box a token proves, if its key is registered and the token is valid at `now_unix`.
    pub fn authenticate(&self, token: &str, now_unix: i64) -> Result<String, TokenError> {
        let token = UnverifiedToken::parse(token)?;
        let key = *self
            .keys
            .read()
            .unwrap()
            .get(token.box_id())
            .ok_or(TokenError::UnknownBox)?;
        Ok(token.verify(&key, now_unix)?.sub)
    }

    pub async fn list(&self) -> Result<Vec<BoxKeyInfo>, sqlx::Error> {
        let rows: Vec<(String, String, i64)> = sqlx::query_as(
            "SELECT box_id, public_key, registered_at FROM box_keys ORDER BY box_id",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(box_id, public_key, registered_at)| BoxKeyInfo {
                box_id,
                public_key,
                registered_at,
            })
            .collect())
    }

    /// Registers `box_id` with the base64url public key a Box printed at startup.
    pub async fn register(&self, box_id: &str, public_key: &str) -> Result<(), String> {
        if !is_valid_box_id(box_id) {
            return Err(
                "A box id is 1 to 64 lowercase letters, digits, hyphens or underscores".into(),
            );
        }
        let key = PublicKey::parse(public_key).map_err(|e| format!("Check the key: {e}"))?;
        let text = key.to_string();
        let taken: Option<String> =
            sqlx::query_scalar("SELECT box_id FROM box_keys WHERE box_id = ? OR public_key = ?")
                .bind(box_id)
                .bind(&text)
                .fetch_optional(&self.pool)
                .await
                .map_err(|e| e.to_string())?;
        if let Some(existing) = taken {
            return Err(if existing == box_id {
                format!("'{box_id}' is already registered. Remove it first to change its key.")
            } else {
                format!("That key is already registered for '{existing}'.")
            });
        }
        sqlx::query("INSERT INTO box_keys (box_id, public_key) VALUES (?, ?)")
            .bind(box_id)
            .bind(&text)
            .execute(&self.pool)
            .await
            .map_err(|e| e.to_string())?;
        self.keys.write().unwrap().insert(box_id.to_string(), key);
        Ok(())
    }

    /// Revokes `box_id`. Returns whether it was registered.
    pub async fn remove(&self, box_id: &str) -> Result<bool, sqlx::Error> {
        let done = sqlx::query("DELETE FROM box_keys WHERE box_id = ?")
            .bind(box_id)
            .execute(&self.pool)
            .await?;
        self.keys.write().unwrap().remove(box_id);
        Ok(done.rows_affected() > 0)
    }
}

/// Middleware for `/api/box/*`: the request must carry `Authorization: Bearer <token>`
/// from a registered Box.
pub async fn require_box_token(
    axum::extract::State(state): axum::extract::State<crate::server::state::AppState>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use axum::{
        http::{header, StatusCode},
        response::IntoResponse,
    };

    let token = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "));
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    match token.map(|token| state.boxes.keys().authenticate(token.trim(), now)) {
        Some(Ok(_)) => next.run(request).await,
        refused => {
            if let Some(Err(reason)) = refused {
                eprintln!("Refused a Box download of {}: {reason}", request.uri().path());
            }
            (
                StatusCode::UNAUTHORIZED,
                [(header::WWW_AUTHENTICATE, "Bearer")],
                "A registered Box's token is required",
            )
                .into_response()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use box_proto::auth::BoxKey;

    const NOW: i64 = 1_800_000_000;

    async fn keys() -> Arc<BoxKeys> {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::migrate!().run(&pool).await.unwrap();
        BoxKeys::load(pool).await.unwrap()
    }

    #[tokio::test]
    async fn a_registered_box_authenticates_until_it_is_removed() {
        let keys = keys().await;
        let key = BoxKey::generate().unwrap().0;
        let token = key.mint("box-1", NOW);
        assert_eq!(keys.authenticate(&token, NOW), Err(TokenError::UnknownBox));

        keys.register("box-1", &key.public_key().to_string()).await.unwrap();
        assert!(keys.is_registered("box-1"));
        assert_eq!(keys.authenticate(&token, NOW).unwrap(), "box-1");
        assert_eq!(keys.list().await.unwrap()[0].box_id, "box-1");

        // The cache survives a restart through the table.
        let reloaded = BoxKeys::load(keys.pool.clone()).await.unwrap();
        assert_eq!(reloaded.authenticate(&token, NOW).unwrap(), "box-1");

        assert!(keys.remove("box-1").await.unwrap());
        assert!(!keys.is_registered("box-1"));
        assert_eq!(keys.authenticate(&token, NOW), Err(TokenError::UnknownBox));
        assert!(!keys.remove("box-1").await.unwrap());
    }

    #[tokio::test]
    async fn registration_needs_a_valid_id_and_a_fresh_key() {
        let keys = keys().await;
        let first = BoxKey::generate().unwrap().0.public_key().to_string();
        let second = BoxKey::generate().unwrap().0.public_key().to_string();
        assert!(keys.register("Box 1", &first).await.is_err());
        assert!(keys.register("box-1", "not-a-key").await.is_err());
        keys.register("box-1", &first).await.unwrap();
        let again = keys.register("box-1", &second).await.unwrap_err();
        assert!(again.contains("already registered"), "{again}");
        let reused = keys.register("box-2", &first).await.unwrap_err();
        assert!(reused.contains("box-1"), "{reused}");
        assert!(!keys.is_registered("box-2"));
    }
}
