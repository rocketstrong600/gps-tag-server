//! What a phone records for a card's evidence, and how that evidence is sent to
//! the Decision Model.
//!
//! The file has two readers: `gemini-decision-2` and a Gamemaster reviewing the
//! same upload. The settings, and the API facts behind them, are in `PLAN.md`
//! under "M5 capture settings". In short: photos keep the fine texture the
//! live-capture check uses to spot screens and prints, video is sampled often
//! enough to catch a half-second action, and clips stay small enough to send
//! inline.
//!
//! The camera constraints are hints. Phones pick the nearest mode they have, so
//! the capture reads the track's real settings and scales from those.

use serde::{Deserialize, Serialize};

use crate::schema::{CameraFacing, CaptureMode, VerifySpec};

/// Camera mode asked for photos: 4:3, the sensor's own shape, so the photo keeps
/// the whole field of view.
pub const PHOTO_IDEAL_SIZE: (u32, u32) = (1920, 1440);
/// Long edge a photo is scaled down to before upload. About 1.9 MP at 4:3,
/// enough for an `ultra_high` image.
pub const PHOTO_MAX_EDGE: u32 = 1600;
/// JPEG quality. Lower settings smear the pixel grids and print dots the
/// live-capture check looks for.
pub const PHOTO_JPEG_QUALITY: f32 = 0.9;
/// Upload cap for a photo. A 1600 px JPEG at 0.9 is usually 0.4–1 MB.
pub const PHOTO_MAX_BYTES: u64 = 6 * MB;

/// Camera mode asked for video. The model sees at most 280 tokens a frame, so a
/// larger mode would only add upload time.
pub const VIDEO_IDEAL_SIZE: (u32, u32) = (1280, 720);
pub const VIDEO_FRAME_RATE: u32 = 30;
pub const VIDEO_BITS_PER_SECOND: u32 = 1_500_000;
/// Audio bitrate inside a video with `audio = true`.
pub const VIDEO_AUDIO_BITS_PER_SECOND: u32 = 64_000;
/// Audio-only clips. The model mixes audio down to about 16 kb/s mono.
pub const AUDIO_BITS_PER_SECOND: u32 = 32_000;

/// Clip length when a card sets no `max_secs`.
pub const DEFAULT_MAX_SECS: u16 = 60;
/// Longest clip a card may ask for. The validator refuses more.
pub const MAX_CLIP_SECS: u16 = 120;

/// Frames per second the model samples from a video. Its default of 1 fps can
/// miss a bottle-flip landing or a rock-paper-scissors throw.
pub const VIDEO_SAMPLE_FPS: f32 = 4.0;
/// Tokens per video frame at `high`.
pub const VIDEO_FRAME_TOKENS: f32 = 280.0;
/// Most tokens a clip's frames may use, well inside the 262,144-token input.
/// Long clips are sampled less often to stay within it.
pub const VIDEO_FRAME_TOKEN_BUDGET: f32 = 100_000.0;

const MB: u64 = 1_000_000;

/// The camera a capture opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Facing {
    Environment,
    User,
}

/// `getUserMedia` video hints, all `ideal`, never `exact`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct CameraRequest {
    pub facing: Facing,
    /// Whether the player may switch to the other camera.
    pub switchable: bool,
    pub width: u32,
    pub height: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_rate: Option<u32>,
}

/// How long a clip must and may run, in seconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipLength {
    pub min_secs: u16,
    pub max_secs: u16,
}

/// Everything the phone needs to record one piece of evidence. The server builds
/// it from the card's verify spec and sends it with the capture token, because
/// players never receive the spec itself.
///
/// The microphone always runs mono, with echo cancellation, noise suppression
/// and auto gain off: phones treat a crossing's beeping or a busker's guitar as
/// noise to remove.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CaptureProfile {
    Photo {
        camera: CameraRequest,
        max_edge: u32,
        jpeg_quality: f32,
    },
    Video {
        camera: CameraRequest,
        clip: ClipLength,
        video_bits_per_second: u32,
        /// `None` records no sound.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        audio_bits_per_second: Option<u32>,
    },
    Audio {
        clip: ClipLength,
        audio_bits_per_second: u32,
    },
}

