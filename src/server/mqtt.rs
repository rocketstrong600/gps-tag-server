use std::{
    collections::{HashMap, HashSet, VecDeque},
    fmt,
    net::SocketAddr,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, RwLock,
    },
    time::Duration,
};

use box_proto::{
    auth::mqtt_client_id, filter_for, parse_topic, topic_for, BoxChannel, BoxCommand, BoxEventEnvelope, BoxOnlineStatus,
    BoxSnapshot, BoxTelemetry, CommandAck, CommandEnvelope, CurseJob,
};
use rumqttd::{
    local::{LinkRx, LinkTx},
    Broker, Config, ConnectionSettings, Notification, RouterConfig, ServerSettings,
};
use sqlx::SqlitePool;
use tokio::sync::{mpsc, oneshot};

use crate::{
    models::ServerEvent,
    server::{
        box_keys::BoxKeys,
        gps_tag::{box_curses, BoxReport},
        config::ServerConfig,
        events::EventBus,
        state::AppState,
        unix_now,
    },
};

const MAX_RECENT_EVENTS: usize = 50;
const MAX_DEDUP_IDS: usize = 512;

struct TrackedBox {
    online: bool,
    last_seen_unix: i64,
    status: Option<BoxOnlineStatus>,
    telemetry: Option<BoxTelemetry>,
    recent_events: VecDeque<BoxEventEnvelope>,
    seen_event_order: VecDeque<String>,
    seen_event_set: HashSet<String>,
}

impl TrackedBox {
    fn new(now: i64) -> Self {
        Self {
            online: false,
            last_seen_unix: now,
            status: None,
            telemetry: None,
            recent_events: VecDeque::with_capacity(MAX_RECENT_EVENTS),
            seen_event_order: VecDeque::with_capacity(MAX_DEDUP_IDS),
            seen_event_set: HashSet::with_capacity(MAX_DEDUP_IDS),
        }
    }

    fn record_event(&mut self, env: BoxEventEnvelope) -> bool {
        if !self.seen_event_set.insert(env.event_id.clone()) {
            return false;
        }
        self.seen_event_order.push_back(env.event_id.clone());
        if self.seen_event_order.len() > MAX_DEDUP_IDS {
            if let Some(old) = self.seen_event_order.pop_front() {
                self.seen_event_set.remove(&old);
            }
        }
        self.recent_events.push_front(env);
        if self.recent_events.len() > MAX_RECENT_EVENTS {
            self.recent_events.pop_back();
        }
        true
    }

    fn snapshot(&self, box_id: &str) -> BoxSnapshot {
        BoxSnapshot {
            box_id: box_id.to_string(),
            online: self.online,
            last_seen_unix: self.last_seen_unix,
            status: self.status.clone(),
            telemetry: self.telemetry.clone(),
            recent_events: self.recent_events.iter().cloned().collect(),
        }
    }
}

struct BoxManagerInner {
    link_tx: Mutex<LinkTx>,
    boxes: RwLock<HashMap<String, TrackedBox>>,
    /// Maps `req_id` -> `(expected_box_id, waiter)` so one box cannot spoof another box's ACK.
    pending_acks: Mutex<HashMap<String, (String, oneshot::Sender<CommandAck>)>>,
    pool: SqlitePool,
    public_base_url: String,
    keys: Arc<BoxKeys>,
    events: EventBus,
    /// Work for the card engine's Box curse worker: reconnects, stored
    /// events and curse changes, in the order they happened.
    reports: mpsc::UnboundedSender<BoxReport>,
    /// Taken by [`BoxManager::serve_curses`].
    unserved: Mutex<Option<mpsc::UnboundedReceiver<BoxReport>>>,
    /// Set once the broker stops, which only a server restart fixes.
    stopped: AtomicBool,
}

/// A command waiting for its ack. Dropping it, answered or not, takes the
/// waiter out of `pending_acks`.
struct AckWaiter<'a> {
    pending: &'a Mutex<HashMap<String, (String, oneshot::Sender<CommandAck>)>>,
    req_id: String,
}

