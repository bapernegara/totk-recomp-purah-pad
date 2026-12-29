// Purah Pad Native WebView2 Host (Frameless TotK Window + Transparent Overlay + Hotkey + XInput)
#define WIN32_LEAN_AND_MEAN
#ifndef NOMINMAX
#define NOMINMAX
#endif
#ifndef UNICODE
#define UNICODE
#endif
#ifndef _UNICODE
#define _UNICODE
#endif

#include <windows.h>
#include <windowsx.h>
#include <dwmapi.h>
#include <objbase.h>
#include <shlwapi.h>
#include <shellapi.h>
#include <wchar.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <string>
#include <algorithm>
#include <atomic>

#include "WebView2.h"

#ifndef DWMWA_WINDOW_CORNER_PREFERENCE
#define DWMWA_WINDOW_CORNER_PREFERENCE 33
#endif
#ifndef DWMWA_USE_IMMERSIVE_DARK_MODE
#define DWMWA_USE_IMMERSIVE_DARK_MODE 20
#endif

#define WM_APP_APPLY_CONFIG   (WM_APP + 10)
#define WM_APP_TOGGLE_OVERLAY (WM_APP + 11)
#define WM_APP_DO_ACTION      (WM_APP + 12)
#define WM_APP_POST_JS        (WM_APP + 13)

#define HOTKEY_OVERLAY_ID 0x5050
#define TIMER_XINPUT_ID   101
#define TIMER_TRACK_ID    102

// Minimal XInput structs so we load xinput1_4.dll dynamically (zero import coupling).
struct PURAH_XINPUT_GAMEPAD {
    WORD  wButtons;
    BYTE  bLeftTrigger;
    BYTE  bRightTrigger;
    SHORT sThumbLX;
    SHORT sThumbLY;
    SHORT sThumbRX;
    SHORT sThumbRY;
};
struct PURAH_XINPUT_STATE {
    DWORD dwPacketNumber;
    PURAH_XINPUT_GAMEPAD Gamepad;
};
typedef DWORD (WINAPI *PFN_XInputGetState)(DWORD, PURAH_XINPUT_STATE*);

static const WORD GP_BACK           = 0x0020;
static const WORD GP_START          = 0x0010;
static const WORD GP_LEFT_THUMB     = 0x0040;
static const WORD GP_RIGHT_THUMB    = 0x0080;
static const WORD GP_LEFT_SHOULDER  = 0x0100;
static const WORD GP_RIGHT_SHOULDER = 0x0200;

struct HostConfig {
    std::wstring displayMode = L"window";        // window | overlay
    std::wstring overlayLayout = L"fullscreen";  // fullscreen | hud_corner | side_panel
    std::wstring overlayCorner = L"top-right";   // top-right | top-left | bottom-right | bottom-left
    std::wstring overlaySize = L"medium";        // small | medium | large
    int overlayOpacity = 92;                     // 30..100
    bool overlayPassiveHud = true;
    std::wstring overlayHotkey = L"F9";
    std::wstring overlayGamepadCombo = L"lb_back"; // lb_back | l3_r3 | lb_rb_back | back_start | none
    int monX = 0, monY = 0, monW = 1280, monH = 720;
    bool monSpecified = false;
};

struct HostState {
    HWND hwnd = nullptr;
    HWND gameHwnd = nullptr;
    HICON hIconBig = nullptr;
    HICON hIconSmall = nullptr;
    ICoreWebView2Environment *env = nullptr;
    ICoreWebView2Controller *controller = nullptr;
    ICoreWebView2Controller2 *controller2 = nullptr;
    ICoreWebView2 *webview = nullptr;
    PFN_XInputGetState xinputGetState = nullptr;
    HMODULE hXInput = nullptr;

    std::wstring url;
    std::wstring userDataDir;
    std::wstring iconPath;
    HostConfig cfg;
    bool overlayOpen = false;
    bool hotkeyRegistered = false;
    bool comboHeld = false;
    ULONGLONG lastToggleTick = 0;
    RECT lastTrackedRect = {0, 0, 0, 0};

    CRITICAL_SECTION lock;
    std::wstring pendingConfigJson;
    std::wstring pendingJs;
    std::atomic<bool> shuttingDown{false};
};

static HostState g_state;
static bool g_csInit = false;

static void ensure_cs() {
    if (!g_csInit) {
        InitializeCriticalSection(&g_state.lock);
        g_csInit = true;
    }
}

// --- Lightweight JSON field helpers (flat key/value extraction) ---
static bool json_find_value_start(const std::wstring &json, const wchar_t *key, size_t &outPos) {
    std::wstring needle = L"\"";
    needle += key;
    needle += L"\"";
    size_t pos = json.find(needle);
    while (pos != std::wstring::npos) {
        size_t p = pos + needle.size();
        while (p < json.size() && (json[p] == L' ' || json[p] == L'\t' || json[p] == L'\r' || json[p] == L'\n')) p++;
        if (p < json.size() && json[p] == L':') {
            p++;
            while (p < json.size() && (json[p] == L' ' || json[p] == L'\t' || json[p] == L'\r' || json[p] == L'\n')) p++;
            outPos = p;
            return true;
        }
        pos = json.find(needle, pos + 1);
    }
    return false;
}

