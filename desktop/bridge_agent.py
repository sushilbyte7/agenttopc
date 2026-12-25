#!/usr/bin/env python3
"""
Muse Connect - DESKTOP AGENT for Windows (v1.1.0)

Same protocol as the Android prototype (~/workspace/universal-bridge):
  - HTTP server on port 8765
  - X-Bridge-Token: <pairing code> auth (401 wrong/missing)
  - Permission toggles enforced server-side (403 when off)
  - GET  /tools       -> tool discovery
  - POST /tools/call  -> {"name": "screen.tap", "arguments": {"x":0.5,"y":0.5}}
  - GET  /stream      -> MJPEG live screen stream (Screen Sharing toggle)

Plus desktop-only tools: screen.type, screen.key.

UI: dashboard window + floating pill "Control computer" bar (pause + stop)
    + rainbow border frame while control/sharing is active.

Python 3 standard library only. No pip installs needed to run.
Windows-only calls (ctypes Win32) are guarded so the file imports/compiles
on Linux/macOS for syntax checking; control features need Windows.
"""

import base64
import colorsys
import ctypes
import json
import os
import platform
import queue
import hashlib
import hmac
import random
import shutil
import socket
import struct
import subprocess
import sys
import threading
import time
import zlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

# --- DPI awareness FIRST, before tkinter/any window (v0.2 zoom fix) -------
# Per-monitor-V2 awareness makes tkinter geometry + GetSystemMetrics use
# physical pixels consistently, so overlays sized to the screen do not
# trigger DWM rescaling ("zoom") when they appear.
if os.name == "nt":
    try:
        # DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2 = -4
        ctypes.windll.user32.SetProcessDpiAwarenessContext(ctypes.c_void_p(-4))
    except Exception:
        try:
            ctypes.windll.shcore.SetProcessDpiAwareness(2)
        except Exception:
            try:
                ctypes.windll.user32.SetProcessDPIAware()
            except Exception:
                pass


try:
    import tkinter as tk
    from tkinter import font as tkfont, messagebox
except Exception:  # headless compile check
    tk = None
    tkfont = None

try:
    from PIL import Image, ImageDraw, ImageTk
except Exception:  # optional fallback if Pillow is absent
    Image = None
    ImageDraw = None
    ImageTk = None

IS_WINDOWS = os.name == "nt"
APP_NAME = "Muse Connect"
APP_ID = "".join(ch for ch in APP_NAME if ch.isalnum()) + ".DesktopAgent"
VERSION = "1.1.0"
DEFAULT_PORT = 8765

if IS_WINDOWS:
    try:
        ctypes.windll.shell32.SetCurrentProcessExplicitAppUserModelID(APP_ID)
    except Exception:
        pass

# --------------------------------------------------------------------------
# Config (stored next to the script / exe; contains pairing code + API key)
# --------------------------------------------------------------------------

def app_dir():
    if getattr(sys, "frozen", False):  # PyInstaller exe
        return os.path.dirname(sys.executable)
    return os.path.dirname(os.path.abspath(__file__))


def resource_path(*parts):
    """Resolve bundled data files for both source runs and PyInstaller one-file EXEs."""
    base = getattr(sys, "_MEIPASS", None) or os.path.dirname(os.path.abspath(__file__))
    return os.path.join(base, *parts)


FONT_DISPLAY = "Segoe UI"
FONT_BODY = "Segoe UI"
FONT_MONO = "Consolas"
_FONTS_REGISTERED = False


def register_bundled_fonts():
    """Privately register bundled TTF fonts on Windows before creating Tk()."""
    global _FONTS_REGISTERED
    if _FONTS_REGISTERED or os.name != "nt":
        return 0
    _FONTS_REGISTERED = True
    loaded = 0
    try:
        fonts_dir = resource_path("fonts")
        if not os.path.isdir(fonts_dir):
            return 0
        gdi32 = ctypes.windll.gdi32
        FR_PRIVATE = 0x10
        for name in sorted(os.listdir(fonts_dir)):
            if name.lower().endswith(".ttf"):
                path = os.path.join(fonts_dir, name)
                try:
                    if gdi32.AddFontResourceExW(path, FR_PRIVATE, 0) > 0:
                        loaded += 1
                except Exception:
                    pass
    except Exception:
        pass
    return loaded


def resolve_ui_fonts(root):
    """Pick bundled fonts when available in Tk; otherwise fall back to Segoe UI."""
    global FONT_DISPLAY, FONT_BODY
    if tkfont is None:
        return
    try:
        families = set(tkfont.families(root))
        FONT_DISPLAY = "Space Grotesk" if "Space Grotesk" in families else "Segoe UI"
        FONT_BODY = "Inter" if "Inter" in families else "Segoe UI"
        for name in ("TkDefaultFont", "TkTextFont", "TkMenuFont",
                     "TkHeadingFont", "TkCaptionFont", "TkTooltipFont"):
            try:
                tkfont.nametofont(name).configure(family=FONT_BODY)
            except Exception:
                pass
    except Exception:
        FONT_DISPLAY = "Segoe UI"
        FONT_BODY = "Segoe UI"


def _config_path():
    """Config lives in %APPDATA%\\UniversalBridge on Windows so the pairing
    code and settings survive reinstalls and folder moves. Falls back to a
    file next to the script/exe when APPDATA is unavailable."""
    appdata = os.environ.get("APPDATA")
    if IS_WINDOWS and appdata:
        return os.path.join(appdata, "UniversalBridge", "bridge_config.json")
    return os.path.join(app_dir(), "bridge_config.json")


CONFIG_PATH = _config_path()
LEGACY_CONFIG_PATH = os.path.join(app_dir(), "bridge_config.json")

DEFAULT_CONFIG = {
    "pairing_code": "",
    "port": DEFAULT_PORT,
    "approved_folder": os.path.join(os.path.expanduser("~"), "UniversalBridgeFiles"),
    "permissions": {
        "files": True,
        "apps": True,
        "device": True,
        "screen_control": False,   # default OFF, like Android
        "screen_sharing": False,   # default OFF, like Android
        "power": False,            # device.shutdown (default OFF; pairing code required)
        "shell": False,            # shell.exec: DANGEROUS, default OFF (v1.0)
    },
    # v0.3.1: start with Windows + bridge auto-on, so the PC can be reached
    # (and shut down) remotely even after a reboot / when nobody is at it.
    # Dashboard checkbox turns this off (removes the Run-key entry).
    "autostart_bridge": True,
}

_LEGACY_REMOVED_CONFIG_KEYS = ("gemini_api_key", "gemini_model")


def load_config():
    cfg = json.loads(json.dumps(DEFAULT_CONFIG))
    # One-time migration: copy a legacy config next to the script/exe into
    # the new %APPDATA% location so the existing pairing code is kept.
    if CONFIG_PATH != LEGACY_CONFIG_PATH and not os.path.exists(CONFIG_PATH):
        try:
            if os.path.exists(LEGACY_CONFIG_PATH):
                os.makedirs(os.path.dirname(CONFIG_PATH), exist_ok=True)
                shutil.copyfile(LEGACY_CONFIG_PATH, CONFIG_PATH)
        except Exception:
            pass
    try:
        with open(CONFIG_PATH, "r", encoding="utf-8") as f:
            saved = json.load(f)
        for k, v in saved.items():
            if k in _LEGACY_REMOVED_CONFIG_KEYS:
                continue
            if k == "permissions" and isinstance(v, dict):
                cfg["permissions"].update(v)
            else:
                cfg[k] = v
    except Exception:
        pass
    if not cfg["pairing_code"]:
        cfg["pairing_code"] = new_pairing_code()
    return cfg


def save_config(cfg):
    try:
        folder = os.path.dirname(CONFIG_PATH)
        if folder:
            os.makedirs(folder, exist_ok=True)
        clean = {k: v for k, v in cfg.items() if k not in _LEGACY_REMOVED_CONFIG_KEYS}
        with open(CONFIG_PATH, "w", encoding="utf-8") as f:
            json.dump(clean, f, indent=2)
    except Exception:
        pass


def new_pairing_code():
    return "%06d" % random.randint(0, 999999)


def ensure_windows_autostart(enabled):
    """v0.3.1: register/remove HKCU Run entry so the agent starts at login.
    Returns (ok, message). No-op off Windows."""
    if not IS_WINDOWS:
        return False, "not Windows"
    try:
        import winreg
        if getattr(sys, "frozen", False):
            cmd = '"%s"' % sys.executable
        else:
            pyw = os.path.join(os.path.dirname(sys.executable), "pythonw.exe")
            exe = pyw if os.path.exists(pyw) else sys.executable
            cmd = '"%s" "%s"' % (exe, os.path.abspath(__file__))
        key = winreg.OpenKey(
            winreg.HKEY_CURRENT_USER,
            r"Software\Microsoft\Windows\CurrentVersion\Run",
            0, winreg.KEY_SET_VALUE)
        try:
            if enabled:
                winreg.SetValueEx(key, "UniversalBridgeAgent", 0,
                                  winreg.REG_SZ, cmd)
            else:
                try:
                    winreg.DeleteValue(key, "UniversalBridgeAgent")
                except FileNotFoundError:
                    pass
        finally:
            winreg.CloseKey(key)
        return True, cmd if enabled else "removed"
    except Exception as exc:
        return False, str(exc)


# --------------------------------------------------------------------------
# Shared state
# --------------------------------------------------------------------------

class State:
    def __init__(self):
        self.cfg = load_config()
        self.lock = threading.Lock()
        self.server = None
        self.server_thread = None
        self.log_queue = queue.Queue()
        self.latest_frame = None      # (bytes, format, width, height, timestamp)
        self.frame_cond = threading.Condition()
        self.stream_fps = 0
        # v0.3 live-frame settings (adjustable via screen.frame_config)
        self.frame_width = 1280
        self.frame_quality = 55
        self.frame_fps_target = 10
        self.frame_calls = 0
        self.ui = None                # set by Dashboard
        # v1.0 Pause Screen Share: user-only pause (no AI tool can change it)
        self.sharing_paused = False
        # v1.0 auth rate limit: ip -> [failure timestamps], ip -> blocked-until
        self.auth_failures = {}
        self.auth_blocked_until = {}

    def log(self, msg):
        line = time.strftime("%H:%M:%S") + "  " + msg
        self.log_queue.put(line)
        try:
            folder = self.cfg["approved_folder"]
            os.makedirs(folder, exist_ok=True)
            with open(os.path.join(folder, "activity-log.txt"), "a", encoding="utf-8") as f:
                f.write(time.strftime("%Y-%m-%d ") + line + "\n")
        except Exception:
            pass

    def perm(self, name):
        with self.lock:
            return bool(self.cfg["permissions"].get(name, False))

    def set_perm(self, name, value):
        with self.lock:
            self.cfg["permissions"][name] = bool(value)
            save_config(self.cfg)


STATE = State()

# --------------------------------------------------------------------------
# Win32 layer (ctypes, Windows only)
# --------------------------------------------------------------------------

if IS_WINDOWS:
    user32 = ctypes.windll.user32
    gdi32 = ctypes.windll.gdi32
    kernel32 = ctypes.windll.kernel32
    # DPI awareness set at startup, before tkinter (see top).
else:
    user32 = gdi32 = kernel32 = None


def screen_size():
    if IS_WINDOWS:
        w = user32.GetSystemMetrics(0)   # SM_CXSCREEN (primary monitor)
        h = user32.GetSystemMetrics(1)   # SM_CYSCREEN
        return int(w), int(h)
    return 1920, 1080


def _require_windows():
    if not IS_WINDOWS:
        raise RuntimeError("This tool needs Windows (agent is not running on Windows).")


def norm_to_pixel(x, y):
    """Normalized 0-1 -> physical pixels (process is per-monitor DPI aware,
    so GetSystemMetrics/SetCursorPos/GetCursorPos all agree on physical px)."""
    w, h = screen_size()
    return int(round(x * (w - 1))), int(round(y * (h - 1)))


def cursor_pos():
    """Actual cursor position read back from Windows: {x,y,pixelX,pixelY}."""
    if not IS_WINDOWS:
        return None
    class POINT(ctypes.Structure):
        _fields_ = [("x", ctypes.c_long), ("y", ctypes.c_long)]
    pt = POINT()
    if not user32.GetCursorPos(ctypes.byref(pt)):
        return None
    w, h = screen_size()
    return {"x": round(pt.x / max(1, w - 1), 4), "y": round(pt.y / max(1, h - 1), 4),
            "pixelX": int(pt.x), "pixelY": int(pt.y)}


def foreground_window():
    """Focus guard: which window will receive keyboard/mouse input right now."""
    if not IS_WINDOWS:
        return None
    try:
        hwnd = user32.GetForegroundWindow()
        if not hwnd:
            return {"title": "", "pid": 0}
        buf = ctypes.create_unicode_buffer(512)
        user32.GetWindowTextW(hwnd, buf, 512)
        pid = ctypes.c_ulong(0)
        user32.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
        return {"title": buf.value, "pid": int(pid.value)}
    except Exception:
        return None


def mouse_move_norm(x, y):
    _require_windows()
    px, py = norm_to_pixel(x, y)
    user32.SetCursorPos(px, py)
    # verify + one retry: SetCursorPos can be coalesced/ignored under load
    pos = cursor_pos()
    if pos and (abs(pos["pixelX"] - px) > 2 or abs(pos["pixelY"] - py) > 2):
        time.sleep(0.02)
        user32.SetCursorPos(px, py)
        pos = cursor_pos()
    return pos


MOUSEEVENTF_LEFTDOWN = 0x0002
MOUSEEVENTF_LEFTUP = 0x0004
MOUSEEVENTF_RIGHTDOWN = 0x0008
MOUSEEVENTF_RIGHTUP = 0x0010
MOUSEEVENTF_WHEEL = 0x0800


MOUSEEVENTF_MIDDLEDOWN = 0x0020
MOUSEEVENTF_MIDDLEUP = 0x0040


def mouse_click_norm(x, y, button="left", hold_ms=0, double=False, settle_ms=60):
    """Atomic move+settle+click. Settle lets hover states/modals register the
    cursor before the button goes down (v0.2 30ms sometimes missed)."""
    _require_windows()
    pos = mouse_move_norm(x, y)
    time.sleep(max(0, settle_ms) / 1000.0)
    down, up = (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP)
    if button == "right":
        down, up = MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP
    elif button == "middle":
        down, up = MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP
    for i in range(2 if double else 1):
        user32.mouse_event(down, 0, 0, 0, 0)
        if hold_ms:
            time.sleep(hold_ms / 1000.0)
        else:
            time.sleep(0.03)  # real press duration; 0ms clicks get dropped
        user32.mouse_event(up, 0, 0, 0, 0)
        if double and i == 0:
            time.sleep(0.09)  # inside Windows double-click window
    return pos


def mouse_scroll_norm(x, y, dy):
    """Wheel scroll at point. dy>0 = down. 120 = one notch."""
    _require_windows()
    mouse_move_norm(x, y)
    time.sleep(0.03)
    user32.mouse_event(MOUSEEVENTF_WHEEL, 0, 0,
                       ctypes.c_ulong(-int(dy) & 0xFFFFFFFF), 0)


def mouse_drag_norm(x1, y1, x2, y2, duration_ms=300):
    _require_windows()
    w, h = screen_size()
    steps = max(5, int(duration_ms / 16))
    mouse_move_norm(x1, y1)
    time.sleep(0.03)
    user32.mouse_event(MOUSEEVENTF_LEFTDOWN, 0, 0, 0, 0)
    for i in range(1, steps + 1):
        t = i / steps
        user32.SetCursorPos(int((x1 + (x2 - x1) * t) * (w - 1)),
                            int((y1 + (y2 - y1) * t) * (h - 1)))
        time.sleep(duration_ms / 1000.0 / steps)
    user32.mouse_event(MOUSEEVENTF_LEFTUP, 0, 0, 0, 0)


# --- keyboard via SendInput ------------------------------------------------

