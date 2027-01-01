//! Path resolution, `totk.ini` parsing, language detection, save discovery, and mod overlays.

pub mod settings;

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub use settings::{Settings, load_settings, sanitize_ui_prefs, save_settings_atomic};

/// Official TotK RomFS language codes supported by Purah Pad.
pub const SUPPORTED_LANGUAGES: &[(&str, &str)] = &[
    ("USen", "English (US)"),
    ("EUen", "English (EU)"),
    ("USpt", "Português (Brasil)"),
    ("USes", "Español (Latinoamérica)"),
    ("EUes", "Español (España)"),
    ("USfr", "Français (Canada)"),
    ("EUfr", "Français (France)"),
    ("EUde", "Deutsch"),
    ("EUit", "Italiano"),
    ("EUnl", "Nederlands"),
    ("EUru", "Русский"),
    ("JPja", "日本語"),
    ("KRko", "한국어"),
    ("CNzh", "简体中文"),
    ("TWzh", "繁體中文"),
];

const DEFAULT_CONTROL_PORT: u16 = 7777;
const TOTK_TITLE_ID: &str = "0100F2C0115B6000";

/// Parsed subset of `totk.ini` relevant to Purah Pad and `totk-pc-recomp` mod layering.
#[derive(Debug, Clone, Default)]
pub struct TotkIni {
    pub lang: Option<String>,
    pub locale: Option<String>,
    pub control_port: Option<u16>,
    pub quicksave: bool,
    pub mods_dir: Option<PathBuf>,
    pub mods_order: Vec<String>,
    pub mods_disabled: HashSet<String>,
    pub romfs_mods: Option<PathBuf>,
    pub prompts: Option<String>,
}

impl TotkIni {
    /// Parse `totk.ini` contents. Comments start with `#` or `;`.
    pub fn parse(text: &str) -> Self {
        let mut ini = Self::default();
        let mut section = String::new();
        for raw_line in text.lines() {
            let line = raw_line.split(['#', ';']).next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            if let Some(inner) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                section = inner.trim().to_ascii_lowercase();
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim();
            if val.is_empty() {
                continue;
            }
            match (section.as_str(), key.as_str()) {
                ("" | "language", "lang") => {
                    if let Some(norm) = normalize_locale_to_romfs(val) {
                        ini.lang = Some(norm);
                    }
                }
                ("" | "language", "locale") => {
                    if let Some(norm) = normalize_locale_to_romfs(val) {
                        ini.locale = Some(norm);
                    }
                }
                (_, "control") => {
                    if let Ok(port) = val.parse::<u16>() {
                        ini.control_port = Some(port);
                    }
                }
                ("input", "quicksave") => {
                    ini.quicksave = matches!(
                        val.to_ascii_lowercase().as_str(),
                        "1" | "true" | "yes" | "on"
                    );
                }
                ("input", "prompts") => {
                    ini.prompts = Some(val.to_ascii_lowercase());
                }
                ("mods", "mods_dir") => ini.mods_dir = Some(PathBuf::from(val)),
                ("mods", "mods_order") => {
                    ini.mods_order = split_pipe_list(val);
                }
                ("mods", "mods_disabled") => {
                    ini.mods_disabled = split_pipe_list(val).into_iter().collect();
                }
                ("files", "romfs_mods") => ini.romfs_mods = Some(PathBuf::from(val)),
                _ => {}
            }
        }
        ini
    }

    /// Load `<game_dir>/totk.ini` if present, otherwise return defaults.
    pub fn load_from_game_dir(game_dir: &Path) -> Self {
        fs::read_to_string(game_dir.join("totk.ini"))
            .map(|t| Self::parse(&t))
            .unwrap_or_default()
    }

    /// Resolve effective control socket port (`TOTK_CONTROL` env -> `totk.ini` -> `7777`).
    /// Returns `0` when explicitly disabled.
    pub fn effective_control_port(&self) -> u16 {
        if let Ok(raw) = std::env::var("TOTK_CONTROL")
            && let Ok(port) = raw.trim().parse::<u16>()
        {
            return port;
        }
        self.control_port.unwrap_or(DEFAULT_CONTROL_PORT)
    }
}

