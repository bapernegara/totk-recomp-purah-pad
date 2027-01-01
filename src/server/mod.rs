//! Axum HTTP/SSE server, background poller, state machine, and runtime state.

pub mod routes;
pub mod security;
pub mod sse;

use std::fs;
use std::io::Write;
use std::net::UdpSocket;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::body::Bytes;
use axum::extract::DefaultBodyLimit;
use axum::middleware;
use flate2::Compression;
use flate2::write::GzEncoder;
use serde_json::{Map, Value, json};
use tokio::sync::watch;

use crate::assets::{
    CachePaths, HeightmapCache, Singleflight, StatusReporter, TileIndex, build_all, open_romfs,
};
use crate::config::{
    SUPPORTED_LANGUAGES, Settings, detect_game_language, find_latest_save_slot, load_settings,
    resolve_effective_language, sanitize_ui_prefs, save_settings_atomic,
};
use crate::formats::romfs::Romfs;
use crate::memory::LiveMemoryManager;
use crate::save::{SaveProgressReader, read_footprint_sav};
use security::MAX_JSON_BODY_BYTES;
use sse::SseHub;

/// Startup configuration passed from CLI or integration tests.
#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub root_dir: PathBuf,
    pub game_dir: PathBuf,
    pub port: u16,
    pub lan: bool,
    pub lan_allow_writes: bool,
    pub use_mod_overlays: bool,
    pub force_rebuild: bool,
    pub pinned_pid: Option<u32>,
}

/// Pre-loaded static JSON cache entry with pre-compressed gzip payload and ETag.
#[derive(Clone)]
pub struct StaticJsonEntry {
    pub raw: Bytes,
    pub gzip: Bytes,
    pub etag: String,
}

impl StaticJsonEntry {
    pub fn from_raw(raw: Vec<u8>) -> Self {
        let etag = compute_etag(&raw);
        let gzip = Bytes::from(gzip_bytes(&raw));
        Self {
            raw: Bytes::from(raw),
            gzip,
            etag,
        }
    }
}

/// Cached static web asset served from memory, invalidated on mtime/size change.
#[derive(Clone)]
pub struct WebAssetEntry {
    pub mtime: Option<SystemTime>,
    pub len: u64,
    pub raw: Bytes,
    pub gzip: Option<Bytes>,
    pub etag: String,
    pub content_type: &'static str,
}

#[derive(Default)]
pub struct StaticCaches {
    pub map_data: Option<Arc<Value>>,
    pub quests_data: Option<Arc<Value>>,
    pub catalog_data: Option<Arc<Value>>,
    pub meta_json: Option<Value>,
    pub entries: std::collections::HashMap<String, StaticJsonEntry>,
}

#[derive(Default)]
pub struct SaveState {
    pub slot_dir: Option<PathBuf>,
    pub profile_dir: Option<PathBuf>,
    pub mtime: Option<SystemTime>,
    pub reader: Option<SaveProgressReader>,
    pub guids: Option<Arc<std::collections::HashSet<String>>>,
    pub snapshot_cache: Option<Arc<Value>>,
    pub snapshot_entry: Option<StaticJsonEntry>,
    pub fp_mtime: Option<SystemTime>,
    pub fp_cache: Option<Value>,
}

#[derive(Clone)]
pub struct LangState {
    pub lang: String,
    pub lang_setting: String,
    pub lang_source: String,
    pub live_fps: i64,
}

#[derive(Default)]
pub struct RomfsHandle {
    pub romfs: Option<Arc<Romfs>>,
    pub tile_index: Option<Arc<TileIndex>>,
    pub hmap: Arc<HeightmapCache>,
}

/// Shared application state accessible from Axum handlers and background tasks.
pub struct AppState {
    pub cfg: ServerConfig,
    pub paths: CachePaths,
    pub web_dir: PathBuf,
    pub settings_path: PathBuf,
    pub markers_path: PathBuf,
    pub lan_url: Option<String>,

    pub status: StatusReporter,
    pub singleflight: Singleflight,
    pub memory: LiveMemoryManager,
    pub sse: SseHub,