impl CaptureProfile {
    /// The profile for a card's evidence, or `None` when nothing is recorded
    /// (GPS, text or no capture).
    pub fn for_verify(v: &VerifySpec) -> Option<Self> {
        let clip = || ClipLength {
            min_secs: v.min_secs.unwrap_or(0),
            max_secs: v.max_secs.unwrap_or(DEFAULT_MAX_SECS).min(MAX_CLIP_SECS),
        };
        let camera = |(width, height): (u32, u32), frame_rate| CameraRequest {
            facing: match v.camera_facing {
                CameraFacing::User => Facing::User,
                CameraFacing::Environment | CameraFacing::Any => Facing::Environment,
            },
            switchable: v.camera_facing == CameraFacing::Any,
            width,
            height,
            frame_rate,
        };
        match v.capture {
            CaptureMode::Photo => Some(Self::Photo {
                camera: camera(PHOTO_IDEAL_SIZE, None),
                max_edge: PHOTO_MAX_EDGE,
                jpeg_quality: PHOTO_JPEG_QUALITY,
            }),
            CaptureMode::Video => Some(Self::Video {
                camera: camera(VIDEO_IDEAL_SIZE, Some(VIDEO_FRAME_RATE)),
                clip: clip(),
                video_bits_per_second: VIDEO_BITS_PER_SECOND,
                audio_bits_per_second: v
                    .audio
                    .unwrap_or(false)
                    .then_some(VIDEO_AUDIO_BITS_PER_SECOND),
            }),
            CaptureMode::Audio => Some(Self::Audio {
                clip: clip(),
                audio_bits_per_second: AUDIO_BITS_PER_SECOND,
            }),
            CaptureMode::Gps | CaptureMode::Text | CaptureMode::None => None,
        }
    }

    pub fn kind(&self) -> MediaKind {
        match self {
            Self::Photo { .. } => MediaKind::Image,
            Self::Video { .. } => MediaKind::Video,
            Self::Audio { .. } => MediaKind::Audio,
        }
    }

    /// The largest upload the server accepts for this profile. Clips get their
    /// bitrate's worth plus a quarter for container overhead and encoders that
    /// overshoot, and one MB to spare.
    pub fn max_bytes(&self) -> u64 {
        let clip = |clip: &ClipLength, bits_per_second: u32| {
            u64::from(bits_per_second) * u64::from(clip.max_secs) / 8 * 5 / 4 + MB
        };
        match self {
            Self::Photo { .. } => PHOTO_MAX_BYTES,
            Self::Video {
                clip: length,
                video_bits_per_second,
                audio_bits_per_second,
                ..
            } => clip(
                length,
                video_bits_per_second + audio_bits_per_second.unwrap_or(0),
            ),
            Self::Audio {
                clip: length,
                audio_bits_per_second,
            } => clip(length, *audio_bits_per_second),
        }
    }
}

/// The size to scale a captured frame to: the long edge at most `max_edge`,
/// the shape kept, never scaled up.
pub fn photo_size(width: u32, height: u32, max_edge: u32) -> (u32, u32) {
    let long = width.max(height);
    if long <= max_edge || long == 0 {
        return (width, height);
    }
    let scale = |side: u32| {
        ((u64::from(side) * u64::from(max_edge) + u64::from(long) / 2) / u64::from(long)).max(1)
            as u32
    };
    (scale(width), scale(height))
}

/// What a piece of evidence is, as the Decisions API's input blocks name it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaKind {
    Image,
    Video,
    Audio,
}

