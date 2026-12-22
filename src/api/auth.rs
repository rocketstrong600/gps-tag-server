use leptos::prelude::*;

use crate::models::Player;

#[cfg(feature = "ssr")]
use crate::{
    api::{app_state, comms, db, events, games::get_active_game_id, srv_cfg},
    models::ServerEvent,
    server::{
        comms::{cancel_verification_tx, queue_verification_tx},
        cookies,
        login::{same_secret, Door},
        unix_now,
    },
};

#[cfg(feature = "ssr")]
const VERIFY_COOLDOWN_SECS: i64 = 30;
#[cfg(feature = "ssr")]
const VERIFY_CODE_TTL_SECS: i64 = 15 * 60;
#[cfg(feature = "ssr")]
const MAX_VERIFY_ATTEMPTS: i64 = 5;

/// Sign-ups one game takes in [`SIGNUP_WINDOW_SECS`].
#[cfg(feature = "ssr")]
const MAX_SIGNUPS_IN_WINDOW: i64 = 60;
#[cfg(feature = "ssr")]
const SIGNUP_WINDOW_SECS: i64 = 10 * 60;

#[cfg(feature = "ssr")]
fn generate_conf_code() -> String {
    let id = uuid::Uuid::new_v4();
    let n = u32::from_le_bytes(id.as_bytes()[0..4].try_into().unwrap()) % 1_000_000;
    format!("{n:06}")
}

#[cfg(feature = "ssr")]
fn normalize_phone(raw: &str) -> String {
    raw.trim()
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .collect()
}

#[cfg(feature = "ssr")]
pub(super) fn parse_phone(raw: &str) -> Result<String, ServerFnError> {
    let phone = normalize_phone(raw);
    let digits = phone.strip_prefix('+').unwrap_or(&phone);
    if (6..=20).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit()) {
        Ok(phone)
    } else {
        Err(ServerFnError::new("Enter a valid phone number"))
    }
}

#[cfg(feature = "ssr")]
fn dev_log_code(player_id: i64, player_name: &str, conf_code: &str) {
    if srv_cfg().is_ok_and(|c| c.effective_log_conf_codes()) {
        eprintln!("[dev] Player ({player_id}) {player_name} verification code: {conf_code}");
    }
}

#[cfg(feature = "ssr")]
pub async fn create_player_session(
    pool: &sqlx::SqlitePool,
    player_id: i64,
) -> Result<(), ServerFnError> {
    let token = uuid::Uuid::new_v4().to_string();
    sqlx::query("INSERT INTO auth_sessions (token, player_id) VALUES (?, ?)")
        .bind(&token)
        .bind(player_id)
        .execute(pool)
        .await?;
    cookies::set_cookie(cookies::PLAYER_COOKIE, token)?;
    Ok(())
}

#[server]
pub async fn create_player(
    game_id: i64,
    player_name: String,
    phone_contact: String,
    pin: String,
) -> Result<Player, ServerFnError> {
    let clean_name = player_name.trim();
    let clean_phone = parse_phone(&phone_contact)?;
    if clean_name.is_empty() || clean_name.chars().count() > 40 {
        return Err(ServerFnError::new("Player name must be 1–40 characters"));
    }
    // Phones show a number pad for it. Signing in still takes the letters an
    // older PIN may have.
    if !(4..=12).contains(&pin.len()) || !pin.bytes().all(|b| b.is_ascii_digit()) {
        return Err(ServerFnError::new("Choose a PIN of 4–12 digits"));
    }

    let pin_hash = app_state()?.logins.hash_pin(pin).await?;

    let pool = db()?;
    let (player, token, code) =
        register_player(&pool, game_id, clean_name, &clean_phone, &pin_hash).await?;
    comms()?.notify_changed();
    dev_log_code(player.id, clean_name, &code);
    cookies::set_cookie(cookies::PLAYER_COOKIE, token)?;
    events()?.emit_admins(ServerEvent::RosterChanged { game_id });
    Ok(player)
}