class _KEYBDINPUT(ctypes.Structure):
    _fields_ = [("wVk", ctypes.c_ushort), ("wScan", ctypes.c_ushort),
                ("dwFlags", ctypes.c_ulong), ("time", ctypes.c_ulong),
                ("dwExtraInfo", ctypes.POINTER(ctypes.c_ulong))]


class _MOUSEINPUT(ctypes.Structure):
    _fields_ = [("dx", ctypes.c_long), ("dy", ctypes.c_long),
                ("mouseData", ctypes.c_ulong), ("dwFlags", ctypes.c_ulong),
                ("time", ctypes.c_ulong),
                ("dwExtraInfo", ctypes.POINTER(ctypes.c_ulong))]


class _INPUT_UNION(ctypes.Union):
    _fields_ = [("ki", _KEYBDINPUT), ("mi", _MOUSEINPUT)]


class _INPUT(ctypes.Structure):
    _fields_ = [("type", ctypes.c_ulong), ("u", _INPUT_UNION)]


KEYEVENTF_KEYUP = 0x0002
KEYEVENTF_UNICODE = 0x0004
INPUT_KEYBOARD = 1

VK = {
    "enter": 0x0D, "return": 0x0D, "esc": 0x1B, "escape": 0x1B,
    "tab": 0x09, "space": 0x20, "backspace": 0x08, "delete": 0x2E,
    "del": 0x2E, "home": 0x24, "end": 0x23, "pageup": 0x21,
    "pagedown": 0x22, "up": 0x26, "down": 0x28, "left": 0x25,
    "right": 0x27, "win": 0x5B, "alt": 0x12, "ctrl": 0x11,
    "control": 0x11, "shift": 0x10, "capslock": 0x14,
    "f1": 0x70, "f2": 0x71, "f3": 0x72, "f4": 0x73, "f5": 0x74,
    "f6": 0x75, "f7": 0x76, "f8": 0x77, "f9": 0x78, "f10": 0x79,
    "f11": 0x7A, "f12": 0x7B,
}


def _send_key(vk=0, scan=0, flags=0):
    inp = _INPUT()
    inp.type = INPUT_KEYBOARD
    inp.u.ki = _KEYBDINPUT(vk, scan, flags, 0, None)
    user32.SendInput(1, ctypes.byref(inp), ctypes.sizeof(_INPUT))


def type_text(text):
    _require_windows()
    for ch in text:
        if ch == "\n":
            _send_key(vk=VK["enter"])
            _send_key(vk=VK["enter"], flags=KEYEVENTF_KEYUP)
        elif ch == "\t":
            _send_key(vk=VK["tab"])
            _send_key(vk=VK["tab"], flags=KEYEVENTF_KEYUP)
        else:
            _send_key(scan=ord(ch), flags=KEYEVENTF_UNICODE)
            _send_key(scan=ord(ch), flags=KEYEVENTF_UNICODE | KEYEVENTF_KEYUP)
        time.sleep(0.008)


def press_key(spec):
    """spec like 'enter', 'esc', 'ctrl+c', 'alt+tab', 'win+d'."""
    _require_windows()
    parts = [p.strip().lower() for p in str(spec).split("+") if p.strip()]
    if not parts:
        raise ValueError("empty key")
    vks = []
    for p in parts:
        if p in VK:
            vks.append(VK[p])
        elif len(p) == 1:
            vk = user32.VkKeyScanW(ord(p)) & 0xFF
            if vk == 0xFF:
                raise ValueError("unknown key: " + p)
            vks.append(vk)
        else:
            raise ValueError("unknown key: " + p)
    for vk in vks:
        _send_key(vk=vk)
        time.sleep(0.02)
    for vk in reversed(vks):
        _send_key(vk=vk, flags=KEYEVENTF_KEYUP)
        time.sleep(0.02)


# --- clipboard paste: instant + exact for long text (v0.3) ------------------

CF_UNICODETEXT = 13
GMEM_MOVEABLE = 0x0002


def _setup_clipboard_prototypes():
    """Declare 64-bit-safe signatures. Without c_void_p restype/argtypes,
    ctypes truncates handles/pointers to 32-bit ints on 64-bit Windows,
    which caused access-violation crashes in type_fast/paste (fixed v1.0)."""
    if not IS_WINDOWS:
        return
    user32.OpenClipboard.argtypes = [ctypes.c_void_p]
    user32.OpenClipboard.restype = ctypes.c_int
    user32.CloseClipboard.argtypes = []
    user32.CloseClipboard.restype = ctypes.c_int
    user32.EmptyClipboard.argtypes = []
    user32.EmptyClipboard.restype = ctypes.c_int
    user32.GetClipboardData.argtypes = [ctypes.c_uint]
    user32.GetClipboardData.restype = ctypes.c_void_p
    user32.SetClipboardData.argtypes = [ctypes.c_uint, ctypes.c_void_p]
    user32.SetClipboardData.restype = ctypes.c_void_p
    kernel32.GlobalAlloc.argtypes = [ctypes.c_uint, ctypes.c_size_t]
    kernel32.GlobalAlloc.restype = ctypes.c_void_p
    kernel32.GlobalLock.argtypes = [ctypes.c_void_p]
    kernel32.GlobalLock.restype = ctypes.c_void_p
    kernel32.GlobalUnlock.argtypes = [ctypes.c_void_p]
    kernel32.GlobalUnlock.restype = ctypes.c_int
    kernel32.GlobalFree.argtypes = [ctypes.c_void_p]
    kernel32.GlobalFree.restype = ctypes.c_void_p


_setup_clipboard_prototypes()


def _clipboard_get_text():
    if not user32.OpenClipboard(0):
        return None
    try:
        handle = user32.GetClipboardData(CF_UNICODETEXT)
        if not handle:
            return None
        ptr = kernel32.GlobalLock(handle)
        if not ptr:
            return None
        try:
            return ctypes.wstring_at(ptr)
        finally:
            kernel32.GlobalUnlock(handle)
    finally:
        user32.CloseClipboard()


def _clipboard_set_text(text):
    if not user32.OpenClipboard(0):
        return False
    try:
        user32.EmptyClipboard()
        data = (text + "\0").encode("utf-16-le")
        handle = kernel32.GlobalAlloc(GMEM_MOVEABLE, len(data))
        if not handle:
            return False
        ptr = kernel32.GlobalLock(handle)
        if not ptr:
            kernel32.GlobalFree(handle)
            return False
        try:
            ctypes.memmove(ptr, data, len(data))
        finally:
            kernel32.GlobalUnlock(handle)
        if not user32.SetClipboardData(CF_UNICODETEXT, handle):
            kernel32.GlobalFree(handle)
            return False
        return True
    finally:
        user32.CloseClipboard()


def paste_text(text, restore=True):
    """Ctrl+V paste: no per-char delay, no dropped/shifted characters.
    Restores the user's previous clipboard text afterwards."""
    _require_windows()
    old = _clipboard_get_text() if restore else None
    if not _clipboard_set_text(text):
        type_text(text)  # clipboard busy -> slow but sure fallback
        return "typed-fallback"
    time.sleep(0.03)
    press_key("ctrl+v")
    time.sleep(0.08)  # let the app consume the paste before restoring
    if restore and old is not None:
        _clipboard_set_text(old)
    return "pasted"


# --- screenshot via GDI BitBlt/StretchBlt (zero dependencies) --------------

def _png_encode_rgb(width, height, rgb):
    """rgb: bytes, width*height*3, top-down. Returns PNG bytes."""
    raw = bytearray()
    stride = width * 3
    for y in range(height):
        raw.append(0)  # filter: none
        raw += rgb[y * stride:(y + 1) * stride]

    def chunk(tag, data):
        c = struct.pack(">I", len(data)) + tag + data
        c += struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)
        return c

    ihdr = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr)
            + chunk(b"IDAT", zlib.compress(bytes(raw), 3))
            + chunk(b"IEND", b""))


def capture_screen(max_width=1280, quality=65, region=None):
    """Returns (image_bytes, format, width, height). JPEG if PIL present, else PNG.
    region: normalized {x,y,w,h} crop, upscaled up to 2x for precise reading."""
    _require_windows()
    w, h = screen_size()
    if region:
        sx = max(0, min(w - 1, int(region["x"] * w)))
        sy = max(0, min(h - 1, int(region["y"] * h)))
        sw = max(8, min(w - sx, int(region["w"] * w)))
        sh = max(8, min(h - sy, int(region["h"] * h)))
        tw = min(int(max_width), sw * 2)
        tw = max(160, tw)
        th = max(1, int(sh * tw / sw))
    else:
        sx, sy, sw, sh = 0, 0, w, h
        tw = min(w, max(160, int(max_width)))
        th = max(1, int(h * tw / w))

    hdc = user32.GetDC(0)
    memdc = gdi32.CreateCompatibleDC(hdc)
    bmp = gdi32.CreateCompatibleBitmap(hdc, tw, th)
    old = gdi32.SelectObject(memdc, bmp)
    try:
        gdi32.SetStretchBltMode(memdc, 4)  # HALFTONE
        gdi32.StretchBlt(memdc, 0, 0, tw, th, hdc, sx, sy, sw, sh, 0x00CC0020)  # SRCCOPY

        class BITMAPINFOHEADER(ctypes.Structure):
            _fields_ = [("biSize", ctypes.c_ulong), ("biWidth", ctypes.c_long),
                        ("biHeight", ctypes.c_long), ("biPlanes", ctypes.c_ushort),
                        ("biBitCount", ctypes.c_ushort),
                        ("biCompression", ctypes.c_ulong),
                        ("biSizeImage", ctypes.c_ulong),
                        ("biXPelsPerMeter", ctypes.c_long),
                        ("biYPelsPerMeter", ctypes.c_long),
                        ("biClrUsed", ctypes.c_ulong),
                        ("biClrImportant", ctypes.c_ulong)]

        bmi = BITMAPINFOHEADER()
        bmi.biSize = ctypes.sizeof(BITMAPINFOHEADER)
        bmi.biWidth = tw
        bmi.biHeight = -th  # top-down
        bmi.biPlanes = 1
        bmi.biBitCount = 32
        bmi.biCompression = 0  # BI_RGB
        buf = ctypes.create_string_buffer(tw * th * 4)
        gdi32.GetDIBits(memdc, bmp, 0, th, buf, ctypes.byref(bmi), 0)
        bgra = buf.raw
    finally:
        gdi32.SelectObject(memdc, old)
        gdi32.DeleteObject(bmp)
        gdi32.DeleteDC(memdc)
        user32.ReleaseDC(0, hdc)

    # BGRA -> RGB with C-speed strided slice assignment
    rgb = bytearray(tw * th * 3)
    rgb[0::3] = bgra[2::4]
    rgb[1::3] = bgra[1::4]
    rgb[2::3] = bgra[0::4]

    try:
        from PIL import Image  # optional; not required
        import io
        img = Image.frombytes("RGB", (tw, th), bytes(rgb))
        out = io.BytesIO()
        img.save(out, "JPEG", quality=max(20, min(92, int(quality))))
        return out.getvalue(), "jpeg", tw, th
    except Exception:
        return _png_encode_rgb(tw, th, bytes(rgb)), "png", tw, th


# --------------------------------------------------------------------------
# Screen-sharing capture loop (target 10 fps, latest frame in memory only)
# --------------------------------------------------------------------------

def _sharing_loop():
    frames = 0
    window_start = time.time()
    while STATE.perm("screen_sharing"):
        if STATE.sharing_paused:
            # Paused by the user on this PC: capture nothing, serve nothing.
            with STATE.frame_cond:
                STATE.latest_frame = None
                STATE.frame_cond.notify_all()
            STATE.stream_fps = 0
            time.sleep(0.25)
            continue
        t0 = time.time()
        try:
            data, fmt, w, h = capture_screen(max_width=STATE.frame_width,
                                             quality=STATE.frame_quality)
            with STATE.frame_cond:
                STATE.latest_frame = (data, fmt, w, h, time.time())
                STATE.frame_cond.notify_all()
            frames += 1
            if time.time() - window_start >= 2.0:
                STATE.stream_fps = round(frames / (time.time() - window_start))
                frames = 0
                window_start = time.time()
        except Exception as e:
            STATE.log("Screen sharing capture error: %s" % e)
            time.sleep(1.0)
        elapsed = time.time() - t0
        time.sleep(max(0.0, 1.0 / max(1, STATE.frame_fps_target) - elapsed))
    with STATE.frame_cond:
        STATE.latest_frame = None
        STATE.frame_cond.notify_all()
    STATE.stream_fps = 0
    STATE.log("Screen sharing stopped.")


PAUSED_ERROR = ("Screen sharing is PAUSED by the user on this PC. "
                "No screen image is available until the user presses "
                "Resume Screen Share in the agent dashboard.")


def set_sharing_paused(paused, source="dashboard"):
    """Pause/resume screen sharing. User-only: deliberately NOT exposed as
    an AI tool, so the AI can never unpause. Control tools keep working."""
    STATE.sharing_paused = bool(paused)
    if STATE.sharing_paused:
        with STATE.frame_cond:
            STATE.latest_frame = None
            STATE.frame_cond.notify_all()
        STATE.stream_fps = 0
        STATE.log("Screen sharing PAUSED by user (%s). Frame/screenshot/"
                  "stream requests will be refused; control still works."
                  % source)
    else:
        STATE.log("Screen sharing RESUMED by user (%s)." % source)
        start_sharing_if_needed()
    if STATE.ui:
        STATE.ui.after(0, STATE.ui.sync_from_state)


def start_sharing_if_needed():
    if STATE.perm("screen_sharing") and not STATE.sharing_paused:
        t = threading.Thread(target=_sharing_loop, daemon=True)
        t.start()
        STATE.log("Screen sharing LIVE (%dpx, q%d, target %d fps, in-memory only)." % (STATE.frame_width, STATE.frame_quality, STATE.frame_fps_target))


# --------------------------------------------------------------------------
# Tools
# --------------------------------------------------------------------------

