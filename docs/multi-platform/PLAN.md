# Rencana Optimasi Multi-Platform (PC, Android/iOS, Overlay & Edge Cases)

Rencana implementasi bertahap untuk menindaklanjuti [ADR-0002](./ADR-0002-keep-stack-and-optimize-per-target.md) tanpa mengganti stack inti (**Rust/Axum + SSE + Vanilla JS/Canvas 2D**).

## 1. Baseline Terverifikasi Saat Ini

Temuan langsung dari codebase pada commit `ae580b0`:

| Area | Status Saat Ini | Lokasi | Dampak |
| :--- | :--- | :--- | :--- |
| **DPR Canvas** | `window.devicePixelRatio \|\| 1` (tanpa batas atas) pada canvas utama & 2 canvas offscreen mini-map (`_miniRevealCanvas`, `_miniMaskCanvas`). | [web/map.js](../../web/map.js#L377), [web/map.js](../../web/map.js#L509) | Di HP DPR 3x–4x mengalokasikan 9x–16x piksel → boros GPU/baterai & rawan tab reload di iOS. |
| **Viewport & Safe Area** | Belum ada `viewport-fit=cover`, `theme-color`, `apple-mobile-web-app-capable`, atau `env(safe-area-inset-*)`. | [web/index.html](../../web/index.html#L5), [web/style.css](../../web/style.css) | Konten tepi berpotensi tertutup notch/Dynamic Island/gesture bar. |
| **Tinggi Layar Mobile** | Masih memakai `100vh` (bukan `100dvh`). | [web/style.css](../../web/style.css#L153), [web/style.css](../../web/style.css#L1576) | Bagian bawah UI terpotong/melompat saat address bar Android/iOS muncul-hilang. |
| **Overscroll Mobile** | Belum ada `overscroll-behavior: none` pada shell/body. | [web/style.css](../../web/style.css) | Gestur pan peta mudah memicu pull-to-refresh / rubber-band iOS. |
| **PWA / Favicon** | Belum ada `manifest.webmanifest`; `get_web_static` belum memetakan MIME `.webmanifest` (jatuh ke `application/octet-stream`); `web/index.html` mereferensikan `/purah.ico` yang tidak ada di `web/`. | [web/index.html](../../web/index.html#L7), [src/server/routes.rs](../../src/server/routes.rs#L771-L781) | 404 favicon & pengalaman "Add to Home Screen" belum rapi. |
| **SSE Keepalive** | `KEEPALIVE_INTERVAL = 1s` selalu mengirim **full live JSON payload** walau data tidak berubah. | [src/server/sse.rs](../../src/server/sse.rs#L17-L76) | Trafik Wi-Fi & wakeup CPU/baterai HP berlebih saat game diam/pause. |
| **Siklus Hidup SSE di Client** | `connectStream()` selalu terbuka (tidak pause saat `document.hidden`) dengan reconnect flat `1500ms`. | [web/app.js](../../web/app.js#L2713-L2731) | Reconnect loop saat HP lock screen / server restart. |
| **LRU Cache Tile di Browser** | `this.tileCache = new Map()` tanpa batas/eviction. | [web/map.js](../../web/map.js#L115), [web/map.js](../../web/map.js#L734-L746) | WebKit iOS agresif mematikan tab jika memori gambar membengkak saat eksplorasi panjang. |
| **Header Cache Tile/Icon** | `get_tile` dan `get_icon` sudah memakai `public, max-age=86400`, namun tanpa `ETag`/`immutable`. | [src/server/routes.rs](../../src/server/routes.rs#L655-L700) | Cukup baik; opsional ditingkatkan bila revisi cache ikut di-versioning. |
| **Fallback Clipboard** | `navigator.clipboard.writeText` **sudah** punya fallback `document.execCommand("copy")`. | [web/app.js](../../web/app.js#L1289-L1302) | Aman di HTTP LAN; cukup diverifikasi saat uji manual. |
| **Efek Blur (`backdrop-filter`)** | Dipakai di beberapa elemen HUD/modal/toolbar tanpa fallback `prefers-reduced-transparency`. | [web/style.css](../../web/style.css#L370) | Bisa berat di iGPU, WebView lama, dan handheld saat `totk` membebani GPU. |
| **Overlay Native** | Win32 + WebView2 saja; belum ada host Linux. | [mod_native/purah_host.cpp](../../mod_native/purah_host.cpp) | Di Linux pengguna memakai browser lokal / second-screen LAN. |

> **Catatan yang sudah selesai (commit `ae580b0`):** `ETag`/`304` + `gzip` pada `/api/snapshot`, `/api/static/{name}`, dan `web/*` (`web_cache`), eliminasi deep-clone saat `poll_tick`, pause `refreshSnapshot` & HUD `requestAnimationFrame` saat hidden/idle.

---

## 2. Rencana Implementasi Bertahap

### Fase 1 — Mobile/iOS & Canvas Essentials *(Selesai)*
**Target file:** `web/map.js`, `web/index.html`, `web/style.css`, `web/manifest.webmanifest`, `src/server/routes.rs`

- [x] **Cap DPR `<= 2`** di `web/map.js` (kedua lokasi canvas utama dan `renderMiniMap`).
- [x] **Perbarui `<head>` di `web/index.html`:**
  - `viewport-fit=cover` pada `<meta name="viewport">`.
  - `<meta name="theme-color">`, `<meta name="mobile-web-app-capable">`, `<meta name="apple-mobile-web-app-capable">`, dan `<link rel="manifest" href="/manifest.webmanifest">`.
  - Ikon inline SVG favicon (mengganti `/purah.ico` yang tidak ada di `web/`).
- [x] **Tambah `web/manifest.webmanifest`** (display `standalone`, warna tema gelap Purah Pad, ikon inline SVG) dan **tambahkan MIME `"webmanifest" => ("application/manifest+json; charset=utf-8", true)`** di `get_web_static` ([src/server/routes.rs](../../src/server/routes.rs#L771-L781)).
- [x] **Perbaiki CSS mobile di `web/style.css`:**
  - Gunakan `100vh` diikuti fallback modern `100dvh` pada `#app-main` (desktop & mobile) dan bottom-sheet `max-height: 54dvh`.
  - Terapkan `env(safe-area-inset-top/right/bottom/left)` pada `#top-bar`, `#app-main`, dan mobile `.map-detail`/`.nearby-drawer`.
  - Tambahkan `overscroll-behavior: none` pada `html, body, #purah-shell`.
- [x] Bump query cache-bust (`?v=14`) di `web/index.html` untuk aset yang diubah.

**Exit Gate Fase 1:** `node --check web/map.js web/app.js`, `./scripts/check.sh` lulus, dan tampilan tidak terpotong di viewport mobile/landscape/notch (Chrome DevTools & HP nyata bila tersedia).

---

### Fase 2 — Efisiensi SSE & Siklus Hidup Tab *(Selesai)*
**Target file:** `src/server/sse.rs`, `web/app.js`, `tests/phase5_server.rs`

- [x] **SSE keepalive ringan di `src/server/sse.rs`:** kirim `Event::default().comment("ping")` setiap 15 detik saat idle (bukan full JSON payload tiap 1 detik); tetap kirim payload penuh segera saat `rx.changed()` dan sekali saat koneksi awal (`sent_initial`).
- [x] **Pause & backoff `EventSource` di `web/app.js`:**
  - Tutup koneksi SSE ketika `document.hidden === true` (tunda 5 detik agar pindah tab cepat tidak memicu reconnect) dan sambungkan ulang segera pada `visibilitychange`.
  - Exponential backoff sederhana pada `onerror` (`1s → 2s → 4s → 8s → max 15s`, reset ke `0` saat `onopen`/`onmessage`).
- [x] **Tambahkan tes SSE (`src/server/sse.rs`) dan `.webmanifest` (`tests/phase5_server.rs`)** untuk memastikan koneksi awal menerima frame JSON, keepalive hanya mengirim comment `ping`, dan manifest disajikan sebagai `application/manifest+json`.

**Exit Gate Fase 2:** `./scripts/check.sh` lulus; pada browser idle/hidden tidak ada reconnect loop atau pengiriman full payload berulang tiap 1 detik.

---

### Fase 3 — Edge Cases Memori, HTTP LAN & Low-FX *(Selesai secara kode; tinggal uji manual HP/LAN)*
**Target file:** `web/map.js`, `web/style.css`, `web/app.js`, `src/server/routes.rs` *(opsional)*

- [x] **LRU cache terbatas untuk `tileCache`** di `web/map.js` (`maxTileCache = 320`, refresh urutan saat hit, hapus entri tertua dan kosongkan `onload`/`onerror`/`img.src` saat eviction agar WebKit iOS melepas buffer bitmap).
- [x] **Mode Low-FX untuk `backdrop-filter`:** tambahkan `@media (prefers-reduced-transparency: reduce)` di `web/style.css` untuk mematikan blur dan memakai background solid `var(--bg-elev)`.
- [x] **Audit API *secure context* di HTTP LAN:**
  - Fallback copy `#hud-coords` (`document.execCommand("copy")`) sudah tersedia di [web/app.js](../../web/app.js#L1289-L1302); tidak ditemukan pemakaian `navigator.wakeLock` atau Service Worker tanpa guard.
- [ ] *(Opsional)* **Header cache aset `/api/tile` & `/api/icon`:** tambahkan query versi cache (`CACHE_VERSION`) atau `ETag` jika perlu `immutable`; selama masih `max-age=86400`, hindari memaksa browser cache file yang bisa berubah saat rebuild bahasa/overlay.

**Exit Gate Fase 3:** Memory tab Safari/Chrome stabil setelah pan/zoom panjang melintasi 3 layer (`sky`, `surface`, `depths`); tidak ada console error di akses `http://<ip-lan>`.

---

### Fase 4 — Opsional / Jangka Panjang *(Hanya Bila Dibutuhkan)*

- [ ] **Modularisasi `web/app.js` tanpa bundler:** pecah menjadi native ES modules (`type="module"`) berdasarkan domain (HUD, inventory, quests, archives, catalog, overlay editor) bila file makin sulit dirawat.
- [ ] **Overlay Native Linux (terpisah dari binary core):** wrapper tipis berbasis Wayland layer-shell / WebKitGTK / Gamescope yang hanya membuka `http://127.0.0.1:<port>` — tidak menambah dependency GUI ke `purah-pad`.
- [ ] **Backend memori Windows:** lengkapi stub `src/memory/windows.rs` (trait `ProcessMemory` sudah tersedia).
- [ ] **DOM diffing ringan** pada tab Inventory/Quests/Archives jika profil performa menunjukkan jank saat refresh snapshot.

---

## 3. Matriks Edge Case & Mitigasi

| Target / Kondisi | Edge Case Utama | Mitigasi |
| :--- | :--- | :--- |
| **PC (Chromium/Firefox)** | Tab di background, multi-monitor | Pause polling/SSE saat hidden; cache ETag/304 & gzip sudah aktif (`ae580b0`). |
| **Android Chrome (LAN)** | Address bar dinamis, pull-to-refresh, layar mati | `100dvh`, `overscroll-behavior: none`, manifest standalone, pause/backoff SSE. |
| **iOS Safari (LAN)** | DPR 3x, notch/Dynamic Island, kill tab karena RAM tinggi | Cap DPR `<= 2`, `viewport-fit=cover` + `safe-area-inset-*`, LRU `tileCache`. |
| **HTTP LAN (non-HTTPS)** | `clipboard.writeText`, `wakeLock`, Service Worker diblokir | `execCommand("copy")` fallback sudah ada; feature-detect + `isSecureContext` untuk API baru. |
| **Win32 WebView2 / Handheld** | GPU contention dengan `totk` | Fallback `prefers-reduced-transparency` untuk `backdrop-filter`, HUD `rAF` sudah gated (`ae580b0`). |
| **Gamepad API** | Perbedaan mapping tombol di Firefox/iOS Safari | Dokumentasikan dukungan terbaik (Chromium) & pastikan UI tetap 100% usable via touch/mouse. |

---

## 4. Verifikasi & Batasan

- **Verifikasi otomatis lokal (tanpa GitHub Actions):**
  ```bash
  node --check web/app.js web/map.js
  CARGO_TARGET_DIR=/mnt/nvme/cache/cargo-target ./scripts/check.sh
  ```
- **Smoke test manual setelah Fase 1–3:**
  1. PC Chromium & Firefox: pan/zoom peta, switch tab/layer, idle/hidden tab tidak banjir trafik SSE.
  2. HP Android/iOS via `--lan`: buka `http://<ip-lan>:<port>`, cek layout portrait/landscape, safe-area, copy koordinat, dan perilaku saat lock/unlock layar.
  3. Tes `tests/phase5_server.rs` tetap memakai `pinned_pid: Some(0)` agar tidak menyentuh proses `totk` live.
- **Batasan tetap:** semua perubahan hanya di remote `fork`; jangan sentuh `origin`, `fix/dynamic-pouch-slots`, `/mnt/nvme/games/totk`, atau `totk-recomp-builder`.
