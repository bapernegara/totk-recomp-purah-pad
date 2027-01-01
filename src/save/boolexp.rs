//! Shared Kleene 3-valued `BoolExp` VM and world/quest/archive progress evaluators.

use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value, json};

use super::{STATUS_CLEAR, STATUS_ENTER, STATUS_OPEN};
use crate::formats::mmh3::mmh3;

pub const MAP_CATEGORY_RULES: &[(&str, &str)] = &[
    ("shrines", "clear"),
    ("lightroots", "open"),
    ("shops", "nonzero"),
    ("stables", "nonzero"),
    ("hidden_koroks", "nonzero"),
    ("carry_koroks", "clear"),
    ("bubbuls", "nonzero"),
    ("locations", "nonzero"),
    ("caves", "nonzero"),
    ("wells", "nonzero"),
    ("chasms", "nonzero"),
    ("skyview_towers", "nonzero"),
    ("great_fairies", "nonzero"),
    ("hinoxes", "nonzero"),
    ("taluses", "nonzero"),
    ("moldugas", "nonzero"),
    ("flux_constructs", "nonzero"),
    ("froxes", "nonzero"),
    ("gleeoks", "nonzero"),
    ("lynels", "none"),
    ("sages_wills", "guid"),
    ("old_maps", "nonzero"),
    ("addison_signposts", "guid"),
    ("schema_stones", "nonzero"),
    ("yiga_schematics", "nonzero"),
    ("dragon_tears", "nonzero"),
    ("armor_chests", "guid"),
    ("treasure_chests", "guid"),
    ("dispensers", "nonzero"),
];

fn k_and(a: Option<bool>, b: Option<bool>) -> Option<bool> {
    if a == Some(false) || b == Some(false) {
        return Some(false);
    }
    if a.is_none() || b.is_none() {
        return None;
    }
    Some(true)
}

fn k_or(a: Option<bool>, b: Option<bool>) -> Option<bool> {
    if a == Some(true) || b == Some(true) {
        return Some(true);
    }
    if a.is_none() || b.is_none() {
        return None;
    }
    Some(false)
}

fn hash_or_value(v: &Value) -> Option<u32> {
    if let Some(s) = v.as_str() {
        Some(mmh3(s, 0))
    } else {
        v.as_u64().map(|n| n as u32)
    }
}

/// Evaluate a postfix `BoolExp` program with memoization and cycle breaking.
pub fn evaluate_boolexp(
    h: u32,
    bool_table: &HashMap<u32, u32>,
    enum_table: &HashMap<u32, u32>,
    logic: &Value,
    cache: &mut HashMap<String, Option<bool>>,
) -> Option<bool> {
    let key = h.to_string();
    if let Some(&cached) = cache.get(&key) {
        return cached;
    }
    let prog = logic.get("exprs")?.get(&key)?.as_array()?;
    cache.insert(key.clone(), None);

    let mut stack: Vec<Option<bool>> = Vec::new();
    let mut pending: Option<(u32, u32)> = None;

    for ins in prog {
        let Some(arr) = ins.as_array() else {
            stack.push(None);
            continue;
        };
        let Some(op) = arr.first().and_then(Value::as_u64).map(|n| n as u32) else {
            stack.push(None);
            continue;
        };
        let arg = arr.get(1).and_then(Value::as_u64).map(|n| n as u32);

        match (op, arg) {
            (0, Some(a)) => {
                if let Some(&v) = bool_table.get(&a) {
                    stack.push(Some(v != 0));
                } else {
                    let d = logic
                        .get("bools")
                        .and_then(|b| b.get(a.to_string()))
                        .and_then(Value::as_u64)
                        .map(|v| v != 0);
                    stack.push(d);
                }
            }
            (10, Some(a)) => {
                stack.push(evaluate_boolexp(a, bool_table, enum_table, logic, cache));
            }
            (1 | 12, Some(a)) => {
                pending = Some((op, a));
            }
            (2, Some(a)) if pending.is_some() => {
                let (kind, enum_hash) = pending.take().unwrap();
                let info = logic
                    .get("enums")
                    .and_then(|e| e.get(enum_hash.to_string()));
                let cur = enum_table
                    .get(&enum_hash)
                    .copied()
                    .or_else(|| info.and_then(|i| i.get("default")).and_then(hash_or_value));
                match (cur, kind) {
                    (None, _) => stack.push(None),
                    (Some(c), 1) => stack.push(Some(c == a)),
                    (Some(c), _) => {
                        if let Some(order) =
                            info.and_then(|i| i.get("order")).and_then(Value::as_array)
                        {
                            let order_hashes: Vec<Option<u32>> =
                                order.iter().map(hash_or_value).collect();
                            let ci = order_hashes.iter().position(|&x| x == Some(c));
                            let ai = order_hashes.iter().position(|&x| x == Some(a));
                            match (ci, ai) {
                                (Some(ci), Some(ai)) => stack.push(Some(ci > ai)),
                                _ => stack.push(None),
                            }
                        } else {
                            stack.push(None);
                        }
                    }
                }
            }
            (3, _) if stack.len() >= 2 => {
                let b = stack.pop().unwrap();
                let a = stack.pop().unwrap();
                stack.push(k_and(a, b));
            }
            (4, _) if stack.len() >= 2 => {
                let b = stack.pop().unwrap();
                let a = stack.pop().unwrap();
                stack.push(k_or(a, b));
            }
            (5, _) if !stack.is_empty() => {
                let a = stack.pop().unwrap();
                stack.push(a.map(|v| !v));
            }
            _ => stack.push(None),
        }
    }

    let res = stack.last().copied().flatten();
    cache.insert(key, res);
    res
}

