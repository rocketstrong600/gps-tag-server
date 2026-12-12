use serde::{Deserialize, Serialize};
use std::{fs, io::ErrorKind, path::Path};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerConfig {
    pub admin_password: String,
    pub db_path: String,
}
impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            admin_password: "AdminAdmin".to_string(),
            db_path: "game.db".to_string(),
        }
    }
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