/// The MIME type to send the Decisions API for an upload, or `None` when the API
/// doesn't accept it. The API wants the file's real format, so codec parameters
/// are dropped (`video/webm;codecs=vp9,opus` is `video/webm`) and the names
/// browsers use are mapped onto the API's: Safari records audio-only clips as
/// `audio/mp4`, which is an M4A file.
pub fn decision_mime(kind: MediaKind, mime: &str) -> Option<&'static str> {
    let essence = mime
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let accepted: &[&'static str] = match kind {
        MediaKind::Image => &[
            "image/png",
            "image/jpeg",
            "image/webp",
            "image/heic",
            "image/heif",
            "image/gif",
            "image/bmp",
            "image/tiff",
        ],
        MediaKind::Video => &[
            "video/mp4",
            "video/mpeg",
            "video/mov",
            "video/avi",
            "video/webm",
            "video/wmv",
            "video/x-flv",
            "video/3gpp",
        ],
        MediaKind::Audio => &[
            "audio/wav",
            "audio/mp3",
            "audio/mpeg",
            "audio/aiff",
            "audio/aac",
            "audio/ogg",
            "audio/flac",
            "audio/m4a",
            "audio/opus",
            "audio/webm",
            "audio/l16",
            "audio/alaw",
            "audio/mulaw",
        ],
    };
    let name = match (kind, essence.as_str()) {
        (MediaKind::Image, "image/jpg") => "image/jpeg",
        (MediaKind::Video, "video/quicktime") => "video/mov",
        (MediaKind::Audio, "audio/mp4" | "audio/x-m4a") => "audio/m4a",
        (MediaKind::Audio, "audio/x-wav" | "audio/wave") => "audio/wav",
        (_, other) => other,
    };
    accepted.iter().copied().find(|a| *a == name)
}

/// The Decisions API's `resolution` for image and video blocks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaResolution {
    Low,
    Medium,
    High,
    UltraHigh,
}

/// How the model should read one piece of evidence.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct MediaOptions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<MediaResolution>,
    /// Video frames sampled per second.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fps: Option<f32>,
}

/// Photos go at `ultra_high`, for the texture the live-capture check needs.
/// Video goes at `high` and four frames a second, fewer for clips long enough
/// to pass the frame budget. Audio has no settings. `secs` is the clip's
/// recorded length.
pub fn media_options(kind: MediaKind, secs: f32) -> MediaOptions {
    match kind {
        MediaKind::Image => MediaOptions {
            resolution: Some(MediaResolution::UltraHigh),
            fps: None,
        },
        MediaKind::Video => {
            let budget = VIDEO_FRAME_TOKEN_BUDGET / (VIDEO_FRAME_TOKENS * secs);
            let fps = if secs > 0.0 && budget < VIDEO_SAMPLE_FPS {
                // Two decimals, rounded down so the budget holds.
                (budget * 100.0).floor() / 100.0
            } else {
                VIDEO_SAMPLE_FPS
            };
            MediaOptions {
                resolution: Some(MediaResolution::High),
                fps: Some(fps.max(0.01)),
            }
        }
        MediaKind::Audio => MediaOptions {
            resolution: None,
            fps: None,
        },
    }
}

/// The largest request body the upload route accepts: a two-minute clip with
/// sound, at its profile's cap, with room for the form around it.
pub const MAX_UPLOAD_BYTES: u64 = 32 * MB;

/// What the phone reports about a recording, from the track's real settings
/// and the recorder. Stored with the submission so the capture settings can be
/// retuned against what phones really sent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CaptureMeta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_rate: Option<f32>,
}

/// The form field sent with an upload, before the file: the recording's
/// report, and the location fix when the checkpoint asks for one.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UploadMeta {
    #[serde(flatten)]
    pub capture: CaptureMeta,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gps: Option<GpsFix>,
    /// What the team says the recording shows, for a `label_prompt` card.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

/// Recorders stop a little late and start a little early, so clip lengths get
/// this much slack either way.
pub const CLIP_SLACK_MS: u32 = 1_500;

impl CaptureProfile {
    /// Refuse a report that doesn't fit the profile: a clip outside its length,
    /// or sizes no camera produces. The file's size is checked separately.
    pub fn check(&self, meta: &CaptureMeta) -> Result<(), String> {
        let side = |n: Option<u32>| n.is_none_or(|n| (1..=8192).contains(&n));
        if !side(meta.width) || !side(meta.height) {
            return Err("The recording's size is out of range".into());
        }
        if meta.frame_rate.is_some_and(|r| !(r > 0.0 && r <= 240.0)) {
            return Err("The recording's frame rate is out of range".into());
        }
        let clip = match self {
            Self::Photo { .. } => return Ok(()),
            Self::Video { clip, .. } | Self::Audio { clip, .. } => clip,
        };
        let Some(ms) = meta.duration_ms else {
            return Err("The recording's length is missing".into());
        };
        if ms + CLIP_SLACK_MS < u32::from(clip.min_secs) * 1000 {
            return Err(format!("Record at least {} seconds", clip.min_secs));
        }
        if ms > u32::from(clip.max_secs) * 1000 + CLIP_SLACK_MS {
            return Err(format!("Record at most {} seconds", clip.max_secs));
        }
        Ok(())
    }
}

