//! HTTP route handlers matching all 19 endpoints consumed by `web/app.js` and `web/map.js`.

use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static MARKER_SEQ: AtomicU64 = AtomicU64::new(1);

use axum::body::Bytes;
use axum::extract::{ConnectInfo, Extension, Path as AxumPath, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use serde_json::{Value, json};

use super::security::{MAX_MARKERS, is_write_allowed, json_error, parse_finite_coord};
use super::{
    AppState, StaticJsonEntry, WebAssetEntry, compute_etag, gzip_bytes, save_markers_atomic,
};
use crate::assets::icons::{get_mask_path, get_or_decode_icon, is_safe_asset_name};
use crate::assets::tiles::{TileCoord, get_or_decode_tile};
use crate::memory::MemoryError;

pub fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/status", get(get_status))
        .route("/api/settings", get(get_settings).post(post_settings))
        .route("/api/live", get(get_live))
        .route("/api/snapshot", get(get_snapshot))
        .route("/api/stream", get(get_stream))
        .route("/api/footprint", get(get_footprint))
        .route("/api/markers", get(get_markers).post(post_marker))
        .route("/api/markers/{id}", put(put_marker).delete(delete_marker))
        .route("/api/game/pins", post(post_game_pin))
        .route("/api/game/pins/{slot}", delete(delete_game_pin))
        .route("/api/game/stamps", post(post_game_stamp))
        .route("/api/game/stamps/{slot}", delete(delete_game_stamp))
        .route("/api/rebuild", post(post_rebuild))
        .route("/api/host/action", post(post_host_action))
        .route("/api/static/{name}", get(get_static_json))
        .route("/api/mask/{file}", get(get_mask))
        .route("/api/tile/{layer}/{lod}/{col}/{row_file}", get(get_tile))
        .route("/api/icon/{kind}/{file}", get(get_icon))
        .route("/api/album/{file}", get(get_album_photo))
        .fallback(get(get_web_static))
}

fn no_store_json(status: StatusCode, val: Value) -> Response {
    (status, [(header::CACHE_CONTROL, "no-store")], Json(val)).into_response()
}

fn parse_json_object(body: &Bytes) -> Result<serde_json::Map<String, Value>, Response> {
    if body.is_empty() {
        return Err(json_error(StatusCode::BAD_REQUEST, "Invalid JSON"));
    }
    let val: Value = serde_json::from_slice(body)
        .map_err(|_| json_error(StatusCode::BAD_REQUEST, "Invalid JSON"))?;
    match val {
        Value::Object(m) => Ok(m),
        _ => Err(json_error(
            StatusCode::BAD_REQUEST,
            "JSON body must be an object",
        )),
    }
}

fn normalize_marker_layer(raw: Option<&str>) -> &'static str {
    match raw {
        Some("sky") => "sky",
        Some("depths") => "depths",
        _ => "surface",
    }
}

fn is_valid_marker_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

async fn get_status(State(state): State<Arc<AppState>>) -> Response {
    no_store_json(StatusCode::OK, state.get_status_json())
}

async fn get_settings(State(state): State<Arc<AppState>>) -> Response {
    no_store_json(StatusCode::OK, state.get_settings_json())
}

async fn post_settings(State(state): State<Arc<AppState>>, body: Bytes) -> Response {
    let map = match parse_json_object(&body) {
        Ok(m) => m,
        Err(r) => return r,
    };
    no_store_json(StatusCode::OK, state.update_settings(&map))
}

async fn get_live(State(state): State<Arc<AppState>>) -> Response {
    let val = state.latest_live.read().unwrap().clone();
    no_store_json(StatusCode::OK, val)
}

async fn get_snapshot(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let entry = state.latest_snapshot.read().unwrap().clone();
    serve_preencoded_json(&headers, &entry, "no-cache")
}

async fn get_stream(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    state.sse.subscribe()
}

async fn get_footprint(State(state): State<Arc<AppState>>) -> Response {
    no_store_json(StatusCode::OK, state.get_footprint_json())
}

async fn get_markers(State(state): State<Arc<AppState>>) -> Response {
    let list = state.markers.lock().unwrap().clone();
    no_store_json(StatusCode::OK, json!({"markers": list}))
}

