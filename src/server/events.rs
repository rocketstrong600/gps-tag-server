use std::{convert::Infallible, time::Duration};

use axum::{
    extract::State,
    response::sse::{Event, KeepAlive, Sse},
};
use axum_extra::extract::CookieJar;
use sqlx::SqlitePool;
use tokio::sync::{broadcast, mpsc};
use tokio_stream::{wrappers::ReceiverStream, Stream};

use crate::{
    models::ServerEvent,
    server::{cookies, state::AppState},
};

const BUS_CAPACITY: usize = 256;

/// Server-side routing target for an event. Never serialized to clients.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EventAudience {
    /// Every connected browser (including logged-out visitors).
    All,
    /// Authenticated Gamemaster sessions only.
    Admins,
    /// Authenticated Gamemasters plus Spectators watching the currently active game.
    AdminsAndSpectators,
    /// Players and Spectators belonging to `game_id`, plus authenticated Gamemasters.
    Game(i64),
    /// Players currently on `team_id` in `game_id` (e.g. Hunted-only alerts).
    Team { game_id: i64, team_id: i64 },
    /// Players in `game_id` NOT on `excluded_team_id` (e.g. Hunter-only Radar summons).
    ExceptTeam { game_id: i64, excluded_team_id: i64 },
    /// One specific player.
    Player(i64),
}

#[derive(Clone, Debug)]
pub struct BusMessage {
    pub audience: EventAudience,
    pub event: ServerEvent,
}

#[derive(Clone, Debug)]
pub struct EventBus {
    tx: broadcast::Sender<BusMessage>,
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new()
    }
}

impl EventBus {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(BUS_CAPACITY);
        Self { tx }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<BusMessage> {
        self.tx.subscribe()
    }

    pub fn emit(&self, audience: EventAudience, event: ServerEvent) {
        // `Err` only means zero active subscribers, which is normal.
        let _ = self.tx.send(BusMessage { audience, event });
    }

    pub fn emit_all(&self, event: ServerEvent) {
        self.emit(EventAudience::All, event);
    }

    pub fn emit_admins(&self, event: ServerEvent) {
        self.emit(EventAudience::Admins, event);
    }

    pub fn emit_admins_and_spectators(&self, event: ServerEvent) {
        self.emit(EventAudience::AdminsAndSpectators, event);
    }

    pub fn emit_game(&self, game_id: i64, event: ServerEvent) {
        self.emit(EventAudience::Game(game_id), event);
    }

    pub fn emit_team(&self, game_id: i64, team_id: i64, event: ServerEvent) {
        self.emit(EventAudience::Team { game_id, team_id }, event);
    }

    pub fn emit_except_team(&self, game_id: i64, excluded_team_id: i64, event: ServerEvent) {
        self.emit(
            EventAudience::ExceptTeam {
                game_id,
                excluded_team_id,
            },
            event,
        );
    }

    pub fn emit_player(&self, player_id: i64, event: ServerEvent) {
        self.emit(EventAudience::Player(player_id), event);
    }
}

#[derive(sqlx::FromRow)]
struct SessionPlayer {
    id: i64,
    game_id: i64,
    team_id: Option<i64>,
    number_confirmed: bool,
}

async fn is_valid_admin(pool: &SqlitePool, token: Option<&str>) -> bool {
    let Some(token) = token else {
        return false;
    };
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(
            SELECT 1 FROM auth_sessions
            WHERE token = ? AND is_admin = 1 AND created_at > unixepoch() - ?
        )",
    )
    .bind(token)
    .bind(cookies::SESSION_MAX_AGE_SECS)
    .fetch_one(pool)
    .await
    .unwrap_or(false)
}

async fn session_player(pool: &SqlitePool, token: Option<&str>) -> Option<SessionPlayer> {
    let token = token?;
    sqlx::query_as::<_, SessionPlayer>(
        "SELECT p.id, p.game_id, p.team_id, p.number_confirmed
         FROM auth_sessions s
         JOIN players p ON p.id = s.player_id
         WHERE s.token = ? AND s.is_admin = 0 AND s.created_at > unixepoch() - ?
         LIMIT 1",
    )
    .bind(token)
    .bind(cookies::SESSION_MAX_AGE_SECS)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()
}

async fn spectator_game(pool: &SqlitePool, code: Option<&str>) -> Option<(i64, bool)> {
    let code = code?;
    sqlx::query_as::<_, (i64, bool)>(
        "SELECT id, is_active FROM game_sessions WHERE spectator_code = ? LIMIT 1",
    )
    .bind(code)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()
}

async fn matches_audience(
    pool: &SqlitePool,
    admin_token: Option<&str>,
    player_token: Option<&str>,
    spectator_code: Option<&str>,
    audience: &EventAudience,
) -> bool {
    match audience {
        EventAudience::All => true,
        EventAudience::Admins => is_valid_admin(pool, admin_token).await,
        EventAudience::AdminsAndSpectators => {
            if is_valid_admin(pool, admin_token).await {
                return true;
            }
            spectator_game(pool, spectator_code)
                .await
                .is_some_and(|(_, is_active)| is_active)
        }
        EventAudience::Game(game_id) => {
            if is_valid_admin(pool, admin_token).await {
                return true;
            }
            if spectator_game(pool, spectator_code)
                .await
                .is_some_and(|(gid, _)| gid == *game_id)
            {
                return true;
            }
            session_player(pool, player_token)
                .await
                .is_some_and(|p| p.game_id == *game_id)
        }
        EventAudience::Team { game_id, team_id } => session_player(pool, player_token)
            .await
            .is_some_and(|p| {
                p.number_confirmed && p.game_id == *game_id && p.team_id == Some(*team_id)
            }),
        EventAudience::ExceptTeam {
            game_id,
            excluded_team_id,
        } => session_player(pool, player_token).await.is_some_and(|p| {
            p.number_confirmed
                && p.game_id == *game_id
                && p.team_id.is_some()
                && p.team_id != Some(*excluded_team_id)
        }),
        EventAudience::Player(player_id) => session_player(pool, player_token)
            .await
            .is_some_and(|p| p.id == *player_id),
    }
}

/// Axum handler for `GET /api/events`.
pub async fn sse_handler(
    State(state): State<AppState>,
    jar: CookieJar,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let admin_token = jar.get(cookies::ADMIN_COOKIE).map(|c| c.value().to_string());
    let player_token = jar
        .get(cookies::PLAYER_COOKIE)
        .map(|c| c.value().to_string());
    let spectator_code = jar
        .get(cookies::SPECTATOR_COOKIE)
        .map(|c| c.value().to_string());

    let mut rx = state.events.subscribe();
    let pool = state.pool.clone();
    let (tx, stream_rx) = mpsc::channel::<Result<Event, Infallible>>(32);

    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = tx.closed() => break,
                recv = rx.recv() => {
                    let event = match recv {
                        Ok(msg) => {
                            if !matches_audience(
                                &pool,
                                admin_token.as_deref(),
                                player_token.as_deref(),
                                spectator_code.as_deref(),
                                &msg.audience,
                            )
                            .await
                            {
                                continue;
                            }
                            msg.event
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => ServerEvent::Resync,
                        Err(broadcast::error::RecvError::Closed) => break,
                    };

                    if let Ok(sse_event) = Event::default().json_data(&event) {
                        if tx.send(Ok(sse_event)).await.is_err() {
                            break;
                        }
                    }
                }
            }
        }
    });

    Sse::new(ReceiverStream::new(stream_rx)).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("keep-alive"),
    )
}
