use serde_json::{json, Value};
use std::ffi::OsStr;
use std::net::UdpSocket;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
use std::thread;
use std::time::Duration;
use windows_sys::Win32::Foundation::{POINT, SIZE};
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits,
    ReleaseDC, SelectObject, SetStretchBltMode, StretchBlt, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS, HALFTONE, SRCCOPY,
};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE,
};
extern "system" {
    fn GlobalFree(hmem: *mut core::ffi::c_void) -> *mut core::ffi::c_void;
}
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    mouse_event, SendInput, VkKeyScanW, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT,
    KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP,
    MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP,
    MOUSEEVENTF_WHEEL,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetForegroundWindow, GetSystemMetrics, GetWindowTextW,
    GetWindowThreadProcessId, SetCursorPos, SM_CXSCREEN, SM_CYSCREEN,
};

const CF_UNICODETEXT: u32 = 13;

pub fn wide(s: &str) -> Vec<u16> {
    OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

pub fn screen_size() -> (i32, i32) {
    unsafe {
        let w = GetSystemMetrics(SM_CXSCREEN);
        let h = GetSystemMetrics(SM_CYSCREEN);
        (w.max(1), h.max(1))
    }
}

pub fn norm_to_pixel(x: f64, y: f64) -> (i32, i32) {
    let (w, h) = screen_size();
    let px = (x * (w - 1) as f64).round() as i32;
    let py = (y * (h - 1) as f64).round() as i32;
    (px, py)
}

pub fn cursor_pos() -> Option<Value> {
    let mut pt = POINT { x: 0, y: 0 };
    let ok = unsafe { GetCursorPos(&mut pt) };
    if ok == 0 {
        return None;
    }
    let (w, h) = screen_size();
    let nx = ((pt.x as f64 / (w - 1).max(1) as f64) * 10000.0).round() / 10000.0;
    let ny = ((pt.y as f64 / (h - 1).max(1) as f64) * 10000.0).round() / 10000.0;
    Some(json!({
        "x": nx,
        "y": ny,
        "pixelX": pt.x,
        "pixelY": pt.y,
    }))
}

pub fn foreground_window() -> Value {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return json!({ "title": "", "pid": 0 });
        }
        let mut buf = [0u16; 512];
        let len = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        let title = if len > 0 {
            String::from_utf16_lossy(&buf[..len as usize])
        } else {
            String::new()
        };
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        json!({ "title": title, "pid": pid })
    }
}

pub fn mouse_move_norm(x: f64, y: f64) -> Option<Value> {
    let (px, py) = norm_to_pixel(x, y);
    unsafe {
        SetCursorPos(px, py);
    }
    let mut pos = cursor_pos();
    if let Some(ref p) = pos {
        let cx = p.get("pixelX").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
        let cy = p.get("pixelY").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
        if (cx - px).abs() > 2 || (cy - py).abs() > 2 {
            thread::sleep(Duration::from_millis(20));
            unsafe {
                SetCursorPos(px, py);
            }
            pos = cursor_pos();
        }
    }
    pos
}

pub fn mouse_click_norm(
    x: f64,
    y: f64,
    button: &str,
    hold_ms: u64,
    double: bool,
    settle_ms: u64,
) -> Option<Value> {
    let pos = mouse_move_norm(x, y);
    if settle_ms > 0 {
        thread::sleep(Duration::from_millis(settle_ms));
    }
    let (down, up) = match button {
        "right" => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP),
        "middle" => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP),
        _ => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP),
    };
    let reps = if double { 2 } else { 1 };
    for i in 0..reps {
        unsafe {
            mouse_event(down, 0, 0, 0, 0);
        }
        let d = if hold_ms > 0 { hold_ms } else { 30 };
        thread::sleep(Duration::from_millis(d));
        unsafe {
            mouse_event(up, 0, 0, 0, 0);
        }
        if double && i == 0 {
            thread::sleep(Duration::from_millis(90));
        }
    }
    pos
}