    pub lang: RwLock<LangState>,
    pub statics: RwLock<StaticCaches>,
    pub save: RwLock<SaveState>,
    pub romfs: RwLock<RomfsHandle>,
    pub latest_live: RwLock<Value>,
    pub latest_snapshot: RwLock<StaticJsonEntry>,
    pub web_cache: RwLock<std::collections::HashMap<PathBuf, WebAssetEntry>>,
    pub markers: Mutex<Vec<Value>>,
    pub markers_io: tokio::sync::Mutex<()>,
    pub building: Mutex<bool>,
}

fn offline_payload() -> Value {
    json!({
        "mode": "offline",
        "status": "offline",
        "pid": null,
        "player": null,
        "map": {"pins": [], "stamps": []},
    })
}

fn detect_lan_url(port: u16) -> Option<String> {
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("8.8.8.8:80").ok()?;
    let ip = sock.local_addr().ok()?.ip();
    if ip.is_loopback() || ip.is_unspecified() {
        return None;
    }
    Some(format!("http://{ip}:{port}"))
}

pub(crate) fn compute_etag(bytes: &[u8]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("\"{}-{hash:016x}\"", bytes.len())
}

pub(crate) fn gzip_bytes(raw: &[u8]) -> Vec<u8> {
    let mut enc = GzEncoder::new(Vec::new(), Compression::new(5));
    let _ = enc.write_all(raw);
    enc.finish().unwrap_or_default()
}

fn load_markers_file(path: &Path) -> Vec<Value> {
    fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default()
}

pub fn save_markers_atomic(path: &Path, markers: &[Value]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = crate::assets::unique_temp_path(path, "json");
    let body = serde_json::to_string_pretty(markers)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    fs::write(&tmp, body)?;
    fs::rename(&tmp, path)
}

impl AppState {
    pub fn new(cfg: ServerConfig) -> Arc<Self> {
        let paths = CachePaths::from_root(&cfg.root_dir.join("cache"));
        let web_dir = cfg.root_dir.join("web");
        let data_dir = cfg.root_dir.join("data");
        let settings_path = data_dir.join("settings.json");
        let markers_path = data_dir.join("user_markers.json");

        let settings = load_settings(&settings_path);
        let (lang, lang_setting, lang_source) =
            resolve_effective_language(&cfg.game_dir, Some(&settings.lang));
        let clean_prefs = sanitize_ui_prefs(&Value::Object(settings.ui_prefs.clone()), true);
        let live_fps = clean_prefs
            .get("liveFps")
            .and_then(Value::as_i64)
            .filter(|&v| matches!(v, 0 | 30 | 60))
            .unwrap_or(60);

        let lan_url = if cfg.lan {
            detect_lan_url(cfg.port)
        } else {
            None
        };

        let offline = offline_payload();
        let offline_raw = serde_json::to_vec(&offline).unwrap_or_default();
        let offline_entry = StaticJsonEntry::from_raw(offline_raw);
        let sse = SseHub::new(serde_json::to_string(&offline).unwrap_or_default());
        let markers = load_markers_file(&markers_path);
        let memory = LiveMemoryManager::new(Some(cfg.game_dir.clone()), cfg.pinned_pid);

        let state = Arc::new(Self {
            cfg,
            paths,
            web_dir,
            settings_path,
            markers_path,
            lan_url,
            status: StatusReporter::new(),
            singleflight: Singleflight::default(),
            memory,
            sse,
            lang: RwLock::new(LangState {
                lang,
                lang_setting,
                lang_source: lang_source.into(),
                live_fps,
            }),
            statics: RwLock::new(StaticCaches::default()),
            save: RwLock::new(SaveState::default()),
            romfs: RwLock::new(RomfsHandle::default()),
            latest_live: RwLock::new(offline),
            latest_snapshot: RwLock::new(offline_entry),
            web_cache: RwLock::new(std::collections::HashMap::new()),
            markers: Mutex::new(markers),
            markers_io: tokio::sync::Mutex::new(()),
            building: Mutex::new(false),
        });

        state.load_static_caches();
        state.refresh_save_if_needed(true);
        state
    }

    pub fn current_settings(&self) -> Settings {
        load_settings(&self.settings_path)
    }

