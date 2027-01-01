//! Thread-safe RomFS reader supporting `TOTKRFS1`, `index.json`, loose dirs,
//! `ZsDic` custom Zstd dictionaries, and read-only `totk-pc-recomp` mod overlays.

use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
#[cfg(not(unix))]
use std::sync::Mutex;

use sha2::{Digest, Sha256};

use super::sarc::parse_sarc;
use super::{FormatError, read_u32, read_u64, slice};
use crate::config::ModOverlay;

#[derive(Debug, Clone, Copy)]
struct PackedEntry {
    offset: u64,
    size: u64,
}

enum BaseStorage {
    Packed {
        file: File,
        #[cfg(not(unix))]
        lock: Mutex<()>,
        entries: HashMap<String, PackedEntry>,
    },
    Loose {
        files: HashMap<String, PathBuf>,
    },
}

/// Thread-safe RomFS reader with optional read-only mod overlays stacked above base.
pub struct Romfs {
    base: BaseStorage,
    /// Overlay overrides (highest-priority overlay wins on duplicate path).
    overlays: HashMap<String, PathBuf>,
    /// Sorted list of all unique relative POSIX paths (base + overlays).
    paths: Vec<String>,
    /// Decompressed Zstd dictionaries loaded from `Pack/ZsDic.pack.zs`.
    dicts: Vec<Vec<u8>>,
    /// Deterministic SHA-256 fingerprint of active overlay names & file counts.
    overlay_fingerprint: String,
    /// Ordered active overlay names (highest priority first).
    active_overlays: Vec<String>,
}

/// Parse `totk-pc-recomp`'s binary `TOTKRFS1` index (`romfs-index.bin`).
pub fn parse_romfs_index_bin(index_path: &Path) -> Result<Vec<(String, u64, u64)>, FormatError> {
    let data = fs::read(index_path)?;
    if data.len() < 24 || slice(&data, 0, 8)? != b"TOTKRFS1" {
        return Err(FormatError::Invalid("invalid TOTKRFS1 magic"));
    }
    let count = read_u64(&data, 8, true)? as usize;
    let strings_off = read_u64(&data, 16, true)? as usize;
    let entries_end = 24usize
        .checked_add(
            count
                .checked_mul(24)
                .ok_or(FormatError::Invalid("TOTKRFS1 count overflow"))?,
        )
        .ok_or(FormatError::Invalid("TOTKRFS1 size overflow"))?;
    if entries_end > data.len() || strings_off > data.len() {
        return Err(FormatError::Invalid("TOTKRFS1 index truncated"));
    }
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let base = 24 + i * 24;
        let offset = read_u64(&data, base, true)?;
        let size = read_u64(&data, base + 8, true)?;
        let name_off = read_u32(&data, base + 16, true)? as usize;
        let name_len = read_u32(&data, base + 20, true)? as usize;
        let raw_name = slice(&data, strings_off + name_off, name_len)?;
        let trimmed = raw_name
            .iter()
            .position(|&b| b == 0)
            .map_or(raw_name, |n| &raw_name[..n]);
        let name = String::from_utf8_lossy(trimmed).into_owned();
        out.push((name, offset, size));
    }
    Ok(out)
}

