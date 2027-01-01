"""Minimal POSIX fallback for Purah Pad: reads optional TOTK control socket (127.0.0.1:7777)."""
from __future__ import annotations

import json
import math
import os
import re
import socket
from pathlib import Path
from typing import Any

from save_reader import normalize_layer_name

_CONTROL_INI_RE = re.compile(r"^\s*control\s*=\s*(\d+)\s*(?:[#;].*)?$", re.MULTILINE)


def _read_control_port(game_dir: Path | None) -> int:
    env = os.environ.get("TOTK_CONTROL", "").strip()
    if env:
        try:
            return int(env)
        except ValueError:
            pass
    if game_dir is not None:
        ini = game_dir / "totk.ini"
        if ini.is_file():
            try:
                m = _CONTROL_INI_RE.search(ini.read_text(encoding="utf-8", errors="ignore"))
                if m:
                    return int(m.group(1))
            except OSError:
                pass
    return 7777


def _query_control(cmd: str, port: int = 7777, timeout: float = 0.4) -> dict[str, Any] | None:
    try:
        with socket.create_connection(("127.0.0.1", port), timeout=timeout) as s:
            s.settimeout(timeout)
            s.sendall((cmd + "\n").encode("ascii"))
            chunks: list[bytes] = []
            while True:
                data = s.recv(4096)
                if not data:
                    break
                chunks.append(data)
                if b"\n" in data:
                    break
        raw = b"".join(chunks).decode("utf-8", "replace").strip()
        if not raw:
            return None
        parsed = json.loads(raw.splitlines()[0])
        return parsed if isinstance(parsed, dict) else None
    except Exception:
        return None


class LiveMemoryReader:
    """POSIX live reader backed by TotK Recomp's local read-only control socket."""

    def __init__(self, game_dir: Path | None = None) -> None:
        self.game_dir = game_dir
        self.control_port = _read_control_port(game_dir)
        self.live_layout = f"linux-control-{self.control_port}" if self.control_port > 0 else "linux-disabled"
        self._trail: list[dict[str, Any]] = []
        self._last_trail_pos: tuple[float, float, str] | None = None

    def close(self) -> None:
        pass

    def _append_trail_point(self, x: float, z: float, layer: str) -> None:
        if self._last_trail_pos is not None:
            lx, lz, ll = self._last_trail_pos
            if ll == layer and ((x - lx) ** 2 + (z - lz) ** 2) < 64.0:
                return
        self._last_trail_pos = (x, z, layer)
        self._trail.append({"x": round(x, 1), "z": round(z, 1), "layer": layer})
        if len(self._trail) > 4000:
            self._trail = self._trail[-3000:]

    def get_session_trail(self) -> list[dict[str, Any]]:
        return list(self._trail)

    def read_live_pose(self) -> dict[str, Any] | None:
        if self.control_port <= 0:
            return None
        res = _query_control("pos", self.control_port)
        if res is None:
            return None
        if res.get("ok") is False:
            st = _query_control("state", self.control_port)
            if st and st.get("ok") is True:
                sd = st.get("data") if isinstance(st.get("data"), dict) else {}
                if sd.get("in_world") is False:
                    return {"mode": "live", "status": "title", "pid": None}
            return None
        d = res.get("data") if isinstance(res.get("data"), dict) else res
        p = d.get("pos") if isinstance(d.get("pos"), dict) else d
        x, y, z = p.get("x"), p.get("y"), p.get("z")
        if not all(isinstance(v, (int, float)) and math.isfinite(v) for v in (x, y, z)):
            return None
        layer = normalize_layer_name(d.get("layer") or d.get("map"), y=float(y))
        pos = [round(float(x), 2), round(float(y), 2), round(float(z), 2)]
        raw_heading = d.get("heading")
        heading: float | None = None
        if isinstance(raw_heading, (int, float)) and math.isfinite(raw_heading):
            heading = round(float(raw_heading) % 360.0, 1)
        self._append_trail_point(pos[0], pos[2], layer)
        return {
            "mode": "live",
            "status": "ready",
            "pid": None,
            "player": {"pos": pos, "heading": heading, "layer": layer},
            "map": None,
            "pauseMenu": False,
        }

    def read_full_snapshot(self, *args: Any, **kwargs: Any) -> dict[str, Any] | None:
        return None

    def set_game_pin(self, *args: Any, **kwargs: Any) -> dict[str, Any]:
        return {"ok": False, "error": "Pin editing requires Windows memory access"}

    def remove_game_pin(self, *args: Any, **kwargs: Any) -> dict[str, Any]:
        return {"ok": False, "error": "Pin editing requires Windows memory access"}

    def add_game_stamp(self, *args: Any, **kwargs: Any) -> dict[str, Any]:
        return {"ok": False, "error": "Stamp editing requires Windows memory access"}

    def remove_game_stamp(self, *args: Any, **kwargs: Any) -> dict[str, Any]:
        return {"ok": False, "error": "Stamp editing requires Windows memory access"}