#[cfg(feature = "ssr")]
async fn register_player(
    pool: &sqlx::SqlitePool,
    game_id: i64,
    name: &str,
    phone: &str,
    pin_hash: &str,
) -> Result<(Player, String, String), ServerFnError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let now = unix_now();
    // Anyone who can open the page can sign up any number, and each one is a
    // text from the game's SIM.
    let recent: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM players WHERE game_id = ? AND last_code_sent_at > ?",
    )
    .bind(game_id)
    .bind(now - SIGNUP_WINDOW_SECS)
    .fetch_one(&mut *tx)
    .await?;
    if recent >= MAX_SIGNUPS_IN_WINDOW {
        return Err(ServerFnError::new(
            "A lot of players are signing up right now. Try again in a few minutes.",
        ));
    }
    let code = generate_conf_code();
    let player = sqlx::query_as::<_, Player>(
        "INSERT INTO players (
             game_id, player_name, phone_number, pin,
             confirmation_code, last_code_sent_at, code_expires_at
         )
         SELECT id, ?, ?, ?, ?, ?, ? FROM game_sessions
         WHERE id = ? AND is_active = 1 AND status = 'setup'
         RETURNING id, game_id, team_id, player_name, phone_number, number_confirmed",
    )
    .bind(name)
    .bind(phone)
    .bind(pin_hash)
    .bind(&code)
    .bind(now)
    .bind(now + VERIFY_CODE_TTL_SECS)
    .bind(game_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| {
        ServerFnError::new(
            "This game is no longer open for registration. Refresh to see the active game.",
        )
    })?;

    queue_verification_tx(&mut tx, player.id).await?;
    let token = uuid::Uuid::new_v4().to_string();
    sqlx::query("INSERT INTO auth_sessions (token, player_id) VALUES (?, ?)")
        .bind(&token)
        .bind(player.id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok((player, token, code))
}

/// Login as player with PIN; returns true if credentials matched.
#[server]
pub async fn player_login(identifier: String, pin: String) -> Result<bool, ServerFnError> {
    if pin.is_empty() || pin.len() > 64 {
        return Ok(false);
    }
    let pool = db()?;
    let trimmed = identifier.trim();
    let normalized_phone = normalize_phone(trimmed);

    let login_info: Option<(i64, String, bool)> = sqlx::query_as(
        "SELECT id, pin, phone_number = ?
         FROM players
         WHERE game_id = ?
           AND (player_name = ? COLLATE NOCASE OR phone_number = ?)
         LIMIT 1",
    )
    .bind(&normalized_phone)
    .bind(get_active_game_id().await?)
    .bind(trimmed)
    .bind(&normalized_phone)
    .fetch_optional(&pool)
    .await?;

    let Some((player_id, stored_hash, by_phone)) = login_info else {
        return Ok(false);
    };
    let door = if by_phone {
        Door::PlayerByPhone(player_id)
    } else {
        Door::PlayerByName(player_id)
    };
    let logins = app_state()?.logins;
    logins.knock(door)?;
    if !logins.check_pin(pin, stored_hash).await? {
        return Ok(false);
    }
    logins.opened(door);
    create_player_session(&pool, player_id).await?;
    Ok(true)
}

/// Logout as player
#[server]
pub async fn player_logout() -> Result<(), ServerFnError> {
    if let Some(token) = cookies::get_cookie(cookies::PLAYER_COOKIE).await? {
        let pool = db()?;
        sqlx::query("DELETE FROM auth_sessions WHERE token = ? AND is_admin = 0")
            .bind(token)
            .execute(&pool)
            .await?;
        cookies::clear_cookie(cookies::PLAYER_COOKIE)?;
    }
    Ok(())
}

