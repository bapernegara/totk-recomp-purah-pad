# Rewrite Rust — `totk-recomp-purah-pad`

Dokumentasi arsitektur, keputusan teknis, dan panduan penggunaan backend **Rust** (`purah-pad`) di fork `bapernegara/totk-recomp-purah-pad`. Rewrite telah di-merge ke `fork/main` (PR #1) dan backend Python lama di root telah dihapus setelah verifikasi paritas dan in-game.

## Batasan & Aturan Kerja

- **Branch & remote:** Seluruh perubahan hanya di-push ke `fork` (`bapernegara/totk-recomp-purah-pad`). **Jangan** push atau membuka PR ke `origin` (`raseruda/totk-recomp-purah-pad`).
- **Branch yang dilindungi:** **Jangan** sentuh atau hapus `fix/dynamic-pouch-slots` (PR upstream #4).
- **Direktori read-only:** `/mnt/nvme/games/totk` dan `totk-recomp-builder` bersifat **read-only**.
- **Frontend & lisensi:** Frontend [`web/`](../../web) dipertahankan utuh. Proyek tetap berlisensi **MIT** ([`LICENSE`](../../LICENSE)); hindari dependency copyleft (mis. `roead` yang berlisensi `GPL-3.0-or-later`).
- **CI:** Verifikasi dilakukan secara lokal via [`scripts/check.sh`](../../scripts/check.sh) (tanpa GitHub Actions).

## Indeks Dokumentasi

| Dokumen | Isi |
| :--- | :--- |
| [ARCHITECTURE.md](./ARCHITECTURE.md) | Arsitektur target, struktur modul, crate stack, kontrak 19 endpoint HTTP + SSE, kompatibilitas resmi `totk-pc-recomp`, keamanan live memory/LAN, dan bug Python yang diperbaiki. |
| [ADR-0001-rust-rewrite-decisions.md](./ADR-0001-rust-rewrite-decisions.md) | Keputusan arsitektur utama beserta konteks, opsi yang dipertimbangkan, dan konsekuensinya. |

## Alur Pengembangan Agentik

Setiap fase dijalankan berurutan dengan siklus ketat:

1. **Kontrak & fixture dulu:** Kunci perilaku Python saat ini (unit test / golden JSON / sample save) sebelum mengimplementasikan modul Rust.
2. **Implementasi minimal:** Bangun modul sesederhana mungkin sesuai spesifikasi; hindari abstraksi spekulatif.
3. **Verify gate otomatis (lokal):** Wajib lulus sebelum merge/rilis — cukup jalankan `./scripts/check.sh` yang menjalankan:
   - `bash -n launch-linux.sh scripts/check.sh`
   - `cargo fmt --check`
   - `cargo clippy --all-targets -- -D warnings`
   - `cargo test --release` (unit + integration + parity tests; test golden save/aset dilewati otomatis bila mtime file live lebih baru atau aset tidak tersedia)
   - `cargo build --release`
4. **Commit kecil & terfokus** pada remote `fork`.
5. **Konfirmasi akhir manual:** Verifikasi in-game oleh pemilik repo *(sudah selesai; backend Python lama di root telah dihapus)*.

## Peta Fase & Status

| Fase | Lingkup | Kriteria Selesai (Exit Gate) | Status |
| :--- | :--- | :--- | :--- |
| **Docs** | Dokumentasi rencana, arsitektur, dan ADR-0001. | Review & persetujuan dokumentasi. | **Selesai** |
| **Fase 0** | Scaffolding `Cargo.toml`, `src/lib.rs`, `src/main.rs`, serta capture golden output Python (di direktori scratch, tidak di-commit). | `cargo check`, `clippy`, `test` berjalan; baseline Python 15/15 OK. | **Selesai** |
| **Fase 1** | `src/config/` (`totk.ini`, bahasa, `settings.json`, save/quicksave) & `src/formats/` (`mmh3`, `SARC`, `BYML`, `MSBT`, `BNTX`, `Romfs` + `ZsDic` + overlay `[mods]`). | Parity test parser terhadap aset `/mnt/nvme/games/totk` (BNTX `max delta <= 1`). | **Selesai** |
| **Fase 2** | `src/save/` (`progress.sav`, `footprint.sav`, `album/`, Kleene 3-valued `BoolExp` VM, evaluasi POI/quest/archive, dynamic pouch slots). | Exact structural JSON equality vs `save_reader.py` + test edge case (`round_ties_even`, NaN/Inf, sign-magnitude, warp split). | **Selesai** |
| **Fase 3** | `src/assets/` (`CACHE_VERSION=5`, overview & on-demand tiles, icons, masks, `map_data`, `entities`, `quests`, `catalog`, heightmap `.bhtmp`) dengan `rayon`. | Diff struktural seluruh JSON cache vs Python; toleransi piksel tiles/masks `delta <= 1`, icons/borders PSNR/MAE; benchmark build. | **Selesai (2.50s vs 14.86s)** |
| **Fase 4** | `src/memory/` (trait `ProcessMemory`, `linux.rs` `process_vm_readv/writev` + pinned `--launch` PID, `control_socket.rs` persistent TCP, `GameDataMgr` + `.bss` scanner + `GUARD_SHA256_V143`, stub `windows.rs`). | Port 15/15 test `tests/test_linux_memory.py` + test reconnect control socket, torn-snapshot guard, finite/bounds write guard, `SpecialPower` dinamis. | **Selesai** |
| **Fase 5** | `src/server/` (`axum`, 19 route HTTP, SSE `watch`, state machine `live`/`title`/`save`/`offline`, polling adaptif, anti-CSRF & LAN write guard, CLI `clap`, `--launch`). | Integration test 19 endpoint & SSE + smoke test UI `web/` dengan cache & save asli. | **Selesai** |
| **Fase 6** | Integrasi `launch-linux.sh` (Rust-only), panduan build/run Rust, fix SSE `send_replace()`, filter `trailTail` `(0,0)`, skrip cek & packaging lokal (`scripts/check.sh`), merge PR #1 ke `fork/main`, dan pembersihan backend Python. | `scripts/check.sh --package` lulus; verifikasi live in-game read/write selesai; backend Python dihapus. | **Selesai** |

## Build & Jalankan Versi Rust (Linux)

```bash
# Build release binary
cargo build --release

# Jalankan lewat launch-linux.sh
./launch-linux.sh /mnt/nvme/games/totk

# Cek kualitas, tes, build, dan buat paket rilis lokal (dist/purah-pad-linux-x86_64.tar.gz)
./scripts/check.sh --package

# Flag tambahan yang didukung binary Rust:
#   --port <PORT>          Port HTTP lokal (default: 8765)
#   --lan                  Bind 0.0.0.0 untuk akses HP/tablet di LAN
#   --lan-allow-writes     Izinkan tulis pin/stamp dari IP LAN non-loopback
#   --launch               Spawn totk sebagai child process (ptrace_scope=1)
#   --rebuild              Paksa rebuild cache RomFS saat startup
#   --no-mod-overlays      Abaikan overlay [mods] di totk.ini (base RomFS saja)
```

> Backend Python lama di root (`server.py`, `live_memory.py`, dll.) dan `tests/test_linux_memory.py` sudah dihapus setelah verifikasi in-game. Skrip build proxy Windows [`mod_native/build_proxy.py`](../../mod_native/build_proxy.py) dan `mod_native/purah_host.cpp` tetap dipertahankan.
