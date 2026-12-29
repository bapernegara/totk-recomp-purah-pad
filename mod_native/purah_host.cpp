// Purah Pad Native WebView2 Host v2.0-beta.2
// - Auto multi-monitor detection (2+ screens -> borderless fullscreen on the OTHER monitor; 1 screen -> overlay)
// - Exact client-area overlay anchoring + owned popup (GWLP_HWNDPARENT) for Fullscreen Vulkan & Windowed
// - Alt+Tab / Minimize auto-hide guard (overlay stays strictly inside the game!)
// - Startup notification toast (never opens full interactive menu on boot)
// - True per-pixel WebView2 transparency (DWM extended frame + alpha=0 background, click-through when passive)
// - In-process SDL3 IAT hook blocking controller leakage into totk.exe while Purah Pad is active (+ XInput fallback)
// - Native SDL3/XInput pad state push to JS for instant DualSense/Switch Pro/Xbox navigation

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
#include <stdint.h>
#include <string>
#include <vector>
#include <algorithm>
#include <atomic>
#include <cmath>

#include "WebView2.h"

#ifndef DWMWA_WINDOW_CORNER_PREFERENCE
#define DWMWA_WINDOW_CORNER_PREFERENCE 33
#endif
#ifndef DWMWA_USE_IMMERSIVE_DARK_MODE
#define DWMWA_USE_IMMERSIVE_DARK_MODE 20
#endif

#define WM_APP_APPLY_CONFIG   (WM_APP + 10)
#define WM_APP_TOGGLE_OVERLAY (WM_APP + 11)
#define WM_APP_SHUTDOWN       (WM_APP + 12)

#define HOTKEY_BASE_ID    0x5050
#define HOTKEY_SLOT_COUNT 4
#define TIMER_PAD_ID      101
#define TIMER_TRACK_ID    102

enum HostActionId {
    ACTION_TOGGLE_OVERLAY   = 0,
    ACTION_TOGGLE_MINIMAP   = 1,
    ACTION_TOGGLE_STATUS    = 2,
    ACTION_TOGGLE_SIDEPANEL = 3,
};

struct HotkeySlot {
    bool registered = false;
    UINT mods = 0;
    UINT vk = 0;
    bool fallbackHeld = false;
};

#ifndef DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2
#define DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2 ((HANDLE)-4)
#endif

struct RegionRect {
    int x, y, w, h, r;
};

// --- Minimal XInput types (dynamic fallback if SDL3 has no gamepads) ---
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

static const WORD XI_DPAD_UP        = 0x0001;
static const WORD XI_DPAD_DOWN      = 0x0002;
static const WORD XI_DPAD_LEFT      = 0x0004;
static const WORD XI_DPAD_RIGHT     = 0x0008;
static const WORD XI_START          = 0x0010;
static const WORD XI_BACK           = 0x0020;
static const WORD XI_LEFT_THUMB     = 0x0040;
static const WORD XI_RIGHT_THUMB    = 0x0080;
static const WORD XI_LEFT_SHOULDER  = 0x0100;
static const WORD XI_RIGHT_SHOULDER = 0x0200;
static const WORD XI_A              = 0x1000;
static const WORD XI_B              = 0x2000;
static const WORD XI_X              = 0x4000;
static const WORD XI_Y              = 0x8000;

// --- Minimal SDL3 types (loaded from already-loaded SDL3.dll in totk.exe) ---
typedef uint32_t PURAH_SDL_JoystickID;
typedef unsigned char (__cdecl *PFN_SDL_GetGamepadButton)(void *gamepad, int button);
typedef short         (__cdecl *PFN_SDL_GetGamepadAxis)(void *gamepad, int axis);
typedef PURAH_SDL_JoystickID* (__cdecl *PFN_SDL_GetGamepads)(int *count);
typedef void*         (__cdecl *PFN_SDL_OpenGamepad)(PURAH_SDL_JoystickID id);
typedef void          (__cdecl *PFN_SDL_free)(void *mem);
typedef unsigned char (__cdecl *PFN_SDL_GamepadConnected)(void *gamepad);

// Normalized Standard Gamepad bitmask sent to JS (matches W3C Standard Gamepad order)
// 0=A, 1=B, 2=X, 3=Y, 4=LB, 5=RB, 6=LT, 7=RT, 8=BACK, 9=START, 10=L3, 11=R3, 12=UP, 13=DOWN, 14=LEFT, 15=RIGHT
enum {
    NP_A = 1 << 0, NP_B = 1 << 1, NP_X = 1 << 2, NP_Y = 1 << 3,
    NP_LB = 1 << 4, NP_RB = 1 << 5, NP_LT = 1 << 6, NP_RT = 1 << 7,
    NP_BACK = 1 << 8, NP_START = 1 << 9, NP_L3 = 1 << 10, NP_R3 = 1 << 11,
    NP_UP = 1 << 12, NP_DOWN = 1 << 13, NP_LEFT = 1 << 14, NP_RIGHT = 1 << 15
};

// SDL3 button enum indices
enum {
    SDL_BTN_SOUTH = 0, SDL_BTN_EAST = 1, SDL_BTN_WEST = 2, SDL_BTN_NORTH = 3,
    SDL_BTN_BACK = 4, SDL_BTN_GUIDE = 5, SDL_BTN_START = 6,
    SDL_BTN_L3 = 7, SDL_BTN_R3 = 8, SDL_BTN_LB = 9, SDL_BTN_RB = 10,
    SDL_BTN_UP = 11, SDL_BTN_DOWN = 12, SDL_BTN_LEFT = 13, SDL_BTN_RIGHT = 14
};
enum {
    SDL_AXIS_LX = 0, SDL_AXIS_LY = 1, SDL_AXIS_RX = 2, SDL_AXIS_RY = 3,
    SDL_AXIS_LT = 4, SDL_AXIS_RT = 5
};

// Global atomic gate checked by the SDL3 IAT hook on totk.exe's input thread
static std::atomic<bool> g_blockGameController{false};
static PFN_SDL_GetGamepadButton g_real_SDL_GetGamepadButton = nullptr;
static PFN_SDL_GetGamepadAxis   g_real_SDL_GetGamepadAxis   = nullptr;
static PFN_SDL_GetGamepads      g_SDL_GetGamepads           = nullptr;
static PFN_SDL_OpenGamepad      g_SDL_OpenGamepad           = nullptr;
static PFN_SDL_free             g_SDL_free                  = nullptr;
static PFN_SDL_GamepadConnected g_SDL_GamepadConnected      = nullptr;
static bool g_sdlHookInstalled = false;

static unsigned char __cdecl hooked_SDL_GetGamepadButton(void *gamepad, int button) {
    if (g_blockGameController.load(std::memory_order_relaxed)) {
        return 0;
    }
    return g_real_SDL_GetGamepadButton ? g_real_SDL_GetGamepadButton(gamepad, button) : 0;
}

static short __cdecl hooked_SDL_GetGamepadAxis(void *gamepad, int axis) {
    if (g_blockGameController.load(std::memory_order_relaxed)) {
        return 0;
    }
    return g_real_SDL_GetGamepadAxis ? g_real_SDL_GetGamepadAxis(gamepad, axis) : 0;
}

struct MonEntry {
    HMONITOR hMon;
    RECT rcMonitor;
    RECT rcWork;
    bool primary;
};

struct HostConfig {
    std::wstring displayMode = L"auto";           // auto | window | overlay
    std::wstring overlayLayout = L"fullscreen";   // fullscreen | side_right | side_left | custom | hud_corner
    int overlayOpacity = 92;                      // 30..100
    bool overlayPassiveHud = false;               // true when minimap or status HUD widget is enabled
    std::wstring overlayHotkey = L"F9";
    std::wstring overlayGamepadCombo = L"LB+Back";
    std::wstring minimapHotkey = L"F10";
    std::wstring minimapGamepadCombo = L"LB+DPadUp";
    std::wstring statusHotkey = L"F8";
    std::wstring statusGamepadCombo = L"LB+DPadDown";
    std::wstring sidePanelHotkey = L"F7";
    std::wstring sidePanelGamepadCombo = L"LB+DPadRight";
    int monX = 0, monY = 0, monW = 1280, monH = 720;
    bool monSpecified = false;
};

struct HostState {
    HWND hwnd = nullptr;
    HWND gameHwnd = nullptr;
    HWND currentOwner = nullptr;
    HMONITOR lastGameMon = nullptr;
    HICON hIconBig = nullptr;
    HICON hIconSmall = nullptr;
    ICoreWebView2Environment *env = nullptr;
    ICoreWebView2Controller *controller = nullptr;
    ICoreWebView2Controller2 *controller2 = nullptr;
    ICoreWebView2 *webview = nullptr;
    PFN_XInputGetState xinputGetState = nullptr;
    HMODULE hXInput = nullptr;
    void *sdlPad = nullptr;
    PURAH_SDL_JoystickID sdlPadId = 0;

    std::wstring url;
    std::wstring userDataDir;
    std::wstring iconPath;
    std::wstring logPath;
    HostConfig cfg;
    std::wstring effectiveMode = L"window"; // resolved: window | overlay
    int monitorCount = 1;

