//! Live memory reader/writer for `totk-pc-recomp` (multi-version v1.0.0–v1.4.3).
//!
//! OS-specific syscalls are isolated behind the `ProcessMemory` trait in `linux.rs`
//! (and `windows.rs`), while all GameData parsing, scanning, validation, and pin/stamp
//! write logic runs in pure safe Rust.

pub mod control_socket;
#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(windows)]
pub mod windows;

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::assets::{HeightmapCache, open_romfs};
use crate::config::TotkIni;
use crate::formats::mmh3::mmh3;
use crate::save::{
    POUCH_CATEGORIES, SAGES_LIST, dynamic_pouch_slots, enum_hash_maps, evaluate_archives_progress,
    evaluate_quests_progress, evaluate_world_progress, normalize_layer_name, round_2,
};

pub use control_socket::{ControlSocketClient, SocketState};

pub const MIN_USER_ADDR: u64 = 0x10000;
pub const MAX_USER_ADDR: u64 = 1u64 << 47;
pub const MAX_BSS_CHUNK: usize = 0x200_0000;
pub const DEFAULT_MAIN_BASE: u64 = 0x70_0000_0000;

pub const GUARD_OFFSETS: &[u64] = &[
    0x78_7554, 0x78_75A4, 0x61_FDE4, 0x61_FE90, 0x28_2964, 0x28_2970, 0x209_7688, 0x209_768C,
];
pub const GUARD_SHA256_V143: &str =
    "0a2d05de9f11934c5e775c1d61b344fe609fdb9336a8e64ebd38fd706ec6b8cb";

pub const GDM_SLOT: u64 = 0x3AD_66B0;
pub const POUCH_SLOT: u64 = 0x3A8_1678;
pub const POUCH_PART: u64 = 0x188;
pub const POUCH_MENU: u64 = 0x1FCC0;
pub const SCENE_SLOT: u64 = 0x3AD_D238;
pub const SCENE_SLOT_HINTS: &[u64] = &[0x3AD_D238, 0x472_8538, 0x472_5058, 0x466_3F08];

pub const ACTOR_LAYOUTS: &[(u64, u64, u64)] = &[
    (0x218, 0x2B4, 0x2C0), // v1.1.0 – v1.4.3
    (0x210, 0x2AC, 0x2B8), // v1.0.0
];

pub const PIN_COLORS: &[&str] = &["Red", "Blue", "Yellow", "Green", "Purple", "LightBlue"];
pub const STAMP_TYPES: &[&str] = &[
    "Sword",
    "Pot",
    "Human",
    "Rhombus",
    "Heart",
    "Star",
    "TreasureBox",
    "Skull",
    "Leaf",
    "Ore",
];

const MAX_TABLE: usize = 1 << 20;
const MAX_ARRAY: u32 = 4096;
const STR_ELEM: usize = 0x50;
const NAME_MAX_LEN: usize = 64;
const TRAIL_MIN_DIST_SQ: f64 = 64.0;
const TRAIL_MAX_POINTS: usize = 4000;
const TRAIL_TRIM_TO: usize = 3000;
const DIRECT_RETRY_INTERVAL: Duration = Duration::from_secs(5);
const TELEMETRY_OK_INTERVAL: Duration = Duration::from_secs(1);
const TELEMETRY_ERR_INTERVAL: Duration = Duration::from_secs(5);

