//! Disk storage, TOML loader/writer, safe HTTP asset/font serving, `.zip` import/export,
//! and starter pack seeding for self-contained Card Packs (`docs/CARD_PACKS.md`).

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    future::Future,
    io::{Cursor, Read, Write},
    path::{Path, PathBuf},
    pin::Pin,
    sync::Arc,
};

use axum::{
    extract::{DefaultBodyLimit, Multipart, Path as AxumPath, Query},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Extension, Json, Router,
};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use zip::{write::SimpleFileOptions, CompressionMethod, ZipArchive, ZipWriter};

use crate::schema::{
    is_valid_pack_id, validate_pack, CameraFacing, CaptureMode, CardActionSpec, CardDef,
    CardEconomy, CardEffectSpec, CardKind, CardTemplateDef, CardVarSpec, CardsFile, CheckpointDef,
    CheckpointMode, EvidenceShareMode, LoadedPack, PackManifest, PackMeta, PackSummary,
    NumberOrInput, PlayInputSpec, PlayInputType, ReviewerMode, TargetKind, TargetingSpec, TextAlign,
    TextOverflowMode, TextRegionDef, TextTransform, TextVAlign, UsedBy, VerifyCheckSpec, VerifySpec,
    PACK_SCHEMA_VERSION,
};

pub type AuthFuture<'a> = Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>>;

/// Pluggable request authorizer for Card Studio mutations & exports.
/// `gps-tag-server` enforces its SQLite `admin_session` cookie; standalone `card-studio`
/// runs open on a trusted LAN (or with an optional custom guard).
pub trait CardStudioAuthorizer: Send + Sync {
    fn authorize<'a>(&'a self, headers: &'a HeaderMap) -> AuthFuture<'a>;
}

struct OpenAuthorizer;
impl CardStudioAuthorizer for OpenAuthorizer {
    fn authorize<'a>(&'a self, _headers: &'a HeaderMap) -> AuthFuture<'a> {
        Box::pin(async { Ok(()) })
    }
}

/// Shared router extension (`axum::Extension<CardStudioState>`) consumed by both
/// `card_studio::api` Leptos server functions and `card_studio::storage` Axum routes.
#[derive(Clone)]
pub struct CardStudioState {
    pub packs_dir: String,
    authorizer: Arc<dyn CardStudioAuthorizer>,
}

impl CardStudioState {
    pub fn open(packs_dir: impl Into<String>) -> Self {
        Self {
            packs_dir: packs_dir.into(),
            authorizer: Arc::new(OpenAuthorizer),
        }
    }

    pub fn with_authorizer(
        packs_dir: impl Into<String>,
        authorizer: Arc<dyn CardStudioAuthorizer>,
    ) -> Self {
        Self {
            packs_dir: packs_dir.into(),
            authorizer,
        }
    }

    pub async fn authorize(&self, headers: &HeaderMap) -> Result<(), String> {
        self.authorizer.authorize(headers).await
    }
}

pub fn hex_sha256(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Reusable Axum routes for Card Studio asset serving, uploads, and `.zip` import/export.
/// Requires `.layer(Extension(CardStudioState::...))` on the parent router.
pub fn routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    Router::new()
        .route(
            "/api/packs/{pack_id}/assets",
            post(upload_asset_handler).layer(DefaultBodyLimit::max(10 * 1024 * 1024)),
        )
        .route("/api/packs/{pack_id}/assets/{*rel_path}", get(asset_handler))
        .route("/api/packs/{pack_id}/export", get(export_zip_handler))
        .route(
            "/api/packs/import",
            post(import_zip_handler).layer(DefaultBodyLimit::max(28 * 1024 * 1024)),
        )
}

pub const MAX_ASSET_BYTES: usize = 8 * 1024 * 1024; // 8 MiB per image/font
pub const MAX_ZIP_BYTES: usize = 25 * 1024 * 1024; // 25 MiB compressed upload
pub const MAX_ZIP_UNCOMPRESSED_BYTES: u64 = 50 * 1024 * 1024; // 50 MiB total extracted
pub const MAX_ZIP_ENTRIES: usize = 256;

/// Allowed asset extensions and their HTTP `Content-Type`.
pub fn asset_content_type(rel_path: &str) -> Option<&'static str> {
    let ext = Path::new(rel_path)
        .extension()
        .and_then(|e| e.to_str())?
        .to_ascii_lowercase();
    match ext.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        "svg" => Some("image/svg+xml"),
        "woff2" => Some("font/woff2"),
        "woff" => Some("font/woff"),
        "ttf" => Some("font/ttf"),
        "otf" => Some("font/otf"),
        // Licence and attribution notes, such as a bundled font's OFL text.
        "txt" => Some("text/plain; charset=utf-8"),
        _ => None,
    }
}

/// Sanitize a pack-relative asset path (e.g. `"assets/front_challenge.svg"` or `"front_challenge.svg"`
/// when coming from `/api/packs/{id}/assets/{*rel}`). Returns normalized `"assets/..."` string.
pub fn sanitize_asset_rel_path(raw: &str, expect_assets_prefix: bool) -> Result<String, String> {
    let trimmed = raw.trim().trim_start_matches("./");
    if trimmed.is_empty() || trimmed.contains('\\') || trimmed.contains('\0') || trimmed.starts_with('/') {
        return Err(format!("Invalid asset path '{raw}'"));
    }
    let normalized = if expect_assets_prefix {
        trimmed
            .strip_prefix("assets/")
            .ok_or_else(|| format!("Asset path '{raw}' must live under assets/"))?
    } else {
        trimmed.strip_prefix("assets/").unwrap_or(trimmed)
    };
    if normalized.is_empty() {
        return Err("Empty asset filename".to_string());
    }

    let mut clean_parts = Vec::new();
    for seg in normalized.split('/') {
        if seg.is_empty()
            || seg == "."
            || seg == ".."
            || seg.starts_with('.')
            || !seg
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        {
            return Err(format!("Unsafe asset path segment '{seg}' in '{raw}'"));
        }
        clean_parts.push(seg);
    }
    let rel = format!("assets/{}", clean_parts.join("/"));
    if asset_content_type(&rel).is_none() {
        return Err(format!(
            "Unsupported asset file type '{rel}' (allowed: png, jpg, webp, svg, woff2, woff, ttf, otf, txt)"
        ));
    }
    Ok(rel)
}

fn ensure_valid_pack_id(pack_id: &str) -> Result<(), String> {
    if !is_valid_pack_id(pack_id) {
        return Err(format!(
            "Invalid pack id '{pack_id}' (use lowercase [a-z0-9_-], max 64 chars)"
        ));
    }
    Ok(())
}

/// Collect all valid relative asset paths (`assets/...`) inside `pack_dir`.
fn collect_pack_assets(pack_dir: &Path) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let assets_root = pack_dir.join("assets");
    if !assets_root.is_dir() {
        return out;
    }
    let Ok(root_canon) = fs::canonicalize(&assets_root) else {
        return out;
    };
    collect_assets_recursive(&root_canon, &root_canon, &mut out);
    out
}

fn collect_assets_recursive(root_canon: &Path, dir: &Path, out: &mut BTreeSet<String>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            collect_assets_recursive(root_canon, &path, out);
        } else if meta.is_file() {
            if let Ok(rel) = path.strip_prefix(root_canon) {
                if let Some(rel_str) = rel.to_str() {
                    let candidate = format!("assets/{}", rel_str.replace('\\', "/"));
                    if let Ok(clean) = sanitize_asset_rel_path(&candidate, true) {
                        out.insert(clean);
                    }
                }
            }
        }
    }
}

/// Compute a deterministic SHA-256 content revision over `pack.toml`, `cards.toml`,
/// and all sorted `cards/*.toml` files in `pack_dir`, for optimistic concurrency.
pub fn compute_pack_revision(pack_dir: &Path) -> String {
    let mut hasher = Sha256::new();
    let mut hash_file = |label: &str, path: &Path| {
        if let Ok(bytes) = fs::read(path) {
            hasher.update(label.as_bytes());
            hasher.update(b"\0");
            hasher.update((bytes.len() as u64).to_le_bytes());
            hasher.update(&bytes);
            hasher.update(b"\0");
        }
    };
    hash_file("pack.toml", &pack_dir.join("pack.toml"));
    hash_file("cards.toml", &pack_dir.join("cards.toml"));
    let cards_subdir = pack_dir.join("cards");
    if cards_subdir.is_dir() {
        let mut toml_files: Vec<PathBuf> = fs::read_dir(&cards_subdir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file() && p.extension().and_then(|e| e.to_str()) == Some("toml"))
            .collect();
        toml_files.sort();
        for p in toml_files {
            if let Some(fname) = p.file_name().and_then(|n| n.to_str()) {
                hash_file(&format!("cards/{fname}"), &p);
            }
        }
    }
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Load and validate a single pack from any directory on disk.
pub fn load_pack_from_dir(pack_dir: &Path, expected_id: Option<&str>) -> Result<LoadedPack, String> {
    let manifest_path = pack_dir.join("pack.toml");
    let manifest_raw = fs::read_to_string(&manifest_path)
        .map_err(|e| format!("Could not read {}: {e}", manifest_path.display()))?;
    let manifest: PackManifest = toml::from_str(&manifest_raw)
        .map_err(|e| format!("Invalid pack.toml in {}: {e}", pack_dir.display()))?;

    if let Some(exp) = expected_id {
        if manifest.pack.id != exp {
            return Err(format!(
                "Pack directory '{}' does not match pack.toml id '{}'",
                exp, manifest.pack.id
            ));
        }
    }

    let mut cards = Vec::new();
    let mut parse_errors = Vec::new();

    // Load top-level `cards.toml` if present
    let root_cards_path = pack_dir.join("cards.toml");
    if root_cards_path.is_file() {
        match fs::read_to_string(&root_cards_path)
            .map_err(|e| format!("Read cards.toml failed: {e}"))
            .and_then(|raw| {
                toml::from_str::<CardsFile>(&raw)
                    .map_err(|e| format!("Invalid cards.toml: {e}"))
            }) {
            Ok(file) => cards.extend(file.cards),
            Err(err) => parse_errors.push(err),
        }
    }

    // Load split `cards/*.toml` files in deterministic alphabetical order
    let cards_subdir = pack_dir.join("cards");
    if cards_subdir.is_dir() {
        let mut toml_files: Vec<PathBuf> = fs::read_dir(&cards_subdir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file() && p.extension().and_then(|e| e.to_str()) == Some("toml"))
            .collect();
        toml_files.sort();
        for file_path in toml_files {
            let fname = file_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("cards/*.toml");
            match fs::read_to_string(&file_path)
                .map_err(|e| format!("Read cards/{fname} failed: {e}"))
                .and_then(|raw| {
                    toml::from_str::<CardsFile>(&raw)
                        .map_err(|e| format!("Invalid cards/{fname}: {e}"))
                }) {
                Ok(file) => cards.extend(file.cards),
                Err(err) => parse_errors.push(err),
            }
        }
    }

    let assets_set = collect_pack_assets(pack_dir);
    let mut validation = validate_pack(&manifest, &cards, &assets_set);
    validation.errors.splice(0..0, parse_errors);
    let revision = compute_pack_revision(pack_dir);

    Ok(LoadedPack {
        manifest,
        cards,
        assets: assets_set.into_iter().collect(),
        validation,
        revision,
    })
}

/// Load a pack by `pack_id` from `packs_dir`.
pub fn load_pack(packs_dir: &str, pack_id: &str) -> Result<LoadedPack, String> {
    ensure_valid_pack_id(pack_id)?;
    let dir = Path::new(packs_dir).join(pack_id);
    if !dir.is_dir() {
        return Err(format!("Pack '{pack_id}' not found"));
    }
    load_pack_from_dir(&dir, Some(pack_id))
}

/// List all packs found under `packs_dir` sorted by pack name.
pub fn list_packs(packs_dir: &str) -> Vec<PackSummary> {
    let Ok(entries) = fs::read_dir(packs_dir) else {
        return Vec::new();
    };
    let mut summaries = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !is_valid_pack_id(name) {
            continue;
        }
        match load_pack_from_dir(&path, Some(name)) {
            Ok(pack) => summaries.push(pack.summary()),
            Err(err) => {
                // Surface unreadable packs as diagnostic rows instead of hiding them (C2).
                summaries.push(PackSummary {
                    id: name.to_string(),
                    name: format!("{name} (Unreadable)"),
                    version: "?".to_string(),
                    author: String::new(),
                    description: err,
                    enabled_by_default: false,
                    card_count: 0,
                    challenge_count: 0,
                    curse_count: 0,
                    powerup_count: 0,
                    template_count: 0,
                    channel_count: 0,
                    error_count: 1,
                    warning_count: 0,
                });
            }
        }
    }
    summaries.sort_by_key(|pack| pack.name.to_lowercase());
    summaries
}