async fn post_marker(State(state): State<Arc<AppState>>, body: Bytes) -> Response {
    let map = match parse_json_object(&body) {
        Ok(m) => m,
        Err(r) => return r,
    };
    let x = match parse_finite_coord(map.get("x"), Some(0.0)) {
        Ok(v) => v,
        Err(e) => return json_error(StatusCode::BAD_REQUEST, e),
    };
    let z = match parse_finite_coord(map.get("z"), Some(0.0)) {
        Ok(v) => v,
        Err(e) => return json_error(StatusCode::BAD_REQUEST, e),
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let title: String = map
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("")
        .chars()
        .take(80)
        .collect();
    let note: String = map
        .get("note")
        .and_then(Value::as_str)
        .unwrap_or("")
        .chars()
        .take(1000)
        .collect();
    let icon: String = map
        .get("icon")
        .and_then(Value::as_str)
        .unwrap_or("star")
        .chars()
        .take(32)
        .collect();
    let color: String = map
        .get("color")
        .and_then(Value::as_str)
        .unwrap_or("#ffd640")
        .chars()
        .take(16)
        .collect();
    let layer = normalize_marker_layer(map.get("layer").and_then(Value::as_str));

    let (marker, snapshot) = {
        let mut guard = state.markers.lock().unwrap();
        if guard.len() >= MAX_MARKERS {
            return json_error(StatusCode::BAD_REQUEST, "Maximum marker limit reached");
        }
        let mut id = format!("m_{}_{}", now, MARKER_SEQ.fetch_add(1, Ordering::Relaxed));
        while guard
            .iter()
            .any(|m| m.get("id").and_then(Value::as_str) == Some(&id))
        {
            id = format!("m_{}_{}", now, MARKER_SEQ.fetch_add(1, Ordering::Relaxed));
        }
        let marker = json!({
            "id": id,
            "title": title,
            "note": note,
            "icon": icon,
            "color": color,
            "layer": layer,
            "x": x,
            "z": z,
            "createdAt": now,
        });
        guard.push(marker.clone());
        let snapshot = guard.clone();
        (marker, snapshot)
    };
    persist_markers_async(&state, snapshot).await;
    no_store_json(StatusCode::CREATED, marker)
}

async fn put_marker(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
    body: Bytes,
) -> Response {
    if !is_valid_marker_id(&id) {
        return json_error(StatusCode::NOT_FOUND, "Marker not found");
    }
    let map = match parse_json_object(&body) {
        Ok(m) => m,
        Err(r) => return r,
    };
    let (updated, snapshot) = {
        let mut guard = state.markers.lock().unwrap();
        let Some(entry) = guard
            .iter_mut()
            .find(|m| m.get("id").and_then(Value::as_str) == Some(id.as_str()))
        else {
            return json_error(StatusCode::NOT_FOUND, "Marker not found");
        };
        if let Some(obj) = entry.as_object_mut() {
            if let Some(v) = map.get("title").and_then(Value::as_str) {
                obj.insert("title".into(), Value::String(v.chars().take(80).collect()));
            }
            if let Some(v) = map.get("note").and_then(Value::as_str) {
                obj.insert("note".into(), Value::String(v.chars().take(1000).collect()));
            }
            if let Some(v) = map.get("icon").and_then(Value::as_str) {
                obj.insert("icon".into(), Value::String(v.chars().take(32).collect()));
            }
            if let Some(v) = map.get("color").and_then(Value::as_str) {
                obj.insert("color".into(), Value::String(v.chars().take(16).collect()));
            }
            if let Some(v) = map.get("layer").and_then(Value::as_str) {
                obj.insert(
                    "layer".into(),
                    Value::String(normalize_marker_layer(Some(v)).into()),
                );
            }
            if map.contains_key("x") {
                match parse_finite_coord(map.get("x"), None) {
                    Ok(x) => {
                        obj.insert("x".into(), Value::from(x));
                    }
                    Err(e) => return json_error(StatusCode::BAD_REQUEST, e),
                }
            }
            if map.contains_key("z") {
                match parse_finite_coord(map.get("z"), None) {
                    Ok(z) => {
                        obj.insert("z".into(), Value::from(z));
                    }
                    Err(e) => return json_error(StatusCode::BAD_REQUEST, e),
                }
            }
        }
        let updated = entry.clone();
        let snapshot = guard.clone();
        (updated, snapshot)
    };
    persist_markers_async(&state, snapshot).await;
    no_store_json(StatusCode::OK, updated)
}

async fn delete_marker(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    if !is_valid_marker_id(&id) {
        return json_error(StatusCode::NOT_FOUND, "Marker not found");
    }
    let snapshot = {
        let mut guard = state.markers.lock().unwrap();
        let before = guard.len();
        guard.retain(|m| m.get("id").and_then(Value::as_str) != Some(id.as_str()));
        if guard.len() == before {
            return json_error(StatusCode::NOT_FOUND, "Marker not found");
        }
        guard.clone()
    };
    persist_markers_async(&state, snapshot).await;
    no_store_json(StatusCode::OK, json!({"deleted": id}))
}

async fn persist_markers_async(state: &Arc<AppState>, snapshot: Vec<Value>) {
    let _io = state.markers_io.lock().await;
    let path = state.markers_path.clone();
    let _ = tokio::task::spawn_blocking(move || save_markers_atomic(&path, &snapshot)).await;
}

fn map_mem_err(err: MemoryError) -> Response {
    match err {
        MemoryError::BadInput(m) => json_error(StatusCode::BAD_REQUEST, &m),
        MemoryError::NotReady(m) | MemoryError::Io(m) => json_error(StatusCode::CONFLICT, &m),
    }
}

async fn post_game_pin(
    State(state): State<Arc<AppState>>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    body: Bytes,
) -> Response {
    if !is_write_allowed(
        peer.map(|Extension(ConnectInfo(a))| a),
        state.cfg.lan_allow_writes,
    ) {
        return json_error(
            StatusCode::FORBIDDEN,
            "Memory writes from LAN are disabled (start with --lan-allow-writes)",
        );
    }
    let map = match parse_json_object(&body) {
        Ok(m) => m,
        Err(r) => return r,
    };
    let color = map
        .get("color")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let layer = map
        .get("layer")
        .and_then(Value::as_str)
        .unwrap_or("surface")
        .to_string();
    let x = match parse_finite_coord(map.get("x"), None) {
        Ok(v) => v,
        Err(e) => return json_error(StatusCode::BAD_REQUEST, e),
    };
    let z = match parse_finite_coord(map.get("z"), None) {
        Ok(v) => v,
        Err(e) => return json_error(StatusCode::BAD_REQUEST, e),
    };
    let st = state.clone();
    let res = tokio::task::spawn_blocking(move || {
        let out = st.memory.set_game_pin(&color, x, z, &layer, None);
        if out.is_ok() {
            st.push_live_refresh();
        }
        out
    })
    .await;
    match res {
        Ok(Ok(val)) => no_store_json(StatusCode::OK, val),
        Ok(Err(e)) => map_mem_err(e),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Worker task failed"),
    }
}

async fn delete_game_pin(
    State(state): State<Arc<AppState>>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    AxumPath(slot): AxumPath<usize>,
) -> Response {
    if !is_write_allowed(
        peer.map(|Extension(ConnectInfo(a))| a),
        state.cfg.lan_allow_writes,
    ) {
        return json_error(
            StatusCode::FORBIDDEN,
            "Memory writes from LAN are disabled (start with --lan-allow-writes)",
        );
    }
    let st = state.clone();
    let res = tokio::task::spawn_blocking(move || {
        let out = st.memory.remove_game_pin(slot);
        if out.is_ok() {
            st.push_live_refresh();
        }
        out
    })
    .await;
    match res {
        Ok(Ok(val)) => no_store_json(StatusCode::OK, val),
        Ok(Err(e)) => map_mem_err(e),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Worker task failed"),
    }
}

async fn post_game_stamp(
    State(state): State<Arc<AppState>>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    body: Bytes,
) -> Response {
    if !is_write_allowed(
        peer.map(|Extension(ConnectInfo(a))| a),
        state.cfg.lan_allow_writes,
    ) {
        return json_error(
            StatusCode::FORBIDDEN,
            "Memory writes from LAN are disabled (start with --lan-allow-writes)",
        );
    }
    let map = match parse_json_object(&body) {
        Ok(m) => m,
        Err(r) => return r,
    };
    let stamp_type = map
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let layer = map
        .get("layer")
        .and_then(Value::as_str)
        .unwrap_or("surface")
        .to_string();
    let x = match parse_finite_coord(map.get("x"), None) {
        Ok(v) => v,
        Err(e) => return json_error(StatusCode::BAD_REQUEST, e),
    };
    let z = match parse_finite_coord(map.get("z"), None) {
        Ok(v) => v,
        Err(e) => return json_error(StatusCode::BAD_REQUEST, e),
    };
    let st = state.clone();
    let res = tokio::task::spawn_blocking(move || {
        let out = st.memory.add_game_stamp(&stamp_type, x, z, &layer);
        if out.is_ok() {
            st.push_live_refresh();
        }
        out
    })
    .await;
    match res {
        Ok(Ok(val)) => no_store_json(StatusCode::OK, val),
        Ok(Err(e)) => map_mem_err(e),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Worker task failed"),
    }
}

async fn delete_game_stamp(
    State(state): State<Arc<AppState>>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    AxumPath(slot): AxumPath<usize>,
) -> Response {
    if !is_write_allowed(
        peer.map(|Extension(ConnectInfo(a))| a),
        state.cfg.lan_allow_writes,
    ) {
        return json_error(
            StatusCode::FORBIDDEN,
            "Memory writes from LAN are disabled (start with --lan-allow-writes)",
        );
    }
    let st = state.clone();
    let res = tokio::task::spawn_blocking(move || {
        let out = st.memory.remove_game_stamp(slot);
        if out.is_ok() {
            st.push_live_refresh();
        }
        out
    })
    .await;
    match res {
        Ok(Ok(val)) => no_store_json(StatusCode::OK, val),
        Ok(Err(e)) => map_mem_err(e),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Worker task failed"),
    }
}

async fn post_rebuild(
    State(state): State<Arc<AppState>>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
) -> Response {
    if !is_write_allowed(
        peer.map(|Extension(ConnectInfo(a))| a),
        state.cfg.lan_allow_writes,
    ) {
        return json_error(
            StatusCode::FORBIDDEN,
            "Rebuild from LAN is disabled (start with --lan-allow-writes)",
        );
    }
    state.trigger_rebuild(true);
    no_store_json(StatusCode::ACCEPTED, json!({"status": "rebuilding"}))
}

async fn post_host_action(body: Bytes) -> Response {
    let map = match parse_json_object(&body) {
        Ok(m) => m,
        Err(r) => return r,
    };
    let action = map.get("action").and_then(Value::as_str).unwrap_or("");
    if !matches!(
        action,
        "toggle_overlay" | "minimize" | "maximize" | "close" | "focus_game"
    ) {
        return json_error(StatusCode::BAD_REQUEST, "Invalid host action");
    }
    no_store_json(
        StatusCode::OK,
        json!({"ok": false, "native": false, "action": action}),
    )
}

fn accepts_gzip(headers: &HeaderMap) -> bool {
    let Some(raw) = headers
        .get(header::ACCEPT_ENCODING)
        .and_then(|v| v.to_str().ok())
    else {
        return false;
    };
    for part in raw.split(',') {
        let mut segs = part.split(';');
        let enc = segs.next().unwrap_or("").trim();
        if !enc.eq_ignore_ascii_case("gzip") {
            continue;
        }
        let mut q = 1.0_f32;
        for param in segs {
            if let Some((k, v)) = param.split_once('=')
                && k.trim().eq_ignore_ascii_case("q")
            {
                q = v.trim().parse::<f32>().unwrap_or(0.0);
            }
        }
        return q > 0.0;
    }
    false
}

fn etag_matches(headers: &HeaderMap, etag: &str) -> bool {
    let Some(raw) = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
    else {
        return false;
    };
    raw.split(',').any(|cand| {
        let c = cand.trim();
        let c = c.strip_prefix("W/").unwrap_or(c);
        c == "*" || c == etag
    })
}

fn serve_preencoded_json(
    headers: &HeaderMap,
    entry: &StaticJsonEntry,
    cache_ctrl: &'static str,
) -> Response {
    if etag_matches(headers, &entry.etag) {
        let mut r = StatusCode::NOT_MODIFIED.into_response();
        r.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static(cache_ctrl));
        r.headers_mut()
            .insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
        if let Ok(ev) = HeaderValue::from_str(&entry.etag) {
            r.headers_mut().insert(header::ETAG, ev);
        }
        return r;
    }
    let mut resp = if accepts_gzip(headers) {
        let mut r = entry.gzip.clone().into_response();
        r.headers_mut()
            .insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
        r
    } else {
        entry.raw.clone().into_response()
    };
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static(cache_ctrl));
    resp.headers_mut()
        .insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    if let Ok(ev) = HeaderValue::from_str(&entry.etag) {
        resp.headers_mut().insert(header::ETAG, ev);
    }
    resp
}

