use axum::{
    body::Body,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use futures_util::TryStreamExt;
use reqwest::header::HeaderName;
use tracing::{debug, error};

pub async fn proxy_stream(
    req: reqwest::RequestBuilder,
    upstream_url: &str,
    forwarded_headers: &[HeaderName],
) -> Response {
    let upstream = match req.send().await {
        Ok(r) => r,
        Err(e) => {
            error!(upstream = %upstream_url, error = %e, "upstream request failed");
            return (StatusCode::BAD_GATEWAY, "upstream request failed").into_response();
        }
    };

    debug!(
        upstream = %upstream_url,
        status = %upstream.status(),
        content_type = ?upstream.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()),
        content_length = ?upstream.headers().get(reqwest::header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()),
        "upstream response"
    );

    let status = upstream.status();
    let mut resp_headers = HeaderMap::new();

    for h in forwarded_headers {
        if let Some(val) = upstream.headers().get(h.as_str())
            && let Ok(name) = axum::http::HeaderName::from_bytes(h.as_str().as_bytes())
        {
            resp_headers.insert(name, val.clone());
        }
    }

    let stream = upstream.bytes_stream().map_err(std::io::Error::other);

    (status, resp_headers, Body::from_stream(stream)).into_response()
}
