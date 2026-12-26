use crate::config::APP_NAME;
use crate::server::stop_server;
use crate::state::{AppState, WM_APP_PILL_SYNC, WM_APP_REFRESH};
use crate::ui::{FONT_BODY_BOLD_BYTES, FONT_BODY_BYTES, FONT_DISPLAY_BYTES};
use crate::win32::{clipboard_set_text, screen_size, wide};
use fontdue::{Font, FontSettings};
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, OnceLock};
use std::time::Instant;
use tiny_skia::{Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, EndPaint,
    InvalidateRect, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
    PAINTSTRUCT, SRCCOPY,
};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetClientRect, GetCursorPos, GetWindowRect, KillTimer,
    LoadCursorW, RegisterClassW, SetCursor, SetForegroundWindow, SetTimer,
    SetWindowDisplayAffinity, SetWindowPos, ShowWindow, SystemParametersInfoW, HWND_TOPMOST,
    IDC_ARROW, IDC_HAND, SPI_GETWORKAREA, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE,
    SW_RESTORE, SW_SHOW, SW_SHOWNOACTIVATE, WM_DESTROY, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_PAINT, WM_SIZE, WM_TIMER, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};

const WDA_EXCLUDEFROMCAPTURE: u32 = 0x0000_0011;
const ANIM_TIMER_ID: usize = 11;
const ANIM_TICK_MS: u32 = 16;

// Base logical sizes (multiplied by DPI scale)
const PILL_BASE_W: f32 = 388.0;
const PILL_BASE_H: f32 = 54.0;
// Panel contents: 10 (top gap) + 32 (status) + 10 + 36 (btn1) + 8 + 36 (btn2) + 8 + 36 (btn3) + 14 (bottom pad) = 190
const PANEL_EXTRA_H: f32 = 190.0;

// Smooth palette (exact values matching dashboard & inspected Smooth screenshot)
const BG_HEX_BGR: u32 = 0x000A_0D0A; // #0a0d0a BGR COLORREF
const BG_GLASS: (u8, u8, u8, u8) = (10, 13, 10, 232); // deep black with Acrylic blur
const CARD_SURFACE: (u8, u8, u8, u8) = (25, 29, 25, 240); // #191d19
const SECONDARY: (u8, u8, u8, u8) = (36, 40, 36, 244);
const SECONDARY_HOVER: (u8, u8, u8, u8) = (50, 56, 50, 248);
const SECONDARY_PRESS: (u8, u8, u8, u8) = (28, 32, 28, 248);
const MINT: (u8, u8, u8, u8) = (129, 218, 133, 255); // #81da85
const MINT_HOVER: (u8, u8, u8, u8) = (150, 228, 154, 255);
const MINT_PRESS: (u8, u8, u8, u8) = (106, 196, 110, 255);
const MINT_INK: (u8, u8, u8, u8) = (16, 16, 20, 255); // #101014
const TEXT_PRIMARY: (u8, u8, u8, u8) = (246, 246, 248, 255); // #f6f6f8
const TEXT_DIM: (u8, u8, u8, u8) = (255, 255, 255, 168); // white @ 0.66
const ROW_DIVIDER: (u8, u8, u8, u8) = (255, 255, 255, 18);
const PAUSED_GREY: (u8, u8, u8, u8) = (142, 146, 142, 255);
const PAUSED_OUTLINE: (u8, u8, u8, u8) = (112, 116, 112, 175);
const STOP_BTN: (u8, u8, u8, u8) = (206, 54, 54, 255);
const STOP_BTN_HOVER: (u8, u8, u8, u8) = (224, 72, 72, 255);
const STOP_BTN_PRESS: (u8, u8, u8, u8) = (176, 40, 40, 255);
const DISABLED_BG: (u8, u8, u8, u8) = (30, 34, 30, 200);
const DISABLED_FG: (u8, u8, u8, u8) = (110, 116, 110, 255);

// Spring parameters (same feel as dashboard)
const FEEDBACK_OMEGA: f32 = 32.0;
const FEEDBACK_ZETA: f32 = 1.0;
const PANEL_OPEN_OMEGA: f32 = 15.0;
const PANEL_OPEN_ZETA: f32 = 0.78;
const PANEL_CLOSE_OMEGA: f32 = 19.0;
const PANEL_CLOSE_ZETA: f32 = 1.0;
const STATE_FADE_OMEGA: f32 = 18.0;
const STATE_FADE_ZETA: f32 = 1.0;
const PRESS_SHRINK: f32 = 0.06;

#[derive(Clone, Copy)]
struct SpringVal {
    pos: f32,
    vel: f32,
    target: f32,
    omega: f32,
    zeta: f32,
}

impl SpringVal {
    fn new(val: f32, omega: f32, zeta: f32) -> Self {
        Self {
            pos: val,
            vel: 0.0,
            target: val,
            omega,
            zeta,
        }
    }

    fn set_target(&mut self, target: f32, omega: f32, zeta: f32) {
        self.target = target;
        self.omega = omega;
        self.zeta = zeta;
    }

    fn is_settled(&self) -> bool {
        (self.pos - self.target).abs() < 0.0005 && self.vel.abs() < 0.002
    }

    fn step(&mut self, dt: f32) {
        if self.is_settled() {
            self.pos = self.target;
            self.vel = 0.0;
            return;
        }
        let sub = 4;
        let h = dt.clamp(0.0, 0.05) / sub as f32;
        let w2 = self.omega * self.omega;
        let c = 2.0 * self.zeta * self.omega;
        for _ in 0..sub {
            let acc = -w2 * (self.pos - self.target) - c * self.vel;
            self.vel += acc * h;
            self.pos += self.vel * h;
        }
        if self.is_settled() {
            self.pos = self.target;
            self.vel = 0.0;
        }
    }
}

