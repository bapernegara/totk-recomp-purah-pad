"""Minimal POSIX fallback for Purah Pad: reads optional TOTK control socket (127.0.0.1:7777)."""
from __future__ import annotations

import json
import math
import os
import socket
import time
from pathlib import Path
from typing import Any

from save_reader import normalize_layer_name


def _query_control_pos(port: int = 7777, timeout: float = 0.4) -> dict[str, Any] | None:
    try:
        with socket.create_connection(("127.0.0.1", port), timeout=timeout) as s:
            s.settimeout(timeout)
            s.sendall(b"pos\n")
            data = s.recv(4096)
        raw = data.decode("utf-8", "replace").strip()
        if not raw:
            return None
        parsed = json.loads(raw)
        if isinstance(parsed, dict) and parsed.get("ok") is False:
            return None
        return parsed if isinstance(parsed, dict) else None
    except Exception:
        return None


class LiveMemoryReader:
    """POSIX live reader backed by TotK Recomp's local read-only control socket."""

    def __init__(self, game_dir: Path | None = None) -> None:
        self.game_dir = game_dir
        self.live_layout = "linux-control-7777"
        self.control_port = int(os.environ.get("TOTK_CONTROL", "7777") or 7777)
        self._trail: list[dict[str, Any]] = []
        self._last_pos: tuple[float, float, str] | None = None

    def close(self) -> None:
        pass

    def get_session_trail(self) -> list[dict[str, Any]]:
        return list(self._trail)

    def read_live_pose(self) -> dict[str, Any] | None:
        if self.control_port <= 0:
            return None
        res = _query_control_pos(self.control_port)
        if not res:
            return None
        d = res.get("data") if isinstance(res.get("data"), dict) else res
        p = d.get("pos") if isinstance(d.get("pos"), dict) else d
        x, y, z = p.get("x"), p.get("y"), p.get("z")
        if not all(isinstance(v, (int, float)) for v in (x, y, z)):
            return None
        layer = normalize_layer_name(
            d.get("layer") or d.get("map"),
            y=float(y),
        )
        pos = [round(float(x), 2), round(float(y), 2), round(float(z), 2)]
        heading = d.get("heading") or d.get("yaw") or 0.0
        key = (pos[0], pos[2], layer)
        if (
            self._last_pos is None
            or math.hypot(key[0] - self._last_pos[0], key[1] - self._last_pos[1]) >= 4.0
            or key[2] != self._last_pos[2]
        ):
            self._trail.append({"x": pos[0], "y": pos[1], "z": pos[2], "layer": layer, "t": int(time.time())})
            if len(self._trail) > 500:
                self._trail = self._trail[-500:]
            self._last_pos = key
        return {
            "mode": "live",
            "status": "ready",
            "pid": None,
            "player": {"pos": pos, "heading": float(heading), "layer": layer},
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
