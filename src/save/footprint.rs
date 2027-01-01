//! `footprint.sav` (Hero's Path) decoder and `album/` photo scanner.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use serde_json::{Value, json};

use super::{FOOTPRINT_COUNT_HASH, HEADER_MAGIC, SAVE_TYPE_HASH, SaveProgressReader, TABLE_START};

fn empty_footprint() -> Value {
    json!({
        "paths": {"surface": [], "sky": [], "depths": []},
        "deaths": [],
        "count": 0,
    })
}

/// Decode `footprint.sav` into per-layer polylines and death markers.
pub fn read_footprint_sav(fp_path: &Path) -> Value {
    let Ok(buf) = fs::read(fp_path) else {
        return empty_footprint();
    };
    read_footprint_bytes(&buf)
}

/// Decode raw `footprint.sav` bytes.
pub fn read_footprint_bytes(buf: &[u8]) -> Value {
    if buf.len() < 360 || u32::from_le_bytes(buf[0..4].try_into().unwrap()) != HEADER_MAGIC {
        return empty_footprint();
    }

    let mut count = 0u32;
    let mut pos = TABLE_START;
    while pos + 8 <= 344 {
        let h = u32::from_le_bytes(buf[pos..pos + 4].try_into().unwrap());
        let v = u32::from_le_bytes(buf[pos + 4..pos + 8].try_into().unwrap());
        pos += 8;
        if h == SAVE_TYPE_HASH {
            break;
        }
        if h == FOOTPRINT_COUNT_HASH {
            count = v;
            break;
        }
    }

    let mut cap = u32::from_le_bytes(buf[356..360].try_into().unwrap()) as usize;
    if cap > 200_000 || 360 + cap * 4 > buf.len() {
        cap = (buf.len() - 360) / 4;
    }
    let limit = if count > 0 {
        (count as usize).min(cap)
    } else {
        cap
    };

    let mut surface: Vec<Vec<[f64; 2]>> = Vec::new();
    let mut sky: Vec<Vec<[f64; 2]>> = Vec::new();
    let mut depths: Vec<Vec<[f64; 2]>> = Vec::new();
    let mut deaths: Vec<Value> = Vec::new();
    let mut cur_layer: Option<&'static str> = None;
    let mut cur_line: Vec<[f64; 2]> = Vec::new();
    let mut total_pts = 0usize;

    let push_line = |layer: &str,
                     line: Vec<[f64; 2]>,
                     surface: &mut Vec<Vec<[f64; 2]>>,
                     sky: &mut Vec<Vec<[f64; 2]>>,
                     depths: &mut Vec<Vec<[f64; 2]>>| {
        if line.len() >= 2 {
            match layer {
                "sky" => sky.push(line),
                "depths" => depths.push(line),
                _ => surface.push(line),
            }
        }
    };

    for i in 0..limit {
        let off = 360 + i * 4;
        let v = u32::from_le_bytes(buf[off..off + 4].try_into().unwrap());
        if v == 0 {
            if count == 0 {
                break;
            }
            continue;
        }
        total_pts += 1;

        let z_mag = ((v >> 20) & 0xFFF) as i32;
        let z_neg = (v >> 19) & 1 != 0;
        let z = if z_neg { -z_mag } else { z_mag } as f64;

        let x_mag = ((v >> 6) & 0x1FFF) as i32;
        let x_neg = (v >> 5) & 1 != 0;
        let x = if x_neg { -x_mag } else { x_mag } as f64;

        let layer = match (v >> 3) & 3 {
            0 => "sky",
            2 => "depths",
            _ => "surface",
        };
        let is_warp = (v >> 2) & 1 != 0;
        let is_death = (v >> 1) & 1 != 0;

        if is_death {
            deaths.push(json!({"x": x, "z": z, "layer": layer}));
        }

        let jump = cur_line
            .last()
            .is_some_and(|p| (x - p[0]).abs() > 250.0 || (z - p[1]).abs() > 250.0);
        if is_warp || Some(layer) != cur_layer || jump {
            if let Some(prev) = cur_layer {
                push_line(
                    prev,
                    std::mem::take(&mut cur_line),
                    &mut surface,
                    &mut sky,
                    &mut depths,
                );
            }
            cur_layer = Some(layer);
            cur_line.push([x, z]);
        } else if cur_line
            .last()
            .is_none_or(|p| (x - p[0]).abs() >= 4.0 || (z - p[1]).abs() >= 4.0)
        {
            cur_line.push([x, z]);
        }
    }

    if let Some(prev) = cur_layer {
        push_line(prev, cur_line, &mut surface, &mut sky, &mut depths);
    }

    json!({
        "paths": {
            "surface": surface,
            "sky": sky,
            "depths": depths,
        },
        "deaths": deaths,
        "count": total_pts,
    })
}

/// List photos saved in `profile/save/<uid>/album/` joined with `progress.sav` metadata.
pub fn read_album_photos(album_dir: Option<&Path>, sav: Option<&SaveProgressReader>) -> Value {
    let Some(dir) = album_dir.filter(|d| d.is_dir()) else {
        return Value::Array(Vec::new());
    };

    let mut by_idx: HashMap<i32, (String, String)> = HashMap::new();
    if let Some(s) = sav {
        let indices = s.get_int_array("AlbumData.Photograph.Index");
        let actors = s.get_str64_array("AlbumData.Photograph.ActorName");
        let locs = s.get_str64_array("AlbumData.Photograph.Location");
        for (pos_i, slot_idx) in indices.into_iter().enumerate() {
            if slot_idx >= 0 {
                let actor = actors.get(pos_i).cloned().unwrap_or_default();
                let loc = locs.get(pos_i).cloned().unwrap_or_default();
                by_idx.insert(slot_idx, (actor, loc));
            }
        }
    }

    let mut names: Vec<String> = fs::read_dir(dir)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.ends_with("_Photo.jpg") && e.path().is_file() {
                Some(name)
            } else {
                None
            }
        })
        .collect();
    names.sort();

    let photos: Vec<Value> = names
        .into_iter()
        .map(|filename| {
            let prefix = filename.split('_').next().unwrap_or("");
            let idx = prefix.parse::<i32>().unwrap_or(-1);
            let (actor, location) = by_idx.get(&idx).cloned().unwrap_or_default();
            let thumb_name = format!("{prefix}_Thumb.jpg");
            let thumb = if dir.join(&thumb_name).is_file() {
                thumb_name
            } else {
                filename.clone()
            };
            json!({
                "index": idx,
                "filename": filename,
                "thumb": thumb,
                "actor": actor,
                "location": location,
            })
        })
        .collect();

    Value::Array(photos)
}
