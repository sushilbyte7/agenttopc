#!/usr/bin/env python3
"""
Muse Connect - DESKTOP AGENT for Windows (v1.0.0)

Same protocol as the Android prototype (~/workspace/universal-bridge):
  - HTTP server on port 8765
  - X-Bridge-Token: <pairing code> auth (401 wrong/missing)
  - Permission toggles enforced server-side (403 when off)
  - GET  /tools       -> tool discovery
  - POST /tools/call  -> {"name": "screen.tap", "arguments": {"x":0.5,"y":0.5}}
  - GET  /stream      -> MJPEG live screen stream (Screen Sharing toggle)

Plus desktop-only tools: screen.type, screen.key.

UI: dashboard window + floating pill "Control computer" bar (mic + stop)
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
import urllib.error
import urllib.request
import webbrowser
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
    from tkinter import messagebox, scrolledtext
except Exception:  # headless compile check
    tk = None

IS_WINDOWS = os.name == "nt"
APP_NAME = "Muse Connect"
VERSION = "1.0.0"
DEFAULT_PORT = 8765

# --------------------------------------------------------------------------
# Config (stored next to the script / exe; contains pairing code + API key)
# --------------------------------------------------------------------------

def app_dir():
    if getattr(sys, "frozen", False):  # PyInstaller exe
        return os.path.dirname(sys.executable)
    return os.path.dirname(os.path.abspath(__file__))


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
        "power": True,             # device.shutdown (pairing code still required)
        "shell": False,            # shell.exec: DANGEROUS, default OFF (v1.0)
    },
    # v0.3.1: start with Windows + bridge auto-on, so the PC can be reached
    # (and shut down) remotely even after a reboot / when nobody is at it.
    # Dashboard checkbox turns this off (removes the Run-key entry).
    "autostart_bridge": True,
    "gemini_api_key": "",
    "gemini_model": "gemini-2.0-flash",
}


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
        with open(CONFIG_PATH, "w", encoding="utf-8") as f:
            json.dump(cfg, f, indent=2)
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
        self.voice_status = None      # cached voice_status() dict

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
            f.write("Muse Connect approved folder.\n"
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
                        "/c", "Muse Connect: remote shutdown requested"],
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



KILLSWITCH_HOTKEY = "Ctrl+Alt+Shift+K"


def killswitch(source="hotkey"):
    """Kill switch: screen sharing/control OFF, server stopped, and the app
    process exits completely - nothing keeps running in the background.
    Triggered by the global hotkey Ctrl+Alt+Shift+K or the dashboard button.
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
    """Global hotkey Ctrl+Alt+Shift+K via RegisterHotKey (Windows only).
    Works even when the dashboard is minimized or another app has focus."""
    if not IS_WINDOWS:
        return
    try:
        MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_NOREPEAT = 0x0001, 0x0002, 0x0004, 0x4000
        VK_K = 0x4B
        WM_HOTKEY = 0x0312
        if not user32.RegisterHotKey(None, 1,
                                     MOD_CONTROL | MOD_ALT | MOD_SHIFT | MOD_NOREPEAT,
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


# --------------------------------------------------------------------------
# Chat in the control bar (honest implementation)
# --------------------------------------------------------------------------
# The bar CANNOT embed Muse. Two honest options:
#  (a) Paste a FREE Gemini API key (aistudio.google.com) in the dashboard:
#      the bar chats with Gemini and Gemini can call the bridge tools.
#  (b) No key: the panel says so plainly and offers "Open Muse"
#      (opens muse.ai in the browser) - Muse then controls this PC
#      through the bridge/MCP wrapper like it controls the phone.

GEMINI_TOOLS = [
    {"name": "device_info", "description": "PC hostname, Windows version, RAM, screen size.",
     "parameters": {"type": "OBJECT", "properties": {}}},
    {"name": "screen_size", "description": "Screen width/height pixels.",
     "parameters": {"type": "OBJECT", "properties": {}}},
    {"name": "screen_screenshot", "description": "Take a screenshot and SEE the screen. Call this before clicking.",
     "parameters": {"type": "OBJECT", "properties": {}}},
    {"name": "screen_tap", "description": "Mouse click at normalized x,y (0.0-1.0).",
     "parameters": {"type": "OBJECT", "properties": {
         "x": {"type": "NUMBER"}, "y": {"type": "NUMBER"}},
         "required": ["x", "y"]}},
    {"name": "screen_cursor_move", "description": "Move mouse to normalized x,y.",
     "parameters": {"type": "OBJECT", "properties": {
         "x": {"type": "NUMBER"}, "y": {"type": "NUMBER"}},
         "required": ["x", "y"]}},
    {"name": "screen_swipe", "description": "Mouse drag from x1,y1 to x2,y2 (normalized).",
     "parameters": {"type": "OBJECT", "properties": {
         "x1": {"type": "NUMBER"}, "y1": {"type": "NUMBER"},
         "x2": {"type": "NUMBER"}, "y2": {"type": "NUMBER"}},
         "required": ["x1", "y1", "x2", "y2"]}},
    {"name": "screen_type", "description": "Type text with keyboard.",
     "parameters": {"type": "OBJECT", "properties": {
         "text": {"type": "STRING"}}, "required": ["text"]}},
    {"name": "screen_click", "description": "Atomic move+settle+click at normalized x,y. Prefer over screen_tap.",
     "parameters": {"type": "OBJECT", "properties": {
         "x": {"type": "NUMBER"}, "y": {"type": "NUMBER"}},
         "required": ["x", "y"]}},
    {"name": "screen_type_fast", "description": "Paste text instantly via clipboard (exact, long text). Prefer over screen_type.",
     "parameters": {"type": "OBJECT", "properties": {
         "text": {"type": "STRING"}}, "required": ["text"]}},
    {"name": "screen_key", "description": "Press key/combo e.g. enter, esc, ctrl+c, alt+tab, win+d.",
     "parameters": {"type": "OBJECT", "properties": {
         "key": {"type": "STRING"}}, "required": ["key"]}},
    {"name": "apps_list", "description": "List installed apps (Start Menu).",
     "parameters": {"type": "OBJECT", "properties": {}}},
    {"name": "apps_open", "description": "Open an app by name.",
     "parameters": {"type": "OBJECT", "properties": {
         "name": {"type": "STRING"}}, "required": ["name"]}},
    {"name": "files_list", "description": "List approved-folder files.",
     "parameters": {"type": "OBJECT", "properties": {}}},
    {"name": "files_read", "description": "Read a file from approved folder.",
     "parameters": {"type": "OBJECT", "properties": {
         "name": {"type": "STRING"}}, "required": ["name"]}},
]


def gemini_chat(user_text, history, on_status):
    """history: list of Gemini 'contents'. Returns reply text. May call tools."""
    key = STATE.cfg.get("gemini_api_key", "").strip()
    if not key:
        raise RuntimeError("No Gemini API key saved.")
    model = STATE.cfg.get("gemini_model", "gemini-2.0-flash")
    url = ("https://generativelanguage.googleapis.com/v1beta/models/%s"
           ":generateContent?key=%s" % (model, key))
    history.append({"role": "user", "parts": [{"text": user_text}]})
    system = ("You are the assistant inside Muse Connect on the user's "
              "Windows PC. You can see the screen (screen_screenshot) and "
              "control mouse/keyboard with tools. Coordinates are normalized "
              "0.0-1.0. Always screenshot before clicking. Never do banking, "
              "password, purchase, send-message or delete actions unless the "
              "user explicitly asked in this chat. Reply in the user's "
              "language. Be brief.")
    for _round in range(8):
        body = {
            "systemInstruction": {"parts": [{"text": system}]},
            "contents": history,
            "tools": [{"functionDeclarations": GEMINI_TOOLS}],
        }
        req = urllib.request.Request(
            url, data=json.dumps(body).encode(),
            headers={"Content-Type": "application/json"}, method="POST")
        try:
            with urllib.request.urlopen(req, timeout=60) as resp:
                data = json.load(resp)
        except urllib.error.HTTPError as e:
            raise RuntimeError("Gemini API error %s: %s"
                               % (e.code, e.read().decode(errors="replace")[:300]))
        try:
            parts = data["candidates"][0]["content"]["parts"]
        except Exception:
            raise RuntimeError("Unexpected Gemini reply: %s" % json.dumps(data)[:300])
        history.append({"role": "model", "parts": parts})
        calls = [p["functionCall"] for p in parts if "functionCall" in p]
        if not calls:
            return "".join(p.get("text", "") for p in parts).strip() or "(no reply)"
        response_parts = []
        for call in calls:
            bridge_name = call["name"].replace("_", ".", 1)
            args = call.get("args") or {}
            on_status("Tool: %s" % bridge_name)
            STATE.log("Bar chat tool call: %s %s" % (bridge_name, json.dumps(args)[:160]))
            try:
                result = call_tool(bridge_name, args)
                if bridge_name == "screen.screenshot":
                    # give the model the image as inline data
                    response_parts.append({"functionResponse": {
                        "name": call["name"],
                        "response": {"width": result["width"],
                                     "height": result["height"]}}})
                    history.append({"role": "user", "parts": [
                        {"functionResponse": response_parts[-1]["functionResponse"]},
                        {"inlineData": {"mimeType": "image/" + result["format"],
                                        "data": result["base64"]}}]})
                    response_parts.pop()
                    continue
                response_parts.append({"functionResponse": {
                    "name": call["name"], "response": {"result": result}}})
            except Exception as e:
                response_parts.append({"functionResponse": {
                    "name": call["name"], "response": {"error": str(e)}}})
        if response_parts:
            history.append({"role": "user", "parts": response_parts})
    return "Stopped after too many tool steps. Take a screenshot and try again."


def voice_status(refresh=False):
    """Check Windows speech recognition availability. Cached in STATE.
    Returns dict: {available: bool, recognizers: [cultures], message: str}"""
    if STATE.voice_status is not None and not refresh:
        return STATE.voice_status
    if not IS_WINDOWS:
        result = {"available": False, "recognizers": [],
                  "message": "Voice needs Windows."}
        STATE.voice_status = result
        return result
    ps = (
        "try { Add-Type -AssemblyName System.Speech -ErrorAction Stop } "
        "catch { Write-Output 'ERR:no-speech-assembly'; exit }; "
        "$recs = [System.Speech.Recognition.SpeechRecognitionEngine]::InstalledRecognizers(); "
        "if (-not $recs -or $recs.Count -eq 0) { Write-Output 'ERR:no-recognizer'; exit }; "
        "$cultures = ($recs | ForEach-Object { $_.Culture.Name }) -join ','; "
        "try { $r = New-Object System.Speech.Recognition.SpeechRecognitionEngine($recs[0]); "
        "$r.SetInputToDefaultAudioDevice(); $r.Dispose() } "
        "catch { Write-Output ('ERR:no-mic|' + $cultures); exit }; "
        "Write-Output ('OK|' + $cultures)"
    )
    try:
        out = subprocess.run(["powershell", "-NoProfile", "-Command", ps],
                             capture_output=True, text=True, timeout=30)
        line = (out.stdout or "").strip().splitlines()
        line = line[-1].strip() if line else ""
    except Exception as e:
        line = "ERR:check-failed"
        STATE.log("Voice check failed: %s" % e)
    if line.startswith("OK|"):
        cultures = [c for c in line[3:].split(",") if c]
        result = {"available": True, "recognizers": cultures,
                  "message": "Voice ready (%s). Press the mic and speak."
                             % ", ".join(cultures)}
    elif line.startswith("ERR:no-recognizer"):
        result = {"available": False, "recognizers": [],
                  "message": "Speech recognition pack not found. Fix: Windows "
                             "Settings > Time & Language > Speech > install "
                             "English recognition, then restart the agent."}
    elif line.startswith("ERR:no-mic"):
        cultures = [c for c in line.split("|", 1)[-1].split(",") if c]
        result = {"available": False, "recognizers": cultures,
                  "message": "Microphone not found. Fix: connect a mic, allow desktop "
                             "apps in Windows Settings > Privacy > Microphone, "
                             "then press Test voice."}
    else:
        result = {"available": False, "recognizers": [],
                  "message": "Voice check failed (%s). PowerShell/System.Speech may "
                             "be unavailable; type instead or check Windows "
                             "speech settings." % line}
    STATE.voice_status = result
    STATE.log("Voice status: %s" % result["message"])
    return result


class VoiceCancelled(Exception):
    pass


def dictate_once(timeout_s=12, proc_holder=None):
    """Windows built-in speech recognition (System.Speech) one-shot dictation.
    Picks an English recognizer when available. Cancellable: if proc_holder
    (dict) is given, the PowerShell process is stored in proc_holder['proc']
    so the UI can terminate it (push-to-talk toggle off).
    Returns text or raises RuntimeError with fix steps / VoiceCancelled."""
    if not IS_WINDOWS:
        raise RuntimeError("Voice input needs Windows.")
    status = voice_status()
    if not status["available"]:
        raise RuntimeError(status["message"])
    ps = (
        "Add-Type -AssemblyName System.Speech; "
        "$recs = [System.Speech.Recognition.SpeechRecognitionEngine]::InstalledRecognizers(); "
        "$pick = $recs | Where-Object { $_.Culture.Name -like 'en-*' } | Select-Object -First 1; "
        "if (-not $pick) { $pick = $recs[0] }; "
        "$r = New-Object System.Speech.Recognition.SpeechRecognitionEngine($pick); "
        "try { $r.SetInputToDefaultAudioDevice() } "
        "catch { Write-Output 'ERR:no-mic'; exit }; "
        "$r.LoadGrammar((New-Object System.Speech.Recognition.DictationGrammar)); "
        "$r.InitialSilenceTimeout = [TimeSpan]::FromSeconds(%d); "
        "$r.BabbleTimeout = [TimeSpan]::FromSeconds(%d); "
        "$r.EndSilenceTimeout = [TimeSpan]::FromSeconds(1.2); "
        "$res = $r.Recognize([TimeSpan]::FromSeconds(%d)); "
        "if ($res -and $res.Text) { Write-Output ('OK:' + $res.Text) } "
        "else { Write-Output 'ERR:no-speech' }"
        % (timeout_s, timeout_s, timeout_s + 3)
    )
    try:
        proc = subprocess.Popen(
            ["powershell", "-NoProfile", "-Command", ps],
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    except Exception as e:
        raise RuntimeError("Speech recognition could not start: %s" % e)
    if proc_holder is not None:
        proc_holder["proc"] = proc
    try:
        out, _err = proc.communicate(timeout=timeout_s + 20)
    except subprocess.TimeoutExpired:
        proc.kill()
        raise RuntimeError("Voice timeout - check the mic and speak again.")
    if proc_holder is not None and proc_holder.get("cancelled"):
        raise VoiceCancelled()
    lines = [ln.strip() for ln in (out or "").splitlines() if ln.strip()]
    line = lines[-1] if lines else ""
    if line.startswith("OK:"):
        return line[3:].strip()
    if line == "ERR:no-mic":
        STATE.voice_status = None
        raise RuntimeError(voice_status()["message"])
    raise RuntimeError(
        "Nothing heard. Speak clear English near the mic "
        "(for example: 'open notepad'), or type instead. "
        "Windows speech pack: Settings > Time & Language > Speech.")


# --- local voice commands (no API key needed, executed directly) -----------

_KEY_WORDS = {
    "enter": "enter", "return": "enter", "escape": "esc", "esc": "esc",
    "tab": "tab", "space": "space", "backspace": "backspace",
    "delete": "delete", "home": "home", "end": "end",
    "up": "up", "down": "down", "left": "left", "right": "right",
    "page up": "pageup", "page down": "pagedown",
}


def parse_voice_command(text):
    """Parse a local voice command. Returns (kind, payload, description)
    or None. kind is a bridge tool name, '__stop__' or '__screenshot__'."""
    raw = (text or "").strip()
    low = raw.lower().strip(" .!?")
    if not low:
        return None
    if low in ("stop", "emergency stop", "disconnect", "stop control",
               ):
        return ("__stop__", None, "Emergency disconnect")
    if low in ("screenshot", "take screenshot", "take a screenshot",
               "screen shot", "capture screen"):
        return ("__screenshot__", None, "Saving screenshot")
    if low in ("show desktop", "go home", ):
        return ("screen.home", {}, "Showing desktop (Win+D)")
    if low in ("go back", "back"):
        return ("screen.back", {}, "Back (Alt+Left)")
    if low in ("scroll down", ):
        return ("screen.swipe", {"x1": 0.5, "y1": 0.7, "x2": 0.5, "y2": 0.3,
                                  "durationMs": 350}, "Scroll down")
    if low in ("scroll up", ):
        return ("screen.swipe", {"x1": 0.5, "y1": 0.3, "x2": 0.5, "y2": 0.7,
                                  "durationMs": 350}, "Scroll up")
    for verb in ("open ", "launch ", "start ", "run ", ):
        if low.startswith(verb) and len(raw) > len(verb):
            app = raw[len(verb):].strip(" .")
            if app:
                return ("apps.open", {"name": app}, "Opening %s" % app)
    for verb in ("type ", "write ", ):
        if low.startswith(verb) and len(raw) > len(verb):
            txt = raw[len(verb):]
            return ("screen.type", {"text": txt}, "Typing: %s" % txt[:60])
    if low.startswith("press "):
        rest = low[len("press "):].strip()
        # combos: "control c", "alt tab", "windows d"
        parts = rest.replace("control", "ctrl").replace("windows", "win").split()
        if len(parts) == 2 and parts[0] in ("ctrl", "alt", "win", "shift"):
            key = parts[0] + "+" + _KEY_WORDS.get(parts[1], parts[1])
            return ("screen.key", {"key": key}, "Press %s" % key)
        if rest in _KEY_WORDS:
            return ("screen.key", {"key": _KEY_WORDS[rest]},
                    "Press %s" % _KEY_WORDS[rest])
        if len(rest) == 1:
            return ("screen.key", {"key": rest}, "Press %s" % rest)
    return None


def run_voice_command(cmd):
    """Execute a parsed local voice command. Returns a status message."""
    kind, payload, desc = cmd
    STATE.log("Voice command: %s (%s)" % (desc, kind))
    if kind == "__stop__":
        emergency_disconnect(source="voice command")
        return "Emergency disconnect done. Everything is off and the pairing code was regenerated."
    if kind == "__screenshot__":
        if not STATE.perm("screen_control"):
            raise PermissionError("Screen Control is OFF - turn it ON in the dashboard.")
        ui = STATE.ui
        if ui:
            ui.set_border_visible(False)
            time.sleep(0.12)
        try:
            data, fmt, w, h = capture_screen(1280)
        finally:
            if ui:
                ui.refresh_overlays()
        folder = _approved_folder()
        name = "voice-screenshot-%s.%s" % (time.strftime("%Y%m%d-%H%M%S"),
                                           "jpg" if fmt == "jpeg" else "png")
        path = os.path.join(folder, name)
        with open(path, "wb") as f:
            f.write(data)
        return "Screenshot saved: %s" % path
    result = call_tool(kind, payload)
    return "%s - done. %s" % (desc, json.dumps(result)[:120])


def connect_info_text():
    """Text Muse needs to connect IN to this agent."""
    port = STATE.cfg.get("port", DEFAULT_PORT)
    lines = ["Connect to Muse Connect (PC):",
             "Pairing code: %s" % STATE.cfg["pairing_code"]]
    for ip in local_ips():
        lines.append("http://%s:%d" % (ip, port))
    lines.append("Header: X-Bridge-Token: <pairing code>")
    return "\n".join(lines)



# --------------------------------------------------------------------------
# UI: dashboard + pill control bar + rainbow border
# --------------------------------------------------------------------------

PERM_LABELS = [
    ("files", "File Access", "files.list / read / write / mkdir (approved folder only)"),
    ("apps", "App Launch", "apps.list / apps.open"),
    ("device", "Device Info", "device.info"),
    ("screen_control", "Screen Control", "mouse, keyboard, screenshot (default OFF)"),
    ("screen_sharing", "Screen Sharing", "live stream /stream + screen.frame (default OFF)"),
    ("power", "Remote Power", "device.shutdown / shutdown_cancel (pairing code required)"),
    ("shell", "Shell Commands (DANGEROUS)", "shell.exec runs commands on this PC - default OFF, enable only if you trust the AI client"),
]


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
        user32.SetLayeredWindowAttributes(hwnd, KEY_COLORREF, 255,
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
    """Floating pill bar: light-blue rounded bar, status label, mic button
    (push-to-talk toggle), black circular stop button. Click label ->
    chat panel. Draggable. Always on top, shown without activation."""

    W, H = 408, 58
    PANEL_H = 348
    # v1.0 dark modern theme (tkinter stdlib only; overlay/DPI logic unchanged)
    PILL = "#111827"        # near-black slate
    PILL_DARK = "#38bdf8"   # sky accent border
    PILL_PAUSED = "#f59e0b" # amber border while sharing is paused
    INK = "#f8fafc"         # near-white text on the dark pill
    PANEL_BG = "#0f172a"
    PANEL_CARD = "#1e293b"
    PANEL_MUTED = "#94a3b8"

    def __init__(self, root, dashboard):
        self.root = root
        self.dashboard = dashboard
        self.chat_history = []
        self.expanded = False
        self._drag = None
        self.listening = False
        self.voice_holder = {}
        self.last_transcript = ""
        self.status_text = "Control computer"

        w, _h = screen_size()
        self.win = tk.Toplevel(root)
        self.win.overrideredirect(True)
        self.win.attributes("-topmost", True)
        self.win.configure(bg="#010203")
        try:
            self.win.attributes("-transparentcolor", "#010203")
        except Exception:
            pass
        self.win.geometry("%dx%d+%d+%d" % (self.W, self.H, (w - self.W) // 2, 14))

        self.canvas = tk.Canvas(self.win, width=self.W, height=self.H,
                                bg="#010203", highlightthickness=0, bd=0)
        self.canvas.pack()
        self._draw_pill()
        self.canvas.bind("<Button-1>", self._on_click)
        self.canvas.bind("<B1-Motion>", self._on_drag)

        # --- expandable chat panel ---
        self.panel = tk.Frame(self.win, bg=self.PANEL_BG, bd=1, relief="solid")
        self.panel_status = tk.Label(
            self.panel, text="Ready", anchor="w", bg=self.PANEL_CARD, fg=self.INK,
            font=("Segoe UI", 9, "bold"), padx=8, pady=4)
        self.panel_status.pack(fill="x")
        self.chat_out = scrolledtext.ScrolledText(
            self.panel, width=46, height=9, wrap="word",
            font=("Segoe UI", 9), state="disabled", bg="#020617", fg="#e2e8f0",
            insertbackground="#e2e8f0")
        self.chat_out.pack(padx=6, pady=6, fill="both", expand=True)
        row = tk.Frame(self.panel, bg=self.PANEL_BG)
        row.pack(fill="x", padx=6)
        self.chat_in = tk.Entry(row, font=("Segoe UI", 10), bg="#020617",
                                fg="#e2e8f0", insertbackground="#e2e8f0",
                                relief="flat")
        self.chat_in.pack(side="left", fill="x", expand=True)
        self.chat_in.bind("<Return>", lambda _e: self._send_chat())
        tk.Button(row, text="Send", command=self._send_chat,
                  bg="#1f7ac0", fg="white", relief="flat", padx=10).pack(
                      side="left", padx=4)
        row2 = tk.Frame(self.panel, bg=self.PANEL_BG)
        row2.pack(fill="x", padx=6, pady=6)
        tk.Button(row2, text="🎤 Voice", command=self._voice, fg="#e2e8f0",
                  relief="flat", bg="#1e3a5f", padx=8).pack(side="left")
        tk.Button(row2, text="Send to Muse", command=self._send_to_claude,
                  fg="#e2e8f0", relief="flat", bg="#1e3a5f", padx=8).pack(
                      side="left", padx=4)
        tk.Button(row2, text="Copy connect info",
                  command=self._copy_connect_info, fg="#e2e8f0",
                  relief="flat", bg="#1e3a5f", padx=8).pack(side="left")
        tk.Label(self.panel, bg=self.PANEL_BG, fg=self.PANEL_MUTED,
                 font=("Segoe UI", 8),
                 anchor="w", justify="left", padx=8,
                 text="Voice commands (no key needed): 'open notepad', "
                      "'type hello', 'press enter', 'screenshot', 'stop'.\n"
                      "Muse is not embedded in this bar - Muse connects "
                      "to this PC (IP + code: Copy connect info).").pack(
                          fill="x", pady=(0, 6))
        self.win.withdraw()
        self._chat_note()

    # -- drawing ---------------------------------------------------------
    def _draw_pill(self):
        c = self.canvas
        c.delete("all")
        r = self.H // 2
        border = self.PILL_PAUSED if STATE.sharing_paused else self.PILL_DARK
        c.create_oval(2, 2, self.H - 2, self.H - 2, fill=self.PILL,
                      outline=border, width=2)
        c.create_oval(self.W - self.H + 2, 2, self.W - 2, self.H - 2,
                      fill=self.PILL, outline=border, width=2)
        c.create_rectangle(r, 2, self.W - r, self.H - 2, fill=self.PILL, outline="")
        c.create_line(r, 2, self.W - r, 2, fill=border, width=2)
        c.create_line(r, self.H - 2, self.W - r, self.H - 2,
                      fill=border, width=2)
        # live dot
        dot = ("#e53935" if self.listening
               else "#ef6c00" if STATE.sharing_paused else "#0a7d2c")
        c.create_oval(20, r - 5, 30, r + 5, fill=dot, outline="")
        c.create_text(38, r, text=self.status_text, anchor="w",
                      font=("Segoe UI", 12, "bold"), fill=self.INK, tags="label")
        # mic button
        mx = self.W - 94
        mic_bg = "#7f1d1d" if self.listening else "#1e293b"
        c.create_oval(mx - 18, r - 18, mx + 18, r + 18, fill=mic_bg,
                      outline="#ef4444" if self.listening else "#475569",
                      width=2, tags="mic")
        c.create_oval(mx - 5, r - 12, mx + 5, r + 3, fill=self.INK,
                      outline="", tags="mic")
        c.create_arc(mx - 9, r - 6, mx + 9, r + 11, start=180, extent=180,
                     style="arc", width=2, outline=self.INK, tags="mic")
        c.create_line(mx, r + 11, mx, r + 15, width=2, fill=self.INK, tags="mic")
        # black circular stop button
        sx = self.W - 36
        c.create_oval(sx - 19, r - 19, sx + 19, r + 19, fill="black",
                      outline="#f8fafc", width=2, tags="stop")
        c.create_rectangle(sx - 6, r - 6, sx + 6, r + 6, fill="white",
                           outline="", tags="stop")

    def _set_status(self, text):
        self.status_text = text[:34]
        self.panel_status.configure(text=text)
        self._draw_pill()

    # -- interaction -----------------------------------------------------
    def _on_click(self, event):
        x = event.x
        if x >= self.W - 60:                    # stop button
            emergency_disconnect(source="control bar stop button")
            return
        if self.W - 120 <= x < self.W - 68:     # mic button
            self._voice()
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
            self.panel.pack(fill="both", expand=True)
            self.win.geometry("%dx%d" % (self.W, self.H + self.PANEL_H))
            # chat needs keyboard focus: allow activation while open
            _set_exstyle(self.win, remove=WS_EX_NOACTIVATE)
            self.win.focus_force()
            self.chat_in.focus_set()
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

    # -- chat ------------------------------------------------------------
    def _chat_note(self):
        if STATE.cfg.get("gemini_api_key", "").strip():
            self._chat_print("Assistant ready. Type or press the mic - I can "
                             "control this PC. Local voice commands also work: "
                             "open notepad, type ..., press enter, screenshot, stop.")
        else:
            self._chat_print(
                "Local voice commands work with no key: 'open notepad', "
                "'type hello', 'press enter', 'screenshot', 'stop'.\n"
                "For full chat: paste a FREE Gemini key in the dashboard, "
                "OR press 'Send to Muse' - the message is copied and "
                "muse.ai opens; paste there with Ctrl+V. Muse connects "
                "to this PC using the IP + pairing code.")

    def _chat_print(self, text):
        self.chat_out.configure(state="normal")
        self.chat_out.insert("end", text + "\n\n")
        self.chat_out.see("end")
        self.chat_out.configure(state="disabled")

    def _copy_text(self, text):
        self.win.clipboard_clear()
        self.win.clipboard_append(text)
        self.win.update()

    def _copy_connect_info(self):
        info = connect_info_text()
        self._copy_text(info)
        self._set_status("Connect info copied")
        self._chat_print("Copied - send this to Muse:\n" + info)

    def _send_to_claude(self, text=None):
        text = (text if text is not None else
                self.chat_in.get().strip() or self.last_transcript).strip()
        if text:
            self._copy_text(text)
            self.chat_in.delete(0, "end")
            self._chat_print("Copied for Muse: '%s'\n"
                             "muse.ai is opening - paste in the chat "
                             "with Ctrl+V and send." % text)
        else:
            self._chat_print("muse.ai is opening. For PC control, send Muse "
                             "the 'Copy connect info' text.")
        self._set_status("Opening Muse…")
        webbrowser.open("https://muse.ai")

    def _send_chat(self, text=None):
        text = (text if text is not None else self.chat_in.get()).strip()
        if not text:
            return
        self.chat_in.delete(0, "end")
        self._chat_print("You: " + text)
        if not STATE.cfg.get("gemini_api_key", "").strip():
            self._send_to_claude(text)
            return
        self._set_status("Thinking…")

        def work():
            try:
                reply = gemini_chat(
                    text, self.chat_history,
                    lambda s: self.win.after(0, lambda: self._set_status(s)))
                self.win.after(0, lambda: (self._chat_print(reply),
                                           self._set_status("Control computer")))
            except Exception as e:
                self.win.after(0, lambda: (self._chat_print("Error: %s" % e),
                                           self._set_status("Control computer")))

        threading.Thread(target=work, daemon=True).start()

    # -- voice -----------------------------------------------------------
    def _voice(self):
        """Push-to-talk toggle: click = start listening, click again = cancel."""
        if self.listening:
            self.voice_holder["cancelled"] = True
            proc = self.voice_holder.get("proc")
            if proc:
                try:
                    proc.terminate()
                except Exception:
                    pass
            return
        if not self.expanded:
            self.toggle_panel()
        self.listening = True
        self.voice_holder = {}
        self._set_status("Listening... speak now")
        self._chat_print("Listening... speak now (English works best). "
                         "Press the mic again to cancel.")

        def work():
            try:
                text = dictate_once(proc_holder=self.voice_holder)
                self.win.after(0, lambda: self._voice_done(text=text))
            except VoiceCancelled:
                self.win.after(0, lambda: self._voice_done(cancelled=True))
            except Exception as e:
                self.win.after(0, lambda: self._voice_done(error=str(e)))

        threading.Thread(target=work, daemon=True).start()

    def _voice_done(self, text=None, error=None, cancelled=False):
        self.listening = False
        if cancelled:
            self._set_status("Control computer")
            self._chat_print("Voice cancelled.")
            return
        if error:
            self._set_status("Voice error - see panel")
            self._chat_print("Voice error: " + error)
            return
        self.last_transcript = text
        self._set_status("Heard: %s" % text)
        self._chat_print("Heard: '%s'" % text)
        STATE.log("Voice heard: %s" % text[:160])
        cmd = parse_voice_command(text)
        if cmd:
            def work():
                try:
                    msg = run_voice_command(cmd)
                    self.win.after(0, lambda: (self._chat_print(msg),
                                               self._set_status("Control computer")))
                except Exception as e:
                    self.win.after(0, lambda: (
                        self._chat_print("Command fail: %s" % e),
                        self._set_status("Control computer")))
            threading.Thread(target=work, daemon=True).start()
        elif STATE.cfg.get("gemini_api_key", "").strip():
            self._send_chat(text)
        else:
            self._chat_print("That is not a local command and there is no Gemini "
                             "key - sending it to Muse (copy + muse.ai).")
            self._send_to_claude(text)



class Dashboard(tk.Tk if tk else object):
    # v1.0 dark modern theme: slate background, card surfaces, sky accent.
    NAVY = "#020617"     # header
    BLUE = "#0284c7"     # primary buttons
    BG = "#0f172a"       # window background
    CARD = "#1e293b"     # card / section surface
    TEXT = "#e2e8f0"
    MUTED = "#94a3b8"
    ACCENT = "#38bdf8"

    def __init__(self):
        super().__init__()
        self.title(APP_NAME + " " + VERSION)
        self.geometry("640x860")
        self.minsize(600, 760)
        self.configure(bg=self.BG)
        STATE.ui = self
        self.perm_vars = {}

        header = tk.Frame(self, bg=self.NAVY)
        header.pack(fill="x")
        tk.Label(header, text="Muse Connect — Desktop Agent",
                 font=("Segoe UI", 15, "bold"), bg=self.NAVY,
                 fg="white").pack(pady=(10, 0))
        tk.Label(header, text="Version %s  -  same protocol as the phone, on your PC"
                               % VERSION,
                 font=("Segoe UI", 9), bg=self.NAVY, fg="#7dd3fc").pack(pady=(0, 4))
        self.status = tk.Label(header, text="● Bridge stopped", fg="#ff8a80",
                               bg=self.NAVY, font=("Segoe UI", 11, "bold"))
        self.status.pack(pady=(0, 10))

        # connect card: pairing code + addresses (Muse connects IN here)
        frame = tk.LabelFrame(self, text="Muse connects here (IP + code)",
                              bg=self.CARD, fg=self.TEXT, font=("Segoe UI", 10, "bold"), bd=0, relief="flat")
        frame.pack(fill="x", padx=12, pady=8)
        top = tk.Frame(frame, bg=self.CARD)
        top.pack(fill="x", padx=8, pady=6)
        tk.Label(top, text="Pairing code:", bg=self.CARD, fg=self.TEXT,
                 font=("Segoe UI", 10)).pack(side="left")
        self.code_label = tk.Label(top, text=STATE.cfg["pairing_code"],
                                   font=("Consolas", 24, "bold"), bg=self.CARD,
                                   fg=self.ACCENT)
        self.code_label.pack(side="left", padx=10)
        tk.Button(top, text="Copy code", command=self._copy_code,
                  relief="flat", bg="#1e3a5f", padx=8).pack(side="left")
        tk.Button(top, text="Regenerate", command=self._regen,
                  relief="flat", bg="#1e3a5f", fg="#e2e8f0", padx=8).pack(side="left", padx=6)
        self.addr_label = tk.Label(frame, text="", font=("Consolas", 10),
                                   bg=self.CARD, fg="#7dd3fc", justify="left",
                                   anchor="w")
        self.addr_label.pack(fill="x", padx=10)
        brow = tk.Frame(frame, bg=self.CARD)
        brow.pack(fill="x", padx=8, pady=6)
        tk.Button(brow, text="Copy connect info (send this to Muse)",
                  command=self._copy_connect_info, relief="flat",
                  bg=self.BLUE, fg="white", padx=10, pady=4).pack(side="left")
        tk.Label(frame, bg=self.CARD, fg=self.MUTED, font=("Segoe UI", 8),
                 anchor="w", justify="left", padx=10, pady=2,
                 text="Note: this bar cannot dial Muse - Muse connects to this "
                      "PC at these addresses with the pairing code.").pack(
                          fill="x")

        # server controls
        row = tk.Frame(self, bg=self.BG)
        row.pack(pady=4)
        self.start_btn = tk.Button(row, text="Start Bridge", width=16,
                                   command=self._toggle_server, relief="flat",
                                   bg=self.BLUE, fg="white",
                                   font=("Segoe UI", 10, "bold"), pady=5)
        self.start_btn.pack(side="left", padx=4)
        tk.Button(row, text="EMERGENCY DISCONNECT", width=24, bg="#b00020",
                  fg="white", relief="flat", font=("Segoe UI", 10, "bold"),
                  pady=5,
                  command=lambda: emergency_disconnect("dashboard")).pack(
                      side="left", padx=4)
        prow = tk.Frame(self, bg=self.BG)
        prow.pack(pady=2)
        self.pause_btn = tk.Button(
            prow, text="Pause Screen Share", width=22, relief="flat",
            bg="#ef6c00", fg="white", font=("Segoe UI", 10, "bold"), pady=5,
            command=self._toggle_pause)
        self.pause_btn.pack(side="left", padx=4)
        self.pause_label = tk.Label(
            prow, text="Screen sharing: not paused", bg=self.BG,
            fg=self.MUTED, font=("Segoe UI", 9, "bold"))
        self.pause_label.pack(side="left", padx=4)
        krow = tk.Frame(self, bg=self.BG)
        krow.pack(pady=2)
        tk.Button(krow, text="KILL SWITCH - Close App Completely",
                  width=38, bg="#4a0000", fg="white", relief="flat",
                  font=("Segoe UI", 10, "bold"), pady=5,
                  command=lambda: killswitch("dashboard button")).pack(
                      side="left", padx=4)
        tk.Label(krow, text="Shortcut: Ctrl+Alt+Shift+K (works anywhere)",
                 bg=self.BG, fg=self.MUTED,
                 font=("Segoe UI", 9, "bold")).pack(side="left", padx=4)

        # permissions
        pf = tk.LabelFrame(self, text="Permissions (server-enforced)",
                           bg=self.CARD, fg=self.TEXT, font=("Segoe UI", 10, "bold"), bd=0, relief="flat")
        pf.pack(fill="x", padx=12, pady=8)
        for key, label, desc in PERM_LABELS:
            var = tk.BooleanVar(value=STATE.perm(key))
            self.perm_vars[key] = var
            rowf = tk.Frame(pf, bg=self.BG)
            rowf.pack(fill="x", padx=8, pady=2)
            tk.Checkbutton(
                rowf, text="%s — %s" % (label, desc), variable=var,
                bg=self.BG, fg=self.TEXT, selectcolor="#0369a1",
                activebackground=self.BG, activeforeground=self.TEXT,
                font=("Segoe UI", 9), anchor="w", wraplength=560,
                justify="left",
                command=lambda k=key: self._perm_changed(k)).pack(
                    anchor="w", padx=6, pady=3)

        tk.Label(self, text="Approved folder: %s" % STATE.cfg["approved_folder"],
                 font=("Segoe UI", 8), bg=self.BG, fg=self.MUTED).pack(
                     anchor="w", padx=14)
        self.autostart_var = tk.BooleanVar(
            value=bool(STATE.cfg.get("autostart_bridge", True)))
        tk.Checkbutton(
            self, variable=self.autostart_var, bg=self.BG, fg=self.TEXT,
            selectcolor="#0369a1", activebackground=self.BG,
            activeforeground=self.TEXT, font=("Segoe UI", 9),
            command=self._autostart_changed,
            text="Start with Windows + bridge auto-on (reach/control this PC "
                 "remotely)").pack(anchor="w", padx=14)

        # voice card
        vf = tk.LabelFrame(self, text="Voice control (mic)",
                           bg=self.CARD, fg=self.TEXT, font=("Segoe UI", 10, "bold"), bd=0, relief="flat")
        vf.pack(fill="x", padx=12, pady=8)
        self.voice_label = tk.Label(
            vf, text="Voice status: not checked yet - press Test voice.",
            bg=self.CARD, fg="#7dd3fc", font=("Segoe UI", 9), anchor="w",
            justify="left", wraplength=540)
        self.voice_label.pack(fill="x", padx=10, pady=4)
        _vrow = tk.Frame(vf, bg=self.CARD)
        _vrow.pack(anchor="w", padx=10, pady=(0, 4))
        tk.Button(_vrow, text="Test voice", command=self._test_voice,
                  relief="flat", bg="#1e3a5f", fg="#e2e8f0", padx=10).pack(side="left")
        tk.Button(_vrow, text="Show bar/border",
                  command=self._show_overlays_test,
                  relief="flat", bg="#78350f", fg="#fde68a", padx=10).pack(
                      side="left", padx=6)
        tk.Label(vf, bg=self.CARD, fg=self.MUTED, font=("Segoe UI", 8),
                 anchor="w", justify="left", padx=10, pady=2,
                 text="Press the mic on the bar (push-to-talk; press again to "
                      "cancel). Local commands, no key needed: open <app>, "
                      "type <text>, press enter/escape, screenshot, stop.").pack(
                          fill="x")

        # Gemini key (bar chat)
        gf = tk.LabelFrame(self, text="Control-bar chat (optional, free Gemini key)",
                           bg=self.CARD, fg=self.TEXT, font=("Segoe UI", 10, "bold"), bd=0, relief="flat")
        gf.pack(fill="x", padx=12, pady=8)
        self.key_entry = tk.Entry(gf, show="*", width=44, bg="#020617",
                                  fg=self.TEXT, insertbackground=self.TEXT,
                                  relief="flat")
        self.key_entry.insert(0, STATE.cfg.get("gemini_api_key", ""))
        self.key_entry.pack(side="left", padx=8, pady=6)
        tk.Button(gf, text="Save key", command=self._save_key, relief="flat",
                  bg="#1e3a5f", fg="#e2e8f0", padx=8).pack(side="left")
        tk.Button(gf, text="Get free key", relief="flat", bg="#1e3a5f",
                  fg="#e2e8f0", padx=8,
                  command=lambda: webbrowser.open("https://aistudio.google.com/apikey")
                  ).pack(side="left", padx=6)

        # activity log
        tk.Label(self, text="Activity log", bg=self.BG, fg=self.TEXT,
                 font=("Segoe UI", 10, "bold")).pack(anchor="w", padx=14)
        self.log_box = scrolledtext.ScrolledText(
            self, height=12, wrap="word", font=("Consolas", 8),
            state="disabled", bg="#020617", fg="#a5f3fc",
            insertbackground="#a5f3fc")
        self.log_box.pack(fill="both", expand=True, padx=12, pady=(0, 10))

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
        self.after(200, self._pump_log)
        STATE.log("Agent opened (v%s). Pairing code ready%s."
                  % (VERSION, "" if STATE.server else "; press Start Bridge"))
        if not IS_WINDOWS:
            STATE.log("WARNING: not running on Windows — control tools disabled.")
        # background voice check so status is ready before first mic press
        threading.Thread(target=self._voice_check_bg, daemon=True).start()

    # -- helpers ---------------------------------------------------------
    def after(self, ms, func):
        return super().after(ms, func)

    def _voice_check_bg(self):
        status = voice_status()
        self.after(0, lambda: self.voice_label.configure(
            text="Voice status: " + status["message"],
            fg="#4ade80" if status["available"] else "#f87171"))

    def _test_voice(self):
        self.voice_label.configure(text="Voice status: checking...",
                                   fg="#7dd3fc")

        def work():
            status = voice_status(refresh=True)
            self.after(0, lambda: self.voice_label.configure(
                text="Voice status: " + status["message"],
                fg="#4ade80" if status["available"] else "#f87171"))
        threading.Thread(target=work, daemon=True).start()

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

    def _save_key(self):
        with STATE.lock:
            STATE.cfg["gemini_api_key"] = self.key_entry.get().strip()
            save_config(STATE.cfg)
        STATE.log("Gemini API key saved locally (never logged).")
        self.bar._chat_print("Key saved. You can chat here now.")
        messagebox.showinfo(APP_NAME, "Key saved. Control bar chat is ready "
                                      "when Screen Control/Sharing is ON.")

    def _toggle_server(self):
        if STATE.server:
            stop_server()
        else:
            ok, msg = start_server()
            if not ok:
                messagebox.showerror(APP_NAME, "Server start failed: " + msg)
        self.sync_from_state()

    def _toggle_pause(self):
        set_sharing_paused(not STATE.sharing_paused, source="dashboard button")

    def _autostart_changed(self):
        value = bool(self.autostart_var.get())
        with STATE.lock:
            STATE.cfg["autostart_bridge"] = value
            save_config(STATE.cfg)
        ok, msg = ensure_windows_autostart(value)
        STATE.log("Auto-start %s (%s)." % ("ON" if value else "OFF",
                                          "ok" if ok else msg))

    def _perm_changed(self, key):
        value = self.perm_vars[key].get()
        STATE.set_perm(key, value)
        STATE.log("Permission %s -> %s" % (key, "ON" if value else "OFF"))
        if key == "screen_sharing" and value:
            start_sharing_if_needed()
        self.refresh_overlays()

    def set_border_visible(self, visible):
        # called from server threads during screenshot capture
        self.after(0, lambda: self.border.set_visible(visible))

    def _show_overlays_test(self):
        STATE.log("Manual overlay test: forcing bar + border visible")
        self.border.set_visible(True, force=True)
        self.bar.set_visible(True, force=True)

    def refresh_overlays(self):
        active = STATE.perm("screen_control") or STATE.perm("screen_sharing")
        self.after(0, lambda: (self.border.set_visible(active),
                               self.bar.set_visible(active)))

    def sync_from_state(self):
        self.code_label.configure(text=STATE.cfg["pairing_code"])
        for key, var in self.perm_vars.items():
            var.set(STATE.perm(key))
        ips = local_ips()
        self.addr_label.configure(
            text="\n".join("http://%s:%d" % (ip, STATE.cfg["port"])
                           for ip in ips) or "no LAN/Tailscale IP found")
        if STATE.sharing_paused:
            self.pause_btn.configure(text="Resume Screen Share", bg="#2e7d32")
            self.pause_label.configure(
                text="PAUSED - AI cannot see the screen (control still works)",
                fg="#b00020")
            if not self.bar.listening:
                self.bar._set_status("PAUSED - screen hidden")
        else:
            self.pause_btn.configure(text="Pause Screen Share", bg="#ef6c00")
            self.pause_label.configure(text="Screen sharing: not paused",
                                       fg=self.MUTED)
            if not self.bar.listening and self.bar.status_text.startswith("PAUSED"):
                self.bar._set_status("Control computer")
        if STATE.server:
            self.status.configure(text="● AI bridge active", fg="#69f0ae")
            self.start_btn.configure(text="Stop Bridge")
        else:
            self.status.configure(text="● Bridge stopped", fg="#ff8a80")
            self.start_btn.configure(text="Start Bridge")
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
