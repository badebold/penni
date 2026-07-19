mod sessions;

use std::{
    net::SocketAddr,
    path::PathBuf,
    sync::{Arc, Mutex},
};

use eyre::{Result, WrapErr};
use sessions::{ReturnMode, SessionSnapshot, SessionState, SessionTarget};
use tauri::Manager;
use tauri_plugin_penni_session::PenniSessionExt;

const SERVER_BIND_ADDR: &str = "127.0.0.1:3000";

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_penni_media::init())
        .plugin(tauri_plugin_penni_session::init())
        .invoke_handler(tauri::generate_handler![
            list_sessions,
            select_session,
            leave_shared_session,
            fallback_to_local_session,
            reconnect_selected_session,
            confirm_session,
            cancel_session_switch,
            get_session_return_mode,
            set_session_return_mode,
        ])
        .setup(|app| {
            if let Err(error) = setup_app(app) {
                eprintln!("[penni] setup failed: {error:?}");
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
        Err(error) => eprintln!("[penni] failed to build tauri application: {error:?}"),
    }
}

fn setup_app(app: &mut tauri::App) -> Result<()> {
    #[cfg(all(debug_assertions, desktop))]
    app.get_webview_window("main")
        .ok_or_else(|| eyre::eyre!("main window \"main\" not found in tauri.conf.json"))?
        .open_devtools();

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

    let server_handle: Arc<Mutex<Option<penni_server::ServerHandle>>> = Arc::new(Mutex::new(None));
    app.manage(ServerHandleState(server_handle.clone()));

    let prefs_path = app
        .path()
        .app_config_dir()
        .map(|dir| dir.join("prefs.json"))
        .unwrap_or_else(|_| PathBuf::from("penni-prefs.json"));
    app.manage(SessionState::load(prefs_path));

    start_local_server(&runtime, &server_handle)?;

    Ok(())
}

#[tauri::command]
fn list_sessions(app: tauri::AppHandle, sessions: tauri::State<SessionState>) -> SessionSnapshot {
    sessions.refresh(app.penni_session().list());
    sessions.snapshot()
}

#[tauri::command]
fn select_session(
    service_id: String,
    app: tauri::AppHandle,
    sessions: tauri::State<SessionState>,
) -> Result<Option<SessionTarget>, String> {
    sessions.refresh(app.penni_session().list());
    sessions.select(&service_id)
}

#[tauri::command]
fn leave_shared_session(
    sessions: tauri::State<SessionState>,
) -> Result<Option<SessionTarget>, String> {
    sessions.select(sessions::THIS_DEVICE_ID)
}

#[tauri::command]
fn fallback_to_local_session(sessions: tauri::State<SessionState>) -> Option<SessionTarget> {
    sessions.fallback()
}

#[tauri::command]
fn reconnect_selected_session(
    app: tauri::AppHandle,
    sessions: tauri::State<SessionState>,
) -> Option<SessionTarget> {
    sessions.refresh(app.penni_session().list());
    sessions.reconnect_selected()
}

#[tauri::command]
fn confirm_session(service_id: String, endpoint: String, sessions: tauri::State<SessionState>) {
    sessions.confirm(&service_id, &endpoint);
}

#[tauri::command]
fn cancel_session_switch(service_id: String, sessions: tauri::State<SessionState>) {
    sessions.cancel(&service_id);
}

#[tauri::command]
fn get_session_return_mode(sessions: tauri::State<SessionState>) -> String {
    sessions.return_mode().as_str().to_string()
}

#[tauri::command]
fn set_session_return_mode(mode: String, sessions: tauri::State<SessionState>) {
    if let Some(mode) = ReturnMode::parse(&mode) {
        sessions.set_return_mode(mode);
    }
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
        advertisement: None,
        ..Default::default()
    };
    let handle = runtime
        .block_on(penni_server::start_server(options))
        .wrap_err("failed to start embedded server")?;
    if let Ok(mut current) = server_handle.lock() {
        *current = Some(handle);
    }
    Ok(())
}