fn split_pipe_list(raw: &str) -> Vec<String> {
    raw.split('|')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

/// Convert a Switch/BCP-47/POSIX/RomFS language tag to an official TotK `Mals` code.
pub fn normalize_locale_to_romfs(raw: &str) -> Option<String> {
    let clean = raw
        .trim()
        .trim_matches(|c| c == '"' || c == '\'')
        .split(['.', '@'])
        .next()?
        .trim();
    if clean.is_empty() || clean.eq_ignore_ascii_case("auto") {
        return None;
    }
    let low = clean.to_ascii_lowercase();
    for &(code, _) in SUPPORTED_LANGUAGES {
        if code.eq_ignore_ascii_case(&low) {
            return Some(code.to_string());
        }
    }

    let normalized = low.replace('_', "-");
    let parts: Vec<&str> = normalized.split('-').filter(|s| !s.is_empty()).collect();
    let primary = *parts.first()?;
    let sub = &parts[1..];

    let mapped = match primary {
        "pt" => "USpt",
        "en" => {
            if sub
                .iter()
                .any(|r| matches!(*r, "gb" | "uk" | "au" | "nz" | "ie" | "eu" | "za"))
            {
                "EUen"
            } else {
                "USen"
            }
        }
        "es" => {
            if sub.contains(&"es") {
                "EUes"
            } else {
                "USes"
            }
        }
        "fr" => {
            if sub
                .iter()
                .any(|r| matches!(*r, "fr" | "be" | "ch" | "lu" | "mc"))
            {
                "EUfr"
            } else {
                "USfr"
            }
        }
        "de" => "EUde",
        "it" => "EUit",
        "nl" => "EUnl",
        "ru" => "EUru",
        "ja" => "JPja",
        "ko" => "KRko",
        "zh" => {
            if sub
                .iter()
                .any(|r| matches!(*r, "hant" | "tw" | "hk" | "mo"))
            {
                "TWzh"
            } else {
                "CNzh"
            }
        }
        _ => return None,
    };
    Some(mapped.to_string())
}

/// Detect the game language following `totk-pc-recomp` priority:
/// `TOTK_LANG`/`TOTK_LOCALE` -> `totk.ini` -> `totk-install.json` -> OS locale -> `USen`.
pub fn detect_game_language(game_dir: &Path) -> (String, &'static str) {
    if let Some(env_raw) = std::env::var("TOTK_LANG")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| std::env::var("TOTK_LOCALE").ok().filter(|s| !s.is_empty()))
        && let Some(norm) = normalize_locale_to_romfs(&env_raw)
    {
        return (norm, "env");
    }

    let ini = TotkIni::load_from_game_dir(game_dir);
    if let Some(lang) = ini.lang.or(ini.locale) {
        return (lang, "totk.ini");
    }

    if let Ok(raw) = fs::read_to_string(game_dir.join("totk-install.json"))
        && let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw)
        && let Some(lang_str) = val.get("lang").and_then(|v| v.as_str())
        && let Some(norm) = normalize_locale_to_romfs(lang_str)
    {
        return (norm, "totk-install.json");
    }

    for var in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(raw) = std::env::var(var)
            && let Some(norm) = normalize_locale_to_romfs(&raw)
        {
            return (norm, "os_locale");
        }
    }

    ("USen".to_string(), "default")
}

/// Resolve `(effective_romfs_code, saved_setting, source)`.
pub fn resolve_effective_language(
    game_dir: &Path,
    setting_lang: Option<&str>,
) -> (String, String, &'static str) {
    let raw = setting_lang.unwrap_or("auto").trim();
    if !raw.is_empty()
        && !raw.eq_ignore_ascii_case("auto")
        && let Some(norm) = normalize_locale_to_romfs(raw)
    {
        return (norm.clone(), norm, "manual");
    }
    let (code, source) = detect_game_language(game_dir);
    (code, "auto".to_string(), source)
}

/// Check if `dir` resembles a `totk-pc-recomp` installation folder.
pub fn looks_like_game_dir(dir: &Path) -> bool {
    dir.join("totk").is_file()
        || dir.join("totk.exe").is_file()
        || dir.join("romfs").is_dir()
        || dir.join("totk.ini").is_file()
}

