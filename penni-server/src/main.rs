use std::net::SocketAddr;

use eyre::{Result, WrapErr};
use penni_server::{AdvertisementOptions, ServerOptions, routes::DevMode};
use tracing::info;

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
                "penni_server=info,tower_http=info,axum::rejection=trace".into()
            }),
        )
        .init();

    let dev_mode = match std::env::var("DEV_MODE").as_deref() {
        Ok("on") => DevMode::On,
        _ => DevMode::Off,
    };

    let bind_addr: SocketAddr = std::env::var("BIND_ADDR")
        .unwrap_or_else(|_| "127.0.0.1:3000".to_string())
        .parse()
        .wrap_err("BIND_ADDR must be a valid SocketAddr, e.g. 0.0.0.0:3000")?;

    let options = ServerOptions {
        bind_addr,
        dev_mode,
        advertisement: (!bind_addr.ip().is_loopback()).then(|| {
            let hostname = hostname::get()
                .ok()
                .and_then(|value| value.into_string().ok())
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| "penni".to_string());
            let session_name = std::env::var("PENNI_SESSION_NAME")
                .ok()
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| hostname.clone());
            AdvertisementOptions {
                session_name,
                hostname,
            }
        }),
        ..Default::default()
    };

    info!(%options.bind_addr, "starting");

    let mut handle = penni_server::start_server(options)
        .await
        .wrap_err("failed to start server")?;

    let _ = tokio::signal::ctrl_c().await;
    handle.shutdown();

    handle.wait().await.wrap_err("server error")?;
    Ok(())
}
