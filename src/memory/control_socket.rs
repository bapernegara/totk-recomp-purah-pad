//! Persistent, bounded TCP client for `totk-pc-recomp`'s local control socket
//! (`[companion apps] control = 7777`, read-only commands: `help`, `pos`, `state`).

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::time::Duration;

use serde::Serialize;
use serde_json::{Value, json};

use crate::save::{normalize_layer_name, round_2};

pub const DEFAULT_CONTROL_PORT: u16 = 7777;
pub const CONTROL_TIMEOUT: Duration = Duration::from_millis(400);
pub const MAX_CMD_BYTES: usize = 512;
pub const MAX_RESPONSE_BYTES: usize = 64 * 1024;

/// Parsed pose returned by the control socket `pos` command.
#[derive(Debug, Clone, PartialEq)]
pub struct SocketPose {
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub yaw: Option<f64>,
    pub heading: Option<f64>,
    pub place: Option<String>,
    pub layer: &'static str,
}

/// Parsed runtime telemetry returned by the control socket `state` command.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct SocketState {
    pub game: Option<String>,
    pub recomp: Option<String>,
    pub frame: Option<u64>,
    pub fps: Option<f64>,
    pub uptime_s: Option<f64>,
    pub world_s: Option<f64>,
    pub in_world: Option<bool>,
}

fn round_1(val: f64) -> f64 {
    let r = (val * 10.0).round_ties_even() / 10.0;
    if r == 0.0 { 0.0 } else { r }
}

/// Extract a finite JSON number while rejecting booleans and strings.
pub fn as_finite_f64(val: Option<&Value>) -> Option<f64> {
    let v = val?;
    if v.is_boolean() {
        return None;
    }
    let f = v.as_f64()?;
    f.is_finite().then_some(f)
}

/// Read a single `\n`-terminated line up to `max_bytes` (excluding `\n`).
pub fn read_line_bounded<R: Read>(reader: &mut BufReader<R>, max_bytes: usize) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let avail = reader.fill_buf().ok()?;
        if avail.is_empty() {
            break;
        }
        if let Some(nl) = avail.iter().position(|&b| b == b'\n') {
            if out.len() + nl > max_bytes {
                return None;
            }
            out.extend_from_slice(&avail[..nl]);
            reader.consume(nl + 1);
            return Some(out);
        }
        let n = avail.len();
        if out.len() + n > max_bytes {
            return None;
        }
        out.extend_from_slice(avail);
        reader.consume(n);
    }
    if out.is_empty() { None } else { Some(out) }
}

/// Parse a `pos` JSON response into `SocketPose`.
pub fn parse_pose_response(res: &Value) -> Option<SocketPose> {
    let payload = res.get("data").filter(|v| v.is_object()).unwrap_or(res);
    let coords = payload
        .get("pos")
        .filter(|v| v.is_object())
        .unwrap_or(payload);

    let x = as_finite_f64(coords.get("x"))?;
    let y = as_finite_f64(coords.get("y"))?;
    let z = as_finite_f64(coords.get("z"))?;

    let raw_layer = payload
        .get("layer")
        .and_then(Value::as_str)
        .or_else(|| payload.get("map").and_then(Value::as_str));
    let layer = normalize_layer_name(raw_layer, Some(y));

    let yaw = as_finite_f64(payload.get("yaw")).map(round_1);
    let heading = as_finite_f64(payload.get("heading")).map(|h| {
        let m = h.rem_euclid(360.0);
        let r = round_1(m);
        if r >= 360.0 { 0.0 } else { r }
    });
    let place = payload
        .get("place")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    Some(SocketPose {
        x: round_2(x),
        y: round_2(y),
        z: round_2(z),
        yaw,
        heading,
        place,
        layer,
    })
}

