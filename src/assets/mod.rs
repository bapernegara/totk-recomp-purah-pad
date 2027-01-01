//! Asset extractor and `CACHE_VERSION = 5` builder (tiles, icons, masks, map, quests, catalog).

pub mod catalog;
pub mod icons;
pub mod map_data;
pub mod quests;
pub mod tiles;

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thiserror::Error;

use crate::CACHE_VERSION;
use crate::config::TotkIni;
use crate::formats::FormatError;
use crate::formats::byml::{BymlValue, parse_byml};
use crate::formats::msbt::parse_msbt;
use crate::formats::romfs::Romfs;
use crate::formats::sarc::parse_sarc;

pub use tiles::{HeightmapCache, TileIndex};

#[derive(Debug, Error)]
pub enum AssetError {
    #[error("format error: {0}")]
    Format(#[from] FormatError),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("image error: {0}")]
    Image(#[from] image::ImageError),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("missing required RomFS asset: {0}")]
    Missing(String),
}

/// Progress snapshot exposed via `/api/status`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BuildStatus {
    pub state: String, // idle | building | ready | error
    pub step: String,
    pub progress: usize,
    pub total: usize,
    pub message: String,
    pub error: String,
}

impl BuildStatus {
    pub fn idle() -> Self {
        Self {
            state: "idle".into(),
            ..Default::default()
        }
    }
}

/// Shared progress tracker updated by `build_all`.
#[derive(Clone, Default)]
pub struct StatusReporter {
    inner: Arc<Mutex<BuildStatus>>,
}

impl StatusReporter {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(BuildStatus::idle())),
        }
    }

    pub fn snapshot(&self) -> BuildStatus {
        self.inner.lock().unwrap().clone()
    }

    pub fn update(&self, f: impl FnOnce(&mut BuildStatus)) {
        let mut s = self.inner.lock().unwrap();
        f(&mut s);
    }
}

/// Per-key singleflight lock table to prevent concurrent duplicate on-demand decodes.
#[derive(Default)]
pub struct Singleflight {
    locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
}

impl Singleflight {
    pub fn lock_for(&self, key: &str) -> Arc<Mutex<()>> {
        let mut map = self.locks.lock().unwrap();
        map.entry(key.to_string())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }
}

/// Derived cache directory paths under `<root>/cache/`.
#[derive(Debug, Clone)]
pub struct CachePaths {
    pub cache_dir: PathBuf,
    pub tiles_dir: PathBuf,
    pub icons_dir: PathBuf,
    pub masks_dir: PathBuf,
    pub meta_path: PathBuf,
    pub map_data_path: PathBuf,
    pub entities_path: PathBuf,
    pub quests_path: PathBuf,
    pub catalog_path: PathBuf,
}

impl CachePaths {
    pub fn from_root(cache_dir: &Path) -> Self {
        Self {
            cache_dir: cache_dir.to_path_buf(),
            tiles_dir: cache_dir.join("tiles"),
            icons_dir: cache_dir.join("icons"),
            masks_dir: cache_dir.join("masks"),
            meta_path: cache_dir.join("meta.json"),
            map_data_path: cache_dir.join("map_data.json"),
            entities_path: cache_dir.join("entities.json"),
            quests_path: cache_dir.join("quests.json"),
            catalog_path: cache_dir.join("catalog.json"),
        }
    }

    pub fn ensure_dirs(&self) -> std::io::Result<()> {
        for d in [
            &self.cache_dir,
            &self.tiles_dir,
            &self.icons_dir,
            &self.masks_dir,
        ] {
            fs::create_dir_all(d)?;
        }
        Ok(())
    }
}

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Generate a collision-free sibling temp path for atomic writes.
pub fn unique_temp_path(target: &Path, ext: &str) -> PathBuf {
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let stem = target.file_name().and_then(|s| s.to_str()).unwrap_or("tmp");
    target.with_file_name(format!(".{stem}.{}.{seq}.{ext}.part", std::process::id()))
}

