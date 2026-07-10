use eyre::{Result, WrapErr, eyre};
use serde::Deserialize;
use std::path::PathBuf;

#[derive(Deserialize, Debug)]
pub struct Config {
    pub subsonic: SubsonicConfig,
}

#[derive(Deserialize, Debug)]
pub struct SubsonicConfig {
    pub url: String,
    pub username: String,
    pub password: String,
}

fn config_path() -> Result<PathBuf> {
    if let Ok(p) = std::env::var("CONFIG_TOML") {
        let p = p.trim();
        if !p.is_empty() {
            return Ok(PathBuf::from(p));
        }
    }

    let base = dirs::config_dir().ok_or_else(|| {
        eyre!("failed to determine user config directory (dirs::config_dir returned None)")
    })?;

    Ok(base.join("penni").join("config.toml"))
}

pub fn get_config() -> Result<Config> {
    let path = config_path()?;
    let config_str = std::fs::read_to_string(&path)
        .wrap_err_with(|| format!("Failed to read config.toml at {}", path.display()))?;
    toml::from_str(&config_str)
        .wrap_err_with(|| format!("Failed to parse config.toml at {}", path.display()))
}
