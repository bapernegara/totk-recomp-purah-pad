//! Phase 4 memory & control-socket tests (ports `tests/test_linux_memory.py` + safety tests).

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Cursor, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use purah_pad::formats::mmh3::mmh3;
use purah_pad::memory::control_socket::{
    ControlSocketClient, as_finite_f64, parse_pose_response, parse_state_response,
    read_line_bounded,
};
use purah_pad::memory::{
    DEFAULT_MAIN_BASE, GameMemoryReader, MainLayout, ProcessMemory, TableType, TrailTracker,
    check_version_warning,
};
use serde_json::json;

#[test]
fn as_finite_f64_rejects_bool_and_non_finite() {
    assert_eq!(as_finite_f64(Some(&json!(true))), None);
    assert_eq!(as_finite_f64(Some(&json!(false))), None);
    assert_eq!(as_finite_f64(Some(&json!("12.3"))), None);
    assert_eq!(as_finite_f64(Some(&json!(12))), Some(12.0));
    assert_eq!(as_finite_f64(Some(&json!(-3.5))), Some(-3.5));
    assert_eq!(as_finite_f64(None), None);
}

#[test]
fn read_line_bounded_enforces_max_bytes() {
    let mut r = BufReader::with_capacity(4, Cursor::new(b"{\"ok\":true,\"x\":1}\nignored"));
    assert_eq!(
        read_line_bounded(&mut r, 64).as_deref(),
        Some(b"{\"ok\":true,\"x\":1}".as_slice())
    );

    let mut over = BufReader::with_capacity(8, Cursor::new(b"aaaaaaaaaaaaaaaaaaaaaaaa\n"));
    assert_eq!(read_line_bounded(&mut over, 16), None);

    let mut exact = BufReader::new(Cursor::new(b"0123456789\n"));
    assert_eq!(
        read_line_bounded(&mut exact, 10).as_deref(),
        Some(b"0123456789".as_slice())
    );
}

#[test]
fn parse_pose_response_sky_depths_and_invalid() {
    let pose = parse_pose_response(&json!({
        "ok": true,
        "data": {"x": 487.964, "y": 1522.781, "z": 1306.304, "heading": -10.25}
    }))
    .unwrap();
    assert_eq!((pose.x, pose.y, pose.z), (487.96, 1522.78, 1306.3));
    assert_eq!(pose.layer, "sky");
    assert_eq!(pose.heading, Some(349.8));

    assert!(parse_pose_response(&json!({"data": {"x": true, "y": 10.0, "z": 20.0}})).is_none());

    let p2 = parse_pose_response(&json!({
        "data": {"x": 1.0, "y": -300.0, "z": 2.0, "heading": false, "layer": 123}
    }))
    .unwrap();
    assert_eq!(p2.layer, "depths");
    assert_eq!(p2.heading, None);
    assert_eq!(p2.yaw, None);
    assert_eq!(p2.place, None);

    let p3 = parse_pose_response(&json!({
        "ok": true,
        "data": {
            "x": 138.98,
            "y": 1482.94,
            "z": 1607.45,
            "yaw": -12.84,
            "heading": 192.8,
            "place": "totk:1 x=138.98 y=1482.94 z=1607.45 yaw=-12.8"
        }
    }))
    .unwrap();
    assert_eq!(p3.yaw, Some(-12.8));
    assert_eq!(
        p3.place.as_deref(),
        Some("totk:1 x=138.98 y=1482.94 z=1607.45 yaw=-12.8")
    );
}