    bool overlayOpen = false;
    bool startupToastPending = false;
    ULONGLONG startupToastUntil = 0;
    ULONGLONG unblockPadTick = 0;
    HotkeySlot hkSlots[HOTKEY_SLOT_COUNT];
    bool comboHeld[HOTKEY_SLOT_COUNT] = {false, false, false, false};
    bool padRecording = false;
    ULONGLONG lastToggleTick = 0;
    bool lastGameFg = false;
    bool lastVisible = false;
    bool lastClickThrough = false;
    bool lastToastVisible = false;
    RECT lastClientRect = {0, 0, 0, 0};
    LONG_PTR lastGameStyle = 0;
    bool nudgedFullscreenForHwnd = false;

    // Cached OS-level SetWindowRgn widget rectangles (eliminates DirectComposition darkening!)
    bool rgnFull = false;
    int rgnVw = 0, rgnVh = 0;
    std::vector<RegionRect> rgnRects;
    bool hasRgnSpec = false;

    // Native pad push dedup
    uint32_t lastPadMask = 0;
    float lastPadAxes[4] = {0, 0, 0, 0};
    float lastPadLT = 0, lastPadRT = 0;
    bool lastPadActiveSent = false;

    CRITICAL_SECTION lock;
    std::wstring pendingConfigJson;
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

static void host_log(const char *msg) {
    if (g_state.logPath.empty()) return;
    HANDLE hf = CreateFileW(
        g_state.logPath.c_str(),
        FILE_APPEND_DATA,
        FILE_SHARE_READ | FILE_SHARE_WRITE,
        nullptr,
        OPEN_ALWAYS,
        FILE_ATTRIBUTE_NORMAL,
        nullptr
    );
    if (hf != INVALID_HANDLE_VALUE) {
        SYSTEMTIME st{};
        GetLocalTime(&st);
        char line[512];
        int n = _snprintf_s(line, sizeof(line), _TRUNCATE, "[%04d-%02d-%02d %02d:%02d:%02d] [host] %s\r\n",
                            st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond, msg);
        if (n > 0) {
            DWORD w = 0;
            WriteFile(hf, line, (DWORD)n, &w, nullptr);
        }
        CloseHandle(hf);
    }
}

// --- IAT hooking helper for SDL3 inside totk.exe ---
static bool patch_iat_entry(HMODULE hMod, const char *targetDll, const char *funcName, void *hookFn, void **origOut) {
    if (!hMod || !targetDll || !funcName || !hookFn) return false;
    auto *base = (uint8_t *)hMod;
    auto *dos = (IMAGE_DOS_HEADER *)base;
    if (dos->e_magic != IMAGE_DOS_SIGNATURE) return false;
    auto *nt = (IMAGE_NT_HEADERS *)(base + dos->e_lfanew);
    if (nt->Signature != IMAGE_NT_SIGNATURE) return false;
    auto &dir = nt->OptionalHeader.DataDirectory[IMAGE_DIRECTORY_ENTRY_IMPORT];
    if (!dir.VirtualAddress) return false;

    auto *imp = (IMAGE_IMPORT_DESCRIPTOR *)(base + dir.VirtualAddress);
    for (; imp->Name; ++imp) {
        const char *dllName = (const char *)(base + imp->Name);
        if (_stricmp(dllName, targetDll) != 0) continue;
        auto *origThunk = (IMAGE_THUNK_DATA *)(base + (imp->OriginalFirstThunk ? imp->OriginalFirstThunk : imp->FirstThunk));
        auto *thunk = (IMAGE_THUNK_DATA *)(base + imp->FirstThunk);
        for (; origThunk->u1.AddressOfData; ++origThunk, ++thunk) {
            if (IMAGE_SNAP_BY_ORDINAL(origThunk->u1.Ordinal)) continue;
            auto *ibn = (IMAGE_IMPORT_BY_NAME *)(base + origThunk->u1.AddressOfData);
            if (strcmp((const char *)ibn->Name, funcName) == 0) {
                if (origOut && !*origOut) {
                    *origOut = (void *)thunk->u1.Function;
                }
                DWORD oldProt = 0;
                if (VirtualProtect(&thunk->u1.Function, sizeof(void *), PAGE_READWRITE, &oldProt)) {
                    thunk->u1.Function = (ULONG_PTR)hookFn;
                    VirtualProtect(&thunk->u1.Function, sizeof(void *), oldProt, &oldProt);
                    return true;
                }
                return false;
            }
        }
    }
    return false;
}

static void try_install_sdl3_hook() {
    if (g_sdlHookInstalled) return;
    HMODULE hSdl = GetModuleHandleW(L"SDL3.dll");
    if (!hSdl) return;
    if (!g_SDL_GetGamepads)      g_SDL_GetGamepads      = (PFN_SDL_GetGamepads)GetProcAddress(hSdl, "SDL_GetGamepads");
    if (!g_SDL_OpenGamepad)      g_SDL_OpenGamepad      = (PFN_SDL_OpenGamepad)GetProcAddress(hSdl, "SDL_OpenGamepad");
    if (!g_SDL_free)             g_SDL_free             = (PFN_SDL_free)GetProcAddress(hSdl, "SDL_free");
    if (!g_SDL_GamepadConnected) g_SDL_GamepadConnected = (PFN_SDL_GamepadConnected)GetProcAddress(hSdl, "SDL_GamepadConnected");
    if (!g_real_SDL_GetGamepadButton) g_real_SDL_GetGamepadButton = (PFN_SDL_GetGamepadButton)GetProcAddress(hSdl, "SDL_GetGamepadButton");
    if (!g_real_SDL_GetGamepadAxis)   g_real_SDL_GetGamepadAxis   = (PFN_SDL_GetGamepadAxis)GetProcAddress(hSdl, "SDL_GetGamepadAxis");

    HMODULE hExe = GetModuleHandleW(nullptr);
    bool bOk = patch_iat_entry(hExe, "SDL3.dll", "SDL_GetGamepadButton", (void *)hooked_SDL_GetGamepadButton, (void **)&g_real_SDL_GetGamepadButton);
    bool aOk = patch_iat_entry(hExe, "SDL3.dll", "SDL_GetGamepadAxis",   (void *)hooked_SDL_GetGamepadAxis,   (void **)&g_real_SDL_GetGamepadAxis);
    if (bOk || aOk) {
        g_sdlHookInstalled = true;
        char buf[128];
        _snprintf_s(buf, sizeof(buf), _TRUNCATE, "SDL3 IAT hook installed: button=%d axis=%d", bOk ? 1 : 0, aOk ? 1 : 0);
        host_log(buf);
    }
}

static void restore_sdl3_hook() {
    if (!g_sdlHookInstalled) return;
    g_blockGameController.store(false, std::memory_order_relaxed);
    HMODULE hExe = GetModuleHandleW(nullptr);
    if (g_real_SDL_GetGamepadButton) patch_iat_entry(hExe, "SDL3.dll", "SDL_GetGamepadButton", (void *)g_real_SDL_GetGamepadButton, nullptr);
    if (g_real_SDL_GetGamepadAxis)   patch_iat_entry(hExe, "SDL3.dll", "SDL_GetGamepadAxis",   (void *)g_real_SDL_GetGamepadAxis,   nullptr);
    g_sdlHookInstalled = false;
}

// --- Lightweight JSON field helpers ---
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
    if (json_get_string(json, L"displayMode", s) && (s == L"auto" || s == L"window" || s == L"overlay")) cfg.displayMode = s;
    if (json_get_string(json, L"overlayLayout", s)) {
        if (s == L"side_panel") s = L"side_right";
        if (s == L"fullscreen" || s == L"side_right" || s == L"side_left" || s == L"custom" || s == L"hud_corner") {
            cfg.overlayLayout = s;
        }
    }
    if (json_get_int(json, L"overlayOpacity", i)) cfg.overlayOpacity = std::max(30, std::min(100, i));
    if (json_get_bool(json, L"overlayPassiveHud", b)) cfg.overlayPassiveHud = b;
    if (json_get_string(json, L"overlayHotkey", s) && !s.empty()) cfg.overlayHotkey = s;
    if (json_get_string(json, L"overlayGamepadCombo", s)) cfg.overlayGamepadCombo = s;
    if (json_get_string(json, L"minimapHotkey", s) && !s.empty()) cfg.minimapHotkey = s;
    if (json_get_string(json, L"minimapGamepadCombo", s)) cfg.minimapGamepadCombo = s;
    if (json_get_string(json, L"statusHotkey", s) && !s.empty()) cfg.statusHotkey = s;
    if (json_get_string(json, L"statusGamepadCombo", s)) cfg.statusGamepadCombo = s;
    if (json_get_string(json, L"sidePanelHotkey", s) && !s.empty()) cfg.sidePanelHotkey = s;
    if (json_get_string(json, L"sidePanelGamepadCombo", s)) cfg.sidePanelGamepadCombo = s;
    int mx = 0, my = 0, mw = 0, mh = 0;
    if (json_get_int(json, L"monX", mx) && json_get_int(json, L"monY", my) &&
        json_get_int(json, L"monW", mw) && json_get_int(json, L"monH", mh) && mw > 100 && mh > 100) {
        cfg.monX = mx; cfg.monY = my; cfg.monW = mw; cfg.monH = mh; cfg.monSpecified = true;
    }
}

