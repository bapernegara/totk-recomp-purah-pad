//! Map POI, shops, Korok puzzles, and clustered living-world entities extractor
//! (`cache/map_data.json`, `cache/entities.json`).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};

use rayon::prelude::*;
use serde_json::{Map, Value, json};

use super::icons::{
    OPEN_MASK_BOUNDS, load_region_masks_lookup, lookup_region, resolve_item_icon_name,
};
use super::{
    AssetError, CachePaths, StatusReporter, basename, dist3, ltxt, parse_vec3_byml, pos_json,
    read_msbt_from_mals, round_int, write_json_atomic,
};
use crate::formats::byml::{BymlValue, parse_byml};
use crate::formats::mmh3::mmh3;
use crate::formats::romfs::Romfs;
use crate::formats::sarc::parse_sarc;

const GATHER_FRUITS: &[&str] = &[
    "BombFruit",
    "FireFruit",
    "IceFruit",
    "ElectricalFruit",
    "WaterFruit",
    "LightFruit",
    "ConfusionFruit",
    "ConfusionFruit_Static",
];

const MONSTER_TOKEN_STRIPS: &[&str] = &[
    "_AllDay",
    "_AlwaysRespawn",
    "_NoOrder",
    "_Ambush",
    "_Cliff",
    "_Golem_Fort",
    "_TreeHouseTop",
    "_Army",
    "_RagdollShort",
    "_GerudoCanyon",
    "_PopUp",
    "_Popup",
    "_LongVisibility",
    "_LongSight",
    "_Lookout_Cliff",
    "_Lookout_Mile",
    "_Lookout",
    "_Beginning",
    "_Sky",
    "_Defense",
    "_GateKeeper",
    "_Gatekeeper",
    "_Rider_Bow",
    "_Rider",
    "_Swarm_Cave",
];

const SCHEMA_SITES: &[(&str, &str)] = &[
    ("Obj_AutoBuilderDraft_00", "SmeltShopGolem_10"),
    ("Obj_AutoBuilderDraft_01", "MinusField_Rito"),
    ("Obj_AutoBuilderDraft_02", "SmeltShopGolem_01"),
    ("Obj_AutoBuilderDraft_03", "SmeltShopGolem_03"),
    ("Obj_AutoBuilderDraft_04", "MinusField_Hateno"),
    ("Obj_AutoBuilderDraft_05", "SmeltShopGolem_09"),
    ("Obj_AutoBuilderDraft_06", "SmeltShopGolem_06"),
    ("Obj_AutoBuilderDraft_07", "SmeltShopGolem_02"),
    ("Obj_AutoBuilderDraft_08", "SmeltShopGolem_07"),
    ("Obj_AutoBuilderDraft_09", "MinusField_Goron"),
    ("Obj_AutoBuilderDraft_10", "MinusField_StartPoint"),
    ("Obj_AutoBuilderDraft_11", "MinusField_StartPoint"),
];

fn boss_category(kind: &str) -> Option<&'static str> {
    match kind {
        "Giant" => Some("hinoxes"),
        "Golem" => Some("taluses"),
        "Sandworm" => Some("moldugas"),
        "Zonau" => Some("flux_constructs"),
        "Mogurudo" => Some("froxes"),
        "Drake" => Some("gleeoks"),
        _ => None,
    }
}

fn hide_type_label(hide: Option<i64>, lang: &str) -> &'static str {
    if lang == "USpt" {
        match hide {
            None => "Levantar a pedra",
            Some(1) => "Luz brilhante",
            Some(2) => "Mergulhar na luz",
            Some(3) => "Trilha de flores",
            Some(4) => "Corrida até o alvo",
            Some(5) => "Luz em movimento",
            Some(6) => "Completar padrão de pedras",
            Some(7) => "Prato de oferenda",
            Some(8) => "Catavento e balões",
            Some(9) => "Acertar o balão",
            Some(10) => "Bolota pendurada",
            Some(11) => "Pousar no alvo",
            Some(12) => "Construir abrigo",
            Some(13) => "Consertar o telhado",
            Some(15) => "Quebra-cabeça de blocos",
            Some(17) => "Alcançar a luz",
            Some(18) => "Tocar o alvo",
            Some(19) => "Pegar a semente",
            Some(20) => "Puxar a rolha",
            Some(23) => "Atravessar o teto",
            Some(24) => "Pedestal de pedra",
            Some(25) => "Tocar o sino",
            _ => "Outro",
        }
    } else {
        match hide {
            None => "Lift rock",
            Some(1) => "Sparkling leaves",
            Some(2) => "Dive into ring",
            Some(3) => "Flower trail",
            Some(4) => "Race to target",
            Some(5) => "Moving sparkle",
            Some(6) => "Rock pattern",
            Some(7) => "Offering plate",
            Some(8) => "Pinwheel & balloons",
            Some(9) => "Shoot balloon",
            Some(10) => "Hanging acorn",
            Some(11) => "Land on target",
            Some(12) => "Build shelter",
            Some(13) => "Fix roof",
            Some(15) => "Block puzzle",
            Some(17) => "Reach the light",
            Some(18) => "Touch target",
            Some(19) => "Grab seed",
            Some(20) => "Pull cork",
            Some(23) => "Ascend ceiling",
            Some(24) => "Stone pedestal",
            Some(25) => "Ring bell",
            _ => "Other",
        }
    }
}

fn shop_category_icon(cat: &str) -> Option<&'static str> {
    match cat {
        "ShopArmor" => Some("shop_armor"),
        "ShopGeneral" => Some("shop_general"),
        "ShopInn" => Some("shop_inn"),
        "ShopDye" => Some("shop_dye"),
        "ShopJewelry" => Some("shop_jewelry"),
        _ => None,
    }
}

fn special_shop_icon(oit: &str) -> Option<&'static str> {
    match oit {
        "Bar" => Some("shop_bar"),
        "CookingShop" => Some("shop_cook"),
        "ScrapShop" | "RentalZarashiShop" => Some("shop_etc"),
        "TreasureBoxShop" => Some("shop_treasure"),
        "BatteryExchangeShop" | "SmeltShop" => Some("shop_energy"),
        "ForgeShop" => Some("shop_weapon"),
        "HorseStableBranchOffice" => Some("shop_horse"),
        "EvilStatue" | "SmallEvilStatue" => Some("shop_evil"),
        "Farm" => Some("shop_milk"),
        "School" => Some("shop_school"),
        "FigureGallery" => Some("shop_monster"),
        _ => None,
    }
}

fn is_marker_place(loc: &str) -> bool {
    if loc == "SmallDemonStatue" || loc == "ForgeShopGolem" {
        return true;
    }
    if let Some(rest) = loc.strip_prefix("DemonStatue_") {
        return !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit());
    }
    if let Some(rest) = loc.strip_prefix("SmeltShopGolem_") {
        return !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit());
    }
    false
}