/// Evaluate `done` and `found` completion flags for every category in `map_data`.
pub fn evaluate_world_progress(
    map_data: &Value,
    all_flags: &HashMap<u32, u32>,
    guids: &HashSet<String>,
) -> (Map<String, Value>, Map<String, Value>) {
    let mut done = Map::new();
    for &(cat, rule) in MAP_CATEGORY_RULES {
        let items = map_data
            .get(cat)
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let flags: Vec<Value> = items
            .iter()
            .map(|o| {
                let val = match rule {
                    "none" => false,
                    "guid" => o
                        .get("guid")
                        .and_then(Value::as_str)
                        .is_some_and(|g| guids.contains(g)),
                    "clear" => {
                        let h = o
                            .get("completion_hash")
                            .and_then(Value::as_u64)
                            .unwrap_or(0) as u32;
                        all_flags.get(&h).copied() == Some(STATUS_CLEAR)
                    }
                    "open" => {
                        let h = o
                            .get("completion_hash")
                            .and_then(Value::as_u64)
                            .unwrap_or(0) as u32;
                        all_flags.get(&h).copied() == Some(STATUS_OPEN)
                    }
                    _ => {
                        let h = o
                            .get("completion_hash")
                            .and_then(Value::as_u64)
                            .unwrap_or(0) as u32;
                        all_flags.get(&h).copied().unwrap_or(0) != 0
                    }
                };
                Value::Bool(val)
            })
            .collect();
        done.insert(cat.to_string(), Value::Array(flags));
    }

    let shrines_found: Vec<Value> = map_data
        .get("shrines")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
        .iter()
        .map(|o| {
            let h = o
                .get("completion_hash")
                .and_then(Value::as_u64)
                .unwrap_or(0) as u32;
            let v = all_flags.get(&h).copied();
            Value::Bool(v == Some(STATUS_OPEN) || v == Some(STATUS_ENTER))
        })
        .collect();
    let mut found = Map::new();
    found.insert("shrines".into(), Value::Array(shrines_found));
    (done, found)
}

/// Evaluate quest statuses, active step names/texts, and map waypoints.
pub fn evaluate_quests_progress(
    quests_data: &Value,
    bool_table: &HashMap<u32, u32>,
    enum_table: &HashMap<u32, u32>,
) -> Map<String, Value> {
    let step_not_ready = mmh3("NotReady", 0);
    let step_ready = mmh3("Ready", 0);
    let step_complete = mmh3("Complete", 0);

    let quests = quests_data
        .get("quests")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let logic = quests_data.get("logic").unwrap_or(&Value::Null);

    let mut raw_steps: HashMap<&str, u32> = HashMap::with_capacity(quests.len());
    let mut done_ids: HashSet<&str> = HashSet::new();
    for q in quests {
        let Some(qid) = q.get("id").and_then(Value::as_str) else {
            continue;
        };
        let flag = q.get("flag").and_then(Value::as_u64).unwrap_or(0) as u32;
        let step_val = enum_table.get(&flag).copied().unwrap_or(step_not_ready);
        raw_steps.insert(qid, step_val);
        if step_val == step_complete {
            done_ids.insert(qid);
        }
    }

    let mut cache: HashMap<String, Option<bool>> = HashMap::new();
    let mut out = Map::new();

    for q in quests {
        let Some(qid) = q.get("id").and_then(Value::as_str) else {
            continue;
        };
        let step_val = raw_steps.get(qid).copied().unwrap_or(step_not_ready);
        let steps = q
            .get("steps")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);

        let mut step_idx: i64 = -1;
        let mut step_name = String::new();
        let mut step_text = String::new();
        let mut points: Vec<Value> = Vec::new();

        for (idx, s) in steps.iter().enumerate() {
            if s.get("hash").and_then(Value::as_u64).map(|n| n as u32) == Some(step_val) {
                step_idx = idx as i64;
                step_name = s
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                step_text = s
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                points = s
                    .get("points")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                break;
            }
        }

        let status = if step_val == step_complete {
            "complete"
        } else if step_val != step_not_ready && step_val != step_ready {
            "active"
        } else {
            let mut unlocked = true;
            if let Some(req) = q.get("requires").filter(|v| !v.is_null()) {
                let kind = req.get("kind").and_then(Value::as_str).unwrap_or("");
                let hash = req.get("hash").and_then(Value::as_u64).unwrap_or(0) as u32;
                if kind == "bool" {
                    let fallback = logic
                        .get("bools")
                        .and_then(|b| b.get(hash.to_string()))
                        .and_then(Value::as_u64)
                        .unwrap_or(0) as u32;
                    unlocked = bool_table.get(&hash).copied().unwrap_or(fallback) != 0;
                } else if kind == "exp" {
                    let res = evaluate_boolexp(hash, bool_table, enum_table, logic, &mut cache);
                    if res == Some(false) {
                        unlocked = false;
                    }
                }
            }
            let after = q.get("after").and_then(Value::as_str);
            if points.is_empty() {
                points = q
                    .get("start")
                    .and_then(|s| s.get("points"))
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
            }
            if unlocked && after.is_some_and(|a| !done_ids.contains(a)) {
                "queued"
            } else if unlocked {
                "available"
            } else {
                "locked"
            }
        };

        out.insert(
            qid.to_string(),
            json!({
                "status": status,
                "stepName": step_name,
                "stepIndex": step_idx,
                "stepText": step_text,
                "points": points,
            }),
        );
    }
    out
}