async fn get_static_json(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(name): AxumPath<String>,
) -> Response {
    if !matches!(
        name.as_str(),
        "map_data" | "quests" | "catalog" | "entities"
    ) {
        return (StatusCode::NOT_FOUND, "Not found").into_response();
    }
    let entry = state.statics.read().unwrap().entries.get(&name).cloned();
    let Some(entry) = entry else {
        return no_store_json(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({"error": "Cache still preparing"}),
        );
    };
    serve_preencoded_json(&headers, &entry, "no-cache")
}

async fn serve_file_bytes(
    path: &Path,
    content_type: &'static str,
    cache_ctrl: &'static str,
) -> Response {
    match tokio::fs::read(path).await {
        Ok(bytes) => (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, content_type),
                (header::CACHE_CONTROL, cache_ctrl),
            ],
            bytes,
        )
            .into_response(),
        Err(_) => (StatusCode::NOT_FOUND, "Not found").into_response(),
    }
}

async fn get_mask(
    State(state): State<Arc<AppState>>,
    AxumPath(file): AxumPath<String>,
) -> Response {
    let Some(name) = file.strip_suffix(".png") else {
        return (StatusCode::NOT_FOUND, "Mask not found").into_response();
    };
    let Some(path) = get_mask_path(&state.paths.masks_dir, name) else {
        return (StatusCode::NOT_FOUND, "Mask not found").into_response();
    };
    serve_file_bytes(&path, "image/png", "public, max-age=86400").await
}

