//! What pages ask the server for. The functions here are Card Studio's own;
//! a game's are in the modules below, for a server that provides [`Cards`](crate::server::Cards) as
//! context.
//!
//! Card Studio's are authorized via `axum::Extension<CardStudioState>` so `gps-tag-server` enforces
//! its SQLite `admin_session` cookie while the standalone `card-studio` server
//! can run open on a trusted LAN with zero database dependencies.

pub mod evidence;
pub mod hand;
pub mod packs;
pub mod play;
pub mod review;
pub mod settings;

use leptos::prelude::*;

use crate::schema::{CardDef, LoadedPack, PackManifest, PackSummary};

#[cfg(feature = "ssr")]
use crate::storage;

#[cfg(feature = "ssr")]
async fn authorize_studio() -> Result<storage::CardStudioState, ServerFnError> {
    use axum::{http::HeaderMap, Extension};
    let Extension(studio) = leptos_axum::extract::<Extension<storage::CardStudioState>>()
        .await
        .map_err(|_| ServerFnError::new("CardStudioState missing from router extensions"))?;
    let headers = leptos_axum::extract::<HeaderMap>()
        .await
        .map_err(|_| ServerFnError::new("Request headers unavailable"))?;
    studio
        .authorize(&headers)
        .await
        .map_err(ServerFnError::new)?;
    Ok(studio)
}

#[server]
pub async fn studio_list_packs() -> Result<Vec<PackSummary>, ServerFnError> {
    let studio = authorize_studio().await?;
    Ok(storage::list_packs(&studio.packs_dir))
}

#[server]
pub async fn studio_get_pack(pack_id: String) -> Result<LoadedPack, ServerFnError> {
    let studio = authorize_studio().await?;
    storage::load_pack(&studio.packs_dir, &pack_id).map_err(ServerFnError::new)
}

#[server]
pub async fn studio_create_pack(
    pack_id: String,
    name: String,
    author: String,
    description: String,
) -> Result<LoadedPack, ServerFnError> {
    let studio = authorize_studio().await?;
    storage::create_pack(
        &studio.packs_dir,
        pack_id.trim(),
        &name,
        &author,
        &description,
    )
    .map_err(ServerFnError::new)
}

#[server]
pub async fn studio_duplicate_pack(
    src_pack_id: String,
    new_pack_id: String,
    new_name: String,
) -> Result<LoadedPack, ServerFnError> {
    let studio = authorize_studio().await?;
    storage::duplicate_pack(
        &studio.packs_dir,
        &src_pack_id,
        new_pack_id.trim(),
        &new_name,
    )
    .map_err(ServerFnError::new)
}

#[server]
pub async fn studio_delete_pack(pack_id: String) -> Result<(), ServerFnError> {
    let studio = authorize_studio().await?;
    storage::delete_pack(&studio.packs_dir, &pack_id).map_err(ServerFnError::new)
}

#[server(input = leptos::server_fn::codec::Json)]
pub async fn studio_save_pack_manifest(
    manifest: PackManifest,
    expected_rev: Option<String>,
) -> Result<LoadedPack, ServerFnError> {
    let studio = authorize_studio().await?;
    storage::save_pack_manifest_checked(&studio.packs_dir, &manifest, expected_rev.as_deref())
        .map_err(ServerFnError::new)
}

#[server(input = leptos::server_fn::codec::Json)]
pub async fn studio_save_pack_cards(
    pack_id: String,
    cards: Vec<CardDef>,
    expected_rev: Option<String>,
) -> Result<LoadedPack, ServerFnError> {
    let studio = authorize_studio().await?;
    storage::save_pack_cards_checked(&studio.packs_dir, &pack_id, &cards, expected_rev.as_deref())
        .map_err(ServerFnError::new)
}

#[server]
pub async fn studio_delete_pack_asset(
    pack_id: String,
    rel_path: String,
) -> Result<LoadedPack, ServerFnError> {
    let studio = authorize_studio().await?;
    storage::delete_pack_asset(&studio.packs_dir, &pack_id, &rel_path)
        .map_err(ServerFnError::new)?;
    storage::load_pack(&studio.packs_dir, &pack_id).map_err(ServerFnError::new)
}