/// Write `pack.toml` cleanly back to disk (without revision check — for creation/seeding).
pub fn save_pack_manifest(packs_dir: &str, manifest: &PackManifest) -> Result<LoadedPack, String> {
    save_pack_manifest_checked(packs_dir, manifest, None)
}

/// Write `pack.toml` atomically, verifying `expected_rev` matches disk if provided.
pub fn save_pack_manifest_checked(
    packs_dir: &str,
    manifest: &PackManifest,
    expected_rev: Option<&str>,
) -> Result<LoadedPack, String> {
    ensure_valid_pack_id(&manifest.pack.id)?;
    let dir = Path::new(packs_dir).join(&manifest.pack.id);
    fs::create_dir_all(dir.join("assets"))
        .map_err(|e| format!("Could not create pack directory: {e}"))?;

    if let Some(exp) = expected_rev.filter(|s| !s.is_empty()) {
        let current = compute_pack_revision(&dir);
        if current != exp {
            return Err(
                "Conflict: this pack was modified on disk (in another tab, server, or editor) since you loaded it. Reload the pack before saving so you don't overwrite newer changes."
                    .to_string(),
            );
        }
    }

    let toml_text = toml::to_string_pretty(manifest)
        .map_err(|e| format!("Failed to serialize pack.toml: {e}"))?;
    let tmp_path = dir.join(format!(".pack.toml.tmp-{}", uuid::Uuid::new_v4()));
    fs::write(&tmp_path, toml_text)
        .map_err(|e| format!("Failed to write temporary pack.toml: {e}"))?;
    if let Err(e) = fs::rename(&tmp_path, dir.join("pack.toml")) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("Failed to replace pack.toml: {e}"));
    }

    load_pack(packs_dir, &manifest.pack.id)
}

/// Check whether existing `cards.toml` or any `cards/*.toml` in `dir` fails to parse.
/// Used as a write barrier so Card Studio never overwrites or deletes broken hand-edited TOML files.
fn existing_card_parse_errors(pack_dir: &Path) -> Vec<String> {
    let mut errs = Vec::new();
    let root_cards_path = pack_dir.join("cards.toml");
    if root_cards_path.is_file() {
        if let Err(e) = fs::read_to_string(&root_cards_path)
            .map_err(|e| format!("Read cards.toml failed: {e}"))
            .and_then(|raw| {
                toml::from_str::<CardsFile>(&raw)
                    .map_err(|e| format!("Invalid cards.toml: {e}"))
            })
        {
            errs.push(e);
        }
    }
    let cards_subdir = pack_dir.join("cards");
    if cards_subdir.is_dir() {
        let mut toml_files: Vec<PathBuf> = fs::read_dir(&cards_subdir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file() && p.extension().and_then(|e| e.to_str()) == Some("toml"))
            .collect();
        toml_files.sort();
        for file_path in toml_files {
            let fname = file_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("cards/*.toml");
            if let Err(e) = fs::read_to_string(&file_path)
                .map_err(|e| format!("Read cards/{fname} failed: {e}"))
                .and_then(|raw| {
                    toml::from_str::<CardsFile>(&raw)
                        .map_err(|e| format!("Invalid cards/{fname}: {e}"))
                })
            {
                errs.push(e);
            }
        }
    }
    errs
}

/// Write all cards for a pack cleanly into `cards.toml` (clearing any old split `cards/*.toml`
/// so Card Studio saves never produce duplicate card definitions).
/// Refuses to overwrite if existing disk card files failed to parse (C3 write barrier).
pub fn save_pack_cards(
    packs_dir: &str,
    pack_id: &str,
    cards: &[CardDef],
) -> Result<LoadedPack, String> {
    save_pack_cards_checked(packs_dir, pack_id, cards, None)
}

/// Write all cards atomically, verifying `expected_rev` matches disk if provided.
pub fn save_pack_cards_checked(
    packs_dir: &str,
    pack_id: &str,
    cards: &[CardDef],
    expected_rev: Option<&str>,
) -> Result<LoadedPack, String> {
    ensure_valid_pack_id(pack_id)?;
    let dir = Path::new(packs_dir).join(pack_id);
    if !dir.join("pack.toml").is_file() {
        return Err(format!("Pack '{pack_id}' not found"));
    }

    let parse_errs = existing_card_parse_errors(&dir);
    if !parse_errs.is_empty() {
        return Err(format!(
            "Refusing to overwrite cards because existing TOML file(s) on disk failed to parse (fix them on disk first to avoid data loss):\n- {}",
            parse_errs.join("\n- ")
        ));
    }

    if let Some(exp) = expected_rev.filter(|s| !s.is_empty()) {
        let current = compute_pack_revision(&dir);
        if current != exp {
            return Err(
                "Conflict: this pack changed on disk (in another tab, server, or split file) since you loaded it. Reload before saving so you don't overwrite newer changes."
                    .to_string(),
            );
        }
    }

    if let Some(problem) = cards.iter().find_map(crate::registry::null_param) {
        return Err(problem);
    }
    let file = CardsFile {
        cards: cards.to_vec(),
    };
    let toml_text = toml::to_string_pretty(&file)
        .map_err(|e| format!("Failed to serialize cards.toml: {e}"))?;
    let tmp_path = dir.join(format!(".cards.toml.tmp-{}", uuid::Uuid::new_v4()));
    fs::write(&tmp_path, toml_text)
        .map_err(|e| format!("Failed to write temporary cards.toml: {e}"))?;
    if let Err(e) = fs::rename(&tmp_path, dir.join("cards.toml")) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("Failed to replace cards.toml: {e}"));
    }

    // Remove legacy split files if Card Studio consolidated them into `cards.toml`.
    // Only remove `.toml` files we actually migrated, then remove `cards/` if empty.
    let split_dir = dir.join("cards");
    if split_dir.is_dir() {
        let entries = fs::read_dir(&split_dir)
            .map_err(|e| format!("Saved cards.toml, but could not inspect legacy cards/: {e}"))?;
        let mut remaining_non_toml = false;
        for entry in entries {
            let entry = entry
                .map_err(|e| format!("Saved cards.toml, but failed reading cards/ entry: {e}"))?;
            let path = entry.path();
            if path.is_file() && path.extension().and_then(|e| e.to_str()) == Some("toml") {
                fs::remove_file(&path).map_err(|e| {
                    format!(
                        "Saved cards.toml, but could not remove migrated split file '{}': {e}",
                        path.display()
                    )
                })?;
            } else {
                remaining_non_toml = true;
            }
        }
        if !remaining_non_toml {
            fs::remove_dir(&split_dir).map_err(|e| {
                format!("Saved cards.toml, but could not remove empty legacy cards/ dir: {e}")
            })?;
        }
    }

    load_pack(packs_dir, pack_id)
}

/// Create a new empty pack with default starter SVG artwork and base templates.
pub fn create_pack(
    packs_dir: &str,
    pack_id: &str,
    name: &str,
    author: &str,
    description: &str,
) -> Result<LoadedPack, String> {
    ensure_valid_pack_id(pack_id)?;
    let dir = Path::new(packs_dir).join(pack_id);
    if dir.exists() {
        return Err(format!("Pack '{pack_id}' already exists"));
    }
    fs::create_dir_all(dir.join("assets"))
        .map_err(|e| format!("Could not create pack directory: {e}"))?;

    write_default_svg_assets(&dir)?;
    let manifest = PackManifest {
        schema_version: PACK_SCHEMA_VERSION,
        pack: PackMeta {
            id: pack_id.to_string(),
            name: if name.trim().is_empty() {
                pack_id.to_string()
            } else {
                name.trim().to_string()
            },
            version: "1.0.0".to_string(),
            author: author.trim().to_string(),
            description: description.trim().to_string(),
            // Draft packs default disabled so incomplete work never auto-joins a game.
            enabled_by_default: false,
        },
        fonts: BTreeMap::new(),
        channels: crate::schema::default_curse_channels(),
        templates: default_starter_templates(),
    };
    save_pack_manifest(packs_dir, &manifest)?;
    save_pack_cards(packs_dir, pack_id, &[])
}

/// Duplicate an existing pack under `new_pack_id` and `new_name`.
pub fn duplicate_pack(
    packs_dir: &str,
    src_pack_id: &str,
    new_pack_id: &str,
    new_name: &str,
) -> Result<LoadedPack, String> {
    ensure_valid_pack_id(src_pack_id)?;
    ensure_valid_pack_id(new_pack_id)?;
    let src_dir = Path::new(packs_dir).join(src_pack_id);
    let dst_dir = Path::new(packs_dir).join(new_pack_id);
    if !src_dir.is_dir() {
        return Err(format!("Source pack '{src_pack_id}' not found"));
    }
    if dst_dir.exists() {
        return Err(format!("Target pack '{new_pack_id}' already exists"));
    }

    let mut loaded = load_pack(packs_dir, src_pack_id)?;
    fs::create_dir_all(dst_dir.join("assets"))
        .map_err(|e| format!("Could not create target pack dir: {e}"))?;

    for asset in &loaded.assets {
        let src_file = src_dir.join(asset);
        let dst_file = dst_dir.join(asset);
        if let Some(parent) = dst_file.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("Create asset subdir failed: {e}"))?;
        }
        fs::copy(&src_file, &dst_file)
            .map_err(|e| format!("Copy asset '{asset}' failed: {e}"))?;
    }

    loaded.manifest.pack.id = new_pack_id.to_string();
    loaded.manifest.pack.name = if new_name.trim().is_empty() {
        format!("{} (Copy)", loaded.manifest.pack.name)
    } else {
        new_name.trim().to_string()
    };
    // Duplicated draft packs default disabled until explicitly enabled for a game.
    loaded.manifest.pack.enabled_by_default = false;

    save_pack_manifest(packs_dir, &loaded.manifest)?;
    save_pack_cards(packs_dir, new_pack_id, &loaded.cards)
}

/// Delete a pack directory from `packs_dir`.
pub fn delete_pack(packs_dir: &str, pack_id: &str) -> Result<(), String> {
    ensure_valid_pack_id(pack_id)?;
    let dir = Path::new(packs_dir).join(pack_id);
    if !dir.is_dir() {
        return Err(format!("Pack '{pack_id}' not found"));
    }
    fs::remove_dir_all(&dir).map_err(|e| format!("Could not delete pack '{pack_id}': {e}"))
}

/// Save an uploaded image/font asset into `<packs_dir>/<pack_id>/assets/...`.
pub fn save_pack_asset(
    packs_dir: &str,
    pack_id: &str,
    rel_path: &str,
    bytes: &[u8],
) -> Result<String, String> {
    ensure_valid_pack_id(pack_id)?;
    if bytes.is_empty() || bytes.len() > MAX_ASSET_BYTES {
        return Err(format!(
            "Asset size must be between 1 byte and {} MiB",
            MAX_ASSET_BYTES / (1024 * 1024)
        ));
    }
    let clean_rel = sanitize_asset_rel_path(rel_path, false)?;
    let pack_dir = Path::new(packs_dir).join(pack_id);
    if !pack_dir.join("pack.toml").is_file() {
        return Err(format!("Pack '{pack_id}' not found"));
    }
    let dst = pack_dir.join(&clean_rel);
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Create asset dir failed: {e}"))?;
    }
    fs::write(&dst, bytes).map_err(|e| format!("Write asset failed: {e}"))?;
    Ok(clean_rel)
}

