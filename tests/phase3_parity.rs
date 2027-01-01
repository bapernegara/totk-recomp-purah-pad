//! Phase 3 parity & benchmark test building a temporary cache from `/mnt/nvme/games/totk`.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use purah_pad::assets::{CachePaths, HeightmapCache, StatusReporter, build_all, open_romfs};
use serde_json::Value;

const GAME_DIR: &str = "/mnt/nvme/games/totk";

fn unique_temp_dir(prefix: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("{prefix}_{}_{nanos}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn full_cache_build_matches_python_counts_and_schemas() {
    let game_dir = Path::new(GAME_DIR);
    let py_meta_path = Path::new("cache/meta.json");
    if !game_dir.is_dir() || !py_meta_path.is_file() {
        return;
    }

    let tmp_cache = unique_temp_dir("purah_rust_cache");
    let paths = CachePaths::from_root(&tmp_cache);
    let reporter = StatusReporter::new();

    let t0 = Instant::now();
    let rust_meta = build_all(game_dir, &paths, "USen", true, false, &reporter).unwrap();
    let elapsed = t0.elapsed();
    println!(
        "Rust full cache build completed in {:.2}s (status={:?})",
        elapsed.as_secs_f64(),
        reporter.snapshot().state
    );

    let py_meta: Value = serde_json::from_str(&fs::read_to_string(py_meta_path).unwrap()).unwrap();
    println!("Python counts: {}", py_meta["counts"]);
    println!("Rust   counts: {}", rust_meta["counts"]);

    assert_eq!(rust_meta["cache_version"], py_meta["cache_version"]);
    assert_eq!(rust_meta["game_version"], py_meta["game_version"]);
    assert_eq!(rust_meta["lang"], py_meta["lang"]);

    let py_counts = py_meta["counts"].as_object().unwrap();
    let rs_counts = rust_meta["counts"].as_object().unwrap();
    for (k, pv) in py_counts {
        let rv = rs_counts.get(k).unwrap_or(&Value::Null);
        assert_eq!(rv, pv, "meta count mismatch for {k}: python={pv} rust={rv}");
    }

    // Verify all 29 POI category lengths match map_data.json
    let py_map: Value =
        serde_json::from_str(&fs::read_to_string("cache/map_data.json").unwrap()).unwrap();
    let rs_map: Value =
        serde_json::from_str(&fs::read_to_string(&paths.map_data_path).unwrap()).unwrap();
    assert_eq!(
        rs_map.as_object().unwrap().len(),
        py_map.as_object().unwrap().len()
    );
    for (k, pv) in py_map.as_object().unwrap() {
        let rv = rs_map.get(k).unwrap();
        assert_eq!(
            rv.as_array().unwrap().len(),
            pv.as_array().unwrap().len(),
            "map_data.{k} len mismatch"
        );
    }

    // Verify quests.json IDs match exactly (same order)
    let py_q: Value =
        serde_json::from_str(&fs::read_to_string("cache/quests.json").unwrap()).unwrap();
    let rs_q: Value =
        serde_json::from_str(&fs::read_to_string(&paths.quests_path).unwrap()).unwrap();
    let py_ids: Vec<&str> = py_q["quests"]
        .as_array()
        .unwrap()
        .iter()
        .map(|q| q["id"].as_str().unwrap())
        .collect();
    let rs_ids: Vec<&str> = rs_q["quests"]
        .as_array()
        .unwrap()
        .iter()
        .map(|q| q["id"].as_str().unwrap())
        .collect();
    assert_eq!(rs_ids, py_ids);

    // Verify catalog.json top-level counts & item keys
    let py_cat: Value =
        serde_json::from_str(&fs::read_to_string("cache/catalog.json").unwrap()).unwrap();
    let rs_cat: Value =
        serde_json::from_str(&fs::read_to_string(&paths.catalog_path).unwrap()).unwrap();
    assert_eq!(
        rs_cat["items"].as_object().unwrap().len(),
        py_cat["items"].as_object().unwrap().len()
    );
    assert_eq!(
        rs_cat["effects"].as_object().unwrap().len(),
        py_cat["effects"].as_object().unwrap().len()
    );

    // Verify overview tile & mask pixel parity
    let py_tile = image::open("cache/tiles/surface_fog/2/5_4.png")
        .unwrap()
        .to_rgba8();
    let rs_tile = image::open(paths.tiles_dir.join("surface_fog/2/5_4.png"))
        .unwrap()
        .to_rgba8();
    assert_eq!(rs_tile.dimensions(), py_tile.dimensions());
    let max_delta = rs_tile
        .as_raw()
        .iter()
        .zip(py_tile.as_raw().iter())
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap_or(0);
    assert!(max_delta <= 1, "tile delta too high: {max_delta}");

    // Verify icon count generated
    let rs_icon_cnt = fs::read_dir(paths.icons_dir.join("map"))
        .unwrap()
        .flatten()
        .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("png"))
        .count();
    let py_icon_cnt = fs::read_dir("cache/icons/map")
        .unwrap()
        .flatten()
        .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("png"))
        .count();
    assert_eq!(rs_icon_cnt, py_icon_cnt);

    // Verify heightmap sampling returns sane finite values
    let romfs = open_romfs(game_dir, false).unwrap();
    let hmap = HeightmapCache::default();
    let y_surf = hmap.sample(&romfs, "surface", 0.0, 0.0);
    let y_sky = hmap.sample(&romfs, "sky", 488.0, 1306.0);
    let y_depths = hmap.sample(&romfs, "depths", 0.0, 0.0);
    println!("Heightmap samples: surface={y_surf}, sky={y_sky}, depths={y_depths}");
    assert!(y_surf.is_finite() && y_surf > -100.0 && y_surf < 1000.0);
    assert!(y_sky.is_finite() && y_sky > 500.0);
    assert!(y_depths.is_finite() && y_depths < 0.0);

    let _ = fs::remove_dir_all(&tmp_cache);
}
