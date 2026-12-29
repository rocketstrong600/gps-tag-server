//! The browser calls behind the camera: the media stream, photos, clips, the
//! location fix and the upload. Each JS resource is owned by a Rust value that
//! releases it on drop, so closing the sheet turns the camera off and frees
//! the recording.
use std::{cell::RefCell, rc::Rc, time::Duration};

use card_studio::capture::{
    photo_size, CaptureMeta, CaptureProfile, Facing, GpsFix, UploadMeta,
};
use js_sys::{Array, Function, Promise, Reflect};
use leptos::{html, prelude::*};
use wasm_bindgen::{closure::Closure, JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    Blob, BlobEvent, BlobPropertyBag, CanvasRenderingContext2d, DomException, FormData,
    HtmlCanvasElement, MediaRecorder, MediaRecorderOptions, MediaStream,
    MediaStreamConstraints, MediaStreamTrack, PositionOptions, ProgressEvent, Url,
    XmlHttpRequest,
};

use super::{Blocked, Refused};

/// Recorder formats in the order they're tried, as `PLAN.md`'s capture
/// settings decide: MP4 where the recorder makes it (Safari, recent Chrome),
/// otherwise WebM (Firefox). Audio is Opus in WebM, or AAC in MP4 on Safari.
///
/// A silent clip's format must not name an audio codec: Firefox accepts
/// `vp8,opus` without an audio track, then records nothing and never stops.
const VIDEO_AUDIO_FORMATS: &[&str] = &[
    "video/mp4",
    "video/webm;codecs=vp9,opus",
    "video/webm;codecs=vp8,opus",
    "video/webm",
];
const VIDEO_SILENT_FORMATS: &[&str] = &[
    "video/mp4",
    "video/webm;codecs=vp9",
    "video/webm;codecs=vp8",
    "video/webm",
];
const AUDIO_FORMATS: &[&str] = &["audio/webm;codecs=opus", "audio/ogg;codecs=opus", "audio/mp4"];

const UPLOAD_TIMEOUT_MS: u32 = 10 * 60 * 1000;

/// How long [`Recording::finish`] waits for the recorder to stop, so a stuck one
/// can't freeze the camera sheet. On a fifth of a CPU core, Firefox took 0.1 s.
const STOP_TIMEOUT: Duration = Duration::from_secs(3);

/// The interval between the recorder's chunks, so a long clip isn't held in
/// one buffer until it stops.
const CHUNK_MS: i32 = 1_000;

/// The open camera, microphone or both. Dropping it turns them off.
pub struct Stream(MediaStream);

impl Stream {
    /// Ask for the camera and microphone `profile` needs. All sizes are hints,
    /// so a phone without the mode still opens its nearest one.
    pub async fn open(profile: &CaptureProfile, facing: Facing) -> Result<Self, Blocked> {
        let window = window();
        if !window.is_secure_context() {
            return Err(Blocked::Insecure);
        }
        let devices = window
            .navigator()
            .media_devices()
            .ok()
            .filter(|d| !JsValue::from(d).is_undefined())
            .ok_or(Blocked::Insecure)?;
        let constraints = js_sys::JSON::parse(&constraints(profile, facing).to_string())
            .map_err(|_| Blocked::Other("the camera settings didn't parse".into()))?
            .unchecked_into::<MediaStreamConstraints>();
        let promise = devices
            .get_user_media_with_constraints(&constraints)
            .map_err(blocked)?;
        let stream = JsFuture::from(promise).await.map_err(blocked)?;
        Ok(Self(stream.unchecked_into()))
    }

    /// Show the stream in the viewfinder.
    pub fn show(&self, video: NodeRef<html::Video>) {
        if let Some(video) = video.get_untracked() {
            video.set_muted(true);
            video.set_src_object(Some(&self.0));
            let _ = video.play();
        }
    }

    /// The video track's real size and frame rate, which may differ from the
    /// hints.
    fn video_settings(&self) -> CaptureMeta {
        let Some(track) = self
            .0
            .get_video_tracks()
            .get(0)
            .dyn_into::<MediaStreamTrack>()
            .ok()
        else {
            return CaptureMeta::default();
        };
        let settings = track.get_settings();
        let side = |n: Option<i32>| n.and_then(|n| u32::try_from(n).ok()).filter(|&n| n > 0);
        let frame_rate = settings
            .get_frame_rate()
            .map(|r| r as f32)
            .filter(|r| r.is_finite() && *r > 0.0);
        CaptureMeta {
            width: side(settings.get_width()),
            height: side(settings.get_height()),
            duration_ms: None,
            frame_rate,
        }
    }