pub fn write_json_atomic(path: &Path, val: &Value) -> Result<(), AssetError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = unique_temp_path(path, "json");
    let bytes = serde_json::to_vec(val)?;
    fs::write(&tmp, bytes)?;
    fs::rename(&tmp, path)?;
    Ok(())
}

pub fn save_png_atomic(path: &Path, img: &image::RgbaImage) -> Result<(), AssetError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = unique_temp_path(path, "png");
    img.save_with_format(&tmp, image::ImageFormat::Png)?;
    fs::rename(&tmp, path)?;
    Ok(())
}

#[inline]
pub(crate) fn basename(path: Option<&str>) -> &str {
    let Some(p) = path else {
        return "";
    };
    let tail = p.rsplit('/').next().unwrap_or(p);
    tail.split('.').next().unwrap_or(tail)
}

#[inline]
pub(crate) fn round_places(val: f64, places: i32) -> f64 {
    let factor = 10_f64.powi(places);
    let r = (val * factor).round_ties_even() / factor;
    if r == 0.0 { 0.0 } else { r }
}

#[inline]
pub(crate) fn round_int(val: f64) -> i64 {
    val.round_ties_even() as i64
}

#[inline]
pub(crate) fn pos_json(t: [f64; 3]) -> Value {
    json!({
        "x": round_places(t[0], 2),
        "y": round_places(t[1], 2),
        "z": round_places(t[2], 2),
    })
}

#[inline]
pub(crate) fn dist3(a: [f64; 3], b: [f64; 3]) -> f64 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    (dx * dx + dy * dy + dz * dz).sqrt()
}

#[inline]
pub(crate) fn ltxt<'a>(lang: &str, en: &'a str, pt: &'a str) -> &'a str {
    if lang == "USpt" { pt } else { en }
}

pub(crate) fn parse_vec3_byml(val: Option<&BymlValue>) -> Option<[f64; 3]> {
    let arr = val?.as_array()?;
    if arr.len() < 3 {
        return None;
    }
    Some([arr[0].as_f64()?, arr[1].as_f64()?, arr[2].as_f64()?])
}

pub(crate) fn read_msbt_from_mals(
    mals: &HashMap<String, &[u8]>,
    name: &str,
) -> HashMap<String, String> {
    let key = format!("{name}.msbt");
    mals.get(&key)
        .and_then(|bytes| parse_msbt(bytes).ok())
        .unwrap_or_default()
}

pub fn product_version_key<'a>(path: &'a str, prefix: &str, suffix: &str) -> (i64, &'a str) {
    let mid = path
        .strip_prefix(prefix)
        .and_then(|s| s.strip_suffix(suffix))
        .unwrap_or("");
    let head = mid.split('.').next().unwrap_or("");
    let digits: String = head.chars().filter(|c| c.is_ascii_digit()).collect();
    let num = digits.parse::<i64>().unwrap_or(-1);
    (num, path)
}

pub fn pick_latest_product<'a>(romfs: &'a Romfs, prefix: &str, suffix: &str) -> Option<&'a str> {
    romfs
        .find(prefix, suffix)
        .into_iter()
        .max_by_key(|&p| product_version_key(p, prefix, suffix))
}

pub fn detect_romfs_version(romfs: &Romfs) -> String {
    const PROBES: &[(&str, &str)] = &[
        ("GameData/GameDataList.Product.", ".byml.zs"),
        ("RSDB/PouchActorInfo.Product.", ".rstbl.byml.zs"),
        ("RSDB/Challenge.Product.", ".rstbl.byml.zs"),
        ("RSDB/Location.Product.", ".rstbl.byml.zs"),
    ];
    let mut best = -1i64;
    for &(prefix, suffix) in PROBES {
        if let Some(picked) = pick_latest_product(romfs, prefix, suffix) {
            let (num, _) = product_version_key(picked, prefix, suffix);
            best = best.max(num);
        }
    }
    if best >= 100 {
        let s = best.to_string();
        if s.len() == 3 {
            let b = s.as_bytes();
            return format!("{}.{}.{}", b[0] as char, b[1] as char, b[2] as char);
        }
        return s;
    }
    "unknown".to_string()
}

