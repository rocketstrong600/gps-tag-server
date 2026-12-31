use map::server::places::Services;
use serde::{Deserialize, Serialize};
use std::{fs, io::ErrorKind, path::Path, time::Duration};

#[derive(Debug, Clone, Serialize, Deserialize)]
// A misspelt key would otherwise leave its default in force, such as a
// `dev_mode` that never went off.
#[serde(default, deny_unknown_fields)]
pub struct ServerConfig {
    /// When `true`, allows local HTTP, the default admin password, and optional stderr code logs.
    /// Set to `false` for production deployments to enforce HTTPS, a strong admin password,
    /// `Secure` cookies, and a loopback MQTT listener behind the MQTTS front.
    pub dev_mode: bool,
    pub admin_password: String,
    pub db_path: String,
    /// Where the embedded MQTT broker listens. Boxes log in with tokens from their
    /// registered keys (`box_keys`). In production TLS is terminated in front of it
    /// (nginx `stream` on 8883), so it listens on loopback only. For a Box on the
    /// same network and no TLS front, set it to `0.0.0.0:1883` in dev mode.
    pub mqtt_bind: String,
    /// Path to the compiled `box_logic.wasm` served over `/api/box/logic.wasm`.
    pub box_wasm_path: String,
    /// Player-facing base URL written into rolling NFC claim tags (must be `https://` in prod).
    pub public_base_url: String,
    /// Base URL hardware boxes download WASM OTA and WAV clips from, with a `Bearer` token
    /// (`https://` in prod). Defaults to `public_base_url` when unset.
    pub box_base_url: Option<String>,
    /// Directory containing `.wav` voice-call sound pack clips served over `/api/box/audio/{name}`.
    pub audio_dir: String,
    /// Directory containing self-contained card packs (`<packs_dir>/<pack_id>/{pack.toml, cards.toml, assets/}`).
    pub packs_dir: String,
    /// Directory for challenge evidence (`<uploads_dir>/<game_id>/<uuid>.<ext>`).
    /// Served only through `/api/media/{id}`, never as static files.
    pub uploads_dir: String,
    /// The Decisions API model that judges AI-reviewed evidence.
    pub decision_model: String,
    /// Gemini API key for the Decision Model. Without one, AI-reviewed evidence
    /// goes to the Gamemaster's queue. Keep it in the git-ignored `Config.toml`.
    pub decision_api_key: Option<String>,
    /// Base URL of the Gemini API. Tests point it at a stub server.
    pub decision_api_base: String,
    /// Google Maps Platform key for the Places API (New), which *Take-Out* asks
    /// first. Without one, or while Google doesn't answer, it uses
    /// OpenStreetMap. Keep it in the git-ignored `Config.toml`.
    pub google_places_key: Option<String>,
    /// Base URL of the Places API. Tests point it at a stub server.
    pub google_places_base: String,
    /// The Photon server that *Take-Out* asks for the nearest place on
    /// OpenStreetMap.
    pub photon_url: String,
    /// Overpass servers to save the places around The Box from, and to ask if
    /// Photon doesn't answer, tried in order.
    pub places_api_urls: Vec<String>,
    /// How long each may take to answer a play that nothing saved covers.
    pub places_timeout_secs: u64,
    /// Set `true` behind HTTPS so session cookies include `Secure` (forced `true` when `dev_mode = false`).
    pub secure_cookies: bool,
    /// Development-only fallback: print 6-digit confirmation codes to stderr (forced `false` when `dev_mode = false`).
    pub dev_log_conf_codes: bool,
    /// IANA time zone for new games' clocks (e.g. `"Australia/Brisbane"`). Each game stores
    /// its own copy, which the Gamemaster can change during setup.
    pub time_zone: String,
}