/// Delete an asset file from `<packs_dir>/<pack_id>/assets/...`.
pub fn delete_pack_asset(packs_dir: &str, pack_id: &str, rel_path: &str) -> Result<(), String> {
    let rel = sanitize_asset_rel_path(rel_path, false)?;
    let path = resolve_asset_disk_path(packs_dir, pack_id, &rel)?;
    let pack = load_pack(packs_dir, pack_id)?;
    if pack.asset_references().contains_key(&rel) {
        return Err(format!("'{rel}' is in use. Remove its references and save the pack first."));
    }
    fs::remove_file(&path).map_err(|e| format!("Delete asset failed: {e}"))
}

/// Resolve and canonically contain an asset path inside `<packs_dir>/<pack_id>/assets/`.
pub fn resolve_asset_disk_path(
    packs_dir: &str,
    pack_id: &str,
    rel_path: &str,
) -> Result<PathBuf, String> {
    ensure_valid_pack_id(pack_id)?;
    let clean_rel = sanitize_asset_rel_path(rel_path, false)?;
    let assets_dir = Path::new(packs_dir).join(pack_id).join("assets");
    let assets_canon =
        fs::canonicalize(&assets_dir).map_err(|_| format!("Pack '{pack_id}' assets not found"))?;
    let sub_rel = clean_rel.strip_prefix("assets/").unwrap_or(&clean_rel);
    let file_canon = fs::canonicalize(assets_canon.join(sub_rel))
        .map_err(|_| format!("Asset '{clean_rel}' not found"))?;
    if !file_canon.starts_with(&assets_canon) {
        return Err("Asset path escapes pack assets directory".to_string());
    }
    Ok(file_canon)
}

/// Export a pack directory as a `.zip` archive in memory.
pub fn export_pack_zip(packs_dir: &str, pack_id: &str) -> Result<Vec<u8>, String> {
    let loaded = load_pack(packs_dir, pack_id)?;
    let pack_dir = Path::new(packs_dir).join(pack_id);
    let mut buf = Cursor::new(Vec::new());
    {
        let mut zip = ZipWriter::new(&mut buf);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

        let add_file = |zip: &mut ZipWriter<&mut Cursor<Vec<u8>>>,
                        disk: &Path,
                        entry_name: &str|
         -> Result<(), String> {
            let bytes =
                fs::read(disk).map_err(|e| format!("Read '{}' failed: {e}", disk.display()))?;
            zip.start_file(entry_name, opts)
                .map_err(|e| format!("Zip start_file '{entry_name}' failed: {e}"))?;
            zip.write_all(&bytes)
                .map_err(|e| format!("Zip write '{entry_name}' failed: {e}"))?;
            Ok(())
        };

        add_file(
            &mut zip,
            &pack_dir.join("pack.toml"),
            &format!("{pack_id}/pack.toml"),
        )?;

        let root_cards = pack_dir.join("cards.toml");
        if root_cards.is_file() {
            add_file(&mut zip, &root_cards, &format!("{pack_id}/cards.toml"))?;
        }
        let split_dir = pack_dir.join("cards");
        if split_dir.is_dir() {
            let mut files: Vec<PathBuf> = fs::read_dir(&split_dir)
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_file() && p.extension().and_then(|e| e.to_str()) == Some("toml"))
                .collect();
            files.sort();
            for f in files {
                if let Some(fname) = f.file_name().and_then(|n| n.to_str()) {
                    add_file(&mut zip, &f, &format!("{pack_id}/cards/{fname}"))?;
                }
            }
        }

        for asset in &loaded.assets {
            let disk = resolve_asset_disk_path(packs_dir, pack_id, asset)?;
            add_file(&mut zip, &disk, &format!("{pack_id}/{asset}"))?;
        }

        zip.finish()
            .map_err(|e| format!("Failed to finalize zip archive: {e}"))?;
    }

    Ok(buf.into_inner())
}

