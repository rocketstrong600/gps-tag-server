use std::{
    collections::VecDeque,
    convert::Infallible,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

use axum::{
    extract::State,
    http::{header, HeaderValue},
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse, Response,
    },
};
use axum_extra::extract::CookieJar;
use sqlx::SqlitePool;
use tokio::sync::{broadcast, mpsc};
use tokio_stream::wrappers::ReceiverStream;

use crate::{
    models::{DevBusEventRecord, ServerEvent},
    server::{cookies, state::AppState},
};

const BUS_CAPACITY: usize = 256;
const RECENT_EVENTS_CAP: usize = 20;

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
    /// That team's confirmed players plus authenticated Gamemasters (hand changes).
    TeamAndAdmins { game_id: i64, team_id: i64 },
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

#[derive(Debug)]
struct BusTelemetry {
    emitted_total: AtomicU64,
    lagged_total: AtomicU64,
    recent: Mutex<VecDeque<DevBusEventRecord>>,
}

#[derive(Clone, Debug)]
pub struct EventBus {
    tx: broadcast::Sender<BusMessage>,
    telemetry: Arc<BusTelemetry>,
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new()
    }
}

fn audience_summary(aud: &EventAudience) -> String {
    match aud {
        EventAudience::All => "All".to_string(),
        EventAudience::Admins => "Admins".to_string(),
        EventAudience::AdminsAndSpectators => "Admins+Spectators".to_string(),
        EventAudience::Game(gid) => format!("Game({gid})"),
        EventAudience::Team { game_id, team_id } => format!("Team({game_id}:{team_id})"),
        EventAudience::TeamAndAdmins { game_id, team_id } => {
            format!("Team+Admins({game_id}:{team_id})")
        }
        EventAudience::ExceptTeam {
            game_id,
            excluded_team_id,
        } => format!("ExceptTeam({game_id}:!{excluded_team_id})"),
        EventAudience::Player(pid) => format!("Player({pid})"),
    }
}

fn event_summary(ev: &ServerEvent) -> String {
    match ev {
        ServerEvent::GameCreated { game_id } => format!("game_created({game_id})"),
        ServerEvent::GameChanged { game_id } => format!("game_changed({game_id})"),
        ServerEvent::ActiveGameChanged { previous, current } => {
            format!("active_game_changed({previous:?}, {current:?})")
        }
        ServerEvent::Handoff { game_id } => format!("handoff({game_id})"),
        ServerEvent::ClaimCodeChanged { game_id } => format!("claim_code_changed({game_id})"),
        ServerEvent::SpectatorCodeChanged { game_id } => {
            format!("spectator_code_changed({game_id})")
        }
        ServerEvent::PacksChanged { game_id } => format!("packs_changed({game_id})"),
        ServerEvent::PlayerChanged => "player_changed".into(),
        ServerEvent::TeamsChanged { game_id } => format!("teams_changed({game_id})"),
        ServerEvent::CommsChanged => "comms_changed".into(),
        ServerEvent::RosterChanged { game_id } => format!("roster_changed({game_id})"),
        ServerEvent::ScoresChanged { game_id } => format!("scores_changed({game_id})"),
        ServerEvent::EffectsChanged { game_id } => format!("effects_changed({game_id})"),
        ServerEvent::HandChanged { game_id, team_id } => {
            format!("hand_changed({game_id}:{team_id})")
        }
        ServerEvent::IntelChanged { game_id, team_id } => {
            format!("intel_changed({game_id}:{team_id})")
        }
        ServerEvent::CardNoticesChanged { game_id } => format!("card_notices_changed({game_id})"),
        ServerEvent::ReviewQueueChanged { game_id } => format!("review_queue_changed({game_id})"),
        ServerEvent::DecksChanged { game_id } => format!("decks_changed({game_id})"),
        ServerEvent::BoxUpdated { box_id } => format!("box_updated({box_id})"),
        ServerEvent::DevPing { seq, .. } => format!("dev_ping(#{seq})"),
        ServerEvent::Resync => "resync".to_string(),
    }
}