impl Drop for AckWaiter<'_> {
    fn drop(&mut self) {
        self.pending.lock().unwrap().remove(&self.req_id);
    }
}

#[derive(Clone)]
pub struct BoxManager {
    inner: Arc<BoxManagerInner>,
}

impl fmt::Debug for BoxManager {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let count = self.inner.boxes.read().map(|m| m.len()).unwrap_or(0);
        f.debug_struct("BoxManager")
            .field("tracked_boxes", &count)
            .finish()
    }
}

impl BoxManager {
    /// Start the embedded `rumqttd` MQTT broker and return a `BoxManager` connected
    /// via an in-process local link.
    pub fn start(
        cfg: &ServerConfig,
        pool: SqlitePool,
        events: EventBus,
        keys: Arc<BoxKeys>,
    ) -> Result<Self, String> {
        let listen: SocketAddr = cfg
            .mqtt_bind
            .parse()
            .map_err(|e| format!("Invalid mqtt_bind '{}': {e}", cfg.mqtt_bind))?;

        // The broker binds on its own thread and only logs a failure there, so
        // find out now whether the address is free.
        std::net::TcpListener::bind(listen)
            .map_err(|e| format!("The MQTT broker can't listen on {listen}: {e}"))?;

        // Every Box logs in with a token signed by its registered key (`box_keys`).
        let login_keys = keys.clone();
        let external_auth: rumqttd::AuthHandler = Arc::new(move |client_id, username, password| {
            let result = check_login(&login_keys, &client_id, &username, &password, unix_now());
            if let Err(reason) = &result {
                eprintln!("MQTT login refused for client {client_id:?}: {reason}");
            }
            Box::pin(std::future::ready(result.is_ok()))
        });

        let server_settings = ServerSettings {
            name: "v4-1".to_string(),
            listen,
            tls: None,
            next_connection_delay_ms: 1,
            connections: ConnectionSettings {
                connection_timeout_ms: 10_000,
                max_payload_size: 262_144,
                max_inflight_count: 100,
                auth: None,
                external_auth: Some(external_auth),
                dynamic_filters: true,
            },
        };

        let mut v4 = HashMap::new();
        v4.insert("1".to_string(), server_settings);

        let broker_config = Config {
            id: 0,
            router: RouterConfig {
                max_connections: 64,
                max_outgoing_packet_count: 200,
                max_segment_size: 104_857,
                max_segment_count: 10,
                ..Default::default()
            },
            v4: Some(v4),
            ..Default::default()
        };

        let mut broker = Broker::new(broker_config);
        let (mut link_tx, link_rx) = broker
            .link("gps-tag-server")
            .map_err(|e| format!("Failed to create rumqttd local link: {e}"))?;

        // Subscribe to all box uplink channels before opening the TCP listener.
        for channel in [
            BoxChannel::Status,
            BoxChannel::Telemetry,
            BoxChannel::Event,
            BoxChannel::Ack,
        ] {
            link_tx
                .subscribe(filter_for(channel))
                .map_err(|e| format!("Failed to subscribe to {}: {e}", channel.as_str()))?;
        }

        std::thread::Builder::new()
            .name("rumqttd-broker".to_string())
            .spawn(move || {
                if let Err(e) = broker.start() {
                    eprintln!("MQTT broker exited with error: {e}");
                }
            })
            .map_err(|e| format!("Failed to spawn rumqttd thread: {e}"))?;

        eprintln!("MQTT broker listening on mqtt://{listen}");

        let mgr = Self::over(link_tx, cfg, pool, events.clone(), keys);
        tokio::spawn(run_link_consumer(mgr.clone(), link_rx, events));
        Ok(mgr)
    }