pub fn mouse_scroll_norm(x: f64, y: f64, dy: i32) {
    mouse_move_norm(x, y);
    thread::sleep(Duration::from_millis(30));
    unsafe {
        mouse_event(MOUSEEVENTF_WHEEL, 0, 0, (-dy) as i32, 0);
    }
}

pub fn mouse_drag_norm(x1: f64, y1: f64, x2: f64, y2: f64, duration_ms: u64) {
    let (w, h) = screen_size();
    let steps = (duration_ms / 16).max(5);
    mouse_move_norm(x1, y1);
    thread::sleep(Duration::from_millis(30));
    unsafe {
        mouse_event(MOUSEEVENTF_LEFTDOWN, 0, 0, 0, 0);
    }
    let step_delay = duration_ms.max(16) / steps;
    for i in 1..=steps {
        let t = i as f64 / steps as f64;
        let px = ((x1 + (x2 - x1) * t) * (w - 1) as f64) as i32;
        let py = ((y1 + (y2 - y1) * t) * (h - 1) as f64) as i32;
        unsafe {
            SetCursorPos(px, py);
        }
        thread::sleep(Duration::from_millis(step_delay));
    }
    unsafe {
        mouse_event(MOUSEEVENTF_LEFTUP, 0, 0, 0, 0);
    }
}

fn send_key(vk: u16, scan: u16, flags: u32) {
    let inp = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    unsafe {
        SendInput(1, &inp, std::mem::size_of::<INPUT>() as i32);
    }
}

fn vk_from_name(name: &str) -> Option<u16> {
    match name {
        "enter" | "return" => Some(0x0D),
        "esc" | "escape" => Some(0x1B),
        "tab" => Some(0x09),
        "space" => Some(0x20),
        "backspace" => Some(0x08),
        "delete" | "del" => Some(0x2E),
        "home" => Some(0x24),
        "end" => Some(0x23),
        "pageup" => Some(0x21),
        "pagedown" => Some(0x22),
        "up" => Some(0x26),
        "down" => Some(0x28),
        "left" => Some(0x25),
        "right" => Some(0x27),
        "win" => Some(0x5B),
        "alt" => Some(0x12),
        "ctrl" | "control" => Some(0x11),
        "shift" => Some(0x10),
        "capslock" => Some(0x14),
        "f1" => Some(0x70),
        "f2" => Some(0x71),
        "f3" => Some(0x72),
        "f4" => Some(0x73),
        "f5" => Some(0x74),
        "f6" => Some(0x75),
        "f7" => Some(0x76),
        "f8" => Some(0x77),
        "f9" => Some(0x78),
        "f10" => Some(0x79),
        "f11" => Some(0x7A),
        "f12" => Some(0x7B),
        s if s.chars().count() == 1 => {
            let ch = s.chars().next()? as u16;
            let vk = unsafe { VkKeyScanW(ch) } as u16 & 0xFF;
            if vk == 0xFF {
                None
            } else {
                Some(vk)
            }
        }
        _ => None,
    }
}

pub fn type_text(text: &str) {
    for ch in text.chars() {
        match ch {
            '\n' => {
                send_key(0x0D, 0, 0);
                send_key(0x0D, 0, KEYEVENTF_KEYUP);
            }
            '\t' => {
                send_key(0x09, 0, 0);
                send_key(0x09, 0, KEYEVENTF_KEYUP);
            }
            c => {
                let mut buf = [0u16; 2];
                for u in c.encode_utf16(&mut buf) {
                    send_key(0, *u, KEYEVENTF_UNICODE);
                    send_key(0, *u, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP);
                }
            }
        }
        thread::sleep(Duration::from_millis(8));
    }
}

