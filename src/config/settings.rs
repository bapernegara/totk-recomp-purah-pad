//! Persistent `data/settings.json` and `ui_prefs` sanitization matching `server.py`.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::Path;

const V2_SCHEMA_VERSION: i64 = 2;

/// Persistent application settings (`data/settings.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default)]
    pub game_dir: String,
    #[serde(default = "default_lang")]
    pub lang: String,
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default = "default_true")]
    pub spoiler_free: bool,
    #[serde(default = "default_map_mode")]
    pub map_mode: String,
    #[serde(default = "default_assist_radius")]
    pub assist_radius: i64,
    #[serde(default = "default_true")]
    pub fog_of_war: bool,
    #[serde(default = "default_true")]
    pub auto_layer: bool,
    #[serde(default = "default_true")]
    pub follow_link: bool,
    #[serde(default = "default_true")]
    pub show_heros_path: bool,
    #[serde(default)]
    pub ui_prefs: Map<String, Value>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

fn default_lang() -> String {
    "auto".to_string()
}
fn default_port() -> u16 {
    crate::DEFAULT_PORT
}
fn default_true() -> bool {
    true
}
fn default_map_mode() -> String {
    "spoiler_free".to_string()
}
fn default_assist_radius() -> i64 {
    200
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            game_dir: String::new(),
            lang: default_lang(),
            port: default_port(),
            spoiler_free: true,
            map_mode: default_map_mode(),
            assist_radius: default_assist_radius(),
            fog_of_war: true,
            auto_layer: true,
            follow_link: true,
            show_heros_path: true,
            ui_prefs: Map::new(),
            extra: Map::new(),
        }
    }
}

/// Load `settings.json`, falling back to defaults if absent or malformed.
pub fn load_settings(path: &Path) -> Settings {
    fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

/// Persist `settings.json` atomically via a sibling temp file and rename.
pub fn save_settings_atomic(path: &Path, settings: &Settings) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    let json = serde_json::to_string_pretty(settings)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    fs::write(&tmp, json)?;
    fs::rename(&tmp, path)
}

const ENUM_PREFS: &[(&str, &[&str])] = &[
    ("mapMode", &["spoiler_free", "assist", "full"]),
    ("layer", &["sky", "surface", "depths"]),
    (
        "activeTab",
        &["map", "inventory", "quests", "archives", "wiki"],
    ),
    ("uiScale", &["auto", "80", "90", "100", "115", "125"]),
    ("displayMode", &["auto", "window", "overlay"]),
    (
        "overlayLayout",
        &[
            "fullscreen",
            "side_right",
            "side_left",
            "custom",
            "hud_corner",
        ],
    ),
    (
        "overlayCorner",
        &["top-right", "top-left", "bottom-right", "bottom-left"],
    ),
    ("overlaySize", &["small", "medium", "large"]),
];

const BOOL_PREFS: &[&str] = &[
    "fogOfWar",
    "hideCompleted",
    "autoLayer",
    "followLink",
    "showHeroPath",
    "showPins",
    "showQuests",
    "showCustom",
    "sidebarCollapsed",
    "nearbyOpen",
    "nearbyManuallyClosed",
    "archiveSpoiler",
    "wikiShopsOnly",
    "wikiAllRanks",
    "overlayPassiveHud",
    "gamepadPrompts",
];

const FLOAT_PREFS: &[(&str, f64, f64)] = &[
    ("zoom", 0.06, 2.6),
    ("camX", -6500.0, 6500.0),
    ("camZ", -5500.0, 5500.0),
];

const STR_PREFS: &[&str] = &[
    "nearbyFilter",
    "invCat",
    "questCat",
    "questStatus",
    "archiveSub",
    "archiveCat",
    "wikiCat",
];

const ALLOWED_ENTITY_KEYS: &[&str] = &["npcs", "animals", "plants", "monsters"];
const HOTKEY_KEYS: &[&str] = &[
    "overlayHotkey",
    "minimapHotkey",
    "statusHotkey",
    "sidePanelHotkey",
];
const GP_COMBO_KEYS: &[&str] = &[
    "overlayGamepadCombo",
    "minimapGamepadCombo",
    "statusGamepadCombo",
    "sidePanelGamepadCombo",
];

