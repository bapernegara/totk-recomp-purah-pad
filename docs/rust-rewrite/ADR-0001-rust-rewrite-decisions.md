# ADR-0001: Keputusan Arsitektur Rewrite Backend Purah Pad ke Rust

* **Status:** Accepted
* **Deciders:** bapernegara, Agent
* **Date:** 2027-01-02

## Context and Problem Statement

`totk-recomp-purah-pad` saat ini menggunakan backend Python (~7.5K LOC) dengan dependensi runtime `.venv` (`pillow`, `zstandard`, `texture2ddecoder`) di Linux. Implementasi tersebut memiliki beberapa keterbatasan: race condition pada pembacaan memori Linux dan file temp on-demand, TCP churn pada control socket, belum mendukung RomFS overlay resmi `totk-pc-recomp`, belum ada guard CSRF/LAN pada endpoint tulis memori, serta beban GIL saat membangun cache aset.

Rewrite ke Rust bertujuan menghasilkan binary tunggal yang cepat, aman secara memori/concurrency, mempertahankan paritas penuh dengan frontend [`web/`](../../web), dan kompatibel dengan standar modding resmi `totk-pc-recomp`.

## Decision Drivers

* **Simplicity First:** struktur proyek minimal, mudah dirawat, tanpa workspace/abstraksi prematur.
* **Kepatuhan Lisensi MIT:** seluruh dependency harus kompatibel dengan lisensi MIT repo.
* **Keamanan Live Memory & Jaringan:** isolasi `unsafe`, validasi ketat sebelum read/write proses game, dan proteksi LAN secara default.
* **Kompatibilitas Ekosistem `totk-pc-recomp`:** menghormati `totk.ini` (`[mods]`, `[companion apps]`), `TOTKRFS1`, `ZsDic`, dan `profile/quicksave/`.
* **Paritas & Risiko Migrasi Rendah:** kode Python tidak dihapus sampai versi Rust terverifikasi in-game.

## Considered Options

### 1. Struktur Package
* **Opsi A (Dipilih):** Single Cargo package (`src/lib.rs` + `src/main.rs`).
* **Opsi B:** Multi-crate Cargo workspace (`purah-core`, `purah-formats`, `purah-memory`, `purah-server`).
  * *Ditolak:* terlalu banyak boilerplate untuk skala ~7.5K LOC.

### 2. Parser Format Nintendo (`SARC`, `BYML`, `MSBT`, `BNTX`, `TOTKRFS1`)
* **Opsi A (Dipilih):** Parser pure-Rust sendiri (MIT).
* **Opsi B:** Menggunakan crate `roead`.
  * *Ditolak:* `roead` berlisensi `GPL-3.0-or-later`, bertentangan dengan lisensi `MIT` repo.

### 3. Dukungan RomFS Overlay `[mods]` & Quicksave
* **Opsi A (Dipilih):** Aktifkan pembacaan read-only overlay `[mods]` dari `totk.ini` secara default (dengan flag `--no-mod-overlays` untuk bypass/uji paritas murni terhadap Python), plus deteksi `profile/quicksave/slot/progress.sav`.
* **Opsi B:** Abaikan overlay dan hanya baca base `romfs/`.
  * *Ditolak:* mod terjemahan (`Mals`), item/shop, atau peta (mis. TKMM) tidak akan tercermin di Purah Pad.

### 4. Keamanan Endpoint Tulis Memori saat `--lan`
* **Opsi A (Dipilih):** Default **read-only** untuk IP non-loopback pada `POST/DELETE /api/game/{pins,stamps}`; izinkan tulis dari LAN hanya dengan flag eksplisit `--lan-allow-writes`. Tetap pasang guard `Origin`/`Sec-Fetch-Site` untuk mencegah CSRF localhost.
* **Opsi B:** Tetap izinkan tulis memori tanpa autentikasi dari seluruh jaringan LAN (perilaku Python).
  * *Ditolak:* berisiko membiarkan perangkat lain di LAN memodifikasi memori proses game tanpa izin.

### 5. Cakupan Platform
* **Opsi A (Dipilih):** Implementasi penuh **Linux** (`process_vm_readv`/`process_vm_writev` + pinned `--launch` PID + persistent control socket `127.0.0.1:7777`), plus abstraksi trait `ProcessMemory` dan modul `src/memory/windows.rs` (compile-checked, siap dilengkapi). Frontend `web/` dan host C++ `mod_native/purah_host.cpp` tidak ditulis ulang.
* **Opsi B:** Implementasi penuh Linux dan Windows sekaligus di satu iterasi.
  * *Ditolak:* tidak dapat diuji langsung di environment Linux ini sehingga berisiko menambah kode Win32 yang belum terverifikasi.

## Decision Outcome

Seluruh **Opsi A** dipilih karena memberikan keseimbangan terbaik antara keamanan, kepatuhan lisensi, kompatibilitas resmi `totk-pc-recomp`, dan kecepatan iterasi di Linux.

### Positive Consequences
* Binary Rust tunggal tanpa `.venv` atau runtime Python di Linux.
* Build cache paralel bebas GIL dengan `rayon` dan broadcast SSE hemat CPU via `watch<Arc<String>>`.
* Perbaikan menyeluruh terhadap race condition, TCP churn control socket, dan eksposur LAN.
* Kompatibel penuh dengan modlist resmi `totk.ini` `[mods]` dan output merge TKMM (`romfslite`).

### Negative Consequences / Trade-offs
* Menulis parser `SARC`/`BYML`/`MSBT`/`BNTX` sendiri memerlukan perhatian ekstra pada edge case & parity test.
* Pengguna yang biasa menaruh pin/stamp dari HP/tablet via `--lan` perlu menambahkan flag `--lan-allow-writes` secara sadar.
* Implementasi penuh Windows (`ReadProcessMemory`/`WriteProcessMemory` & integrasi `purah_host.cpp`) ditunda ke iterasi terpisah yang bisa diuji di Windows.

## Status Update (Pasca-Merge)

* Seluruh fase rewrite telah di-merge ke `fork/main` (PR #1).
* Setelah verifikasi paritas dan uji in-game, backend Python lama di root (`server.py`, `live_memory.py`, `save_reader.py`, `asset_builder.py`, `config.py`, `launcher.py`, `linux_memory.py`, `totk_formats.py`, `requirements.txt`, dan `tests/test_linux_memory.py`) telah dihapus; verifikasi dilakukan secara lokal via [`scripts/check.sh`](../../scripts/check.sh) tanpa GitHub Actions.
* [`src/memory/windows.rs`](../../src/memory/windows.rs) saat ini berupa placeholder stub (`#[cfg(windows)]`) dan belum dikompilasi/diuji karena environment saat ini hanya memasang target `x86_64-unknown-linux-gnu`.