pub fn press_key(spec: &str) -> Result<(), String> {
    let parts: Vec<String> = spec
        .split('+')
        .map(|p| p.trim().to_lowercase())
        .filter(|p| !p.is_empty())
        .collect();
    if parts.is_empty() {
        return Err("empty key".to_string());
    }
    let mut vks = Vec::with_capacity(parts.len());
    for p in &parts {
        let vk = vk_from_name(p).ok_or_else(|| format!("unknown key: {}", p))?;
        vks.push(vk);
    }
    for &vk in &vks {
        send_key(vk, 0, 0);
        thread::sleep(Duration::from_millis(20));
    }
    for &vk in vks.iter().rev() {
        send_key(vk, 0, KEYEVENTF_KEYUP);
        thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

pub fn clipboard_get_text() -> Option<String> {
    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return None;
        }
        let handle = GetClipboardData(CF_UNICODETEXT);
        let result = if !handle.is_null() {
            let ptr = GlobalLock(handle) as *const u16;
            if !ptr.is_null() {
                let mut len = 0usize;
                while *ptr.add(len) != 0 {
                    len += 1;
                }
                let slice = std::slice::from_raw_parts(ptr, len);
                let s = String::from_utf16_lossy(slice);
                GlobalUnlock(handle);
                Some(s)
            } else {
                None
            }
        } else {
            None
        };
        CloseClipboard();
        result
    }
}

pub fn clipboard_set_text(text: &str) -> bool {
    let data = wide(text);
    let bytes = data.len() * 2;
    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return false;
        }
        EmptyClipboard();
        let handle = GlobalAlloc(GMEM_MOVEABLE, bytes);
        if handle.is_null() {
            CloseClipboard();
            return false;
        }
        let ptr = GlobalLock(handle) as *mut u8;
        if ptr.is_null() {
            GlobalFree(handle);
            CloseClipboard();
            return false;
        }
        std::ptr::copy_nonoverlapping(data.as_ptr() as *const u8, ptr, bytes);
        GlobalUnlock(handle);
        let res = SetClipboardData(CF_UNICODETEXT, handle);
        if res.is_null() {
            GlobalFree(handle);
            CloseClipboard();
            return false;
        }
        CloseClipboard();
        true
    }
}

pub fn paste_text(text: &str, restore: bool) -> &'static str {
    let old = if restore { clipboard_get_text() } else { None };
    if !clipboard_set_text(text) {
        type_text(text);
        return "typed-fallback";
    }
    thread::sleep(Duration::from_millis(30));
    let _ = press_key("ctrl+v");
    thread::sleep(Duration::from_millis(80));
    if let Some(prev) = old {
        clipboard_set_text(&prev);
    }
    "pasted"
}