/// The formats the capture page records, each with the bytes its files start
/// with. Uploads are limited to these, a narrower list than the Decisions API
/// takes, so the server never stores what the camera couldn't have made.
const UPLOADS: &[(MediaKind, &str, Container)] = &[
    (MediaKind::Image, "image/jpeg", Container::Jpeg),
    (MediaKind::Video, "video/mp4", Container::IsoMedia),
    (MediaKind::Video, "video/mov", Container::IsoMedia),
    (MediaKind::Video, "video/webm", Container::Matroska),
    (MediaKind::Audio, "audio/m4a", Container::IsoMedia),
    (MediaKind::Audio, "audio/webm", Container::Matroska),
    (MediaKind::Audio, "audio/ogg", Container::Ogg),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Container {
    Jpeg,
    /// MP4, MOV and M4A: a `ftyp` box at offset 4.
    IsoMedia,
    /// WebM: an EBML header.
    Matroska,
    Ogg,
}

impl Container {
    fn of(head: &[u8]) -> Option<Self> {
        match head {
            [0xFF, 0xD8, 0xFF, ..] => Some(Self::Jpeg),
            [_, _, _, _, b'f', b't', b'y', b'p', ..] => Some(Self::IsoMedia),
            [0x1A, 0x45, 0xDF, 0xA3, ..] => Some(Self::Matroska),
            [b'O', b'g', b'g', b'S', ..] => Some(Self::Ogg),
            _ => None,
        }
    }
}

/// The Decisions API MIME type for an upload the phone says is `declared`,
/// or `None` unless it is a format the capture page records for `kind` and
/// the file's first bytes (`head`, at least 12) agree.
pub fn upload_mime(kind: MediaKind, declared: &str, head: &[u8]) -> Option<&'static str> {
    let mime = decision_mime(kind, declared)?;
    let container = Container::of(head)?;
    UPLOADS
        .iter()
        .find(|(k, m, c)| *k == kind && *m == mime && *c == container)
        .map(|(_, mime, _)| *mime)
}

/// The file extension an upload is stored under, which also sets the type it
/// is served with.
pub fn file_extension(mime: &str) -> &'static str {
    match mime {
        "image/jpeg" => "jpg",
        "video/mp4" => "mp4",
        "video/mov" => "mov",
        "video/webm" | "audio/webm" => "webm",
        "audio/m4a" => "m4a",
        "audio/ogg" => "ogg",
        _ => "bin",
    }
}

/// The `Content-Type` a stored upload is played back with. Browsers know two of
/// the Decisions API names under other ones.
pub fn playback_mime(mime: &str) -> &str {
    match mime {
        "video/mov" => "video/quicktime",
        "audio/m4a" => "audio/mp4",
        other => other,
    }
}

/// Longest typed answer, in characters.
pub const MAX_ANSWER_CHARS: usize = 500;

/// Oldest location fix a `require_gps` or GPS checkpoint accepts.
pub const MAX_FIX_AGE_MS: u32 = 120_000;

/// A location fix from the phone. Its age comes from the phone's own clock (the
/// fix's timestamp against now), so a phone set to the wrong time still
/// reports it correctly. The server dates it from when the request arrives.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct GpsFix {
    pub lat: f64,
    pub lon: f64,
    pub accuracy_m: f64,
    pub age_ms: u32,
}

