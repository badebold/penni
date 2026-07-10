#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::{
    net::SocketAddr,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use eyre::{Result, WrapErr};
use serde::{Deserialize, Serialize};
use tauri::{Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

const SERVER_BIND_ADDR: &str = "127.0.0.1:3000";
const SERVER_URL: &str = "http://127.0.0.1:3000/index.html";

// When a penni player is already running on the LAN (typically the Raspberry Pi
// kiosk), prefer joining its shared session over starting our own embedded
// server: the Pi stays the audio player and this app becomes a remote controller
// (the server assigns roles by peer IP). `penni.local` is published via mDNS/Avahi.
const REMOTE_HEALTHZ: &str = "http://penni.local:3000/healthz";
const REMOTE_URL: &str = "http://penni.local:3000/index.html";

// Supervisor tuning. We re-probe the Pi on this cadence and require a few
// consecutive contrary readings before flipping, so a briefly-flaky Pi doesn't
// thrash the webview between remote and local (each switch is a full reload).
const PROBE_INTERVAL: Duration = Duration::from_secs(3);
const PROBE_TIMEOUT: Duration = Duration::from_millis(800);
const FLIP_STREAK: u32 = 2;

fn main() -> Result<()> {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            get_switch_back_mode,
            set_switch_back_mode,
            switch_to_pi,
        ])
        .setup(|app| {
            // A failure here shouldn't abort the whole app — log it (with the
            // full error chain) and leave the startup page showing.
            if let Err(e) = setup_app(app) {
                eprintln!("[penni] setup failed: {e:?}");
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { .. } = event {
                stop_embedded_server(window.app_handle());
            }
        })
        .build(tauri::generate_context!())
        .wrap_err("failed to build tauri application")?
        .run(|app_handle, event| match event {
            tauri::RunEvent::ExitRequested { .. } => stop_embedded_server(app_handle),
            tauri::RunEvent::Exit => stop_embedded_server(app_handle),
            _ => {}
        });
    Ok(())
}

/// Build the window, spin up the tokio runtime, and launch the background
/// supervisor that keeps the webview pointed at the best available server.
/// Returns an error if any of the one-time setup steps fail.
fn setup_app(app: &mut tauri::App) -> Result<()> {
    let fallback_url = tauri::Url::parse(&format!(
        "data:text/html;charset=utf-8,{}",
        urlencoding::encode(include_str!("../../penni-client/dist/index.html"))
    ))
    .wrap_err("failed to construct fallback data: URL")?;

    let window = WebviewWindowBuilder::new(app, "main", WebviewUrl::External(fallback_url))
        .title("penni")
        .inner_size(800.0, 550.0)
        .resizable(true)
        .build()
        .wrap_err("failed to create window")?;

    #[cfg(debug_assertions)]
    window.open_devtools();

    let runtime = Arc::new(
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .wrap_err("failed to create tokio runtime")?,
    );
    app.manage(RuntimeState(runtime.clone()));

    let server_handle: Arc<Mutex<Option<penni_server::ServerHandle>>> =
        Arc::new(Mutex::new(None));
    app.manage(ServerHandleState(server_handle.clone()));

    // Persisted user setting (default auto-switch back to the Pi) shared with
    // the Tauri commands and the supervisor.
    let prefs_path = app
        .path()
        .app_config_dir()
        .map(|dir| dir.join("prefs.json"))
        .unwrap_or_else(|_| PathBuf::from("penni-prefs.json"));
    let prefs = Prefs::load(prefs_path);
    let mode = prefs.mode.clone();
    let switch_flag = prefs.switch_flag.clone();
    app.manage(prefs);

    let window_for_nav = window.clone();
    std::thread::spawn(move || {
        run_supervisor(window_for_nav, runtime, server_handle, mode, switch_flag);
    });

    Ok(())
}

/// Which server the webview is currently showing.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Startup,
    Remote,
    Local,
}

/// What to do when the Pi reappears after we've fallen back to the local server.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
enum SwitchBackMode {
    /// Navigate back to the Pi automatically (default).
    #[default]
    Auto,
    /// Stay on the local server until the user acts / restarts.
    StayLocal,
    /// Announce the Pi via a `pi-available` event; switch only when asked.
    Prompt,
}