/// Safely validate and import a `.zip` pack archive into `packs_dir`.
pub fn import_pack_zip(
    packs_dir: &str,
    zip_bytes: &[u8],
    overwrite: bool,
) -> Result<LoadedPack, String> {
    if zip_bytes.is_empty() || zip_bytes.len() > MAX_ZIP_BYTES {
        return Err(format!(
            "Zip archive must be between 1 byte and {} MiB",
            MAX_ZIP_BYTES / (1024 * 1024)
        ));
    }

    let mut archive = ZipArchive::new(Cursor::new(zip_bytes))
        .map_err(|e| format!("Invalid zip archive: {e}"))?;
    if archive.is_empty() || archive.len() > MAX_ZIP_ENTRIES {
        return Err(format!(
            "Zip archive entry count ({}) must be between 1 and {MAX_ZIP_ENTRIES}",
            archive.len()
        ));
    }

    // Collect non-directory file entry paths and detect an optional single top-level wrapper folder.
    let mut raw_paths = Vec::new();
    for i in 0..archive.len() {
        let file = archive
            .by_index(i)
            .map_err(|e| format!("Read zip entry #{i} failed: {e}"))?;
        let name = file.name().to_string();
        if name.contains('\\') || name.contains('\0') || name.starts_with('/') {
            return Err(format!("Unsafe zip path '{name}'"));
        }
        if name.split('/').any(|seg| seg == "..") {
            return Err(format!("Path traversal rejected in zip entry '{name}'"));
        }
        if file.is_symlink() {
            return Err(format!("Symlinks are not allowed in pack zip ('{name}')"));
        }
        if !file.is_dir() {
            raw_paths.push((i, name));
        }
    }

    let strip_prefix: Option<String> = {
        let first_segments: BTreeSet<&str> = raw_paths
            .iter()
            .filter_map(|(_, n)| n.split('/').next())
            .collect();
        let all_nested = raw_paths.iter().all(|(_, n)| n.contains('/'));
        if all_nested && first_segments.len() == 1 {
            Some(format!("{}/", first_segments.into_iter().next().unwrap()))
        } else {
            None
        }
    };

    fs::create_dir_all(packs_dir).map_err(|e| format!("Create packs_dir failed: {e}"))?;
    let staging = Path::new(packs_dir).join(format!(".import-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&staging).map_err(|e| format!("Create staging dir failed: {e}"))?;

    let result = (|| -> Result<LoadedPack, String> {
        let mut total_bytes: u64 = 0;
        let mut seen_rel: BTreeSet<String> = BTreeSet::new();

        for (idx, full_name) in raw_paths {
            let rel = match &strip_prefix {
                Some(p) => full_name.strip_prefix(p).unwrap_or(&full_name),
                None => full_name.as_str(),
            };
            // Skip macOS metadata clutter if zipped from Finder
            if rel.starts_with("__MACOSX/") || rel.ends_with("/.DS_Store") || rel == ".DS_Store" {
                continue;
            }

            // Allow only pack.toml, cards.toml, cards/<name>.toml, or sanitized assets/**
            let clean_rel = if rel == "pack.toml" || rel == "cards.toml" {
                rel.to_string()
            } else if let Some(sub) = rel.strip_prefix("cards/") {
                if sub.is_empty()
                    || sub.contains('/')
                    || sub.starts_with('.')
                    || !sub.ends_with(".toml")
                    || !sub
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
                {
                    return Err(format!("Unsupported cards file '{rel}' in zip"));
                }
                format!("cards/{sub}")
            } else if rel.starts_with("assets/") {
                sanitize_asset_rel_path(rel, true)?
            } else {
                return Err(format!(
                    "Unexpected file '{rel}' in pack zip (only pack.toml, cards.toml, cards/*.toml, and assets/* are allowed)"
                ));
            };

            if !seen_rel.insert(clean_rel.clone()) {
                return Err(format!("Duplicate archive entry '{clean_rel}' in pack zip"));
            }

            let mut entry = archive
                .by_index(idx)
                .map_err(|e| format!("Open zip entry '{rel}' failed: {e}"))?;

            let mut data = Vec::new();
            let max_entry = if clean_rel.starts_with("assets/") {
                MAX_ASSET_BYTES as u64
            } else {
                2 * 1024 * 1024
            };
            entry
                .by_ref()
                .take(max_entry + 1)
                .read_to_end(&mut data)
                .map_err(|e| format!("Decompress '{rel}' failed: {e}"))?;
            if data.len() as u64 > max_entry {
                return Err(format!("Entry '{rel}' exceeds maximum allowed file size"));
            }
            total_bytes = total_bytes
                .checked_add(data.len() as u64)
                .ok_or_else(|| "Zip uncompressed size overflow".to_string())?;
            if total_bytes > MAX_ZIP_UNCOMPRESSED_BYTES {
                return Err(format!(
                    "Zip uncompressed size exceeds {} MiB limit",
                    MAX_ZIP_UNCOMPRESSED_BYTES / (1024 * 1024)
                ));
            }

            let dst = staging.join(&clean_rel);
            if let Some(parent) = dst.parent() {
                fs::create_dir_all(parent).map_err(|e| format!("Create staging subdir: {e}"))?;
            }
            fs::write(&dst, &data).map_err(|e| format!("Write '{clean_rel}' failed: {e}"))?;
        }

        let loaded = load_pack_from_dir(&staging, None)?;
        if !loaded.validation.is_valid() {
            return Err(format!(
                "Pack validation failed:\n- {}",
                loaded.validation.errors.join("\n- ")
            ));
        }

        let pack_id = loaded.manifest.pack.id.clone();
        ensure_valid_pack_id(&pack_id)?;
        let final_dir = Path::new(packs_dir).join(&pack_id);
        let mut backup_dir: Option<PathBuf> = None;
        if final_dir.exists() {
            if !overwrite {
                return Err(format!(
                    "Pack '{pack_id}' already exists (enable overwrite to replace it)"
                ));
            }
            let bak = Path::new(packs_dir).join(format!(".backup-{}-{}", pack_id, uuid::Uuid::new_v4()));
            fs::rename(&final_dir, &bak)
                .map_err(|e| format!("Could not back up existing pack '{pack_id}': {e}"))?;
            backup_dir = Some(bak);
        }
        if let Err(e) = fs::rename(&staging, &final_dir) {
            if let Some(bak) = backup_dir {
                let _ = fs::rename(&bak, &final_dir);
            }
            return Err(format!("Could not finalize imported pack '{pack_id}': {e}"));
        }
        if let Some(bak) = backup_dir {
            let _ = fs::remove_dir_all(&bak);
        }

        load_pack(packs_dir, &pack_id)
    })();

    if result.is_err() {
        let _ = fs::remove_dir_all(&staging);
    }
    result
}

/// Ensure `packs_dir` exists and seed `packs/starter-pack/` ONLY when `packs_dir`
/// contains no existing pack directories at all (never overwrite a damaged pack, C2).
pub fn ensure_starter_pack(packs_dir: &str) {
    let dir = Path::new(packs_dir);
    if let Err(e) = fs::create_dir_all(dir) {
        eprintln!("Could not create packs_dir '{}': {e}", dir.display());
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        eprintln!("Could not inspect packs_dir '{}'; skipping starter seed", dir.display());
        return;
    };
    let has_any_pack_dir = entries.flatten().any(|entry| {
        let p = entry.path();
        if !p.is_dir() {
            return false;
        }
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            return true;
        };
        !name_str.starts_with('.')
    });
    if has_any_pack_dir {
        return;
    }
    if let Err(e) = seed_starter_pack(packs_dir) {
        eprintln!("Could not seed starter pack: {e}");
    }
}

fn seed_starter_pack(packs_dir: &str) -> Result<LoadedPack, String> {
    let pack_id = "starter-pack";
    let dir = Path::new(packs_dir).join(pack_id);
    if dir.exists() {
        return Err(format!(
            "Refusing to seed starter-pack: '{}' already exists",
            dir.display()
        ));
    }
    fs::create_dir_all(dir.join("assets"))
        .map_err(|e| format!("Create starter-pack dir failed: {e}"))?;

    write_default_svg_assets(&dir)?;

    let manifest = PackManifest {
        schema_version: PACK_SCHEMA_VERSION,
        pack: PackMeta {
            id: pack_id.to_string(),
            name: "GPS Tag Starter Pack".to_string(),
            version: "1.0.0".to_string(),
            author: "GPS Tag".to_string(),
            description: "Built-in starter pack with example challenges, curses, power-ups, and clean tactical card templates.".to_string(),
            enabled_by_default: true,
        },
        fonts: BTreeMap::new(),
        channels: crate::schema::default_curse_channels(),
        templates: default_starter_templates(),
    };
    save_pack_manifest(packs_dir, &manifest)?;

    let cards = default_starter_cards();
    save_pack_cards(packs_dir, pack_id, &cards)
}

fn default_starter_templates() -> BTreeMap<String, CardTemplateDef> {
    let mut map = BTreeMap::new();
    for (key, front, back, cat_color, badge_color) in [
        (
            "challenge_default",
            "assets/front_challenge.svg",
            "assets/back_challenge.svg",
            "#38bdf8",
            "#34d399",
        ),
        (
            "curse_default",
            "assets/front_curse.svg",
            "assets/back_curse.svg",
            "#fda4af",
            "#fb7185",
        ),
        (
            "powerup_default",
            "assets/front_powerup.svg",
            "assets/back_powerup.svg",
            "#fcd34d",
            "#22d3ee",
        ),
    ] {
        let mut regions = BTreeMap::new();
        regions.insert(
            "category".to_string(),
            TextRegionDef {
                x: 10.0,
                y: 5.5,
                w: 80.0,
                h: 6.0,
                font: "sans".to_string(),
                size_cqh: 2.5,
                min_size_cqh: 1.8,
                weight: 700,
                italic: false,
                align: TextAlign::Center,
                valign: TextVAlign::Middle,
                transform: TextTransform::Uppercase,
                line_height: 1.1,
                letter_spacing: "0.1em".to_string(),
                color: cat_color.to_string(),
                shadow: None,
                overflow: TextOverflowMode::Ellipsis,
            },
        );
        regions.insert(
            "title".to_string(),
            TextRegionDef {
                x: 9.0,
                y: 13.0,
                w: 82.0,
                h: 13.0,
                font: "sans".to_string(),
                size_cqh: 4.6,
                min_size_cqh: 2.8,
                weight: 800,
                italic: false,
                align: TextAlign::Center,
                valign: TextVAlign::Middle,
                transform: TextTransform::None,
                line_height: 1.15,
                letter_spacing: "normal".to_string(),
                color: "#f8fafc".to_string(),
                shadow: Some("0 1px 3px rgba(0,0,0,0.7)".to_string()),
                overflow: TextOverflowMode::Shrink,
            },
        );
        regions.insert(
            "body".to_string(),
            TextRegionDef {
                x: 10.0,
                y: 30.0,
                w: 80.0,
                h: 47.0,
                font: "sans".to_string(),
                size_cqh: 3.1,
                min_size_cqh: 2.0,
                weight: 400,
                italic: false,
                align: TextAlign::Left,
                valign: TextVAlign::Top,
                transform: TextTransform::None,
                line_height: 1.4,
                letter_spacing: "normal".to_string(),
                color: "#e2e8f0".to_string(),
                shadow: None,
                overflow: TextOverflowMode::Shrink,
            },
        );
        regions.insert(
            "badge".to_string(),
            TextRegionDef {
                x: 58.0,
                y: 83.0,
                w: 32.0,
                h: 9.0,
                font: "mono".to_string(),
                size_cqh: 3.8,
                min_size_cqh: 2.4,
                weight: 700,
                italic: false,
                align: TextAlign::Right,
                valign: TextVAlign::Middle,
                transform: TextTransform::None,
                line_height: 1.0,
                letter_spacing: "normal".to_string(),
                color: badge_color.to_string(),
                shadow: None,
                overflow: TextOverflowMode::Ellipsis,
            },
        );

        map.insert(
            key.to_string(),
            CardTemplateDef {
                front_image: front.to_string(),
                back_image: back.to_string(),
                aspect_ratio: "5:7".to_string(),
                regions,
                details: None,
            },
        );
    }
    map
}

/// A required yes/no check that inherits the card's confidence limits.
fn check(id: &str, question: &str) -> VerifyCheckSpec {
    VerifyCheckSpec {
        id: id.to_string(),
        question: question.to_string(),
        yes_means: None,
        no_means: None,
        required: true,
        pass_confidence: None,
        fail_confidence: None,
    }
}

fn default_starter_cards() -> Vec<CardDef> {
    let mut vars = BTreeMap::new();
    vars.insert(
        "item".to_string(),
        CardVarSpec {
            pick: Some(vec![
                "red postbox".to_string(),
                "yellow umbrella".to_string(),
                "street-art bird".to_string(),
                "wooden bench plaque".to_string(),
            ]),
            pattern: None,
        },
    );

    vec![
        CardDef {
            id: "tourist-statue-selfie".to_string(),
            kind: CardKind::Challenge,
            category: "Tourist".to_string(),
            channel: None,
            template: "challenge_default".to_string(),
            front_image: None,
            back_image: None,
            title: "Strike a Pose".to_string(),
            body: "Find a public statue and mimic its pose with at least two teammates in frame.".to_string(),
            badge: None,
            hide_regions: Vec::new(),
            rarity: None,
            can_backfire: true,
            copies: 1,
            standing: false,
            play_verb: None,
            map_indicator_secs: None,
            used_by: None,
            tags: vec!["outdoor".to_string(), "travel".to_string()],
            checkpoint_mode: CheckpointMode::AnyOrder,
            economy: Some(CardEconomy {
                reward_cash: 50,
                reward_time_secs: 0,
                cost_cash: None,
            }),
            vars: BTreeMap::new(),
            verify: Some(VerifySpec {
                checks: vec![
                    VerifyCheckSpec {
                        yes_means: Some("A physical statue or monument standing in a public place.".to_string()),
                        no_means: Some("No statue, or a statue shown on a screen, poster or printout.".to_string()),
                        ..check("public-statue", "Is a real public statue clearly visible in the photo?")
                    },
                    check("two-people", "Are at least two people clearly visible in the photo?"),
                    VerifyCheckSpec {
                        pass_confidence: Some(0.75),
                        ..check("copying-pose", "Are the people in the photo copying the pose of the statue?")
                    },
                ],
                gm_notes: Some("Be lenient on exact pose as long as it's clearly a real public statue.".to_string()),
                ..VerifySpec::default()
            }),
            checkpoints: Vec::new(),
            targeting: None,
            play_inputs: Vec::new(),
            usage: None,
            effects: Vec::new(),
            on_play: Vec::new(),
            on_violation: Vec::new(),
            on_complete: Vec::new(),
            on_expire: Vec::new(),
        },
        CardDef {
            id: "treasure-city-triangle".to_string(),
            kind: CardKind::Challenge,
            category: "Treasure Hunt".to_string(),
            channel: None,
            template: "challenge_default".to_string(),
            front_image: None,
            back_image: None,
            title: "City Triangle".to_string(),
            body: "Take a photo at a public clock, a photo at a library entrance, and a 3–10s video crossing a pedestrian footbridge — in any order.".to_string(),
            badge: None,
            hide_regions: Vec::new(),
            rarity: None,
            can_backfire: true,
            copies: 1,
            standing: false,
            play_verb: None,
            map_indicator_secs: None,
            used_by: None,
            tags: vec!["multi".to_string(), "travel".to_string()],
            checkpoint_mode: CheckpointMode::AnyOrder,
            economy: Some(CardEconomy {
                reward_cash: 120,
                reward_time_secs: 0,
                cost_cash: None,
            }),
            vars: BTreeMap::new(),
            verify: None,
            checkpoints: vec![
                CheckpointDef {
                    id: "public-clock".to_string(),
                    label: "Public Clock (Photo)".to_string(),
                    reward_cash: None,
                    verify: VerifySpec {
                        checks: vec![
                            check("public-clock", "Is a public outdoor clock clearly visible in the photo?"),
                            check("clock-time", "Does the clock show a time within 5 minutes of {{current_time}}?"),
                            check("person", "Is at least one person standing next to the clock?"),
                        ],
                        ..VerifySpec::default()
                    },
                },
                CheckpointDef {
                    id: "library-entrance".to_string(),
                    label: "Library Entrance (Photo)".to_string(),
                    reward_cash: None,
                    verify: VerifySpec {
                        checks: vec![
                            check("library-sign", "Is the entrance of a public library visible, with a readable library sign?"),
                            check("person", "Is at least one person standing outside the library entrance?"),
                        ],
                        ..VerifySpec::default()
                    },
                },
                CheckpointDef {
                    id: "footbridge".to_string(),
                    label: "Cross a Footbridge (Video)".to_string(),
                    reward_cash: None,
                    verify: VerifySpec {
                        capture: CaptureMode::Video,
                        audio: Some(true),
                        min_secs: Some(3),
                        max_secs: Some(10),
                        checks: vec![check(
                            "crossing-footbridge",
                            "Does the video show a person walking across a pedestrian footbridge?",
                        )],
                        ..VerifySpec::default()
                    },
                },
            ],
            targeting: None,
            play_inputs: Vec::new(),
            usage: None,
            effects: Vec::new(),
            on_play: Vec::new(),
            on_violation: Vec::new(),
            on_complete: Vec::new(),
            on_expire: Vec::new(),
        },
        CardDef {
            id: "treasure-hunt-item".to_string(),
            kind: CardKind::Challenge,
            category: "Treasure Hunt".to_string(),
            channel: None,
            template: "challenge_default".to_string(),
            front_image: None,
            back_image: None,
            title: "Scavenger Find".to_string(),
            body: "Find a {{item}} and photograph it with a teammate. Rewards $40 plus a risk-free Curse card!".to_string(),
            badge: Some("$40 + Curse".to_string()),
            hide_regions: Vec::new(),
            rarity: None,
            can_backfire: true,
            copies: 2,
            standing: false,
            play_verb: None,
            map_indicator_secs: None,
            used_by: None,
            tags: vec!["scavenger".to_string()],
            checkpoint_mode: CheckpointMode::AnyOrder,
            economy: None,
            vars,
            verify: Some(VerifySpec {
                checks: vec![
                    check("item", "Is a real {{item}} clearly visible in the photo?"),
                    check("person", "Is at least one person visible next to the {{item}}?"),
                ],
                ..VerifySpec::default()
            }),
            checkpoints: Vec::new(),
            targeting: None,
            play_inputs: Vec::new(),
            usage: None,
            effects: Vec::new(),
            on_play: Vec::new(),
            on_violation: Vec::new(),
            on_complete: vec![
                CardActionSpec::AddCash {
                    to: None,
                    delta: 40,
                    reason: Some("Scavenger Find reward".to_string()),
                },
                CardActionSpec::GrantCurseCard {
                    risk_free: true,
                    rarity_min: Some(20),
                    rarity_max: Some(80),
                },
            ],
            on_expire: Vec::new(),
        },
        CardDef {
            id: "social-stranger-compliment".to_string(),
            kind: CardKind::Challenge,
            category: "Do I Know You?".to_string(),
            channel: None,
            template: "challenge_default".to_string(),
            front_image: None,
            back_image: None,
            title: "Convince a Stranger".to_string(),
            body: "Get a stranger to write a creative compliment about your team on paper and snap a photo.".to_string(),
            badge: None,
            hide_regions: Vec::new(),
            rarity: None,
            can_backfire: true,
            copies: 1,
            standing: false,
            play_verb: None,
            map_indicator_secs: None,
            used_by: None,
            tags: vec!["social".to_string()],
            checkpoint_mode: CheckpointMode::AnyOrder,
            economy: Some(CardEconomy {
                reward_cash: 70,
                reward_time_secs: 0,
                cost_cash: None,
            }),
            vars: BTreeMap::new(),
            verify: Some(VerifySpec {
                camera_facing: CameraFacing::Environment,
                reviewer: ReviewerMode::GmOnly,
                allow_appeal: false,
                gm_notes: Some("GM-only check: make sure the compliment looks genuinely handwritten by a stranger.".to_string()),
                ..VerifySpec::default()
            }),
            checkpoints: Vec::new(),
            targeting: None,
            play_inputs: Vec::new(),
            usage: None,
            effects: Vec::new(),
            on_play: Vec::new(),
            on_violation: Vec::new(),
            on_complete: Vec::new(),
            on_expire: Vec::new(),
        },
        CardDef {
            id: "curse-fragile-box".to_string(),
            kind: CardKind::Curse,
            category: "Curse".to_string(),
            channel: Some("box_movement".to_string()),
            template: "curse_default".to_string(),
            front_image: None,
            back_image: None,
            title: "Fragile Box".to_string(),
            body: "For 5 minutes, any sharp bump to The Box costs the Hunted team 2 minutes of hold time.".to_string(),
            badge: None,
            hide_regions: Vec::new(),
            rarity: Some(75),
            can_backfire: true,
            copies: 2,
            standing: false,
            play_verb: None,
            map_indicator_secs: None,
            used_by: None,
            tags: vec!["hardware".to_string()],
            checkpoint_mode: CheckpointMode::AnyOrder,
            economy: None,
            vars: BTreeMap::new(),
            verify: None,
            checkpoints: Vec::new(),
            targeting: Some(TargetingSpec {
                target: TargetKind::Hunted,
                deadline_secs: None,
                ..TargetingSpec::default()
            }),
            play_inputs: Vec::new(),
            usage: None,
            effects: vec![CardEffectSpec::BoxFragile {
                warmup_secs: 15,
                duration_secs: 300,
                max_accel_mg: 1200,
                max_gyro_dps: 0,
                ends_on_violation: false,
            }],
            on_play: vec![CardActionSpec::PlaceCall {
                to: None,
                clip: "alert_tone.wav".to_string(),
                fallback_sms: Some("CURSE: Fragile Box active in 15 seconds — handle The Box gently for 5 minutes!".to_string()),
            }],
            on_violation: vec![CardActionSpec::AddTimeSecs {
                to: None,
                delta: -120,
                reason: Some("Fragile Box shock violation".to_string()),
            }],
            on_complete: Vec::new(),
            on_expire: Vec::new(),
        },
        CardDef {
            id: "powerup-scrying".to_string(),
            kind: CardKind::Powerup,
            category: "Hunter Power-Up".to_string(),
            channel: None,
            template: "powerup_default".to_string(),
            front_image: None,
            back_image: None,
            title: "Scrying".to_string(),
            body: "The Hunted team has 3 minutes to submit a live photo of their surroundings — sent straight to you.".to_string(),
            badge: None,
            hide_regions: Vec::new(),
            rarity: None,
            can_backfire: true,
            copies: 1,
            standing: false,
            play_verb: None,
            map_indicator_secs: None,
            used_by: Some(UsedBy::Hunter),
            tags: vec!["intel".to_string()],
            checkpoint_mode: CheckpointMode::AnyOrder,
            economy: Some(CardEconomy {
                reward_cash: 0,
                reward_time_secs: 0,
                cost_cash: Some(65),
            }),
            vars: BTreeMap::new(),
            verify: Some(VerifySpec {
                camera_facing: CameraFacing::Environment,
                checks: vec![VerifyCheckSpec {
                    yes_means: Some("Buildings, streets, landmarks or other features that show the location.".to_string()),
                    no_means: Some("The view is blocked, black, blurred, or pointed at the ground, sky or a person.".to_string()),
                    ..check("surroundings", "Does the photo clearly show the surroundings where the photographer is standing?")
                }],
                share_evidence_with: EvidenceShareMode::Caster,
                ..VerifySpec::default()
            }),
            checkpoints: Vec::new(),
            targeting: Some(TargetingSpec {
                target: TargetKind::Hunted,
                deadline_secs: Some(180),
                ..TargetingSpec::default()
            }),
            play_inputs: Vec::new(),
            usage: None,
            effects: Vec::new(),
            on_play: vec![CardActionSpec::PlaceCall {
                to: None,
                clip: "alert_tone.wav".to_string(),
                fallback_sms: Some("SCRYING: Submit a live surroundings photo within 3 minutes or lose 2 minutes of hold time!".to_string()),
            }],
            on_violation: Vec::new(),
            on_complete: Vec::new(),
            on_expire: vec![CardActionSpec::AddTimeSecs {
                to: None,
                delta: -120,
                reason: Some("Failed to answer Scrying prompt in time".to_string()),
            }],
        },
        CardDef {
            id: "powerup-projection".to_string(),
            kind: CardKind::Powerup,
            category: "Hunted Power-Up".to_string(),
            channel: None,
            template: "powerup_default".to_string(),
            front_image: None,
            back_image: None,
            title: "Projection".to_string(),
            body: "Project a false box signature in a chosen direction and distance for 10 minutes.".to_string(),
            badge: None,
            hide_regions: Vec::new(),
            rarity: None,
            can_backfire: true,
            copies: 1,
            standing: false,
            play_verb: None,
            map_indicator_secs: None,
            used_by: Some(UsedBy::Hunted),
            tags: vec!["stealth".to_string()],
            checkpoint_mode: CheckpointMode::AnyOrder,
            economy: Some(CardEconomy {
                reward_cash: 0,
                reward_time_secs: 0,
                cost_cash: Some(80),
            }),
            vars: BTreeMap::new(),
            verify: None,
            checkpoints: Vec::new(),
            targeting: None,
            play_inputs: vec![
                PlayInputSpec {
                    key: "bearing_deg".to_string(),
                    label: "Direction".to_string(),
                    input_type: PlayInputType::Direction,
                    min: Some(0.0),
                    max: Some(359.0),
                },
                PlayInputSpec {
                    key: "distance_m".to_string(),
                    label: "Offset Distance (m)".to_string(),
                    input_type: PlayInputType::Distance,
                    min: Some(100.0),
                    max: Some(1000.0),
                },
            ],
            usage: None,
            effects: vec![CardEffectSpec::BoxProjection {
                duration_secs: 600,
                bearing_deg: NumberOrInput::Input { input: "bearing_deg".to_string() },
                distance_m: NumberOrInput::Input { input: "distance_m".to_string() },
            }],
            on_play: Vec::new(),
            on_violation: Vec::new(),
            on_complete: Vec::new(),
            on_expire: Vec::new(),
        },
    ]
}

fn write_default_svg_assets(pack_dir: &Path) -> Result<(), String> {
    let assets = [
        ("assets/front_challenge.svg", svg_front("#0f172a", "#0284c7", "#38bdf8")),
        ("assets/back_challenge.svg", svg_back("#0c1929", "#0284c7", "CHALLENGE")),
        ("assets/front_curse.svg", svg_front("#1c0d14", "#be123c", "#fb7185")),
        ("assets/back_curse.svg", svg_back("#1a0910", "#e11d48", "CURSE")),
        ("assets/front_powerup.svg", svg_front("#17132a", "#d97706", "#fbbf24")),
        ("assets/back_powerup.svg", svg_back("#131024", "#f59e0b", "POWER-UP")),
    ];
    for (rel, content) in assets {
        fs::write(pack_dir.join(rel), content)
            .map_err(|e| format!("Write starter asset '{rel}' failed: {e}"))?;
    }
    Ok(())
}

fn svg_front(bg: &str, border: &str, accent: &str) -> String {
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 500 700">
  <defs>
    <linearGradient id="bg" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0%" stop-color="{bg}"/>
      <stop offset="100%" stop-color="#020617"/>
    </linearGradient>
  </defs>
  <rect width="500" height="700" rx="28" fill="url(#bg)"/>
  <rect x="14" y="14" width="472" height="672" rx="20" fill="none" stroke="{border}" stroke-width="4" stroke-opacity="0.75"/>
  <rect x="28" y="28" width="444" height="644" rx="14" fill="none" stroke="{accent}" stroke-width="1.5" stroke-opacity="0.3"/>
  <line x1="50" y1="192" x2="450" y2="192" stroke="{accent}" stroke-width="2" stroke-opacity="0.35"/>
  <rect x="38" y="206" width="424" height="350" rx="14" fill="#020617" fill-opacity="0.45" stroke="{border}" stroke-width="1" stroke-opacity="0.25"/>
</svg>
"##
    )
}

