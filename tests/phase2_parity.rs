//! Phase 2 parity & edge-case tests for `src/save/`.

use std::collections::HashMap;
use std::path::Path;

use purah_pad::config::find_latest_save_slot;
use purah_pad::formats::mmh3::mmh3;
use purah_pad::save::{
    HEADER_MAGIC, SaveProgressReader, dynamic_pouch_slots, evaluate_boolexp,
    footprint::read_footprint_bytes, normalize_layer_name, read_footprint_sav, round_2,
};
use serde_json::{Value, json};

const GOLDEN_DIR: &str =
    "/home/baper/.gemini/antigravity-cli/brain/2bf203e8-eb41-4a10-9281-5b234348dd8e/scratch/golden";
const GAME_DIR: &str = "/mnt/nvme/games/totk";

fn diff_json(path: &str, expected: &Value, actual: &Value) -> Option<String> {
    match (expected, actual) {
        (Value::Number(a), Value::Number(b)) => {
            if let (Some(ai), Some(bi)) = (a.as_i64(), b.as_i64())
                && ai == bi
            {
                return None;
            }
            if let (Some(af), Some(bf)) = (a.as_f64(), b.as_f64())
                && (af - bf).abs() <= 1e-6
            {
                return None;
            }
            Some(format!("{path}: number mismatch python={a} rust={b}"))
        }
        (Value::Array(a), Value::Array(b)) => {
            if a.len() != b.len() {
                return Some(format!(
                    "{path}: array len mismatch python={} rust={}",
                    a.len(),
                    b.len()
                ));
            }
            for (i, (x, y)) in a.iter().zip(b.iter()).enumerate() {
                if let Some(d) = diff_json(&format!("{path}[{i}]"), x, y) {
                    return Some(d);
                }
            }
            None
        }
        (Value::Object(a), Value::Object(b)) => {
            if a.len() != b.len() {
                let extra: Vec<_> = b.keys().filter(|k| !a.contains_key(*k)).collect();
                let missing: Vec<_> = a.keys().filter(|k| !b.contains_key(*k)).collect();
                return Some(format!(
                    "{path}: object keys mismatch missing={missing:?} extra={extra:?}"
                ));
            }
            for (k, x) in a {
                let Some(y) = b.get(k) else {
                    return Some(format!("{path}: missing key {k}"));
                };
                if let Some(d) = diff_json(&format!("{path}.{k}"), x, y) {
                    return Some(d);
                }
            }
            None
        }
        _ if expected == actual => None,
        _ => Some(format!("{path}: mismatch python={expected} rust={actual}")),
    }
}

#[test]
fn real_save_matches_python_golden_exactly() {
    let golden = Path::new(GOLDEN_DIR);
    let game_dir = Path::new(GAME_DIR);
    if !golden.is_dir() || !game_dir.is_dir() {
        return;
    }

    let env_meta: Value =
        serde_json::from_str(&std::fs::read_to_string(golden.join("env_meta.json")).unwrap())
            .unwrap();
    let slot_dir = Path::new(env_meta["slot_dir"].as_str().unwrap());
    let sav_path = slot_dir.join("progress.sav");
    let golden_pose_path = golden.join("save_pose.json");
    if let (Ok(sav_meta), Ok(gold_meta)) = (
        std::fs::metadata(&sav_path),
        std::fs::metadata(&golden_pose_path),
    ) && let (Ok(sav_mt), Ok(gold_mt)) = (sav_meta.modified(), gold_meta.modified())
        && sav_mt > gold_mt
    {
        eprintln!(
            "skipping stale golden save comparison: {} was updated after {}",
            sav_path.display(),
            golden_pose_path.display()
        );
        return;
    }
    let sr = SaveProgressReader::open(&sav_path).unwrap();

    // 1. Live pose parity
    let py_pose: Value =
        serde_json::from_str(&std::fs::read_to_string(&golden_pose_path).unwrap()).unwrap();
    let rust_pose = sr.build_live_pose();
    if let Some(d) = diff_json("pose", &py_pose, &rust_pose) {
        panic!("save_pose mismatch: {d}");
    }

    // 2. Full snapshot parity
    let map_data: Value =
        serde_json::from_str(&std::fs::read_to_string("cache/map_data.json").unwrap()).unwrap();
    let quests_data: Value =
        serde_json::from_str(&std::fs::read_to_string("cache/quests.json").unwrap()).unwrap();
    let catalog_data: Value =
        serde_json::from_str(&std::fs::read_to_string("cache/catalog.json").unwrap()).unwrap();
    let py_snap: Value =
        serde_json::from_str(&std::fs::read_to_string(golden.join("save_snapshot.json")).unwrap())
            .unwrap();
    let rust_snap = sr.build_full_snapshot(
        Some(&map_data),
        Some(&quests_data),
        Some(&catalog_data),
        None,
    );
    if let Some(d) = diff_json("snapshot", &py_snap, &rust_snap) {
        panic!("save_snapshot mismatch: {d}");
    }

    // 3. Footprint parity
    let fp_path = slot_dir.join("footprint.sav");
    if fp_path.is_file() {
        let py_fp: Value =
            serde_json::from_str(&std::fs::read_to_string(golden.join("footprint.json")).unwrap())
                .unwrap();
        let rust_fp = read_footprint_sav(&fp_path);
        if let Some(d) = diff_json("footprint", &py_fp, &rust_fp) {
            panic!("footprint mismatch: {d}");
        }
    }

    // Ensure quicksave detection works cleanly too.
    let loc = find_latest_save_slot(game_dir);
    assert!(loc.slot_dir.is_some());
}