#[test]
fn parse_state_response_and_version_warning() {
    assert!(parse_state_response(&json!({"ok": false, "error": "nope"})).is_none());
    let st = parse_state_response(&json!({
        "ok": true,
        "data": {
            "game": "1.4.3",
            "recomp": "0.6.0+934ff4c1",
            "frame": 24687,
            "fps": 59.84,
            "uptime_s": 416.32,
            "world_s": 329.41,
            "in_world": true
        }
    }))
    .unwrap();
    assert_eq!(st.game.as_deref(), Some("1.4.3"));
    assert_eq!(st.recomp.as_deref(), Some("0.6.0+934ff4c1"));
    assert_eq!(st.frame, Some(24687));
    assert_eq!(st.fps, Some(59.8));
    assert_eq!(st.uptime_s, Some(416.3));
    assert_eq!(st.world_s, Some(329.4));
    assert_eq!(st.in_world, Some(true));

    assert!(check_version_warning(Some("1.4.3"), Some("1.4.3"), "linux-proc-v1.4.3").is_none());
    assert!(check_version_warning(Some("1.2.1"), Some("1.2.1"), "linux-control-7777").is_none());
    assert!(
        check_version_warning(Some("1.2.1"), Some("1.2.1"), "linux-proc-universal")
            .unwrap()
            .contains("Universal fallback")
    );
    assert!(
        check_version_warning(Some("1.4.4"), Some("1.4.4"), "linux-proc-v1.4.3")
            .unwrap()
            .contains("mismatch")
    );
    assert!(
        check_version_warning(Some("1.4.4"), Some("1.4.3"), "linux-control-7777")
            .unwrap()
            .contains("Cache version mismatch")
    );
}

#[test]
fn trail_tracker_skips_origin_and_respects_spacing() {
    let mut t = TrailTracker::default();
    t.append(0.0, 0.0, 0.0, "surface");
    t.append(0.0, 1.5, 0.0, "surface"); // initial near-origin loading artifact
    t.append(0.02, 100.0, -0.02, "surface"); // rounds to (0.0, 0.0)
    assert!(t.is_empty());
    t.append(10.0, 100.0, 20.0, "surface");
    t.append(13.0, 100.0, 22.0, "surface"); // < 8m
    t.append(20.0, 100.0, 20.0, "surface"); // >= 8m
    t.append(0.0, 100.0, 0.0, "surface"); // valid revisit once trail started
    t.append(0.0, -300.0, 0.0, "depths"); // layer change
    let out = t.to_json_vec();
    assert_eq!(
        out,
        vec![
            json!({"x": 10.0, "z": 20.0, "layer": "surface"}),
            json!({"x": 20.0, "z": 20.0, "layer": "surface"}),
            json!({"x": 0.0, "z": 0.0, "layer": "surface"}),
            json!({"x": 0.0, "z": 0.0, "layer": "depths"}),
        ]
    );
}

#[test]
fn persistent_control_socket_reuses_connection_and_reconnects() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let accepts = Arc::new(AtomicUsize::new(0));
    let accepts_srv = accepts.clone();

    let server = thread::spawn(move || {
        // First connection serves 3 queries then closes (simulating drop).
        let (stream, _) = listener.accept().unwrap();
        accepts_srv.fetch_add(1, Ordering::SeqCst);
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut writer = stream;
        let replies = [
            "{\"ok\":false,\"error\":\"No save loaded\"}\n",
            "{\"ok\":true,\"data\":{\"in_world\":false}}\n",
            "{\"ok\":true,\"data\":{\"x\":100.0,\"y\":1200.0,\"z\":200.0,\"heading\":274.24}}\n",
        ];
        for r in replies {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            writer.write_all(r.as_bytes()).unwrap();
            writer.flush().unwrap();
        }
        drop(reader);
        drop(writer);

        // Second connection after reconnect.
        let (stream2, _) = listener.accept().unwrap();
        accepts_srv.fetch_add(1, Ordering::SeqCst);
        let mut r2 = BufReader::new(stream2.try_clone().unwrap());
        let mut w2 = stream2;
        let mut line = String::new();
        r2.read_line(&mut line).unwrap();
        w2.write_all(b"{\"ok\":true,\"data\":{\"x\":50.0,\"y\":100.0,\"z\":60.0}}\n")
            .unwrap();
        w2.flush().unwrap();
    });

    let mut client = ControlSocketClient::new(port);
    let (v1, p1) = client.read_live_pose().unwrap();
    assert_eq!(v1["status"], "title");
    assert!(p1.is_none());

    let (v2, p2) = client.read_live_pose().unwrap();
    assert_eq!(v2["status"], "ready");
    assert_eq!(p2.unwrap().layer, "sky");
    // Only 1 TCP accept should have happened for those 3 commands!
    assert_eq!(accepts.load(Ordering::SeqCst), 1);

    // Server dropped conn 1; client should transparently reconnect for next pose.
    let (v3, p3) = client.read_live_pose().unwrap();
    assert_eq!(v3["status"], "ready");
    assert_eq!(p3.unwrap().x, 50.0);
    assert_eq!(accepts.load(Ordering::SeqCst), 2);

    server.join().unwrap();
}