/// Resolve the game installation directory.
pub fn get_game_dir(
    override_dir: Option<&Path>,
    app_root: &Path,
    saved_dir: Option<&Path>,
) -> PathBuf {
    if let Some(p) = override_dir {
        return p.to_path_buf();
    }
    if let Ok(env) = std::env::var("TOTK_GAME_DIR")
        && !env.trim().is_empty()
    {
        return PathBuf::from(env);
    }
    if let Some(parent) = app_root.parent()
        && looks_like_game_dir(parent)
    {
        return parent.to_path_buf();
    }
    if looks_like_game_dir(app_root) {
        return app_root.to_path_buf();
    }
    if let Some(saved) = saved_dir
        && looks_like_game_dir(saved)
    {
        return saved.to_path_buf();
    }
    app_root.parent().unwrap_or(app_root).to_path_buf()
}

/// Result of locating the most recent save slot and profile directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveLocation {
    pub slot_dir: Option<PathBuf>,
    pub profile_uid_dir: Option<PathBuf>,
    pub is_quicksave: bool,
    pub mtime: Option<SystemTime>,
}

/// Find the newest `progress.sav` across both `profile/save/<uid>/slot_*` and
/// `profile/quicksave/slot/`. Retains `profile_uid_dir` for `album/` photos.
pub fn find_latest_save_slot(game_dir: &Path) -> SaveLocation {
    let profile_root = game_dir.join("profile");
    let save_root = profile_root.join("save");

    let mut best_slot: Option<(PathBuf, SystemTime, bool, Option<PathBuf>)> = None;
    let mut fallback_uid_dir: Option<PathBuf> = None;

    if let Ok(uid_entries) = fs::read_dir(&save_root) {
        let mut uid_dirs: Vec<PathBuf> = uid_entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        uid_dirs.sort();

        for uid_dir in uid_dirs {
            if fallback_uid_dir.is_none() && uid_dir.join("album").is_dir() {
                fallback_uid_dir = Some(uid_dir.clone());
            }
            if let Ok(slot_entries) = fs::read_dir(&uid_dir) {
                for entry in slot_entries.flatten() {
                    let slot_dir = entry.path();
                    let name = entry.file_name();
                    if !name.to_string_lossy().starts_with("slot_") || !slot_dir.is_dir() {
                        continue;
                    }
                    let prog = slot_dir.join("progress.sav");
                    if let Ok(meta) = fs::metadata(&prog)
                        && meta.is_file()
                        && let Ok(mtime) = meta.modified()
                        && best_slot.as_ref().is_none_or(|b| mtime > b.1)
                    {
                        best_slot = Some((slot_dir, mtime, false, Some(uid_dir.clone())));
                    }
                }
            }
        }
    }

    // Also inspect totk-pc-recomp quicksave slot if newer than regular slots.
    let qs_slot = profile_root.join("quicksave").join("slot");
    let qs_prog = qs_slot.join("progress.sav");
    if let Ok(meta) = fs::metadata(&qs_prog)
        && meta.is_file()
        && let Ok(mtime) = meta.modified()
        && best_slot.as_ref().is_none_or(|b| mtime > b.1)
    {
        best_slot = Some((qs_slot, mtime, true, fallback_uid_dir.clone()));
    }

    match best_slot {
        Some((slot_dir, mtime, is_quicksave, uid_dir)) => SaveLocation {
            slot_dir: Some(slot_dir),
            profile_uid_dir: uid_dir.or(fallback_uid_dir),
            is_quicksave,
            mtime: Some(mtime),
        },
        None => SaveLocation {
            slot_dir: None,
            profile_uid_dir: fallback_uid_dir,
            is_quicksave: false,
            mtime: None,
        },
    }
}

/// A discovered read-only RomFS overlay directory ordered by priority (first = highest).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModOverlay {
    pub name: String,
    pub romfs_dir: PathBuf,
    pub priority_kind: &'static str,
}