fn is_place_category(cat: &str) -> bool {
    matches!(cat, "City" | "Dungeon" | "SkyArchipelago")
        || cat.starts_with("SpotBig")
        || cat.strip_prefix("SpotMiddle").is_some_and(|r| {
            !r.is_empty() && r.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
}

fn is_banc_path(path: &str) -> bool {
    let Some(rest) = path
        .strip_prefix("Banc/MainField/")
        .or_else(|| path.strip_prefix("Banc/MinusField/"))
    else {
        return false;
    };
    let Some(stem) = rest.strip_suffix(".bcett.byml.zs") else {
        return false;
    };
    if stem.starts_with("Sky/")
        || stem.starts_with("Cave/")
        || stem.starts_with("DeepHole/")
        || stem.starts_with("LargeDungeon/")
        || stem.starts_with("Castle/")
    {
        return true;
    }
    let b = stem.as_bytes();
    b.len() >= 4
        && (b'A'..=b'J').contains(&b[0])
        && b[1] == b'-'
        && b[2].is_ascii_digit()
        && matches!(&stem[3..], "_Static" | "_Dynamic")
}

fn is_dress_fairy(g: &str) -> bool {
    g.strip_prefix("Npc_DressFairy_")
        .is_some_and(|r| r.len() == 2 && r.bytes().all(|b| b.is_ascii_digit()))
}

fn infer_banc_layer(path: &str, y: f64) -> &'static str {
    if path.starts_with("Banc/MinusField/") {
        "depths"
    } else if path.contains("/Sky/") || y > 680.0 {
        "sky"
    } else {
        "surface"
    }
}

pub(crate) fn canonical_item_id(actor_id: &str, pouch_ids: &HashSet<String>) -> (String, i64) {
    if actor_id.is_empty() {
        return (String::new(), 1);
    }
    match actor_id {
        "Obj_ArrowBundle_A_01" => return ("NormalArrow".into(), 5),
        "Obj_ArrowBundle_A_02" => return ("NormalArrow".into(), 10),
        "Obj_ArrowNormal_A_01" => return ("NormalArrow".into(), 1),
        _ => {}
    }
    let clean = actor_id.strip_suffix("_forDisplay").unwrap_or(actor_id);
    let clean = clean.strip_suffix("_Static").unwrap_or(clean);
    for (src, dst) in [
        ("Item_FishGet_", "Animal_Fish_"),
        ("Item_InsectGet_", "Animal_Insect_"),
        ("Item_PlantGet_", "Item_Plant_"),
        ("Item_MushroomGet_", "Item_Mushroom_"),
        ("Item_FruitGet_", "Item_Fruit_"),
    ] {
        if let Some(rest) = clean.strip_prefix(src) {
            let cand = format!("{dst}{rest}");
            if pouch_ids.contains(&cand) {
                return (cand, 1);
            }
        }
    }
    if pouch_ids.contains(clean) {
        return (clean.to_string(), 1);
    }
    for suf in ["_B", "_Broken"] {
        if let Some(base) = clean.strip_suffix(suf)
            && pouch_ids.contains(base)
        {
            return (base.to_string(), 1);
        }
    }
    (clean.to_string(), 1)
}

pub(crate) fn resolve_item_name_caption(
    rid: &str,
    pouch_msg: &HashMap<String, String>,
    pb_msg: &HashMap<String, String>,
    attach_msg: &HashMap<String, String>,
    lang: &str,
) -> (String, String) {
    if rid == "Energy_Material_02" && !pouch_msg.contains_key("Energy_Material_02_Name") {
        let nm = pouch_msg
            .get("Energy_Material_01_Name")
            .map(String::as_str)
            .unwrap_or_else(|| ltxt(lang, "Crystallized Charge", "Cristal energético"))
            .to_string();
        let cap = pouch_msg
            .get("Energy_Material_02_Caption")
            .cloned()
            .unwrap_or_default();
        return (nm, cap);
    }
    let mut cands = vec![rid.to_string()];
    for (src, alt) in [
        ("Animal_Fish_", "Item_FishGet_"),
        ("Animal_Insect_", "Item_InsectGet_"),
        ("Item_Plant_", "Item_PlantGet_"),
        ("Item_Mushroom_", "Item_MushroomGet_"),
        ("Item_Fruit_", "Item_FruitGet_"),
    ] {
        if let Some(rest) = rid.strip_prefix(src) {
            cands.push(format!("{alt}{rest}"));
        }
    }
    let mut name = String::new();
    let mut caption = String::new();
    for c in &cands {
        if name.is_empty() {
            let k = format!("{c}_Name");
            if let Some(v) = pouch_msg
                .get(&k)
                .or_else(|| pb_msg.get(&k))
                .or_else(|| attach_msg.get(&k))
            {
                name = v.clone();
            }
        }
        if caption.is_empty() {
            let k = format!("{c}_Caption");
            if let Some(v) = pouch_msg
                .get(&k)
                .or_else(|| pb_msg.get(&k))
                .or_else(|| attach_msg.get(&k))
            {
                caption = v.clone();
            }
        }
        if !name.is_empty() && !caption.is_empty() {
            break;
        }
    }
    (
        if name.is_empty() {
            rid.to_string()
        } else {
            name
        },
        caption,
    )
}

pub(crate) fn resolve_monster_name(g: &str, monster_msg: &HashMap<String, String>) -> String {
    if g.starts_with("Enemy_Army_Manager")
        || g.starts_with("Enemy_CaveMaster")
        || g.starts_with("Enemy_Dragon_Light")
        || g.starts_with("Enemy_DungeonBoss_")
        || g.starts_with("Enemy_Lynel")
        || g.contains("Dummy")
        || g.contains("Part")
    {
        return String::new();
    }
    let mut base = g.to_string();
    for tok in MONSTER_TOKEN_STRIPS {
        base = base.replace(tok, "");
    }
    for mid in ["_Guard_", "_Armor_", "_NoSleep_", "_Sniper_", "_Shooter_"] {
        base = base.replace(mid, "_");
    }
    while base.contains("__") {
        base = base.replace("__", "_");
    }
    while base.ends_with('_') {
        base.pop();
    }
    if base.starts_with("Enemy_Chuchu_") {
        if let Some(p) = base.strip_suffix("_Middle") {
            base = format!("{p}_Junior");
        } else if let Some(p) = base.strip_suffix("_Senior") {
            base = format!("{p}_Junior");
        }
    } else if matches!(base.as_str(), "Enemy_Chuchu_Middle" | "Enemy_Chuchu_Senior") {
        base = "Enemy_Chuchu_Junior".to_string();
    }

    if let Some(v) = monster_msg.get(&format!("{base}_Name")) {
        return v.clone();
    }
    let mut parts: Vec<&str> = base.split('_').collect();
    while parts.len() >= 2 {
        let cand = format!("{}_Name", parts.join("_"));
        if let Some(v) = monster_msg.get(&cand) {
            return v.clone();
        }
        parts.pop();
    }
    String::new()
}

fn resolve_npc_name(g: &str, npc_msg: &HashMap<String, String>) -> String {
    if g.starts_with("Npc_HiddenKorok")
        || g.starts_with("Npc_DressFairy_")
        || g == "Npc_CraftSignboard001"
        || g.contains("Dummy")
        || g.contains("_Test")
    {
        return String::new();
    }
    if let Some(v) = npc_msg.get(&format!("{g}_Name")) {
        return v.clone();
    }
    let mut parts: Vec<&str> = g.split('_').collect();
    while parts.len() >= 2 {
        let cand = format!("{}_Name", parts.join("_"));
        if let Some(v) = npc_msg.get(&cand) {
            return v.clone();
        }
        parts.pop();
    }
    String::new()
}

fn resolve_animal_name(
    g: &str,
    pb_msg: &HashMap<String, String>,
    pouch_msg: &HashMap<String, String>,
    lang: &str,
) -> String {
    if g.contains("Dummy") || g == "Animal_Insect_EP" {
        return String::new();
    }
    if let Some(rest) = g.strip_prefix("Animal_Fish_") {
        let k = format!("Item_FishGet_{rest}_Name");
        return pouch_msg
            .get(&k)
            .or_else(|| pb_msg.get(&k))
            .cloned()
            .unwrap_or_default();
    }
    if let Some(rest) = g.strip_prefix("Animal_Insect_") {
        let k = format!("Item_InsectGet_{rest}_Name");
        return pouch_msg
            .get(&k)
            .or_else(|| pb_msg.get(&k))
            .cloned()
            .unwrap_or_default();
    }
    if g == "GameRomHorseNushi" {
        return ltxt(lang, "Lord of the Mountain", "Senhor da Montanha").to_string();
    }
    if g == "Animal_Horse_A_Gold" {
        return ltxt(lang, "Golden Horse", "Cavalo dourado").to_string();
    }
    if g.starts_with("Animal_Horse_") || g.starts_with("GameRomHorse") {
        return pb_msg
            .get(&format!("{g}_Name"))
            .or_else(|| pb_msg.get("GameRomHorse_Name"))
            .map(String::as_str)
            .unwrap_or_else(|| ltxt(lang, "Horse", "Cavalo"))
            .to_string();
    }
    if g.starts_with("Animal_Dog_") {
        return pb_msg
            .get(&format!("{g}_Name"))
            .or_else(|| pb_msg.get("Animal_Dog_A_Name"))
            .cloned()
            .unwrap_or_default();
    }
    if g.starts_with("Animal_Donkey_") {
        return pb_msg
            .get(&format!("{g}_Name"))
            .map(String::as_str)
            .unwrap_or_else(|| ltxt(lang, "Donkey", "Burro"))
            .to_string();
    }
    for (pref, fallback) in [
        ("Animal_Kokko_", "Animal_Kokko_A_Name"),
        ("Animal_Sheep_", "Animal_Sheep_A_Name"),
        ("Animal_Sunazarashi", "Animal_Sunazarashi_A_Name"),
        ("Animal_RupeeRabbit", "Animal_RupeeRabbit_A_Name"),
    ] {
        if g.starts_with(pref) {
            return pb_msg
                .get(&format!("{g}_Name"))
                .or_else(|| pb_msg.get(fallback))
                .cloned()
                .unwrap_or_default();
        }
    }

    let base = g
        .strip_suffix("_Swarm")
        .or_else(|| g.strip_suffix("_NoMove"))
        .or_else(|| g.strip_suffix("_MOTD"))
        .unwrap_or(g);
    for cand in [format!("{base}_Name"), format!("{base}_A_Name")] {
        if let Some(v) = pb_msg.get(&cand).or_else(|| pouch_msg.get(&cand)) {
            return v.clone();
        }
    }
    let mut parts: Vec<&str> = base.split('_').collect();
    while parts.len() >= 2 {
        let pref = parts.join("_");
        for cand in [format!("{pref}_Name"), format!("{pref}_A_Name")] {
            if let Some(v) = pb_msg.get(&cand).or_else(|| pouch_msg.get(&cand)) {
                return v.clone();
            }
        }
        parts.pop();
    }
    String::new()
}

fn resolve_plant_name(
    g: &str,
    pouch_msg: &HashMap<String, String>,
    pb_msg: &HashMap<String, String>,
) -> String {
    if g.ends_with("_OwnedByNpc")
        || g.ends_with("_TemporaryOwnedByNpc")
        || g.starts_with("Obj_Plant_")
    {
        return String::new();
    }
    if !(g.starts_with("Item_Plant_")
        || g.starts_with("Item_Fruit_")
        || g.starts_with("Item_Mushroom_")
        || GATHER_FRUITS.contains(&g))
    {
        return String::new();
    }
    let base = g.strip_suffix("_Static").unwrap_or(g);
    let mut cands = vec![base.to_string()];
    let parts: Vec<&str> = base.split('_').collect();
    if parts.len() >= 3 {
        cands.push(parts[..3].join("_"));
    }
    for c in cands {
        let alt = if let Some(r) = c.strip_prefix("Item_Plant_") {
            format!("Item_PlantGet_{r}")
        } else if let Some(r) = c.strip_prefix("Item_Mushroom_") {
            format!("Item_MushroomGet_{r}")
        } else if let Some(r) = c.strip_prefix("Item_Fruit_") {
            format!("Item_FruitGet_{r}")
        } else {
            c.clone()
        };
        for key in [format!("{c}_Name"), format!("{alt}_Name")] {
            if let Some(v) = pouch_msg.get(&key).or_else(|| pb_msg.get(&key)) {
                return v.clone();
            }
        }
    }
    String::new()
}

fn flower_trails(flowers: &[([f64; 3], Option<i64>)], link: f64) -> Vec<Vec<[f64; 3]>> {
    let n = flowers.len();
    if n == 0 {
        return Vec::new();
    }
    let mut parent: Vec<usize> = (0..n).collect();
    fn find(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    for i in 0..n {
        for j in (i + 1)..n {
            if dist3(flowers[i].0, flowers[j].0) < link {
                let ri = find(&mut parent, i);
                let rj = find(&mut parent, j);
                parent[ri] = rj;
            }
        }
    }
    let mut groups: HashMap<usize, Vec<usize>> = HashMap::new();
    for i in 0..n {
        let r = find(&mut parent, i);
        groups.entry(r).or_default().push(i);
    }
    let mut trails = Vec::new();
    for idx in groups.values() {
        let start = idx
            .iter()
            .copied()
            .find(|&i| flowers[i].1 == Some(1))
            .unwrap_or(idx[0]);
        let mut order = vec![start];
        let mut rest: HashSet<usize> = idx.iter().copied().collect();
        rest.remove(&start);
        let mut cur = start;
        while !rest.is_empty() {
            let next = *rest
                .iter()
                .min_by(|&&a, &&b| {
                    dist3(flowers[a].0, flowers[cur].0)
                        .total_cmp(&dist3(flowers[b].0, flowers[cur].0))
                })
                .unwrap();
            order.push(next);
            rest.remove(&next);
            cur = next;
        }
        trails.push(order.into_iter().map(|i| flowers[i].0).collect());
    }
    trails
}

pub type ChestDropsMap = HashMap<String, Vec<Value>>;
pub type MapBuildOutput = (Value, Value, ChestDropsMap);
type GiverQuestEntry = (String, Vec<[f64; 3]>);

fn nearest_point(
    points: &[[f64; 3]],
    target: [f64; 3],
    within: Option<f64>,
) -> Option<&[f64; 3]> {
    let best = points
        .iter()
        .min_by(|a, b| dist3(**a, target).total_cmp(&dist3(**b, target)))?;
    if within.is_none_or(|w| dist3(*best, target) <= w) {
        Some(best)
    } else {
        None
    }
}

struct RawEntity {
    x: i64,
    z: i64,
    y: i64,
    lyr: i64,
    nidx: i64,
    tag: String,
}

fn cluster_entities(
    raw: &[RawEntity],
    cell_size: f64,
    masks: &[super::icons::RegionMaskEntry],
    lr_coords: &[(i64, f64, f64, f64)],
    collect_tags: bool,
) -> (Vec<[i64; 7]>, Vec<HashSet<String>>) {
    if raw.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let mut buckets: HashMap<(i64, i64, i64, i64), Vec<usize>> = HashMap::new();
    let r2 = cell_size * cell_size;
    let mut out: Vec<[i64; 7]> = Vec::new();
    let mut tags: Vec<HashSet<String>> = Vec::new();

    for pt in raw {
        let gx = (pt.x as f64 / cell_size).floor() as i64;
        let gz = (pt.z as f64 / cell_size).floor() as i64;
        let mut placed = false;
        'outer: for dx in -1..=1 {
            for dz in -1..=1 {
                if let Some(list) = buckets.get(&(pt.lyr, pt.nidx, gx + dx, gz + dz)) {
                    for &idx in list {
                        let ent = &mut out[idx];
                        let ddx = (pt.x - ent[0]) as f64;
                        let ddz = (pt.z - ent[1]) as f64;
                        if ddx * ddx + ddz * ddz <= r2 {
                            let c = ent[5] as f64;
                            ent[0] = round_int((ent[0] as f64 * c + pt.x as f64) / (c + 1.0));
                            ent[1] = round_int((ent[1] as f64 * c + pt.z as f64) / (c + 1.0));
                            ent[2] = round_int((ent[2] as f64 * c + pt.y as f64) / (c + 1.0));
                            ent[5] += 1;
                            if collect_tags && !pt.tag.is_empty() {
                                tags[idx].insert(pt.tag.clone());
                            }
                            placed = true;
                            break 'outer;
                        }
                    }
                }
            }
        }
        if !placed {
            let new_idx = out.len();
            out.push([pt.x, pt.z, pt.y, pt.lyr, pt.nidx, 1, 0]);
            if collect_tags {
                let mut s = HashSet::new();
                if !pt.tag.is_empty() {
                    s.insert(pt.tag.clone());
                }
                tags.push(s);
            }
            buckets
                .entry((pt.lyr, pt.nidx, gx, gz))
                .or_default()
                .push(new_idx);
        }
    }

    for ent in &mut out {
        let (x, z, lyr) = (ent[0] as f64, ent[1] as f64, ent[3]);
        if lyr == 2 {
            let mut best_idx = -1i64;
            let mut best_d2 = f64::INFINITY;
            for &(idx, lx, lz, rad2) in lr_coords {
                let d2 = (x - lx) * (x - lx) + (z - lz) * (z - lz);
                if d2 <= rad2 && d2 < best_d2 {
                    best_d2 = d2;
                    best_idx = idx;
                }
            }
            ent[6] = best_idx;
        } else {
            ent[6] = lookup_region(masks, x, z);
        }
    }
    (out, tags)
}

#[derive(Default)]
struct ChestDrop {
    kind: String,
    x: i64,
    z: i64,
    layer: &'static str,
}

#[allow(clippy::too_many_arguments)]
pub fn build_map_data(
    romfs: &Romfs,
    mals: &HashMap<String, &[u8]>,
    gd: &HashMap<String, BymlValue>,
    pouch_rows: &[BymlValue],
    quests_data: Option<&Value>,
    lang: &str,
    paths: &CachePaths,
    reporter: &StatusReporter,
) -> Result<MapBuildOutput, AssetError> {
    reporter.update(|s| {
        s.step = "map".into();
        s.progress = 0;
        s.total = 100;
        s.message = "Extracting locations, shops, shrines, koroks, and chests...".into();
    });

    let mut names = read_msbt_from_mals(mals, "LocationMsg/Location");
    names.extend(read_msbt_from_mals(mals, "LocationMsg/Dungeon"));
    let npcs = read_msbt_from_mals(mals, "ActorMsg/Npc");
    let items_msg = read_msbt_from_mals(mals, "ActorMsg/PouchContent");
    let attach_msg = read_msbt_from_mals(mals, "ActorMsg/Attachment");
    let drafts = read_msbt_from_mals(mals, "ActorMsg/AutoBuilderDraft");
    let pb_msg = read_msbt_from_mals(mals, "ActorMsg/PictureBook");
    let mut bosses_msg = pb_msg.clone();
    bosses_msg.extend(read_msbt_from_mals(mals, "ActorMsg/Boss"));

    let mut bool_flags: HashSet<u32> = HashSet::new();
    if let Some(arr) = gd.get("Bool").and_then(BymlValue::as_array) {
        for x in arr {
            if let Some(h) = x.get("Hash").and_then(BymlValue::as_u64) {
                bool_flags.insert(h as u32);
            }
        }
    }

    let mut pouch_by_id: HashMap<String, &BymlValue> = HashMap::new();
    let mut pouch_ids: HashSet<String> = HashSet::new();
    let mut treasure_maps: HashMap<String, String> = HashMap::new();
    for r in pouch_rows {
        if let Some(rid) = r.get("__RowId").and_then(BymlValue::as_str) {
            pouch_by_id.insert(rid.to_string(), r);
            pouch_ids.insert(rid.to_string());
            if let Some(tm) = r.get("TreasureMapContent").and_then(BymlValue::as_str) {
                treasure_maps.insert(rid.to_string(), basename(Some(tm)).to_string());
            }
        }
    }
    let icon_set: HashSet<String> = romfs
        .find("UI/Tex/Icon/", ".bntx.zs")
        .into_iter()
        .map(|p| basename(Some(p)).to_string())
        .collect();

    let mut non_main_givers: HashMap<String, Vec<GiverQuestEntry>> = HashMap::new();
    let mut giver_fallback_name: HashMap<String, String> = HashMap::new();
    if let Some(qarr) = quests_data
        .and_then(|qd| qd.get("quests"))
        .and_then(Value::as_array)
    {
        for q in qarr {
            let ga = q.get("giver_actor").and_then(Value::as_str).unwrap_or("");
            if ga.is_empty() {
                continue;
            }
            if let Some(g) = q
                .get("giver")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                giver_fallback_name
                    .entry(ga.to_string())
                    .or_insert_with(|| g.to_string());
            }
            if q.get("category").and_then(Value::as_str) != Some("main_quest") {
                let qid = q
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let pts: Vec<[f64; 3]> = q
                    .get("start")
                    .and_then(|s| s.get("points"))
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(|p| {
                                let pa = p.as_array()?;
                                Some([pa[0].as_f64()?, pa[1].as_f64()?, pa[2].as_f64()?])
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                non_main_givers
                    .entry(ga.to_string())
                    .or_default()
                    .push((qid, pts));
            }
        }
    }

    let loc_rsdb_rows: Vec<BymlValue> =
        match super::pick_latest_product(romfs, "RSDB/Location.Product.", ".byml.zs") {
            Some(p) => match parse_byml(&romfs.read(p)?)? {
                BymlValue::Array(arr) => arr,
                _ => Vec::new(),
            },
            None => Vec::new(),
        };
    let mut loc_rsdb_map: HashMap<String, &BymlValue> = HashMap::new();
    let mut dep_hash_to_base: HashMap<u32, String> = HashMap::new();
    for row in &loc_rsdb_rows {
        let base = basename(row.get("__RowId").and_then(BymlValue::as_str));
        if !base.is_empty() {
            loc_rsdb_map.insert(base.to_string(), row);
            dep_hash_to_base.insert(mmh3(base, 0), base.to_string());
        }
    }

    let resolve_shop_flag = |loc_name: &str, row: Option<&BymlValue>| -> (u32, String) {
        let dep = row
            .and_then(|r| r.get("DependenceLocationHash"))
            .and_then(BymlValue::as_u64)
            .and_then(|h| dep_hash_to_base.get(&(h as u32)))
            .map(String::as_str)
            .unwrap_or("");
        let beg_island = names
            .get("BeginningIsland")
            .or_else(|| names.get("HyruleSkyIsland"))
            .map(String::as_str)
            .unwrap_or_else(|| ltxt(lang, "Great Sky Island", "Grande Ilha Celeste"));
        let sub_label = if !dep.is_empty() {
            names.get(dep).cloned().unwrap_or_default()
        } else if loc_name.ends_with("_00") {
            beg_island.to_string()
        } else {
            String::new()
        };
        if let Some(ov_hash) = row
            .and_then(|r| r.get("OverrideIconFlagHash"))
            .and_then(BymlValue::as_u64)
        {
            let h = ov_hash as u32;
            if h != 0 && bool_flags.contains(&h) {
                return (h, sub_label);
            }
        }
        if loc_name.starts_with("DemonStatue_") {
            return (mmh3(&format!("IsVisitLocation.{loc_name}"), 0), sub_label);
        }
        if !dep.is_empty() && !dep.starts_with("Tower") {
            let dv = mmh3(&format!("IsVisitLocation.{dep}"), 0);
            if bool_flags.contains(&dv) {
                return (dv, sub_label);
            }
        }
        let vs = mmh3(&format!("IsVisitLocation.{loc_name}"), 0);
        if bool_flags.contains(&vs) {
            return (vs, sub_label);
        }
        if dep.starts_with("Tower") {
            return (mmh3(&format!("IsOpenCannon.{dep}"), 0), sub_label);
        }
        (mmh3("IsVisitLocation.BeginningIsland", 0), sub_label)
    };

    let resolve_drop_name = |actor: &str| -> String {
        if actor.is_empty() {
            return String::new();
        }
        let mut parts: Vec<&str> = actor.split('_').collect();
        while !parts.is_empty() {
            let k = format!("{}_Name", parts.join("_"));
            if let Some(v) = items_msg.get(&k) {
                return v.clone();
            }
            parts.pop();
        }
        actor.to_string()
    };

    let mut cats: HashMap<&'static str, Vec<Value>> = [
        "shrines",
        "lightroots",
        "shops",
        "stables",
        "hidden_koroks",
        "carry_koroks",
        "bubbuls",
        "locations",
        "caves",
        "wells",
        "chasms",
        "skyview_towers",
        "great_fairies",
        "hinoxes",
        "taluses",
        "moldugas",
        "flux_constructs",
        "froxes",
        "gleeoks",
        "lynels",
        "old_maps",
        "sages_wills",
        "addison_signposts",
        "schema_stones",
        "yiga_schematics",
        "dragon_tears",
        "armor_chests",
        "treasure_chests",
        "dispensers",
    ]
    .into_iter()
    .map(|k| (k, Vec::new()))
    .collect();

    let mut places: HashMap<String, [f64; 3]> = HashMap::new();
    let mut tear_areas: BTreeMap<String, (String, [f64; 3])> = BTreeMap::new();
    let mut shop_names_added: HashSet<String> = HashSet::new();
    let mut bubbul_names: HashSet<String> = HashSet::new();

    for field in ["MainField", "MinusField"] {
        let la_path = format!("Banc/{field}/LocationArea/{field}.locationarea.byml.zs");
        let la_doc = parse_byml(&romfs.read(&la_path)?)?;
        if let Some(la_dict) = la_doc.as_dict() {
            for (cat, entries_val) in la_dict {
                let Some(entries) = entries_val.as_array() else {
                    continue;
                };
                for e in entries {
                    let name =
                        basename(e.get("LocationName").and_then(BymlValue::as_str)).to_string();
                    let trans: Vec<[f64; 3]> = e
                        .get("Trans")
                        .and_then(BymlValue::as_array)
                        .map(|a| a.iter().filter_map(|v| parse_vec3_byml(Some(v))).collect())
                        .unwrap_or_default();
                    if trans.is_empty() {
                        continue;
                    }
                    places.insert(name.clone(), trans[0]);
                    let display = names.get(&name).cloned().unwrap_or_else(|| name.clone());
                    let y0 = trans[0][1];

                    match cat.as_str() {
                        "Shrine" => {
                            cats.get_mut("shrines").unwrap().push(json!({
                                "internal_name": name,
                                "display_name": display,
                                "completion_hash": mmh3(&format!("DungeonState.{name}"), 0),
                                "position": pos_json(trans[0]),
                                "layer": if y0 > 680.0 { "sky" } else { "surface" },
                            }));
                        }
                        "CheckPoint" => {
                            cats.get_mut("lightroots").unwrap().push(json!({
                                "internal_name": name,
                                "display_name": display,
                                "completion_hash": mmh3(&format!("ArrivalPointState.{name}"), 0),
                                "position": pos_json(trans[0]),
                                "layer": "depths",
                            }));
                        }
                        "CaveEntranceNormal" | "CaveEntranceSpecial" | "CaveEntranceWell" => {
                            let mut key = match cat.as_str() {
                                "CaveEntranceNormal" => "caves",
                                "CaveEntranceSpecial" => "chasms",
                                _ => "wells",
                            };
                            if key == "caves" && name.starts_with("DeepHole") {
                                key = "chasms";
                            }
                            for &t in &trans {
                                cats.get_mut(key).unwrap().push(json!({
                                    "internal_name": name,
                                    "display_name": display,
                                    "completion_hash": mmh3(&format!("IsVisitLocation.{name}"), 0),
                                    "position": pos_json(t),
                                    "layer": "surface",
                                }));
                            }
                            if let Some(markers) =
                                e.get("CaveMarkerInfo").and_then(BymlValue::as_array)
                                && let Some(first) = markers.first()
                                && let Some(mt) = parse_vec3_byml(first.get("Trans"))
                                && bubbul_names.insert(name.clone())
                            {
                                cats.get_mut("bubbuls").unwrap().push(json!({
                                    "internal_name": name,
                                    "display_name": display,
                                    "completion_hash": mmh3(&format!("IsGetCaveMasterMedal.{name}"), 0),
                                    "position": pos_json(mt),
                                    "layer": "surface",
                                }));
                            }
                        }
                        "Tower" => {
                            cats.get_mut("skyview_towers").unwrap().push(json!({
                                "internal_name": name,
                                "display_name": display,
                                "completion_hash": mmh3(&format!("IsOpenCannon.{name}"), 0),
                                "position": pos_json(trans[0]),
                                "layer": "surface",
                            }));
                        }
                        c if shop_category_icon(c).is_some() => {
                            let icon = shop_category_icon(c).unwrap();
                            let row = loc_rsdb_map.get(&name).copied();
                            let (comp_hash, sub_label) = resolve_shop_flag(&name, row);
                            let sub = if sub_label == display { "" } else { &sub_label };
                            let lyr = if field == "MinusField" {
                                "depths"
                            } else if y0 > 680.0 {
                                "sky"
                            } else {
                                "surface"
                            };
                            shop_names_added.insert(name.clone());
                            for &t in &trans {
                                cats.get_mut("shops").unwrap().push(json!({
                                    "internal_name": name,
                                    "display_name": display,
                                    "sub_label": sub,
                                    "icon": icon,
                                    "completion_hash": comp_hash,
                                    "position": pos_json(t),
                                    "layer": lyr,
                                }));
                            }
                        }
                        "Stable" => {
                            cats.get_mut("stables").unwrap().push(json!({
                                "internal_name": name,
                                "display_name": display,
                                "icon": "stable",
                                "completion_hash": mmh3(&format!("IsVisitLocation.{name}"), 0),
                                "position": pos_json(trans[0]),
                                "layer": "surface",
                            }));
                        }
                        "DragonTears" => {
                            let fallback = if name.len() >= 2
                                && let Ok(num) = name[name.len() - 2..].parse::<u32>()
                            {
                                if lang == "USpt" {
                                    format!("Lágrima do Dragão {num}")
                                } else {
                                    format!("Dragon's Tear {num}")
                                }
                            } else {
                                display.clone()
                            };
                            let lbl = names.get(&name).cloned().unwrap_or(fallback);
                            tear_areas.insert(name, (lbl, trans[0]));
                        }
                        other => {
                            let row = loc_rsdb_map.get(&name).copied();
                            let oit = row
                                .and_then(|r| r.get("OverrideIconType"))
                                .and_then(BymlValue::as_str)
                                .unwrap_or("");
                            if let Some(icon) = special_shop_icon(oit) {
                                let (comp_hash, sub_label) = resolve_shop_flag(&name, row);
                                let sub = if sub_label == display { "" } else { &sub_label };
                                let lyr = if field == "MinusField" {
                                    "depths"
                                } else if y0 > 680.0 {
                                    "sky"
                                } else {
                                    "surface"
                                };
                                shop_names_added.insert(name.clone());
                                for &t in &trans {
                                    cats.get_mut("shops").unwrap().push(json!({
                                        "internal_name": name,
                                        "display_name": display,
                                        "sub_label": sub,
                                        "icon": icon,
                                        "completion_hash": comp_hash,
                                        "position": pos_json(t),
                                        "layer": lyr,
                                    }));
                                }
                            } else if is_place_category(other) {
                                let lyr = if other == "SkyArchipelago" {
                                    "sky"
                                } else if field == "MinusField" {
                                    "depths"
                                } else if y0 > 680.0 {
                                    "sky"
                                } else {
                                    "surface"
                                };
                                cats.get_mut("locations").unwrap().push(json!({
                                    "internal_name": name,
                                    "display_name": display,
                                    "completion_hash": mmh3(&format!("IsVisitLocation.{name}"), 0),
                                    "position": pos_json(trans[0]),
                                    "layer": lyr,
                                }));
                            }
                        }
                    }
                }
            }
        }

        let rb_path = format!("Banc/{field}/RecycleBox/{field}.recyclebox.byml.zs");
        let rb_doc = parse_byml(&romfs.read(&rb_path)?)?;
        if let Some(rb_dict) = rb_doc.as_dict() {
            for (iid, e) in rb_dict {
                let Some(t) = parse_vec3_byml(e.get("Trans")) else {
                    continue;
                };
                let cids: Vec<String> = e
                    .get("Contents")
                    .and_then(BymlValue::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(BymlValue::as_str)
                            .map(ToOwned::to_owned)
                            .collect()
                    })
                    .unwrap_or_default();
                let contents: Vec<String> = cids
                    .iter()
                    .map(|c| {
                        items_msg
                            .get(&format!("{c}_Name"))
                            .cloned()
                            .unwrap_or_else(|| c.clone())
                    })
                    .collect();
                let lyr = if field == "MinusField" {
                    "depths"
                } else if t[1] > 680.0 {
                    "sky"
                } else {
                    "surface"
                };
                cats.get_mut("dispensers").unwrap().push(json!({
                    "display_name": ltxt(lang, "Zonai Dispenser", "Dispensador Zonai"),
                    "completion_hash": mmh3(&format!("RecycleBoxData.{iid}.IsVisit"), 0),
                    "position": pos_json(t),
                    "contents": contents,
                    "content_ids": cids,
                    "layer": lyr,
                }));
            }
        }
    }

    // Adaptive reveal radius for Lightroots
    let lr_pts: Vec<(f64, f64)> = cats["lightroots"]
        .iter()
        .map(|lr| {
            (
                lr["position"]["x"].as_f64().unwrap_or(0.0),
                lr["position"]["z"].as_f64().unwrap_or(0.0),
            )
        })
        .collect();
    for (i, lr) in cats.get_mut("lightroots").unwrap().iter_mut().enumerate() {
        let (px, pz) = lr_pts[i];
        let mut dists: Vec<f64> = lr_pts
            .iter()
            .enumerate()
            .filter(|&(j, _)| j != i)
            .map(|(_, &(ox, oz))| (px - ox).hypot(pz - oz))
            .collect();
        dists.sort_by(f64::total_cmp);
        let avg3 = if dists.is_empty() {
            700.0
        } else {
            let take = dists.len().min(3);
            dists[..take].iter().sum::<f64>() / take as f64
        };
        let rad = (avg3 * 0.78).round_ties_even().clamp(440.0, 760.0) as i64;
        lr["reveal_radius"] = Value::from(rad);
    }

    reporter.update(|s| {
        s.progress = 15;
        s.message = "Reading placement files (Banc)...".into();
    });

    let hk_doc =
        parse_byml(&romfs.read("Banc/MainField/HiddenKorok/MainField.hiddenkorok.byml.zs")?)?;
    let banc_paths: Vec<&str> = romfs
        .find("Banc/", ".bcett.byml.zs")
        .into_iter()
        .filter(|p| is_banc_path(p))
        .collect();
    let total_banc = banc_paths.len().max(1);
    let done_banc = AtomicUsize::new(0);

    // Parallel decode of all Banc BYML files (preserves deterministic order via par_iter().collect())
    let parsed_bancs: Vec<(&str, Vec<BymlValue>)> = banc_paths
        .par_iter()
        .map(|&path| {
            let actors = romfs
                .read(path)
                .ok()
                .and_then(|b| parse_byml(&b).ok())
                .and_then(|doc| match doc {
                    BymlValue::Dict(mut m) => match m.remove("Actors") {
                        Some(BymlValue::Array(a)) => Some(a),
                        _ => None,
                    },
                    _ => None,
                })
                .unwrap_or_default();
            let n = done_banc.fetch_add(1, Ordering::Relaxed) + 1;
            if n.is_multiple_of(200) || n == total_banc {
                reporter.update(|s| {
                    s.progress = 15 + (75 * n) / total_banc;
                    s.message = format!("Reading map, shops, and entities ({n}/{total_banc})...");
                });
            }
            (path, actors)
        })
        .collect();

    let mut korok_kind: HashMap<u64, (String, Option<i64>)> = HashMap::new();
    let mut seen: HashSet<u64> = HashSet::new();
    let mut entity_seen: HashSet<u64> = HashSet::new();
    let mut flowers: Vec<([f64; 3], Option<i64>)> = Vec::new();
    let mut start_blocks: Vec<[f64; 3]> = Vec::new();
    let mut landing_blocks: Vec<[f64; 3]> = Vec::new();
    let mut vine_pots: Vec<[f64; 3]> = Vec::new();
    let mut carry: HashMap<u64, (String, [f64; 3], Vec<u64>)> = HashMap::new();
    let mut markers: BTreeMap<String, ([f64; 3], &'static str)> = BTreeMap::new();
    let mut frogs: BTreeMap<String, [f64; 3]> = BTreeMap::new();
    let mut tears: Vec<[f64; 3]> = Vec::new();
    let mut fairies: BTreeMap<String, [f64; 3]> = BTreeMap::new();

    let mut name_table: Vec<String> = Vec::new();
    let mut name_to_idx: HashMap<String, i64> = HashMap::new();
    let mut resolved_cache: HashMap<(u8, String), i64> = HashMap::new();
    let mut raw_npcs: Vec<RawEntity> = Vec::new();
    let mut raw_animals: Vec<RawEntity> = Vec::new();
    let mut raw_plants: Vec<RawEntity> = Vec::new();
    let mut raw_monsters: Vec<RawEntity> = Vec::new();
    let mut forsale_actors: Vec<(String, [f64; 3], &'static str)> = Vec::new();
    let mut chest_drops_raw: HashMap<String, Vec<ChestDrop>> = HashMap::new();

    let mut get_name_idx = |cat_kind: u8, g: &str| -> i64 {
        let ck = (cat_kind, g.to_string());
        if let Some(&idx) = resolved_cache.get(&ck) {
            return idx;
        }
        let label = match cat_kind {
            0 => {
                let s = resolve_npc_name(g, &npcs);
                if s.is_empty() {
                    giver_fallback_name.get(g).cloned().unwrap_or_default()
                } else {
                    s
                }
            }
            1 => resolve_animal_name(g, &pb_msg, &items_msg, lang),
            2 => resolve_plant_name(g, &items_msg, &pb_msg),
            _ => resolve_monster_name(g, &bosses_msg),
        };
        if label.is_empty() {
            resolved_cache.insert(ck, -1);
            return -1;
        }
        let idx = if let Some(&existing) = name_to_idx.get(&label) {
            existing
        } else {
            let new_idx = name_table.len() as i64;
            name_table.push(label.clone());
            name_to_idx.insert(label, new_idx);
            new_idx
        };
        resolved_cache.insert(ck, idx);
        idx
    };

    for (path, actors) in parsed_bancs {
        for a in actors {
            let g = a.get("Gyaml").and_then(BymlValue::as_str).unwrap_or("");
            let Some(h) = a.get("Hash").and_then(BymlValue::as_u64) else {
                continue;
            };
            let Some(t) = parse_vec3_byml(a.get("Translate")) else {
                continue;
            };
            if h == 0 || seen.contains(&h) {
                continue;
            }
            let layer = infer_banc_layer(path, t[1]);
            let lyr_idx = match layer {
                "sky" => 1,
                "depths" => 2,
                _ => 0,
            };
            let dyn_map = a.get("Dynamic").and_then(BymlValue::as_dict);

            if matches!(g, "Npc_HiddenKorokFly" | "Npc_HiddenKorokGround") {
                let ht = dyn_map
                    .and_then(|d| d.get("HideType"))
                    .and_then(BymlValue::as_i64);
                korok_kind.insert(h, (g.to_string(), ht));
            } else if g == "Obj_Plant_Korok_A_01" {
                let ft = dyn_map
                    .and_then(|d| d.get("TrackingFlowerType"))
                    .and_then(BymlValue::as_i64);
                flowers.push((t, ft));
            } else if g.starts_with("Enemy_CaveMaster") {
                let loc = dyn_map
                    .and_then(|d| d.get("LocationName"))
                    .and_then(BymlValue::as_str)
                    .unwrap_or("");
                frogs.entry(loc.to_string()).or_insert(t);
            } else if g == "LocationMarker" {
                let loc = dyn_map
                    .and_then(|d| d.get("Location"))
                    .and_then(BymlValue::as_str)
                    .unwrap_or("");
                if is_marker_place(loc) {
                    markers.entry(loc.to_string()).or_insert((t, layer));
                }
            } else if g == "FldObj_KorokStartingBlock_A_01" {
                start_blocks.push(t);
            } else if g == "FldObj_KorokGoalBlock_A_02" {
                landing_blocks.push(t);
            } else if g == "Obj_KorokPotFixedVine_A_01" {
                vine_pots.push(t);
            } else if matches!(g, "KorokCarryPassenger_Pair" | "KorokCarry_Destination") {
                let links = a
                    .get("Links")
                    .and_then(BymlValue::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|l| l.get("Dst").and_then(BymlValue::as_u64))
                            .filter(|&d| d != 0)
                            .collect()
                    })
                    .unwrap_or_default();
                carry.insert(h, (g.to_string(), t, links));
            } else if g == "FldObj_DragonTears_01" {
                tears.push(t);
            } else if is_dress_fairy(g) {
                fairies.entry(g.to_string()).or_insert(t);
            }

            let mut handled_special = false;
            if g.starts_with("Enemy_Lynel") {
                seen.insert(h);
                handled_special = true;
                let base_g = g.replace("_Boss", "");
                let bname = bosses_msg
                    .get(&format!("{base_g}_Name"))
                    .map(String::as_str)
                    .unwrap_or_else(|| ltxt(lang, "Lynel", "Centaleão"));
                cats.get_mut("lynels").unwrap().push(json!({
                    "display_name": bname,
                    "position": pos_json(t),
                    "layer": layer,
                }));
            } else if g.starts_with("Enemy_") {
                let kind = g.split('_').nth(1).unwrap_or("");
                let bflag = mmh3(&format!("IsDefeatBossEnemy.{h}"), 0);
                if let Some(bkey) = boss_category(kind)
                    && bool_flags.contains(&bflag)
                {
                    seen.insert(h);
                    handled_special = true;
                    let bname = bosses_msg
                        .get(&format!("{g}_Name"))
                        .cloned()
                        .unwrap_or_else(|| g.replace("Enemy_", "").replace('_', " "));
                    cats.get_mut(bkey).unwrap().push(json!({
                        "display_name": bname,
                        "completion_hash": bflag,
                        "position": pos_json(t),
                        "layer": layer,
                    }));
                }
            } else if g == "Npc_CraftSignboard001" {
                seen.insert(h);
                handled_special = true;
                cats.get_mut("addison_signposts").unwrap().push(json!({
                    "guid": h.to_string(),
                    "display_name": ltxt(lang, "Hudson Sign (Addison)", "Placa do Hudson (Addison)"),
                    "position": pos_json(t),
                    "layer": layer,
                }));
            } else if g.starts_with("TBox_") {
                handled_special = true;
                seen.insert(h);
                let drop = dyn_map
                    .and_then(|d| d.get("Drop__DropActor"))
                    .and_then(BymlValue::as_str)
                    .unwrap_or("");
                let mut record_drop = |raw_actor: &str, kind_lbl: &str| {
                    if !raw_actor.is_empty() {
                        let (cid, _) = canonical_item_id(raw_actor, &pouch_ids);
                        if pouch_ids.contains(&cid) {
                            chest_drops_raw.entry(cid).or_default().push(ChestDrop {
                                kind: kind_lbl.to_string(),
                                x: round_int(t[0]),
                                z: round_int(t[2]),
                                layer,
                            });
                        }
                    }
                };
                let sage_lbl = items_msg
                    .get("Obj_SageWill_Name")
                    .map(String::as_str)
                    .unwrap_or_else(|| ltxt(lang, "Sage's Will", "Vontade de Sábio"));
                if drop == "Obj_SageWill" {
                    record_drop(drop, sage_lbl);
                    cats.get_mut("sages_wills").unwrap().push(json!({
                        "guid": h.to_string(),
                        "display_name": sage_lbl,
                        "position": pos_json(t),
                        "layer": layer,
                    }));
                } else if let Some(armor_id) = treasure_maps.get(drop) {
                    let omap_lbl = items_msg
                        .get("Obj_TreasureMap_Name")
                        .map(String::as_str)
                        .unwrap_or_else(|| ltxt(lang, "Old Map", "Mapa antigo"));
                    record_drop(drop, omap_lbl);
                    let armor_name = resolve_drop_name(armor_id);
                    let disp = if !armor_name.is_empty() {
                        format!("{omap_lbl} ({armor_name})")
                    } else {
                        let tail = &drop[drop.len().saturating_sub(2)..];
                        format!("{omap_lbl} ({tail})")
                    };
                    cats.get_mut("old_maps").unwrap().push(json!({
                        "completion_hash": mmh3(&format!("IsFindTreasureMap.{armor_id}"), 0),
                        "display_name": disp,
                        "position": pos_json(t),
                        "layer": layer,
                    }));
                } else if drop.starts_with("Obj_AutoBuilderDraftAssassin_") {
                    let yiga_lbl = ltxt(lang, "Yiga Schematic", "Esquema Yiga");
                    record_drop(drop, yiga_lbl);
                    let disp = drafts
                        .get(&format!("{drop}_Name"))
                        .map(String::as_str)
                        .unwrap_or(yiga_lbl);
                    cats.get_mut("yiga_schematics").unwrap().push(json!({
                        "completion_hash": mmh3(&format!("ReadyMadeAutoBuilderDraft.{drop}.IsOwned"), 0),
                        "display_name": disp,
                        "position": pos_json(t),
                        "layer": layer,
                    }));
                } else {
                    let is_armor = drop.starts_with("Armor_");
                    let key = if is_armor {
                        "armor_chests"
                    } else {
                        "treasure_chests"
                    };
                    let fallback = if is_armor {
                        ltxt(lang, "Armor", "Armadura")
                    } else {
                        ltxt(lang, "Treasure Chest", "Baú do Tesouro")
                    };
                    let kind_lbl = if is_armor {
                        ltxt(lang, "Armor Chest", "Baú de Armadura")
                    } else {
                        ltxt(lang, "Treasure Chest", "Baú do Tesouro")
                    };
                    record_drop(drop, kind_lbl);
                    let dname = resolve_drop_name(drop);
                    cats.get_mut(key).unwrap().push(json!({
                        "guid": h.to_string(),
                        "display_name": if dname.is_empty() { fallback } else { &dname },
                        "position": pos_json(t),
                        "layer": layer,
                    }));
                }
            }

            if let Some(links) = a.get("Links").and_then(BymlValue::as_array) {
                for lk in links {
                    if lk.get("Name").and_then(BymlValue::as_str) == Some("ForSale")
                        || lk.get("Gyaml").and_then(BymlValue::as_str) == Some("ForSale")
                    {
                        let fs_id = dyn_map
                            .and_then(|d| d.get("EquipArmorName1"))
                            .and_then(BymlValue::as_str)
                            .unwrap_or(g);
                        if !fs_id.is_empty() {
                            forsale_actors.push((fs_id.to_string(), t, layer));
                        }
                        break;
                    }
                }
            }

            if handled_special || entity_seen.contains(&h) {
                continue;
            }

            if g.starts_with("Npc_")
                || (non_main_givers.contains_key(g)
                    && (g.starts_with("NPC_") || g.starts_with("subchallnpc")))
            {
                let nidx = get_name_idx(0, g);
                if nidx >= 0 {
                    entity_seen.insert(h);
                    raw_npcs.push(RawEntity {
                        x: round_int(t[0]),
                        z: round_int(t[2]),
                        y: round_int(t[1]),
                        lyr: lyr_idx,
                        nidx,
                        tag: g.to_string(),
                    });
                }
            } else if g.starts_with("Animal_") || g.starts_with("GameRomHorse") {
                let nidx = get_name_idx(1, g);
                if nidx >= 0 {
                    entity_seen.insert(h);
                    raw_animals.push(RawEntity {
                        x: round_int(t[0]),
                        z: round_int(t[2]),
                        y: round_int(t[1]),
                        lyr: lyr_idx,
                        nidx,
                        tag: String::new(),
                    });
                }
            } else if g.starts_with("Enemy_") {
                let nidx = get_name_idx(3, g);
                if nidx >= 0 {
                    entity_seen.insert(h);
                    raw_monsters.push(RawEntity {
                        x: round_int(t[0]),
                        z: round_int(t[2]),
                        y: round_int(t[1]),
                        lyr: lyr_idx,
                        nidx,
                        tag: String::new(),
                    });
                }
            } else if g.starts_with("Item_Plant_")
                || g.starts_with("Item_Fruit_")
                || g.starts_with("Item_Mushroom_")
                || GATHER_FRUITS.contains(&g)
            {
                let nidx = get_name_idx(2, g);
                if nidx >= 0 {
                    entity_seen.insert(h);
                    raw_plants.push(RawEntity {
                        x: round_int(t[0]),
                        z: round_int(t[2]),
                        y: round_int(t[1]),
                        lyr: lyr_idx,
                        nidx,
                        tag: String::new(),
                    });
                }
            }
        }
    }

    // Koroks
    let trails = flower_trails(&flowers, 60.0);
    let mut carry_pairs: Vec<([f64; 3], [f64; 3])> = Vec::new();
    for (g, t, links) in carry.values() {
        if g != "KorokCarryPassenger_Pair" {
            continue;
        }
        for &d in links {
            if let Some((dg, dt, _)) = carry.get(&d)
                && dg == "KorokCarry_Destination"
            {
                carry_pairs.push((*t, *dt));
                break;
            }
        }
    }

    if let Some(hk_dict) = hk_doc.as_dict() {
        for (hk_group, entries_val) in hk_dict {
            let Some(entries) = entries_val.as_dict() else {
                continue;
            };
            let is_carry = hk_group == "CarryKorok";
            for (iid, t_val) in entries {
                let Some(t) = parse_vec3_byml(Some(t_val)) else {
                    continue;
                };
                let h = iid.parse::<u64>().unwrap_or(0);
                let hide = korok_kind.get(&h).and_then(|(_, ht)| *ht);
                let layer = if t[1] > 680.0 { "sky" } else { "surface" };
                if !is_carry {
                    let mut puzzle = hide_type_label(hide, lang);
                    if hide == Some(10) && nearest_point(&vine_pots, t, Some(30.0)).is_some() {
                        puzzle = ltxt(lang, "Acorn in hole", "Bolota no buraco");
                    }
                    let mut o = json!({
                        "completion_hash": mmh3(&format!("IsAppearKorok.{iid}"), 0),
                        "display_name": format!("Korok ({puzzle})"),
                        "position": pos_json(t),
                        "puzzle_type": puzzle,
                        "layer": layer,
                    });
                    if hide == Some(3)
                        && !trails.is_empty()
                        && let Some(end) = trails.iter().min_by(|a, b| {
                            dist3(*a.last().unwrap(), t).total_cmp(&dist3(*b.last().unwrap(), t))
                        })
                        && dist3(*end.last().unwrap(), t) < 35.0
                    {
                        let tpts: Vec<Value> = end.iter().map(|&p| pos_json(p)).collect();
                        o["path"] = json!({"trail": tpts});
                    } else if hide == Some(4)
                        && let Some(&start) = nearest_point(&start_blocks, t, Some(250.0))
                    {
                        o["path"] = json!({"start": pos_json(start), "end": pos_json(t)});
                    } else if hide == Some(11)
                        && let Some(&start) = nearest_point(&start_blocks, t, Some(250.0))
                        && let Some(&land) = nearest_point(&landing_blocks, t, Some(80.0))
                    {
                        o["path"] = json!({"start": pos_json(start), "end": pos_json(land)});
                    }
                    cats.get_mut("hidden_koroks").unwrap().push(o);
                } else {
                    let mut o = json!({
                        "completion_hash": mmh3(&format!("KorokCarryProgress.{iid}"), 0),
                        "display_name": ltxt(lang, "Korok Pair", "Dupla de Koroks"),
                        "position": pos_json(t),
                        "puzzle_type": ltxt(lang, "Carry to friend", "Levar ao amigo"),
                        "layer": layer,
                    });
                    if let Some(&(s, _)) = carry_pairs
                        .iter()
                        .min_by(|a, b| dist3(a.1, t).total_cmp(&dist3(b.1, t)))
                        .filter(|p| dist3(p.1, t) < 5.0)
                    {
                        o["path"] = json!({"start": pos_json(s), "end": pos_json(t)});
                    }
                    cats.get_mut("carry_koroks").unwrap().push(o);
                }
            }
        }
    }

    for (loc, t) in frogs {
        let flag = mmh3(&format!("IsGetCaveMasterMedal.{loc}"), 0);
        if !loc.is_empty() && !bubbul_names.contains(&loc) && bool_flags.contains(&flag) {
            cats.get_mut("bubbuls").unwrap().push(json!({
                "internal_name": loc,
                "display_name": names.get(&loc).cloned().unwrap_or_else(|| loc.clone()),
                "completion_hash": flag,
                "position": pos_json(t),
                "layer": "surface",
            }));
        }
    }

    let shown_locs: HashSet<u32> = cats["locations"]
        .iter()
        .filter_map(|o| o["completion_hash"].as_u64().map(|n| n as u32))
        .collect();
    for (loc, (t, layer)) in markers {
        if shop_names_added.contains(&loc) {
            continue;
        }
        let flag = mmh3(&format!("IsVisitLocation.{loc}"), 0);
        if bool_flags.contains(&flag) && !shown_locs.contains(&flag) {
            cats.get_mut("locations").unwrap().push(json!({
                "internal_name": loc,
                "display_name": names.get(&loc).cloned().unwrap_or_else(|| loc.clone()),
                "completion_hash": flag,
                "position": pos_json(t),
                "layer": layer,
            }));
        }
    }

    for (name, (display, t)) in tear_areas {
        let flag = mmh3(&format!("Complete_{name}"), 0);
        if bool_flags.contains(&flag) {
            let spot = nearest_point(&tears, t, Some(600.0)).copied().unwrap_or(t);
            cats.get_mut("dragon_tears").unwrap().push(json!({
                "internal_name": name,
                "display_name": display,
                "completion_hash": flag,
                "position": pos_json(spot),
                "layer": "surface",
            }));
        }
    }

    for (g, t) in fairies {
        let short = &g[4..];
        let flag = mmh3(&format!("IsAppear_{short}"), 0);
        if bool_flags.contains(&flag) {
            let disp = npcs
                .get(&format!("{g}_Name"))
                .map(String::as_str)
                .unwrap_or_else(|| ltxt(lang, "Great Fairy", "Grande Fada"));
            cats.get_mut("great_fairies").unwrap().push(json!({
                "display_name": disp,
                "completion_hash": flag,
                "position": pos_json(t),
                "layer": "surface",
            }));
        }
    }

    for &(draft, site) in SCHEMA_SITES {
        if let Some(&t) = places.get(site) {
            let disp = drafts
                .get(&format!("{draft}_Name"))
                .map(String::as_str)
                .unwrap_or(draft);
            cats.get_mut("schema_stones").unwrap().push(json!({
                "completion_hash": mmh3(&format!("ReadyMadeAutoBuilderDraft.{draft}.IsOwned"), 0),
                "display_name": disp,
                "position": pos_json(t),
                "layer": "depths",
            }));
        }
    }

    reporter.update(|s| {
        s.progress = 92;
        s.message = "Processing shops, quest NPCs, and entities...".into();
    });

    // Shops goods (ForSale + ShopParam)
    let cur_zonaite = items_msg
        .get("Item_Ore_L_Name")
        .map(String::as_str)
        .unwrap_or("Zonaite")
        .to_string();
    let cur_large_zonaite = items_msg
        .get("Item_Ore_M_Name")
        .map(String::as_str)
        .unwrap_or_else(|| ltxt(lang, "Large Zonaite", "Zonaíta grande"))
        .to_string();
    let cur_poe = items_msg
        .get("MinusRupee_00_Name")
        .map(String::as_str)
        .unwrap_or("Poes")
        .to_string();
    let cur_crystal = items_msg
        .get("Energy_Material_01_Name")
        .map(String::as_str)
        .unwrap_or_else(|| ltxt(lang, "Crystallized Charge", "Cristal energético"))
        .to_string();

    let shops_list = cats.get_mut("shops").unwrap();
    let mut shop_seen_goods: Vec<HashSet<(String, i64)>> = vec![HashSet::new(); shops_list.len()];
    let mut shop_goods: Vec<Vec<Value>> = vec![Vec::new(); shops_list.len()];

    let mut append_shop_good = |sidx: usize,
                                raw_actor: &str,
                                bundle_ov: Option<i64>,
                                price_ov: Option<i64>,
                                currency: &str| {
        let raw_clean = raw_actor.strip_suffix("_forDisplay").unwrap_or(raw_actor);
        let raw_clean = raw_clean.strip_suffix("_Static").unwrap_or(raw_clean);
        let (canon_id, mut bundle) = canonical_item_id(raw_actor, &pouch_ids);
        if let Some(b) = bundle_ov {
            bundle = b;
        }
        if canon_id.is_empty() || !shop_seen_goods[sidx].insert((canon_id.clone(), bundle)) {
            return;
        }
        let row_raw = pouch_by_id
            .get(raw_clean)
            .or_else(|| pouch_by_id.get(&canon_id))
            .copied();
        let row_can = pouch_by_id.get(&canon_id).copied().or(row_raw);
        let (nm, _) = resolve_item_name_caption(&canon_id, &items_msg, &pb_msg, &attach_msg, lang);
        let price = if let Some(p) = price_ov {
            p
        } else if let Some(rb) = row_raw
            .and_then(|r| r.get("BuyingPrice"))
            .and_then(BymlValue::as_i64)
            .filter(|&v| v > 0)
        {
            rb
        } else {
            row_can
                .and_then(|r| r.get("BuyingPrice"))
                .and_then(BymlValue::as_i64)
                .unwrap_or(0)
                * bundle
        };
        shop_goods[sidx].push(json!({
            "id": canon_id,
            "name": nm,
            "icon": resolve_item_icon_name(&canon_id, &icon_set),
            "price": price,
            "currency": currency,
            "bundle": bundle,
        }));
    };

    for (fs_actor, t_fs, lyr_fs) in &forsale_actors {
        let is_armor = fs_actor.starts_with("Armor_");
        let mut best_sidx: Option<usize> = None;
        let mut best_d2 = 35.0 * 35.0;
        for (sidx, sh) in shops_list.iter().enumerate() {
            if sh["layer"].as_str() != Some(*lyr_fs) {
                continue;
            }
            let icon = sh["icon"].as_str().unwrap_or("");
            let allowed = if is_armor {
                matches!(icon, "shop_armor" | "shop_jewelry")
            } else {
                matches!(
                    icon,
                    "shop_general" | "shop_energy" | "shop_milk" | "shop_etc" | "shop_inn"
                )
            };
            if !allowed {
                continue;
            }
            let iname = sh["internal_name"].as_str().unwrap_or("");
            let max_r = if iname.starts_with("SmeltShopGolem") {
                45.0
            } else {
                35.0
            };
            let dx = sh["position"]["x"].as_f64().unwrap_or(0.0) - t_fs[0];
            let dz = sh["position"]["z"].as_f64().unwrap_or(0.0) - t_fs[2];
            let d2 = dx * dx + dz * dz;
            if d2 <= max_r * max_r && d2 < best_d2 {
                best_d2 = d2;
                best_sidx = Some(sidx);
            }
        }
        if let Some(sidx) = best_sidx {
            let iname = shops_list[sidx]["internal_name"].as_str().unwrap_or("");
            let (canon_tmp, _) = canonical_item_id(fs_actor, &pouch_ids);
            let smelt = if iname.starts_with("SmeltShopGolem") {
                match canon_tmp.as_str() {
                    "Energy_Material_02" | "Item_Enemy_130" => Some((3, cur_zonaite.as_str())),
                    "Energy_Material_03" | "Item_Enemy_131" => {
                        Some((3, cur_large_zonaite.as_str()))
                    }
                    _ => None,
                }
            } else {
                None
            };
            if let Some((pr, cur)) = smelt {
                append_shop_good(sidx, fs_actor, None, Some(pr), cur);
            } else {
                append_shop_good(sidx, fs_actor, None, None, "Rupees");
            }
        }
    }

    let load_shop_param = |pack_path: &str, sub_path: &str| -> Vec<BymlValue> {
        if !romfs.exists(pack_path) {
            return Vec::new();
        }
        let Ok(pbytes) = romfs.read(pack_path) else {
            return Vec::new();
        };
        let Ok(sarc) = parse_sarc(&pbytes) else {
            return Vec::new();
        };
        let Some(raw) = sarc.get(sub_path) else {
            return Vec::new();
        };
        parse_byml(raw)
            .ok()
            .and_then(|doc| match doc {
                BymlValue::Dict(mut m) => match m.remove("GoodsList") {
                    Some(BymlValue::Array(a)) => Some(a),
                    _ => None,
                },
                _ => None,
            })
            .unwrap_or_default()
    };

    let demon_goods = load_shop_param(
        "Pack/Actor/TwnObj_DemonStatue_C_01.pack.zs",
        "Component/ShopParam/DemonStatue_Shop.game__component__ShopParam.bgyml",
    );
    let battery_goods = load_shop_param(
        "Pack/Actor/Npc_Zonau_Golem_Servant_BaseCamp_01.pack.zs",
        "Component/ShopParam/TwnObj_BatteryExchange_A_01.game__component__ShopParam.bgyml",
    );
    let mut hateno_armor_goods = load_shop_param(
        "Pack/Actor/Npc_HatenoVillage019.pack.zs",
        "Component/ShopParam/Npc_HatenoVillage019.game__component__ShopParam.bgyml",
    );
    hateno_armor_goods.extend(load_shop_param(
        "Pack/Actor/Npc_HatenoVillage019_SisterA.pack.zs",
        "Component/ShopParam/Npc_HatenoVillage019_SisterA.game__component__ShopParam.bgyml",
    ));

    let mut apply_goods = |sidx: usize, glist: &[BymlValue], default_currency: &str| {
        for entry in glist {
            let act = basename(entry.get("Actor").and_then(BymlValue::as_str));
            if act.is_empty() {
                continue;
            }
            let (canon_id, bundle) = canonical_item_id(act, &pouch_ids);
            let row_can = pouch_by_id.get(&canon_id).copied();
            let (price, currency) = if let Some(pay) = entry
                .get("PaymentList")
                .and_then(BymlValue::as_array)
                .and_then(|a| a.first())
            {
                let p = pay.get("Num").and_then(BymlValue::as_i64).unwrap_or(3);
                (p, cur_crystal.as_str())
            } else {
                let cur = if entry.get("Currency").and_then(BymlValue::as_str) == Some("MinusRupee")
                {
                    cur_poe.as_str()
                } else {
                    default_currency
                };
                let base_buy = row_can
                    .and_then(|r| r.get("BuyingPrice"))
                    .and_then(BymlValue::as_i64)
                    .unwrap_or(0);
                let offset = entry
                    .get("PriceOffset")
                    .and_then(BymlValue::as_i64)
                    .unwrap_or(0);
                let p = if base_buy != 0 || offset != 0 {
                    (base_buy + offset).max(1)
                } else {
                    0
                };
                (p, cur)
            };
            append_shop_good(sidx, act, Some(bundle), Some(price), currency);
        }
    };

    for (sidx, sh) in shops_list.iter().enumerate() {
        let iname = sh["internal_name"].as_str().unwrap_or("");
        if iname.starts_with("DemonStatue_") || iname == "SmallDemonStatue" {
            apply_goods(sidx, &demon_goods, &cur_poe);
        } else if iname.starts_with("BatteryExchangeShop_") {
            apply_goods(sidx, &battery_goods, &cur_crystal);
        } else if iname == "ShopArmor_Hateno" {
            apply_goods(sidx, &hateno_armor_goods, "Rupees");
        }
    }
    drop(apply_goods);
    drop(append_shop_good);

    for (sidx, sh) in shops_list.iter_mut().enumerate() {
        if !shop_goods[sidx].is_empty() {
            shop_goods[sidx].sort_by(|a, b| {
                let pa = a["price"].as_i64().unwrap_or(0);
                let pb = b["price"].as_i64().unwrap_or(0);
                let na = a["name"].as_str().unwrap_or("");
                let nb = b["name"].as_str().unwrap_or("");
                (pa, na).cmp(&(pb, nb))
            });
            sh["goods"] = Value::Array(std::mem::take(&mut shop_goods[sidx]));
        }
    }

    let masks = load_region_masks_lookup(romfs, &paths.masks_dir);
    let lr_coords: Vec<(i64, f64, f64, f64)> = cats["lightroots"]
        .iter()
        .enumerate()
        .map(|(i, lr)| {
            let rad = lr["reveal_radius"].as_f64().unwrap_or(560.0);
            (
                i as i64,
                lr["position"]["x"].as_f64().unwrap_or(0.0),
                lr["position"]["z"].as_f64().unwrap_or(0.0),
                rad * rad,
            )
        })
        .collect();

    let (clustered_npcs, npc_tags) = cluster_entities(&raw_npcs, 8.0, &masks, &lr_coords, true);
    let (clustered_animals, _) = cluster_entities(&raw_animals, 2.0, &masks, &lr_coords, false);
    let (clustered_plants, _) = cluster_entities(&raw_plants, 5.0, &masks, &lr_coords, false);
    let (clustered_monsters, _) = cluster_entities(&raw_monsters, 2.0, &masks, &lr_coords, false);

    let mut actor_to_clusters: HashMap<String, Vec<usize>> = HashMap::new();
    for (cidx, tset) in npc_tags.iter().enumerate() {
        for ga in tset {
            actor_to_clusters.entry(ga.clone()).or_default().push(cidx);
        }
    }

    let mut npc_quests_map: HashMap<String, Vec<String>> = HashMap::new();
    for (ga, qlist) in non_main_givers {
        let Some(cands) = actor_to_clusters.get(&ga) else {
            continue;
        };
        if cands.is_empty() {
            continue;
        }
        for (qid, pts) in qlist {
            let chosen: Vec<usize> = if cands.len() > 1 && !pts.is_empty() {
                let q_lyr = if pts[0][1] < -220.0 {
                    2
                } else if pts[0][1] > 680.0 {
                    1
                } else {
                    0
                };
                let same_lyr: Vec<usize> = cands
                    .iter()
                    .copied()
                    .filter(|&c| clustered_npcs[c][3] == q_lyr)
                    .collect();
                let pool = if same_lyr.is_empty() {
                    cands.as_slice()
                } else {
                    same_lyr.as_slice()
                };
                let best_c = *pool
                    .iter()
                    .min_by(|&&a, &&b| {
                        let da = pts
                            .iter()
                            .map(|p| {
                                let dx = clustered_npcs[a][0] as f64 - p[0];
                                let dz = clustered_npcs[a][1] as f64 - p[2];
                                dx * dx + dz * dz
                            })
                            .fold(f64::INFINITY, f64::min);
                        let db = pts
                            .iter()
                            .map(|p| {
                                let dx = clustered_npcs[b][0] as f64 - p[0];
                                let dz = clustered_npcs[b][1] as f64 - p[2];
                                dx * dx + dz * dz
                            })
                            .fold(f64::INFINITY, f64::min);
                        da.total_cmp(&db)
                    })
                    .unwrap();
                let min_d2 = pts
                    .iter()
                    .map(|p| {
                        let dx = clustered_npcs[best_c][0] as f64 - p[0];
                        let dz = clustered_npcs[best_c][1] as f64 - p[2];
                        dx * dx + dz * dz
                    })
                    .fold(f64::INFINITY, f64::min);
                if min_d2 <= 160.0 * 160.0 {
                    vec![best_c]
                } else {
                    cands.clone()
                }
            } else {
                cands.clone()
            };

            for cidx in chosen {
                let arr = npc_quests_map.entry(cidx.to_string()).or_default();
                if !arr.contains(&qid) {
                    arr.push(qid.clone());
                }
            }
        }
    }

    let entities = json!({
        "names": name_table,
        "npcs": clustered_npcs,
        "npc_quests": npc_quests_map,
        "animals": clustered_animals,
        "plants": clustered_plants,
        "monsters": clustered_monsters,
    });

    let region_masks: Vec<Value> = OPEN_MASK_BOUNDS
        .iter()
        .map(|&(tname, (c0, r0, tw, th))| {
            json!({
                "id": tname,
                "x0": -6000 + c0 * 1000,
                "z0": -5000 + r0 * 1000,
                "w": tw * 1000,
                "h": th * 1000,
            })
        })
        .collect();

    let mut map_obj = Map::new();
    for (k, v) in cats {
        map_obj.insert(k.to_string(), Value::Array(v));
    }
    map_obj.insert("region_masks".into(), Value::Array(region_masks));
    let map_data = Value::Object(map_obj);

    let chest_drops: HashMap<String, Vec<Value>> = chest_drops_raw
        .into_iter()
        .map(|(k, list)| {
            let vals = list
                .into_iter()
                .map(|d| json!({"kind": d.kind, "x": d.x, "z": d.z, "layer": d.layer}))
                .collect();
            (k, vals)
        })
        .collect();

    write_json_atomic(&paths.entities_path, &entities)?;
    write_json_atomic(&paths.map_data_path, &map_data)?;
    Ok((map_data, entities, chest_drops))
}