/// Atomically confirms a player's phone number against the current unexpired code.
#[server]
pub async fn confirm_player_phone(code: String) -> Result<bool, ServerFnError> {
    let active_player = require_player().await?;
    let trimmed = code.trim();
    if trimmed.is_empty() {
        return Ok(false);
    }

    let pool = db()?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let now = unix_now();

    // Single conditional UPDATE eliminates concurrent number-change verification races.
    let updated = sqlx::query(
        "UPDATE players
         SET number_confirmed = 1, failed_verify_attempts = 0, confirmation_code = ''
         WHERE id = ?
           AND number_confirmed = 0
           AND confirmation_code = ?
           AND (code_expires_at = 0 OR code_expires_at > ?)
           AND failed_verify_attempts < ?",
    )
    .bind(active_player.id)
    .bind(trimmed)
    .bind(now)
    .bind(MAX_VERIFY_ATTEMPTS)
    .execute(&mut *tx)
    .await?
    .rows_affected();

    if updated == 1 {
        cancel_verification_tx(&mut tx, active_player.id).await?;
        tx.commit().await?;
        comms()?.notify_changed();
        events()?.emit_game(
            active_player.game_id,
            ServerEvent::RosterChanged {
                game_id: active_player.game_id,
            },
        );
        return Ok(true);
    }

    // Increment failed attempt counter and give a clear message if expired or locked out.
    let state: Option<(bool, i64, i64)> = sqlx::query_as(
        "UPDATE players
         SET failed_verify_attempts = failed_verify_attempts + 1
         WHERE id = ? AND number_confirmed = 0
         RETURNING number_confirmed, code_expires_at, failed_verify_attempts",
    )
    .bind(active_player.id)
    .fetch_optional(&mut *tx)
    .await?;

    tx.commit().await?;
    if let Some((_, expires_at, attempts)) = state {
        if expires_at > 0 && now >= expires_at {
            return Err(ServerFnError::new(
                "Confirmation code expired — tap Resend Code for a new one",
            ));
        }
        if attempts >= MAX_VERIFY_ATTEMPTS {
            return Err(ServerFnError::new(
                "Too many incorrect attempts — tap Resend Code for a fresh code",
            ));
        }
    }

    Ok(false)
}

/// Change Number option on activation failure if number is wrong.
/// Enforces cooldown, rotates the confirmation code, and queues a new verification SMS.
#[server]
pub async fn change_number(phone_contact: String) -> Result<(), ServerFnError> {
    let active_player = require_player().await?;
    if active_player.number_confirmed {
        return Err(ServerFnError::new("Phone number is already confirmed"));
    }
    let clean_phone = parse_phone(&phone_contact)?;

    rotate_code(&active_player, Some(&clean_phone)).await?;
    events()?.emit_admins(ServerEvent::RosterChanged {
        game_id: active_player.game_id,
    });
    Ok(())
}

/// Re-send a fresh SMS confirmation code (atomic 30-second cooldown, resets attempts/expiry).
#[server]
pub async fn resend_confirmation_code() -> Result<(), ServerFnError> {
    let player = require_player().await?;
    if player.number_confirmed {
        return Err(ServerFnError::new("Phone number is already confirmed"));
    }
    rotate_code(&player, None).await
}

#[cfg(feature = "ssr")]
async fn rotate_code(player: &Player, phone: Option<&str>) -> Result<(), ServerFnError> {
    let pool = db()?;
    let code = replace_verification(&pool, player.id, phone).await?;
    comms()?.notify_changed();
    dev_log_code(player.id, &player.player_name, &code);
    Ok(())
}

#[cfg(feature = "ssr")]
async fn replace_verification(
    pool: &sqlx::SqlitePool,
    player_id: i64,
    phone: Option<&str>,
) -> Result<String, ServerFnError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let now = unix_now();
    let code = generate_conf_code();
    let updated = sqlx::query(
        "UPDATE players
         SET phone_number = COALESCE(?, phone_number), confirmation_code = ?,
             last_code_sent_at = ?, code_expires_at = ?, failed_verify_attempts = 0
         WHERE id = ? AND number_confirmed = 0 AND last_code_sent_at <= ?",
    )
    .bind(phone)
    .bind(&code)
    .bind(now)
    .bind(now + VERIFY_CODE_TTL_SECS)
    .bind(player_id)
    .bind(now - VERIFY_COOLDOWN_SECS)
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() == 0 {
        let last_sent: Option<i64> = sqlx::query_scalar(
            "SELECT last_code_sent_at FROM players WHERE id = ? AND number_confirmed = 0",
        )
        .bind(player_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(last_sent) = last_sent else {
            return Err(ServerFnError::new("Verification is no longer required"));
        };
        let wait = (last_sent + VERIFY_COOLDOWN_SECS - now).max(1);
        return Err(ServerFnError::new(format!(
            "Please wait {wait}s before requesting another code"
        )));
    }
    queue_verification_tx(&mut tx, player_id).await?;
    tx.commit().await?;
    Ok(code)
}

