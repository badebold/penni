use std::net::SocketAddr;

use eyre::{Result, WrapErr};
use mdns_sd::{ServiceDaemon, ServiceInfo};
use penni_shared_state::msg::ServerEvent;
use tracing::{info, warn};

pub const SESSION_SERVICE_TYPE: &str = "_penni._tcp.local.";
pub const SESSION_PROTOCOL_VERSION: &str = "1";

pub mod config;
mod dns;
pub mod proxy;
pub mod routes;
pub mod state;
pub mod subsonic;
pub mod ws;

fn tls_config() -> rustls::ClientConfig {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .expect("rustls default protocol versions")
    .with_root_certificates(roots)
    .with_no_client_auth()
}

pub fn http_client() -> reqwest::Client {
    let builder = reqwest::Client::builder().use_preconfigured_tls(tls_config());
    #[cfg(target_os = "android")]
    let builder = builder.dns_resolver(dns::HickoryResolver::new());
    builder.build().unwrap_or_else(|_| reqwest::Client::new())
}

#[derive(Clone, Debug)]
pub struct ServerOptions {
    pub bind_addr: SocketAddr,
    pub dev_mode: routes::DevMode,
    pub broadcast_capacity: usize,
    pub command_capacity: usize,
    pub advertisement: Option<AdvertisementOptions>,
}

#[derive(Clone, Debug)]
pub struct AdvertisementOptions {
    pub session_name: String,
    pub hostname: String,
}

impl Default for ServerOptions {
    fn default() -> Self {
        Self {
            bind_addr: "127.0.0.1:3000"
                .parse()
                .expect("default bind addr must parse"),
            dev_mode: routes::DevMode::Off,
            broadcast_capacity: 32,
            command_capacity: 64,
            advertisement: None,
        }
    }
}

/// Handle returned when you start the server in-process.
pub struct ServerHandle {
    pub addr: SocketAddr,
    shutdown: Option<tokio::sync::oneshot::Sender<()>>,
    join: tokio::task::JoinHandle<Result<()>>,
    advertisement: Option<(ServiceDaemon, String)>,
}

impl ServerHandle {
    pub async fn wait(self) -> Result<()> {
        self.join.await.wrap_err("server task panicked")?
    }

    pub fn shutdown(&mut self) {
        if let Some((daemon, fullname)) = self.advertisement.take() {
            let _ = daemon.unregister(&fullname);
            let _ = daemon.shutdown();
        }
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
    }
}

pub async fn start_server(options: ServerOptions) -> Result<ServerHandle> {
    let (tx, _rx) = tokio::sync::broadcast::channel::<ServerEvent>(options.broadcast_capacity);

    let (cmd_tx, cmd_rx) = tokio::sync::mpsc::channel::<state::Command>(options.command_capacity);
    state::spawn_state_actor(cmd_rx, tx.clone());

    let app_state = state::AppState {
        cmd_tx,
        tx,
        http: http_client(),
    };

    state::spawn_position_ticker(app_state.clone());
    state::spawn_playlist_refresher(app_state.clone());

    let app = routes::build_router(app_state, options.dev_mode);

    let listener = tokio::net::TcpListener::bind(options.bind_addr)
        .await
        .wrap_err_with(|| format!("failed to bind {}", options.bind_addr))?;

    let addr = listener.local_addr().unwrap_or(options.bind_addr);

    info!(%addr, "listening");

    let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();

    let advertisement = options.advertisement.and_then(|settings| {
        advertise_session(&settings, addr.port())
            .map_err(|error| warn!(%error, "failed to advertise shared session"))
            .ok()
    });

    let join = tokio::spawn(async move {
        // with_connect_info so the ws handler can see each client's peer address
        // and classify local (loopback = player) vs remote (LAN = controller).
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .with_graceful_shutdown(async move {
            let _ = shutdown_rx.await;
        })
        .await
        .wrap_err("axum serve error")
    });

    Ok(ServerHandle {
        addr,
        shutdown: Some(shutdown_tx),
        join,
        advertisement,
    })
}

fn advertise_session(
    settings: &AdvertisementOptions,
    port: u16,
) -> mdns_sd::Result<(ServiceDaemon, String)> {
    let hostname = format!("{}.local.", settings.hostname.trim_end_matches(".local"));
    let properties = [
        ("id", settings.hostname.as_str()),
        ("name", settings.session_name.as_str()),
        ("hostname", settings.hostname.as_str()),
        ("protocol", SESSION_PROTOCOL_VERSION),
        ("ws", "/ws"),
        ("stream", "/api/stream"),
        ("cover", "/api/cover"),
    ];
    let service = ServiceInfo::new(
        SESSION_SERVICE_TYPE,
        &settings.session_name,
        &hostname,
        (),
        port,
        &properties[..],
    )?
    .enable_addr_auto();
    let fullname = service.get_fullname().to_string();
    let daemon = ServiceDaemon::new()?;
    daemon.register(service)?;
    info!(session = %settings.session_name, %hostname, %port, "advertising shared session");
    Ok((daemon, fullname))
}