fn svg_back(bg: &str, accent: &str, label: &str) -> String {
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 500 700">
  <rect width="500" height="700" rx="28" fill="{bg}"/>
  <rect x="18" y="18" width="464" height="664" rx="20" fill="none" stroke="{accent}" stroke-width="4" stroke-opacity="0.8"/>
  <rect x="36" y="36" width="428" height="628" rx="14" fill="none" stroke="{accent}" stroke-width="1.5" stroke-dasharray="10 8" stroke-opacity="0.45"/>
  <circle cx="250" cy="315" r="92" fill="none" stroke="{accent}" stroke-width="3" stroke-opacity="0.5"/>
  <circle cx="250" cy="315" r="64" fill="none" stroke="{accent}" stroke-width="1.5" stroke-opacity="0.35"/>
  <text x="250" y="326" text-anchor="middle" fill="#f8fafc" font-family="sans-serif" font-size="28" font-weight="800" letter-spacing="4">GPS TAG</text>
  <text x="250" y="458" text-anchor="middle" fill="{accent}" font-family="sans-serif" font-size="24" font-weight="700" letter-spacing="6">{label}</text>
</svg>
"##
    )
}

/// `GET /api/packs/{pack_id}/assets/{*rel_path}` — serve pack artwork/fonts safely.
pub async fn asset_handler(
    Extension(studio): Extension<CardStudioState>,
    req_headers: HeaderMap,
    AxumPath((pack_id, rel_path)): AxumPath<(String, String)>,
) -> Response {
    let Ok(clean_rel) = sanitize_asset_rel_path(&rel_path, false) else {
        return (StatusCode::BAD_REQUEST, "Invalid asset path").into_response();
    };
    let Some(content_type) = asset_content_type(&clean_rel) else {
        return (StatusCode::BAD_REQUEST, "Unsupported asset type").into_response();
    };
    let path = match resolve_asset_disk_path(&studio.packs_dir, &pack_id, &clean_rel) {
        Ok(p) => p,
        Err(err) => return (StatusCode::NOT_FOUND, err).into_response(),
    };
    let bytes = match fs::read(&path) {
        Ok(b) => b,
        Err(_) => return (StatusCode::NOT_FOUND, "Asset not found").into_response(),
    };

    let etag_val = format!("\"{}\"", hex_sha256(&bytes));
    if req_headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|inm| inm.trim() == etag_val)
    {
        let mut resp = StatusCode::NOT_MODIFIED.into_response();
        let headers = resp.headers_mut();
        if let Ok(etag) = HeaderValue::from_str(&etag_val) {
            headers.insert(header::ETAG, etag);
        }
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        return resp;
    }

    let mut resp = (StatusCode::OK, bytes).into_response();
    let headers = resp.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    if let Ok(etag) = HeaderValue::from_str(&etag_val) {
        headers.insert(header::ETAG, etag);
    }
    // Mutable disk pack assets must revalidate so Card Studio updates immediately on re-upload.
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    if content_type == "image/svg+xml" {
        headers.insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static("default-src 'none'; style-src 'unsafe-inline'; sandbox"),
        );
    }
    resp
}