/// Check whether the running game version matches active direct-memory offsets and cached RomFS.
pub fn check_version_warning(
    socket_game: Option<&str>,
    romfs_game: Option<&str>,
    live_layout: &str,
) -> Option<String> {
    if live_layout.contains("universal") {
        let ver = socket_game.or(romfs_game).unwrap_or("unknown");
        return Some(format!(
            "Universal fallback offsets active for v{ver} (verified for v1.4.3); pin/stamp editing disabled."
        ));
    }
    if live_layout.contains("v1.4.3")
        && let Some(sg) = socket_game
        && sg != "1.4.3"
    {
        return Some(format!(
            "Game version mismatch: live game is v{sg}, active direct-memory offsets are v1.4.3."
        ));
    }
    if let (Some(sg), Some(rg)) = (socket_game, romfs_game)
        && sg != rg
    {
        return Some(format!(
            "Cache version mismatch: live game is v{sg}, RomFS cache is v{rg} (rebuild recommended)."
        ));
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TableType {
    Bool,
    BoolArr,
    Int,
    IntArr,
    Float,
    Enum,
    EnumArr,
    Vec2Arr,
    Vec3,
    Vec3Arr,
    StrArr,
}

impl TableType {
    /// `(base, stride, value_off, count_off, data_off)` inside `GameDataMgr`.
    pub const fn spec(self) -> (u64, usize, usize, u64, u64) {
        match self {
            Self::Bool => (0x008, 0x18, 0x16, 0, 0),
            Self::BoolArr => (0x068, 0x40, 0, 0x20, 0x28),
            Self::Int => (0x0C8, 0x28, 0x1C, 0, 0),
            Self::IntArr => (0x128, 0x40, 0, 0x20, 0x28),
            Self::Float => (0x188, 0x28, 0x1C, 0, 0),
            Self::Enum => (0x248, 0x38, 0x1C, 0, 0),
            Self::EnumArr => (0x2A8, 0x50, 0, 0x20, 0x28),
            Self::Vec2Arr => (0x368, 0x48, 0, 0x28, 0x30),
            Self::Vec3 => (0x3C8, 0x40, 0x24, 0, 0),
            Self::Vec3Arr => (0x428, 0x48, 0, 0x28, 0x30),
            Self::StrArr => (0x668, 0x90, 0, 0x70, 0x78),
        }
    }
}

#[derive(Debug, Error)]
pub enum MemoryError {
    #[error("{0}")]
    BadInput(String),
    #[error("{0}")]
    NotReady(String),
    #[error("{0}")]
    Io(String),
}

/// Safe abstraction over OS process memory reading and writing.
pub trait ProcessMemory: Send {
    fn pid(&self) -> u32;
    fn is_alive(&self) -> bool;
    fn can_write(&self) -> bool;
    fn read_bytes(&self, addr: u64, size: usize) -> Result<Vec<u8>, i32>;
    fn write_bytes(&mut self, addr: u64, data: &[u8]) -> Result<(), i32>;
    fn iter_bss_ranges(&self, main_base: u64, main_size: u64) -> Vec<(u64, usize)>;
}

/// Detected layout of the game's `main` module.
#[derive(Debug, Clone, Copy)]
pub struct MainLayout {
    pub main_base: u64,
    pub bss_start: u64,
    pub bss_end: u64,
    pub main_size: u64,
}

impl Default for MainLayout {
    fn default() -> Self {
        Self {
            main_base: DEFAULT_MAIN_BASE,
            bss_start: 0,
            bss_end: 0,
            main_size: 0,
        }
    }
}

/// Parse `logs/totk.log` and `exefs/main` (NSO0 header) to detect `main` base and `.bss`.
pub fn detect_main_layout(game_dir: Option<&Path>) -> MainLayout {
    let mut layout = MainLayout::default();
    let Some(dir) = game_dir else {
        return layout;
    };

    if let Ok(log) = fs::read_to_string(dir.join("logs/totk.log")) {
        for line in log.lines().take(80) {
            if let Some(pos) = line.find("loaded main") {
                let tail = &line[pos..];
                if let Some(at_pos) = tail.find("0x") {
                    let rest = &tail[at_pos + 2..];
                    let hex: String = rest.chars().take_while(|c| c.is_ascii_hexdigit()).collect();
                    if let Ok(addr) = u64::from_str_radix(&hex, 16) {
                        layout.main_base = addr;
                    }
                    if let Some(sz_pos) = rest.find("size 0x") {
                        let sz_hex: String = rest[sz_pos + 7..]
                            .chars()
                            .take_while(|c| c.is_ascii_hexdigit())
                            .collect();
                        if let Ok(sz) = u64::from_str_radix(&sz_hex, 16) {
                            layout.main_size = sz;
                        }
                    }
                    break;
                }
            }
        }
    }

    if let Ok(hdr) = fs::read(dir.join("exefs/main"))
        && hdr.len() >= 0x40
        && &hdr[0..4] == b"NSO0"
    {
        let data_moff = u32::from_le_bytes(hdr[0x34..0x38].try_into().unwrap()) as u64;
        let data_sz = u32::from_le_bytes(hdr[0x38..0x3C].try_into().unwrap()) as u64;
        let bss_sz = u32::from_le_bytes(hdr[0x3C..0x40].try_into().unwrap()) as u64;
        if bss_sz > 0 {
            let bss_start = (data_moff + data_sz) & !7;
            let bss_end = data_moff + data_sz + bss_sz;
            layout.bss_start = bss_start;
            layout.bss_end = bss_end;
            layout.main_size = layout.main_size.max(bss_end);
        }
    }

    layout
}

fn stamp_layer_to_enum(layer: &str) -> Option<&'static str> {
    match layer {
        "sky" => Some("Sky"),
        "surface" => Some("Ground"),
        "depths" => Some("Underground"),
        _ => None,
    }
}

fn pos_ok(p: [f32; 3]) -> bool {
    p.iter().all(|v| v.is_finite() && v.abs() <= 8000.0)
}

#[derive(Debug, Clone)]
pub struct TrailPoint {
    pub x: f64,
    pub z: f64,
    pub layer: &'static str,
}

/// Thread-safe bounded session trail tracker (skips `(0, 0, 0)`, initial near-origin
/// loading artifacts, and `< 8.0m` jitter).
#[derive(Default)]
pub struct TrailTracker {
    points: Vec<TrailPoint>,
    last: Option<(f64, f64, &'static str)>,
}

impl TrailTracker {
    pub fn append(&mut self, x: f64, y: f64, z: f64, layer: &'static str) {
        if !x.is_finite() || !y.is_finite() || !z.is_finite() {
            return;
        }
        if x == 0.0 && y == 0.0 && z == 0.0 {
            return;
        }
        if self.points.is_empty() && x.abs() < 0.05 && z.abs() < 0.05 {
            return;
        }
        if let Some((lx, lz, ll)) = self.last
            && ll == layer
            && (x - lx) * (x - lx) + (z - lz) * (z - lz) < TRAIL_MIN_DIST_SQ
        {
            return;
        }
        self.last = Some((x, z, layer));
        self.points.push(TrailPoint {
            x: (x * 10.0).round_ties_even() / 10.0,
            z: (z * 10.0).round_ties_even() / 10.0,
            layer,
        });
        if self.points.len() > TRAIL_MAX_POINTS {
            let drop_n = self.points.len() - TRAIL_TRIM_TO;
            self.points.drain(0..drop_n);
        }
    }

    pub fn to_json_vec(&self) -> Vec<Value> {
        self.points
            .iter()
            .map(|p| json!({"x": p.x, "z": p.z, "layer": p.layer}))
            .collect()
    }

    pub fn tail_json(&self, n: usize) -> Vec<Value> {
        let start = self.points.len().saturating_sub(n);
        self.points[start..]
            .iter()
            .map(|p| json!({"x": p.x, "z": p.z, "layer": p.layer}))
            .collect()
    }

    pub fn is_empty(&self) -> bool {
        self.points.is_empty()
    }
}

type TableHeader = (usize, u64, u64, usize); // (count, entries_ptr, index_ptr, cap)

/// Generic GameData / Actor live memory reader & pin/stamp writer.
pub struct GameMemoryReader<M: ProcessMemory> {
    mem: M,
    layout: MainLayout,
    gdm_slot: Option<u64>,
    pouch_slot: Option<u64>,
    scene_slot: Option<u64>,
    actor_offsets: (u64, u64, u64),
    live_layout: String,
    guard_ok: i8, // 0=unchecked, 1=ok, -1=unsupported
    last_gdm_scan: Option<Instant>,
    last_scene_scan: Option<Instant>,
    table_cache: HashMap<TableType, TableHeader>,
}

impl<M: ProcessMemory> GameMemoryReader<M> {
    pub fn new(mem: M, layout: MainLayout) -> Self {
        Self {
            mem,
            layout,
            gdm_slot: None,
            pouch_slot: None,
            scene_slot: None,
            actor_offsets: ACTOR_LAYOUTS[0],
            live_layout: "unknown".into(),
            guard_ok: 0,
            last_gdm_scan: None,
            last_scene_scan: None,
            table_cache: HashMap::new(),
        }
    }

    pub fn pid(&self) -> u32 {
        self.mem.pid()
    }

    pub fn is_alive(&self) -> bool {
        self.mem.is_alive()
    }

    pub fn can_write(&self) -> bool {
        self.mem.can_write()
    }

    pub fn live_layout(&self) -> &str {
        &self.live_layout
    }

    fn read_bytes(&self, addr: u64, size: usize) -> Option<Vec<u8>> {
        if !(MIN_USER_ADDR..=MAX_USER_ADDR).contains(&addr) || size == 0 {
            return None;
        }
        self.mem.read_bytes(addr, size).ok()
    }

    fn read_u8(&self, addr: u64) -> Option<u8> {
        self.read_bytes(addr, 1).map(|b| b[0])
    }

    fn read_i32(&self, addr: u64) -> Option<i32> {
        let b = self.read_bytes(addr, 4)?;
        Some(i32::from_le_bytes(b.try_into().ok()?))
    }

    fn read_u32(&self, addr: u64) -> Option<u32> {
        let b = self.read_bytes(addr, 4)?;
        Some(u32::from_le_bytes(b.try_into().ok()?))
    }

    fn read_u64(&self, addr: u64) -> Option<u64> {
        let b = self.read_bytes(addr, 8)?;
        Some(u64::from_le_bytes(b.try_into().ok()?))
    }

    fn is_heap_ptr(&self, val: u64) -> bool {
        if !(0x10_0000..MAX_USER_ADDR).contains(&val) || (val & 7) != 0 {
            return false;
        }
        let main_end = self.layout.main_base + self.layout.main_size.max(0x600_0000);
        !(self.layout.main_base <= val && val < main_end)
    }

    fn bss_ranges(&self) -> Vec<(u64, usize)> {
        if self.layout.bss_end > self.layout.bss_start {
            let mut out = Vec::new();
            let mut addr = self.layout.main_base + self.layout.bss_start;
            let end = self.layout.main_base + self.layout.bss_end;
            // Cap each read chunk to MAX_BSS_CHUNK (fixes uncapped NSO0 allocation in Python).
            while addr < end {
                let sz = ((end - addr) as usize).min(MAX_BSS_CHUNK);
                out.push((addr, sz));
                addr += sz as u64;
            }
            return out;
        }
        self.mem
            .iter_bss_ranges(self.layout.main_base, self.layout.main_size)
    }

    fn read_table_hdr(&self, gdm: u64, tt: TableType) -> Option<TableHeader> {
        let (base, _, _, _, _) = tt.spec();
        let raw = self.read_bytes(gdm + base + 8, 0x20)?;
        let count = i32::from_le_bytes(raw[0..4].try_into().ok()?);
        let entries = u64::from_le_bytes(raw[8..16].try_into().ok()?);
        let index = u64::from_le_bytes(raw[16..24].try_into().ok()?);
        let cap = u32::from_le_bytes(raw[28..32].try_into().ok()?) as usize;
        if count <= 0
            || count as usize > MAX_TABLE
            || cap == 0
            || cap > 2 * MAX_TABLE
            || entries == 0
            || index == 0
        {
            return None;
        }
        Some((count as usize, entries, index, cap))
    }

    fn lookup_entry(&mut self, gdm: u64, tt: TableType, name: &str) -> Option<u64> {
        let hdr = match self.table_cache.get(&tt) {
            Some(&h) => h,
            None => {
                let h = self.read_table_hdr(gdm, tt)?;
                self.table_cache.insert(tt, h);
                h
            }
        };
        let (count, entries, index, cap) = hdr;
        let h = mmh3(name, 0);
        if h == 0 {
            return None;
        }
        let mut slot = (h as usize) % cap;
        let (_, stride, _, _, _) = tt.spec();
        for _ in 0..cap.min(64) {
            let cell = self.read_bytes(index + (slot * 8) as u64, 8)?;
            let c_hash = u32::from_le_bytes(cell[0..4].try_into().ok()?);
            let c_idx = u32::from_le_bytes(cell[4..8].try_into().ok()?) as usize;
            if c_hash == 0 {
                return None;
            }
            if c_hash == h {
                return (c_idx < count).then_some(entries + (c_idx * stride) as u64);
            }
            slot = (slot + 1) % cap;
        }
        None
    }

    fn scan_gdm_slot(&mut self) -> Option<u64> {
        let mut seen = HashSet::new();
        for (base_addr, size) in self.bss_ranges() {
            let Some(buf) = self.read_bytes(base_addr, size) else {
                continue;
            };
            let aligned = (buf.len() / 8) * 8;
            for off in (0..aligned).step_by(8) {
                let cand = u64::from_le_bytes(buf[off..off + 8].try_into().unwrap());
                if !self.is_heap_ptr(cand) || !seen.insert(cand) {
                    continue;
                }
                let Some(hdr) = self.read_bytes(cand, 0xF8) else {
                    continue;
                };
                let b_cnt = i32::from_le_bytes(hdr[0x10..0x14].try_into().unwrap());
                let b_ent = u64::from_le_bytes(hdr[0x18..0x20].try_into().unwrap());
                let b_idx = u64::from_le_bytes(hdr[0x20..0x28].try_into().unwrap());
                let b_cap = u32::from_le_bytes(hdr[0x2C..0x30].try_into().unwrap()) as usize;
                if !(1000..=MAX_TABLE as i32).contains(&b_cnt)
                    || b_cap < b_cnt as usize
                    || b_cap > 2 * MAX_TABLE
                    || !self.is_heap_ptr(b_ent)
                    || !self.is_heap_ptr(b_idx)
                {
                    continue;
                }
                let i_cnt = i32::from_le_bytes(hdr[0xD0..0xD4].try_into().unwrap());
                let i_ent = u64::from_le_bytes(hdr[0xD8..0xE0].try_into().unwrap());
                let i_idx = u64::from_le_bytes(hdr[0xE0..0xE8].try_into().unwrap());
                let i_cap = u32::from_le_bytes(hdr[0xEC..0xF0].try_into().unwrap()) as usize;
                if !(50..=MAX_TABLE as i32).contains(&i_cnt)
                    || i_cap < i_cnt as usize
                    || i_cap > 2 * MAX_TABLE
                    || !self.is_heap_ptr(i_ent)
                    || !self.is_heap_ptr(i_idx)
                {
                    continue;
                }
                self.table_cache.clear();
                if self
                    .lookup_entry(cand, TableType::Int, "PlayerStatus.MaxLife")
                    .is_some()
                    && self
                        .lookup_entry(cand, TableType::StrArr, "Pouch.Weapon.Content.Name")
                        .is_some()
                {
                    self.table_cache.clear();
                    return Some((base_addr + off as u64) - self.layout.main_base);
                }
            }
        }
        self.table_cache.clear();
        None
    }

    fn probe_scene_slot(
        &self,
        slot_off: u64,
        layouts: &[(u64, u64, u64)],
    ) -> Option<(u64, (u64, u64, u64))> {
        let module = self.read_u64(self.layout.main_base + slot_off)?;
        if !self.is_heap_ptr(module) {
            return None;
        }
        let scene = self.read_u64(module + 0x1E8)?;
        if !self.is_heap_ptr(scene) {
            return None;
        }
        let count = self.read_i32(scene + 0x50)?;
        if !(14..=256).contains(&count) {
            return None;
        }
        let components = self.read_u64(scene + 0x58)?;
        if !self.is_heap_ptr(components) {
            return None;
        }
        let resident = self.read_u64(components + 13 * 8)?;
        if !self.is_heap_ptr(resident) {
            return None;
        }
        let rcount = self.read_i32(resident + 0x20)?;
        if !(1..=64).contains(&rcount) {
            return None;
        }
        let links = self.read_u64(resident + 0x28)?;
        if !self.is_heap_ptr(links) {
            return None;
        }
        for i in 0..rcount as u64 {
            let Some(data) = self.read_u64(links + i * 0x70 + 8) else {
                continue;
            };
            if !self.is_heap_ptr(data) {
                continue;
            }
            let Some(actor) = self.read_u64(data + 0x40) else {
                continue;
            };
            if !self.is_heap_ptr(actor) {
                continue;
            }
            for &(name_off, pos_off, rot_off) in layouts {
                let Some(name_ptr) = self.read_u64(actor + name_off) else {
                    continue;
                };
                if !(MIN_USER_ADDR..MAX_USER_ADDR).contains(&name_ptr) {
                    continue;
                }
                if self.read_bytes(name_ptr, 7).as_deref() != Some(b"Player\0") {
                    continue;
                }
                let Some(pos_b) = self.read_bytes(actor + pos_off, 12) else {
                    continue;
                };
                let pos = [
                    f32::from_le_bytes(pos_b[0..4].try_into().unwrap()),
                    f32::from_le_bytes(pos_b[4..8].try_into().unwrap()),
                    f32::from_le_bytes(pos_b[8..12].try_into().unwrap()),
                ];
                if pos_ok(pos) && (pos[0] != 0.0 || pos[1] != 0.0 || pos[2] != 0.0) {
                    return Some((actor, (name_off, pos_off, rot_off)));
                }
            }
        }
        None
    }

    fn scan_scene_slot(&self) -> Option<(u64, (u64, u64, u64), u64)> {
        for &hint in SCENE_SLOT_HINTS {
            if Some(hint) == self.gdm_slot {
                continue;
            }
            if let Some((actor, layout)) = self.probe_scene_slot(hint, ACTOR_LAYOUTS) {
                return Some((hint, layout, actor));
            }
        }
        let mut seen = HashSet::new();
        for (base_addr, size) in self.bss_ranges() {
            let Some(buf) = self.read_bytes(base_addr, size) else {
                continue;
            };
            let aligned = (buf.len() / 8) * 8;
            for off in (0..aligned).step_by(8) {
                let slot_off = (base_addr + off as u64) - self.layout.main_base;
                if Some(slot_off) == self.gdm_slot {
                    continue;
                }
                let cand = u64::from_le_bytes(buf[off..off + 8].try_into().unwrap());
                if !self.is_heap_ptr(cand) || !seen.insert(cand) {
                    continue;
                }
                if let Some((actor, layout)) = self.probe_scene_slot(slot_off, ACTOR_LAYOUTS) {
                    return Some((slot_off, layout, actor));
                }
            }
        }
        None
    }

    fn check_guard(&mut self) -> Option<&'static str> {
        if self.guard_ok == 1 && self.gdm_slot.is_some() {
            return None;
        }
        if self.guard_ok == -1 {
            return Some("unsupported");
        }
        let mut hasher = Sha256::new();
        for &off in GUARD_OFFSETS {
            let w = self.read_bytes(self.layout.main_base + off, 4)?;
            hasher.update(&w);
        }
        let digest: String = hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if digest == GUARD_SHA256_V143 {
            self.gdm_slot = Some(GDM_SLOT);
            self.pouch_slot = Some(POUCH_SLOT);
            self.scene_slot = Some(SCENE_SLOT);
            self.actor_offsets = ACTOR_LAYOUTS[0];
            self.live_layout = "v1.4.3".into();
            self.guard_ok = 1;
            return None;
        }

        let now = Instant::now();
        if self
            .last_gdm_scan
            .is_some_and(|t| now.duration_since(t) < Duration::from_secs(1))
        {
            return Some("starting");
        }
        self.last_gdm_scan = Some(now);
        if let Some(slot) = self.scan_gdm_slot() {
            self.gdm_slot = Some(slot);
            self.pouch_slot = None;
            self.scene_slot = None;
            self.live_layout = "universal".into();
            self.guard_ok = 1;
            return None;
        }
        Some("starting")
    }

    fn gd_int(&mut self, gdm: u64, name: &str, default: i32) -> i32 {
        let Some(e) = self.lookup_entry(gdm, TableType::Int, name) else {
            return default;
        };
        let (_, _, voff, _, _) = TableType::Int.spec();
        self.read_i32(e + voff as u64).unwrap_or(default)
    }

    fn gd_float(&mut self, gdm: u64, name: &str, default: f32) -> f32 {
        let Some(e) = self.lookup_entry(gdm, TableType::Float, name) else {
            return default;
        };
        let (_, _, voff, _, _) = TableType::Float.spec();
        self.read_bytes(e + voff as u64, 4)
            .and_then(|b| Some(f32::from_le_bytes(b.try_into().ok()?)))
            .filter(|v| v.is_finite())
            .unwrap_or(default)
    }

    fn gd_bool(&mut self, gdm: u64, name: &str) -> bool {
        let Some(e) = self.lookup_entry(gdm, TableType::Bool, name) else {
            return false;
        };
        let (_, _, voff, _, _) = TableType::Bool.spec();
        self.read_u8(e + voff as u64).is_some_and(|b| (b & 1) != 0)
    }

    fn gd_enum(&mut self, gdm: u64, name: &str, kind: &str) -> Option<&'static str> {
        let e = self.lookup_entry(gdm, TableType::Enum, name)?;
        let (_, _, voff, _, _) = TableType::Enum.spec();
        let h = self.read_u32(e + voff as u64)?;
        let maps = enum_hash_maps();
        let m = match kind {
            "effect" => &maps.effect,
            "food" => &maps.food,
            "color" => &maps.color,
            "power" => &maps.power,
            "layer" => &maps.layer,
            "pin" => &maps.pin,
            "stamp" => &maps.stamp,
            "joining" => &maps.joining,
            _ => return None,
        };
        m.get(&h).copied()
    }

    fn gd_vec3(&mut self, gdm: u64, name: &str) -> Option<[f32; 3]> {
        let e = self.lookup_entry(gdm, TableType::Vec3, name)?;
        let (_, _, voff, _, _) = TableType::Vec3.spec();
        let b = self.read_bytes(e + voff as u64, 12)?;
        let p = [
            f32::from_le_bytes(b[0..4].try_into().ok()?),
            f32::from_le_bytes(b[4..8].try_into().ok()?),
            f32::from_le_bytes(b[8..12].try_into().ok()?),
        ];
        p.iter().all(|v| v.is_finite()).then_some(p)
    }

    fn gd_arr_hdr(&mut self, gdm: u64, tt: TableType, name: &str) -> Option<(u32, u64)> {
        let e = self.lookup_entry(gdm, tt, name)?;
        let (_, _, _, c_off, d_off) = tt.spec();
        let cnt = self.read_u32(e + c_off)?;
        let ptr = self.read_u64(e + d_off)?;
        if ptr == 0 || cnt > MAX_ARRAY {
            return None;
        }
        Some((cnt, ptr))
    }

    fn gd_arr_bufs(&mut self, gdm: u64, tt: TableType, name: &str) -> Option<(u32, u64, u64)> {
        let e = self.lookup_entry(gdm, tt, name)?;
        let (_, _, _, c_off, d_off) = tt.spec();
        let cnt = self.read_u32(e + c_off)?;
        let buf0 = self.read_u64(e + d_off)?;
        let buf1 = self.read_u64(e + d_off + 0x10).unwrap_or(0);
        if buf0 == 0 || cnt > MAX_ARRAY {
            return None;
        }
        Some((cnt, buf0, buf1))
    }

    fn read_words_u32(
        &mut self,
        gdm: u64,
        tt: TableType,
        name: &str,
        first: usize,
        n: usize,
    ) -> Option<Vec<u32>> {
        let (cnt, ptr) = self.gd_arr_hdr(gdm, tt, name)?;
        let cnt = cnt as usize;
        if first > cnt || n > cnt - first {
            return None;
        }
        let raw = self.read_bytes(ptr + (first * 4) as u64, n * 4)?;
        let mut out = Vec::with_capacity(n);
        for &chunk in raw.as_chunks::<4>().0 {
            out.push(u32::from_le_bytes(chunk));
        }
        Some(out)
    }

    fn read_words_i32(
        &mut self,
        gdm: u64,
        tt: TableType,
        name: &str,
        first: usize,
        n: usize,
    ) -> Option<Vec<i32>> {
        Some(
            self.read_words_u32(gdm, tt, name, first, n)?
                .into_iter()
                .map(|v| v as i32)
                .collect(),
        )
    }

    fn read_names(&mut self, gdm: u64, name: &str, first: usize, n: usize) -> Option<Vec<String>> {
        let (cnt, ptr) = self.gd_arr_hdr(gdm, TableType::StrArr, name)?;
        let cnt = cnt as usize;
        if first > cnt || n > cnt - first {
            return None;
        }
        let raw = self.read_bytes(ptr + (first * STR_ELEM) as u64, n * STR_ELEM)?;
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            let chunk = &raw[i * STR_ELEM..(i + 1) * STR_ELEM];
            let data_ptr = u64::from_le_bytes(chunk[0..8].try_into().unwrap());
            let cap = i32::from_le_bytes(chunk[8..12].try_into().unwrap());
            let length = if cap > 0 && (cap as usize) < NAME_MAX_LEN {
                cap as usize
            } else {
                NAME_MAX_LEN
            };
            let self_addr = ptr + ((first + i) * STR_ELEM) as u64;
            let sbytes: Vec<u8> = if data_ptr == self_addr + 0x0C {
                chunk[0x0C..(0x0C + length).min(chunk.len())].to_vec()
            } else if data_ptr != 0 {
                self.read_bytes(data_ptr, length).unwrap_or_default()
            } else {
                Vec::new()
            };
            let Some(nul) = sbytes.iter().position(|&b| b == 0) else {
                out.push(String::new());
                continue;
            };
            let valid = sbytes[..nul]
                .iter()
                .all(|&b| b.is_ascii_alphanumeric() || b == b'_');
            if valid && nul > 0 {
                out.push(String::from_utf8_lossy(&sbytes[..nul]).into_owned());
            } else {
                out.push(String::new());
            }
        }
        Some(out)
    }

    fn read_player_actor(&mut self) -> u64 {
        if let Some(slot) = self.scene_slot {
            return self
                .probe_scene_slot(slot, &[self.actor_offsets])
                .map_or(0, |(actor, _)| actor);
        }
        let now = Instant::now();
        if self
            .last_scene_scan
            .is_some_and(|t| now.duration_since(t) < Duration::from_secs(1))
        {
            return 0;
        }
        self.last_scene_scan = Some(now);
        let Some((slot_off, layout, actor)) = self.scan_scene_slot() else {
            return 0;
        };
        self.scene_slot = Some(slot_off);
        self.actor_offsets = layout;
        self.live_layout = if layout.0 == 0x210 {
            "universal (v1.0.0)".into()
        } else {
            "universal (v1.1.0+)".into()
        };
        actor
    }

    fn bulk_read_scalar_table(&self, gdm: u64, tt: TableType) -> HashMap<u32, u32> {
        let Some((count, entries_ptr, index_ptr, cap)) = self.read_table_hdr(gdm, tt) else {
            return HashMap::new();
        };
        let (_, stride, val_off, _, _) = tt.spec();
        let (Some(idx_bytes), Some(ent_bytes)) = (
            self.read_bytes(index_ptr, cap * 8),
            self.read_bytes(entries_ptr, count * stride),
        ) else {
            return HashMap::new();
        };
        let mut out = HashMap::with_capacity(count);
        let is_bool = tt == TableType::Bool;
        for slot in 0..cap {
            let io = slot * 8;
            let h = u32::from_le_bytes(idx_bytes[io..io + 4].try_into().unwrap());
            let e_idx = u32::from_le_bytes(idx_bytes[io + 4..io + 8].try_into().unwrap()) as usize;
            if h == 0 || e_idx >= count {
                continue;
            }
            let off = e_idx * stride + val_off;
            let val = if is_bool {
                u32::from(ent_bytes[off] & 1)
            } else {
                u32::from_le_bytes(ent_bytes[off..off + 4].try_into().unwrap())
            };
            out.insert(h, val);
        }
        out
    }

    fn gate(&mut self) -> (&'static str, u64, u64, Option<usize>) {
        if !self.mem.is_alive() {
            return ("offline", 0, 0, None);
        }
        if let Some(err) = self.check_guard() {
            return (err, 0, 0, None);
        }
        let slot = self.gdm_slot.unwrap_or(GDM_SLOT);
        let Some(gdm) = self.read_u64(self.layout.main_base + slot) else {
            return ("starting", 0, 0, None);
        };
        if gdm == 0 {
            return ("starting", 0, 0, None);
        }
        self.table_cache.clear();
        let max_life = self.gd_int(gdm, "PlayerStatus.MaxLife", -1);
        if !(4..=400).contains(&max_life) {
            return ("starting", 0, 0, None);
        }
        let part = if let Some(ps) = self.pouch_slot {
            self.read_u64(self.layout.main_base + ps)
                .filter(|&p| p != 0)
                .and_then(|p| self.read_u32(p + POUCH_PART))
                .filter(|&v| v < 2)
                .map(|v| v as usize)
        } else {
            let valid = self.read_words_i32(gdm, TableType::IntArr, "Pouch.Weapon.ValidNum", 0, 2);
            match valid {
                Some(v) if v.len() >= 2 && v[0] <= 0 && v[1] > 0 => Some(1),
                _ => Some(0),
            }
        };
        let actor = self.read_player_actor();
        if actor == 0 {
            return ("title", gdm, 0, part);
        }
        ("ready", gdm, actor, part)
    }

    fn read_pins_and_stamps(&mut self, gdm: u64) -> Value {
        let maps = enum_hash_maps();
        let mut pins = Vec::new();
        if let (Some((pc, p_ptr)), Some((tc, t_ptr))) = (
            self.gd_arr_hdr(gdm, TableType::Vec3Arr, "MapData.IconData.MapPinData.Pos"),
            self.gd_arr_hdr(gdm, TableType::EnumArr, "MapData.IconData.MapPinData.Type"),
        ) {
            let n = pc.min(tc).min(300) as usize;
            if n > 0
                && let (Some(pos_b), Some(typ_b)) = (
                    self.read_bytes(p_ptr, n * 12),
                    self.read_bytes(t_ptr, n * 4),
                )
            {
                for i in 0..n {
                    let po = i * 12;
                    let px = f32::from_le_bytes(pos_b[po..po + 4].try_into().unwrap());
                    let py = f32::from_le_bytes(pos_b[po + 4..po + 8].try_into().unwrap());
                    let pz = f32::from_le_bytes(pos_b[po + 8..po + 12].try_into().unwrap());
                    let pt = u32::from_le_bytes(typ_b[i * 4..i * 4 + 4].try_into().unwrap());
                    if let Some(&ty) = maps.pin.get(&pt)
                        && ty != "Invalid"
                        && px.is_finite()
                        && py.is_finite()
                        && pz.is_finite()
                    {
                        pins.push(json!({
                            "slot": i,
                            "x": round_2(px as f64),
                            "y": round_2(py as f64),
                            "z": round_2(pz as f64),
                            "type": ty,
                            "layer": normalize_layer_name(None, Some(py as f64)),
                        }));
                    }
                }
            }
        }

        let mut stamps = Vec::new();
        if let (Some((pc, p_ptr)), Some((tc, t_ptr)), Some((lc, l_ptr))) = (
            self.gd_arr_hdr(gdm, TableType::Vec2Arr, "MapData.IconData.StampData.Pos"),
            self.gd_arr_hdr(gdm, TableType::EnumArr, "MapData.IconData.StampData.Type"),
            self.gd_arr_hdr(gdm, TableType::EnumArr, "MapData.IconData.StampData.Layer"),
        ) {
            let n = pc.min(tc).min(lc).min(300) as usize;
            if n > 0
                && let (Some(pos_b), Some(typ_b), Some(lyr_b)) = (
                    self.read_bytes(p_ptr, n * 8),
                    self.read_bytes(t_ptr, n * 4),
                    self.read_bytes(l_ptr, n * 4),
                )
            {
                for i in 0..n {
                    let po = i * 8;
                    let sx = f32::from_le_bytes(pos_b[po..po + 4].try_into().unwrap());
                    let sz = f32::from_le_bytes(pos_b[po + 4..po + 8].try_into().unwrap());
                    let st = u32::from_le_bytes(typ_b[i * 4..i * 4 + 4].try_into().unwrap());
                    let sl = u32::from_le_bytes(lyr_b[i * 4..i * 4 + 4].try_into().unwrap());
                    if let Some(&ty) = maps.stamp.get(&st)
                        && ty != "Invalid"
                        && sx.is_finite()
                        && sz.is_finite()
                    {
                        let ly = maps.layer.get(&sl).copied();
                        stamps.push(json!({
                            "slot": i,
                            "x": round_2(sx as f64),
                            "z": round_2(sz as f64),
                            "type": ty,
                            "layer": normalize_layer_name(ly, None),
                        }));
                    }
                }
            }
        }
        json!({"pins": pins, "stamps": stamps})
    }

    pub fn read_live_pose(&mut self, trail: &mut TrailTracker) -> Option<Value> {
        let (status, gdm, actor, _part) = self.gate();
        if status == "offline" {
            return None;
        }
        if status != "ready" {
            return Some(json!({"mode": "live", "status": status, "pid": self.pid()}));
        }

        let (_, pos_off, rot_off) = self.actor_offsets;
        let pos = self
            .read_bytes(actor + pos_off, 12)
            .map(|b| {
                [
                    f32::from_le_bytes(b[0..4].try_into().unwrap()),
                    f32::from_le_bytes(b[4..8].try_into().unwrap()),
                    f32::from_le_bytes(b[8..12].try_into().unwrap()),
                ]
            })
            .filter(|&p| pos_ok(p))
            .or_else(|| self.gd_vec3(gdm, "World_PlayerPos"));

        let heading = self.read_bytes(actor + rot_off, 36).and_then(|b| {
            let r2 = f32::from_le_bytes(b[8..12].try_into().ok()?);
            let r8 = f32::from_le_bytes(b[32..36].try_into().ok()?);
            if r2.is_finite()
                && r8.is_finite()
                && r2.abs() <= 2.0
                && r8.abs() <= 2.0
                && (r2 != 0.0 || r8 != 0.0)
            {
                let deg = r2.atan2(-r8).to_degrees() as f64;
                let norm = if deg < 0.0 { deg + 360.0 } else { deg };
                Some((norm * 10.0).round_ties_even() / 10.0)
            } else {
                None
            }
        });

        let raw_layer = self.gd_enum(gdm, "MapData.CurrentLayer", "layer");
        let layer = normalize_layer_name(raw_layer, pos.map(|p| p[1] as f64));
        if let Some([x, y, z]) = pos {
            trail.append(x as f64, y as f64, z as f64, layer);
        }

        let buff_id = self.gd_int(gdm, "PlayerStatus.CookBuff", 0);
        let cook_buff = if buff_id > 0 {
            json!({
                "id": buff_id,
                "level": self.gd_int(gdm, "PlayerStatus.CookBuffLv", 0),
                "time": self.gd_float(gdm, "PlayerStatus.CookBuffTime", 0.0) as f64,
            })
        } else {
            Value::Null
        };

        let pause_menu = self
            .pouch_slot
            .and_then(|ps| self.read_u64(self.layout.main_base + ps))
            .filter(|&p| p != 0)
            .and_then(|p| self.read_u8(p + POUCH_MENU))
            .is_some_and(|v| v != 0);

        let pos_json = match pos {
            Some([x, y, z]) => json!([round_2(x as f64), round_2(y as f64), round_2(z as f64)]),
            None => Value::Null,
        };

        let player = json!({
            "life": self.gd_int(gdm, "PlayerStatus.Life", 12),
            "maxLife": self.gd_int(gdm, "PlayerStatus.MaxLife", 12),
            "extraLife": self.gd_int(gdm, "PlayerStatus.ExtraLife", 0),
            "breakLife": self.gd_int(gdm, "PlayerStatus.BreakLife", 0),
            "temporaryLife": self.gd_int(gdm, "PlayerStatus.TemporaryLife", 0),
            "rupees": self.gd_int(gdm, "PlayerStatus.CurrentRupee", 0),
            "poes": self.gd_int(gdm, "PlayerStatus.CurrentMamo", 0),
            "maxStamina": self.gd_float(gdm, "PlayerStatus.MaxStamina", 1000.0) as f64,
            "extraStamina": self.gd_float(gdm, "PlayerStatus.ExtraStamina", 0.0) as f64,
            "maxEnergy": self.gd_float(gdm, "PlayerStatus.MaxEnergy", 100.0) as f64,
            "extraEnergy": self.gd_float(gdm, "PlayerStatus.ExtraEnergy", 0.0) as f64,
            "ability": self.gd_enum(gdm, "PlayerStatus.CurrentSpecialPower", "power").unwrap_or("None"),
            "cookBuff": cook_buff,
            "pos": pos_json,
            "heading": heading,
            "layer": layer,
        });

        Some(json!({
            "mode": "live",
            "status": "ready",
            "pid": self.pid(),
            "player": player,
            "map": self.read_pins_and_stamps(gdm),
            "pauseMenu": pause_menu,
        }))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn read_full_snapshot(
        &mut self,
        trail: &mut TrailTracker,
        map_data: Option<&Value>,
        quests_data: Option<&Value>,
        catalog_data: Option<&Value>,
        save_guids: Option<&HashSet<String>>,
        album: Option<&Value>,
    ) -> Option<Value> {
        let live = self.read_live_pose(trail)?;
        if live.get("status").and_then(Value::as_str) != Some("ready") {
            return Some(live);
        }
        let (status, gdm, actor, part_opt) = self.gate();
        let Some(part) = part_opt else {
            return Some(json!({"mode": "live", "status": status, "pid": self.pid()}));
        };
        if status != "ready" {
            return Some(json!({"mode": "live", "status": status, "pid": self.pid()}));
        }
        let int_hdr_before = self.read_table_hdr(gdm, TableType::Int);
        let maps = enum_hash_maps();

        let armor_head = self
            .read_words_i32(
                gdm,
                TableType::IntArr,
                "Pouch.Armor.EquipIndexes.Head",
                0,
                2,
            )
            .and_then(|v| v.get(part).copied())
            .unwrap_or(-1);
        let armor_upper = self
            .read_words_i32(
                gdm,
                TableType::IntArr,
                "Pouch.Armor.EquipIndexes.Upper",
                0,
                2,
            )
            .and_then(|v| v.get(part).copied())
            .unwrap_or(-1);
        let armor_bottom = self
            .read_words_i32(
                gdm,
                TableType::IntArr,
                "Pouch.Armor.EquipIndexes.Bottom",
                0,
                2,
            )
            .and_then(|v| v.get(part).copied())
            .unwrap_or(-1);

        let mut pouch = Map::new();
        for spec in POUCH_CATEGORIES {
            let Some((name_cnt, _)) = self.gd_arr_hdr(
                gdm,
                TableType::StrArr,
                &format!("Pouch.{}.Content.Name", spec.cat),
            ) else {
                pouch.insert(spec.key.into(), Value::Array(Vec::new()));
                continue;
            };
            let slots = dynamic_pouch_slots(name_cnt as usize, spec.default_slots);
            if slots == 0 {
                pouch.insert(spec.key.into(), Value::Array(Vec::new()));
                continue;
            }
            let first = part * slots;
            let Some(names) = self.read_names(
                gdm,
                &format!("Pouch.{}.Content.Name", spec.cat),
                first,
                slots,
            ) else {
                pouch.insert(spec.key.into(), Value::Array(Vec::new()));
                continue;
            };
            let life_arr = spec
                .has_life
                .then(|| {
                    self.read_words_i32(
                        gdm,
                        TableType::IntArr,
                        &format!("Pouch.{}.Content.Life", spec.cat),
                        first,
                        slots,
                    )
                })
                .flatten();
            let stock_arr = spec
                .has_stock
                .then(|| {
                    self.read_words_i32(
                        gdm,
                        TableType::IntArr,
                        &format!("Pouch.{}.Content.StockNum", spec.cat),
                        first,
                        slots,
                    )
                })
                .flatten();
            let et_arr = spec
                .has_effect
                .then(|| {
                    self.read_words_u32(
                        gdm,
                        TableType::EnumArr,
                        &format!("Pouch.{}.Content.Effect.Type", spec.cat),
                        first,
                        slots,
                    )
                })
                .flatten();
            let ev_arr = spec
                .has_effect
                .then(|| {
                    self.read_words_i32(
                        gdm,
                        TableType::IntArr,
                        &format!("Pouch.{}.Content.Effect.Value", spec.cat),
                        first,
                        slots,
                    )
                })
                .flatten();
            let fuse_arr = spec
                .has_fuse
                .then(|| {
                    self.read_names(
                        gdm,
                        &format!("Pouch.{}.Content.Combined.Name", spec.cat),
                        first,
                        slots,
                    )
                })
                .flatten();
            let fl_arr = spec
                .has_fuse
                .then(|| {
                    self.read_words_i32(
                        gdm,
                        TableType::IntArr,
                        &format!("Pouch.{}.Content.Combined.Life", spec.cat),
                        first,
                        slots,
                    )
                })
                .flatten();
            let col_arr = (spec.key == "armor")
                .then(|| {
                    self.read_words_u32(
                        gdm,
                        TableType::EnumArr,
                        "Pouch.Armor.Content.ColorVariation",
                        first,
                        slots,
                    )
                })
                .flatten();

            let is_food = spec.key == "food";
            let heal_arr = is_food
                .then(|| {
                    self.read_words_i32(
                        gdm,
                        TableType::IntArr,
                        "Pouch.Food.Content.LifeRecover",
                        first,
                        slots,
                    )
                })
                .flatten();
            let fe_arr = is_food
                .then(|| {
                    self.read_words_u32(
                        gdm,
                        TableType::EnumArr,
                        "Pouch.Food.Content.Effect.Type",
                        first,
                        slots,
                    )
                })
                .flatten();
            let flv_arr = is_food
                .then(|| {
                    self.read_words_i32(
                        gdm,
                        TableType::IntArr,
                        "Pouch.Food.Content.Effect.Level",
                        first,
                        slots,
                    )
                })
                .flatten();
            let ft_arr = is_food
                .then(|| {
                    self.read_words_i32(
                        gdm,
                        TableType::IntArr,
                        "Pouch.Food.Content.Effect.Time",
                        first,
                        slots,
                    )
                })
                .flatten();
            let pr_arr = is_food
                .then(|| {
                    self.read_words_i32(
                        gdm,
                        TableType::IntArr,
                        "Pouch.Food.Content.Price",
                        first,
                        slots,
                    )
                })
                .flatten();
            let fm_arr = is_food
                .then(|| {
                    self.read_names(gdm, "Pouch.Food.Content.MaterialName", first * 5, slots * 5)
                })
                .flatten();

            let equipped_idx = spec
                .equip_field
                .and_then(|ef| {
                    self.read_words_i32(
                        gdm,
                        TableType::IntArr,
                        &format!("Pouch.{}.{ef}", spec.cat),
                        0,
                        2,
                    )
                })
                .and_then(|v| v.get(part).copied())
                .unwrap_or(-1);

            let mut items_out = Vec::new();
            for (s, nm) in names.iter().enumerate() {
                if nm.is_empty() {
                    continue;
                }
                let mut entry = Map::new();
                entry.insert("name".into(), Value::String(nm.clone()));
                entry.insert("slot".into(), Value::from(s));
                if let Some(ref a) = life_arr
                    && let Some(&v) = a.get(s)
                {
                    entry.insert("life".into(), Value::from(v));
                }
                if let Some(ref a) = stock_arr
                    && let Some(&v) = a.get(s)
                {
                    entry.insert("count".into(), Value::from(v));
                }
                if let Some(ref a) = et_arr
                    && let Some(&et) = a.get(s)
                    && let Some(&ef) = maps.effect.get(&et)
                    && ef != "None"
                {
                    let val = ev_arr.as_ref().and_then(|e| e.get(s).copied()).unwrap_or(0);
                    entry.insert("effect".into(), json!({"type": ef, "value": val}));
                }
                if let Some(ref a) = fuse_arr
                    && let Some(fuse) = a.get(s)
                    && !fuse.is_empty()
                {
                    entry.insert("fuse".into(), Value::String(fuse.clone()));
                    if let Some(ref fl) = fl_arr
                        && let Some(&v) = fl.get(s)
                    {
                        entry.insert("fuseLife".into(), Value::from(v));
                    }
                }
                if let Some(ref a) = col_arr
                    && let Some(&c) = a.get(s)
                    && let Some(&cv) = maps.color.get(&c)
                    && cv != "None"
                {
                    entry.insert("color".into(), Value::String(cv.into()));
                }
                if is_food {
                    if let Some(ref a) = heal_arr
                        && let Some(&v) = a.get(s)
                    {
                        entry.insert("heal".into(), Value::from(v));
                    }
                    if let Some(ref a) = fe_arr
                        && let Some(&fe) = a.get(s)
                        && let Some(&fe_name) = maps.food.get(&fe)
                        && fe_name != "None"
                    {
                        entry.insert("effect".into(), Value::String(fe_name.into()));
                        if let Some(ref lv) = flv_arr
                            && let Some(&v) = lv.get(s)
                        {
                            entry.insert("level".into(), Value::from(v));
                        }
                        if let Some(ref ft) = ft_arr
                            && let Some(&v) = ft.get(s)
                        {
                            entry.insert("time".into(), Value::from(v));
                        }
                    }
                    if let Some(ref a) = pr_arr
                        && let Some(&v) = a.get(s)
                    {
                        entry.insert("price".into(), Value::from(v));
                    }
                    if let Some(ref fm) = fm_arr {
                        let mats: Vec<Value> = (0..5)
                            .filter_map(|m| fm.get(s * 5 + m))
                            .filter(|s| !s.is_empty())
                            .map(|s| Value::String(s.clone()))
                            .collect();
                        if !mats.is_empty() {
                            entry.insert("materials".into(), Value::Array(mats));
                        }
                    }
                }
                let equipped = if spec.equip_field.is_some() {
                    s as i32 == equipped_idx
                } else if spec.key == "armor" {
                    let si = s as i32;
                    si == armor_head || si == armor_upper || si == armor_bottom
                } else {
                    false
                };
                entry.insert("equipped".into(), Value::Bool(equipped));
                items_out.push(Value::Object(entry));
            }
            pouch.insert(spec.key.into(), Value::Array(items_out));
        }

        let mut slots_valid = Map::new();
        for (key, cat) in [
            ("weapons", "Weapon"),
            ("bows", "Bow"),
            ("shields", "Shield"),
        ] {
            if let Some(v) = self.read_words_i32(
                gdm,
                TableType::IntArr,
                &format!("Pouch.{cat}.ValidNum"),
                0,
                2,
            ) && let Some(&n) = v.get(part)
                && n > 0
            {
                slots_valid.insert(key.into(), Value::from(n));
            }
        }

        // Dynamic slot count for SpecialPower (fixes hardcoded 10 in Python).
        let sp_slots = self
            .gd_arr_hdr(gdm, TableType::StrArr, "Pouch.SpecialPower.Content.Name")
            .map(|(c, _)| dynamic_pouch_slots(c as usize, 10))
            .unwrap_or(10);
        let abilities: Vec<Value> = self
            .read_names(
                gdm,
                "Pouch.SpecialPower.Content.Name",
                part * sp_slots,
                sp_slots,
            )
            .unwrap_or_default()
            .into_iter()
            .filter(|s| !s.is_empty())
            .map(Value::String)
            .collect();

        let mut sages = Vec::new();
        for &sname in SAGES_LIST {
            let joined = self.gd_bool(gdm, &format!("PlayerStatus.Companion.{sname}.IsGet"));
            let summoned = self.gd_bool(gdm, &format!("PlayerStatus.Companion.{sname}.IsSummon"));
            let cond = self.gd_enum(
                gdm,
                &format!("PlayerStatus.Companion.{sname}.JoiningCondition"),
                "joining",
            );
            let mn = self.gd_int(
                gdm,
                &format!("PlayerStatus.Companion.{sname}.ForUI.RemainingMinute"),
                0,
            );
            let sec = self.gd_int(
                gdm,
                &format!("PlayerStatus.Companion.{sname}.ForUI.RemainingSecond"),
                0,
            );
            let energy = self.gd_float(
                gdm,
                &format!("PlayerStatus.Companion.{sname}.RemainingEnergy"),
                f32::NAN,
            );
            let mut s_obj = Map::new();
            s_obj.insert("id".into(), Value::String(sname.into()));
            s_obj.insert("joined".into(), Value::Bool(joined));
            s_obj.insert("summoned".into(), Value::Bool(summoned));
            s_obj.insert(
                "condition".into(),
                cond.map_or(Value::Null, |c| Value::String(c.into())),
            );
            if mn >= 0 && sec >= 0 {
                s_obj.insert("cooldown".into(), Value::from(mn * 60 + sec));
            }
            if energy.is_finite() {
                s_obj.insert("energy".into(), Value::from(round_2(energy as f64)));
            }
            sages.push(Value::Object(s_obj));
        }

        let bool_table = self.bulk_read_scalar_table(gdm, TableType::Bool);
        let enum_table = self.bulk_read_scalar_table(gdm, TableType::Enum);
        let int_table = self.bulk_read_scalar_table(gdm, TableType::Int);
        let mut all_flags = bool_table.clone();
        all_flags.extend(&int_table);
        all_flags.extend(&enum_table);

        // Torn-snapshot guard: verify process state & T_INT entries pointer did not change mid-read.
        let (st2, gdm2, actor2, part2) = self.gate();
        let int_hdr_after = (st2 == "ready")
            .then(|| self.read_table_hdr(gdm, TableType::Int))
            .flatten();
        if st2 != "ready"
            || gdm2 != gdm
            || actor2 != actor
            || part2 != Some(part)
            || int_hdr_before.is_none()
            || int_hdr_after.is_none()
            || int_hdr_before.unwrap().1 != int_hdr_after.unwrap().1
        {
            return Some(json!({"mode": "live", "status": "title", "pid": self.pid()}));
        }

        let empty_guids = HashSet::new();
        let guids = save_guids.unwrap_or(&empty_guids);
        let (done, found) = match map_data {
            Some(md) => evaluate_world_progress(md, &all_flags, guids),
            None => (Map::new(), Map::new()),
        };
        let quests = match quests_data {
            Some(qd) => evaluate_quests_progress(qd, &bool_table, &enum_table),
            None => Map::new(),
        };
        let archives = match catalog_data {
            Some(cd) => evaluate_archives_progress(cd, &bool_table, &enum_table),
            None => json!({}),
        };

        let mut root = match live {
            Value::Object(m) => m,
            _ => unreachable!(),
        };
        root.insert("partition".into(), Value::from(part));
        root.insert("pouch".into(), Value::Object(pouch));
        root.insert("slots".into(), Value::Object(slots_valid));
        root.insert("abilities".into(), Value::Array(abilities));
        root.insert("sages".into(), Value::Array(sages));
        root.insert(
            "progress".into(),
            json!({"done": Value::Object(done), "found": Value::Object(found)}),
        );
        root.insert("quests".into(), Value::Object(quests));
        root.insert("archives".into(), archives);
        root.insert(
            "album".into(),
            album.cloned().unwrap_or_else(|| Value::Array(Vec::new())),
        );
        Some(Value::Object(root))
    }

    fn require_ready_write(&mut self) -> Result<u64, MemoryError> {
        let (status, gdm, _actor, _part) = self.gate();
        if status == "offline" {
            return Err(MemoryError::NotReady(
                "Game is not currently running.".into(),
            ));
        }
        if status != "ready" {
            return Err(MemoryError::NotReady(
                "Load a save in-game before editing pins or stamps.".into(),
            ));
        }
        if !self.mem.can_write() {
            return Err(MemoryError::NotReady(
                "No write permission for game memory.".into(),
            ));
        }
        Ok(gdm)
    }

    fn write_arr_both(&mut self, bufs: (u32, u64, u64), offset_bytes: u64, data: &[u8]) -> bool {
        let (_, buf0, buf1) = bufs;
        let ok0 = self.mem.write_bytes(buf0 + offset_bytes, data).is_ok();
        let ok1 = if buf1 != 0 {
            self.mem.write_bytes(buf1 + offset_bytes, data).is_ok()
        } else {
            true
        };
        ok0 && ok1
    }

    /// Create or move a colored map pin (slots `0..6`) in game memory.
    /// Writes `Pos`, then `IsFit`, and finally `Type` so the game never sees a half-written slot.
    pub fn set_game_pin(
        &mut self,
        color: &str,
        x: f64,
        z: f64,
        layer: &str,
        y: Option<f64>,
        heightmap_fn: impl FnOnce(&str, f64, f64) -> f64,
    ) -> Result<Value, MemoryError> {
        if !PIN_COLORS.contains(&color) {
            return Err(MemoryError::BadInput(format!("Invalid pin color: {color}")));
        }
        if !x.is_finite() || !z.is_finite() {
            return Err(MemoryError::BadInput(
                "Pin coordinates must be finite numbers.".into(),
            ));
        }
        if let Some(yv) = y
            && !yv.is_finite()
        {
            return Err(MemoryError::BadInput(
                "Pin elevation must be a finite number.".into(),
            ));
        }
        let layer = if stamp_layer_to_enum(layer).is_some() {
            layer
        } else {
            "surface"
        };
        let x = x.clamp(-5500.0, 5500.0);
        let z = z.clamp(-4500.0, 4500.0);

        let gdm = self.require_ready_write()?;
        let pos_bufs = self
            .gd_arr_bufs(gdm, TableType::Vec3Arr, "MapData.IconData.MapPinData.Pos")
            .ok_or_else(|| MemoryError::NotReady("Pin position table not found.".into()))?;
        let typ_bufs = self
            .gd_arr_bufs(gdm, TableType::EnumArr, "MapData.IconData.MapPinData.Type")
            .ok_or_else(|| MemoryError::NotReady("Pin type table not found.".into()))?;
        let fit_bufs = self
            .gd_arr_bufs(gdm, TableType::BoolArr, "MapData.IconData.MapPinData.IsFit")
            .ok_or_else(|| MemoryError::NotReady("Pin IsFit table not found.".into()))?;

        let n = pos_bufs.0.min(typ_bufs.0).min(6) as usize;
        let typ_raw = self
            .read_bytes(typ_bufs.1, n * 4)
            .ok_or_else(|| MemoryError::Io("Failed to read pin slots.".into()))?;
        let target_hash = mmh3(color, 0);
        let invalid_hash = mmh3("Invalid", 0);

        let types: Vec<u32> = typ_raw
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&c| u32::from_le_bytes(c))
            .collect();
        let slot = types
            .iter()
            .position(|&h| h == target_hash)
            .or_else(|| types.iter().position(|&h| h == invalid_hash))
            .ok_or_else(|| MemoryError::BadInput("All 6 in-game pin slots are in use.".into()))?;

        let y_val = y.unwrap_or_else(|| heightmap_fn(layer, x, z));
        let mut pos_bytes = [0u8; 12];
        pos_bytes[0..4].copy_from_slice(&(x as f32).to_le_bytes());
        pos_bytes[4..8].copy_from_slice(&(y_val as f32).to_le_bytes());
        pos_bytes[8..12].copy_from_slice(&(z as f32).to_le_bytes());

        if !self.write_arr_both(pos_bufs, (slot * 12) as u64, &pos_bytes) {
            return Err(MemoryError::Io("Failed to write pin position.".into()));
        }
        let fit_word = self.read_u32(fit_bufs.1).unwrap_or(0) | (1u32 << slot);
        let _ = self.write_arr_both(fit_bufs, 0, &fit_word.to_le_bytes());
        if !self.write_arr_both(typ_bufs, (slot * 4) as u64, &target_hash.to_le_bytes()) {
            return Err(MemoryError::Io("Failed to write pin type.".into()));
        }

        Ok(json!({
            "slot": slot,
            "type": color,
            "x": round_2(x),
            "y": round_2(y_val),
            "z": round_2(z),
            "layer": normalize_layer_name(None, Some(y_val)),
        }))
    }

    /// Remove a pin (`slot` in `0..6`): sets `Type = Invalid` and clears its `IsFit` bit.
    pub fn remove_game_pin(&mut self, slot: usize) -> Result<Value, MemoryError> {
        if slot >= 6 {
            return Err(MemoryError::BadInput("Invalid pin slot.".into()));
        }
        let gdm = self.require_ready_write()?;
        let typ_bufs = self
            .gd_arr_bufs(gdm, TableType::EnumArr, "MapData.IconData.MapPinData.Type")
            .ok_or_else(|| MemoryError::NotReady("Pin table not found.".into()))?;
        if slot >= typ_bufs.0 as usize {
            return Err(MemoryError::NotReady("Pin slot out of bounds.".into()));
        }
        if !self.write_arr_both(
            typ_bufs,
            (slot * 4) as u64,
            &mmh3("Invalid", 0).to_le_bytes(),
        ) {
            return Err(MemoryError::Io("Failed to remove pin.".into()));
        }
        if let Some(fit_bufs) =
            self.gd_arr_bufs(gdm, TableType::BoolArr, "MapData.IconData.MapPinData.IsFit")
            && let Some(fit_word) = self.read_u32(fit_bufs.1)
        {
            let cleared = fit_word & !(1u32 << slot);
            let _ = self.write_arr_both(fit_bufs, 0, &cleared.to_le_bytes());
        }
        Ok(json!({"slot": slot, "removed": true}))
    }

    /// Add a map stamp (`slot` in `0..300`). Writes `Pos`, then `Layer`, then `Type`.
    pub fn add_game_stamp(
        &mut self,
        stamp_type: &str,
        x: f64,
        z: f64,
        layer: &str,
    ) -> Result<Value, MemoryError> {
        if !STAMP_TYPES.contains(&stamp_type) {
            return Err(MemoryError::BadInput(format!(
                "Invalid stamp type: {stamp_type}"
            )));
        }
        let layer_enum = stamp_layer_to_enum(layer)
            .ok_or_else(|| MemoryError::BadInput(format!("Invalid layer: {layer}")))?;
        if !x.is_finite() || !z.is_finite() {
            return Err(MemoryError::BadInput(
                "Stamp coordinates must be finite numbers.".into(),
            ));
        }
        let x = x.clamp(-5500.0, 5500.0);
        let z = z.clamp(-4500.0, 4500.0);

        let gdm = self.require_ready_write()?;
        let pos_bufs = self
            .gd_arr_bufs(gdm, TableType::Vec2Arr, "MapData.IconData.StampData.Pos")
            .ok_or_else(|| MemoryError::NotReady("Stamp position table not found.".into()))?;
        let typ_bufs = self
            .gd_arr_bufs(gdm, TableType::EnumArr, "MapData.IconData.StampData.Type")
            .ok_or_else(|| MemoryError::NotReady("Stamp type table not found.".into()))?;
        let lyr_bufs = self
            .gd_arr_bufs(gdm, TableType::EnumArr, "MapData.IconData.StampData.Layer")
            .ok_or_else(|| MemoryError::NotReady("Stamp layer table not found.".into()))?;

        let n = pos_bufs.0.min(typ_bufs.0).min(lyr_bufs.0).min(300) as usize;
        let typ_raw = self
            .read_bytes(typ_bufs.1, n * 4)
            .ok_or_else(|| MemoryError::Io("Failed to read stamp slots.".into()))?;
        let invalid_hash = mmh3("Invalid", 0);
        let slot = typ_raw
            .as_chunks::<4>()
            .0
            .iter()
            .position(|&c| u32::from_le_bytes(c) == invalid_hash)
            .ok_or_else(|| {
                MemoryError::BadInput("All 300 in-game stamp slots are in use.".into())
            })?;

        let mut pos_bytes = [0u8; 8];
        pos_bytes[0..4].copy_from_slice(&(x as f32).to_le_bytes());
        pos_bytes[4..8].copy_from_slice(&(z as f32).to_le_bytes());

        if !self.write_arr_both(pos_bufs, (slot * 8) as u64, &pos_bytes) {
            return Err(MemoryError::Io("Failed to write stamp position.".into()));
        }
        if !self.write_arr_both(
            lyr_bufs,
            (slot * 4) as u64,
            &mmh3(layer_enum, 0).to_le_bytes(),
        ) {
            return Err(MemoryError::Io("Failed to write stamp layer.".into()));
        }
        if !self.write_arr_both(
            typ_bufs,
            (slot * 4) as u64,
            &mmh3(stamp_type, 0).to_le_bytes(),
        ) {
            return Err(MemoryError::Io("Failed to write stamp type.".into()));
        }

        Ok(json!({
            "slot": slot,
            "type": stamp_type,
            "x": round_2(x),
            "z": round_2(z),
            "layer": layer,
        }))
    }

    /// Remove a stamp (`slot` in `0..300`) by setting `Type = Invalid`.
    pub fn remove_game_stamp(&mut self, slot: usize) -> Result<Value, MemoryError> {
        if slot >= 300 {
            return Err(MemoryError::BadInput("Invalid stamp slot.".into()));
        }
        let gdm = self.require_ready_write()?;
        let typ_bufs = self
            .gd_arr_bufs(gdm, TableType::EnumArr, "MapData.IconData.StampData.Type")
            .ok_or_else(|| MemoryError::NotReady("Stamp table not found.".into()))?;
        if slot >= typ_bufs.0 as usize {
            return Err(MemoryError::NotReady("Stamp slot out of bounds.".into()));
        }
        if !self.write_arr_both(
            typ_bufs,
            (slot * 4) as u64,
            &mmh3("Invalid", 0).to_le_bytes(),
        ) {
            return Err(MemoryError::Io("Failed to remove stamp.".into()));
        }
        Ok(json!({"slot": slot, "removed": true}))
    }
}