impl SwitchBackMode {
    fn as_str(self) -> &'static str {
        match self {
            SwitchBackMode::Auto => "auto",
            SwitchBackMode::StayLocal => "stay_local",
            SwitchBackMode::Prompt => "prompt",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        match s {
            "auto" => Some(SwitchBackMode::Auto),
            "stay_local" => Some(SwitchBackMode::StayLocal),
            "prompt" => Some(SwitchBackMode::Prompt),
            _ => None,
        }
    }
}

/// Managed state backing the switch-back Tauri commands. `switch_flag` is a
/// one-shot request from the client's "reconnect" action, consumed by the
/// supervisor on its next tick.
struct Prefs {
    mode: Arc<Mutex<SwitchBackMode>>,
    switch_flag: Arc<AtomicBool>,
    path: PathBuf,
}

#[derive(Serialize, Deserialize)]
struct PrefsFile {
    switch_back_mode: SwitchBackMode,
}

impl Prefs {
    fn load(path: PathBuf) -> Self {
        let mode = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str::<PrefsFile>(&s).ok())
            .map(|f| f.switch_back_mode)
            .unwrap_or_default();
        Self {
            mode: Arc::new(Mutex::new(mode)),
            switch_flag: Arc::new(AtomicBool::new(false)),
            path,
        }
    }

    fn save(&self) {
        let mode = self.mode.lock().map(|m| *m).unwrap_or_default();
        let file = PrefsFile {
            switch_back_mode: mode,
        };
        if let Some(parent) = self.path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        match serde_json::to_string(&file) {
            Ok(json) => {
                if let Err(e) = std::fs::write(&self.path, json) {
                    eprintln!("[penni] failed to persist prefs: {e}");
                }
            }
            Err(e) => eprintln!("[penni] failed to serialize prefs: {e}"),
        }
    }
}

#[tauri::command]
fn get_switch_back_mode(prefs: tauri::State<Prefs>) -> String {
    prefs
        .mode
        .lock()
        .map(|m| m.as_str().to_string())
        .unwrap_or_else(|_| SwitchBackMode::default().as_str().to_string())
}

#[tauri::command]
fn set_switch_back_mode(mode: String, prefs: tauri::State<Prefs>) {
    if let Some(parsed) = SwitchBackMode::parse(&mode) {
        if let Ok(mut g) = prefs.mode.lock() {
            *g = parsed;
        }
        prefs.save();
    } else {
        eprintln!("[penni] ignoring unknown switch-back mode {mode:?}");
    }
}

#[tauri::command]
fn switch_to_pi(prefs: tauri::State<Prefs>) {
    prefs.switch_flag.store(true, Ordering::SeqCst);
}

struct ServerHandleState(Arc<Mutex<Option<penni_server::ServerHandle>>>);

#[allow(dead_code)]
struct RuntimeState(Arc<tokio::runtime::Runtime>);

fn stop_embedded_server(app: &tauri::AppHandle) {
    if let Some(state) = app.try_state::<ServerHandleState>()
        && let Ok(mut guard) = state.0.lock()
        && let Some(mut handle) = guard.take()
    {
        handle.shutdown();
    }
}