    /// One that no Box can reach.
    #[cfg(test)]
    pub async fn offline(pool: &SqlitePool) -> Self {
        let keys = BoxKeys::load(pool.clone()).await.unwrap();
        let router = RouterConfig {
            max_connections: 1,
            max_outgoing_packet_count: 1,
            max_segment_size: 1024,
            max_segment_count: 2,
            ..Default::default()
        };
        let (link_tx, _) = Broker::new(Config { router, ..Default::default() }).link("offline").unwrap();
        Self::over(link_tx, &ServerConfig::default(), pool.clone(), EventBus::new(), keys)
    }

    fn over(link_tx: LinkTx, cfg: &ServerConfig, pool: SqlitePool, events: EventBus, keys: Arc<BoxKeys>) -> Self {
        let (reports, unserved) = mpsc::unbounded_channel();
        Self {
            inner: Arc::new(BoxManagerInner {
                link_tx: Mutex::new(link_tx),
                boxes: RwLock::new(HashMap::new()),
                pending_acks: Mutex::new(HashMap::new()),
                pool,
                public_base_url: cfg.public_base_url.clone(),
                keys,
                events,
                reports,
                unserved: Mutex::new(Some(unserved)),
                stopped: AtomicBool::new(false),
            }),
        }
    }

    /// Hand The Box's curse reports and reconnects to the card engine. Call
    /// once, after the state is built; until then they wait in the channel.
    pub fn serve_curses(&self, state: AppState) {
        if let Some(reports) = self.inner.unserved.lock().unwrap().take() {
            tokio::spawn(box_curses::serve(state, reports));
        }
    }

    /// Queue work for the Box curse worker, after what's queued already.
    pub fn report(&self, report: BoxReport) {
        let _ = self.inner.reports.send(report);
    }

    /// The registered Box keys, which also authenticate `/api/box/*`.
    pub fn keys(&self) -> &BoxKeys {
        &self.inner.keys
    }

    pub async fn register_key(&self, box_id: &str, public_key: &str) -> Result<(), String> {
        self.inner.keys.register(box_id, public_key).await?;
        self.inner.events.emit_admins_and_spectators(ServerEvent::BoxUpdated {
            box_id: box_id.to_string(),
        });
        Ok(())
    }

    /// Revokes `box_id`. A connection it already holds stays open until it drops,
    /// but from now on the server ignores it and sends it nothing.
    pub async fn remove_key(&self, box_id: &str) -> Result<(), String> {
        self.inner.keys.remove(box_id).await.map_err(|e| e.to_string())?;
        self.inner.boxes.write().unwrap().remove(box_id);
        self.inner.events.emit_admins_and_spectators(ServerEvent::BoxUpdated {
            box_id: box_id.to_string(),
        });
        Ok(())
    }

    /// Whether the broker has stopped, so no Box can be reached until the
    /// server restarts.
    pub fn stopped(&self) -> bool {
        self.inner.stopped.load(Ordering::Relaxed)
    }

    /// The broker is gone: take every Box for offline, so nothing waits on one
    /// and the Gamemaster sees it.
    fn broker_stopped(&self) {
        self.inner.stopped.store(true, Ordering::Relaxed);
        let ids: Vec<String> = {
            let mut boxes = self.inner.boxes.write().unwrap();
            boxes.values_mut().for_each(|b| b.online = false);
            boxes.keys().cloned().collect()
        };
        for box_id in ids {
            self.inner
                .events
                .emit_admins_and_spectators(ServerEvent::BoxUpdated { box_id });
        }
    }

    pub fn list_boxes(&self) -> Vec<BoxSnapshot> {
        let guard = self.inner.boxes.read().unwrap();
        let mut list: Vec<BoxSnapshot> = guard
            .iter()
            .map(|(id, state)| state.snapshot(id))
            .collect();
        list.sort_by(|a, b| a.box_id.cmp(&b.box_id));
        list
    }

    pub fn get_box(&self, box_id: &str) -> Option<BoxSnapshot> {
        let guard = self.inner.boxes.read().unwrap();
        guard.get(box_id).map(|state| state.snapshot(box_id))
    }

