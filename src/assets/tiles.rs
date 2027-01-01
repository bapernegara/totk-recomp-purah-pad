//! Map tile indexing, parallel overview decoding, on-demand LOD decoding, and heightmaps.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use rayon::prelude::*;

use super::{AssetError, Singleflight, StatusReporter, round_places, save_png_atomic};
use crate::formats::bntx::decode_bntx_image;
use crate::formats::romfs::Romfs;

pub type TileKey = (String, u8, u8, u8); // (layer, lod, col, row)
type RevScore = (usize, isize, usize, String);
type FogScore = (u8, usize, String);
type HeightmapGrid = (usize, usize, Vec<u8>);

/// Coordinates identifying a single map tile request.
#[derive(Debug, Clone, Copy)]
pub struct TileCoord<'a> {
    pub layer: &'a str,
    pub lod: u8,
    pub col: u8,
    pub row: u8,
}

pub fn layer_code(layer: &str) -> Option<&'static str> {
    match layer {
        "surface" | "surface_fog" => Some("G"),
        "sky" | "sky_fog" => Some("S"),
        "depths" => Some("U"),
        _ => None,
    }
}

fn layer_from_code(code: char) -> Option<&'static str> {
    match code {
        'G' => Some("surface"),
        'S' => Some("sky"),
        'U' => Some("depths"),
        _ => None,
    }
}

/// Parse `UI/Map/MainField/([GSU])_(\d\d)-(\d\d)_(\d\d)((?:_[TFAB]+)*)\.bntx\.zs`.
fn parse_tile_path(path: &str) -> Option<(char, u8, u8, u8, &str)> {
    let rest = path.strip_prefix("UI/Map/MainField/")?;
    let stem = rest.strip_suffix(".bntx.zs")?;
    let b = stem.as_bytes();
    if b.len() < 10 || b[1] != b'_' || b[4] != b'-' || b[7] != b'_' {
        return None;
    }
    let l_code = b[0] as char;
    if !matches!(l_code, 'G' | 'S' | 'U') {
        return None;
    }
    let col = stem.get(2..4)?.parse::<u8>().ok()?;
    let row = stem.get(5..7)?.parse::<u8>().ok()?;
    let lod = stem.get(8..10)?.parse::<u8>().ok()?;
    let suffix = stem.get(10..)?;
    if !suffix.is_empty() {
        for part in suffix.split('_').skip(1) {
            if part.is_empty() || !part.bytes().all(|c| matches!(c, b'T' | b'F' | b'A' | b'B')) {
                return None;
            }
        }
        if !suffix.starts_with('_') {
            return None;
        }
    }
    Some((l_code, col, row, lod, suffix))
}

/// Pre-indexed RomFS tile paths for revealed and fog layers.
pub struct TileIndex {
    pub revealed: HashMap<TileKey, String>,
    pub fog: HashMap<TileKey, String>,
}

impl TileIndex {
    pub fn from_romfs(romfs: &Romfs) -> Self {
        let mut rev_best: HashMap<TileKey, (RevScore, String)> = HashMap::new();
        let mut fog_best: HashMap<TileKey, (FogScore, String)> = HashMap::new();

        for path in romfs.find("UI/Map/MainField/", ".bntx.zs") {
            let Some((l_code, col, row, lod, suffix)) = parse_tile_path(path) else {
                continue;
            };
            let Some(base_layer) = layer_from_code(l_code) else {
                continue;
            };
            let parts: Vec<&str> = suffix.split('_').filter(|s| !s.is_empty()).collect();

            // Revealed variant selection
            let letters: String = parts.concat();
            let t_cnt = letters.bytes().filter(|&c| c == b'T').count() as isize;
            let f_cnt = letters.bytes().filter(|&c| c == b'F').count() as isize;
            let a_cnt = letters.bytes().filter(|&c| c == b'A').count();
            let rev_score = (parts.len(), t_cnt - f_cnt, a_cnt, suffix.to_string());
            let rev_key = (base_layer.to_string(), lod, col, row);
            if rev_best
                .get(&rev_key)
                .is_none_or(|(best, _)| rev_score > *best)
            {
                rev_best.insert(rev_key, (rev_score, path.to_string()));
            }

            // Fog variant selection (G / S only, parts[0] all 'F')
            if matches!(l_code, 'G' | 'S')
                && let Some(&first) = parts.first()
                && !first.is_empty()
                && first.bytes().all(|c| c == b'F')
            {
                let sub = parts[1..].concat();
                let fog_score = (
                    u8::from(sub.starts_with('A')),
                    first.len(),
                    suffix.to_string(),
                );
                let fog_key = (format!("{base_layer}_fog"), lod, col, row);
                if fog_best
                    .get(&fog_key)
                    .is_none_or(|(best, _)| fog_score > *best)
                {
                    fog_best.insert(fog_key, (fog_score, path.to_string()));
                }
            }
        }

        Self {
            revealed: rev_best.into_iter().map(|(k, (_, p))| (k, p)).collect(),
            fog: fog_best.into_iter().map(|(k, (_, p))| (k, p)).collect(),
        }
    }

    pub fn lookup(&self, layer: &str, lod: u8, col: u8, row: u8) -> Option<&str> {
        let map = if layer.ends_with("_fog") {
            &self.fog
        } else {
            &self.revealed
        };
        map.get(&(layer.to_string(), lod, col, row))
            .map(String::as_str)
    }
}

