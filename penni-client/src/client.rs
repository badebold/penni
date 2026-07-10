mod ui;
use crate::ui::dom::Dom;
use crate::ui::events;
use crate::ui::format::format_mm_ss;
use crate::ui::player::PlayerController;

use wasm_bindgen::prelude::*;

#[wasm_bindgen(start)]
fn run() -> Result<(), JsValue> {
    App::new()?.init()
}

use futures::StreamExt;
use futures::channel::mpsc;
use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;
use wasm_bindgen_futures::spawn_local;
use web_sys::HtmlMediaElement;
use web_time::{Duration, Instant};

use penni_shared_state::RepeatMode;
use penni_shared_state::msg::{ClientMessage, ServerEvent};

const SEEKING_GRACE: Duration = Duration::from_millis(250);
const COVER_SIZE: u32 = 2048;
const POSITION_THRESHOLD_SECS: f64 = 2.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Menu {
    Player,
    Playlist,
    Settings,
    Config,
}

/// Base delay before the first reconnect attempt, doubled on each failure.
const RECONNECT_BASE_MS: u32 = 500;
/// Ceiling for the reconnect backoff so we never stop trying but never hammer.
const RECONNECT_MAX_MS: u32 = 15_000;

/// Liveness of the `/ws` connection, surfaced in the settings menu. We retry
/// forever, so there is no terminal "disconnected" state — a dropped socket is
/// always `Reconnecting`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ConnStatus {
    Connecting,
    Connected,
    Reconnecting,
}

impl ConnStatus {
    /// CSS class driving the status dot colour (see `index.html`).
    fn css_class(self) -> &'static str {
        match self {
            ConnStatus::Connecting | ConnStatus::Reconnecting => "reconnecting",
            ConnStatus::Connected => "connected",
        }
    }
}

#[derive(Clone)]
enum UiMsg {
    TogglePlaylistMenu,
    ToggleSettingsMenu,
    TogglePlayback,
    Prev,
    Next,
    UpdateProgress,
    StartSeek,
    FinishSeek,
    SetShuffle,
    SetRepeat,
    SetPlayHere,
    SetVolume,
    SelectPlaylist(String),
    SubmitConfig,
}

#[derive(Clone)]
enum Msg {
    Ui(UiMsg),
    WsOpen,
    WsText(String),
    WsError(String),
    WsClosed,
    Reconnect,
}

pub struct App {
    dom: Dom,
    tx: Option<mpsc::UnboundedSender<Msg>>,
    ws: Option<web_sys::WebSocket>,
    ws_closures: Vec<JsValue>,
    listeners: Vec<events::EventHandle>,
    picker_listeners: Vec<events::EventHandle>,

    view: Menu,
    state: penni_shared_state::SharedState,

    // `/ws` liveness + reconnect backoff state. `reconnect_scheduled` guards
    // against arming two timers (a socket error usually fires just before its
    // close), and `reconnect_delay_ms` grows exponentially up to a cap.
    conn: ConnStatus,
    reconnect_delay_ms: u32,
    reconnect_scheduled: bool,

    player: PlayerController,
    file_loaded: Option<String>,
    seeking: bool,
    last_seek: Option<Instant>,
    play_initiated: bool,
    last_state_update: Option<Instant>,
    // Whether THIS device outputs audio. Defaults to the server-assigned role
    // (loopback player = true, remote controller = false); the "play here"
    // toggle lets a remote opt in. Controllers only send commands + show state.
    plays_audio: bool,
}

impl App {
    pub fn new() -> Result<Self, JsValue> {
        let state = penni_shared_state::SharedState::new();

        let dom = Dom::new()?;
        let player = PlayerController::new(dom.player.clone());

        Ok(Self {
            dom,
            tx: None,
            ws: None,
            ws_closures: Vec::new(),
            listeners: Vec::new(),
            picker_listeners: Vec::new(),
            conn: ConnStatus::Connecting,
            reconnect_delay_ms: RECONNECT_BASE_MS,
            reconnect_scheduled: false,
            view: Menu::Player,
            state,
            player,
            file_loaded: None,
            seeking: false,
            last_seek: None,
            play_initiated: false,
            last_state_update: None,
            plays_audio: false,
        })
    }