async fn get_tile(
    State(state): State<Arc<AppState>>,
    AxumPath((layer, lod, col, row_file)): AxumPath<(String, u8, u8, String)>,
) -> Response {
    let Some(row_s) = row_file.strip_suffix(".png") else {
        return (StatusCode::NOT_FOUND, "Tile not found").into_response();
    };
    let Ok(row) = row_s.parse::<u8>() else {
        return (StatusCode::NOT_FOUND, "Tile not found").into_response();
    };
    let Some((romfs, tile_index)) = state.ensure_romfs_open() else {
        return (StatusCode::NOT_FOUND, "Tile not found").into_response();
    };
    let tiles_dir = state.paths.tiles_dir.clone();
    let st = state.clone();
    let res = tokio::task::spawn_blocking(move || {
        get_or_decode_tile(
            &romfs,
            &tile_index,
            &tiles_dir,
            &st.singleflight,
            TileCoord {
                layer: &layer,
                lod,
                col,
                row,
            },
        )
    })
    .await
    .ok()
    .flatten();
    match res {
        Some(p) => serve_file_bytes(&p, "image/png", "public, max-age=86400").await,
        None => (StatusCode::NOT_FOUND, "Tile not found").into_response(),
    }
}

async fn get_icon(
    State(state): State<Arc<AppState>>,
    AxumPath((kind, file)): AxumPath<(String, String)>,
) -> Response {
    let Some(name_slice) = file.strip_suffix(".png") else {
        return (StatusCode::NOT_FOUND, "Icon not found").into_response();
    };
    if !is_safe_asset_name(name_slice) {
        return (StatusCode::NOT_FOUND, "Icon not found").into_response();
    }
    let name = name_slice.to_string();
    if kind == "map" {
        let p = state
            .paths
            .icons_dir
            .join("map")
            .join(format!("{name}.png"));
        if p.is_file() {
            return serve_file_bytes(&p, "image/png", "public, max-age=86400").await;
        }
        return (StatusCode::NOT_FOUND, "Icon not found").into_response();
    }
    let Some((romfs, _)) = state.ensure_romfs_open() else {
        return (StatusCode::NOT_FOUND, "Icon not found").into_response();
    };
    let icons_dir = state.paths.icons_dir.clone();
    let st = state.clone();
    let res = tokio::task::spawn_blocking(move || {
        get_or_decode_icon(&romfs, &icons_dir, &st.singleflight, &kind, &name)
    })
    .await
    .ok()
    .flatten();
    match res {
        Some(p) => serve_file_bytes(&p, "image/png", "public, max-age=86400").await,
        None => (StatusCode::NOT_FOUND, "Icon not found").into_response(),
    }
}

