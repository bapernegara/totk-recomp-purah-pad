"""Minimal POSIX fallback for Purah Pad: reads optional TOTK control socket (127.0.0.1:7777)."""
from __future__ import annotations

import json
import math
import os
import re
import socket
import threading
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Final, Literal, TypedDict

from save_reader import normalize_layer_name

DEFAULT_CONTROL_PORT: Final[int] = 7777
CONTROL_TIMEOUT_SECONDS: Final[float] = 0.4
MAX_CONTROL_RESPONSE_BYTES: Final[int] = 64 * 1024
TRAIL_MIN_DIST_SQ: Final[float] = 64.0
TRAIL_MAX_POINTS: Final[int] = 4000
TRAIL_TRIM_TO: Final[int] = 3000

_CONTROL_INI_RE: Final[re.Pattern[str]] = re.compile(
    r"^\s*control\s*=\s*(\d+)\s*(?:[#;].*)?$", re.MULTILINE
)


class TrailPoint(TypedDict):
    x: float
    z: float
    layer: str


class ActionResult(TypedDict):
    ok: bool
    error: str


class PlayerPose(TypedDict, total=False):
    pos: list[float]
    heading: float | None
    layer: str


class LivePoseTitle(TypedDict):
    mode: Literal["live"]
    status: Literal["title"]
    pid: None


class LivePoseReady(TypedDict):
    mode: Literal["live"]
    status: Literal["ready"]
    pid: None
    player: PlayerPose
    map: None
    pauseMenu: bool


LivePose = LivePoseTitle | LivePoseReady


@dataclass(frozen=True, slots=True)
class _Pose:
    x: float
    y: float
    z: float
    heading: float | None
    layer: str


@dataclass(frozen=True, slots=True)
class _TrailAnchor:
    x: float
    z: float
    layer: str


def _parse_port(raw: str) -> int | None:
    try:
        port = int(raw.strip())
    except ValueError:
        return None
    if port == 0 or 1 <= port <= 65535:
        return port
    return None


def _as_finite_float(value: Any) -> float | None:
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        return None
    num = float(value)
    return num if math.isfinite(num) else None


def _read_control_port(game_dir: Path | None) -> int:
    env = os.environ.get("TOTK_CONTROL", "").strip()
    if env:
        parsed = _parse_port(env)
        if parsed is not None:
            return parsed
    if game_dir is not None:
        ini = game_dir / "totk.ini"
        if ini.is_file():
            try:
                match = _CONTROL_INI_RE.search(ini.read_text(encoding="utf-8", errors="ignore"))
                if match:
                    parsed = _parse_port(match.group(1))
                    if parsed is not None:
                        return parsed
            except OSError:
                pass
    return DEFAULT_CONTROL_PORT


def _recv_line(sock: socket.socket, max_bytes: int = MAX_CONTROL_RESPONSE_BYTES) -> bytes | None:
    chunks: list[bytes] = []
    total = 0
    while True:
        chunk = sock.recv(4096)
        if not chunk:
            break
        nl = chunk.find(b"\n")
        if nl != -1:
            if total + nl > max_bytes:
                return None
            chunks.append(chunk[:nl])
            break
        total += len(chunk)
        if total > max_bytes:
            return None
        chunks.append(chunk)
    return b"".join(chunks) if chunks else None


def _query_control(
    cmd: str,
    port: int = DEFAULT_CONTROL_PORT,
    timeout: float = CONTROL_TIMEOUT_SECONDS,
) -> dict[str, Any] | None:
    if not (1 <= port <= 65535):
        return None
    try:
        with socket.create_connection(("127.0.0.1", port), timeout=timeout) as sock:
            sock.settimeout(timeout)
            sock.sendall((cmd + "\n").encode("ascii"))
            raw_line = _recv_line(sock)
        if raw_line is None:
            return None
        text = raw_line.decode("utf-8", "replace").strip()
        if not text:
            return None
        parsed = json.loads(text)
    except (OSError, json.JSONDecodeError, ValueError):
        return None
    return parsed if isinstance(parsed, dict) else None