    pub fn init(mut self) -> Result<(), JsValue> {
        let (tx, mut rx) = mpsc::unbounded::<Msg>();
        self.tx = Some(tx.clone());

        self.wire_dom(tx.clone())?;
        self.connect_ws(tx.clone())?;

        // Wall-clock tick so the progress bar advances even without audio
        // `timeupdate` events — remote controllers have no local audio element,
        // so they interpolate the shared position on this timer instead.
        {
            let tx = tx.clone();
            let cb = Closure::wrap(Box::new(move || {
                let _ = tx.unbounded_send(Msg::Ui(UiMsg::UpdateProgress));
            }) as Box<dyn FnMut()>);
            if let Some(win) = web_sys::window() {
                let _ = win.set_interval_with_callback_and_timeout_and_arguments_0(
                    cb.as_ref().unchecked_ref(),
                    500,
                );
            }
            cb.forget();
        }

        self.update_connection_ui();
        self.render()?;

        spawn_local(async move {
            while let Some(msg) = rx.next().await {
                if let Err(e) = self.handle_msg(msg).await {
                    web_sys::console::error_1(&e);
                }
            }
        });

        Ok(())
    }

    fn send(&self, msg: &ClientMessage) -> Result<(), JsValue> {
        let ws = self
            .ws
            .as_ref()
            .ok_or_else(|| JsValue::from_str("websocket not connected"))?;
        let text =
            serde_json::to_string(msg).map_err(|e| JsValue::from_str(&format!("json: {e}")))?;
        ws.send_with_str(&text)?;
        Ok(())
    }