/// `GET /api/packs/{pack_id}/export` — `.zip` export of a card pack.
pub async fn export_zip_handler(
    Extension(studio): Extension<CardStudioState>,
    req_headers: HeaderMap,
    AxumPath(pack_id): AxumPath<String>,
) -> Response {
    if let Err(err) = studio.authorize(&req_headers).await {
        return (StatusCode::UNAUTHORIZED, err).into_response();
    }
    match export_pack_zip(&studio.packs_dir, &pack_id) {
        Ok(bytes) => {
            let mut resp = (StatusCode::OK, bytes).into_response();
            let headers = resp.headers_mut();
            headers.insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/zip"),
            );
            if let Ok(cd) =
                HeaderValue::from_str(&format!("attachment; filename=\"{pack_id}.zip\""))
            {
                headers.insert(header::CONTENT_DISPOSITION, cd);
            }
            resp
        }
        Err(err) => (StatusCode::NOT_FOUND, err).into_response(),
    }
}

#[derive(Deserialize, Default)]
pub struct ImportQuery {
    #[serde(default)]
    pub overwrite: bool,
}

/// `POST /api/packs/import` — Multipart `.zip` upload and atomic validated import.
pub async fn import_zip_handler(
    Extension(studio): Extension<CardStudioState>,
    req_headers: HeaderMap,
    Query(query): Query<ImportQuery>,
    mut multipart: Multipart,
) -> Response {
    if let Err(err) = studio.authorize(&req_headers).await {
        return (StatusCode::UNAUTHORIZED, err).into_response();
    }

    let mut zip_bytes: Option<Vec<u8>> = None;
    loop {
        match multipart.next_field().await {
            Ok(Some(field)) => {
                if field.name() == Some("file") || zip_bytes.is_none() {
                    match field.bytes().await {
                        Ok(b) if b.len() <= MAX_ZIP_BYTES => {
                            zip_bytes = Some(b.to_vec());
                            break;
                        }
                        Ok(_) => {
                            return (StatusCode::PAYLOAD_TOO_LARGE, "Pack zip exceeds 25 MiB limit")
                                .into_response();
                        }
                        Err(e) => {
                            let status = e.status();
                            return (status, format!("Upload read failed: {e}")).into_response();
                        }
                    }
                }
            }
            Ok(None) => break,
            Err(e) => {
                let status = e.status();
                return (status, format!("Multipart upload error: {e}")).into_response();
            }
        }
    }

    let Some(bytes) = zip_bytes else {
        return (StatusCode::BAD_REQUEST, "Missing zip file field").into_response();
    };

    match import_pack_zip(&studio.packs_dir, &bytes, query.overwrite) {
        Ok(pack) => (StatusCode::OK, Json(pack)).into_response(),
        Err(err) => (StatusCode::BAD_REQUEST, err).into_response(),
    }
}

#[derive(Deserialize, Default)]
pub struct UploadAssetQuery {
    #[serde(default)]
    pub subdir: Option<String>,
}

