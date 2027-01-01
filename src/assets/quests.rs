//! Adventure Log / quest extractor (`cache/quests.json`).

use std::collections::{BTreeSet, HashMap, HashSet};

use serde_json::{Map, Value, json};

use super::{
    AssetError, CachePaths, StatusReporter, basename, pick_latest_product, read_msbt_from_mals,
    round_places, write_json_atomic,
};
use crate::formats::byml::{BymlValue, parse_byml};
use crate::formats::mmh3::mmh3;
use crate::formats::romfs::Romfs;

fn quest_category(cat: Option<&str>) -> &'static str {
    match cat {
        Some("Main") => "main_quest",
        Some("ImportantMini") => "side_adventure",
        Some("Sub") => "shrine_quest",
        _ => "side_quest",
    }
}

fn extract_points(node: &BymlValue, out: &mut Vec<[f64; 3]>) {
    match node {
        BymlValue::Dict(d) => {
            if let (Some(x), Some(y), Some(z)) = (
                d.get("X").and_then(BymlValue::as_f64),
                d.get("Y").and_then(BymlValue::as_f64),
                d.get("Z").and_then(BymlValue::as_f64),
            ) {
                let pt = [round_places(x, 1), round_places(y, 1), round_places(z, 1)];
                if !out.contains(&pt) {
                    out.push(pt);
                }
                return;
            }
            for v in d.values() {
                extract_points(v, out);
            }
        }
        BymlValue::Array(arr) => {
            for v in arr {
                extract_points(v, out);
            }
        }
        _ => {}
    }
}

fn byml_to_json_value(v: &BymlValue) -> Value {
    match v {
        BymlValue::Null => Value::Null,
        BymlValue::Bool(b) => Value::Bool(*b),
        BymlValue::I32(n) => Value::from(*n),
        BymlValue::U32(n) => Value::from(*n),
        BymlValue::I64(n) => Value::from(*n),
        BymlValue::U64(n) => Value::from(*n),
        BymlValue::F32(f) => Value::from(*f as f64),
        BymlValue::F64(f) => Value::from(*f),
        BymlValue::String(s) => Value::String(s.clone()),
        BymlValue::Array(a) => Value::Array(a.iter().map(byml_to_json_value).collect()),
        BymlValue::Dict(d) => {
            let mut m = Map::new();
            for (k, val) in d {
                m.insert(k.clone(), byml_to_json_value(val));
            }
            Value::Object(m)
        }
        BymlValue::Binary(_) => Value::Null,
    }
}

fn collect_exp(
    h: u32,
    exp_def: &HashMap<u32, Vec<Vec<u32>>>,
    bool_def: &HashMap<u32, i64>,
    enum_def: &HashMap<u32, Value>,
    logic_exprs: &mut Map<String, Value>,
    logic_bools: &mut Map<String, Value>,
    logic_enums: &mut Map<String, Value>,
) {
    let key = h.to_string();
    if logic_exprs.contains_key(&key) {
        return;
    }
    let Some(prog) = exp_def.get(&h) else {
        return;
    };
    logic_exprs.insert(key, json!(prog));
    for ins in prog {
        let Some(&op) = ins.first() else { continue };
        let arg = ins.get(1).copied();
        match (op, arg) {
            (0, Some(a)) => {
                if let Some(&b) = bool_def.get(&a) {
                    logic_bools.insert(a.to_string(), Value::from(b));
                }
            }
            (1 | 12, Some(a)) => {
                if let Some(e) = enum_def.get(&a) {
                    logic_enums.insert(a.to_string(), e.clone());
                }
            }
            (10, Some(a)) => {
                collect_exp(
                    a,
                    exp_def,
                    bool_def,
                    enum_def,
                    logic_exprs,
                    logic_bools,
                    logic_enums,
                );
            }
            _ => {}
        }
    }
}