TOOLS = [
    {"name": "device.info", "permission": "device",
     "description": "Hostname, Windows version, CPU count, RAM, screen size."},
    {"name": "device.shutdown", "permission": "power",
     "description": "Shut down this PC remotely. Args {delaySeconds} default 30 (Windows shows a notice; cancellable). Pairing code required."},
    {"name": "device.shutdown_cancel", "permission": "power",
     "description": "Cancel a pending device.shutdown (shutdown /a)."},
    {"name": "files.list", "permission": "files",
     "description": "List files in the approved folder only."},
    {"name": "files.read", "permission": "files",
     "description": "Read a text file from the approved folder. Args: {name}. Traversal blocked, 1MB limit."},
    {"name": "files.write", "permission": "files",
     "description": "Write a text file in the approved folder only. Args: {name, content}. Traversal blocked, 1MB limit, creates parent folders."},
    {"name": "files.mkdir", "permission": "files",
     "description": "Create a folder inside the approved folder. Args: {name}. Traversal blocked."},
    {"name": "shell.exec", "permission": "shell",
     "description": "DANGEROUS, default OFF: run a shell command on this PC. Args: {command, timeoutSeconds 1-120 default 30}. Runs in the approved folder; returns exit code + capped stdout/stderr."},
    {"name": "apps.list", "permission": "apps",
     "description": "List apps found in Start Menu shortcuts (name + path)."},
    {"name": "apps.open", "permission": "apps",
     "description": "Launch an app. Args: {name} (from apps.list) or {path}."},
    {"name": "screen.size", "permission": "screen_control",
     "description": "Primary screen width/height in pixels."},
    {"name": "screen.screenshot", "permission": "screen_control",
     "description": "Screenshot as base64 image. Args: {maxWidth} optional (default 1280). Rainbow border hidden during capture."},
    {"name": "screen.frame", "permission": "screen_sharing",
     "description": "Latest live-sharing frame (1280px, target 10fps) as base64 + ageMs/fps/foreground. Args {maxWidth,quality} optional: different size = fresh capture at that size."},
    {"name": "screen.frame_region", "permission": "screen_sharing",
     "description": "Cropped zoom frame {x,y,w,h} normalized, upscaled 2x — read small text / aim clicks precisely. Optional {maxWidth,quality}."},
    {"name": "screen.frame_config", "permission": "screen_sharing",
     "description": "Set live frame {maxWidth 640-1920, quality 20-92, fps 1-15}. Returns active settings."},
    {"name": "screen.cursor_move", "permission": "screen_control",
     "description": "Move mouse to normalized {x,y} 0.0-1.0 (no click)."},
    {"name": "screen.tap", "permission": "screen_control",
     "description": "Mouse click at normalized {x,y}. Optional {button:'right'}."},
    {"name": "screen.long_press", "permission": "screen_control",
     "description": "Mouse press-and-hold at {x,y}, optional {durationMs} default 600."},
    {"name": "screen.swipe", "permission": "screen_control",
     "description": "Mouse drag {x1,y1,x2,y2,durationMs} (scroll by dragging scrollbar / select text)."},
    {"name": "screen.type", "permission": "screen_control",
     "description": "Type text with the keyboard (unicode). Args: {text}. Desktop-only tool."},
    {"name": "screen.key", "permission": "screen_control",
     "description": "Press a key or combo: 'enter','esc','tab','ctrl+c','alt+tab','win+d', arrows, F1-F12."},
    {"name": "screen.back", "permission": "screen_control",
     "description": "Back navigation (Alt+Left)."},
    {"name": "screen.home", "permission": "screen_control",
     "description": "Show desktop (Win+D)."},
    {"name": "screen.click", "permission": "screen_control",
     "description": "Atomic move+settle+click {x,y,button:left|right|middle,double:bool,settleMs}. Returns actual cursor pixel coords + foreground window."},
    {"name": "screen.click_verify", "permission": "screen_control",
     "description": "Click {x,y,...} then hash a region around the point before/after: returns changed bool + foreground before/after. Use on modal buttons / state-changing clicks."},
    {"name": "screen.type_fast", "permission": "screen_control",
     "description": "Paste text instantly via clipboard Ctrl+V {text,restoreClipboard:true}. Exact for long text/passwords-free fields; falls back to typing if clipboard busy."},
    {"name": "screen.paste_text", "permission": "screen_control",
     "description": "Alias of screen.type_fast."},
    {"name": "screen.scroll", "permission": "screen_control",
     "description": "Mouse wheel at {x,y,dy} (dy>0 down, 120=one notch, e.g. 600)."},
    {"name": "screen.actions", "permission": "screen_control",
     "description": "BATCH: {actions:[{type:click|tap|move|key|type|paste|wait|swipe|scroll|long_press, ...}], stopOnError:true} executed server-side in ONE call. Max 50 steps. Returns per-step ok/ms/foreground."},
]
TOOL_MAP = {t["name"]: t for t in TOOLS}


def _approved_folder():
    folder = STATE.cfg["approved_folder"]
    os.makedirs(folder, exist_ok=True)
    welcome = os.path.join(folder, "welcome.txt")
    if not os.path.exists(welcome):
        with open(welcome, "w", encoding="utf-8") as f:
            f.write(f"{APP_NAME} approved folder.\n"
                    "Only files in this folder can be listed/read by the AI.\n")
    return folder


def _safe_approved_path(name):
    """Resolve name inside the approved folder; traversal/symlink escape
    blocked. Returns the absolute target path."""
    folder = os.path.realpath(_approved_folder())
    target = os.path.realpath(os.path.join(folder, str(name or "")))
    if target != folder and not target.startswith(folder + os.sep):
        raise PermissionError("path traversal blocked: approved folder only")
    return target


def _device_info():
    info = {
        "hostname": socket.gethostname(),
        "platform": platform.platform(),
        "os": platform.system(),
        "osVersion": platform.version(),
        "cpuCount": os.cpu_count(),
        "python": platform.python_version(),
        "agentVersion": VERSION,
    }
    w, h = screen_size()
    info["screenWidth"], info["screenHeight"] = w, h
    if IS_WINDOWS:
        class MEMORYSTATUSEX(ctypes.Structure):
            _fields_ = [("dwLength", ctypes.c_ulong),
                        ("dwMemoryLoad", ctypes.c_ulong),
                        ("ullTotalPhys", ctypes.c_ulonglong),
                        ("ullAvailPhys", ctypes.c_ulonglong),
                        ("ullTotalPageFile", ctypes.c_ulonglong),
                        ("ullAvailPageFile", ctypes.c_ulonglong),
                        ("ullTotalVirtual", ctypes.c_ulonglong),
                        ("ullAvailVirtual", ctypes.c_ulonglong),
                        ("ullAvailExtendedVirtual", ctypes.c_ulonglong)]
        ms = MEMORYSTATUSEX()
        ms.dwLength = ctypes.sizeof(MEMORYSTATUSEX)
        if kernel32.GlobalMemoryStatusEx(ctypes.byref(ms)):
            info["ramTotalGB"] = round(ms.ullTotalPhys / 1e9, 1)
            info["ramFreeGB"] = round(ms.ullAvailPhys / 1e9, 1)
            info["ramUsedPercent"] = ms.dwMemoryLoad
    return info


def _scan_apps():
    apps = []
    roots = []
    for env in ("ProgramData", "APPDATA"):
        base = os.environ.get(env)
        if base:
            roots.append(os.path.join(base, "Microsoft", "Windows",
                                      "Start Menu", "Programs"))
    seen = set()
    for root in roots:
        for dirpath, _dirs, files in os.walk(root):
            for fn in files:
                if fn.lower().endswith((".lnk", ".url")):
                    name = os.path.splitext(fn)[0]
                    if name.lower() in seen:
                        continue
                    seen.add(name.lower())
                    apps.append({"name": name, "path": os.path.join(dirpath, fn)})
    apps.sort(key=lambda a: a["name"].lower())
    return apps


def _clamp01(v):
    return max(0.0, min(1.0, float(v)))


def _region_hash(x, y):
    """Hash of a 0.30x0.30 region around (x,y), inset from screen edges so the
    animated rainbow border / pill bar do not fake a 'changed' result."""
    rx = max(0.02, min(0.68, x - 0.15))
    ry = max(0.02, min(0.68, y - 0.15))
    data, fmt, w, h = capture_screen(max_width=480, quality=40,
                                     region={"x": rx, "y": ry, "w": 0.30, "h": 0.30})
    return hashlib.sha256(data).hexdigest()[:16]


def _run_one_action(step):
    t = str(step.get("type", "")).lower()
    if t in ("click", "tap"):
        mouse_click_norm(_clamp01(step["x"]), _clamp01(step["y"]),
                         button=str(step.get("button", "left")),
                         double=bool(step.get("double", False)),
                         settle_ms=int(step.get("settleMs", 60)))
    elif t in ("move", "cursor_move"):
        mouse_move_norm(_clamp01(step["x"]), _clamp01(step["y"]))
    elif t == "key":
        press_key(str(step.get("key", "")))
    elif t == "type":
        type_text(str(step.get("text", ""))[:5000])
    elif t in ("paste", "type_fast", "paste_text"):
        paste_text(str(step.get("text", ""))[:10000],
                   restore=bool(step.get("restoreClipboard", True)))
    elif t == "wait":
        time.sleep(max(0, min(10000, int(step.get("ms", 300)))) / 1000.0)
    elif t in ("swipe", "drag"):
        mouse_drag_norm(_clamp01(step["x1"]), _clamp01(step["y1"]),
                        _clamp01(step["x2"]), _clamp01(step["y2"]),
                        int(step.get("durationMs", 300)))
    elif t == "scroll":
        mouse_scroll_norm(_clamp01(step.get("x", 0.5)), _clamp01(step.get("y", 0.5)),
                          int(step.get("dy", 600)))
    elif t == "long_press":
        mouse_click_norm(_clamp01(step["x"]), _clamp01(step["y"]),
                         hold_ms=int(step.get("durationMs", 600)))
    else:
        raise ValueError("unknown action type: " + t)


def call_tool(name, args):
    """Execute + focus guard: every screen.* result carries foreground window
    title/pid + actual cursor pos, so the controller always knows where
    input landed (tab-switch focus theft was a v0.2 lesson)."""
    result = _call_tool_impl(name, args)
    if isinstance(result, dict) and str(name).startswith("screen."):
        result.setdefault("foreground", foreground_window())
        if "cursor" not in result:
            result["cursor"] = cursor_pos()
    return result


def _call_tool_impl(name, args):
    """Execute a tool. Raises PermissionError / ValueError / RuntimeError."""
    tool = TOOL_MAP.get(name)
    if tool is None:
        raise ValueError("unknown tool: " + str(name))
    if STATE.sharing_paused and name in (
            "screen.frame", "screen.frame_region", "screen.screenshot"):
        raise PermissionError(PAUSED_ERROR)
    if not STATE.perm(tool["permission"]):
        raise PermissionError(
            "permission '%s' is OFF in the agent dashboard" % tool["permission"])
    args = args or {}

    if name == "device.info":
        return _device_info()

    if name == "device.shutdown":
        _require_windows()
        delay = max(0, min(3600, int(args.get("delaySeconds", 30))))
        subprocess.run(["shutdown.exe", "/s", "/t", str(delay),
                        "/c", f"{APP_NAME}: remote shutdown requested"],
                       check=True, capture_output=True, text=True)
        STATE.log("Remote shutdown scheduled in %ds (cancellable)." % delay)
        return {"scheduled": True, "delaySeconds": delay,
                "cancelWith": "device.shutdown_cancel"}

    if name == "device.shutdown_cancel":
        _require_windows()
        proc = subprocess.run(["shutdown.exe", "/a"],
                              capture_output=True, text=True)
        STATE.log("Remote shutdown cancel requested (rc=%d)." % proc.returncode)
        return {"cancelled": proc.returncode == 0,
                "note": "rc!=0 usually means no shutdown was pending"}

    if name == "files.list":
        folder = _approved_folder()
        out = []
        for fn in sorted(os.listdir(folder)):
            p = os.path.join(folder, fn)
            if os.path.isfile(p):
                out.append({"name": fn, "sizeBytes": os.path.getsize(p)})
        return {"folder": folder, "files": out}

    if name == "files.read":
        target = _safe_approved_path(args.get("name", ""))
        if os.path.getsize(target) > 1024 * 1024:
            raise ValueError("file larger than 1MB")
        with open(target, "r", encoding="utf-8", errors="replace") as f:
            return {"name": os.path.basename(target), "content": f.read()}

    if name == "files.write":
        target = _safe_approved_path(args.get("name", ""))
        content = str(args.get("content", ""))
        data = content.encode("utf-8")
        if len(data) > 1024 * 1024:
            raise ValueError("content larger than 1MB")
        parent = os.path.dirname(target)
        if parent:
            os.makedirs(parent, exist_ok=True)
        with open(target, "wb") as f:
            f.write(data)
        STATE.log("files.write: %s (%d bytes)" % (target, len(data)))
        return {"path": target, "name": os.path.basename(target),
                "bytesWritten": len(data)}

    if name == "files.mkdir":
        target = _safe_approved_path(args.get("name", ""))
        os.makedirs(target, exist_ok=True)
        STATE.log("files.mkdir: %s" % target)
        return {"path": target, "created": True}

    if name == "shell.exec":
        command = str(args.get("command", "")).strip()
        if not command:
            raise ValueError("command is required")
        timeout = max(1, min(120, int(args.get("timeoutSeconds", 30))))
        folder = _approved_folder()
        # Log the command itself (never its output) for the activity log.
        STATE.log("shell.exec (timeout %ds): %s" % (timeout, command[:300]))
        try:
            proc = subprocess.run(command, shell=True, cwd=folder,
                                  capture_output=True, text=True,
                                  timeout=timeout)
            out, err, code = proc.stdout or "", proc.stderr or "", proc.returncode
            timed_out = False
        except subprocess.TimeoutExpired as e:
            out = (e.stdout or b"").decode(errors="replace") if isinstance(e.stdout, bytes) else (e.stdout or "")
            err = (e.stderr or b"").decode(errors="replace") if isinstance(e.stderr, bytes) else (e.stderr or "")
            code, timed_out = None, True
        cap = 20000
        return {"exitCode": code, "timedOut": timed_out, "cwd": folder,
                "stdout": out[:cap], "stderr": err[:cap],
                "stdoutTruncated": len(out) > cap,
                "stderrTruncated": len(err) > cap}

    if name == "apps.list":
        return {"apps": _scan_apps()}

    if name == "apps.open":
        _require_windows()
        path = args.get("path")
        if not path and args.get("name"):
            wanted = str(args["name"]).lower()
            for a in _scan_apps():
                if a["name"].lower() == wanted:
                    path = a["path"]
                    break
            if not path:
                for a in _scan_apps():
                    if wanted in a["name"].lower():
                        path = a["path"]
                        break
        if not path:
            raise ValueError("app not found; call apps.list first")
        os.startfile(path)  # noqa: S606 - user-approved app launch
        return {"launched": path}

    if name == "screen.size":
        w, h = screen_size()
        return {"width": w, "height": h}

    if name == "screen.screenshot":
        ui = STATE.ui
        if ui:
            ui.set_border_visible(False)
            time.sleep(0.12)
        try:
            data, fmt, w, h = capture_screen(int(args.get("maxWidth", 1280)), quality=int(args.get("quality", 70)))
        finally:
            if ui:
                ui.refresh_overlays()
        return {"format": fmt, "width": w, "height": h,
                "base64": base64.b64encode(data).decode()}

    if name == "screen.frame":
        STATE.frame_calls += 1
        want_w = args.get("maxWidth")
        if want_w and int(want_w) != STATE.frame_width:
            t0 = time.time()  # fresh capture at requested size/quality
            data, fmt, w, h = capture_screen(
                max_width=int(want_w),
                quality=int(args.get("quality", STATE.frame_quality)))
            return {"format": fmt, "width": w, "height": h, "ageMs": 0,
                    "captureMs": int((time.time() - t0) * 1000),
                    "fps": STATE.stream_fps,
                    "base64": base64.b64encode(data).decode()}
        with STATE.frame_cond:
            if STATE.latest_frame is None:
                STATE.frame_cond.wait(timeout=2.0)
            frame = STATE.latest_frame
        if frame is None:
            raise RuntimeError("Screen Sharing is ON but no frame yet; wait a second and retry.")
        data, fmt, w, h, ts = frame
        return {"format": fmt, "width": w, "height": h,
                "ageMs": int((time.time() - ts) * 1000),
                "fps": STATE.stream_fps,
                "base64": base64.b64encode(data).decode()}

    if name == "screen.frame_region":
        t0 = time.time()
        region = {"x": _clamp01(args["x"]), "y": _clamp01(args["y"]),
                  "w": max(0.02, min(1.0, float(args["w"]))),
                  "h": max(0.02, min(1.0, float(args["h"])))}
        data, fmt, w, h = capture_screen(
            max_width=int(args.get("maxWidth", 1280)),
            quality=int(args.get("quality", 75)), region=region)
        return {"format": fmt, "width": w, "height": h, "region": region,
                "captureMs": int((time.time() - t0) * 1000),
                "base64": base64.b64encode(data).decode()}

    if name == "screen.frame_config":
        if args.get("maxWidth"):
            STATE.frame_width = max(640, min(1920, int(args["maxWidth"])))
        if args.get("quality"):
            STATE.frame_quality = max(20, min(92, int(args["quality"])))
        if args.get("fps"):
            STATE.frame_fps_target = max(1, min(15, int(args["fps"])))
        STATE.log("Frame config: %dpx q%d target %d fps"
                  % (STATE.frame_width, STATE.frame_quality, STATE.frame_fps_target))
        return {"maxWidth": STATE.frame_width, "quality": STATE.frame_quality,
                "fpsTarget": STATE.frame_fps_target, "fpsActual": STATE.stream_fps}

    if name == "screen.cursor_move":
        x, y = _clamp01(args["x"]), _clamp01(args["y"])
        pos = mouse_move_norm(x, y)
        return {"moved": {"x": x, "y": y}, "cursor": pos}

    if name == "screen.tap":
        x, y = _clamp01(args["x"]), _clamp01(args["y"])
        pos = mouse_click_norm(x, y, button=str(args.get("button", "left")))
        return {"tapped": {"x": x, "y": y}, "cursor": pos}

    if name == "screen.click":
        x, y = _clamp01(args["x"]), _clamp01(args["y"])
        pos = mouse_click_norm(x, y, button=str(args.get("button", "left")),
                               double=bool(args.get("double", False)),
                               settle_ms=int(args.get("settleMs", 60)))
        px, py = norm_to_pixel(x, y)
        return {"clicked": {"x": x, "y": y, "pixelX": px, "pixelY": py},
                "cursor": pos}

    if name == "screen.click_verify":
        x, y = _clamp01(args["x"]), _clamp01(args["y"])
        fg_before = foreground_window()
        hash_before = _region_hash(x, y)
        pos = mouse_click_norm(x, y, button=str(args.get("button", "left")),
                               double=bool(args.get("double", False)),
                               settle_ms=int(args.get("settleMs", 60)))
        time.sleep(max(0, int(args.get("waitMs", 450))) / 1000.0)
        hash_after = _region_hash(x, y)
        changed = hash_before != hash_after
        result = {"clicked": {"x": x, "y": y}, "cursor": pos,
                  "changed": changed,
                  "hashBefore": hash_before, "hashAfter": hash_after,
                  "foregroundBefore": fg_before}
        if "expect_change" in args or "expectChange" in args:
            expect = bool(args.get("expect_change", args.get("expectChange")))
            result["expectChange"] = expect
            result["expectationMet"] = (changed == expect)
        return result

    if name in ("screen.type_fast", "screen.paste_text"):
        text = str(args.get("text", ""))
        if len(text) > 10000:
            raise ValueError("text too long (max 10000 chars)")
        method = paste_text(text, restore=bool(args.get("restoreClipboard", True)))
        return {"pastedChars": len(text), "method": method}

    if name == "screen.scroll":
        x, y = _clamp01(args.get("x", 0.5)), _clamp01(args.get("y", 0.5))
        mouse_scroll_norm(x, y, int(args.get("dy", 600)))
        return {"scrolled": {"x": x, "y": y, "dy": int(args.get("dy", 600))}}

    if name == "screen.actions":
        steps = args.get("actions") or []
        if not isinstance(steps, list) or not steps:
            raise ValueError("actions must be a non-empty list")
        if len(steps) > 50:
            raise ValueError("max 50 actions per batch")
        stop_on_error = bool(args.get("stopOnError", True))
        results, t_start = [], time.time()
        for i, step in enumerate(steps):
            t0 = time.time()
            try:
                _run_one_action(step)
                results.append({"i": i, "type": step.get("type"), "ok": True,
                                "ms": int((time.time() - t0) * 1000),
                                "foreground": foreground_window()})
            except Exception as e:
                results.append({"i": i, "type": step.get("type"), "ok": False,
                                "ms": int((time.time() - t0) * 1000),
                                "error": str(e),
                                "foreground": foreground_window()})
                if stop_on_error:
                    break
        return {"steps": results,
                "completed": sum(1 for r in results if r["ok"]),
                "totalMs": int((time.time() - t_start) * 1000)}

    if name == "screen.long_press":
        x, y = _clamp01(args["x"]), _clamp01(args["y"])
        mouse_click_norm(x, y, hold_ms=int(args.get("durationMs", 600)))
        return {"longPressed": {"x": x, "y": y}}

    if name == "screen.swipe":
        mouse_drag_norm(_clamp01(args["x1"]), _clamp01(args["y1"]),
                        _clamp01(args["x2"]), _clamp01(args["y2"]),
                        int(args.get("durationMs", 300)))
        return {"swiped": True}

    if name == "screen.type":
        text = str(args.get("text", ""))
        if len(text) > 5000:
            raise ValueError("text too long (max 5000 chars)")
        type_text(text)
        return {"typedChars": len(text)}

    if name == "screen.key":
        press_key(str(args.get("key", "")))
        return {"pressed": str(args.get("key", ""))}

    if name == "screen.back":
        press_key("alt+left")
        return {"action": "back"}

    if name == "screen.home":
        press_key("win+d")
        return {"action": "home"}

    raise ValueError("unimplemented tool: " + name)