/// Pre-decode all 600 LOD 2 overview tiles in parallel with `rayon`.
pub fn build_overview_tiles(
    romfs: &Romfs,
    index: &TileIndex,
    tiles_dir: &Path,
    reporter: &StatusReporter,
) -> Result<(), AssetError> {
    let mut tasks: Vec<(String, PathBuf)> = Vec::new();
    for map in [&index.revealed, &index.fog] {
        for ((layer, lod, col, row), rpath) in map {
            if *lod != 2 {
                continue;
            }
            let out_path = tiles_dir
                .join(layer)
                .join("2")
                .join(format!("{col}_{row}.png"));
            if !out_path.is_file() {
                tasks.push((rpath.clone(), out_path));
            }
        }
    }
    tasks.sort_by(|a, b| a.1.cmp(&b.1));

    let total = tasks.len();
    reporter.update(|s| {
        s.step = "tiles".into();
        s.progress = 0;
        s.total = total;
        s.message = format!("Generating map tiles (0/{total})...");
    });
    if tasks.is_empty() {
        return Ok(());
    }

    let done = AtomicUsize::new(0);
    tasks
        .par_iter()
        .try_for_each(|(rpath, out_path)| -> Result<(), AssetError> {
            let raw = romfs.read(rpath)?;
            let img = decode_bntx_image(&raw, None)?;
            save_png_atomic(out_path, &img)?;
            let n = done.fetch_add(1, Ordering::Relaxed) + 1;
            if n.is_multiple_of(25) || n == total {
                reporter.update(|s| {
                    s.progress = n;
                    s.message = format!("Generating map tiles ({n}/{total})...");
                });
            }
            Ok(())
        })?;
    Ok(())
}

/// Return cached tile path, decoding on-demand with per-tile singleflight locking.
pub fn get_or_decode_tile(
    romfs: &Romfs,
    index: &TileIndex,
    tiles_dir: &Path,
    sf: &Singleflight,
    coord: TileCoord<'_>,
) -> Option<PathBuf> {
    let TileCoord {
        layer,
        lod,
        col,
        row,
    } = coord;
    if layer_code(layer).is_none() || lod > 4 || col > 11 || row > 9 {
        return None;
    }
    let out_path = tiles_dir
        .join(layer)
        .join(lod.to_string())
        .join(format!("{col}_{row}.png"));
    if out_path.is_file() {
        return Some(out_path);
    }
    let key = format!("tile:{layer}:{lod}:{col}:{row}");
    let guard_arc = sf.lock_for(&key);
    let _guard = guard_arc.lock().unwrap();
    if out_path.is_file() {
        return Some(out_path);
    }
    let rpath = index.lookup(layer, lod, col, row)?;
    let raw = romfs.read(rpath).ok()?;
    let img = decode_bntx_image(&raw, None).ok()?;
    save_png_atomic(&out_path, &img).ok()?;
    Some(out_path)
}

/// Cached reader for `UI/Map/HeightMap/<L>_<CC>-<RR>.bhtmp.zs`.
#[derive(Default)]
pub struct HeightmapCache {
    entries: Mutex<HashMap<String, HeightmapGrid>>,
}

impl HeightmapCache {
    pub fn sample(&self, romfs: &Romfs, layer: &str, x: f64, z: f64) -> f64 {
        let fallback = match layer {
            "sky" => 1400.0,
            "depths" => -550.0,
            _ => 150.0,
        };
        let Some(code) = layer_code(layer) else {
            return fallback;
        };
        let col = (((x + 6000.0) / 1000.0).floor() as i32).clamp(0, 11);
        let row = (((z + 5000.0) / 1000.0).floor() as i32).clamp(0, 9);
        let rpath = format!("UI/Map/HeightMap/{code}_{col:02}-{row:02}.bhtmp.zs");

        let (w, h, raw) = {
            let mut map = self.entries.lock().unwrap();
            if let Some(cached) = map.get(&rpath) {
                cached.clone()
            } else {
                if !romfs.exists(&rpath) {
                    return fallback;
                }
                let Ok(bytes) = romfs.read(&rpath) else {
                    return fallback;
                };
                if bytes.len() < 16 {
                    return fallback;
                }
                let w = u32::from_le_bytes(bytes[0..4].try_into().unwrap()) as usize;
                let h = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
                let Some(needed) = w
                    .checked_mul(h)
                    .and_then(|n| n.checked_mul(8))
                    .and_then(|n| n.checked_add(16))
                else {
                    return fallback;
                };
                if bytes.len() < needed {
                    return fallback;
                }
                let entry = (w, h, bytes);
                map.insert(rpath, entry.clone());
                entry
            }
        };

        if w == 0 || h == 0 {
            return fallback;
        }
        let u = ((x - (-6000.0 + f64::from(col) * 1000.0)) / 1000.0).clamp(0.0, 0.9999);
        let v = ((z - (-5000.0 + f64::from(row) * 1000.0)) / 1000.0).clamp(0.0, 0.9999);
        let px = (u * w as f64) as usize;
        let py = (v * h as f64) as usize;

        let read_cell = |cx: usize, cy: usize| -> Option<f64> {
            let off = 16 + (cy * w + cx) * 8;
            let ht = f32::from_le_bytes(raw[off..off + 4].try_into().unwrap()) as f64;
            let valid = f32::from_le_bytes(raw[off + 4..off + 8].try_into().unwrap());
            if valid >= 0.5 && ht.is_finite() {
                Some(round_places(ht + 1.5, 2))
            } else {
                None
            }
        };

        if let Some(y) = read_cell(px, py) {
            return y;
        }
        for radius in 1i32..=6 {
            for dy in -radius..=radius {
                for dx in -radius..=radius {
                    if dx.abs() != radius && dy.abs() != radius {
                        continue;
                    }
                    let nx = px as i32 + dx;
                    let ny = py as i32 + dy;
                    if nx >= 0
                        && nx < w as i32
                        && ny >= 0
                        && ny < h as i32
                        && let Some(y) = read_cell(nx as usize, ny as usize)
                    {
                        return y;
                    }
                }
            }
        }
        fallback
    }
}