    /// Clear cached recent box events when switching active games so a new game's
    /// spectator screen never inherits events from a previous game.
    pub fn clear_recent_events(&self) {
        let mut guard = self.inner.boxes.write().unwrap();
        for st in guard.values_mut() {
            st.recent_events.clear();
        }
    }

    pub fn build_claim_uri(&self, claim_code: &str) -> String {
        format!(
            "{}/claim/{}",
            self.inner.public_base_url.trim_end_matches('/'),
            claim_code
        )
    }

    fn online_box_ids(&self) -> Vec<String> {
        let guard = self.inner.boxes.read().unwrap();
        guard
            .iter()
            .filter(|(_, st)| st.online)
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// Push the rolling NFC claim URI + code to all currently online boxes.
    pub fn sync_claim_nfc_all(&self, claim_code: &str) {
        let uri = self.build_claim_uri(claim_code);
        for box_id in self.online_box_ids() {
            let cmd = BoxCommand::SetClaimNfc {
                uri: uri.clone(),
                code: claim_code.to_string(),
            };
            if let Err(e) = self.send_command_no_wait(&box_id, cmd) {
                eprintln!("MQTT NFC sync to '{box_id}' failed: {e}");
            }
        }
    }

    /// Play a built-in sound on all currently online boxes (best-effort).
    pub fn play_sound_all(&self, name: &str) {
        for box_id in self.online_box_ids() {
            let cmd = BoxCommand::PlaySound {
                name: name.to_string(),
                repeat: 0,
            };
            let _ = self.send_command_no_wait(&box_id, cmd);
        }
    }

    /// Play a tune on all currently online boxes (best-effort).
    pub fn play_rtttl_all(&self, tune: &str) {
        for box_id in self.online_box_ids() {
            let cmd = BoxCommand::PlayRtttl { tune: tune.to_string(), repeat: 0 };
            let _ = self.send_command_no_wait(&box_id, cmd);
        }
    }

    /// Start a curse on every online Box. A Box that is offline gets it from
    /// the next `SyncCurses`.
    pub fn start_curse_all(&self, job: &CurseJob) {
        for box_id in self.online_box_ids() {
            if let Err(e) = self.send_command_no_wait(&box_id, BoxCommand::StartCurse(job.clone())) {
                eprintln!("MQTT StartCurse to '{box_id}' failed: {e}");
            }
        }
    }

    /// Stop watching a curse on every online Box.
    pub fn cancel_curse_all(&self, curse_id: i64) {
        for box_id in self.online_box_ids() {
            if let Err(e) = self.send_command_no_wait(&box_id, BoxCommand::CancelCurse { curse_id }) {
                eprintln!("MQTT CancelCurse to '{box_id}' failed: {e}");
            }
        }
    }

    /// Replace every online Box's curses with `active`.
    pub fn sync_curses_all(&self, active: &[CurseJob]) {
        for box_id in self.online_box_ids() {
            self.sync_curses_to_box(&box_id, active);
        }
    }

    /// Replace one Box's curses with `active`.
    pub fn sync_curses_to_box(&self, box_id: &str, active: &[CurseJob]) {
        let cmd = BoxCommand::SyncCurses { active: active.to_vec() };
        if let Err(e) = self.send_command_no_wait(box_id, cmd) {
            eprintln!("MQTT SyncCurses to '{box_id}' failed: {e}");
        }
    }

    /// Push a claim code to a single box and await its ack.
    pub async fn sync_claim_nfc_to_box(
        &self,
        box_id: &str,
        claim_code: &str,
        timeout: Duration,
    ) -> Result<CommandAck, String> {
        let cmd = BoxCommand::SetClaimNfc {
            uri: self.build_claim_uri(claim_code),
            code: claim_code.to_string(),
        };
        self.send_command(box_id, cmd, timeout).await
    }

    /// Publish a command without waiting for an ack; returns the generated `req_id`.
    pub fn send_command_no_wait(&self, box_id: &str, cmd: BoxCommand) -> Result<String, String> {
        let req_id = uuid::Uuid::new_v4().to_string();
        self.publish_command(box_id, req_id.clone(), cmd)?;
        Ok(req_id)
    }

    /// Publish a command and wait up to `timeout` for the box's correlated `CommandAck`.
    pub async fn send_command(
        &self,
        box_id: &str,
        cmd: BoxCommand,
        timeout: Duration,
    ) -> Result<CommandAck, String> {
        let req_id = uuid::Uuid::new_v4().to_string();
        let (tx, rx) = oneshot::channel();
        self.inner
            .pending_acks
            .lock()
            .unwrap()
            .insert(req_id.clone(), (box_id.to_string(), tx));
        let waiter = AckWaiter {
            pending: &self.inner.pending_acks,
            req_id,
        };

        self.publish_command(box_id, waiter.req_id.clone(), cmd)?;
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(ack)) => Ok(ack),
            Ok(Err(_)) => Err("Command ack channel closed".to_string()),
            Err(_) => Err(format!("Timed out waiting for ack from '{box_id}'")),
        }
    }

    fn publish_command(&self, box_id: &str, req_id: String, cmd: BoxCommand) -> Result<(), String> {
        if !self.inner.keys.is_registered(box_id) {
            return Err(format!("Box '{box_id}' isn't registered"));
        }
        let env = CommandEnvelope {
            req_id,
            issued_at_unix: unix_now(),
            cmd,
        };
        let payload = serde_json::to_vec(&env)
            .map_err(|e| format!("Failed to serialize command: {e}"))?;
        let topic = topic_for(box_id, BoxChannel::Cmd);

        let mut tx = self.inner.link_tx.lock().unwrap();
        tx.publish(topic, payload)
            .map_err(|e| format!("MQTT publish failed: {e}"))?;
        Ok(())
    }

    /// Note that `box_id` was heard from at `now` and run `update` on its entry.
    /// Returns whether it had been taken for offline, so missed what was sent.
    fn heard_from(&self, box_id: &str, now: i64, update: impl FnOnce(&mut TrackedBox)) -> bool {
        let mut boxes = self.inner.boxes.write().unwrap();
        let entry = boxes
            .entry(box_id.to_string())
            .or_insert_with(|| TrackedBox::new(now));
        let missed = !entry.online;
        entry.online = true;
        entry.last_seen_unix = now;
        update(entry);
        missed
    }

    /// Give `box_id` what it should hold now: the active game's curses and
    /// claim code. For a Box that reconnected, or was taken for offline (a
    /// late disconnect notice can arrive after its next connection's status)
    /// while curses were started or claim codes changed.
    fn catch_up(&self, box_id: &str) {
        self.report(BoxReport::Online {
            box_id: box_id.to_string(),
        });
        let mgr = self.clone();
        let target_box = box_id.to_string();
        tokio::spawn(async move {
            let code: Option<String> = sqlx::query_scalar(
                "SELECT claim_code FROM game_sessions WHERE is_active = 1 LIMIT 1",
            )
            .fetch_optional(&mgr.inner.pool)
            .await
            .ok()
            .flatten();
            if let Some(claim_code) = code {
                let cmd = BoxCommand::SetClaimNfc {
                    uri: mgr.build_claim_uri(&claim_code),
                    code: claim_code,
                };
                if let Err(e) = mgr.send_command_no_wait(&target_box, cmd) {
                    eprintln!("MQTT reconnect NFC sync to '{target_box}' failed: {e}");
                }
            }
        });
    }

    fn handle_message(&self, topic: &str, payload: &[u8], events: &EventBus) {
        let Some((box_id, channel)) = parse_topic(topic) else {
            return;
        };
        // Any registered Box can publish under any box id (rumqttd has no topic ACLs),
        // but a revoked Box's connection may outlive its key: ignore ids without one.
        if !self.inner.keys.is_registered(box_id) {
            return;
        }

        let now = unix_now();
        match channel {
            BoxChannel::Status => match serde_json::from_slice::<BoxOnlineStatus>(payload) {
                Ok(status) => {
                    let online = matches!(status, BoxOnlineStatus::Online { .. });
                    let mut boxes = self.inner.boxes.write().unwrap();
                    let entry = boxes
                        .entry(box_id.to_string())
                        .or_insert_with(|| TrackedBox::new(now));
                    entry.online = online;
                    entry.last_seen_unix = now;
                    entry.status = Some(status);
                    drop(boxes);

                    events.emit_admins_and_spectators(ServerEvent::BoxUpdated {
                        box_id: box_id.to_string(),
                    });

                    // A reconnect starts a clean session, so it gets everything again.
                    if online {
                        self.catch_up(box_id);
                    }
                }
                Err(e) => eprintln!("MQTT bad status JSON from '{box_id}': {e}"),
            },
            BoxChannel::Telemetry => match serde_json::from_slice::<BoxTelemetry>(payload) {
                Ok(telemetry) => {
                    if self.heard_from(box_id, now, |entry| entry.telemetry = Some(telemetry)) {
                        self.catch_up(box_id);
                    }
                    events.emit_admins_and_spectators(ServerEvent::BoxUpdated {
                        box_id: box_id.to_string(),
                    });
                }
                Err(e) => eprintln!("MQTT bad telemetry JSON from '{box_id}': {e}"),
            },
            BoxChannel::Event => match serde_json::from_slice::<BoxEventEnvelope>(payload) {
                Ok(env) => {
                    let mgr = self.clone();
                    let box_id_owned = box_id.to_string();
                    let events_bus = events.clone();
                    tokio::spawn(async move {
                        let event_json = match serde_json::to_string(&env.event) {
                            Ok(j) => j,
                            Err(e) => {
                                eprintln!("Failed to serialize box event for DB: {e}");
                                return;
                            }
                        };
                        let db_res = sqlx::query(
                            "INSERT OR IGNORE INTO box_events (box_id, event_id, occurred_at_unix, event_json)
                             VALUES (?, ?, ?, ?)",
                        )
                        .bind(&box_id_owned)
                        .bind(&env.event_id)
                        .bind(env.occurred_at_unix)
                        .bind(&event_json)
                        .execute(&mgr.inner.pool)
                        .await;

                        match db_res {
                            Ok(done) => {
                                // Send durable delivery receipt AFTER SQLite commit (even on dupes so box clears outbox).
                                let _ = mgr.send_command_no_wait(
                                    &box_id_owned,
                                    BoxCommand::AckEvent {
                                        event_id: env.event_id.clone(),
                                    },
                                );
                                // Stored, so the worker applies it once, even if
                                // this is a resend of one it hasn't reached yet.
                                mgr.report(BoxReport::Events);

                                let mut is_new = done.rows_affected() > 0;
                                if mgr.heard_from(&box_id_owned, now, |entry| is_new |= entry.record_event(env.clone())) {
                                    mgr.catch_up(&box_id_owned);
                                }

                                if is_new {
                                    // Redact private payloads (SMS sender/body, rolling NFC claim URI) in logs (C4).
                                    let event_summary = match &env.event {
                                        box_proto::BoxEvent::SmsReceived { .. } => "SmsReceived([redacted])".to_string(),
                                        box_proto::BoxEvent::NfcWritten { .. } => "NfcWritten([redacted])".to_string(),
                                        box_proto::BoxEvent::CurseArmed { curse_id } => format!("CurseArmed({curse_id})"),
                                        box_proto::BoxEvent::CurseViolation { curse_id, .. } => format!("CurseViolation({curse_id})"),
                                        box_proto::BoxEvent::CurseFinished { curse_id, .. } => format!("CurseFinished({curse_id})"),
                                        box_proto::BoxEvent::RibbonLockChanged { pulled } => format!("RibbonLockChanged(pulled={pulled})"),
                                        box_proto::BoxEvent::RibbonViolation { .. } => "RibbonViolation".to_string(),
                                    };
                                    eprintln!(
                                        "MQTT event from '{}' ({}): {}",
                                        box_id_owned, env.event_id, event_summary
                                    );
                                    events_bus.emit_admins_and_spectators(
                                        ServerEvent::BoxUpdated {
                                            box_id: box_id_owned,
                                        },
                                    );
                                }
                            }
                            Err(e) => {
                                eprintln!(
                                    "Failed to persist box_event '{}' from '{}': {e} (box will retry)",
                                    env.event_id, box_id_owned
                                );
                            }
                        }
                    });
                }
                Err(e) => eprintln!("MQTT bad event JSON from '{box_id}': {e}"),
            },
            BoxChannel::Ack => match serde_json::from_slice::<CommandAck>(payload) {
                Ok(ack) => {
                    if self.heard_from(box_id, now, |_| {}) {
                        self.catch_up(box_id);
                    }

                    let waiter = {
                        let mut pending = self.inner.pending_acks.lock().unwrap();
                        if pending
                            .get(&ack.req_id)
                            .is_some_and(|(expected, _)| expected == box_id)
                        {
                            pending.remove(&ack.req_id).map(|(_, tx)| tx)
                        } else {
                            None
                        }
                    };
                    if let Some(tx) = waiter {
                        let _ = tx.send(ack);
                    }
                }
                Err(e) => eprintln!("MQTT bad ack JSON from '{box_id}': {e}"),
            },
            BoxChannel::Cmd => {}
        }
    }
}