#[derive(Clone, Copy)]
pub struct Region {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

pub fn capture_screen(
    max_width: u32,
    quality: u8,
    region: Option<Region>,
) -> Result<(Vec<u8>, &'static str, u32, u32), String> {
    let (w, h) = screen_size();
    let (sx, sy, sw, sh, tw, th) = if let Some(reg) = region {
        let sx = ((reg.x * w as f64) as i32).clamp(0, w - 1);
        let sy = ((reg.y * h as f64) as i32).clamp(0, h - 1);
        let sw = ((reg.w * w as f64) as i32).clamp(8, w - sx);
        let sh = ((reg.h * h as f64) as i32).clamp(8, h - sy);
        let tw = (max_width as i32).min(sw * 2).max(160);
        let th = ((sh as f64 * tw as f64 / sw as f64) as i32).max(1);
        (sx, sy, sw, sh, tw, th)
    } else {
        let tw = w.min((max_width as i32).max(160));
        let th = ((h as f64 * tw as f64 / w as f64) as i32).max(1);
        (0, 0, w, h, tw, th)
    };

    let mut bgra = vec![0u8; (tw * th * 4) as usize];
    unsafe {
        let hdc = GetDC(std::ptr::null_mut());
        if hdc.is_null() {
            return Err("GetDC failed".to_string());
        }
        let memdc = CreateCompatibleDC(hdc);
        let bmp = CreateCompatibleBitmap(hdc, tw, th);
        let old = SelectObject(memdc, bmp);
        SetStretchBltMode(memdc, HALFTONE as i32);
        StretchBlt(memdc, 0, 0, tw, th, hdc, sx, sy, sw, sh, SRCCOPY);

        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: tw,
                biHeight: -th, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                biSizeImage: 0,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            },
            bmiColors: [std::mem::zeroed(); 1],
        };
        GetDIBits(
            memdc,
            bmp,
            0,
            th as u32,
            bgra.as_mut_ptr() as *mut _,
            &mut bmi,
            DIB_RGB_COLORS,
        );
        SelectObject(memdc, old);
        DeleteObject(bmp);
        DeleteDC(memdc);
        ReleaseDC(std::ptr::null_mut(), hdc);
    }

    // BGRA -> RGB
    let pixels = (tw * th) as usize;
    let mut rgb = vec![0u8; pixels * 3];
    for i in 0..pixels {
        rgb[i * 3] = bgra[i * 4 + 2];
        rgb[i * 3 + 1] = bgra[i * 4 + 1];
        rgb[i * 3 + 2] = bgra[i * 4];
    }

    let mut out = Vec::with_capacity(pixels / 3);
    let q = quality.clamp(20, 92);
    let encoder = jpeg_encoder::Encoder::new(&mut out, q);
    encoder
        .encode(&rgb, tw as u16, th as u16, jpeg_encoder::ColorType::Rgb)
        .map_err(|e| format!("jpeg encode failed: {}", e))?;
    Ok((out, "jpeg", tw as u32, th as u32))
}

pub fn device_info(version: &str) -> Value {
    let (w, h) = screen_size();
    let hostname = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "windows-pc".to_string());
    let cpus = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);
    let mut info = json!({
        "hostname": hostname,
        "platform": format!("Windows-{}", std::env::consts::ARCH),
        "os": "Windows",
        "osVersion": os_version_string(),
        "cpuCount": cpus,
        "agentVersion": version,
        "runtime": "rust",
        "screenWidth": w,
        "screenHeight": h,
    });
    let mut ms = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..unsafe { std::mem::zeroed() }
    };
    if unsafe { GlobalMemoryStatusEx(&mut ms) } != 0 {
        let total_gb = (ms.ullTotalPhys as f64 / 1e9 * 10.0).round() / 10.0;
        let free_gb = (ms.ullAvailPhys as f64 / 1e9 * 10.0).round() / 10.0;
        info["ramTotalGB"] = json!(total_gb);
        info["ramFreeGB"] = json!(free_gb);
        info["ramUsedPercent"] = json!(ms.dwMemoryLoad);
    }
    info
}

fn os_version_string() -> String {
    let out = Command::new("cmd")
        .args(["/c", "ver"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    if out.is_empty() {
        "Windows".to_string()
    } else {
        out
    }
}

pub fn scan_apps() -> Vec<Value> {
    let mut roots = Vec::new();
    for env in ["ProgramData", "APPDATA"] {
        if let Ok(base) = std::env::var(env) {
            roots.push(
                PathBuf::from(base)
                    .join("Microsoft")
                    .join("Windows")
                    .join("Start Menu")
                    .join("Programs"),
            );
        }
    }
    let mut seen = std::collections::HashSet::new();
    let mut apps = Vec::new();
    for root in roots {
        walk_shortcuts(&root, &mut seen, &mut apps);
    }
    apps.sort_by(|a, b| {
        let an = a.0.to_lowercase();
        let bn = b.0.to_lowercase();
        an.cmp(&bn)
    });
    apps.into_iter()
        .map(|(name, path)| json!({ "name": name, "path": path }))
        .collect()
}

fn walk_shortcuts(
    dir: &Path,
    seen: &mut std::collections::HashSet<String>,
    out: &mut Vec<(String, String)>,
) {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk_shortcuts(&path, seen, out);
        } else if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            let ext_l = ext.to_lowercase();
            if ext_l == "lnk" || ext_l == "url" {
                if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                    let key = stem.to_lowercase();
                    if seen.insert(key) {
                        out.push((stem.to_string(), path.to_string_lossy().to_string()));
                    }
                }
            }
        }
    }
}

