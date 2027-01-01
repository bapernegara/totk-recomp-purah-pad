# Arsitektur Backend Rust — Purah Pad

Dokumen ini merangkum arsitektur backend Rust `totk-recomp-purah-pad` (paritas terhadap implementasi Python sebelumnya dan kompatibilitas resmi dengan `totk-pc-recomp` / `valentderah/totk-pc-recomp`).

---

## 1. Struktur Project (Single Cargo Package)

Menggunakan satu package Cargo (`purah-pad`) di root repo:

```text
totk-recomp-purah-pad/
├── Cargo.toml
├── Cargo.lock
├── launch-linux.sh             # Launcher Rust-only untuk Linux
├── scripts/
│   └── check.sh                # Verify gate & packaging lokal (--package)
├── docs/rust-rewrite/          # Dokumentasi, arsitektur, dan ADR
├── src/
│   ├── main.rs                 # CLI (clap), tracing, --launch child watcher, graceful shutdown
│   ├── lib.rs                  # Ekspor modul publik untuk integration & parity tests
│   ├── config/
│   │   ├── mod.rs              # Path resolution, totk.ini parser (lang, control, [mods]), save/quicksave
│   │   └── settings.rs         # settings.json atomik, schema ui_prefs & sanitizer ketat
│   ├── formats/
│   │   ├── mod.rs
│   │   ├── mmh3.rs             # MurmurHash3 x86-32 (seed=0)
│   │   ├── sarc.rs             # SARC archive (LE/BE)
│   │   ├── byml.rs             # BYML v2–v7 (termasuk hash nodes 0x20/0x21)
│   │   ├── msbt.rs             # MSBT UTF-16 + strip control tags 0x0E/0x0F
│   │   ├── bntx.rs             # Tegra X1 block-linear deswizzle + ASTC/BC1-7/RGBA8
│   │   └── romfs.rs            # TOTKRFS1 / index.json / loose dir + ZsDic + overlay [mods]
│   ├── assets/
│   │   ├── mod.rs              # Pipeline build_all (rayon), progress status, meta.json v5
│   │   ├── tiles.rs            # Overview & on-demand LOD 0..4, singleflight lock, heightmap .bhtmp
│   │   ├── icons.rs            # 65 map icons + on-demand icons + region/border masks
│   │   ├── map_data.rs         # 29 kategori POI + entities clustering + shops
│   │   ├── quests.rs           # Challenge parser + BoolExp graph export
│   │   └── catalog.rs          # Items, drops, compendium, profiles, recipes, memories, effects
│   ├── save/
│   │   ├── mod.rs              # progress.sav parser, SaveProgressReader, snapshot builder
│   │   ├── boolexp.rs          # 3-valued Kleene VM + evaluasi POI/quest/archive
│   │   └── footprint.rs        # footprint.sav bitfield parser, polyline split, album scanner
│   ├── memory/
│   │   ├── mod.rs              # Trait ProcessMemory, GameDataMgr, Scene/Player, pin/stamp write
│   │   ├── linux.rs            # #[cfg(target_os = "linux")]: /proc, process_vm_readv/writev, pinned PID
│   │   ├── windows.rs          # #[cfg(windows)]: placeholder stub (belum dikompilasi/diuji di Linux)
│   │   └── control_socket.rs   # Persistent TCP 127.0.0.1:<port> (help/pos/state) + reconnect
│   └── server/
│       ├── mod.rs              # Axum router, AppState, background polling loop
│       ├── routes.rs           # 19 endpoint HTTP kompatibel web/*
│       ├── sse.rs              # /api/stream via tokio::sync::watch<Arc<String>>
│       └── security.rs         # Origin/CSRF guard, LAN write guard, headers, body limit
├── tests/
│   ├── phase1_parity.rs        # Parser config/formats & overlay
│   ├── phase2_parity.rs        # Save, BoolExp, footprint & golden parity
│   ├── phase3_parity.rs        # Asset cache & piksel parity
│   ├── phase4_memory.rs        # Port test memori Linux, control socket & safety guards
│   └── phase5_server.rs        # Route HTTP, SSE, CSRF, LAN guard & static gzip
├── mod_native/                 # Aset build proxy Windows legacy (build_proxy.py, purah_host.cpp)
└── web/                        # Frontend existing (tanpa perubahan wajib)
```