// --- Monitor & Game Window Discovery ---
static BOOL CALLBACK enum_mon_list_cb(HMONITOR hMon, HDC, LPRECT, LPARAM lp) {
    auto *vec = (std::vector<MonEntry> *)lp;
    MONITORINFO mi{};
    mi.cbSize = sizeof(mi);
    if (GetMonitorInfoW(hMon, &mi)) {
        MonEntry e{};
        e.hMon = hMon;
        e.rcMonitor = mi.rcMonitor;
        e.rcWork = mi.rcWork;
        e.primary = (mi.dwFlags & MONITORINFOF_PRIMARY) != 0;
        vec->push_back(e);
    }
    return TRUE;
}

static std::vector<MonEntry> get_monitors() {
    std::vector<MonEntry> out;
    EnumDisplayMonitors(nullptr, nullptr, enum_mon_list_cb, (LPARAM)&out);
    return out;
}

static std::wstring resolve_effective_mode(int &outMonCount) {
    auto mons = get_monitors();
    outMonCount = (int)mons.size();
    if (g_state.cfg.displayMode == L"auto") {
        return (outMonCount >= 2) ? L"window" : L"overlay";
    }
    return g_state.cfg.displayMode;
}

struct GameWndCtx {
    DWORD selfPid = 0;
    HWND selfHwnd = nullptr;
    HWND best = nullptr;
    LONGLONG bestArea = 0;
};

static BOOL CALLBACK enum_game_wnd_cb(HWND hwnd, LPARAM lp) {
    auto *ctx = (GameWndCtx *)lp;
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

static HWND find_game_hwnd() {
    GameWndCtx ctx;
    ctx.selfPid = GetCurrentProcessId();
    ctx.selfHwnd = g_state.hwnd;
    EnumWindows(enum_game_wnd_cb, (LPARAM)&ctx);
    return ctx.best;
}

static bool get_game_client_screen_rect(HWND gameHwnd, RECT &outRc) {
    if (!gameHwnd || !IsWindow(gameHwnd) || IsIconic(gameHwnd)) return false;
    RECT cli{};
    if (!GetClientRect(gameHwnd, &cli)) return false;
    int w = cli.right - cli.left;
    int h = cli.bottom - cli.top;
    if (w < 200 || h < 150) return false;
    POINT tl = {cli.left, cli.top};
    if (!ClientToScreen(gameHwnd, &tl)) return false;

    outRc = RECT{tl.x, tl.y, tl.x + w, tl.y + h};
    return true;
}

static void prevent_vulkan_exclusive_flip(HWND gameHwnd) {
    if (!gameHwnd || !IsWindow(gameHwnd) || IsIconic(gameHwnd)) return;
    SetPropW(gameHwnd, L"Microsoft.Windows.Windowing.DisallowDirectFlip", (HANDLE)1);
    LONG_PTR st = GetWindowLongPtrW(gameHwnd, GWL_STYLE);
    bool borderless = ((st & WS_CAPTION) == 0);
    if (!borderless) {
        g_state.nudgedFullscreenForHwnd = false;
        g_state.lastGameStyle = st;
        return;
    }
    RECT wrc{};
    if (!GetWindowRect(gameHwnd, &wrc)) return;
    HMONITOR hMon = MonitorFromWindow(gameHwnd, MONITOR_DEFAULTTONEAREST);
    MONITORINFO mi{};
    mi.cbSize = sizeof(mi);
    if (!GetMonitorInfoW(hMon, &mi)) return;
    int mw = mi.rcMonitor.right - mi.rcMonitor.left;
    int mh = mi.rcMonitor.bottom - mi.rcMonitor.top;
    int ww = wrc.right - wrc.left;
    int wh = wrc.bottom - wrc.top;
    if (wrc.left == mi.rcMonitor.left && wrc.top == mi.rcMonitor.top && ww == mw && wh == mh) {
        if (!g_state.nudgedFullscreenForHwnd || st != g_state.lastGameStyle) {
            g_state.nudgedFullscreenForHwnd = true;
            g_state.lastGameStyle = st;
            SetWindowPos(gameHwnd, nullptr, mi.rcMonitor.left, mi.rcMonitor.top, mw, mh + 1,
                         SWP_NOZORDER | SWP_NOACTIVATE);
            host_log("Applied +1px borderless fullscreen DWM composition nudge to gameHwnd");
        }
    }
}

static void apply_cached_window_region() {
    if (!g_state.hwnd) return;
    if (g_state.effectiveMode != L"overlay") {
        SetWindowRgn(g_state.hwnd, nullptr, TRUE);
        return;
    }
    if (!g_state.hasRgnSpec || g_state.rgnFull) {
        SetWindowRgn(g_state.hwnd, nullptr, TRUE);
        return;
    }
    RECT cli{};
    GetClientRect(g_state.hwnd, &cli);
    int cw = cli.right - cli.left;
    int ch = cli.bottom - cli.top;
    if (cw <= 0 || ch <= 0 || g_state.rgnVw <= 0 || g_state.rgnVh <= 0) return;

    if (g_state.rgnRects.empty()) {
        HRGN empty = CreateRectRgn(0, 0, 0, 0);
        SetWindowRgn(g_state.hwnd, empty, TRUE);
        return;
    }

    float sx = (float)cw / (float)g_state.rgnVw;
    float sy = (float)ch / (float)g_state.rgnVh;
    HRGN combined = nullptr;
    for (const auto &rc : g_state.rgnRects) {
        int x1 = (int)floorf(rc.x * sx);
        int y1 = (int)floorf(rc.y * sy);
        int x2 = (int)ceilf((rc.x + rc.w) * sx);
        int y2 = (int)ceilf((rc.y + rc.h) * sy);
        int rad = (int)(rc.r * sx);
        HRGN part = (rad > 1)
            ? CreateRoundRectRgn(x1, y1, x2 + 1, y2 + 1, rad * 2, rad * 2)
            : CreateRectRgn(x1, y1, x2, y2);
        if (!part) continue;
        if (!combined) {
            combined = part;
        } else {
            CombineRgn(combined, combined, part, RGN_OR);
            DeleteObject(part);
        }
    }
    if (combined) {
        SetWindowRgn(g_state.hwnd, combined, TRUE);
    }
}

static bool parse_set_regions(const std::wstring &msg) {
    bool full = false;
    int vw = 0, vh = 0;
    json_get_bool(msg, L"full", full);
    json_get_int(msg, L"vw", vw);
    json_get_int(msg, L"vh", vh);

    std::vector<RegionRect> out;
    size_t pos = 0;
    if (json_find_value_start(msg, L"rects", pos) && pos < msg.size() && msg[pos] == L'[') {
        pos++;
        while (pos < msg.size() && msg[pos] != L']') {
            while (pos < msg.size() && (msg[pos] == L' ' || msg[pos] == L',' || msg[pos] == L'\t' || msg[pos] == L'\r' || msg[pos] == L'\n')) pos++;
            if (pos >= msg.size() || msg[pos] == L']') break;
            if (msg[pos] == L'[') {
                pos++;
                int vals[5] = {0, 0, 0, 0, 0};
                int idx = 0;
                while (pos < msg.size() && msg[pos] != L']') {
                    while (pos < msg.size() && (msg[pos] == L' ' || msg[pos] == L',')) pos++;
                    if (pos >= msg.size() || msg[pos] == L']') break;
                    wchar_t *endp = nullptr;
                    double dv = wcstod(msg.c_str() + pos, &endp);
                    if (endp == msg.c_str() + pos) break;
                    if (idx < 5) vals[idx++] = (int)round(dv);
                    pos = (size_t)(endp - msg.c_str());
                }
                if (pos < msg.size() && msg[pos] == L']') pos++;
                if (idx >= 4 && vals[2] > 0 && vals[3] > 0) {
                    out.push_back(RegionRect{vals[0], vals[1], vals[2], vals[3], vals[4]});
                }
            } else {
                pos++;
            }
        }
    }
    g_state.hasRgnSpec = true;
    g_state.rgnFull = full;
    if (vw > 0) g_state.rgnVw = vw;
    if (vh > 0) g_state.rgnVh = vh;
    g_state.rgnRects = std::move(out);
    apply_cached_window_region();
    return true;
}

static RECT pick_other_monitor_rect(HWND gameHwnd, bool fullScreenRect) {
    auto mons = get_monitors();
    if (mons.empty()) return RECT{0, 0, GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)};
    HMONITOR gameMon = gameHwnd ? MonitorFromWindow(gameHwnd, MONITOR_DEFAULTTONEAREST) : nullptr;
    if (mons.size() >= 2) {
        for (const auto &m : mons) {
            if (gameMon && m.hMon != gameMon) {
                return fullScreenRect ? m.rcMonitor : m.rcWork;
            }
        }
        // If gameHwnd isn't ready yet, prefer secondary monitor
        for (const auto &m : mons) {
            if (!m.primary) return fullScreenRect ? m.rcMonitor : m.rcWork;
        }
    }
    if (g_state.cfg.monSpecified) {
        return RECT{g_state.cfg.monX, g_state.cfg.monY, g_state.cfg.monX + g_state.cfg.monW, g_state.cfg.monY + g_state.cfg.monH};
    }
    return fullScreenRect ? mons[0].rcMonitor : mons[0].rcWork;
}