pub fn shell_open(path: &str) -> Result<(), String> {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let op = wide("open");
    let p = wide(path);
    let rc = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            op.as_ptr(),
            p.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    } as isize;
    if rc > 32 {
        Ok(())
    } else {
        Err(format!("ShellExecuteW failed with code {}", rc))
    }
}

pub fn local_ips() -> Vec<String> {
    let mut ips = Vec::new();
    if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
        if sock.connect("8.8.8.8:80").is_ok() {
            if let Ok(addr) = sock.local_addr() {
                let ip = addr.ip().to_string();
                if !ip.starts_with("127.") && !ips.contains(&ip) {
                    ips.push(ip);
                }
            }
        }
    }
    // Also discover Tailscale / LAN IPv4 addresses via ipconfig (no console window)
    if let Ok(out) = Command::new("ipconfig").creation_flags(CREATE_NO_WINDOW).output() {
        let text = String::from_utf8_lossy(&out.stdout);
        for line in text.lines() {
            if line.contains("IPv4") {
                if let Some(ip_part) = line.split(':').nth(1) {
                    let ip = ip_part.trim().to_string();
                    if !ip.is_empty()
                        && !ip.starts_with("127.")
                        && !ip.starts_with("169.254.")
                        && !ips.contains(&ip)
                    {
                        ips.push(ip);
                    }
                }
            }
        }
    }
    ips
}

/// Opens the native Windows folder picker dialog (per-user, no extra dependencies).
/// Returns the selected folder path, or None if cancelled.
pub fn pick_folder(owner_hwnd: isize, title: &str) -> Option<String> {
    #[repr(C)]
    struct BrowseInfoW {
        hwnd_owner: isize,
        pidl_root: *const core::ffi::c_void,
        display_name: *mut u16,
        title: *const u16,
        flags: u32,
        callback: usize,
        lparam: isize,
        image: i32,
    }
    extern "system" {
        fn SHBrowseForFolderW(bi: *mut BrowseInfoW) -> *mut core::ffi::c_void;
        fn SHGetPathFromIDListW(pidl: *const core::ffi::c_void, path: *mut u16) -> i32;
        fn CoTaskMemFree(pv: *mut core::ffi::c_void);
    }
    const BIF_RETURNONLYFSDIRS: u32 = 0x0001;
    const BIF_NEWDIALOGSTYLE: u32 = 0x0040;
    const BIF_EDITBOX: u32 = 0x0010;

    let mut display_buf = [0u16; 260];
    let title_w = wide(title);
    let mut bi = BrowseInfoW {
        hwnd_owner: owner_hwnd,
        pidl_root: std::ptr::null(),
        display_name: display_buf.as_mut_ptr(),
        title: title_w.as_ptr(),
        flags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE | BIF_EDITBOX,
        callback: 0,
        lparam: 0,
        image: 0,
    };
    unsafe {
        let pidl = SHBrowseForFolderW(&mut bi);
        if pidl.is_null() {
            return None;
        }
        let mut path_buf = [0u16; 1024];
        let ok = SHGetPathFromIDListW(pidl, path_buf.as_mut_ptr());
        CoTaskMemFree(pidl);
        if ok == 0 {
            return None;
        }
        let len = path_buf.iter().position(|&c| c == 0).unwrap_or(path_buf.len());
        let s = String::from_utf16_lossy(&path_buf[..len]);
        if s.trim().is_empty() {
            None
        } else {
            Some(s)
        }
    }
}

pub fn _unused_size_hint(_s: SIZE) {}