    pub fn get_settings_json(&self) -> Value {
        let settings = self.current_settings();
        let ls = self.lang.read().unwrap().clone();
        let prefs = sanitize_ui_prefs(&Value::Object(settings.ui_prefs), true);
        json!({
            "lang": ls.lang,
            "lang_setting": ls.lang_setting,
            "lang_source": ls.lang_source,
            "ui_prefs": prefs,
        })
    }

    pub fn update_settings(self: &Arc<Self>, body: &Map<String, Value>) -> Value {
        let mut settings = self.current_settings();
        let mut rebuilding = false;
        let mut lang_changed = false;

        if let Some(raw_lang) = body.get("lang").and_then(Value::as_str) {
            let trimmed = raw_lang.trim();
            let (new_lang, new_setting, new_src) =
                resolve_effective_language(&self.cfg.game_dir, Some(trimmed));
            settings.lang = new_setting.clone();
            let mut ls = self.lang.write().unwrap();
            if ls.lang != new_lang {
                ls.lang = new_lang;
                lang_changed = true;
            }
            ls.lang_setting = new_setting;
            ls.lang_source = new_src.into();
        }

        if let Some(raw_prefs) = body.get("ui_prefs") {
            let sanitized = sanitize_ui_prefs(raw_prefs, false);
            if let Some(fps) = sanitized.get("liveFps").and_then(Value::as_i64)
                && matches!(fps, 0 | 30 | 60)
            {
                self.lang.write().unwrap().live_fps = fps;
            }
            for (k, v) in sanitized {
                settings.ui_prefs.insert(k, v);
            }
        }

        let _ = save_settings_atomic(&self.settings_path, &settings);

        if lang_changed {
            self.trigger_rebuild(true);
            rebuilding = true;
        }

        let ls = self.lang.read().unwrap().clone();
        let prefs = sanitize_ui_prefs(&Value::Object(settings.ui_prefs), true);
        json!({
            "ok": true,
            "lang": ls.lang,
            "lang_setting": ls.lang_setting,
            "lang_source": ls.lang_source,
            "rebuilding": rebuilding,
            "ui_prefs": prefs,
        })
    }

    pub fn get_status_json(&self) -> Value {
        let build = self.status.snapshot();
        let ls = self.lang.read().unwrap().clone();
        let live = self.latest_live.read().unwrap();
        let conn_mode = live
            .get("mode")
            .and_then(Value::as_str)
            .unwrap_or("offline")
            .to_string();
        let game_status = live
            .get("gameStatus")
            .or_else(|| live.get("status"))
            .and_then(Value::as_str)
            .unwrap_or("offline")
            .to_string();
        let pid = live.get("pid").cloned().unwrap_or(Value::Null);
        drop(live);

        let game_version = self
            .statics
            .read()
            .unwrap()
            .meta_json
            .as_ref()
            .and_then(|m| m.get("game_version"))
            .cloned()
            .unwrap_or(Value::Null);

        let (save_slot, save_mtime) = {
            let sv = self.save.read().unwrap();
            let slot = sv
                .slot_dir
                .as_ref()
                .and_then(|p| p.file_name())
                .map(|s| Value::String(s.to_string_lossy().into_owned()))
                .unwrap_or(Value::Null);
            let mt = sv
                .mtime
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| Value::from(d.as_secs()))
                .unwrap_or(Value::Null);
            (slot, mt)
        };

        let langs: Vec<Value> = SUPPORTED_LANGUAGES
            .iter()
            .map(|&(code, label)| json!({"code": code, "label": label}))
            .collect();

        let live_layout = self.memory.live_layout();
        let telemetry = self.memory.cached_control_telemetry();
        let version_warning = crate::memory::check_version_warning(
            telemetry.as_ref().and_then(|t| t.game.as_deref()),
            game_version.as_str(),
            &live_layout,
        );