fn canonical_gp_btn(token: &str) -> Option<&'static str> {
    match token {
        "a" => Some("A"),
        "b" => Some("B"),
        "x" => Some("X"),
        "y" => Some("Y"),
        "lb" => Some("LB"),
        "rb" => Some("RB"),
        "lt" => Some("LT"),
        "rt" => Some("RT"),
        "back" | "view" | "select" | "minus" => Some("Back"),
        "start" | "menu" | "plus" => Some("Start"),
        "l3" | "ls" => Some("L3"),
        "r3" | "rs" => Some("R3"),
        "dpadup" | "up" => Some("DPadUp"),
        "dpaddown" | "down" => Some("DPadDown"),
        "dpadleft" | "left" => Some("DPadLeft"),
        "dpadright" | "right" => Some("DPadRight"),
        _ => None,
    }
}

fn sanitize_gp_combo(val: &str) -> Option<String> {
    let s = val.trim();
    if s.is_empty() {
        return None;
    }
    match s.to_ascii_lowercase().as_str() {
        "lb_back" => return Some("LB+Back".to_string()),
        "l3_r3" => return Some("L3+R3".to_string()),
        "lb_rb_back" => return Some("LB+RB+Back".to_string()),
        "back_start" => return Some("Back+Start".to_string()),
        "none" => return Some("none".to_string()),
        _ => {}
    }
    let parts: Vec<String> = s
        .split('+')
        .map(|p| p.trim().to_ascii_lowercase())
        .filter(|p| !p.is_empty())
        .collect();
    if parts.is_empty() || parts.len() > 4 {
        return None;
    }
    let mut canon = Vec::new();
    for p in parts {
        let btn = canonical_gp_btn(&p)?;
        if !canon.contains(&btn) {
            canon.push(btn);
        }
    }
    Some(if canon.is_empty() {
        "none".to_string()
    } else {
        canon.join("+")
    })
}

fn is_valid_hotkey(s: &str) -> bool {
    let len = s.chars().count();
    (1..=32).contains(&len)
        && s.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(
                    b,
                    b'+' | b'~'
                        | b'`'
                        | b'-'
                        | b'='
                        | b'['
                        | b']'
                        | b';'
                        | b','
                        | b'.'
                        | b'/'
                        | b' '
                )
        })
}

fn round_places(val: f64, places: u32) -> f64 {
    let factor = 10_f64.powi(places as i32);
    (val * factor).round_ties_even() / factor
}

fn clamp_f(val: Option<&Value>, lo: f64, hi: f64, fallback: f64) -> f64 {
    match val.and_then(Value::as_f64) {
        Some(v) if v.is_finite() => round_places(v.clamp(lo, hi), 2),
        _ => fallback,
    }
}