struct LiveInner {
    #[cfg(target_os = "linux")]
    direct: Option<GameMemoryReader<linux::LinuxProcessMemory>>,
    #[cfg(windows)]
    direct: Option<GameMemoryReader<windows::WindowsProcessMemory>>,
    denied_pid: Option<u32>,
    last_probe: Option<Instant>,
    socket: ControlSocketClient,
    control_state: Option<SocketState>,
    last_telemetry_poll: Option<Instant>,
    direct_trail: TrailTracker,
    socket_trail: TrailTracker,
    live_layout: String,
    active_pid: Option<u32>,
    hmap: HeightmapCache,
}

/// Thread-safe unified live reader: tries direct OS memory access first (pinning `--launch` PID
/// when provided), and falls back automatically to the persistent read-only control socket.
pub struct LiveMemoryManager {
    game_dir: Option<PathBuf>,
    pinned_pid: Option<u32>,
    direct_enabled: bool,
    inner: Mutex<LiveInner>,
}

impl LiveMemoryManager {
    pub fn new(game_dir: Option<PathBuf>, pinned_pid: Option<u32>) -> Self {
        let ini = game_dir
            .as_deref()
            .map(TotkIni::load_from_game_dir)
            .unwrap_or_default();
        let control_port = ini.effective_control_port();
        let direct_enabled = std::env::var("TOTK_LINUX_MEMORY")
            .ok()
            .map(|v| {
                !matches!(
                    v.trim().to_ascii_lowercase().as_str(),
                    "0" | "false" | "no" | "off"
                )
            })
            .unwrap_or(true);
        let socket = ControlSocketClient::new(control_port);
        let layout = socket.layout_label();
        Self {
            game_dir,
            pinned_pid,
            direct_enabled,
            inner: Mutex::new(LiveInner {
                #[cfg(any(target_os = "linux", windows))]
                direct: None,
                denied_pid: None,
                last_probe: None,
                socket,
                control_state: None,
                last_telemetry_poll: None,
                direct_trail: TrailTracker::default(),
                socket_trail: TrailTracker::default(),
                live_layout: layout,
                active_pid: None,
                hmap: HeightmapCache::default(),
            }),
        }
    }