# --------------------------------------------------------------------------
# HTTP server (same protocol as Android)
# --------------------------------------------------------------------------

class BridgeHandler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, fmt, *args):  # silence default stderr logging
        pass

    def _authed(self):
        """Constant-time token compare + per-IP failed-auth rate limit:
        10 failures within 60s blocks that IP for 60s (HTTP 429)."""
        ip = self.client_address[0]
        now = time.time()
        with STATE.lock:
            blocked_until = STATE.auth_blocked_until.get(ip, 0)
        if now < blocked_until:
            self._auth_blocked = True
            return False
        self._auth_blocked = False
        token = self.headers.get("X-Bridge-Token", "")
        ok = hmac.compare_digest(str(token), str(STATE.cfg["pairing_code"]))
        if ok:
            with STATE.lock:
                STATE.auth_failures.pop(ip, None)
            return True
        with STATE.lock:
            failures = [t for t in STATE.auth_failures.get(ip, [])
                        if now - t < 60]
            failures.append(now)
            STATE.auth_failures[ip] = failures
            if len(failures) >= 10:
                STATE.auth_blocked_until[ip] = now + 60
                STATE.auth_failures[ip] = []
                STATE.log("Auth rate limit: %s blocked for 60s after 10 "
                          "failed pairing-code attempts." % ip)
        return False

    def _auth_error(self):
        if getattr(self, "_auth_blocked", False):
            return self._send_json(429, {"error": "too many failed pairing-code attempts; try again in 60 seconds"})
        return self._send_json(401, {"error": "unauthorized: wrong or missing X-Bridge-Token"})

    def _send_json(self, code, obj):
        body = json.dumps(obj).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        if self.path == "/tools":
            if not self._authed():
                return self._auth_error()
            return self._send_json(200, {
                "name": "universal-bridge-desktop",
                "version": VERSION,
                "tools": TOOLS,
            })
        if self.path == "/stream":
            if not self._authed():
                return self._auth_error()
            if STATE.sharing_paused:
                return self._send_json(403, {"error": PAUSED_ERROR})
            if not STATE.perm("screen_sharing"):
                return self._send_json(403, {"error": "Screen Sharing is OFF in the agent dashboard"})
            return self._stream()
        return self._send_json(404, {"error": "not found"})

    def _stream(self):
        self.send_response(200)
        self.send_header("Content-Type", "multipart/x-mixed-replace; boundary=frame")
        self.send_header("Cache-Control", "no-cache")
        self.end_headers()
        STATE.log("Stream client connected: %s" % self.client_address[0])
        sent = 0
        last_ts = 0
        try:
            while STATE.perm("screen_sharing") and not STATE.sharing_paused:
                with STATE.frame_cond:
                    if STATE.latest_frame is None or STATE.latest_frame[4] == last_ts:
                        STATE.frame_cond.wait(timeout=2.0)
                    frame = STATE.latest_frame
                if frame is None or frame[4] == last_ts:
                    continue
                data, fmt, _w, _h, last_ts = frame
                ctype = "image/jpeg" if fmt == "jpeg" else "image/png"
                head = ("--frame\r\nContent-Type: %s\r\nContent-Length: %d\r\n\r\n"
                        % (ctype, len(data))).encode()
                self.wfile.write(head + data + b"\r\n")
                self.wfile.flush()
                sent += 1
        except (BrokenPipeError, ConnectionResetError, OSError):
            pass
        STATE.log("Stream client disconnected (%d frames sent)." % sent)

    def do_POST(self):
        if self.path != "/tools/call":
            return self._send_json(404, {"error": "not found"})
        if not self._authed():
            STATE.log("Rejected call: bad pairing code from %s" % self.client_address[0])
            return self._auth_error()
        try:
            length = int(self.headers.get("Content-Length", 0))
            payload = json.loads(self.rfile.read(length) or b"{}")
            name = payload.get("name", "")
            args = payload.get("arguments") or {}
        except Exception as e:
            return self._send_json(400, {"error": "bad JSON: %s" % e})
        # log without spamming: frame calls logged 1st + every 100th
        if name != "screen.frame" or STATE.frame_calls % 100 == 0:
            STATE.log("Tool call: %s %s" % (name, json.dumps(args)[:160]))
        try:
            result = call_tool(name, args)
            return self._send_json(200, {"tool": name, "result": result})
        except PermissionError as e:
            STATE.log("403 %s: %s" % (name, e))
            return self._send_json(403, {"error": str(e)})
        except Exception as e:
            STATE.log("Error %s: %s" % (name, e))
            return self._send_json(500, {"error": str(e)})


def start_server():
    if STATE.server:
        return True, "already running"
    port = int(STATE.cfg.get("port", DEFAULT_PORT))
    try:
        srv = ThreadingHTTPServer(("0.0.0.0", port), BridgeHandler)
    except OSError as e:
        return False, str(e)
    STATE.server = srv
    STATE.server_thread = threading.Thread(target=srv.serve_forever, daemon=True)
    STATE.server_thread.start()
    STATE.log("Bridge server started on port %d." % port)
    return True, "running on port %d" % port


def stop_server():
    if STATE.server:
        srv, STATE.server = STATE.server, None
        threading.Thread(target=srv.shutdown, daemon=True).start()
        STATE.log("Bridge server stopped.")


def local_ips():
    ips = []
    try:
        s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        s.connect(("8.8.8.8", 80))
        ips.append(s.getsockname()[0])
        s.close()
    except Exception:
        pass
    try:
        for info in socket.getaddrinfo(socket.gethostname(), None, socket.AF_INET):
            ip = info[4][0]
            if ip not in ips and not ip.startswith("127."):
                ips.append(ip)
    except Exception:
        pass
    return ips


def emergency_disconnect(source="dashboard"):
    STATE.sharing_paused = False
    STATE.set_perm("screen_control", False)
    STATE.set_perm("screen_sharing", False)
    stop_server()
    with STATE.lock:
        STATE.cfg["pairing_code"] = new_pairing_code()
        save_config(STATE.cfg)
    STATE.log("EMERGENCY DISCONNECT (%s): server stopped, control+sharing OFF, "
              "pairing code regenerated." % source)
    if STATE.ui:
        STATE.ui.after(0, STATE.ui.sync_from_state)



KILLSWITCH_HOTKEY = "Ctrl+Alt+K"


def killswitch(source="hotkey"):
    """Kill switch: screen sharing/control OFF, server stopped, and the app
    process exits completely - nothing keeps running in the background.
    Triggered by the global hotkey Ctrl+Alt+K or the dashboard button.
    Deliberately NOT exposed as an AI tool."""
    try:
        STATE.sharing_paused = True
        STATE.set_perm("screen_control", False)
        STATE.set_perm("screen_sharing", False)
        stop_server()
        STATE.log("KILL SWITCH (%s): sharing+control OFF, server stopped, "
                  "app closing completely." % source)
    except Exception:
        pass
    # Hard exit: guarantees no background threads/process survive.
    threading.Timer(0.2, lambda: os._exit(0)).start()


def _killswitch_hotkey_thread():
    """Global hotkey Ctrl+Alt+K via RegisterHotKey (Windows only).
    Works even when the dashboard is minimized or another app has focus."""
    if not IS_WINDOWS:
        return
    try:
        MOD_ALT, MOD_CONTROL, MOD_NOREPEAT = 0x0001, 0x0002, 0x4000
        VK_K = 0x4B
        WM_HOTKEY = 0x0312
        if not user32.RegisterHotKey(None, 1,
                                     MOD_CONTROL | MOD_ALT | MOD_NOREPEAT,
                                     VK_K):
            STATE.log("Kill switch hotkey could not be registered "
                      "(another app may already use %s)." % KILLSWITCH_HOTKEY)
            return
        STATE.log("Kill switch hotkey active: %s closes the app completely."
                  % KILLSWITCH_HOTKEY)

        class MSG(ctypes.Structure):
            _fields_ = [("hwnd", ctypes.c_void_p), ("message", ctypes.c_uint),
                        ("wParam", ctypes.c_size_t), ("lParam", ctypes.c_ssize_t),
                        ("time", ctypes.c_ulong), ("pt_x", ctypes.c_long),
                        ("pt_y", ctypes.c_long)]

        msg = MSG()
        while user32.GetMessageW(ctypes.byref(msg), None, 0, 0) > 0:
            if msg.message == WM_HOTKEY:
                killswitch(source="hotkey " + KILLSWITCH_HOTKEY)
                break
    except Exception as exc:
        STATE.log("Kill switch hotkey failed: %s" % exc)


def connect_info_text():
    """Text Muse needs to connect IN to this agent."""
    port = STATE.cfg.get("port", DEFAULT_PORT)
    lines = [f"Connect to {APP_NAME} (PC):",
             "Pairing code: %s" % STATE.cfg["pairing_code"]]
    for ip in local_ips():
        lines.append("http://%s:%d" % (ip, port))
    lines.append("Header: X-Bridge-Token: <pairing code>")
    return "\n".join(lines)



# --------------------------------------------------------------------------
# UI: dashboard + pill control bar + rainbow border
# --------------------------------------------------------------------------

PERM_LABELS = [
    ("files", "File access", "List, read and write in the approved folder"),
    ("apps", "App launch", "List and open apps"),
    ("device", "Device info", "Read basic PC details"),
    ("screen_control", "Screen control", "Mouse, keyboard, screenshots"),
    ("screen_sharing", "Screen sharing", "Live screen stream"),
    ("power", "Remote power", "Shut down or cancel; needs pairing code"),
    ("shell", "Shell commands", "Runs commands on this PC. Enable only if you trust the AI client."),
]


# --------------------------------------------------------------------------
# Theme palette & pure-Tkinter rounded widget primitives
# --------------------------------------------------------------------------

THEME = {
    "bg": "#0a0a0b",              # near-black app background
    "card": "#17191e",            # dark grey cards and panels
    "secondary": "#262a33",       # secondary buttons & Off pills
    "secondary_hover": "#323743",
    "secondary_press": "#1d2027",
    "border": "#2b2f38",          # borders and dividers
    "text": "#f4f4f5",            # main text
    "muted": "#a1a1aa",           # muted text
    "accent": "#5ec4f2",          # sky blue
    "accent_hover": "#7ed1f5",
    "accent_press": "#3fb0e3",
    "accent_ink": "#09131a",      # dark ink on sky blue
    "ok": "#4ade80",              # bridge running green
    "danger_text": "#f06c7a",     # warning pink/red
    "danger_bg": "#221215",       # dark maroon danger bar
    "danger_border": "#3b1e23",
    "danger_btn": "#c9312a",      # solid red emergency disconnect
    "danger_btn_hover": "#dc3f38",
    "danger_btn_press": "#a6241f",
    "danger_outline": "#c95d6a",  # outlined kill switch / enable anyway
    "danger_outline_fg": "#f4a6ae",
    "danger_outline_hover": "#35191e",
    "danger_outline_press": "#441e25",
    "disabled_bg": "#1d2026",
    "disabled_fg": "#5f6673",
    "disabled_outline": "#252932",
    "input_bg": "#0f1014",
}


def _draw_rrect(canvas, x1, y1, x2, y2, r, fill, tags=()):
    """Draw a filled rounded rectangle with true circular corners."""
    w = x2 - x1
    h = y2 - y1
    if w <= 0 or h <= 0:
        return
    r = max(0, min(r, w / 2.0, h / 2.0))
    if r < 1:
        canvas.create_rectangle(x1, y1, x2, y2, fill=fill, outline="", tags=tags)
        return
    d = r * 2
    canvas.create_arc(x1, y1, x1 + d, y1 + d, start=90, extent=90,
                      fill=fill, outline="", style="pieslice", tags=tags)
    canvas.create_arc(x2 - d, y1, x2, y1 + d, start=0, extent=90,
                      fill=fill, outline="", style="pieslice", tags=tags)
    canvas.create_arc(x1, y2 - d, x1 + d, y2, start=180, extent=90,
                      fill=fill, outline="", style="pieslice", tags=tags)
    canvas.create_arc(x2 - d, y2 - d, x2, y2, start=270, extent=90,
                      fill=fill, outline="", style="pieslice", tags=tags)
    canvas.create_rectangle(x1 + r, y1, x2 - r, y2, fill=fill, outline="", tags=tags)
    canvas.create_rectangle(x1, y1 + r, x2, y2 - r, fill=fill, outline="", tags=tags)


