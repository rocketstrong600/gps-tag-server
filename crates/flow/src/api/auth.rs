//! Signing up, confirming a phone number and signing in, for players and the
//! Gamemaster.
use leptos::prelude::*;

use crate::model::Player;

#[cfg(feature = "ssr")]
use rand::Rng;

#[cfg(feature = "ssr")]
use super::games::get_active_game_id;
#[cfg(feature = "ssr")]
use crate::{
    events::FlowEvent,
    server::{
        cookies, flow, invites,
        login::{same_secret, Door},
        rules::After,
        unix_now, Flow,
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
    format!("{:06}", rand::rng().random_range(..1_000_000u32))
}

#[cfg(feature = "ssr")]
fn normalize_phone(raw: &str) -> String {
    raw.trim()
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .collect()
}

#[cfg(feature = "ssr")]
pub fn parse_phone(raw: &str) -> Result<String, ServerFnError> {
    let phone = normalize_phone(raw);
    let digits = phone.strip_prefix('+').unwrap_or(&phone);
    if (6..=20).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit()) {
        Ok(phone)
    } else {
        Err(ServerFnError::new("Enter a valid phone number"))
    }
}

#[cfg(feature = "ssr")]
fn dev_log_code(flow: &Flow, player_id: i64, player_name: &str, conf_code: &str) {
    if flow.config.log_codes {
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

    let flow = flow()?;
    // Before the work of a hash, which anyone could otherwise ask for.
    let invite = cookies::get_cookie(cookies::INVITE_COOKIE).await?.unwrap_or_default();
    if !invites::is_to(&flow.pool, game_id, &invite).await? {
        return Err(ServerFnError::new("You need the game’s invite to sign up. Ask the Gamemaster for the link."));
    }
    let pin_hash = flow.logins.hash_pin(pin).await?;
    let (player, token, code, after) =
        register_player(&flow, game_id, &invite, clean_name, &clean_phone, &pin_hash).await?;
    after(&flow);
    dev_log_code(&flow, player.id, clean_name, &code);
    cookies::set_cookie(cookies::PLAYER_COOKIE, token)?;
    flow.events.emit_admins(FlowEvent::RosterChanged { game_id });
    Ok(player)
}

#[cfg(feature = "ssr")]
async fn register_player(
    flow: &Flow,
    game_id: i64,
    invite: &str,
    name: &str,
    phone: &str,
    pin_hash: &str,
) -> Result<(Player, String, String, After), ServerFnError> {
    let mut tx = flow.pool.begin_with("BEGIN IMMEDIATE").await?;
    let now = unix_now();
    // Anyone with the invite can sign up any number, and each one is sent a code.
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
         WHERE id = ? AND invite_code = ? AND is_active = 1 AND status = 'setup'
         RETURNING id, game_id, team_id, player_name, phone_number, number_confirmed",
    )
    .bind(name)
    .bind(phone)
    .bind(pin_hash)
    .bind(&code)
    .bind(now)
    .bind(now + VERIFY_CODE_TTL_SECS)
    .bind(game_id)
    .bind(invite)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| {
        ServerFnError::new(
            "This game is no longer open for registration. Refresh to see the active game.",
        )
    })?;

    let after = flow.rules.send_code(&mut tx, player.id).await?;
    let token = uuid::Uuid::new_v4().to_string();
    sqlx::query("INSERT INTO auth_sessions (token, player_id) VALUES (?, ?)")
        .bind(&token)
        .bind(player.id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok((player, token, code, after))
}