/// What the server calls itself to the map services.
pub const USER_AGENT: &str = "gps-tag-server/0.1";

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            dev_mode: true,
            admin_password: "AdminAdmin".to_string(),
            db_path: "game.db".to_string(),
            mqtt_bind: "127.0.0.1:1883".to_string(),
            box_wasm_path: "crates/box-logic/target/wasm32-unknown-unknown/release/box_logic.wasm"
                .to_string(),
            public_base_url: "http://10.42.0.1:3000".to_string(),
            box_base_url: None,
            audio_dir: "audio".to_string(),
            packs_dir: "packs".to_string(),
            uploads_dir: "uploads".to_string(),
            decision_model: "gemini-decision-2".to_string(),
            decision_api_key: None,
            decision_api_base: "https://generativelanguage.googleapis.com".to_string(),
            google_places_key: None,
            google_places_base: "https://places.googleapis.com".to_string(),
            photon_url: "https://photon.komoot.io/reverse".to_string(),
            places_api_urls: vec![
                "https://overpass-api.de/api/interpreter".to_string(),
                "https://overpass.private.coffee/api/interpreter".to_string(),
            ],
            places_timeout_secs: 8,
            secure_cookies: false,
            dev_log_conf_codes: true,
            time_zone: "UTC".to_string(),
        }
    }
}

impl ServerConfig {
    /// The settings Flow has a use for.
    pub fn flow(&self) -> flow::server::Config {
        flow::server::Config {
            admin_password: self.admin_password.clone(),
            secure_cookies: self.effective_secure_cookies(),
            log_codes: self.effective_log_conf_codes(),
            time_zone: self.time_zone.clone(),
        }
    }

    /// The settings Proof has a use for.
    pub fn proof(&self) -> proof::server::Config {
        proof::server::Config {
            uploads_dir: self.uploads_dir.clone(),
            decision_model: self.decision_model.clone(),
            decision_api_base: self.decision_api_base.clone(),
            decision_api_key: set(&self.decision_api_key).map(str::to_owned),
        }
    }

    pub fn effective_secure_cookies(&self) -> bool {
        !self.dev_mode || self.secure_cookies
    }

    pub fn effective_log_conf_codes(&self) -> bool {
        self.dev_mode && self.dev_log_conf_codes
    }

    /// The map services *Take-Out* asks.
    pub fn places(&self) -> Services {
        Services {
            google_key: set(&self.google_places_key).map(str::to_owned),
            google_base: self.google_places_base.clone(),
            photon_url: self.photon_url.clone(),
            overpass_urls: self.places_api_urls.clone(),
            patience: Duration::from_secs(self.places_timeout_secs.max(1)),
            user_agent: USER_AGENT.to_string(),
        }
    }

    /// Base URL sent to hardware boxes for `/api/box/logic.wasm` and `/api/box/audio/{name}`.
    pub fn effective_box_base_url(&self) -> &str {
        set(&self.box_base_url).unwrap_or(&self.public_base_url)
    }

