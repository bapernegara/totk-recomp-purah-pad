"""POSIX live reader/writer for Purah Pad: uses process_vm_readv/writev when permitted, falling back to TOTK's control socket."""
from __future__ import annotations

import ctypes
import errno
import json
import math
import os
import re
import socket
import threading
import time
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Final, Literal, TypedDict

from live_memory import (
    GAME_ACTOR_NAME,
    GAME_ACTOR_POS,
    GAME_ACTOR_ROT,
    LiveMemoryReader as _BaseLiveMemoryReader,
    detect_main_layout,
)
from save_reader import normalize_layer_name

DEFAULT_CONTROL_PORT: Final[int] = 7777
CONTROL_TIMEOUT_SECONDS: Final[float] = 0.4
MAX_CONTROL_RESPONSE_BYTES: Final[int] = 64 * 1024
TRAIL_MIN_DIST_SQ: Final[float] = 64.0
TRAIL_MAX_POINTS: Final[int] = 4000
TRAIL_TRIM_TO: Final[int] = 3000
DIRECT_RETRY_INTERVAL_SECONDS: Final[float] = 5.0

_CONTROL_INI_RE: Final[re.Pattern[str]] = re.compile(
    r"^\s*control\s*=\s*(\d+)\s*(?:[#;].*)?$", re.MULTILINE
)


class _Iovec(ctypes.Structure):
    _fields_ = [("iov_base", ctypes.c_void_p), ("iov_len", ctypes.c_size_t)]


def _load_libc() -> ctypes.CDLL | None:
    try:
        libc = ctypes.CDLL("libc.so.6", use_errno=True)
        argtypes = [
            ctypes.c_int,
            ctypes.POINTER(_Iovec),
            ctypes.c_ulong,
            ctypes.POINTER(_Iovec),
            ctypes.c_ulong,
            ctypes.c_ulong,
        ]
        read_fn = libc.process_vm_readv
        read_fn.argtypes = argtypes
        read_fn.restype = ctypes.c_ssize_t
        if hasattr(libc, "process_vm_writev"):
            write_fn = libc.process_vm_writev
            write_fn.argtypes = argtypes
            write_fn.restype = ctypes.c_ssize_t
        return libc
    except (OSError, AttributeError):
        return None


_LIBC: Final[ctypes.CDLL | None] = _load_libc()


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
    pid: int | None


class LivePoseReady(TypedDict):
    mode: Literal["live"]
    status: Literal["ready"]
    pid: int | None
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


def find_totk_pid_linux() -> int | None:
    """Find running TotK Recomp Linux process PID (exact executable name 'totk')."""
    proc = Path("/proc")
    if not proc.is_dir():
        return None
    for entry in proc.iterdir():
        if not entry.name.isdigit():
            continue
        try:
            exe = os.readlink(entry / "exe")
            if os.path.basename(exe) == "totk":
                return int(entry.name)
        except OSError:
            try:
                comm = (entry / "comm").read_text(encoding="utf-8", errors="ignore").strip()
                if comm == "totk":
                    return int(entry.name)
            except OSError:
                continue
    return None


def is_pid_alive_linux(pid: int) -> bool:
    if pid <= 0:
        return False
    try:
        os.kill(pid, 0)
        return True
    except ProcessLookupError:
        return False
    except PermissionError:
        return True
    except OSError:
        return False


def read_process_bytes_linux(pid: int, addr: int, size: int) -> tuple[bytes | None, int]:
    """Read memory from a Linux process via process_vm_readv; returns (data, errno)."""
    if _LIBC is None or pid <= 0 or addr < 0x10000 or addr > (1 << 47) or size <= 0:
        return None, errno.EINVAL
    buf = (ctypes.c_ubyte * size)()
    local_iov = _Iovec(ctypes.addressof(buf), size)
    remote_iov = _Iovec(addr, size)
    ctypes.set_errno(0)
    nread = int(
        _LIBC.process_vm_readv(pid, ctypes.byref(local_iov), 1, ctypes.byref(remote_iov), 1, 0)
    )
    if nread != size:
        return None, ctypes.get_errno() or errno.EIO
    return bytes(buf), 0