_SHAPE_CACHE = {}


def _hex_to_rgb(color):
    c = str(color).lstrip("#")
    if len(c) == 3:
        c = "".join(ch * 2 for ch in c)
    return (int(c[0:2], 16), int(c[2:4], 16), int(c[4:6], 16))


def _render_rrect_image(w, h, r, fill, outline=None, border_width=0, bg=None,
                        key_transparent=False):
    """Render a 4x-supersampled, LANCZOS-downscaled rounded rectangle or circle
    as a cached ImageTk.PhotoImage composited cleanly onto `bg`. When
    key_transparent=True (for Windows -transparentcolor overlays), pixels
    outside the rounded silhouette snap to exact `bg` so no dark/light fringe
    persists around transparent corners."""
    if Image is None or w <= 0 or h <= 0:
        return None
    w = max(1, int(round(w)))
    h = max(1, int(round(h)))
    r = max(0.0, min(float(r), w / 2.0, h / 2.0))
    bw = max(0, int(round(border_width))) if outline else 0
    bg_hex = (bg or THEME["bg"]).lower()
    fill_hex = fill.lower()
    out_hex = outline.lower() if (outline and bw > 0) else ""
    key = (w, h, round(r, 1), fill_hex, out_hex, bw, bg_hex, bool(key_transparent))
    cached = _SHAPE_CACHE.get(key)
    if cached is not None:
        return cached
    scale = 4
    sw, sh = w * scale, h * scale
    sr = r * scale
    sbw = bw * scale
    bg_rgb = _hex_to_rgb(bg_hex)
    img = Image.new("RGB", (sw, sh), bg_rgb)
    draw = ImageDraw.Draw(img)
    if out_hex and sbw > 0:
        draw.rounded_rectangle((0, 0, sw - 1, sh - 1), radius=sr,
                               fill=_hex_to_rgb(out_hex))
        ir = max(0.0, sr - sbw)
        draw.rounded_rectangle((sbw, sbw, sw - 1 - sbw, sh - 1 - sbw),
                               radius=ir, fill=_hex_to_rgb(fill_hex))
    else:
        draw.rounded_rectangle((0, 0, sw - 1, sh - 1), radius=sr,
                               fill=_hex_to_rgb(fill_hex))
    resized = img.resize((w, h), Image.Resampling.LANCZOS)
    if key_transparent:
        mask = Image.new("L", (sw, sh), 0)
        ImageDraw.Draw(mask).rounded_rectangle((0, 0, sw - 1, sh - 1),
                                               radius=sr, fill=255)
        mask = mask.resize((w, h), Image.Resampling.LANCZOS)
        # Snap outside-silhouette pixels to exact colorkey so zero fringe remains
        key_img = Image.new("RGB", (w, h), bg_rgb)
        hard = mask.point(lambda a: 255 if a >= 180 else 0)
        resized = Image.composite(resized, key_img, hard)
    photo = ImageTk.PhotoImage(resized)
    if len(_SHAPE_CACHE) > 256:
        for old_key in list(_SHAPE_CACHE.keys())[:128]:
            _SHAPE_CACHE.pop(old_key, None)
    _SHAPE_CACHE[key] = photo
    return photo


def _apply_window_icon(win, is_root=False):
    """Apply the bundled app icon (icon.ico preferred on Windows)."""
    ico_path = resource_path("icon.ico")
    applied = False
    if IS_WINDOWS and os.path.exists(ico_path):
        try:
            if is_root:
                win.iconbitmap(default=ico_path)
            win.iconbitmap(ico_path)
            applied = True
        except Exception:
            pass
    if not applied:
        png_path = resource_path("icon.png")
        if os.path.exists(png_path):
            try:
                img = tk.PhotoImage(file=png_path)
                win._app_icon_img = img
                win.iconphoto(is_root, img)
            except Exception:
                pass


def _draw_rrect_bordered(canvas, x1, y1, x2, y2, r, fill, outline=None,
                         border_width=1, bg=None, key_transparent=False, tags=()):
    """Draw a rounded rect using the 4x-supersampled PIL helper when available,
    falling back to pure-Tkinter arcs if Pillow is absent."""
    w = int(round(x2 - x1))
    h = int(round(y2 - y1))
    if w <= 0 or h <= 0:
        return None
    photo = _render_rrect_image(w, h, r, fill=fill, outline=outline,
                                border_width=border_width,
                                bg=bg or canvas.cget("bg"),
                                key_transparent=key_transparent)
    if photo is not None:
        canvas.create_image(x1, y1, image=photo, anchor="nw", tags=tags)
        return photo
    if outline and border_width > 0:
        _draw_rrect(canvas, x1, y1, x2, y2, r, fill=outline, tags=tags)
        _draw_rrect(canvas, x1 + border_width, y1 + border_width,
                    x2 - border_width, y2 - border_width,
                    max(0, r - border_width), fill=fill, tags=tags)
    else:
        _draw_rrect(canvas, x1, y1, x2, y2, r, fill=fill, tags=tags)
    return None


def _work_area():
    """Return usable desktop work area (w, h) in physical pixels."""
    if IS_WINDOWS:
        try:
            class RECT(ctypes.Structure):
                _fields_ = [("left", ctypes.c_long), ("top", ctypes.c_long),
                            ("right", ctypes.c_long), ("bottom", ctypes.c_long)]
            rect = RECT()
            if ctypes.windll.user32.SystemParametersInfoW(48, 0, ctypes.byref(rect), 0):
                return rect.right - rect.left, rect.bottom - rect.top
        except Exception:
            pass
    return screen_size()


class RoundedButton(tk.Canvas if tk else object):
    """Canvas-drawn rounded button with hover, pressed, focused, and disabled states."""

    def __init__(self, parent, text="", command=None, bg=None,
                 fill=None, hover_fill=None, press_fill=None,
                 fg=None, outline=None, outline_width=1,
                 disabled_fill=None, disabled_fg=None, disabled_outline=None,
                 font=None, radius=9, height=42, min_width=0, padx=18,
                 state="normal", takefocus=1):
        bg = bg if bg is not None else THEME["bg"]
        self._fill = fill if fill is not None else THEME["secondary"]
        self._hover_fill = hover_fill if hover_fill is not None else self._fill
        self._press_fill = press_fill if press_fill is not None else self._fill
        self._fg = fg if fg is not None else THEME["text"]
        self._outline = outline
        self._outline_width = outline_width
        self._disabled_fill = disabled_fill if disabled_fill is not None else THEME["disabled_bg"]
        self._disabled_fg = disabled_fg if disabled_fg is not None else THEME["disabled_fg"]
        self._disabled_outline = disabled_outline
        self._text = text
        self._command = command
        self._font = font or (FONT_BODY, 10, "bold")
        self._radius = radius
        self._height = height
        self._min_width = min_width
        self._padx = padx
        self._state = state
        self._hovered = False
        self._pressed = False
        self._focused = False

        init_w = self._calc_width()
        super().__init__(parent, width=init_w, height=height, bg=bg,
                         highlightthickness=0, bd=0, takefocus=takefocus,
                         cursor="hand2" if state == "normal" else "arrow")
        self.bind("<Configure>", lambda _e: self._redraw())
        self.bind("<Enter>", self._on_enter)
        self.bind("<Leave>", self._on_leave)
        self.bind("<ButtonPress-1>", self._on_press)
        self.bind("<ButtonRelease-1>", self._on_release)
        self.bind("<FocusIn>", self._on_focus_in)
        self.bind("<FocusOut>", self._on_focus_out)
        self.bind("<Return>", self._on_key_activate)
        self.bind("<space>", self._on_key_activate)
        self._redraw()

    def _calc_width(self):
        if tkfont is None:
            return max(self._min_width, len(self._text) * 9 + self._padx * 2)
        try:
            tw = tkfont.Font(font=self._font).measure(self._text)
        except Exception:
            tw = len(self._text) * 9
        return max(self._min_width, tw + self._padx * 2)

    def _on_enter(self, _e):
        self._hovered = True
        self._redraw()

    def _on_leave(self, _e):
        self._hovered = False
        self._pressed = False
        self._redraw()

    def _on_press(self, _e):
        if self._state != "normal":
            return
        self._pressed = True
        self._redraw()

    def _on_release(self, e):
        was_pressed = self._pressed
        self._pressed = False
        self._redraw()
        if (was_pressed and self._state == "normal" and self._command
                and 0 <= e.x <= self.winfo_width()
                and 0 <= e.y <= self.winfo_height()):
            self._command()

    def _on_focus_in(self, _e):
        self._focused = True
        self._redraw()

    def _on_focus_out(self, _e):
        self._focused = False
        self._redraw()

    def _on_key_activate(self, _e):
        if self._state == "normal" and self._command:
            self._command()

    def set_config(self, **kw):
        text_changed = False
        for k, v in kw.items():
            if k == "text" and v != self._text:
                self._text = v
                text_changed = True
            elif k == "fill":
                self._fill = v
            elif k == "hover_fill":
                self._hover_fill = v
            elif k == "press_fill":
                self._press_fill = v
            elif k == "fg":
                self._fg = v
            elif k == "outline":
                self._outline = v
            elif k == "outline_width":
                self._outline_width = v
            elif k == "state":
                self._state = v
                super().configure(cursor="hand2" if v == "normal" else "arrow")
                if v != "normal":
                    self._pressed = False
        if text_changed:
            super().configure(width=self._calc_width())
        self._redraw()

    def _redraw(self):
        self.delete("all")
        w = max(self.winfo_width(), self._calc_width() if self.winfo_width() <= 1 else 0)
        h = max(self.winfo_height(), self._height if self.winfo_height() <= 1 else 0)
        if w <= 2 or h <= 2:
            return
        if self._state != "normal":
            fill = self._disabled_fill
            fg = self._disabled_fg
            outline = self._disabled_outline
            bw = self._outline_width if outline else 0
        else:
            if self._pressed:
                fill = self._press_fill
            elif self._hovered:
                fill = self._hover_fill
            else:
                fill = self._fill
            fg = self._fg
            outline = THEME["accent"] if (self._focused and not self._outline) else self._outline
            bw = 2 if self._focused else self._outline_width
        self._bg_img = _draw_rrect_bordered(
            self, 0, 0, w, h, self._radius,
            fill=fill, outline=outline, border_width=bw, bg=self.cget("bg"))
        self.create_text(w / 2.0, h / 2.0, text=self._text,
                         fill=fg, font=self._font, tags="label")


class TogglePill(tk.Canvas if tk else object):
    """Capsule pill toggle (On = sky blue, Off = grey). Does NOT self-toggle."""

    W, H = 76, 36

    def __init__(self, parent, value=False, command=None, bg=None, font=None):
        bg = bg if bg is not None else THEME["bg"]
        self._value = bool(value)
        self._command = command
        self._font = font or (FONT_BODY, 10, "bold")
        self._hovered = False
        self._pressed = False
        super().__init__(parent, width=self.W, height=self.H, bg=bg,
                         highlightthickness=0, bd=0, cursor="hand2", takefocus=1)
        self.bind("<Enter>", lambda _e: self._set_state(hovered=True))
        self.bind("<Leave>", lambda _e: self._set_state(hovered=False, pressed=False))
        self.bind("<ButtonPress-1>", lambda _e: self._set_state(pressed=True))
        self.bind("<ButtonRelease-1>", self._on_release)
        self.bind("<Return>", lambda _e: self._command() if self._command else None)
        self.bind("<space>", lambda _e: self._command() if self._command else None)
        self._redraw()

    def _set_state(self, hovered=None, pressed=None):
        if hovered is not None:
            self._hovered = hovered
        if pressed is not None:
            self._pressed = pressed
        self._redraw()

    def _on_release(self, e):
        was_pressed = self._pressed
        self._pressed = False
        self._redraw()
        if (was_pressed and self._command
                and 0 <= e.x <= self.W and 0 <= e.y <= self.H):
            self._command()

    def set_value(self, value):
        value = bool(value)
        if value != self._value:
            self._value = value
            self._redraw()

    def get_value(self):
        return self._value

    def _redraw(self):
        self.delete("all")
        if self._value:
            if self._pressed:
                fill = THEME["accent_press"]
            elif self._hovered:
                fill = THEME["accent_hover"]
            else:
                fill = THEME["accent"]
            fg = THEME["accent_ink"]
            text = "On"
        else:
            if self._pressed:
                fill = THEME["secondary_press"]
            elif self._hovered:
                fill = THEME["secondary_hover"]
            else:
                fill = THEME["secondary"]
            fg = THEME["text"]
            text = "Off"
        self._bg_img = _draw_rrect_bordered(
            self, 0, 0, self.W, self.H, self.H / 2.0,
            fill=fill, bg=self.cget("bg"))
        self.create_text(self.W / 2.0, self.H / 2.0, text=text,
                         fill=fg, font=self._font, tags="label")


class RoundedCard(tk.Canvas if tk else object):
    """Canvas-drawn rounded container holding an inner tk.Frame."""

    def __init__(self, parent, bg=None, fill=None, outline=None,
                 border_width=1, radius=14, padx=20, pady=18, init_width=1):
        bg = bg if bg is not None else THEME["bg"]
        self._fill = fill if fill is not None else THEME["card"]
        self._outline = outline
        self._bw = border_width
        self._radius = radius
        self._padx = padx
        self._pady = pady
        super().__init__(parent, width=init_width, height=1, bg=bg,
                         highlightthickness=0, bd=0)
        self.inner = tk.Frame(self, bg=self._fill)
        self._win_id = self.create_window(padx, pady, window=self.inner, anchor="nw")
        self.bind("<Configure>", self._on_configure)
        self.inner.bind("<Configure>", lambda _e: self.after_idle(self._sync_height))
        self._sync_pending = False

    def refresh(self):
        self._sync_height()

    def _sync_height(self, _e=None):
        try:
            self.inner.update_idletasks()
            req_h = self.inner.winfo_reqheight() + self._pady * 2
            cur_h = int(float(self.cget("height") or 0))
            if cur_h != req_h and req_h > 0:
                self.configure(height=req_h)
            self._redraw()
        except Exception:
            pass

    def _on_configure(self, e):
        inner_w = max(1, e.width - self._padx * 2)
        self.itemconfigure(self._win_id, width=inner_w)
        self._redraw()
        self.after_idle(self._sync_height)

    def _redraw(self):
        self.delete("bg")
        w = self.winfo_width()
        h = self.winfo_height()
        if w <= 2 or h <= 2:
            return
        self._bg_img = _draw_rrect_bordered(
            self, 0, 0, w, h, self._radius,
            fill=self._fill, outline=self._outline,
            border_width=self._bw, bg=self.cget("bg"), tags=("bg",))
        self.tag_lower("bg")


class SpacingCodeDisplay(tk.Canvas if tk else object):
    """Renders the pairing code digits in huge sky-blue Space Grotesk with wide tracking."""

    def __init__(self, parent, code="", bg=None, fg=None, font=None,
                 tracking=14, height=62):
        self._code = str(code)
        self._fg = fg or THEME["accent"]
        self._font = font or (FONT_DISPLAY, 36, "bold")
        self._tracking = tracking
        self._height = height
        super().__init__(parent, bg=bg or THEME["card"], height=height,
                         highlightthickness=0, bd=0)
        self.bind("<Configure>", lambda _e: self._redraw())
        self._redraw()

    def set_code(self, code):
        self._code = str(code)
        self._redraw()

    def get_code(self):
        return self._code

    def _redraw(self):
        self.delete("all")
        if not self._code:
            return
        try:
            f = tkfont.Font(font=self._font)
            char_widths = [f.measure(ch) for ch in self._code]
        except Exception:
            char_widths = [28] * len(self._code)
        total_w = sum(char_widths) + self._tracking * max(0, len(self._code) - 1)
        x = 0.0
        w = self.winfo_width()
        if w > total_w:
            x = 0.0  # left-aligned to match reference image
        y = max(self._height, self.winfo_height()) / 2.0
        for ch, cw in zip(self._code, char_widths):
            self.create_text(x + cw / 2.0, y, text=ch, fill=self._fg,
                             font=self._font, tags="code")
            x += cw + self._tracking