impl Romfs {
    /// Open a RomFS directory (`<game_dir>/romfs`) with optional read-only overlays
    /// ordered highest-priority first.
    pub fn open(romfs_dir: &Path, overlay_list: &[ModOverlay]) -> Result<Self, FormatError> {
        let index_json = romfs_dir.join("index.json");
        let bin_path = romfs_dir.join("romfs.bin");
        let index_bin = [
            romfs_dir.join("romfs-index.bin"),
            romfs_dir
                .parent()
                .map(|p| p.join("romfs-index.bin"))
                .unwrap_or_default(),
        ]
        .into_iter()
        .find(|p| p.is_file());

        let (base, mut all_paths) =
            if bin_path.is_file() && (index_json.is_file() || index_bin.is_some()) {
                let mut entries = HashMap::new();
                let mut paths = Vec::new();
                if index_json.is_file() {
                    let raw = fs::read_to_string(&index_json)?;
                    let val: serde_json::Value = serde_json::from_str(&raw)?;
                    let arr = val
                        .get("files")
                        .and_then(|v| v.as_array())
                        .ok_or(FormatError::Invalid("index.json missing files array"))?;
                    entries.reserve(arr.len());
                    paths.reserve(arr.len());
                    for item in arr {
                        let Some(p) = item.get("path").and_then(|v| v.as_str()) else {
                            continue;
                        };
                        let off = item.get("offset").and_then(|v| v.as_u64()).unwrap_or(0);
                        let sz = item.get("size").and_then(|v| v.as_u64()).unwrap_or(0);
                        entries.insert(
                            p.to_string(),
                            PackedEntry {
                                offset: off,
                                size: sz,
                            },
                        );
                        paths.push(p.to_string());
                    }
                } else {
                    let rows = parse_romfs_index_bin(index_bin.as_deref().unwrap())?;
                    entries.reserve(rows.len());
                    paths.reserve(rows.len());
                    for (p, offset, size) in rows {
                        entries.insert(p.clone(), PackedEntry { offset, size });
                        paths.push(p);
                    }
                }
                let file = File::open(&bin_path)?;
                (
                    BaseStorage::Packed {
                        file,
                        #[cfg(not(unix))]
                        lock: Mutex::new(()),
                        entries,
                    },
                    paths,
                )
            } else if romfs_dir.is_dir() {
                let mut files = BTreeMap::new();
                collect_loose_files(romfs_dir, romfs_dir, &mut files)?;
                if files.is_empty() {
                    return Err(FormatError::Invalid("RomFS directory is empty"));
                }
                let paths: Vec<String> = files.keys().cloned().collect();
                (
                    BaseStorage::Loose {
                        files: files.into_iter().collect(),
                    },
                    paths,
                )
            } else {
                return Err(FormatError::NotFound(romfs_dir.display().to_string()));
            };

        // Scan read-only overlays in order (first = highest priority).
        let mut overlays: HashMap<String, PathBuf> = HashMap::new();
        let mut active_overlays = Vec::new();
        let mut hasher = Sha256::new();

        for ov in overlay_list {
            let mut ov_files = BTreeMap::new();
            if collect_loose_files(&ov.romfs_dir, &ov.romfs_dir, &mut ov_files).is_ok()
                && !ov_files.is_empty()
            {
                active_overlays.push(ov.name.clone());
                hasher.update(ov.name.as_bytes());
                hasher.update(b":");
                hasher.update(ov.priority_kind.as_bytes());
                hasher.update(b":");
                for (rel, abs) in ov_files {
                    if rel == "manifest.tsv" {
                        continue;
                    }
                    if let Ok(meta) = fs::metadata(&abs) {
                        hasher.update(rel.as_bytes());
                        hasher.update(b"=");
                        hasher.update(meta.len().to_le_bytes());
                        hasher.update(b";");
                    }
                    overlays.entry(rel).or_insert(abs);
                }
            }
        }

        let overlay_fingerprint = if active_overlays.is_empty() {
            String::new()
        } else {
            let digest = hasher.finalize();
            digest.iter().map(|b| format!("{b:02x}")).collect()
        };

        // Merge overlay paths into sorted unique index for deterministic `find`.
        if !overlays.is_empty() {
            all_paths.extend(overlays.keys().cloned());
        }
        all_paths.sort();
        all_paths.dedup();

        let mut this = Self {
            base,
            overlays,
            paths: all_paths,
            dicts: Vec::new(),
            overlay_fingerprint,
            active_overlays,
        };
        this.load_dicts();
        Ok(this)
    }

