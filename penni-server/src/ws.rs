use std::net::SocketAddr;

use axum::{
    extract::ConnectInfo,
    extract::State,
    extract::ws::{Message, WebSocket, WebSocketUpgrade},
    response::Response,
};
use eyre::{Result, WrapErr, eyre};
use tokio::sync::broadcast;

use crate::state::{AppState, Command};

use penni_shared_state::msg::{ClientMessage, ServerEvent};

pub async fn ws_handler(
    ws: WebSocketUpgrade,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    State(state): State<AppState>,
) -> Response {
    // Loopback peer = the machine running the server (Pi kiosk / desktop app) →
    // the player. Anything else is a remote controller.
    let local = peer.ip().is_loopback();
    ws.on_upgrade(move |socket| handle_socket(socket, state, local))
}

async fn handle_socket(mut socket: WebSocket, app: AppState, local: bool) {
    let mut rx = app.tx.subscribe();

    let _ = send_event(&mut socket, &ServerEvent::Hello { local }).await;

    if let Some(snapshot) = crate::state::snapshot_state(&app).await {
        let _ = send_event(&mut socket, &ServerEvent::State { state: snapshot }).await;
    }

    if !crate::config::config_present() {
        let _ = send_event(&mut socket, &ServerEvent::NeedsConfig).await;
    }

    loop {
        tokio::select! {
            incoming = socket.recv() => {
                let Some(incoming) = incoming else { break; };
                let msg = match incoming {
                    Ok(m) => m,
                    Err(_) => break,
                };

                match msg {
                    Message::Text(text) => {
                        if let Err(e) = handle_client_text(&app, &mut socket, text.to_string()).await {
                            eprintln!("[penni] client message error: {e:#}");
                            let _ = send_event(&mut socket, &ServerEvent::Error { message: format!("{e:#}") }).await;
                        }
                    }
                    Message::Ping(payload) => { let _ = socket.send(Message::Pong(payload)).await; }
                    Message::Close(_) => break,
                    _ => {}
                }
            }

            evt = rx.recv() => {
                match evt {
                    Ok(evt) => {
                        if send_event(&mut socket, &evt).await.is_err() {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        if let Some(snapshot) = crate::state::snapshot_state(&app).await {
                            let _ = send_event(&mut socket, &ServerEvent::State { state: snapshot }).await;
                        }
                    }
                }
            }
        }
    }
}

async fn handle_client_text(app: &AppState, socket: &mut WebSocket, text: String) -> Result<()> {
    let msg: ClientMessage = serde_json::from_str(&text).wrap_err("invalid client JSON")?;

    match msg {
        ClientMessage::GetState => {
            let snapshot = crate::state::snapshot_state(app)
                .await
                .ok_or_else(|| eyre!("state actor unavailable"))?;

            send_event(socket, &ServerEvent::State { state: snapshot })
                .await
                .wrap_err("websocket send failed")?;
        }

        // Fire-and-forget commands: forwarded to the state actor, which
        // broadcasts the resulting state to every client.
        ClientMessage::SetPlaying { playing } => {
            app.send_cmd(Command::SetPlaying { playing }).await?
        }
        ClientMessage::SetVolume { volume } => app.send_cmd(Command::SetVolume { volume }).await?,
        ClientMessage::SetPositionSeconds { seconds } => {
            app.send_cmd(Command::SetPositionSeconds { seconds })
                .await?
        }
        ClientMessage::SetShuffle { shuffle } => {
            app.send_cmd(Command::SetShuffle { shuffle }).await?
        }
        ClientMessage::SetRepeat { repeat } => app.send_cmd(Command::SetRepeat { repeat }).await?,
        ClientMessage::TogglePlay => app.send_cmd(Command::TogglePlay).await?,
        ClientMessage::NextTrack => app.send_cmd(Command::NextTrack).await?,
        ClientMessage::PrevTrack => app.send_cmd(Command::PrevTrack).await?,
        ClientMessage::Seek { position_secs } => {
            app.send_cmd(Command::Seek { position_secs }).await?
        }
        ClientMessage::TrackFinished {
            track_id,
            generation,
        } => {
            app.send_cmd(Command::TrackFinished {
                track_id,
                generation,
            })
            .await?
        }

        // Commands whose validation can fail: the actor replies, and a rejection
        // is surfaced to this client as an Error event.
        ClientMessage::SelectPlaylist { id } => {
            let snapshot = crate::state::snapshot_state(app)
                .await
                .ok_or_else(|| eyre!("state actor unavailable"))?;
            let name = snapshot
                .get_playlists()
                .iter()
                .find(|playlist| playlist.id == id)
                .map(|playlist| playlist.name.clone())
                .ok_or_else(|| eyre!("Invalid playlist id"))?;

            let selected = app
                .send_cmd_with_reply(|reply| Command::SelectPlaylist {
                    id: id.clone(),
                    reply,
                })
                .await?;
            let selection_failed = selected.is_err();
            reply_or_error(socket, selected).await?;
            if selection_failed {
                return Ok(());
            }

            let playlist = crate::subsonic::get_playlist(&id, &name).await?;
            let loaded = app
                .send_cmd_with_reply(|reply| Command::LoadSelectedPlaylist {
                    playlist,
                    reply: Some(reply),
                })
                .await?;
            reply_or_error(socket, loaded).await?
        }
        ClientMessage::SetTrackIndex { index } => {
            reply_or_error(
                socket,
                app.send_cmd_with_reply(|reply| Command::SetTrackIndex { index, reply })
                    .await?,
            )
            .await?
        }

        ClientMessage::SetConfig {
            url,
            username,
            password,
        } => {
            crate::config::write_config(url.trim(), username.trim(), &password)
                .wrap_err("failed to save credentials")?;
            let playlists = crate::subsonic::get_playlist_catalog()
                .await
                .wrap_err("could not reach Subsonic with the provided credentials")?;
            app.send_cmd(Command::ReplacePlaylists { playlists })
                .await?;
            let app = app.clone();
            tokio::spawn(async move {
                crate::state::load_selected_playlist(&app).await;
            });
        }
    }

    Ok(())
}

/// Relay an actor reply: `Err(message)` becomes an `Error` event to the client.
async fn reply_or_error(socket: &mut WebSocket, reply: Result<(), String>) -> Result<()> {
    if let Err(message) = reply {
        send_event(socket, &ServerEvent::Error { message })
            .await
            .wrap_err("websocket send failed")?;
    }
    Ok(())
}

async fn send_event(socket: &mut WebSocket, evt: &ServerEvent) -> Result<(), axum::Error> {
    let text = serde_json::to_string(evt).expect("ServerEvent must be serializable");
    socket.send(Message::Text(text.into())).await
}