static bool is_game_or_self_foreground(HWND gameHwnd) {
    HWND fg = GetForegroundWindow();
    if (!fg) return false;
    if (fg == g_state.hwnd) return true;
    DWORD fgPid = 0;
    GetWindowThreadProcessId(fg, &fgPid);
    if (fgPid == GetCurrentProcessId()) return true;
    if (gameHwnd && fg == gameHwnd) return true;
    return false;
}

static void post_js_event(const std::wstring &js) {
    if (!g_state.webview || !g_state.hwnd) return;
    g_state.webview->ExecuteScript(js.c_str(), nullptr);
}

static void notify_js_state() {
    bool toastActive = (g_state.effectiveMode == L"overlay" && !g_state.overlayOpen &&
                        g_state.startupToastUntil > GetTickCount64());
    bool passive = (g_state.effectiveMode == L"overlay" && !g_state.overlayOpen);
    wchar_t buf[1024];
    swprintf_s(
        buf,
        L"window.__purahHostEvent && window.__purahHostEvent({"
        L"type:'host_state',displayMode:'%ls',configuredMode:'%ls',monitorCount:%d,"
        L"overlayOpen:%ls,overlayLayout:'%ls',overlayOpacity:%d,"
        L"passiveMode:%ls,startupToast:%ls,"
        L"hotkey:'%ls',gpCombo:'%ls',"
        L"minimapHotkey:'%ls',minimapGpCombo:'%ls',"
        L"statusHotkey:'%ls',statusGpCombo:'%ls',"
        L"sidePanelHotkey:'%ls',sidePanelGpCombo:'%ls'"
        L"});",
        g_state.effectiveMode.c_str(),
        g_state.cfg.displayMode.c_str(),
        g_state.monitorCount,
        g_state.overlayOpen ? L"true" : L"false",
        g_state.cfg.overlayLayout.c_str(),
        g_state.cfg.overlayOpacity,
        passive ? L"true" : L"false",
        toastActive ? L"true" : L"false",
        g_state.cfg.overlayHotkey.c_str(),
        g_state.cfg.overlayGamepadCombo.c_str(),
        g_state.cfg.minimapHotkey.c_str(),
        g_state.cfg.minimapGamepadCombo.c_str(),
        g_state.cfg.statusHotkey.c_str(),
        g_state.cfg.statusGamepadCombo.c_str(),
        g_state.cfg.sidePanelHotkey.c_str(),
        g_state.cfg.sidePanelGamepadCombo.c_str()
    );
    post_js_event(buf);
}

// --- Hotkey & Generic Gamepad Combo Parsers ---
static uint32_t parse_gamepad_combo(const std::wstring &spec) {
    if (spec.empty()) return 0;
    std::wstring low = spec;
    std::transform(low.begin(), low.end(), low.begin(), ::towlower);
    if (low == L"none" || low == L"disabled") return 0;
    if (low == L"lb_back")    return NP_LB | NP_BACK;
    if (low == L"l3_r3")      return NP_L3 | NP_R3;
    if (low == L"lb_rb_back") return NP_LB | NP_RB | NP_BACK;
    if (low == L"back_start") return NP_BACK | NP_START;

    uint32_t mask = 0;
    size_t start = 0;
    while (start < low.size()) {
        size_t plus = low.find(L'+', start);
        std::wstring tok = (plus == std::wstring::npos) ? low.substr(start) : low.substr(start, plus - start);
        start = (plus == std::wstring::npos) ? low.size() : plus + 1;
        while (!tok.empty() && tok.front() == L' ') tok.erase(tok.begin());
        while (!tok.empty() && tok.back() == L' ') tok.pop_back();
        if (tok.empty()) continue;

        if (tok == L"a") mask |= NP_A;
        else if (tok == L"b") mask |= NP_B;
        else if (tok == L"x") mask |= NP_X;
        else if (tok == L"y") mask |= NP_Y;
        else if (tok == L"lb" || tok == L"l1") mask |= NP_LB;
        else if (tok == L"rb" || tok == L"r1") mask |= NP_RB;
        else if (tok == L"lt" || tok == L"l2") mask |= NP_LT;
        else if (tok == L"rt" || tok == L"r2") mask |= NP_RT;
        else if (tok == L"back" || tok == L"view" || tok == L"select" || tok == L"minus") mask |= NP_BACK;
        else if (tok == L"start" || tok == L"menu" || tok == L"plus") mask |= NP_START;
        else if (tok == L"l3" || tok == L"ls") mask |= NP_L3;
        else if (tok == L"r3" || tok == L"rs") mask |= NP_R3;
        else if (tok == L"dpadup" || tok == L"up") mask |= NP_UP;
        else if (tok == L"dpaddown" || tok == L"down") mask |= NP_DOWN;
        else if (tok == L"dpadleft" || tok == L"left") mask |= NP_LEFT;
        else if (tok == L"dpadright" || tok == L"right") mask |= NP_RIGHT;
    }
    return mask;
}

static int count_bits32(uint32_t v) {
    int c = 0;
    while (v) { v &= (v - 1); ++c; }
    return c;
}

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
        } else if (tok.size() == 4 && tok.compare(0, 3, L"NUM") == 0 && tok[3] >= L'0' && tok[3] <= L'9') {
            outVk = VK_NUMPAD0 + (tok[3] - L'0');
        } else if (tok.size() == 1 && ((tok[0] >= L'A' && tok[0] <= L'Z') || (tok[0] >= L'0' && tok[0] <= L'9'))) {
            outVk = (UINT)tok[0];
        } else if (tok == L"TAB") outVk = VK_TAB;
        else if (tok == L"BACKSPACE" || tok == L"BS") outVk = VK_BACK;
        else if (tok == L"TILDE" || tok == L"~" || tok == L"`" || tok == L"BACKQUOTE") outVk = VK_OEM_3;
        else if (tok == L"-" || tok == L"MINUS" || tok == L"OEM_MINUS") outVk = VK_OEM_MINUS;
        else if (tok == L"=" || tok == L"EQUAL" || tok == L"EQUALS") outVk = VK_OEM_PLUS;
        else if (tok == L"[") outVk = VK_OEM_4;
        else if (tok == L"]") outVk = VK_OEM_6;
        else if (tok == L"\\") outVk = VK_OEM_5;
        else if (tok == L";") outVk = VK_OEM_1;
        else if (tok == L",") outVk = VK_OEM_COMMA;
        else if (tok == L".") outVk = VK_OEM_PERIOD;
        else if (tok == L"/") outVk = VK_OEM_2;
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

static const std::wstring &get_hotkey_spec(int slot) {
    switch (slot) {
    case ACTION_TOGGLE_MINIMAP:   return g_state.cfg.minimapHotkey;
    case ACTION_TOGGLE_STATUS:    return g_state.cfg.statusHotkey;
    case ACTION_TOGGLE_SIDEPANEL: return g_state.cfg.sidePanelHotkey;
    default:                      return g_state.cfg.overlayHotkey;
    }
}

static const std::wstring &get_gp_combo_spec(int slot) {
    switch (slot) {
    case ACTION_TOGGLE_MINIMAP:   return g_state.cfg.minimapGamepadCombo;
    case ACTION_TOGGLE_STATUS:    return g_state.cfg.statusGamepadCombo;
    case ACTION_TOGGLE_SIDEPANEL: return g_state.cfg.sidePanelGamepadCombo;
    default:                      return g_state.cfg.overlayGamepadCombo;
    }
}

static void register_overlay_hotkey() {
    if (!g_state.hwnd) return;
    for (int i = 0; i < HOTKEY_SLOT_COUNT; ++i) {
        HotkeySlot &sl = g_state.hkSlots[i];
        if (sl.registered) {
            UnregisterHotKey(g_state.hwnd, HOTKEY_BASE_ID + i);
            sl.registered = false;
        }
        sl.mods = 0;
        sl.vk = 0;
        UINT mods = 0, vk = 0;
        if (parse_hotkey(get_hotkey_spec(i), mods, vk)) {
            sl.mods = mods;
            sl.vk = vk;
            if (RegisterHotKey(g_state.hwnd, HOTKEY_BASE_ID + i, mods, vk)) {
                sl.registered = true;
            } else {
                char buf[160];
                _snprintf_s(buf, sizeof(buf), _TRUNCATE, "RegisterHotKey slot %d (%ls) failed (err=%lu); using fallback",
                            i, get_hotkey_spec(i).c_str(), GetLastError());
                host_log(buf);
            }
        }
    }
}

