//! Phase 5 integration tests exercising HTTP routes, SSE, CSRF, LAN guard, and static gzip.

use std::fs;
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use purah_pad::server::{AppState, ServerConfig, build_router};
use serde_json::{Value, json};
use tokio::net::TcpListener;

fn unique_temp_dir(prefix: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("{prefix}_{}_{nanos}", std::process::id()));
    fs::create_dir_all(dir.join("web")).unwrap();
    fs::create_dir_all(dir.join("cache")).unwrap();
    fs::create_dir_all(dir.join("data")).unwrap();
    dir
}

fn http_raw(port: u16, req: &str) -> String {
    let mut s = TcpStream::connect(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port)).unwrap();
    s.set_read_timeout(Some(std::time::Duration::from_secs(2)))
        .unwrap();
    s.write_all(req.as_bytes()).unwrap();
    s.flush().unwrap();
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        match s.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if req.starts_with("GET /api/stream") && buf.windows(2).any(|w| w == b"\n\n") {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    String::from_utf8_lossy(&buf).into_owned()
}

fn split_response(raw: &str) -> (&str, &str) {
    raw.split_once("\r\n\r\n").unwrap_or((raw, ""))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn server_routes_markers_settings_sse_csrf_and_gzip() {
    let root = unique_temp_dir("purah_srv_test");
    fs::write(root.join("web/index.html"), "<html>Purah</html>").unwrap();
    fs::write(
        root.join("cache/meta.json"),
        json!({"cache_version": 5, "game_version": "1.4.3", "lang": "USen"}).to_string(),
    )
    .unwrap();
    fs::write(
        root.join("cache/map_data.json"),
        json!({"shrines": []}).to_string(),
    )
    .unwrap();

    let cfg = ServerConfig {
        root_dir: root.clone(),
        game_dir: root.clone(),
        port: 0,
        lan: false,
        lan_allow_writes: false,
        use_mod_overlays: false,
        force_rebuild: false,
        pinned_pid: None,
    };
    let state = AppState::new(cfg);
    let state_sse = state.clone();
    let app = build_router(state).into_make_service_with_connect_info::<SocketAddr>();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    // 1. /api/status + nosniff header
    let resp = http_raw(
        port,
        &format!("GET /api/status HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"),
    );
    let (hdr, body) = split_response(&resp);
    assert!(hdr.starts_with("HTTP/1.1 200"));
    assert!(
        hdr.to_ascii_lowercase()
            .contains("x-content-type-options: nosniff")
    );
    let status: Value = serde_json::from_str(body).unwrap();
    assert_eq!(status["game_version"], "1.4.3");
    assert_eq!(status["build"]["state"], "ready");

    // 2. /api/static/map_data gzip
    let gz_resp = http_raw(
        port,
        &format!(
            "GET /api/static/map_data HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept-Encoding: gzip\r\nConnection: close\r\n\r\n"
        ),
    );
    assert!(gz_resp.starts_with("HTTP/1.1 200"));
    assert!(
        gz_resp
            .to_ascii_lowercase()
            .contains("content-encoding: gzip")
    );

    // 3. Cross-origin CSRF POST rejected with 403
    let csrf_body = r#"{"title":"hack","x":0,"z":0}"#;
    let csrf = http_raw(
        port,
        &format!(
            "POST /api/markers HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: https://evil.example\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{csrf_body}",
            csrf_body.len()
        ),
    );
    assert!(csrf.starts_with("HTTP/1.1 403"));

    // 4. Marker CRUD + NaN/non-numeric rejection
    let bad_body = r#"{"title":"bad","x":"oops","z":0}"#;
    let bad = http_raw(
        port,
        &format!(
            "POST /api/markers HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{bad_body}",
            bad_body.len()
        ),
    );
    assert!(bad.starts_with("HTTP/1.1 400"));

    let ok_body = r#"{"title":"Camp","note":"Loot","x":12.5,"z":-40.0,"layer":"depths"}"#;
    let created_r = http_raw(
        port,
        &format!(
            "POST /api/markers HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{ok_body}",
            ok_body.len()
        ),
    );
    let (ch, cb) = split_response(&created_r);
    assert!(ch.starts_with("HTTP/1.1 201"));
    let created: Value = serde_json::from_str(cb).unwrap();
    let mid = created["id"].as_str().unwrap().to_string();

    let del_r = http_raw(
        port,
        &format!(
            "DELETE /api/markers/{mid} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
        ),
    );
    assert!(del_r.starts_with("HTTP/1.1 200"));

    // 5. Settings POST/GET roundtrip + backslash hotkey rejected
    let s_body =
        r#"{"ui_prefs":{"mapMode":"assist","overlayHotkey":"F9\\","minimapHotkey":"F10"}}"#;
    let s_post = http_raw(
        port,
        &format!(
            "POST /api/settings HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{s_body}",
            s_body.len()
        ),
    );
    let (_, sb) = split_response(&s_post);
    let sj: Value = serde_json::from_str(sb).unwrap();
    assert_eq!(sj["ui_prefs"]["mapMode"], "assist");
    assert_eq!(sj["ui_prefs"]["minimapHotkey"], "F10");
    assert!(sj["ui_prefs"].get("overlayHotkey").is_none());

    // 6. SSE /api/stream emits latest published frame even if published before subscribing
    state_sse
        .sse
        .publish(r#"{"mode":"live","status":"ready"}"#.into());
    let sse_resp = http_raw(
        port,
        &format!(
            "GET /api/stream HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: text/event-stream\r\n\r\n"
        ),
    );
    assert!(sse_resp.starts_with("HTTP/1.1 200"));
    assert!(sse_resp.contains("data:"));
    assert!(
        sse_resp.contains("\"mode\":\"live\""),
        "SSE emitted stale frame: {sse_resp}"
    );

    // 7. Static web & traversal blocked
    let web_ok = http_raw(
        port,
        &format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"),
    );
    assert!(web_ok.starts_with("HTTP/1.1 200"));
    assert!(web_ok.contains("<html>Purah</html>"));

    let trav = http_raw(
        port,
        &format!(
            "GET /../Cargo.toml HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
        ),
    );
    assert!(trav.starts_with("HTTP/1.1 404"));

    // 8. Host action validation
    let ha_body = r#"{"action":"toggle_overlay"}"#;
    let ha = http_raw(
        port,
        &format!(
            "POST /api/host/action HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{ha_body}",
            ha_body.len()
        ),
    );
    assert!(ha.starts_with("HTTP/1.1 200"));
    assert!(ha.contains("\"native\":false"));

    server.abort();
    let _ = fs::remove_dir_all(&root);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lan_write_guard_enforces_read_only_for_non_loopback() {
    use axum::extract::{ConnectInfo, Request};
    use axum::middleware::{self, Next};
    use axum::response::Response;

    async fn inject_peer(mut req: Request, next: Next, peer: SocketAddr) -> Response {
        req.extensions_mut().insert(ConnectInfo(peer));
        next.run(req).await
    }

    async fn run_case(peer: SocketAddr, lan_allow_writes: bool, expect_forbidden: bool) {
        let root = unique_temp_dir("purah_lan_guard");
        fs::write(root.join("web/index.html"), "<html>Purah</html>").unwrap();
        let cfg = ServerConfig {
            root_dir: root.clone(),
            game_dir: root.clone(),
            port: 0,
            lan: true,
            lan_allow_writes,
            use_mod_overlays: false,
            force_rebuild: false,
            pinned_pid: None,
        };
        let app = build_router(AppState::new(cfg)).layer(middleware::from_fn(move |req, next| {
            inject_peer(req, next, peer)
        }));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let pin_body = r#"{"color":"Blue","x":10.0,"z":20.0,"layer":"surface"}"#;
        let stamp_body = r#"{"type":"Star","x":10.0,"z":20.0,"layer":"surface"}"#;
        let cases = [
            format!(
                "POST /api/game/pins HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{pin_body}",
                pin_body.len()
            ),
            format!(
                "DELETE /api/game/pins/0 HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
            ),
            format!(
                "POST /api/game/stamps HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{stamp_body}",
                stamp_body.len()
            ),
            format!(
                "DELETE /api/game/stamps/0 HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
            ),
        ];

        for req in cases {
            let resp = http_raw(port, &req);
            let (hdr, body) = split_response(&resp);
            if expect_forbidden {
                assert!(
                    hdr.starts_with("HTTP/1.1 403"),
                    "expected 403 for peer={peer} allow={lan_allow_writes}, got {hdr} ({body})"
                );
            } else {
                // Without a running game, allowed requests pass the LAN guard and fail with 409 NotReady.
                assert!(
                    hdr.starts_with("HTTP/1.1 409"),
                    "expected 409 for peer={peer} allow={lan_allow_writes}, got {hdr} ({body})"
                );
            }
        }

        server.abort();
        let _ = fs::remove_dir_all(&root);
    }

    let lan_peer: SocketAddr = "192.168.1.50:54321".parse().unwrap();
    let loopback: SocketAddr = "127.0.0.1:54321".parse().unwrap();
    run_case(lan_peer, false, true).await;
    run_case(lan_peer, true, false).await;
    run_case(loopback, false, false).await;
}
