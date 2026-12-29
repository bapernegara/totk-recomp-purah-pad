/* Navegação completa por controle (Gamepad API) para o Purah Pad e Overlay. */
window.PurahGamepad = (function () {
  "use strict";

  const DEADZONE = 0.22;
  const REPEAT_INITIAL_MS = 320;
  const REPEAT_RATE_MS = 110;

  // Standard Gamepad mapping (Xbox / Switch Pro / DualSense via Chromium/WebView2)
  const BTN = {
    A: 0,
    B: 1,
    X: 2,
    Y: 3,
    LB: 4,
    RB: 5,
    LT: 6,
    RT: 7,
    BACK: 8,
    START: 9,
    L3: 10,
    R3: 11,
    UP: 12,
    DOWN: 13,
    LEFT: 14,
    RIGHT: 15,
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

      window.addEventListener("gamepadconnected", () => {
        this.active = true;
        this._updatePromptBar();
      });
      window.addEventListener("gamepaddisconnected", () => {
        const pads = navigator.getGamepads ? Array.from(navigator.getGamepads()).filter(Boolean) : [];
        if (!pads.length) {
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
      const show = this.active && this.showPrompts && !document.body.classList.contains("overlay-hud-passive");
      bar.classList.toggle("hidden", !show);
      if (!show) return;

      const ctxMode = this._getContextMode();
      if (ctxMode === this._lastModeKey) return;
      this._lastModeKey = ctxMode;

      const chips = ctxMode === "map"
        ? [
            ["L", this._t("gp.pan", "Pan")],
            ["LT/RT", this._t("gp.zoom", "Zoom")],
            ["A", this._t("gp.select", "Select")],
            ["X", this._t("gp.layer", "Layer")],
            ["Y", this._t("gp.center", "Link")],
            ["LB/RB", this._t("gp.tabs", "Tabs")],
            ["Start", this._t("gp.settings", "Settings")],
            ["B", this._t("gp.back", "Back")],
          ]
        : [
            ["D-Pad/L", this._t("gp.move", "Navigate")],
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
      const detail = document.getElementById("map-detail");
      if (detail && !detail.classList.contains("hidden") && this._focusedEl && detail.contains(this._focusedEl)) return detail;
      const nearby = document.getElementById("map-nearby");
      if (nearby && !nearby.classList.contains("hidden") && this._focusedEl && nearby.contains(this._focusedEl)) return nearby;
      const sidebar = document.getElementById("map-sidebar");
      if (sidebar && !sidebar.classList.contains("collapsed") && this._focusedEl && sidebar.contains(this._focusedEl)) return sidebar;
      const tab = this.opts.getActiveTab ? this.opts.getActiveTab() : "map";
      return document.getElementById(`view-${tab}`) || document.body;
    }

    _getContextMode() {
      const settings = document.getElementById("settings-modal");
      if (settings && !settings.classList.contains("hidden")) return "menu";
      const tab = this.opts.getActiveTab ? this.opts.getActiveTab() : "map";
      if (tab === "map" && (!this._focusedEl || this._focusedEl === document.body)) return "map";
      return "menu";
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
        if (this.opts.mapCtrl && this.opts.mapCtrl.showCrosshair) {
          this.opts.mapCtrl.showCrosshair = false;
          this.opts.mapCtrl.dirty = true;
        }
      }
      this._updatePromptBar();
    }

    _moveSpatialFocus(dir, container) {
      const items = this._focusables(container);
      if (!items.length) return false;
      if (!this._focusedEl || !container.contains(this._focusedEl) || !this._isVisible(this._focusedEl)) {
        this._setFocus(items[0]);
        return true;
      }

      // Range slider left/right adjustment directly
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

    _loop(now) {
      const dt = this._lastFrame ? Math.min(0.05, (now - this._lastFrame) / 1000) : 1 / 60;
      this._lastFrame = now;

      if (this.enabled && navigator.getGamepads && !document.body.classList.contains("overlay-hud-passive")) {
        const pads = navigator.getGamepads();
        let pad = null;
        for (let i = 0; i < pads.length; i++) {
          if (pads[i] && pads[i].connected) {
            pad = pads[i];
            break;
          }
        }
        if (pad) {
          this._pollPad(pad, now, dt);
        }
      }
      requestAnimationFrame((t) => this._loop(t));
    }

    _justPressed(pad, idx) {
      const cur = Boolean(pad.buttons[idx] && pad.buttons[idx].pressed);
      const prev = Boolean(this._prevBtns.get(idx));
      this._prevBtns.set(idx, cur);
      return cur && !prev;
    }

    _isHeld(pad, idx) {
      return Boolean(pad.buttons[idx] && pad.buttons[idx].pressed);
    }

    _pollPad(pad, now, dt) {
      const lx = Math.abs(pad.axes[0] || 0) > DEADZONE ? pad.axes[0] : 0;
      const ly = Math.abs(pad.axes[1] || 0) > DEADZONE ? pad.axes[1] : 0;
      const ry = Math.abs(pad.axes[3] || 0) > DEADZONE ? pad.axes[3] : 0;
      const lt = pad.buttons[BTN.LT] ? pad.buttons[BTN.LT].value : 0;
      const rt = pad.buttons[BTN.RT] ? pad.buttons[BTN.RT].value : 0;

      const pressedAny = pad.buttons.some((b) => b && b.pressed) || lx !== 0 || ly !== 0 || ry !== 0 || lt > 0.2 || rt > 0.2;
      if (pressedAny && !this.active) {
        this.active = true;
        this._updatePromptBar();
      }

      const tab = this.opts.getActiveTab ? this.opts.getActiveTab() : "map";
      const mapCtrl = this.opts.mapCtrl;
      const settingsOpen = !document.getElementById("settings-modal").classList.contains("hidden");

      // Global LB / RB tab switching
      if (this._justPressed(pad, BTN.LB) && !settingsOpen) {
        this.clearFocus();
        if (this.opts.cycleTab) this.opts.cycleTab(-1);
        this._updatePromptBar();
      }
      if (this._justPressed(pad, BTN.RB) && !settingsOpen) {
        this.clearFocus();
        if (this.opts.cycleTab) this.opts.cycleTab(1);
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
        }, 20);
      }

      // Direction input (D-pad or Left Stick)
      let dir = null;
      if (this._isHeld(pad, BTN.UP) || ly < -0.55) dir = "up";
      else if (this._isHeld(pad, BTN.DOWN) || ly > 0.55) dir = "down";
      else if (this._isHeld(pad, BTN.LEFT) || lx < -0.55) dir = "left";
      else if (this._isHeld(pad, BTN.RIGHT) || lx > 0.55) dir = "right";

      const isMapFree = tab === "map" && !settingsOpen && (!this._focusedEl || !this._isVisible(this._focusedEl));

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

      if (isMapFree && mapCtrl) {
        // Free map panning & zooming with sticks + triggers
        if (lx !== 0 || ly !== 0) {
          const panSpeed = 520;
          mapCtrl.panBy(lx * panSpeed * dt, ly * panSpeed * dt);
          if (!mapCtrl.showCrosshair) {
            mapCtrl.showCrosshair = true;
            mapCtrl.dirty = true;
          }
        }
        const zoomDelta = (rt - lt) * 1.4 + (-ry) * 1.1;
        if (Math.abs(zoomDelta) > 0.12) {
          mapCtrl.zoomCenter(Math.exp(zoomDelta * dt));
        }

        if (this._justPressed(pad, BTN.A)) {
          mapCtrl.selectAtCenter();
          const detail = document.getElementById("map-detail");
          if (detail && !detail.classList.contains("hidden")) {
            const first = this._focusables(detail)[0];
            if (first) this._setFocus(first);
          }
        }
        if (this._justPressed(pad, BTN.X) && this.opts.cycleLayer) {
          this.opts.cycleLayer();
        }
        if (this._justPressed(pad, BTN.Y)) {
          mapCtrl.recenterOnLink();
        }
        if (dirFire && dir === "left") {
          const sb = document.getElementById("map-sidebar");
          if (sb && sb.classList.contains("collapsed") && this.opts.toggleSidebar) this.opts.toggleSidebar(true);
          if (sb) {
            const first = this._focusables(sb)[0];
            if (first) this._setFocus(first);
          }
        }
        if (dirFire && dir === "right") {
          const nb = document.getElementById("map-nearby");
          if (nb && nb.classList.contains("hidden") && this.opts.toggleNearby) this.opts.toggleNearby(true);
          setTimeout(() => {
            const nb2 = document.getElementById("map-nearby");
            if (nb2 && !nb2.classList.contains("hidden")) {
              const first = this._focusables(nb2)[0];
              if (first) this._setFocus(first);
            }
          }, 30);
        }
        if (this._justPressed(pad, BTN.B)) {
          if (this.opts.onBack) this.opts.onBack();
        }
      } else {
        // Menu / Drawer / Modal spatial navigation
        const container = this._getActiveContainer();
        if (dirFire && dir) {
          this._moveSpatialFocus(dir, container);
        }
        if (this._justPressed(pad, BTN.A)) {
          if (!this._focusedEl) {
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
          } else if (tab === "map") {
            const detail = document.getElementById("map-detail");
            const nearby = document.getElementById("map-nearby");
            if (detail && !detail.classList.contains("hidden") && this._focusedEl && detail.contains(this._focusedEl)) {
              detail.classList.add("hidden");
              this.clearFocus();
            } else if (nearby && !nearby.classList.contains("hidden") && this._focusedEl && nearby.contains(this._focusedEl)) {
              if (this.opts.toggleNearby) this.opts.toggleNearby(false);
              this.clearFocus();
            } else {
              this.clearFocus();
            }
          } else if (this.opts.onBack) {
            this.opts.onBack();
          }
        }
      }
      this._updatePromptBar();
    }
  }

  return { GamepadController };
})();