struct HitAnim {
    hover: SpringVal,
    press: SpringVal,
}

impl HitAnim {
    fn new() -> Self {
        Self {
            hover: SpringVal::new(0.0, FEEDBACK_OMEGA, FEEDBACK_ZETA),
            press: SpringVal::new(0.0, FEEDBACK_OMEGA, FEEDBACK_ZETA),
        }
    }

    fn is_settled(&self) -> bool {
        self.hover.is_settled() && self.press.is_settled()
    }

    fn step(&mut self, dt: f32) {
        self.hover.step(dt);
        self.press.step(dt);
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum HitId {
    PillBody,
    PauseBtn,
    StopBtn,
    PanelPause,
    PanelCopyInfo,
    PanelOpenDash,
}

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

struct PillCtx {
    state: Arc<AppState>,
    fonts: Fonts,
    glyph_cache: HashMap<(u8, u32, char), (fontdue::Metrics, Vec<u8>)>,
    hits: Vec<HitRect>,
    anims: HashMap<HitId, HitAnim>,
    hovered: Option<HitId>,
    pressed: Option<HitId>,
    scale: f32,
    win_w: i32,
    win_h: i32,
    pos_x: i32,
    pos_y: i32,
    has_pos: bool,
    visible: bool,
    expanded: bool,
    expand_anim: SpringVal,
    pause_mix: SpringVal, // 0.0 = active mint, 1.0 = paused grey
    drag_active: bool,
    drag_moved: bool,
    drag_start_pt: (i32, i32),
    drag_start_win: (i32, i32),
    toast: Option<(String, Instant)>,
    timer_active: bool,
    last_tick: Instant,
    hdc_mem: *mut core::ffi::c_void,
    hbm: *mut core::ffi::c_void,
    bits: *mut u32,
    surf_w: i32,
    surf_h: i32,
}

unsafe impl Send for PillCtx {}
unsafe impl Sync for PillCtx {}

static PILL_STATE: OnceLock<std::sync::Mutex<Option<PillCtx>>> = OnceLock::new();

fn lerp_u8(a: u8, b: u8, t: f32) -> u8 {
    let t = t.clamp(0.0, 1.0);
    (a as f32 + (b as f32 - a as f32) * t).round().clamp(0.0, 255.0) as u8
}

fn lerp_col(a: (u8, u8, u8, u8), b: (u8, u8, u8, u8), t: f32) -> (u8, u8, u8, u8) {
    (
        lerp_u8(a.0, b.0, t),
        lerp_u8(a.1, b.1, t),
        lerp_u8(a.2, b.2, t),
        lerp_u8(a.3, b.3, t),
    )
}

fn color(c: (u8, u8, u8, u8)) -> Color {
    Color::from_rgba8(c.0, c.1, c.2, c.3)
}

fn ensure_timer(hwnd: HWND, ctx: &mut PillCtx) {
    if !ctx.timer_active {
        ctx.last_tick = Instant::now();
        unsafe {
            SetTimer(hwnd, ANIM_TIMER_ID, ANIM_TICK_MS, None);
        }
        ctx.timer_active = true;
    }
}

fn stop_timer(hwnd: HWND, ctx: &mut PillCtx) {
    if ctx.timer_active {
        unsafe {
            KillTimer(hwnd, ANIM_TIMER_ID);
        }
        ctx.timer_active = false;
    }
}

fn get_anim(ctx: &PillCtx, id: HitId) -> (f32, f32) {
    match ctx.anims.get(&id) {
        Some(a) => (a.hover.pos.clamp(0.0, 1.0), a.press.pos.clamp(0.0, 1.2)),
        None => (0.0, 0.0),
    }
}

fn set_hover_press(hwnd: HWND, ctx: &mut PillCtx, nh: Option<HitId>, np: Option<HitId>) {
    let mut changed = false;
    if nh != ctx.hovered {
        if let Some(old) = ctx.hovered {
            ctx.anims
                .entry(old)
                .or_insert_with(HitAnim::new)
                .hover
                .set_target(0.0, FEEDBACK_OMEGA, FEEDBACK_ZETA);
            changed = true;
        }
        if let Some(id) = nh {
            ctx.anims
                .entry(id)
                .or_insert_with(HitAnim::new)
                .hover
                .set_target(1.0, FEEDBACK_OMEGA, FEEDBACK_ZETA);
            changed = true;
        }
        ctx.hovered = nh;
    }
    if np != ctx.pressed {
        if let Some(old) = ctx.pressed {
            ctx.anims
                .entry(old)
                .or_insert_with(HitAnim::new)
                .press
                .set_target(0.0, FEEDBACK_OMEGA, FEEDBACK_ZETA);
            changed = true;
        }
        if let Some(id) = np {
            ctx.anims
                .entry(id)
                .or_insert_with(HitAnim::new)
                .press
                .set_target(1.0, FEEDBACK_OMEGA, FEEDBACK_ZETA);
            changed = true;
        }
        ctx.pressed = np;
    }
    if changed {
        ensure_timer(hwnd, ctx);
    }
}

fn enable_pill_glass(hwnd: HWND) {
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
        let dwm = LoadLibraryW(wide("dwmapi.dll").as_ptr());
        if !dwm.is_null() {
            if let Some(p) = GetProcAddress(dwm, b"DwmExtendFrameIntoClientArea\0".as_ptr()) {
                let f: FnDwmExtend = std::mem::transmute(p);
                let _ = f(
                    hwnd,
                    &Margins {
                        cx_left: -1,
                        cx_right: -1,
                        cy_top: -1,
                        cy_bottom: -1,
                    },
                );
            }
            if let Some(p) = GetProcAddress(dwm, b"DwmSetWindowAttribute\0".as_ptr()) {
                let f: FnDwmSetAttr = std::mem::transmute(p);
                let dark: i32 = 1;
                let round: i32 = 2; // DWMWCP_ROUND (hardware-antialiased corners)
                let border: u32 = BG_HEX_BGR;
                let acrylic: i32 = 3; // DWMSBT_TRANSIENTWINDOW
                let _ = f(hwnd, 20, &dark as *const _ as _, 4);
                let _ = f(hwnd, 33, &round as *const _ as _, 4);
                let _ = f(hwnd, 34, &border as *const _ as _, 4);
                if f(hwnd, 38, &acrylic as *const _ as _, 4) == 0 {
                    win11_ok = true;
                }
            }
        }
    }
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
            let u32mod = LoadLibraryW(wide("user32.dll").as_ptr());
            if !u32mod.is_null() {
                if let Some(p) = GetProcAddress(u32mod, b"SetWindowCompositionAttribute\0".as_ptr())
                {
                    let f: FnSetWinCompAttr = std::mem::transmute(p);
                    let mut policy = AccentPolicy {
                        accent_state: 4, // ACCENT_ENABLE_ACRYLICBLURBEHIND
                        accent_flags: 2,
                        gradient_color: 0xE60A_0D0A,
                        animation_id: 0,
                    };
                    let mut data = WinCompAttrData {
                        attrib: 19,
                        pv_data: &mut policy as *mut _ as _,
                        cb_data: std::mem::size_of::<AccentPolicy>(),
                    };
                    let _ = f(hwnd, &mut data);
                }
            }
        }
    }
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

