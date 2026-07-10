use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use dialoguer::{Input, Password, theme::ColorfulTheme};
use eyre::{Result, WrapErr, eyre};

fn main() {
    if let Err(e) = run() {
        eprintln!("penni config: {e:?}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let config_path = config_path()?;

    eprintln!();
    eprintln!("penni subsonic configuration");
    eprintln!("Config: {}", config_path.display());

    // Prefill from an existing config so you can edit rather than re-enter.
    let existing = fs::read_to_string(&config_path).ok();
    let cur_url = existing.as_deref().and_then(|c| toml_value(c, "url"));
    let cur_user = existing.as_deref().and_then(|c| toml_value(c, "username"));
    let cur_pass = existing.as_deref().and_then(|c| toml_value(c, "password"));
    if existing.is_some() {
        eprintln!("Existing config found — press Enter to keep the current value.");
    }
    eprintln!();

    let theme = ColorfulTheme::default();
    let url = prompt_required(&theme, "Subsonic base URL (no trailing slash)", cur_url.as_deref())?;
    let username = prompt_required(&theme, "Subsonic username", cur_user.as_deref())?;
    let password = prompt_password(&theme, cur_pass)?;

    let contents = format!(
        "[subsonic]\n\
         url = \"{}\"\n\
         username = \"{}\"\n\
         password = \"{}\"\n",
        toml_escape(&url),
        toml_escape(&username),
        toml_escape(&password),
    );

    if let Some(parent) = config_path.parent() {
        fs::create_dir_all(parent)
            .wrap_err_with(|| format!("failed to create `{}`", parent.display()))?;
    }
    fs::write(&config_path, &contents)
        .wrap_err_with(|| format!("failed to write `{}`", config_path.display()))?;

    eprintln!();
    eprintln!("Wrote `{}`", config_path.display());
    restart_server_if_installed();
    Ok(())
}

fn config_path() -> Result<PathBuf> {
    if let Ok(p) = std::env::var("CONFIG_TOML") {
        let p = p.trim();
        if !p.is_empty() {
            return Ok(PathBuf::from(p));
        }
    }
    let base =
        dirs::config_dir().ok_or_else(|| eyre!("failed to determine user config directory"))?;
    Ok(base.join("penni").join("config.toml"))
}

/// Restart the penni server so new credentials take effect — but only on a Pi
/// install where the systemd unit exists (a no-op on desktop/dev machines).
fn restart_server_if_installed() {
    if !Path::new("/etc/systemd/system/penni-server.service").exists() {
        return;
    }
    eprintln!("Restarting penni-server.service ...");
    match Command::new("sudo")
        .args(["systemctl", "restart", "penni-server.service"])
        .status()
    {
        Ok(s) if s.success() => eprintln!("penni-server restarted."),
        Ok(s) => eprintln!("warning: penni-server restart exited with {s}"),
        Err(e) => eprintln!("warning: could not restart penni-server: {e}"),
    }
}

/// Minimal reader for `key = "value"` lines in our own simple config file.
fn toml_value(contents: &str, key: &str) -> Option<String> {
    for line in contents.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix(key)
            && let Some(rest) = rest.trim_start().strip_prefix('=')
        {
            let v = rest.trim().trim_matches('"');
            if !v.is_empty() {
                return Some(v.to_string());
            }
        }
    }
    None
}

fn prompt_required(theme: &ColorfulTheme, label: &str, default: Option<&str>) -> Result<String> {
    loop {
        let mut i = Input::<String>::with_theme(theme).with_prompt(label);
        if let Some(d) = default
            && !d.trim().is_empty()
        {
            i = i.default(d.to_string());
        }
        match i.interact_text() {
            Ok(v) if !v.trim().is_empty() => return Ok(v),
            Ok(_) => eprintln!("Value is required."),
            Err(e) => return Err(eyre!("failed to read `{label}`: {e}")),
        }
    }
}

fn prompt_password(theme: &ColorfulTheme, current: Option<String>) -> Result<String> {
    // If a password already exists, allow keeping it with an empty entry.
    if let Some(current) = current {
        let p = Password::with_theme(theme)
            .with_prompt("Subsonic password (blank = keep current)")
            .allow_empty_password(true)
            .interact()
            .wrap_err("failed to read password")?;
        return Ok(if p.is_empty() { current } else { p });
    }
    loop {
        let p = Password::with_theme(theme)
            .with_prompt("Subsonic password")
            .with_confirmation("Confirm password", "Passwords do not match; try again.")
            .interact()
            .wrap_err("failed to read password")?;
        if !p.is_empty() {
            return Ok(p);
        }
        eprintln!("Value is required.");
    }
}

fn toml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
}
