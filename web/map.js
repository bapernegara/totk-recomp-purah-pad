/* Renderizador de mapa em Canvas 60 FPS para o Purah Pad (3 camadas, multi-LOD, marcadores e Caminho do Herói). */
window.PurahMap = (function () {
  "use strict";

  const WORLD_X_MIN = -6000;
  const WORLD_X_MAX = 6000;
  const WORLD_Z_MIN = -5000;
  const WORLD_Z_MAX = 5000;
  const TILE_WORLD = 1000;
  const COLS = 12;
  const ROWS = 10;

  const CATEGORY_META = [
    { key: "skyview_towers", label: "Torres Panorâmicas", icon: "tower", color: "#37e0c2", defaultOn: true, noHideCompleted: true },
    { key: "shrines", label: "Santuários", icon: "shrine", color: "#3fe0c5", defaultOn: true },
    { key: "lightroots", label: "Raízes Luminosas", icon: "lightroot", color: "#ff9b42", defaultOn: true },
    { key: "shops", label: "Lojas e Serviços", icon: "shop_armor", color: "#f5c242", defaultOn: true, noDim: true, noHideCompleted: true },
    { key: "stables", label: "Estábulos", icon: "stable", color: "#e5a657", defaultOn: true, noDim: true, noHideCompleted: true },
    { key: "caves", label: "Cavernas", icon: "cave", color: "#c2a878", defaultOn: true },
    { key: "bubbuls", label: "Sapos Bubbul", icon: "bubbul", color: "#7be3f5", defaultOn: false },
    { key: "wells", label: "Poços", icon: "cave", color: "#68b5e8", defaultOn: false },
    { key: "chasms", label: "Abismos", icon: "depths", color: "#d44d6e", defaultOn: true, noHideCompleted: true },
    { key: "dispensers", label: "Dispensadores Zonai", icon: "dispenser", color: "#79e29b", defaultOn: true, noHideCompleted: true },
    { key: "locations", label: "Locais e Cidades", icon: "sky", color: "#b6c5d4", defaultOn: false, noHideCompleted: true },
    { key: "dragon_tears", label: "Lágrimas do Dragão", icon: "dragon_tear", color: "#8ae8c8", defaultOn: true },
    { key: "great_fairies", label: "Grandes Fadas", icon: "great_fairy", color: "#f59ae0", defaultOn: true, noHideCompleted: true },
    { key: "hidden_koroks", label: "Koroks Escondidos", icon: "korok", color: "#90e05a", defaultOn: false },
    { key: "carry_koroks", label: "Duplas de Koroks", icon: "carry_korok", color: "#b8ed66", defaultOn: false },
    { key: "sages_wills", label: "Vontades dos Sábios", icon: "sages_will", color: "#f0d473", defaultOn: false },
    { key: "old_maps", label: "Mapas Antigos", icon: "old_map", color: "#dcb86a", defaultOn: false },
    { key: "schema_stones", label: "Pedras Esquema", icon: "schema_stone", color: "#60d7c4", defaultOn: false },
    { key: "yiga_schematics", label: "Esquemas Yiga", icon: "yiga_schematic", color: "#e85858", defaultOn: false },
    { key: "addison_signposts", label: "Placas do Addison", icon: "stamp_Human", color: "#f2c15c", defaultOn: false },
    { key: "armor_chests", label: "Baús de Armadura", icon: "armor_chest", color: "#f5c242", defaultOn: false },
    { key: "treasure_chests", label: "Baús de Tesouro", icon: "treasure_chest", color: "#c99f49", defaultOn: false },
    { key: "hinoxes", label: "Hinoxes", icon: "hinox", color: "#ea7359", defaultOn: false },
    { key: "taluses", label: "Tálus", icon: "talus", color: "#d68d5c", defaultOn: false },
    { key: "moldugas", label: "Moldugas", icon: "molduga", color: "#d4aa62", defaultOn: false },
    { key: "flux_constructs", label: "Gólens Cúbicos", icon: "flux_construct", color: "#6ad1ab", defaultOn: false },
    { key: "froxes", label: "Froxes", icon: "frox", color: "#9e7ae0", defaultOn: false },
    { key: "gleeoks", label: "Gleeoks", icon: "gleeok", color: "#f05a5a", defaultOn: false },
    { key: "lynels", label: "Centaleões", icon: "lynel", color: "#e36c49", defaultOn: false },
  ];

  const ENTITY_META = [
    { key: "npcs", label: "NPCs", singular: "NPC", icon: "entity_npc", color: "#5ec8ff" },
    { key: "animals", label: "Animais", singular: "Animal", icon: "entity_animal", color: "#f2b950" },
    { key: "plants", label: "Plantas", singular: "Planta", icon: "entity_plant", color: "#5ee07b" },
    { key: "monsters", label: "Monstros", singular: "Monstro", icon: "entity_monster", color: "#ff5e6c" },
  ];

  const tr = (k, vars) => (window.PurahI18n ? window.PurahI18n.t(k, vars) : k);
  const LAYER_LABELS = {
    get sky() { return tr("layer.sky"); },
    get surface() { return tr("layer.surface"); },
    get depths() { return tr("layer.depths"); },
  };
  const LAYER_INDEX = { surface: 0, sky: 1, depths: 2 };

  class MapController {
    constructor(canvas, callbacks) {
      this.canvas = canvas;
      this.ctx = canvas.getContext("2d");
      this.cb = callbacks || {};

      this.layer = "surface";
      this.camX = -250;
      this.camZ = -100;
      this.zoom = 0.14; // pixels por unidade do mundo
      this.minZoom = 0.06;
      this.maxZoom = 2.6;

      this.spoilerFree = true;
      this.mapMode = "spoiler_free"; // spoiler_free | assist | full
      this.assistRadius = 200;
      this.fogOfWar = true;
      this.hideCompleted = false;
      this.autoLayer = true;
      this.followLink = true;
      this.showHeroPath = true;
      this.showPins = true;
      this.showQuests = true;
      this.showCustom = true;

      this.enabledCats = new Set(CATEGORY_META.filter((c) => c.defaultOn).map((c) => c.key));
      this.enabledEntities = new Set();
      this.entityNameFilter = null; // { cat, names: Set, label, showAll?: boolean }

      this.mapData = null;
      this.entitiesData = null;
      this.questsData = null;
      this._questMap = null;
      this._questMapSrc = null;
      this.snapshot = null;
      this.live = null;
      this.footprint = null;
      this.userMarkers = [];

      // Posição interpolada do Link (60/120/Unlocked FPS com dt exponencial)
      this.linkSmooth = null;
      this._linkTarget = null;
      this._linkVel = { x: 0, z: 0 };
      this._liveFps = 60;
      this._lastFrameTs = 0;
      this.showCrosshair = false;
      this._longPressTimer = null;
      this._longPressRing = null;
      this._lastTap = { ts: 0, x: 0, y: 0 };
      this._pinchDist = 0;
      this._pinchMid = null;
      this.selected = null;
      this.hovered = null;
      this.hitItems = [];

      this.tileCache = new Map();
      this.maxTileCache = 320;
      this.iconCache = new Map();
      this.maskCache = new Map();
      this._revealCanvas = document.createElement("canvas");
      this._revealCtx = this._revealCanvas.getContext("2d");
      this._maskCanvas = document.createElement("canvas");
      this._maskCtx = this._maskCanvas.getContext("2d");
      this._miniRevealCanvas = document.createElement("canvas");
      this._miniRevealCtx = this._miniRevealCanvas.getContext("2d");
      this._miniMaskCanvas = document.createElement("canvas");
      this._miniMaskCtx = this._miniMaskCanvas.getContext("2d");
      this.dirty = true;

      this._viewRotationRad = 0;
      this._projectRotated = false;
      this._dragging = false;
      this._moved = false;
      this._lastPt = { x: 0, y: 0 };

      this._bindEvents();
      this._startLoop();
    }

    getCategoryMeta() {
      return CATEGORY_META.map((c) => ({ ...c, label: tr("cat." + c.key) }));
    }

    getEntityMeta() {
      return ENTITY_META.map((e) => ({
        ...e,
        label: tr("ent." + e.key),
        singular: tr("ent." + e.key + ".singular"),
      }));
    }

    _bindEvents() {
      const ro = new ResizeObserver(() => this._resize());
      ro.observe(this.canvas.parentElement);
      this._resize();

      this.canvas.addEventListener("mousedown", (e) => {
        if (e.button === 0) {
          this._dragging = true;
          this._moved = false;
          this._lastPt = { x: e.clientX, y: e.clientY };
        }
      });

      window.addEventListener("mousemove", (e) => {
        const rect = this.canvas.getBoundingClientRect();
        if (this._dragging) {
          const dx = e.clientX - this._lastPt.x;
          const dy = e.clientY - this._lastPt.y;
          if (Math.abs(dx) > 3 || Math.abs(dy) > 3) {
            this._moved = true;
            if (this.followLink && this.cb.onStopFollow) {
              this.followLink = false;
              this.cb.onStopFollow();
            }
          }
          this.camX -= dx / this.zoom;
          this.camZ -= dy / this.zoom;
          this._lastPt = { x: e.clientX, y: e.clientY };
          this.dirty = true;
        }
        if (e.target === this.canvas) {
          const sx = e.clientX - rect.left;
          const sy = e.clientY - rect.top;
          const w = this.screenToWorld(sx, sy);
          if (this.cb.onCursorMove) this.cb.onCursorMove(w.x, w.z);
          this._updateHover(sx, sy);
        }
      });

      window.addEventListener("mouseup", (e) => {
        if (this._dragging && e.button === 0) {
          if (!this._moved && e.target === this.canvas) {
            const rect = this.canvas.getBoundingClientRect();
            this._handleClick(e.clientX - rect.left, e.clientY - rect.top);
          } else if (this._moved && this.cb.onViewChange) {
            this.cb.onViewChange();
          }
        }
        this._viewRotationRad = 0;
      this._projectRotated = false;
      this._dragging = false;
      });

      this.canvas.addEventListener(
        "wheel",
        (e) => {
          e.preventDefault();
          const rect = this.canvas.getBoundingClientRect();
          const sx = e.clientX - rect.left;
          const sy = e.clientY - rect.top;
          const factor = e.deltaY < 0 ? 1.18 : 1 / 1.18;
          this.zoomAt(sx, sy, this.zoom * factor);
        },
        { passive: false }
      );

      this.canvas.addEventListener("contextmenu", (e) => {
        e.preventDefault();
        const rect = this.canvas.getBoundingClientRect();
        const w = this.screenToWorld(e.clientX - rect.left, e.clientY - rect.top);
        if (this.cb.onContextMarker) {
          this.cb.onContextMarker(w.x, w.z, this.layer);
        }
      });

      // Suporte multi-touch completo (Ayaneo Thor / handhelds / celular / tablet)
      let lastTouch = null;
      let touchMoved = false;
      const cancelLongPress = () => {
        if (this._longPressTimer) {
          clearTimeout(this._longPressTimer);
          this._longPressTimer = null;
        }
        if (this._longPressRing) {
          this._longPressRing = null;
          this.dirty = true;
        }
      };

      this.canvas.addEventListener(
        "touchstart",
        (e) => {
          const rect = this.canvas.getBoundingClientRect();
          if (e.touches.length === 2) {
            cancelLongPress();
            lastTouch = null;
            const t0 = e.touches[0];
            const t1 = e.touches[1];
            this._pinchDist = Math.hypot(t1.clientX - t0.clientX, t1.clientY - t0.clientY);
            this._pinchMid = {
              x: (t0.clientX + t1.clientX) / 2 - rect.left,
              y: (t0.clientY + t1.clientY) / 2 - rect.top,
            };
            touchMoved = true;
            return;
          }
          if (e.touches.length === 1) {
            const t = e.touches[0];
            const sx = t.clientX - rect.left;
            const sy = t.clientY - rect.top;
            lastTouch = { x: t.clientX, y: t.clientY, sx, sy, moved: false };
            touchMoved = false;
            cancelLongPress();
            this._longPressRing = { sx, sy, startTs: performance.now(), dur: 480 };
            this.dirty = true;
            this._longPressTimer = setTimeout(() => {
              this._longPressTimer = null;
              this._longPressRing = null;
              if (lastTouch && !lastTouch.moved && this.cb.onContextMarker) {
                const w = this.screenToWorld(lastTouch.sx, lastTouch.sy);
                touchMoved = true;
                lastTouch.moved = true;
                this.cb.onContextMarker(w.x, w.z, this.layer);
              }
              this.dirty = true;
            }, 480);
          }
        },
        { passive: true }
      );
      this.canvas.addEventListener(
        "touchmove",
        (e) => {
          const rect = this.canvas.getBoundingClientRect();
          if (e.touches.length === 2) {
            e.preventDefault();
            cancelLongPress();
            const t0 = e.touches[0];
            const t1 = e.touches[1];
            const dist = Math.hypot(t1.clientX - t0.clientX, t1.clientY - t0.clientY);
            const mid = {
              x: (t0.clientX + t1.clientX) / 2 - rect.left,
              y: (t0.clientY + t1.clientY) / 2 - rect.top,
            };
            if (this._pinchMid) {
              const mdx = mid.x - this._pinchMid.x;
              const mdy = mid.y - this._pinchMid.y;
              if (Math.abs(mdx) > 1 || Math.abs(mdy) > 1) {
                if (this.followLink && this.cb.onStopFollow) {
                  this.followLink = false;
                  this.cb.onStopFollow();
                }
                this.camX -= mdx / this.zoom;
                this.camZ -= mdy / this.zoom;
              }
            }
            if (this._pinchDist > 12 && dist > 12) {
              const factor = dist / this._pinchDist;
              this.zoomAt(mid.x, mid.y, this.zoom * factor);
            }
            this._pinchDist = dist;
            this._pinchMid = mid;
            touchMoved = true;
            this.dirty = true;
            return;
          }
          if (e.touches.length === 1 && lastTouch) {
            e.preventDefault();
            const t = e.touches[0];
            const dx = t.clientX - lastTouch.x;
            const dy = t.clientY - lastTouch.y;
            if (Math.abs(dx) > 6 || Math.abs(dy) > 6) {
              lastTouch.moved = true;
              touchMoved = true;
              cancelLongPress();
              if (this.followLink && this.cb.onStopFollow) {
                this.followLink = false;
                this.cb.onStopFollow();
              }
            }
            if (lastTouch.moved) {
              this.camX -= dx / this.zoom;
              this.camZ -= dy / this.zoom;
              this.dirty = true;
            }
            lastTouch.x = t.clientX;
            lastTouch.y = t.clientY;
            lastTouch.sx = t.clientX - rect.left;
            lastTouch.sy = t.clientY - rect.top;
          }
        },
        { passive: false }
      );
      this.canvas.addEventListener("touchend", (e) => {
        cancelLongPress();
        if (e.touches.length < 2) {
          this._pinchDist = 0;
          this._pinchMid = null;
        }
        if (lastTouch && !lastTouch.moved && !touchMoved && e.changedTouches.length) {
          const rect = this.canvas.getBoundingClientRect();
          const sx = e.changedTouches[0].clientX - rect.left;
          const sy = e.changedTouches[0].clientY - rect.top;
          const now = performance.now();
          if (now - this._lastTap.ts < 290 && Math.hypot(sx - this._lastTap.x, sy - this._lastTap.y) < 32) {
            this._lastTap = { ts: 0, x: 0, y: 0 };
            this.zoomAt(sx, sy, this.zoom * 1.65);
          } else {
            this._lastTap = { ts: now, x: sx, y: sy };
            this._handleClick(sx, sy, true);
          }
        } else if (touchMoved && e.touches.length === 0 && this.cb.onViewChange) {
          this.cb.onViewChange();
        }
        if (e.touches.length === 0) lastTouch = null;
      });
      this.canvas.addEventListener("touchcancel", () => {
        cancelLongPress();
        lastTouch = null;
        this._pinchDist = 0;
        this._pinchMid = null;
      });
    }

    _resize() {
      const parent = this.canvas.parentElement;
      if (!parent) return;
      const dpr = Math.min(window.devicePixelRatio || 1, 2);
      const w = parent.clientWidth || 800;
      const h = parent.clientHeight || 600;
      this.w = w;
      this.h = h;
      this.dpr = dpr;
      this.canvas.width = Math.round(w * dpr);
      this.canvas.height = Math.round(h * dpr);
      if (this._revealCanvas) {
        this._revealCanvas.width = this.canvas.width;
        this._revealCanvas.height = this.canvas.height;
      }
      if (this._maskCanvas) {
        this._maskCanvas.width = this.canvas.width;
        this._maskCanvas.height = this.canvas.height;
      }
      this.dirty = true;
    }

    worldToScreen(wx, wz) {
      const sx = this.w / 2 + (wx - this.camX) * this.zoom;
      const sy = this.h / 2 + (wz - this.camZ) * this.zoom;
      if (!this._projectRotated || !this._viewRotationRad) return { x: sx, y: sy };
      const dx = sx - this.w / 2;
      const dy = sy - this.h / 2;
      const c = Math.cos(this._viewRotationRad);
      const s = Math.sin(this._viewRotationRad);
      return {
        x: this.w / 2 + dx * c - dy * s,
        y: this.h / 2 + dx * s + dy * c,
      };
    }

    _applyViewTransform(targetCtx) {
      targetCtx.setTransform(this.dpr, 0, 0, this.dpr, 0, 0);
      if (this._viewRotationRad) {
        targetCtx.translate(this.w / 2, this.h / 2);
        targetCtx.rotate(this._viewRotationRad);
        targetCtx.translate(-this.w / 2, -this.h / 2);
      }
    }

    screenToWorld(sx, sy) {
      let dx = sx - this.w / 2;
      let dy = sy - this.h / 2;
      if (this._viewRotationRad) {
        const c = Math.cos(-this._viewRotationRad);
        const s = Math.sin(-this._viewRotationRad);
        const rx = dx * c - dy * s;
        const ry = dx * s + dy * c;
        dx = rx;
        dy = ry;
      }
      return {
        x: this.camX + dx / this.zoom,
        z: this.camZ + dy / this.zoom,
      };
    }

    zoomAt(sx, sy, nextZoom) {
      const z = Math.max(this.minZoom, Math.min(this.maxZoom, nextZoom));
      const before = this.screenToWorld(sx, sy);
      this.zoom = z;
      this.camX = before.x - (sx - this.w / 2) / this.zoom;
      this.camZ = before.z - (sy - this.h / 2) / this.zoom;
      this.dirty = true;
      if (this.cb.onViewChange) this.cb.onViewChange();
    }

    zoomCenter(factor) {
      this.zoomAt(this.w / 2, this.h / 2, this.zoom * factor);
    }

    setLayer(layer) {
      if (layer && layer !== this.layer) {
        this.layer = layer;
        this.dirty = true;
      }
    }

    focusPoint(x, z, layer, zoomLevel) {
      if (layer) this.layer = layer;
      this.camX = x;
      this.camZ = z;
      if (zoomLevel) this.zoom = zoomLevel;
      this.dirty = true;
    }

    recenterOnLink() {
      const p = (this.live && this.live.player && this.live.player.pos) ||
                (this.snapshot && this.snapshot.player && this.snapshot.player.pos);
      const lyr = (this.live && this.live.player && this.live.player.layer) ||
                  (this.snapshot && this.snapshot.player && this.snapshot.player.layer);
      if (p) {
        this.camX = p[0];
        this.camZ = p[2];
        if (lyr) this.layer = lyr;
        if (this.zoom < 0.25) this.zoom = 0.35;
        this.dirty = true;
        if (this.cb.onViewChange) this.cb.onViewChange();
      }
    }

    setLiveFps(fps) {
      const n = Number(fps);
      this._liveFps = (n === 30 || n === 60 || n === 0) ? n : 60;
    }

    panBy(dxScreen, dyScreen) {
      if (this.followLink && this.cb.onStopFollow) {
        this.followLink = false;
        this.cb.onStopFollow();
      }
      this.camX += dxScreen / this.zoom;
      this.camZ += dyScreen / this.zoom;
      this.dirty = true;
      if (this.cb.onCursorMove) this.cb.onCursorMove(this.camX, this.camZ);
      this._updateHover(this.w / 2, this.h / 2);
    }

    selectAtCenter() {
      this._handleClick(this.w / 2, this.h / 2, true, 36);
    }

    openMarkerAtCenter() {
      if (this.cb.onContextMarker) {
        this.cb.onContextMarker(this.camX, this.camZ, this.layer);
      }
    }

    renderMiniMap(canvas, optsOrZoom = 0.34) {
      if (!canvas) return;
      const dpr = Math.min(window.devicePixelRatio || 1, 2);
      const cw = canvas.clientWidth || 220;
      const ch = canvas.clientHeight || 220;
      const pw = Math.round(cw * dpr);
      const ph = Math.round(ch * dpr);
      if (canvas.width !== pw || canvas.height !== ph) {
        canvas.width = pw;
        canvas.height = ph;
      }
      if (this._miniRevealCanvas.width !== pw || this._miniRevealCanvas.height !== ph) {
        this._miniRevealCanvas.width = pw;
        this._miniRevealCanvas.height = ph;
      }
      if (this._miniMaskCanvas.width !== pw || this._miniMaskCanvas.height !== ph) {
        this._miniMaskCanvas.width = pw;
        this._miniMaskCanvas.height = ph;
      }
      const miniCtx = canvas.getContext("2d");
      if (!miniCtx) return;

      const isObj = typeof optsOrZoom === "object" && optsOrZoom !== null;
      const zoomScale = isObj ? optsOrZoom.zoom : optsOrZoom;
      const rotateHeadingUp = isObj ? Boolean(optsOrZoom.rotate) : false;

      const player = (this.live && this.live.player) || (this.snapshot && this.snapshot.player);
      const layer = (player && player.layer) || this.layer || "surface";
      const pos = this.linkSmooth || (player && player.pos
        ? { x: player.pos[0], z: player.pos[2], heading: player.heading || 0 }
        : { x: this.camX, z: this.camZ, heading: 0 });
      const z = Math.max(0.12, Math.min(1.2, Number(zoomScale) || 0.34));
      const rotRad = rotateHeadingUp ? -(((pos.heading || 0) * Math.PI) / 180) : 0;

      // Save main map state, run full render() pipeline onto mini-map canvas, restore cleanly
      const saved = {
        ctx: this.ctx,
        w: this.w,
        h: this.h,
        dpr: this.dpr,
        camX: this.camX,
        camZ: this.camZ,
        zoom: this.zoom,
        layer: this.layer,
        hitItems: this.hitItems,
        hovered: this.hovered,
        selected: this.selected,
        showCrosshair: this.showCrosshair,
        _longPressRing: this._longPressRing,
        _revealCanvas: this._revealCanvas,
        _revealCtx: this._revealCtx,
        _maskCanvas: this._maskCanvas,
        _maskCtx: this._maskCtx,
        _viewRotationRad: this._viewRotationRad,
        _projectRotated: this._projectRotated,
      };
      try {
        this.ctx = miniCtx;
        this.w = cw;
        this.h = ch;
        this.dpr = dpr;
        this.camX = pos.x;
        this.camZ = pos.z;
        this.zoom = z;
        this.layer = layer;
        this.hitItems = [];
        this.hovered = null;
        this.selected = null;
        this.showCrosshair = false;
        this._longPressRing = null;
        this._revealCanvas = this._miniRevealCanvas;
        this._revealCtx = this._miniRevealCtx;
        this._maskCanvas = this._miniMaskCanvas;
        this._maskCtx = this._miniMaskCtx;
        this._viewRotationRad = rotRad;
        this._projectRotated = false;
        this.render();
      } finally {
        Object.assign(this, saved);
      }
    }

    setData({ mapData, entitiesData, questsData, snapshot, live, footprint, userMarkers }) {
      if (mapData !== undefined) this.mapData = mapData;
      if (entitiesData !== undefined) this.entitiesData = entitiesData;
      if (questsData !== undefined) this.questsData = questsData;
      if (snapshot !== undefined) this.snapshot = snapshot;
      if (live !== undefined) {
        this.live = live;
        const p = live && live.player && live.player.pos;
        const lyr = live && live.player && live.player.layer;
        if (p) {
          const now = performance.now();
          if (this._linkTarget) {
            const dt = (now - this._linkTarget.ts) / 1000;
            const dx = p[0] - this._linkTarget.x;
            const dz = p[2] - this._linkTarget.z;
            const dist = Math.hypot(dx, dz);
            if (dist > 60) {
              // Teletransporte / Fast travel: snap imediato
              this._linkVel = { x: 0, z: 0 };
              this.linkSmooth = { x: p[0], z: p[2], heading: live.player.heading || 0 };
              if (this.followLink && !this._dragging) {
                this.camX = p[0];
                this.camZ = p[2];
              }
            } else if (dt > 0.004 && dt < 0.5) {
              const vx = Math.max(-180, Math.min(180, dx / dt));
              const vz = Math.max(-180, Math.min(180, dz / dt));
              this._linkVel.x = this._linkVel.x * 0.4 + vx * 0.6;
              this._linkVel.z = this._linkVel.z * 0.4 + vz * 0.6;
            }
          }
          this._linkTarget = {
            x: p[0],
            z: p[2],
            heading: typeof live.player.heading === "number" ? live.player.heading : 0,
            ts: now,
          };
          if (this.autoLayer && lyr && lyr !== this.layer) {
            this.layer = lyr;
            if (this.cb.onLayerChange) this.cb.onLayerChange(lyr);
          }
          if (!this.linkSmooth && this.followLink && !this._dragging) {
            this.camX = p[0];
            this.camZ = p[2];
          }
          if (this.mapMode === "assist") {
            this.dirty = true;
          }
        }
      }
      if (footprint !== undefined) this.footprint = footprint;
      if (userMarkers !== undefined) this.userMarkers = userMarkers;
      this.dirty = true;
    }

    _getLinkRef() {
      const p = (this.live && this.live.player && this.live.player.pos) ||
                (this.snapshot && this.snapshot.player && this.snapshot.player.pos);
      if (!p) return null;
      const lyr = (this.live && this.live.player && this.live.player.layer) ||
                  (this.snapshot && this.snapshot.player && this.snapshot.player.layer) ||
                  "surface";
      const pos = this.linkSmooth && (this.live && this.live.player && this.live.player.pos)
        ? this.linkSmooth
        : { x: p[0], z: p[2] };
      return { x: pos.x, z: pos.z, layer: lyr };
    }

    isInAssistRadius(x, z, layer) {
      if (this.mapMode !== "assist") return false;
      const lp = this._getLinkRef();
      if (!lp || lp.layer !== layer) return false;
      const dx = x - lp.x;
      const dz = z - lp.z;
      return dx * dx + dz * dz <= this.assistRadius * this.assistRadius;
    }

    _getUnlockedTowerNums() {
      const nums = new Set();
      const ids = new Set();
      const towers = (this.mapData && this.mapData.skyview_towers) || [];
      const doneArr = (this.snapshot && this.snapshot.progress && this.snapshot.progress.done && this.snapshot.progress.done.skyview_towers) || [];
      for (let i = 0; i < towers.length; i++) {
        if (doneArr[i]) {
          const id = towers[i].internal_name || "";
          ids.add(id);
          const n = parseInt(id.replace("Tower", ""), 10);
          if (Number.isFinite(n)) nums.add(n);
        }
      }
      return { nums, ids };
    }

    _isBeginningIslandVisited() {
      const locs = (this.mapData && this.mapData.locations) || [];
      const doneArr = (this.snapshot && this.snapshot.progress && this.snapshot.progress.done && this.snapshot.progress.done.locations) || [];
      for (let i = 0; i < locs.length; i++) {
        if (locs[i].internal_name === "BeginningIsland") return Boolean(doneArr[i]);
      }
      return false;
    }

    setEntityNameFilter(filter) {
      this.entityNameFilter = filter;
      this.dirty = true;
    }

    getAvailableNpcQuests(npcIndex) {
      const qids = this.entitiesData && this.entitiesData.npc_quests && this.entitiesData.npc_quests[String(npcIndex)];
      if (!qids || !qids.length || !this.questsData || !this.snapshot || !this.snapshot.quests) return null;
      if (this._questMapSrc !== this.questsData) {
        this._questMap = new Map((this.questsData.quests || []).map((q) => [q.id, q]));
        this._questMapSrc = this.questsData;
      }
      const states = this.snapshot.quests;
      const out = [];
      for (const qid of qids) {
        const st = states[qid];
        const q = this._questMap.get(qid);
        if (q && q.category !== "main_quest" && st && st.status === "available") {
          out.push(q);
        }
      }
      return out.length ? out : null;
    }

    isEntityVisible(ent, layerStr, unlockedTowerNums, unlockedLightroots, beginningOpen) {
      if (this.mapMode === "full") return true;
      const x = ent[0];
      const z = ent[1];
      if (this.mapMode === "assist") {
        return this.isInAssistRadius(x, z, layerStr);
      }
      const lyrIdx = ent[3];
      const regIdx = ent[6];
      if (lyrIdx === 2) {
        return regIdx >= 0 && Boolean(unlockedLightroots[regIdx]);
      }
      if (regIdx > 0 && unlockedTowerNums.has(regIdx)) return true;
      if (lyrIdx === 1 && beginningOpen && x >= -150 && x <= 1100 && z >= 700 && z <= 2050) return true;
      return false;
    }

    _getTile(layer, lod, col, row) {
      const key = `${layer}/${lod}/${col}/${row}`;
      let entry = this.tileCache.get(key);
      if (entry) {
        // Refresh LRU order on cache hit so actively viewed tiles stay resident.
        this.tileCache.delete(key);
        this.tileCache.set(key, entry);
        return entry;
      }
      const img = new Image();
      entry = { img, state: "loading" };
      img.onload = () => {
        entry.state = "ok";
        this.dirty = true;
      };
      img.onerror = () => {
        entry.state = "err";
      };
      img.src = `/api/tile/${layer}/${lod}/${col}/${row}.png`;
      this.tileCache.set(key, entry);
      if (this.tileCache.size > this.maxTileCache) {
        const oldestKey = this.tileCache.keys().next().value;
        const oldest = this.tileCache.get(oldestKey);
        this.tileCache.delete(oldestKey);
        if (oldest && oldest.img) {
          oldest.img.onload = null;
          oldest.img.onerror = null;
          oldest.img.src = "";
        }
      }
      return entry;
    }

    _getIcon(name) {
      let entry = this.iconCache.get(name);
      if (!entry) {
        const img = new Image();
        entry = { img, state: "loading" };
        img.onload = () => {
          entry.state = "ok";
          this.dirty = true;
        };
        img.onerror = () => {
          entry.state = "err";
        };
        img.src = `/api/icon/map/${encodeURIComponent(name)}.png?v=5`;
        this.iconCache.set(name, entry);
      }
      return entry;
    }

    _getMask(name) {
      let entry = this.maskCache.get(name);
      if (!entry) {
        const img = new Image();
        entry = { img, state: "loading" };
        img.onload = () => {
          entry.state = "ok";
          this.dirty = true;
        };
        img.onerror = () => {
          entry.state = "err";
        };
        img.src = `/api/mask/${encodeURIComponent(name)}.png`;
        this.maskCache.set(name, entry);
      }
      return entry;
    }

    _updateHover(sx, sy) {
      let best = null;
      let bestD = 18;
      for (let i = this.hitItems.length - 1; i >= 0; i--) {
        const it = this.hitItems[i];
        const d = Math.hypot(sx - it.sx, sy - it.sy);
        if (d < bestD) {
          bestD = d;
          best = it;
        }
      }
      this.canvas.style.cursor = best ? "pointer" : this._dragging ? "grabbing" : "grab";
      if (best !== this.hovered) {
        this.hovered = best;
        this.dirty = true;
      }
    }

    _handleClick(sx, sy, isTouch = false, overrideRadius = 0) {
      let best = null;
      let bestD = overrideRadius > 0 ? overrideRadius : (isTouch ? 28 : 20);
      for (let i = this.hitItems.length - 1; i >= 0; i--) {
        const it = this.hitItems[i];
        const d = Math.hypot(sx - it.sx, sy - it.sy);
        if (d < bestD) {
          bestD = d;
          best = it;
        }
      }
      this.selected = best ? best.item : null;
      this.dirty = true;
      if (this.cb.onSelect) this.cb.onSelect(this.selected);
    }

    _startLoop() {
      const frame = (now) => {
        const rawDt = this._lastFrameTs ? (now - this._lastFrameTs) / 1000 : 1 / 60;
        const dt = Math.min(0.08, Math.max(0.001, rawDt));
        this._lastFrameTs = now;

        // Interpolação suave independente da taxa de atualização (30 / 60 / Unlocked FPS)
        if (this._linkTarget) {
          const t = this._linkTarget;
          const age = Math.min(0.08, Math.max(0, (now - t.ts) / 1000));
          const lead = this._liveFps === 30 ? age * 0.65 : age * 0.45;
          const goalX = t.x + this._linkVel.x * lead;
          const goalZ = t.z + this._linkVel.z * lead;

          if (!this.linkSmooth) {
            this.linkSmooth = { x: t.x, z: t.z, heading: t.heading };
            this.dirty = true;
          } else {
            const lambda = this._liveFps === 0 ? 28 : this._liveFps === 60 ? 22 : 16;
            const alpha = 1 - Math.exp(-lambda * dt);
            const dx = goalX - this.linkSmooth.x;
            const dz = goalZ - this.linkSmooth.z;
            if (Math.hypot(dx, dz) > 0.015) {
              this.linkSmooth.x += dx * alpha;
              this.linkSmooth.z += dz * alpha;
              this.dirty = true;
            } else {
              this.linkSmooth.x = goalX;
              this.linkSmooth.z = goalZ;
            }

            // Interpolação angular pelo menor arco (evita salto 359° -> 0°)
            let dh = ((t.heading - this.linkSmooth.heading + 540) % 360) - 180;
            if (Math.abs(dh) > 0.15) {
              this.linkSmooth.heading = (this.linkSmooth.heading + dh * (1 - Math.exp(-20 * dt)) + 360) % 360;
              this.dirty = true;
            } else {
              this.linkSmooth.heading = t.heading;
            }
          }

          if (this.followLink && !this._dragging) {
            const camAlpha = 1 - Math.exp(-(this._liveFps === 0 ? 22 : 15) * dt);
            const cdx = this.linkSmooth.x - this.camX;
            const cdz = this.linkSmooth.z - this.camZ;
            if (Math.hypot(cdx, cdz) > 0.02) {
              this.camX += cdx * camAlpha;
              this.camZ += cdz * camAlpha;
              this.dirty = true;
            }
          }
        }

        if (this._longPressRing) this.dirty = true;

        if (this.dirty) {
          this.dirty = false;
          this.render();
        }
        requestAnimationFrame(frame);
      };
      requestAnimationFrame(frame);
    }

    render() {
      const ctx = this.ctx;
      const w = this.w;
      const h = this.h;
      if (!w || !h) return;

      ctx.save();
      ctx.setTransform(this.dpr, 0, 0, this.dpr, 0, 0);

      // Fundo base por camada
      ctx.fillStyle = this.layer === "depths" ? "#08060d" : this.layer === "sky" ? "#0b141c" : "#070b0f";
      ctx.fillRect(0, 0, w, h);

      const rotated = Boolean(this._viewRotationRad);
      let topLeft;
      let botRight;
      if (rotated) {
        // Expand unrotated bounds to enclosing diagonal circle so rotating corners never clip
        const halfDiag = Math.hypot(w / 2, h / 2) / this.zoom;
        topLeft = { x: this.camX - halfDiag, z: this.camZ - halfDiag };
        botRight = { x: this.camX + halfDiag, z: this.camZ + halfDiag };
      } else {
        topLeft = this.screenToWorld(0, 0);
        botRight = this.screenToWorld(w, h);
      }

      const minCol = Math.max(0, Math.floor((topLeft.x - WORLD_X_MIN) / TILE_WORLD));
      const maxCol = Math.min(COLS - 1, Math.floor((botRight.x - WORLD_X_MIN) / TILE_WORLD));
      const minRow = Math.max(0, Math.floor((topLeft.z - WORLD_Z_MIN) / TILE_WORLD));
      const maxRow = Math.min(ROWS - 1, Math.floor((botRight.z - WORLD_Z_MIN) / TILE_WORLD));

      const wantHighLod = this.zoom * TILE_WORLD > 360;
      ctx.imageSmoothingEnabled = true;
      ctx.imageSmoothingQuality = "high";

      // Pass 1: Terrain, fog masks, radar ring, Hero's Path (rotated in GPU transform if heading-up)
      this._projectRotated = false;
      ctx.save();
      this._applyViewTransform(ctx);
      this._drawMapTiles(ctx, topLeft, botRight, minCol, maxCol, minRow, maxRow, wantHighLod);

      // Anel do radar no Modo Auxílio (embaixo da trilha e dos marcadores)
      if (this.mapMode === "assist") {
        this._drawAssistRing(ctx);
      }

      // Caminho do Herói (footprint.sav + trilha da sessão atual)
      if (this.showHeroPath && this.footprint) {
        this._drawHeroPath(ctx, topLeft, botRight);
      }

      this.hitItems = [];

      // Rota do item selecionado (Korok trilha de flores / dupla)
      if (this.selected && this.selected.raw && this.selected.raw.path) {
        this._drawSelectedPath(ctx, this.selected.raw.path);
      }
      ctx.restore();

      // Pass 2: Upright markers, NPCs, pins, labels & player arrow (screen-aligned via rotated worldToScreen)
      this._projectRotated = rotated;
      ctx.setTransform(this.dpr, 0, 0, this.dpr, 0, 0);

      // Entidades vivas (NPCs, Animais, Plantas, Monstros) e NPCs com missão secundária disponível
      if (this.entitiesData && (this.enabledEntities.size || (this.showQuests && this.questsData && this.snapshot) || this.entityNameFilter)) {
        this._drawEntities(ctx, topLeft, botRight);
      }

      // Objetos do mapa
      if (this.mapData) {
        this._drawWorldMarkers(ctx, topLeft, botRight);
      }

      // Destinos das missões ativas
      if (this.showQuests && this.questsData && this.snapshot && this.snapshot.quests) {
        this._drawQuestMarkers(ctx, topLeft, botRight);
      }

      // Pinos e Carimbos do próprio jogo
      if (this.showPins) {
        this._drawGamePinsAndStamps(ctx);
      }

      // Marcadores personalizados do usuário
      if (this.showCustom && this.userMarkers.length) {
        this._drawUserMarkers(ctx);
      }

      // Seta do Link (sempre por cima)
      this._drawPlayer(ctx);
      this._projectRotated = false;

      // Indicador orbital de Norte ("N") quando o Mini-Mapa está em modo rotacionado (Heading-Up)
      if (rotated) {
        this._drawNorthBadge(ctx, w, h, this._viewRotationRad);
      }

      // Mira Zonai central no modo controle (Gamepad)
      if (this.showCrosshair) {
        const cx = w / 2;
        const cy = h / 2;
        ctx.save();
        ctx.strokeStyle = "rgba(55, 224, 194, 0.9)";
        ctx.lineWidth = 2;
        ctx.beginPath();
        ctx.arc(cx, cy, 12, 0, Math.PI * 2);
        ctx.stroke();
        ctx.beginPath();
        ctx.moveTo(cx - 20, cy); ctx.lineTo(cx - 7, cy);
        ctx.moveTo(cx + 7, cy); ctx.lineTo(cx + 20, cy);
        ctx.moveTo(cx, cy - 20); ctx.lineTo(cx, cy - 7);
        ctx.moveTo(cx, cy + 7); ctx.lineTo(cx, cy + 20);
        ctx.stroke();
        ctx.fillStyle = "#e5c365";
        ctx.beginPath();
        ctx.arc(cx, cy, 2.5, 0, Math.PI * 2);
        ctx.fill();
        ctx.restore();
      }

      // Anel de progresso para toque longo (480ms)
      if (this._longPressRing) {
        const lp = this._longPressRing;
        const p = Math.min(1, (performance.now() - lp.startTs) / lp.dur);
        ctx.save();
        ctx.strokeStyle = "rgba(229, 195, 101, 0.9)";
        ctx.lineWidth = 3;
        ctx.beginPath();
        ctx.arc(lp.sx, lp.sy, 22, -Math.PI / 2, -Math.PI / 2 + Math.PI * 2 * p);
        ctx.stroke();
        ctx.restore();
      }

      ctx.restore();
    }

    _drawTileRange(targetCtx, layerName, minCol, maxCol, minRow, maxRow, wantHighLod) {
      for (let r = minRow; r <= maxRow; r++) {
        for (let c = minCol; c <= maxCol; c++) {
          const wx0 = WORLD_X_MIN + c * TILE_WORLD;
          const wz0 = WORLD_Z_MIN + r * TILE_WORLD;
          const p0 = this.worldToScreen(wx0, wz0);
          const p1 = this.worldToScreen(wx0 + TILE_WORLD, wz0 + TILE_WORLD);
          const dx = p0.x;
          const dy = p0.y;
          const dw = p1.x - p0.x + 0.6;
          const dh = p1.y - p0.y + 0.6;

          const baseTile = this._getTile(layerName, 2, c, r);
          if (baseTile.state === "ok") {
            targetCtx.drawImage(baseTile.img, dx, dy, dw, dh);
          }
          if (wantHighLod) {
            const hiTile = this._getTile(layerName, 1, c, r);
            if (hiTile.state === "ok") {
              targetCtx.drawImage(hiTile.img, dx, dy, dw, dh);
            }
          }
        }
      }
    }

    _drawDepthsGrid(ctx, tl, br) {
      ctx.save();
      const xStart = Math.max(WORLD_X_MIN, Math.floor(tl.x / 250) * 250);
      const xEnd = Math.min(WORLD_X_MAX, br.x);
      const zStart = Math.max(WORLD_Z_MIN, Math.floor(tl.z / 250) * 250);
      const zEnd = Math.min(WORLD_Z_MAX, br.z);
      const pMin = this.worldToScreen(xStart, zStart);
      const pMax = this.worldToScreen(xEnd, zEnd);

      for (let x = xStart; x <= xEnd; x += 250) {
        const sx = this.worldToScreen(x, 0).x;
        ctx.strokeStyle = x % 1000 === 0 ? "rgba(42, 74, 96, 0.38)" : "rgba(28, 48, 66, 0.22)";
        ctx.lineWidth = 1;
        ctx.beginPath();
        ctx.moveTo(sx, pMin.y);
        ctx.lineTo(sx, pMax.y);
        ctx.stroke();
      }
      for (let z = zStart; z <= zEnd; z += 250) {
        const sy = this.worldToScreen(0, z).y;
        ctx.strokeStyle = z % 1000 === 0 ? "rgba(42, 74, 96, 0.38)" : "rgba(28, 48, 66, 0.22)";
        ctx.lineWidth = 1;
        ctx.beginPath();
        ctx.moveTo(pMin.x, sy);
        ctx.lineTo(pMax.x, sy);
        ctx.stroke();
      }
      ctx.restore();
    }

    _drawMapTiles(ctx, tl, br, minCol, maxCol, minRow, maxRow, wantHighLod) {
      if (!this.fogOfWar) {
        this._drawTileRange(ctx, this.layer, minCol, maxCol, minRow, maxRow, wantHighLod);
        return;
      }

      const rctx = this._revealCtx;
      const mctx = this._maskCtx;
      if (!rctx || !mctx) return;

      if (this.layer === "depths") {
        this._drawDepthsGrid(ctx, tl, br);
        const lightroots = (this.mapData && this.mapData.lightroots) || [];
        const doneArr = (this.snapshot && this.snapshot.progress && this.snapshot.progress.done && this.snapshot.progress.done.lightroots) || [];
        let hasMask = false;

        mctx.save();
        mctx.setTransform(1, 0, 0, 1, 0, 0);
        mctx.clearRect(0, 0, this._maskCanvas.width, this._maskCanvas.height);
        this._applyViewTransform(mctx);

        for (let i = 0; i < lightroots.length; i++) {
          if (!doneArr[i]) continue;
          const lr = lightroots[i];
          const p = lr.position;
          const rad = lr.reveal_radius || 560;
          if (p.x + rad < tl.x || p.x - rad > br.x || p.z + rad < tl.z || p.z - rad > br.z) continue;
          const s = this.worldToScreen(p.x, p.z);
          const radPx = rad * this.zoom;
          const grad = mctx.createRadialGradient(s.x, s.y, radPx * 0.8, s.x, s.y, radPx);
          grad.addColorStop(0, "rgba(255,255,255,1)");
          grad.addColorStop(1, "rgba(255,255,255,0)");
          mctx.fillStyle = grad;
          mctx.beginPath();
          mctx.arc(s.x, s.y, radPx, 0, Math.PI * 2);
          mctx.fill();
          hasMask = true;
        }
        mctx.restore();

        if (hasMask) {
          rctx.save();
          rctx.setTransform(1, 0, 0, 1, 0, 0);
          rctx.clearRect(0, 0, this._revealCanvas.width, this._revealCanvas.height);
          this._applyViewTransform(rctx);
          rctx.imageSmoothingEnabled = true;
          rctx.imageSmoothingQuality = "high";
          this._drawTileRange(rctx, "depths", minCol, maxCol, minRow, maxRow, wantHighLod);
          rctx.setTransform(1, 0, 0, 1, 0, 0);
          rctx.globalCompositeOperation = "destination-in";
          rctx.drawImage(this._maskCanvas, 0, 0);
          rctx.globalCompositeOperation = "source-over";
          rctx.restore();

          ctx.save();
          ctx.setTransform(1, 0, 0, 1, 0, 0);
          ctx.drawImage(this._revealCanvas, 0, 0);
          ctx.restore();
        }
        return;
      }

      // Superfície e Céu: tiles de névoa oficiais + máscara por Torre Panorâmica ativa
      this._drawTileRange(ctx, `${this.layer}_fog`, minCol, maxCol, minRow, maxRow, wantHighLod);
      const { ids: unlockedIds } = this._getUnlockedTowerNums();
      const regions = (this.mapData && this.mapData.region_masks) || [];
      const beginningOpen = this.layer === "sky" && this._isBeginningIslandVisited();

      if (!unlockedIds.size && !beginningOpen) return;

      mctx.save();
      mctx.setTransform(1, 0, 0, 1, 0, 0);
      mctx.clearRect(0, 0, this._maskCanvas.width, this._maskCanvas.height);
      this._applyViewTransform(mctx);

      let drewMask = false;
      const borderDraws = [];
      for (const rm of regions) {
        if (!unlockedIds.has(rm.id)) continue;
        if (rm.x0 + rm.w < tl.x || rm.x0 > br.x || rm.z0 + rm.h < tl.z || rm.z0 > br.z) continue;
        const p0 = this.worldToScreen(rm.x0, rm.z0);
        const p1 = this.worldToScreen(rm.x0 + rm.w, rm.z0 + rm.h);
        const mw = p1.x - p0.x;
        const mh = p1.y - p0.y;
        const mEntry = this._getMask(`region_${rm.id}`);
        if (mEntry.state === "ok") {
          mctx.drawImage(mEntry.img, p0.x, p0.y, mw, mh);
          drewMask = true;
        }
        const bEntry = this._getMask(`border_${rm.id}`);
        if (bEntry.state === "ok") {
          borderDraws.push({ img: bEntry.img, x: p0.x, y: p0.y, w: mw, h: mh });
        }
      }

      if (beginningOpen) {
        const s = this.worldToScreen(440, 1380);
        const radPx = 760 * this.zoom;
        const grad = mctx.createRadialGradient(s.x, s.y, radPx * 0.78, s.x, s.y, radPx);
        grad.addColorStop(0, "rgba(255,255,255,1)");
        grad.addColorStop(1, "rgba(255,255,255,0)");
        mctx.fillStyle = grad;
        mctx.beginPath();
        mctx.arc(s.x, s.y, radPx, 0, Math.PI * 2);
        mctx.fill();
        drewMask = true;
      }
      mctx.restore();

      if (drewMask) {
        rctx.save();
        rctx.setTransform(1, 0, 0, 1, 0, 0);
        rctx.clearRect(0, 0, this._revealCanvas.width, this._revealCanvas.height);
        this._applyViewTransform(rctx);
        rctx.imageSmoothingEnabled = true;
        rctx.imageSmoothingQuality = "high";
        this._drawTileRange(rctx, this.layer, minCol, maxCol, minRow, maxRow, wantHighLod);
        rctx.setTransform(1, 0, 0, 1, 0, 0);
        rctx.globalCompositeOperation = "destination-in";
        rctx.drawImage(this._maskCanvas, 0, 0);
        rctx.globalCompositeOperation = "source-over";
        rctx.restore();

        ctx.save();
        ctx.setTransform(1, 0, 0, 1, 0, 0);
        ctx.drawImage(this._revealCanvas, 0, 0);
        ctx.restore();
      }

      if (borderDraws.length) {
        ctx.save();
        ctx.globalAlpha = 0.78;
        for (const bd of borderDraws) {
          ctx.drawImage(bd.img, bd.x, bd.y, bd.w, bd.h);
        }
        ctx.restore();
      }
    }

    _drawAssistRing(ctx) {
      const lp = this._getLinkRef();
      if (!lp) return;
      const s = this.worldToScreen(lp.x, lp.z);
      const radPx = this.assistRadius * this.zoom;
      const sameLayer = lp.layer === this.layer;

      ctx.save();
      ctx.beginPath();
      ctx.arc(s.x, s.y, radPx, 0, Math.PI * 2);
      if (sameLayer) {
        ctx.fillStyle = "rgba(55, 224, 194, 0.065)";
        ctx.fill();
        ctx.strokeStyle = "rgba(55, 224, 194, 0.72)";
        ctx.lineWidth = 2;
        ctx.setLineDash([8, 6]);
        ctx.stroke();

        ctx.setLineDash([]);
        ctx.font = "700 11px Consolas, monospace";
        ctx.textAlign = "center";
        ctx.fillStyle = "#0b1116";
        const label = `Radar ${this.assistRadius} m`;
        const tw = ctx.measureText(label).width + 10;
        const ty = s.y - radPx;
        ctx.fillRect(s.x - tw / 2, ty - 16, tw, 15);
        ctx.strokeStyle = "rgba(55, 224, 194, 0.5)";
        ctx.lineWidth = 1;
        ctx.strokeRect(s.x - tw / 2, ty - 16, tw, 15);
        ctx.fillStyle = "#37e0c2";
        ctx.fillText(label, s.x, ty - 5);
      } else {
        ctx.strokeStyle = "rgba(55, 224, 194, 0.25)";
        ctx.lineWidth = 1.5;
        ctx.setLineDash([4, 6]);
        ctx.stroke();
      }
      ctx.restore();
    }

    _drawHeroPath(ctx, tl, br) {
      const lines = (this.footprint.paths && this.footprint.paths[this.layer]) || [];
      ctx.save();
      ctx.lineWidth = Math.max(2, Math.min(4, this.zoom * 14));
      ctx.lineJoin = "round";
      ctx.lineCap = "round";
      ctx.strokeStyle = "rgba(74, 240, 150, 0.72)";
      ctx.shadowColor = "rgba(55, 224, 194, 0.45)";
      ctx.shadowBlur = 6;

      for (const poly of lines) {
        if (poly.length < 2) continue;
        ctx.beginPath();
        let started = false;
        for (const pt of poly) {
          const s = this.worldToScreen(pt[0], pt[1]);
          if (!started) {
            ctx.moveTo(s.x, s.y);
            started = true;
          } else {
            ctx.lineTo(s.x, s.y);
          }
        }
        ctx.stroke();
      }

      // Trilha ao vivo desta sessão
      const sess = (this.footprint.session_trail || []).filter((p) => p.layer === this.layer);
      if (sess.length >= 2) {
        ctx.strokeStyle = "rgba(55, 224, 194, 0.92)";
        ctx.beginPath();
        sess.forEach((p, idx) => {
          const s = this.worldToScreen(p.x, p.z);
          if (idx === 0) ctx.moveTo(s.x, s.y);
          else ctx.lineTo(s.x, s.y);
        });
        ctx.stroke();
      }
      ctx.restore();

      // Mortes
      const deaths = (this.footprint.deaths || []).filter((d) => d.layer === this.layer);
      const deadIcon = this._getIcon("death");
      for (const d of deaths) {
        if (d.x < tl.x - 100 || d.x > br.x + 100 || d.z < tl.z - 100 || d.z > br.z + 100) continue;
        const s = this.worldToScreen(d.x, d.z);
        if (deadIcon.state === "ok") {
          ctx.drawImage(deadIcon.img, s.x - 10, s.y - 10, 20, 20);
        } else {
          ctx.fillStyle = "#e85858";
          ctx.beginPath();
          ctx.arc(s.x, s.y, 4, 0, Math.PI * 2);
          ctx.fill();
        }
      }
    }

    _drawSelectedPath(ctx, pathObj) {
      ctx.save();
      ctx.strokeStyle = "#f2d16b";
      ctx.lineWidth = 3;
      ctx.setLineDash([7, 5]);
      if (pathObj.trail && pathObj.trail.length >= 2) {
        ctx.beginPath();
        pathObj.trail.forEach((pt, idx) => {
          const s = this.worldToScreen(pt.x, pt.z);
          if (idx === 0) ctx.moveTo(s.x, s.y);
          else ctx.lineTo(s.x, s.y);
        });
        ctx.stroke();
      } else if (pathObj.start && pathObj.end) {
        const a = this.worldToScreen(pathObj.start.x, pathObj.start.z);
        const b = this.worldToScreen(pathObj.end.x, pathObj.end.z);
        ctx.beginPath();
        ctx.moveTo(a.x, a.y);
        ctx.lineTo(b.x, b.y);
        ctx.stroke();
        ctx.fillStyle = "#37e0c2";
        ctx.beginPath();
        ctx.arc(a.x, a.y, 5, 0, Math.PI * 2);
        ctx.fill();
      }
      ctx.restore();
    }

    _drawWorldMarkers(ctx, tl, br) {
      const doneMap = (this.snapshot && this.snapshot.progress && this.snapshot.progress.done) || {};
      const foundMap = (this.snapshot && this.snapshot.progress && this.snapshot.progress.found) || {};
      const pad = 120 / this.zoom;

      for (const meta of CATEGORY_META) {
        if (!this.enabledCats.has(meta.key)) continue;
        const list = this.mapData[meta.key] || [];
        const doneArr = doneMap[meta.key] || [];
        const foundArr = foundMap[meta.key] || [];
        const defaultIcon = this._getIcon(meta.icon);

        for (let i = 0; i < list.length; i++) {
          const obj = list[i];
          const objLayer = obj.layer || "surface";
          if (objLayer !== this.layer) continue;

          const p = obj.position;
          if (!p) continue;

          const isDone = Boolean(doneArr[i]);
          const isFound = Boolean(foundArr[i]);

          if (this.hideCompleted && isDone && !meta.noHideCompleted) continue;
          if (this.mapMode === "spoiler_free" && !isDone && !isFound) continue;
          if (this.mapMode === "assist" && !isDone && !isFound && !this.isInAssistRadius(p.x, p.z, objLayer)) continue;

          if (p.x < tl.x - pad || p.x > br.x + pad || p.z < tl.z - pad || p.z > br.z + pad) continue;

          // Oculta locais menores quando muito afastado
          if (meta.key === "locations" && this.zoom < 0.22) continue;

          const s = this.worldToScreen(p.x, p.z);
          const isSel = this.selected && this.selected.kind === "world" && this.selected.cat === meta.key && this.selected.index === i;

          if (meta.key === "locations") {
            ctx.save();
            ctx.font = "600 12px 'Segoe UI', sans-serif";
            ctx.textAlign = "center";
            ctx.lineWidth = 3;
            ctx.strokeStyle = "rgba(8, 12, 16, 0.9)";
            ctx.strokeText(obj.display_name, s.x, s.y);
            ctx.fillStyle = isDone ? "#e6eef4" : "#95aab9";
            ctx.fillText(obj.display_name, s.x, s.y);
            ctx.restore();
            this.hitItems.push({
              sx: s.x,
              sy: s.y,
              item: { kind: "world", cat: meta.key, catLabel: meta.label, index: i, raw: obj, done: isDone, found: isFound },
            });
            continue;
          }

          const iconEntry = obj.icon ? this._getIcon(obj.icon) : defaultIcon;
          const sz = isSel ? 28 : this.zoom > 0.35 ? 24 : 19;
          ctx.save();
          if (isDone && !this.spoilerFree && !meta.noDim) ctx.globalAlpha = 0.48;
          if (isSel) {
            ctx.strokeStyle = "#f0c850";
            ctx.lineWidth = 2.5;
            ctx.beginPath();
            ctx.arc(s.x, s.y, sz * 0.65, 0, Math.PI * 2);
            ctx.stroke();
          }

          if (iconEntry.state === "ok") {
            ctx.drawImage(iconEntry.img, s.x - sz / 2, s.y - sz / 2, sz, sz);
          } else {
            ctx.fillStyle = meta.color;
            ctx.beginPath();
            ctx.arc(s.x, s.y, sz * 0.35, 0, Math.PI * 2);
            ctx.fill();
            ctx.strokeStyle = "#0b1116";
            ctx.lineWidth = 1.5;
            ctx.stroke();
          }

          // Indicador de santuário aberto mas ainda não concluído
          if (meta.key === "shrines" && isFound && !isDone) {
            ctx.fillStyle = "#f2a93b";
            ctx.beginPath();
            ctx.arc(s.x + sz * 0.35, s.y - sz * 0.35, 4, 0, Math.PI * 2);
            ctx.fill();
          }
          ctx.restore();

          this.hitItems.push({
            sx: s.x,
            sy: s.y,
            item: { kind: "world", cat: meta.key, catLabel: meta.label, index: i, raw: obj, done: isDone, found: isFound },
          });
        }
      }
    }

    _drawEntities(ctx, tl, br) {
      const layerIdx = LAYER_INDEX[this.layer] ?? 0;
      const names = this.entitiesData.names || [];
      const npcQuestsMap = this.entitiesData.npc_quests || {};
      const pad = 90 / this.zoom;
      const { nums: unlockedTowers } = this._getUnlockedTowerNums();
      const unlockedLightroots = (this.snapshot && this.snapshot.progress && this.snapshot.progress.done && this.snapshot.progress.done.lightroots) || [];
      const beginningOpen = this._isBeginningIslandVisited();
      const useIcons = this.zoom >= 0.16 || this.mapMode === "assist";
      const questNpcIcon = this._getIcon("entity_npc_quest");
      const nameFilter = this.entityNameFilter;

      for (const meta of ENTITY_META) {
        const hasCatOn = this.enabledEntities.has(meta.key);
        const onlyQuestNpcs = meta.key === "npcs" && !hasCatOn && this.showQuests && this.questsData && this.snapshot;
        const hasWikiFilter = nameFilter && nameFilter.cat === meta.key && nameFilter.names && nameFilter.names.size > 0;
        if (!hasCatOn && !onlyQuestNpcs && !hasWikiFilter) continue;

        const arr = this.entitiesData[meta.key] || [];
        const iconEntry = useIcons || hasWikiFilter || meta.key === "npcs" ? this._getIcon(meta.icon) : null;

        const visibleIndices = [];
        if (onlyQuestNpcs && !hasWikiFilter) {
          for (const keyIdx of Object.keys(npcQuestsMap)) {
            const i = parseInt(keyIdx, 10);
            const ent = arr[i];
            if (!ent || ent[3] !== layerIdx) continue;
            const x = ent[0];
            const z = ent[1];
            if (x < tl.x - pad || x > br.x + pad || z < tl.z - pad || z > br.z + pad) continue;
            if (!this.isEntityVisible(ent, this.layer, unlockedTowers, unlockedLightroots, beginningOpen)) continue;
            const avail = this.getAvailableNpcQuests(i);
            if (avail) visibleIndices.push(i);
          }
        } else {
          for (let i = 0; i < arr.length; i++) {
            const ent = arr[i];
            if (ent[3] !== layerIdx) continue;
            const nm = names[ent[4]] || "";
            if (hasWikiFilter && !nameFilter.names.has(nm)) continue;
            const x = ent[0];
            const z = ent[1];
            if (x < tl.x - pad || x > br.x + pad || z < tl.z - pad || z > br.z + pad) continue;
            if (!(hasWikiFilter && nameFilter.showAll) && !this.isEntityVisible(ent, this.layer, unlockedTowers, unlockedLightroots, beginningOpen)) continue;
            visibleIndices.push(i);
          }
        }

        const step = !useIcons && !onlyQuestNpcs && !hasWikiFilter && visibleIndices.length > 2200 ? Math.ceil(visibleIndices.length / 2200) : 1;
        for (let k = 0; k < visibleIndices.length; k += step) {
          const i = visibleIndices[k];
          const ent = arr[i];
          const x = ent[0];
          const z = ent[1];
          const y = ent[2];
          const name = names[ent[4]] || meta.singular;
          const count = ent[5] || 1;
          const s = this.worldToScreen(x, z);
          const availQuests = meta.key === "npcs" && this.showQuests ? this.getAvailableNpcQuests(i) : null;
          const isQuestNpc = Boolean(availQuests && availQuests.length);
          const isWikiMatch = Boolean(hasWikiFilter && nameFilter.names.has(name));
          const isSel = this.selected && this.selected.kind === "entity" && this.selected.cat === meta.key && this.selected.index === i;

          if (!useIcons && !isSel && !isQuestNpc && !isWikiMatch) {
            ctx.fillStyle = meta.color;
            ctx.beginPath();
            ctx.arc(s.x, s.y, 3, 0, Math.PI * 2);
            ctx.fill();
            continue;
          }

          const baseSz = isSel ? 24 : this.zoom > 0.35 ? 20 : 17;
          const sz = isQuestNpc || isWikiMatch ? baseSz + 4 : baseSz;
          const chosenIcon = isQuestNpc ? questNpcIcon : iconEntry;
          ctx.save();
          if (isWikiMatch) {
            ctx.fillStyle = "rgba(229, 195, 101, 0.24)";
            ctx.beginPath();
            ctx.arc(s.x, s.y, sz * 0.85, 0, Math.PI * 2);
            ctx.fill();
            ctx.strokeStyle = "#e5c365";
            ctx.lineWidth = 2;
            ctx.stroke();
          }
          if (isSel) {
            ctx.strokeStyle = "#f0c850";
            ctx.lineWidth = 2.5;
            ctx.beginPath();
            ctx.arc(s.x, s.y, sz * 0.65, 0, Math.PI * 2);
            ctx.stroke();
          }
          if (chosenIcon && chosenIcon.state === "ok") {
            ctx.drawImage(chosenIcon.img, s.x - sz / 2, s.y - sz / 2, sz, sz);
          } else {
            ctx.fillStyle = isQuestNpc ? "#ffd240" : meta.color;
            ctx.beginPath();
            ctx.arc(s.x, s.y, isQuestNpc ? 6.5 : 4.5, 0, Math.PI * 2);
            ctx.fill();
            ctx.strokeStyle = "#0b1116";
            ctx.lineWidth = 1.5;
            ctx.stroke();
          }
          if (count > 1 && this.zoom >= 0.25 && !isQuestNpc) {
            ctx.font = "700 9px Consolas, monospace";
            ctx.textAlign = "center";
            const badgeText = `x${count}`;
            ctx.fillStyle = "rgba(11, 17, 22, 0.9)";
            ctx.fillRect(s.x + 3, s.y + 1, badgeText.length * 6 + 4, 11);
            ctx.fillStyle = "#e6eef4";
            ctx.fillText(badgeText, s.x + 5 + badgeText.length * 3, s.y + 9);
          }
          ctx.restore();

          this.hitItems.push({
            sx: s.x,
            sy: s.y,
            item: {
              kind: "entity",
              cat: meta.key,
              catLabel: isQuestNpc ? tr("ent.questNpcCat") : tr("ent." + meta.key),
              singular: isQuestNpc ? tr("ent.questNpcSingular") : tr("ent." + meta.key + ".singular"),
              index: i,
              display_name: name,
              count,
              quests: availQuests,
              layer: this.layer,
              position: { x, y, z },
            },
          });
        }
      }
    }

    _drawQuestMarkers(ctx, tl, br) {
      const quests = this.questsData.quests || [];
      const states = this.snapshot.quests || {};
      for (const q of quests) {
        const st = states[q.id];
        if (!st || st.status !== "active") continue;
        const pts = st.points || [];
        for (const pt of pts) {
          const lyr = pt[1] < -400 ? "depths" : pt[1] > 680 ? "sky" : "surface";
          if (lyr !== this.layer) continue;
          const s = this.worldToScreen(pt[0], pt[2]);
          ctx.save();
          ctx.fillStyle = "#e5c365";
          ctx.strokeStyle = "#111a21";
          ctx.lineWidth = 2;
          ctx.beginPath();
          ctx.arc(s.x, s.y, 9, 0, Math.PI * 2);
          ctx.fill();
          ctx.stroke();
          ctx.fillStyle = "#111a21";
          ctx.font = "bold 11px sans-serif";
          ctx.textAlign = "center";
          ctx.textBaseline = "middle";
          ctx.fillText("!", s.x, s.y + 0.5);
          ctx.restore();

          this.hitItems.push({
            sx: s.x,
            sy: s.y,
            item: {
              kind: "quest",
              raw: q,
              state: st,
              position: { x: pt[0], y: pt[1], z: pt[2] },
              layer: lyr,
            },
          });
        }
      }
    }

    _drawGamePinsAndStamps(ctx) {
      const m = (this.live && this.live.map) || (this.snapshot && this.snapshot.map);
      if (!m) return;

      for (const p of m.pins || []) {
        if ((p.layer || "surface") !== this.layer) continue;
        const s = this.worldToScreen(p.x, p.z);
        const icon = this._getIcon(`pin_${p.type}`);
        ctx.save();
        if (icon.state === "ok") {
          ctx.shadowColor = "rgba(0, 0, 0, 0.7)";
          ctx.shadowBlur = 6;
          ctx.drawImage(icon.img, s.x - 16, s.y - 30, 32, 32);
        } else {
          ctx.fillStyle = "#37e0c2";
          ctx.beginPath();
          ctx.arc(s.x, s.y, 7, 0, Math.PI * 2);
          ctx.fill();
        }
        ctx.restore();
        this.hitItems.push({
          sx: s.x,
          sy: s.y - 10,
          item: { kind: "pin", raw: p, position: { x: p.x, y: p.y, z: p.z }, layer: p.layer },
        });
      }

      for (const st of m.stamps || []) {
        if ((st.layer || "surface") !== this.layer) continue;
        const s = this.worldToScreen(st.x, st.z);
        const icon = this._getIcon(`stamp_${st.type}`);
        if (icon.state === "ok") {
          ctx.drawImage(icon.img, s.x - 11, s.y - 11, 22, 22);
        } else {
          ctx.fillStyle = "#e5c365";
          ctx.fillRect(s.x - 5, s.y - 5, 10, 10);
        }
        this.hitItems.push({
          sx: s.x,
          sy: s.y,
          item: { kind: "stamp", raw: st, position: { x: st.x, y: 0, z: st.z }, layer: st.layer },
        });
      }
    }

    _drawUserMarkers(ctx) {
      for (const mk of this.userMarkers) {
        if ((mk.layer || "surface") !== this.layer) continue;
        const s = this.worldToScreen(mk.x, mk.z);
        ctx.save();
        ctx.fillStyle = mk.color || "#f0c850";
        ctx.strokeStyle = "#0b1116";
        ctx.lineWidth = 2;
        ctx.beginPath();
        ctx.arc(s.x, s.y, 9, 0, Math.PI * 2);
        ctx.fill();
        ctx.stroke();

        ctx.font = "600 11px 'Segoe UI', sans-serif";
        ctx.textAlign = "center";
        ctx.lineWidth = 3;
        ctx.strokeStyle = "rgba(8, 12, 16, 0.92)";
        ctx.strokeText(mk.title, s.x, s.y - 14);
        ctx.fillStyle = "#fff";
        ctx.fillText(mk.title, s.x, s.y - 14);
        ctx.restore();

        this.hitItems.push({
          sx: s.x,
          sy: s.y,
          item: { kind: "custom", raw: mk, position: { x: mk.x, y: 0, z: mk.z }, layer: mk.layer },
        });
      }
    }

    _drawPlayer(ctx) {
      const player = (this.live && this.live.player) || (this.snapshot && this.snapshot.player);
      if (!player || !player.pos) return;
      const pos = this.linkSmooth || { x: player.pos[0], z: player.pos[2], heading: player.heading || 0 };
      const s = this.worldToScreen(pos.x, pos.z);
      const sameLayer = (player.layer || "surface") === this.layer;

      ctx.save();
      ctx.translate(s.x, s.y);
      if (!sameLayer) ctx.globalAlpha = 0.4;

      // Halo
      ctx.fillStyle = "rgba(55, 224, 194, 0.25)";
      ctx.beginPath();
      ctx.arc(0, 0, 16, 0, Math.PI * 2);
      ctx.fill();

      // Rotação: heading 0° = Norte (-Z, para cima na tela), sentido horário
      // No modo Heading-Up, soma _viewRotationRad (-heading) para Link apontar sempre para cima (0°)
      const ang = ((pos.heading || 0) * Math.PI) / 180 + (this._projectRotated ? this._viewRotationRad : 0);
      ctx.rotate(ang);

      ctx.fillStyle = "#ffd640";
      ctx.strokeStyle = "#0b1116";
      ctx.lineWidth = 2;
      ctx.beginPath();
      ctx.moveTo(0, -12);
      ctx.lineTo(9, 10);
      ctx.lineTo(0, 5);
      ctx.lineTo(-9, 10);
      ctx.closePath();
      ctx.fill();
      ctx.stroke();

      ctx.restore();
    }

    _drawNorthBadge(ctx, w, h, rotRad) {
      const cx = w / 2;
      const cy = h / 2;
      const dirX = Math.sin(rotRad);
      const dirY = -Math.cos(rotRad);
      const pad = 16;
      const maxX = Math.max(12, cx - pad);
      const maxY = Math.max(12, cy - pad);
      const tx = Math.abs(dirX) > 1e-4 ? maxX / Math.abs(dirX) : Infinity;
      const ty = Math.abs(dirY) > 1e-4 ? maxY / Math.abs(dirY) : Infinity;
      const dist = Math.min(tx, ty);
      const bx = cx + dirX * dist;
      const by = cy + dirY * dist;

      ctx.save();
      ctx.fillStyle = "rgba(10, 17, 22, 0.9)";
      ctx.strokeStyle = "#ff5f68";
      ctx.lineWidth = 1.6;
      ctx.beginPath();
      ctx.arc(bx, by, 9.5, 0, Math.PI * 2);
      ctx.fill();
      ctx.stroke();
      ctx.fillStyle = "#ff858c";
      ctx.font = "800 10px 'Segoe UI', sans-serif";
      ctx.textAlign = "center";
      ctx.textBaseline = "middle";
      ctx.fillText("N", bx, by + 0.5);
      ctx.restore();
    }
  }

  return { MapController, CATEGORY_META, ENTITY_META, LAYER_LABELS, LAYER_INDEX };
})();