fn sanitize_overlay_widgets(raw: &Map<String, Value>) -> Value {
    let mut out = Map::new();

    let mut panel = Map::new();
    let pr = raw
        .get("panel")
        .and_then(Value::as_object)
        .and_then(|o| o.get("preset"))
        .and_then(Value::as_str)
        .filter(|s| matches!(*s, "fullscreen" | "side_right" | "side_left" | "custom"))
        .unwrap_or("fullscreen");
    let po = raw.get("panel").and_then(Value::as_object);
    panel.insert("preset".into(), Value::String(pr.into()));
    panel.insert(
        "x".into(),
        Value::from(clamp_f(po.and_then(|o| o.get("x")), 0.0, 90.0, 3.0)),
    );
    panel.insert(
        "y".into(),
        Value::from(clamp_f(po.and_then(|o| o.get("y")), 0.0, 90.0, 3.0)),
    );
    panel.insert(
        "w".into(),
        Value::from(clamp_f(po.and_then(|o| o.get("w")), 22.0, 100.0, 94.0)),
    );
    panel.insert(
        "h".into(),
        Value::from(clamp_f(po.and_then(|o| o.get("h")), 25.0, 100.0, 92.0)),
    );
    out.insert("panel".into(), Value::Object(panel));

    let mo = raw.get("minimap").and_then(Value::as_object);
    let mut minimap = Map::new();
    minimap.insert(
        "enabled".into(),
        Value::Bool(
            mo.and_then(|o| o.get("enabled"))
                .and_then(Value::as_bool)
                .unwrap_or(true),
        ),
    );
    minimap.insert(
        "x".into(),
        Value::from(clamp_f(mo.and_then(|o| o.get("x")), 0.0, 95.0, 80.5)),
    );
    minimap.insert(
        "y".into(),
        Value::from(clamp_f(mo.and_then(|o| o.get("y")), 0.0, 95.0, 3.0)),
    );
    minimap.insert(
        "w".into(),
        Value::from(clamp_f(mo.and_then(|o| o.get("w")), 10.0, 55.0, 18.0)),
    );
    minimap.insert(
        "h".into(),
        Value::from(clamp_f(mo.and_then(|o| o.get("h")), 14.0, 65.0, 30.0)),
    );
    minimap.insert(
        "zoom".into(),
        Value::from(clamp_f(mo.and_then(|o| o.get("zoom")), 0.10, 1.40, 0.34)),
    );
    minimap.insert(
        "rotate".into(),
        Value::Bool(
            mo.and_then(|o| o.get("rotate"))
                .and_then(Value::as_bool)
                .unwrap_or(false),
        ),
    );
    out.insert("minimap".into(), Value::Object(minimap));

    let so = raw.get("status").and_then(Value::as_object);
    let mut status = Map::new();
    status.insert(
        "enabled".into(),
        Value::Bool(
            so.and_then(|o| o.get("enabled"))
                .and_then(Value::as_bool)
                .unwrap_or(true),
        ),
    );
    status.insert(
        "x".into(),
        Value::from(clamp_f(so.and_then(|o| o.get("x")), 0.0, 95.0, 80.5)),
    );
    status.insert(
        "y".into(),
        Value::from(clamp_f(so.and_then(|o| o.get("y")), 0.0, 95.0, 34.0)),
    );
    status.insert(
        "w".into(),
        Value::from(clamp_f(so.and_then(|o| o.get("w")), 10.0, 60.0, 18.0)),
    );
    status.insert(
        "h".into(),
        Value::from(clamp_f(so.and_then(|o| o.get("h")), 8.0, 60.0, 18.0)),
    );
    out.insert("status".into(), Value::Object(status));

    let to = raw.get("toast").and_then(Value::as_object);
    let mut toast = Map::new();
    toast.insert(
        "enabled".into(),
        Value::Bool(
            to.and_then(|o| o.get("enabled"))
                .and_then(Value::as_bool)
                .unwrap_or(true),
        ),
    );
    let toast_x = match to {
        Some(o) if !o.contains_key("w") && o.get("x").and_then(Value::as_f64) == Some(50.0) => 34.0,
        _ => clamp_f(to.and_then(|o| o.get("x")), 0.0, 92.0, 34.0),
    };
    toast.insert("x".into(), Value::from(toast_x));
    toast.insert(
        "y".into(),
        Value::from(clamp_f(to.and_then(|o| o.get("y")), 0.0, 92.0, 4.0)),
    );
    toast.insert(
        "w".into(),
        Value::from(clamp_f(to.and_then(|o| o.get("w")), 16.0, 80.0, 32.0)),
    );
    toast.insert(
        "h".into(),
        Value::from(clamp_f(to.and_then(|o| o.get("h")), 5.0, 30.0, 7.5)),
    );
    out.insert("toast".into(), Value::Object(toast));

    Value::Object(out)
}

