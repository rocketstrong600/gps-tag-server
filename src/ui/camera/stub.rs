//! The server build's stand-in for [`device`](super::device). The sheet only
//! opens on a tap, so none of this runs during server rendering; it keeps the
//! camera's view code shared between both builds.
use card_studio::capture::{CaptureMeta, CaptureProfile, Facing, GpsFix, UploadMeta};
use leptos::{html, prelude::*};

use super::{Blocked, Refused};

const BROWSER_ONLY: &str = "The camera runs in the browser.";

pub struct Stream;

impl Stream {
    pub async fn open(_: &CaptureProfile, _: Facing) -> Result<Self, Blocked> {
        Err(Blocked::Other(BROWSER_ONLY.into()))
    }

    pub fn show(&self, _: NodeRef<html::Video>) {}

    pub fn record(&self, _: &CaptureProfile) -> Result<Recording, String> {
        Err(BROWSER_ONLY.into())
    }
}

pub struct Recording;

impl Recording {
    pub fn elapsed_ms(&self) -> u32 {
        0
    }

    pub async fn finish(self) -> Result<Take, String> {
        Err(BROWSER_ONLY.into())
    }
}

pub struct Take;

#[derive(Clone)]
pub struct Evidence {
    pub meta: CaptureMeta,
}

impl Take {
    pub fn url(&self) -> String {
        String::new()
    }

    pub fn evidence(&self) -> Evidence {
        Evidence {
            meta: CaptureMeta::default(),
        }
    }
}

pub async fn snap(_: NodeRef<html::Video>, _: u32, _: f32) -> Result<Take, String> {
    Err(BROWSER_ONLY.into())
}

pub async fn locate() -> Result<GpsFix, String> {
    Err(BROWSER_ONLY.into())
}

pub async fn upload(
    _: &str,
    _: &UploadMeta,
    _: Evidence,
    _: impl Fn(f64) + 'static,
) -> Result<i64, Refused> {
    Err(Refused::other(BROWSER_ONLY.into()))
}

pub async fn upload_team_photo(
    _: crate::models::TeamPhotoStatus,
    _: Evidence,
    _: impl Fn(f64) + 'static,
) -> Result<(), Refused> {
    Err(Refused::other(BROWSER_ONLY.into()))
}