static void sync_webview_bounds() {
    if (!g_state.controller || !g_state.hwnd) return;
    RECT rc{};
    GetClientRect(g_state.hwnd, &rc);
    g_state.controller->put_Bounds(rc);
}

static void set_window_owner(HWND owner) {
    if (!g_state.hwnd || g_state.currentOwner == owner) return;
    SetWindowLongPtrW(g_state.hwnd, GWLP_HWNDPARENT, (LONG_PTR)owner);
    g_state.currentOwner = owner;
}

static void update_controller_block_flag(bool gameFg) {
    ULONGLONG now = GetTickCount64();
    bool block = false;
    if (now < g_state.unblockPadTick) {
        block = true;
    } else if (g_state.effectiveMode == L"overlay") {
        block = g_state.overlayOpen && gameFg;
    } else {
        block = (GetForegroundWindow() == g_state.hwnd);
    }
    g_blockGameController.store(block, std::memory_order_relaxed);
}

static void set_webview_visible(bool vis) {
    if (g_state.controller) {
        g_state.controller->put_IsVisible(vis ? TRUE : FALSE);
    }
}

static void apply_window_mode(bool forcePos, bool preserveOverlayState) {
    HWND hwnd = g_state.hwnd;
    if (!hwnd) return;

    int monCount = 1;
    std::wstring prevEff = g_state.effectiveMode;
    std::wstring eff = resolve_effective_mode(monCount);
    g_state.effectiveMode = eff;
    g_state.monitorCount = monCount;

    HWND gameHwnd = find_game_hwnd();
    if (gameHwnd) g_state.gameHwnd = gameHwnd;
    bool isOverlay = (eff == L"overlay");

    // Never mutate GWLP_HWNDPARENT dynamically — keep unowned HWND_TOPMOST for reliable F11 fullscreen Z-order!
    set_window_owner(nullptr);

    if (isOverlay) {
        if (!preserveOverlayState && prevEff != L"overlay") {
            g_state.overlayOpen = false;
            g_state.startupToastPending = true;
        }

        if (g_state.gameHwnd) prevent_vulkan_exclusive_flip(g_state.gameHwnd);

        // OS-level SetWindowRgn clips out all empty areas so LWA_ALPHA NEVER darkens the game!
        LONG_PTR style = WS_POPUP | WS_CLIPCHILDREN;
        LONG_PTR exStyle = WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED;
        if (!g_state.overlayOpen) {
            exStyle |= WS_EX_TRANSPARENT | WS_EX_NOACTIVATE;
        }

        SetWindowLongPtrW(hwnd, GWL_STYLE, style);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, exStyle);

        BYTE alpha = g_state.overlayOpen
            ? (BYTE)((std::max(30, std::min(100, g_state.cfg.overlayOpacity)) * 255) / 100)
            : (BYTE)242;
        SetLayeredWindowAttributes(hwnd, 0, alpha, LWA_ALPHA);

        MARGINS margins = {0, 0, 0, 0};
        DwmExtendFrameIntoClientArea(hwnd, &margins);
        if (g_state.controller2) {
            COREWEBVIEW2_COLOR bg = {255, 11, 17, 22};
            g_state.controller2->put_DefaultBackgroundColor(bg);
        }

        bool gameFg = is_game_or_self_foreground(g_state.gameHwnd);
        if (g_state.gameHwnd && gameFg && g_state.startupToastPending) {
            g_state.startupToastPending = false;
            g_state.startupToastUntil = GetTickCount64() + 6500;
        }
        bool toastActive = (!g_state.overlayOpen && g_state.startupToastUntil > GetTickCount64());
        bool shouldShow = gameFg && (g_state.overlayOpen || g_state.cfg.overlayPassiveHud || toastActive);

        if (!g_state.gameHwnd && (g_state.overlayOpen || g_state.cfg.overlayPassiveHud || toastActive)) {
            shouldShow = (g_state.overlayOpen || GetForegroundWindow() == hwnd);
        }

        RECT rc{};
        bool hasCli = get_game_client_screen_rect(g_state.gameHwnd, rc);
        if (!hasCli) {
            rc = pick_other_monitor_rect(nullptr, false);
        }
        g_state.lastClientRect = rc;
        g_state.lastGameFg = gameFg;
        g_state.lastToastVisible = toastActive;
        g_state.lastClickThrough = !g_state.overlayOpen;

        if (!g_state.overlayOpen && !g_state.hasRgnSpec) {
            // Start clipped empty until JS sends exact widget rects (prevents any dark flash!)
            HRGN empty = CreateRectRgn(0, 0, 0, 0);
            SetWindowRgn(hwnd, empty, TRUE);
        } else {
            apply_cached_window_region();
        }

        if (shouldShow) {
            UINT flags = SWP_FRAMECHANGED | SWP_SHOWWINDOW;
            if (!g_state.overlayOpen) flags |= SWP_NOACTIVATE;
            SetWindowPos(hwnd, HWND_TOPMOST, rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top, flags);
            ShowWindow(hwnd, g_state.overlayOpen ? SW_SHOW : SW_SHOWNOACTIVATE);
            set_webview_visible(true);
            g_state.lastVisible = true;
            if (g_state.overlayOpen) {
                SetForegroundWindow(hwnd);
                if (g_state.controller) g_state.controller->MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
            }
        } else {
            set_webview_visible(false);
            ShowWindow(hwnd, SW_HIDE);
            g_state.lastVisible = false;
        }
    } else {
        g_state.overlayOpen = false;
        g_state.startupToastPending = false;
        g_state.startupToastUntil = 0;
        SetWindowRgn(hwnd, nullptr, TRUE);

        LONG_PTR style = WS_POPUP | (monCount >= 2 ? 0 : WS_THICKFRAME) | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_CLIPCHILDREN;
        LONG_PTR exStyle = WS_EX_APPWINDOW;
        SetWindowLongPtrW(hwnd, GWL_STYLE, style);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, exStyle);

        MARGINS margins = {0, 0, 0, 0};
        DwmExtendFrameIntoClientArea(hwnd, &margins);
        if (g_state.controller2) {
            COREWEBVIEW2_COLOR bg = {255, 11, 17, 22};
            g_state.controller2->put_DefaultBackgroundColor(bg);
        }

        BOOL dark = TRUE;
        DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark, sizeof(dark));
        DWORD cornerPref = (monCount >= 2) ? 1 : 2;
        DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &cornerPref, sizeof(cornerPref));

        if (forcePos || prevEff != L"window") {
            bool useFullMonitor = (monCount >= 2);
            RECT mon = pick_other_monitor_rect(g_state.gameHwnd, useFullMonitor);
            g_state.lastGameMon = g_state.gameHwnd ? MonitorFromWindow(g_state.gameHwnd, MONITOR_DEFAULTTONEAREST) : nullptr;
            SetWindowPos(hwnd, HWND_NOTOPMOST, mon.left, mon.top, mon.right - mon.left, mon.bottom - mon.top,
                         SWP_FRAMECHANGED | SWP_SHOWWINDOW | (g_state.gameHwnd ? SWP_NOACTIVATE : 0));
            ShowWindow(hwnd, useFullMonitor ? SW_SHOWNOACTIVATE : SW_MAXIMIZE);
            set_webview_visible(true);
            g_state.lastVisible = true;
        } else {
            SetWindowPos(hwnd, HWND_NOTOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_FRAMECHANGED | SWP_SHOWWINDOW);
            set_webview_visible(true);
            g_state.lastVisible = true;
        }
    }

    sync_webview_bounds();
    update_controller_block_flag(is_game_or_self_foreground(g_state.gameHwnd));
    notify_js_state();
}

static void toggle_overlay_state() {
    if (g_state.effectiveMode != L"overlay") {
        // Explicit hotkey/button while in window mode opens overlay interactively
        g_state.cfg.displayMode = L"overlay";
        g_state.overlayOpen = true;
        apply_window_mode(false, true);
        return;
    }

    bool opening = !g_state.overlayOpen;
    g_state.overlayOpen = opening;
    g_state.unblockPadTick = GetTickCount64() + (opening ? 220 : 280);
    {
        char buf[128];
        _snprintf_s(buf, sizeof(buf), _TRUNCATE, "toggle_overlay_state -> open=%d (eff=%ls, gameHwnd=%p)",
                    opening ? 1 : 0, g_state.effectiveMode.c_str(), (void *)g_state.gameHwnd);
        host_log(buf);
    }
    if (!opening && g_state.gameHwnd && IsWindow(g_state.gameHwnd)) {
        // Restore focus cleanly to game before hiding/making click-through
        SetForegroundWindow(g_state.gameHwnd);
    }
    apply_window_mode(false, true);
    if (!opening && g_state.gameHwnd && IsWindow(g_state.gameHwnd)) {
        SetForegroundWindow(g_state.gameHwnd);
    }
}