static bool json_get_string(const std::wstring &json, const wchar_t *key, std::wstring &out) {
    size_t p = 0;
    if (!json_find_value_start(json, key, p) || p >= json.size() || json[p] != L'"') return false;
    p++;
    std::wstring res;
    while (p < json.size() && json[p] != L'"') {
        if (json[p] == L'\\' && p + 1 < json.size()) {
            p++;
            if (json[p] == L'n') res.push_back(L'\n');
            else if (json[p] == L'r') res.push_back(L'\r');
            else if (json[p] == L't') res.push_back(L'\t');
            else res.push_back(json[p]);
        } else {
            res.push_back(json[p]);
        }
        p++;
    }
    out = res;
    return true;
}

static bool json_get_int(const std::wstring &json, const wchar_t *key, int &out) {
    size_t p = 0;
    if (!json_find_value_start(json, key, p) || p >= json.size()) return false;
    wchar_t *endp = nullptr;
    long v = wcstol(json.c_str() + p, &endp, 10);
    if (endp == json.c_str() + p) return false;
    out = (int)v;
    return true;
}

static bool json_get_bool(const std::wstring &json, const wchar_t *key, bool &out) {
    size_t p = 0;
    if (!json_find_value_start(json, key, p) || p >= json.size()) return false;
    if (json.compare(p, 4, L"true") == 0) { out = true; return true; }
    if (json.compare(p, 5, L"false") == 0) { out = false; return true; }
    return false;
}

static void parse_config_into(const std::wstring &json, HostConfig &cfg) {
    if (json.empty()) return;
    std::wstring s;
    int i = 0;
    bool b = false;
    if (json_get_string(json, L"displayMode", s) && (s == L"window" || s == L"overlay")) cfg.displayMode = s;
    if (json_get_string(json, L"overlayLayout", s) && (s == L"fullscreen" || s == L"hud_corner" || s == L"side_panel")) cfg.overlayLayout = s;
    if (json_get_string(json, L"overlayCorner", s) && (s == L"top-right" || s == L"top-left" || s == L"bottom-right" || s == L"bottom-left")) cfg.overlayCorner = s;
    if (json_get_string(json, L"overlaySize", s) && (s == L"small" || s == L"medium" || s == L"large")) cfg.overlaySize = s;
    if (json_get_int(json, L"overlayOpacity", i)) cfg.overlayOpacity = std::max(30, std::min(100, i));
    if (json_get_bool(json, L"overlayPassiveHud", b)) cfg.overlayPassiveHud = b;
    if (json_get_string(json, L"overlayHotkey", s) && !s.empty()) cfg.overlayHotkey = s;
    if (json_get_string(json, L"overlayGamepadCombo", s)) cfg.overlayGamepadCombo = s;
    int mx = 0, my = 0, mw = 0, mh = 0;
    if (json_get_int(json, L"monX", mx) && json_get_int(json, L"monY", my) &&
        json_get_int(json, L"monW", mw) && json_get_int(json, L"monH", mh) && mw > 100 && mh > 100) {
        cfg.monX = mx; cfg.monY = my; cfg.monW = mw; cfg.monH = mh; cfg.monSpecified = true;
    }
}

// --- Monitor & Game Window Helpers ---
struct MonFindCtx {
    RECT secondary{};
    RECT primary{};
    bool hasSecondary = false;
    bool hasPrimary = false;
};

static BOOL CALLBACK enum_mon_cb(HMONITOR hMon, HDC, LPRECT, LPARAM lp) {
    MonFindCtx *ctx = (MonFindCtx *)lp;
    MONITORINFO mi{};
    mi.cbSize = sizeof(mi);
    if (GetMonitorInfoW(hMon, &mi)) {
        if (mi.dwFlags & MONITORINFOF_PRIMARY) {
            ctx->primary = mi.rcWork;
            ctx->hasPrimary = true;
        } else if (!ctx->hasSecondary) {
            ctx->secondary = mi.rcWork;
            ctx->hasSecondary = true;
        }
    }
    return TRUE;
}

static RECT get_target_monitor_rect(bool preferSecondary) {
    if (preferSecondary && g_state.cfg.monSpecified) {
        return RECT{g_state.cfg.monX, g_state.cfg.monY, g_state.cfg.monX + g_state.cfg.monW, g_state.cfg.monY + g_state.cfg.monH};
    }
    MonFindCtx ctx;
    EnumDisplayMonitors(nullptr, nullptr, enum_mon_cb, (LPARAM)&ctx);
    if (preferSecondary && ctx.hasSecondary) return ctx.secondary;
    if (ctx.hasPrimary) return ctx.primary;
    return RECT{0, 0, GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)};
}

struct GameWndCtx {
    DWORD selfPid = 0;
    HWND selfHwnd = nullptr;
    HWND best = nullptr;
    LONGLONG bestArea = 0;
};