/// Discover read-only RomFS overlays following `totk-pc-recomp`'s priority rules:
/// 1. Player `mods/` ordered by `mods_order` (top wins, skipping `mods_disabled`).
/// 2. `TOTK_ROMFS_MODS` env or `[files] romfs_mods` in `totk.ini`.
/// 3. Base `romfs-patches/` if present.
pub fn discover_mod_overlays(game_dir: &Path, ini: &TotkIni) -> Vec<ModOverlay> {
    let mut overlays = Vec::new();

    // 1. Player mods/
    let mods_root = std::env::var("TOTK_MODS_DIR")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .or_else(|| ini.mods_dir.clone())
        .unwrap_or_else(|| game_dir.join("mods"));

    if mods_root.is_dir() {
        let disabled: HashSet<String> = std::env::var("TOTK_MODS_DISABLED")
            .ok()
            .map(|s| split_pipe_list(&s).into_iter().collect())
            .unwrap_or_else(|| ini.mods_disabled.clone());

        let order: Vec<String> = std::env::var("TOTK_MODS_ORDER")
            .ok()
            .map(|s| split_pipe_list(&s))
            .unwrap_or_else(|| ini.mods_order.clone());

        let mut mod_dirs: HashMap<String, PathBuf> = HashMap::new();
        if let Ok(entries) = fs::read_dir(&mods_root) {
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_dir() {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.contains('|') || disabled.contains(&name) {
                    continue;
                }
                mod_dirs.insert(name, path);
            }
        }

        let mut ordered_names: Vec<String> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for name in &order {
            if mod_dirs.contains_key(name) && seen.insert(name.clone()) {
                ordered_names.push(name.clone());
            }
        }
        let mut rest: Vec<String> = mod_dirs
            .keys()
            .filter(|n| !seen.contains(*n))
            .cloned()
            .collect();
        rest.sort();
        ordered_names.extend(rest);

        for name in ordered_names {
            if let Some(dir) = mod_dirs.get(&name)
                && let Some(romfs_dir) = probe_mod_romfs_dir(dir, 0)
            {
                overlays.push(ModOverlay {
                    name,
                    romfs_dir,
                    priority_kind: "mod",
                });
            }
        }
    }

    // 2. Developer romfs_mods overlay
    let dev_overlay = std::env::var("TOTK_ROMFS_MODS")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .or_else(|| ini.romfs_mods.clone());
    if let Some(dir) = dev_overlay
        && dir.is_dir()
    {
        overlays.push(ModOverlay {
            name: "romfs_mods".to_string(),
            romfs_dir: dir,
            priority_kind: "romfs_mods",
        });
    }

    // 3. Base romfs-patches (non-prompt-specific)
    let base_patches = game_dir.join("romfs-patches");
    if base_patches.is_dir() {
        overlays.push(ModOverlay {
            name: "romfs-patches".to_string(),
            romfs_dir: base_patches,
            priority_kind: "romfs_patches",
        });
    }

    overlays
}