/// Gamemaster escape hatch: manually verify a player's phone if carrier SMS fails.
#[server]
pub async fn admin_verify_player(player_id: i64) -> Result<(), ServerFnError> {
    require_admin().await?;
    let pool = db()?;
    let mut tx = pool.begin().await?;
    let game_id: Option<i64> = sqlx::query_scalar(
        "UPDATE players SET number_confirmed = 1, failed_verify_attempts = 0, confirmation_code = '' WHERE id = ? RETURNING game_id",
    )
    .bind(player_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some(game_id) = game_id else {
        return Err(ServerFnError::new("Player not found"));
    };

    cancel_verification_tx(&mut tx, player_id).await?;
    tx.commit().await?;
    comms()?.notify_changed();

    let bus = events()?;
    bus.emit_game(game_id, ServerEvent::RosterChanged { game_id });
    bus.emit_player(player_id, ServerEvent::PlayerChanged);
    Ok(())
}

/// Gamemaster escape hatch: kick/delete a player from the game (cascades their session).
#[server]
pub async fn admin_kick_player(player_id: i64) -> Result<(), ServerFnError> {
    require_admin().await?;
    let mut tx = db()?.begin_with("BEGIN IMMEDIATE").await?;
    // Deleting a player also deletes their verification jobs via ON DELETE CASCADE.
    let game_id: Option<i64> =
        sqlx::query_scalar("DELETE FROM players WHERE id = ? RETURNING game_id")
            .bind(player_id)
            .fetch_optional(&mut *tx)
            .await?;

    let Some(game_id) = game_id else {
        return Err(ServerFnError::new("Player not found"));
    };

    crate::api::teams::ensure_holder_tx(&mut tx, game_id).await?;
    tx.commit().await?;
    comms()?.notify_changed();
    let bus = events()?;
    bus.emit_game(game_id, ServerEvent::RosterChanged { game_id });
    // The deleted session can no longer match a player-scoped audience.
    bus.emit_all(ServerEvent::PlayerChanged);
    Ok(())
}

#[server]
pub async fn get_active_player() -> Result<Option<Player>, ServerFnError> {
    active_player_on(&db()?).await
}

#[cfg(feature = "ssr")]
pub(crate) async fn active_player_on<'e>(
    conn: impl sqlx::Executor<'e, Database = sqlx::Sqlite>,
) -> Result<Option<Player>, ServerFnError> {
    if let Some(token) = cookies::get_cookie(cookies::PLAYER_COOKIE).await? {
        let player = sqlx::query_as::<_, Player>(
            "SELECT p.id, p.game_id, p.team_id, p.player_name, p.phone_number, p.number_confirmed
             FROM auth_sessions s
             JOIN players p ON p.id = s.player_id
             WHERE s.token = ?
               AND s.is_admin = 0
               AND s.created_at > unixepoch() - ?
               AND p.game_id = (SELECT id FROM game_sessions WHERE is_active = 1)
             LIMIT 1",
        )
        .bind(token)
        .bind(cookies::SESSION_MAX_AGE_SECS)
        .fetch_optional(conn)
        .await?;
        Ok(player)
    } else {
        Ok(None)
    }
}

#[cfg(feature = "ssr")]
pub async fn require_player() -> Result<Player, ServerFnError> {
    if let Some(player) = get_active_player().await? {
        Ok(player)
    } else {
        Err(ServerFnError::new("Unauthorized"))
    }
}

#[cfg(feature = "ssr")]
pub async fn require_confirmed_player() -> Result<Player, ServerFnError> {
    let player = require_player().await?;
    if player.number_confirmed {
        Ok(player)
    } else {
        Err(ServerFnError::new("Phone number not confirmed"))
    }
}

#[server]
pub async fn is_admin() -> Result<bool, ServerFnError> {
    is_admin_on(&db()?).await
}

#[cfg(feature = "ssr")]
pub(crate) async fn is_admin_on<'e>(
    conn: impl sqlx::Executor<'e, Database = sqlx::Sqlite>,
) -> Result<bool, ServerFnError> {
    if let Some(token) = cookies::get_cookie(cookies::ADMIN_COOKIE).await? {
        let admin_session_exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM auth_sessions WHERE token = ? AND is_admin = 1 AND created_at > unixepoch() - ?)",
        )
        .bind(token)
        .bind(cookies::SESSION_MAX_AGE_SECS)
        .fetch_one(conn)
        .await?;
        Ok(admin_session_exists)
    } else {
        Ok(false)
    }
}

