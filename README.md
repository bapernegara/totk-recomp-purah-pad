# Purah Pad — Second Screen Mod for Tears of the Kingdom PC Recomp

> **Fork Notice (`bapernegara/totk-recomp-purah-pad`):** This fork's backend has been rewritten from Python to **Rust** (`purah-pad`, Linux companion server), and the legacy Python backend (`server.py`, `save_reader.py`, `requirements.txt`, etc.) has been removed after parity and in-game verification. See [docs/rust-rewrite/README.md](docs/rust-rewrite/README.md) for current architecture and Linux usage. The Windows standalone (`winmm.dll` + embedded `python312.dll`) descriptions below reflect the upstream `raseruda/totk-recomp-purah-pad` releases; `Iniciar Purah Pad.bat`, `Instalar Mod na Pasta do Jogo.bat`, and `mod_native/` remain in this repo as legacy Windows artifacts.

Interactive real-time second-screen (or mobile/LAN) companion mod for **The Legend of Zelda: Tears of the Kingdom** running on **totk-pc-recomp** (`valentderah/totk-pc-recomp`).

**Standalone Release — NO Python or external dependencies required!**  
Simply extract `winmm.dll` and the `PurahPad/` folder into your TotK Recomp installation folder and launch the game (`totk.exe`). Purah Pad starts automatically on **Monitor 2**, extracts maps, icons, quests, items, and dialogue texts locally from your own game files (`romfs/`) **matching your configured game language**, and syncs live with game memory and your active save slot.

---

## Automatic Game Language Sync / Sincronização Automática de Idioma

**English:**  
Purah Pad automatically follows your game's configured language — you do **not** need to configure anything manually after installation:
- **Detection order (matches TotK Recomp):** `TOTK_LANG` / `TOTK_LOCALE` env var → `totk.ini` (`lang` / `locale` under `[language]`) → `totk-install.json` → Windows system locale → `USen` fallback.
- **All 15 official TotK RomFS languages supported:** `USen` (English US), `EUen` (English EU), `USpt` (Português Brasil), `USes` (Español Latino), `EUes` (Español España), `USfr` (Français CA), `EUfr` (Français FR), `EUde` (Deutsch), `EUit` (Italiano), `EUnl` (Nederlands), `EUru` (Русский), `JPja` (日本語), `KRko` (한국어), `CNzh` (简体中文), and `TWzh` (繁體中文).
- **Both data & UI adapt automatically:** Item names, descriptions, shop inventories, currencies, quests, locations, Korok puzzles, monsters/animals/plants, and Compendium entries are extracted directly from your game's matching `Mals/<Code>` RomFS archive, while the interface automatically mirrors your language (full UI translations for English & Portuguese, plus localized navigation/tabs/layers/settings for all other supported languages).
- **Live reload & manual override:** If you change `lang` in `totk.ini` while playing, Purah Pad detects it automatically and rebuilds the cache; you can also override the language anytime via **⚙ Settings → Language**.

**Português (Brasil):**  
O mod já inclui o **runtime oficial do Python 3.12 embutido de forma 100% standalone (não precisa instalar Python nem nenhuma biblioteca externa!)** e **acompanha automaticamente o idioma do seu jogo**:
- **Ordem de detecção automática:** variável `TOTK_LANG` / `TOTK_LOCALE` → arquivo `totk.ini` (`lang` / `locale` em `[language]`) → `totk-install.json` → idioma do Windows → padrão `USen`.
- **Suporte aos 15 idiomas oficiais do RomFS do TotK:** `USpt`, `USen`, `EUen`, `USes`, `EUes`, `USfr`, `EUfr`, `EUde`, `EUit`, `EUnl`, `EUru`, `JPja`, `KRko`, `CNzh` e `TWzh`.
- **Textos do jogo e interface sincronizados:** Santuários, itens, lojas, moedas, missões, locais, monstros, animais, plantas e Enciclopédia são extraídos diretamente do arquivo de idioma oficial (`Mals/<Idioma>`) do seu próprio jogo, e toda a interface web acompanha o idioma detectado.
- **Troca automática ou manual:** Alterando `lang` no `totk.ini`, o Purah Pad detecta e reconstrói o cache no novo idioma; se preferir escolher outro idioma manualmente, basta abrir **⚙ Configurações → Idioma**.

---

## Features / Principais Recursos

