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
        shuffle_tracks(&mut self.tracks);
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn shuffle_tracks(tracks: &mut [Track]) {
    use rand::seq::SliceRandom;
    let mut rng = rand::thread_rng();
    tracks.shuffle(&mut rng);
}

#[cfg(target_arch = "wasm32")]
fn shuffle_tracks(_tracks: &mut [Track]) {}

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
    #[serde(default)]
    pub playback_generation: u64,
    pub shuffle: bool,
    pub volume: f64,
    #[serde(default)]
    pub repeat: RepeatMode,
    selected_playlist: Option<Playlist>,
    playlists: Vec<Playlist>,
    track_index: usize,
    #[serde(skip)]
    shuffle_history: Vec<String>,
    #[serde(skip)]
    shuffle_history_index: usize,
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
            shuffle_history: Vec::new(),
            shuffle_history_index: 0,
            position_secs: 0.0,
            playing: false,
            playback_generation: 0,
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

    /// Return the track the local audio engine should prefetch next. This is
    /// derived from the same queue/history rules used by `advance_track`.
    pub fn get_next_track(&self) -> Option<&Track> {
        let playlist = self.selected_playlist.as_ref()?;
        if self.shuffle {
            self.next_shuffle_index()
                .and_then(|index| playlist.tracks.get(index))
        } else {
            playlist
                .tracks
                .get(self.track_index.saturating_add(1))
                .or_else(|| match self.repeat {
                    RepeatMode::Playlist => playlist.tracks.first(),
                    _ => None,
                })
        }
    }

    pub fn select_track(&mut self, index: usize) -> Result<(), String> {
        let num_tracks = self
            .get_selected_playlist()
            .map(|pl| pl.tracks.len())
            .ok_or_else(|| "No playlist selected".to_string())?;
        if index < num_tracks {
            self.track_index = index;
            self.position_secs = 0.0;
            self.record_shuffle_track();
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
            let selected_id = self
                .selected_playlist
                .as_ref()
                .map(|playlist| playlist.id.clone());
            if let Some(selected_id) = selected_id {
                if let Some(catalog_entry) = self
                    .playlists
                    .iter()
                    .find(|playlist| playlist.id == selected_id)
                    .cloned()
                {
                    if catalog_entry.tracks.is_empty() {
                        if let Some(selected) = self.selected_playlist.as_mut() {
                            selected.name = catalog_entry.name;
                        }
                    } else {
                        self.update_selected_playlist();
                    }
                } else {
                    self.update_selected_playlist();
                }
            }
        }
        Ok(())
    }

    fn current_track_id(&self) -> Option<&str> {
        self.get_selected_track()
            .map(|track| track.track_id.as_str())
    }

    fn reset_shuffle_history(&mut self) {
        self.shuffle_history.clear();
        self.shuffle_history_index = 0;
        if let Some(track_id) = self.current_track_id() {
            self.shuffle_history.push(track_id.to_string());
        }
    }

    fn record_shuffle_track(&mut self) {
        if !self.shuffle {
            self.shuffle_history.clear();
            self.shuffle_history_index = 0;
            return;
        }

        let Some(track_id) = self.current_track_id().map(str::to_owned) else {
            return;
        };

        if self.shuffle_history.is_empty() {
            self.shuffle_history.push(track_id);
            self.shuffle_history_index = 0;
            return;
        }

        self.shuffle_history
            .truncate(self.shuffle_history_index + 1);
        if self.shuffle_history.last() != Some(&track_id) {
            self.shuffle_history.push(track_id);
            self.shuffle_history_index = self.shuffle_history.len() - 1;
        }
    }

    fn select_track_by_id(&mut self, track_id: &str) -> bool {
        let Some(index) = self.selected_playlist.as_ref().and_then(|playlist| {
            playlist
                .tracks
                .iter()
                .position(|track| track.track_id == track_id)
        }) else {
            return false;
        };

        self.track_index = index;
        self.position_secs = 0.0;
        true
    }

    fn shuffle_queue(&mut self) {
        if let Some(playlist) = self.selected_playlist.as_mut() {
            shuffle_tracks(&mut playlist.tracks);
        }
    }

    fn next_shuffle_index(&self) -> Option<usize> {
        let playlist = self.selected_playlist.as_ref()?;
        let current_id = self.current_track_id();

        playlist
            .tracks
            .iter()
            .enumerate()
            .skip(self.track_index.saturating_add(1))
            .chain(playlist.tracks.iter().enumerate().take(self.track_index))
            .find(|(_, track)| {
                Some(track.track_id.as_str()) != current_id
                    && !self
                        .shuffle_history
                        .iter()
                        .any(|played| played == &track.track_id)
            })
            .map(|(index, _)| index)
    }

    fn has_shuffle_next(&self) -> bool {
        self.shuffle_history_index + 1 < self.shuffle_history.len()
            || self.next_shuffle_index().is_some()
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
                let at_last = if self.shuffle {
                    !self.has_shuffle_next()
                } else {
                    num_tracks == 0 || self.track_index + 1 >= num_tracks
                };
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

        if self.shuffle {
            match direction {
                AdvanceDirection::Prev => {
                    if self.shuffle_history_index > 0 {
                        self.shuffle_history_index -= 1;
                        if let Some(track_id) = self
                            .shuffle_history
                            .get(self.shuffle_history_index)
                            .cloned()
                        {
                            let _ = self.select_track_by_id(&track_id);
                        }
                    }
                }
                AdvanceDirection::Next => {
                    if self.shuffle_history_index + 1 < self.shuffle_history.len() {
                        self.shuffle_history_index += 1;
                        if let Some(track_id) = self
                            .shuffle_history
                            .get(self.shuffle_history_index)
                            .cloned()
                        {
                            let _ = self.select_track_by_id(&track_id);
                        }
                    } else if let Some(index) = self.next_shuffle_index() {
                        let _ = self.select_track(index);
                    } else {
                        let current_id = self.current_track_id().map(str::to_owned);
                        self.shuffle_queue();
                        self.track_index = current_id
                            .as_deref()
                            .and_then(|id| {
                                self.selected_playlist.as_ref().and_then(|playlist| {
                                    playlist
                                        .tracks
                                        .iter()
                                        .position(|track| track.track_id == id)
                                })
                            })
                            .unwrap_or(0);
                        self.reset_shuffle_history();
                        if num_tracks > 1 {
                            if let Some(index) = self.next_shuffle_index() {
                                let _ = self.select_track(index);
                            }
                        }
                    }
                }
            }
            return;
        }

        let _ = self.select_track(match direction {
            AdvanceDirection::Next => (self.track_index + 1) % num_tracks,
            AdvanceDirection::Prev => (self.track_index + num_tracks - 1) % num_tracks,
        });
    }

    pub fn get_playlists(&self) -> &Vec<Playlist> {
        &self.playlists
    }

    fn rebuild_selected_from(&mut self, source: &Playlist, reshuffle: bool) {
        let current_track_id = self.current_track_id().map(str::to_owned);
        let mut pl = source.clone();

        if self.shuffle && !reshuffle {
            if let Some(previous) = self.selected_playlist.as_ref() {
                let mut retained = Vec::with_capacity(source.tracks.len());
                for track in &previous.tracks {
                    if let Some(updated) = source
                        .tracks
                        .iter()
                        .find(|candidate| candidate.track_id == track.track_id)
                    {
                        retained.push(updated.clone());
                    }
                }
                let mut added: Vec<_> = source
                    .tracks
                    .iter()
                    .filter(|track| {
                        !retained
                            .iter()
                            .any(|queued| queued.track_id == track.track_id)
                    })
                    .cloned()
                    .collect();
                shuffle_tracks(&mut added);
                retained.extend(added);
                pl.tracks = retained;
            }
        } else if self.shuffle {
            pl.shuffle();
        }

        self.selected_playlist = Some(pl);
        self.track_index = current_track_id
            .as_deref()
            .and_then(|id| {
                self.selected_playlist.as_ref().and_then(|playlist| {
                    playlist
                        .tracks
                        .iter()
                        .position(|track| track.track_id == id)
                })
            })
            .unwrap_or(0);

        if self.shuffle {
            let valid_ids: std::collections::HashSet<_> = self
                .selected_playlist
                .as_ref()
                .into_iter()
                .flat_map(|playlist| playlist.tracks.iter().map(|track| track.track_id.as_str()))
                .collect();
            self.shuffle_history
                .retain(|id| valid_ids.contains(id.as_str()));
            if self.shuffle_history.is_empty() {
                self.reset_shuffle_history();
            } else {
                self.shuffle_history_index = self
                    .current_track_id()
                    .and_then(|id| self.shuffle_history.iter().position(|played| played == id))
                    .unwrap_or_else(|| {
                        self.reset_shuffle_history();
                        0
                    });
            }
        } else {
            self.reset_shuffle_history();
        }
    }

    pub fn set_shuffle(&mut self, shuffle: bool) {
        self.shuffle = shuffle;
        let Some(selected) = self.selected_playlist.clone() else {
            return;
        };
        if let Some(source) = self.playlists.iter().find(|p| p.id == selected.id).cloned() {
            self.rebuild_selected_from(&source, true);
        }
    }

    pub fn update_selected_playlist(&mut self) {
        let Some(selected) = self.selected_playlist.clone() else {
            return;
        };
        if let Some(updated) = self.playlists.iter().find(|p| p.id == selected.id).cloned() {
            self.rebuild_selected_from(&updated, false);
        } else {
            self.selected_playlist = None;
            self.shuffle_history.clear();
            self.shuffle_history_index = 0;
            if let Some(first) = self.playlists.first().cloned() {
                let _ = self.select_playlist(&first.id);
            }
        }
    }

    pub fn load_selected_playlist(&mut self, playlist: Playlist) -> Result<(), String> {
        let selected_id = self
            .selected_playlist
            .as_ref()
            .map(|selected| selected.id.as_str())
            .ok_or_else(|| "No playlist selected".to_string())?;
        if selected_id != playlist.id {
            return Err("Playlist selection changed while loading".to_string());
        }

        if let Some(catalog_entry) = self
            .playlists
            .iter_mut()
            .find(|catalog_entry| catalog_entry.id == playlist.id)
        {
            *catalog_entry = playlist.clone();
        } else {
            self.playlists.push(playlist.clone());
        }

        self.rebuild_selected_from(&playlist, false);
        Ok(())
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
            self.track_index = 0;
            self.reset_shuffle_history();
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
        assert_eq!(
            s.get_selected_track().map(|t| t.track_id.as_str()),
            Some("b1")
        );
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
        assert_eq!(
            s.get_selected_track().map(|t| t.track_id.as_str()),
            Some("a3")
        );
        s.advance_track(AdvanceDirection::Next);
        assert_eq!(
            s.get_selected_track().map(|t| t.track_id.as_str()),
            Some("a1")
        );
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
        assert!(matches!(
            s.advance_position(50.0),
            AdvanceResult::StillPlaying
        ));
        assert!(matches!(s.advance_position(60.0), AdvanceResult::NextTrack));
        assert_eq!(
            s.get_selected_track().map(|t| t.track_id.as_str()),
            Some("a2")
        );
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
        assert_eq!(
            s.get_selected_track().map(|t| t.track_id.as_str()),
            Some("a2")
        );
    }

    #[test]
    fn advance_single_replays_current_track() {
        let mut s = state_with(vec![playlist("a", &["a1", "a2"])]);
        s.repeat = RepeatMode::Single;
        assert!(matches!(
            s.advance_position(150.0),
            AdvanceResult::NextTrack
        ));
        assert_eq!(
            s.get_selected_track().map(|t| t.track_id.as_str()),
            Some("a1")
        );
        assert_eq!(s.position_secs, 0.0);
    }

    #[test]
    fn advance_playlist_wraps_at_end() {
        let mut s = state_with(vec![playlist("a", &["a1", "a2"])]);
        s.repeat = RepeatMode::Playlist;
        s.select_track(1).unwrap();
        assert!(matches!(
            s.advance_position(150.0),
            AdvanceResult::NextTrack
        ));
        assert_eq!(
            s.get_selected_track().map(|t| t.track_id.as_str()),
            Some("a1")
        );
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
        assert_eq!(
            s.get_selected_track().map(|t| t.track_id.as_str()),
            Some("a3")
        );
    }

    #[test]
    fn shuffle_plays_every_track_once_before_starting_a_new_cycle() {
        let mut s = SharedState::new();
        s.set_playlists(vec![playlist("a", &["a1", "a2", "a3", "a4"])])
            .unwrap();

        let mut played = vec![s.get_selected_track().unwrap().track_id.clone()];
        for _ in 0..3 {
            s.advance_track(AdvanceDirection::Next);
            played.push(s.get_selected_track().unwrap().track_id.clone());
        }

        played.sort();
        played.dedup();
        assert_eq!(played, vec!["a1", "a2", "a3", "a4"]);
    }

    #[test]
    fn shuffle_previous_uses_listening_history_and_next_resumes_it() {
        let mut s = SharedState::new();
        s.set_playlists(vec![playlist("a", &["a1", "a2", "a3"])])
            .unwrap();

        s.advance_track(AdvanceDirection::Next);
        let second = s.get_selected_track().unwrap().track_id.clone();
        s.advance_track(AdvanceDirection::Next);
        let third = s.get_selected_track().unwrap().track_id.clone();

        s.advance_track(AdvanceDirection::Prev);
        assert_eq!(s.get_selected_track().unwrap().track_id, second);
        s.advance_track(AdvanceDirection::Next);
        assert_eq!(s.get_selected_track().unwrap().track_id, third);
    }

    #[test]
    fn shuffle_refresh_preserves_existing_queue_and_current_track() {
        let mut s = SharedState::new();
        s.set_playlists(vec![playlist("a", &["a1", "a2", "a3"])])
            .unwrap();
        s.advance_track(AdvanceDirection::Next);

        let before: Vec<String> = s
            .get_selected_playlist()
            .unwrap()
            .tracks
            .iter()
            .map(|track| track.track_id.clone())
            .collect();
        let current = s.get_selected_track().unwrap().track_id.clone();

        s.set_playlists(vec![playlist("a", &["a1", "a2", "a3", "a4"])])
            .unwrap();

        let after: Vec<String> = s
            .get_selected_playlist()
            .unwrap()
            .tracks
            .iter()
            .map(|track| track.track_id.clone())
            .collect();
        assert_eq!(&after[..before.len()], before.as_slice());
        assert_eq!(s.get_selected_track().unwrap().track_id, current);
        assert_eq!(after.len(), 4);
    }

    #[test]
    fn catalog_refresh_preserves_loaded_selected_playlist_until_details_arrive() {
        let mut s = SharedState::new();
        s.shuffle = false;
        s.set_playlists(vec![playlist("a", &["a1", "a2"])]).unwrap();
        s.set_playlists(vec![playlist("a", &[])]).unwrap();

        assert_eq!(
            s.get_selected_track().map(|track| track.track_id.as_str()),
            Some("a1")
        );
        assert!(s.get_playlists()[0].tracks.is_empty());
    }

    #[test]
    fn loading_selected_playlist_replaces_catalog_placeholder() {
        let mut s = SharedState::new();
        s.shuffle = false;
        s.set_playlists(vec![playlist("a", &[])]).unwrap();
        s.load_selected_playlist(playlist("a", &["a1", "a2"]))
            .unwrap();

        assert_eq!(
            s.get_selected_track().map(|track| track.track_id.as_str()),
            Some("a1")
        );
        assert_eq!(s.get_playlists()[0].tracks.len(), 2);
    }
}

pub mod msg {
    use serde::{Deserialize, Serialize};

    use crate::{RepeatMode, SharedState};

    #[derive(Clone, Debug, Serialize, Deserialize)]
    #[serde(tag = "type", rename_all = "snake_case")]
    pub enum ClientMessage {
        GetState,
        SetPlaying {
            playing: bool,
        },
        TogglePlay,
        PrevTrack,
        NextTrack,
        SelectPlaylist {
            id: String,
        },
        Seek {
            position_secs: f64,
        },
        TrackFinished {
            track_id: String,
            generation: u64,
        },
        SetVolume {
            volume: f64,
        },
        SetTrackIndex {
            index: usize,
        },
        SetPositionSeconds {
            seconds: f64,
        },
        SetShuffle {
            shuffle: bool,
        },
        SetRepeat {
            repeat: RepeatMode,
        },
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
        Hello {
            local: bool,
        },
        Error {
            message: String,
        },
        State {
            state: SharedState,
        },
        NeedsConfig,
    }
}

pub use msg::{ClientMessage, ServerEvent};