    pub fn set_pinned_pid(&self, pid: Option<u32>) {
        // Note: only called right after spawning --launch before polling begins.
        if let Ok(mut g) = self.inner.lock() {
            g.denied_pid = None;
            g.last_probe = None;
            g.active_pid = pid;
        }
    }

    pub fn live_layout(&self) -> String {
        self.inner.lock().unwrap().live_layout.clone()
    }

    pub fn active_pid(&self) -> Option<u32> {
        self.inner.lock().unwrap().active_pid
    }

    pub fn cached_control_telemetry(&self) -> Option<SocketState> {
        self.inner.lock().unwrap().control_state.clone()
    }

    /// Poll `state` telemetry from the local control socket (throttled: 1s when live, 5s on error).
    pub fn read_control_telemetry(&self) -> Option<SocketState> {
        if self.pinned_pid == Some(0) {
            return None;
        }
        let mut g = self.inner.lock().unwrap();
        let now = Instant::now();
        let interval = if g.control_state.is_some() {
            TELEMETRY_OK_INTERVAL
        } else {
            TELEMETRY_ERR_INTERVAL
        };
        if g.last_telemetry_poll
            .is_some_and(|t| now.duration_since(t) < interval)
        {
            return g.control_state.clone();
        }
        g.last_telemetry_poll = Some(now);
        g.control_state = g.socket.read_state();
        g.control_state.clone()
    }

