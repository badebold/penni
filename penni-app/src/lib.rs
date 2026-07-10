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
use tauri::{Emitter, Manager};

const SERVER_BIND_ADDR: &str = "127.0.0.1:3000";
const SERVER_URL: &str = "http://127.0.0.1:3000/index.html";
const REMOTE_HEALTHZ: &str = "http://penni.local:3000/healthz";
const REMOTE_URL: &str = "http://penni.local:3000/index.html";

const PROBE_INTERVAL: Duration = Duration::from_secs(3);
const PROBE_TIMEOUT: Duration = Duration::from_millis(800);
const FLIP_STREAK: u32 = 2;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_penni_media::init())
        .invoke_handler(tauri::generate_handler![
            get_switch_back_mode,
            set_switch_back_mode,
            switch_to_pi,
        ])
        .setup(|app| {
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
        .build(tauri::generate_context!());

    match app {
        Ok(app) => app.run(|app_handle, event| match event {
            tauri::RunEvent::ExitRequested { .. } | tauri::RunEvent::Exit => {
                stop_embedded_server(app_handle)
            }
            _ => {}
        }),
        Err(e) => eprintln!("[penni] failed to build tauri application: {e:?}"),
    }
}

fn setup_app(app: &mut tauri::App) -> Result<()> {
    let window = app
        .get_webview_window("main")
        .ok_or_else(|| eyre::eyre!("main window \"main\" not found in tauri.conf.json"))?;

    #[cfg(all(debug_assertions, desktop))]
    window.open_devtools();

    #[cfg(mobile)]
    if std::env::var_os("CONFIG_TOML").is_none()
        && let Ok(dir) = app.path().app_config_dir()
    {
        unsafe { std::env::set_var("CONFIG_TOML", dir.join("config.toml")) };
    }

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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Startup,
    Remote,
    Local,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
enum SwitchBackMode {
    #[default]
    Auto,
    StayLocal,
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

fn probe(client: &reqwest::blocking::Client, healthz_url: &str) -> bool {
    matches!(client.get(healthz_url).send(), Ok(resp) if resp.status().is_success())
}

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

fn navigate(window: &tauri::WebviewWindow, url: &str) {
    let parsed: tauri::Url = match url.parse() {
        Ok(u) => u,
        Err(e) => {
            eprintln!("[penni] failed to parse navigation url {url}: {e}");
            return;
        }
    };
    if let Err(e) = window.navigate(parsed) {
        eprintln!("[penni] failed to switch to {url}: {e}");
    }
}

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