static void tick_overlay_tracking() {
    try_install_sdl3_hook();
    HWND gameHwnd = find_game_hwnd();
    if (gameHwnd) g_state.gameHwnd = gameHwnd;

    if (g_state.effectiveMode == L"window") {
        // If user moved totk.exe to another monitor on a dual-screen setup, move Purah Pad to the other monitor!
        if (g_state.monitorCount >= 2 && g_state.gameHwnd && g_state.cfg.displayMode == L"auto") {
            HMONITOR gm = MonitorFromWindow(g_state.gameHwnd, MONITOR_DEFAULTTONEAREST);
            if (gm && gm != g_state.lastGameMon) {
                g_state.lastGameMon = gm;
                RECT mon = pick_other_monitor_rect(g_state.gameHwnd, true);
                SetWindowPos(g_state.hwnd, HWND_NOTOPMOST, mon.left, mon.top, mon.right - mon.left, mon.bottom - mon.top,
                             SWP_NOACTIVATE | SWP_SHOWWINDOW);
                sync_webview_bounds();
            }
        }
        update_controller_block_flag(is_game_or_self_foreground(g_state.gameHwnd));
        return;
    }

    // Overlay mode: Alt+Tab & Minimize guard + exact client-area tracking
    bool gameFg = is_game_or_self_foreground(g_state.gameHwnd);
    ULONGLONG now = GetTickCount64();

    if (g_state.gameHwnd && gameFg && g_state.startupToastPending) {
        g_state.startupToastPending = false;
        g_state.startupToastUntil = now + 6500;
        notify_js_state();
    }

    bool toastActive = (!g_state.overlayOpen && g_state.startupToastUntil > now);
    if (toastActive != g_state.lastToastVisible) {
        g_state.lastToastVisible = toastActive;
        notify_js_state();
    }

    bool shouldShow = gameFg && (g_state.overlayOpen || g_state.cfg.overlayPassiveHud || toastActive);
    if (!g_state.gameHwnd) {
        // Standalone test (no gameHwnd)
        shouldShow = g_state.overlayOpen || (g_state.cfg.overlayPassiveHud && gameFg);
    }

    if (g_state.gameHwnd) {
        prevent_vulkan_exclusive_flip(g_state.gameHwnd);
    }

    if (!shouldShow) {
        if (g_state.lastVisible) {
            set_webview_visible(false);
            ShowWindow(g_state.hwnd, SW_HIDE);
            g_state.lastVisible = false;
        }
        // If Alt+Tab happened while overlay was open, keep game controller unblocked
        update_controller_block_flag(gameFg);
        g_state.lastGameFg = gameFg;
        return;
    }

    RECT rc{};
    bool hasCli = get_game_client_screen_rect(g_state.gameHwnd, rc);
    if (hasCli) {
        bool rectChanged = !EqualRect(&rc, &g_state.lastClientRect);
        if (rectChanged || !g_state.lastVisible || gameFg != g_state.lastGameFg) {
            g_state.lastClientRect = rc;
            UINT flags = SWP_SHOWWINDOW | (g_state.overlayOpen ? 0 : SWP_NOACTIVATE);
            SetWindowPos(g_state.hwnd, HWND_TOPMOST, rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top, flags);
            ShowWindow(g_state.hwnd, g_state.overlayOpen ? SW_SHOW : SW_SHOWNOACTIVATE);
            set_webview_visible(true);
            g_state.lastVisible = true;
            sync_webview_bounds();
            apply_cached_window_region();
        }
    } else if (!g_state.lastVisible) {
        ShowWindow(g_state.hwnd, g_state.overlayOpen ? SW_SHOW : SW_SHOWNOACTIVATE);
        set_webview_visible(true);
        g_state.lastVisible = true;
    }

    g_state.lastGameFg = gameFg;
    update_controller_block_flag(gameFg);
}

static bool read_controller_state(uint32_t &outMask, float outAxes[4], float &outLT, float &outRT) {
    outMask = 0;
    outAxes[0] = outAxes[1] = outAxes[2] = outAxes[3] = 0.0f;
    outLT = outRT = 0.0f;

    // 1. Prefer SDL3 (supports DualSense, Switch Pro, Xbox, generic!)
    if (g_SDL_GetGamepads && g_SDL_OpenGamepad && g_real_SDL_GetGamepadButton && g_real_SDL_GetGamepadAxis) {
        if (g_state.sdlPad && g_SDL_GamepadConnected && !g_SDL_GamepadConnected(g_state.sdlPad)) {
            g_state.sdlPad = nullptr;
            g_state.sdlPadId = 0;
        }
        if (!g_state.sdlPad) {
            int cnt = 0;
            PURAH_SDL_JoystickID *ids = g_SDL_GetGamepads(&cnt);
            if (ids && cnt > 0) {
                g_state.sdlPadId = ids[0];
                g_state.sdlPad = g_SDL_OpenGamepad(ids[0]);
            }
            if (ids && g_SDL_free) g_SDL_free(ids);
        }
        if (g_state.sdlPad) {
            auto b = [&](int idx) -> bool { return g_real_SDL_GetGamepadButton(g_state.sdlPad, idx) != 0; };
            if (b(SDL_BTN_SOUTH)) outMask |= NP_A;
            if (b(SDL_BTN_EAST))  outMask |= NP_B;
            if (b(SDL_BTN_WEST))  outMask |= NP_X;
            if (b(SDL_BTN_NORTH)) outMask |= NP_Y;
            if (b(SDL_BTN_LB))    outMask |= NP_LB;
            if (b(SDL_BTN_RB))    outMask |= NP_RB;
            if (b(SDL_BTN_BACK))  outMask |= NP_BACK;
            if (b(SDL_BTN_START)) outMask |= NP_START;
            if (b(SDL_BTN_L3))    outMask |= NP_L3;
            if (b(SDL_BTN_R3))    outMask |= NP_R3;
            if (b(SDL_BTN_UP))    outMask |= NP_UP;
            if (b(SDL_BTN_DOWN))  outMask |= NP_DOWN;
            if (b(SDL_BTN_LEFT))  outMask |= NP_LEFT;
            if (b(SDL_BTN_RIGHT)) outMask |= NP_RIGHT;

            outAxes[0] = std::max(-1.0f, std::min(1.0f, g_real_SDL_GetGamepadAxis(g_state.sdlPad, SDL_AXIS_LX) / 32767.0f));
            outAxes[1] = std::max(-1.0f, std::min(1.0f, g_real_SDL_GetGamepadAxis(g_state.sdlPad, SDL_AXIS_LY) / 32767.0f));
            outAxes[2] = std::max(-1.0f, std::min(1.0f, g_real_SDL_GetGamepadAxis(g_state.sdlPad, SDL_AXIS_RX) / 32767.0f));
            outAxes[3] = std::max(-1.0f, std::min(1.0f, g_real_SDL_GetGamepadAxis(g_state.sdlPad, SDL_AXIS_RY) / 32767.0f));
            outLT = std::max(0.0f, std::min(1.0f, g_real_SDL_GetGamepadAxis(g_state.sdlPad, SDL_AXIS_LT) / 32767.0f));
            outRT = std::max(0.0f, std::min(1.0f, g_real_SDL_GetGamepadAxis(g_state.sdlPad, SDL_AXIS_RT) / 32767.0f));
            if (outLT > 0.35f) outMask |= NP_LT;
            if (outRT > 0.35f) outMask |= NP_RT;
            return true;
        }
    }

    // 2. Fallback to XInput
    if (g_state.xinputGetState) {
        for (DWORD i = 0; i < 4; ++i) {
            PURAH_XINPUT_STATE st{};
            if (g_state.xinputGetState(i, &st) == ERROR_SUCCESS) {
                WORD wb = st.Gamepad.wButtons;
                if (wb & XI_A) outMask |= NP_A;
                if (wb & XI_B) outMask |= NP_B;
                if (wb & XI_X) outMask |= NP_X;
                if (wb & XI_Y) outMask |= NP_Y;
                if (wb & XI_LEFT_SHOULDER)  outMask |= NP_LB;
                if (wb & XI_RIGHT_SHOULDER) outMask |= NP_RB;
                if (wb & XI_BACK)  outMask |= NP_BACK;
                if (wb & XI_START) outMask |= NP_START;
                if (wb & XI_LEFT_THUMB)  outMask |= NP_L3;
                if (wb & XI_RIGHT_THUMB) outMask |= NP_R3;
                if (wb & XI_DPAD_UP)    outMask |= NP_UP;
                if (wb & XI_DPAD_DOWN)  outMask |= NP_DOWN;
                if (wb & XI_DPAD_LEFT)  outMask |= NP_LEFT;
                if (wb & XI_DPAD_RIGHT) outMask |= NP_RIGHT;

                outAxes[0] = std::max(-1.0f, std::min(1.0f, st.Gamepad.sThumbLX / 32767.0f));
                outAxes[1] = std::max(-1.0f, std::min(1.0f, -st.Gamepad.sThumbLY / 32767.0f));
                outAxes[2] = std::max(-1.0f, std::min(1.0f, st.Gamepad.sThumbRX / 32767.0f));
                outAxes[3] = std::max(-1.0f, std::min(1.0f, -st.Gamepad.sThumbRY / 32767.0f));
                outLT = st.Gamepad.bLeftTrigger / 255.0f;
                outRT = st.Gamepad.bRightTrigger / 255.0f;
                if (outLT > 0.35f) outMask |= NP_LT;
                if (outRT > 0.35f) outMask |= NP_RT;
                return true;
            }
        }
    }
    return false;
}