/// Evaluate Compendium, Character Profiles, Recipes, and Memories progress.
pub fn evaluate_archives_progress(
    catalog: &Value,
    bool_table: &HashMap<u32, u32>,
    enum_table: &HashMap<u32, u32>,
) -> Value {
    let pb_unopened = mmh3("Unopened", 0);
    let pb_photo = mmh3("TakePhoto", 0);
    let pb_buy = mmh3("Buy", 0);

    let mut compendium = Map::new();
    for entry in catalog
        .get("compendium")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
    {
        let Some(id) = entry.get("id").and_then(Value::as_str) else {
            continue;
        };
        let h = entry.get("state_hash").and_then(Value::as_u64).unwrap_or(0) as u32;
        let v = enum_table.get(&h).copied().unwrap_or(pb_unopened);
        let state = if v == pb_photo {
            "photo"
        } else if v == pb_buy {
            "buy"
        } else {
            "unopened"
        };
        compendium.insert(id.to_string(), Value::String(state.into()));
    }

    let mut profiles = Map::new();
    for entry in catalog
        .get("profiles")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
    {
        let Some(id) = entry.get("id").and_then(Value::as_str) else {
            continue;
        };
        let tips_h = entry.get("tips_hash").and_then(Value::as_u64).unwrap_or(0) as u32;
        let use_h = entry.get("use_hash").and_then(Value::as_u64).unwrap_or(0) as u32;
        let talk_h = entry
            .get("have_talked_hash")
            .and_then(Value::as_u64)
            .unwrap_or(0) as u32;
        let ok = bool_table.get(&tips_h).copied().unwrap_or(0) != 0
            || (use_h != 0 && bool_table.get(&use_h).copied().unwrap_or(0) != 0)
            || bool_table.get(&talk_h).copied().unwrap_or(0) != 0;
        profiles.insert(id.to_string(), Value::Bool(ok));
    }

    let mut recipes = Map::new();
    for entry in catalog
        .get("recipes")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
    {
        let Some(id) = entry.get("id").and_then(Value::as_str) else {
            continue;
        };
        let h = entry.get("flag_hash").and_then(Value::as_u64).unwrap_or(0) as u32;
        recipes.insert(
            id.to_string(),
            Value::Bool(bool_table.get(&h).copied().unwrap_or(0) != 0),
        );
    }

    let mut memories = Map::new();
    for entry in catalog
        .get("memories")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
    {
        let Some(id) = entry.get("id").and_then(Value::as_str) else {
            continue;
        };
        let fh = entry.get("flag_hash").and_then(Value::as_u64).unwrap_or(0) as u32;
        let ch = entry.get("cond_hash").and_then(Value::as_u64).unwrap_or(0) as u32;
        let ok = bool_table.get(&fh).copied().unwrap_or(0) != 0
            || (ch != 0 && bool_table.get(&ch).copied().unwrap_or(0) != 0);
        memories.insert(id.to_string(), Value::Bool(ok));
    }

    json!({
        "compendium": Value::Object(compendium),
        "profiles": Value::Object(profiles),
        "recipes": Value::Object(recipes),
        "memories": Value::Object(memories),
    })
}