- **Zero-Setup Auto-Start (`winmm.dll` + embedded official `python312.dll`)**: `winmm.dll` loads the official Python Software Foundation–signed `python312.dll` runtime directly in-process with open readable `.py` scripts — zero `.exe` files, zero PyInstaller wrappers, and zero external Python installation needed. Drop `winmm.dll` and `PurahPad/` next to `totk.exe`, and opening the game automatically launches Purah Pad borderless on Monitor 2 and closes cleanly when you exit.
- **Universal Multi-Version Support (`v1.0.0` – `v1.4.3`, including `v1.2.1`)**: Dynamically reads both `index.json` / `romfs-index.bin` (`TOTKRFS1`) and unpacked `romfs/` folders, auto-selects the highest `Product.<N>` tables in your RomFS dump (falling back cleanly to English on `< v1.4.0` releases where Portuguese was not yet present in RomFS), and automatically discovers live memory singletons in `.bss` across all TotK versions supported by `totk-pc-recomp`.
- **Real-Time Interactive Map (Sky, Surface, Depths)**:
  - **Auto-Layer** tracking Link's vertical coordinate + smooth **Follow Link** tracking.
  - **3 Map Modes**: **Spoiler-Free** (only discovered regions/markers), **Assist / Radar** (`50 m – 1000 m`, default `200 m` reveal circle around Link), and **Completionist** (everything across Hyrule).
  - **Revealed Map Only (Fog of War)** & **Hide Completed** toggles.
  - **Nearby Radar Sidebar (`📡 Nearby` / `Por Perto`)**: Live drawer sorted by relevance and distance around Link across quests, towers, shrines, shops, chests, quest NPCs, monsters, animals, and plants.
  - **Bidirectional Pins & Stamps**: View, place, move, or remove in-game colored pins and stamps directly from your second screen, plus save custom browser notes.
  - **Shop Inventories & Quest NPC Badges**: Click any shop (including Bargainer Statues and Crystal Refineries) to inspect all items for sale with prices and currencies. NPCs with available side quests display a golden quest icon and link straight to the Adventure Log.
- **Complete Item Catalog / Wiki**: Browse weapons, bows, arrows, shields, armor, materials, recipes, Zonai devices, and key items showing **where to obtain** each item (shops, chests, Zonai dispensers, world gathering, monster drops, and Compendium regions) with **Show on Map** buttons.
- **Inventory, Quest Journal & Archives**: Live pouch & sage vows viewer, fused materials/bonuses, Quest Journal with steps & waypoints, Hyrule Compendium, Character Profiles, Recipes, Memories, and Photo Album lightbox.
- **Persistent User Settings (`v1.2.2+`)**: All last-used settings (Map Mode, Radar radius, Fog of War, Hide Completed, active map layers/filters, camera position/zoom, Living World toggles, Nearby drawer state, and active tab filters) are automatically saved to `PurahPad\data\settings.json` (plus `localStorage`) and restored cleanly across game restarts.
- **Mobile / Tablet Access (`--lan`)**: While `totk.exe` is running, open `PurahPad\Iniciar Purah Pad.bat` to bring back the window (or run `PurahPad\Iniciar Purah Pad.bat --lan` with local Python installed for Wi-Fi access).
- **Full Technical & Adaptation Docs**: See [ARCHITECTURE_BLUEPRINT.md](ARCHITECTURE_BLUEPRINT.md) for a complete record of every feature, module, and blueprint for adapting this architecture to other open-world PC games.

### Public Beta (`v2.0.0-beta.2`) — Native Window, Fullscreen Overlay, Gamepad Split & Heading-Up Mini-Map
> **`v1.2.3` remains the recommended Stable release.** Download `v2.0.0-beta.2` from **Pre-releases** (GitHub) or **Optional Files** (Nexus Mods) to test:
- **Native Frameless TotK Window (`purah_host.dll` + WebView2)** with custom Purah Eye taskbar icon (`purah.ico`) and automatic 1/2-screen detection (`>=2` monitors → borderless fullscreen on the other monitor; `1` monitor → overlay starting closed with a shortcut tip toast).
- **Fullscreen Vulkan & Zero-Darkening HUD**: OS-level `SetWindowRgn` clipping + `DisallowDirectFlip` + Alt+Tab auto-hide guard so passive widgets never darken the game or leak onto other apps.
- **In-Process `SDL3.dll` Controller Isolation**: Mutes controller input in `totk.exe` while Purah Pad is active.
- **Dedicated Stick Split & `R3` Pins**: **Left Stick / D-Pad** navigate menus only; **Right Stick** pans the map even while a menu control is focused; **`R3`** places a Pin / Stamp / Note at the crosshair; **`LT`/`RT`** zoom smoothly.
- **Resizable All Widgets in Overlay Edit Mode**: Drag and resize **all 4 widgets** (Main Panel, Mini-Map, Coords & Radar HUD, Startup Tip) with mouse, touch, or controller (`LB/RB` select · `A` grab · `L-Stick` move · `R-Stick/LT/RT` resize).
- **Mini-Map Rotation (Heading-Up) & Zoom Controls**: Full-detail Mini-Map with toggleable Heading-Up rotation (upright icons + orbiting `N` compass badge) and adjustable zoom slider/`−`/`+`/scroll wheel.
- **Per-Widget Keyboard & Controller Shortcuts**: Record custom keyboard keys **and** controller button combos (with clear/disable buttons) independently for **Main Overlay** (`F9` / `LB+Back`), **Mini-Map HUD** (`F10` / `LB+DPadUp`), **Coords & Radar HUD** (`F8` / `LB+DPadDown`), and **Side Panel** (`F7` / `LB+DPadRight`).
- **Smooth High-FPS Tracking & Handheld Touch**: `30` / `60` / `Unlocked` FPS Link interpolation, slide-over sidebar, bottom-sheet drawers, pinch-to-zoom, and 480ms long-press markers.

