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

pub fn config_path() -> Result<PathBuf> {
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

pub fn config_present() -> bool {
    get_config().is_ok()
}

pub fn write_config(url: &str, username: &str, password: &str) -> Result<()> {
    let path = config_path()?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .wrap_err_with(|| format!("failed to create config dir {}", parent.display()))?;
    }

    let contents = format!(
        "[subsonic]\nurl = \"{}\"\nusername = \"{}\"\npassword = \"{}\"\n",
        toml_escape(url),
        toml_escape(username),
        toml_escape(password),
    );

    std::fs::write(&path, contents)
        .wrap_err_with(|| format!("failed to write config.toml at {}", path.display()))
}

pub fn toml_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ => out.push(c),
        }
    }
    out
}