def write_process_bytes_linux(pid: int, addr: int, data: bytes) -> tuple[bool, int]:
    """Write memory to a Linux process via process_vm_writev; returns (ok, errno)."""
    if (
        _LIBC is None
        or not hasattr(_LIBC, "process_vm_writev")
        or pid <= 0
        or addr < 0x10000
        or addr > (1 << 47)
        or not data
    ):
        return False, errno.EINVAL
    size = len(data)
    buf = (ctypes.c_ubyte * size).from_buffer_copy(data)
    local_iov = _Iovec(ctypes.addressof(buf), size)
    remote_iov = _Iovec(addr, size)
    ctypes.set_errno(0)
    nwritten = int(
        _LIBC.process_vm_writev(pid, ctypes.byref(local_iov), 1, ctypes.byref(remote_iov), 1, 0)
    )
    if nwritten != size:
        return False, ctypes.get_errno() or errno.EIO
    return True, 0


def parse_maps_bss_ranges(maps_text: str, main_base: int, main_size: int) -> list[tuple[int, int]]:
    """Parse /proc/<pid>/maps text for writable candidate .bss ranges of the main module."""
    start_bound = main_base + 0x2000000
    end_bound = main_base + max(main_size, 0x6800000)
    ranges: list[tuple[int, int]] = []
    for line in maps_text.splitlines():
        parts = line.split(None, 2)
        if len(parts) < 2:
            continue
        addr_range, perms = parts[0], parts[1]
        if "r" not in perms or "w" not in perms:
            continue
        try:
            lo_s, hi_s = addr_range.split("-", 1)
            lo = int(lo_s, 16)
            hi = int(hi_s, 16)
        except ValueError:
            continue
        if hi <= start_bound or lo >= end_bound:
            continue
        clamped_lo = max(lo, start_bound)
        clamped_hi = min(hi, end_bound)
        size = clamped_hi - clamped_lo
        if 0 < size <= 0x2000000:
            ranges.append((clamped_lo, size))
    return ranges


def iter_bss_ranges_linux(pid: int, main_base: int, main_size: int) -> list[tuple[int, int]]:
    try:
        maps_text = Path(f"/proc/{pid}/maps").read_text(encoding="utf-8", errors="ignore")
    except OSError:
        return []
    return parse_maps_bss_ranges(maps_text, main_base, main_size)


def can_read_process_memory_linux(pid: int, probe_addr: int) -> bool:
    """Return True if process_vm_readv is permitted for pid."""
    if _LIBC is None or pid <= 0:
        return False
    _, err = read_process_bytes_linux(pid, probe_addr, 1)
    if err == 0:
        return True
    # EFAULT means ptrace/VM read access succeeded in principle, only address wasn't mapped.
    if err in (errno.EPERM, errno.EACCES, errno.ENOSYS, errno.ESRCH, errno.EIO):
        return False
    return True


def _direct_memory_enabled() -> bool:
    raw = os.environ.get("TOTK_LINUX_MEMORY", "1").strip().lower()
    return raw not in ("0", "false", "no", "off")


class _DirectLinuxMemoryReader(_BaseLiveMemoryReader):
    """Read-only Linux process_vm_readv backend reusing live_memory's full game parsers."""

    def __init__(self, game_dir: Path | None = None) -> None:
        super().__init__(game_dir)
        self._last_probe_ts: float = 0.0
        self._denied_pid: int | None = None

    def close(self) -> None:
        with self._lock:
            self.handle = None
            self.pid = None
            self.can_write = False
            self.bss_start = 0
            self.bss_end = 0
            self.main_size = 0
            self.gdm_slot = None
            self.pouch_slot = None
            self.scene_slot = None
            self.actor_offsets = (GAME_ACTOR_NAME, GAME_ACTOR_POS, GAME_ACTOR_ROT)
            self.live_layout = "unknown"
            self.guard_ok = 0
            self._last_gdm_scan_ts = 0.0
            self._last_scene_scan_ts = 0.0
            self._table_cache.clear()

    def _ensure_connected(self) -> bool:
        if not _direct_memory_enabled() or _LIBC is None:
            return False
        if self.pid and is_pid_alive_linux(self.pid):
            return True
        if self.pid:
            self.close()

        now = time.monotonic()
        if self._denied_pid is not None and (now - self._last_probe_ts) < DIRECT_RETRY_INTERVAL_SECONDS:
            return False

        pid = find_totk_pid_linux()
        if not pid:
            self._denied_pid = None
            return False

        main_base, bss_start, bss_end, main_size = detect_main_layout(self.game_dir)
        self._last_probe_ts = now
        if not can_read_process_memory_linux(pid, main_base):
            self._denied_pid = pid
            return False

        self._denied_pid = None
        self.pid = pid
        self.handle = pid
        self.can_write = _LIBC is not None and hasattr(_LIBC, "process_vm_writev")
        self.main_base = main_base
        self.bss_start = bss_start
        self.bss_end = bss_end
        self.main_size = main_size
        self.gdm_slot = None
        self.pouch_slot = None
        self.scene_slot = None
        self.actor_offsets = (GAME_ACTOR_NAME, GAME_ACTOR_POS, GAME_ACTOR_ROT)
        self.live_layout = "linux-proc"
        self.guard_ok = 0
        self._last_gdm_scan_ts = 0.0
        self._last_scene_scan_ts = 0.0
        self._table_cache.clear()
        return True

    def read_bytes(self, addr: int, size: int) -> bytes | None:
        if not self.pid:
            return None
        data, err = read_process_bytes_linux(self.pid, addr, size)
        if data is not None:
            return data
        if err in (errno.EPERM, errno.EACCES, errno.ESRCH):
            self._denied_pid = self.pid if err != errno.ESRCH else None
            self._last_probe_ts = time.monotonic()
            self.close()
        return None

    def _write_bytes(self, addr: int, data: bytes) -> bool:
        if not self.pid or not self.can_write:
            return False
        ok, err = write_process_bytes_linux(self.pid, addr, data)
        if ok:
            return True
        if err in (errno.EPERM, errno.EACCES):
            self.can_write = False
        elif err == errno.ESRCH:
            self.close()
        return False

    def _iter_bss_ranges(self) -> list[tuple[int, int]]:
        if self.bss_end > self.bss_start:
            return [(self.main_base + self.bss_start, self.bss_end - self.bss_start)]
        if not self.pid:
            return []
        return iter_bss_ranges_linux(self.pid, self.main_base, self.main_size)