static BOOL CALLBACK enum_game_wnd_cb(HWND hwnd, LPARAM lp) {
    GameWndCtx *ctx = (GameWndCtx *)lp;
    if (hwnd == ctx->selfHwnd || !IsWindowVisible(hwnd)) return TRUE;
    DWORD pid = 0;
    GetWindowThreadProcessId(hwnd, &pid);
    if (pid != ctx->selfPid) return TRUE;
    LONG_PTR style = GetWindowLongPtrW(hwnd, GWL_STYLE);
    if (style & WS_CHILD) return TRUE;
    wchar_t cls[128] = {0};
    GetClassNameW(hwnd, cls, 128);
    if (wcscmp(cls, L"PurahPadNativeHost") == 0) return TRUE;
    RECT rc{};
    if (!GetWindowRect(hwnd, &rc)) return TRUE;
    LONGLONG w = rc.right - rc.left;
    LONGLONG h = rc.bottom - rc.top;
    if (w < 320 || h < 240) return TRUE;
    if (w * h > ctx->bestArea) {
        ctx->bestArea = w * h;
        ctx->best = hwnd;
    }
    return TRUE;
}

static RECT get_overlay_anchor_rect() {
    GameWndCtx ctx;
    ctx.selfPid = GetCurrentProcessId();
    ctx.selfHwnd = g_state.hwnd;
    EnumWindows(enum_game_wnd_cb, (LPARAM)&ctx);
    if (ctx.best) {
        g_state.gameHwnd = ctx.best;
        RECT rc{};
        if (GetWindowRect(ctx.best, &rc) && (rc.right - rc.left) >= 320 && (rc.bottom - rc.top) >= 240) {
            return rc;
        }
    }
    return get_target_monitor_rect(false);
}

static void post_js_event(const std::wstring &js) {
    if (!g_state.webview || !g_state.hwnd) return;
    g_state.webview->ExecuteScript(js.c_str(), nullptr);
}

static void notify_js_state() {
    bool passive = (g_state.cfg.displayMode == L"overlay" && !g_state.overlayOpen &&
                    g_state.cfg.overlayLayout == L"hud_corner" && g_state.cfg.overlayPassiveHud);
    wchar_t buf[512];
    swprintf_s(
        buf,
        L"window.__purahHostEvent && window.__purahHostEvent({"
        L"type:'host_state',displayMode:'%ls',overlayOpen:%ls,overlayLayout:'%ls',"
        L"overlayCorner:'%ls',overlaySize:'%ls',overlayOpacity:%d,passiveHud:%ls,hotkey:'%ls'"
        L"});",
        g_state.cfg.displayMode.c_str(),
        g_state.overlayOpen ? L"true" : L"false",
        g_state.cfg.overlayLayout.c_str(),
        g_state.cfg.overlayCorner.c_str(),
        g_state.cfg.overlaySize.c_str(),
        g_state.cfg.overlayOpacity,
        passive ? L"true" : L"false",
        g_state.cfg.overlayHotkey.c_str()
    );
    post_js_event(buf);
}

// --- Global Hotkey Parser ---
static bool parse_hotkey(const std::wstring &spec, UINT &outMods, UINT &outVk) {
    outMods = MOD_NOREPEAT;
    outVk = 0;
    if (spec.empty() || spec == L"none" || spec == L"None") return false;
    std::wstring upper = spec;
    std::transform(upper.begin(), upper.end(), upper.begin(), ::towupper);

    size_t start = 0;
    while (start < upper.size()) {
        size_t plus = upper.find(L'+', start);
        std::wstring tok = (plus == std::wstring::npos) ? upper.substr(start) : upper.substr(start, plus - start);
        start = (plus == std::wstring::npos) ? upper.size() : plus + 1;
        while (!tok.empty() && tok.front() == L' ') tok.erase(tok.begin());
        while (!tok.empty() && tok.back() == L' ') tok.pop_back();
        if (tok.empty()) continue;

        if (tok == L"CTRL" || tok == L"CONTROL") outMods |= MOD_CONTROL;
        else if (tok == L"ALT" || tok == L"MENU") outMods |= MOD_ALT;
        else if (tok == L"SHIFT") outMods |= MOD_SHIFT;
        else if (tok == L"WIN" || tok == L"META") outMods |= MOD_WIN;
        else if (tok.size() >= 2 && tok[0] == L'F') {
            int fnum = _wtoi(tok.c_str() + 1);
            if (fnum >= 1 && fnum <= 24) outVk = VK_F1 + (fnum - 1);
        } else if (tok.size() == 1 && ((tok[0] >= L'A' && tok[0] <= L'Z') || (tok[0] >= L'0' && tok[0] <= L'9'))) {
            outVk = (UINT)tok[0];
        } else if (tok == L"TAB") outVk = VK_TAB;
        else if (tok == L"TILDE" || tok == L"~" || tok == L"`" || tok == L"BACKQUOTE") outVk = VK_OEM_3;
        else if (tok == L"INSERT" || tok == L"INS") outVk = VK_INSERT;
        else if (tok == L"DELETE" || tok == L"DEL") outVk = VK_DELETE;
        else if (tok == L"HOME") outVk = VK_HOME;
        else if (tok == L"END") outVk = VK_END;
        else if (tok == L"PAGEUP" || tok == L"PGUP") outVk = VK_PRIOR;
        else if (tok == L"PAGEDOWN" || tok == L"PGDN") outVk = VK_NEXT;
        else if (tok == L"SPACE") outVk = VK_SPACE;
    }
    return outVk != 0;
}