async fn run_link_consumer(mgr: BoxManager, mut link_rx: LinkRx, events: EventBus) {
    loop {
        match link_rx.next().await {
            Ok(Some(Notification::Forward(forward))) => {
                if let Ok(topic) = std::str::from_utf8(&forward.publish.topic) {
                    mgr.handle_message(topic, &forward.publish.payload, &events);
                }
            }
            Ok(Some(_)) => {}
            Ok(None) => continue,
            // The router hung up, which it only does when it dies, and
            // `rumqttd` can't start another beside its old listener.
            Err(e) => {
                eprintln!("MQTT broker stopped, so no Box can be reached until the server restarts: {e}");
                mgr.broker_stopped();
                break;
            }
        }
    }
}

/// A Box logs in with its box id as the username, a token from its key as the
/// password, and the client id `mqtt_client_id(box id)`.
fn check_login(
    keys: &BoxKeys,
    client_id: &str,
    username: &str,
    password: &str,
    now_unix: i64,
) -> Result<(), String> {
    let box_id = keys
        .authenticate(password, now_unix)
        .map_err(|e| e.to_string())?;
    if username != box_id {
        return Err(format!("username isn't the token's box id '{box_id}'"));
    }
    if client_id != mqtt_client_id(&box_id) {
        return Err(format!("client id must be '{}'", mqtt_client_id(&box_id)));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use box_proto::auth::BoxKey;

    #[tokio::test]
    async fn a_box_logs_in_only_as_itself() {
        let pool = crate::server::test_pool().await;
        let keys = BoxKeys::load(pool).await.unwrap();
        let key = BoxKey::generate().unwrap().0;
        keys.register("box-1", &key.public_key().to_string()).await.unwrap();

        let now = 1_800_000_000;
        let token = key.mint("box-1", now);
        assert!(check_login(&keys, "gpstag-box-1", "box-1", &token, now).is_ok());
        // A shared password, someone else's name or client id, or an old token are all refused.
        assert!(check_login(&keys, "gpstag-box-1", "box-1", "BoxPassword", now).is_err());
        assert!(check_login(&keys, "gpstag-box-1", "box", &token, now).is_err());
        assert!(check_login(&keys, "gpstag-box-2", "box-1", &token, now).is_err());
        assert!(check_login(&keys, "gpstag-box-1", "box-1", &token, now + 3600).is_err());
        let stranger = BoxKey::generate().unwrap().0.mint("box-1", now);
        assert!(check_login(&keys, "gpstag-box-1", "box-1", &stranger, now).is_err());
    }

    #[tokio::test]
    async fn a_box_taken_for_offline_catches_up_when_heard_from() {
        let pool = crate::server::test_pool().await;
        let keys = BoxKeys::load(pool.clone()).await.unwrap();
        let key = BoxKey::generate().unwrap().0;
        keys.register("box-1", &key.public_key().to_string()).await.unwrap();
        let cfg = ServerConfig {
            mqtt_bind: "127.0.0.1:0".into(),
            ..ServerConfig::default()
        };
        let events = EventBus::new();
        let mgr = BoxManager::start(&cfg, pool, events.clone(), keys).unwrap();
        let mut reports = mgr.inner.unserved.lock().unwrap().take().unwrap();
        let mut caught_up = move || {
            let mut n = 0;
            while let Ok(report) = reports.try_recv() {
                assert!(matches!(report, BoxReport::Online { ref box_id } if box_id == "box-1"));
                n += 1;
            }
            n
        };

        let status = |status: &BoxOnlineStatus| serde_json::to_vec(status).unwrap();
        let online = status(&BoxOnlineStatus::Online {
            protocol_version: 1,
            firmware: None,
            imei: None,
            power_on: None,
            stm32_link_up: true,
            wasm_sha256: None,
        });
        let offline = status(&BoxOnlineStatus::Offline { reason: None });
        let telemetry = serde_json::to_vec(&BoxTelemetry {
            ts_unix: 0,
            fix: None,
            rsrp_dbm: None,
            operator: None,
            stm32_link_up: true,
            stm32_uptime_s: None,
            ribbon_pulled: false,
            active_curse_ids: Vec::new(),
        })
        .unwrap();
        let send = |channel, payload: &[u8]| mgr.handle_message(&topic_for("box-1", channel), payload, &events);

        // Every connection's status gets the curses, even one the server thought was up.
        send(BoxChannel::Status, &online);
        send(BoxChannel::Status, &online);
        assert_eq!(caught_up(), 2);
        // Telemetry from a Box known to be online changes nothing.
        send(BoxChannel::Telemetry, &telemetry);
        assert_eq!(caught_up(), 0);
        // The old connection's disconnect notice lands after the new one's status:
        // the next telemetry shows it's up, and it gets what it missed meanwhile.
        send(BoxChannel::Status, &offline);
        assert_eq!(caught_up(), 0);
        send(BoxChannel::Telemetry, &telemetry);
        send(BoxChannel::Telemetry, &telemetry);
        assert_eq!(caught_up(), 1);
    }

    #[tokio::test]
    async fn an_unanswered_command_leaves_no_waiter_and_a_dead_broker_shows() {
        let pool = crate::server::test_pool().await;
        let keys = BoxKeys::load(pool.clone()).await.unwrap();
        let key = BoxKey::generate().unwrap().0;
        keys.register("box-1", &key.public_key().to_string()).await.unwrap();
        let cfg = ServerConfig {
            mqtt_bind: "127.0.0.1:0".into(),
            ..ServerConfig::default()
        };
        let mgr = BoxManager::start(&cfg, pool, EventBus::new(), keys).unwrap();

        let minute = Duration::from_secs(60);
        let abandoned = tokio::time::timeout(
            Duration::from_millis(20),
            mgr.send_command("box-1", BoxCommand::Ping, minute),
        );
        assert!(abandoned.await.is_err());
        assert!(mgr.inner.pending_acks.lock().unwrap().is_empty());

        mgr.heard_from("box-1", 0, |_| {});
        assert!(mgr.list_boxes()[0].online && !mgr.stopped());
        mgr.broker_stopped();
        assert!(!mgr.list_boxes()[0].online && mgr.stopped());
    }

    #[tokio::test]
    async fn a_taken_mqtt_address_stops_the_server_from_starting() {
        let pool = crate::server::test_pool().await;
        let keys = BoxKeys::load(pool.clone()).await.unwrap();
        let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let cfg = ServerConfig {
            mqtt_bind: taken.local_addr().unwrap().to_string(),
            ..ServerConfig::default()
        };
        assert!(BoxManager::start(&cfg, pool, EventBus::new(), keys).is_err());
    }
}
