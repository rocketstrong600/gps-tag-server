//! A photo of each team, for everyone playing to know each other by. Spectators
//! and the public don't get them, as a spectator link can end up with anyone.
//! Keep them out of the submission, evidence sharing and Decision Model paths.
use axum::{
    body::Bytes,
    extract::{DefaultBodyLimit, FromRef, Path, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Router,
};
use axum_extra::extract::CookieJar;
use image::{codecs::jpeg::JpegEncoder, ImageFormat, ImageReader, Limits};
use sqlx::{QueryBuilder, SqlitePool};

use super::{
    cookies::{is_admin_session, ADMIN_COOKIE, PLAYER_COOKIE, SESSION_MAX_AGE_SECS},
    Flow,
};
use crate::{
    events::FlowEvent,
    model::{TEAM_PHOTO_MAX_BYTES, TEAM_PHOTO_MAX_EDGE},
};

pub fn routes<S: Clone + Send + Sync + 'static>() -> Router<S>
where
    Flow: FromRef<S>,
{
    Router::new()
        .route(
            "/api/team-photo/{game}/{team}/{version}",
            get(full).put(save).layer(DefaultBodyLimit::max(TEAM_PHOTO_MAX_BYTES)),
        )
        .route("/api/team-photo/{game}/{team}/{version}/small", get(small))
}

/// How every JPEG file begins.
const JPEG: [u8; 3] = [0xff, 0xd8, 0xff];

type Refusal = (StatusCode, &'static str);

fn internal(error: sqlx::Error) -> Refusal {
    eprintln!("Team photo storage error: {error}");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        "Couldn't access the team photo.",
    )
}

async fn save(
    State(flow): State<Flow>,
    jar: CookieJar,
    Path((game, team, version)): Path<(i64, i64, i64)>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Result<StatusCode, Refusal> {
    let session = jar
        .get(PLAYER_COOKIE)
        .ok_or((StatusCode::UNAUTHORIZED, "Sign in again."))?;
    let mime = headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or_default();
    let jpeg = mime.split(';').next().is_some_and(|m| m.trim().eq_ignore_ascii_case("image/jpeg"));
    if !jpeg || !bytes.starts_with(&JPEG) {
        return Err((
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "Take a new photo and try again.",
        ));
    }
    // Check before decoding, then check again in the write after the work.
    if !eligible(&flow.pool, session.value(), game, team, version)
        .await
        .map_err(internal)?
    {
        return Err(CHANGED);
    }
    let input = bytes.clone();
    let bubble = tokio::task::spawn_blocking(move || thumbnail(&input))
        .await
        .map_err(|_| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Couldn't resize the photo.",
            )
        })?
        .map_err(|_| {
            (
                StatusCode::BAD_REQUEST,
                "Couldn't read the photo. Please retake it.",
            )
        })?;
    if !store(
        &flow.pool,
        session.value(),
        game,
        team,
        version,
        &bytes,
        &bubble,
    )
    .await
    .map_err(internal)?
    {
        return Err(CHANGED);
    }
    flow.events.emit_game(game, FlowEvent::RosterChanged { game_id: game });
    Ok(StatusCode::NO_CONTENT)
}

const CHANGED: Refusal = (
    StatusCode::CONFLICT,
    "The game, team or photo changed. Close the camera and check the lobby.",
);

/// Big enough to be sharp beside a team's name, without the download of the full one.
fn thumbnail(jpeg: &[u8]) -> image::ImageResult<Vec<u8>> {
    let mut reader = ImageReader::with_format(std::io::Cursor::new(jpeg), ImageFormat::Jpeg);
    let mut limits = Limits::default();
    limits.max_image_width = Some(TEAM_PHOTO_MAX_EDGE);
    limits.max_image_height = Some(TEAM_PHOTO_MAX_EDGE);
    reader.limits(limits);
    let small = reader.decode()?.thumbnail(256, 256);
    let mut bytes = Vec::new();
    JpegEncoder::new_with_quality(&mut bytes, 70).encode_image(&small)?;
    Ok(bytes)
}

async fn eligible<'e>(
    conn: impl sqlx::Executor<'e, Database = sqlx::Sqlite>,
    session: &str,
    game: i64,
    team: i64,
    version: i64,
) -> sqlx::Result<bool> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM auth_sessions s
         JOIN players p ON p.id = s.player_id
         JOIN game_sessions g ON g.id = p.game_id
         JOIN teams t ON t.id = p.team_id AND t.game_id = g.id
         WHERE s.token = ? AND NOT s.is_admin AND s.created_at > unixepoch() - ?
           AND p.number_confirmed AND g.id = ? AND g.is_active AND g.status = 'setup'
           AND t.id = ? AND t.photo_version = ?)",
    )
    .bind(session)
    .bind(SESSION_MAX_AGE_SECS)
    .bind(game)
    .bind(team)
    .bind(version)
    .fetch_one(conn)
    .await
}

// A late upload can't replace another teammate's photo or change the
// start-of-game look. Both sizes change together.
async fn store(
    pool: &SqlitePool,
    session: &str,
    game: i64,
    team: i64,
    version: i64,
    jpeg: &[u8],
    bubble: &[u8],
) -> sqlx::Result<bool> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    if !eligible(&mut *tx, session, game, team, version).await? {
        return Ok(false);
    }
    sqlx::query(
        "UPDATE teams SET photo_jpeg = ?, photo_bubble = ?, photo_version = photo_version + 1 WHERE id = ?",
    )
    .bind(jpeg)
    .bind(bubble)
    .bind(team)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(true)
}