    /// Start recording a clip.
    pub fn record(&self, profile: &CaptureProfile) -> Result<Recording, String> {
        let (formats, video_bits, audio_bits) = match *profile {
            CaptureProfile::Video {
                video_bits_per_second,
                audio_bits_per_second,
                ..
            } => (
                if audio_bits_per_second.is_some() {
                    VIDEO_AUDIO_FORMATS
                } else {
                    VIDEO_SILENT_FORMATS
                },
                Some(video_bits_per_second),
                audio_bits_per_second,
            ),
            CaptureProfile::Audio {
                audio_bits_per_second,
                ..
            } => (AUDIO_FORMATS, None, Some(audio_bits_per_second)),
            CaptureProfile::Photo { .. } => return Err("Photos aren't recorded".into()),
        };
        const CANT_RECORD: &str = "This browser can't record here. Try Chrome, Firefox or Safari.";
        if !Reflect::has(&window(), &"MediaRecorder".into()).unwrap_or(false) {
            return Err(CANT_RECORD.into());
        }
        let format = formats
            .iter()
            .copied()
            .find(|f| MediaRecorder::is_type_supported(f))
            .ok_or(CANT_RECORD)?;
        let options = MediaRecorderOptions::new();
        options.set_mime_type(format);
        if let Some(bits) = video_bits {
            options.set_video_bits_per_second(bits);
        }
        if let Some(bits) = audio_bits {
            options.set_audio_bits_per_second(bits);
        }
        let recorder =
            MediaRecorder::new_with_media_stream_and_media_recorder_options(&self.0, &options)
                .map_err(|e| js_message("Couldn't start recording", &e))?;
        let chunks = Rc::new(RefCell::new(Vec::<Blob>::new()));
        let on_data = Closure::<dyn FnMut(BlobEvent)>::new({
            let chunks = chunks.clone();
            move |event: BlobEvent| {
                if let Some(data) = event.data().filter(|d| d.size() > 0.0) {
                    chunks.borrow_mut().push(data);
                }
            }
        });
        let error = Rc::new(RefCell::new(None::<String>));
        let on_error = Closure::<dyn FnMut(JsValue)>::new({
            let error = error.clone();
            move |event: JsValue| record_error(&error, &event)
        });
        recorder.set_ondataavailable(Some(on_data.as_ref().unchecked_ref()));
        recorder.set_onerror(Some(on_error.as_ref().unchecked_ref()));
        recorder
            .start_with_time_slice(CHUNK_MS)
            .map_err(|e| {
                recorder.set_ondataavailable(None);
                recorder.set_onerror(None);
                js_message("Couldn't start recording", &e)
            })?;
        let video = video_bits.is_some();
        Ok(Recording {
            recorder,
            chunks,
            error,
            _on_data: on_data,
            _on_error: on_error,
            started: js_sys::Date::now(),
            format,
            meta: if video {
                self.video_settings()
            } else {
                CaptureMeta::default()
            },
        })
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        for track in self.0.get_tracks().iter() {
            if let Ok(track) = track.dyn_into::<MediaStreamTrack>() {
                track.stop();
            }
        }
    }
}

/// A clip being recorded. Dropping it without [`finish`](Self::finish)
/// discards it.
pub struct Recording {
    recorder: MediaRecorder,
    chunks: Rc<RefCell<Vec<Blob>>>,
    error: Rc<RefCell<Option<String>>>,
    _on_data: Closure<dyn FnMut(BlobEvent)>,
    _on_error: Closure<dyn FnMut(JsValue)>,
    started: f64,
    format: &'static str,
    meta: CaptureMeta,
}

impl Recording {
    pub fn elapsed_ms(&self) -> u32 {
        (js_sys::Date::now() - self.started).max(0.0) as u32
    }