static void trigger_host_action(int action) {
    if (action == ACTION_TOGGLE_OVERLAY) {
        toggle_overlay_state();
        return;
    }
    if (action == ACTION_TOGGLE_MINIMAP) {
        g_state.cfg.overlayPassiveHud = true;
        post_js_event(L"window.__purahHostEvent && window.__purahHostEvent({type:'host_shortcut',action:'toggle_minimap'});");
        return;
    }
    if (action == ACTION_TOGGLE_STATUS) {
        g_state.cfg.overlayPassiveHud = true;
        post_js_event(L"window.__purahHostEvent && window.__purahHostEvent({type:'host_shortcut',action:'toggle_status'});");
        return;
    }
    if (action == ACTION_TOGGLE_SIDEPANEL) {
        if (g_state.effectiveMode != L"overlay") {
            g_state.cfg.displayMode = L"overlay";
        }
        bool isSide = (g_state.cfg.overlayLayout == L"side_right" || g_state.cfg.overlayLayout == L"side_left");
        if (g_state.overlayOpen && isSide) {
            toggle_overlay_state();
        } else {
            if (!isSide) g_state.cfg.overlayLayout = L"side_right";
            g_state.overlayOpen = true;
            g_state.unblockPadTick = GetTickCount64() + 240;
            apply_window_mode(false, true);
            post_js_event(L"window.__purahHostEvent && window.__purahHostEvent({type:'host_shortcut',action:'toggle_side_panel',opened:true});");
        }
    }
}

static void poll_hotkey_fallback() {
    bool fg = is_game_or_self_foreground(g_state.gameHwnd);
    ULONGLONG now = GetTickCount64();
    bool ctrlDown = (GetAsyncKeyState(VK_CONTROL) & 0x8000) != 0;
    bool altDown  = (GetAsyncKeyState(VK_MENU)    & 0x8000) != 0;
    bool shfDown  = (GetAsyncKeyState(VK_SHIFT)   & 0x8000) != 0;

    for (int i = 0; i < HOTKEY_SLOT_COUNT; ++i) {
        HotkeySlot &sl = g_state.hkSlots[i];
        if (sl.registered || sl.vk == 0) {
            sl.fallbackHeld = false;
            continue;
        }
        if (!fg) {
            sl.fallbackHeld = false;
            continue;
        }
        bool mainDown = (GetAsyncKeyState((int)sl.vk) & 0x8000) != 0;
        bool ctrlOk = ((sl.mods & MOD_CONTROL) != 0) == ctrlDown;
        bool altOk  = ((sl.mods & MOD_ALT)     != 0) == altDown;
        bool shfOk  = ((sl.mods & MOD_SHIFT)   != 0) == shfDown;
        bool down = mainDown && ctrlOk && altOk && shfOk;
        if (down && !sl.fallbackHeld && (now - g_state.lastToggleTick) > 350) {
            g_state.lastToggleTick = now;
            sl.fallbackHeld = true;
            trigger_host_action(i);
            return;
        }
        sl.fallbackHeld = down;
    }
}

static void poll_gamepad_and_bridge() {
    poll_hotkey_fallback();
    uint32_t mask = 0;
    float axes[4] = {0, 0, 0, 0};
    float lt = 0, rt = 0;
    bool connected = read_controller_state(mask, axes, lt, rt);
    if (!connected) return;

    ULONGLONG now = GetTickCount64();

    // 1. Check all 4 configurable controller toggle combos (skip while JS is recording a new combo!)
    if (!g_state.padRecording) {
        bool fg = is_game_or_self_foreground(g_state.gameHwnd);
        int order[HOTKEY_SLOT_COUNT] = {0, 1, 2, 3};
        uint32_t reqs[HOTKEY_SLOT_COUNT] = {0, 0, 0, 0};
        for (int i = 0; i < HOTKEY_SLOT_COUNT; ++i) {
            reqs[i] = parse_gamepad_combo(get_gp_combo_spec(i));
        }
        // Evaluate more-specific combos (higher button count) first so e.g. LB+RB+Back beats LB+Back
        std::sort(order, order + HOTKEY_SLOT_COUNT, [&](int a, int b) {
            return count_bits32(reqs[a]) > count_bits32(reqs[b]);
        });

        for (int k = 0; k < HOTKEY_SLOT_COUNT; ++k) {
            int i = order[k];
            uint32_t req = reqs[i];
            bool pressed = (req != 0) && ((mask & req) == req) && (fg || !g_state.gameHwnd);
            if (pressed && !g_state.comboHeld[i] && (now - g_state.lastToggleTick) > 380) {
                g_state.lastToggleTick = now;
                g_state.comboHeld[i] = true;
                g_state.unblockPadTick = now + 260;
                g_blockGameController.store(true, std::memory_order_relaxed);
                trigger_host_action(i);
                return;
            }
            g_state.comboHeld[i] = pressed;
        }
    }

    // 2. Push normalized state directly to WebView2 JS when Purah Pad accepts controller input (or is recording a combo)
    bool shouldFeedJs = g_state.padRecording ||
                        (g_state.effectiveMode == L"overlay" && g_state.overlayOpen) ||
                        (g_state.effectiveMode == L"window" && GetForegroundWindow() == g_state.hwnd);

    if (!shouldFeedJs) {
        if (g_state.lastPadActiveSent) {
            g_state.lastPadActiveSent = false;
            g_state.lastPadMask = 0;
            post_js_event(L"window.__purahOnNativePad && window.__purahOnNativePad({connected:true,active:false,buttons:0,axes:[0,0,0,0],lt:0,rt:0});");
        }
        return;
    }

    // Filter out tiny axis jitter before calling ExecuteScript
    bool changed = !g_state.lastPadActiveSent || (mask != g_state.lastPadMask) ||
                   fabsf(lt - g_state.lastPadLT) > 0.04f || fabsf(rt - g_state.lastPadRT) > 0.04f;
    for (int i = 0; i < 4 && !changed; ++i) {
        if (fabsf(axes[i] - g_state.lastPadAxes[i]) > 0.03f) changed = true;
        if (fabsf(axes[i]) > 0.22f) changed = true;
    }
    if (changed) {
        g_state.lastPadActiveSent = true;
        g_state.lastPadMask = mask;
        g_state.lastPadLT = lt;
        g_state.lastPadRT = rt;
        for (int i = 0; i < 4; ++i) g_state.lastPadAxes[i] = axes[i];

        wchar_t js[256];
        swprintf_s(
            js,
            L"window.__purahOnNativePad && window.__purahOnNativePad({connected:true,active:true,buttons:%u,axes:[%.3f,%.3f,%.3f,%.3f],lt:%.3f,rt:%.3f});",
            mask, axes[0], axes[1], axes[2], axes[3], lt, rt
        );
        post_js_event(js);
    }
}

static void handle_web_message(const std::wstring &msg) {
    std::wstring type;
    if (!json_get_string(msg, L"type", type)) return;

    if (type == L"drag") {
        if (g_state.effectiveMode == L"window" && g_state.hwnd && !IsZoomed(g_state.hwnd)) {
            ReleaseCapture();
            SendMessageW(g_state.hwnd, WM_NCLBUTTONDOWN, HTCAPTION, 0);
        }
    } else if (type == L"minimize") {
        if (g_state.hwnd) ShowWindow(g_state.hwnd, SW_MINIMIZE);
    } else if (type == L"maximize") {
        if (g_state.hwnd && g_state.effectiveMode == L"window") {
            ShowWindow(g_state.hwnd, IsZoomed(g_state.hwnd) ? SW_RESTORE : SW_MAXIMIZE);
        }
    } else if (type == L"close") {
        if (g_state.effectiveMode == L"overlay" && g_state.overlayOpen) {
            toggle_overlay_state();
        } else if (g_state.hwnd) {
            PostMessageW(g_state.hwnd, WM_CLOSE, 0, 0);
        }
    } else if (type == L"toggle_overlay") {
        toggle_overlay_state();
    } else if (type == L"request_state") {
        notify_js_state();
    } else if (type == L"set_regions") {
        parse_set_regions(msg);
    } else if (type == L"set_recording_pad") {
        bool rec = false;
        json_get_bool(msg, L"active", rec);
        g_state.padRecording = rec;
        for (int i = 0; i < HOTKEY_SLOT_COUNT; ++i) g_state.comboHeld[i] = false;
    } else if (type == L"focus_game") {
        if (g_state.gameHwnd && IsWindow(g_state.gameHwnd)) SetForegroundWindow(g_state.gameHwnd);
    } else if (type == L"apply_config") {
        bool wasInteractive = g_state.overlayOpen;
        parse_config_into(msg, g_state.cfg);
        register_overlay_hotkey();
        int mc = 1;
        std::wstring nextEff = resolve_effective_mode(mc);
        if (nextEff == L"overlay" && (wasInteractive || g_state.effectiveMode != L"overlay")) {
            g_state.overlayOpen = true;
        }
        apply_window_mode(nextEff == L"window" && g_state.effectiveMode != L"window", true);
    }
}

