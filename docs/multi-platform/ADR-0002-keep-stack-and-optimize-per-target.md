# ADR-0002: Pertahankan Stack Saat Ini dan Optimasi per Target Platform

* **Status:** Proposed
* **Deciders:** bapernegara, Agent
* **Date:** 2027-01-02

## Context and Problem Statement

Purah Pad (`totk-recomp-purah-pad`) dipakai pada beberapa target sekaligus: browser lokal di PC (desktop/dual-monitor), perangkat **Android/iOS** melalui LAN, **overlay native** (saat ini `mod_native/purah_host.cpp` berbasis Win32 + WebView2), serta perangkat handheld (Steam Deck / Ayaneo).

Pertanyaan arsitektur yang muncul adalah apakah stack saat ini (**Rust + Axum + SSE + Vanilla JS/HTML Canvas 2D + thin OS overlay host**) perlu diganti ke framework frontend (React/Svelte), shell desktop (Electron/Tauri), atau renderer baru (WebGL/WebGPU), atau cukup dioptimasi secara terarah per target.

## Decision Drivers

* **Simplicity First:** single binary Rust + folder `web/` tanpa build step Node/bundler agar mudah dirakit, di-debug, dan didistribusikan sebagai mod.
* **Footprint & GPU Rendah:** companion mod berjalan bersamaan dengan `totk`, terutama di perangkat single-screen dan handheld.
* **Satu UI untuk Semua Target:** satu codebase [`web/`](../../web) harus berjalan konsisten di browser PC, Android Chrome, iOS Safari, WebView2, dan calon overlay Linux.
* **Daya Tahan di Jaringan LAN & Mobile:** hemat bandwidth/baterai, aman terhadap batasan WebKit/iOS (RAM, `100dvh`, DPR tinggi, tab background), dan graceful di HTTP LAN (non-secure context).
* **Kepatuhan Batasan Fork:** fokus hanya pada `totk-pc-recomp`, tanpa GitHub Actions CI (verifikasi lokal via [`scripts/check.sh`](../../scripts/check.sh)).

## Considered Options

### Option 1: Pertahankan Stack & Optimasi Terarah per Target (Dipilih)
* Mempertahankan `axum 0.8` + `tokio::sync::watch` SSE + Vanilla JS/Canvas 2D + host overlay terpisah per OS.
* Menutup gap nyata di [`web/`](../../web) dan [`src/server/`](../../src/server) (DPR cap, `100dvh`/safe-area, manifest PWA, SSE keepalive `: ping`, backoff & pause saat hidden, LRU tile cache, fallback low-FX, dan caching header).
* *Pro:* diff minimal, risiko regresi rendah, nol dependency baru, performa dan ukuran binary tetap kecil.
* *Con:* [`web/app.js`](../../web/app.js) (~3.7K baris) masih monolitik hingga nanti dipecah ke native ES modules bila diperlukan; overlay native Linux tetap perlu wrapper terpisah.

### Option 2: Migrasi Frontend ke Framework (React / Svelte / Preact)
* *Pro:* struktur komponen dan state management lebih formal jika UI berkembang sangat besar atau banyak kontributor.
* *Con:* menambah toolchain Node/bundler, meningkatkan kompleksitas distribusi mod, tidak menyelesaikan masalah utama mobile/LAN (DPR, `100dvh`, SSE keepalive, batasan HTTP LAN, WebKit RAM).

### Option 3: Ganti Core ke Electron / Tauri
* *Pro:* menyediakan shell desktop lintas OS dengan tray/auto-updater/webview bawaan.
* *Con:* Electron boros RAM/ukuran dan bersaing langsung dengan `totk`; Tauri menambah kompleksitas packaging dan kurang cocok sebagai server headless untuk second-screen LAN di HP/tablet.

### Option 4: Migrasi Renderer Peta ke WebGL / WebGPU
* *Pro:* potensi throughput lebih tinggi untuk puluhan ribu sprite/animasi simultan.
* *Con:* rewrite besar pada [`web/map.js`](../../web/map.js) (~1.75K baris) serta risiko kompatibilitas shader/context-loss di iOS Safari dan WebView lama, padahal bottleneck saat ini berasal dari DPR tidak dibatasi dan cache tile tanpa batas.

## Decision Outcome

Chosen option: **"Option 1: Pertahankan Stack & Optimasi Terarah per Target"**, karena tidak ada masalah fundamental pada Rust/Axum, SSE, maupun Canvas 2D untuk beban kerja Purah Pad. Seluruh masalah nyata yang ditemukan pada PC, Android/iOS, LAN, dan overlay dapat diselesaikan dengan perubahan kecil yang terukur (lihat [PLAN.md](./PLAN.md)).

### Positive Consequences
* Distribusi tetap sederhana (binary Rust tunggal + aset `web/` statis tanpa build JS).
* Penggunaan GPU, baterai, dan RAM turun signifikan di HP DPR tinggi dan handheld.
* Tetap membuka jalan untuk host overlay tipis per OS (Windows WebView2 yang sudah ada, Linux layer-shell/WebKitGTK/Gamescope bila dibutuhkan) tanpa menyentuh core backend/UI.

### Negative Consequences / Trade-offs
* Tidak ada auto-updater/tray bawaan ala aplikasi desktop penuh.
* HTTP LAN tetap bukan *secure context* (API seperti `navigator.wakeLock`, `navigator.clipboard.writeText`, dan Service Worker penuh tidak aktif di `http://<ip-lan>`), sehingga fitur tersebut harus selalu memiliki fallback aman.
* Kode host overlay tetap dipelihara per OS (saat ini hanya Win32/WebView2 di [`mod_native/purah_host.cpp`](../../mod_native/purah_host.cpp)).

## Triggers untuk Meninjau Ulang Keputusan

Tinjau ulang keputusan ini hanya jika salah satu kondisi objektif berikut terpenuhi:

1. **Framework JS:** jumlah kontributor UI bertambah atau kompleksitas state/form melampaui kemampuan modularisasi native ES modules di `web/`.
2. **WebGL / WebGPU:** rendering peta Canvas 2D tetap turun di bawah 60 FPS pada perangkat target **setelah** DPR dibatasi (`<= 2`) dan LRU tile cache aktif.
3. **Tauri / Desktop Shell:** target utama bergeser menjadi aplikasi desktop mandiri untuk pengguna non-teknis yang membutuhkan installer, system tray, dan auto-updater.
4. **HTTPS LAN:** fitur yang mutlak membutuhkan *secure context* (mis. offline Service Worker penuh atau Wake Lock tanpa trik) menjadi kebutuhan wajib di perangkat LAN.