#[test]
fn round_ties_even_and_dynamic_slots_and_layer_rules() {
    // Exact IEEE-754 binary half values for ties-to-even (matches Python round(x, 2))
    assert_eq!(round_2(1.125), 1.12);
    assert_eq!(round_2(1.375), 1.38);
    assert_eq!(round_2(1.005), 1.0);
    assert_eq!(round_2(1.035), 1.03);
    assert_eq!(dynamic_pouch_slots(40, 20), 20);
    assert_eq!(dynamic_pouch_slots(36, 20), 18);
    assert_eq!(dynamic_pouch_slots(7, 20), 7);
    assert_eq!(dynamic_pouch_slots(25, 20), 20);
    assert_eq!(normalize_layer_name(Some("Sky"), Some(-300.0)), "depths");
    assert_eq!(normalize_layer_name(Some("Ground"), Some(700.0)), "sky");
    assert_eq!(normalize_layer_name(Some("Underground"), None), "depths");
}

#[test]
fn boolexp_kleene_three_valued_and_cycle_guard() {
    let mut bools = HashMap::new();
    let mut enums = HashMap::new();
    let h_true = mmh3("FlagTrue", 0);
    let h_step = mmh3("StepFlag", 0);
    bools.insert(h_true, 1);
    enums.insert(h_step, mmh3("Complete", 0));

    let logic = json!({
        "exprs": {
            "1": [[1, h_step], [2, mmh3("Complete", 0)], [0, h_true], [3]],
            "2": [[12, h_step], [2, mmh3("Ready", 0)]],
            "3": [[10, 3]], // self-cycle must terminate with None
        },
        "bools": {},
        "enums": {
            h_step.to_string(): {
                "order": ["NotReady", "Ready", "Complete"],
                "default": "NotReady"
            }
        }
    });

    let mut cache = HashMap::new();
    assert_eq!(
        evaluate_boolexp(1, &bools, &enums, &logic, &mut cache),
        Some(true)
    );
    assert_eq!(
        evaluate_boolexp(2, &bools, &enums, &logic, &mut cache),
        Some(true)
    );
    assert_eq!(
        evaluate_boolexp(3, &bools, &enums, &logic, &mut cache),
        None
    );
}

#[test]
fn footprint_sign_magnitude_and_warp_split() {
    let mut buf = vec![0u8; 360 + 16];
    buf[0..4].copy_from_slice(&HEADER_MAGIC.to_le_bytes());
    buf[356..360].copy_from_slice(&4u32.to_le_bytes());

    let encode = |x: i32, z: i32, layer: u32, warp: bool, death: bool| -> u32 {
        let z_neg = u32::from(z < 0);
        let z_mag = z.unsigned_abs() & 0xFFF;
        let x_neg = u32::from(x < 0);
        let x_mag = x.unsigned_abs() & 0x1FFF;
        (z_mag << 20)
            | (z_neg << 19)
            | (x_mag << 6)
            | (x_neg << 5)
            | ((layer & 3) << 3)
            | (u32::from(warp) << 2)
            | (u32::from(death) << 1)
    };

    let pts = [
        encode(-100, -200, 1, false, false),
        encode(-120, -200, 1, false, true),
        encode(50, 50, 2, true, false),
        encode(60, 50, 2, false, false),
    ];
    for (i, p) in pts.iter().enumerate() {
        let off = 360 + i * 4;
        buf[off..off + 4].copy_from_slice(&p.to_le_bytes());
    }

    let fp = read_footprint_bytes(&buf);
    assert_eq!(fp["count"], 4);
    assert_eq!(
        fp["paths"]["surface"],
        json!([[[-100.0, -200.0], [-120.0, -200.0]]])
    );
    assert_eq!(fp["paths"]["depths"], json!([[[50.0, 50.0], [60.0, 50.0]]]));
    assert_eq!(
        fp["deaths"],
        json!([{"x": -120.0, "z": -200.0, "layer": "surface"}])
    );
}