/// Build `cache/quests.json` from `RSDB/Challenge.Product.*` and `GameDataList`.
pub fn build_quests_data(
    romfs: &Romfs,
    mals: &HashMap<String, &[u8]>,
    gd: &HashMap<String, BymlValue>,
    paths: &CachePaths,
    reporter: &StatusReporter,
) -> Result<Value, AssetError> {
    reporter.update(|s| {
        s.step = "quests".into();
        s.progress = 0;
        s.total = 100;
        s.message = "Extracting adventure log and quests...".into();
    });

    let rows: Vec<BymlValue> =
        match pick_latest_product(romfs, "RSDB/Challenge.Product.", ".rstbl.byml.zs") {
            Some(p) => match parse_byml(&romfs.read(p)?)? {
                BymlValue::Array(arr) => arr,
                _ => Vec::new(),
            },
            None => Vec::new(),
        };

    let npc_names = read_msbt_from_mals(mals, "ActorMsg/Npc");
    let mut loc_names = read_msbt_from_mals(mals, "LocationMsg/Location");
    loc_names.extend(read_msbt_from_mals(mals, "LocationMsg/Dungeon"));

    let mut bool_def: HashMap<u32, i64> = HashMap::new();
    if let Some(arr) = gd.get("Bool").and_then(BymlValue::as_array) {
        for x in arr {
            if let Some(h) = x.get("Hash").and_then(BymlValue::as_u64) {
                let d = x
                    .get("DefaultValue")
                    .and_then(|v| v.as_bool().or_else(|| v.as_i64().map(|n| n != 0)))
                    .unwrap_or(false);
                bool_def.insert(h as u32, i64::from(d));
            }
        }
    }

    let mut enum_def: HashMap<u32, Value> = HashMap::new();
    if let Some(arr) = gd.get("Enum").and_then(BymlValue::as_array) {
        for x in arr {
            if let (Some(h), Some(vals)) = (
                x.get("Hash").and_then(BymlValue::as_u64),
                x.get("Values").and_then(BymlValue::as_array),
            ) {
                let order: Vec<Value> = vals.iter().map(byml_to_json_value).collect();
                let default_val = x
                    .get("DefaultValue")
                    .map_or(Value::Null, byml_to_json_value);
                enum_def.insert(h as u32, json!({"order": order, "default": default_val}));
            }
        }
    }

    let mut exp_def: HashMap<u32, Vec<Vec<u32>>> = HashMap::new();
    if let Some(arr) = gd.get("BoolExp").and_then(BymlValue::as_array) {
        for x in arr {
            if let (Some(h), Some(vals)) = (
                x.get("Hash").and_then(BymlValue::as_u64),
                x.get("Values").and_then(BymlValue::as_array),
            ) {
                let prog: Vec<Vec<u32>> = vals
                    .iter()
                    .filter_map(BymlValue::as_array)
                    .map(|ins| {
                        ins.iter()
                            .filter_map(|v| v.as_u64().map(|n| n as u32))
                            .collect()
                    })
                    .collect();
                exp_def.insert(h as u32, prog);
            }
        }
    }

    let mut step_enum_to_quest: HashMap<u32, String> = HashMap::new();
    for row in &rows {
        let qid = basename(row.get("__RowId").and_then(BymlValue::as_str));
        if !qid.is_empty() {
            step_enum_to_quest.insert(mmh3(&format!("Step_{qid}"), 0), qid.to_string());
        }
    }

    let mut logic_exprs = Map::new();
    let mut logic_bools = Map::new();
    let mut logic_enums = Map::new();

    let mut quests: Vec<Map<String, Value>> = Vec::new();
    for row in &rows {
        let qid = basename(row.get("__RowId").and_then(BymlValue::as_str)).to_string();
        if qid.is_empty() {
            continue;
        }
        let info = read_msbt_from_mals(mals, &format!("ChallengeMsg/Info_{qid}"));
        if row.get("IsListAdventureLog").and_then(BymlValue::as_bool) == Some(false) {
            continue;
        }
        let Some(qname) = info.get("Name") else {
            continue;
        };

        let giver_actor = basename(row.get("RequestActor").and_then(BymlValue::as_str)).to_string();
        let region_raw = basename(row.get("RequestLocation").and_then(BymlValue::as_str));
        let region = loc_names
            .get(region_raw)
            .cloned()
            .unwrap_or_else(|| region_raw.to_string());
        let giver = npc_names
            .get(&format!("{giver_actor}_Name"))
            .cloned()
            .unwrap_or_default();

        let mut steps: Vec<Value> = Vec::new();
        let mut has_complete = false;
        let mut giver_pts: Vec<[f64; 3]> = Vec::new();
        let req_actor_full = row.get("RequestActor").and_then(BymlValue::as_str);

        if let Some(raw_steps) = row.get("Steps").and_then(BymlValue::as_array) {
            for s in raw_steps {
                let Some(sname) = s.get("Name").and_then(BymlValue::as_str) else {
                    continue;
                };
                if sname == "Complete" {
                    has_complete = true;
                }
                let mut pts = Vec::new();
                if let Some(dp) = s.get("DestinationPoint") {
                    extract_points(dp, &mut pts);
                    if let Some(arr) = dp.as_array() {
                        for dpt in arr {
                            if dpt.get("Actor").and_then(BymlValue::as_str) == req_actor_full
                                && req_actor_full.is_some()
                            {
                                extract_points(dpt, &mut giver_pts);
                            }
                        }
                    }
                }
                steps.push(json!({
                    "name": sname,
                    "hash": mmh3(sname, 0),
                    "text": info.get(sname).map(String::as_str).unwrap_or(""),
                    "points": pts,
                }));
            }
        }
        if !has_complete && let Some(comp_text) = info.get("Complete") {
            steps.push(json!({
                "name": "Complete",
                "hash": mmh3("Complete", 0),
                "text": comp_text,
                "points": [],
            }));
        }

        let exact = !giver_pts.is_empty();
        if giver_pts.is_empty() {
            for s in &steps {
                if let Some(arr) = s.get("points").and_then(Value::as_array)
                    && !arr.is_empty()
                {
                    for p in arr.iter().take(4) {
                        if let Some(pa) = p.as_array()
                            && pa.len() == 3
                        {
                            giver_pts.push([
                                pa[0].as_f64().unwrap_or(0.0),
                                pa[1].as_f64().unwrap_or(0.0),
                                pa[2].as_f64().unwrap_or(0.0),
                            ]);
                        }
                    }
                    break;
                }
            }
        }
        giver_pts.truncate(4);

        let requires = match row.get("DependFlagName").and_then(BymlValue::as_str) {
            Some(dep) if !dep.is_empty() => {
                let h = mmh3(dep, 0);
                if exp_def.contains_key(&h) {
                    collect_exp(
                        h,
                        &exp_def,
                        &bool_def,
                        &enum_def,
                        &mut logic_exprs,
                        &mut logic_bools,
                        &mut logic_enums,
                    );
                    let mut needs: BTreeSet<String> = BTreeSet::new();
                    let mut stack = vec![h];
                    let mut seen: HashSet<u32> = HashSet::new();
                    while let Some(e) = stack.pop() {
                        if !seen.insert(e) {
                            continue;
                        }
                        if let Some(prog) = exp_def.get(&e) {
                            for ins in prog {
                                let Some(&op) = ins.first() else { continue };
                                let Some(&arg) = ins.get(1) else { continue };
                                if (op == 1 || op == 12)
                                    && let Some(qn) = step_enum_to_quest.get(&arg)
                                {
                                    needs.insert(qn.clone());
                                } else if op == 10 {
                                    stack.push(arg);
                                }
                            }
                        }
                    }
                    json!({
                        "kind": "exp",
                        "hash": h,
                        "name": dep,
                        "quests": needs.into_iter().collect::<Vec<_>>(),
                    })
                } else if let Some(&b) = bool_def.get(&h) {
                    logic_bools.insert(h.to_string(), Value::from(b));
                    json!({
                        "kind": "bool",
                        "hash": h,
                        "name": dep,
                        "quests": [],
                    })
                } else {
                    json!({
                        "kind": "unknown",
                        "hash": h,
                        "name": dep,
                        "quests": [],
                    })
                }
            }
            _ => Value::Null,
        };

        let mut q = Map::new();
        q.insert("id".into(), Value::String(qid.clone()));
        q.insert("name".into(), Value::String(qname.clone()));
        q.insert(
            "category".into(),
            Value::String(quest_category(row.get("Category").and_then(BymlValue::as_str)).into()),
        );
        q.insert(
            "sort".into(),
            Value::from(
                row.get("SortIndex")
                    .and_then(BymlValue::as_i64)
                    .unwrap_or(99_999),
            ),
        );
        q.insert("giver".into(), Value::String(giver));
        q.insert("region".into(), Value::String(region));
        q.insert("flag".into(), Value::from(mmh3(&format!("Step_{qid}"), 0)));
        q.insert("giver_actor".into(), Value::String(giver_actor));
        q.insert("start".into(), json!({"points": giver_pts, "exact": exact}));
        q.insert("requires".into(), requires);
        q.insert("steps".into(), Value::Array(steps));
        quests.push(q);
    }

    quests.sort_by(|a, b| {
        let ca = a["category"].as_str().unwrap_or("");
        let cb = b["category"].as_str().unwrap_or("");
        let sa = a["sort"].as_i64().unwrap_or(99_999);
        let sb = b["sort"].as_i64().unwrap_or(99_999);
        let na = a["name"].as_str().unwrap_or("");
        let nb = b["name"].as_str().unwrap_or("");
        (ca, sa, na).cmp(&(cb, sb, nb))
    });

    // Chain sequential side quests sharing the same NPC giver (sort diff == 1)
    let mut by_actor: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, q) in quests.iter().enumerate() {
        let actor = q["giver_actor"].as_str().unwrap_or("");
        let low = actor.to_ascii_lowercase();
        if low.starts_with("npc_") || low.starts_with("subchallnpc") {
            by_actor.entry(actor.to_string()).or_default().push(i);
        }
    }
    for mut idxs in by_actor.into_values() {
        idxs.sort_by_key(|&i| quests[i]["sort"].as_i64().unwrap_or(99_999));
        for pair in idxs.windows(2) {
            let (pi, ci) = (pair[0], pair[1]);
            let ps = quests[pi]["sort"].as_i64().unwrap_or(0);
            let cs = quests[ci]["sort"].as_i64().unwrap_or(0);
            if cs - ps == 1 {
                let prev_id = quests[pi]["id"].as_str().unwrap_or("").to_string();
                quests[ci].insert("after".into(), Value::String(prev_id));
            }
        }
    }

    let out = json!({
        "quests": Value::Array(quests.into_iter().map(Value::Object).collect()),
        "logic": {
            "exprs": Value::Object(logic_exprs),
            "bools": Value::Object(logic_bools),
            "enums": Value::Object(logic_enums),
        }
    });
    write_json_atomic(&paths.quests_path, &out)?;
    Ok(out)
}