    pub fn session_trail(&self) -> Vec<Value> {
        let g = self.inner.lock().unwrap();
        if !g.direct_trail.is_empty() {
            g.direct_trail.to_json_vec()
        } else {
            g.socket_trail.to_json_vec()
        }
    }

    pub fn trail_tail(&self, n: usize) -> Vec<Value> {
        let g = self.inner.lock().unwrap();
        if !g.direct_trail.is_empty() {
            g.direct_trail.tail_json(n)
        } else {
            g.socket_trail.tail_json(n)
        }
    }

    #[cfg(target_os = "linux")]
    fn ensure_direct_locked(&self, g: &mut LiveInner) -> bool {
        if !self.direct_enabled {
            return false;
        }
        if let Some(ref d) = g.direct {
            if d.is_alive() {
                return true;
            }
            g.direct = None;
        }
        let now = Instant::now();
        if g.denied_pid.is_some()
            && g.last_probe
                .is_some_and(|t| now.duration_since(t) < DIRECT_RETRY_INTERVAL)
        {
            return false;
        }
        let Some(pid) = self.pinned_pid.or_else(linux::find_totk_pid_linux) else {
            g.denied_pid = None;
            return false;
        };
        let layout = detect_main_layout(self.game_dir.as_deref());
        g.last_probe = Some(now);
        if !linux::can_read_process_memory_linux(pid, layout.main_base) {
            g.denied_pid = Some(pid);
            return false;
        }
        g.denied_pid = None;
        let mem = linux::LinuxProcessMemory::attach(pid);
        g.direct = Some(GameMemoryReader::new(mem, layout));
        true
    }

