//! HTTP security guards (anti-CSRF Origin check, LAN write gating, security headers, input validation).

use std::net::SocketAddr;

use axum::extract::Request;
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

pub const MAX_JSON_BODY_BYTES: usize = 1_048_576; // 1 MiB
pub const MAX_MARKERS: usize = 5_000;

/// Middleware setting baseline security headers and rejecting cross-site mutating requests.
pub async fn security_middleware(req: Request, next: Next) -> Response {
    if matches!(
        *req.method(),
        Method::POST | Method::PUT | Method::DELETE | Method::PATCH
    ) && !is_same_origin_request(&req)
    {
        return (
            StatusCode::FORBIDDEN,
            axum::Json(json!({"error": "Cross-origin request rejected"})),
        )
            .into_response();
    }

    let mut resp = next.run(req).await;
    resp.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    resp
}

fn is_same_origin_request(req: &Request) -> bool {
    let headers = req.headers();
    if let Some(sfs) = headers.get("sec-fetch-site").and_then(|v| v.to_str().ok())
        && sfs.eq_ignore_ascii_case("cross-site")
    {
        return false;
    }
    if let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
        // Non-browser tools omit Origin; browsers send Origin on cross-origin/POST requests.
        let origin_host = extract_origin_host(origin);
        let req_host = headers
            .get(header::HOST)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if origin_host.is_empty() || !origin_host.eq_ignore_ascii_case(req_host) {
            return false;
        }
    }
    true
}

fn extract_origin_host(origin: &str) -> &str {
    let rest = origin
        .strip_prefix("http://")
        .or_else(|| origin.strip_prefix("https://"))
        .unwrap_or("");
    rest.split('/').next().unwrap_or("")
}

/// Check whether a client IP is allowed to perform memory write endpoints (`/api/game/*`).
pub fn is_write_allowed(peer: Option<SocketAddr>, lan_allow_writes: bool) -> bool {
    if lan_allow_writes {
        return true;
    }
    match peer {
        Some(addr) => addr.ip().is_loopback(),
        // Direct in-process tests without ConnectInfo are treated as local.
        None => true,
    }
}

pub fn json_error(status: StatusCode, msg: &str) -> Response {
    (status, axum::Json(json!({"error": msg}))).into_response()
}

pub fn parse_finite_coord(val: Option<&Value>, default: Option<f64>) -> Result<f64, &'static str> {
    match val {
        None => default.ok_or("Missing coordinate"),
        Some(v) => {
            if v.is_boolean() {
                return Err("Coordinate must be a number");
            }
            let f = v.as_f64().ok_or("Coordinate must be a number")?;
            if !f.is_finite() {
                return Err("Coordinate must be finite");
            }
            Ok(f)
        }
    }
}