// --- Minimal COM Callbacks ---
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

class NavDoneHandler : public ICoreWebView2NavigationCompletedEventHandler {
    std::atomic<LONG> ref_{1};
public:
    ULONG STDMETHODCALLTYPE AddRef() override { return ++ref_; }
    ULONG STDMETHODCALLTYPE Release() override { LONG r = --ref_; if (r == 0) delete this; return r; }
    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID riid, void **ppv) override {
        if (!ppv) return E_POINTER;
        if (riid == IID_IUnknown || riid == IID_ICoreWebView2NavigationCompletedEventHandler) {
            *ppv = static_cast<ICoreWebView2NavigationCompletedEventHandler *>(this);
            AddRef();
            return S_OK;
        }
        *ppv = nullptr;
        return E_NOINTERFACE;
    }
    HRESULT STDMETHODCALLTYPE Invoke(ICoreWebView2 *, ICoreWebView2NavigationCompletedEventArgs *) override {
        notify_js_state();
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

            EventRegistrationToken navTok{};
            auto *navHandler = new NavDoneHandler();
            g_state.webview->add_NavigationCompleted(navHandler, &navTok);
            navHandler->Release();

            g_state.webview->AddScriptToExecuteOnDocumentCreated(
                L"window.__PURAH_NATIVE__ = true;"
                L"window.__purahNativePost = function(obj){"
                L"  try { window.chrome && window.chrome.webview && window.chrome.webview.postMessage(JSON.stringify(obj)); } catch(e) {}"
                L"};",
                nullptr
            );

            apply_window_mode(g_state.effectiveMode == L"window", false);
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
        if (wp == TRUE && g_state.effectiveMode == L"window") {
            if (IsZoomed(hwnd)) {
                auto *p = (NCCALCSIZE_PARAMS *)lp;
                HMONITOR hMon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
                MONITORINFO mi{};
                mi.cbSize = sizeof(mi);
                if (GetMonitorInfoW(hMon, &mi)) p->rgrc[0] = mi.rcWork;
            }
            return 0;
        }
        break;

    case WM_NCHITTEST:
        if (g_state.effectiveMode == L"window" && g_state.monitorCount < 2 && !IsZoomed(hwnd)) {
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
        apply_cached_window_region();
        return 0;

    case WM_HOTKEY:
        if (wp >= HOTKEY_BASE_ID && wp < HOTKEY_BASE_ID + HOTKEY_SLOT_COUNT) {
            trigger_host_action((int)(wp - HOTKEY_BASE_ID));
            return 0;
        }
        break;

    case WM_TIMER:
        if (wp == TIMER_PAD_ID) {
            poll_gamepad_and_bridge();
            return 0;
        } else if (wp == TIMER_TRACK_ID) {
            tick_overlay_tracking();
            return 0;
        }
        break;

    case WM_APP_APPLY_CONFIG: {
        std::wstring json;
        EnterCriticalSection(&g_state.lock);
        json.swap(g_state.pendingConfigJson);
        LeaveCriticalSection(&g_state.lock);
        if (!json.empty()) {
            bool wasInteractive = g_state.overlayOpen;
            std::wstring prevEff = g_state.effectiveMode;
            parse_config_into(json, g_state.cfg);
            register_overlay_hotkey();
            int mc = 1;
            std::wstring nextEff = resolve_effective_mode(mc);
            // Keep overlay open if user was actively editing settings inside it or switched directly to overlay
            if (nextEff == L"overlay" && (wasInteractive || (prevEff == L"window" && g_state.cfg.displayMode == L"overlay"))) {
                g_state.overlayOpen = true;
            }
            apply_window_mode(nextEff == L"window" && prevEff != L"window", true);
        }
        return 0;
    }

    case WM_APP_TOGGLE_OVERLAY:
        toggle_overlay_state();
        return 0;

    case WM_APP_SHUTDOWN:
        DestroyWindow(hwnd);
        return 0;

    case WM_DESTROY:
        g_state.shuttingDown.store(true);
        KillTimer(hwnd, TIMER_PAD_ID);
        KillTimer(hwnd, TIMER_TRACK_ID);
        restore_sdl3_hook();
        for (int i = 0; i < HOTKEY_SLOT_COUNT; ++i) {
            if (g_state.hkSlots[i].registered) {
                UnregisterHotKey(hwnd, HOTKEY_BASE_ID + i);
                g_state.hkSlots[i].registered = false;
            }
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
    g_state.logPath = g_state.userDataDir + L"\\..\\..\\data\\purah_host.log";
    g_state.cfg = HostConfig{};
    g_state.overlayOpen = false;
    g_state.startupToastPending = false;
    g_state.startupToastUntil = 0;
    g_state.currentOwner = nullptr;
    g_state.lastVisible = false;
    g_state.lastToastVisible = false;
    if (config_json) parse_config_into(config_json, g_state.cfg);

    // Match TotKRecompWindow physical coordinates 1:1 on high-DPI monitors
    {
        HMODULE hU32 = GetModuleHandleW(L"user32.dll");
        if (hU32) {
            typedef HANDLE (WINAPI *PFN_SetThreadDpiAwarenessContext)(HANDLE);
            auto fn = (PFN_SetThreadDpiAwarenessContext)GetProcAddress(hU32, "SetThreadDpiAwarenessContext");
            if (fn) fn(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
    }

    int monCount = 1;
    g_state.effectiveMode = resolve_effective_mode(monCount);
    g_state.monitorCount = monCount;
    if (g_state.effectiveMode == L"overlay") {
        g_state.overlayOpen = false;
        g_state.startupToastPending = true;
    }

    char initMsg[256];
    _snprintf_s(initMsg, sizeof(initMsg), _TRUNCATE, "purah_host_run: monitors=%d, cfgMode=%ls, effMode=%ls, hotkey=%ls, gp=%ls",
                monCount, g_state.cfg.displayMode.c_str(), g_state.effectiveMode.c_str(),
                g_state.cfg.overlayHotkey.c_str(), g_state.cfg.overlayGamepadCombo.c_str());
    host_log(initMsg);

    HRESULT hrCo = CoInitializeEx(nullptr, COINIT_APARTMENTTHREADED);
    bool shouldUninit = SUCCEEDED(hrCo);

    load_xinput();
    try_install_sdl3_hook();

    HINSTANCE hInst = GetModuleHandleW(nullptr);
    WNDCLASSEXW wc{};
    wc.cbSize = sizeof(wc);
    wc.style = CS_HREDRAW | CS_VREDRAW;
    wc.lpfnWndProc = host_wndproc;
    wc.hInstance = hInst;
    wc.hCursor = LoadCursorW(nullptr, IDC_ARROW);
    wc.hbrBackground = (HBRUSH)GetStockObject(BLACK_BRUSH);
    wc.lpszClassName = L"PurahPadNativeHost";
    RegisterClassExW(&wc);

    RECT startRc = pick_other_monitor_rect(find_game_hwnd(), monCount >= 2);
    HWND hwnd = CreateWindowExW(
        g_state.effectiveMode == L"overlay" ? (WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_LAYERED) : WS_EX_APPWINDOW,
        L"PurahPadNativeHost",
        L"Purah Pad — Tears of the Kingdom",
        WS_POPUP | WS_CLIPCHILDREN,
        startRc.left, startRc.top, startRc.right - startRc.left, startRc.bottom - startRc.top,
        nullptr, nullptr, hInst, nullptr
    );
    if (!hwnd) {
        if (shouldUninit) CoUninitialize();
        return 3;
    }
    if (g_state.effectiveMode == L"overlay") {
        SetLayeredWindowAttributes(hwnd, 0, 242, LWA_ALPHA);
        HRGN empty = CreateRectRgn(0, 0, 0, 0);
        SetWindowRgn(hwnd, empty, TRUE);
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
    SetTimer(hwnd, TIMER_PAD_ID, 16, nullptr);
    SetTimer(hwnd, TIMER_TRACK_ID, 80, nullptr);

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

    restore_sdl3_hook();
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
    restore_sdl3_hook();
    if (g_state.hwnd) PostMessageW(g_state.hwnd, WM_APP_SHUTDOWN, 0, 0);
}

// Exported test helper so automated tests can verify IAT hook state without guessing
extern "C" __declspec(dllexport) int __cdecl purah_host_get_status_flags(void) {
    int flags = 0;
    if (g_sdlHookInstalled) flags |= 1;
    if (g_blockGameController.load(std::memory_order_relaxed)) flags |= 2;
    if (g_state.overlayOpen) flags |= 4;
    if (g_state.effectiveMode == L"overlay") flags |= 8;
    if (g_state.lastVisible) flags |= 16;
    return flags;
}

BOOL WINAPI DllMain(HINSTANCE hinst, DWORD reason, LPVOID) {
    if (reason == DLL_PROCESS_ATTACH) {
        DisableThreadLibraryCalls(hinst);
    }
    return TRUE;
}