static void register_overlay_hotkey() {
    if (!g_state.hwnd) return;
    if (g_state.hotkeyRegistered) {
        UnregisterHotKey(g_state.hwnd, HOTKEY_OVERLAY_ID);
        g_state.hotkeyRegistered = false;
    }
    UINT mods = 0, vk = 0;
    if (parse_hotkey(g_state.cfg.overlayHotkey, mods, vk)) {
        if (RegisterHotKey(g_state.hwnd, HOTKEY_OVERLAY_ID, mods, vk)) {
            g_state.hotkeyRegistered = true;
        }
    }
}

static void sync_webview_bounds() {
    if (!g_state.controller || !g_state.hwnd) return;
    RECT rc{};
    GetClientRect(g_state.hwnd, &rc);
    g_state.controller->put_Bounds(rc);
}

static RECT compute_overlay_rect(const RECT &anchor, bool interactive) {
    int aw = anchor.right - anchor.left;
    int ah = anchor.bottom - anchor.top;
    if (g_state.cfg.overlayLayout == L"hud_corner" && !interactive) {
        int size = 280;
        if (g_state.cfg.overlaySize == L"small") size = 210;
        else if (g_state.cfg.overlaySize == L"large") size = 360;
        size = std::min(size, std::min(aw, ah) - 24);
        int pad = 16;
        int x = anchor.right - size - pad;
        int y = anchor.top + pad;
        if (g_state.cfg.overlayCorner == L"top-left") { x = anchor.left + pad; y = anchor.top + pad; }
        else if (g_state.cfg.overlayCorner == L"bottom-right") { x = anchor.right - size - pad; y = anchor.bottom - size - pad; }
        else if (g_state.cfg.overlayCorner == L"bottom-left") { x = anchor.left + pad; y = anchor.bottom - size - pad; }
        return RECT{x, y, x + size, y + size};
    }
    if (g_state.cfg.overlayLayout == L"side_panel") {
        int pw = std::max(380, std::min(560, (int)(aw * 0.36)));
        pw = std::min(pw, aw - 16);
        bool left = (g_state.cfg.overlayCorner == L"top-left" || g_state.cfg.overlayCorner == L"bottom-left");
        int x = left ? anchor.left : (anchor.right - pw);
        return RECT{x, anchor.top, x + pw, anchor.bottom};
    }
    // fullscreen interactive overlay (centered with subtle frame margin)
    int padX = std::max(12, (int)(aw * 0.03));
    int padY = std::max(12, (int)(ah * 0.03));
    return RECT{anchor.left + padX, anchor.top + padY, anchor.right - padX, anchor.bottom - padY};
}

static void apply_window_mode(bool forcePos) {
    HWND hwnd = g_state.hwnd;
    if (!hwnd) return;
    bool isOverlay = (g_state.cfg.displayMode == L"overlay");

    if (isOverlay) {
        LONG_PTR style = WS_POPUP | WS_CLIPCHILDREN;
        LONG_PTR exStyle = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED;
        bool showPassive = (!g_state.overlayOpen && g_state.cfg.overlayLayout == L"hud_corner" && g_state.cfg.overlayPassiveHud);
        bool shouldShow = g_state.overlayOpen || showPassive;

        if (!g_state.overlayOpen && showPassive) {
            exStyle |= WS_EX_TRANSPARENT | WS_EX_NOACTIVATE;
        }
        SetWindowLongPtrW(hwnd, GWL_STYLE, style);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, exStyle);

        BYTE alpha = (BYTE)((std::max(30, std::min(100, g_state.cfg.overlayOpacity)) * 255) / 100);
        if (showPassive && !g_state.overlayOpen) {
            alpha = (BYTE)std::min((int)alpha, 225);
        }
        SetLayeredWindowAttributes(hwnd, 0, alpha, LWA_ALPHA);

        if (g_state.controller2) {
            COREWEBVIEW2_COLOR bg = {0, 10, 17, 22};
            g_state.controller2->put_DefaultBackgroundColor(bg);
        }

        if (shouldShow) {
            RECT anchor = get_overlay_anchor_rect();
            g_state.lastTrackedRect = anchor;
            RECT rc = compute_overlay_rect(anchor, g_state.overlayOpen);
            UINT flags = SWP_FRAMECHANGED | SWP_SHOWWINDOW;
            if (!g_state.overlayOpen) flags |= SWP_NOACTIVATE;
            SetWindowPos(hwnd, HWND_TOPMOST, rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top, flags);
            ShowWindow(hwnd, g_state.overlayOpen ? SW_SHOW : SW_SHOWNOACTIVATE);
            if (g_state.overlayOpen) {
                SetForegroundWindow(hwnd);
                if (g_state.controller) g_state.controller->MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
            }
        } else {
            ShowWindow(hwnd, SW_HIDE);
            if (g_state.gameHwnd && IsWindow(g_state.gameHwnd)) {
                SetForegroundWindow(g_state.gameHwnd);
            }
        }
    } else {
        g_state.overlayOpen = false;
        LONG_PTR style = WS_POPUP | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_CLIPCHILDREN;
        LONG_PTR exStyle = WS_EX_APPWINDOW;
        SetWindowLongPtrW(hwnd, GWL_STYLE, style);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, exStyle);

        if (g_state.controller2) {
            COREWEBVIEW2_COLOR bg = {255, 11, 17, 22};
            g_state.controller2->put_DefaultBackgroundColor(bg);
        }

        BOOL dark = TRUE;
        DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark, sizeof(dark));
        DWORD cornerPref = 2; // DWMWCP_ROUND
        DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &cornerPref, sizeof(cornerPref));

        if (forcePos) {
            RECT mon = get_target_monitor_rect(true);
            SetWindowPos(hwnd, HWND_NOTOPMOST, mon.left, mon.top, mon.right - mon.left, mon.bottom - mon.top, SWP_FRAMECHANGED | SWP_SHOWWINDOW);
            ShowWindow(hwnd, SW_MAXIMIZE);
        } else {
            SetWindowPos(hwnd, HWND_NOTOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_FRAMECHANGED | SWP_SHOWWINDOW);
        }
    }

    sync_webview_bounds();
    notify_js_state();
}