    /// Stop and collect the clip once the recorder hands over its last chunk.
    pub async fn finish(self) -> Result<Take, String> {
        let duration_ms = self.elapsed_ms();
        let stopped = self.stop().await;
        // The recorder's own error says more than a stop that never came.
        if let Some(message) = self.error.take() {
            return Err(message);
        }
        stopped?;
        let parts = Array::new();
        for chunk in self.chunks.borrow().iter() {
            parts.push(chunk);
        }
        if parts.length() == 0 {
            return Err("Nothing was recorded. Try again.".into());
        }
        // The recorder names the container it really used, which the format may
        // not. The file is labelled with the container alone: codec lists such
        // as `vp9,opus` aren't valid in a multipart part's type, so the server
        // would see none.
        let recorded = self.recorder.mime_type();
        let mime = Some(essence(&recorded))
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| essence(self.format));
        let options = BlobPropertyBag::new();
        options.set_type(mime);
        let blob = Blob::new_with_blob_sequence_and_options(&parts, &options)
            .map_err(|e| js_message("Couldn't save the recording", &e))?;
        Take::new(
            blob,
            CaptureMeta {
                duration_ms: Some(duration_ms),
                ..self.meta
            },
        )
    }

    /// Ask the recorder to stop, and wait until it has. One that failed, or
    /// lost its camera, has stopped already and won't say so again.
    async fn stop(&self) -> Result<(), String> {
        if self.recorder.state() == web_sys::RecordingState::Inactive {
            return Ok(());
        }
        let cant_stop = |e: JsValue| js_message("Couldn't stop recording", &e);
        let (stopped, resolve, reject) = deferred();
        let give_up = move || {
            let _ = reject.call0(&JsValue::NULL);
        };
        let timer = set_timeout_with_handle(give_up, STOP_TIMEOUT).map_err(cant_stop)?;
        self.recorder.set_onstop(Some(&resolve));
        let outcome = match self.recorder.stop() {
            Ok(()) => JsFuture::from(stopped)
                .await
                .map(|_| ())
                .map_err(|_| "Couldn't finish the recording. Try again.".to_string()),
            Err(e) => Err(cant_stop(e)),
        };
        timer.clear();
        self.recorder.set_onstop(None);
        outcome
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        self.recorder.set_onstop(None);
        self.recorder.set_onerror(None);
        self.recorder.set_ondataavailable(None);
        if self.recorder.state() != web_sys::RecordingState::Inactive {
            let _ = self.recorder.stop();
        }
    }
}

fn record_error(slot: &RefCell<Option<String>>, event: &JsValue) {
    let cause = Reflect::get(event, &"error".into())
        .ok()
        .filter(|v| !v.is_undefined() && !v.is_null())
        .unwrap_or_else(|| event.clone());
    *slot.borrow_mut() = Some(js_message("Couldn't record the clip", &cause));
}

/// A photo or clip ready to review and send. Dropping it frees the preview.
pub struct Take {
    file: Evidence,
    url: String,
}

/// The recording itself, cheap to clone for each upload attempt.
#[derive(Clone)]
pub struct Evidence {
    blob: Blob,
    pub meta: CaptureMeta,
}

impl Take {
    fn new(blob: Blob, meta: CaptureMeta) -> Result<Self, String> {
        let url = Url::create_object_url_with_blob(&blob)
            .map_err(|e| js_message("Couldn't show the recording", &e))?;
        Ok(Self {
            file: Evidence { blob, meta },
            url,
        })
    }

    pub fn url(&self) -> String {
        self.url.clone()
    }

    pub fn evidence(&self) -> Evidence {
        self.file.clone()
    }
}

impl Drop for Take {
    fn drop(&mut self) {
        let _ = Url::revoke_object_url(&self.url);
    }
}

/// Take the viewfinder's current frame as a JPEG, scaled so its long edge is
/// at most `max_edge`.
pub async fn snap(video: NodeRef<html::Video>, max_edge: u32, quality: f32) -> Result<Take, String> {
    let video = video.get_untracked().ok_or("The camera isn't showing yet")?;
    let (width, height) = photo_size(video.video_width(), video.video_height(), max_edge);
    if width == 0 || height == 0 {
        return Err("The camera isn't showing yet. Wait a moment and try again.".into());
    }
    let canvas = document()
        .create_element("canvas")
        .map_err(|e| js_message("Couldn't take the photo", &e))?
        .unchecked_into::<HtmlCanvasElement>();
    canvas.set_width(width);
    canvas.set_height(height);
    let context = canvas
        .get_context("2d")
        .ok()
        .flatten()
        .ok_or("Couldn't take the photo")?
        .unchecked_into::<CanvasRenderingContext2d>();
    context
        .draw_image_with_html_video_element_and_dw_and_dh(
            &video,
            0.0,
            0.0,
            f64::from(width),
            f64::from(height),
        )
        .map_err(|e| js_message("Couldn't take the photo", &e))?;
    let (encoded, resolve, _) = deferred();
    canvas
        .to_blob_with_type_and_encoder_options(&resolve, "image/jpeg", &JsValue::from(quality))
        .map_err(|e| js_message("Couldn't take the photo", &e))?;
    let blob = JsFuture::from(encoded)
        .await
        .ok()
        .and_then(|b| b.dyn_into::<Blob>().ok())
        .ok_or("Couldn't save the photo")?;
    Take::new(
        blob,
        CaptureMeta {
            width: Some(width),
            height: Some(height),
            ..CaptureMeta::default()
        },
    )
}