#[cfg(feature = "ssr")]
pub async fn require_admin() -> Result<(), ServerFnError> {
    if is_admin().await? {
        Ok(())
    } else {
        Err(ServerFnError::new("Unauthorized"))
    }
}

/// Login as admin (gamemaster) with password; returns true if password was correct.
#[server]
pub async fn admin_login(password: String) -> Result<bool, ServerFnError> {
    let state = app_state()?;
    state.logins.knock(Door::Gamemaster)?;
    if same_secret(&state.server_config.admin_password, &password) {
        state.logins.opened(Door::Gamemaster);
        let pool = state.pool;
        let token = uuid::Uuid::new_v4().to_string();
        sqlx::query("INSERT INTO auth_sessions (token, player_id, is_admin) VALUES (?, NULL, 1)")
            .bind(&token)
            .execute(&pool)
            .await?;
        cookies::set_cookie(cookies::ADMIN_COOKIE, token)?;
        Ok(true)
    } else {
        Ok(false)
    }
}

/// Logout as admin
#[server]
pub async fn admin_logout() -> Result<(), ServerFnError> {
    if let Some(token) = cookies::get_cookie(cookies::ADMIN_COOKIE).await? {
        let pool = db()?;
        sqlx::query("DELETE FROM auth_sessions WHERE token = ? AND is_admin = 1")
            .bind(token)
            .execute(&pool)
            .await?;
        cookies::clear_cookie(cookies::ADMIN_COOKIE)?;
    }
    Ok(())
}

#[cfg(all(test, feature = "ssr"))]
mod tests {
    use super::*;

    async fn setup() -> sqlx::SqlitePool {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::migrate!().run(&pool).await.unwrap();
        sqlx::query(
            "INSERT INTO game_sessions (id, game_name, is_active, spectator_code, claim_code)
                     VALUES (1, 'Old', 0, 'A', 'X'), (2, 'New', 1, 'B', 'Y')",
        )
        .execute(&pool)
        .await
        .unwrap();
        pool
    }

    #[tokio::test]
    async fn signup_is_bound_to_the_displayed_setup_game() {
        let pool = setup().await;
        assert!(register_player(&pool, 1, "Alex", "0412345678", "hash")
            .await
            .is_err());
        sqlx::query("UPDATE game_sessions SET status = 'running' WHERE id = 2")
            .execute(&pool)
            .await
            .unwrap();
        assert!(register_player(&pool, 2, "Alex", "0412345678", "hash")
            .await
            .is_err());
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM players")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(count, 0);
    }

    #[tokio::test]
    async fn failed_sms_enqueue_rolls_back_registration_and_number_change() {
        let pool = setup().await;
        let (player, _, code) = register_player(&pool, 2, "Alex", "0412345678", "hash")
            .await
            .unwrap();
        sqlx::query("UPDATE players SET last_code_sent_at = 0")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            "CREATE TRIGGER fail_sms BEFORE INSERT ON comms_queue
                     BEGIN SELECT RAISE(ABORT, 'test queue failure'); END",
        )
        .execute(&pool)
        .await
        .unwrap();
        assert!(register_player(&pool, 2, "Sam", "0400000001", "hash")
            .await
            .is_err());
        assert!(replace_verification(&pool, player.id, Some("0400000002"))
            .await
            .is_err());
        let players: Vec<(String, String, i64)> = sqlx::query_as(
            "SELECT phone_number, confirmation_code, last_code_sent_at FROM players",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(players, vec![(player.phone_number, code, 0)]);
        let statuses: Vec<String> = sqlx::query_scalar("SELECT status FROM comms_queue")
            .fetch_all(&pool)
            .await
            .unwrap();
        assert_eq!(statuses, vec!["pending"]);
    }

    #[test]
    fn phone_syntax_rejects_non_dialable_input() {
        assert_eq!(parse_phone("+61 412-345-678").unwrap(), "+61412345678");
        assert_eq!(parse_phone("0412 345 678").unwrap(), "0412345678");
        for phone in ["abcdef", "123+4567", "++1234567", "041234;5678", "+12345"] {
            assert!(parse_phone(phone).is_err());
        }
    }
}