def _parse_pose_response(res: dict[str, Any]) -> _Pose | None:
    data = res.get("data")
    payload = data if isinstance(data, dict) else res
    nested_pos = payload.get("pos")
    coords = nested_pos if isinstance(nested_pos, dict) else payload

    x = _as_finite_float(coords.get("x"))
    y = _as_finite_float(coords.get("y"))
    z = _as_finite_float(coords.get("z"))
    if x is None or y is None or z is None:
        return None

    raw_layer = payload.get("layer")
    if not isinstance(raw_layer, str):
        raw_map = payload.get("map")
        raw_layer = raw_map if isinstance(raw_map, str) else None
    layer = normalize_layer_name(raw_layer, y=y)

    raw_heading = _as_finite_float(payload.get("heading"))
    heading = round(raw_heading % 360.0, 1) if raw_heading is not None else None
    return _Pose(x=round(x, 2), y=round(y, 2), z=round(z, 2), heading=heading, layer=layer)


class LiveMemoryReader:
    """POSIX live reader backed by TotK Recomp's local read-only control socket."""

    def __init__(self, game_dir: Path | None = None) -> None:
        self.game_dir = game_dir
        self.control_port = _read_control_port(game_dir)
        self.live_layout = (
            f"linux-control-{self.control_port}" if self.control_port > 0 else "linux-disabled"
        )
        self._trail_lock = threading.Lock()
        self._trail: list[TrailPoint] = []
        self._last_trail_pos: _TrailAnchor | None = None

    def close(self) -> None:
        pass

    def _append_trail_point(self, x: float, z: float, layer: str) -> None:
        with self._trail_lock:
            last = self._last_trail_pos
            if (
                last is not None
                and last.layer == layer
                and ((x - last.x) ** 2 + (z - last.z) ** 2) < TRAIL_MIN_DIST_SQ
            ):
                return
            self._last_trail_pos = _TrailAnchor(x=x, z=z, layer=layer)
            self._trail.append({"x": round(x, 1), "z": round(z, 1), "layer": layer})
            if len(self._trail) > TRAIL_MAX_POINTS:
                self._trail = self._trail[-TRAIL_TRIM_TO:]

    def get_session_trail(self) -> list[TrailPoint]:
        with self._trail_lock:
            return [
                {"x": pt["x"], "z": pt["z"], "layer": pt["layer"]}
                for pt in self._trail
            ]

    def read_live_pose(self) -> LivePose | None:
        if self.control_port <= 0:
            return None
        res = _query_control("pos", self.control_port)
        if res is None:
            return None
        if res.get("ok") is False:
            state = _query_control("state", self.control_port)
            if state and state.get("ok") is True:
                state_data = state.get("data")
                if isinstance(state_data, dict) and state_data.get("in_world") is False:
                    return {"mode": "live", "status": "title", "pid": None}
            return None

        pose = _parse_pose_response(res)
        if pose is None:
            return None
        self._append_trail_point(pose.x, pose.z, pose.layer)
        return {
            "mode": "live",
            "status": "ready",
            "pid": None,
            "player": {
                "pos": [pose.x, pose.y, pose.z],
                "heading": pose.heading,
                "layer": pose.layer,
            },
            "map": None,
            "pauseMenu": False,
        }

    def read_full_snapshot(self, *args: Any, **kwargs: Any) -> dict[str, Any] | None:
        return None

    def set_game_pin(self, *args: Any, **kwargs: Any) -> ActionResult:
        return {"ok": False, "error": "Pin editing requires Windows memory access"}

    def remove_game_pin(self, *args: Any, **kwargs: Any) -> ActionResult:
        return {"ok": False, "error": "Pin editing requires Windows memory access"}

    def add_game_stamp(self, *args: Any, **kwargs: Any) -> ActionResult:
        return {"ok": False, "error": "Stamp editing requires Windows memory access"}

    def remove_game_stamp(self, *args: Any, **kwargs: Any) -> ActionResult:
        return {"ok": False, "error": "Stamp editing requires Windows memory access"}