    fn wire_dom(&mut self, tx: mpsc::UnboundedSender<Msg>) -> Result<(), JsValue> {
        self.listeners.clear();

        // (element, event, message) — one persistent listener each, tracked in
        // `self.listeners` so they're torn down when the App drops.
        let bindings: [(web_sys::EventTarget, &'static str, UiMsg); 13] = [
            (self.dom.playlist_btn.clone().into(), "mousedown", UiMsg::TogglePlaylistMenu),
            (self.dom.prev_btn.clone().into(), "mousedown", UiMsg::Prev),
            (self.dom.play_btn.clone().into(), "mousedown", UiMsg::TogglePlayback),
            (self.dom.next_btn.clone().into(), "mousedown", UiMsg::Next),
            (self.dom.settings_menu_btn.clone().into(), "mousedown", UiMsg::ToggleSettingsMenu),
            (self.dom.shuffle_toggle.clone().into(), "change", UiMsg::SetShuffle),
            (self.dom.repeat_select.clone().into(), "change", UiMsg::SetRepeat),
            (self.dom.play_here_toggle.clone().into(), "change", UiMsg::SetPlayHere),
            (self.dom.volume_slider.clone().into(), "change", UiMsg::SetVolume),
            (self.dom.player.clone().into(), "timeupdate", UiMsg::UpdateProgress),
            (self.dom.progress.clone().into(), "mousedown", UiMsg::StartSeek),
            (self.dom.progress.clone().into(), "change", UiMsg::FinishSeek),
            (self.dom.config_submit.clone().into(), "mousedown", UiMsg::SubmitConfig),
        ];

        for (target, event, ui_msg) in bindings {
            let tx = tx.clone();
            let h = events::EventHandle::new(&target, event, move |_e| {
                let _ = tx.unbounded_send(Msg::Ui(ui_msg.clone()));
            })?;
            self.listeners.push(h);
        }

        Ok(())
    }

    fn connect_ws(&mut self, tx: mpsc::UnboundedSender<Msg>) -> Result<(), JsValue> {
        let window = web_sys::window().ok_or_else(|| JsValue::from_str("no window"))?;
        let location = window.location();
        let host = location.host()?;
        let scheme = if location.protocol()? == "https:" {
            "wss"
        } else {
            "ws"
        };
        let url = format!("{scheme}://{host}/ws");

        let ws = web_sys::WebSocket::new(&url)?;
        ws.set_binary_type(web_sys::BinaryType::Arraybuffer);

        self.ws_closures.clear();

        {
            let tx = tx.clone();
            let onmessage = Closure::wrap(Box::new(move |e: web_sys::MessageEvent| {
                if let Ok(js_s) = e.data().dyn_into::<js_sys::JsString>() {
                    let _ = tx.unbounded_send(Msg::WsText(js_s.into()));
                }
            }) as Box<dyn FnMut(web_sys::MessageEvent)>);
            ws.set_onmessage(Some(onmessage.as_ref().unchecked_ref()));
            self.ws_closures.push(onmessage.into_js_value());
        }

        {
            let tx = tx.clone();
            let onerror = Closure::wrap(Box::new(move |e: web_sys::ErrorEvent| {
                let _ = tx.unbounded_send(Msg::WsError(e.message()));
            }) as Box<dyn FnMut(web_sys::ErrorEvent)>);
            ws.set_onerror(Some(onerror.as_ref().unchecked_ref()));
            self.ws_closures.push(onerror.into_js_value());
        }

        {
            let tx = tx.clone();
            let onclose = Closure::wrap(Box::new(move |_e: web_sys::CloseEvent| {
                let _ = tx.unbounded_send(Msg::WsClosed);
            }) as Box<dyn FnMut(web_sys::CloseEvent)>);
            ws.set_onclose(Some(onclose.as_ref().unchecked_ref()));
            self.ws_closures.push(onclose.into_js_value());
        }

        {
            let tx = tx.clone();
            let onopen = Closure::wrap(Box::new(move |_e: web_sys::Event| {
                let _ = tx.unbounded_send(Msg::WsOpen);
            }) as Box<dyn FnMut(web_sys::Event)>);
            ws.set_onopen(Some(onopen.as_ref().unchecked_ref()));
            self.ws_closures.push(onopen.into_js_value());
        }

        self.ws = Some(ws);
        Ok(())
    }

    /// Arm a one-shot backoff timer that feeds `Msg::Reconnect`. No-op if one is
    /// already pending — a socket error and its close both route here. Mirrors
    /// the progress-ticker timer in `init` but uses `setTimeout`.
    fn schedule_reconnect(&mut self) {
        if self.reconnect_scheduled {
            return;
        }
        let Some(tx) = self.tx.clone() else {
            return;
        };
        let cb = Closure::wrap(Box::new(move || {
            let _ = tx.unbounded_send(Msg::Reconnect);
        }) as Box<dyn FnMut()>);
        if let Some(win) = web_sys::window() {
            let _ = win.set_timeout_with_callback_and_timeout_and_arguments_0(
                cb.as_ref().unchecked_ref(),
                self.reconnect_delay_ms as i32,
            );
            self.reconnect_scheduled = true;
        }
        cb.forget();
    }

    /// Refresh the settings-menu connection indicator. Safe to call from any
    /// menu — the element is always in the DOM (just hidden with its section).
    fn update_connection_ui(&self) {
        let el = &self.dom.connection_status;
        el.set_class_name(&format!("menu_item status {}", self.conn.css_class()));
        let label = self.server_label();
        let text = match self.conn {
            ConnStatus::Connecting => format!("connecting · {label}"),
            ConnStatus::Connected => format!("connected · {label}"),
            ConnStatus::Reconnecting => format!("reconnecting · {label}"),
        };
        el.set_text_content(Some(&text));
    }

    /// Human label for the server we're talking to, from the page host:
    /// loopback = "this device", `penni.local` (the Pi) = "pi", otherwise the
    /// hostname with any `.local` suffix trimmed.
    fn server_label(&self) -> String {
        let Some(win) = web_sys::window() else {
            return "server".to_string();
        };
        let host = win.location().hostname().unwrap_or_default();
        match host.as_str() {
            "" => "server".to_string(),
            "127.0.0.1" | "localhost" | "::1" => "this device".to_string(),
            "penni.local" => "pi".to_string(),
            other => other.trim_end_matches(".local").to_string(),
        }
    }

    async fn handle_msg(&mut self, msg: Msg) -> Result<(), JsValue> {
        match msg {
            Msg::Ui(UiMsg::TogglePlaylistMenu) => {
                self.view = match self.view {
                    Menu::Playlist => Menu::Player,
                    _ => Menu::Playlist,
                };
                self.render()?;
            }
            Msg::Ui(UiMsg::ToggleSettingsMenu) => {
                self.view = match self.view {
                    Menu::Settings => Menu::Player,
                    _ => Menu::Settings,
                };
                self.render()?;
            }
            Msg::Ui(UiMsg::Prev) => {
                self.send(&ClientMessage::PrevTrack)?;
            }
            Msg::Ui(UiMsg::Next) => {
                self.send(&ClientMessage::NextTrack)?;
            }
            Msg::Ui(UiMsg::TogglePlayback) => {
                if self.plays_audio && !self.play_initiated {
                    // First local play: unlock + start audio inside this user
                    // gesture (needed by browser autoplay policy).
                    self.play_initiated = true;
                    let track = self
                        .state
                        .get_selected_track()
                        .ok_or_else(|| JsValue::from_str("no track selected"))?;

                    if self.player.attr_src().is_empty() {
                        let src = format!("/api/stream/{}", track.track_id);
                        self.file_loaded = Some(src.clone());
                        self.player.element().set_src(&src);
                        self.player.element().load();
                    }

                    self.send(&ClientMessage::SetPlaying { playing: true })?;

                    if self.player.ready_state() >= HtmlMediaElement::HAVE_METADATA {
                        self.player.set_current_time(self.current_position());
                    }

                    self.player.play();
                    self.render()?;
                } else {
                    // Player already unlocked, or a pure controller: just toggle
                    // the shared playback state (audio, if any, follows in apply_state).
                    self.send(&ClientMessage::TogglePlay)?;
                }
            }
            Msg::Ui(UiMsg::UpdateProgress) => {
                if self.state.playing {
                    self.render_progress();
                }
            }
            Msg::Ui(UiMsg::StartSeek) => {
                self.seeking = true;
            }
            Msg::Ui(UiMsg::FinishSeek) => {
                self.seeking = false;
                let position = self.dom.progress.value_as_number().max(0.0);
                self.last_seek = Some(Instant::now());
                self.dom.player.set_current_time(position);
                self.send(&ClientMessage::Seek {
                    position_secs: position,
                })?;
            }
            Msg::Ui(UiMsg::SelectPlaylist(id)) => {
                self.send(&ClientMessage::SelectPlaylist { id })?;
                self.view = Menu::Player;
                self.render()?;

                if let Ok(Some(active)) = self
                    .dom
                    .playlist_menu_list
                    .query_selector(".playlist-item.active")
                {
                    active.scroll_into_view();
                }
            }
            Msg::Ui(UiMsg::SetShuffle) => {
                let shuffle = self.dom.shuffle_toggle.checked();
                self.send(&ClientMessage::SetShuffle { shuffle })?;
            }
            Msg::Ui(UiMsg::SetRepeat) => {
                let repeat = RepeatMode::from_value(&self.dom.repeat_select.value());
                self.send(&ClientMessage::SetRepeat { repeat })?;
            }
            Msg::Ui(UiMsg::SetPlayHere) => {
                let enable = self.dom.play_here_toggle.checked();
                self.set_plays_audio(enable)?;
            }
            Msg::Ui(UiMsg::SetVolume) => {
                // Shared player volume: any device (esp. a remote) can set it;
                // whichever clients play audio apply it in apply_state.
                let volume = self.dom.volume_slider.value_as_number().clamp(0.0, 1.0);
                self.send(&ClientMessage::SetVolume { volume })?;
            }
            Msg::Ui(UiMsg::SubmitConfig) => {
                let url = self.dom.config_url.value().trim().to_string();
                let username = self.dom.config_username.value().trim().to_string();
                let password = self.dom.config_password.value();
                if url.is_empty() || username.is_empty() {
                    self.dom
                        .config_status
                        .set_text_content(Some("server url and username are required"));
                } else {
                    self.dom.config_status.set_text_content(Some("saving…"));
                    self.send(&ClientMessage::SetConfig {
                        url,
                        username,
                        password,
                    })?;
                }
            }
            Msg::WsOpen => {
                self.conn = ConnStatus::Connected;
                self.reconnect_delay_ms = RECONNECT_BASE_MS;
                self.reconnect_scheduled = false;
                self.update_connection_ui();
                self.send(&ClientMessage::GetState)?;
            }
            Msg::WsText(text) => {
                let evt: ServerEvent = serde_json::from_str(&text)
                    .map_err(|e| JsValue::from_str(&format!("invalid server json: {e}: {text}")))?;
                match evt {
                    ServerEvent::Hello { local } => {
                        // Server-assigned role: loopback = player (audio on),
                        // remote = controller (audio off, opt in via "play here").
                        self.plays_audio = local;
                        if local {
                            // Player auto-follows shared playback (no manual tap
                            // needed); the kiosk runs with autoplay allowed.
                            self.play_initiated = true;
                        }
                        self.dom.play_here_toggle.set_checked(local);
                        self.update_connection_ui();
                        self.render()?;
                    }
                    ServerEvent::Error { message } => {
                        web_sys::console::error_1(&JsValue::from_str(&message));
                        if self.view == Menu::Config {
                            self.dom.config_status.set_text_content(Some(&message));
                        }
                    }
                    ServerEvent::State { state } => {
                        web_sys::console::debug_1(&JsValue::from_str(&format!("state update: {state:#?}")));
                        if self.view == Menu::Config && !state.get_playlists().is_empty() {
                            self.view = Menu::Player;
                        }
                        self.apply_state(state)?;
                    }
                    ServerEvent::NeedsConfig => {
                        self.view = Menu::Config;
                        self.render()?;
                    }
                }
            }
            Msg::WsError(message) => {
                web_sys::console::error_1(&JsValue::from_str(&format!("ws error: {message}")));
                // Reflect trouble in the UI, but let the (always-following)
                // close event own reconnect scheduling to avoid double timers.
                if self.conn == ConnStatus::Connected {
                    self.conn = ConnStatus::Reconnecting;
                    self.update_connection_ui();
                }
            }
            Msg::WsClosed => {
                // The socket is dead; clear it so `send` fails cleanly instead
                // of throwing on a CLOSED socket, then arm a backoff reconnect.
                self.ws = None;
                self.conn = ConnStatus::Reconnecting;
                self.update_connection_ui();
                self.schedule_reconnect();
            }
            Msg::Reconnect => {
                self.reconnect_scheduled = false;
                if let Some(tx) = self.tx.clone() {
                    // A fresh socket; `connect_ws` clears the old closures. On
                    // failure it closes again → this backoff repeats (capped).
                    self.connect_ws(tx)?;
                    self.reconnect_delay_ms = (self.reconnect_delay_ms * 2).min(RECONNECT_MAX_MS);
                }
            }
        }

        Ok(())
    }

    fn apply_state(&mut self, new_state: penni_shared_state::SharedState) -> Result<(), JsValue> {
        // Only touch the local audio element when this device is a player.
        // Controllers just follow the shared state and drive the UI.
        if self.plays_audio {
            self.player.set_volume(new_state.volume);
            if let Some(track) = new_state.get_selected_track() {
                let new_audio_src = format!("/api/stream/{}", track.track_id);

                if self.file_loaded.as_deref() != Some(new_audio_src.as_str()) {
                    self.file_loaded = Some(new_audio_src.clone());

                    let target_time = new_state.position_secs;
                    let should_play = new_state.playing && self.play_initiated;

                    self.player
                        .set_src_deferred(new_audio_src, target_time, should_play)?;
                }

                if self.state.playing && !new_state.playing {
                    self.player.pause();
                } else if !self.state.playing && new_state.playing && self.play_initiated {
                    self.player.play();
                }

                if self.can_adjust_player_position() {
                    let diff = (self.player.current_time() - new_state.position_secs).abs();
                    if diff > POSITION_THRESHOLD_SECS
                        && self.player.ready_state() >= HtmlMediaElement::HAVE_METADATA
                    {
                        self.player.set_current_time(new_state.position_secs);
                    }
                }
            }
        }

        self.state = new_state;
        self.last_state_update = Some(Instant::now());
        self.render()
    }

    fn render(&mut self) -> Result<(), JsValue> {
        match self.view {
            Menu::Player => self.render_player_menu(),
            Menu::Playlist => self.render_playlist_menu(),
            Menu::Settings => self.render_settings_menu(),
            Menu::Config => self.render_config_menu(),
        }
    }

    /// Show exactly one of the three top-level menus by toggling `active`.
    fn show_menu(&self, active: Menu) {
        self.dom
            .player_menu
            .set_class_name(if active == Menu::Player { "active" } else { "" });
        self.dom
            .playlist_menu
            .set_class_name(if active == Menu::Playlist { "active" } else { "" });
        self.dom
            .settings_menu
            .set_class_name(if active == Menu::Settings { "active" } else { "" });
        self.dom
            .config_menu
            .set_class_name(if active == Menu::Config { "active" } else { "" });
    }

    fn render_player_menu(&mut self) -> Result<(), JsValue> {
        self.show_menu(Menu::Player);

        self.picker_listeners.clear();

        self.dom.playlist_btn.set_inner_text(
            &self
                .state
                .get_selected_playlist()
                .map(|pl| pl.name.clone())
                .unwrap_or_default(),
        );

        if let Some(track) = self.state.get_selected_track() {
            self.dom.track_title.set_inner_text(&track.title);
            self.dom.track_artist.set_inner_text(&track.artist);
            self.dom.track_album.set_inner_text(&track.album);
            let cover_src = track
                .cover_art_id
                .as_deref()
                .map(|id| format!("/api/cover/{id}?size={COVER_SIZE}"))
                .unwrap_or_default();
            self.dom.cover.set_src(&cover_src);
        } else {
            self.dom.track_title.set_inner_text("");
            self.dom.track_artist.set_inner_text("");
            self.dom.track_album.set_inner_text("");
            self.dom.cover.set_src("");
        }

        let playing = self.state.playing && (!self.plays_audio || self.play_initiated);
        self.dom
            .play_btn
            .set_class_name(if playing { "active" } else { "" });
        self.dom
            .play_btn
            .set_text_content(if playing { Some("") } else { Some("") });

        self.render_progress();
        Ok(())
    }

    fn render_playlist_menu(&mut self) -> Result<(), JsValue> {
        self.show_menu(Menu::Playlist);
        self.dom.playlist_btn.set_inner_text("playlists");

        self.dom.playlist_menu_list.set_inner_html("");
        self.picker_listeners.clear();

        let tx = self
            .tx
            .as_ref()
            .ok_or_else(|| JsValue::from_str("missing tx"))?
            .clone();

        for p in self.state.get_playlists().iter() {
            let playlist_id = p.id.clone();
            let btn = self
                .dom
                .document
                .create_element("button")?
                .dyn_into::<web_sys::HtmlElement>()?;

            btn.set_text_content(Some(&p.name));
            btn.set_class_name(
                if p.id == self.state.get_selected_playlist().map(|pl| pl.id.as_str()).unwrap_or("") {
                    "playlist-item active"
                } else {
                    "playlist-item"
                },
            );

            let target: web_sys::EventTarget = btn.clone().into();
            let tx2 = tx.clone();
            let playlist_id2 = playlist_id.clone();
            let h = events::EventHandle::new(&target, "mousedown", move |_e| {
                let _ = tx2.unbounded_send(Msg::Ui(UiMsg::SelectPlaylist(playlist_id2.clone())));
            })?;
            self.picker_listeners.push(h);

            self.dom.playlist_menu_list.append_child(&btn)?;
        }

        Ok(())
    }

    fn render_settings_menu(&mut self) -> Result<(), JsValue> {
        self.show_menu(Menu::Settings);
        self.dom.playlist_btn.set_inner_text("settings");

        self.dom.shuffle_toggle.set_checked(self.state.shuffle);
        self.dom.repeat_select.set_value(self.state.repeat.as_value());
        self.dom.play_here_toggle.set_checked(self.plays_audio);
        self.dom
            .volume_slider
            .set_value(&self.state.volume.to_string());
        Ok(())
    }

    fn render_config_menu(&mut self) -> Result<(), JsValue> {
        self.show_menu(Menu::Config);
        self.dom.playlist_btn.set_inner_text("setup");
        Ok(())
    }

    /// Best-known playback position: the local audio clock when this device is a
    /// player with media loaded, otherwise the shared position interpolated with
    /// wall-clock time while playing (controllers have no local audio element).
    fn current_position(&self) -> f64 {
        if self.plays_audio && self.dom.player.ready_state() >= HtmlMediaElement::HAVE_METADATA {
            self.dom.player.current_time().max(0.0)
        } else if self.state.playing {
            self.state.position_secs
                + self
                    .last_state_update
                    .map(|t| t.elapsed().as_secs_f64())
                    .unwrap_or(0.0)
        } else {
            self.state.position_secs
        }
    }

    /// Enable/disable local audio on this device ("play here"). Runs in the
    /// toggle's user gesture, so starting playback satisfies autoplay policy.
    fn set_plays_audio(&mut self, enable: bool) -> Result<(), JsValue> {
        self.plays_audio = enable;
        if enable {
            self.play_initiated = true;
            self.player.set_volume(self.state.volume);
            let src = self
                .state
                .get_selected_track()
                .map(|t| format!("/api/stream/{}", t.track_id));
            if let Some(src) = src {
                let target_time = self.current_position();
                let should_play = self.state.playing;
                self.file_loaded = Some(src.clone());
                self.player.set_src_deferred(src, target_time, should_play)?;
            }
        } else {
            self.player.pause();
            self.file_loaded = None;
        }
        self.render()
    }

    fn render_progress(&self) {
        let current = self.current_position();
        let duration = self
            .state
            .get_selected_track()
            .map(|t| t.duration_secs)
            .unwrap_or(0.0);

        if self.can_update_progress_ui() {
            self.dom.progress.set_value(&current.to_string());
        }
        self.dom.progress.set_max(&duration.to_string());
        self.dom
            .time_elapsed
            .set_text_content(Some(&format_mm_ss(current)));
        self.dom
            .time_total
            .set_text_content(Some(&format_mm_ss(duration)));
    }

    fn can_update_progress_ui(&self) -> bool {
        if self.seeking {
            return false;
        }
        if let Some(t) = self.last_seek {
            t.elapsed() >= SEEKING_GRACE
        } else {
            true
        }
    }

    fn can_adjust_player_position(&self) -> bool {
        self.can_update_progress_ui()
    }
}