async fn get_album_photo(
    State(state): State<Arc<AppState>>,
    AxumPath(file): AxumPath<String>,
) -> Response {
    if !file.ends_with(".jpg") || !is_safe_asset_name(&file) {
        return (StatusCode::NOT_FOUND, "Photo not found").into_response();
    }
    let Some(alb_dir) = state.get_album_dir() else {
        return (StatusCode::NOT_FOUND, "Album not found").into_response();
    };
    let Ok(canon_dir) = alb_dir.canonicalize() else {
        return (StatusCode::NOT_FOUND, "Album not found").into_response();
    };
    let Ok(target) = alb_dir.join(&file).canonicalize() else {
        return (StatusCode::NOT_FOUND, "Photo not found").into_response();
    };
    if target.parent() != Some(canon_dir.as_path()) || !target.is_file() {
        return (StatusCode::NOT_FOUND, "Photo not found").into_response();
    }
    serve_file_bytes(&target, "image/jpeg", "public, max-age=3600").await
}

async fn get_web_static(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    let raw_path = uri.path();
    if raw_path.starts_with("/api/") {
        return (StatusCode::NOT_FOUND, "Not found").into_response();
    }
    let rel = raw_path.trim_start_matches('/');
    let rel = if rel.is_empty() { "index.html" } else { rel };
    if !is_safe_asset_name(rel) {
        return (StatusCode::NOT_FOUND, "Not found").into_response();
    }
    let Ok(canon_web) = state.web_dir.canonicalize() else {
        return (StatusCode::NOT_FOUND, "Not found").into_response();
    };
    let Ok(target) = state.web_dir.join(rel).canonicalize() else {
        return (StatusCode::NOT_FOUND, "Not found").into_response();
    };
    if target.parent() != Some(canon_web.as_path()) || !target.is_file() {
        return (StatusCode::NOT_FOUND, "Not found").into_response();
    }
    let Ok(meta) = tokio::fs::metadata(&target).await else {
        return (StatusCode::NOT_FOUND, "Not found").into_response();
    };
    let mtime = meta.modified().ok();
    let len = meta.len();

    let cached = state
        .web_cache
        .read()
        .unwrap()
        .get(&target)
        .filter(|e| e.mtime == mtime && e.len == len)
        .cloned();

    let entry = match cached {
        Some(e) => e,
        None => {
            let Ok(raw_vec) = tokio::fs::read(&target).await else {
                return (StatusCode::NOT_FOUND, "Not found").into_response();
            };
            let ext = target.extension().and_then(|s| s.to_str()).unwrap_or("");
            let (content_type, compressible) = match ext {
                "html" => ("text/html; charset=utf-8", true),
                "js" => ("application/javascript; charset=utf-8", true),
                "css" => ("text/css; charset=utf-8", true),
                "json" => ("application/json; charset=utf-8", true),
                "webmanifest" => ("application/manifest+json; charset=utf-8", true),
                "svg" => ("image/svg+xml", true),
                "png" => ("image/png", false),
                "jpg" | "jpeg" => ("image/jpeg", false),
                "ico" => ("image/x-icon", false),
                _ => ("application/octet-stream", false),
            };
            let etag = compute_etag(&raw_vec);
            let gzip = if compressible && raw_vec.len() >= 1024 {
                Some(Bytes::from(gzip_bytes(&raw_vec)))
            } else {
                None
            };
            let built = WebAssetEntry {
                mtime,
                len,
                raw: Bytes::from(raw_vec),
                gzip,
                etag,
                content_type,
            };
            state
                .web_cache
                .write()
                .unwrap()
                .insert(target, built.clone());
            built
        }
    };

    if etag_matches(&headers, &entry.etag) {
        let mut r = StatusCode::NOT_MODIFIED.into_response();
        r.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        r.headers_mut()
            .insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
        if let Ok(ev) = HeaderValue::from_str(&entry.etag) {
            r.headers_mut().insert(header::ETAG, ev);
        }
        return r;
    }

    let use_gz = entry.gzip.is_some() && accepts_gzip(&headers);
    let mut resp = if use_gz {
        let mut r = entry.gzip.clone().unwrap().into_response();
        r.headers_mut()
            .insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
        r
    } else {
        entry.raw.clone().into_response()
    };
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(entry.content_type),
    );
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    if entry.gzip.is_some() {
        resp.headers_mut()
            .insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    }
    if let Ok(ev) = HeaderValue::from_str(&entry.etag) {
        resp.headers_mut().insert(header::ETAG, ev);
    }
    resp
}