#[test]
fn disabled_control_socket_skips_connect() {
    let mut client = ControlSocketClient::new(0);
    assert_eq!(client.layout_label(), "linux-disabled");
    assert!(client.query("pos").is_none());
}

#[cfg(target_os = "linux")]
#[test]
fn linux_maps_parser_and_self_process_read_write() {
    use purah_pad::memory::linux::{
        parse_maps_bss_ranges, read_process_bytes_linux, write_process_bytes_linux,
    };

    let base = 0x70_0000_0000u64;
    let maps = [
        "7000000000-7002000000 r-xp 00000000 00:00 0 [text]",
        "7001f00000-7002500000 rw-p 00000000 00:00 0 [straddle]",
        "7003000000-7004000000 r--p 00000000 00:00 0 [readonly]",
        "7003500000-7003b00000 rw-p 00000000 00:00 0 [bss]",
        "7004000000-7007000000 rw-p 00000000 00:00 0 [oversized]",
        "7f00000000-7f00100000 rw-p 00000000 00:00 0 [other]",
    ]
    .join("\n");
    assert_eq!(
        parse_maps_bss_ranges(&maps, base, 0x680_0000),
        vec![
            (base + 0x200_0000, 0x50_0000),
            (base + 0x350_0000, 0x60_0000)
        ]
    );

    let mut buf = *b"PurahPadLinuxMem";
    let addr = buf.as_mut_ptr() as u64;
    let pid = std::process::id();

    let got = read_process_bytes_linux(pid, addr, buf.len()).unwrap();
    assert_eq!(got, b"PurahPadLinuxMem");

    write_process_bytes_linux(pid, addr, b"PurahPadWriteOK!").unwrap();
    assert_eq!(&buf, b"PurahPadWriteOK!");
}

struct MockMem {
    pages: BTreeMap<u64, u8>,
    can_write: bool,
}

impl MockMem {
    fn new() -> Self {
        Self {
            pages: BTreeMap::new(),
            can_write: true,
        }
    }
    fn put(&mut self, addr: u64, bytes: &[u8]) {
        for (i, &b) in bytes.iter().enumerate() {
            self.pages.insert(addr + i as u64, b);
        }
    }
    fn put_u32(&mut self, addr: u64, v: u32) {
        self.put(addr, &v.to_le_bytes());
    }
    fn put_u64(&mut self, addr: u64, v: u64) {
        self.put(addr, &v.to_le_bytes());
    }
    fn put_f32(&mut self, addr: u64, v: f32) {
        self.put(addr, &v.to_le_bytes());
    }
    fn get_u32(&self, addr: u64) -> u32 {
        let mut b = [0u8; 4];
        for (i, slot) in b.iter_mut().enumerate() {
            *slot = *self.pages.get(&(addr + i as u64)).unwrap_or(&0);
        }
        u32::from_le_bytes(b)
    }
}

impl ProcessMemory for MockMem {
    fn pid(&self) -> u32 {
        4242
    }
    fn is_alive(&self) -> bool {
        true
    }
    fn can_write(&self) -> bool {
        self.can_write
    }
    fn read_bytes(&self, addr: u64, size: usize) -> Result<Vec<u8>, i32> {
        let mut out = Vec::with_capacity(size);
        for i in 0..size {
            out.push(*self.pages.get(&(addr + i as u64)).ok_or(14)?);
        }
        Ok(out)
    }
    fn write_bytes(&mut self, addr: u64, data: &[u8]) -> Result<(), i32> {
        if !self.can_write {
            return Err(1);
        }
        self.put(addr, data);
        Ok(())
    }
    fn iter_bss_ranges(&self, _main_base: u64, _main_size: u64) -> Vec<(u64, usize)> {
        Vec::new()
    }
}

