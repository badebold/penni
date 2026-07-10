use std::path::PathBuf;

use axum::{
    Router,
    body::Body,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, Uri, header},
    response::{IntoResponse, Response},
    routing::get,
};
use serde::Deserialize;
use tower_http::services::{ServeDir, ServeFile};
use tracing::error;

use crate::state::AppState;
use crate::subsonic;
use crate::{proxy, ws};

#[derive(Clone, Debug)]
pub enum DevMode {
    On,
    Off,
}

pub fn build_router(app_state: AppState, dev_mode: DevMode) -> Router {
    let router = Router::new()
        .route("/ws", get(ws::ws_handler))
        .route("/healthz", get(healthz))
        .route("/api/stream/{track_id}", get(api_stream))
        .route("/api/cover/{cover_art_id}", get(api_cover));

    match dev_mode {
        DevMode::On => {
            let server_dir = PathBuf::from(
                std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR not set"),
            );
            let dist_dir = server_dir.join("../penni-client/dist");
            let serve_dir = ServeDir::new(dist_dir.clone())
                .not_found_service(ServeFile::new(dist_dir.join("index.html")));

            tracing::info!(
                "running in development mode, serving static files from {:?}",
                dist_dir
            );

            router
                .fallback_service(serve_dir)
                .layer(tower_http::trace::TraceLayer::new_for_http())
                .with_state(app_state)
        }
        DevMode::Off => router
            .fallback(get(client_fallback))
            .layer(tower_http::trace::TraceLayer::new_for_http())
            .with_state(app_state),
    }
}

async fn healthz() -> impl IntoResponse {
    (StatusCode::OK, "ok\n")
}

async fn client_fallback(uri: Uri) -> Response {
    let client_dist = include_dir::include_dir!("$CARGO_MANIFEST_DIR/../penni-client/dist");
    // Strip the leading '/' and map empty path to index.
    let raw_path = uri.path().trim_start_matches('/');
    let file_path = if raw_path.is_empty() {
        "index.html"
    } else {
        raw_path
    };

    // For SPA routing, fall back to index.html if the path doesn't match a file.
    let file = client_dist
        .get_file(file_path)
        .or_else(|| client_dist.get_file("index.html"));

    let Some(file) = file else {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    };

    let mime = mime_guess::from_path(file.path())
        .first_or_octet_stream()
        .to_string();

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime)
        .body(Body::from(file.contents()))
        .unwrap_or_else(|_| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "failed to build response",
            )
                .into_response()
        })
}

#[derive(Debug, Deserialize)]
struct StreamQuery {
    #[serde(default)]
    start: Option<f64>,
}

async fn api_stream(
    State(app): State<AppState>,
    Path(track_id): Path<String>,
    Query(q): Query<StreamQuery>,
    headers: HeaderMap,
) -> Response {
    let url = match subsonic::stream_url(&track_id) {
        Ok(u) => u,
        Err(e) => {
            error!(track_id = %track_id, error = %e, "failed to build upstream stream URL");
            return (StatusCode::BAD_GATEWAY, "failed to build upstream url").into_response();
        }
    };

    let mut out_range: Option<String> = headers
        .get(axum::http::header::RANGE)
        .and_then(|v| v.to_str().ok())
        .map(ToOwned::to_owned);

    if out_range.is_none()
        && let Some(start_secs) = q.start
    {
        let start_secs = start_secs.max(0.0);
        let approx_bytes_per_sec: f64 = 24_000.0;
        let start_byte = (start_secs * approx_bytes_per_sec).floor() as u64;
        out_range = Some(format!("bytes={start_byte}-"));
    }

    let mut req = app.http.get(url.clone());
    if let Some(range) = out_range {
        req = req.header(reqwest::header::RANGE, range);
    }

    proxy::proxy_stream(
        req,
        &url,
        &[
            reqwest::header::CONTENT_TYPE,
            reqwest::header::CONTENT_LENGTH,
            reqwest::header::ACCEPT_RANGES,
            reqwest::header::CONTENT_RANGE,
            reqwest::header::ETAG,
            reqwest::header::LAST_MODIFIED,
        ],
    )
    .await
}

#[derive(Debug, Deserialize)]
struct CoverQuery {
    #[serde(default)]
    size: Option<u32>,
}

async fn api_cover(
    State(app): State<AppState>,
    Path(cover_art_id): Path<String>,
    Query(q): Query<CoverQuery>,
) -> Response {
    let size = q.size.unwrap_or(2048);
    let url = match subsonic::cover_art_url(&cover_art_id, size) {
        Ok(u) => u,
        Err(e) => {
            error!(cover_art_id = %cover_art_id, error = %e, "failed to build upstream cover URL");
            return (StatusCode::BAD_GATEWAY, "failed to build upstream url").into_response();
        }
    };

    let req = app.http.get(url.clone());
    proxy::proxy_stream(
        req,
        &url,
        &[
            reqwest::header::CONTENT_TYPE,
            reqwest::header::CONTENT_LENGTH,
            reqwest::header::CACHE_CONTROL,
            reqwest::header::ETAG,
            reqwest::header::LAST_MODIFIED,
        ],
    )
    .await
}