static void toggle_overlay_state() {
    if (g_state.cfg.displayMode != L"overlay") {
        // Switching directly into interactive overlay via hotkey/button
        g_state.cfg.displayMode = L"overlay";
        g_state.overlayOpen = true;
    } else {
        g_state.overlayOpen = !g_state.overlayOpen;
    }
    apply_window_mode(false);
}

static void poll_xinput_combo() {
    if (!g_state.xinputGetState) return;
    const std::wstring &combo = g_state.cfg.overlayGamepadCombo;
    if (combo.empty() || combo == L"none") {
        g_state.comboHeld = false;
        return;
    }
    WORD required = 0;
    if (combo == L"lb_back") required = GP_LEFT_SHOULDER | GP_BACK;
    else if (combo == L"l3_r3") required = GP_LEFT_THUMB | GP_RIGHT_THUMB;
    else if (combo == L"lb_rb_back") required = GP_LEFT_SHOULDER | GP_RIGHT_SHOULDER | GP_BACK;
    else if (combo == L"back_start") required = GP_BACK | GP_START;
    else return;

    bool pressed = false;
    for (DWORD i = 0; i < 4; ++i) {
        PURAH_XINPUT_STATE st{};
        if (g_state.xinputGetState(i, &st) == ERROR_SUCCESS) {
            if ((st.Gamepad.wButtons & required) == required) {
                pressed = true;
                break;
            }
        }
    }
    ULONGLONG now = GetTickCount64();
    if (pressed && !g_state.comboHeld && (now - g_state.lastToggleTick) > 400) {
        g_state.lastToggleTick = now;
        toggle_overlay_state();
    }
    g_state.comboHeld = pressed;
}

static void handle_web_message(const std::wstring &msg) {
    std::wstring type;
    if (!json_get_string(msg, L"type", type)) return;

    if (type == L"drag") {
        if (g_state.cfg.displayMode == L"window" && g_state.hwnd && !IsZoomed(g_state.hwnd)) {
            ReleaseCapture();
            SendMessageW(g_state.hwnd, WM_NCLBUTTONDOWN, HTCAPTION, 0);
        }
    } else if (type == L"minimize") {
        if (g_state.hwnd) ShowWindow(g_state.hwnd, SW_MINIMIZE);
    } else if (type == L"maximize") {
        if (g_state.hwnd && g_state.cfg.displayMode == L"window") {
            ShowWindow(g_state.hwnd, IsZoomed(g_state.hwnd) ? SW_RESTORE : SW_MAXIMIZE);
        }
    } else if (type == L"close") {
        if (g_state.cfg.displayMode == L"overlay" && g_state.overlayOpen) {
            g_state.overlayOpen = false;
            apply_window_mode(false);
        } else if (g_state.hwnd) {
            PostMessageW(g_state.hwnd, WM_CLOSE, 0, 0);
        }
    } else if (type == L"toggle_overlay") {
        toggle_overlay_state();
    } else if (type == L"focus_game") {
        if (g_state.gameHwnd && IsWindow(g_state.gameHwnd)) SetForegroundWindow(g_state.gameHwnd);
    } else if (type == L"apply_config") {
        std::wstring prevMode = g_state.cfg.displayMode;
        parse_config_into(msg, g_state.cfg);
        register_overlay_hotkey();
        if (g_state.cfg.displayMode == L"overlay" && prevMode != L"overlay") {
            g_state.overlayOpen = true;
        }
        apply_window_mode(g_state.cfg.displayMode == L"window" && prevMode != L"window");
    }
}