class ControlSocketReader:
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
        if pose.x != 0.0 or pose.y != 0.0 or pose.z != 0.0:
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


class LiveMemoryReader:
    """Unified POSIX reader: tries direct process_vm_readv first, falls back to control socket."""

    def __init__(self, game_dir: Path | None = None) -> None:
        self.game_dir = game_dir
        self._direct = _DirectLinuxMemoryReader(game_dir)
        self._socket = ControlSocketReader(game_dir)
        self.control_port = self._socket.control_port
        self.pid: int | None = None
        self.live_layout: str = self._socket.live_layout

    def close(self) -> None:
        self._direct.close()
        self._socket.close()
        self.pid = None

    def _append_trail_point(self, x: float, z: float, layer: str) -> None:
        self._socket._append_trail_point(x, z, layer)

    def get_session_trail(self) -> list[Any]:
        direct_trail = self._direct.get_session_trail()
        if direct_trail:
            return direct_trail
        return self._socket.get_session_trail()

    def read_live_pose(self) -> dict[str, Any] | None:
        if _direct_memory_enabled() and self._direct._ensure_connected():
            pose = self._direct.read_live_pose()
            if pose is not None:
                self.pid = self._direct.pid
                layout = self._direct.live_layout
                self.live_layout = f"linux-proc-{layout}" if layout and not layout.startswith("linux-") else (layout or "linux-proc")
                return pose
        self.pid = None
        self.live_layout = self._socket.live_layout
        return self._socket.read_live_pose()

    def read_full_snapshot(self, *args: Any, **kwargs: Any) -> dict[str, Any] | None:
        if _direct_memory_enabled() and self._direct._ensure_connected():
            return self._direct.read_full_snapshot(*args, **kwargs)
        return None

    def set_game_pin(self, *args: Any, **kwargs: Any) -> dict[str, Any]:
        if _direct_memory_enabled() and self._direct._ensure_connected():
            return self._direct.set_game_pin(*args, **kwargs)
        raise RuntimeError("Pin editing on Linux requires direct memory access (start with --launch).")

    def remove_game_pin(self, *args: Any, **kwargs: Any) -> dict[str, Any]:
        if _direct_memory_enabled() and self._direct._ensure_connected():
            return self._direct.remove_game_pin(*args, **kwargs)
        raise RuntimeError("Pin editing on Linux requires direct memory access (start with --launch).")

    def add_game_stamp(self, *args: Any, **kwargs: Any) -> dict[str, Any]:
        if _direct_memory_enabled() and self._direct._ensure_connected():
            return self._direct.add_game_stamp(*args, **kwargs)
        raise RuntimeError("Stamp editing on Linux requires direct memory access (start with --launch).")

    def remove_game_stamp(self, *args: Any, **kwargs: Any) -> dict[str, Any]:
        if _direct_memory_enabled() and self._direct._ensure_connected():
            return self._direct.remove_game_stamp(*args, **kwargs)
        raise RuntimeError("Stamp editing on Linux requires direct memory access (start with --launch).")