    fn load_dicts(&mut self) {
        if !self.exists("Pack/ZsDic.pack.zs") {
            return;
        }
        let Ok(raw) = self.read_raw("Pack/ZsDic.pack.zs") else {
            return;
        };
        let Ok(sarc_data) = zstd::bulk::decompress(&raw, 64 * 1024 * 1024) else {
            return;
        };
        let Ok(entries) = parse_sarc(&sarc_data) else {
            return;
        };
        let mut names: Vec<_> = entries.keys().cloned().collect();
        names.sort();
        self.dicts = names.into_iter().map(|k| entries[&k].to_vec()).collect();
    }

    /// Check if `path` exists in overlays or base RomFS.
    pub fn exists(&self, path: &str) -> bool {
        if self.overlays.contains_key(path) {
            return true;
        }
        match &self.base {
            BaseStorage::Packed { entries, .. } => entries.contains_key(path),
            BaseStorage::Loose { files } => files.contains_key(path),
        }
    }

    /// Return all paths matching `prefix` and `suffix` (in deterministic sorted order).
    pub fn find(&self, prefix: &str, suffix: &str) -> Vec<&str> {
        self.paths
            .iter()
            .map(String::as_str)
            .filter(|p| p.starts_with(prefix) && p.ends_with(suffix))
            .collect()
    }

    /// Read raw (possibly `.zs`-compressed) bytes for `path`.
    pub fn read_raw(&self, path: &str) -> Result<Vec<u8>, FormatError> {
        if let Some(ov_path) = self.overlays.get(path) {
            return Ok(fs::read(ov_path)?);
        }
        match &self.base {
            BaseStorage::Loose { files } => {
                let p = files
                    .get(path)
                    .ok_or_else(|| FormatError::NotFound(path.to_string()))?;
                Ok(fs::read(p)?)
            }
            BaseStorage::Packed {
                file,
                #[cfg(not(unix))]
                lock,
                entries,
            } => {
                let entry = entries
                    .get(path)
                    .ok_or_else(|| FormatError::NotFound(path.to_string()))?;
                let mut buf = vec![0u8; entry.size as usize];
                #[cfg(unix)]
                {
                    use std::os::unix::fs::FileExt;
                    file.read_exact_at(&mut buf, entry.offset)?;
                }
                #[cfg(not(unix))]
                {
                    use std::io::{Read, Seek, SeekFrom};
                    let _guard = lock.lock().unwrap();
                    let mut f = file;
                    f.seek(SeekFrom::Start(entry.offset))?;
                    f.read_exact(&mut buf)?;
                }
                Ok(buf)
            }
        }
    }

    /// Read and automatically decompress `.zs` files using plain Zstd or `ZsDic` dictionaries.
    pub fn read(&self, path: &str) -> Result<Vec<u8>, FormatError> {
        let raw = self.read_raw(path)?;
        if !path.ends_with(".zs") {
            return Ok(raw);
        }
        // Try frame content size when known; fall back to streaming decoder for unknown sizes.
        if let Ok(plain) = zstd::stream::decode_all(raw.as_slice()) {
            return Ok(plain);
        }
        for dict in &self.dicts {
            if let Ok(mut dec) = zstd::stream::Decoder::with_dictionary(raw.as_slice(), dict) {
                let mut out = Vec::new();
                if std::io::Read::read_to_end(&mut dec, &mut out).is_ok() {
                    return Ok(out);
                }
            }
        }
        Err(FormatError::Decompress(path.to_string()))
    }

    /// SHA-256 hex digest of active mod overlays (`""` if none).
    pub fn overlay_fingerprint(&self) -> &str {
        &self.overlay_fingerprint
    }

    /// Ordered names of active mod overlays (highest priority first).
    pub fn active_overlays(&self) -> &[String] {
        &self.active_overlays
    }
}

fn collect_loose_files(
    root: &Path,
    cur: &Path,
    out: &mut BTreeMap<String, PathBuf>,
) -> Result<(), std::io::Error> {
    for entry in fs::read_dir(cur)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            collect_loose_files(root, &path, out)?;
        } else if path.is_file()
            && let Ok(rel) = path.strip_prefix(root)
        {
            let posix = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            out.insert(posix, path);
        }
    }
    Ok(())
}
