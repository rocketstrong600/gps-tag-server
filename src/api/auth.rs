use leptos::prelude::*;

use crate::models::Player;

#[cfg(feature = "ssr")]
use crate::{
    api::{comms, db, events, games::get_active_game_id, srv_cfg},
    models::ServerEvent,
    server::cookies,
};

#[cfg(feature = "ssr")]
const VERIFY_COOLDOWN_SECS: i64 = 30;
#[cfg(feature = "ssr")]
const VERIFY_CODE_TTL_SECS: i64 = 15 * 60;
#[cfg(feature = "ssr")]
const MAX_VERIFY_ATTEMPTS: i64 = 5;

#[cfg(feature = "ssr")]
fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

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
    player_name: String,
    phone_contact: String,
    pin: String,
) -> Result<Player, ServerFnError> {
    use argon2::{password_hash::PasswordHasher, Argon2};

    let clean_name = player_name.trim();
    let clean_phone = normalize_phone(&phone_contact);
    if clean_name.is_empty() || clean_name.len() > 40 {
        return Err(ServerFnError::new("Player name must be 1–40 characters"));
    }
    if clean_phone.len() < 6 || clean_phone.len() > 20 {
        return Err(ServerFnError::new("Enter a valid phone number"));
    }
    if pin.len() < 4 || pin.len() > 32 {
        return Err(ServerFnError::new("PIN must be 4–32 characters"));
    }

    let pin_hash = tokio::task::spawn_blocking(move || {
        Argon2::default()
            .hash_password(pin.as_bytes())
            .map(|h| h.to_string())
    })
    .await
    .map_err(|e| ServerFnError::new(format!("Password hashing task failed: {e}")))?
    .map_err(|e| ServerFnError::new(format!("Password hashing failed: {e}")))?;

    let pool = db()?;
    let now = unix_now();
    let conf_code = generate_conf_code();
    let expires_at = now + VERIFY_CODE_TTL_SECS;

    // Enforce registration only while the active game is in Setup (S3).
    let mut tx = pool.begin().await?;
    let active_setup_game: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM game_sessions WHERE is_active = 1 AND status = 'setup' LIMIT 1",
    )
    .fetch_optional(&mut *tx)
    .await?;
    let Some(game_id) = active_setup_game else {
        return Err(ServerFnError::new(
            "Registration is closed — this game is already underway or no game is open in Setup.",
        ));
    };

    let player: Player = sqlx::query_as::<_, Player>(
        "INSERT INTO players (
             game_id, player_name, phone_number, pin,
             confirmation_code, last_code_sent_at, code_expires_at, failed_verify_attempts
         )
         VALUES (?, ?, ?, ?, ?, ?, ?, 0)
         RETURNING id, game_id, team_id, player_name, phone_number, number_confirmed",
    )
    .bind(game_id)
    .bind(clean_name)
    .bind(&clean_phone)
    .bind(&pin_hash)
    .bind(&conf_code)
    .bind(now)
    .bind(expires_at)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;

    let player_id = player.id;
    dev_log_code(player_id, clean_name, &conf_code);
    let sms_body = format!("GPS Tag verification code: {conf_code}");
    if let Err(e) = comms()?
        .enqueue_verification_sms(player.game_id, player_id, &player.phone_number, &sms_body, expires_at)
        .await
    {
        eprintln!("Failed to enqueue verification SMS for player {player_id}: {e}");
    }

    create_player_session(&pool, player_id).await?;
    events()?.emit_admins(ServerEvent::RosterChanged {
        game_id: player.game_id,
    });

    Ok(player)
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

    let login_info: Option<(i64, String)> = sqlx::query_as(
        "SELECT id, pin
         FROM players
         WHERE game_id = ?
           AND (player_name = ? COLLATE NOCASE OR phone_number = ?)
         LIMIT 1",
    )
    .bind(get_active_game_id().await?)
    .bind(trimmed)
    .bind(&normalized_phone)
    .fetch_optional(&pool)
    .await?;

    if let Some((player_id, stored_hash)) = login_info {
        use argon2::{
            password_hash::{phc::PasswordHash, PasswordVerifier},
            Argon2,
        };

        let verified = tokio::task::spawn_blocking(move || {
            PasswordHash::new(&stored_hash)
                .ok()
                .is_some_and(|h| Argon2::default().verify_password(pin.as_bytes(), &h).is_ok())
        })
        .await
        .unwrap_or(false);

        if verified {
            create_player_session(&pool, player_id).await?;
            Ok(true)
        } else {
            Ok(false)
        }
    } else {
        Ok(false)
    }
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
    let now = unix_now();

    // Single conditional UPDATE eliminates concurrent number-change verification races.
    let updated = sqlx::query(
        "UPDATE players
         SET number_confirmed = 1, failed_verify_attempts = 0
         WHERE id = ?
           AND number_confirmed = 0
           AND confirmation_code = ?
           AND (code_expires_at = 0 OR code_expires_at >= ?)
           AND failed_verify_attempts < ?",
    )
    .bind(active_player.id)
    .bind(trimmed)
    .bind(now)
    .bind(MAX_VERIFY_ATTEMPTS)
    .execute(&pool)
    .await?
    .rows_affected();

    if updated == 1 {
        comms()?.cancel_player_verification_sms(active_player.id).await;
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
    .fetch_optional(&pool)
    .await?;

    if let Some((_, expires_at, attempts)) = state {
        if expires_at > 0 && now > expires_at {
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
    let clean_phone = normalize_phone(&phone_contact);
    if clean_phone.len() < 6 || clean_phone.len() > 20 {
        return Err(ServerFnError::new("Enter a valid phone number"));
    }

    let pool = db()?;
    let now = unix_now();
    let new_code = generate_conf_code();
    let expires_at = now + VERIFY_CODE_TTL_SECS;

    // Atomic cooldown + unconfirmed check prevents concurrent SMS spam or post-confirm overwrite.
    let rows = sqlx::query(
        "UPDATE players
         SET phone_number = ?, confirmation_code = ?,
             last_code_sent_at = ?, code_expires_at = ?, failed_verify_attempts = 0
         WHERE id = ?
           AND number_confirmed = 0
           AND last_code_sent_at <= ?",
    )
    .bind(&clean_phone)
    .bind(&new_code)
    .bind(now)
    .bind(expires_at)
    .bind(active_player.id)
    .bind(now - VERIFY_COOLDOWN_SECS)
    .execute(&pool)
    .await?
    .rows_affected();

    if rows == 0 {
        return Err(ServerFnError::new(format!(
            "Please wait up to {VERIFY_COOLDOWN_SECS}s before changing number or resending"
        )));
    }

    dev_log_code(active_player.id, &active_player.player_name, &new_code);
    let sms_body = format!("GPS Tag verification code: {new_code}");
    let _ = comms()?
        .enqueue_verification_sms(
            active_player.game_id,
            active_player.id,
            &clean_phone,
            &sms_body,
            expires_at,
        )
        .await;

    events()?.emit_admins(ServerEvent::RosterChanged {
        game_id: active_player.game_id,
    });

    Ok(())
}

/// Re-send a fresh SMS confirmation code (atomic 30-second cooldown, resets attempts/expiry).
#[server]
pub async fn resend_confirmation_code() -> Result<(), ServerFnError> {
    let active_player = require_player().await?;
    if active_player.number_confirmed {
        return Err(ServerFnError::new("Phone number is already confirmed"));
    }

    let pool = db()?;
    let now = unix_now();
    let new_code = generate_conf_code();
    let expires_at = now + VERIFY_CODE_TTL_SECS;

    let phone: Option<String> = sqlx::query_scalar(
        "UPDATE players
         SET confirmation_code = ?, last_code_sent_at = ?,
             code_expires_at = ?, failed_verify_attempts = 0
         WHERE id = ?
           AND number_confirmed = 0
           AND last_code_sent_at <= ?
         RETURNING phone_number",
    )
    .bind(&new_code)
    .bind(now)
    .bind(expires_at)
    .bind(active_player.id)
    .bind(now - VERIFY_COOLDOWN_SECS)
    .fetch_optional(&pool)
    .await?;

    let Some(phone) = phone else {
        let last_sent: Option<i64> =
            sqlx::query_scalar("SELECT last_code_sent_at FROM players WHERE id = ? LIMIT 1")
                .bind(active_player.id)
                .fetch_optional(&pool)
                .await?;
        let wait = last_sent
            .map(|ts| (ts + VERIFY_COOLDOWN_SECS - now).max(1))
            .unwrap_or(VERIFY_COOLDOWN_SECS);
        return Err(ServerFnError::new(format!(
            "Please wait {wait}s before requesting another code"
        )));
    };

    dev_log_code(active_player.id, &active_player.player_name, &new_code);
    let sms_body = format!("GPS Tag verification code: {new_code}");
    comms()?
        .enqueue_verification_sms(
            active_player.game_id,
            active_player.id,
            &phone,
            &sms_body,
            expires_at,
        )
        .await
        .map_err(ServerFnError::new)?;
    Ok(())
}

/// Gamemaster escape hatch: manually verify a player's phone if carrier SMS fails.
#[server]
pub async fn admin_verify_player(player_id: i64) -> Result<(), ServerFnError> {
    require_admin().await?;
    let pool = db()?;
    let game_id: Option<i64> = sqlx::query_scalar(
        "UPDATE players SET number_confirmed = 1, failed_verify_attempts = 0 WHERE id = ? RETURNING game_id",
    )
    .bind(player_id)
    .fetch_optional(&pool)
    .await?;

    let Some(game_id) = game_id else {
        return Err(ServerFnError::new("Player not found"));
    };

    comms()?.cancel_player_verification_sms(player_id).await;

    let bus = events()?;
    bus.emit_game(game_id, ServerEvent::RosterChanged { game_id });
    bus.emit_player(
        player_id,
        ServerEvent::GameChanged {
            game_id: Some(game_id),
        },
    );
    Ok(())
}

/// Gamemaster escape hatch: kick/delete a player from the game (cascades their session).
#[server]
pub async fn admin_kick_player(player_id: i64) -> Result<(), ServerFnError> {
    require_admin().await?;
    let pool = db()?;
    comms()?.cancel_player_verification_sms(player_id).await;
    let game_id: Option<i64> =
        sqlx::query_scalar("DELETE FROM players WHERE id = ? RETURNING game_id")
            .bind(player_id)
            .fetch_optional(&pool)
            .await?;

    let Some(game_id) = game_id else {
        return Err(ServerFnError::new("Player not found"));
    };

    let bus = events()?;
    bus.emit_game(game_id, ServerEvent::RosterChanged { game_id });
    bus.emit_all(ServerEvent::GameChanged {
        game_id: Some(game_id),
    });
    Ok(())
}

#[server]
pub async fn get_active_player() -> Result<Option<Player>, ServerFnError> {
    if let Some(token) = cookies::get_cookie(cookies::PLAYER_COOKIE).await? {
        let pool = db()?;
        let player = sqlx::query_as::<_, Player>(
            "SELECT p.id, p.game_id, p.team_id, p.player_name, p.phone_number, p.number_confirmed
             FROM auth_sessions s
             JOIN players p ON p.id = s.player_id
             WHERE s.token = ?
               AND s.is_admin = 0
               AND s.created_at > unixepoch() - ?
               AND p.game_id = ?
             LIMIT 1",
        )
        .bind(token)
        .bind(cookies::SESSION_MAX_AGE_SECS)
        .bind(get_active_game_id().await?)
        .fetch_optional(&pool)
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
    if let Some(token) = cookies::get_cookie(cookies::ADMIN_COOKIE).await? {
        let pool = db()?;
        let admin_session_exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM auth_sessions WHERE token = ? AND is_admin = 1 AND created_at > unixepoch() - ?)",
        )
        .bind(token)
        .bind(cookies::SESSION_MAX_AGE_SECS)
        .fetch_one(&pool)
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
    let stored_password = srv_cfg()?.admin_password;

    if stored_password == password {
        let pool = db()?;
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