    /// Enforce production security invariants when `dev_mode = false`.
    pub fn validate(&self) -> Result<(), Vec<String>> {
        if self.dev_mode {
            return Ok(());
        }
        let mut errors = Vec::new();
        if self.admin_password == "AdminAdmin" || self.admin_password.len() < 12 {
            errors.push(
                "admin_password must be changed from default and at least 12 characters".to_string(),
            );
        }
        if !self.public_base_url.starts_with("https://") {
            errors.push(
                "public_base_url must use https:// in production (required for Secure cookies, Geolocation, and Camera)"
                    .to_string(),
            );
        }
        let loopback = self
            .mqtt_bind
            .parse::<std::net::SocketAddr>()
            .is_ok_and(|addr| addr.ip().is_loopback());
        if !loopback {
            errors.push(
                "mqtt_bind must listen on loopback (e.g. 127.0.0.1:1883) in production, behind the MQTTS front"
                    .to_string(),
            );
        }
        if !self.effective_box_base_url().starts_with("https://") {
            errors.push(
                "box_base_url must use https:// in production, so Box tokens are sent encrypted"
                    .to_string(),
            );
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }
}

/// A setting that counts as missing when it's blank.
fn set(value: &Option<String>) -> Option<&str> {
    value.as_deref().map(str::trim).filter(|v| !v.is_empty())
}

pub fn open_config(path: impl AsRef<Path>) -> ServerConfig {
    let path = path.as_ref();
    match fs::read_to_string(path) {
        Ok(content) => toml::from_str(&content).unwrap_or_else(|e| {
            // The whole error quotes the line, which can have a password in it.
            let line = e.span().map_or(1, |at| content[..at.start].matches('\n').count() + 1);
            panic!("Invalid TOML in {} at line {line}: {}", path.display(), e.message())
        }),
        Err(e) if e.kind() == ErrorKind::NotFound => {
            let cfg = ServerConfig {
                admin_password: random_password(),
                ..ServerConfig::default()
            };
            write_new(path, &toml::to_string_pretty(&cfg).expect("serialize default config"))
                .unwrap_or_else(|e| panic!("Failed to write {}: {e}", path.display()));
            eprintln!("Created {}. Your Gamemaster password is in it.", path.display());
            cfg
        }
        Err(e) => panic!("Failed to read {}: {e}", path.display()),
    }
}

fn random_password() -> String {
    use rand::{distr::Alphanumeric, Rng};
    rand::rng().sample_iter(Alphanumeric).take(16).map(char::from).collect()
}

/// Write a file that holds secrets, readable only by its owner.
fn write_new(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)?.write_all(text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use flow::server::games::check_time_zone;

    #[test]
    fn time_zones_must_be_iana_names() {
        assert!(check_time_zone("Australia/Brisbane").is_ok());
        assert!(check_time_zone(&ServerConfig::default().time_zone).is_ok());
        assert!(check_time_zone("Cairns").is_err());
        assert!(check_time_zone("").is_err());
    }

    #[test]
    fn a_missing_config_is_written_privately_with_its_own_password() {
        let path = std::env::temp_dir().join(format!("gps-tag-config-{}.toml", uuid::Uuid::new_v4()));
        let cfg = open_config(&path);
        assert_ne!(cfg.admin_password, ServerConfig::default().admin_password);
        assert!(cfg.admin_password.len() >= 12);
        assert_eq!(open_config(&path).admin_password, cfg.admin_password);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        fs::remove_file(path).unwrap();
        assert!(toml::from_str::<ServerConfig>("dev_mod = false").is_err());
    }

    #[test]
    fn dev_mode_allows_defaults_and_prod_enforces_hardening() {
        let mut cfg = ServerConfig::default();
        assert!(cfg.dev_mode);
        assert!(!cfg.effective_secure_cookies());
        assert!(cfg.effective_log_conf_codes());
        assert!(cfg.validate().is_ok());

        // Production with the defaults fails on the admin password and both URLs.
        cfg.dev_mode = false;
        assert!(cfg.effective_secure_cookies());
        assert!(!cfg.effective_log_conf_codes());
        let errs = cfg.validate().unwrap_err();
        assert_eq!(errs.len(), 3, "{errs:?}");

        // An https public_base_url also serves the Box, once MQTT is on loopback.
        cfg.admin_password = "super-secret-gm-password".into();
        cfg.public_base_url = "https://gpstag.example.com".into();
        cfg.mqtt_bind = "10.66.0.1:1883".into();
        assert_eq!(cfg.validate().unwrap_err().len(), 1);
        cfg.mqtt_bind = "127.0.0.1:1883".into();
        assert!(cfg.validate().is_ok());

        // A plain-http box_base_url would send Box tokens in the clear.
        cfg.box_base_url = Some("http://10.66.0.1:3000".into());
        assert_eq!(cfg.validate().unwrap_err().len(), 1);
        cfg.box_base_url = Some("https://box.gpstag.example.com".into());
        assert!(cfg.validate().is_ok());
    }
}
