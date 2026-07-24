use std::time::{Duration, Instant};

use eyre::{Result, eyre};
use penni_shared_state::msg::ServerEvent;
use penni_shared_state::{AdvanceResult, SharedState};
use tokio::sync::{broadcast, mpsc, oneshot};
use tracing::info;

#[derive(Clone)]
pub struct AppState {
    pub cmd_tx: mpsc::Sender<Command>,
    pub tx: broadcast::Sender<ServerEvent>,
    pub http: reqwest::Client,
}

impl AppState {
    /// Forward a fire-and-forget command to the state actor.
    pub async fn send_cmd(&self, cmd: Command) -> Result<()> {
        self.cmd_tx
            .send(cmd)
            .await
            .map_err(|_| eyre!("state actor unavailable"))
    }

    /// Send a command that carries a `oneshot` reply channel and await the
    /// actor's `Result`. `make_cmd` receives the reply sender so callers only
    /// name the command variant. The inner `Result<(), String>` is the domain
    /// validation outcome, which the client sees as an `Error` event.
    pub async fn send_cmd_with_reply(
        &self,
        make_cmd: impl FnOnce(oneshot::Sender<Result<(), String>>) -> Command,
    ) -> Result<Result<(), String>> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.send_cmd(make_cmd(reply_tx)).await?;
        reply_rx
            .await
            .map_err(|_| eyre!("state actor dropped reply"))
    }
}

#[derive(Debug)]
pub enum Command {
    GetState {
        reply: oneshot::Sender<SharedState>,
    },

    SetPlaying {
        playing: bool,
    },

    SetVolume {
        volume: f64,
    },

    SetPositionSeconds {
        seconds: f64,
    },

    SetShuffle {
        shuffle: bool,
    },

    SetRepeat {
        repeat: penni_shared_state::RepeatMode,
    },

    TogglePlay,

    NextTrack,

    PrevTrack,

    Seek {
        position_secs: f64,
    },

    TrackFinished {
        track_id: String,
        generation: u64,
    },

    SelectPlaylist {
        id: String,
        reply: oneshot::Sender<Result<(), String>>,
    },

    LoadSelectedPlaylist {
        playlist: penni_shared_state::Playlist,
        reply: Option<oneshot::Sender<Result<(), String>>>,
    },

    SetTrackIndex {
        index: usize,
        reply: oneshot::Sender<Result<(), String>>,
    },

    Tick {
        delta_secs: f64,
    },

    ReplacePlaylists {
        playlists: Vec<penni_shared_state::Playlist>,
    },
}

pub fn spawn_state_actor(mut rx: mpsc::Receiver<Command>, tx: broadcast::Sender<ServerEvent>) {
    tokio::spawn(async move {
        let mut state = SharedState::new();

        while let Some(cmd) = rx.recv().await {
            let mut should_broadcast = false;

            match cmd {
                Command::GetState { reply } => {
                    // Best-effort reply; caller may have dropped.
                    let _ = reply.send(state.clone());
                }

                Command::SetPlaying { playing } => {
                    if state.playing != playing {
                        state.playing = playing;
                        should_broadcast = true;
                    }
                }

                Command::SetVolume { volume } => {
                    let volume = volume.clamp(0.0, 1.0);
                    if (state.volume - volume).abs() > f64::EPSILON {
                        state.volume = volume;
                        should_broadcast = true;
                    }
                }

                Command::SetPositionSeconds { seconds } => {
                    let secs = seconds.max(0.0);
                    if (state.position_secs - secs).abs() > f64::EPSILON {
                        state.position_secs = secs;
                        should_broadcast = true;
                    }
                }

                Command::SetShuffle { shuffle } => {
                    if state.shuffle != shuffle {
                        state.set_shuffle(shuffle);
                        should_broadcast = true;
                    }
                }

                Command::SetRepeat { repeat } => {
                    if state.repeat != repeat {
                        state.repeat = repeat;
                        should_broadcast = true;
                    }
                }

                Command::TogglePlay => {
                    state.playing = !state.playing;
                    should_broadcast = true;
                }

                Command::NextTrack => {
                    state.advance_track(penni_shared_state::AdvanceDirection::Next);
                    state.playback_generation = state.playback_generation.wrapping_add(1);
                    should_broadcast = true;
                }

                Command::PrevTrack => {
                    state.advance_track(penni_shared_state::AdvanceDirection::Prev);
                    state.playback_generation = state.playback_generation.wrapping_add(1);
                    should_broadcast = true;
                }

                Command::Seek { position_secs } => {
                    let secs = position_secs.max(0.0);
                    if (state.position_secs - secs).abs() > f64::EPSILON {
                        state.position_secs = secs;
                        state.playback_generation = state.playback_generation.wrapping_add(1);
                        should_broadcast = true;
                    }
                }

                Command::TrackFinished {
                    track_id,
                    generation,
                } => {
                    let current_id = state
                        .get_selected_track()
                        .map(|track| track.track_id.as_str());
                    if current_id == Some(track_id.as_str())
                        && state.playback_generation == generation
                        && state.playing
                    {
                        state.advance_track(penni_shared_state::AdvanceDirection::Next);
                        state.playback_generation = state.playback_generation.wrapping_add(1);
                        should_broadcast = true;
                    }
                }

                Command::SelectPlaylist { id, reply } => match state.select_playlist(&id) {
                    Ok(()) => {
                        state.playback_generation = state.playback_generation.wrapping_add(1);
                        should_broadcast = true;
                        let _ = reply.send(Ok(()));
                    }
                    Err(message) => {
                        let _ = reply.send(Err(message));
                    }
                },

                Command::LoadSelectedPlaylist { playlist, reply } => {
                    let result = state.load_selected_playlist(playlist);
                    if result.is_ok() {
                        should_broadcast = true;
                    }
                    if let Some(reply) = reply {
                        let _ = reply.send(result);
                    }
                }

                Command::SetTrackIndex { index, reply } => match state.select_track(index) {
                    Ok(()) => {
                        state.position_secs = 0.0;
                        state.playback_generation = state.playback_generation.wrapping_add(1);
                        should_broadcast = true;
                        let _ = reply.send(Ok(()));
                    }
                    Err(message) => {
                        let _ = reply.send(Err(message));
                    }
                },

                Command::Tick { delta_secs } => {
                    if state.playing {
                        let advance = state.advance_position(delta_secs);
                        if matches!(advance, AdvanceResult::NextTrack | AdvanceResult::Stopped) {
                            should_broadcast = true;
                        }
                    }
                }

                Command::ReplacePlaylists { playlists } => {
                    if *state.get_playlists() != playlists {
                        if let Err(e) = state.set_playlists(playlists) {
                            tracing::error!(error = %e, "failed to set playlists");
                        }
                        should_broadcast = true;
                    }
                }
            }

            if should_broadcast {
                let _ = tx.send(ServerEvent::State {
                    state: state.clone(),
                });
                info!("broadcasting state update");
            }
        }
    });
}

