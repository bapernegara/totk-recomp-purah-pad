/* Navegação completa por controle (SDL3/XInput nativo + Gamepad API) para Purah Pad e Editor de Overlay. */
window.PurahGamepad = (function () {
  "use strict";

  const DEADZONE = 0.22;
  const REPEAT_INITIAL_MS = 300;
  const REPEAT_RATE_MS = 105;

  const BTN = {
    A: 0, B: 1, X: 2, Y: 3,
    LB: 4, RB: 5, LT: 6, RT: 7,
    BACK: 8, START: 9, L3: 10, R3: 11,
    UP: 12, DOWN: 13, LEFT: 14, RIGHT: 15,
  };

  class GamepadController {
    constructor(opts) {
      this.opts = opts || {};
      this.active = false;
      this.enabled = true;
      this.showPrompts = true;
      this._prevBtns = new Map();
      this._dirHoldTs = 0;
      this._dirLastFireTs = 0;
      this._lastDir = null;
      this._focusedEl = null;
      this._lastFrame = 0;
      this._promptBar = null;
      this._lastModeKey = "";
      this._nativePad = null; // pushed from purah_host.dll (SDL3/XInput)

      window.__purahOnNativePad = (pkt) => {
        if (!pkt || typeof pkt !== "object") return;
        this._nativePad = pkt;
        if (pkt.connected && pkt.active) {
          this.active = true;
          this._updatePromptBar();
        } else if (!pkt.active) {
          this._prevBtns.clear();
          this._lastDir = null;
        }
      };

      window.addEventListener("gamepadconnected", () => {
        this.active = true;
        this._updatePromptBar();
      });
      window.addEventListener("gamepaddisconnected", () => {
        const pads = navigator.getGamepads ? Array.from(navigator.getGamepads()).filter(Boolean) : [];
        if (!pads.length && (!this._nativePad || !this._nativePad.connected)) {
          this.active = false;
          this.clearFocus();
          this._updatePromptBar();
        }
      });
      window.addEventListener("mousedown", () => this.clearFocus());
      requestAnimationFrame((t) => this._loop(t));
    }

    setShowPrompts(val) {
      this.showPrompts = Boolean(val);
      this._updatePromptBar();
    }

    focusFirstInTab() {
      const tab = this.opts.getActiveTab ? this.opts.getActiveTab() : "map";
      if (tab === "map") {
        this.clearFocus();
        return;
      }
      setTimeout(() => {
        const c = document.getElementById(`view-${tab}`);
        if (!c) return;
        const first = this._focusables(c)[0];
        if (first) this._setFocus(first);
      }, 30);
    }

    clearFocus() {
      if (this._focusedEl) {
        this._focusedEl.classList.remove("gp-focus");
        this._focusedEl = null;
      }
      if (this.opts.mapCtrl && this.opts.mapCtrl.showCrosshair) {
        this.opts.mapCtrl.showCrosshair = false;
        this.opts.mapCtrl.dirty = true;
      }
    }

    _getPromptBar() {
      if (!this._promptBar) this._promptBar = document.getElementById("gamepad-bar");
      return this._promptBar;
    }

    _t(key, fallback) {
      if (window.PurahI18n) {
        const v = window.PurahI18n.t(key);
        if (v && v !== key) return v;
      }
      return fallback;
    }

    _updatePromptBar() {
      const bar = this._getPromptBar();
      if (!bar) return;
      const passive = document.body.classList.contains("overlay-passive");
      const editing = document.body.classList.contains("overlay-editing");
      const show = this.active && this.showPrompts && !passive && !editing;
      bar.classList.toggle("hidden", !show);
      if (!show) return;

      const ctxMode = this._getContextMode();
      if (ctxMode === this._lastModeKey) return;
      this._lastModeKey = ctxMode;

      const chips = ctxMode === "map"
        ? [
            ["D-Pad/L", this._t("gp.move", "Menus")],
            ["R", this._t("gp.panMap", "Move Map")],
            ["R3", this._t("gp.pin", "Pin")],
            ["LT/RT", this._t("gp.zoom", "Zoom")],
            ["A", this._t("gp.select", "Select")],
            ["X", this._t("gp.layer", "Layer")],
            ["Y", this._t("gp.center", "Link")],
            ["LB/RB", this._t("gp.tabs", "Tabs")],
            ["B", this._t("gp.back", "Back")],
          ]
        : [
            ["D-Pad/L", this._t("gp.move", "Navigate")],
            ["LT/RT", this._t("gp.subcat", "Filter")],
            ["A", this._t("gp.confirm", "Confirm")],
            ["LB/RB", this._t("gp.tabs", "Tabs")],
            ["Start", this._t("gp.settings", "Settings")],
            ["B", this._t("gp.back", "Back")],
          ];

      bar.innerHTML = chips
        .map(([k, lbl]) => `<span class="gp-chip"><kbd>${k}</kbd>${lbl}</span>`)
        .join("");
    }

    _isVisible(el) {
      if (!el || el.disabled) return false;
      if (el.offsetParent === null && getComputedStyle(el).position !== "fixed") return false;
      const r = el.getBoundingClientRect();
      return r.width > 4 && r.height > 4;
    }

    _getActiveContainer() {
      const settings = document.getElementById("settings-modal");
      if (settings && !settings.classList.contains("hidden")) return settings;
      const lightbox = document.getElementById("photo-lightbox");
      if (lightbox && !lightbox.classList.contains("hidden")) return lightbox;
      const tab = this.opts.getActiveTab ? this.opts.getActiveTab() : "map";
      // On Map tab, expose the full view so Left Stick / D-Pad moves cleanly across Sidebar, Toolbar, Nearby & Detail drawers
      return document.getElementById(`view-${tab}`) || document.body;
    }

    _getContextMode() {
      const settings = document.getElementById("settings-modal");
      if (settings && !settings.classList.contains("hidden")) return "menu";
      const tab = this.opts.getActiveTab ? this.opts.getActiveTab() : "map";
      return tab === "map" ? "map" : "menu";
    }

    _focusables(container) {
      const sel = "button:not([disabled]), select:not([disabled]), input:not([type='hidden']):not([disabled]), .inv-card, .quest-row, .archive-card, .wiki-card, .cat-row, .nearby-item";
      return Array.from(container.querySelectorAll(sel)).filter((el) => this._isVisible(el));
    }

    _setFocus(el) {
      if (this._focusedEl && this._focusedEl !== el) {
        this._focusedEl.classList.remove("gp-focus");
      }
      this._focusedEl = el || null;
      if (this._focusedEl) {
        this._focusedEl.classList.add("gp-focus");
        this._focusedEl.scrollIntoView({ block: "nearest", inline: "nearest" });
        const tab = this.opts.getActiveTab ? this.opts.getActiveTab() : "map";
        if (tab !== "map" && this.opts.mapCtrl && this.opts.mapCtrl.showCrosshair) {
          this.opts.mapCtrl.showCrosshair = false;
          this.opts.mapCtrl.dirty = true;
        }
      }
      this._updatePromptBar();
    }

    _cyclePillBar(container, delta) {
      const bar = container.querySelector(".pill-bar");
      if (!bar) return false;
      const pills = Array.from(bar.querySelectorAll(".pill, button")).filter((el) => this._isVisible(el));
      if (pills.length < 2) return false;
      let cur = pills.findIndex((p) => p.classList.contains("active"));
      if (cur < 0) cur = 0;
      const next = pills[(cur + delta + pills.length) % pills.length];
      next.click();
      return true;
    }

    _moveSpatialFocus(dir, container) {
      const items = this._focusables(container);
      if (!items.length) return false;
      if (!this._focusedEl || !container.contains(this._focusedEl) || !this._isVisible(this._focusedEl)) {
        this._setFocus(items[0]);
        return true;
      }

      if (this._focusedEl.tagName === "INPUT" && this._focusedEl.type === "range" && (dir === "left" || dir === "right")) {
        const step = Number(this._focusedEl.step) || 1;
        const min = Number(this._focusedEl.min) || 0;
        const max = Number(this._focusedEl.max) || 100;
        const cur = Number(this._focusedEl.value) || 0;
        const next = Math.max(min, Math.min(max, cur + (dir === "right" ? step : -step)));
        if (next !== cur) {
          this._focusedEl.value = String(next);
          this._focusedEl.dispatchEvent(new Event("input", { bubbles: true }));
          this._focusedEl.dispatchEvent(new Event("change", { bubbles: true }));
        }
        return true;
      }

      const cur = this._focusedEl.getBoundingClientRect();
      const cx = cur.left + cur.width / 2;
      const cy = cur.top + cur.height / 2;
      let best = null;
      let bestScore = Infinity;

      for (const el of items) {
        if (el === this._focusedEl) continue;
        const r = el.getBoundingClientRect();
        const ex = r.left + r.width / 2;
        const ey = r.top + r.height / 2;
        const dx = ex - cx;
        const dy = ey - cy;

        let valid = false;
        let primary = 0;
        let ortho = 0;
        if (dir === "up" && dy < -8) { valid = true; primary = -dy; ortho = Math.abs(dx); }
        if (dir === "down" && dy > 8) { valid = true; primary = dy; ortho = Math.abs(dx); }
        if (dir === "left" && dx < -8) { valid = true; primary = -dx; ortho = Math.abs(dy); }
        if (dir === "right" && dx > 8) { valid = true; primary = dx; ortho = Math.abs(dy); }
        if (!valid) continue;

        const score = primary + ortho * 2.2;
        if (score < bestScore) {
          bestScore = score;
          best = el;
        }
      }

      if (best) {
        this._setFocus(best);
        return true;
      }
      return false;
    }

    _activateFocused() {
      const el = this._focusedEl;
      if (!el || !this._isVisible(el)) return false;
      if (el.tagName === "SELECT") {
        const idx = (el.selectedIndex + 1) % el.options.length;
        el.selectedIndex = idx;
        el.dispatchEvent(new Event("change", { bubbles: true }));
        return true;
      }
      if (el.tagName === "INPUT" && el.type === "checkbox") {
        el.checked = !el.checked;
        el.dispatchEvent(new Event("change", { bubbles: true }));
        return true;
      }
      el.click();
      return true;
    }

    _readUnifiedPad() {
      // Prefer native SDL3/XInput state pushed by purah_host.dll (works without browser click focus)
      if (this._nativePad && this._nativePad.connected && this._nativePad.active) {
        const m = this._nativePad.buttons || 0;
        return {
          pressed: (idx) => (m & (1 << idx)) !== 0,
          lx: this._nativePad.axes[0] || 0,
          ly: this._nativePad.axes[1] || 0,
          rx: this._nativePad.axes[2] || 0,
          ry: this._nativePad.axes[3] || 0,
          lt: this._nativePad.lt || 0,
          rt: this._nativePad.rt || 0,
        };
      }
      // Fallback to browser Gamepad API when running in Edge/Chrome
      if (navigator.getGamepads && !window.__PURAH_NATIVE__) {
        const pads = navigator.getGamepads();
        for (let i = 0; i < pads.length; i++) {
          const p = pads[i];
          if (p && p.connected) {
            return {
              pressed: (idx) => Boolean(p.buttons[idx] && p.buttons[idx].pressed),
              lx: p.axes[0] || 0,
              ly: p.axes[1] || 0,
              rx: p.axes[2] || 0,
              ry: p.axes[3] || 0,
              lt: p.buttons[BTN.LT] ? p.buttons[BTN.LT].value : 0,
              rt: p.buttons[BTN.RT] ? p.buttons[BTN.RT].value : 0,
            };
          }
        }
      }
      return null;
    }

    _loop(now) {
      const dt = this._lastFrame ? Math.min(0.05, (now - this._lastFrame) / 1000) : 1 / 60;
      this._lastFrame = now;

      if (this.enabled && !document.body.classList.contains("overlay-passive")) {
        const pad = this._readUnifiedPad();
        if (pad) {
          this._pollPad(pad, now, dt);
        }
      }
      requestAnimationFrame((t) => this._loop(t));
    }

    _justPressed(pad, idx) {
      const cur = pad.pressed(idx);
      const prev = Boolean(this._prevBtns.get(idx));
      this._prevBtns.set(idx, cur);
      return cur && !prev;
    }

    _pollPad(pad, now, dt) {
      if (window.__purahPadRecording) return;

      const lx = Math.abs(pad.lx) > DEADZONE ? pad.lx : 0;
      const ly = Math.abs(pad.ly) > DEADZONE ? pad.ly : 0;
      const rx = Math.abs(pad.rx) > DEADZONE ? pad.rx : 0;
      const ry = Math.abs(pad.ry) > DEADZONE ? pad.ry : 0;
      const lt = pad.lt > 0.15 ? pad.lt : 0;
      const rt = pad.rt > 0.15 ? pad.rt : 0;

      // Dedicated Overlay Layout Editor controller mode
      if (document.body.classList.contains("overlay-editing") && this.opts.onEditorPad) {
        let dl = 0, dy = 0;
        if (pad.pressed(BTN.LEFT)) dl -= 1;
        if (pad.pressed(BTN.RIGHT)) dl += 1;
        if (pad.pressed(BTN.UP)) dy -= 1;
        if (pad.pressed(BTN.DOWN)) dy += 1;
        this.opts.onEditorPad({
          dt,
          moveX: lx !== 0 ? lx : dl,
          moveY: ly !== 0 ? ly : dy,
          sizeX: rx,
          sizeY: ry !== 0 ? ry : (rt - lt),
          lb: this._justPressed(pad, BTN.LB),
          rb: this._justPressed(pad, BTN.RB),
          a: this._justPressed(pad, BTN.A),
          b: this._justPressed(pad, BTN.B),
          x: this._justPressed(pad, BTN.X),
          y: this._justPressed(pad, BTN.Y),
          start: this._justPressed(pad, BTN.START),
        });
        return;
      }

      const tab = this.opts.getActiveTab ? this.opts.getActiveTab() : "map";
      const mapCtrl = this.opts.mapCtrl;
      const settingsModal = document.getElementById("settings-modal");
      const settingsOpen = settingsModal && !settingsModal.classList.contains("hidden");
      const lightbox = document.getElementById("photo-lightbox");
      const lightboxOpen = lightbox && !lightbox.classList.contains("hidden");

      if (this._justPressed(pad, BTN.LB) && !settingsOpen && !lightboxOpen) {
        this.clearFocus();
        if (this.opts.cycleTab) this.opts.cycleTab(-1);
        this.focusFirstInTab();
        this._updatePromptBar();
      }
      if (this._justPressed(pad, BTN.RB) && !settingsOpen && !lightboxOpen) {
        this.clearFocus();
        if (this.opts.cycleTab) this.opts.cycleTab(1);
        this.focusFirstInTab();
        this._updatePromptBar();
      }
      if (this._justPressed(pad, BTN.START)) {
        if (this.opts.toggleSettings) this.opts.toggleSettings();
        setTimeout(() => {
          const modal = document.getElementById("settings-modal");
          if (modal && !modal.classList.contains("hidden")) {
            const first = this._focusables(modal)[0];
            if (first) this._setFocus(first);
          } else {
            this.clearFocus();
          }
          this._updatePromptBar();
        }, 30);
      }

      // Direction input: Left Stick + D-Pad are 100% dedicated to navigating menus & UI controls!
      let dir = null;
      if (pad.pressed(BTN.UP) || ly < -0.55) dir = "up";
      else if (pad.pressed(BTN.DOWN) || ly > 0.55) dir = "down";
      else if (pad.pressed(BTN.LEFT) || lx < -0.55) dir = "left";
      else if (pad.pressed(BTN.RIGHT) || lx > 0.55) dir = "right";

      let dirFire = false;
      if (dir) {
        if (dir !== this._lastDir) {
          this._lastDir = dir;
          this._dirHoldTs = now;
          this._dirLastFireTs = now;
          dirFire = true;
        } else if (now - this._dirHoldTs > REPEAT_INITIAL_MS && now - this._dirLastFireTs > REPEAT_RATE_MS) {
          this._dirLastFireTs = now;
          dirFire = true;
        }
      } else {
        this._lastDir = null;
      }

      const ltEdge = this._justPressed(pad, BTN.LT);
      const rtEdge = this._justPressed(pad, BTN.RT);
      const onMapView = tab === "map" && !settingsOpen && !lightboxOpen;

      // Right Stick + R3 + LT/RT + X/Y are 100% dedicated to the Map (works even while a menu button is focused!)
      if (onMapView && mapCtrl) {
        if (rx !== 0 || ry !== 0) {
          const panSpeed = 560;
          mapCtrl.panBy(rx * panSpeed * dt, ry * panSpeed * dt);
          if (!mapCtrl.showCrosshair) {
            mapCtrl.showCrosshair = true;
            mapCtrl.dirty = true;
          }
        }
        const zoomDelta = (rt - lt) * 1.65;
        if (Math.abs(zoomDelta) > 0.08) {
          mapCtrl.zoomCenter(Math.exp(zoomDelta * dt));
        }
        if (this._justPressed(pad, BTN.R3)) {
          mapCtrl.showCrosshair = true;
          mapCtrl.openMarkerAtCenter();
          setTimeout(() => {
            const detail = document.getElementById("map-detail");
            if (detail && !detail.classList.contains("hidden")) {
              const first = this._focusables(detail)[0];
              if (first) this._setFocus(first);
            }
          }, 30);
          this._updatePromptBar();
          return;
        }
        if (this._justPressed(pad, BTN.L3)) {
          mapCtrl.selectAtCenter();
          const detail = document.getElementById("map-detail");
          if (detail && !detail.classList.contains("hidden")) {
            const first = this._focusables(detail)[0];
            if (first) this._setFocus(first);
          } else {
            mapCtrl.recenterOnLink();
          }
        }
        if (this._justPressed(pad, BTN.X) && this.opts.cycleLayer) {
          this.opts.cycleLayer();
        }
        if (this._justPressed(pad, BTN.Y)) {
          mapCtrl.recenterOnLink();
        }
      }

      // Menu Navigation (Left Stick + D-Pad + A + B) across ALL tabs including Map menus
      const container = this._getActiveContainer();
      if (!onMapView && !settingsOpen && !lightboxOpen && (ltEdge || rtEdge)) {
        this._cyclePillBar(container, rtEdge ? 1 : -1);
      }
      if (dirFire && dir) {
        if (onMapView && (!this._focusedEl || !container.contains(this._focusedEl) || !this._isVisible(this._focusedEl))) {
          const detail = document.getElementById("map-detail");
          const nearby = document.getElementById("map-nearby");
          const toolbar = document.querySelector("#view-map .map-toolbar");
          const sidebar = document.getElementById("map-sidebar");
          const prefOrder = [detail, nearby, toolbar, sidebar].filter((el) => el && this._isVisible(el));
          let picked = null;
          for (const sec of prefOrder) {
            const f = this._focusables(sec)[0];
            if (f) { picked = f; break; }
          }
          if (picked) this._setFocus(picked);
          else this._moveSpatialFocus(dir, container);
        } else {
          this._moveSpatialFocus(dir, container);
        }
      }
      if (this._justPressed(pad, BTN.A)) {
        if (onMapView && (!this._focusedEl || !this._isVisible(this._focusedEl)) && mapCtrl) {
          mapCtrl.selectAtCenter();
          const detail = document.getElementById("map-detail");
          if (detail && !detail.classList.contains("hidden")) {
            const first = this._focusables(detail)[0];
            if (first) this._setFocus(first);
          } else {
            const toolbar = document.querySelector("#view-map .map-toolbar");
            const first = toolbar ? this._focusables(toolbar)[0] : this._focusables(container)[0];
            if (first) this._setFocus(first);
          }
        } else if (!this._focusedEl || !this._isVisible(this._focusedEl)) {
          const first = this._focusables(container)[0];
          if (first) this._setFocus(first);
        } else {
          this._activateFocused();
        }
      }
      if (this._justPressed(pad, BTN.B)) {
        if (settingsOpen) {
          if (this.opts.toggleSettings) this.opts.toggleSettings(false);
          this.clearFocus();
        } else if (lightboxOpen) {
          lightbox.classList.add("hidden");
          this.clearFocus();
        } else if (tab === "map") {
          const detail = document.getElementById("map-detail");
          const nearby = document.getElementById("map-nearby");
          if (detail && !detail.classList.contains("hidden")) {
            detail.classList.add("hidden");
            if (mapCtrl) { mapCtrl.selected = null; mapCtrl.dirty = true; }
            this.clearFocus();
          } else if (nearby && !nearby.classList.contains("hidden") && this._focusedEl && nearby.contains(this._focusedEl)) {
            if (this.opts.toggleNearby) this.opts.toggleNearby(false);
            this.clearFocus();
          } else if (this.opts.onBack) {
            this.opts.onBack();
          }
        } else if (this.opts.onBack) {
          this.opts.onBack();
        }
      }
      this._updatePromptBar();
    }
  }

  return { GamepadController };
})();