/// A fresh, accurate location fix.
pub async fn locate() -> Result<GpsFix, String> {
    let window = window();
    if !window.is_secure_context() {
        return Err(Blocked::Insecure.explain("location"));
    }
    let geolocation = window
        .navigator()
        .geolocation()
        .map_err(|_| "This browser can't share its location.".to_string())?;
    let options = PositionOptions::new();
    options.set_enable_high_accuracy(true);
    options.set_timeout(20_000);
    options.set_maximum_age(5_000);
    let (found, resolve, reject) = deferred();
    geolocation
        .get_current_position_with_error_callback_and_options(&resolve, Some(&reject), &options)
        .map_err(|e| js_message("Couldn't find your location", &e))?;
    let position = JsFuture::from(found).await.map_err(|e| {
        let code = Reflect::get(&e, &"code".into()).ok().and_then(|c| c.as_f64());
        match code {
            Some(1.0) => "Location is blocked. Allow location for this site in the browser's settings, then try again.".to_string(),
            Some(3.0) => "Finding your location took too long. Try again, somewhere with a clear view of the sky.".to_string(),
            _ => "Your phone couldn't find its location. Try again, somewhere with a clear view of the sky.".to_string(),
        }
    })?;
    let number = |from: &JsValue, key: &str| {
        Reflect::get(from, &key.into())
            .ok()
            .and_then(|n| n.as_f64())
    };
    let coords = Reflect::get(&position, &"coords".into()).unwrap_or(JsValue::UNDEFINED);
    let (Some(lat), Some(lon), Some(accuracy_m)) = (
        number(&coords, "latitude"),
        number(&coords, "longitude"),
        number(&coords, "accuracy"),
    ) else {
        return Err("Your phone sent an incomplete location. Try again.".into());
    };
    // The age, not the time: the phone's clock may be off, but the gap isn't.
    let taken = number(&position, "timestamp").unwrap_or_else(js_sys::Date::now);
    let age_ms = (js_sys::Date::now() - taken).clamp(0.0, f64::from(u32::MAX)) as u32;
    Ok(GpsFix {
        lat,
        lon,
        accuracy_m,
        age_ms,
    })
}

/// Send a recording with its capture token. `progress` hears the fraction
/// sent as the upload goes.
pub async fn upload(
    token: &str,
    meta: &UploadMeta,
    evidence: Evidence,
    progress: impl Fn(f64) + 'static,
) -> Result<i64, Refused> {
    let failed = |e: JsValue| Refused::other(js_message("Couldn't send the recording", &e));
    let form = FormData::new().map_err(failed)?;
    let meta = serde_json::to_string(meta).map_err(|e| Refused::other(e.to_string()))?;
    form.append_with_str("token", token).map_err(failed)?;
    form.append_with_str("meta", &meta).map_err(failed)?;
    let name = format!("evidence.{}", extension(&evidence.blob.type_()));
    form.append_with_blob_and_filename("file", &evidence.blob, &name)
        .map_err(failed)?;

    let body = send("POST", "/api/upload", |xhr| xhr.send_with_opt_form_data(Some(&form)), progress).await?;
    #[derive(serde::Deserialize)]
    struct Uploaded {
        submission_id: i64,
    }
    serde_json::from_str::<Uploaded>(&body)
        .map(|u| u.submission_id)
        .map_err(|_| Refused::other("The server's reply didn't make sense. Send again.".into()))
}

/// A team photo goes straight to its team's private slot, without a card token.
pub async fn upload_team_photo(
    photo: crate::models::TeamPhotoStatus,
    evidence: Evidence,
    progress: impl Fn(f64) + 'static,
) -> Result<(), Refused> {
    let url = format!("/api/team-photo/{}/{}/{}", photo.game_id, photo.team_id, photo.version);
    send("PUT", &url, |xhr| xhr.send_with_opt_blob(Some(&evidence.blob)), progress).await?;
    Ok(())
}