GWL_EXSTYLE = -20
WS_EX_TRANSPARENT = 0x00000020   # click-through
WS_EX_TOOLWINDOW = 0x00000080    # no taskbar button / Alt+Tab entry
WS_EX_LAYERED = 0x00080000
WS_EX_APPWINDOW = 0x00040000
WS_EX_NOACTIVATE = 0x08000000    # never steal focus / never activate
SW_HIDE = 0
SW_SHOWNOACTIVATE = 4


def _hwnd(win):
    """Real top-level HWND. Tk's winfo_id() is the CHILD window on Windows;
    styles/ShowWindow must target its parent wrapper or the window stays
    hidden (v0.2.0 invisible bar/border bug)."""
    hwnd = win.winfo_id()
    if IS_WINDOWS:
        try:
            parent = user32.GetParent(hwnd)
            if parent:
                return parent
        except Exception:
            pass
    return hwnd


def _set_exstyle(win, add=0, remove=0):
    """Add/remove extended window styles on the TOP-LEVEL window."""
    if not IS_WINDOWS:
        return
    try:
        hwnd = _hwnd(win)
        style = user32.GetWindowLongW(hwnd, GWL_EXSTYLE)
        user32.SetWindowLongW(hwnd, GWL_EXSTYLE, (style | add) & ~remove)
    except Exception:
        pass


LWA_COLORKEY = 0x1
LWA_ALPHA = 0x2
KEY_COLORREF = 0x00030201  # COLORREF for #010203 (BGR)


def _hex_to_colorref(hex_color):
    try:
        r, g, b = _hex_to_rgb(hex_color)
        return (b << 16) | (g << 8) | r
    except Exception:
        return KEY_COLORREF


def _apply_overlay_styles(win, click_through=False):
    """Extended styles + layered attributes. CRITICAL: adding WS_EX_LAYERED
    via SetWindowLong without SetLayeredWindowAttributes leaves alpha=0
    (fully transparent) — that plus child-HWND ShowWindow made v0.2.0
    overlays invisible. Always set alpha 255 + colour key explicitly."""
    if not IS_WINDOWS:
        return
    try:
        hwnd = _hwnd(win)
        add = WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW
        if click_through:
            add |= WS_EX_TRANSPARENT
        style = user32.GetWindowLongW(hwnd, GWL_EXSTYLE)
        user32.SetWindowLongW(hwnd, GWL_EXSTYLE,
                              (style | add) & ~WS_EX_APPWINDOW)
        ck_hex = ""
        try:
            ck_hex = str(win.attributes("-transparentcolor") or "")
        except Exception:
            pass
        colorkey = _hex_to_colorref(ck_hex) if ck_hex.startswith("#") else KEY_COLORREF
        user32.SetLayeredWindowAttributes(hwnd, colorkey, 255,
                                          LWA_COLORKEY | LWA_ALPHA)
    except Exception as e:
        STATE.log("Overlay style error: %s" % e)


def _show_noactivate(win, name="overlay", click_through=False):
    """Show WITHOUT activating (no focus steal / zoom flicker), but really
    show: styles first, deiconify, re-apply styles+layered alpha AFTER the
    window is mapped, then SW_SHOWNOACTIVATE + topmost on parent HWND."""
    try:
        _apply_overlay_styles(win, click_through)
        win.deiconify()
        win.update_idletasks()
        _apply_overlay_styles(win, click_through)
        win.attributes("-topmost", True)
        if IS_WINDOWS:
            hwnd = _hwnd(win)
            user32.ShowWindow(hwnd, SW_SHOWNOACTIVATE)
            user32.SetWindowPos(hwnd, -1, 0, 0, 0, 0,
                                0x0001 | 0x0002 | 0x0010)
            vis = bool(user32.IsWindowVisible(hwnd))
        else:
            vis = bool(win.winfo_viewable())
        STATE.log("Overlay %s shown: geometry=%s visible=%s"
                  % (name, win.geometry(), vis))
        return vis
    except Exception as e:
        STATE.log("Overlay %s show error: %s" % (name, e))
        try:
            win.deiconify(); win.lift()
            win.attributes("-topmost", True)
        except Exception:
            pass
        return False


def _reassert_topmost(win, name="overlay", click_through=False):
    """Every ~2s while visible: keep topmost, resurrect if hidden."""
    if not IS_WINDOWS:
        return
    try:
        hwnd = _hwnd(win)
        if not user32.IsWindowVisible(hwnd):
            STATE.log("Overlay %s was hidden — re-showing" % name)
            _show_noactivate(win, name, click_through)
            return
        user32.SetWindowPos(hwnd, -1, 0, 0, 0, 0,
                            0x0001 | 0x0002 | 0x0010)
    except Exception:
        pass


def _hide_win(win):
    try:
        win.withdraw()
    except Exception:
        pass
    if IS_WINDOWS:
        try:
            user32.ShowWindow(_hwnd(win), SW_HIDE)
        except Exception:
            pass


class RainbowBorder:
    """ONE full-screen click-through layered overlay drawing only the
    rainbow frame at the edges (interior is colour-key transparent).
    v0.2 zoom fix: single window (was 4 strips), physical-pixel geometry
    set once, WS_EX_TRANSPARENT|LAYERED|NOACTIVATE|TOOLWINDOW, shown with
    SW_SHOWNOACTIVATE so it never activates/focuses or rescales the desktop."""

    THICK = 7
    KEY = "#010203"  # transparent colour key

    def __init__(self, root):
        self.root = root
        self.phase = 0.0
        self.visible = False
        self.w, self.h = screen_size()  # physical pixels (DPI-aware process)
        win = tk.Toplevel(root)
        win.overrideredirect(True)
        win.attributes("-topmost", True)
        win.configure(bg=self.KEY)
        try:
            win.attributes("-transparentcolor", self.KEY)
        except Exception:
            pass
        win.geometry("%dx%d+0+0" % (self.w, self.h))
        self.win = win
        self.canvas = tk.Canvas(win, width=self.w, height=self.h, bg=self.KEY,
                                highlightthickness=0, bd=0)
        self.canvas.pack()
        win.withdraw()
        self._strips = []
        self._tick_count = 0
        self._tick()

    def set_visible(self, visible, force=False):
        if visible == self.visible and not force:
            return
        self.visible = visible
        if visible:
            self._draw()
            ok = _show_noactivate(self.win, "rainbow border",
                                  click_through=True)
            if not ok:
                self._fallback_strips()
        else:
            _hide_win(self.win)
            for st in self._strips:
                _hide_win(st)

    def _fallback_strips(self):
        # v0.1-style plain topmost strips: UI must never be invisible.
        STATE.log("Border overlay failed — using fallback strips")
        if not self._strips:
            w, h, t = self.w, self.h, self.THICK
            for geo in ("%dx%d+0+0" % (w, t), "%dx%d+0+%d" % (w, t, h - t),
                        "%dx%d+0+0" % (t, h), "%dx%d+%d+0" % (t, h, w - t)):
                st = tk.Toplevel(self.root)
                st.overrideredirect(True)
                st.attributes("-topmost", True)
                st.configure(bg="#ff2d95")
                st.geometry(geo)
                self._strips.append(st)
        for st in self._strips:
            st.deiconify(); st.lift()
            st.attributes("-topmost", True)

    def _draw(self):
        c, w, h, t = self.canvas, self.w, self.h, self.THICK
        c.delete("all")
        seg = 28
        # top + bottom edges
        for x in range(0, w, seg):
            hue = (self.phase + x / max(1, w)) % 1.0
            r, g, b = colorsys.hsv_to_rgb(hue, 0.85, 1.0)
            color = "#%02x%02x%02x" % (int(r * 255), int(g * 255), int(b * 255))
            c.create_rectangle(x, 0, x + seg, t, fill=color, outline=color)
            c.create_rectangle(x, h - t, x + seg, h, fill=color, outline=color)
        # left + right edges
        for y in range(0, h, seg):
            hue = (self.phase + y / max(1, h)) % 1.0
            r, g, b = colorsys.hsv_to_rgb(hue, 0.85, 1.0)
            color = "#%02x%02x%02x" % (int(r * 255), int(g * 255), int(b * 255))
            c.create_rectangle(0, y, t, y + seg, fill=color, outline=color)
            c.create_rectangle(w - t, y, w, y + seg, fill=color, outline=color)

    def _tick(self):
        if self.visible:
            self.phase = (self.phase + 0.006) % 1.0
            self._draw()
            self._tick_count += 1
            if self._tick_count % 18 == 0:  # ~2s
                _reassert_topmost(self.win, "rainbow border",
                                  click_through=True)
        self.root.after(110, self._tick)