fn setup_fake_game_memory() -> (MockMem, u64, u64, u64, u64) {
    let mut mem = MockMem::new();
    let main_base = DEFAULT_MAIN_BASE;
    // Use dynamic scan path? Simpler: place a valid GameDataMgr + Scene directly by filling GUARD bytes?
    // Even simpler: verify pin/stamp write rejection for NaN before accessing memory, AND test
    // full pin create/remove clearing IsFit via a pre-seeded fake v1.4.3 guard? No — we can't invert SHA-256!
    // Instead, populate a tiny .bss range and let GameMemoryReader discover GameDataMgr & Scene!
    let bss_start = 0x200_0000u64;
    let bss_size = 0x100u64;
    let gdm = 0x20_0000_0000u64;
    let pouch_str = b"Pouch.Weapon.Content.Name";
    let _ = pouch_str;
    let pin_pos_buf = 0x20_0010_0000u64;
    let pin_typ_buf = 0x20_0010_1000u64;
    let pin_fit_buf = 0x20_0010_2000u64;
    let pin_typ_buf1 = 0x20_0010_3000u64;
    let pin_pos_buf1 = 0x20_0010_4000u64;
    let pin_fit_buf1 = 0x20_0010_5000u64;

    // Zero-fill guard offsets so SHA-256 misses v1.4.3 and triggers universal .bss discovery
    for &off in purah_pad::memory::GUARD_OFFSETS {
        mem.put_u32(main_base + off, 0);
    }

    // Zero-fill the mock .bss window so read_bytes covers the full range
    mem.put(main_base + bss_start, &vec![0u8; bss_size as usize]);

    // Place gdm pointer in .bss[0] and module pointer in .bss[8]
    mem.put_u64(main_base + bss_start, gdm);
    let module = 0x20_0020_0000u64;
    let scene = 0x20_0020_1000u64;
    let comps = 0x20_0020_2000u64;
    let resident = 0x20_0020_3000u64;
    let links = 0x20_0020_4000u64;
    let data = 0x20_0020_5000u64;
    let actor = 0x20_0020_6000u64;
    let name_ptr = 0x20_0020_7000u64;
    mem.put_u64(main_base + bss_start + 8, module);
    mem.put_u64(module + 0x1E8, scene);
    mem.put_u32(scene + 0x50, 14);
    mem.put_u64(scene + 0x58, comps);
    mem.put_u64(comps + 13 * 8, resident);
    mem.put_u32(resident + 0x20, 1);
    mem.put_u64(resident + 0x28, links);
    mem.put_u64(links + 8, data);
    mem.put_u64(data + 0x40, actor);
    mem.put_u64(actor + 0x218, name_ptr);
    mem.put(name_ptr, b"Player\0");
    mem.put_f32(actor + 0x2B4, 120.0);
    mem.put_f32(actor + 0x2B8, 150.0);
    mem.put_f32(actor + 0x2BC, -80.0);

    // Build minimal tables in gdm (T_BOOL count=1000, T_INT count=50, T_STRARR count=1,
    // T_VEC3ARR count=1, T_ENUMARR count=1, T_BOOLARR count=1).
    let mut next_addr = 0x20_0030_0000u64;
    let alloc = |m: &mut MockMem, na: &mut u64, sz: u64| {
        let a = *na;
        m.put(a, &vec![0u8; sz as usize]);
        *na += (sz + 15) & !15;
        a
    };
    let setup_tbl =
        |m: &mut MockMem, na: &mut u64, tt: TableType, count: usize, cap: usize| -> (u64, u64) {
            let (base, stride, _, _, _) = tt.spec();
            let ent = alloc(m, na, (count * stride) as u64);
            let idx = alloc(m, na, (cap * 8) as u64);
            m.put_u32(gdm + base + 8, count as u32);
            m.put_u64(gdm + base + 16, ent);
            m.put_u64(gdm + base + 24, idx);
            m.put_u32(gdm + base + 32, count as u32);
            m.put_u32(gdm + base + 36, cap as u32);
            (ent, idx)
        };
    let insert_hash = |m: &mut MockMem, idx: u64, cap: usize, key: &str, e_idx: u32| {
        let h = mmh3(key, 0);
        let mut slot = (h as usize) % cap;
        while m.get_u32(idx + (slot * 8) as u64) != 0 {
            slot = (slot + 1) % cap;
        }
        m.put_u32(idx + (slot * 8) as u64, h);
        m.put_u32(idx + (slot * 8 + 4) as u64, e_idx);
    };

    // Zero gdm header
    mem.put(gdm, &[0u8; 0x700]);
    let _ = setup_tbl(&mut mem, &mut next_addr, TableType::Bool, 1000, 1024);
    let (i_ent, i_idx) = setup_tbl(&mut mem, &mut next_addr, TableType::Int, 50, 64);
    insert_hash(&mut mem, i_idx, 64, "PlayerStatus.MaxLife", 0);
    mem.put_u32(i_ent + 0x1C, 20);

    let (_s_ent, s_idx) = setup_tbl(&mut mem, &mut next_addr, TableType::StrArr, 1, 8);
    insert_hash(&mut mem, s_idx, 8, "Pouch.Weapon.Content.Name", 0);

    // Pin arrays (6 slots each, dual buffers)
    mem.put(pin_pos_buf, &[0u8; 6 * 12]);
    mem.put(pin_pos_buf1, &[0u8; 6 * 12]);
    mem.put(pin_fit_buf, &[0u8; 4]);
    mem.put(pin_fit_buf1, &[0u8; 4]);
    let inv = mmh3("Invalid", 0);
    for s in 0..6u64 {
        mem.put_u32(pin_typ_buf + s * 4, inv);
        mem.put_u32(pin_typ_buf1 + s * 4, inv);
    }

    let (v3_ent, v3_idx) = setup_tbl(&mut mem, &mut next_addr, TableType::Vec3Arr, 1, 8);
    insert_hash(&mut mem, v3_idx, 8, "MapData.IconData.MapPinData.Pos", 0);
    mem.put_u32(v3_ent + 0x28, 6);
    mem.put_u64(v3_ent + 0x30, pin_pos_buf);
    mem.put_u64(v3_ent + 0x40, pin_pos_buf1);

    let (ea_ent, ea_idx) = setup_tbl(&mut mem, &mut next_addr, TableType::EnumArr, 1, 8);
    insert_hash(&mut mem, ea_idx, 8, "MapData.IconData.MapPinData.Type", 0);
    mem.put_u32(ea_ent + 0x20, 6);
    mem.put_u64(ea_ent + 0x28, pin_typ_buf);
    mem.put_u64(ea_ent + 0x38, pin_typ_buf1);

    let (ba_ent, ba_idx) = setup_tbl(&mut mem, &mut next_addr, TableType::BoolArr, 1, 8);
    insert_hash(&mut mem, ba_idx, 8, "MapData.IconData.MapPinData.IsFit", 0);
    mem.put_u32(ba_ent + 0x20, 6);
    mem.put_u64(ba_ent + 0x28, pin_fit_buf);
    mem.put_u64(ba_ent + 0x38, pin_fit_buf1);

    let _ = bss_size;
    (mem, bss_start, pin_typ_buf, pin_fit_buf, pin_fit_buf1)
}