/// `POST /api/packs/{pack_id}/assets` — Multipart image/font asset upload.
/// Saves the uploaded file under `<packs_dir>/<pack_id>/assets/[subdir/]<filename>` and
/// returns the refreshed `LoadedPack` JSON.
pub async fn upload_asset_handler(
    Extension(studio): Extension<CardStudioState>,
    req_headers: HeaderMap,
    AxumPath(pack_id): AxumPath<String>,
    Query(query): Query<UploadAssetQuery>,
    mut multipart: Multipart,
) -> Response {
    if let Err(err) = studio.authorize(&req_headers).await {
        return (StatusCode::UNAUTHORIZED, err).into_response();
    }

    let subdir = query
        .subdir
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let mut uploaded: Option<(String, Vec<u8>)> = None;
    loop {
        match multipart.next_field().await {
            Ok(Some(field)) => {
                if field.name() == Some("file") || uploaded.is_none() {
                    let fname = field
                        .file_name()
                        .map(str::to_string)
                        .unwrap_or_default();
                    match field.bytes().await {
                        Ok(b) if b.len() <= MAX_ASSET_BYTES => {
                            uploaded = Some((fname, b.to_vec()));
                            break;
                        }
                        Ok(_) => {
                            return (
                                StatusCode::PAYLOAD_TOO_LARGE,
                                "Asset exceeds 8 MiB limit",
                            )
                                .into_response();
                        }
                        Err(e) => {
                            let status = e.status();
                            return (status, format!("Upload read failed: {e}")).into_response();
                        }
                    }
                }
            }
            Ok(None) => break,
            Err(e) => {
                let status = e.status();
                return (status, format!("Multipart upload error: {e}")).into_response();
            }
        }
    }

    let Some((raw_name, bytes)) = uploaded else {
        return (StatusCode::BAD_REQUEST, "Missing asset file field").into_response();
    };
    // Strip any client-side directory prefix and replace spaces with underscores for ergonomic uploads.
    let base_name = raw_name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .trim()
        .replace(' ', "_");
    if base_name.is_empty() {
        return (StatusCode::BAD_REQUEST, "Uploaded file has no filename").into_response();
    }
    let rel = match subdir {
        Some(sub) => format!("assets/{sub}/{base_name}"),
        None => format!("assets/{base_name}"),
    };

    if let Err(err) = save_pack_asset(&studio.packs_dir, &pack_id, &rel, &bytes) {
        return (StatusCode::BAD_REQUEST, err).into_response();
    }
    match load_pack(&studio.packs_dir, &pack_id) {
        Ok(pack) => (StatusCode::OK, Json(pack)).into_response(),
        Err(err) => (StatusCode::INTERNAL_SERVER_ERROR, err).into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_packs_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "gps-tag-packs-test-{label}-{}",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn referenced_artwork_cannot_be_deleted_until_replaced() {
        let dir = temp_packs_dir("asset-reference");
        let root = dir.to_str().unwrap();
        ensure_starter_pack(root);
        let id = "starter-pack";
        let rel = save_pack_asset(root, id, "custom.svg", b"<svg/>").unwrap();
        let mut pack = load_pack(root, id).unwrap();
        pack.cards[0].front_image = Some(rel.clone());
        save_pack_cards(root, id, &pack.cards).unwrap();
        assert!(delete_pack_asset(root, id, "custom.svg").unwrap_err().contains("in use"));
        assert!(dir.join(id).join(&rel).is_file());
        pack.cards[0].front_image = None;
        save_pack_cards(root, id, &pack.cards).unwrap();
        delete_pack_asset(root, id, &rel).unwrap();
        assert!(!dir.join(id).join(&rel).exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn starter_pack_seeds_validates_and_roundtrips_zip() {
        let dir = temp_packs_dir("starter");
        let dir_str = dir.to_str().unwrap();

        ensure_starter_pack(dir_str);
        let list = list_packs(dir_str);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, "starter-pack");
        assert_eq!(list[0].error_count, 0);
        assert_eq!(list[0].card_count, 7);

        let loaded = load_pack(dir_str, "starter-pack").unwrap();
        assert!(loaded.validation.is_valid(), "{:?}", loaded.validation.errors);
        assert_eq!(loaded.manifest.effective_channels().len(), 3);

        // Export to .zip and import into a second clean directory
        let zip_bytes = export_pack_zip(dir_str, "starter-pack").unwrap();
        let dir2 = temp_packs_dir("import");
        let dir2_str = dir2.to_str().unwrap();
        let imported = import_pack_zip(dir2_str, &zip_bytes, false).unwrap();
        assert_eq!(imported.manifest.pack.id, "starter-pack");
        assert_eq!(imported.cards.len(), 7);
        assert!(imported.validation.is_valid());

        // Second import without overwrite must fail cleanly
        assert!(import_pack_zip(dir2_str, &zip_bytes, false).is_err());
        // With overwrite = true must succeed
        assert!(import_pack_zip(dir2_str, &zip_bytes, true).is_ok());

        let _ = fs::remove_dir_all(dir);
        let _ = fs::remove_dir_all(dir2);
    }

    #[test]
    fn validator_catches_broken_refs_and_sanitization_blocks_traversal() {
        assert!(sanitize_asset_rel_path("../secret.png", false).is_err());
        assert!(sanitize_asset_rel_path("assets/../../etc/passwd", true).is_err());
        assert!(sanitize_asset_rel_path("assets/bad.exe", true).is_err());
        assert_eq!(
            sanitize_asset_rel_path("fonts/Cinzel.woff2", false).unwrap(),
            "assets/fonts/Cinzel.woff2"
        );

        let mut manifest = PackManifest {
            schema_version: PACK_SCHEMA_VERSION,
            pack: PackMeta {
                id: "broken-pack".to_string(),
                name: "Broken".to_string(),
                version: "1.0.0".to_string(),
                author: String::new(),
                description: String::new(),
                enabled_by_default: false,
            },
            fonts: BTreeMap::new(),
            channels: BTreeMap::new(),
            templates: default_starter_templates(),
        };
        manifest.templates.get_mut("challenge_default").unwrap().front_image =
            "assets/does_not_exist.png".to_string();

        let mut cards = default_starter_cards();
        // Break one card's AI checks + rarity, and another's confidence limits
        cards[0].rarity = Some(0);
        cards[0].verify.as_mut().unwrap().checks.clear();
        let scavenger = cards[2].verify.as_mut().unwrap();
        scavenger.pass_confidence = Some(0.5);
        scavenger.checks[0].fail_confidence = Some(1.2);
        scavenger.checks[1].yes_means = Some("A teammate.".to_string());

        let report = validate_pack(&manifest, &cards, &BTreeSet::new());
        assert!(!report.is_valid());
        assert!(report.errors.iter().any(|e| e.contains("missing front_image")));
        assert!(report.errors.iter().any(|e| e.contains("rarity 0")));
        assert!(report.errors.iter().any(|e| e.contains("requires at least one [[verify.checks]]")));
        assert!(report.errors.iter().any(|e| e.contains("pass_confidence (0.5) must be above 0.5")));
        assert!(report.errors.iter().any(|e| e.contains("check 'item': fail_confidence (1.2)")));
        assert!(report.errors.iter().any(|e| e.contains("both yes_means and no_means")));

        // hide_regions: known regions are fine, unknown or repeated keys warn
        let mut art_cards = default_starter_cards();
        art_cards[0].hide_regions = vec!["title".into(), "bogus".into(), "title".into()];
        let art_report = validate_pack(&manifest, &art_cards, &BTreeSet::new());
        assert!(art_report.warnings.iter().any(|w| w.contains("hide_regions 'bogus' is not a region")));
        assert!(art_report.warnings.iter().any(|w| w.contains("hide_regions 'title' more than once")));
        assert!(!art_report.warnings.iter().any(|w| w.contains("hide_regions 'title' is not")));

        // Verify choice-based verification TOML round-trips cleanly
        let choice_toml = r#"
[[cards]]
id = "transit-tier"
kind = "challenge"
category = "Get to Work"
template = "challenge_default"
title = "Public Transit Tier"
body = "Snap a live photo with a tram ($40), train ($60), or ferry ($100)."
rarity = 45

[cards.verify]
capture = "photo"
reviewer = "ai_with_gm_fallback"
fail_confidence = 0.95

[[cards.verify.checks]]
id = "riding"
question = "Is at least one person on board a public transport vehicle?"
yes_means = "Inside or on the deck of a tram, train or ferry."
no_means = "On a platform, street or wharf, or no vehicle at all."
pass_confidence = 0.8

[cards.verify.choice]
prompt = "Which kind of public transport is the person riding?"
min_confidence = 0.80

[[cards.verify.choice.options]]
id = "ferry"
label = "Ferry ($100)"
criteria = "A real ferry or passenger boat is clearly visible with a teammate."
on_choose = [{ type = "add_cash", delta = 100 }]

[[cards.verify.choice.options]]
id = "tram"
label = "Tram ($40)"
criteria = "A real streetcar or tram is clearly visible with a teammate."
on_choose = [{ type = "add_cash", delta = 40 }]

[[cards.verify.choice.options]]
id = "other"
label = "Reject"
criteria = "Any other vehicle, or no public transport at all."
reject = true
"#;
        let parsed: CardsFile = toml::from_str(choice_toml).unwrap();
        let choice_card = &parsed.cards[0];
        let verify = choice_card.verify.as_ref().unwrap();
        assert_eq!(verify.fail_confidence, Some(0.95));
        assert_eq!(verify.checks[0].pass_confidence, Some(0.8));
        assert!(verify.checks[0].no_means.is_some());
        assert_eq!(verify.choice.as_ref().unwrap().min_confidence, Some(0.80));
        let reparsed: CardsFile =
            toml::from_str(&toml::to_string_pretty(&parsed).unwrap()).unwrap();
        assert_eq!(reparsed.cards[0].verify, choice_card.verify);
        let choice = choice_card.verify.as_ref().unwrap().choice.as_ref().unwrap();
        assert_eq!(choice.options.len(), 3);
        assert!(choice.options[2].reject);

        let valid_manifest = PackManifest {
            schema_version: PACK_SCHEMA_VERSION,
            pack: PackMeta {
                id: "choice-pack".to_string(),
                name: "Choice Pack".to_string(),
                version: "1.0.0".to_string(),
                author: String::new(),
                description: String::new(),
                enabled_by_default: true,
            },
            fonts: BTreeMap::new(),
            channels: BTreeMap::new(),
            templates: default_starter_templates(),
        };
        let mut assets = BTreeSet::new();
        for tpl in valid_manifest.templates.values() {
            assets.extend(tpl.images().cloned());
        }
        let choice_report = validate_pack(&valid_manifest, &parsed.cards, &assets);
        assert!(choice_report.is_valid(), "{:?}", choice_report.errors);
    }

    #[test]
    fn save_pack_cards_refuses_overwrite_when_split_toml_is_malformed() {
        let dir = std::env::temp_dir().join(format!("gps-tag-c3-test-{}", uuid::Uuid::new_v4()));
        let dir_str = dir.to_string_lossy().to_string();
        ensure_starter_pack(&dir_str);

        let pack_dir = dir.join("starter-pack");
        let split_dir = pack_dir.join("cards");
        fs::create_dir_all(&split_dir).unwrap();
        let broken_path = split_dir.join("broken.toml");
        fs::write(&broken_path, "[[cards]\nid = 'broken").unwrap();

        let loaded = load_pack(&dir_str, "starter-pack").unwrap();
        assert!(!loaded.validation.is_valid());

        // C3 write barrier: save_pack_cards must fail and preserve cards/broken.toml!
        let err = save_pack_cards(&dir_str, "starter-pack", &loaded.cards).unwrap_err();
        assert!(err.contains("Refusing to overwrite"), "unexpected error: {err}");
        assert!(broken_path.is_file(), "broken.toml must not be deleted!");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn validation_rejects_css_injection_and_non_finite_or_invalid_bounds() {
        let mut manifest = PackManifest {
            schema_version: PACK_SCHEMA_VERSION,
            pack: PackMeta {
                id: "sec-pack".to_string(),
                name: "Sec Pack".to_string(),
                version: "1.0.0".to_string(),
                author: String::new(),
                description: String::new(),
                enabled_by_default: true,
            },
            fonts: BTreeMap::new(),
            channels: BTreeMap::new(),
            templates: default_starter_templates(),
        };
        manifest.channels.insert(
            "bad_ch".to_string(),
            crate::schema::CurseChannelDef {
                name: "Bad".to_string(),
                description: String::new(),
                icon: None,
                color: "#ef4444; background: url(evil)".to_string(),
                applies_to: crate::schema::ChannelScope::Hunted,
                max_active: 1,
                cooldown_secs: 60,
                clears_on_handoff: false,
            },
        );
        manifest
            .templates
            .get_mut("challenge_default")
            .unwrap()
            .regions
            .get_mut("title")
            .unwrap()
            .w = f32::NAN;

        let mut assets = BTreeSet::new();
        for tpl in manifest.templates.values() {
            assets.extend(tpl.images().cloned());
        }
        let report = validate_pack(&manifest, &[], &assets);
        assert!(report.errors.iter().any(|e| e.contains("invalid color")));
        assert!(report.errors.iter().any(|e| e.contains("fall outside 0..=100%")));
    }

    #[test]
    fn ensure_starter_pack_does_not_overwrite_damaged_starter_manifest() {
        let dir = temp_packs_dir("c2-damaged-manifest");
        let dir_str = dir.to_string_lossy().to_string();
        let starter_dir = dir.join("starter-pack");
        fs::create_dir_all(&starter_dir).unwrap();

        let broken_manifest = "[pack\nid = 'starter-pack'";
        let custom_cards = "# precious hand-edited cards\n[[cards]]\nid = 'mine'\n";
        fs::write(starter_dir.join("pack.toml"), broken_manifest).unwrap();
        fs::write(starter_dir.join("cards.toml"), custom_cards).unwrap();

        // Must NOT overwrite damaged starter-pack on restart (C2).
        ensure_starter_pack(&dir_str);
        assert_eq!(
            fs::read_to_string(starter_dir.join("pack.toml")).unwrap(),
            broken_manifest
        );
        assert_eq!(
            fs::read_to_string(starter_dir.join("cards.toml")).unwrap(),
            custom_cards
        );

        // Unreadable pack must still be surfaced as an error row in list_packs (C2).
        let list = list_packs(&dir_str);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, "starter-pack");
        assert!(list[0].error_count >= 1);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn stale_revision_save_is_rejected_for_concurrent_edit_or_new_split_file() {
        let dir = temp_packs_dir("r1-r4-rev");
        let dir_str = dir.to_string_lossy().to_string();
        ensure_starter_pack(&dir_str);

        let initial = load_pack(&dir_str, "starter-pack").unwrap();
        assert!(!initial.revision.is_empty());

        // Editor A saves a card change cleanly with matching revision.
        let mut cards_a = initial.cards.clone();
        cards_a[0].title = "Edited by A".to_string();
        let after_a = save_pack_cards_checked(
            &dir_str,
            "starter-pack",
            &cards_a,
            Some(&initial.revision),
        )
        .unwrap();
        assert_ne!(after_a.revision, initial.revision);

        // Editor B attempts to save with stale revision -> must fail with Conflict.
        let err_b = save_pack_cards_checked(
            &dir_str,
            "starter-pack",
            &initial.cards,
            Some(&initial.revision),
        )
        .unwrap_err();
        assert!(err_b.contains("Conflict"), "unexpected err: {err_b}");

        // Adding a new valid split file `cards/extra.toml` on disk changes revision -> stale save rejected.
        let split_dir = dir.join("starter-pack").join("cards");
        fs::create_dir_all(&split_dir).unwrap();
        fs::write(split_dir.join("extra.toml"), "cards = []\n").unwrap();
        let err_split = save_pack_cards_checked(
            &dir_str,
            "starter-pack",
            &after_a.cards,
            Some(&after_a.revision),
        )
        .unwrap_err();
        assert!(err_split.contains("Conflict"), "unexpected err: {err_split}");

        let _ = fs::remove_dir_all(&dir);
    }

    fn starter_manifest() -> PackManifest {
        PackManifest {
            schema_version: PACK_SCHEMA_VERSION,
            pack: PackMeta {
                id: "rules-pack".to_string(),
                name: "Rules".to_string(),
                version: "1.0.0".to_string(),
                author: String::new(),
                description: String::new(),
                enabled_by_default: false,
            },
            fonts: BTreeMap::new(),
            channels: BTreeMap::new(),
            templates: default_starter_templates(),
        }
    }

    #[test]
    fn shipped_packs_validate() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut checked = 0;
        let dirs = ["packs", "artwork"].map(|d| fs::read_dir(root.join(d)).expect("pack dir"));
        for entry in dirs.into_iter().flatten().flatten() {
            if !entry.path().join("pack.toml").is_file() {
                continue;
            }
            let loaded = load_pack_from_dir(&entry.path(), None).expect("pack loads");
            for w in &loaded.validation.warnings {
                eprintln!("{}: warning: {w}", loaded.manifest.pack.id);
                // A shipped card that does nothing would be spent for nothing.
                assert!(!w.contains(crate::schema::DOES_NOTHING), "{}: {w}", loaded.manifest.pack.id);
            }
            assert!(
                loaded.validation.errors.is_empty(),
                "{}: {:#?}",
                loaded.manifest.pack.id,
                loaded.validation.errors
            );
            checked += 1;
        }
        assert!(checked > 0);
    }

    /// Bundled fonts and their licence texts travel together in a shared pack.
    #[test]
    fn exported_pack_keeps_fonts_with_their_licences() {
        let packs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packs");
        let zip = export_pack_zip(packs.to_str().unwrap(), "cairns-city").expect("export");
        let archive = ZipArchive::new(Cursor::new(zip)).expect("zip");
        let names: BTreeSet<&str> = archive.file_names().collect();
        for file in [
            "Inter-ExtraBold.woff2",
            "Inter-OFL.txt",
            "JetBrainsMono-Regular.woff2",
            "JetBrainsMono-OFL.txt",
        ] {
            let entry = format!("cairns-city/assets/fonts/{file}");
            assert!(names.contains(entry.as_str()), "missing {entry}");
        }
        assert_eq!(
            asset_content_type("assets/fonts/Inter-OFL.txt"),
            Some("text/plain; charset=utf-8")
        );
    }

    /// Every full `[[cards]]` example in docs/CARD_PACKS.md parses and validates.
    #[test]
    fn card_pack_doc_examples_parse() {
        let doc = include_str!("../../../docs/CARD_PACKS.md");
        let mut parsed = 0;
        for block in doc.split("```toml").skip(1) {
            let block = block.split("```").next().unwrap_or_default();
            if !block.trim_start().starts_with("[[cards]]") {
                continue;
            }
            let file: CardsFile = toml::from_str(block)
                .unwrap_or_else(|e| panic!("doc example failed to parse: {e}\n{block}"));
            let report = validate_pack(&starter_manifest(), &file.cards, &BTreeSet::new());
            // The examples use the doc's own templates and artwork, which this manifest lacks.
            let problems: Vec<_> = report
                .errors
                .iter()
                .chain(&report.warnings)
                .filter(|m| !m.contains("template") && !m.contains("_image"))
                .collect();
            assert!(problems.is_empty(), "doc example: {problems:#?}\n{block}");
            parsed += 1;
        }
        assert!(parsed >= 8, "only {parsed} doc examples found");
    }

    #[test]
    fn a_details_face_is_checked_like_the_front() {
        let mut manifest = starter_manifest();
        let template = manifest.templates.get_mut("challenge_default").unwrap();
        let mut list = template.regions["body"].clone();
        list.h = 90.0;
        template.details = Some(crate::schema::DetailsFaceDef {
            image: "assets/details.svg".to_string(),
            regions: BTreeMap::from([(crate::schema::DETAILS_LIST_REGION.to_string(), list)]),
        });
        let template = template.clone();
        let mut assets: BTreeSet<String> = manifest
            .templates
            .values()
            .flat_map(|t| [t.front_image.clone(), t.back_image.clone()])
            .collect();

        let report = validate_pack(&manifest, &[], &assets);
        assert!(report.errors.iter().any(|e| e.contains("missing details image 'assets/details.svg'")));
        assert!(report.errors.iter().any(|e| e.contains("details region 'checkpoints' bounds")));

        assets.extend(template.images().cloned());
        let details = manifest.templates.get_mut("challenge_default").unwrap().details.as_mut().unwrap();
        details.regions.clear();
        let report = validate_pack(&manifest, &[], &assets);
        assert!(report.is_valid(), "{:?}", report.errors);
        assert!(report.warnings.iter().any(|w| w.contains("details face has no 'checkpoints' region")));
        assert!(manifest.templates["challenge_default"].details_face().is_none());
        assert!(template.details_face().is_some());
    }

    fn validate_toml(cards_toml: &str) -> crate::schema::ValidationReport {
        let parsed: CardsFile = toml::from_str(cards_toml).expect("cards TOML parses");
        let manifest = starter_manifest();
        let assets: BTreeSet<String> = manifest
            .templates
            .values()
            .flat_map(|t| t.images().cloned())
            .collect();
        validate_pack(&manifest, &parsed.cards, &assets)
    }

    #[test]
    fn validator_checks_var_patterns_can_generate() {
        let card = |vars: &str| {
            format!(
                r#"
[[cards]]
id = "plate"
kind = "challenge"
template = "challenge_default"
title = "Plate"
body = "Find plate {{{{plate}}}}."

[cards.vars]
{vars}
"#
            )
        };
        let errors = |vars: &str| validate_toml(&card(vars)).errors;
        assert!(errors(r#"plate = { pattern = "[A-Z]{2}[0-9]{2}" }"#).is_empty());
        assert!(errors(r#"plate = { pick = ["AB12"] }"#).is_empty());
        let broken = errors(r#"plate = { pattern = "[A-Z]{99}" }"#);
        assert!(broken.iter().any(|e| e.contains("var 'plate'") && e.contains("{99}")), "{broken:?}");
        let empty = errors("plate = {}");
        assert!(empty.iter().any(|e| e.contains("non-empty `pick`")), "{empty:?}");
    }

    #[test]
    fn who_can_play_and_be_hit_follows_the_rules() {
        use crate::schema::{ActionHook, Recipient, TeamRole};
        let cards = default_starter_cards();
        let fragile = cards.iter().find(|c| c.id == "curse-fragile-box").unwrap();
        let scrying = cards.iter().find(|c| c.id == "powerup-scrying").unwrap();
        let projection = cards.iter().find(|c| c.id == "powerup-projection").unwrap();
        let statue = cards.iter().find(|c| c.id == "tourist-statue-selfie").unwrap();

        // A Box curse can only backfire on a buyer who is currently Hunted.
        assert!(fragile.backfire_eligible(TeamRole::Hunted));
        assert!(!fragile.backfire_eligible(TeamRole::Hunter));
        let mut opted_out = fragile.clone();
        opted_out.can_backfire = false;
        assert!(!opted_out.backfire_eligible(TeamRole::Hunted));
        assert!(!scrying.backfire_eligible(TeamRole::Hunted), "only curses backfire");

        assert!(scrying.usable_by(TeamRole::Hunter) && !scrying.usable_by(TeamRole::Hunted));
        assert!(projection.usable_by(TeamRole::Hunted) && !projection.usable_by(TeamRole::Hunter));
        assert!(statue.usable_by(TeamRole::Hunter) && statue.usable_by(TeamRole::Hunted));

        // Penalties land on the team the card was played on, rewards on its own team.
        assert_eq!(ActionHook::OnExpire.default_recipient(scrying.target()), Recipient::Target);
        assert_eq!(ActionHook::OnComplete.default_recipient(scrying.target()), Recipient::SelfTeam);
        assert_eq!(ActionHook::OnPlay.default_recipient(projection.target()), Recipient::SelfTeam);
    }

    #[test]
    fn badges_follow_rewards_and_prices_unless_overridden() {
        let cards = default_starter_cards();
        let badge = |id: &str| cards.iter().find(|c| c.id == id).unwrap().display_badge();
        assert_eq!(badge("tourist-statue-selfie").as_deref(), Some("$50"));
        assert_eq!(badge("treasure-city-triangle").as_deref(), Some("$120"));
        assert_eq!(badge("treasure-hunt-item").as_deref(), Some("$40 + Curse"));
        assert_eq!(badge("curse-fragile-box").as_deref(), Some("R75"));
        assert_eq!(badge("powerup-scrying").as_deref(), Some("$65"));

        let report = validate_toml(
            r#"
[[cards]]
id = "transit"
kind = "challenge"
template = "challenge_default"
title = "Transit"
body = "Ride something."

[cards.economy]
reward_cash = 10

[cards.verify.choice]
prompt = "Which kind of public transport is the team riding?"
options = [
  { id = "tram", label = "Tram", criteria = "A tram.", on_choose = [{ type = "add_cash", delta = 30 }] },
  { id = "ferry", label = "Ferry", criteria = "A ferry.", on_choose = [{ type = "add_cash", delta = 90 }] },
  { id = "other", label = "Other", criteria = "Anything else.", reject = true },
]
"#,
        );
        assert!(report.is_valid(), "{:?}", report.errors);
        let parsed: CardsFile = toml::from_str(
            r#"
[[cards]]
id = "transit"
kind = "challenge"
template = "challenge_default"
title = "Transit"
body = "Ride something."
[cards.economy]
reward_cash = 10
[cards.verify.choice]
prompt = "Which?"
options = [
  { id = "tram", label = "Tram", criteria = "A tram.", on_choose = [{ type = "add_cash", delta = 30 }] },
  { id = "ferry", label = "Ferry", criteria = "A ferry.", on_choose = [{ type = "add_cash", delta = 90 }] },
]
"#,
        )
        .unwrap();
        assert_eq!(parsed.cards[0].display_badge().as_deref(), Some("$40–$100"));
    }

    #[test]
    fn a_channel_protects_everyone_unless_it_says_otherwise() {
        use crate::schema::{default_curse_channels, ChannelScope, CurseChannelDef};
        let custom: CurseChannelDef = toml::from_str("name = \"Custom\"").unwrap();
        let hunted: CurseChannelDef = toml::from_str("name = \"Custom\"\napplies_to = \"hunted\"").unwrap();
        assert_eq!((custom.applies_to, hunted.applies_to), (ChannelScope::All, ChannelScope::Hunted));
        for pack in [include_str!("../../../packs/cairns-city/pack.toml"), include_str!("../../../packs/starter-pack/pack.toml")] {
            let pack: PackManifest = toml::from_str(pack).unwrap();
            assert!(pack.effective_channels().values().all(|c| c.applies_to == ChannelScope::All));
        }
        assert!(default_curse_channels().values().all(|c| c.applies_to == ChannelScope::All));
    }

    #[test]
    fn box_curses_belong_in_a_channel_that_clears_on_handoff() {
        let card = |id: &str, channel: &str| {
            format!(
                r#"
[[cards]]
id = "{id}"
kind = "curse"
channel = "{channel}"
rarity = 40
template = "curse_default"
title = "Don't Move"
body = "Stay put."
[cards.targeting]
target = "hunted"
[[cards.effects]]
type = "box_dont_move"
warmup_secs = 10
duration_secs = 300
max_accel_mg = 300
"#
            )
        };
        let toml = card("in-box-movement", "box_movement") + &card("in-disruption", "disruption");
        let report = validate_toml(&toml);
        let handoff: Vec<_> = report
            .warnings
            .iter()
            .filter(|w| w.contains("clear on handoff"))
            .collect();
        assert_eq!(handoff.len(), 1, "{:#?}", report.warnings);
        assert!(handoff[0].contains("in-disruption"));
        assert!(crate::schema::default_curse_channels()["box_movement"].clears_on_handoff);
    }

    #[test]
    fn validator_enforces_card_type_targeting_and_deadlines() {
        let report = validate_toml(
            r#"
[[cards]]
id = "no-target-curse"
kind = "curse"
template = "curse_default"
title = "Lethargy"
body = "No power-ups."
[[cards.effects]]
type = "lethargy"
duration_secs = 300

[[cards]]
id = "anonymous-powerup"
kind = "powerup"
template = "powerup_default"
title = "Dowsing"
body = "Bearing to The Box."
copies = 3
[[cards.effects]]
type = "bearing"
duration_secs = 120

[[cards]]
id = "proof-without-deadline"
kind = "powerup"
used_by = "hunter"
template = "powerup_default"
title = "Paparazzi"
body = "Photo of another Hunter."
[cards.targeting]
target = "hunted"
[cards.verify]
[[cards.verify.checks]]
id = "hunter"
question = "Is a person visible in the photo?"
[[cards.on_complete]]
type = "add_cash"
to = "target"
delta = 10

[[cards]]
id = "deadline-without-proof"
kind = "curse"
rarity = 30
template = "curse_default"
title = "Stranded"
body = "No crossing roads."
[cards.targeting]
target = "hunter"
deadline_secs = 60
[[cards.effects]]
type = "stranded"
duration_secs = 300

[[cards]]
id = "box-curse-on-a-hunter"
kind = "curse"
rarity = 50
template = "curse_default"
title = "Don't Move"
body = "Stay put."
[cards.targeting]
target = "any_team"
[[cards.effects]]
type = "box_dont_move"
duration_secs = 120

[[cards]]
id = "challenge-with-extras"
kind = "challenge"
rarity = 40
used_by = "hunter"
template = "challenge_default"
title = "Pelican"
body = "Photo of a pelican."
[cards.targeting]
target = "hunted"

[[cards]]
id = "bad-projection"
kind = "powerup"
used_by = "hunter"
template = "powerup_default"
title = "Projection"
body = "Move the signature."
[[cards.play_inputs]]
key = "how-far"
label = "Distance"
type = "text"
[[cards.effects]]
type = "box_projection"
duration_secs = 600
bearing_deg = 400
distance_m = { input = "how-far" }
"#,
        );
        let has_err = |s: &str| report.errors.iter().any(|e| e.contains(s));
        let has_warn = |s: &str| report.warnings.iter().any(|w| w.contains(s));
        assert!(has_err("Curse 'no-target-curse' needs a rarity"), "{:?}", report.errors);
        assert!(has_err("Curse 'no-target-curse' needs [cards.targeting]"));
        assert!(has_err("Power-up 'anonymous-powerup' must set used_by"));
        assert!(has_warn("Power-up 'anonymous-powerup': copies has no effect"));
        assert!(has_err("'proof-without-deadline' asks the target team for proof, so it needs targeting.deadline_secs"));
        assert!(has_err("'deadline-without-proof' has targeting.deadline_secs but nothing for the target to prove"));
        assert!(has_err("'box-curse-on-a-hunter' box_dont_move needs The Box"));
        assert!(has_err("Challenge 'challenge-with-extras' can't have [cards.targeting]"));
        assert!(has_warn("'challenge-with-extras': rarity only applies to curses"));
        assert!(has_warn("'challenge-with-extras': used_by only applies to power-ups"));
        assert!(has_err("'bad-projection' box_projection bearing_deg (400) must be in 0..360"));
        assert!(has_err("'bad-projection' box_projection distance_m uses play input 'how-far', which must be a Distance input"));
        assert!(has_warn("'bad-projection' box_projection moves the Hunted's signature"));
    }

    #[test]
    fn recipients_need_a_target_and_new_effects_roundtrip() {
        let toml_src = r#"
[[cards]]
id = "radar"
kind = "powerup"
used_by = "hunted"
template = "powerup_default"
title = "Radar"
body = "Every Hunter shares their location."

[cards.economy]
cost_cash = 60

[cards.targeting]
target = "all_hunters"
deadline_secs = 120

[cards.verify]
capture = "gps"
reviewer = "auto_gps"
share_evidence_with = "caster"

[[cards.on_play]]
type = "send_sms"
body = "RADAR: share your location in the app within 2 minutes."

[[cards.on_expire]]
type = "add_time_secs"
delta = -60

[[cards]]
id = "thermometer"
kind = "powerup"
used_by = "hunter"
template = "powerup_default"
title = "Thermometer"
body = "Hotter or colder?"

[[cards.effects]]
type = "hotter_colder"

[[cards.on_play]]
type = "add_cash"
to = "target"
delta = 5
"#;
        let report = validate_toml(toml_src);
        assert!(
            !report.errors.iter().any(|e| e.contains("'radar'")),
            "{:?}",
            report.errors
        );
        assert!(report
            .errors
            .iter()
            .any(|e| e.contains("'thermometer' on_play: to = \"target\" but the card has no target team")));

        // New shapes survive a save/load round trip.
        let parsed: CardsFile = toml::from_str(toml_src).unwrap();
        let written = toml::to_string_pretty(&parsed).unwrap();
        let reparsed: CardsFile = toml::from_str(&written).unwrap();
        assert_eq!(parsed, reparsed);
        assert!(written.contains("deadline_secs = 120"));
        assert!(!written.contains("can_backfire"), "defaults stay out of the file:\n{written}");
    }
}