/// Long-lived loop that keeps the webview pointed at the best server: prefer the
/// Pi when reachable, otherwise fall back to a (lazily started, then kept
/// running) local embedded server. Re-evaluates continuously so a Pi that comes
/// and goes is handled per the user's switch-back setting.
fn run_supervisor(
    window: tauri::WebviewWindow,
    runtime: Arc<tokio::runtime::Runtime>,
    server_handle: Arc<Mutex<Option<penni_server::ServerHandle>>>,
    mode: Arc<Mutex<SwitchBackMode>>,
    switch_flag: Arc<AtomicBool>,
) {
    let client = match reqwest::blocking::Client::builder()
        .connect_timeout(PROBE_TIMEOUT)
        .timeout(PROBE_TIMEOUT)
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            eprintln!("[penni] supervisor: failed to build http client: {e}");
            return;
        }
    };

    let mut current = Mode::Startup;
    // The embedded server is started at most once and then left running — its
    // graceful shutdown doesn't stop the state-actor/ticker/refresher tasks, so
    // repeated start/stop would leak tasks and risk a rebind race.
    let mut local_started = false;
    let mut up_streak = 0u32;
    let mut down_streak = 0u32;
    let mut prompt_pending = false;

    loop {
        let reachable = probe(&client, REMOTE_HEALTHZ);
        if reachable {
            up_streak = up_streak.saturating_add(1);
            down_streak = 0;
        } else {
            down_streak = down_streak.saturating_add(1);
            up_streak = 0;
        }

        // Decide fast on the very first reading (preserve startup latency);
        // apply hysteresis to every subsequent flip.
        let threshold = if current == Mode::Startup { 1 } else { FLIP_STREAK };
        let stable_up = up_streak >= threshold;
        let stable_down = down_streak >= threshold;

        let want_switch = switch_flag.swap(false, Ordering::SeqCst);
        let switch_back = mode.lock().map(|m| *m).unwrap_or_default();

        if stable_up {
            match current {
                Mode::Remote => {}
                Mode::Startup => {
                    navigate(&window, REMOTE_URL);
                    current = Mode::Remote;
                }
                Mode::Local => match switch_back {
                    SwitchBackMode::Auto => {
                        navigate(&window, REMOTE_URL);
                        current = Mode::Remote;
                        prompt_pending = false;
                    }
                    SwitchBackMode::StayLocal => {}
                    SwitchBackMode::Prompt => {
                        if !prompt_pending {
                            let _ = window.emit("pi-available", ());
                            prompt_pending = true;
                        }
                        if want_switch {
                            navigate(&window, REMOTE_URL);
                            current = Mode::Remote;
                            prompt_pending = false;
                        }
                    }
                },
            }
        } else if stable_down {
            if prompt_pending {
                let _ = window.emit("pi-unavailable", ());
                prompt_pending = false;
            }
            if current != Mode::Local
                && ensure_local_started(&runtime, &server_handle, &mut local_started)
            {
                navigate(&window, SERVER_URL);
                current = Mode::Local;
            }
        }

        std::thread::sleep(PROBE_INTERVAL);
    }
}

/// Single short health probe. Returns true only on a 2xx response.
fn probe(client: &reqwest::blocking::Client, healthz_url: &str) -> bool {
    matches!(client.get(healthz_url).send(), Ok(resp) if resp.status().is_success())
}

/// Start the embedded server the first time it's needed and wait until it
/// answers; subsequent calls are cheap no-ops (it stays running).
fn ensure_local_started(
    runtime: &tokio::runtime::Runtime,
    server_handle: &Arc<Mutex<Option<penni_server::ServerHandle>>>,
    local_started: &mut bool,
) -> bool {
    if *local_started {
        return true;
    }
    match start_local_server(runtime, server_handle) {
        Ok(()) if wait_for_server_ready(SERVER_URL, Duration::from_secs(30)) => {
            *local_started = true;
            true
        }
        Ok(()) => {
            eprintln!("[penni] server not reachable within timeout; staying on startup page");
            false
        }
        Err(e) => {
            eprintln!("[penni] failed to start embedded server: {e:?}");
            false
        }
    }
}

/// Redirect the webview to `url`.
fn navigate(window: &tauri::WebviewWindow, url: &str) {
    let js = format!(
        "window.location.replace({});",
        serde_json::to_string(url).unwrap_or_else(|_| format!("{url:?}"))
    );
    if let Err(e) = window.eval(&js) {
        eprintln!("[penni] failed to switch to {url} via eval: {e}");
    }
}

/// Start the in-process server bound to loopback, storing its handle for
/// shutdown.
fn start_local_server(
    runtime: &tokio::runtime::Runtime,
    server_handle: &Arc<Mutex<Option<penni_server::ServerHandle>>>,
) -> Result<()> {
    let bind_addr: SocketAddr = SERVER_BIND_ADDR
        .parse()
        .wrap_err_with(|| format!("invalid SERVER_BIND_ADDR ({SERVER_BIND_ADDR})"))?;

    let options = penni_server::ServerOptions {
        bind_addr,
        dev_mode: penni_server::routes::DevMode::Off,
        ..Default::default()
    };

    let handle = runtime
        .block_on(penni_server::start_server(options))
        .wrap_err("failed to start embedded server")?;

    if let Ok(mut g) = server_handle.lock() {
        *g = Some(handle);
    }
    Ok(())
}

fn wait_for_server_ready(url: &str, timeout: Duration) -> bool {
    let start = Instant::now();
    while start.elapsed() < timeout {
        if let Ok(resp) = reqwest::blocking::get(url)
            && (resp.status().is_success() || resp.status().is_redirection())
        {
            return true;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    false
}
