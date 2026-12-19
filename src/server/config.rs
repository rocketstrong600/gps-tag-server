use serde::{Deserialize, Serialize};
use std::{fs, io::ErrorKind, path::Path};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerConfig {
    /// When `true`, allows local HTTP, default credentials, and optional stderr code logs.
    /// Set to `false` for production deployments to enforce HTTPS, strong credentials,
    /// `Secure` cookies, and private-interface MQTT binding.
    pub dev_mode: bool,
    pub admin_password: String,
    pub db_path: String,
    pub mqtt_bind: String,
    pub mqtt_username: String,
    pub mqtt_password: String,
    /// Path to the compiled `box_logic.wasm` served over `/api/box/logic.wasm`.
    pub box_wasm_path: String,
    /// Player-facing base URL written into rolling NFC claim tags (must be `https://` in prod).
    pub public_base_url: String,
    /// Optional private/WireGuard HTTP base URL used by hardware boxes for WASM OTA & WAV downloads
    /// (e.g. `http://10.66.0.1:3000`). Defaults to `public_base_url` when unset.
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
    /// Set `true` behind HTTPS so session cookies include `Secure` (forced `true` when `dev_mode = false`).
    pub secure_cookies: bool,
    /// Development-only fallback: print 6-digit confirmation codes to stderr (forced `false` when `dev_mode = false`).
    pub dev_log_conf_codes: bool,
    /// IANA time zone for new games' clocks (e.g. `"Australia/Brisbane"`). Each game stores
    /// its own copy, which the Gamemaster can change during setup.
    pub time_zone: String,
}
impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            dev_mode: true,
            admin_password: "AdminAdmin".to_string(),
            db_path: "game.db".to_string(),
            mqtt_bind: "0.0.0.0:1883".to_string(),
            mqtt_username: "box".to_string(),
            mqtt_password: "BoxPassword".to_string(),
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
            secure_cookies: false,
            dev_log_conf_codes: true,
            time_zone: "UTC".to_string(),
        }
    }
}

impl ServerConfig {
    pub fn effective_secure_cookies(&self) -> bool {
        !self.dev_mode || self.secure_cookies
    }

    pub fn effective_log_conf_codes(&self) -> bool {
        self.dev_mode && self.dev_log_conf_codes
    }

    /// The Decision Model's API key, if one is set.
    pub fn decision_key(&self) -> Option<&str> {
        self.decision_api_key
            .as_deref()
            .map(str::trim)
            .filter(|key| !key.is_empty())
    }

    /// Base URL sent to hardware boxes for `/api/box/logic.wasm` and `/api/box/audio/{name}`.
    pub fn effective_box_base_url(&self) -> &str {
        self.box_base_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.public_base_url)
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
        if self.mqtt_username.trim().is_empty() {
            errors.push("mqtt_username must not be empty in production".to_string());
        }
        if self.mqtt_password == "BoxPassword" || self.mqtt_password.len() < 12 {
            errors.push(
                "mqtt_password must be changed from default and at least 12 characters".to_string(),
            );
        }
        if !self.public_base_url.starts_with("https://") {
            errors.push(
                "public_base_url must use https:// in production (required for Secure cookies, Geolocation, and Camera)"
                    .to_string(),
            );
        }
        if self.mqtt_bind.starts_with("0.0.0.0:") || self.mqtt_bind.starts_with("[::]:") {
            errors.push(
                "mqtt_bind must bind to a private/WireGuard interface in production (not 0.0.0.0 / [::])"
                    .to_string(),
            );
        }
        if !self.effective_box_base_url().starts_with("http://") {
            errors.push(
                "set box_base_url to a private/WireGuard http:// URL (e.g. http://10.66.0.1:3000) so the box can fetch WASM OTA and WAV packs"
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

/// Check that `name` is an IANA time zone in the built-in tz database.
pub fn check_time_zone(name: &str) -> Result<(), String> {
    jiff::tz::db()
        .get(name)
        .map(|_| ())
        .map_err(|_| format!("Unknown time zone '{name}' (use an IANA name such as Australia/Brisbane)"))
}

pub fn open_config(path: impl AsRef<Path>) -> ServerConfig {
    let path = path.as_ref();
    match fs::read_to_string(path) {
        Ok(content) => toml::from_str(&content)
            .unwrap_or_else(|e| panic!("Invalid TOML in {}: {e}", path.display())),
        Err(e) if e.kind() == ErrorKind::NotFound => {
            let cfg = ServerConfig::default();
            let text = toml::to_string_pretty(&cfg).expect("serialize default config");
            fs::write(path, text).expect("write default config.toml");
            eprintln!(
                "Created default {} --Please change default admin_password",
                path.display()
            );
            cfg
        }
        Err(e) => panic!("Failed to read {}: {e}", path.display()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_zones_must_be_iana_names() {
        assert!(check_time_zone("Australia/Brisbane").is_ok());
        assert!(check_time_zone(&ServerConfig::default().time_zone).is_ok());
        assert!(check_time_zone("Cairns").is_err());
        assert!(check_time_zone("").is_err());
    }

    #[test]
    fn dev_mode_allows_defaults_and_prod_enforces_hardening() {
        let mut cfg = ServerConfig::default();
        assert!(cfg.dev_mode);
        assert!(!cfg.effective_secure_cookies());
        assert!(cfg.effective_log_conf_codes());
        assert!(cfg.validate().is_ok());

        // Switching to production with defaults must fail with 4 clear errors
        cfg.dev_mode = false;
        assert!(cfg.effective_secure_cookies());
        assert!(!cfg.effective_log_conf_codes());
        let errs = cfg.validate().unwrap_err();
        assert_eq!(errs.len(), 4);

        // Setting https public_base_url without box_base_url should require box_base_url
        cfg.admin_password = "super-secret-gm-password".into();
        cfg.mqtt_password = "super-secret-mqtt-password".into();
        cfg.public_base_url = "https://gpstag.example.com".into();
        cfg.mqtt_bind = "10.66.0.1:1883".into();
        assert_eq!(cfg.validate().unwrap_err().len(), 1);

        // Adding private/WireGuard http box_base_url makes production config pass cleanly
        cfg.box_base_url = Some("http://10.66.0.1:3000".into());
        assert!(cfg.validate().is_ok());
    }
}
