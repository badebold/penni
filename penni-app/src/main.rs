#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::{
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use eyre::{Result, WrapErr};
use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};

const SERVER_BIND_ADDR: &str = "127.0.0.1:3000";
const SERVER_URL: &str = "http://127.0.0.1:3000/index.html";

// When a penni player is already running on the LAN (typically the Raspberry Pi
// kiosk), prefer joining its shared session over starting our own embedded
// server: the Pi stays the audio player and this app becomes a remote controller
// (the server assigns roles by peer IP). `penni.local` is published via mDNS/Avahi.
const REMOTE_HEALTHZ: &str = "http://penni.local:3000/healthz";
const REMOTE_URL: &str = "http://penni.local:3000/index.html";

fn main() -> Result<()> {
    tauri::Builder::default()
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

/// Build the window, spin up the tokio runtime, and kick off the background
/// thread that decides between joining a LAN player and starting the embedded
/// server. Returns an error if any of the one-time setup steps fail.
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

    let window_for_nav = window.clone();
    std::thread::spawn(move || {
        // Prefer an existing penni player on the LAN (the Pi). If it answers
        // quickly, join its session as a remote controller and skip our own
        // embedded server entirely.
        if remote_server_ready(REMOTE_HEALTHZ) {
            navigate(&window_for_nav, REMOTE_URL);
            return;
        }

        // Fall back to an in-process server bound to loopback.
        match start_local_server(&runtime, &server_handle) {
            Ok(()) if wait_for_server_ready(SERVER_URL, Duration::from_secs(30)) => {
                navigate(&window_for_nav, SERVER_URL);
            }
            Ok(()) => {
                eprintln!("[penni] server not reachable within timeout; staying on startup page");
            }
            Err(e) => eprintln!("[penni] failed to start embedded server: {e:?}"),
        }
    });

    Ok(())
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

/// Redirect the webview from the startup page to `url`.
fn navigate(window: &tauri::WebviewWindow, url: &str) {
    let js = format!(
        "window.location.replace({});",
        serde_json::to_string(url).unwrap_or_else(|_| format!("{url:?}"))
    );
    if let Err(e) = window.eval(&js) {
        eprintln!("[penni] setup: failed to switch to {url} via eval: {e}");
    }
}

/// Quickly probe for a penni player already running on the LAN. Kept short so a
/// missing Pi (or a `penni.local` that doesn't resolve) only briefly delays the
/// fallback to the embedded server.
fn remote_server_ready(healthz_url: &str) -> bool {
    let client = match reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_millis(800))
        .timeout(Duration::from_millis(800))
        .build()
    {
        Ok(c) => c,
        Err(_) => return false,
    };

    let deadline = Instant::now() + Duration::from_millis(1800);
    while Instant::now() < deadline {
        if let Ok(resp) = client.get(healthz_url).send()
            && resp.status().is_success()
        {
            return true;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    false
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