/// Parse a `state` JSON response into `SocketState`.
pub fn parse_state_response(res: &Value) -> Option<SocketState> {
    if res.get("ok").and_then(Value::as_bool) == Some(false) {
        return None;
    }
    let payload = res.get("data").filter(|v| v.is_object()).unwrap_or(res);
    let game = payload
        .get("game")
        .and_then(Value::as_str)
        .map(ToString::to_string);
    let recomp = payload
        .get("recomp")
        .and_then(Value::as_str)
        .map(ToString::to_string);
    let frame = payload.get("frame").and_then(Value::as_u64);
    let fps = as_finite_f64(payload.get("fps")).map(round_1);
    let uptime_s = as_finite_f64(payload.get("uptime_s")).map(round_1);
    let world_s = as_finite_f64(payload.get("world_s")).map(round_1);
    let in_world = payload.get("in_world").and_then(Value::as_bool);
    if game.is_none() && recomp.is_none() && frame.is_none() && fps.is_none() && in_world.is_none()
    {
        return None;
    }
    Some(SocketState {
        game,
        recomp,
        frame,
        fps,
        uptime_s,
        world_s,
        in_world,
    })
}

/// Persistent TCP client that reuses a single connection and reconnects automatically on failure.
pub struct ControlSocketClient {
    port: u16,
    conn: Option<BufReader<TcpStream>>,
    timeout: Duration,
}

impl ControlSocketClient {
    pub fn new(port: u16) -> Self {
        Self {
            port,
            conn: None,
            timeout: CONTROL_TIMEOUT,
        }
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn layout_label(&self) -> String {
        if self.port > 0 {
            format!("linux-control-{}", self.port)
        } else {
            "linux-disabled".to_string()
        }
    }

    pub fn close(&mut self) {
        self.conn = None;
    }

    fn connect(&mut self) -> bool {
        if self.port == 0 {
            return false;
        }
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, self.port));
        let Ok(stream) = TcpStream::connect_timeout(&addr, self.timeout) else {
            return false;
        };
        let _ = stream.set_read_timeout(Some(self.timeout));
        let _ = stream.set_write_timeout(Some(self.timeout));
        let _ = stream.set_nodelay(true);
        self.conn = Some(BufReader::new(stream));
        true
    }

    /// Send one ASCII command (`help`, `pos`, or `state`) and parse the JSON response.
    /// Reuses the existing connection and retries once on disconnect/EOF.
    pub fn query(&mut self, cmd: &str) -> Option<Value> {
        if self.port == 0 || !cmd.is_ascii() || cmd.len() >= MAX_CMD_BYTES || cmd.contains('\n') {
            return None;
        }
        for attempt in 0..2 {
            if self.conn.is_none() && !self.connect() {
                return None;
            }
            let reader = self.conn.as_mut()?;
            let line = format!("{cmd}\n");
            let write_ok = reader.get_mut().write_all(line.as_bytes()).is_ok();
            let raw_line = if write_ok {
                read_line_bounded(reader, MAX_RESPONSE_BYTES)
            } else {
                None
            };
            if let Some(bytes) = raw_line {
                let text = std::str::from_utf8(&bytes).ok()?.trim();
                if text.is_empty() {
                    return None;
                }
                let parsed: Value = serde_json::from_str(text).ok()?;
                return parsed.is_object().then_some(parsed);
            }
            // Connection dropped or timed out: reset and reconnect once if reusing a stale socket.
            self.conn = None;
            if attempt == 1 {
                return None;
            }
        }
        None
    }

    /// Query runtime telemetry (`state` command).
    pub fn read_state(&mut self) -> Option<SocketState> {
        let res = self.query("state")?;
        parse_state_response(&res)
    }

    /// Poll pose (or title state via `state` when `pos` returns `ok: false`).
    pub fn read_live_pose(&mut self) -> Option<(Value, Option<SocketPose>)> {
        let res = self.query("pos")?;
        if res.get("ok").and_then(Value::as_bool) == Some(false) {
            if let Some(state) = self.read_state()
                && state.in_world == Some(false)
            {
                return Some((
                    json!({"mode": "live", "status": "title", "pid": null}),
                    None,
                ));
            }
            return None;
        }

        let pose = parse_pose_response(&res)?;
        let val = json!({
            "mode": "live",
            "status": "ready",
            "pid": null,
            "player": {
                "pos": [pose.x, pose.y, pose.z],
                "yaw": pose.yaw,
                "heading": pose.heading,
                "place": pose.place,
                "layer": pose.layer,
            },
            "map": null,
            "pauseMenu": false,
        });
        Some((val, Some(pose)))
    }
}
