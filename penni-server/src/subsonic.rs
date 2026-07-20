use eyre::{Result, WrapErr, bail};
use reqwest::Url;
use serde::Deserialize;

use crate::config;

#[derive(Debug, Deserialize)]
struct SubsonicEnvelope<T> {
    #[serde(rename = "subsonic-response")]
    subsonic_response: SubsonicResponse<T>,
}

#[derive(Debug, Deserialize)]
struct SubsonicResponse<T> {
    status: String,
    #[serde(default)]
    error: Option<SubsonicError>,
    #[serde(flatten)]
    data: T,
}

#[derive(Debug, Deserialize)]
struct SubsonicError {
    #[serde(default)]
    message: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GetPlaylistsData {
    #[serde(default)]
    playlists: Option<PlaylistsNode>,
}

#[derive(Debug, Deserialize)]
struct PlaylistsNode {
    #[serde(default)]
    playlist: Vec<PlaylistNode>,
}

#[derive(Debug, Deserialize)]
struct PlaylistNode {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
}

#[derive(Debug, Deserialize)]
struct GetPlaylistData {
    #[serde(default)]
    playlist: Option<PlaylistWithEntries>,
}

#[derive(Debug, Deserialize)]
struct PlaylistWithEntries {
    #[serde(default)]
    entry: Vec<EntryNode>,
}

#[derive(Debug, Deserialize)]
struct EntryNode {
    #[serde(default)]
    id: String,

    #[serde(default)]
    title: String,
    #[serde(default)]
    artist: String,
    #[serde(default)]
    album: String,

    #[serde(rename = "coverArt", default)]
    cover_art: Option<String>,

    #[serde(default)]
    duration: Option<u64>,
}

fn subsonic_url(endpoint: &str, extra: &[(&str, String)]) -> Result<String> {
    // Missing/invalid config surfaces as an error to the client rather than
    // crashing (see CLAUDE.md).
    let config = config::get_config()?;
    let base = config.subsonic.url.trim_end_matches('/');
    let mut url = Url::parse(&format!("{base}/rest/{endpoint}.view"))
        .wrap_err("invalid subsonic.url in config.toml")?;

    {
        let mut q = url.query_pairs_mut();
        q.append_pair("u", &config.subsonic.username)
            .append_pair("p", &config.subsonic.password)
            .append_pair("c", "penni")
            .append_pair("v", "1.16.1")
            .append_pair("f", "json");
        for (k, v) in extra {
            q.append_pair(k, v);
        }
    }

    Ok(url.to_string())
}

pub fn cover_art_url(cover_id: &str, size: u32) -> Result<String> {
    subsonic_url(
        "getCoverArt",
        &[("id", cover_id.to_string()), ("size", size.to_string())],
    )
}

pub fn stream_url(track_id: &str) -> Result<String> {
    subsonic_url("stream", &[("id", track_id.to_string())])
}

async fn subsonic_json<T: for<'de> Deserialize<'de>>(
    client: &reqwest::Client,
    endpoint: &str,
    extra: &[(&str, String)],
) -> Result<T> {
    let url = subsonic_url(endpoint, extra)?;
    let r = client
        .get(url)
        .send()
        .await
        .wrap_err("Subsonic request failed")?;

    let status = r.status();
    let text = r.text().await.wrap_err("failed to read Subsonic response")?;

    if !status.is_success() {
        let snippet: String = text.chars().take(2000).collect();
        bail!("Subsonic HTTP {status}: {snippet}");
    }

    let parsed: SubsonicEnvelope<T> = serde_json::from_str(&text).wrap_err_with(|| {
        let snippet: String = text.chars().take(2000).collect();
        format!("Subsonic invalid JSON (body: {snippet})")
    })?;

    if parsed.subsonic_response.status != "ok" {
        let msg = parsed
            .subsonic_response
            .error
            .and_then(|e| e.message)
            .unwrap_or_else(|| "Subsonic request failed".to_string());
        bail!("{msg}");
    }

    Ok(parsed.subsonic_response.data)
}

pub async fn get_playlist_catalog() -> Result<Vec<penni_shared_state::Playlist>> {
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    let client = CLIENT.get_or_init(crate::http_client);
    let list: GetPlaylistsData = subsonic_json(client, "getPlaylists", &[]).await?;
    let playlist_nodes = list.playlists.map(|p| p.playlist).unwrap_or_default();

    Ok(playlist_nodes
        .into_iter()
        .map(|p| penni_shared_state::Playlist {
            id: p.id,
            name: p.name,
            tracks: Vec::new(),
        })
        .collect())
}

pub async fn get_playlist(id: &str, name: &str) -> Result<penni_shared_state::Playlist> {
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    let client = CLIENT.get_or_init(crate::http_client);
    let detail: GetPlaylistData =
        subsonic_json(client, "getPlaylist", &[("id", id.to_string())]).await?;

    let entries = detail.playlist.map(|pl| pl.entry).unwrap_or_default();
    let tracks = entries
        .into_iter()
        .map(|e| penni_shared_state::Track {
            track_id: e.id,
            cover_art_id: e.cover_art.filter(|id| !id.is_empty()),
            title: e.title,
            artist: e.artist,
            album: e.album,
            duration_secs: e.duration.unwrap_or(0) as f64,
        })
        .collect();

    Ok(penni_shared_state::Playlist {
        id: id.to_string(),
        name: name.to_string(),
        tracks,
    })
}