// --- Minimal COM Callback Classes ---
class WebMsgHandler : public ICoreWebView2WebMessageReceivedEventHandler {
    std::atomic<LONG> ref_{1};
public:
    ULONG STDMETHODCALLTYPE AddRef() override { return ++ref_; }
    ULONG STDMETHODCALLTYPE Release() override { LONG r = --ref_; if (r == 0) delete this; return r; }
    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID riid, void **ppv) override {
        if (!ppv) return E_POINTER;
        if (riid == IID_IUnknown || riid == IID_ICoreWebView2WebMessageReceivedEventHandler) {
            *ppv = static_cast<ICoreWebView2WebMessageReceivedEventHandler *>(this);
            AddRef();
            return S_OK;
        }
        *ppv = nullptr;
        return E_NOINTERFACE;
    }
    HRESULT STDMETHODCALLTYPE Invoke(ICoreWebView2 *, ICoreWebView2WebMessageReceivedEventArgs *args) override {
        LPWSTR raw = nullptr;
        if (SUCCEEDED(args->TryGetWebMessageAsString(&raw)) && raw) {
            std::wstring msg(raw);
            CoTaskMemFree(raw);
            handle_web_message(msg);
        }
        return S_OK;
    }
};

class ControllerHandler : public ICoreWebView2CreateCoreWebView2ControllerCompletedHandler {
    std::atomic<LONG> ref_{1};
public:
    ULONG STDMETHODCALLTYPE AddRef() override { return ++ref_; }
    ULONG STDMETHODCALLTYPE Release() override { LONG r = --ref_; if (r == 0) delete this; return r; }
    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID riid, void **ppv) override {
        if (!ppv) return E_POINTER;
        if (riid == IID_IUnknown || riid == IID_ICoreWebView2CreateCoreWebView2ControllerCompletedHandler) {
            *ppv = static_cast<ICoreWebView2CreateCoreWebView2ControllerCompletedHandler *>(this);
            AddRef();
            return S_OK;
        }
        *ppv = nullptr;
        return E_NOINTERFACE;
    }
    HRESULT STDMETHODCALLTYPE Invoke(HRESULT result, ICoreWebView2Controller *ctrl) override {
        if (FAILED(result) || !ctrl || g_state.shuttingDown.load()) return result;
        g_state.controller = ctrl;
        g_state.controller->AddRef();
        g_state.controller->QueryInterface(IID_ICoreWebView2Controller2, (void **)&g_state.controller2);

        if (SUCCEEDED(ctrl->get_CoreWebView2(&g_state.webview)) && g_state.webview) {
            ICoreWebView2Settings *settings = nullptr;
            if (SUCCEEDED(g_state.webview->get_Settings(&settings)) && settings) {
                settings->put_AreDefaultContextMenusEnabled(FALSE);
                settings->put_AreDevToolsEnabled(FALSE);
                settings->put_IsStatusBarEnabled(FALSE);
                settings->put_IsZoomControlEnabled(FALSE);
                ICoreWebView2Settings3 *s3 = nullptr;
                if (SUCCEEDED(settings->QueryInterface(IID_ICoreWebView2Settings3, (void **)&s3)) && s3) {
                    s3->put_AreBrowserAcceleratorKeysEnabled(FALSE);
                    s3->Release();
                }
                settings->Release();
            }

            EventRegistrationToken tok{};
            auto *msgHandler = new WebMsgHandler();
            g_state.webview->add_WebMessageReceived(msgHandler, &tok);
            msgHandler->Release();

            g_state.webview->AddScriptToExecuteOnDocumentCreated(
                L"window.__PURAH_NATIVE__ = true;"
                L"window.__purahNativePost = function(obj){"
                L"  try { window.chrome && window.chrome.webview && window.chrome.webview.postMessage(JSON.stringify(obj)); } catch(e) {}"
                L"};",
                nullptr
            );

            apply_window_mode(g_state.cfg.displayMode == L"window");
            sync_webview_bounds();

            std::wstring navUrl = g_state.url;
            if (navUrl.find(L'?') == std::wstring::npos) navUrl += L"?native=1";
            else navUrl += L"&native=1";
            g_state.webview->Navigate(navUrl.c_str());
        }
        return S_OK;
    }
};

class EnvHandler : public ICoreWebView2CreateCoreWebView2EnvironmentCompletedHandler {
    std::atomic<LONG> ref_{1};
public:
    ULONG STDMETHODCALLTYPE AddRef() override { return ++ref_; }
    ULONG STDMETHODCALLTYPE Release() override { LONG r = --ref_; if (r == 0) delete this; return r; }
    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID riid, void **ppv) override {
        if (!ppv) return E_POINTER;
        if (riid == IID_IUnknown || riid == IID_ICoreWebView2CreateCoreWebView2EnvironmentCompletedHandler) {
            *ppv = static_cast<ICoreWebView2CreateCoreWebView2EnvironmentCompletedHandler *>(this);
            AddRef();
            return S_OK;
        }
        *ppv = nullptr;
        return E_NOINTERFACE;
    }
    HRESULT STDMETHODCALLTYPE Invoke(HRESULT result, ICoreWebView2Environment *env) override {
        if (FAILED(result) || !env || g_state.shuttingDown.load() || !g_state.hwnd) return result;
        g_state.env = env;
        g_state.env->AddRef();
        auto *ctrlHandler = new ControllerHandler();
        env->CreateCoreWebView2Controller(g_state.hwnd, ctrlHandler);
        ctrlHandler->Release();
        return S_OK;
    }
};