pub async fn snapshot_state(app: &AppState) -> Option<SharedState> {
    let (reply_tx, reply_rx) = oneshot::channel();
    app.cmd_tx
        .send(Command::GetState { reply: reply_tx })
        .await
        .ok()?;
    reply_rx.await.ok()
}

pub fn spawn_position_ticker(app: AppState) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        loop {
            tick.tick().await;

            // Best-effort: if actor is gone, stop ticking.
            if app
                .cmd_tx
                .send(Command::Tick { delta_secs: 1.0 })
                .await
                .is_err()
            {
                break;
            }
        }
    });
}

pub fn spawn_playlist_refresher(app: AppState) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(10));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        // Refresh immediately on spawn, then continue on the interval.
        let mut first = true;

        loop {
            if first {
                first = false;
            } else {
                tick.tick().await;
            }

            info!("refreshing playlists from Subsonic...");
            let refresh_started = Instant::now();

            let fetched = match crate::subsonic::get_playlist_catalog().await {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("[penni] failed to refresh playlists from Subsonic: {e:#}");
                    tracing::error!(error = %e, "failed to refresh playlists from Subsonic");
                    continue;
                }
            };

            info!(
                playlists = fetched.len(),
                elapsed_ms = refresh_started.elapsed().as_millis(),
                "fetched playlist catalog from Subsonic"
            );

            // Best-effort: if actor is gone, exit refresher.
            if app
                .cmd_tx
                .send(Command::ReplacePlaylists { playlists: fetched })
                .await
                .is_err()
            {
                break;
            }

            load_selected_playlist(&app).await;
        }
    });
}

pub async fn load_selected_playlist(app: &AppState) {
    let Some(snapshot) = snapshot_state(app).await else {
        return;
    };
    let Some(selected) = snapshot.get_selected_playlist() else {
        return;
    };
    let playlist_id = selected.id.clone();
    let playlist_name = selected.name.clone();
    let started = Instant::now();
    let playlist = match crate::subsonic::get_playlist(&playlist_id, &playlist_name).await {
        Ok(playlist) => playlist,
        Err(error) => {
            tracing::error!(error = %error, playlist = %playlist_id, "failed to load selected playlist");
            return;
        }
    };
    tracing::info!(
        playlist = %playlist_id,
        tracks = playlist.tracks.len(),
        elapsed_ms = started.elapsed().as_millis(),
        "loaded selected playlist from Subsonic"
    );
    let _ = app
        .cmd_tx
        .send(Command::LoadSelectedPlaylist {
            playlist,
            reply: None,
        })
        .await;
}

pub async fn shutdown_signal() {
    let ctrl_c = async {
        tokio::signal::ctrl_c()
            .await
            .expect("failed to install Ctrl+C handler");
    };

    #[cfg(unix)]
    let terminate = async {
        use tokio::signal::unix::{SignalKind, signal};
        let mut sigterm =
            signal(SignalKind::terminate()).expect("failed to install SIGTERM handler");
        sigterm.recv().await;
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }

    tokio::time::sleep(Duration::from_millis(50)).await;
}
