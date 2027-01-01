//! Item catalog, enemy drop index, Compendium, profiles, recipes, memories (`cache/catalog.json`).

use std::collections::{BTreeSet, HashMap, HashSet};

use rayon::prelude::*;
use serde_json::{Map, Value, json};

use super::icons::resolve_item_icon_name;
use super::map_data::{canonical_item_id, resolve_item_name_caption, resolve_monster_name};
use super::{
    AssetError, CachePaths, StatusReporter, basename, ltxt, read_msbt_from_mals, round_int,
    write_json_atomic,
};
use crate::formats::byml::{BymlValue, parse_byml};
use crate::formats::mmh3::mmh3;
use crate::formats::romfs::Romfs;
use crate::formats::sarc::parse_sarc;

#[allow(clippy::too_many_arguments)]
pub fn build_catalog(
    romfs: &Romfs,
    mals: &HashMap<String, &[u8]>,
    pouch_rows: &[BymlValue],
    map_data: Option<&Value>,
    entities: Option<&Value>,
    chest_drops: Option<&HashMap<String, Vec<Value>>>,
    lang: &str,
    paths: &CachePaths,
    reporter: &StatusReporter,
) -> Result<Value, AssetError> {
    reporter.update(|s| {
        s.step = "catalog".into();
        s.progress = 0;
        s.total = 100;
        s.message = "Building wiki catalog, drops, and archives...".into();
    });

    let pouch_msg = read_msbt_from_mals(mals, "ActorMsg/PouchContent");
    let attach_msg = read_msbt_from_mals(mals, "ActorMsg/Attachment");
    let cook_effect_msg = read_msbt_from_mals(mals, "StaticMsg/CookEffect");
    let buff_msg = read_msbt_from_mals(mals, "StaticMsg/Buff");
    let pb_msg = read_msbt_from_mals(mals, "ActorMsg/PictureBook");
    let mut bosses_msg = pb_msg.clone();
    bosses_msg.extend(read_msbt_from_mals(mals, "ActorMsg/Boss"));
    let cd_msg = read_msbt_from_mals(mals, "ActorMsg/CharaDirectory");
    let dm_msg = read_msbt_from_mals(mals, "StaticMsg/DragonMemory");
    let mut loc_names = read_msbt_from_mals(mals, "LocationMsg/Location");
    loc_names.extend(read_msbt_from_mals(mals, "LocationMsg/Dungeon"));

    let icon_set: HashSet<String> = romfs
        .find("UI/Tex/Icon/", ".bntx.zs")
        .into_iter()
        .map(|p| basename(Some(p)).to_string())
        .collect();
    let pouch_ids: HashSet<String> = pouch_rows
        .iter()
        .filter_map(|r| r.get("__RowId").and_then(BymlValue::as_str))
        .map(ToOwned::to_owned)
        .collect();

    let mut items: HashMap<String, Map<String, Value>> = HashMap::new();
    for row in pouch_rows {
        let Some(rid) = row.get("__RowId").and_then(BymlValue::as_str) else {
            continue;
        };
        let (nm, cap) = resolve_item_name_caption(rid, &pouch_msg, &pb_msg, &attach_msg, lang);
        let mut entry = Map::new();
        entry.insert("id".into(), Value::String(rid.to_string()));
        entry.insert("name".into(), Value::String(nm));
        entry.insert("caption".into(), Value::String(cap));
        entry.insert(
            "category".into(),
            Value::String(
                row.get("PouchCategory")
                    .and_then(BymlValue::as_str)
                    .unwrap_or("")
                    .to_string(),
            ),
        );
        entry.insert(
            "sort_key".into(),
            Value::from(
                row.get("PouchSortKey")
                    .and_then(BymlValue::as_i64)
                    .unwrap_or(0),
            ),
        );
        entry.insert(
            "buy".into(),
            Value::from(
                row.get("BuyingPrice")
                    .and_then(BymlValue::as_i64)
                    .unwrap_or(0),
            ),
        );
        entry.insert(
            "sell".into(),
            Value::from(
                row.get("SellingPrice")
                    .and_then(BymlValue::as_i64)
                    .unwrap_or(0),
            ),
        );
        entry.insert(
            "heal".into(),
            Value::from(
                row.get("HitPointRecover")
                    .and_then(BymlValue::as_i64)
                    .unwrap_or(0),
            ),
        );
        entry.insert(
            "power".into(),
            Value::from(
                row.get("EquipmentPerformance")
                    .and_then(BymlValue::as_i64)
                    .unwrap_or(0),
            ),
        );
        entry.insert(
            "rank".into(),
            Value::from(
                row.get("ArmorRank")
                    .and_then(BymlValue::as_i64)
                    .unwrap_or(0),
            ),
        );
        entry.insert(
            "effect".into(),
            Value::String(
                row.get("CureEffectType")
                    .and_then(BymlValue::as_str)
                    .unwrap_or("None")
                    .to_string(),
            ),
        );
        entry.insert(
            "icon".into(),
            Value::String(resolve_item_icon_name(rid, &icon_set)),
        );
        items.insert(rid.to_string(), entry);
    }

    // Parallel enemy drop scan
    let enemy_packs = romfs.find("Pack/Actor/Enemy_", ".pack.zs");
    let drop_results: Vec<(String, Vec<String>)> = enemy_packs
        .par_iter()
        .map(|&epath| {
            let eg = basename(Some(epath));
            let mname = resolve_monster_name(eg, &bosses_msg);
            if mname.is_empty() {
                return (String::new(), Vec::new());
            }
            let Ok(raw) = romfs.read(epath) else {
                return (String::new(), Vec::new());
            };
            let Ok(sarc) = parse_sarc(&raw) else {
                return (String::new(), Vec::new());
            };
            let mut found = Vec::new();
            for (k, &v) in &sarc {
                if k.starts_with("Drop/DropTableElementList/")
                    && k.ends_with(".bgyml")
                    && let Ok(doc) = parse_byml(v)
                    && let Some(arr) = doc.get("DropTableElement").and_then(BymlValue::as_array)
                {
                    for el in arr {
                        let raw_drop =
                            basename(el.get("DropActorName").and_then(BymlValue::as_str));
                        if !raw_drop.is_empty() {
                            let (cid, _) = canonical_item_id(raw_drop, &pouch_ids);
                            found.push(cid);
                        }
                    }
                }
            }
            (mname, found)
        })
        .collect();

    let mut item_to_monsters: HashMap<String, BTreeSet<String>> = HashMap::new();
    for (mname, drops) in drop_results {
        if mname.is_empty() {
            continue;
        }
        for cid in drops {
            if items.contains_key(&cid) {
                item_to_monsters
                    .entry(cid)
                    .or_default()
                    .insert(mname.clone());
            }
        }
    }

    // Index shops, dispensers, and world entities for "Where to get"
    let mut item_to_shops: HashMap<String, Vec<Value>> = HashMap::new();
    if let Some(shops) = map_data
        .and_then(|md| md.get("shops"))
        .and_then(Value::as_array)
    {
        for sh in shops {
            if let Some(goods) = sh.get("goods").and_then(Value::as_array) {
                for g in goods {
                    let cid = g["id"].as_str().unwrap_or("");
                    if !items.contains_key(cid) {
                        continue;
                    }
                    item_to_shops
                        .entry(cid.to_string())
                        .or_default()
                        .push(json!({
                            "name": sh["display_name"],
                            "sub": sh.get("sub_label").and_then(Value::as_str).unwrap_or(""),
                            "price": g["price"],
                            "currency": g["currency"],
                            "bundle": g.get("bundle").and_then(Value::as_i64).unwrap_or(1),
                            "x": round_int(sh["position"]["x"].as_f64().unwrap_or(0.0)),
                            "z": round_int(sh["position"]["z"].as_f64().unwrap_or(0.0)),
                            "layer": sh.get("layer").and_then(Value::as_str).unwrap_or("surface"),
                        }));
                }
            }
        }
    }

    let mut capsule_by_content: HashMap<String, String> = HashMap::new();
    for row in pouch_rows {
        let cap = basename(row.get("CapsuleContent").and_then(BymlValue::as_str));
        if !cap.is_empty()
            && let Some(rid) = row.get("__RowId").and_then(BymlValue::as_str)
        {
            capsule_by_content.insert(cap.to_string(), rid.to_string());
        }
    }
    let mut item_to_dispensers: HashMap<String, Vec<Value>> = HashMap::new();
    if let Some(disps) = map_data
        .and_then(|md| md.get("dispensers"))
        .and_then(Value::as_array)
    {
        for disp in disps {
            if let Some(cids) = disp.get("content_ids").and_then(Value::as_array) {
                for cid_v in cids {
                    let cid = cid_v.as_str().unwrap_or("");
                    let target = if items.contains_key(cid) {
                        cid
                    } else {
                        capsule_by_content
                            .get(cid)
                            .map(String::as_str)
                            .unwrap_or("")
                    };
                    if !target.is_empty() && items.contains_key(target) {
                        item_to_dispensers
                            .entry(target.to_string())
                            .or_default()
                            .push(json!({
                                "x": round_int(disp["position"]["x"].as_f64().unwrap_or(0.0)),
                                "z": round_int(disp["position"]["z"].as_f64().unwrap_or(0.0)),
                                "layer": disp.get("layer").and_then(Value::as_str).unwrap_or("surface"),
                            }));
                    }
                }
            }
        }
    }

    let mut ent_name_counts: HashMap<String, (&'static str, usize)> = HashMap::new();
    if let Some(ent_obj) = entities {
        let e_names = ent_obj
            .get("names")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        for ecat in ["plants", "animals"] {
            let mut per_name: HashMap<usize, usize> = HashMap::new();
            if let Some(arr) = ent_obj.get(ecat).and_then(Value::as_array) {
                for ent in arr {
                    if let Some(nidx) = ent.get(4).and_then(Value::as_u64) {
                        *per_name.entry(nidx as usize).or_default() += 1;
                    }
                }
            }
            for (nidx, cnt) in per_name {
                if let Some(nm) = e_names.get(nidx).and_then(Value::as_str) {
                    ent_name_counts.entry(nm.to_string()).or_insert((ecat, cnt));
                }
            }
        }
    }

    // Hyrule Compendium (PictureBook)
    let res_bytes = romfs.read("Pack/ResidentCommon.pack.zs")?;
    let res_sarc = parse_sarc(&res_bytes)?;
    let pb_cats = [
        ("Animal", ltxt(lang, "Creatures", "Animais")),
        ("Enemy", ltxt(lang, "Monsters", "Monstros")),
        ("Material", ltxt(lang, "Materials", "Materiais")),
        ("Weapon", ltxt(lang, "Equipment", "Equipamentos")),
        ("Treasure", ltxt(lang, "Treasure", "Tesouros")),
    ];
    let pb_icons: HashSet<String> = romfs
        .find("UI/Tex/PictureBook/", "_Icon.bntx.zs")
        .into_iter()
        .filter_map(|p| p.rsplit('/').next()?.strip_suffix("_Icon.bntx.zs"))
        .map(ToOwned::to_owned)
        .collect();

    let mut compendium = Vec::new();
    let mut pb_locs_by_actor: HashMap<String, Vec<String>> = HashMap::new();
    let mut pb_idx = 1usize;
    for (cat_key, cat_label) in pb_cats {
        let sub = format!("Game/PictureBookInfo/{cat_key}.game__ui__PictureBookInfo.bgyml");
        let Some(&raw) = res_sarc.get(&sub) else {
            continue;
        };
        let doc = parse_byml(raw)?;
        if let Some(arr) = doc
            .get("PictureBookParamArray")
            .and_then(BymlValue::as_array)
        {
            for entry in arr {
                let actor = entry
                    .get("ActorNameShort")
                    .and_then(BymlValue::as_str)
                    .unwrap_or("");
                let locs: Vec<String> = entry
                    .get("LocationShort")
                    .and_then(BymlValue::as_array)
                    .map(|la| {
                        la.iter()
                            .filter_map(BymlValue::as_str)
                            .filter(|&l| l != "Unknown")
                            .map(|l| loc_names.get(l).cloned().unwrap_or_else(|| l.to_string()))
                            .collect()
                    })
                    .unwrap_or_default();
                if !locs.is_empty() {
                    pb_locs_by_actor.insert(actor.to_string(), locs.clone());
                }
                let name = pb_msg
                    .get(&format!("{actor}_Name"))
                    .map(String::as_str)
                    .or_else(|| items.get(actor).and_then(|it| it["name"].as_str()))
                    .unwrap_or(actor)
                    .to_string();
                compendium.push(json!({
                    "index": pb_idx,
                    "id": actor,
                    "category": cat_key,
                    "category_label": cat_label,
                    "name": name,
                    "caption": pb_msg.get(&format!("{actor}_Caption")).map(String::as_str).unwrap_or(""),
                    "locations": locs,
                    "state_hash": mmh3(&format!("PictureBookData.{actor}.State"), 0),
                    "has_icon": pb_icons.contains(actor),
                }));
                pb_idx += 1;
            }
        }
    }

    // Attach `sources` to items
    let mut items_out = Map::new();
    for (rid, mut entry) in items {
        let mut sources = Map::new();
        if let Some(s) = item_to_shops.remove(&rid) {
            sources.insert("shops".into(), Value::Array(s));
        }
        if let Some(cd) = chest_drops
            && let Some(ch_list) = cd.get(&rid)
        {
            sources.insert(
                "chests".into(),
                Value::Array(ch_list.iter().take(10).cloned().collect()),
            );
            sources.insert("chest_total".into(), Value::from(ch_list.len()));
        }
        if let Some(d) = item_to_dispensers.remove(&rid) {
            sources.insert("dispensers".into(), Value::Array(d));
        }
        if let Some(nm) = entry["name"].as_str()
            && let Some(&(w_cat, w_cnt)) = ent_name_counts.get(nm)
        {
            sources.insert(
                "world".into(),
                json!({"cat": w_cat, "name": nm, "count": w_cnt}),
            );
        }
        if let Some(drops) = item_to_monsters.remove(&rid) {
            let list: Vec<Value> = drops.into_iter().take(10).map(Value::String).collect();
            sources.insert("drops".into(), Value::Array(list));
        }
        let alt_pb = rid
            .replace("Animal_Fish_", "Item_FishGet_")
            .replace("Animal_Insect_", "Item_InsectGet_");
        if let Some(regs) = pb_locs_by_actor
            .get(&rid)
            .or_else(|| pb_locs_by_actor.get(&alt_pb))
        {
            sources.insert("regions".into(), json!(regs));
        }
        if !sources.is_empty() {
            entry.insert("sources".into(), Value::Object(sources));
        }
        items_out.insert(rid, Value::Object(entry));
    }

    // Character Profiles (CharaDirectory)
    let boot_bytes = romfs.read("Pack/Bootup.Nin_NX_NVN.pack.zs")?;
    let boot_sarc = parse_sarc(&boot_bytes)?;
    let cd_icons: HashSet<String> = romfs
        .find("UI/Tex/CharaDirectory/", "_Icon.bntx.zs")
        .into_iter()
        .filter_map(|p| p.rsplit('/').next()?.strip_suffix("_Icon.bntx.zs"))
        .map(ToOwned::to_owned)
        .collect();
    let mut profiles = Vec::new();
    if let Some(&raw) = boot_sarc
        .get("UI/CharaDirectoryParamTable/Default.game__ui__CharaDirectoryParamTable.bgyml")
    {
        let doc = parse_byml(raw)?;
        if let Some(arr) = doc.get("ParamTable").and_then(BymlValue::as_array) {
            for entry in arr {
                let cid = basename(entry.get("Name").and_then(BymlValue::as_str));
                if cid.is_empty() {
                    continue;
                }
                let use_flag = entry
                    .get("UseFlag")
                    .and_then(BymlValue::as_str)
                    .filter(|s| !s.is_empty());
                let caption = cd_msg
                    .get(&format!("{cid}_Caption"))
                    .or_else(|| cd_msg.get(&format!("{cid}_Second_Caption")))
                    .or_else(|| cd_msg.get(&format!("{cid}_Normal_Caption")))
                    .or_else(|| cd_msg.get(&format!("{cid}_First_Caption")))
                    .map(String::as_str)
                    .unwrap_or("");
                let alias = cd_msg
                    .get(&format!("{cid}_Alias"))
                    .or_else(|| cd_msg.get(&format!("{cid}_Second_Alias")))
                    .or_else(|| cd_msg.get(&format!("{cid}_Normal_Alias")))
                    .or_else(|| cd_msg.get(&format!("{cid}_First_Alias")))
                    .map(String::as_str)
                    .unwrap_or("");
                profiles.push(json!({
                    "id": cid,
                    "name": cd_msg.get(&format!("{cid}_Name")).map(String::as_str).unwrap_or(cid),
                    "alias": alias,
                    "caption": caption,
                    "race": entry.get("Race").and_then(BymlValue::as_str).unwrap_or(""),
                    "tips_hash": mmh3(&format!("CharaDirectory_IsInstantTipsDisplayed.{cid}"), 0),
                    "use_hash": use_flag.map(|f| Value::from(mmh3(f, 0))).unwrap_or(Value::Null),
                    "have_talked_hash": mmh3(&format!("HaveTalked.{cid}"), 0),
                    "has_icon": cd_icons.contains(cid),
                }));
            }
        }
    }

    // Recipes
    let rc_doc = parse_byml(
        &romfs
            .read("Cooking/RecipeCardTable/RecipeCardTable.game__cooking__RecipeCardTable.bgyml")?,
    )?;
    let mut recipes = Vec::new();
    if let Some(arr) = rc_doc.get("RecipeArray").and_then(BymlValue::as_array) {
        for (i, rid_v) in arr.iter().enumerate() {
            let Some(rid) = rid_v.as_str() else { continue };
            recipes.push(json!({
                "index": i + 1,
                "id": rid,
                "name": pouch_msg.get(&format!("{rid}_Name")).map(String::as_str).unwrap_or(rid),
                "caption": pouch_msg.get(&format!("{rid}_Caption")).map(String::as_str).unwrap_or(""),
                "flag_hash": mmh3(&format!("RecipeCard.Content.{rid}.IsCooked"), 0),
                "icon": resolve_item_icon_name(rid, &icon_set),
            }));
        }
    }

    // Memories
    let am_doc = parse_byml(
        &romfs.read("UI/AdventureMemorySetTable/AdventureMemorySetTable.game__ui__AdventureMemorySetTable.bgyml")?,
    )?;
    let mut memories = Vec::new();
    if let Some(arr) = am_doc
        .get("AdventureMemorySetArray")
        .and_then(BymlValue::as_array)
    {
        for (i, entry) in arr.iter().enumerate() {
            let ev = basename(entry.get("EventName").and_then(BymlValue::as_str));
            let open_cond = entry
                .get("OpenCondition")
                .and_then(BymlValue::as_str)
                .filter(|s| !s.is_empty());
            memories.push(json!({
                "index": i + 1,
                "id": ev,
                "dragon_index": entry.get("DragonMemoryIndex").and_then(BymlValue::as_i64).map(Value::from).unwrap_or(Value::Null),
                "is_dragon": entry.get("IsDragonMemory").and_then(BymlValue::as_bool).unwrap_or(false),
                "title": dm_msg.get(&format!("{ev}_Title")).map(String::as_str).unwrap_or(ev),
                "caption": dm_msg.get(&format!("{ev}_Caption")).map(String::as_str).unwrap_or(""),
                "flag_hash": mmh3(&format!("IsGetAdventureMemory.{ev}"), 0),
                "cond_hash": open_cond.map(|c| Value::from(mmh3(c, 0))).unwrap_or(Value::Null),
            }));
        }
    }

    // Effects translation table (match Python quirk: keep *_Name and stripped key)
    let mut effects = Map::new();
    for src in [&cook_effect_msg, &buff_msg] {
        for (k, v) in src {
            effects.insert(k.clone(), Value::String(v.clone()));
            if let Some(stripped) = k.strip_suffix("_Name") {
                effects.insert(stripped.to_string(), Value::String(v.clone()));
            }
        }
    }

    let catalog = json!({
        "items": Value::Object(items_out),
        "compendium": compendium,
        "profiles": profiles,
        "recipes": recipes,
        "memories": memories,
        "effects": Value::Object(effects),
    });
    write_json_atomic(&paths.catalog_path, &catalog)?;
    Ok(catalog)
}