/// Validate and clamp UI preferences before storing or serving them.
/// Note: backslashes in hotkeys are rejected to prevent JS string-escape bugs in native hosts.
pub fn sanitize_ui_prefs(raw: &Value, migrate: bool) -> Map<String, Value> {
    let Some(obj) = raw.as_object() else {
        return Map::new();
    };
    let mut out = Map::new();

    if obj.get("overlayLayout").and_then(Value::as_str) == Some("side_panel") {
        out.insert("overlayLayout".into(), Value::String("side_right".into()));
    }
    for &(k, allowed) in ENUM_PREFS {
        if let Some(s) = obj.get(k).and_then(Value::as_str)
            && allowed.contains(&s)
        {
            out.insert(k.into(), Value::String(s.into()));
        }
    }
    for &k in BOOL_PREFS {
        if let Some(b) = obj.get(k).and_then(Value::as_bool) {
            out.insert(k.into(), Value::Bool(b));
        }
    }
    if let Some(ar) = obj.get("assistRadius").and_then(Value::as_f64)
        && ar.is_finite()
    {
        let v = (ar.round_ties_even() as i64).clamp(50, 1000);
        out.insert("assistRadius".into(), Value::from(v));
    }
    if let Some(fps) = obj.get("liveFps").and_then(Value::as_f64)
        && fps.is_finite()
    {
        let iv = fps.round_ties_even() as i64;
        if matches!(iv, 0 | 30 | 60) {
            out.insert("liveFps".into(), Value::from(iv));
        }
    }
    if let Some(op) = obj.get("overlayOpacity").and_then(Value::as_f64)
        && op.is_finite()
    {
        let v = (op.round_ties_even() as i64).clamp(30, 100);
        out.insert("overlayOpacity".into(), Value::from(v));
    }
    for &hk in HOTKEY_KEYS {
        if let Some(s) = obj.get(hk).and_then(Value::as_str) {
            let trimmed = s.trim();
            if trimmed.eq_ignore_ascii_case("none") {
                out.insert(hk.into(), Value::String("none".into()));
            } else if is_valid_hotkey(trimmed) {
                out.insert(hk.into(), Value::String(trimmed.into()));
            }
        }
    }
    for &gp in GP_COMBO_KEYS {
        if let Some(s) = obj.get(gp).and_then(Value::as_str)
            && let Some(norm) = sanitize_gp_combo(s)
        {
            out.insert(gp.into(), Value::String(norm));
        }
    }
    if let Some(widgets) = obj.get("overlayWidgets").and_then(Value::as_object) {
        out.insert("overlayWidgets".into(), sanitize_overlay_widgets(widgets));
    }
    if let Some(v2) = obj.get("v2Schema").and_then(Value::as_i64) {
        out.insert("v2Schema".into(), Value::from(v2));
    }
    if migrate && out.get("v2Schema").and_then(Value::as_i64) != Some(V2_SCHEMA_VERSION) {
        out.insert("displayMode".into(), Value::String("auto".into()));
        out.insert("overlayPassiveHud".into(), Value::Bool(false));
        if out.get("overlayLayout").and_then(Value::as_str) == Some("hud_corner") {
            out.insert("overlayLayout".into(), Value::String("fullscreen".into()));
        }
        out.insert("v2Schema".into(), Value::from(V2_SCHEMA_VERSION));
    }
    for &(k, lo, hi) in FLOAT_PREFS {
        if let Some(v) = obj.get(k).and_then(Value::as_f64)
            && v.is_finite()
        {
            out.insert(k.into(), Value::from(round_places(v.clamp(lo, hi), 4)));
        }
    }
    for &k in STR_PREFS {
        if let Some(s) = obj.get(k).and_then(Value::as_str) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                let capped: String = trimmed.chars().take(32).collect();
                out.insert(k.into(), Value::String(capped));
            }
        }
    }
    if let Some(cats) = obj.get("enabledCats").and_then(Value::as_array) {
        let mut clean = Vec::new();
        let mut seen = HashSet::new();
        for item in cats {
            if let Some(s) = item.as_str() {
                let capped: String = s.trim().chars().take(48).collect();
                if !capped.is_empty() && seen.insert(capped.clone()) {
                    clean.push(Value::String(capped));
                    if clean.len() >= 64 {
                        break;
                    }
                }
            }
        }
        out.insert("enabledCats".into(), Value::Array(clean));
    }
    if let Some(ents) = obj.get("enabledEntities").and_then(Value::as_array) {
        let mut clean = Vec::new();
        let mut seen = HashSet::new();
        for item in ents {
            if let Some(s) = item.as_str()
                && ALLOWED_ENTITY_KEYS.contains(&s)
                && seen.insert(s)
            {
                clean.push(Value::String(s.into()));
            }
        }
        out.insert("enabledEntities".into(), Value::Array(clean));
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn sanitize_ui_prefs_validates_and_migrates() {
        let raw = json!({
            "mapMode": "assist",
            "assistRadius": 1500,
            "liveFps": 60,
            "overlayHotkey": "F9\\",
            "minimapHotkey": "F10",
            "overlayGamepadCombo": "lb_back",
            "minimapGamepadCombo": "view + up + left",
            "overlayLayout": "hud_corner",
            "zoom": 99.0,
            "enabledEntities": ["npcs", "bad", "npcs", "monsters"],
        });
        let out = sanitize_ui_prefs(&raw, true);
        assert_eq!(out.get("mapMode").and_then(Value::as_str), Some("assist"));
        assert_eq!(out.get("assistRadius").and_then(Value::as_i64), Some(1000));
        assert_eq!(out.get("liveFps").and_then(Value::as_i64), Some(60));
        assert!(
            !out.contains_key("overlayHotkey"),
            "backslash must be rejected"
        );
        assert_eq!(
            out.get("minimapHotkey").and_then(Value::as_str),
            Some("F10")
        );
        assert_eq!(
            out.get("overlayGamepadCombo").and_then(Value::as_str),
            Some("LB+Back")
        );
        assert_eq!(
            out.get("minimapGamepadCombo").and_then(Value::as_str),
            Some("Back+DPadUp+DPadLeft")
        );
        assert_eq!(
            out.get("overlayLayout").and_then(Value::as_str),
            Some("fullscreen")
        );
        assert_eq!(out.get("v2Schema").and_then(Value::as_i64), Some(2));
        assert_eq!(out.get("zoom").and_then(Value::as_f64), Some(2.6));
        assert_eq!(
            out.get("enabledEntities"),
            Some(&json!(["npcs", "monsters"]))
        );
    }
}