pub fn is_cache_ready(
    paths: &CachePaths,
    game_dir: &Path,
    lang: &str,
    overlay_fingerprint: &str,
    game_version: Option<&str>,
) -> bool {
    let Ok(raw) = fs::read_to_string(&paths.meta_path) else {
        return false;
    };
    let Ok(meta) = serde_json::from_str::<Value>(&raw) else {
        return false;
    };
    if let Some(ver) = game_version
        && meta.get("game_version").and_then(Value::as_str) != Some(ver)
    {
        return false;
    }
    let meta_fp = meta
        .get("overlay_fingerprint")
        .and_then(Value::as_str)
        .unwrap_or("");
    meta.get("cache_version").and_then(Value::as_u64) == Some(u64::from(CACHE_VERSION))
        && meta.get("lang").and_then(Value::as_str) == Some(lang)
        && meta.get("game_dir").and_then(Value::as_str) == Some(&game_dir.to_string_lossy())
        && meta_fp == overlay_fingerprint
        && paths.map_data_path.is_file()
        && paths.entities_path.is_file()
        && paths.quests_path.is_file()
        && paths.catalog_path.is_file()
        && paths.masks_dir.join("region_Tower01.png").is_file()
        && paths.masks_dir.join("border_Tower01.png").is_file()
        && paths.icons_dir.join("map/entity_npc_quest.png").is_file()
        && paths.tiles_dir.join("surface_fog/2/5_4.png").is_file()
}

/// Open RomFS for `game_dir`, optionally layering read-only `totk.ini` `[mods]` overlays.
pub fn open_romfs(game_dir: &Path, use_mod_overlays: bool) -> Result<Romfs, AssetError> {
    let overlays = if use_mod_overlays {
        let ini = TotkIni::load_from_game_dir(game_dir);
        crate::config::discover_mod_overlays(game_dir, &ini)
    } else {
        Vec::new()
    };
    Ok(Romfs::open(&game_dir.join("romfs"), &overlays)?)
}

