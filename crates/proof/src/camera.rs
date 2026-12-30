//! The browser's side of taking evidence: the camera and microphone, photos and
//! clips, the phone's location, and uploading what was recorded.
//! [`sheet`](crate::sheet) is the viewfinder built on these.
//!
//! The server build has the same functions, which only return an error, so a
//! page's code compiles for both. Call them from a tap, never while rendering.
use flow::gps::Position;

use crate::capture::GpsFix;

#[cfg_attr(feature = "hydrate", path = "camera/device.rs")]
#[cfg_attr(not(feature = "hydrate"), path = "camera/stub.rs")]
mod device;

pub use device::{locate, snap, upload, upload_team_photo, Evidence, Recording, Stream, Take};

/// A fresh, accurate fix of where the phone is, for something other than proof.
pub async fn position() -> Result<Position, String> {
    let GpsFix { lat, lon, accuracy_m, .. } = locate().await?;
    Ok(Position { lat, lon, accuracy_m })
}

/// Why the camera or microphone didn't open.
#[derive(Clone, Debug, PartialEq)]
pub enum Blocked {
    /// The page isn't on HTTPS, so the browser hides the devices.
    Insecure,
    /// The player or the browser's settings refused.
    Denied,
    /// No such device, or none that fits.
    Missing,
    /// Another app holds it.
    Busy,
    Other(String),
}

impl Blocked {
    /// The reason in words, for `what`: "camera", "microphone", "camera and
    /// microphone" or "location".
    pub fn explain(&self, what: &str) -> String {
        match self {
            Self::Insecure => format!(
                "The {what} only works on a secure page. Open the game from its https:// address, then try again."
            ),
            Self::Denied => format!(
                "Access to the {what} is blocked. Allow it for this site in the browser's settings (tap the icon beside the address), then try again."
            ),
            Self::Missing => format!("The game can't find the {what} on this phone."),
            Self::Busy => format!("Another app is using the {what}. Close it, then try again."),
            Self::Other(detail) => format!("Couldn't open the {what}: {detail}"),
        }
    }
}

/// Why an upload didn't land.
#[derive(Clone, Debug, PartialEq)]
pub struct Refused {
    /// The capture token ran out; a new one may succeed.
    pub expired: bool,
    pub message: String,
}

impl Refused {
    pub fn other(message: String) -> Self {
        Self {
            expired: false,
            message,
        }
    }
}