---

## 2. Pemilihan Crate (MIT-Compatible)

Sesuai [`Cargo.toml`](../../Cargo.toml):

| Kebutuhan | Crate | Lisensi | Catatan |
| :--- | :--- | :--- | :--- |
| HTTP, SSE, Async | `axum` 0.8, `tokio` 1, `futures-core` 0.3 | MIT / Apache-2.0 | Mengganti `ThreadingHTTPServer`; limit body & timeout bawaan |
| JSON | `serde` 1, `serde_json` 1 | MIT / Apache-2.0 | Kontrak JSON ketat |
| Kompresi | `zstd` 0.14 (`ZsDic` dict), `flate2` 1 | BSD-3-Clause / MIT | Dekompresi `.zs` + pre-compressed gzip `/api/static/*` |
| Tekstur & PNG | `texture2ddecoder` 0.1, `image` 0.25 (`png`) | MIT / Apache-2.0 | Pure-Rust ASTC/BC1-7 decode & encoder PNG |
| Paralelisme CPU | `rayon` 1 | MIT / Apache-2.0 | Ekstraksi paralel aset tanpa GIL |
| CLI & Logging | `clap` 4, `tracing` 0.1, `tracing-subscriber` 0.3 | MIT / Apache-2.0 | Flag CLI + log terstruktur |
| Error & Hashing | `thiserror` 2, `sha2` 0.11 | MIT / Apache-2.0 | Error idiomatik + `GUARD_SHA256_V143` |
| OS FFI | `libc` 0.2 (`cfg(unix)`) | MIT / Apache-2.0 | Wrapper `unsafe` minimal; `windows-sys` belum ditambahkan sampai backend Windows dikerjakan |

> **Catatan lisensi:** `roead` berlisensi `GPL-3.0-or-later`, tidak kompatibel dengan repo berlisensi `MIT`. Implementasi parser pure-Rust sendiri menjaga kompatibilitas lisensi dan paritas perilaku penuh.

---

## 3. Kompatibilitas Ekosistem `totk-pc-recomp`

Berdasarkan verifikasi terhadap instalasi `totk-pc-recomp 0.6.0+934ff4c1` (TotK `1.4.3`, header di `_setup/runtime/`):

1. **Mod & Load Order (`totk.ini` `[mods]`):**
   - Tidak ada `modlist.txt`; konfigurasi memakai `mods_dir` (default `mods/`), `mods_order` (dipisah `|`, **atas menang konflik**), `mods_disabled`.
   - Layout mod yang didukung (probe hingga kedalaman 4): `<mod>/romfs`, `<mod>/romfslite` (TKMM), `<mod>/exefs`, `<mod>/cheats`, dan `atmosphere/contents/0100F2C0115B6000/romfs`.
2. **Hierarki RomFS Layering (read-only):**
   - Prioritas tertinggi ke terendah: **1)** Player `mods/` (sesuai `mods_order`) -> **2)** `TOTK_ROMFS_MODS` (`manifest.tsv`) -> **3)** `romfs-patches*` (`manifest.tsv`) -> **4)** Base `romfs/romfs.bin` (`romfs-index.bin` `TOTKRFS1` atau `index.json`).
   - Diaktifkan default pada versi Rust, dengan flag `--no-mod-overlays` untuk mode parity murni terhadap Python / base RomFS.
   - Sidik jari daftar mod aktif disertakan dalam `cache/meta.json` agar cache otomatis invalidasi saat mod berubah.
3. **Control Socket Resmi (`[companion apps] control = 7777`):**
   - Localhost TCP `127.0.0.1`, read-only, line-based ASCII (maks 512 byte), menolak header HTTP, connection cap terbatas.
   - Mendukung 3 command: `help`, `pos` (`x`, `y`, `z`, `yaw`, `heading`, `place`), `state` (`game`, `recomp`, `frame`, `fps`, `uptime_s`, `world_s`, `in_world`).
   - Klien Rust memakai **koneksi TCP persistent yang di-reuse** dengan reconnect otomatis untuk mencegah `TIME_WAIT` dan connection cap.
   - Telemetri `state` di-poll ringan (throttle 1s saat live, 5s saat error) untuk HUD header, peringatan mismatch versi game/offset (`version_warning`), dan fitur salin/jump koordinat `place` di UI.
