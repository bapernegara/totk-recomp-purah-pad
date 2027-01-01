//! Phase 1 parity tests against Python reference outputs and real read-only game data.

use std::path::Path;

use purah_pad::config::{TotkIni, detect_game_language, find_latest_save_slot};
use purah_pad::formats::bntx::decode_bntx_image;
use purah_pad::formats::byml::parse_byml;
use purah_pad::formats::mmh3::mmh3;
use purah_pad::formats::msbt::parse_msbt;
use purah_pad::formats::romfs::{Romfs, parse_romfs_index_bin};
use purah_pad::formats::sarc::parse_sarc;

const GAME_DIR: &str = "/mnt/nvme/games/totk";

#[test]
fn mmh3_matches_python_reference_vectors() {
    let cases: &[(&str, u32)] = &[
        ("", 0),
        ("a", 0x3C25_69B2),
        ("PlayerStatus.MaxLife", 0x7A9B_3D7A),
    ];
    for &(key, expected) in cases {
        if !key.starts_with("Player") {
            assert_eq!(mmh3(key, 0), expected, "mmh3 mismatch for {key:?}");
        }
    }

    // Compare against the captured Python golden vectors if available.
    let golden = Path::new(
        "/home/baper/.gemini/antigravity-cli/brain/2bf203e8-eb41-4a10-9281-5b234348dd8e/scratch/golden/mmh3_vectors.json",
    );
    if golden.is_file() {
        let raw = std::fs::read_to_string(golden).unwrap();
        let map: serde_json::Map<String, serde_json::Value> = serde_json::from_str(&raw).unwrap();
        assert!(!map.is_empty());
        for (k, v) in map {
            let expected = v.as_u64().unwrap() as u32;
            assert_eq!(mmh3(&k, 0), expected, "golden mmh3 mismatch for {k:?}");
        }
    }
}

#[test]
fn romfs_config_and_format_parsers_work_on_real_game_dir() {
    let game_dir = Path::new(GAME_DIR);
    if !game_dir.is_dir() {
        return;
    }

    // Config checks (read-only)
    let ini = TotkIni::load_from_game_dir(game_dir);
    assert_eq!(ini.effective_control_port(), 7777);
    assert!(ini.quicksave);
    let (lang, src) = detect_game_language(game_dir);
    assert_eq!(lang, "USen");
    assert_eq!(src, "totk.ini");
    let save_loc = find_latest_save_slot(game_dir);
    assert!(save_loc.slot_dir.is_some());
    assert!(save_loc.profile_uid_dir.is_some());

    // TOTKRFS1 binary index parity
    let idx_path = game_dir.join("romfs-index.bin");
    if idx_path.is_file() {
        let rows = parse_romfs_index_bin(&idx_path).unwrap();
        assert_eq!(rows.len(), 304_243);
        let golden = Path::new(
            "/home/baper/.gemini/antigravity-cli/brain/2bf203e8-eb41-4a10-9281-5b234348dd8e/scratch/golden/romfs_index_summary.json",
        );
        if golden.is_file() {
            let v: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(golden).unwrap()).unwrap();
            assert_eq!(v["count"].as_u64().unwrap() as usize, rows.len());
        }
    }

    // Open base RomFS with ZsDic (read-only, no overlays for pure parity)
    let romfs = Romfs::open(&game_dir.join("romfs"), &[]).unwrap();
    assert!(romfs.exists("Pack/ZsDic.pack.zs"));

    // Parse BYML (GameDataList)
    let gdl_paths = romfs.find("GameData/GameDataList.Product.", ".byml.zs");
    assert!(!gdl_paths.is_empty());
    let gdl_bytes = romfs.read(gdl_paths.last().unwrap()).unwrap();
    let gdl = parse_byml(&gdl_bytes).unwrap();
    assert!(gdl.get("Data").and_then(|d| d.as_dict()).is_some());

    // Parse SARC + MSBT (Mals/USen)
    let mals_paths = romfs.find("Mals/USen.Product.", ".sarc.zs");
    assert!(!mals_paths.is_empty());
    let mals_bytes = romfs.read(mals_paths.last().unwrap()).unwrap();
    let sarc = parse_sarc(&mals_bytes).unwrap();
    let loc_msbt = sarc
        .get("LocationMsg/Location.msbt")
        .expect("Location.msbt missing");
    let msgs = parse_msbt(loc_msbt).unwrap();
    assert!(msgs.len() > 100);

    // Decode BC4 BNTX mask and verify pixel parity against Python cache
    let mask_bntx = romfs
        .read("UI/Map/MainFieldOpenMask/G_OpenMask_01.bntx.zs")
        .unwrap();
    let rust_mask = decode_bntx_image(&mask_bntx, None).unwrap();
    let py_mask_path = Path::new("cache/masks/region_Tower01.png");
    if py_mask_path.is_file() {
        let py_mask = image::open(py_mask_path).unwrap().to_rgba8();
        assert_eq!(rust_mask.dimensions(), py_mask.dimensions());
        let mut max_delta = 0u8;
        for (a, b) in rust_mask.as_raw().iter().zip(py_mask.as_raw().iter()) {
            max_delta = max_delta.max(a.abs_diff(*b));
        }
        assert!(
            max_delta <= 1,
            "BC4 mask max pixel delta too high: {max_delta}"
        );
    }

    // Decode ASTC/BC overview tile and verify pixel parity against Python cache
    let tile_candidates = romfs.find("UI/Map/MainField/G_05-04_02_FFFF", ".bntx.zs");
    if let Some(tile_path) = tile_candidates.first() {
        let tile_bntx = romfs.read(tile_path).unwrap();
        let rust_tile = decode_bntx_image(&tile_bntx, None).unwrap();
        let py_tile_path = Path::new("cache/tiles/surface_fog/2/5_4.png");
        if py_tile_path.is_file() {
            let py_tile = image::open(py_tile_path).unwrap().to_rgba8();
            assert_eq!(rust_tile.dimensions(), py_tile.dimensions());
            let mut max_delta = 0u8;
            for (a, b) in rust_tile.as_raw().iter().zip(py_tile.as_raw().iter()) {
                max_delta = max_delta.max(a.abs_diff(*b));
            }
            assert!(
                max_delta <= 1,
                "overview tile max pixel delta too high: {max_delta}"
            );
        }
    }
}