static LRESULT CALLBACK host_wndproc(HWND hwnd, UINT msg, WPARAM wp, LPARAM lp) {
    switch (msg) {
    case WM_NCCALCSIZE:
        if (wp == TRUE && g_state.cfg.displayMode == L"window") {
            if (IsZoomed(hwnd)) {
                auto *p = (NCCALCSIZE_PARAMS *)lp;
                HMONITOR hMon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
                MONITORINFO mi{};
                mi.cbSize = sizeof(mi);
                if (GetMonitorInfoW(hMon, &mi)) {
                    p->rgrc[0] = mi.rcWork;
                }
            }
            return 0;
        }
        break;

    case WM_NCHITTEST:
        if (g_state.cfg.displayMode == L"window" && !IsZoomed(hwnd)) {
            POINT pt = {GET_X_LPARAM(lp), GET_Y_LPARAM(lp)};
            RECT rc{};
            GetWindowRect(hwnd, &rc);
            const int b = 6;
            bool left   = pt.x < rc.left + b;
            bool right  = pt.x >= rc.right - b;
            bool top    = pt.y < rc.top + b;
            bool bottom = pt.y >= rc.bottom - b;
            if (top && left)     return HTTOPLEFT;
            if (top && right)    return HTTOPRIGHT;
            if (bottom && left)  return HTBOTTOMLEFT;
            if (bottom && right) return HTBOTTOMRIGHT;
            if (left)            return HTLEFT;
            if (right)           return HTRIGHT;
            if (top)             return HTTOP;
            if (bottom)          return HTBOTTOM;
        }
        break;

    case WM_SIZE:
        sync_webview_bounds();
        return 0;

    case WM_HOTKEY:
        if (wp == HOTKEY_OVERLAY_ID) {
            toggle_overlay_state();
            return 0;
        }
        break;

    case WM_TIMER:
        if (wp == TIMER_XINPUT_ID) {
            poll_xinput_combo();
            return 0;
        } else if (wp == TIMER_TRACK_ID) {
            if (g_state.cfg.displayMode == L"overlay") {
                bool showPassive = (!g_state.overlayOpen && g_state.cfg.overlayLayout == L"hud_corner" && g_state.cfg.overlayPassiveHud);
                if (g_state.overlayOpen || showPassive) {
                    RECT anchor = get_overlay_anchor_rect();
                    if (!EqualRect(&anchor, &g_state.lastTrackedRect)) {
                        g_state.lastTrackedRect = anchor;
                        RECT rc = compute_overlay_rect(anchor, g_state.overlayOpen);
                        UINT flags = SWP_NOZORDER;
                        if (!g_state.overlayOpen) flags |= SWP_NOACTIVATE;
                        SetWindowPos(hwnd, HWND_TOPMOST, rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top, flags);
                        sync_webview_bounds();
                    }
                }
            }
            return 0;
        }
        break;

    case WM_APP_APPLY_CONFIG: {
        std::wstring json;
        EnterCriticalSection(&g_state.lock);
        json.swap(g_state.pendingConfigJson);
        LeaveCriticalSection(&g_state.lock);
        if (!json.empty()) {
            std::wstring prevMode = g_state.cfg.displayMode;
            parse_config_into(json, g_state.cfg);
            register_overlay_hotkey();
            apply_window_mode(g_state.cfg.displayMode == L"window" && prevMode != L"window");
        }
        return 0;
    }

    case WM_APP_TOGGLE_OVERLAY:
        toggle_overlay_state();
        return 0;

    case WM_DESTROY:
        g_state.shuttingDown.store(true);
        KillTimer(hwnd, TIMER_XINPUT_ID);
        KillTimer(hwnd, TIMER_TRACK_ID);
        if (g_state.hotkeyRegistered) {
            UnregisterHotKey(hwnd, HOTKEY_OVERLAY_ID);
            g_state.hotkeyRegistered = false;
        }
        if (g_state.controller2) { g_state.controller2->Release(); g_state.controller2 = nullptr; }
        if (g_state.webview) { g_state.webview->Release(); g_state.webview = nullptr; }
        if (g_state.controller) { g_state.controller->Close(); g_state.controller->Release(); g_state.controller = nullptr; }
        if (g_state.env) { g_state.env->Release(); g_state.env = nullptr; }
        if (g_state.hIconBig) { DestroyIcon(g_state.hIconBig); g_state.hIconBig = nullptr; }
        if (g_state.hIconSmall) { DestroyIcon(g_state.hIconSmall); g_state.hIconSmall = nullptr; }
        g_state.hwnd = nullptr;
        PostQuitMessage(0);
        return 0;
    }
    return DefWindowProcW(hwnd, msg, wp, lp);
}

static void load_xinput() {
    if (g_state.xinputGetState) return;
    static const wchar_t *const names[] = {L"xinput1_4.dll", L"xinput9_1_0.dll"};
    for (int i = 0; i < 2; ++i) {
        HMODULE h = LoadLibraryW(names[i]);
        if (h) {
            auto fn = (PFN_XInputGetState)GetProcAddress(h, "XInputGetState");
            if (fn) {
                g_state.hXInput = h;
                g_state.xinputGetState = fn;
                return;
            }
            FreeLibrary(h);
        }
    }
}