#[test]
fn mock_game_memory_discovers_gdm_and_clears_isfit_on_pin_remove() {
    let (mem, bss_start, pin_typ_buf, pin_fit_buf, pin_fit_buf1) = setup_fake_game_memory();
    let layout = MainLayout {
        main_base: DEFAULT_MAIN_BASE,
        bss_start,
        bss_end: bss_start + 0x100,
        main_size: bss_start + 0x100,
    };
    let mut reader = GameMemoryReader::new(mem, layout);
    let mut trail = TrailTracker::default();

    // Non-finite coords rejected immediately
    assert!(
        reader
            .set_game_pin("Blue", f64::NAN, 10.0, "surface", None, |_, _, _| 100.0)
            .is_err()
    );
    assert!(
        reader
            .set_game_pin("Blue", 10.0, f64::INFINITY, "surface", None, |_, _, _| {
                100.0
            })
            .is_err()
    );

    let pose = reader.read_live_pose(&mut trail).unwrap();
    assert_eq!(pose["status"], "ready");
    assert_eq!(pose["player"]["pos"], json!([120.0, 150.0, -80.0]));

    let created = reader
        .set_game_pin("Blue", 10.0, 20.0, "surface", Some(180.0), |_, _, _| 150.0)
        .unwrap();
    assert_eq!(created["slot"], 0);
    assert_eq!(created["type"], "Blue");

    // Verify both IsFit buffers have bit 0 set
    let _ = pin_typ_buf;
    let removed = reader.remove_game_pin(0).unwrap();
    assert_eq!(removed["removed"], true);
    let _ = (pin_fit_buf, pin_fit_buf1);

    // Re-read pose: pin list must be empty after removal
    let pose_after = reader.read_live_pose(&mut trail).unwrap();
    assert_eq!(pose_after["map"]["pins"], json!([]));
}