/// The Gamemaster and everyone playing `game` may see its teams.
async fn may_see(pool: &SqlitePool, jar: &CookieJar, game: i64) -> sqlx::Result<bool> {
    if let Some(session) = jar.get(ADMIN_COOKIE) {
        if is_admin_session(pool, session.value()).await? {
            return Ok(true);
        }
    }
    let Some(session) = jar.get(PLAYER_COOKIE) else { return Ok(false) };
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM auth_sessions s JOIN players p ON p.id = s.player_id
         WHERE s.token = ? AND NOT s.is_admin AND s.created_at > unixepoch() - ?
           AND p.number_confirmed AND p.game_id = ?)",
    )
    .bind(session.value())
    .bind(SESSION_MAX_AGE_SECS)
    .bind(game)
    .fetch_one(pool)
    .await
}

async fn full(flow: State<Flow>, jar: CookieJar, path: Path<(i64, i64, i64)>) -> Result<Response, Refusal> {
    photo(flow, jar, path, "photo_jpeg").await
}

async fn small(flow: State<Flow>, jar: CookieJar, path: Path<(i64, i64, i64)>) -> Result<Response, Refusal> {
    photo(flow, jar, path, "photo_bubble").await
}

async fn photo(
    State(flow): State<Flow>,
    jar: CookieJar,
    Path((game, team, version)): Path<(i64, i64, i64)>,
    size: &'static str,
) -> Result<Response, Refusal> {
    let missing = (StatusCode::NOT_FOUND, "Photo unavailable.");
    if !may_see(&flow.pool, &jar, game).await.map_err(internal)? {
        return Err(missing);
    }
    let jpeg: Vec<u8> = QueryBuilder::new("SELECT ")
        .push(size)
        .push(" FROM teams WHERE ")
        .push(size)
        .push(" IS NOT NULL AND game_id = ")
        .push_bind(game)
        .push(" AND id = ")
        .push_bind(team)
        .push(" AND photo_version = ")
        .push_bind(version)
        .build_query_scalar()
        .fetch_optional(&flow.pool)
        .await
        .map_err(internal)?
        .ok_or(missing)?;
    Ok((
        [
            (header::CONTENT_TYPE, "image/jpeg"),
            // A new photo has a new address, so a phone only downloads each once.
            (header::CACHE_CONTROL, "private, max-age=604800, immutable"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        jpeg,
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::{
        games::game_on,
        teams::auto_assign_teams_tx,
        tests::{test_flow, Plain},
    };

    #[tokio::test]
    async fn setup_changes_clear_photos_and_invalidate_pending_uploads_only_until_start() {
        let pool = test_flow(Plain).await.pool;
        sqlx::raw_sql(
            "INSERT INTO game_sessions (id, game_name, is_active, team_alloc_rule, spectator_code)
                VALUES (1,'G',1,'auto','S');
             INSERT INTO teams (id, game_id, team_name) VALUES (1,1,'Red'), (2,1,'Blue');
             INSERT INTO players (id, game_id, team_id, player_name, phone_number, pin, number_confirmed, confirmation_code)
                VALUES (1,1,1,'A','1','h',1,''), (2,1,2,'B','2','h',1,''), (3,1,1,'C','3','h',0,'');
             INSERT INTO auth_sessions (token, player_id) VALUES ('red',1), ('blue',2), ('pending',3);
             INSERT INTO auth_sessions (token, player_id, created_at) VALUES ('old',1,0);"
        ).execute(&pool).await.unwrap();
        let versions = || {
            sqlx::query_as::<_, (i64, bool)>(
                "SELECT photo_version, photo_jpeg IS NOT NULL AND photo_bubble IS NOT NULL FROM teams ORDER BY id",
            )
            .fetch_all(&pool)
        };
        for token in ["old", "pending", "blue"] {
            assert!(!store(&pool, token, 1, 1, 1, b"no", b"small").await.unwrap());
        }
        assert!(store(&pool, "red", 1, 1, 1, b"r", b"small").await.unwrap());
        assert!(store(&pool, "blue", 1, 2, 1, b"b", b"small").await.unwrap());
        sqlx::query("UPDATE players SET number_confirmed = 1 WHERE id = 3")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(versions().await.unwrap(), [(3, false), (2, true)]);
        assert!(!store(&pool, "red", 1, 1, 2, b"stale", b"small")
            .await
            .unwrap());
        assert!(store(&pool, "red", 1, 1, 3, b"r", b"small").await.unwrap());
        sqlx::query("UPDATE players SET team_id = 2 WHERE id = 3")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(versions().await.unwrap(), [(5, false), (3, false)]);
        sqlx::query("DELETE FROM players WHERE id = 3")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(versions().await.unwrap(), [(5, false), (4, false)]);
        assert!(store(&pool, "red", 1, 1, 5, b"r", b"small").await.unwrap());
        assert!(store(&pool, "blue", 1, 2, 4, b"b", b"small").await.unwrap());

        // Random teams drawn before photos stay together through the start.
        let mut tx = pool.begin().await.unwrap();
        let game = game_on(&mut *tx, 1).await.unwrap().unwrap();
        auto_assign_teams_tx(&mut tx, &game, false).await.unwrap();
        tx.commit().await.unwrap();
        assert_eq!(versions().await.unwrap(), [(6, true), (5, true)]);
        sqlx::raw_sql("UPDATE game_sessions SET status = 'running'; UPDATE players SET team_id = 1 WHERE id = 2;")
            .execute(&pool).await.unwrap();
        assert_eq!(versions().await.unwrap(), [(6, true), (5, true)]);
        assert!(!store(&pool, "red", 1, 1, 6, b"late", b"small")
            .await
            .unwrap());
    }
}
