use crate::config::{ensure_windows_autostart, save_config, APP_NAME, VERSION};
use crate::server::{start_server, stop_server};
use crate::state::{AppState, WM_APP_REFRESH};
use crate::win32::{clipboard_set_text, screen_size, wide};
use fontdue::{Font, FontSettings};
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, OnceLock};
use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, Stroke, Transform};
use windows_sys::Win32::Foundation::{HMODULE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, EndPaint,
    InvalidateRect, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
    PAINTSTRUCT, SRCCOPY,
};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconFromResourceEx, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
    DestroyIcon, DestroyMenu, DestroyWindow, GetClientRect, GetCursorPos, GetWindowRect,
    LoadCursorW, PostQuitMessage, RegisterClassW, SetCursor, SetForegroundWindow, SetWindowPos,
    ShowWindow, TrackPopupMenu, HICON, HWND_TOP, IDC_ARROW, IDC_HAND, LR_DEFAULTCOLOR, MF_SEPARATOR,
    MF_STRING, SW_HIDE, SW_RESTORE, SW_SHOW, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_NONOTIFY,
    TPM_RETURNCMD, WM_CLOSE, WM_DESTROY, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_RBUTTONUP, WM_SETICON, WM_SIZE, WNDCLASSW,
    WS_EX_APPWINDOW, WS_OVERLAPPEDWINDOW,
};

// Bundled fonts (single standalone EXE, zero external files)
static FONT_DISPLAY_BYTES: &[u8] = include_bytes!("../../desktop/fonts/SpaceGrotesk-Bold.ttf");
static FONT_BODY_BYTES: &[u8] = include_bytes!("../../desktop/fonts/Inter-Regular.ttf");
static FONT_BODY_BOLD_BYTES: &[u8] = include_bytes!("../../desktop/fonts/Inter-Bold.ttf");
static ICON_ICO_BYTES: &[u8] = include_bytes!("../../desktop/icon.ico");

const WM_TRAY_ICON: u32 = 0x8000 + 50;
const TRAY_ID: u32 = 1;
const IDM_OPEN: usize = 1001;
const IDM_PAUSE: usize = 1002;
const IDM_QUIT: usize = 1003;