    #[cfg(not(target_os = "linux"))]
    fn ensure_direct_locked(&self, _g: &mut LiveInner) -> bool {
        false
    }

    pub fn read_live_pose(&self) -> Option<Value> {
        let mut g = self.inner.lock().unwrap();
        if self.ensure_direct_locked(&mut g) {
            #[cfg(target_os = "linux")]
            if let Some(mut direct) = g.direct.take() {
                let pose = direct.read_live_pose(&mut g.direct_trail);
                if let Some(p) = pose {
                    g.active_pid = Some(direct.pid());
                    let lbl = direct.live_layout();
                    g.live_layout = if lbl.starts_with("linux-") {
                        lbl.to_string()
                    } else {
                        format!("linux-proc-{lbl}")
                    };
                    g.direct = Some(direct);
                    return Some(p);
                }
                // Lost connection; drop and fall back.
            }
        }
        g.active_pid = None;
        g.live_layout = g.socket.layout_label();
        let (val, pose_opt) = g.socket.read_live_pose()?;
        if let Some(p) = pose_opt {
            g.socket_trail.append(p.x, p.y, p.z, p.layer);
        }
        Some(val)
    }

    pub fn read_full_snapshot(
        &self,
        map_data: Option<&Value>,
        quests_data: Option<&Value>,
        catalog_data: Option<&Value>,
        save_guids: Option<&HashSet<String>>,
        album: Option<&Value>,
    ) -> Option<Value> {
        let mut g = self.inner.lock().unwrap();
        if !self.ensure_direct_locked(&mut g) {
            return None;
        }
        #[cfg(target_os = "linux")]
        if let Some(mut direct) = g.direct.take() {
            let snap = direct.read_full_snapshot(
                &mut g.direct_trail,
                map_data,
                quests_data,
                catalog_data,
                save_guids,
                album,
            );
            g.direct = Some(direct);
            return snap;
        }
        None
    }