impl GpsFix {
    pub fn check(&self) -> Result<(), String> {
        let in_range = |n: f64, limit: f64| n.is_finite() && n.abs() <= limit;
        if !in_range(self.lat, 90.0) || !in_range(self.lon, 180.0) {
            return Err("The location is out of range".into());
        }
        if !(self.accuracy_m.is_finite() && self.accuracy_m >= 0.0) {
            return Err("The location's accuracy is out of range".into());
        }
        if self.age_ms > MAX_FIX_AGE_MS {
            return Err("The location is too old. Wait for a fresh fix and send again.".into());
        }
        Ok(())
    }
}

/// A typed answer as stored: trimmed, non-empty and at most
/// [`MAX_ANSWER_CHARS`] long.
pub fn answer_text(text: &str) -> Result<&str, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("Type an answer first".into());
    }
    if text.chars().count() > MAX_ANSWER_CHARS {
        return Err(format!(
            "Keep the answer under {MAX_ANSWER_CHARS} characters"
        ));
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(capture: CaptureMode) -> VerifySpec {
        VerifySpec {
            capture,
            ..VerifySpec::default()
        }
    }

    #[test]
    fn photos_ask_for_4_3_and_scale_to_1600() {
        let Some(CaptureProfile::Photo {
            camera,
            max_edge,
            jpeg_quality,
        }) = CaptureProfile::for_verify(&spec(CaptureMode::Photo))
        else {
            panic!("photo profile");
        };
        assert_eq!((camera.width, camera.height), (1920, 1440));
        assert_eq!(camera.frame_rate, None);
        assert_eq!((max_edge, jpeg_quality), (1600, 0.9));
        assert_eq!(photo_size(1920, 1440, max_edge), (1600, 1200));
        assert_eq!(photo_size(1080, 1920, max_edge), (900, 1600));
        assert_eq!(photo_size(4032, 3024, max_edge), (1600, 1200));
        // Never scaled up.
        assert_eq!(photo_size(1280, 720, max_edge), (1280, 720));
        assert_eq!(photo_size(0, 0, max_edge), (0, 0));
    }

    #[test]
    fn facing_follows_the_card() {
        let facing = |f| {
            let mut v = spec(CaptureMode::Photo);
            v.camera_facing = f;
            match CaptureProfile::for_verify(&v) {
                Some(CaptureProfile::Photo { camera, .. }) => (camera.facing, camera.switchable),
                _ => panic!("photo profile"),
            }
        };
        assert_eq!(facing(CameraFacing::Any), (Facing::Environment, true));
        assert_eq!(
            facing(CameraFacing::Environment),
            (Facing::Environment, false)
        );
        assert_eq!(facing(CameraFacing::User), (Facing::User, false));
    }

    #[test]
    fn video_is_720p_and_a_minute_fits_inline() {
        let mut v = spec(CaptureMode::Video);
        let profile = CaptureProfile::for_verify(&v).unwrap();
        let CaptureProfile::Video {
            camera,
            clip,
            video_bits_per_second,
            audio_bits_per_second,
        } = profile
        else {
            panic!("video profile");
        };
        assert_eq!(
            (camera.width, camera.height, camera.frame_rate),
            (1280, 720, Some(30))
        );
        assert_eq!(
            clip,
            ClipLength {
                min_secs: 0,
                max_secs: 60
            }
        );
        assert_eq!(
            (video_bits_per_second, audio_bits_per_second),
            (1_500_000, None)
        );
        // 60 s at 1.5 Mb/s is 11.25 MB; the cap leaves room but stays under 20 MB inline.
        assert_eq!(profile.max_bytes(), 15_062_500);

        v.audio = Some(true);
        v.min_secs = Some(3);
        v.max_secs = Some(500);
        let Some(CaptureProfile::Video {
            clip,
            audio_bits_per_second,
            ..
        }) = CaptureProfile::for_verify(&v)
        else {
            panic!("video profile");
        };
        assert_eq!(
            clip,
            ClipLength {
                min_secs: 3,
                max_secs: MAX_CLIP_SECS
            }
        );
        assert_eq!(audio_bits_per_second, Some(64_000));
    }

    #[test]
    fn audio_is_small_and_nothing_else_records() {
        let profile = CaptureProfile::for_verify(&spec(CaptureMode::Audio)).unwrap();
        assert_eq!(profile.kind(), MediaKind::Audio);
        assert_eq!(profile.max_bytes(), 1_300_000);
        for capture in [CaptureMode::Gps, CaptureMode::Text, CaptureMode::None] {
            assert_eq!(CaptureProfile::for_verify(&spec(capture)), None);
        }
    }

    #[test]
    fn profiles_cross_the_wire_tagged_by_kind() {
        let profile = CaptureProfile::for_verify(&spec(CaptureMode::Photo)).unwrap();
        let json = serde_json::to_value(profile).unwrap();
        assert_eq!(json["kind"], "photo");
        assert_eq!(json["camera"]["facing"], "environment");
        assert_eq!(
            serde_json::from_value::<CaptureProfile>(json).unwrap(),
            profile
        );
    }

    #[test]
    fn mime_types_are_the_real_format() {
        use MediaKind::*;
        assert_eq!(
            decision_mime(Video, "video/webm;codecs=vp9,opus"),
            Some("video/webm")
        );
        assert_eq!(
            decision_mime(Video, "video/mp4; codecs=\"avc1.42E01E, mp4a.40.2\""),
            Some("video/mp4")
        );
        assert_eq!(decision_mime(Video, "video/quicktime"), Some("video/mov"));
        assert_eq!(decision_mime(Audio, "audio/mp4"), Some("audio/m4a"));
        assert_eq!(
            decision_mime(Audio, "audio/webm;codecs=opus"),
            Some("audio/webm")
        );
        assert_eq!(decision_mime(Image, "IMAGE/JPEG"), Some("image/jpeg"));
        assert_eq!(decision_mime(Image, "image/jpg"), Some("image/jpeg"));
        // Generic or mismatched types are refused.
        assert_eq!(decision_mime(Image, "application/octet-stream"), None);
        assert_eq!(decision_mime(Image, "video/mp4"), None);
        assert_eq!(decision_mime(Audio, "video/webm"), None);
    }

    #[test]
    fn every_upload_fits_the_request_cap() {
        let mut v = spec(CaptureMode::Video);
        v.audio = Some(true);
        v.max_secs = Some(MAX_CLIP_SECS);
        let longest = CaptureProfile::for_verify(&v).unwrap();
        assert!(
            longest.max_bytes() + MB <= MAX_UPLOAD_BYTES,
            "{}",
            longest.max_bytes()
        );
        assert!(PHOTO_MAX_BYTES < MAX_UPLOAD_BYTES);
    }

    #[test]
    fn reports_must_fit_the_profile() {
        let photo = CaptureProfile::for_verify(&spec(CaptureMode::Photo)).unwrap();
        assert_eq!(
            photo.check(&CaptureMeta {
                width: Some(1600),
                height: Some(1200),
                ..Default::default()
            }),
            Ok(())
        );
        assert!(photo
            .check(&CaptureMeta {
                width: Some(0),
                ..Default::default()
            })
            .is_err());
        assert!(photo
            .check(&CaptureMeta {
                width: Some(20_000),
                ..Default::default()
            })
            .is_err());

        let mut v = spec(CaptureMode::Video);
        v.min_secs = Some(3);
        v.max_secs = Some(10);
        let clip = CaptureProfile::for_verify(&v).unwrap();
        let length = |ms| CaptureMeta {
            duration_ms: Some(ms),
            frame_rate: Some(30.0),
            ..Default::default()
        };
        assert_eq!(
            clip.check(&CaptureMeta::default()),
            Err("The recording's length is missing".into())
        );
        assert_eq!(
            clip.check(&length(1_000)),
            Err("Record at least 3 seconds".into())
        );
        assert_eq!(clip.check(&length(1_600)), Ok(()));
        assert_eq!(clip.check(&length(11_500)), Ok(()));
        assert_eq!(
            clip.check(&length(11_600)),
            Err("Record at most 10 seconds".into())
        );
        assert!(clip
            .check(&CaptureMeta {
                frame_rate: Some(0.0),
                ..length(5_000)
            })
            .is_err());
    }

    #[test]
    fn uploads_must_be_what_they_say() {
        use MediaKind::*;
        let jpeg = [
            0xFF, 0xD8, 0xFF, 0xE0, 0, 0x10, b'J', b'F', b'I', b'F', 0, 1,
        ];
        let mp4 = *b"\0\0\0\x20ftypisom";
        let webm = [
            0x1A, 0x45, 0xDF, 0xA3, 0x9F, 0x42, 0x86, 0x81, 1, 0x42, 0xF7, 0x81,
        ];
        let ogg = *b"OggS\0\x02\0\0\0\0\0\0";
        assert_eq!(upload_mime(Image, "image/jpeg", &jpeg), Some("image/jpeg"));
        assert_eq!(
            upload_mime(Video, "video/mp4;codecs=vp9", &mp4),
            Some("video/mp4")
        );
        assert_eq!(
            upload_mime(Video, "video/quicktime", &mp4),
            Some("video/mov")
        );
        assert_eq!(
            upload_mime(Video, "video/webm;codecs=vp8,opus", &webm),
            Some("video/webm")
        );
        assert_eq!(upload_mime(Audio, "audio/mp4", &mp4), Some("audio/m4a"));
        assert_eq!(
            upload_mime(Audio, "audio/webm;codecs=opus", &webm),
            Some("audio/webm")
        );
        assert_eq!(
            upload_mime(Audio, "audio/ogg;codecs=opus", &ogg),
            Some("audio/ogg")
        );
        // The bytes must match the declared type and the capture.
        assert_eq!(upload_mime(Image, "image/jpeg", &mp4), None);
        assert_eq!(upload_mime(Video, "video/webm", &mp4), None);
        assert_eq!(
            upload_mime(Image, "image/png", b"\x89PNG\r\n\x1a\n\0\0\0\0"),
            None
        );
        assert_eq!(upload_mime(Video, "video/mp4", &[0, 0]), None);
        assert_eq!(file_extension("audio/m4a"), "m4a");
        assert_eq!(file_extension("video/mov"), "mov");
    }

    #[test]
    fn video_sampling_stays_inside_the_frame_budget() {
        use MediaKind::*;
        let photo = media_options(Image, 0.0);
        assert_eq!(photo.resolution, Some(MediaResolution::UltraHigh));
        assert_eq!(photo.fps, None);
        assert_eq!(media_options(Video, 10.0).fps, Some(4.0));
        assert_eq!(media_options(Video, 60.0).fps, Some(4.0));
        assert_eq!(media_options(Video, 0.0).fps, Some(4.0));
        assert_eq!(
            media_options(Video, 60.0).resolution,
            Some(MediaResolution::High)
        );
        let long = media_options(Video, f32::from(MAX_CLIP_SECS)).fps.unwrap();
        assert_eq!(long, 2.97);
        assert!(long * VIDEO_FRAME_TOKENS * f32::from(MAX_CLIP_SECS) <= VIDEO_FRAME_TOKEN_BUDGET);
        assert_eq!(
            media_options(Audio, 30.0),
            MediaOptions {
                resolution: None,
                fps: None
            }
        );
    }

    #[test]
    fn fixes_and_answers_are_checked() {
        let fix = GpsFix {
            lat: -16.92,
            lon: 145.77,
            accuracy_m: 12.0,
            age_ms: 3_000,
        };
        assert_eq!(fix.check(), Ok(()));
        for bad in [
            GpsFix { lat: 91.0, ..fix },
            GpsFix {
                lon: f64::NAN,
                ..fix
            },
            GpsFix {
                accuracy_m: -1.0,
                ..fix
            },
            GpsFix {
                age_ms: MAX_FIX_AGE_MS + 1,
                ..fix
            },
        ] {
            assert!(bad.check().is_err(), "{bad:?}");
        }
        assert_eq!(answer_text("  Esplanade \n"), Ok("Esplanade"));
        assert!(answer_text(" \n ").is_err());
        assert!(answer_text(&"é".repeat(MAX_ANSWER_CHARS)).is_ok());
        assert!(answer_text(&"é".repeat(MAX_ANSWER_CHARS + 1)).is_err());
        assert_eq!(playback_mime("video/mov"), "video/quicktime");
        assert_eq!(playback_mime("audio/m4a"), "audio/mp4");
        assert_eq!(playback_mime("video/webm"), "video/webm");
    }
}