/// Probe a mod folder up to depth 4 for `romfs`, `romfslite`, or
/// `atmosphere/contents/0100F2C0115B6000/romfs`.
fn probe_mod_romfs_dir(dir: &Path, depth: usize) -> Option<PathBuf> {
    if depth > 4 {
        return None;
    }
    for candidate in [
        dir.join("romfs"),
        dir.join("romfslite"),
        dir.join("atmosphere")
            .join("contents")
            .join(TOTK_TITLE_ID)
            .join("romfs"),
    ] {
        if candidate.is_dir() {
            return Some(candidate);
        }
    }
    let mut subdirs: Vec<PathBuf> = fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    subdirs.sort();
    for sub in subdirs {
        let name = sub.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if matches!(name, "exefs" | "cheats" | "__MACOSX") {
            continue;
        }
        if let Some(found) = probe_mod_romfs_dir(&sub, depth + 1) {
            return Some(found);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, UNIX_EPOCH};

    #[test]
    fn normalize_locale_cases() {
        assert_eq!(normalize_locale_to_romfs("en-US").as_deref(), Some("USen"));
        assert_eq!(
            normalize_locale_to_romfs("en_GB.UTF-8").as_deref(),
            Some("EUen")
        );
        assert_eq!(normalize_locale_to_romfs("pt-BR").as_deref(), Some("USpt"));
        assert_eq!(
            normalize_locale_to_romfs("zh_Hant_TW").as_deref(),
            Some("TWzh")
        );
        assert_eq!(normalize_locale_to_romfs("zh-CN").as_deref(), Some("CNzh"));
        assert_eq!(normalize_locale_to_romfs("es-ES").as_deref(), Some("EUes"));
        assert_eq!(normalize_locale_to_romfs("es-MX").as_deref(), Some("USes"));
        assert_eq!(normalize_locale_to_romfs("fr-FR").as_deref(), Some("EUfr"));
        assert_eq!(normalize_locale_to_romfs("fr-CA").as_deref(), Some("USfr"));
        assert_eq!(normalize_locale_to_romfs("USpt").as_deref(), Some("USpt"));
        assert_eq!(normalize_locale_to_romfs("auto"), None);
        assert_eq!(normalize_locale_to_romfs(""), None);
        assert_eq!(normalize_locale_to_romfs("xx-YY"), None);
    }

    #[test]
    fn parse_totk_ini_sections() {
        let sample = r#"
[language]
lang = en-US # inline comment
# locale = pt-BR

[companion apps]
control = 7777

[input]
quicksave = 1
prompts = live

[mods]
mods_order = ModTop|ModBottom
mods_disabled = OffMod|OtherOff
"#;
        let ini = TotkIni::parse(sample);
        assert_eq!(ini.lang.as_deref(), Some("USen"));
        assert_eq!(ini.locale, None);
        assert_eq!(ini.control_port, Some(7777));
        assert!(ini.quicksave);
        assert_eq!(ini.prompts.as_deref(), Some("live"));
        assert_eq!(ini.mods_order, vec!["ModTop", "ModBottom"]);
        assert!(ini.mods_disabled.contains("OffMod"));
        assert!(ini.mods_disabled.contains("OtherOff"));
    }

    #[test]
    fn mod_overlay_order_and_layouts() {
        let tmp = unique_temp_dir("purah_mod_overlays");
        let mods = tmp.join("mods");
        fs::create_dir_all(mods.join("ModBottom/romfslite")).unwrap();
        fs::create_dir_all(mods.join("ModTop/atmosphere/contents/0100F2C0115B6000/romfs")).unwrap();
        fs::create_dir_all(mods.join("OffMod/romfs")).unwrap();
        fs::create_dir_all(mods.join("UnlistedMod/romfs")).unwrap();

        let ini = TotkIni {
            mods_order: vec!["ModTop".into(), "ModBottom".into()],
            mods_disabled: ["OffMod".to_string()].into_iter().collect(),
            ..Default::default()
        };

        let overlays = discover_mod_overlays(&tmp, &ini);
        let names: Vec<&str> = overlays.iter().map(|o| o.name.as_str()).collect();
        assert_eq!(names, vec!["ModTop", "ModBottom", "UnlistedMod"]);
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn find_latest_save_prefers_newer_quicksave_and_keeps_album_uid() {
        let tmp = unique_temp_dir("purah_save_slot");
        let slot0 = tmp.join("profile/save/abc/slot_00");
        let album = tmp.join("profile/save/abc/album");
        let qs = tmp.join("profile/quicksave/slot");
        fs::create_dir_all(&slot0).unwrap();
        fs::create_dir_all(&album).unwrap();
        fs::create_dir_all(&qs).unwrap();

        fs::write(slot0.join("progress.sav"), b"old").unwrap();
        std::thread::sleep(Duration::from_millis(20));
        fs::write(qs.join("progress.sav"), b"new").unwrap();

        let loc = find_latest_save_slot(&tmp);
        assert!(loc.is_quicksave);
        assert_eq!(loc.slot_dir.as_deref(), Some(qs.as_path()));
        assert_eq!(
            loc.profile_uid_dir.as_deref(),
            Some(tmp.join("profile/save/abc").as_path())
        );
        assert!(loc.mtime.unwrap_or(UNIX_EPOCH) > UNIX_EPOCH);

        // Regular slot newer than quicksave takes precedence.
        std::thread::sleep(Duration::from_millis(20));
        fs::write(slot0.join("progress.sav"), b"newer").unwrap();
        let loc2 = find_latest_save_slot(&tmp);
        assert!(!loc2.is_quicksave);
        assert_eq!(loc2.slot_dir.as_deref(), Some(slot0.as_path()));
        let _ = fs::remove_dir_all(&tmp);
    }

    fn unique_temp_dir(prefix: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("{prefix}_{}_{nanos}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }
}