extern "C" __declspec(dllexport) int __cdecl purah_host_run(
    const wchar_t *url,
    const wchar_t *user_data_dir,
    const wchar_t *icon_path,
    const wchar_t *config_json,
    volatile HWND *out_hwnd
) {
    ensure_cs();
    if (!url || !user_data_dir) return 2;

    g_state.shuttingDown.store(false);
    g_state.url = url;
    g_state.userDataDir = user_data_dir;
    g_state.iconPath = icon_path ? icon_path : L"";
    g_state.cfg = HostConfig{};
    g_state.overlayOpen = false;
    if (config_json) parse_config_into(config_json, g_state.cfg);

    HRESULT hrCo = CoInitializeEx(nullptr, COINIT_APARTMENTTHREADED);
    bool shouldUninit = SUCCEEDED(hrCo);

    load_xinput();

    HINSTANCE hInst = GetModuleHandleW(nullptr);
    WNDCLASSEXW wc{};
    wc.cbSize = sizeof(wc);
    wc.style = CS_HREDRAW | CS_VREDRAW;
    wc.lpfnWndProc = host_wndproc;
    wc.hInstance = hInst;
    wc.hCursor = LoadCursorW(nullptr, IDC_ARROW);
    wc.hbrBackground = CreateSolidBrush(RGB(11, 17, 22));
    wc.lpszClassName = L"PurahPadNativeHost";
    RegisterClassExW(&wc);

    RECT mon = get_target_monitor_rect(g_state.cfg.displayMode == L"window");
    HWND hwnd = CreateWindowExW(
        WS_EX_APPWINDOW,
        L"PurahPadNativeHost",
        L"Purah Pad — Tears of the Kingdom",
        WS_POPUP | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_CLIPCHILDREN,
        mon.left, mon.top, mon.right - mon.left, mon.bottom - mon.top,
        nullptr, nullptr, hInst, nullptr
    );
    if (!hwnd) {
        if (shouldUninit) CoUninitialize();
        return 3;
    }
    g_state.hwnd = hwnd;
    if (out_hwnd) *out_hwnd = hwnd;

    if (!g_state.iconPath.empty()) {
        g_state.hIconBig = (HICON)LoadImageW(nullptr, g_state.iconPath.c_str(), IMAGE_ICON, 48, 48, LR_LOADFROMFILE);
        g_state.hIconSmall = (HICON)LoadImageW(nullptr, g_state.iconPath.c_str(), IMAGE_ICON, 16, 16, LR_LOADFROMFILE);
        if (g_state.hIconBig) SendMessageW(hwnd, WM_SETICON, ICON_BIG, (LPARAM)g_state.hIconBig);
        if (g_state.hIconSmall) SendMessageW(hwnd, WM_SETICON, ICON_SMALL, (LPARAM)g_state.hIconSmall);
    }

    register_overlay_hotkey();
    SetTimer(hwnd, TIMER_XINPUT_ID, 30, nullptr);
    SetTimer(hwnd, TIMER_TRACK_ID, 150, nullptr);

    if (g_state.cfg.displayMode == L"window") {
        apply_window_mode(true);
    }

    auto *envHandler = new EnvHandler();
    HRESULT hr = CreateCoreWebView2EnvironmentWithOptions(nullptr, g_state.userDataDir.c_str(), nullptr, envHandler);
    envHandler->Release();
    if (FAILED(hr)) {
        DestroyWindow(hwnd);
        if (out_hwnd) *out_hwnd = nullptr;
        if (shouldUninit) CoUninitialize();
        return 4;
    }

    MSG msg{};
    while (GetMessageW(&msg, nullptr, 0, 0) > 0) {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }

    if (out_hwnd) *out_hwnd = nullptr;
    if (shouldUninit) CoUninitialize();
    return 0;
}

extern "C" __declspec(dllexport) void __cdecl purah_host_apply_config(const wchar_t *config_json) {
    if (!config_json || !g_csInit) return;
    EnterCriticalSection(&g_state.lock);
    g_state.pendingConfigJson = config_json;
    LeaveCriticalSection(&g_state.lock);
    if (g_state.hwnd) PostMessageW(g_state.hwnd, WM_APP_APPLY_CONFIG, 0, 0);
}

extern "C" __declspec(dllexport) void __cdecl purah_host_toggle_overlay(void) {
    if (g_state.hwnd) PostMessageW(g_state.hwnd, WM_APP_TOGGLE_OVERLAY, 0, 0);
}

extern "C" __declspec(dllexport) void __cdecl purah_host_shutdown(void) {
    g_state.shuttingDown.store(true);
    if (g_state.hwnd) PostMessageW(g_state.hwnd, WM_CLOSE, 0, 0);
}

BOOL WINAPI DllMain(HINSTANCE hinst, DWORD reason, LPVOID) {
    if (reason == DLL_PROCESS_ATTACH) {
        DisableThreadLibraryCalls(hinst);
    }
    return TRUE;
}