fn fill_poly(pm: &mut Pixmap, pts: &[(f32, f32)], col: (u8, u8, u8, u8)) {
    if pts.len() < 3 {
        return;
    }
    let mut pb = PathBuilder::new();
    pb.move_to(pts[0].0, pts[0].1);
    for &(px, py) in &pts[1..] {
        pb.line_to(px, py);
    }
    pb.close();
    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(color(col));
        paint.anti_alias = true;
        pm.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }
}

fn draw_chevron(pm: &mut Pixmap, cx: f32, cy: f32, size: f32, angle: f32, col: (u8, u8, u8, u8), width: f32) {
    let pts = [(-size * 0.4, -size * 0.72), (size * 0.42, 0.0), (-size * 0.4, size * 0.72)];
    let (sn, cs) = angle.sin_cos();
    let rot = |px: f32, py: f32| (cx + px * cs - py * sn, cy + px * sn + py * cs);
    let p0 = rot(pts[0].0, pts[0].1);
    let p1 = rot(pts[1].0, pts[1].1);
    let p2 = rot(pts[2].0, pts[2].1);
    let mut pb = PathBuilder::new();
    pb.move_to(p0.0, p0.1);
    pb.line_to(p1.0, p1.1);
    pb.line_to(p2.0, p2.1);
    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(color(col));
        paint.anti_alias = true;
        let stroke = Stroke {
            width,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Stroke::default()
        };
        pm.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
}