impl EventBus {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(BUS_CAPACITY);
        Self {
            tx,
            telemetry: Arc::new(BusTelemetry {
                emitted_total: AtomicU64::new(0),
                lagged_total: AtomicU64::new(0),
                recent: Mutex::new(VecDeque::with_capacity(RECENT_EVENTS_CAP)),
            }),
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<BusMessage> {
        self.tx.subscribe()
    }

    pub fn emit(&self, audience: EventAudience, event: ServerEvent) {
        let seq = self.telemetry.emitted_total.fetch_add(1, Ordering::Relaxed) + 1;
        let unix_secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        if let Ok(mut buf) = self.telemetry.recent.lock() {
            if buf.len() >= RECENT_EVENTS_CAP {
                buf.pop_back();
            }
            buf.push_front(DevBusEventRecord {
                seq,
                unix_secs,
                audience: audience_summary(&audience),
                event_type: event_summary(&event),
            });
        }
        // `Err` only means zero active subscribers, which is normal.
        let _ = self.tx.send(BusMessage { audience, event });
    }

    pub fn record_lagged(&self, skipped: u64) {
        self.telemetry
            .lagged_total
            .fetch_add(skipped.max(1), Ordering::Relaxed);
    }

    pub fn dev_stats(&self) -> (usize, u64, u64, Vec<DevBusEventRecord>) {
        let subs = self.tx.receiver_count();
        let emitted = self.telemetry.emitted_total.load(Ordering::Relaxed);
        let lagged = self.telemetry.lagged_total.load(Ordering::Relaxed);
        let recent = self
            .telemetry
            .recent
            .lock()
            .map(|b| b.iter().cloned().collect())
            .unwrap_or_default();
        (subs, emitted, lagged, recent)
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

    pub fn emit_team_and_admins(&self, game_id: i64, team_id: i64, event: ServerEvent) {
        self.emit(EventAudience::TeamAndAdmins { game_id, team_id }, event);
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
        EventAudience::Team { game_id, team_id } => {
            session_player(pool, player_token).await.is_some_and(|p| {
                p.number_confirmed && p.game_id == *game_id && p.team_id == Some(*team_id)
            })
        }
        EventAudience::TeamAndAdmins { game_id, team_id } => {
            if is_valid_admin(pool, admin_token).await {
                return true;
            }
            session_player(pool, player_token).await.is_some_and(|p| {
                p.number_confirmed && p.game_id == *game_id && p.team_id == Some(*team_id)
            })
        }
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
pub async fn sse_handler(State(state): State<AppState>, jar: CookieJar) -> Response {
    let admin_token = jar
        .get(cookies::ADMIN_COOKIE)
        .map(|c| c.value().to_string());
    let player_token = jar
        .get(cookies::PLAYER_COOKIE)
        .map(|c| c.value().to_string());
    let spectator_code = jar
        .get(cookies::SPECTATOR_COOKIE)
        .map(|c| c.value().to_string());

    let mut rx = state.events.subscribe();
    let bus_metrics = state.events.clone();
    let pool = state.pool.clone();
    let (tx, stream_rx) = mpsc::channel::<Result<Event, Infallible>>(32);

    // Flush an immediate handshake `ping` event + 1 s retry interval so HTTP headers,
    // `EventSource.onopen`, and the client heartbeat watchdog all arm immediately.
    let _ = tx.try_send(Ok(Event::default()
        .retry(Duration::from_secs(1))
        .event("ping")
        .data("1")));

    tokio::spawn(async move {
        let mut heartbeat = tokio::time::interval(Duration::from_secs(10));
        heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // Consume the immediate first tick (we already flushed the handshake ping above).
        heartbeat.tick().await;

        loop {
            tokio::select! {
                _ = tx.closed() => break,
                _ = heartbeat.tick() => {
                    // Named `ping` event lets the browser JS watchdog detect dead/half-open
                    // mobile TCP sockets (unlike SSE comments which browsers swallow silently).
                    let ping = Event::default().event("ping").data("1");
                    if tx.send(Ok(ping)).await.is_err() {
                        break;
                    }
                }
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
                        Err(broadcast::error::RecvError::Lagged(skipped)) => {
                            bus_metrics.record_lagged(skipped);
                            ServerEvent::Resync
                        }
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

    let sse = Sse::new(ReceiverStream::new(stream_rx)).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("keep-alive"),
    );

    let mut resp = sse.into_response();
    let headers = resp.headers_mut();
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-cache, no-transform"),
    );
    headers.insert("x-accel-buffering", HeaderValue::from_static("no"));
    resp
}