    pub fn set_game_pin(
        &self,
        color: &str,
        x: f64,
        z: f64,
        layer: &str,
        y: Option<f64>,
    ) -> Result<Value, MemoryError> {
        let mut g = self.inner.lock().unwrap();
        if !self.ensure_direct_locked(&mut g) {
            return Err(MemoryError::NotReady(
                "Pin editing on Linux requires direct memory access (start with --launch).".into(),
            ));
        }
        #[cfg(target_os = "linux")]
        if let Some(mut direct) = g.direct.take() {
            let game_dir = self.game_dir.clone();
            let res = direct.set_game_pin(color, x, z, layer, y, |lyr, px, pz| {
                game_dir
                    .as_deref()
                    .and_then(|d| open_romfs(d, false).ok())
                    .map(|r| g.hmap.sample(&r, lyr, px, pz))
                    .unwrap_or(match lyr {
                        "sky" => 1400.0,
                        "depths" => -550.0,
                        _ => 150.0,
                    })
            });
            g.direct = Some(direct);
            return res;
        }
        Err(MemoryError::NotReady(
            "Direct memory reader unavailable.".into(),
        ))
    }

    pub fn remove_game_pin(&self, slot: usize) -> Result<Value, MemoryError> {
        let mut g = self.inner.lock().unwrap();
        if !self.ensure_direct_locked(&mut g) {
            return Err(MemoryError::NotReady(
                "Pin editing on Linux requires direct memory access (start with --launch).".into(),
            ));
        }
        #[cfg(target_os = "linux")]
        if let Some(mut direct) = g.direct.take() {
            let res = direct.remove_game_pin(slot);
            g.direct = Some(direct);
            return res;
        }
        Err(MemoryError::NotReady(
            "Direct memory reader unavailable.".into(),
        ))
    }