4. **Save & Quicksave:**
   - Selain `profile/save/<uid>/slot_XX/progress.sav`, deteksi juga `profile/quicksave/slot/progress.sav` (bila `[input] quicksave = 1` aktif) dan pilih yang terbaru berdasarkan `mtime`. Folder `album/` tetap dirujuk dari `profile/save/<uid>/album/`.
5. **Penempatan Companion App & `ZsDic`:**
   - Purah Pad tidak menempatkan file di dalam `mods/`.
   - Dekompresi `.zs` selalu mendukung kamus dari `Pack/ZsDic.pack.zs` (dengan memperhatikan overlay jika ditimpa mod). Karena akses RomFS read-only, Purah Pad tidak memodifikasi `RESTBL`.

---

## 4. Kontrak HTTP API & SSE (Paritas `web/*`)

Seluruh 19 route berikut harus menjaga kompatibilitas kontrak dengan [`web/app.js`](../../web/app.js) dan [`web/map.js`](../../web/map.js):

| Method | Path | Keterangan |
| :--- | :--- | :--- |
| `GET` | `/api/status` | Status build cache, mode koneksi, versi game, layout live, `telemetry`, `version_warning`, bahasa, save slot, `lan_url` (di-cache, tidak hit UDP tiap request) |
| `GET` | `/api/settings` | `{ lang, lang_setting, lang_source, ui_prefs }` (sanitized) |
| `POST` | `/api/settings` | Update `lang` (trigger rebuild bila berubah) dan/atau `ui_prefs` atomik |
| `GET` | `/api/live` | State live/title/save/offline (pose incl. `yaw`/`place`, HUD, pins, stamps, `trailTail`, `telemetry`, `version_warning`) |
| `GET` | `/api/snapshot` | `/api/live` + `pouch`, `slots`, `abilities`, `sages`, `progress`, `quests`, `archives`, `album` |
| `GET` | `/api/footprint` | `paths` per layer, `deaths`, `count`, `session_trail` |
| `GET` / `POST` | `/api/markers` | Daftar / tambah custom marker (`user_markers.json`, batas maks marker + validasi finite `x`/`z`) |
| `PUT` / `DELETE` | `/api/markers/:id` | Ubah / hapus custom marker |
| `POST` | `/api/game/pins` | Tulis/pindah pin (slot `0..5`) ke memori game |
| `DELETE` | `/api/game/pins/:slot` | Hapus pin (set `Type = Invalid` + bersihkan bit `IsFit`) |
| `POST` | `/api/game/stamps` | Tambah stamp (slot `0..299`) ke memori game |
| `DELETE` | `/api/game/stamps/:slot` | Hapus stamp (set `Type = Invalid`) |
| `POST` | `/api/rebuild` | Force rebuild cache (`202 Accepted`) |
| `POST` | `/api/host/action` | Bridge aksi window/overlay (no-op `{ ok: false, native: false }` bila tanpa host native) |
| `GET` | `/api/stream` | SSE unnamed `data: <json>\n\n`, di-broadcast lewat `tokio::sync::watch<Arc<String>>` (serialize 1× per perubahan, re-emit keepalive 1s) |
| `GET` | `/api/static/{map_data,quests,catalog,entities}` | JSON cache pre-compressed gzip (`Accept-Encoding: gzip`) |
| `GET` | `/api/tile/:layer/:lod/:col/:row.png` | Overview & on-demand PNG tile (LOD `0..4`, col `0..11`, row `0..9`) |
| `GET` | `/api/icon/:kind/:name.png` | Map icon / on-demand item, picturebook, chara PNG |
| `GET` | `/api/mask/:name.png` | Mask & border menara `region_TowerXX` / `border_TowerXX` |
| `GET` | `/api/album/:file.jpg` | Foto album dari `profile/save/<uid>/album/` |
| `GET` | `/` dan `/*` | File statis dari `web/` dengan canonicalization guard |