/// Build the full `CACHE_VERSION = 5` asset cache in parallel using `rayon`.
pub fn build_all(
    game_dir: &Path,
    paths: &CachePaths,
    lang: &str,
    force: bool,
    use_mod_overlays: bool,
    reporter: &StatusReporter,
) -> Result<Value, AssetError> {
    paths.ensure_dirs()?;
    let t0 = Instant::now();
    reporter.update(|s| {
        s.state = "building".into();
        s.step = "init".into();
        s.progress = 0;
        s.total = 100;
        s.message = "Opening game RomFS...".into();
        s.error.clear();
    });

    let res = (|| -> Result<Value, AssetError> {
        let romfs = open_romfs(game_dir, use_mod_overlays)?;
        let fp = romfs.overlay_fingerprint();
        if !force && is_cache_ready(paths, game_dir, lang, fp, None) {
            let meta: Value = serde_json::from_str(&fs::read_to_string(&paths.meta_path)?)?;
            reporter.update(|s| {
                s.state = "ready".into();
                s.step = "done".into();
                s.progress = 1;
                s.total = 1;
                s.message = "Ready".into();
            });
            return Ok(meta);
        }

        let tile_index = TileIndex::from_romfs(&romfs);
        tiles::build_overview_tiles(&romfs, &tile_index, &paths.tiles_dir, reporter)?;
        icons::build_map_icons(&romfs, &paths.icons_dir, force, reporter)?;
        icons::build_open_masks(&romfs, &paths.masks_dir, force, reporter)?;

        let game_version = detect_romfs_version(&romfs);
        let mals_prefix = format!("Mals/{lang}.Product.");
        let mals_path = pick_latest_product(&romfs, &mals_prefix, ".sarc.zs")
            .or_else(|| pick_latest_product(&romfs, "Mals/USen.Product.", ".sarc.zs"))
            .or_else(|| pick_latest_product(&romfs, "Mals/", ".sarc.zs"))
            .ok_or_else(|| AssetError::Missing(format!("Mals/*.sarc.zs for {lang}")))?
            .to_string();
        let mals_bytes = romfs.read(&mals_path)?;
        let mals = parse_sarc(&mals_bytes)?;

        reporter.update(|s| {
            s.step = "gamedata".into();
            s.progress = 0;
            s.total = 100;
            s.message = "Reading GameDataList...".into();
        });
        let gd_path = pick_latest_product(&romfs, "GameData/GameDataList.Product.", ".byml.zs")
            .ok_or_else(|| AssetError::Missing("GameData/GameDataList.Product.*.byml.zs".into()))?
            .to_string();
        let gd_doc = parse_byml(&romfs.read(&gd_path)?)?;
        let gd = gd_doc
            .get("Data")
            .and_then(BymlValue::as_dict)
            .ok_or_else(|| AssetError::Missing("GameDataList.Data dict".into()))?;

        let pouch_rows: Vec<BymlValue> =
            match pick_latest_product(&romfs, "RSDB/PouchActorInfo.Product.", ".rstbl.byml.zs") {
                Some(p) => match parse_byml(&romfs.read(p)?)? {
                    BymlValue::Array(arr) => arr,
                    _ => Vec::new(),
                },
                None => Vec::new(),
            };

        let quests_data = quests::build_quests_data(&romfs, &mals, gd, paths, reporter)?;
        let (map_data, entities, chest_drops) = map_data::build_map_data(
            &romfs,
            &mals,
            gd,
            &pouch_rows,
            Some(&quests_data),
            lang,
            paths,
            reporter,
        )?;
        let catalog = catalog::build_catalog(
            &romfs,
            &mals,
            &pouch_rows,
            Some(&map_data),
            Some(&entities),
            Some(&chest_drops),
            lang,
            paths,
            reporter,
        )?;

        let built_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let mut meta = json!({
            "cache_version": CACHE_VERSION,
            "game_version": game_version,
            "game_dir": game_dir.to_string_lossy(),
            "lang": lang,
            "built_at": built_at,
            "elapsed_s": round_places(t0.elapsed().as_secs_f64(), 2),
            "counts": {
                "shrines": map_data["shrines"].as_array().map_or(0, Vec::len),
                "lightroots": map_data["lightroots"].as_array().map_or(0, Vec::len),
                "shops": map_data["shops"].as_array().map_or(0, Vec::len),
                "stables": map_data["stables"].as_array().map_or(0, Vec::len),
                "hidden_koroks": map_data["hidden_koroks"].as_array().map_or(0, Vec::len),
                "carry_koroks": map_data["carry_koroks"].as_array().map_or(0, Vec::len),
                "npc_quests": entities["npc_quests"].as_object().map_or(0, |o| o.len()),
                "quests": quests_data["quests"].as_array().map_or(0, Vec::len),
                "items": catalog["items"].as_object().map_or(0, |o| o.len()),
                "compendium": catalog["compendium"].as_array().map_or(0, Vec::len),
                "profiles": catalog["profiles"].as_array().map_or(0, Vec::len),
                "recipes": catalog["recipes"].as_array().map_or(0, Vec::len),
                "memories": catalog["memories"].as_array().map_or(0, Vec::len),
            }
        });
        if !fp.is_empty() {
            meta["overlay_fingerprint"] = Value::String(fp.to_string());
            meta["active_overlays"] = json!(romfs.active_overlays());
        }
        write_json_atomic(&paths.meta_path, &meta)?;
        reporter.update(|s| {
            s.state = "ready".into();
            s.step = "done".into();
            s.progress = 100;
            s.total = 100;
            s.message = "Purah Pad ready!".into();
        });
        Ok(meta)
    })();

    if let Err(ref e) = res {
        let msg = e.to_string();
        reporter.update(|s| {
            s.state = "error".into();
            s.error = msg;
            s.message = "Failed to extract RomFS data".into();
        });
    }
    res
}