    pub fn add_game_stamp(
        &self,
        stamp_type: &str,
        x: f64,
        z: f64,
        layer: &str,
    ) -> Result<Value, MemoryError> {
        let mut g = self.inner.lock().unwrap();
        if !self.ensure_direct_locked(&mut g) {
            return Err(MemoryError::NotReady(
                "Stamp editing on Linux requires direct memory access (start with --launch)."
                    .into(),
            ));
        }
        #[cfg(target_os = "linux")]
        if let Some(mut direct) = g.direct.take() {
            let res = direct.add_game_stamp(stamp_type, x, z, layer);
            g.direct = Some(direct);
            return res;
        }
        Err(MemoryError::NotReady(
            "Direct memory reader unavailable.".into(),
        ))
    }

    pub fn remove_game_stamp(&self, slot: usize) -> Result<Value, MemoryError> {
        let mut g = self.inner.lock().unwrap();
        if !self.ensure_direct_locked(&mut g) {
            return Err(MemoryError::NotReady(
                "Stamp editing on Linux requires direct memory access (start with --launch)."
                    .into(),
            ));
        }
        #[cfg(target_os = "linux")]
        if let Some(mut direct) = g.direct.take() {
            let res = direct.remove_game_stamp(slot);
            g.direct = Some(direct);
            return res;
        }
        Err(MemoryError::NotReady(
            "Direct memory reader unavailable.".into(),
        ))
    }
}