### State Machine & Polling
- Mode: `live` (game aktif in-world), `title` (proses aktif, belum in-world), `save` (game mati, save tersedia), `offline` (tanpa proses & save).
- Target cadence: `30 Hz` / `60 Hz` (default) / `~250 Hz` (`live_fps = 0`) saat `live`, `5 Hz` saat non-live; heavy refresh (static cache check, save mtime, full snapshot) setiap `1.0s`; deteksi ulang bahasa otomatis setiap `10.0s`.

---

## 5. Keamanan & Bug Python yang Diperbaiki

1. **Isolasi `unsafe`:** Semua `unsafe` dibatasi pada implementasi `ProcessMemory` (`linux.rs` / `windows.rs`). Parsing binary memakai konversi byte aman (`from_le_bytes`) + bounds check eksplisit.
2. **Validasi live memory:** Rentang alamat `[0x10000, 1<<47)`, alignment 8-byte untuk heap pointer, cap `.bss <= 0x2000000` (termasuk jalur NSO0), validasi `is_finite()` sebelum clamp koordinat, torn-snapshot guard (verifikasi ulang `gate` & `entries_ptr`), dan jumlah slot dinamis termasuk `Pouch.SpecialPower.Content.Name`.
3. **Pinning PID `--launch`:** Saat `--launch` dipakai, `LiveMemoryReader` hanya menargetkan PID child tersebut (tidak scan proses `totk` lain).
4. **Pin/stamp write atomicity:** Urutan aman `Pos`/`Layer`/`IsFit` sebelum `Type` pada dual-buffer (`buf0` & `buf1`), plus clear bit `IsFit` saat delete pin.
5. **Keamanan HTTP & LAN:**
   - Cek `Origin` / `Sec-Fetch-Site` untuk mencegah CSRF localhost.
   - Saat `--lan`, endpoint tulis memori (`/api/game/pins`, `/api/game/stamps`) **default hanya diizinkan dari loopback (`127.0.0.1` / `::1`)**; akses tulis dari IP LAN memerlukan flag eksplisit `--lan-allow-writes`.
   - Header `X-Content-Type-Options: nosniff`, body limit `1 MiB`, penolakan `NaN`/`Infinity` pada marker/pin/stamp, batas jumlah custom marker.
6. **Eliminasi race condition:**
   - Tidak ada akses state save / footprint / lang tanpa lock (`Arc<RwLock<...>>`).
   - Singleflight lock per `(kind, name)` + temp file unik untuk dekode on-demand tile/icon (menghilangkan race `.part.png`).
   - Serialisasi SSE 1× via `watch<Arc<String>>` di luar lock state.
   - `get_status()` memakai cached `lan_url` dan `meta.json` (tidak buka socket UDP / baca disk per request).

---

## 6. Strategi Uji Paritas

- **Ordering & Determinism:** Parity test `asset_builder` dijalankan terhadap packed `romfs.bin` + `romfs-index.bin`/`index.json` (urutan deterministik). Pada unpacked `romfs/`, path harus di-sort sebelum pemindaian.
- **Rounding:** Gunakan `f64::round_ties_even()` (banker's rounding) agar identik dengan `round()` Python.
- **JSON:** Bandingkan secara struktural (`meta.json` tanpa `built_at`, `elapsed_s`, dan normalisasi `game_dir`).
- **Citra PNG:** Bandingkan piksel RGBA hasil decode (bukan byte PNG): tiles & `region_Tower*.png` dengan `max delta <= 1`; icons & `border_Tower*.png` dengan dimensi tepat + ambang MAE/PSNR.
- **Save & Footprint:** Terverifikasi **exact structural JSON equality** terhadap output `save_reader.py` lama (golden fixture); test live `phase2_parity` melewati perbandingan otomatis bila `progress.sav` lebih baru daripada golden snapshot.
- **Quirk Python lama yang didokumentasikan/dicocokkan saat paritas:** `_resolve_animal_name` di `asset_builder.py` lama memuat string PT hardcoded untuk `lang="USen"`, dan `catalog.effects` menduplikasi key `*_Name` dengan dan tanpa suffix.
