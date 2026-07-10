use serde::{Deserialize, Serialize};
use tracing::info;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Track {
    pub track_id: String,
    pub cover_art_id: Option<String>,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_secs: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Playlist {
    pub id: String,
    pub name: String,
    pub tracks: Vec<Track>,
}

impl Playlist {
    fn shuffle(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            use rand::seq::SliceRandom;
            let mut rng = rand::thread_rng();
            self.tracks.shuffle(&mut rng);
        }
    }
}

pub enum AdvanceDirection {
    Next,
    Prev,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum RepeatMode {
    Off,
    Single,
    #[default]
    Playlist,
}

impl RepeatMode {
    pub fn as_value(self) -> &'static str {
        match self {
            RepeatMode::Off => "off",
            RepeatMode::Single => "single",
            RepeatMode::Playlist => "playlist",
        }
    }

    pub fn from_value(value: &str) -> Self {
        match value {
            "off" => RepeatMode::Off,
            "single" => RepeatMode::Single,
            _ => RepeatMode::Playlist,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SharedState {
    pub position_secs: f64,
    pub playing: bool,
    pub shuffle: bool,
    pub volume: f64,
    #[serde(default)]
    pub repeat: RepeatMode,
    selected_playlist: Option<Playlist>,
    playlists: Vec<Playlist>,
    track_index: usize,
}

pub enum AdvanceResult {
    NextTrack,
    StillPlaying,
    Stopped,
}

impl Default for SharedState {
    fn default() -> Self {
        Self::new()
    }
}

impl SharedState {
    pub fn new() -> Self {
        Self {
            playlists: Vec::new(),
            selected_playlist: None,
            track_index: 0,
            position_secs: 0.0,
            playing: false,
            shuffle: true,
            volume: 1.0,
            repeat: RepeatMode::Playlist,
        }
    }

    pub fn get_selected_playlist(&self) -> Option<&Playlist> {
        self.selected_playlist.as_ref()
    }

    pub fn get_selected_track(&self) -> Option<&Track> {
        self.get_selected_playlist()
            .and_then(|pl| pl.tracks.get(self.track_index))
    }

    pub fn select_track(&mut self, index: usize) -> Result<(), String> {
        let num_tracks = self
            .get_selected_playlist()
            .map(|pl| pl.tracks.len())
            .ok_or_else(|| "No playlist selected".to_string())?;
        if index < num_tracks {
            self.track_index = index;
            self.position_secs = 0.0;
            Ok(())
        } else {
            Err("Invalid track index".to_string())
        }
    }
    pub fn set_playlists(&mut self, playlists: Vec<Playlist>) -> Result<(), String> {
        self.playlists = playlists;

        if self.selected_playlist.is_none() {
            #[cfg(not(target_arch = "wasm32"))]
            {
                if self.shuffle && !self.playlists.is_empty() {
                    use rand::seq::SliceRandom;
                    let mut rng = rand::thread_rng();
                    if let Some(random) = self.playlists.choose(&mut rng) {
                        self.select_playlist(&random.id.clone())?;
                        return Ok(());
                    }
                }
            }

            if let Some(first) = self.playlists.first() {
                self.select_playlist(&first.id.clone())?
            }
        } else {
            self.update_selected_playlist();
        }
        Ok(())
    }

    pub fn advance_position(&mut self, delta_secs: f64) -> AdvanceResult {
        self.position_secs += delta_secs;
        let past_end = self
            .get_selected_track()
            .map(|t| t.duration_secs < self.position_secs)
            == Some(true);
        if !past_end {
            return AdvanceResult::StillPlaying;
        }
        match self.repeat {
            RepeatMode::Single => {
                self.position_secs = 0.0;
                AdvanceResult::NextTrack
            }
            RepeatMode::Playlist => {
                self.advance_track(AdvanceDirection::Next);
                AdvanceResult::NextTrack
            }
            RepeatMode::Off => {
                let num_tracks = self
                    .get_selected_playlist()
                    .map(|pl| pl.tracks.len())
                    .unwrap_or(0);
                let at_last = num_tracks == 0 || self.track_index + 1 >= num_tracks;
                if at_last {
                    self.playing = false;
                    self.position_secs = self
                        .get_selected_track()
                        .map(|t| t.duration_secs)
                        .unwrap_or(0.0);
                    AdvanceResult::Stopped
                } else {
                    self.advance_track(AdvanceDirection::Next);
                    AdvanceResult::NextTrack
                }
            }
        }
    }

    pub fn advance_track(&mut self, direction: AdvanceDirection) {
        let num_tracks = self
            .get_selected_playlist()
            .map(|pl| pl.tracks.len())
            .unwrap_or(0);
        if num_tracks == 0 {
            eprintln!("advance_track: Current playlist has no tracks");
            return;
        }

        let _ = self.select_track(match direction {
            AdvanceDirection::Next => (self.track_index + 1) % num_tracks,
            AdvanceDirection::Prev => (self.track_index + num_tracks - 1) % num_tracks,
        });
        self.position_secs = 0.0;
    }

    pub fn get_playlists(&self) -> &Vec<Playlist> {
        &self.playlists
    }

    fn rebuild_selected_from(&mut self, source: &Playlist) {
        let current_track_id = self.get_selected_track().map(|t| t.track_id.clone());
        let mut pl = source.clone();
        if self.shuffle {
            pl.shuffle();
        }
        self.track_index = current_track_id
            .as_ref()
            .and_then(|id| pl.tracks.iter().position(|t| &t.track_id == id))
            .unwrap_or(0);
        self.selected_playlist = Some(pl);
    }

    pub fn set_shuffle(&mut self, shuffle: bool) {
        self.shuffle = shuffle;
        let Some(selected) = self.selected_playlist.clone() else {
            return;
        };
        if let Some(source) = self.playlists.iter().find(|p| p.id == selected.id).cloned() {
            self.rebuild_selected_from(&source);
        }
    }

    pub fn update_selected_playlist(&mut self) {
        let Some(selected) = self.selected_playlist.clone() else {
            return;
        };
        if let Some(updated) = self.playlists.iter().find(|p| p.id == selected.id).cloned() {
            self.rebuild_selected_from(&updated);
        }
    }

    pub fn select_playlist(&mut self, id: &str) -> Result<(), String> {
        let current_id = self
            .selected_playlist
            .as_ref()
            .map(|pl| pl.id.as_str())
            .unwrap_or("");
        if id == current_id {
            info!(
                "select_playlist: Playlist '{}' is already selected; no change",
                id
            );
            return Ok(());
        }
        if let Some(pl) = self.playlists.iter().find(|p| p.id == id) {
            info!("select_playlist: Selecting playlist '{}'", pl.name);
            let mut pl = pl.clone();
            if self.shuffle {
                info!(
                    "select_playlist: Shuffling tracks in selected playlist '{}'",
                    pl.name
                );
                pl.shuffle();
            }
            self.selected_playlist = Some(pl);
            self.position_secs = 0.0;
            self.select_track(0)?;
            Ok(())
        } else {
            Err("Invalid playlist id".to_string())
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    fn track(id: &str, duration_secs: f64) -> Track {
        Track {
            track_id: id.to_string(),
            cover_art_id: None,
            title: id.to_string(),
            artist: String::new(),
            album: String::new(),
            duration_secs,
        }
    }

    fn playlist(id: &str, track_ids: &[&str]) -> Playlist {
        Playlist {
            id: id.to_string(),
            name: id.to_string(),
            tracks: track_ids.iter().map(|t| track(t, 100.0)).collect(),
        }
    }

    /// Shuffle-off is the deterministic path; keep tests independent of `rand`.
    fn state_with(playlists: Vec<Playlist>) -> SharedState {
        let mut s = SharedState::new();
        s.shuffle = false;
        s.set_playlists(playlists).unwrap();
        s
    }

    #[test]
    fn selecting_a_playlist_switches_the_active_one_when_shuffle_off() {
        let mut s = state_with(vec![playlist("a", &["a1"]), playlist("b", &["b1", "b2"])]);
        s.select_playlist("b").unwrap();
        assert_eq!(s.get_selected_playlist().map(|p| p.id.as_str()), Some("b"));
        assert_eq!(s.get_selected_track().map(|t| t.track_id.as_str()), Some("b1"));
    }

    #[test]
    fn selecting_an_unknown_playlist_errors() {
        let mut s = state_with(vec![playlist("a", &["a1"])]);
        assert!(s.select_playlist("nope").is_err());
    }

    #[test]
    fn advance_track_wraps_in_both_directions() {
        let mut s = state_with(vec![playlist("a", &["a1", "a2", "a3"])]);
        s.advance_track(AdvanceDirection::Prev);
        assert_eq!(s.get_selected_track().map(|t| t.track_id.as_str()), Some("a3"));
        s.advance_track(AdvanceDirection::Next);
        assert_eq!(s.get_selected_track().map(|t| t.track_id.as_str()), Some("a1"));
    }

    #[test]
    fn select_track_rejects_out_of_bounds() {
        let mut s = state_with(vec![playlist("a", &["a1", "a2"])]);
        assert!(s.select_track(5).is_err());
        assert!(s.select_track(1).is_ok());
    }

    #[test]
    fn advance_position_rolls_over_to_next_track_at_end() {
        let mut s = state_with(vec![playlist("a", &["a1", "a2"])]);
        assert!(matches!(s.advance_position(50.0), AdvanceResult::StillPlaying));
        assert!(matches!(s.advance_position(60.0), AdvanceResult::NextTrack));
        assert_eq!(s.get_selected_track().map(|t| t.track_id.as_str()), Some("a2"));
        assert_eq!(s.position_secs, 0.0);
    }

    #[test]
    fn advance_off_stops_at_end_of_last_track() {
        let mut s = state_with(vec![playlist("a", &["a1", "a2"])]);
        s.repeat = RepeatMode::Off;
        s.playing = true;
        s.select_track(1).unwrap();
        assert!(matches!(s.advance_position(150.0), AdvanceResult::Stopped));
        assert!(!s.playing);
        assert_eq!(s.position_secs, 100.0);
        assert_eq!(s.get_selected_track().map(|t| t.track_id.as_str()), Some("a2"));
    }

    #[test]
    fn advance_single_replays_current_track() {
        let mut s = state_with(vec![playlist("a", &["a1", "a2"])]);
        s.repeat = RepeatMode::Single;
        assert!(matches!(s.advance_position(150.0), AdvanceResult::NextTrack));
        assert_eq!(s.get_selected_track().map(|t| t.track_id.as_str()), Some("a1"));
        assert_eq!(s.position_secs, 0.0);
    }

    #[test]
    fn advance_playlist_wraps_at_end() {
        let mut s = state_with(vec![playlist("a", &["a1", "a2"])]);
        s.repeat = RepeatMode::Playlist;
        s.select_track(1).unwrap();
        assert!(matches!(s.advance_position(150.0), AdvanceResult::NextTrack));
        assert_eq!(s.get_selected_track().map(|t| t.track_id.as_str()), Some("a1"));
    }

    #[test]
    fn set_shuffle_off_restores_source_order_and_keeps_track() {
        let mut s = state_with(vec![playlist("a", &["a1", "a2", "a3"])]);
        s.select_track(2).unwrap();
        s.set_shuffle(true);
        s.set_shuffle(false);
        let ids: Vec<&str> = s
            .get_selected_playlist()
            .unwrap()
            .tracks
            .iter()
            .map(|t| t.track_id.as_str())
            .collect();
        assert_eq!(ids, vec!["a1", "a2", "a3"]);
        assert_eq!(s.get_selected_track().map(|t| t.track_id.as_str()), Some("a3"));
    }
}

pub mod msg {
    use serde::{Deserialize, Serialize};

    use crate::{RepeatMode, SharedState};

    #[derive(Clone, Debug, Serialize, Deserialize)]
    #[serde(tag = "type", rename_all = "snake_case")]
    pub enum ClientMessage {
        GetState,
        SetPlaying { playing: bool },
        TogglePlay,
        PrevTrack,
        NextTrack,
        SelectPlaylist { id: String },
        Seek { position_secs: f64 },
        SetVolume { volume: f64 },
        SetTrackIndex { index: usize },
        SetPositionSeconds { seconds: f64 },
        SetShuffle { shuffle: bool },
        SetRepeat { repeat: RepeatMode },
        SetConfig {
            url: String,
            username: String,
            password: String,
        },
    }

    #[derive(Clone, Debug, Serialize, Deserialize)]
    #[serde(tag = "type", rename_all = "snake_case")]
    pub enum ServerEvent {
        /// Sent once when a client connects. `local` is true when the connection
        /// originates from the machine running the server (loopback) — i.e. the
        /// player (Pi kiosk / desktop app). Remote clients get `local = false`
        /// and default to control-only (no local audio), with a "play here" opt-in.
        Hello { local: bool },
        Error { message: String },
        State { state: SharedState },
        NeedsConfig,
    }
}

pub use msg::{ClientMessage, ServerEvent};