        json!({
            "build": build,
            "connection_mode": conn_mode,
            "game_status": game_status,
            "pid": pid,
            "game_dir": self.cfg.game_dir.to_string_lossy(),
            "game_version": game_version,
            "live_layout": live_layout,
            "telemetry": telemetry,
            "version_warning": version_warning,
            "lang": ls.lang,
            "lang_setting": ls.lang_setting,
            "lang_source": ls.lang_source,
            "supported_languages": langs,
            "save_slot": save_slot,
            "save_mtime": save_mtime,
            "lan_url": self.lan_url,
        })
    }

    pub fn load_static_caches(&self) {
        let mut sc = StaticCaches::default();
        if let Ok(raw) = fs::read_to_string(&self.paths.meta_path) {
            sc.meta_json = serde_json::from_str(&raw).ok();
        }
        for (name, path) in [
            ("map_data", &self.paths.map_data_path),
            ("quests", &self.paths.quests_path),
            ("catalog", &self.paths.catalog_path),
            ("entities", &self.paths.entities_path),
        ] {
            if let Ok(raw) = fs::read(path) {
                if name == "map_data" {
                    sc.map_data = serde_json::from_slice::<Value>(&raw).ok().map(Arc::new);
                } else if name == "quests" {
                    sc.quests_data = serde_json::from_slice::<Value>(&raw).ok().map(Arc::new);
                } else if name == "catalog" {
                    sc.catalog_data = serde_json::from_slice::<Value>(&raw).ok().map(Arc::new);
                }
                sc.entries
                    .insert(name.to_string(), StaticJsonEntry::from_raw(raw));
            }
        }
        let ready = sc.meta_json.is_some() && sc.entries.contains_key("map_data");
        *self.statics.write().unwrap() = sc;
        if ready && self.status.snapshot().state == "idle" {
            self.status.update(|s| {
                s.state = "ready".into();
                s.step = "done".into();
                s.progress = 100;
                s.total = 100;
                s.message = "Ready".into();
            });
        }
    }

    pub fn ensure_romfs_open(&self) -> Option<(Arc<Romfs>, Arc<TileIndex>)> {
        {
            let r = self.romfs.read().unwrap();
            if let (Some(rf), Some(ti)) = (&r.romfs, &r.tile_index) {
                return Some((rf.clone(), ti.clone()));
            }
        }
        let opened = open_romfs(&self.cfg.game_dir, self.cfg.use_mod_overlays).ok()?;
        let ti = Arc::new(TileIndex::from_romfs(&opened));
        let rf = Arc::new(opened);
        let mut w = self.romfs.write().unwrap();
        w.romfs = Some(rf.clone());
        w.tile_index = Some(ti.clone());
        Some((rf, ti))
    }

    /// Refresh save slot snapshot if `progress.sav` changed on disk. Returns `true` if updated.
    pub fn refresh_save_if_needed(&self, force: bool) -> bool {
        let loc = find_latest_save_slot(&self.cfg.game_dir);
        let prev_mtime = self.save.read().unwrap().mtime;
        let prev_slot = self.save.read().unwrap().slot_dir.clone();
        if !force && loc.slot_dir == prev_slot && loc.mtime == prev_mtime {
            return false;
        }

        let (map_data, quests_data, catalog_data) = {
            let st = self.statics.read().unwrap();
            (
                st.map_data.clone(),
                st.quests_data.clone(),
                st.catalog_data.clone(),
            )
        };
        let album_dir = loc.profile_uid_dir.as_ref().map(|p| p.join("album"));
        let reader = loc
            .slot_dir
            .as_ref()
            .and_then(|sd| SaveProgressReader::open(&sd.join("progress.sav")).ok());
        let snapshot_cache = reader.as_ref().map(|r| {
            r.build_full_snapshot(
                map_data.as_deref(),
                quests_data.as_deref(),
                catalog_data.as_deref(),
                album_dir.as_deref(),
            )
        });
        let snapshot_entry = snapshot_cache
            .as_ref()
            .and_then(|s| serde_json::to_vec(s).ok())
            .map(StaticJsonEntry::from_raw);
        let guids = reader.as_ref().map(|r| Arc::new(r.guids.clone()));

        let mut sv = self.save.write().unwrap();
        sv.slot_dir = loc.slot_dir;
        sv.profile_dir = loc.profile_uid_dir;
        sv.mtime = loc.mtime;
        sv.reader = reader;
        sv.guids = guids;
        sv.snapshot_cache = snapshot_cache.map(Arc::new);
        sv.snapshot_entry = snapshot_entry;
        true
    }

    pub fn get_footprint_json(&self) -> Value {
        let fp_path = self
            .save
            .read()
            .unwrap()
            .slot_dir
            .as_ref()
            .map(|sd| sd.join("footprint.sav"));
        let mut fp = if let Some(path) = fp_path {
            let mtime = fs::metadata(&path).ok().and_then(|m| m.modified().ok());
            let mut sv = self.save.write().unwrap();
            if mtime.is_some()
                && sv.fp_mtime == mtime
                && let Some(ref c) = sv.fp_cache
            {
                c.clone()
            } else {
                let parsed = read_footprint_sav(&path);
                sv.fp_mtime = mtime;
                sv.fp_cache = Some(parsed.clone());
                parsed
            }
        } else {
            json!({"paths": {"surface": [], "sky": [], "depths": []}, "deaths": [], "count": 0})
        };
        fp["session_trail"] = Value::Array(self.memory.session_trail());
        fp
    }

    pub fn get_album_dir(&self) -> Option<PathBuf> {
        self.save
            .read()
            .unwrap()
            .profile_dir
            .as_ref()
            .map(|p| p.join("album"))
            .filter(|p| p.is_dir())
    }

    pub fn trigger_rebuild(self: &Arc<Self>, force: bool) {
        {
            let mut b = self.building.lock().unwrap();
            if *b {
                return;
            }
            *b = true;
        }
        let state = self.clone();
        let lang = self.lang.read().unwrap().lang.clone();
        tokio::task::spawn_blocking(move || {
            let res = build_all(
                &state.cfg.game_dir,
                &state.paths,
                &lang,
                force,
                state.cfg.use_mod_overlays,
                &state.status,
            );
            if res.is_ok() {
                state.load_static_caches();
                state.refresh_save_if_needed(true);
            }
            *state.building.lock().unwrap() = false;
        });
    }

    pub fn push_live_refresh(&self) {
        let mut live = self.memory.read_live_pose().unwrap_or_else(|| {
            self.save
                .read()
                .unwrap()
                .reader
                .as_ref()
                .map(SaveProgressReader::build_live_pose)
                .unwrap_or_else(offline_payload)
        });
        if live.get("status").and_then(Value::as_str) == Some("ready") {
            live["trailTail"] = Value::Array(self.memory.trail_tail(25));
        }
        let serialized = serde_json::to_string(&live).unwrap_or_default();
        *self.latest_live.write().unwrap() = live;
        self.sse.publish(serialized);
    }

    fn store_snapshot_value(&self, snap: &Value) {
        let Ok(raw) = serde_json::to_vec(snap) else {
            return;
        };
        if self.latest_snapshot.read().unwrap().raw.as_ref() == raw.as_slice() {
            return;
        }
        *self.latest_snapshot.write().unwrap() = StaticJsonEntry::from_raw(raw);
    }

    fn store_snapshot_entry(&self, entry: StaticJsonEntry) {
        if self.latest_snapshot.read().unwrap().raw == entry.raw {
            return;
        }
        *self.latest_snapshot.write().unwrap() = entry;
    }

    /// Background polling loop driving the `live`/`title`/`save`/`offline` state machine.
    pub async fn run_poll_loop(self: Arc<Self>, mut shutdown_rx: watch::Receiver<bool>) {
        let mut ps = PollTickState {
            last_heavy: Instant::now() - Duration::from_secs(10),
            last_lang_check: Instant::now(),
            last_emit: Instant::now() - Duration::from_secs(10),
            last_state_key: String::new(),
            last_snapshot_key: String::new(),
            was_ready_live: false,
        };

        loop {
            if *shutdown_rx.borrow() {
                break;
            }
            let st = self.clone();
            let res = tokio::task::spawn_blocking(move || {
                let (target_dt, needs_rebuild) = st.poll_tick(&mut ps);
                (ps, target_dt, needs_rebuild)
            })
            .await;
            let (next_ps, sleep_for, needs_rebuild) = match res {
                Ok(v) => v,
                Err(_) => break,
            };
            ps = next_ps;
            if needs_rebuild {
                self.trigger_rebuild(true);
            }

            tokio::select! {
                _ = tokio::time::sleep(sleep_for) => {}
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        break;
                    }
                }
            }
        }
    }

    fn poll_tick(&self, ps: &mut PollTickState) -> (Duration, bool) {
        let tick_start = Instant::now();
        let do_heavy = tick_start.duration_since(ps.last_heavy) >= Duration::from_secs(1);
        if do_heavy {
            ps.last_heavy = tick_start;
        }

        let save_changed = if do_heavy {
            self.refresh_save_if_needed(false)
        } else {
            false
        };

        let telemetry = if do_heavy {
            self.memory.read_control_telemetry()
        } else {
            self.memory.cached_control_telemetry()
        };

        let live_pose = self.memory.read_live_pose();
        let is_live_ready = live_pose
            .as_ref()
            .and_then(|v| v.get("status"))
            .and_then(Value::as_str)
            == Some("ready");

        let (mut new_live, state_key, emit_interval) = if let Some(mut lp) = live_pose {
            if is_live_ready {
                // Merge missing HUD/map from save snapshot when using pose-only control socket.
                if lp.get("map").is_none_or(Value::is_null)
                    && let Some(ref sc) = self.save.read().unwrap().snapshot_cache
                {
                    if let (Some(lp_p), Some(sc_p)) = (
                        lp.get_mut("player").and_then(Value::as_object_mut),
                        sc.get("player").and_then(Value::as_object),
                    ) {
                        for (k, v) in sc_p {
                            lp_p.entry(k.clone()).or_insert_with(|| v.clone());
                        }
                    }
                    if let Some(m) = sc.get("map") {
                        lp["map"] = m.clone();
                    }
                }
                lp["trailTail"] = Value::Array(self.memory.trail_tail(25));

                if do_heavy || save_changed || !ps.was_ready_live {
                    let (md, qd, cd) = {
                        let st = self.statics.read().unwrap();
                        (
                            st.map_data.clone(),
                            st.quests_data.clone(),
                            st.catalog_data.clone(),
                        )
                    };
                    let (guids, album, save_fallback) = {
                        let sv = self.save.read().unwrap();
                        let g = sv.guids.clone();
                        let a = sv
                            .snapshot_cache
                            .as_ref()
                            .and_then(|s| s.get("album").cloned());
                        (g, a, sv.snapshot_cache.clone())
                    };
                    if let Some(snap) = self.memory.read_full_snapshot(
                        md.as_deref(),
                        qd.as_deref(),
                        cd.as_deref(),
                        guids.as_deref(),
                        album.as_ref(),
                    ) && snap.get("status").and_then(Value::as_str) == Some("ready")
                    {
                        self.store_snapshot_value(&snap);
                        ps.last_snapshot_key.clear();
                    } else if let Some(fb_arc) = save_fallback {
                        let mut fb = (*fb_arc).clone();
                        if let Some(p) = lp.get("player") {
                            fb["player"] = p.clone();
                        }
                        fb["mode"] = Value::String("live".into());
                        self.store_snapshot_value(&fb);
                        ps.last_snapshot_key.clear();
                    }
                }
                ps.was_ready_live = true;
                let sk = format!(
                    "live|{}|{}|{}|{}|{}|{}|{}|{}",
                    lp["player"]["pos"],
                    lp["player"]["heading"],
                    lp["player"]["layer"],
                    lp["player"]["life"],
                    lp["player"]["rupees"],
                    lp["player"]["poes"],
                    lp["map"]["pins"].as_array().map_or(0, Vec::len),
                    lp["map"]["stamps"].as_array().map_or(0, Vec::len),
                );
                (lp, sk, Duration::from_millis(500))
            } else {
                ps.was_ready_live = false;
                let gstat = lp
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or("title")
                    .to_string();
                let pid = lp.get("pid").cloned().unwrap_or(Value::Null);
                let sv = self.save.read().unwrap();
                let title_live = if let Some(ref r) = sv.reader {
                    let mut p = r.build_live_pose();
                    p["mode"] = Value::String("title".into());
                    p["gameStatus"] = Value::String(gstat.clone());
                    p["pid"] = pid.clone();
                    p
                } else {
                    json!({
                        "mode": "title",
                        "status": gstat,
                        "pid": pid,
                        "player": null,
                        "map": {"pins": [], "stamps": []},
                    })
                };
                let snap_key = format!("title|{gstat}|{pid}|{:?}", sv.mtime);
                if snap_key != ps.last_snapshot_key
                    && let Some(ref sc_arc) = sv.snapshot_cache
                {
                    let mut sc = (**sc_arc).clone();
                    sc["mode"] = Value::String("title".into());
                    sc["gameStatus"] = Value::String(gstat.clone());
                    sc["pid"] = pid;
                    self.store_snapshot_value(&sc);
                    ps.last_snapshot_key = snap_key;
                }
                let sk = format!("title|{gstat}|{save_changed}");
                (title_live, sk, Duration::from_secs(1))
            }
        } else {
            ps.was_ready_live = false;
            let sv = self.save.read().unwrap();
            if let Some(ref r) = sv.reader {
                let sl = r.build_live_pose();
                let snap_key = format!("save|{:?}", sv.mtime);
                if snap_key != ps.last_snapshot_key
                    && let Some(ref entry) = sv.snapshot_entry
                {
                    self.store_snapshot_entry(entry.clone());
                    ps.last_snapshot_key = snap_key.clone();
                }
                let sk = snap_key;
                (sl, sk, Duration::from_secs(1))
            } else {
                let off = offline_payload();
                if ps.last_snapshot_key != "offline" {
                    self.store_snapshot_value(&off);
                    ps.last_snapshot_key = "offline".into();
                }
                (off, "offline".into(), Duration::from_secs(1))
            }
        };

        let romfs_game = self
            .statics
            .read()
            .unwrap()
            .meta_json
            .as_ref()
            .and_then(|m| m.get("game_version"))
            .and_then(Value::as_str)
            .map(ToString::to_string);
        let live_layout = self.memory.live_layout();
        let version_warning = crate::memory::check_version_warning(
            telemetry.as_ref().and_then(|t| t.game.as_deref()),
            romfs_game.as_deref(),
            &live_layout,
        );
        new_live["telemetry"] = match telemetry {
            Some(ref t) => serde_json::to_value(t).unwrap_or(Value::Null),
            None => Value::Null,
        };
        new_live["version_warning"] = match version_warning {
            Some(ref w) => Value::String(w.clone()),
            None => Value::Null,
        };

        let should_emit = state_key != ps.last_state_key
            || tick_start.duration_since(ps.last_emit) >= emit_interval;
        if should_emit {
            let serialized = serde_json::to_string(&new_live).unwrap_or_default();
            *self.latest_live.write().unwrap() = new_live;
            self.sse.publish(serialized);
            ps.last_state_key = state_key;
            ps.last_emit = tick_start;
        } else {
            *self.latest_live.write().unwrap() = new_live;
        }

        // Periodic auto-language check every 10s when lang_setting == "auto".
        let mut needs_rebuild = false;
        if tick_start.duration_since(ps.last_lang_check) >= Duration::from_secs(10) {
            ps.last_lang_check = tick_start;
            let (is_auto, cur_lang) = {
                let ls = self.lang.read().unwrap();
                (ls.lang_setting == "auto", ls.lang.clone())
            };
            if is_auto && !*self.building.lock().unwrap() {
                let (detected, src) = detect_game_language(&self.cfg.game_dir);
                if detected != cur_lang {
                    {
                        let mut ls = self.lang.write().unwrap();
                        ls.lang = detected;
                        ls.lang_source = src.into();
                    }
                    needs_rebuild = true;
                }
            }
        }

        let target_dt = if is_live_ready {
            match self.lang.read().unwrap().live_fps {
                30 => Duration::from_millis(33),
                0 => Duration::from_millis(4),
                _ => Duration::from_millis(16),
            }
        } else {
            Duration::from_millis(200)
        };
        let sleep_for = target_dt
            .saturating_sub(tick_start.elapsed())
            .max(Duration::from_millis(1));
        (sleep_for, needs_rebuild)
    }
}

struct PollTickState {
    last_heavy: Instant,
    last_lang_check: Instant,
    last_emit: Instant,
    last_state_key: String,
    last_snapshot_key: String,
    was_ready_live: bool,
}

/// Construct the Axum router with all 19 API routes, SSE stream, media, and static web assets.
pub fn build_router(state: Arc<AppState>) -> Router {
    routes::router()
        .layer(DefaultBodyLimit::max(MAX_JSON_BODY_BYTES))
        .layer(middleware::from_fn(security::security_middleware))
        .with_state(state)
}