async fn send(
    method: &str,
    url: &str,
    start: impl FnOnce(&XmlHttpRequest) -> Result<(), JsValue>,
    progress: impl Fn(f64) + 'static,
) -> Result<String, Refused> {
    let failed = |e: JsValue| Refused::other(js_message("Couldn't send the recording", &e));
    let xhr = XmlHttpRequest::new().map_err(failed)?;
    xhr.open(method, url).map_err(failed)?;
    // A stalled connection gives up instead of holding the sheet on Sending.
    // Ten minutes covers a two-minute clip on a weak signal.
    xhr.set_timeout(UPLOAD_TIMEOUT_MS);
    let (sent, resolve, reject) = deferred();
    xhr.set_onload(Some(&resolve));
    xhr.set_onerror(Some(&reject));
    xhr.set_onabort(Some(&reject));
    xhr.set_ontimeout(Some(&reject));
    let on_progress = Closure::<dyn FnMut(ProgressEvent)>::new(move |event: ProgressEvent| {
        if event.length_computable() && event.total() > 0.0 {
            progress(event.loaded() / event.total());
        }
    });
    if let Ok(upload) = xhr.upload() {
        upload.set_onprogress(Some(on_progress.as_ref().unchecked_ref()));
    }
    start(&xhr).map_err(failed)?;
    let outcome = JsFuture::from(sent).await;
    if let Ok(upload) = xhr.upload() {
        upload.set_onprogress(None);
    }
    drop(on_progress);
    outcome.map_err(|_| Refused::other("Couldn't reach the server. Check your connection and send again.".into()))?;

    let status = xhr.status().unwrap_or(0);
    let body = xhr.response_text().ok().flatten().unwrap_or_default();
    if (200..300).contains(&status) {
        return Ok(body);
    }
    let message = if body.trim().is_empty() {
        format!("The upload failed ({status}). Send again.")
    } else {
        body
    };
    Err(Refused {
        expired: status == 410,
        message,
    })
}

/// A MIME type without its parameters.
fn essence(mime: &str) -> &str {
    mime.split(';').next().unwrap_or("").trim()
}

/// The file extension for a recording's type, for the upload's file name.
fn extension(mime: &str) -> &'static str {
    match essence(mime) {
        "image/jpeg" => "jpg",
        "video/mp4" => "mp4",
        "video/quicktime" => "mov",
        "video/webm" | "audio/webm" => "webm",
        "audio/mp4" => "m4a",
        "audio/ogg" => "ogg",
        _ => "bin",
    }
}

/// The `getUserMedia` constraints for a profile. The microphone runs mono with
/// its phone-call processing off, so street sounds survive.
fn constraints(profile: &CaptureProfile, facing: Facing) -> serde_json::Value {
    use serde_json::json;
    let microphone = json!({
        "channelCount": { "ideal": 1 },
        "echoCancellation": false,
        "noiseSuppression": false,
        "autoGainControl": false,
    });
    let camera = |width: u32, height: u32, frame_rate: Option<u32>| {
        let mut video = json!({
            "facingMode": { "ideal": match facing {
                Facing::Environment => "environment",
                Facing::User => "user",
            } },
            "width": { "ideal": width },
            "height": { "ideal": height },
        });
        if let Some(rate) = frame_rate {
            video["frameRate"] = json!({ "ideal": rate });
        }
        video
    };
    match profile {
        CaptureProfile::Photo { camera: c, .. } => {
            json!({ "video": camera(c.width, c.height, c.frame_rate), "audio": false })
        }
        CaptureProfile::Video {
            camera: c,
            audio_bits_per_second,
            ..
        } => json!({
            "video": camera(c.width, c.height, c.frame_rate),
            "audio": if audio_bits_per_second.is_some() { microphone } else { json!(false) },
        }),
        CaptureProfile::Audio { .. } => json!({ "video": false, "audio": microphone }),
    }
}

/// Why `getUserMedia` refused, from the error's name.
fn blocked(e: JsValue) -> Blocked {
    let name = e.dyn_ref::<DomException>().map(DomException::name);
    match name.as_deref() {
        Some("NotAllowedError" | "SecurityError") => Blocked::Denied,
        Some("NotFoundError" | "OverconstrainedError") => Blocked::Missing,
        Some("NotReadableError" | "AbortError") => Blocked::Busy,
        _ => Blocked::Other(js_message("", &e)),
    }
}

/// A promise with its resolve and reject functions, for callback APIs.
fn deferred() -> (Promise, Function, Function) {
    let mut settle = None;
    let promise = Promise::new(&mut |resolve, reject| settle = Some((resolve, reject)));
    let (resolve, reject) = settle.expect("the promise executor runs at once");
    (promise, resolve, reject)
}

fn js_message(context: &str, e: &JsValue) -> String {
    let detail = Reflect::get(e, &"message".into())
        .ok()
        .and_then(|m| m.as_string())
        .filter(|m| !m.is_empty());
    match (context.is_empty(), detail) {
        (true, Some(detail)) => detail,
        (true, None) => "an unknown error".into(),
        (false, Some(detail)) => format!("{context}: {detail}"),
        (false, None) => context.into(),
    }
}
