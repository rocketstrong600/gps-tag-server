//! The HTTP side of evidence. `POST /api/upload` streams a recording to disk
//! and records it; `GET /api/media/{id}` plays one back, with range requests
//! so a Gamemaster can scrub through a clip.
//!
//! Uploads live under `uploads_dir/<game_id>/` with server-chosen names. They
//! are never served as static files: every read goes through the submission's
//! permission check.
use std::path::{Path, PathBuf};

use axum::{
    body::Body,
    extract::{
        multipart::MultipartError, DefaultBodyLimit, FromRef, Multipart, Path as AxumPath, Request, State,
    },
    http::{header, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use axum_extra::extract::CookieJar;
use flow::server::{
    cookies::{ADMIN_COOKIE, PLAYER_COOKIE},
    unix_now,
};
use leptos::prelude::ServerFnError;
use serde::{Deserialize, Serialize};
use tokio::{fs, io::AsyncWriteExt};
use tower_http::services::ServeFile;

use super::{
    submissions::{self, Media, UploadMeta},
    Proof,
};
use crate::capture::{file_extension, playback_mime, upload_mime, MAX_UPLOAD_BYTES};

/// Bytes read before the file's type is checked against its first bytes.
const HEAD_BYTES: usize = 12;

pub fn routes<S: Clone + Send + Sync + 'static>() -> Router<S>
where
    Proof: FromRef<S>,
{
    Router::new()
        .route(
            "/api/upload",
            post(upload_handler).layer(DefaultBodyLimit::max(MAX_UPLOAD_BYTES as usize)),
        )
        .route("/api/media/{id}", get(media_handler))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Uploaded {
    pub submission_id: i64,
}

type Refusal = (StatusCode, String);

/// The form is `token`, then `meta` (an [`UploadMeta`] as JSON), then `file`,
/// in that order, so the token is checked before any of the file is stored.
pub async fn upload_handler(
    State(proof): State<Proof>,
    jar: CookieJar,
    mut form: Multipart,
) -> Result<Json<Uploaded>, Refusal> {
    let session = jar
        .get(PLAYER_COOKIE)
        .map(|c| c.value().to_owned())
        .ok_or_else(|| (StatusCode::UNAUTHORIZED, "Sign in again".to_owned()))?;
    let token = text_field(&mut form, "token").await?;
    let meta: UploadMeta = serde_json::from_str(&text_field(&mut form, "meta").await?)
        .map_err(|e| bad(format!("Unreadable recording details: {e}")))?;
    let sent_at = unix_now();
    // On a task of its own, which ends the wait it started even if the phone
    // goes away while the claim is being saved.
    let claiming = {
        let (proof, session, token, meta) = (proof.clone(), session.clone(), token.clone(), meta.clone());
        tokio::spawn(async move {
            let claim = submissions::claim(&proof, &session, &token, &meta, sent_at).await?;
            Ok::<_, ServerFnError>((claim, Arriving { proof, token, landed: false }))
        })
    };
    let (claim, mut arriving) = claiming.await.map_err(internal)?.map_err(refused)?;

    let mut field = form
        .next_field()
        .await
        .map_err(multipart)?
        .filter(|f| f.name() == Some("file"))
        .ok_or_else(|| bad("Missing the recording"))?;
    // A type the multipart parser can't read, such as an unquoted codec list
    // (`codecs=vp9,opus`), arrives as none and is refused below.
    let declared = field.content_type().unwrap_or_default().to_owned();
    let kind = claim.profile.kind();
    let unsupported = || {
        (
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "This kind of recording can't be sent".to_owned(),
        )
    };
    let dir = Path::new(&proof.config.uploads_dir).join(claim.game.to_string());
    fs::create_dir_all(&dir).await.map_err(internal)?;
    let name = uuid::Uuid::new_v4().simple().to_string();
    let mut stored = Stored::new(dir.join(format!("{name}.part")));
    let mut file = fs::File::create(&stored.path).await.map_err(internal)?;
    let mut head = Vec::with_capacity(HEAD_BYTES);
    let mut mime = None;
    let mut bytes = 0u64;
    while let Some(chunk) = field.chunk().await.map_err(multipart)? {
        bytes += chunk.len() as u64;
        if bytes > claim.profile.max_bytes() {
            return Err((
                StatusCode::PAYLOAD_TOO_LARGE,
                "The recording is too large to send".to_owned(),
            ));
        }
        if mime.is_none() {
            let take = chunk.len().min(HEAD_BYTES - head.len());
            head.extend_from_slice(&chunk[..take]);
            if head.len() == HEAD_BYTES {
                mime = Some(upload_mime(kind, &declared, &head).ok_or_else(unsupported)?);
            }
        }
        file.write_all(&chunk).await.map_err(internal)?;
    }
    drop(field);
    if bytes == 0 {
        return Err(bad("The recording is empty"));
    }
    let mime = match mime {
        Some(mime) => mime,
        None => upload_mime(kind, &declared, &head).ok_or_else(unsupported)?,
    };
    file.sync_all().await.map_err(internal)?;
    drop(file);
    if form.next_field().await.map_err(multipart)?.is_some() {
        return Err(bad("Send one recording at a time"));
    }

    let file_name = format!("{name}.{}", file_extension(mime));
    stored.rename(dir.join(&file_name)).await?;
    let media = Media {
        path: format!("{}/{file_name}", claim.game),
        mime,
        bytes,
        meta,
        sent_at,
    };
    let recorded = submissions::record_upload(&proof, &session, &token, &media, unix_now())
        .await
        .map_err(refused)?;
    stored.keep();
    arriving.landed = true;
    let submission_id = recorded.id;
    proof.announce(recorded);
    Ok(Json(Uploaded { submission_id }))
}

/// A submission's recording, for its team, Gamemasters and any team the game
/// has shown it to. Anyone else gets the same 404 as a missing one.
pub async fn media_handler(
    State(proof): State<Proof>,
    jar: CookieJar,
    AxumPath(id): AxumPath<i64>,
    req: Request,
) -> Response {
    let admin = jar.get(ADMIN_COOKIE).map(|c| c.value());
    let player = jar.get(PLAYER_COOKIE).map(|c| c.value());
    let found = submissions::media_for(&proof, admin, player, id, unix_now()).await;
    let (path, mime) = match found {
        Ok(Some(found)) => found,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(e) => return internal(e).into_response(),
    };
    let Ok(mime) = HeaderValue::from_str(playback_mime(&mime)) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let full = Path::new(&proof.config.uploads_dir).join(path);
    match ServeFile::new(full).try_call(req).await {
        Ok(served) => {
            let mut resp = served.map(Body::new).into_response();
            let found = resp.status().is_success();
            let headers = resp.headers_mut();
            if found {
                headers.insert(header::CONTENT_TYPE, mime);
            }
            // Never kept: a browser reusing a copy would skip the permission
            // check after its player logs out or changes team.
            headers.insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("private, no-store"),
            );
            headers.insert(
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            );
            resp
        }
        Err(e) => internal(e).into_response(),
    }
}

/// Remove a deleted game's evidence. Its submission rows went with the game,
/// so nothing can serve these files any more.
pub async fn remove_game_uploads(uploads_dir: &str, game: i64) {
    let dir = Path::new(uploads_dir).join(game.to_string());
    match fs::remove_dir_all(&dir).await {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => eprintln!("Couldn't remove {}: {e}", dir.display()),
    }
}

/// Remove uploads that were still streaming when the server stopped.
pub fn sweep_partials(uploads_dir: &str) {
    let Ok(games) = std::fs::read_dir(uploads_dir) else {
        return;
    };
    for game in games.flatten() {
        let Ok(files) = std::fs::read_dir(game.path()) else {
            continue;
        };
        for file in files.flatten() {
            let path = file.path();
            if path.extension().is_some_and(|ext| ext == "part") {
                if let Err(e) = std::fs::remove_file(&path) {
                    eprintln!("Couldn't remove partial upload {}: {e}", path.display());
                }
            }
        }
    }
}

/// A file on disk that is removed unless the upload is recorded.
struct Stored {
    path: PathBuf,
    kept: bool,
}

impl Stored {
    fn new(path: PathBuf) -> Self {
        Self { path, kept: false }
    }

    async fn rename(&mut self, to: PathBuf) -> Result<(), Refusal> {
        fs::rename(&self.path, &to).await.map_err(internal)?;
        self.path = to;
        Ok(())
    }

    fn keep(&mut self) {
        self.kept = true;
    }
}

impl Drop for Stored {
    fn drop(&mut self) {
        if !self.kept {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// An upload under way, which any deadline waits for. Dropped before it lands,
/// because it was refused or the phone went away, it stops that wait.
struct Arriving {
    proof: Proof,
    token: String,
    landed: bool,
}

impl Drop for Arriving {
    fn drop(&mut self) {
        if self.landed {
            return;
        }
        let (proof, token) = (self.proof.clone(), std::mem::take(&mut self.token));
        tokio::spawn(async move {
            match submissions::abandon(&proof.flow.pool, &token).await {
                Ok(()) => proof.flow.timers.notify(),
                Err(e) => eprintln!("Couldn't stop waiting for a failed upload: {e}"),
            }
        });
    }
}

async fn text_field(form: &mut Multipart, name: &str) -> Result<String, Refusal> {
    let field = form
        .next_field()
        .await
        .map_err(multipart)?
        .filter(|f| f.name() == Some(name))
        .ok_or_else(|| bad(format!("Missing the {name} field")))?;
    field.text().await.map_err(multipart)
}

fn bad(message: impl Into<String>) -> Refusal {
    (StatusCode::BAD_REQUEST, message.into())
}

fn multipart(e: MultipartError) -> Refusal {
    (e.status(), e.body_text())
}

/// The token, seat, game or whoever asked no longer allows this upload.
fn refused(e: ServerFnError) -> Refusal {
    let message = match e {
        ServerFnError::ServerError(message) => message,
        other => other.to_string(),
    };
    let status = match message.as_str() {
        submissions::UNAUTHORIZED => StatusCode::FORBIDDEN,
        submissions::TOKEN_EXPIRED => StatusCode::GONE,
        _ => StatusCode::CONFLICT,
    };
    (status, message)
}

fn internal(e: impl std::fmt::Display) -> Refusal {
    eprintln!("Evidence storage error: {e}");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        "The server couldn't store the recording".to_owned(),
    )
}