class ControlBar:
    """Floating pill bar: dark grey rounded bar, status label, pause button,
    red circular stop button. Click label -> simple control panel. Draggable.
    Always on top, shown without activation."""

    W, H = 420, 58
    PANEL_H = 196
    KEY = "#111317"  # dark key close to pill bg so antialiased edges leave no light fringe
    PILL = THEME["card"]
    PILL_DARK = THEME["accent"]
    PILL_PAUSED = THEME["danger_text"]
    INK = THEME["text"]
    PANEL_BG = THEME["bg"]
    PANEL_CARD = THEME["card"]
    PANEL_MUTED = THEME["muted"]

    def __init__(self, root, dashboard):
        self.root = root
        self.dashboard = dashboard
        self.expanded = False
        self._drag = None
        self.status_text = "Control computer"

        w, _h = screen_size()
        self.win = tk.Toplevel(root)
        self.win.overrideredirect(True)
        self.win.attributes("-topmost", True)
        self.win.configure(bg=self.KEY)
        try:
            self.win.attributes("-transparentcolor", self.KEY)
        except Exception:
            pass
        self.win.geometry("%dx%d+%d+%d" % (self.W, self.H, (w - self.W) // 2, 14))

        self.canvas = tk.Canvas(self.win, width=self.W, height=self.H,
                                bg=self.KEY, highlightthickness=0, bd=0)
        self.canvas.pack()
        self._draw_pill()
        self.canvas.bind("<Button-1>", self._on_click)
        self.canvas.bind("<B1-Motion>", self._on_drag)

        # --- simplified expandable control panel ---
        self.panel = tk.Frame(self.win, bg=self.PANEL_BG,
                              highlightbackground=THEME["border"],
                              highlightthickness=1, bd=0)
        self.panel_status = tk.Label(
            self.panel, text="Bridge stopped • Screen sharing off",
            anchor="w", bg=self.PANEL_CARD, fg=self.INK,
            font=(FONT_BODY, 9, "bold"), padx=14, pady=9)
        self.panel_status.pack(fill="x")
        tk.Frame(self.panel, bg=THEME["border"], height=1).pack(fill="x")

        btns = tk.Frame(self.panel, bg=self.PANEL_BG, padx=14, pady=12)
        btns.pack(fill="both", expand=True)

        self.panel_pause_btn = RoundedButton(
            btns, text="Pause screen share",
            command=self._toggle_pause,
            bg=self.PANEL_BG, fill=THEME["secondary"],
            hover_fill=THEME["secondary_hover"],
            press_fill=THEME["secondary_press"],
            fg=THEME["text"],
            disabled_fill=THEME["disabled_bg"],
            disabled_fg=THEME["disabled_fg"],
            font=(FONT_BODY, 10, "bold"),
            radius=9, height=38, padx=16, state="disabled")
        self.panel_pause_btn.pack(fill="x", pady=(0, 8))

        self.copy_info_btn = RoundedButton(
            btns, text="Copy connect info", command=self._copy_connect_info,
            bg=self.PANEL_BG, fill=THEME["secondary"],
            hover_fill=THEME["secondary_hover"],
            press_fill=THEME["secondary_press"],
            fg=THEME["text"], font=(FONT_BODY, 10, "bold"),
            radius=9, height=38, padx=16)
        self.copy_info_btn.pack(fill="x", pady=(0, 8))

        self.open_dash_btn = RoundedButton(
            btns, text="Open dashboard", command=self._open_dashboard,
            bg=self.PANEL_BG, fill=THEME["accent"],
            hover_fill=THEME["accent_hover"], press_fill=THEME["accent_press"],
            fg=THEME["accent_ink"], font=(FONT_BODY, 10, "bold"),
            radius=9, height=38, padx=16)
        self.open_dash_btn.pack(fill="x")

        self.win.withdraw()

    # -- drawing ---------------------------------------------------------
    def _draw_pill(self):
        c = self.canvas
        c.delete("all")
        self._pill_imgs = []
        r = self.H // 2
        border = self.PILL_PAUSED if STATE.sharing_paused else self.PILL_DARK
        self._pill_imgs.append(_draw_rrect_bordered(
            c, 0, 0, self.W, self.H, r,
            fill=self.PILL, outline=border, border_width=2,
            bg=self.KEY, key_transparent=True))
        # live dot (supersampled circle)
        dot = THEME["danger_text"] if STATE.sharing_paused else THEME["ok"]
        self._pill_imgs.append(_draw_rrect_bordered(
            c, 20, r - 5, 30, r + 5, 5, fill=dot, bg=self.PILL))
        c.create_text(38, r, text=self.status_text, anchor="w",
                      font=(FONT_BODY, 11, "bold"), fill=self.INK, tags="label")
        # pause/resume screen sharing circle (supersampled)
        px = self.W - 94
        pause_bg = "#35191e" if STATE.sharing_paused else THEME["secondary"]
        pause_outline = THEME["danger_text"] if STATE.sharing_paused else "#3a404d"
        self._pill_imgs.append(_draw_rrect_bordered(
            c, px - 18, r - 18, px + 18, r + 18, 18,
            fill=pause_bg, outline=pause_outline, border_width=2,
            bg=self.PILL, tags="pause"))
        if STATE.sharing_paused:
            c.create_polygon(px - 4, r - 7, px - 4, r + 7, px + 8, r,
                             fill=self.INK, outline="", tags="pause")
        else:
            c.create_rectangle(px - 7, r - 7, px - 2, r + 7, fill=self.INK,
                               outline="", tags="pause")
            c.create_rectangle(px + 2, r - 7, px + 7, r + 7, fill=self.INK,
                               outline="", tags="pause")
        # red circular stop button (supersampled)
        sx = self.W - 36
        self._pill_imgs.append(_draw_rrect_bordered(
            c, sx - 18, r - 18, sx + 18, r + 18, 18,
            fill=THEME["danger_btn"], outline="#e05650", border_width=1,
            bg=self.PILL, tags="stop"))
        c.create_rectangle(sx - 6, r - 6, sx + 6, r + 6, fill="white",
                           outline="", tags="stop")

    def _set_status(self, text):
        self.status_text = text[:34]
        self._draw_pill()

    def sync_panel(self):
        bridge = "Bridge active" if STATE.server else "Bridge stopped"
        if STATE.sharing_paused:
            share = "PAUSED — screen hidden"
            fg = THEME["danger_text"]
            self.panel_pause_btn.set_config(
                text="Resume screen share", state="normal",
                fill=THEME["accent"], hover_fill=THEME["accent_hover"],
                press_fill=THEME["accent_press"], fg=THEME["accent_ink"])
        elif STATE.perm("screen_sharing"):
            share = "Screen sharing on"
            fg = THEME["ok"] if STATE.server else THEME["text"]
            self.panel_pause_btn.set_config(
                text="Pause screen share", state="normal",
                fill=THEME["secondary"], hover_fill=THEME["secondary_hover"],
                press_fill=THEME["secondary_press"], fg=THEME["text"])
        else:
            share = "Screen sharing off"
            fg = THEME["text"]
            self.panel_pause_btn.set_config(
                text="Pause screen share", state="disabled",
                fill=THEME["secondary"], fg=THEME["text"])
        self.panel_status.configure(text="%s • %s" % (bridge, share), fg=fg)

    # -- interaction -----------------------------------------------------
    def _on_click(self, event):
        x = event.x
        if x >= self.W - 60:                    # stop button
            emergency_disconnect(source="control bar stop button")
            return
        if self.W - 120 <= x < self.W - 68:     # pause/resume screen sharing
            set_sharing_paused(
                not STATE.sharing_paused, source="control bar pause button")
            return
        self._drag = (event.x_root - self.win.winfo_x(),
                      event.y_root - self.win.winfo_y(), event.x, event.y)

    def _on_drag(self, event):
        if not self._drag:
            return
        dx, dy, sx, sy = self._drag
        if abs(event.x - sx) + abs(event.y - sy) < 4:
            return
        self.win.geometry("+%d+%d" % (event.x_root - dx, event.y_root - dy))

    def toggle_panel(self):
        self.expanded = not self.expanded
        if self.expanded:
            self.sync_panel()
            self.panel.pack(fill="both", expand=True)
            self.win.update_idletasks()
            ph = max(self.PANEL_H, self.panel.winfo_reqheight())
            self.win.geometry("%dx%d" % (self.W, self.H + ph))
            _set_exstyle(self.win, remove=WS_EX_NOACTIVATE)
            self.win.focus_force()
        else:
            self.panel.pack_forget()
            self.win.geometry("%dx%d" % (self.W, self.H))
            _set_exstyle(self.win, add=WS_EX_NOACTIVATE)

    def set_visible(self, visible, force=False):
        if visible:
            sw, sh = screen_size()
            x = min(max(0, self.win.winfo_x()), max(0, sw - self.W))
            y = min(max(0, self.win.winfo_y()), max(0, sh - self.H))
            if x <= 0 and y <= 0:
                x, y = (sw - self.W) // 2, 14
            self.win.geometry("+%d+%d" % (x, y))
            _show_noactivate(self.win, "control bar")
        else:
            _hide_win(self.win)

    def _toggle_pause(self):
        if not STATE.perm("screen_sharing") and not STATE.sharing_paused:
            return
        set_sharing_paused(not STATE.sharing_paused, source="control bar panel")

    def _copy_text(self, text):
        self.win.clipboard_clear()
        self.win.clipboard_append(text)
        self.win.update()

    def _copy_connect_info(self):
        self._copy_text(connect_info_text())
        self._set_status("Connect info copied")
        STATE.log("Connect info copied to clipboard.")

    def _open_dashboard(self):
        if self.dashboard:
            self.dashboard.show_dashboard()



class Dashboard(tk.Tk if tk else object):
    # Black & grey dashboard palette matching reference design
    BG = THEME["bg"]
    CARD = THEME["card"]
    TEXT = THEME["text"]
    MUTED = THEME["muted"]
    ACCENT = THEME["accent"]

    def __init__(self):
        register_bundled_fonts()
        super().__init__()
        resolve_ui_fonts(self)
        self.title("%s %s" % (APP_NAME, VERSION))
        _apply_window_icon(self, is_root=True)
        self.configure(bg=self.BG)
        self.minsize(820, 560)
        STATE.ui = self
        self.perm_vars = {}
        self.perm_pills = {}
        self._power_dialog = None

        # Configure sleek dark ttk scrollbar (trough #17191e, thumb #2b2f38, hover #3a3f4a)
        self._use_ttk_scroll = False
        try:
            from tkinter import ttk
            style = ttk.Style(self)
            style.theme_use("clam")
            style.layout(
                "Dark.Vertical.TScrollbar",
                [("Vertical.Scrollbar.trough", {
                    "sticky": "ns",
                    "children": [("Vertical.Scrollbar.thumb", {
                        "expand": "1",
                        "sticky": "nswe",
                    })],
                })],
            )
            style.configure(
                "Dark.Vertical.TScrollbar",
                gripcount=0,
                background="#2b2f38",
                darkcolor="#2b2f38",
                lightcolor="#2b2f38",
                troughcolor="#17191e",
                bordercolor="#17191e",
                arrowcolor="#a1a1aa",
                borderwidth=0,
                relief="flat",
                width=10,
            )
            style.map(
                "Dark.Vertical.TScrollbar",
                background=[("active", "#3a3f4a"),
                            ("pressed", "#3a3f4a")],
            )
            self._ttk = ttk
            self._use_ttk_scroll = True
        except Exception:
            pass

        # --- PINNED HEADER ---
        header = tk.Frame(self, bg=self.BG, padx=32, pady=18)
        header.pack(side="top", fill="x")
        hleft = tk.Frame(header, bg=self.BG)
        hleft.pack(side="left", fill="y")
        self.title_label = tk.Label(
            hleft, text=APP_NAME, font=(FONT_DISPLAY, 24, "bold"),
            bg=self.BG, fg=self.TEXT, anchor="w")
        self.title_label.pack(anchor="w")
        tk.Label(
            hleft, text="Desktop Agent, version %s" % VERSION,
            font=(FONT_BODY, 10), bg=self.BG, fg=self.MUTED,
            anchor="w").pack(anchor="w", pady=(2, 0))

        hright = tk.Frame(header, bg=self.BG)
        hright.pack(side="right", fill="y")
        self.status = tk.Label(
            hright, text="● Bridge stopped", fg=THEME["danger_text"],
            bg=self.BG, font=(FONT_DISPLAY, 11, "bold"))
        self.status.pack(side="left", padx=(0, 20), pady=12)
        self.start_btn = RoundedButton(
            hright, text="Start Bridge", command=self._toggle_server,
            bg=self.BG, fill=THEME["accent"],
            hover_fill=THEME["accent_hover"], press_fill=THEME["accent_press"],
            fg=THEME["accent_ink"], font=(FONT_BODY, 11, "bold"),
            radius=10, height=48, min_width=158, padx=22)
        self.start_btn.pack(side="left", pady=4)

        # --- PINNED BOTTOM DANGER BAR ---
        danger_wrap = tk.Frame(self, bg=THEME["danger_border"])
        danger_wrap.pack(side="bottom", fill="x")
        danger_bar = tk.Frame(danger_wrap, bg=THEME["danger_bg"],
                              padx=32, pady=14)
        danger_bar.pack(fill="x", pady=(1, 0))

        self.emergency_btn = RoundedButton(
            danger_bar, text="Emergency disconnect",
            command=lambda: emergency_disconnect("dashboard"),
            bg=THEME["danger_bg"], fill=THEME["danger_btn"],
            hover_fill=THEME["danger_btn_hover"],
            press_fill=THEME["danger_btn_press"],
            fg="#ffffff", font=(FONT_BODY, 10, "bold"),
            radius=9, height=46, min_width=216, padx=22)
        self.emergency_btn.pack(side="left")

        kright = tk.Frame(danger_bar, bg=THEME["danger_bg"])
        kright.pack(side="right")
        self.shortcut_label = tk.Label(
            kright, text=KILLSWITCH_HOTKEY,
            bg=THEME["danger_bg"], fg=self.MUTED, font=(FONT_BODY, 10))
        self.shortcut_label.pack(side="left", padx=(0, 14))
        self.kill_btn = RoundedButton(
            kright, text="Kill switch: close app",
            command=lambda: killswitch("dashboard button"),
            bg=THEME["danger_bg"], fill=THEME["danger_bg"],
            hover_fill=THEME["danger_outline_hover"],
            press_fill=THEME["danger_outline_press"],
            fg=THEME["danger_outline_fg"],
            outline=THEME["danger_outline"], outline_width=1,
            font=(FONT_BODY, 10, "bold"),
            radius=9, height=46, min_width=206, padx=22)
        self.kill_btn.pack(side="left")

        # --- SCROLLABLE BODY ---
        body_outer = tk.Frame(self, bg=self.BG)
        body_outer.pack(side="top", fill="both", expand=True)

        self.scroll_canvas = tk.Canvas(
            body_outer, bg=self.BG, highlightthickness=0, bd=0)
        if self._use_ttk_scroll:
            self.vscroll = self._ttk.Scrollbar(
                body_outer, orient="vertical",
                command=self.scroll_canvas.yview,
                style="Dark.Vertical.TScrollbar")
        else:
            self.vscroll = tk.Scrollbar(
                body_outer, orient="vertical",
                command=self.scroll_canvas.yview)
        self.scroll_canvas.configure(yscrollcommand=self.vscroll.set)
        self.vscroll.pack(side="right", fill="y")
        self.scroll_canvas.pack(side="left", fill="both", expand=True)

        self.content = tk.Frame(self.scroll_canvas, bg=self.BG)
        self._content_win = self.scroll_canvas.create_window(
            (0, 0), window=self.content, anchor="nw")
        self.content.bind("<Configure>", self._on_content_configure)
        self.scroll_canvas.bind("<Configure>", self._on_canvas_configure)
        self.bind_all("<MouseWheel>", self._on_mousewheel)

        # --- MAIN TWO-COLUMN DASHBOARD (matches reference layout) ---
        self.main_grid = tk.Frame(self.content, bg=self.BG, padx=32)
        self.main_grid.pack(fill="x", pady=(6, 20))
        self.main_grid.columnconfigure(0, weight=42, uniform="cols")
        self.main_grid.columnconfigure(1, weight=58, uniform="cols")

        # LEFT COLUMN: Pairing code card
        left_col = tk.Frame(self.main_grid, bg=self.BG)
        left_col.grid(row=0, column=0, sticky="new", padx=(0, 26), pady=(14, 0))

        self.pair_card = RoundedCard(
            left_col, bg=self.BG, fill=self.CARD, radius=14, padx=26, pady=24)
        self.pair_card.pack(fill="x")
        pc = self.pair_card.inner

        tk.Label(pc, text="Pairing code", font=(FONT_DISPLAY, 13, "bold"),
                 bg=self.CARD, fg=self.TEXT, anchor="w").pack(anchor="w")

        self.code_label = SpacingCodeDisplay(
            pc, code=STATE.cfg["pairing_code"], bg=self.CARD,
            fg=THEME["accent"], font=(FONT_DISPLAY, 38, "bold"),
            tracking=14, height=68)
        self.code_label.pack(fill="x", pady=(10, 14))

        cbtn_row = tk.Frame(pc, bg=self.CARD)
        cbtn_row.pack(fill="x", pady=(0, 18))
        cbtn_row.columnconfigure(0, weight=1, uniform="cb")
        cbtn_row.columnconfigure(1, weight=1, uniform="cb")
        self.copy_code_btn = RoundedButton(
            cbtn_row, text="Copy code", command=self._copy_code,
            bg=self.CARD, fill=THEME["secondary"],
            hover_fill=THEME["secondary_hover"],
            press_fill=THEME["secondary_press"],
            fg=self.TEXT, font=(FONT_BODY, 10, "bold"),
            radius=9, height=44, padx=16)
        self.copy_code_btn.grid(row=0, column=0, sticky="ew", padx=(0, 8))
        self.regen_btn = RoundedButton(
            cbtn_row, text="Regenerate", command=self._regen,
            bg=self.CARD, fill=THEME["secondary"],
            hover_fill=THEME["secondary_hover"],
            press_fill=THEME["secondary_press"],
            fg=self.TEXT, font=(FONT_BODY, 10, "bold"),
            radius=9, height=44, padx=16)
        self.regen_btn.grid(row=0, column=1, sticky="ew", padx=(8, 0))

        tk.Frame(pc, bg=THEME["border"], height=1).pack(fill="x", pady=(0, 16))

        self.addr_label = tk.Label(
            pc, text="", font=(FONT_MONO, 11), bg=self.CARD, fg=self.TEXT,
            justify="left", anchor="w")
        self.addr_label.pack(fill="x", pady=(0, 16))

        self.copy_connect_btn = RoundedButton(
            pc, text="Copy connect info", command=self._copy_connect_info,
            bg=self.CARD, fill=THEME["secondary"],
            hover_fill=THEME["secondary_hover"],
            press_fill=THEME["secondary_press"],
            fg=self.TEXT, font=(FONT_BODY, 10, "bold"),
            radius=9, height=46, padx=18)
        self.copy_connect_btn.pack(fill="x", pady=(0, 16))

        self.connect_note = tk.Label(
            pc, bg=self.CARD, fg=self.MUTED, font=(FONT_BODY, 9),
            anchor="w", justify="left", wraplength=380,
            text="This app can't dial the AI. The AI connects to this PC "
                 "using an address above and the pairing code.")
        self.connect_note.pack(fill="x")
        pc.bind("<Configure>", lambda e: self.connect_note.configure(
            wraplength=max(200, e.width - 4)))

        # RIGHT COLUMN: Permissions
        right_col = tk.Frame(self.main_grid, bg=self.BG)
        right_col.grid(row=0, column=1, sticky="new")

        tk.Label(right_col, text="Permissions",
                 font=(FONT_DISPLAY, 13, "bold"), bg=self.BG, fg=self.TEXT,
                 anchor="w").pack(anchor="w", pady=(0, 8))

        perm_map = {k: (lbl, desc) for k, lbl, desc in PERM_LABELS}
        for key, lbl, desc in [
            ("files", *perm_map["files"]),
            ("apps", *perm_map["apps"]),
            ("device", *perm_map["device"]),
            ("shell", *perm_map["shell"]),
        ]:
            self._build_perm_row(
                right_col, key, lbl, desc, bg=self.BG,
                title_fg=THEME["danger_text"] if key == "shell" else self.TEXT)
            if key != "shell":
                tk.Frame(right_col, bg=THEME["border"], height=1).pack(fill="x")

        # Sky-blue outlined rounded box: Screen share with AI agent
        self.share_card = RoundedCard(
            right_col, bg=self.BG, fill=self.BG,
            outline=THEME["accent"], border_width=2,
            radius=14, padx=20, pady=16)
        self.share_card.pack(fill="x", pady=(10, 10))
        sc = self.share_card.inner

        tk.Label(sc, text="Screen share with AI agent",
                 font=(FONT_DISPLAY, 11, "bold"), bg=self.BG, fg=self.TEXT,
                 anchor="w").pack(anchor="w", pady=(0, 6))

        self._build_perm_row(sc, "screen_sharing", *perm_map["screen_sharing"],
                             bg=self.BG)
        tk.Frame(sc, bg=THEME["border"], height=1).pack(fill="x")
        self._build_perm_row(sc, "screen_control", *perm_map["screen_control"],
                             bg=self.BG)

        pause_row = tk.Frame(sc, bg=self.BG)
        pause_row.pack(fill="x", pady=(8, 2))
        self.pause_label = tk.Label(
            pause_row, text="Screen sharing: not paused", bg=self.BG,
            fg=self.MUTED, font=(FONT_BODY, 10), anchor="w", justify="left",
            wraplength=300)
        self.pause_label.pack(side="left", fill="x", expand=True, padx=(0, 12))
        self.pause_btn = RoundedButton(
            pause_row, text="Pause screen share",
            command=self._toggle_pause,
            bg=self.BG, fill=THEME["secondary"],
            hover_fill=THEME["secondary_hover"],
            press_fill=THEME["secondary_press"],
            fg=self.TEXT,
            disabled_fill=THEME["disabled_bg"],
            disabled_fg=THEME["disabled_fg"],
            font=(FONT_BODY, 10, "bold"),
            radius=9, height=44, min_width=184, padx=20,
            state="disabled")
        self.pause_btn.pack(side="right")

        # Remote power row below screen-share box
        self._build_perm_row(right_col, "power", *perm_map["power"], bg=self.BG)

        self.folder_label = tk.Label(
            right_col,
            text="Approved folder: %s" % STATE.cfg["approved_folder"],
            font=(FONT_BODY, 9), bg=self.BG, fg=self.MUTED,
            anchor="w", justify="left", wraplength=520)
        self.folder_label.pack(anchor="w", fill="x", pady=(10, 0))
        right_col.bind("<Configure>", lambda e: self.folder_label.configure(
            wraplength=max(260, e.width - 8)))

        # --- BELOW THE FOLD (reachable by scrolling) ---
        extras = tk.Frame(self.content, bg=self.BG, padx=32)
        extras.pack(fill="x", pady=(4, 24))
        tk.Frame(extras, bg=THEME["border"], height=1).pack(fill="x", pady=(4, 20))

        # Start with Windows + bridge auto-on
        auto_card = RoundedCard(extras, bg=self.BG, fill=self.CARD,
                                radius=12, padx=22, pady=14)
        auto_card.pack(fill="x", pady=(0, 14))
        ar = auto_card.inner
        aleft = tk.Frame(ar, bg=self.CARD)
        aleft.pack(side="left", fill="x", expand=True, padx=(0, 16))
        tk.Label(aleft, text="Start with Windows + bridge auto-on",
                 font=(FONT_BODY, 10, "bold"), bg=self.CARD, fg=self.TEXT,
                 anchor="w").pack(anchor="w")
        tk.Label(aleft, text="Reach or control this PC remotely after reboot.",
                 font=(FONT_BODY, 9), bg=self.CARD, fg=self.MUTED,
                 anchor="w").pack(anchor="w", pady=(2, 0))
        self.autostart_var = tk.BooleanVar(
            value=bool(STATE.cfg.get("autostart_bridge", True)))
        self.autostart_pill = TogglePill(
            ar, value=self.autostart_var.get(),
            command=self._autostart_pill_clicked, bg=self.CARD)
        self.autostart_pill.pack(side="right")

        # Activity log card
        log_card = RoundedCard(extras, bg=self.BG, fill=self.CARD,
                               radius=12, padx=22, pady=18)
        log_card.pack(fill="x")
        lc = log_card.inner
        tk.Label(lc, text="Activity log", font=(FONT_DISPLAY, 12, "bold"),
                 bg=self.CARD, fg=self.TEXT, anchor="w").pack(anchor="w", pady=(0, 8))
        log_wrap = tk.Frame(
            lc, bg=THEME["input_bg"],
            highlightbackground=THEME["border"], highlightthickness=1, bd=0)
        log_wrap.pack(fill="both", expand=True)
        self.log_box = tk.Text(
            log_wrap, height=12, wrap="word", font=(FONT_MONO, 9),
            state="disabled", bg=THEME["input_bg"], fg="#e4e4e7",
            insertbackground="#e4e4e7", relief="flat", bd=0,
            highlightthickness=0)
        if self._use_ttk_scroll:
            self.log_scroll = self._ttk.Scrollbar(
                log_wrap, orient="vertical", command=self.log_box.yview,
                style="Dark.Vertical.TScrollbar")
        else:
            self.log_scroll = tk.Scrollbar(
                log_wrap, orient="vertical", command=self.log_box.yview,
                bg="#2b2f38", troughcolor="#17191e", activebackground="#3a3f4a",
                highlightthickness=0, bd=0, relief="flat")
        self.log_box.configure(yscrollcommand=self.log_scroll.set)
        self.log_scroll.pack(side="right", fill="y")
        self.log_box.pack(side="left", fill="both", expand=True)

        self.border = RainbowBorder(self)
        self.bar = ControlBar(self, self)
        self.bar.canvas.tag_bind("label", "<Button-1>",
                                 lambda _e: self.bar.toggle_panel())

        # v0.3.1: auto-start with Windows + bridge auto-on (config-gated)
        if STATE.cfg.get("autostart_bridge", True):
            ok, msg = ensure_windows_autostart(True)
            STATE.log("Windows auto-start %s." % ("registered" if ok
                                                  else "failed: " + msg))
            ok, msg = start_server()
            STATE.log("Bridge auto-started." if ok
                      else "Bridge auto-start failed: " + msg)
        self.sync_from_state()
        self._fit_initial_window(header, danger_wrap)
        self.after(200, self._pump_log)
        STATE.log("Agent opened (v%s). Pairing code ready%s."
                  % (VERSION, "" if STATE.server else "; press Start Bridge"))
        if not IS_WINDOWS:
            STATE.log("WARNING: not running on Windows — control tools disabled.")

    def _build_perm_row(self, parent, key, label, desc, bg=None, title_fg=None):
        bg = bg or self.BG
        title_fg = title_fg or self.TEXT
        row = tk.Frame(parent, bg=bg, pady=10)
        row.pack(fill="x")
        left = tk.Frame(row, bg=bg)
        left.pack(side="left", fill="x", expand=True, padx=(0, 14))
        tk.Label(left, text=label, font=(FONT_BODY, 11, "bold"),
                 bg=bg, fg=title_fg, anchor="w").pack(anchor="w")
        dlbl = tk.Label(left, text=desc, font=(FONT_BODY, 9),
                        bg=bg, fg=self.MUTED, anchor="w", justify="left",
                        wraplength=440)
        dlbl.pack(anchor="w", fill="x", pady=(2, 0))
        left.bind("<Configure>", lambda e, l=dlbl: l.configure(
            wraplength=max(180, e.width - 4)))
        var = tk.BooleanVar(value=STATE.perm(key))
        self.perm_vars[key] = var
        pill = TogglePill(
            row, value=STATE.perm(key),
            command=lambda k=key: self._perm_pill_clicked(k), bg=bg)
        pill.pack(side="right", anchor="center")
        self.perm_pills[key] = pill
        return row

    def _fit_initial_window(self, header, danger_wrap):
        """Size window tightly to header + main two-column area + danger bar,
        clamped to the desktop work area so nothing is clipped at 125% DPI."""
        self.update_idletasks()
        ww, wh = _work_area()
        target_w = min(1160, max(900, ww - 60))
        self.geometry("%dx%d" % (target_w, 720))
        self.update_idletasks()
        self.pair_card.refresh()
        self.share_card.refresh()
        self.update_idletasks()
        header_h = header.winfo_reqheight()
        danger_h = danger_wrap.winfo_reqheight()
        main_h = self.main_grid.winfo_reqheight() + 26
        target_h = min(wh - 48, header_h + main_h + danger_h + 4)
        x = max(0, (ww - target_w) // 2)
        y = max(0, (wh - target_h) // 2)
        self.geometry("%dx%d+%d+%d" % (target_w, target_h, x, y))
        self.update_idletasks()

    # -- scrolling -------------------------------------------------------
    def _on_content_configure(self, _e=None):
        self.scroll_canvas.configure(scrollregion=self.scroll_canvas.bbox("all"))

    def _on_canvas_configure(self, e):
        self.scroll_canvas.itemconfigure(self._content_win, width=e.width)

    def _on_mousewheel(self, e):
        try:
            w = e.widget
            if isinstance(w, tk.Text):
                return
            self.scroll_canvas.yview_scroll(int(-1 * (e.delta / 120)), "units")
        except Exception:
            pass

    # -- helpers ---------------------------------------------------------
    def after(self, ms, func):
        return super().after(ms, func)

    def show_dashboard(self):
        self.deiconify()
        self.lift()
        self.focus_force()

    def _pump_log(self):
        try:
            while True:
                line = STATE.log_queue.get_nowait()
                self.log_box.configure(state="normal")
                self.log_box.insert("end", line + "\n")
                self.log_box.see("end")
                self.log_box.configure(state="disabled")
        except queue.Empty:
            pass
        self.after(250, self._pump_log)

    def _regen(self):
        with STATE.lock:
            STATE.cfg["pairing_code"] = new_pairing_code()
            save_config(STATE.cfg)
        STATE.log("Pairing code regenerated.")
        self.sync_from_state()

    def _copy_code(self):
        self.clipboard_clear()
        self.clipboard_append(STATE.cfg["pairing_code"])
        self.update()

    def _copy_connect_info(self):
        self.clipboard_clear()
        self.clipboard_append(connect_info_text())
        self.update()
        STATE.log("Connect info copied to clipboard.")

    def _toggle_server(self):
        if STATE.server:
            stop_server()
        else:
            ok, msg = start_server()
            if not ok:
                messagebox.showerror(APP_NAME, "Server start failed: " + msg)
        self.sync_from_state()

    def _toggle_pause(self):
        if not STATE.perm("screen_sharing") and not STATE.sharing_paused:
            return
        set_sharing_paused(not STATE.sharing_paused, source="dashboard button")

    def _autostart_pill_clicked(self):
        self.autostart_var.set(not self.autostart_var.get())
        self._autostart_changed()

    def _autostart_changed(self):
        value = bool(self.autostart_var.get())
        self.autostart_pill.set_value(value)
        with STATE.lock:
            STATE.cfg["autostart_bridge"] = value
            save_config(STATE.cfg)
        ok, msg = ensure_windows_autostart(value)
        STATE.log("Auto-start %s (%s)." % ("ON" if value else "OFF",
                                          "ok" if ok else msg))

    def _perm_pill_clicked(self, key):
        current = STATE.perm(key)
        if key == "power" and not current:
            # NEVER enable Remote power before user explicitly confirms.
            self._confirm_remote_power()
            return
        self.perm_vars[key].set(not current)
        self._perm_changed(key)

    def _confirm_remote_power(self):
        """Modal warning popup centred on the dashboard before enabling Remote power."""
        if self._power_dialog is not None and self._power_dialog.winfo_exists():
            self._power_dialog.lift()
            return
        dlg = tk.Toplevel(self)
        self._power_dialog = dlg
        dlg.title("Remote power warning")
        _apply_window_icon(dlg)
        dlg.configure(bg=self.BG)
        dlg.resizable(False, False)
        dlg.transient(self)

        card = RoundedCard(dlg, bg=self.BG, fill=self.CARD,
                           outline=THEME["danger_outline"], border_width=1,
                           radius=14, padx=26, pady=22)
        card.pack(padx=16, pady=16, fill="both", expand=True)
        ci = card.inner

        tk.Label(
            ci, text="Remote power is not needed for normal use",
            font=(FONT_DISPLAY, 13, "bold"), bg=self.CARD,
            fg=THEME["danger_text"], anchor="w", justify="left",
            wraplength=420).pack(anchor="w", pady=(0, 10))
        tk.Label(
            ci,
            text="There is no need to enable this feature. It lets the "
                 "connected AI shut down this PC, or cancel a shutdown. "
                 "Most users never need this — keep it Off unless you "
                 "specifically want remote shutdown.",
            font=(FONT_BODY, 10), bg=self.CARD, fg=self.TEXT,
            anchor="w", justify="left", wraplength=420).pack(anchor="w", pady=(0, 20))

        brow = tk.Frame(ci, bg=self.CARD)
        brow.pack(fill="x")

        def close_keep_off():
            try:
                dlg.grab_release()
            except Exception:
                pass
            dlg.destroy()
            self._power_dialog = None
            self.sync_from_state()

        def enable_anyway():
            try:
                dlg.grab_release()
            except Exception:
                pass
            dlg.destroy()
            self._power_dialog = None
            self.perm_vars["power"].set(True)
            self._perm_changed("power")

        keep_btn = RoundedButton(
            brow, text="Keep Off", command=close_keep_off,
            bg=self.CARD, fill=THEME["accent"],
            hover_fill=THEME["accent_hover"], press_fill=THEME["accent_press"],
            fg=THEME["accent_ink"], font=(FONT_BODY, 10, "bold"),
            radius=9, height=42, min_width=130, padx=20)
        keep_btn.pack(side="right", padx=(10, 0))

        enable_btn = RoundedButton(
            brow, text="Enable anyway", command=enable_anyway,
            bg=self.CARD, fill=THEME["danger_bg"],
            hover_fill=THEME["danger_outline_hover"],
            press_fill=THEME["danger_outline_press"],
            fg=THEME["danger_outline_fg"],
            outline=THEME["danger_outline"], outline_width=1,
            font=(FONT_BODY, 10, "bold"),
            radius=9, height=42, min_width=150, padx=20)
        enable_btn.pack(side="right")

        dlg.bind("<Escape>", lambda _e: close_keep_off())
        dlg.bind("<Return>", lambda _e: close_keep_off())
        dlg.protocol("WM_DELETE_WINDOW", close_keep_off)

        # Centre popup on the dashboard (clamped to work area)
        dlg.update_idletasks()
        card.refresh()
        dlg.update_idletasks()
        dw = max(532, ci.winfo_reqwidth() + 52 + 32)
        dh = max(280, ci.winfo_reqheight() + 44 + 32)
        ww, wh = _work_area()
        dx = self.winfo_rootx() + (self.winfo_width() - dw) // 2
        dy = self.winfo_rooty() + (self.winfo_height() - dh) // 2
        dx = max(10, min(dx, ww - dw - 10))
        dy = max(10, min(dy, wh - dh - 10))
        dlg.geometry("%dx%d+%d+%d" % (dw, dh, dx, dy))
        dlg.grab_set()
        keep_btn.focus_set()

    def _perm_changed(self, key):
        value = self.perm_vars[key].get()
        STATE.set_perm(key, value)
        STATE.log("Permission %s -> %s" % (key, "ON" if value else "OFF"))
        if key == "screen_sharing":
            if value:
                start_sharing_if_needed()
            elif STATE.sharing_paused:
                STATE.sharing_paused = False
        self.sync_from_state()

    def set_border_visible(self, visible):
        # called from server threads during screenshot capture
        self.after(0, lambda: self.border.set_visible(visible))

    def refresh_overlays(self):
        active = STATE.perm("screen_control") or STATE.perm("screen_sharing")
        self.after(0, lambda: (self.border.set_visible(active),
                               self.bar.set_visible(active)))

    def sync_from_state(self):
        self.code_label.set_code(STATE.cfg["pairing_code"])
        for key, var in self.perm_vars.items():
            val = STATE.perm(key)
            var.set(val)
            if key in self.perm_pills:
                self.perm_pills[key].set_value(val)
        if hasattr(self, "autostart_pill"):
            self.autostart_var.set(bool(STATE.cfg.get("autostart_bridge", True)))
            self.autostart_pill.set_value(self.autostart_var.get())
        ips = local_ips()
        self.addr_label.configure(
            text="\n".join("http://%s:%d" % (ip, STATE.cfg["port"])
                           for ip in ips) or "no LAN/Tailscale IP found")
        if hasattr(self, "pair_card"):
            self.after_idle(self.pair_card.refresh)
        if hasattr(self, "share_card"):
            self.after_idle(self.share_card.refresh)
        sharing_on = STATE.perm("screen_sharing")
        if STATE.sharing_paused:
            self.pause_btn.set_config(
                text="Resume screen share", state="normal",
                fill=THEME["accent"], hover_fill=THEME["accent_hover"],
                press_fill=THEME["accent_press"], fg=THEME["accent_ink"])
            self.pause_label.configure(
                text="PAUSED — AI cannot see the screen",
                fg=THEME["danger_text"], font=(FONT_BODY, 10, "bold"))
            self.bar._set_status("PAUSED — screen hidden")
        elif sharing_on:
            self.pause_btn.set_config(
                text="Pause screen share", state="normal",
                fill=THEME["secondary"], hover_fill=THEME["secondary_hover"],
                press_fill=THEME["secondary_press"], fg=self.TEXT)
            self.pause_label.configure(
                text="Screen sharing: not paused",
                fg=self.MUTED, font=(FONT_BODY, 10))
            if self.bar.status_text.startswith("PAUSED"):
                self.bar._set_status("Control computer")
        else:
            self.pause_btn.set_config(
                text="Pause screen share", state="disabled",
                fill=THEME["secondary"], fg=self.TEXT)
            self.pause_label.configure(
                text="Screen sharing: not paused",
                fg=self.MUTED, font=(FONT_BODY, 10))
            if self.bar.status_text.startswith("PAUSED"):
                self.bar._set_status("Control computer")
        if STATE.server:
            self.status.configure(text="● Bridge active", fg=THEME["ok"])
            self.start_btn.set_config(
                text="Stop Bridge",
                fill=THEME["secondary"], hover_fill=THEME["secondary_hover"],
                press_fill=THEME["secondary_press"], fg=self.TEXT)
        else:
            self.status.configure(text="● Bridge stopped", fg=THEME["danger_text"])
            self.start_btn.set_config(
                text="Start Bridge",
                fill=THEME["accent"], hover_fill=THEME["accent_hover"],
                press_fill=THEME["accent_press"], fg=THEME["accent_ink"])
        self.bar.sync_panel()
        self.refresh_overlays()



def main():
    if tk is None:
        print("tkinter not available. Install Python from python.org "
              "(tick 'Add python.exe to PATH').")
        return 1
    _approved_folder()
    threading.Thread(target=_killswitch_hotkey_thread, daemon=True).start()
    app = Dashboard()
    app.mainloop()
    return 0


if __name__ == "__main__":
    sys.exit(main())