fn measure_text(
    fonts: &Fonts,
    cache: &mut HashMap<(u8, u32, char), (fontdue::Metrics, Vec<u8>)>,
    which: u8,
    px: f32,
    text: &str,
) -> f32 {
    let font = match which {
        0 => &fonts.display,
        2 => &fonts.body_bold,
        _ => &fonts.body,
    };
    let sk = (px * 10.0).round() as u32;
    let mut w = 0.0f32;
    for ch in text.chars() {
        let e = cache.entry((which, sk, ch)).or_insert_with(|| font.rasterize(ch, px));
        w += e.0.advance_width;
    }
    w
}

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
) {
    let font = match which {
        0 => &fonts.display,
        2 => &fonts.body_bold,
        _ => &fonts.body,
    };
    let sk = (px * 10.0).round() as u32;
    let pw = pm.width() as i32;
    let ph = pm.height() as i32;
    let data = pm.data_mut();
    let (sr, sg, sb, sa) = (
        col.0 as f32 / 255.0,
        col.1 as f32 / 255.0,
        col.2 as f32 / 255.0,
        col.3 as f32 / 255.0,
    );
    let mut pen_x = x;
    for ch in text.chars() {
        let (m, bm) = cache.entry((which, sk, ch)).or_insert_with(|| font.rasterize(ch, px));
        let gx = (pen_x + m.xmin as f32).round() as i32;
        let gy = (baseline_y - m.height as f32 - m.ymin as f32).round() as i32;
        let gw = m.width as i32;
        let gh = m.height as i32;
        for row in 0..gh {
            let py = gy + row;
            if py < 0 || py >= ph {
                continue;
            }
            for ci in 0..gw {
                let px_i = gx + ci;
                if px_i < 0 || px_i >= pw {
                    continue;
                }
                let cov = bm[(row * gw + ci) as usize] as f32 / 255.0;
                if cov <= 0.002 {
                    continue;
                }
                let a = sa * cov;
                let idx = ((py * pw + px_i) * 4) as usize;
                let da = data[idx + 3] as f32 / 255.0;
                let dr = data[idx] as f32 / 255.0;
                let dg = data[idx + 1] as f32 / 255.0;
                let db = data[idx + 2] as f32 / 255.0;
                data[idx] = ((sr * a + dr * (1.0 - a)).clamp(0.0, 1.0) * 255.0).round() as u8;
                data[idx + 1] = ((sg * a + dg * (1.0 - a)).clamp(0.0, 1.0) * 255.0).round() as u8;
                data[idx + 2] = ((sb * a + db * (1.0 - a)).clamp(0.0, 1.0) * 255.0).round() as u8;
                data[idx + 3] = ((a + da * (1.0 - a)).clamp(0.0, 1.0) * 255.0).round() as u8;
            }
        }
        pen_x += m.advance_width;
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_button(
    pm: &mut Pixmap,
    hits: &mut Vec<HitRect>,
    fonts: &Fonts,
    cache: &mut HashMap<(u8, u32, char), (fontdue::Metrics, Vec<u8>)>,
    hover_t: f32,
    press_t: f32,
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
    enabled: bool,
) {
    let (bg, tcol, sc) = if !enabled {
        (DISABLED_BG, DISABLED_FG, 1.0)
    } else {
        let bh = lerp_col(fill, hfill, hover_t);
        let c = lerp_col(bh, pfill, press_t.clamp(0.0, 1.0));
        (c, fg, (1.0 - PRESS_SHRINK * press_t).clamp(0.90, 1.02))
    };
    let cx = x + w * 0.5;
    let cy = y + h * 0.5;
    let sw = w * sc;
    let sh = h * sc;
    let sx = cx - sw * 0.5;
    let sy = cy - sh * 0.5;
    fill_rrect(pm, sx, sy, sw, sh, r * sc, bg);
    let tw = measure_text(fonts, cache, 2, px * sc, label);
    draw_text(
        pm,
        fonts,
        cache,
        2,
        px * sc,
        sx + (sw - tw) * 0.5,
        sy + sh * 0.5 + px * sc * 0.34,
        label,
        tcol,
    );
    if enabled {
        hits.push(HitRect { id, x, y, w, h });
    }
}

fn ensure_surface(ctx: &mut PillCtx, w: i32, h: i32) {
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

fn render_pill(ctx: &mut PillCtx) -> Option<Pixmap> {
    let w = ctx.win_w.max(120) as u32;
    let h = ctx.win_h.max(40) as u32;
    let s = ctx.scale;
    let mut pm = Pixmap::new(w, h)?;
    pm.fill(color(BG_GLASS));

    ctx.hits.clear();
    let wf = w as f32;
    let hf = h as f32;
    let bar_h = PILL_BASE_H * s;
    let mix = ctx.pause_mix.pos.clamp(0.0, 1.0); // 0 = active mint, 1 = paused grey

    // Thin outer border: mint (#81da85) when active, calm grey when paused (matches border state!)
    let border_col = lerp_col((MINT.0, MINT.1, MINT.2, 200), PAUSED_OUTLINE, mix);
    stroke_rrect(&mut pm, 0.5, 0.5, wf - 1.0, hf - 1.0, 9.0 * s, 1.4, border_col);

    // Status dot: mint when active, calm grey when paused
    let dot_col = lerp_col(MINT, PAUSED_GREY, mix);
    let dot_r = 4.5 * s;
    fill_rrect(
        &mut pm,
        18.0 * s,
        bar_h * 0.5 - dot_r,
        dot_r * 2.0,
        dot_r * 2.0,
        dot_r,
        dot_col,
    );

    // Status label (or brief toast after Copy connect info)
    let paused = ctx.state.sharing_paused.load(Ordering::SeqCst);
    let label = if let Some((msg, at)) = &ctx.toast {
        if at.elapsed().as_secs_f32() < 1.8 {
            msg.as_str()
        } else {
            ""
        }
    } else {
        ""
    };
    let status_txt = if !label.is_empty() {
        label
    } else if paused {
        "PAUSED • screen hidden"
    } else {
        "Sharing active"
    };
    let text_col = if !label.is_empty() {
        MINT
    } else {
        lerp_col(TEXT_PRIMARY, PAUSED_GREY, mix * 0.55)
    };
    draw_text(
        &mut pm,
        &ctx.fonts,
        &mut ctx.glyph_cache,
        0,
        13.5 * s,
        36.0 * s,
        bar_h * 0.5 + 4.8 * s,
        status_txt,
        text_col,
    );

    // Subtle chevron indicating click-to-expand panel
    let chev_angle = ctx.expand_anim.pos.clamp(0.0, 1.0) * std::f32::consts::FRAC_PI_2;
    let chev_x = wf - 108.0 * s;
    let (h_body, _) = get_anim(ctx, HitId::PillBody);
    let chev_col = lerp_col(TEXT_DIM, TEXT_PRIMARY, h_body);
    draw_chevron(&mut pm, chev_x, bar_h * 0.5, 4.8 * s, chev_angle, chev_col, 1.6 * s);

    // Pause / Resume circular button
    let btn_d = 34.0 * s;
    let btn_y = (bar_h - btn_d) * 0.5;
    let pause_x = wf - 86.0 * s;
    let (h_p, p_p) = get_anim(ctx, HitId::PauseBtn);
    let sc_p = (1.0 - PRESS_SHRINK * p_p).clamp(0.90, 1.02);
    let pcx = pause_x + btn_d * 0.5;
    let pcy = btn_y + btn_d * 0.5;
    let pd = btn_d * sc_p;
    let p_base = lerp_col(SECONDARY, (46, 50, 46, 245), mix);
    let p_hov = lerp_col(SECONDARY_HOVER, (64, 68, 64, 248), mix);
    let p_bg = lerp_col(lerp_col(p_base, p_hov, h_p), SECONDARY_PRESS, p_p.clamp(0.0, 1.0));
    fill_rrect(&mut pm, pcx - pd * 0.5, pcy - pd * 0.5, pd, pd, pd * 0.5, p_bg);
    if paused {
        // Play triangle (Resume)
        let r = 5.5 * s * sc_p;
        fill_poly(
            &mut pm,
            &[(pcx - r * 0.65, pcy - r), (pcx - r * 0.65, pcy + r), (pcx + r * 0.95, pcy)],
            TEXT_PRIMARY,
        );
    } else {
        // Pause bars (||)
        let bw = 3.6 * s * sc_p;
        let bh = 12.0 * s * sc_p;
        let gap = 2.6 * s * sc_p;
        fill_rrect(&mut pm, pcx - gap * 0.5 - bw, pcy - bh * 0.5, bw, bh, 1.0, TEXT_PRIMARY);
        fill_rrect(&mut pm, pcx + gap * 0.5, pcy - bh * 0.5, bw, bh, 1.0, TEXT_PRIMARY);
    }

    // Stop (Emergency Disconnect) circular red button
    let stop_x = wf - 44.0 * s;
    let (h_s, p_s) = get_anim(ctx, HitId::StopBtn);
    let sc_s = (1.0 - PRESS_SHRINK * p_s).clamp(0.90, 1.02);
    let scx = stop_x + btn_d * 0.5;
    let scy = btn_y + btn_d * 0.5;
    let sd = btn_d * sc_s;
    let s_bg = lerp_col(
        lerp_col(STOP_BTN, STOP_BTN_HOVER, h_s),
        STOP_BTN_PRESS,
        p_s.clamp(0.0, 1.0),
    );
    fill_rrect(&mut pm, scx - sd * 0.5, scy - sd * 0.5, sd, sd, sd * 0.5, s_bg);
    let sq = 10.5 * s * sc_s;
    fill_rrect(&mut pm, scx - sq * 0.5, scy - sq * 0.5, sq, sq, 2.0 * s, TEXT_PRIMARY);

    // Hit boxes (PillBody covers left area so clicking/dragging works cleanly)
    ctx.hits.push(HitRect {
        id: HitId::PillBody,
        x: 0.0,
        y: 0.0,
        w: pause_x - 4.0 * s,
        h: bar_h,
    });
    ctx.hits.push(HitRect {
        id: HitId::PauseBtn,
        x: pause_x - 2.0 * s,
        y: btn_y - 2.0 * s,
        w: btn_d + 4.0 * s,
        h: btn_d + 4.0 * s,
    });
    ctx.hits.push(HitRect {
        id: HitId::StopBtn,
        x: stop_x - 2.0 * s,
        y: btn_y - 2.0 * s,
        w: btn_d + 4.0 * s,
        h: btn_d + 4.0 * s,
    });

    // --- Expandable control panel ---
    if hf > bar_h + 14.0 * s {
        fill_rect(&mut pm, 14.0 * s, bar_h, wf - 28.0 * s, 1.0, ROW_DIVIDER);
        let pad = 14.0 * s;
        let inner_w = wf - pad * 2.0;

        // Status card row
        let running = ctx.state.server_running.load(Ordering::SeqCst);
        let sharing_on = ctx.state.perm("screen_sharing");
        let panel_status = format!(
            "{}  •  {}",
            if running { "Bridge active" } else { "Bridge stopped" },
            if paused {
                "PAUSED — screen hidden"
            } else if sharing_on {
                "Screen sharing on"
            } else {
                "Screen sharing off"
            }
        );
        let st_y = bar_h + 10.0 * s;
        fill_rrect(&mut pm, pad, st_y, inner_w, 32.0 * s, 8.0 * s, CARD_SURFACE);
        draw_text(
            &mut pm,
            &ctx.fonts,
            &mut ctx.glyph_cache,
            2,
            11.5 * s,
            pad + 12.0 * s,
            st_y + 20.5 * s,
            &panel_status,
            if paused { PAUSED_GREY } else { TEXT_PRIMARY },
        );

        let by1 = st_y + 42.0 * s;
        let bh = 36.0 * s;
        let (h_pp, p_pp) = get_anim(ctx, HitId::PanelPause);
        draw_button(
            &mut pm,
            &mut ctx.hits,
            &ctx.fonts,
            &mut ctx.glyph_cache,
            h_pp,
            p_pp,
            HitId::PanelPause,
            pad,
            by1,
            inner_w,
            bh,
            9.0 * s,
            if paused {
                "Resume screen share"
            } else {
                "Pause screen share"
            },
            12.0 * s,
            if paused { MINT } else { SECONDARY },
            if paused { MINT_HOVER } else { SECONDARY_HOVER },
            if paused { MINT_PRESS } else { SECONDARY_PRESS },
            if paused { MINT_INK } else { TEXT_PRIMARY },
            paused || sharing_on,
        );

        let by2 = by1 + bh + 8.0 * s;
        let (h_ci, p_ci) = get_anim(ctx, HitId::PanelCopyInfo);
        draw_button(
            &mut pm,
            &mut ctx.hits,
            &ctx.fonts,
            &mut ctx.glyph_cache,
            h_ci,
            p_ci,
            HitId::PanelCopyInfo,
            pad,
            by2,
            inner_w,
            bh,
            9.0 * s,
            "Copy connect info",
            12.0 * s,
            SECONDARY,
            SECONDARY_HOVER,
            SECONDARY_PRESS,
            TEXT_PRIMARY,
            true,
        );

        let by3 = by2 + bh + 8.0 * s;
        let (h_od, p_od) = get_anim(ctx, HitId::PanelOpenDash);
        draw_button(
            &mut pm,
            &mut ctx.hits,
            &ctx.fonts,
            &mut ctx.glyph_cache,
            h_od,
            p_od,
            HitId::PanelOpenDash,
            pad,
            by3,
            inner_w,
            bh,
            9.0 * s,
            "Open dashboard",
            12.0 * s,
            if paused { SECONDARY } else { MINT },
            if paused { SECONDARY_HOVER } else { MINT_HOVER },
            if paused { SECONDARY_PRESS } else { MINT_PRESS },
            if paused { TEXT_PRIMARY } else { MINT_INK },
            true,
        );
    }

    Some(pm)
}

fn blit_pixmap(hwnd: HWND, ctx: &mut PillCtx, pm: &Pixmap) {
    let w = pm.width() as i32;
    let h = pm.height() as i32;
    ensure_surface(ctx, w, h);
    if ctx.bits.is_null() {
        return;
    }
    let src = pm.data();
    let dst = unsafe { std::slice::from_raw_parts_mut(ctx.bits, (w * h) as usize) };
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

fn work_area() -> (i32, i32, i32, i32) {
    let mut rc: RECT = unsafe { std::mem::zeroed() };
    let ok = unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut rc as *mut _ as _, 0) };
    if ok != 0 && rc.right > rc.left && rc.bottom > rc.top {
        (rc.left, rc.top, rc.right, rc.bottom)
    } else {
        let (sw, sh) = screen_size();
        (0, 0, sw, sh)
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

fn sync_pill(hwnd: HWND) {
    let mut show_action: Option<(bool, i32, i32, i32, i32)> = None;
    if let Some(m) = PILL_STATE.get() {
        if let Ok(mut g) = m.lock() {
            if let Some(ctx) = g.as_mut() {
                let active = ctx.state.perm("screen_sharing")
                    || ctx.state.sharing_paused.load(Ordering::SeqCst);
                let paused = ctx.state.sharing_paused.load(Ordering::SeqCst);
                let target_mix = if paused { 1.0 } else { 0.0 };
                if (ctx.pause_mix.target - target_mix).abs() > 0.01 {
                    ctx.pause_mix
                        .set_target(target_mix, STATE_FADE_OMEGA, STATE_FADE_ZETA);
                    if ctx.visible {
                        ensure_timer(hwnd, ctx);
                    }
                }
                if active {
                    let s = ctx.scale;
                    let (wl, wt, wr_s, wb) = work_area();
                    let w = (PILL_BASE_W * s).round() as i32;
                    let h = ((PILL_BASE_H + PANEL_EXTRA_H * ctx.expand_anim.pos.clamp(0.0, 1.05))
                        * s)
                        .round() as i32;
                    let h = h.min((wb - wt - 12).max(40));
                    if !ctx.has_pos {
                        ctx.pos_x = ((wr_s - wl - w) / 2 + wl).max(wl);
                        ctx.pos_y = wt + (16.0 * s).round() as i32;
                        ctx.has_pos = true;
                    }
                    ctx.pos_x = ctx.pos_x.clamp(wl, (wr_s - w).max(wl));
                    ctx.pos_y = ctx.pos_y.clamp(wt, (wb - 6 - h).max(wt));
                    if !ctx.visible {
                        ctx.visible = true;
                        ctx.pause_mix = SpringVal::new(target_mix, STATE_FADE_OMEGA, STATE_FADE_ZETA);
                        ctx.win_w = w;
                        ctx.win_h = h;
                        show_action = Some((true, ctx.pos_x, ctx.pos_y, w, h));
                    }
                } else if ctx.visible {
                    ctx.visible = false;
                    ctx.expanded = false;
                    ctx.expand_anim = SpringVal::new(0.0, PANEL_CLOSE_OMEGA, PANEL_CLOSE_ZETA);
                    stop_timer(hwnd, ctx);
                    show_action = Some((false, 0, 0, 0, 0));
                }
            }
        }
    }
    if let Some((show, x, y, w, h)) = show_action {
        unsafe {
            if show {
                SetWindowPos(hwnd, HWND_TOPMOST, x, y, w, h, SWP_NOACTIVATE);
                ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                InvalidateRect(hwnd, std::ptr::null(), 0);
            } else {
                ShowWindow(hwnd, SW_HIDE);
            }
        }
    } else {
        unsafe {
            InvalidateRect(hwnd, std::ptr::null(), 0);
        }
    }
}

fn handle_click(hwnd: HWND, ctx: &mut PillCtx, id: HitId) {
    match id {
        HitId::PillBody => {
            ctx.expanded = !ctx.expanded;
            if ctx.expanded {
                ctx.expand_anim
                    .set_target(1.0, PANEL_OPEN_OMEGA, PANEL_OPEN_ZETA);
            } else {
                ctx.expand_anim
                    .set_target(0.0, PANEL_CLOSE_OMEGA, PANEL_CLOSE_ZETA);
            }
            ensure_timer(hwnd, ctx);
        }
        HitId::PauseBtn | HitId::PanelPause => {
            let paused = ctx.state.sharing_paused.load(Ordering::SeqCst);
            if ctx.state.perm("screen_sharing") || paused {
                let next = !paused;
                ctx.pause_mix.set_target(
                    if next { 1.0 } else { 0.0 },
                    STATE_FADE_OMEGA,
                    STATE_FADE_ZETA,
                );
                ensure_timer(hwnd, ctx);
                ctx.state.set_sharing_paused(next, "floating pill");
            }
        }
        HitId::StopBtn => {
            // Same Emergency Disconnect behavior as Python ControlBar stop button
            ctx.state.sharing_paused.store(false, Ordering::SeqCst);
            ctx.state.set_perm("screen_control", false);
            ctx.state.set_perm("screen_sharing", false);
            stop_server(&ctx.state);
            ctx.state.regenerate_code();
            ctx.state.log(
                "EMERGENCY DISCONNECT (floating pill stop): server stopped, sharing+control OFF, code regenerated.",
            );
            ctx.state.notify_border();
            ctx.state.notify_ui(WM_APP_REFRESH);
        }
        HitId::PanelCopyInfo => {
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
            ctx.toast = Some(("Connect info copied".to_string(), Instant::now()));
            ensure_timer(hwnd, ctx);
        }
        HitId::PanelOpenDash => {
            let dash = *ctx.state.ui_hwnd.lock().unwrap();
            if dash != 0 {
                unsafe {
                    ShowWindow(dash as _, SW_SHOW);
                    ShowWindow(dash as _, SW_RESTORE);
                    SetForegroundWindow(dash as _);
                }
            }
        }
    }
}

unsafe extern "system" fn pill_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_APP_PILL_SYNC => {
            sync_pill(hwnd);
            0
        }
        WM_SIZE => {
            if let Some(m) = PILL_STATE.get() {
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
        WM_TIMER => {
            if wparam == ANIM_TIMER_ID {
                let mut resize: Option<(i32, i32, i32, i32)> = None;
                let mut need_repaint = false;
                if let Some(m) = PILL_STATE.get() {
                    if let Ok(mut g) = m.lock() {
                        if let Some(ctx) = g.as_mut() {
                            let now = Instant::now();
                            let dt = now.duration_since(ctx.last_tick).as_secs_f32().clamp(0.001, 0.05);
                            ctx.last_tick = now;
                            let mut active = false;

                            for a in ctx.anims.values_mut() {
                                if !a.is_settled() {
                                    a.step(dt);
                                    need_repaint = true;
                                    if !a.is_settled() {
                                        active = true;
                                    }
                                }
                            }
                            if !ctx.pause_mix.is_settled() {
                                ctx.pause_mix.step(dt);
                                need_repaint = true;
                                if !ctx.pause_mix.is_settled() {
                                    active = true;
                                }
                            }
                            if !ctx.expand_anim.is_settled() {
                                ctx.expand_anim.step(dt);
                                need_repaint = true;
                                let s = ctx.scale;
                                let (wl, wt, wr_s, wb) = work_area();
                                let w = (PILL_BASE_W * s).round() as i32;
                                let raw_h = ((PILL_BASE_H
                                    + PANEL_EXTRA_H * ctx.expand_anim.pos.clamp(0.0, 1.05))
                                    * s)
                                    .round() as i32;
                                let h = raw_h.min((wb - wt - 12).max(40));
                                let nx = ctx.pos_x.clamp(wl + 4, (wr_s - w - 4).max(wl + 4));
                                let ny = if ctx.pos_y + h > wb - 6 {
                                    (wb - 6 - h).max(wt + 4)
                                } else {
                                    ctx.pos_y.max(wt + 4)
                                };
                                resize = Some((nx, ny, w, h));
                                if !ctx.expand_anim.is_settled() {
                                    active = true;
                                }
                            }
                            if let Some((_, at)) = &ctx.toast {
                                if at.elapsed().as_secs_f32() >= 1.8 {
                                    ctx.toast = None;
                                    need_repaint = true;
                                } else {
                                    active = true;
                                }
                            }
                            if !active {
                                stop_timer(hwnd, ctx);
                            }
                        }
                    }
                }
                if let Some((x, y, w, h)) = resize {
                    SetWindowPos(
                        hwnd,
                        HWND_TOPMOST,
                        x,
                        y,
                        w,
                        h,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
                if need_repaint {
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                }
            }
            0
        }
        WM_PAINT => {
            if let Some(m) = PILL_STATE.get() {
                if let Ok(mut g) = m.lock() {
                    if let Some(ctx) = g.as_mut() {
                        if let Some(pm) = render_pill(ctx) {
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
            let mut move_to: Option<(i32, i32)> = None;
            let mut need_repaint = false;
            if let Some(m) = PILL_STATE.get() {
                if let Ok(mut g) = m.lock() {
                    if let Some(ctx) = g.as_mut() {
                        if ctx.drag_active {
                            let mut pt = POINT { x: 0, y: 0 };
                            GetCursorPos(&mut pt);
                            let dx = pt.x - ctx.drag_start_pt.0;
                            let dy = pt.y - ctx.drag_start_pt.1;
                            if ctx.drag_moved || dx.abs() + dy.abs() >= 4 {
                                ctx.drag_moved = true;
                                let (wl, wt, wr_s, wb) = work_area();
                                let nx = (ctx.drag_start_win.0 + dx)
                                    .clamp(wl, (wr_s - ctx.win_w).max(wl));
                                let ny = (ctx.drag_start_win.1 + dy)
                                    .clamp(wt, (wb - ctx.win_h).max(wt));
                                ctx.pos_x = nx;
                                ctx.pos_y = ny;
                                move_to = Some((nx, ny));
                            }
                        } else {
                            let h = find_hit(&ctx.hits, x, y);
                            if h != ctx.hovered {
                                let p = ctx.pressed;
                                set_hover_press(hwnd, ctx, h, p);
                                need_repaint = true;
                            }
                            SetCursor(LoadCursorW(
                                std::ptr::null_mut(),
                                if h.is_some() { IDC_HAND } else { IDC_ARROW },
                            ));
                        }
                    }
                }
            }
            if let Some((nx, ny)) = move_to {
                SetWindowPos(hwnd, HWND_TOPMOST, nx, ny, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
            }
            if need_repaint {
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
            0
        }
        WM_LBUTTONDOWN => {
            let x = (lparam & 0xFFFF) as i16 as f32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as f32;
            SetCapture(hwnd);
            if let Some(m) = PILL_STATE.get() {
                if let Ok(mut g) = m.lock() {
                    if let Some(ctx) = g.as_mut() {
                        let h = find_hit(&ctx.hits, x, y);
                        if h == Some(HitId::PillBody) {
                            let mut pt = POINT { x: 0, y: 0 };
                            let mut wr: RECT = std::mem::zeroed();
                            GetCursorPos(&mut pt);
                            GetWindowRect(hwnd, &mut wr);
                            ctx.drag_active = true;
                            ctx.drag_moved = false;
                            ctx.drag_start_pt = (pt.x, pt.y);
                            ctx.drag_start_win = (wr.left, wr.top);
                        }
                        let hv = ctx.hovered;
                        set_hover_press(hwnd, ctx, hv, h);
                    }
                }
            }
            InvalidateRect(hwnd, std::ptr::null(), 0);
            0
        }
        WM_LBUTTONUP => {
            let x = (lparam & 0xFFFF) as i16 as f32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as f32;
            ReleaseCapture();
            if let Some(m) = PILL_STATE.get() {
                if let Ok(mut g) = m.lock() {
                    if let Some(ctx) = g.as_mut() {
                        let moved = ctx.drag_moved;
                        ctx.drag_active = false;
                        ctx.drag_moved = false;
                        let was = ctx.pressed;
                        let now_hit = find_hit(&ctx.hits, x, y);
                        set_hover_press(hwnd, ctx, now_hit, None);
                        if !moved {
                            if let Some(id) = was {
                                if now_hit == Some(id) {
                                    handle_click(hwnd, ctx, id);
                                }
                            }
                        }
                    }
                }
            }
            InvalidateRect(hwnd, std::ptr::null(), 0);
            0
        }
        WM_DESTROY => {
            if let Some(m) = PILL_STATE.get() {
                if let Ok(mut g) = m.lock() {
                    if let Some(ctx) = g.as_mut() {
                        stop_timer(hwnd, ctx);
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
                }
            }
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

pub fn create_pill_window(state: Arc<AppState>) -> HWND {
    let opts = FontSettings {
        scale: 20.0,
        ..FontSettings::default()
    };
    let fonts = Fonts {
        display: Font::from_bytes(FONT_DISPLAY_BYTES, opts).expect("SpaceGrotesk font"),
        body: Font::from_bytes(FONT_BODY_BYTES, opts).expect("Inter font"),
        body_bold: Font::from_bytes(FONT_BODY_BOLD_BYTES, opts).expect("Inter-Bold font"),
    };
    let paused = state.sharing_paused.load(Ordering::SeqCst);

    let (sw, _sh) = screen_size();
    let init_w = PILL_BASE_W as i32;
    let init_h = PILL_BASE_H as i32;

    let _ = PILL_STATE.set(std::sync::Mutex::new(Some(PillCtx {
        state: state.clone(),
        fonts,
        glyph_cache: HashMap::new(),
        hits: Vec::new(),
        anims: HashMap::new(),
        hovered: None,
        pressed: None,
        scale: 1.0,
        win_w: init_w,
        win_h: init_h,
        pos_x: ((sw - init_w) / 2).max(0),
        pos_y: 16,
        has_pos: false,
        visible: false,
        expanded: false,
        expand_anim: SpringVal::new(0.0, PANEL_CLOSE_OMEGA, PANEL_CLOSE_ZETA),
        pause_mix: SpringVal::new(if paused { 1.0 } else { 0.0 }, STATE_FADE_OMEGA, STATE_FADE_ZETA),
        drag_active: false,
        drag_moved: false,
        drag_start_pt: (0, 0),
        drag_start_win: (0, 0),
        toast: None,
        timer_active: false,
        last_tick: Instant::now(),
        hdc_mem: std::ptr::null_mut(),
        hbm: std::ptr::null_mut(),
        bits: std::ptr::null_mut(),
        surf_w: 0,
        surf_h: 0,
    })));

    let class_name = wide("MuseConnectPillClass");
    let hinst = unsafe { GetModuleHandleW(std::ptr::null()) };
    let wc = WNDCLASSW {
        style: 0,
        lpfnWndProc: Some(pill_wndproc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinst,
        hIcon: std::ptr::null_mut(),
        hCursor: unsafe { LoadCursorW(std::ptr::null_mut(), IDC_ARROW) },
        hbrBackground: std::ptr::null_mut(),
        lpszMenuName: std::ptr::null(),
        lpszClassName: class_name.as_ptr(),
    };
    unsafe {
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class_name.as_ptr(),
            wide("Muse Connect Pill").as_ptr(),
            WS_POPUP,
            ((sw - init_w) / 2).max(0),
            16,
            init_w,
            init_h,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinst,
            std::ptr::null(),
        );
        if !hwnd.is_null() {
            // Exclude pill from all screen captures / live stream frames!
            // (MUSE_PILL_CAPTURE_PROOF=1 is used only by local screenshot proof.)
            if std::env::var("MUSE_PILL_CAPTURE_PROOF").is_err() {
                SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
            }
            enable_pill_glass(hwnd);
            let dpi = GetDpiForWindow(hwnd);
            let scale = if dpi > 0 { dpi as f32 / 96.0 } else { 1.0 };
            if let Some(m) = PILL_STATE.get() {
                if let Ok(mut g) = m.lock() {
                    if let Some(ctx) = g.as_mut() {
                        ctx.scale = scale;
                    }
                }
            }
            *state.pill_hwnd.lock().unwrap() = hwnd as isize;
            sync_pill(hwnd);
        }
        hwnd
    }
}