// Smooth black + mint-green glass palette
const BG_GLASS: (u8, u8, u8, u8) = (9, 12, 9, 174);
const CARD_GLASS: (u8, u8, u8, u8) = (18, 24, 18, 186);
const CARD_BORDER: (u8, u8, u8, u8) = (44, 56, 44, 210);
const SECONDARY: (u8, u8, u8, u8) = (34, 42, 34, 225);
const SECONDARY_HOVER: (u8, u8, u8, u8) = (48, 59, 48, 240);
const SECONDARY_PRESS: (u8, u8, u8, u8) = (26, 33, 26, 240);
const MINT: (u8, u8, u8, u8) = (120, 217, 140, 255);
const MINT_HOVER: (u8, u8, u8, u8) = (146, 229, 162, 255);
const MINT_PRESS: (u8, u8, u8, u8) = (96, 196, 118, 255);
const MINT_INK: (u8, u8, u8, u8) = (8, 20, 10, 255);
const WHITE: (u8, u8, u8, u8) = (242, 245, 242, 255);
const MUTED: (u8, u8, u8, u8) = (160, 168, 160, 255);
const DIVIDER: (u8, u8, u8, u8) = (42, 52, 42, 185);
const DANGER: (u8, u8, u8, u8) = (240, 108, 122, 255);
const DANGER_BG: (u8, u8, u8, u8) = (40, 18, 22, 195);
const DANGER_BTN: (u8, u8, u8, u8) = (206, 54, 48, 245);
const DANGER_BTN_HOVER: (u8, u8, u8, u8) = (224, 72, 66, 255);
const DANGER_BTN_PRESS: (u8, u8, u8, u8) = (176, 40, 36, 255);
const DISABLED_BG: (u8, u8, u8, u8) = (26, 32, 26, 175);
const DISABLED_FG: (u8, u8, u8, u8) = (100, 110, 100, 255);
const LOG_BG: (u8, u8, u8, u8) = (10, 13, 10, 210);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum HitId {
    StartStopBridge,
    CopyCode,
    Regenerate,
    CopyConnectInfo,
    Perm(&'static str),
    PauseResume,
    Autostart,
    EmergencyDisconnect,
    KillSwitch,
    PowerConfirmCancel,
    PowerConfirmEnable,
    LogScrollbar,
}

#[derive(Clone)]
struct HitRect {
    id: HitId,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

struct Fonts {
    display: Font,
    body: Font,
    body_bold: Font,
}

struct UiCtx {
    state: Arc<AppState>,
    fonts: Fonts,
    glyph_cache: HashMap<(u8, u32, char), (fontdue::Metrics, Vec<u8>)>,
    hits: Vec<HitRect>,
    hovered: Option<HitId>,
    pressed: Option<HitId>,
    scale: f32,
    win_w: i32,
    win_h: i32,
    log_scroll: f32,
    log_max_scroll: f32,
    log_rect: (f32, f32, f32, f32),
    dragging_scroll: bool,
    scroll_drag_start_y: f32,
    scroll_drag_start_val: f32,
    power_modal_open: bool,
    toast: Option<(String, std::time::Instant)>,
    icon_big: HICON,
    icon_small: HICON,
    tray_added: bool,
    hdc_mem: *mut core::ffi::c_void,
    hbm: *mut core::ffi::c_void,
    bits: *mut u32,
    surf_w: i32,
    surf_h: i32,
}

unsafe impl Send for UiCtx {}
unsafe impl Sync for UiCtx {}

static UI_STATE: OnceLock<std::sync::Mutex<Option<UiCtx>>> = OnceLock::new();

fn trim_working_set() {
    extern "system" {
        fn GetCurrentProcess() -> *mut core::ffi::c_void;
        fn SetProcessWorkingSetSize(h: *mut core::ffi::c_void, min: usize, max: usize) -> i32;
    }
    unsafe {
        SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

fn load_icon_from_ico_bytes(ico: &[u8], target_px: i32) -> HICON {
    // Parse ICO directory and pick closest image size
    // NOTE: CreateIconFromResourceEx accepts PNG or DIB frames (Win10/11).
    if ico.len() < 6 {
        return std::ptr::null_mut();
    }
    let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    if count == 0 || ico.len() < 6 + count * 16 {
        return std::ptr::null_mut();
    }
    let mut best = 0usize;
    let mut best_diff = i32::MAX;
    for i in 0..count {
        let base = 6 + i * 16;
        let w = if ico[base] == 0 { 256 } else { ico[base] as i32 };
        let diff = (w - target_px).abs();
        if diff < best_diff {
            best_diff = diff;
            best = i;
        }
    }
    let base = 6 + best * 16;
    let size = u32::from_le_bytes([ico[base + 8], ico[base + 9], ico[base + 10], ico[base + 11]])
        as usize;
    let offset =
        u32::from_le_bytes([ico[base + 12], ico[base + 13], ico[base + 14], ico[base + 15]])
            as usize;
    if offset + size > ico.len() {
        return std::ptr::null_mut();
    }
    let slice = &ico[offset..offset + size];
    unsafe {
        CreateIconFromResourceEx(
            slice.as_ptr() as *mut u8,
            size as u32,
            1, // fIcon = TRUE
            0x0003_0000,
            target_px,
            target_px,
            LR_DEFAULTCOLOR,
        )
    }
}

fn enable_glass_blur(hwnd: HWND) {
    #[repr(C)]
    struct Margins {
        cx_left: i32,
        cx_right: i32,
        cy_top: i32,
        cy_bottom: i32,
    }
    type FnDwmExtend = unsafe extern "system" fn(HWND, *const Margins) -> i32;
    type FnDwmSetAttr =
        unsafe extern "system" fn(HWND, u32, *const core::ffi::c_void, u32) -> i32;

    let mut win11_ok = false;
    unsafe {
        let dwm_name = wide("dwmapi.dll");
        let hdwm: HMODULE = LoadLibraryW(dwm_name.as_ptr());
        if !hdwm.is_null() {
            // 1. Extend DWM frame across full client area so alpha channels composite blur
            if let Some(proc) = GetProcAddress(hdwm, b"DwmExtendFrameIntoClientArea\0".as_ptr()) {
                let func: FnDwmExtend = std::mem::transmute(proc);
                let margins = Margins {
                    cx_left: -1,
                    cx_right: -1,
                    cy_top: -1,
                    cy_bottom: -1,
                };
                let _ = func(hwnd, &margins);
            }
            // 2. Dark title bar + rounded corners + Win11 Acrylic system backdrop
            if let Some(proc) = GetProcAddress(hdwm, b"DwmSetWindowAttribute\0".as_ptr()) {
                let func: FnDwmSetAttr = std::mem::transmute(proc);
                let dark: i32 = 1;
                let round: i32 = 2; // DWMWCP_ROUND
                let acrylic: i32 = 3; // DWMSBT_TRANSIENTWINDOW (Acrylic blur)
                let _ = func(hwnd, 20, &dark as *const _ as _, 4);
                let _ = func(hwnd, 33, &round as *const _ as _, 4);
                if func(hwnd, 38, &acrylic as *const _ as _, 4) == 0 {
                    win11_ok = true;
                }
            }
        }
    }

    // 3. Win10 / fallback: SetWindowCompositionAttribute with ACCENT_ENABLE_ACRYLICBLURBEHIND
    if !win11_ok {
        #[repr(C)]
        struct AccentPolicy {
            accent_state: u32,
            accent_flags: u32,
            gradient_color: u32,
            animation_id: u32,
        }
        #[repr(C)]
        struct WinCompAttrData {
            attrib: u32,
            pv_data: *mut core::ffi::c_void,
            cb_data: usize,
        }
        type FnSetWinCompAttr = unsafe extern "system" fn(HWND, *mut WinCompAttrData) -> i32;
        unsafe {
            let user32_name = wide("user32.dll");
            let hmod: HMODULE = LoadLibraryW(user32_name.as_ptr());
            if !hmod.is_null() {
                if let Some(proc) = GetProcAddress(hmod, b"SetWindowCompositionAttribute\0".as_ptr())
                {
                    let func: FnSetWinCompAttr = std::mem::transmute(proc);
                    let mut policy = AccentPolicy {
                        accent_state: 4, // ACCENT_ENABLE_ACRYLICBLURBEHIND
                        accent_flags: 2,
                        gradient_color: 0xAA0B0E0A, // AABBGGRR deep black glass tint
                        animation_id: 0,
                    };
                    let mut data = WinCompAttrData {
                        attrib: 19, // WCA_ACCENT_POLICY
                        pv_data: &mut policy as *mut _ as _,
                        cb_data: std::mem::size_of::<AccentPolicy>(),
                    };
                    let _ = func(hwnd, &mut data);
                }
            }
        }
    }
}

fn color(c: (u8, u8, u8, u8)) -> Color {
    Color::from_rgba8(c.0, c.1, c.2, c.3)
}

fn fill_rrect(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, col: (u8, u8, u8, u8)) {
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let r = r.min(w * 0.5).min(h * 0.5).max(0.0);
    let k = 0.5522848 * r;
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    pb.close();
    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(color(col));
        paint.anti_alias = true;
        pm.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }
}

fn stroke_rrect(
    pm: &mut Pixmap,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    width: f32,
    col: (u8, u8, u8, u8),
) {
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let hw = width * 0.5;
    let x = x + hw;
    let y = y + hw;
    let w = w - width;
    let h = h - width;
    let r = (r - hw).min(w * 0.5).min(h * 0.5).max(0.0);
    let k = 0.5522848 * r;
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    pb.close();
    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(color(col));
        paint.anti_alias = true;
        let stroke = Stroke {
            width,
            ..Stroke::default()
        };
        pm.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
}

fn fill_rect(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, col: (u8, u8, u8, u8)) {
    if let Some(rect) = tiny_skia::Rect::from_xywh(x, y, w.max(0.0), h.max(0.0)) {
        let mut paint = Paint::default();
        paint.set_color(color(col));
        pm.fill_rect(rect, &paint, Transform::identity(), None);
    }
}

fn measure_text(
    fonts: &Fonts,
    cache: &mut HashMap<(u8, u32, char), (fontdue::Metrics, Vec<u8>)>,
    which: u8,
    px: f32,
    text: &str,
    tracking: f32,
) -> f32 {
    let font = match which {
        0 => &fonts.display,
        2 => &fonts.body_bold,
        _ => &fonts.body,
    };
    let size_key = (px * 10.0).round() as u32;
    let mut w = 0.0f32;
    let chars: Vec<char> = text.chars().collect();
    for (i, &ch) in chars.iter().enumerate() {
        let entry = cache
            .entry((which, size_key, ch))
            .or_insert_with(|| font.rasterize(ch, px));
        w += entry.0.advance_width;
        if i + 1 < chars.len() {
            w += tracking;
        }
    }
    w
}

/// Premultiplied Porter-Duff source-over glyph blend onto Pixmap.
#[allow(clippy::too_many_arguments)]
fn draw_text(
    pm: &mut Pixmap,
    fonts: &Fonts,
    cache: &mut HashMap<(u8, u32, char), (fontdue::Metrics, Vec<u8>)>,
    which: u8,
    px: f32,
    x: f32,
    baseline_y: f32,
    text: &str,
    col: (u8, u8, u8, u8),
    tracking: f32,
    clip: Option<(f32, f32, f32, f32)>,
) {
    let font = match which {
        0 => &fonts.display,
        2 => &fonts.body_bold,
        _ => &fonts.body,
    };
    let size_key = (px * 10.0).round() as u32;
    let pw = pm.width() as i32;
    let ph = pm.height() as i32;
    let data = pm.data_mut();
    let (cx0, cy0, cx1, cy1) = match clip {
        Some((lx, ly, lw, lh)) => (
            lx.max(0.0) as i32,
            ly.max(0.0) as i32,
            (lx + lw).min(pw as f32) as i32,
            (ly + lh).min(ph as f32) as i32,
        ),
        None => (0, 0, pw, ph),
    };

    let sr = col.0 as f32 / 255.0;
    let sg = col.1 as f32 / 255.0;
    let sb = col.2 as f32 / 255.0;
    let sa = col.3 as f32 / 255.0;

    let mut pen_x = x;
    for ch in text.chars() {
        let (metrics, bitmap) = cache
            .entry((which, size_key, ch))
            .or_insert_with(|| font.rasterize(ch, px));
        let gx = (pen_x + metrics.xmin as f32).round() as i32;
        let gy = (baseline_y - metrics.height as f32 - metrics.ymin as f32).round() as i32;
        let gw = metrics.width as i32;
        let gh = metrics.height as i32;
        for row in 0..gh {
            let py = gy + row;
            if py < cy0 || py >= cy1 {
                continue;
            }
            for col_i in 0..gw {
                let px_i = gx + col_i;
                if px_i < cx0 || px_i >= cx1 {
                    continue;
                }
                let cov = bitmap[(row * gw + col_i) as usize] as f32 / 255.0;
                if cov <= 0.002 {
                    continue;
                }
                let a = sa * cov;
                let idx = ((py * pw + px_i) * 4) as usize;
                // Existing pixel is premultiplied RGBA
                let da = data[idx + 3] as f32 / 255.0;
                let dr = data[idx] as f32 / 255.0;
                let dg = data[idx + 1] as f32 / 255.0;
                let db = data[idx + 2] as f32 / 255.0;
                let out_a = a + da * (1.0 - a);
                let out_r = sr * a + dr * (1.0 - a);
                let out_g = sg * a + dg * (1.0 - a);
                let out_b = sb * a + db * (1.0 - a);
                data[idx] = (out_r.clamp(0.0, 1.0) * 255.0).round() as u8;
                data[idx + 1] = (out_g.clamp(0.0, 1.0) * 255.0).round() as u8;
                data[idx + 2] = (out_b.clamp(0.0, 1.0) * 255.0).round() as u8;
                data[idx + 3] = (out_a.clamp(0.0, 1.0) * 255.0).round() as u8;
            }
        }
        pen_x += metrics.advance_width + tracking;
    }
}

fn draw_text_centered(
    pm: &mut Pixmap,
    fonts: &Fonts,
    cache: &mut HashMap<(u8, u32, char), (fontdue::Metrics, Vec<u8>)>,
    which: u8,
    px: f32,
    rx: f32,
    ry: f32,
    rw: f32,
    rh: f32,
    text: &str,
    col: (u8, u8, u8, u8),
) {
    let tw = measure_text(fonts, cache, which, px, text, 0.0);
    let tx = rx + (rw - tw) * 0.5;
    let baseline = ry + rh * 0.5 + px * 0.34;
    draw_text(pm, fonts, cache, which, px, tx, baseline, text, col, 0.0, None);
}

fn draw_wrapped(
    pm: &mut Pixmap,
    fonts: &Fonts,
    cache: &mut HashMap<(u8, u32, char), (fontdue::Metrics, Vec<u8>)>,
    which: u8,
    px: f32,
    x: f32,
    start_baseline: f32,
    max_w: f32,
    line_h: f32,
    text: &str,
    col: (u8, u8, u8, u8),
) -> f32 {
    let mut line = String::new();
    let mut y = start_baseline;
    for word in text.split_whitespace() {
        let candidate = if line.is_empty() {
            word.to_string()
        } else {
            format!("{} {}", line, word)
        };
        if measure_text(fonts, cache, which, px, &candidate, 0.0) <= max_w || line.is_empty() {
            line = candidate;
        } else {
            draw_text(pm, fonts, cache, which, px, x, y, &line, col, 0.0, None);
            y += line_h;
            line = word.to_string();
        }
    }
    if !line.is_empty() {
        draw_text(pm, fonts, cache, which, px, x, y, &line, col, 0.0, None);
        y += line_h;
    }
    y
}

#[allow(clippy::too_many_arguments)]
fn draw_button(
    pm: &mut Pixmap,
    ctx_hits: &mut Vec<HitRect>,
    fonts: &Fonts,
    cache: &mut HashMap<(u8, u32, char), (fontdue::Metrics, Vec<u8>)>,
    hovered: Option<HitId>,
    pressed: Option<HitId>,
    id: HitId,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    label: &str,
    px: f32,
    fill: (u8, u8, u8, u8),
    hfill: (u8, u8, u8, u8),
    pfill: (u8, u8, u8, u8),
    fg: (u8, u8, u8, u8),
    outline: Option<(u8, u8, u8, u8)>,
    enabled: bool,
) {
    let (bg, text_col) = if !enabled {
        (DISABLED_BG, DISABLED_FG)
    } else if pressed == Some(id) {
        (pfill, fg)
    } else if hovered == Some(id) {
        (hfill, fg)
    } else {
        (fill, fg)
    };
    fill_rrect(pm, x, y, w, h, r, bg);
    if let Some(oc) = outline {
        let ocol = if enabled { oc } else { DIVIDER };
        stroke_rrect(pm, x, y, w, h, r, 1.3, ocol);
    }
    draw_text_centered(pm, fonts, cache, 2, px, x, y, w, h, label, text_col);
    if enabled {
        ctx_hits.push(HitRect { id, x, y, w, h });
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_pill(
    pm: &mut Pixmap,
    ctx_hits: &mut Vec<HitRect>,
    fonts: &Fonts,
    cache: &mut HashMap<(u8, u32, char), (fontdue::Metrics, Vec<u8>)>,
    hovered: Option<HitId>,
    pressed: Option<HitId>,
    id: HitId,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    on: bool,
    px: f32,
) {
    let (bg, fg, label) = if on {
        let c = if pressed == Some(id) {
            MINT_PRESS
        } else if hovered == Some(id) {
            MINT_HOVER
        } else {
            MINT
        };
        (c, MINT_INK, "On")
    } else {
        let c = if pressed == Some(id) {
            SECONDARY_PRESS
        } else if hovered == Some(id) {
            SECONDARY_HOVER
        } else {
            SECONDARY
        };
        (c, WHITE, "Off")
    };
    fill_rrect(pm, x, y, w, h, h * 0.5, bg);
    draw_text_centered(pm, fonts, cache, 2, px, x, y, w, h, label, fg);
    ctx_hits.push(HitRect { id, x, y, w, h });
}

fn ensure_surface(ctx: &mut UiCtx, w: i32, h: i32) {
    if ctx.surf_w == w && ctx.surf_h == h && !ctx.bits.is_null() {
        return;
    }
    unsafe {
        if !ctx.hbm.is_null() {
            DeleteObject(ctx.hbm as _);
            ctx.hbm = std::ptr::null_mut();
        }
        if !ctx.hdc_mem.is_null() {
            DeleteDC(ctx.hdc_mem as _);
            ctx.hdc_mem = std::ptr::null_mut();
        }
        ctx.bits = std::ptr::null_mut();
    }
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            biSizeImage: 0,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        },
        bmiColors: [unsafe { std::mem::zeroed() }; 1],
    };
    unsafe {
        let hdc = CreateCompatibleDC(std::ptr::null_mut());
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let hbm = CreateDIBSection(hdc, &bmi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
        if !hbm.is_null() && !bits.is_null() {
            SelectObject(hdc, hbm);
            ctx.hdc_mem = hdc as _;
            ctx.hbm = hbm as _;
            ctx.bits = bits as *mut u32;
            ctx.surf_w = w;
            ctx.surf_h = h;
        } else if !hdc.is_null() {
            DeleteDC(hdc);
        }
    }
}

fn render_dashboard(ctx: &mut UiCtx) -> Option<Pixmap> {
    let w = ctx.win_w.max(320) as u32;
    let h = ctx.win_h.max(320) as u32;
    let s = ctx.scale;
    let mut pm = Pixmap::new(w, h)?;
    pm.fill(color(BG_GLASS));

    ctx.hits.clear();
    let wf = w as f32;
    let hf = h as f32;
    let pad = 26.0 * s;

    // --- Header ---
    let header_h = 78.0 * s;
    draw_text(
        &mut pm,
        &ctx.fonts,
        &mut ctx.glyph_cache,
        0,
        24.0 * s,
        pad,
        36.0 * s,
        APP_NAME,
        WHITE,
        0.0,
        None,
    );
    draw_text(
        &mut pm,
        &ctx.fonts,
        &mut ctx.glyph_cache,
        1,
        12.5 * s,
        pad,
        56.0 * s,
        &format!("Desktop Agent, version {}", VERSION),
        MUTED,
        0.0,
        None,
    );

    let running = ctx.state.server_running.load(Ordering::SeqCst);
    let btn_w = 136.0 * s;
    let btn_h = 40.0 * s;
    let btn_x = wf - pad - btn_w;
    let btn_y = 19.0 * s;
    if running {
        draw_button(
            &mut pm,
            &mut ctx.hits,
            &ctx.fonts,
            &mut ctx.glyph_cache,
            ctx.hovered,
            ctx.pressed,
            HitId::StartStopBridge,
            btn_x,
            btn_y,
            btn_w,
            btn_h,
            10.0 * s,
            "Stop Bridge",
            13.0 * s,
            SECONDARY,
            SECONDARY_HOVER,
            SECONDARY_PRESS,
            WHITE,
            Some(CARD_BORDER),
            true,
        );
    } else {
        draw_button(
            &mut pm,
            &mut ctx.hits,
            &ctx.fonts,
            &mut ctx.glyph_cache,
            ctx.hovered,
            ctx.pressed,
            HitId::StartStopBridge,
            btn_x,
            btn_y,
            btn_w,
            btn_h,
            10.0 * s,
            "Start Bridge",
            13.0 * s,
            MINT,
            MINT_HOVER,
            MINT_PRESS,
            MINT_INK,
            None,
            true,
        );
    }

    let st_label = if running {
        "Bridge active"
    } else {
        "Bridge stopped"
    };
    let st_col = if running { MINT } else { DANGER };
    let st_w = measure_text(&ctx.fonts, &mut ctx.glyph_cache, 2, 13.0 * s, st_label, 0.0);
    let st_x = btn_x - 18.0 * s - st_w;
    fill_rrect(&mut pm, st_x - 14.0 * s, 35.0 * s, 8.0 * s, 8.0 * s, 4.0 * s, st_col);
    draw_text(
        &mut pm,
        &ctx.fonts,
        &mut ctx.glyph_cache,
        0,
        13.0 * s,
        st_x,
        43.5 * s,
        st_label,
        st_col,
        0.0,
        None,
    );

    // Subtle header divider
    fill_rect(&mut pm, pad, header_h - 1.0, wf - pad * 2.0, 1.0, DIVIDER);

    // --- Bottom danger bar ---
    let danger_h = 62.0 * s;
    let danger_y = hf - danger_h;
    fill_rect(&mut pm, 0.0, danger_y, wf, danger_h, DANGER_BG);
    fill_rect(&mut pm, 0.0, danger_y, wf, 1.0, (70, 32, 38, 200));

    draw_button(
        &mut pm,
        &mut ctx.hits,
        &ctx.fonts,
        &mut ctx.glyph_cache,
        ctx.hovered,
        ctx.pressed,
        HitId::EmergencyDisconnect,
        pad,
        danger_y + 12.0 * s,
        178.0 * s,
        38.0 * s,
        9.0 * s,
        "Emergency disconnect",
        12.5 * s,
        DANGER_BTN,
        DANGER_BTN_HOVER,
        DANGER_BTN_PRESS,
        WHITE,
        None,
        true,
    );

    let kill_w = 166.0 * s;
    let kill_x = wf - pad - kill_w;
    draw_button(
        &mut pm,
        &mut ctx.hits,
        &ctx.fonts,
        &mut ctx.glyph_cache,
        ctx.hovered,
        ctx.pressed,
        HitId::KillSwitch,
        kill_x,
        danger_y + 12.0 * s,
        kill_w,
        38.0 * s,
        9.0 * s,
        "Kill switch: close",
        12.5 * s,
        (38, 18, 22, 200),
        (56, 26, 31, 220),
        (68, 30, 36, 235),
        (246, 170, 178, 255),
        Some((200, 92, 106, 210)),
        true,
    );
    let hk_text = "Ctrl+Alt+K";
    let hk_w = measure_text(&ctx.fonts, &mut ctx.glyph_cache, 1, 12.0 * s, hk_text, 0.0);
    draw_text(
        &mut pm,
        &ctx.fonts,
        &mut ctx.glyph_cache,
        1,
        12.0 * s,
        kill_x - 14.0 * s - hk_w,
        danger_y + 35.0 * s,
        hk_text,
        MUTED,
        0.0,
        None,
    );

    // --- Main two-column area ---
    let body_y = header_h + 16.0 * s;
    let gap = 18.0 * s;
    let content_w = wf - pad * 2.0;
    let left_w = (content_w * 0.40).clamp(260.0 * s, 390.0 * s);
    let right_x = pad + left_w + gap;
    let right_w = content_w - left_w - gap;

    // Left glass card: Pairing code + addresses
    let left_h = 304.0 * s;
    fill_rrect(&mut pm, pad, body_y, left_w, left_h, 14.0 * s, CARD_GLASS);
    stroke_rrect(&mut pm, pad, body_y, left_w, left_h, 14.0 * s, 1.0, CARD_BORDER);

    let lp = pad + 20.0 * s;
    let lw = left_w - 40.0 * s;
    draw_text(
        &mut pm,
        &ctx.fonts,
        &mut ctx.glyph_cache,
        0,
        15.0 * s,
        lp,
        body_y + 32.0 * s,
        "Pairing code",
        WHITE,
        0.0,
        None,
    );

    let code = ctx.state.pairing_code();
    draw_text(
        &mut pm,
        &ctx.fonts,
        &mut ctx.glyph_cache,
        0,
        40.0 * s,
        lp,
        body_y + 82.0 * s,
        &code,
        MINT,
        6.0 * s,
        None,
    );

    let half_w = (lw - 10.0 * s) * 0.5;
    draw_button(
        &mut pm,
        &mut ctx.hits,
        &ctx.fonts,
        &mut ctx.glyph_cache,
        ctx.hovered,
        ctx.pressed,
        HitId::CopyCode,
        lp,
        body_y + 100.0 * s,
        half_w,
        36.0 * s,
        9.0 * s,
        "Copy code",
        12.5 * s,
        SECONDARY,
        SECONDARY_HOVER,
        SECONDARY_PRESS,
        WHITE,
        Some(CARD_BORDER),
        true,
    );
    draw_button(
        &mut pm,
        &mut ctx.hits,
        &ctx.fonts,
        &mut ctx.glyph_cache,
        ctx.hovered,
        ctx.pressed,
        HitId::Regenerate,
        lp + half_w + 10.0 * s,
        body_y + 100.0 * s,
        half_w,
        36.0 * s,
        9.0 * s,
        "Regenerate",
        12.5 * s,
        SECONDARY,
        SECONDARY_HOVER,
        SECONDARY_PRESS,
        WHITE,
        Some(CARD_BORDER),
        true,
    );

    fill_rect(&mut pm, lp, body_y + 150.0 * s, lw, 1.0, DIVIDER);

    let port = ctx.state.cfg.lock().unwrap().port;
    let ips = ctx.state.cached_ips.lock().unwrap().clone();
    let mut iy = body_y + 172.0 * s;
    for ip in ips.iter().take(2) {
        draw_text(
            &mut pm,
            &ctx.fonts,
            &mut ctx.glyph_cache,
            1,
            12.0 * s,
            lp,
            iy,
            &format!("http://{}:{}", ip, port),
            WHITE,
            0.0,
            Some((lp, body_y, lw, left_h)),
        );
        iy += 18.0 * s;
    }
    if ips.is_empty() {
        draw_text(
            &mut pm,
            &ctx.fonts,
            &mut ctx.glyph_cache,
            1,
            12.0 * s,
            lp,
            iy,
            "No LAN/Tailscale IP found",
            MUTED,
            0.0,
            None,
        );
    }

    draw_button(
        &mut pm,
        &mut ctx.hits,
        &ctx.fonts,
        &mut ctx.glyph_cache,
        ctx.hovered,
        ctx.pressed,
        HitId::CopyConnectInfo,
        lp,
        body_y + 206.0 * s,
        lw,
        38.0 * s,
        9.0 * s,
        "Copy connect info",
        12.5 * s,
        SECONDARY,
        SECONDARY_HOVER,
        SECONDARY_PRESS,
        WHITE,
        Some(CARD_BORDER),
        true,
    );

    draw_wrapped(
        &mut pm,
        &ctx.fonts,
        &mut ctx.glyph_cache,
        1,
        11.0 * s,
        lp,
        body_y + 264.0 * s,
        lw,
        15.0 * s,
        "Only approved Tailscale devices with this pairing code can connect.",
        MUTED,
    );

    // Small status card under pairing code: Start with Windows + Approved folder
    let opt_y = body_y + left_h + 14.0 * s;
    let opt_h = 84.0 * s;
    fill_rrect(&mut pm, pad, opt_y, left_w, opt_h, 14.0 * s, CARD_GLASS);
    stroke_rrect(&mut pm, pad, opt_y, left_w, opt_h, 14.0 * s, 1.0, CARD_BORDER);
    draw_text(
        &mut pm,
        &ctx.fonts,
        &mut ctx.glyph_cache,
        2,
        12.5 * s,
        lp,
        opt_y + 30.0 * s,
        "Start with Windows",
        WHITE,
        0.0,
        None,
    );
    draw_text(
        &mut pm,
        &ctx.fonts,
        &mut ctx.glyph_cache,
        1,
        10.5 * s,
        lp,
        opt_y + 48.0 * s,
        "Open in tray after sign-in",
        MUTED,
        0.0,
        None,
    );
    let autostart = ctx.state.cfg.lock().unwrap().autostart_bridge;
    draw_pill(
        &mut pm,
        &mut ctx.hits,
        &ctx.fonts,
        &mut ctx.glyph_cache,
        ctx.hovered,
        ctx.pressed,
        HitId::Autostart,
        pad + left_w - 20.0 * s - 58.0 * s,
        opt_y + 24.0 * s,
        58.0 * s,
        28.0 * s,
        autostart,
        11.5 * s,
    );
    let folder = ctx.state.cfg.lock().unwrap().approved_folder.clone();
    draw_text(
        &mut pm,
        &ctx.fonts,
        &mut ctx.glyph_cache,
        1,
        10.0 * s,
        lp,
        opt_y + 70.0 * s,
        &format!("Folder: {}", folder),
        MUTED,
        0.0,
        Some((lp, opt_y, lw, opt_h)),
    );

    // Right glass card: Permissions + Pause/Resume
    let right_h = 402.0 * s;
    fill_rrect(&mut pm, right_x, body_y, right_w, right_h, 14.0 * s, CARD_GLASS);
    stroke_rrect(&mut pm, right_x, body_y, right_w, right_h, 14.0 * s, 1.0, CARD_BORDER);

    let rp = right_x + 20.0 * s;
    let rw = right_w - 40.0 * s;
    draw_text(
        &mut pm,
        &ctx.fonts,
        &mut ctx.glyph_cache,
        0,
        15.0 * s,
        rp,
        body_y + 30.0 * s,
        "Permissions (all default OFF)",
        WHITE,
        0.0,
        None,
    );

    let perms: [(&'static str, &str, &str, bool); 7] = [
        ("screen_sharing", "Screen Sharing", "Live stream and frame captures", false),
        ("screen_control", "Screen Control", "Mouse, keyboard, screenshots", false),
        ("files", "File Access", "Read/write inside approved folder only", false),
        ("apps", "App Launch", "List and open Start Menu apps", false),
        ("device", "Device Info", "Hostname, OS, memory, screen size", false),
        ("power", "Remote Power", "Shut down or cancel shutdown", false),
        ("shell", "Shell Commands (DANGEROUS)", "Runs commands on this PC", true),
    ];

    let mut ry = body_y + 44.0 * s;
    let row_h = 42.0 * s;
    for (idx, (key, title, desc, danger)) in perms.iter().enumerate() {
        let on = ctx.state.perm(key);
        let tcol = if *danger { DANGER } else { WHITE };
        draw_text(
            &mut pm,
            &ctx.fonts,
            &mut ctx.glyph_cache,
            2,
            12.5 * s,
            rp,
            ry + 17.0 * s,
            title,
            tcol,
            0.0,
            None,
        );
        draw_text(
            &mut pm,
            &ctx.fonts,
            &mut ctx.glyph_cache,
            1,
            10.5 * s,
            rp,
            ry + 33.0 * s,
            desc,
            MUTED,
            0.0,
            Some((rp, ry, rw - 70.0 * s, row_h)),
        );
        draw_pill(
            &mut pm,
            &mut ctx.hits,
            &ctx.fonts,
            &mut ctx.glyph_cache,
            ctx.hovered,
            ctx.pressed,
            HitId::Perm(key),
            rp + rw - 58.0 * s,
            ry + 7.0 * s,
            58.0 * s,
            28.0 * s,
            on,
            11.5 * s,
        );
        ry += row_h;
        if idx + 1 < perms.len() {
            fill_rect(&mut pm, rp, ry - 0.5, rw, 1.0, DIVIDER);
        }
    }

    // Pause / Resume Screen Share bar at bottom of Permissions card
    let pr_y = body_y + right_h - 54.0 * s;
    fill_rect(&mut pm, rp, pr_y - 6.0 * s, rw, 1.0, DIVIDER);
    let sharing_on = ctx.state.perm("screen_sharing");
    let paused = ctx.state.sharing_paused.load(Ordering::SeqCst);
    let (p_text, p_col) = if paused {
        ("PAUSED — screen hidden (403)", DANGER)
    } else if sharing_on {
        ("Sharing active — rainbow border", MINT)
    } else {
        ("Screen sharing is off", MUTED)
    };
    draw_text(
        &mut pm,
        &ctx.fonts,
        &mut ctx.glyph_cache,
        2,
        12.0 * s,
        rp,
        pr_y + 24.0 * s,
        p_text,
        p_col,
        0.0,
        Some((rp, pr_y, rw - 178.0 * s, 44.0 * s)),
    );
    let pb_w = 166.0 * s;
    let pb_x = rp + rw - pb_w;
    if paused {
        draw_button(
            &mut pm,
            &mut ctx.hits,
            &ctx.fonts,
            &mut ctx.glyph_cache,
            ctx.hovered,
            ctx.pressed,
            HitId::PauseResume,
            pb_x,
            pr_y + 4.0 * s,
            pb_w,
            34.0 * s,
            8.0 * s,
            "Resume Screen Share",
            11.5 * s,
            MINT,
            MINT_HOVER,
            MINT_PRESS,
            MINT_INK,
            None,
            true,
        );
    } else {
        draw_button(
            &mut pm,
            &mut ctx.hits,
            &ctx.fonts,
            &mut ctx.glyph_cache,
            ctx.hovered,
            ctx.pressed,
            HitId::PauseResume,
            pb_x,
            pr_y + 4.0 * s,
            pb_w,
            34.0 * s,
            8.0 * s,
            "Pause Screen Share",
            11.5 * s,
            SECONDARY,
            SECONDARY_HOVER,
            SECONDARY_PRESS,
            WHITE,
            Some(CARD_BORDER),
            sharing_on,
        );
    }

    // --- Activity Log card ---
    let log_card_y = body_y + right_h + 14.0 * s;
    let log_card_h = (danger_y - log_card_y - 14.0 * s).max(110.0 * s);
    fill_rrect(&mut pm, pad, log_card_y, content_w, log_card_h, 14.0 * s, CARD_GLASS);
    stroke_rrect(&mut pm, pad, log_card_y, content_w, log_card_h, 14.0 * s, 1.0, CARD_BORDER);
    draw_text(
        &mut pm,
        &ctx.fonts,
        &mut ctx.glyph_cache,
        0,
        13.5 * s,
        pad + 18.0 * s,
        log_card_y + 26.0 * s,
        "Activity log",
        WHITE,
        0.0,
        None,
    );
    let inner_x = pad + 16.0 * s;
    let inner_y = log_card_y + 36.0 * s;
    let inner_w = content_w - 32.0 * s;
    let inner_h = (log_card_h - 48.0 * s).max(50.0 * s);
    ctx.log_rect = (inner_x, inner_y, inner_w, inner_h);
    fill_rrect(&mut pm, inner_x, inner_y, inner_w, inner_h, 8.0 * s, LOG_BG);

    let line_h = 16.0 * s;
    let logs: Vec<String> = ctx.state.logs.lock().unwrap().iter().cloned().collect();
    let total_h = logs.len() as f32 * line_h + 10.0 * s;
    let prev_max = ctx.log_max_scroll;
    ctx.log_max_scroll = (total_h - inner_h).max(0.0);
    if ctx.log_scroll >= prev_max - 4.0 * s && !ctx.dragging_scroll {
        ctx.log_scroll = ctx.log_max_scroll;
    }
    ctx.log_scroll = ctx.log_scroll.clamp(0.0, ctx.log_max_scroll);

    let mut ly = inner_y + 18.0 * s - ctx.log_scroll;
    let sb_w = 8.0 * s;
    for line in &logs {
        if ly >= inner_y - line_h && ly <= inner_y + inner_h + line_h {
            draw_text(
                &mut pm,
                &ctx.fonts,
                &mut ctx.glyph_cache,
                1,
                11.0 * s,
                inner_x + 10.0 * s,
                ly,
                line,
                (212, 224, 214, 255),
                0.0,
                Some((inner_x + 4.0 * s, inner_y + 2.0 * s, inner_w - sb_w - 10.0 * s, inner_h - 4.0 * s)),
            );
        }
        ly += line_h;
    }

    // Sleek dark scrollbar
    if ctx.log_max_scroll > 0.0 {
        let track_x = inner_x + inner_w - sb_w - 4.0 * s;
        let track_y = inner_y + 4.0 * s;
        let track_h = inner_h - 8.0 * s;
        fill_rrect(&mut pm, track_x, track_y, sb_w, track_h, sb_w * 0.5, (24, 30, 24, 200));
        let ratio = (inner_h / total_h).clamp(0.12, 1.0);
        let thumb_h = (track_h * ratio).max(20.0 * s);
        let frac = ctx.log_scroll / ctx.log_max_scroll;
        let thumb_y = track_y + (track_h - thumb_h) * frac;
        let thumb_col = if ctx.dragging_scroll || ctx.hovered == Some(HitId::LogScrollbar) {
            (108, 128, 110, 240)
        } else {
            (64, 78, 66, 225)
        };
        fill_rrect(&mut pm, track_x, thumb_y, sb_w, thumb_h, sb_w * 0.5, thumb_col);
        ctx.hits.push(HitRect {
            id: HitId::LogScrollbar,
            x: track_x - 3.0 * s,
            y: track_y,
            w: sb_w + 6.0 * s,
            h: track_h,
        });
    }

    // Toast feedback (e.g. "Copied!")
    if let Some((msg, at)) = &ctx.toast {
        if at.elapsed().as_secs_f32() < 1.8 {
            let tw = measure_text(&ctx.fonts, &mut ctx.glyph_cache, 2, 12.0 * s, msg, 0.0) + 28.0 * s;
            let tx = (wf - tw) * 0.5;
            let ty = header_h + 10.0 * s;
            fill_rrect(&mut pm, tx, ty, tw, 30.0 * s, 15.0 * s, MINT);
            draw_text_centered(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 2, 12.0 * s, tx, ty, tw, 30.0 * s, msg, MINT_INK);
        } else {
            ctx.toast = None;
        }
    }

    // --- Remote Power Confirmation Modal ---
    if ctx.power_modal_open {
        ctx.hits.clear();
        fill_rect(&mut pm, 0.0, 0.0, wf, hf, (0, 0, 0, 150));
        let mw = 440.0 * s;
        let mh = 224.0 * s;
        let mx = (wf - mw) * 0.5;
        let my = (hf - mh) * 0.5;
        fill_rrect(&mut pm, mx, my, mw, mh, 14.0 * s, (18, 22, 18, 248));
        stroke_rrect(&mut pm, mx, my, mw, mh, 14.0 * s, 1.4, (200, 92, 106, 220));
        draw_text(
            &mut pm,
            &ctx.fonts,
            &mut ctx.glyph_cache,
            0,
            16.0 * s,
            mx + 24.0 * s,
            my + 40.0 * s,
            "Remote power is not needed",
            DANGER,
            0.0,
            None,
        );
        draw_wrapped(
            &mut pm,
            &ctx.fonts,
            &mut ctx.glyph_cache,
            1,
            12.0 * s,
            mx + 24.0 * s,
            my + 70.0 * s,
            mw - 48.0 * s,
            18.0 * s,
            "It lets the connected AI shut down this PC or cancel a shutdown. Most users never need this — keep it Off unless you specifically want remote shutdown.",
            WHITE,
        );
        draw_button(
            &mut pm,
            &mut ctx.hits,
            &ctx.fonts,
            &mut ctx.glyph_cache,
            ctx.hovered,
            ctx.pressed,
            HitId::PowerConfirmEnable,
            mx + mw - 24.0 * s - 134.0 * s - 10.0 * s - 132.0 * s,
            my + mh - 56.0 * s,
            132.0 * s,
            36.0 * s,
            9.0 * s,
            "Enable anyway",
            12.0 * s,
            (38, 18, 22, 230),
            (56, 26, 31, 240),
            (68, 30, 36, 245),
            (246, 170, 178, 255),
            Some((200, 92, 106, 210)),
            true,
        );
        draw_button(
            &mut pm,
            &mut ctx.hits,
            &ctx.fonts,
            &mut ctx.glyph_cache,
            ctx.hovered,
            ctx.pressed,
            HitId::PowerConfirmCancel,
            mx + mw - 24.0 * s - 134.0 * s,
            my + mh - 56.0 * s,
            134.0 * s,
            36.0 * s,
            9.0 * s,
            "Keep Off",
            12.0 * s,
            MINT,
            MINT_HOVER,
            MINT_PRESS,
            MINT_INK,
            None,
            true,
        );
    }

    Some(pm)
}

fn blit_pixmap(hwnd: HWND, ctx: &mut UiCtx, pm: &Pixmap) {
    let w = pm.width() as i32;
    let h = pm.height() as i32;
    ensure_surface(ctx, w, h);
    if ctx.bits.is_null() {
        return;
    }
    let src = pm.data();
    let dst = unsafe { std::slice::from_raw_parts_mut(ctx.bits, (w * h) as usize) };
    // tiny-skia is premultiplied RGBA; Win32 DIBSection expects premultiplied BGRA
    for (i, px) in src.chunks_exact(4).enumerate() {
        let r = px[0] as u32;
        let g = px[1] as u32;
        let b = px[2] as u32;
        let a = px[3] as u32;
        dst[i] = (a << 24) | (r << 16) | (g << 8) | b;
    }
    let mut ps: PAINTSTRUCT = unsafe { std::mem::zeroed() };
    unsafe {
        let hdc = BeginPaint(hwnd, &mut ps);
        BitBlt(hdc, 0, 0, w, h, ctx.hdc_mem as _, 0, 0, SRCCOPY);
        EndPaint(hwnd, &ps);
    }
}

fn find_hit(hits: &[HitRect], x: f32, y: f32) -> Option<HitId> {
    for h in hits.iter().rev() {
        if x >= h.x && x <= h.x + h.w && y >= h.y && y <= h.y + h.h {
            return Some(h.id);
        }
    }
    None
}

fn handle_click(hwnd: HWND, ctx: &mut UiCtx, id: HitId) {
    match id {
        HitId::StartStopBridge => {
            if ctx.state.server_running.load(Ordering::SeqCst) {
                stop_server(&ctx.state);
            } else if let Err(e) = start_server(ctx.state.clone()) {
                ctx.state.log(format!("Server start failed: {}", e));
            }
        }
        HitId::CopyCode => {
            let code = ctx.state.pairing_code();
            clipboard_set_text(&code);
            ctx.toast = Some(("Pairing code copied".to_string(), std::time::Instant::now()));
        }
        HitId::Regenerate => {
            ctx.state.regenerate_code();
            ctx.toast = Some(("Code regenerated".to_string(), std::time::Instant::now()));
        }
        HitId::CopyConnectInfo => {
            let port = ctx.state.cfg.lock().unwrap().port;
            let code = ctx.state.pairing_code();
            let mut lines = vec![
                format!("Connect to {} (PC):", APP_NAME),
                format!("Pairing code: {}", code),
            ];
            for ip in ctx.state.cached_ips.lock().unwrap().iter() {
                lines.push(format!("http://{}:{}", ip, port));
            }
            lines.push("Header: X-Bridge-Token: <pairing code>".to_string());
            clipboard_set_text(&lines.join("\n"));
            ctx.state.log("Connect info copied to clipboard.");
            ctx.toast = Some(("Connect info copied".to_string(), std::time::Instant::now()));
        }
        HitId::Perm(key) => {
            let cur = ctx.state.perm(key);
            if key == "power" && !cur {
                ctx.power_modal_open = true;
            } else {
                ctx.state.set_perm(key, !cur);
                update_tray_tooltip(hwnd, ctx);
            }
        }
        HitId::PowerConfirmCancel => {
            ctx.power_modal_open = false;
        }
        HitId::PowerConfirmEnable => {
            ctx.power_modal_open = false;
            ctx.state.set_perm("power", true);
        }
        HitId::PauseResume => {
            let paused = ctx.state.sharing_paused.load(Ordering::SeqCst);
            if ctx.state.perm("screen_sharing") || paused {
                ctx.state.set_sharing_paused(!paused, "dashboard button");
                update_tray_tooltip(hwnd, ctx);
            }
        }
        HitId::Autostart => {
            let new_val = {
                let mut cfg = ctx.state.cfg.lock().unwrap();
                cfg.autostart_bridge = !cfg.autostart_bridge;
                save_config(&cfg);
                cfg.autostart_bridge
            };
            let res = ensure_windows_autostart(new_val);
            ctx.state.log(format!(
                "Start with Windows -> {} ({})",
                if new_val { "ON" } else { "OFF" },
                if res.is_ok() { "ok" } else { "err" }
            ));
        }
        HitId::EmergencyDisconnect => {
            ctx.state.sharing_paused.store(false, Ordering::SeqCst);
            ctx.state.set_perm("screen_control", false);
            ctx.state.set_perm("screen_sharing", false);
            stop_server(&ctx.state);
            ctx.state.regenerate_code();
            ctx.state.log("EMERGENCY DISCONNECT: server stopped, sharing+control OFF, code regenerated.");
            ctx.toast = Some(("Disconnected & code changed".to_string(), std::time::Instant::now()));
            update_tray_tooltip(hwnd, ctx);
        }
        HitId::KillSwitch => {
            quit_completely(hwnd, ctx, "dashboard kill switch");
        }
        HitId::LogScrollbar => {}
    }
}

fn quit_completely(hwnd: HWND, ctx: &mut UiCtx, source: &str) {
    ctx.state.quitting.store(true, Ordering::SeqCst);
    ctx.state.sharing_paused.store(true, Ordering::SeqCst);
    ctx.state.set_perm("screen_control", false);
    ctx.state.set_perm("screen_sharing", false);
    stop_server(&ctx.state);
    ctx.state
        .log(format!("EXIT ({}): shutting down completely.", source));
    remove_tray_icon(hwnd, ctx);
    unsafe {
        let bh = *ctx.state.border_hwnd.lock().unwrap();
        if bh != 0 {
            DestroyWindow(bh as _);
        }
        PostQuitMessage(0);
    }
    std::process::exit(0);
}

fn add_tray_icon(hwnd: HWND, ctx: &mut UiCtx) {
    let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = TRAY_ID;
    nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    nid.uCallbackMessage = WM_TRAY_ICON;
    nid.hIcon = ctx.icon_small;
    let tip = wide(&format!("{} {}", APP_NAME, VERSION));
    let n = tip.len().min(nid.szTip.len());
    nid.szTip[..n].copy_from_slice(&tip[..n]);
    unsafe {
        Shell_NotifyIconW(NIM_ADD, &nid);
    }
    ctx.tray_added = true;
}

fn update_tray_tooltip(hwnd: HWND, ctx: &UiCtx) {
    if !ctx.tray_added {
        return;
    }
    let status = if ctx.state.sharing_paused.load(Ordering::SeqCst) {
        "PAUSED"
    } else if ctx.state.perm("screen_sharing") {
        "Sharing ON"
    } else {
        "Ready"
    };
    let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = TRAY_ID;
    nid.uFlags = NIF_TIP;
    let tip = wide(&format!("{} — {}", APP_NAME, status));
    let n = tip.len().min(nid.szTip.len());
    nid.szTip[..n].copy_from_slice(&tip[..n]);
    unsafe {
        Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

fn remove_tray_icon(hwnd: HWND, ctx: &mut UiCtx) {
    if !ctx.tray_added {
        return;
    }
    let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = TRAY_ID;
    unsafe {
        Shell_NotifyIconW(NIM_DELETE, &nid);
    }
    ctx.tray_added = false;
}

fn show_tray_menu(hwnd: HWND, ctx: &mut UiCtx) {
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        let open_txt = wide("Open Dashboard");
        let paused = ctx.state.sharing_paused.load(Ordering::SeqCst);
        let pause_txt = wide(if paused {
            "Resume Screen Share"
        } else {
            "Pause Screen Share"
        });
        let quit_txt = wide("Quit Completely");
        AppendMenuW(menu, MF_STRING, IDM_OPEN, open_txt.as_ptr());
        AppendMenuW(menu, MF_STRING, IDM_PAUSE, pause_txt.as_ptr());
        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
        AppendMenuW(menu, MF_STRING, IDM_QUIT, quit_txt.as_ptr());

        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(
            menu,
            TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RETURNCMD | TPM_NONOTIFY,
            pt.x,
            pt.y,
            0,
            hwnd,
            std::ptr::null(),
        ) as usize;
        DestroyMenu(menu);

        match cmd {
            IDM_OPEN => {
                ShowWindow(hwnd, SW_SHOW);
                ShowWindow(hwnd, SW_RESTORE);
                SetForegroundWindow(hwnd);
            }
            IDM_PAUSE => {
                let p = ctx.state.sharing_paused.load(Ordering::SeqCst);
                ctx.state.set_sharing_paused(!p, "tray menu");
                update_tray_tooltip(hwnd, ctx);
            }
            IDM_QUIT => {
                quit_completely(hwnd, ctx, "tray menu");
            }
            _ => {}
        }
    }
}

unsafe extern "system" fn wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_SIZE => {
            if let Some(m) = UI_STATE.get() {
                if let Ok(mut g) = m.lock() {
                    if let Some(ctx) = g.as_mut() {
                        let mut rc: RECT = std::mem::zeroed();
                        GetClientRect(hwnd, &mut rc);
                        ctx.win_w = (rc.right - rc.left).max(1);
                        ctx.win_h = (rc.bottom - rc.top).max(1);
                        let dpi = GetDpiForWindow(hwnd);
                        if dpi > 0 {
                            ctx.scale = dpi as f32 / 96.0;
                        }
                    }
                }
            }
            InvalidateRect(hwnd, std::ptr::null(), 0);
            0
        }
        WM_APP_REFRESH => {
            if let Some(m) = UI_STATE.get() {
                if let Ok(mut g) = m.lock() {
                    if let Some(ctx) = g.as_mut() {
                        update_tray_tooltip(hwnd, ctx);
                    }
                }
            }
            InvalidateRect(hwnd, std::ptr::null(), 0);
            0
        }
        WM_PAINT => {
            if let Some(m) = UI_STATE.get() {
                if let Ok(mut g) = m.lock() {
                    if let Some(ctx) = g.as_mut() {
                        if let Some(pm) = render_dashboard(ctx) {
                            blit_pixmap(hwnd, ctx, &pm);
                        }
                    }
                }
            }
            0
        }
        WM_MOUSEMOVE => {
            let x = (lparam & 0xFFFF) as i16 as f32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as f32;
            let mut need_repaint = false;
            if let Some(m) = UI_STATE.get() {
                if let Ok(mut g) = m.lock() {
                    if let Some(ctx) = g.as_mut() {
                        if ctx.dragging_scroll && ctx.log_max_scroll > 0.0 {
                            let dy = y - ctx.scroll_drag_start_y;
                            let track_h = ctx.log_rect.3.max(1.0);
                            let ratio = dy / track_h;
                            ctx.log_scroll = (ctx.scroll_drag_start_val
                                + ratio * ctx.log_max_scroll)
                                .clamp(0.0, ctx.log_max_scroll);
                            need_repaint = true;
                        } else {
                            let h = find_hit(&ctx.hits, x, y);
                            if h != ctx.hovered {
                                ctx.hovered = h;
                                need_repaint = true;
                            }
                            let cur_id = if h.is_some() { IDC_HAND } else { IDC_ARROW };
                            SetCursor(LoadCursorW(std::ptr::null_mut(), cur_id));
                        }
                    }
                }
            }
            if need_repaint {
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
            0
        }
        WM_LBUTTONDOWN => {
            let x = (lparam & 0xFFFF) as i16 as f32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as f32;
            if let Some(m) = UI_STATE.get() {
                if let Ok(mut g) = m.lock() {
                    if let Some(ctx) = g.as_mut() {
                        let h = find_hit(&ctx.hits, x, y);
                        if h == Some(HitId::LogScrollbar) {
                            ctx.dragging_scroll = true;
                            ctx.scroll_drag_start_y = y;
                            ctx.scroll_drag_start_val = ctx.log_scroll;
                        }
                        ctx.pressed = h;
                    }
                }
            }
            InvalidateRect(hwnd, std::ptr::null(), 0);
            0
        }
        WM_LBUTTONUP => {
            let x = (lparam & 0xFFFF) as i16 as f32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as f32;
            if let Some(m) = UI_STATE.get() {
                if let Ok(mut g) = m.lock() {
                    if let Some(ctx) = g.as_mut() {
                        ctx.dragging_scroll = false;
                        let was = ctx.pressed.take();
                        let now_hit = find_hit(&ctx.hits, x, y);
                        if let Some(id) = was {
                            if now_hit == Some(id) {
                                handle_click(hwnd, ctx, id);
                            }
                        }
                    }
                }
            }
            InvalidateRect(hwnd, std::ptr::null(), 0);
            0
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam >> 16) & 0xFFFF) as i16 as f32;
            if let Some(m) = UI_STATE.get() {
                if let Ok(mut g) = m.lock() {
                    if let Some(ctx) = g.as_mut() {
                        let step = (-delta / 120.0) * 48.0 * ctx.scale;
                        ctx.log_scroll = (ctx.log_scroll + step).clamp(0.0, ctx.log_max_scroll);
                    }
                }
            }
            InvalidateRect(hwnd, std::ptr::null(), 0);
            0
        }
        WM_TRAY_ICON => {
            let ev = (lparam & 0xFFFF) as u32;
            match ev {
                WM_LBUTTONDBLCLK => {
                    ShowWindow(hwnd, SW_SHOW);
                    ShowWindow(hwnd, SW_RESTORE);
                    SetForegroundWindow(hwnd);
                }
                WM_RBUTTONUP => {
                    if let Some(m) = UI_STATE.get() {
                        if let Ok(mut g) = m.lock() {
                            if let Some(ctx) = g.as_mut() {
                                show_tray_menu(hwnd, ctx);
                            }
                        }
                    }
                }
                _ => {}
            }
            0
        }
        WM_CLOSE => {
            // Close button (X) hides to system tray instead of exiting!
            // Release offscreen surface & glyph cache to keep idle RAM low.
            ShowWindow(hwnd, SW_HIDE);
            if let Some(m) = UI_STATE.get() {
                if let Ok(mut g) = m.lock() {
                    if let Some(ctx) = g.as_mut() {
                        if !ctx.hbm.is_null() {
                            DeleteObject(ctx.hbm as _);
                            ctx.hbm = std::ptr::null_mut();
                        }
                        if !ctx.hdc_mem.is_null() {
                            DeleteDC(ctx.hdc_mem as _);
                            ctx.hdc_mem = std::ptr::null_mut();
                        }
                        ctx.bits = std::ptr::null_mut();
                        ctx.surf_w = 0;
                        ctx.surf_h = 0;
                        ctx.glyph_cache.clear();
                    }
                }
            }
            trim_working_set();
            0
        }
        WM_DESTROY => {
            if let Some(m) = UI_STATE.get() {
                if let Ok(mut g) = m.lock() {
                    if let Some(ctx) = g.as_mut() {
                        remove_tray_icon(hwnd, ctx);
                        if !ctx.hbm.is_null() {
                            DeleteObject(ctx.hbm as _);
                            ctx.hbm = std::ptr::null_mut();
                        }
                        if !ctx.hdc_mem.is_null() {
                            DeleteDC(ctx.hdc_mem as _);
                            ctx.hdc_mem = std::ptr::null_mut();
                        }
                        if !ctx.icon_big.is_null() {
                            DestroyIcon(ctx.icon_big);
                        }
                        if !ctx.icon_small.is_null() {
                            DestroyIcon(ctx.icon_small);
                        }
                    }
                }
            }
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

pub fn create_dashboard_window(state: Arc<AppState>) -> HWND {
    let font_opts = FontSettings {
        scale: 20.0,
        ..FontSettings::default()
    };
    let fonts = Fonts {
        display: Font::from_bytes(FONT_DISPLAY_BYTES, font_opts)
            .expect("bundled SpaceGrotesk font"),
        body: Font::from_bytes(FONT_BODY_BYTES, font_opts)
            .expect("bundled Inter font"),
        body_bold: Font::from_bytes(FONT_BODY_BOLD_BYTES, font_opts)
            .expect("bundled Inter-Bold font"),
    };
    let icon_big = load_icon_from_ico_bytes(ICON_ICO_BYTES, 48);
    let icon_small = load_icon_from_ico_bytes(ICON_ICO_BYTES, 16);

    let (sw, sh) = screen_size();
    let init_w = 980.min(sw - 60);
    let init_h = 740.min(sh - 80);

    let _ = UI_STATE.set(std::sync::Mutex::new(Some(UiCtx {
        state: state.clone(),
        fonts,
        glyph_cache: HashMap::new(),
        hits: Vec::new(),
        hovered: None,
        pressed: None,
        scale: 1.0,
        win_w: init_w,
        win_h: init_h,
        log_scroll: 0.0,
        log_max_scroll: 0.0,
        log_rect: (0.0, 0.0, 0.0, 0.0),
        dragging_scroll: false,
        scroll_drag_start_y: 0.0,
        scroll_drag_start_val: 0.0,
        power_modal_open: false,
        toast: None,
        icon_big,
        icon_small,
        tray_added: false,
        hdc_mem: std::ptr::null_mut(),
        hbm: std::ptr::null_mut(),
        bits: std::ptr::null_mut(),
        surf_w: 0,
        surf_h: 0,
    })));

    let class_name = wide("MuseConnectRustDashboard");
    let hinst = unsafe { GetModuleHandleW(std::ptr::null()) };
    let wc = WNDCLASSW {
        style: 0,
        lpfnWndProc: Some(wndproc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinst,
        hIcon: icon_big,
        hCursor: unsafe { LoadCursorW(std::ptr::null_mut(), IDC_ARROW) },
        hbrBackground: std::ptr::null_mut(),
        lpszMenuName: std::ptr::null(),
        lpszClassName: class_name.as_ptr(),
    };

    unsafe {
        RegisterClassW(&wc);
        let x = ((sw - init_w) / 2).max(0);
        let y = ((sh - init_h) / 2).max(0);
        let title = wide(&format!("{} {}", APP_NAME, VERSION));
        let hwnd = CreateWindowExW(
            WS_EX_APPWINDOW,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPEDWINDOW,
            x,
            y,
            init_w,
            init_h,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinst,
            std::ptr::null(),
        );
        if !hwnd.is_null() {
            if !icon_big.is_null() {
                windows_sys::Win32::UI::WindowsAndMessaging::SendMessageW(
                    hwnd, WM_SETICON, 1, icon_big as isize,
                );
            }
            if !icon_small.is_null() {
                windows_sys::Win32::UI::WindowsAndMessaging::SendMessageW(
                    hwnd, WM_SETICON, 0, icon_small as isize,
                );
            }
            enable_glass_blur(hwnd);
            let dpi = GetDpiForWindow(hwnd);
            let scale = if dpi > 0 { dpi as f32 / 96.0 } else { 1.0 };
            let target_w = ((920.0 * scale) as i32).min(sw - 60);
            let target_h = ((720.0 * scale) as i32).min(sh - 80);
            let tx = ((sw - target_w) / 2).max(0);
            let ty = ((sh - target_h) / 2).max(0);
            SetWindowPos(hwnd, HWND_TOP, tx, ty, target_w, target_h, 0);

            *state.ui_hwnd.lock().unwrap() = hwnd as isize;
            if let Some(m) = UI_STATE.get() {
                if let Ok(mut g) = m.lock() {
                    if let Some(ctx) = g.as_mut() {
                        ctx.scale = scale;
                        let mut rc: RECT = std::mem::zeroed();
                        GetClientRect(hwnd, &mut rc);
                        ctx.win_w = (rc.right - rc.left).max(1);
                        ctx.win_h = (rc.bottom - rc.top).max(1);
                        add_tray_icon(hwnd, ctx);
                    }
                }
            }
            // Check window rect debug
            let mut wr: RECT = std::mem::zeroed();
            GetWindowRect(hwnd, &mut wr);
            ShowWindow(hwnd, SW_SHOW);
            InvalidateRect(hwnd, std::ptr::null(), 0);
        }
        hwnd
    }
}