/// Login as player with PIN; returns true if credentials matched.
#[server]
pub async fn player_login(identifier: String, pin: String) -> Result<bool, ServerFnError> {
    if pin.is_empty() || pin.len() > 64 {
        return Ok(false);
    }
    let Flow { pool, logins, .. } = flow()?;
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
        sqlx::query("DELETE FROM auth_sessions WHERE token = ? AND is_admin = 0")
            .bind(token)
            .execute(&flow()?.pool)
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

    let flow = flow()?;
    let mut tx = flow.pool.begin_with("BEGIN IMMEDIATE").await?;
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
        let after = flow.rules.drop_code(&mut tx, active_player.id).await?;
        tx.commit().await?;
        after(&flow);
        flow.events.emit_game(
            active_player.game_id,
            FlowEvent::RosterChanged {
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

    let flow = flow()?;
    rotate_code(&flow, &active_player, Some(&clean_phone)).await?;
    flow.events.emit_admins(FlowEvent::RosterChanged {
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
    rotate_code(&flow()?, &player, None).await
}

#[cfg(feature = "ssr")]
async fn rotate_code(flow: &Flow, player: &Player, phone: Option<&str>) -> Result<(), ServerFnError> {
    let (code, after) = replace_verification(flow, player.id, phone).await?;
    after(flow);
    dev_log_code(flow, player.id, &player.player_name, &code);
    Ok(())
}

#[cfg(feature = "ssr")]
async fn replace_verification(
    flow: &Flow,
    player_id: i64,
    phone: Option<&str>,
) -> Result<(String, After), ServerFnError> {
    let mut tx = flow.pool.begin_with("BEGIN IMMEDIATE").await?;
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
    let after = flow.rules.send_code(&mut tx, player_id).await?;
    tx.commit().await?;
    Ok((code, after))
}

/// Gamemaster escape hatch: manually verify a player's phone if carrier SMS fails.
#[server]
pub async fn admin_verify_player(player_id: i64) -> Result<(), ServerFnError> {
    require_admin().await?;
    let flow = flow()?;
    let mut tx = flow.pool.begin().await?;
    let game_id: Option<i64> = sqlx::query_scalar(
        "UPDATE players SET number_confirmed = 1, failed_verify_attempts = 0, confirmation_code = '' WHERE id = ? RETURNING game_id",
    )
    .bind(player_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some(game_id) = game_id else {
        return Err(ServerFnError::new("Player not found"));
    };

    let after = flow.rules.drop_code(&mut tx, player_id).await?;
    tx.commit().await?;
    after(&flow);

    let bus = &flow.events;
    bus.emit_game(game_id, FlowEvent::RosterChanged { game_id });
    bus.emit_player(player_id, FlowEvent::PlayerChanged);
    Ok(())
}

/// Gamemaster escape hatch: kick/delete a player from the game (cascades their session).
#[server]
pub async fn admin_kick_player(player_id: i64) -> Result<(), ServerFnError> {
    require_admin().await?;
    let flow = flow()?;
    let mut tx = flow.pool.begin_with("BEGIN IMMEDIATE").await?;
    let after = flow.rules.drop_code(&mut tx, player_id).await?;
    let game_id: Option<i64> =
        sqlx::query_scalar("DELETE FROM players WHERE id = ? RETURNING game_id")
            .bind(player_id)
            .fetch_optional(&mut *tx)
            .await?;

    let Some(game_id) = game_id else {
        return Err(ServerFnError::new("Player not found"));
    };

    flow.rules.check_teams(&mut tx, game_id).await?;
    tx.commit().await?;
    after(&flow);
    let bus = &flow.events;
    bus.emit_game(game_id, FlowEvent::RosterChanged { game_id });
    // The deleted session can no longer match a player-scoped audience.
    bus.emit_all(FlowEvent::PlayerChanged);
    Ok(())
}

#[server]
pub async fn get_active_player() -> Result<Option<Player>, ServerFnError> {
    active_player_on(&flow()?.pool).await
}

#[cfg(feature = "ssr")]
pub async fn active_player_on<'e>(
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

/// Where the player asking sits: the session that acts, and its team.
#[cfg(feature = "ssr")]
pub struct Seat {
    pub token: String,
    pub game: i64,
    pub team: i64,
}

/// The seat of a confirmed player on a team, who may act for it.
#[cfg(feature = "ssr")]
pub async fn seat() -> Result<Seat, ServerFnError> {
    let unauthorized = || ServerFnError::new("Unauthorized");
    let token = cookies::get_cookie(cookies::PLAYER_COOKIE).await?.ok_or_else(unauthorized)?;
    let player = require_confirmed_player().await?;
    let team = player
        .team_id
        .ok_or_else(|| ServerFnError::new("You're not on a team yet"))?;
    Ok(Seat { token, game: player.game_id, team })
}

#[server]
pub async fn is_admin() -> Result<bool, ServerFnError> {
    is_admin_on(&flow()?.pool).await
}

#[cfg(feature = "ssr")]
pub async fn is_admin_on<'e>(
    conn: impl sqlx::Executor<'e, Database = sqlx::Sqlite>,
) -> Result<bool, ServerFnError> {
    match cookies::get_cookie(cookies::ADMIN_COOKIE).await? {
        Some(token) => Ok(cookies::is_admin_session(conn, &token).await?),
        None => Ok(false),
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
    let flow = flow()?;
    flow.logins.knock(Door::Gamemaster)?;
    if same_secret(&flow.config.admin_password, &password) {
        flow.logins.opened(Door::Gamemaster);
        let token = uuid::Uuid::new_v4().to_string();
        sqlx::query("INSERT INTO auth_sessions (token, player_id, is_admin) VALUES (?, NULL, 1)")
            .bind(&token)
            .execute(&flow.pool)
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
        sqlx::query("DELETE FROM auth_sessions WHERE token = ? AND is_admin = 1")
            .bind(token)
            .execute(&flow()?.pool)
            .await?;
        cookies::clear_cookie(cookies::ADMIN_COOKIE)?;
    }
    Ok(())
}

#[cfg(all(test, feature = "ssr"))]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;
    use crate::server::{
        rules::{nothing, Tx},
        tests::test_flow,
        Rules,
    };

    /// Sends codes until its phone breaks.
    #[derive(Default)]
    struct Phone {
        broken: AtomicBool,
    }

    #[async_trait::async_trait]
    impl Rules for std::sync::Arc<Phone> {
        async fn send_code(&self, tx: &mut Tx, player: i64) -> Result<After, ServerFnError> {
            if self.broken.load(Ordering::Relaxed) {
                return Err(ServerFnError::new("test queue failure"));
            }
            sqlx::query("INSERT INTO sent (player) VALUES (?)").bind(player).execute(&mut **tx).await?;
            Ok(nothing())
        }
    }

    async fn setup() -> (Flow, std::sync::Arc<Phone>) {
        let phone = std::sync::Arc::new(Phone::default());
        let flow = test_flow(phone.clone()).await;
        sqlx::raw_sql(
            "INSERT INTO game_sessions (id, game_name, is_active, spectator_code)
                     VALUES (1, 'Old', 0, 'A'), (2, 'New', 1, 'B');
             CREATE TABLE sent (player INTEGER);",
        )
        .execute(&flow.pool)
        .await
        .unwrap();
        (flow, phone)
    }

    #[tokio::test]
    async fn signup_is_bound_to_the_displayed_setup_game() {
        let (flow, _) = setup().await;
        assert!(register_player(&flow, 1, "", "Alex", "0412345678", "hash")
            .await
            .is_err());
        // The Gamemaster replaced the invite in the meantime.
        assert!(register_player(&flow, 2, "OLD", "Alex", "0412345678", "hash")
            .await
            .is_err());
        sqlx::query("UPDATE game_sessions SET status = 'running' WHERE id = 2")
            .execute(&flow.pool)
            .await
            .unwrap();
        assert!(register_player(&flow, 2, "", "Alex", "0412345678", "hash")
            .await
            .is_err());
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM players")
            .fetch_one(&flow.pool)
            .await
            .unwrap();
        assert_eq!(count, 0);
    }

    #[tokio::test]
    async fn a_code_that_cannot_be_sent_rolls_back_registration_and_number_change() {
        let (flow, phone) = setup().await;
        let (player, _, code, _) = register_player(&flow, 2, "", "Alex", "0412345678", "hash")
            .await
            .unwrap();
        sqlx::query("UPDATE players SET last_code_sent_at = 0")
            .execute(&flow.pool)
            .await
            .unwrap();
        phone.broken.store(true, Ordering::Relaxed);
        assert!(register_player(&flow, 2, "", "Sam", "0400000001", "hash")
            .await
            .is_err());
        assert!(replace_verification(&flow, player.id, Some("0400000002"))
            .await
            .is_err());
        let players: Vec<(String, String, i64)> = sqlx::query_as(
            "SELECT phone_number, confirmation_code, last_code_sent_at FROM players",
        )
        .fetch_all(&flow.pool)
        .await
        .unwrap();
        assert_eq!(players, vec![(player.phone_number, code, 0)]);
        let sent: Vec<i64> = sqlx::query_scalar("SELECT player FROM sent").fetch_all(&flow.pool).await.unwrap();
        assert_eq!(sent, vec![player.id]);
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
