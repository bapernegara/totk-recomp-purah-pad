from __future__ import annotations

import ctypes
import errno
import os
import socket
import tempfile
import threading
import unittest
from pathlib import Path
from unittest import mock

import linux_memory


class _MiniSocket:
    def __init__(self, chunks: list[bytes]) -> None:
        self._chunks = list(chunks)

    def recv(self, _bufsize: int) -> bytes:
        return self._chunks.pop(0) if self._chunks else b""


class TestLinuxMemoryParsing(unittest.TestCase):
    def test_parse_port_bounds(self) -> None:
        self.assertEqual(linux_memory._parse_port("0"), 0)
        self.assertEqual(linux_memory._parse_port("7777"), 7777)
        self.assertEqual(linux_memory._parse_port("65535"), 65535)
        self.assertIsNone(linux_memory._parse_port("-1"))
        self.assertIsNone(linux_memory._parse_port("65536"))
        self.assertIsNone(linux_memory._parse_port("abc"))

    def test_as_finite_float_rejects_bool_and_non_finite(self) -> None:
        self.assertIsNone(linux_memory._as_finite_float(True))
        self.assertIsNone(linux_memory._as_finite_float(False))
        self.assertIsNone(linux_memory._as_finite_float(float("nan")))
        self.assertIsNone(linux_memory._as_finite_float(float("inf")))
        self.assertIsNone(linux_memory._as_finite_float("12.3"))
        self.assertEqual(linux_memory._as_finite_float(12), 12.0)
        self.assertEqual(linux_memory._as_finite_float(-3.5), -3.5)

    def test_read_control_port_env_and_ini(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            game_dir = Path(tmp)
            (game_dir / "totk.ini").write_text("control = 8888 # local\n", encoding="utf-8")
            with mock.patch.dict(os.environ, {}, clear=True):
                self.assertEqual(linux_memory._read_control_port(game_dir), 8888)
            with mock.patch.dict(os.environ, {"TOTK_CONTROL": "99999"}, clear=True):
                self.assertEqual(linux_memory._read_control_port(game_dir), 8888)
            with mock.patch.dict(os.environ, {"TOTK_CONTROL": "0"}, clear=True):
                self.assertEqual(linux_memory._read_control_port(game_dir), 0)

    def test_recv_line_respects_max_bytes(self) -> None:
        sock = _MiniSocket([b'{"ok":true,', b'"x":1}\nignored'])
        self.assertEqual(linux_memory._recv_line(sock, max_bytes=64), b'{"ok":true,"x":1}')  # type: ignore[arg-type]

        oversized = _MiniSocket([b"a" * 50, b"b" * 50])
        self.assertIsNone(linux_memory._recv_line(oversized, max_bytes=64))  # type: ignore[arg-type]

        exact_limit_with_nl = _MiniSocket([b"a" * 10 + b"\n"])
        self.assertEqual(linux_memory._recv_line(exact_limit_with_nl, max_bytes=10), b"a" * 10)  # type: ignore[arg-type]

    def test_parse_pose_response_sky_and_invalid_types(self) -> None:
        pose = linux_memory._parse_pose_response(
            {"ok": True, "data": {"x": 487.964, "y": 1522.781, "z": 1306.304, "heading": -10.25}}
        )
        self.assertIsNotNone(pose)
        assert pose is not None
        self.assertEqual((pose.x, pose.y, pose.z), (487.96, 1522.78, 1306.3))
        self.assertEqual(pose.layer, "sky")
        self.assertEqual(pose.heading, 349.8)

        self.assertIsNone(
            linux_memory._parse_pose_response({"data": {"x": True, "y": 10.0, "z": 20.0}})
        )
        non_bool_heading = linux_memory._parse_pose_response(
            {"data": {"x": 1.0, "y": -300.0, "z": 2.0, "heading": False, "layer": 123}}
        )
        assert non_bool_heading is not None
        self.assertEqual(non_bool_heading.layer, "depths")
        self.assertIsNone(non_bool_heading.heading)


class TestLiveMemoryReader(unittest.TestCase):
    def test_trail_returns_copies_and_respects_spacing(self) -> None:
        reader = linux_memory.LiveMemoryReader()
        reader._append_trail_point(10.0, 20.0, "surface")
        reader._append_trail_point(13.0, 22.0, "surface")  # < 8.0 units
        reader._append_trail_point(20.0, 20.0, "surface")  # >= 8.0 units
        reader._append_trail_point(20.0, 20.0, "depths")   # layer change
        trail = reader.get_session_trail()
        self.assertEqual(
            trail,
            [
                {"x": 10.0, "z": 20.0, "layer": "surface"},
                {"x": 20.0, "z": 20.0, "layer": "surface"},
                {"x": 20.0, "z": 20.0, "layer": "depths"},
            ],
        )
        trail[0]["x"] = -999.0
        self.assertEqual(reader.get_session_trail()[0]["x"], 10.0)

    def test_read_live_pose_title_and_ready_over_socket(self) -> None:
        responses = [
            b'{"ok":false,"error":"not in world"}\n',
            b'{"ok":true,"data":{"in_world":false}}\n',
            b'{"ok":true,"data":{"x":0.0,"y":0.0,"z":0.0}}\n',
            b'{"ok":true,"data":{"x":100.0,"y":1200.0,"z":200.0,"heading":274.24}}\n',
        ]
        server = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        server.bind(("127.0.0.1", 0))
        port = server.getsockname()[1]
        server.listen(5)

        def serve() -> None:
            for payload in responses:
                conn, _ = server.accept()
                with conn:
                    conn.recv(1024)
                    conn.sendall(payload)
            server.close()

        thread = threading.Thread(target=serve, daemon=True)
        thread.start()
        with mock.patch.dict(os.environ, {"TOTK_CONTROL": str(port), "TOTK_LINUX_MEMORY": "0"}, clear=True):
            reader = linux_memory.LiveMemoryReader()
            self.assertEqual(
                reader.read_live_pose(),
                {"mode": "live", "status": "title", "pid": None},
            )
            self.assertIsNotNone(reader.read_live_pose())
            self.assertEqual(reader.get_session_trail(), [])
            self.assertEqual(
                reader.read_live_pose(),
                {
                    "mode": "live",
                    "status": "ready",
                    "pid": None,
                    "player": {"pos": [100.0, 1200.0, 200.0], "heading": 274.2, "layer": "sky"},
                    "map": None,
                    "pauseMenu": False,
                },
            )
            self.assertEqual(
                reader.get_session_trail(),
                [{"x": 100.0, "z": 200.0, "layer": "sky"}],
            )
        thread.join(timeout=2.0)

    def test_disabled_port_skips_socket(self) -> None:
        with mock.patch.dict(os.environ, {"TOTK_CONTROL": "0", "TOTK_LINUX_MEMORY": "0"}, clear=True):
            reader = linux_memory.LiveMemoryReader()
            self.assertEqual(reader.live_layout, "linux-disabled")
            self.assertIsNone(reader.read_live_pose())


class TestDirectLinuxMemory(unittest.TestCase):
    def test_parse_maps_bss_ranges_filters_and_clamps(self) -> None:
        main_base = 0x7000000000
        maps = "\n".join(
            [
                "7000000000-7002000000 r-xp 00000000 00:00 0 [text]",
                "7001f00000-7002500000 rw-p 00000000 00:00 0 [straddle]",
                "7003000000-7004000000 r--p 00000000 00:00 0 [readonly]",
                "7003500000-7003b00000 rw-p 00000000 00:00 0 [bss]",
                "7004000000-7007000000 rw-p 00000000 00:00 0 [oversized]",
                "7f00000000-7f00100000 rw-p 00000000 00:00 0 [other]",
            ]
        )
        ranges = linux_memory.parse_maps_bss_ranges(maps, main_base, 0x6800000)
        self.assertEqual(
            ranges,
            [
                (main_base + 0x2000000, 0x500000),
                (main_base + 0x3500000, 0x600000),
            ],
        )

    def test_read_process_bytes_self(self) -> None:
        payload = b"PurahPadLinuxMem"
        buf = ctypes.create_string_buffer(payload)
        data, err = linux_memory.read_process_bytes_linux(os.getpid(), ctypes.addressof(buf), len(payload))
        self.assertEqual(err, 0)
        self.assertEqual(data, payload)
        self.assertTrue(linux_memory.can_read_process_memory_linux(os.getpid(), ctypes.addressof(buf)))

    def test_can_read_process_memory_handles_eperm(self) -> None:
        with mock.patch.object(linux_memory, "read_process_bytes_linux", return_value=(None, errno.EPERM)):
            self.assertFalse(linux_memory.can_read_process_memory_linux(12345, 0x7000000000))
        with mock.patch.object(linux_memory, "read_process_bytes_linux", return_value=(None, errno.EFAULT)):
            self.assertTrue(linux_memory.can_read_process_memory_linux(12345, 0x7000000000))

    def test_direct_reader_falls_back_when_eperm(self) -> None:
        with (
            mock.patch.dict(os.environ, {"TOTK_CONTROL": "0", "TOTK_LINUX_MEMORY": "1"}, clear=True),
            mock.patch.object(linux_memory, "find_totk_pid_linux", return_value=12345),
            mock.patch.object(linux_memory, "can_read_process_memory_linux", return_value=False),
        ):
            reader = linux_memory.LiveMemoryReader()
            self.assertIsNone(reader.read_live_pose())
            self.assertIsNone(reader.pid)
            self.assertEqual(reader.live_layout, "linux-disabled")

    def test_write_process_bytes_self(self) -> None:
        buf = ctypes.create_string_buffer(b"0123456789abcdef")
        addr = ctypes.addressof(buf)
        ok, err = linux_memory.write_process_bytes_linux(os.getpid(), addr, b"PurahPadWriteOK!")
        self.assertTrue(ok)
        self.assertEqual(err, 0)
        self.assertEqual(buf.raw[:16], b"PurahPadWriteOK!")

    def test_write_bytes_disables_can_write_on_eperm(self) -> None:
        direct = linux_memory._DirectLinuxMemoryReader()
        direct.pid = 12345
        direct.can_write = True
        with mock.patch.object(linux_memory, "write_process_bytes_linux", return_value=(False, errno.EPERM)):
            self.assertFalse(direct._write_bytes(0x7000000000, b"\x01\x02\x03\x04"))
        self.assertFalse(direct.can_write)

    def test_live_reader_delegates_pin_and_stamp_writes(self) -> None:
        reader = linux_memory.LiveMemoryReader()
        with mock.patch.dict(os.environ, {"TOTK_LINUX_MEMORY": "0"}, clear=True):
            with self.assertRaises(RuntimeError):
                reader.set_game_pin("Blue", 1.0, 2.0, "surface")
        with (
            mock.patch.dict(os.environ, {"TOTK_LINUX_MEMORY": "1"}, clear=True),
            mock.patch.object(reader._direct, "_ensure_connected", return_value=True),
            mock.patch.object(reader._direct, "set_game_pin", return_value={"slot": 0, "type": "Blue"}) as m_pin,
            mock.patch.object(reader._direct, "remove_game_pin", return_value={"slot": 0, "removed": True}) as m_rpin,
            mock.patch.object(reader._direct, "add_game_stamp", return_value={"slot": 1, "type": "Star"}) as m_st,
            mock.patch.object(reader._direct, "remove_game_stamp", return_value={"slot": 1, "removed": True}) as m_rst,
        ):
            self.assertEqual(reader.set_game_pin("Blue", 1.0, 2.0, "surface")["slot"], 0)
            self.assertEqual(reader.remove_game_pin(0)["removed"], True)
            self.assertEqual(reader.add_game_stamp("Star", 3.0, 4.0, "surface")["slot"], 1)
            self.assertEqual(reader.remove_game_stamp(1)["removed"], True)
            m_pin.assert_called_once()
            m_rpin.assert_called_once_with(0)
            m_st.assert_called_once()
            m_rst.assert_called_once_with(1)


if __name__ == "__main__":
    unittest.main()