---

## Installation / Instalação

### Requirements / Pré-requisitos
- **The Legend of Zelda: Tears of the Kingdom — PC Recomp** (`v1.0.0` through `v1.4.3`, including `v1.2.1`) with `romfs/` game files present in the game folder.
- **No Python installation required** (the official PSF-signed `python312.dll` embedded runtime and required modules are bundled inside `PurahPad\python\`, alongside open readable `.py` scripts).
- **Microsoft Edge**, **Google Chrome**, **Brave**, or **Vivaldi** (uses App Mode for the dedicated second-screen window; falls back to your default browser if none are installed).

### Setup Steps / Passo a passo
1. Download `PurahPad_TotK_Recomp_v1.2.3.zip` from [Releases](../../releases).
2. Extract **`winmm.dll`** and the entire **`PurahPad/`** folder into your TotK Recomp installation folder (right next to `totk.exe` and `romfs/`).
3. Launch the game normally (`totk.exe`):
   - On first launch, Purah Pad automatically detects your game language and builds the local cache of map tiles, icons, quests, and items (~15–25 seconds).
   - Every launch afterwards opens instantly on Monitor 2.
4. *(Optional)* If you closed the Purah Pad window while playing, double-click `PurahPad\Iniciar Purah Pad.bat` to reopen it cleanly without restarting the game.
   - Troubleshooting logs are written to `PurahPad\data\purah_pad.log`.

### Linux Companion Server
On Linux/POSIX, Purah Pad runs as a standalone Rust companion server (`purah-pad`) and spawns `totk` automatically when using `--launch` (full live read/write via `process_vm_readv`/`process_vm_writev` under default `ptrace_scope=1`, no root required). It also supports fallback to TotK Recomp's control socket (`control = 7777` in `totk.ini`, or the `TOTK_CONTROL` env var).

**Build & Quick Start:**
```bash
cargo build --release
./launch-linux.sh /path/to/totk
```
- `launch-linux.sh` locates `./purah-pad` or `${CARGO_TARGET_DIR:-./target}/release/purah-pad` and launches it with `--launch --lan --game-dir`.
- If you place this folder inside your game directory (e.g. `/path/to/totk/PurahPad/`), you can run `./launch-linux.sh` with no arguments (auto-detects `../totk`).
- You can also set `TOTK_GAME_DIR=/path/to/totk` or pass extra flags (`--port`, `--lan-allow-writes`, `--rebuild`, `--no-mod-overlays`).
- Supports `totk.ini` `[mods]` RomFS overlays (disable with `--no-mod-overlays`), `profile/quicksave/`, persistent control socket telemetry (`fps`, `world_s`, `game`/`recomp` version-mismatch warning, one-click `place` coordinate copy & search jump), and LAN read-only memory protection (opt in with `--lan-allow-writes`). See [docs/rust-rewrite/README.md](docs/rust-rewrite/README.md) for architecture and details.
- Local verification & packaging: `./scripts/check.sh` (add `--package` to build `dist/purah-pad-linux-x86_64.tar.gz`).

**Current Linux limitations:** When attaching to an already-running `totk` with default `ptrace_scope=1`, Purah Pad falls back automatically to the read-only control socket (live pose + save HUD/inventory; pin/stamp writes require `--launch`). The native `winmm.dll` / WebView2 overlay remains Windows-only.

---

## Building from Source / Compilando a partir do Código-Fonte

### Rust Backend (Current Fork — Linux)
- **Rust toolchain** (`edition 2024`, MSRV `1.88+`, `clippy`, `rustfmt`)
- Run all local checks (`bash -n`, `fmt`, `clippy`, `test --release`, `build --release`):
  ```bash
  ./scripts/check.sh
  ```
- Build release binary only:
  ```bash
  cargo build --release
  ```
- Create a local tarball at `dist/purah-pad-linux-x86_64.tar.gz`:
  ```bash
  ./scripts/check.sh --package
  ```

### Legacy Windows Proxy Artifacts
The upstream `winmm.dll` + embedded `python312.dll` build script (`mod_native/build_proxy.py`) and `mod_native/purah_host.cpp` are retained as legacy Windows reference files. Because the root Python backend scripts and `requirements.txt` have been removed on this fork, `mod_native/build_proxy.py` cannot be run as-is without restoring those files or porting the Windows host to the Rust binary.

---

## Legal Disclaimer / Aviso Legal

This project **does not contain or redistribute** any copyrighted assets, textures, models, audio, or game data from *The Legend of Zelda: Tears of the Kingdom* / Nintendo. All maps, icons, and localized texts are extracted locally at runtime from the user's own legitimate copy of the game.

---

## License

Released under the [MIT License](LICENSE).
