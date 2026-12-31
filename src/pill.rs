use crate::state::{AppState, WM_APP_PILL_SYNC};
use crate::ui::{FONT_BODY_BOLD_BYTES, FONT_BODY_BYTES, FONT_DISPLAY_BYTES};
use crate::win32::{screen_size, wide};
use fontdue::{Font, FontSettings};
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, OnceLock};
use std::time::Instant;
use tiny_skia::{Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform};
use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, AC_SRC_ALPHA,
    AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetClientRect, GetCursorPos, GetWindowRect, KillTimer,
    LoadCursorW, RegisterClassW, SetCursor, SetForegroundWindow, SetTimer,
    SetWindowDisplayAffinity, SetWindowPos, ShowWindow, UpdateLayeredWindow, HWND_TOPMOST,
    HTCLIENT, HTTRANSPARENT, IDC_ARROW, IDC_HAND, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER,
    SW_HIDE, SW_RESTORE, SW_SHOW, SW_SHOWNOACTIVATE, ULW_ALPHA, WM_DESTROY, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCHITTEST, WM_SIZE, WM_TIMER, WNDCLASSW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

const WDA_EXCLUDEFROMCAPTURE: u32 = 0x0000_0011;
const ANIM_TIMER_ID: usize = 11;
const ANIM_TICK_MS: u32 = 16; // smooth 60fps for springs / morph / fade
const BREATH_TICK_MS: u32 = 33; // ~30fps for subtle Active breathing

// Exact reference notch dimensions extracted from live Muse overlay (logical CSS px, scaled by DPI)
// Keeps our requested 308x40 notch body while matching the live shoulder/corner/glow geometry.
const BEZEL_W: f32 = crate::border::BEZEL_W;
const BORDER_FILLET_R: f32 = crate::border::FILLET_R;
const NOTCH_W: f32 = 308.0;
const NOTCH_H: f32 = 40.0;
const SHOULDER_R: f32 = 15.0; // measured 14.80 CSS px concave shoulder radius (rms 0.21px)
const BOT_R: f32 = 17.5; // measured 17.44 CSS px bottom convex corner radius (rms 0.20px)
const GLOW_FALLOFF_PX: f32 = 16.0; // tight hugging glow fading fast with zero fog
const GLOW_PAD: f32 = 28.0; // transparent margin around silhouette for full glow & border handoff
const WIN_BASE_W: f32 = NOTCH_W + (SHOULDER_R + GLOW_PAD) * 2.0; // 394px logical
const PANEL_EXTRA_H: f32 = 74.0;

// Tight hugging rim: preserves full 0.62 peak (stronger than border 0.49) while fading fast.
const ACTIVE_GLOW_RGB: (f32, f32, f32) = (228.0 / 255.0, 219.0 / 255.0, 210.0 / 255.0); // #E4DBD2
const PAUSED_GLOW_RGB: (f32, f32, f32) = (138.0 / 255.0, 141.0 / 255.0, 145.0 / 255.0); // #8a8d91
const PAUSED_INTENSITY_SCALE: f32 = 0.35; // 35% of Active intensity
const PAUSED_SPREAD_RATIO: f32 = 0.5; // half spread (8px CSS)
const NOTCH_GLOW_STOPS: [(f32, f32); 8] = [
    (0.0, 0.62),
    (1.0, 0.46),
    (2.0, 0.31),
    (3.5, 0.19),
    (5.5, 0.11),
    (8.0, 0.058),
    (12.0, 0.018),
    (16.0, 0.00),
];

// Reference colors & typography
const NOTCH_BG: (u8, u8, u8, u8) = (11, 11, 12, 255); // #0b0b0c opaque
const ACTIVE_DOT: (u8, u8, u8, u8) = (228, 219, 210, 255); // #E4DBD2
const PAUSED_GREY: (u8, u8, u8, u8) = (138, 141, 145, 255); // #8a8d91
const STATUS_ACTIVE_TEXT: (u8, u8, u8, u8) = (171, 171, 171, 255); // #ababab (reference Working...)
const SECONDARY: (u8, u8, u8, u8) = (32, 33, 36, 255);
const SECONDARY_HOVER: (u8, u8, u8, u8) = (46, 48, 52, 255);
const SECONDARY_PRESS: (u8, u8, u8, u8) = (24, 25, 28, 255);
const SECONDARY_BORDER: (u8, u8, u8, u8) = (255, 255, 255, 34); // #ffffff22
const ACCENT_HOVER: (u8, u8, u8, u8) = (240, 233, 226, 255);
const ACCENT_PRESS: (u8, u8, u8, u8) = (206, 196, 186, 255);
const ACCENT_INK: (u8, u8, u8, u8) = (11, 11, 12, 255);
const TEXT_PRIMARY: (u8, u8, u8, u8) = (255, 255, 255, 255); // #ffffff
const TEXT_DIM: (u8, u8, u8, u8) = (163, 173, 177, 255);
const ROW_DIVIDER: (u8, u8, u8, u8) = (255, 255, 255, 23); // #ffffff17
const STOP_BTN: (u8, u8, u8, u8) = (201, 53, 63, 255); // #c9353f
const STOP_BTN_HOVER: (u8, u8, u8, u8) = (220, 70, 80, 255);
const STOP_BTN_PRESS: (u8, u8, u8, u8) = (172, 42, 50, 255);
const DISABLED_BG: (u8, u8, u8, u8) = (28, 29, 32, 220);
const DISABLED_FG: (u8, u8, u8, u8) = (118, 126, 130, 255);

// Animation timings (matching border.rs)
const MORPH_DURATION_SECS: f32 = 0.52;
const PAUSE_FADE_SECS: f32 = 0.28;
const BREATH_PERIOD_SECS: f32 = 3.5;
const BREATH_DEPTH: f32 = 0.13; // ~13% subtle opacity variation (Active only)

// Spring parameters (UI feedback + panel expand)
const FEEDBACK_OMEGA: f32 = 32.0;
const FEEDBACK_ZETA: f32 = 1.0;
const PANEL_OPEN_OMEGA: f32 = 16.0;
const PANEL_OPEN_ZETA: f32 = 1.0; // critically damped: zero overshoot / height bounce
const PANEL_CLOSE_OMEGA: f32 = 19.0;
const PANEL_CLOSE_ZETA: f32 = 1.0;
const PRESS_SHRINK: f32 = 0.06;
const RETURN_IDLE_SECS: f32 = 5.0;
const RETURN_GLIDE_SECS: f32 = 0.52;
const HOVER_CLOSE_GRACE_SECS: f32 = 0.25;
const WM_MOUSELEAVE: u32 = 0x02A3;
const TME_LEAVE: u32 = 0x0000_0002;

#[repr(C)]
struct TrackMouseEventStruct {
    cb_size: u32,
    dw_flags: u32,
    hwnd_track: HWND,
    dw_hover_time: u32,
}

extern "system" {
    fn TrackMouseEvent(lp: *mut TrackMouseEventStruct) -> i32;
}

#[derive(Clone, Copy)]
struct SpringVal {
    pos: f32,
    vel: f32,
    target: f32,
    omega: f32,
    zeta: f32,
}

impl SpringVal {
    fn new(v: f32, omega: f32, zeta: f32) -> Self {
        Self {
            pos: v,
            vel: 0.0,
            target: v,
            omega,
            zeta,
        }
    }

    fn set_target(&mut self, t: f32, omega: f32, zeta: f32) {
        self.target = t;
        self.omega = omega;
        self.zeta = zeta;
    }

    fn step(&mut self, dt: f32) {
        let dt = dt.clamp(0.001, 0.05);
        let x = self.pos - self.target;
        let acc = -self.omega * self.omega * x - 2.0 * self.zeta * self.omega * self.vel;
        self.vel += acc * dt;
        self.pos += self.vel * dt;
        if self.is_settled() {
            self.pos = self.target;
            self.vel = 0.0;
        }
    }

    fn is_settled(&self) -> bool {
        (self.pos - self.target).abs() < 0.002 && self.vel.abs() < 0.01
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
    NotchBody,
    ChevronBtn,
    PauseBtn,
    StopBtn,
    PanelModeChip,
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
    body_h: f32,
    pos_x: i32,
    pos_y: i32,
    notch_x_ratio: f32,
    visible: bool,
    expanded: bool,
    expand_anim: SpringVal,
    /// Show/hide linear progress (0.0 = hidden, 1.0 = shown)
    show_t: f32,
    show_target: f32,
    /// Active <-> Paused linear progress (0.0 = Working, 1.0 = Paused)
    pause_mix: f32,
    /// Accumulated time (seconds) for Active slow breathing
    breath_t: f32,
    drag_active: bool,
    drag_moved: bool,
    drag_start_pt_x: i32,
    drag_start_win_x: i32,
    /// Smooth 5s idle return to top-center (0.5).
    return_wait_since: Option<Instant>,
    return_anim: Option<(Instant, f32)>,
    /// Hover-tracking for chevron auto-expand with 250ms grace close.
    tracking_leave: bool,
    cursor_inside: bool,
    hover_close_at: Option<Instant>,
    chev_click_suppressed: bool,
    /// Cached signed distance map for the layered surface to avoid sqrt() per breathing frame.
    sd_cache: Vec<f32>,
    sd_cache_key: (i32, i32, i32, i32),
    timer_ms: u32,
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

fn smoothstep(x: f32) -> f32 {
    let t = x.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn cubic_bezier_ease(x: f32, x1: f32, y1: f32, x2: f32, y2: f32) -> f32 {
    let target = x.clamp(0.0, 1.0);
    if target == 0.0 || target == 1.0 {
        return target;
    }
    let sample_x = |t: f32| -> f32 {
        let u = 1.0 - t;
        3.0 * u * u * t * x1 + 3.0 * u * t * t * x2 + t * t * t
    };
    let sample_y = |t: f32| -> f32 {
        let u = 1.0 - t;
        3.0 * u * u * t * y1 + 3.0 * u * t * t * y2 + t * t * t
    };
    let mut lo = 0.0_f32;
    let mut hi = 1.0_f32;
    for _ in 0..16 {
        let mid = 0.5 * (lo + hi);
        if sample_x(mid) < target {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    sample_y(0.5 * (lo + hi)).clamp(0.0, 1.0)
}

fn morph_ease(t: f32) -> f32 {
    cubic_bezier_ease(t, 0.22, 1.0, 0.36, 1.0)
}

fn active_glow_alpha(d_logical: f32) -> f32 {
    if d_logical <= 0.0 {
        return NOTCH_GLOW_STOPS[0].1;
    }
    if d_logical >= GLOW_FALLOFF_PX {
        return 0.0;
    }
    for win in NOTCH_GLOW_STOPS.windows(2) {
        let (d0, a0) = win[0];
        let (d1, a1) = win[1];
        if d_logical <= d1 {
            let f = (d_logical - d0) / (d1 - d0);
            return a0 + (a1 - a0) * f;
        }
    }
    0.0
}

fn paused_glow_alpha(d_logical: f32) -> f32 {
    active_glow_alpha(d_logical / PAUSED_SPREAD_RATIO) * PAUSED_INTENSITY_SCALE
}

fn breath_factor(breath_t: f32, pause_eased: f32) -> f32 {
    let wave = 0.5 * (1.0 - (std::f32::consts::TAU * breath_t / BREATH_PERIOD_SECS).cos());
    let active_mul = 1.0 - BREATH_DEPTH * wave;
    active_mul * (1.0 - pause_eased) + 1.0 * pause_eased
}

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

fn set_timer_ms(hwnd: HWND, ctx: &mut PillCtx, want_ms: u32) {
    if want_ms == ctx.timer_ms {
        return;
    }
    if ctx.timer_ms != 0 {
        unsafe {
            KillTimer(hwnd, ANIM_TIMER_ID);
        }
        ctx.timer_ms = 0;
    }
    if want_ms != 0 {
        ctx.last_tick = Instant::now();
        unsafe {
            SetTimer(hwnd, ANIM_TIMER_ID, want_ms, None);
        }
        ctx.timer_ms = want_ms;
    }
}

fn desired_timer_ms(ctx: &PillCtx) -> u32 {
    let show_anim = (ctx.show_target - ctx.show_t).abs() > 0.001;
    let target_mix = if ctx.state.sharing_paused.load(Ordering::SeqCst) {
        1.0
    } else {
        0.0
    };
    let pause_anim = (target_mix - ctx.pause_mix).abs() > 0.001;
    let ui_anim = !ctx.expand_anim.is_settled() || ctx.anims.values().any(|a| !a.is_settled());
    let has_live_action = ctx.state.is_visible_mode()
        && ctx
            .state
            .current_action
            .lock()
            .unwrap()
            .as_ref()
            .map(|(_, at)| at.elapsed().as_secs_f32() < 1.35)
            .unwrap_or(false);
    let has_return_wait = ctx.return_wait_since.is_some();
    let has_return_anim = ctx.return_anim.is_some();
    let has_hover_close = ctx.hover_close_at.is_some();
    if show_anim
        || pause_anim
        || ui_anim
        || has_live_action
        || has_return_anim
        || has_hover_close
    {
        return ANIM_TICK_MS;
    }
    if ctx.visible && ctx.show_target > 0.5 && (target_mix < 0.5 || has_return_wait) {
        return BREATH_TICK_MS;
    }
    0
}

fn stop_timer(hwnd: HWND, ctx: &mut PillCtx) {
    set_timer_ms(hwnd, ctx, 0);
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
        set_timer_ms(hwnd, ctx, ANIM_TICK_MS);
    }
}

/// Aligns the notch body flush against the screen's 6px left/right bezel edges.
fn notch_x_bounds(screen_w: i32, win_w: i32, scale: f32) -> (i32, i32) {
    let inset = ((GLOW_PAD + SHOULDER_R - BEZEL_W) * scale).round() as i32;
    let min_x = -inset;
    let max_x = (screen_w - win_w + inset).max(min_x);
    (min_x, max_x)
}

fn notch_pos_x(screen_w: i32, win_w: i32, scale: f32, ratio: f32) -> i32 {
    let (min_x, max_x) = notch_x_bounds(screen_w, win_w, scale);
    min_x + (ratio.clamp(0.0, 1.0) * (max_x - min_x) as f32).round() as i32
}

fn notch_ratio_from_x(screen_w: i32, win_w: i32, scale: f32, pos_x: i32) -> f32 {
    let (min_x, max_x) = notch_x_bounds(screen_w, win_w, scale);
    let span = (max_x - min_x).max(0);
    if span == 0 {
        0.5
    } else {
        ((pos_x - min_x) as f32 / span as f32).clamp(0.0, 1.0)
    }
}

/// Signed distance to the fused notch + concave shoulders + top bezel silhouette (in physical px).
/// Returns `< 0` inside opaque `#0b0b0c` notch/shoulder/bezel, `> 0` outside in glow/screen.
/// Exact Euclidean distance to the union keeps the junction and bottom-corner glow C0-continuous.
fn notch_silhouette_sd(
    px: f32,
    py: f32,
    w: f32,
    body_h: f32,
    bezel_h: f32,
    shoulder_r: f32,
    bot_r: f32,
    glow_pad: f32,
) -> f32 {
    let sh_l = glow_pad;
    let left = glow_pad + shoulder_r;
    let right = w - glow_pad - shoulder_r;

    // Mirror horizontally around center (symmetric notch)
    let x = if px > w * 0.5 { w - px } else { px };
    let r_bot = bot_r.min((right - left) * 0.5).min((body_h - bezel_h).max(0.0)).max(0.0);

    // Inside top bezel strip: continuous across the entire pill window so border.rs can
    // mask out [pill_cutout_left, pill_cutout_right] with zero seam or double-blending.
    if py < bezel_h {
        return -(bezel_h - py).max(0.001);
    }

    let scx = sh_l;
    let scy = bezel_h + shoulder_r;

    // Main notch body horizontal zone (x >= left): rounded bottom edge SDF
    if x >= left {
        let cx = left + r_bot;
        let cy = body_h - r_bot;
        if py >= cy && x < cx {
            // Bottom-left rounded convex corner arc
            return ((x - cx) * (x - cx) + (py - cy) * (py - cy)).sqrt() - r_bot;
        }
        if py <= body_h {
            // Strictly inside opaque notch body: nearest exterior boundary is concave shoulder
            // above scy, vertical left wall below scy, or bottom edge.
            let d_bottom = body_h - py;
            let d_left = if py < scy {
                let dx = x - scx;
                let dy = py - scy;
                ((dx * dx + dy * dy).sqrt() - shoulder_r).max(0.0)
            } else {
                x - left
            };
            return -d_bottom.min(d_left);
        }
        // Directly below straight bottom edge
        return py - body_h;
    }

    // Outside left notch wall (x < left, py >= bezel_h)
    // Concave shoulder zone: tangent to top bezel at (sh_l, bezel_h) and vertical wall at (left, bezel_h + shoulder_r)
    if x >= sh_l && py <= scy {
        let dx = x - scx;
        let dy = py - scy;
        let dist = (dx * dx + dy * dy).sqrt();
        // Inside fillet when dist >= shoulder_r (sd < 0); in glow cutout when dist < shoulder_r (sd > 0)
        return shoulder_r - dist;
    }

    // Distance to vertical left wall or bottom-left convex corner
    let cy = body_h - r_bot;
    let d_body = if py <= scy {
        let dx = sh_l - x;
        let dy = py - bezel_h;
        (dx * dx + dy * dy).sqrt()
    } else if py <= cy {
        left - x
    } else {
        let cx = left + r_bot;
        ((x - cx) * (x - cx) + (py - cy) * (py - cy)).sqrt() - r_bot
    };

    if x >= sh_l {
        return d_body;
    }
    // Left/right of shoulder tip: true Euclidean distance to union(top bezel, notch body/corner)
    // so there is zero vertical step at x = sh_l and zero boxy slab beside bottom corners.
    (py - bezel_h).min(d_body)
}

/// Computes the unified glow alpha at `(px, py)` for distance `sd` (physical px),
/// smoothly blending from border glow (0.49 peak) at the outer window edges to
/// stronger notch glow (0.62 peak) around the shoulders, walls, and bottom edge.
#[allow(clippy::too_many_arguments)]
fn unified_glow_alpha(
    px: f32,
    py: f32,
    wf: f32,
    sd: f32,
    body_h: f32,
    bezel_h: f32,
    shoulder_r: f32,
    bot_r: f32,
    glow_pad: f32,
    scale: f32,
    pause_eased: f32,
) -> f32 {
    if sd <= -0.5 {
        return 0.0;
    }
    let d_logical = sd.max(0.0) / scale;
    let na = active_glow_alpha(d_logical) * (1.0 - pause_eased)
        + paused_glow_alpha(d_logical) * pause_eased;
    let x = if px > wf * 0.5 { wf - px } else { px };
    if x >= glow_pad {
        return na;
    }
    let d_bezel = (py - bezel_h).max(0.0);
    let left = glow_pad + shoulder_r;
    let right = wf - left;
    let r_bot = bot_r.min((right - left) * 0.5).min((body_h - bezel_h).max(0.0)).max(0.0);
    let cy = body_h - r_bot;
    let d_body = if py <= bezel_h + shoulder_r {
        let dx = glow_pad - x;
        let dy = d_bezel;
        (dx * dx + dy * dy).sqrt()
    } else if py <= cy {
        left - x
    } else {
        let cx = left + r_bot;
        ((x - cx) * (x - cx) + (py - cy) * (py - cy)).sqrt() - r_bot
    };
    let h_blend = smoothstep(x / glow_pad.max(1.0));
    let proximity = smoothstep((d_bezel - d_body + 6.0 * scale) / (12.0 * scale).max(1.0));
    let n_blend = h_blend.max(proximity);
    if n_blend >= 0.999 {
        return na;
    }
    let ba = crate::border::active_glow_alpha(d_logical) * (1.0 - pause_eased)
        + crate::border::paused_glow_alpha(d_logical) * pause_eased;
    ba * (1.0 - n_blend) + na * n_blend
}

/// Updates the shared top-edge cutout span in AppState so border.rs routes around the pill.
fn publish_cutout(ctx: &PillCtx, active: bool) {
    let prev_act = ctx.state.pill_cutout_active.load(Ordering::Acquire);
    let prev_l = ctx.state.pill_cutout_left.load(Ordering::Acquire);
    let prev_r = ctx.state.pill_cutout_right.load(Ordering::Acquire);
    let new_l = ctx.pos_x;
    let new_r = ctx.pos_x + ctx.win_w;
    if prev_act != active || (active && (prev_l != new_l || prev_r != new_r)) {
        ctx.state.pill_cutout_left.store(new_l, Ordering::Release);
        ctx.state.pill_cutout_right.store(new_r, Ordering::Release);
        ctx.state.pill_cutout_active.store(active, Ordering::Release);
        ctx.state.notify_border();
    }
}

fn hit_inside_notch_body(cx: f32, cy: f32, w: f32, body_h: f32, scale: f32) -> bool {
    let left = (GLOW_PAD + SHOULDER_R) * scale;
    let right = w - left;
    let bezel_h = BEZEL_W * scale;
    cx >= left && cx <= right && cy >= bezel_h && cy <= body_h
}

fn rrect_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
    let r = r.min(w * 0.5).min(h * 0.5).max(0.0);
    let k = 0.552_284_8 * r;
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
    pb.finish()
}

fn fill_rect(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, col: (u8, u8, u8, u8)) {
    if let Some(path) = rrect_path(x, y, w, h, 0.0) {
        let mut paint = Paint::default();
        paint.set_color(color(col));
        pm.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }
}

fn fill_rrect(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, col: (u8, u8, u8, u8)) {
    if let Some(path) = rrect_path(x, y, w, h, r) {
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
    sw: f32,
    col: (u8, u8, u8, u8),
) {
    if let Some(path) = rrect_path(x, y, w, h, r) {
        let mut paint = Paint::default();
        paint.set_color(color(col));
        paint.anti_alias = true;
        let stroke = Stroke {
            width: sw,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Stroke::default()
        };
        pm.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
}

fn fill_poly(pm: &mut Pixmap, pts: &[(f32, f32)], col: (u8, u8, u8, u8)) {
    if pts.len() < 3 {
        return;
    }
    let mut pb = PathBuilder::new();
    pb.move_to(pts[0].0, pts[0].1);
    for &(x, y) in &pts[1..] {
        pb.line_to(x, y);
    }
    pb.close();
    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(color(col));
        paint.anti_alias = true;
        pm.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }
}

fn draw_chevron(
    pm: &mut Pixmap,
    cx: f32,
    cy: f32,
    sz: f32,
    angle: f32,
    col: (u8, u8, u8, u8),
    sw: f32,
) {
    let (sa, ca) = angle.sin_cos();
    let rot = |lx: f32, ly: f32| (cx + lx * ca - ly * sa, cy + lx * sa + ly * ca);
    let p0 = rot(-sz * 0.45, -sz * 0.9);
    let p1 = rot(sz * 0.55, 0.0);
    let p2 = rot(-sz * 0.45, sz * 0.9);
    let mut pb = PathBuilder::new();
    pb.move_to(p0.0, p0.1);
    pb.line_to(p1.0, p1.1);
    pb.line_to(p2.0, p2.1);
    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(color(col));
        paint.anti_alias = true;
        let stroke = Stroke {
            width: sw,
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

fn render_notch(ctx: &mut PillCtx) -> Option<Pixmap> {
    let w = ctx.win_w.max(120) as u32;
    let h = ctx.win_h.max(40) as u32;
    let s = ctx.scale;
    let mut pm = Pixmap::new(w, h)?;
    pm.fill(color(NOTCH_BG));

    ctx.hits.clear();
    let wf = w as f32;
    let bx = (GLOW_PAD + SHOULDER_R) * s;
    let body_w = (wf - bx * 2.0).max(100.0 * s);
    let bezel_h = BEZEL_W * s;
    let bar_h = NOTCH_H * s;
    let body_h = ctx.body_h;
    let panel_h = (body_h - bar_h).max(0.0);
    let cy = 23.0 * s; // vertically centered on visible face [6px, 40px]
    let mix = smoothstep(ctx.pause_mix); // 0 = Active, 1 = Paused

    // Status dot: #E4DBD2 when Active, #8a8d91 when Paused
    let dot_col = lerp_col(ACTIVE_DOT, PAUSED_GREY, mix);
    let dot_r = 4.0 * s;
    fill_rrect(
        &mut pm,
        bx + 15.0 * s,
        cy - dot_r,
        dot_r * 2.0,
        dot_r * 2.0,
        dot_r,
        dot_col,
    );

    // Reference typography (13px): bold #ffffff name + regular #ababab status
    // In Visible mode while an action runs (or briefly after), show the plain-word action label.
    let font_px = 13.0 * s;
    let base_y = cy + 4.5 * s;
    let name_x = bx + 31.0 * s;
    let paused = ctx.state.sharing_paused.load(Ordering::SeqCst);
    let live_action = if !paused && ctx.state.is_visible_mode() {
        ctx.state
            .current_action
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|(lbl, at)| {
                if at.elapsed().as_secs_f32() < 1.25 {
                    Some(lbl.clone())
                } else {
                    None
                }
            })
    } else {
        None
    };

    // Right controls (inside 300px notch body): Pause/Resume, Stop, Chevron
    let btn_d = 26.0 * s;
    let btn_y = cy - btn_d * 0.5;
    let pause_x = bx + body_w - 94.0 * s;
    let stop_x = bx + body_w - 62.0 * s;
    let chev_x = bx + body_w - 22.0 * s;

    if let Some(ref action_txt) = live_action {
        let max_txt_w = (pause_x - name_x - 8.0 * s).max(40.0 * s);
        let mut shown = action_txt.clone();
        if measure_text(&ctx.fonts, &mut ctx.glyph_cache, 2, font_px, &shown) > max_txt_w {
            while !shown.is_empty()
                && measure_text(
                    &ctx.fonts,
                    &mut ctx.glyph_cache,
                    2,
                    font_px,
                    &format!("{}\u{2026}", shown),
                ) > max_txt_w
            {
                shown.pop();
            }
            shown.push('\u{2026}');
        }
        draw_text(
            &mut pm,
            &ctx.fonts,
            &mut ctx.glyph_cache,
            2,
            font_px,
            name_x,
            base_y,
            &shown,
            TEXT_PRIMARY,
        );
    } else {
        draw_text(
            &mut pm,
            &ctx.fonts,
            &mut ctx.glyph_cache,
            2, // Inter-Bold (semibold/bold name)
            font_px,
            name_x,
            base_y,
            "Agent",
            TEXT_PRIMARY,
        );
        let name_w = measure_text(&ctx.fonts, &mut ctx.glyph_cache, 2, font_px, "Agent");
        let status_txt = if paused { "Paused" } else { "Working" };
        let status_col = lerp_col(STATUS_ACTIVE_TEXT, PAUSED_GREY, mix);
        draw_text(
            &mut pm,
            &ctx.fonts,
            &mut ctx.glyph_cache,
            1, // Inter regular (400)
            font_px,
            name_x + name_w + 6.5 * s,
            base_y,
            status_txt,
            status_col,
        );
    }

    // One-click Pause / Resume button
    let (h_p, p_p) = get_anim(ctx, HitId::PauseBtn);
    let sc_p = (1.0 - PRESS_SHRINK * p_p).clamp(0.90, 1.02);
    let pcx = pause_x + btn_d * 0.5;
    let pcy = btn_y + btn_d * 0.5;
    let pd = btn_d * sc_p;
    let p_bg = lerp_col(
        lerp_col(SECONDARY, SECONDARY_HOVER, h_p),
        SECONDARY_PRESS,
        p_p.clamp(0.0, 1.0),
    );
    fill_rrect(&mut pm, pcx - pd * 0.5, pcy - pd * 0.5, pd, pd, pd * 0.5, p_bg);
    stroke_rrect(
        &mut pm,
        pcx - pd * 0.5,
        pcy - pd * 0.5,
        pd,
        pd,
        pd * 0.5,
        1.0,
        SECONDARY_BORDER,
    );
    if paused {
        let r = 4.3 * s * sc_p;
        fill_poly(
            &mut pm,
            &[(pcx - r * 0.62, pcy - r), (pcx - r * 0.62, pcy + r), (pcx + r * 0.92, pcy)],
            TEXT_PRIMARY,
        );
    } else {
        let bw = 2.6 * s * sc_p;
        let bh = 9.5 * s * sc_p;
        let gap = 2.2 * s * sc_p;
        fill_rrect(&mut pm, pcx - gap * 0.5 - bw, pcy - bh * 0.5, bw, bh, 0.9, TEXT_PRIMARY);
        fill_rrect(&mut pm, pcx + gap * 0.5, pcy - bh * 0.5, bw, bh, 0.9, TEXT_PRIMARY);
    }

    // Compact red Stop (Emergency Disconnect) button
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
    let sq = 8.0 * s * sc_s;
    fill_rrect(&mut pm, scx - sq * 0.5, scy - sq * 0.5, sq, sq, 1.6 * s, TEXT_PRIMARY);

    // Expand chevron with subtle circular hover halo
    let (h_c, _p_c) = get_anim(ctx, HitId::ChevronBtn);
    if h_c > 0.01 {
        let halo_d = 24.0 * s;
        fill_rrect(
            &mut pm,
            chev_x - halo_d * 0.5,
            cy - halo_d * 0.5,
            halo_d,
            halo_d,
            halo_d * 0.5,
            (255, 255, 255, (32.0 * h_c).round().clamp(0.0, 255.0) as u8),
        );
    }
    let chev_angle = std::f32::consts::FRAC_PI_2
        - ctx.expand_anim.pos.clamp(0.0, 1.0) * std::f32::consts::PI;
    let chev_col = lerp_col(TEXT_DIM, TEXT_PRIMARY, h_c);
    draw_chevron(&mut pm, chev_x, cy, 4.2 * s, chev_angle, chev_col, 1.5 * s);

    // Hit boxes strictly inside notch body
    ctx.hits.push(HitRect {
        id: HitId::NotchBody,
        x: bx,
        y: bezel_h,
        w: (pause_x - bx - 4.0 * s).max(20.0 * s),
        h: bar_h - bezel_h,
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
    ctx.hits.push(HitRect {
        id: HitId::ChevronBtn,
        x: chev_x - 14.0 * s,
        y: bezel_h,
        w: 28.0 * s,
        h: bar_h - bezel_h,
    });

    // Expandable drawer: live context (permission count + mode chip) & Open dashboard primary CTA
    if panel_h > 20.0 * s {
        fill_rect(&mut pm, bx + 14.0 * s, bar_h, body_w - 28.0 * s, 1.0, ROW_DIVIDER);
        let pad = 14.0 * s;
        let vis_on = ctx.state.is_visible_mode();
        let on_cnt = [
            "screen_sharing",
            "screen_control",
            "files",
            "apps",
            "device",
            "shell",
            "power",
        ]
        .iter()
        .filter(|k| ctx.state.perm(k))
        .count();
        let summary = match on_cnt {
            0 => "No permissions ON".to_string(),
            n => format!("{} of 7 permissions ON", n),
        };
        let sum_px = 11.2 * s;
        draw_text(
            &mut pm,
            &ctx.fonts,
            &mut ctx.glyph_cache,
            1,
            sum_px,
            bx + pad,
            bar_h + 20.0 * s,
            &summary,
            TEXT_DIM,
        );

        let gap = 8.0 * s;
        let chip_w = 104.0 * s;
        let dash_w = body_w - pad * 2.0 - gap - chip_w;
        let bh = 32.0 * s;
        let by = bar_h + 29.0 * s;

        let (h_mc, p_mc) = get_anim(ctx, HitId::PanelModeChip);
        let mc_bg = lerp_col(
            lerp_col(SECONDARY, SECONDARY_HOVER, h_mc),
            SECONDARY_PRESS,
            p_mc.clamp(0.0, 1.0),
        );
        fill_rrect(&mut pm, bx + pad, by, chip_w, bh, 9.0 * s, mc_bg);
        stroke_rrect(
            &mut pm,
            bx + pad,
            by,
            chip_w,
            bh,
            9.0 * s,
            1.0,
            if vis_on { (126, 226, 184, 145) } else { SECONDARY_BORDER },
        );
        let dot_c = if vis_on { (126, 226, 184, 255) } else { PAUSED_GREY };
        let dot_d = 6.0 * s;
        let mc_lbl = if vis_on { "Visible" } else { "Stealth" };
        let mc_tw = measure_text(&ctx.fonts, &mut ctx.glyph_cache, 2, 11.8 * s, mc_lbl);
        let mc_gx = bx + pad + (chip_w - (dot_d + 6.0 * s + mc_tw)) * 0.5;
        fill_rrect(&mut pm, mc_gx, by + (bh - dot_d) * 0.5, dot_d, dot_d, dot_d * 0.5, dot_c);
        draw_text(
            &mut pm,
            &ctx.fonts,
            &mut ctx.glyph_cache,
            2,
            11.8 * s,
            mc_gx + dot_d + 6.0 * s,
            by + bh * 0.5 + 4.0 * s,
            mc_lbl,
            TEXT_PRIMARY,
        );
        ctx.hits.push(HitRect {
            id: HitId::PanelModeChip,
            x: bx + pad,
            y: by,
            w: chip_w,
            h: bh,
        });

        let bx2 = bx + pad + chip_w + gap;
        let (h_od, p_od) = get_anim(ctx, HitId::PanelOpenDash);
        draw_button(
            &mut pm,
            &mut ctx.hits,
            &ctx.fonts,
            &mut ctx.glyph_cache,
            h_od,
            p_od,
            HitId::PanelOpenDash,
            bx2,
            by,
            dash_w,
            bh,
            9.0 * s,
            "Open dashboard",
            12.0 * s,
            ACTIVE_DOT,
            ACCENT_HOVER,
            ACCENT_PRESS,
            ACCENT_INK,
            true,
        );
    }

    Some(pm)
}

fn render_tooltip_overlay(ctx: &mut PillCtx, surf_w: i32, surf_h: i32) -> Option<(Pixmap, i32, i32)> {
    if ctx.drag_active || ctx.show_t < 0.85 {
        return None;
    }
    let paused = ctx.state.sharing_paused.load(Ordering::SeqCst);
    let (label, anchor_cx) = {
        let s = ctx.scale;
        let bx = (GLOW_PAD + SHOULDER_R) * s;
        let body_w = (ctx.win_w as f32 - bx * 2.0).max(100.0 * s);
        let btn_d = 26.0 * s;
        match ctx.hovered {
            Some(HitId::PauseBtn) => (
                if paused { "Resume agent" } else { "Pause all (keeps code)" },
                bx + body_w - 94.0 * s + btn_d * 0.5,
            ),
            Some(HitId::StopBtn) => (
                "Stop & clear permissions (keeps code)",
                bx + body_w - 62.0 * s + btn_d * 0.5,
            ),
            Some(HitId::ChevronBtn) if !ctx.expanded => ("Options", bx + body_w - 22.0 * s),
            _ => return None,
        }
    };
    let s = ctx.scale;
    let fpx = 11.0 * s;
    let tw = (measure_text(&ctx.fonts, &mut ctx.glyph_cache, 1, fpx, label) + 18.0 * s).ceil();
    let th = (22.0 * s).ceil();
    let tx = (anchor_cx - tw * 0.5).clamp(8.0 * s, (surf_w as f32 - tw - 8.0 * s).max(8.0 * s));
    let ty = (ctx.body_h + 5.0 * s).min((surf_h as f32 - th - 1.0).max(0.0));
    let mut tpm = Pixmap::new(tw as u32, th as u32)?;
    fill_rrect(&mut tpm, 0.0, 0.0, tw, th, 7.0 * s, (22, 24, 28, 248));
    stroke_rrect(&mut tpm, 0.0, 0.0, tw, th, 7.0 * s, 1.0, (255, 255, 255, 44));
    draw_text(
        &mut tpm,
        &ctx.fonts,
        &mut ctx.glyph_cache,
        1,
        fpx,
        9.0 * s,
        th * 0.5 + 3.8 * s,
        label,
        TEXT_PRIMARY,
    );
    Some((tpm, tx.round() as i32, ty.round() as i32))
}

fn push_layered(hwnd: HWND, ctx: &mut PillCtx, pm: &Pixmap) {
    // Always use a single pre-allocated max-height DIB surface so expanding/collapsing never reallocates.
    let (surf_w, surf_h) = max_surface_dims(ctx.scale);
    ensure_surface(ctx, surf_w, surf_h);
    if ctx.bits.is_null() {
        return;
    }
    let pm_w = pm.width() as i32;
    let pm_h = pm.height() as i32;
    let w = surf_w;
    let h = surf_h;
    let show_eased = morph_ease(ctx.show_t);
    let pause_eased = smoothstep(ctx.pause_mix);
    let breath_mul = breath_factor(ctx.breath_t, pause_eased);
    let gr = ACTIVE_GLOW_RGB.0 * (1.0 - pause_eased) + PAUSED_GLOW_RGB.0 * pause_eased;
    let gg = ACTIVE_GLOW_RGB.1 * (1.0 - pause_eased) + PAUSED_GLOW_RGB.1 * pause_eased;
    let gb = ACTIVE_GLOW_RGB.2 * (1.0 - pause_eased) + PAUSED_GLOW_RGB.2 * pause_eased;

    // Snap settled bezel height to integer physical px (matches border.rs & live Muse 8px @ 1.25x)
    // so the top rim stays razor-sharp with full peak brightness.
    let full_bezel_h = (BEZEL_W * ctx.scale).round();
    let bezel_h = if show_eased >= 0.999 {
        full_bezel_h
    } else {
        BEZEL_W * ctx.scale * show_eased
    };
    let shoulder_r = (SHOULDER_R * ctx.scale).min((ctx.body_h - full_bezel_h).max(0.0) * show_eased);
    let bot_r = BOT_R * ctx.scale;
    let glow_pad = GLOW_PAD * ctx.scale;
    let wf = w as f32;
    let body_h = ctx.body_h;
    let eff_body_h = bezel_h + (body_h - full_bezel_h).max(0.0) * show_eased;
    let pm_shift_y = (body_h - eff_body_h).round() as i32;
    let (sw, _sh) = screen_size();
    let corner_safe = ((BEZEL_W + BORDER_FILLET_R) * ctx.scale).ceil() as i32;

    // Cache signed-distance grid when geometry is unchanged (breathing scales alpha with zero sqrt() cost).
    let cache_key = (
        w,
        h,
        (eff_body_h * 4.0).round() as i32,
        (bezel_h * 4.0).round() as i32,
    );
    if ctx.sd_cache_key != cache_key || ctx.sd_cache.len() != (w * h) as usize {
        ctx.sd_cache.resize((w * h) as usize, 0.0);
        for y in 0..h {
            let py = y as f32 + 0.5;
            let row = (y * w) as usize;
            for x in 0..w {
                let px = x as f32 + 0.5;
                ctx.sd_cache[row + x as usize] =
                    notch_silhouette_sd(px, py, wf, eff_body_h, bezel_h, shoulder_r, bot_r, glow_pad);
            }
        }
        ctx.sd_cache_key = cache_key;
    }

    let active_rows = (eff_body_h + glow_pad).ceil() as i32;
    let active_rows = active_rows.min(h);
    let src = pm.data();
    let dst = unsafe { std::slice::from_raw_parts_mut(ctx.bits, (w * h) as usize) };
    for y in 0..h {
        let row = (y * w) as usize;
        if y >= active_rows {
            // Keep unused rows below current notch height strictly transparent for click-through.
            for x in 0..w as usize {
                dst[row + x] = 0;
            }
            continue;
        }
        let sy = (y + pm_shift_y).clamp(0, (pm_h - 1).max(0));
        let py = y as f32 + 0.5;
        for x in 0..w {
            if x >= pm_w {
                dst[row + x as usize] = 0;
                continue;
            }
            // Leave outer screen corner fillets owned strictly by border.rs at extreme drag positions.
            let screen_x = ctx.pos_x + x;
            if screen_x < corner_safe || screen_x >= sw - corner_safe {
                dst[row + x as usize] = 0;
                continue;
            }
            let sd = ctx.sd_cache[row + x as usize];

            // Opaque notch/shoulder/bezel coverage
            let notch_cov = (0.5 - sd).clamp(0.0, 1.0) * show_eased;

            // Continuous glow routing around shoulders, sides, bottom corners, and bottom edge.
            let glow_a = unified_glow_alpha(
                x as f32 + 0.5,
                py,
                wf,
                sd,
                eff_body_h,
                bezel_h,
                shoulder_r,
                bot_r,
                glow_pad,
                ctx.scale,
                pause_eased,
            ) * breath_mul
                * show_eased;

            if notch_cov <= 0.001 && glow_a <= 0.001 {
                dst[row + x as usize] = 0;
                continue;
            }

            // Porter-Duff source-over: opaque notch (#0b0b0c + controls) over soft glow.
            // Keep the top bezel strip pure #0b0b0c while sliding text/controls out during morph.
            let (nr, ng, nb, na) = if y < bezel_h.ceil() as i32 {
                (11.0 / 255.0, 11.0 / 255.0, 12.0 / 255.0, 1.0)
            } else {
                let i = ((sy * pm_w + x) * 4) as usize;
                (
                    src[i] as f32 / 255.0,
                    src[i + 1] as f32 / 255.0,
                    src[i + 2] as f32 / 255.0,
                    src[i + 3] as f32 / 255.0,
                )
            };

            let a_n = na * notch_cov;
            let inv_n = 1.0 - a_n;
            let out_a = (a_n + glow_a * inv_n).clamp(0.0, 1.0);
            let out_r = (nr * notch_cov + gr * glow_a * inv_n).clamp(0.0, 1.0);
            let out_g = (ng * notch_cov + gg * glow_a * inv_n).clamp(0.0, 1.0);
            let out_b = (nb * notch_cov + gb * glow_a * inv_n).clamp(0.0, 1.0);

            let ai = (out_a * 255.0).round() as u32;
            let ri = (out_r * 255.0).round() as u32;
            let gi = (out_g * 255.0).round() as u32;
            let bi = (out_b * 255.0).round() as u32;
            dst[row + x as usize] = (ai << 24) | (ri << 16) | (gi << 8) | bi;
        }
    }

    // Keep the window anchored at y=0 so the top bezel strip stays glued seamlessly to border.rs
    // while the notch body morphs out/in behind it.
    let slide_y = 0;
    ctx.pos_y = slide_y;

    // Composite hover tooltip pill on top of glow/surface without altering notch silhouette SDF.
    if let Some((tpm, tx, ty)) = render_tooltip_overlay(ctx, w, h) {
        let tw = tpm.width() as i32;
        let th = tpm.height() as i32;
        let tsrc = tpm.data();
        for ry in 0..th {
            let dy = ty + ry;
            if dy < 0 || dy >= h {
                continue;
            }
            for rx in 0..tw {
                let dx = tx + rx;
                if dx < 0 || dx >= w {
                    continue;
                }
                let si = ((ry * tw + rx) * 4) as usize;
                let sa = tsrc[si + 3] as f32 / 255.0;
                if sa <= 0.002 {
                    continue;
                }
                let sr = tsrc[si] as f32 / 255.0;
                let sg = tsrc[si + 1] as f32 / 255.0;
                let sb = tsrc[si + 2] as f32 / 255.0;
                let di = (dy * w + dx) as usize;
                let cur = dst[di];
                let da = ((cur >> 24) & 0xFF) as f32 / 255.0;
                let dr = ((cur >> 16) & 0xFF) as f32 / 255.0;
                let dg = ((cur >> 8) & 0xFF) as f32 / 255.0;
                let db = (cur & 0xFF) as f32 / 255.0;
                let inv = 1.0 - sa;
                let oa = (sa + da * inv).clamp(0.0, 1.0);
                // tiny_skia pixels are premultiplied
                let or_ = (sr + dr * inv).clamp(0.0, 1.0);
                let og = (sg + dg * inv).clamp(0.0, 1.0);
                let ob = (sb + db * inv).clamp(0.0, 1.0);
                dst[di] = (((oa * 255.0).round() as u32) << 24)
                    | (((or_ * 255.0).round() as u32) << 16)
                    | (((og * 255.0).round() as u32) << 8)
                    | ((ob * 255.0).round() as u32);
            }
        }
    }

    let size = SIZE { cx: w, cy: h };
    let pt_src = POINT { x: 0, y: 0 };
    let pt_dst = POINT {
        x: ctx.pos_x,
        y: slide_y,
    };
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };
    unsafe {
        UpdateLayeredWindow(
            hwnd,
            std::ptr::null_mut(),
            &pt_dst,
            &size,
            ctx.hdc_mem as _,
            &pt_src,
            0 as COLORREF,
            &blend,
            ULW_ALPHA,
        );
    }
}

fn repaint_now(hwnd: HWND, ctx: &mut PillCtx) {
    if let Some(pm) = render_notch(ctx) {
        push_layered(hwnd, ctx, &pm);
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

fn max_surface_dims(scale: f32) -> (i32, i32) {
    let w = (WIN_BASE_W * scale).round() as i32;
    let h = ((NOTCH_H + PANEL_EXTRA_H + GLOW_PAD) * scale).round() as i32;
    (w, h)
}

fn target_dims(ctx: &PillCtx) -> (i32, i32, f32) {
    let s = ctx.scale;
    let body_h = (NOTCH_H + PANEL_EXTRA_H * ctx.expand_anim.pos.clamp(0.0, 1.0)) * s;
    let body_h = body_h.max(NOTCH_H * s);
    let w = (WIN_BASE_W * s).round() as i32;
    let h = (body_h + GLOW_PAD * s).round() as i32;
    (w, h, body_h)
}

fn sync_pill(hwnd: HWND) {
    let mut show_now = false;
    if let Some(m) = PILL_STATE.get() {
        if let Ok(mut g) = m.lock() {
            if let Some(ctx) = g.as_mut() {
                let active = ctx.state.server_running.load(Ordering::SeqCst)
                    && (ctx.state.perm("screen_sharing")
                        || ctx.state.perm("screen_control")
                        || ctx.state.sharing_paused.load(Ordering::SeqCst));
                let paused = ctx.state.sharing_paused.load(Ordering::SeqCst);
                let target_mix = if paused { 1.0 } else { 0.0 };
                let (sw, _sh) = screen_size();
                let (w, h, body_h) = target_dims(ctx);
                ctx.win_w = w;
                ctx.win_h = h;
                ctx.body_h = body_h;
                ctx.pos_x = notch_pos_x(sw, w, ctx.scale, ctx.notch_x_ratio);

                if active {
                    ctx.show_target = 1.0;
                    ctx.last_tick = Instant::now();
                    ctx.breath_t = ctx.state.start_instant.elapsed().as_secs_f32() % BREATH_PERIOD_SECS;
                    if !ctx.visible {
                        ctx.visible = true;
                        ctx.show_t = 0.0;
                        ctx.pause_mix = target_mix;
                        publish_cutout(ctx, true);
                        repaint_now(hwnd, ctx);
                        show_now = true;
                    } else {
                        publish_cutout(ctx, true);
                        repaint_now(hwnd, ctx);
                    }
                    let want = desired_timer_ms(ctx);
                    set_timer_ms(hwnd, ctx, want);
                } else if ctx.visible {
                    ctx.show_target = 0.0;
                    ctx.expanded = false;
                    ctx.expand_anim
                        .set_target(0.0, PANEL_CLOSE_OMEGA, PANEL_CLOSE_ZETA);
                    ctx.last_tick = Instant::now();
                    set_timer_ms(hwnd, ctx, ANIM_TICK_MS);
                } else {
                    ctx.show_t = 0.0;
                    ctx.show_target = 0.0;
                    publish_cutout(ctx, false);
                    stop_timer(hwnd, ctx);
                }
            }
        }
    }
    if show_now {
        unsafe {
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOZORDER,
            );
            SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOSIZE);
        }
    }
}

fn handle_click(hwnd: HWND, ctx: &mut PillCtx, id: HitId) {
    match id {
        HitId::NotchBody | HitId::ChevronBtn => {
            ctx.expanded = !ctx.expanded;
            ctx.hover_close_at = None;
            if ctx.expanded {
                ctx.chev_click_suppressed = false;
                ctx.expand_anim
                    .set_target(1.0, PANEL_OPEN_OMEGA, PANEL_OPEN_ZETA);
            } else {
                // Prevent immediate hover re-open while cursor is still parked on chevron.
                ctx.chev_click_suppressed = true;
                ctx.expand_anim
                    .set_target(0.0, PANEL_CLOSE_OMEGA, PANEL_CLOSE_ZETA);
            }
            set_timer_ms(hwnd, ctx, ANIM_TICK_MS);
        }
        HitId::PauseBtn => {
            let paused = ctx.state.sharing_paused.load(Ordering::SeqCst);
            if ctx.state.perm("screen_sharing") || ctx.state.perm("screen_control") || paused {
                set_timer_ms(hwnd, ctx, ANIM_TICK_MS);
                ctx.state.set_sharing_paused(!paused, "top notch");
            }
        }
        HitId::PanelModeChip => {
            let next_vis = {
                let mut cfg = ctx.state.cfg.lock().unwrap();
                cfg.visible_mode = !cfg.visible_mode;
                crate::config::save_config(&cfg);
                cfg.visible_mode
            };
            if !next_vis {
                *ctx.state.current_action.lock().unwrap() = None;
                crate::console_view::hide_now();
            }
            ctx.state.log(if next_vis {
                "Switched to Visible mode"
            } else {
                "Switched to Stealth mode"
            });
            ctx.state.notify_ui(crate::state::WM_APP_REFRESH);
            ctx.state.notify_pill();
        }
        HitId::StopBtn => {
            // Notch red Stop turns all permissions OFF and stops the server WITHOUT rotating pairing code.
            ctx.state.stop_without_rotate("top notch");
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
        WM_NCHITTEST => {
            let sx = (lparam & 0xFFFF) as i16 as i32;
            let sy = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            if let Some(m) = PILL_STATE.get() {
                if let Ok(g) = m.lock() {
                    if let Some(ctx) = g.as_ref() {
                        let mut wr: RECT = std::mem::zeroed();
                        if GetWindowRect(hwnd, &mut wr) != 0 {
                            let cx = (sx - wr.left) as f32;
                            let cy = (sy - wr.top) as f32;
                            if hit_inside_notch_body(cx, cy, ctx.win_w as f32, ctx.body_h, ctx.scale)
                            {
                                return HTCLIENT as LRESULT;
                            }
                            return HTTRANSPARENT as LRESULT;
                        }
                    }
                }
            }
            HTTRANSPARENT as LRESULT
        }
        WM_SIZE => {
            if let Some(m) = PILL_STATE.get() {
                if let Ok(mut g) = m.lock() {
                    if let Some(ctx) = g.as_mut() {
                        let mut rc: RECT = std::mem::zeroed();
                        GetClientRect(hwnd, &mut rc);
                        if rc.right > rc.left && rc.bottom > rc.top {
                            let dpi = GetDpiForWindow(hwnd);
                            if dpi > 0 {
                                ctx.scale = dpi as f32 / 96.0;
                            }
                        }
                    }
                }
            }
            0
        }
        WM_TIMER => {
            if wparam == ANIM_TIMER_ID {
                let mut hide_now = false;
                if let Some(m) = PILL_STATE.get() {
                    if let Ok(mut g) = m.lock() {
                        if let Some(ctx) = g.as_mut() {
                            let now = Instant::now();
                            let dt = now
                                .duration_since(ctx.last_tick)
                                .as_secs_f32()
                                .clamp(0.001, 0.08);
                            ctx.last_tick = now;

                            let mut dirty = false;

                            // Show/hide morph (0.52s cubic-bezier(.22, 1, .36, 1))
                            let sdiff = ctx.show_target - ctx.show_t;
                            if sdiff.abs() > 0.001 {
                                let step = dt / MORPH_DURATION_SECS;
                                ctx.show_t = if sdiff > 0.0 {
                                    (ctx.show_t + step).min(ctx.show_target)
                                } else {
                                    (ctx.show_t - step).max(ctx.show_target)
                                };
                                dirty = true;
                            } else {
                                ctx.show_t = ctx.show_target;
                            }

                            // Active <-> Paused cross-fade (~280ms)
                            let target_mix = if ctx.state.sharing_paused.load(Ordering::SeqCst) {
                                1.0
                            } else {
                                0.0
                            };
                            let pdiff = target_mix - ctx.pause_mix;
                            if pdiff.abs() > 0.001 {
                                let step = dt / PAUSE_FADE_SECS;
                                ctx.pause_mix = if pdiff > 0.0 {
                                    (ctx.pause_mix + step).min(target_mix)
                                } else {
                                    (ctx.pause_mix - step).max(target_mix)
                                };
                                dirty = true;
                            } else {
                                ctx.pause_mix = target_mix;
                            }

                            // Active breathing (phase-locked with border.rs)
                            if ctx.show_target > 0.5 && ctx.pause_mix < 0.999 {
                                ctx.breath_t = ctx.state.start_instant.elapsed().as_secs_f32() % BREATH_PERIOD_SECS;
                                dirty = true;
                            }

                            // Expire Visible-mode action label smoothly back to "Agent Working"
                            let expired_action = {
                                let mut slot = ctx.state.current_action.lock().unwrap();
                                if let Some((_, at)) = slot.as_ref() {
                                    if at.elapsed().as_secs_f32() >= 1.25 {
                                        *slot = None;
                                        true
                                    } else {
                                        false
                                    }
                                } else {
                                    false
                                }
                            };
                            if expired_action {
                                dirty = true;
                            }

                            // Hover / press springs
                            for a in ctx.anims.values_mut() {
                                if !a.is_settled() {
                                    a.step(dt);
                                    dirty = true;
                                }
                            }

                            // Hover-leave grace close (~250ms) so moving from chevron to Pause/Open dashboard never snaps shut.
                            if let Some(left_at) = ctx.hover_close_at {
                                if ctx.cursor_inside || ctx.drag_active {
                                    ctx.hover_close_at = None;
                                } else if left_at.elapsed().as_secs_f32() >= HOVER_CLOSE_GRACE_SECS {
                                    ctx.hover_close_at = None;
                                    if ctx.expanded {
                                        ctx.expanded = false;
                                        ctx.expand_anim.set_target(
                                            0.0,
                                            PANEL_CLOSE_OMEGA,
                                            PANEL_CLOSE_ZETA,
                                        );
                                        dirty = true;
                                    }
                                }
                            }

                            // 5s idle auto-return to center (0.5), paused while dragging/hovering/expanded.
                            let interacting = ctx.drag_active || ctx.cursor_inside || ctx.expanded;
                            if interacting {
                                if ctx.return_wait_since.is_some() {
                                    ctx.return_wait_since = Some(now);
                                }
                            } else if ctx.return_anim.is_none() {
                                if let Some(since) = ctx.return_wait_since {
                                    if (ctx.notch_x_ratio - 0.5).abs() <= 0.002 {
                                        ctx.return_wait_since = None;
                                    } else if now.duration_since(since).as_secs_f32() >= RETURN_IDLE_SECS {
                                        ctx.return_wait_since = None;
                                        ctx.return_anim = Some((now, ctx.notch_x_ratio));
                                    }
                                }
                            }
                            if let Some((start_at, start_ratio)) = ctx.return_anim {
                                let t = (now.duration_since(start_at).as_secs_f32() / RETURN_GLIDE_SECS)
                                    .clamp(0.0, 1.0);
                                let eased = morph_ease(t);
                                let next_ratio = start_ratio + (0.5 - start_ratio) * eased;
                                ctx.notch_x_ratio = next_ratio;
                                let (sw, _sh) = screen_size();
                                ctx.pos_x = notch_pos_x(sw, ctx.win_w, ctx.scale, next_ratio);
                                publish_cutout(ctx, true);
                                dirty = true;
                                if t >= 1.0 {
                                    ctx.notch_x_ratio = 0.5;
                                    ctx.pos_x = notch_pos_x(sw, ctx.win_w, ctx.scale, 0.5);
                                    ctx.return_anim = None;
                                    publish_cutout(ctx, true);
                                }
                            }

                            // Expand/collapse dashboard row spring
                            if !ctx.expand_anim.is_settled() {
                                ctx.expand_anim.step(dt);
                                let (w, h, body_h) = target_dims(ctx);
                                ctx.win_w = w;
                                ctx.win_h = h;
                                ctx.body_h = body_h;
                                let (sw, _sh) = screen_size();
                                let (min_x, max_x) = notch_x_bounds(sw, w, ctx.scale);
                                ctx.pos_x = ctx.pos_x.clamp(min_x, max_x);
                                dirty = true;
                            }

                            if dirty {
                                repaint_now(hwnd, ctx);
                            }

                            if ctx.show_target <= 0.0 && ctx.show_t <= 0.001 {
                                ctx.visible = false;
                                ctx.show_t = 0.0;
                                publish_cutout(ctx, false);
                                stop_timer(hwnd, ctx);
                                hide_now = true;
                            } else {
                                let want = desired_timer_ms(ctx);
                                set_timer_ms(hwnd, ctx, want);
                            }
                        }
                    }
                }
                if hide_now {
                    ShowWindow(hwnd, SW_HIDE);
                }
            }
            0
        }
        WM_MOUSELEAVE => {
            if let Some(m) = PILL_STATE.get() {
                if let Ok(mut g) = m.lock() {
                    if let Some(ctx) = g.as_mut() {
                        ctx.tracking_leave = false;
                        ctx.cursor_inside = false;
                        ctx.chev_click_suppressed = false;
                        let p = ctx.pressed;
                        set_hover_press(hwnd, ctx, None, p);
                        if ctx.expanded {
                            ctx.hover_close_at = Some(Instant::now());
                            set_timer_ms(hwnd, ctx, ANIM_TICK_MS);
                        }
                        if (ctx.notch_x_ratio - 0.5).abs() > 0.002 && !ctx.drag_active {
                            ctx.return_wait_since = Some(Instant::now());
                        }
                        repaint_now(hwnd, ctx);
                    }
                }
            }
            0
        }
        WM_MOUSEMOVE => {
            let x = (lparam & 0xFFFF) as i16 as f32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as f32;
            if let Some(m) = PILL_STATE.get() {
                if let Ok(mut g) = m.lock() {
                    if let Some(ctx) = g.as_mut() {
                        if !ctx.tracking_leave {
                            let mut tme = TrackMouseEventStruct {
                                cb_size: std::mem::size_of::<TrackMouseEventStruct>() as u32,
                                dw_flags: TME_LEAVE,
                                hwnd_track: hwnd,
                                dw_hover_time: 0,
                            };
                            TrackMouseEvent(&mut tme);
                            ctx.tracking_leave = true;
                        }
                        ctx.cursor_inside = true;
                        ctx.hover_close_at = None;

                        if ctx.drag_active {
                            ctx.return_anim = None;
                            ctx.return_wait_since = None;
                            let mut pt = POINT { x: 0, y: 0 };
                            GetCursorPos(&mut pt);
                            let dx = pt.x - ctx.drag_start_pt_x;
                            if ctx.drag_moved || dx.abs() >= 4 {
                                ctx.drag_moved = true;
                                let (sw, _sh) = screen_size();
                                let (min_x, max_x) = notch_x_bounds(sw, ctx.win_w, ctx.scale);
                                let nx = (ctx.drag_start_win_x + dx).clamp(min_x, max_x);
                                ctx.pos_x = nx;
                                ctx.notch_x_ratio = notch_ratio_from_x(sw, ctx.win_w, ctx.scale, nx);
                                publish_cutout(ctx, true);
                                repaint_now(hwnd, ctx);
                                SetWindowPos(
                                    hwnd,
                                    HWND_TOPMOST,
                                    nx,
                                    ctx.pos_y,
                                    0,
                                    0,
                                    SWP_NOSIZE | SWP_NOACTIVATE,
                                );
                            }
                        } else {
                            let h = find_hit(&ctx.hits, x, y);
                            if h != Some(HitId::ChevronBtn) {
                                ctx.chev_click_suppressed = false;
                            }
                            if h == Some(HitId::ChevronBtn) && !ctx.expanded && !ctx.chev_click_suppressed {
                                ctx.expanded = true;
                                ctx.expand_anim.set_target(1.0, PANEL_OPEN_OMEGA, PANEL_OPEN_ZETA);
                                set_timer_ms(hwnd, ctx, ANIM_TICK_MS);
                            }
                            if h != ctx.hovered {
                                let p = ctx.pressed;
                                set_hover_press(hwnd, ctx, h, p);
                                repaint_now(hwnd, ctx);
                            }
                            SetCursor(LoadCursorW(
                                std::ptr::null_mut(),
                                if h.is_some() { IDC_HAND } else { IDC_ARROW },
                            ));
                        }
                    }
                }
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
                        if h == Some(HitId::NotchBody) {
                            let mut pt = POINT { x: 0, y: 0 };
                            let mut wr: RECT = std::mem::zeroed();
                            GetCursorPos(&mut pt);
                            GetWindowRect(hwnd, &mut wr);
                            // Grabbing during glide cancels return immediately.
                            ctx.return_anim = None;
                            ctx.return_wait_since = None;
                            ctx.drag_active = true;
                            ctx.drag_moved = false;
                            ctx.drag_start_pt_x = pt.x;
                            ctx.drag_start_win_x = wr.left;
                        }
                        let hv = ctx.hovered;
                        set_hover_press(hwnd, ctx, hv, h);
                        repaint_now(hwnd, ctx);
                    }
                }
            }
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
                        if moved {
                            // Start 5s idle return timer (never persist dragged notch_x).
                            if (ctx.notch_x_ratio - 0.5).abs() > 0.002 {
                                ctx.return_wait_since = Some(Instant::now());
                                let want = desired_timer_ms(ctx);
                                set_timer_ms(hwnd, ctx, want);
                            }
                        } else if let Some(id) = was {
                            if now_hit == Some(id) {
                                handle_click(hwnd, ctx, id);
                            }
                        }
                        repaint_now(hwnd, ctx);
                    }
                }
            }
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
    // Always start centered on launch (0.5); dragged position auto-returns after 5s.
    let saved_ratio = 0.5_f32;

    let (sw, _sh) = screen_size();
    let init_w = WIN_BASE_W as i32;
    let init_h = (NOTCH_H + GLOW_PAD) as i32;
    let init_x = notch_pos_x(sw, init_w, 1.0, saved_ratio);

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
        body_h: NOTCH_H,
        pos_x: init_x,
        pos_y: 0,
        notch_x_ratio: saved_ratio,
        visible: false,
        expanded: false,
        expand_anim: SpringVal::new(0.0, PANEL_CLOSE_OMEGA, PANEL_CLOSE_ZETA),
        show_t: 0.0,
        show_target: 0.0,
        pause_mix: if paused { 1.0 } else { 0.0 },
        breath_t: 0.0,
        drag_active: false,
        drag_moved: false,
        drag_start_pt_x: 0,
        drag_start_win_x: init_x,
        return_wait_since: None,
        return_anim: None,
        tracking_leave: false,
        cursor_inside: false,
        hover_close_at: None,
        chev_click_suppressed: false,
        sd_cache: Vec::new(),
        sd_cache_key: (0, 0, 0, 0),
        timer_ms: 0,
        last_tick: Instant::now(),
        hdc_mem: std::ptr::null_mut(),
        hbm: std::ptr::null_mut(),
        bits: std::ptr::null_mut(),
        surf_w: 0,
        surf_h: 0,
    })));

    let class_name = wide("AgentToPCPillClass");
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
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class_name.as_ptr(),
            wide("AgentToPC Notch").as_ptr(),
            WS_POPUP,
            init_x,
            0,
            init_w,
            init_h,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinst,
            std::ptr::null(),
        );
        if !hwnd.is_null() {
            // Exclude notch from all screen captures / live stream frames.
            #[cfg(debug_assertions)]
            let exclude = std::env::var("AGENTTOPC_PILL_CAPTURE_PROOF").is_err();
            #[cfg(not(debug_assertions))]
            let exclude = true;
            if exclude {
                SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
            }
            let dpi = GetDpiForWindow(hwnd);
            let scale = if dpi > 0 { dpi as f32 / 96.0 } else { 1.0 };
            if let Some(m) = PILL_STATE.get() {
                if let Ok(mut g) = m.lock() {
                    if let Some(ctx) = g.as_mut() {
                        ctx.scale = scale;
                        let (w, h, body_h) = target_dims(ctx);
                        ctx.win_w = w;
                        ctx.win_h = h;
                        ctx.body_h = body_h;
                        ctx.pos_x = notch_pos_x(sw, w, ctx.scale, ctx.notch_x_ratio);
                    }
                }
            }
            *state.pill_hwnd.lock().unwrap() = hwnd as isize;
            sync_pill(hwnd);
        }
        hwnd
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notch_silhouette_shoulders_and_bottom_corners() {
        // scale 1.0: glow_pad=28, shoulder_r=15, bot_r=17.5, w=394, body_h=40, bezel_h=6
        let w = 394.0;
        let body_h = 40.0;
        // Inside opaque notch body
        assert!(notch_silhouette_sd(197.0, 24.0, w, body_h, 6.0, 15.0, 17.5, 28.0) < 0.0);
        // Inside top bezel strip left of shoulder is opaque (-3px) matching border.rs
        assert!((notch_silhouette_sd(10.0, 3.0, w, body_h, 6.0, 15.0, 17.5, 28.0) + 3.0).abs() < 1e-3);
        // Below top bezel left of shoulder matches straight top border distance (py - bezel_h = 4px)
        assert!((notch_silhouette_sd(10.0, 10.0, w, body_h, 6.0, 15.0, 17.5, 28.0) - 4.0).abs() < 1e-3);
        // Directly below bottom edge is positive (glow zone)
        let d_bot = notch_silhouette_sd(197.0, 42.0, w, body_h, 6.0, 15.0, 17.5, 28.0);
        assert!((d_bot - 2.0).abs() < 1e-3, "got {d_bot}");
        // Left of straight notch wall (x=40, y=22.0; wall at 43, scy=21, corner cy=22.5) -> d=3px
        let d_left = notch_silhouette_sd(40.0, 22.0, w, body_h, 6.0, 15.0, 17.5, 28.0);
        assert!((d_left - 3.0).abs() < 1e-3, "got {d_left}");
        // Right of straight notch wall mirrored (x=354, y=22.0; wall at 351) -> d=3px
        let d_right = notch_silhouette_sd(354.0, 22.0, w, body_h, 6.0, 15.0, 17.5, 28.0);
        assert!((d_right - 3.0).abs() < 1e-3, "got {d_right}");
        // Outside bottom-left rounded corner (x=40, y=30; cy=22.5) -> diagonal distance > 3px
        assert!(notch_silhouette_sd(40.0, 30.0, w, body_h, 6.0, 15.0, 17.5, 28.0) > 3.0);
        // Inside concave shoulder fillet material near (42, 7) is negative (opaque)
        assert!(notch_silhouette_sd(42.0, 7.0, w, body_h, 6.0, 15.0, 17.5, 28.0) < 0.0);
        // Outside rounded bottom-left corner (44, 39) is positive (glow zone)
        assert!(notch_silhouette_sd(44.0, 39.0, w, body_h, 6.0, 15.0, 17.5, 28.0) > 0.0);
    }

    #[test]
    fn notch_glow_stronger_than_border_and_paused_dimmer() {
        // Peak 0.62 > border peak 0.49, and stronger at every spread distance inside falloff
        for d in [0.0, 1.0, 2.0, 3.5, 5.5, 8.0, 11.0, 13.0] {
            assert!(
                active_glow_alpha(d) > crate::border::active_glow_alpha(d),
                "notch glow must exceed border glow at d={d}"
            );
        }
        assert_eq!(active_glow_alpha(16.0), 0.0);
        assert!((paused_glow_alpha(0.0) - active_glow_alpha(0.0) * 0.35).abs() < 1e-4);
        assert_eq!(paused_glow_alpha(8.0), 0.0);
    }

    #[test]
    fn notch_position_ratio_roundtrip_and_clamp() {
        // scale 1.0: inset = 28 + 15 - 6 = 37 -> min=-37, max=1920-394+37=1563
        assert_eq!(notch_pos_x(1920, 394, 1.0, 0.0), -37);
        assert_eq!(notch_pos_x(1920, 394, 1.0, 0.5), 763);
        assert_eq!(notch_pos_x(1920, 394, 1.0, 1.0), 1563);
        assert_eq!(notch_pos_x(1920, 394, 1.0, -2.0), -37);
        assert_eq!(notch_pos_x(1920, 394, 1.0, 3.0), 1563);
        let r = notch_ratio_from_x(1920, 394, 1.0, 763);
        assert!((r - 0.5).abs() < 1e-3);
    }

    #[test]
    fn notch_hit_body_excludes_glow_and_shoulders() {
        // scale 1.0: body x in [43, 351], y in [6, 40]
        assert!(!hit_inside_notch_body(10.0, 24.0, 394.0, 40.0, 1.0));
        assert!(!hit_inside_notch_body(38.0, 24.0, 394.0, 40.0, 1.0));
        assert!(!hit_inside_notch_body(356.0, 24.0, 394.0, 40.0, 1.0));
        assert!(!hit_inside_notch_body(197.0, 50.0, 394.0, 40.0, 1.0));
        assert!(!hit_inside_notch_body(197.0, 2.0, 394.0, 40.0, 1.0));
        assert!(hit_inside_notch_body(197.0, 24.0, 394.0, 40.0, 1.0));
    }

    #[test]
    fn notch_morph_curve_matches_border() {
        assert_eq!(morph_ease(0.0), 0.0);
        assert_eq!(morph_ease(1.0), 1.0);
        assert!(morph_ease(0.5) > 0.75);
    }

    #[test]
    fn border_handoff_seam_is_continuous() {
        // At x=0 (left edge of pill window, matching border.rs cutout edge),
        // pill.rs must produce the exact same bezel/glow alpha as border.rs.
        let s = 1.25_f32;
        let w = (WIN_BASE_W * s).round();
        let body_h = NOTCH_H * s;
        let bezel_h = (BEZEL_W * s).round();
        let shoulder_r = SHOULDER_R * s;
        let bot_r = BOT_R * s;
        let glow_pad = GLOW_PAD * s;
        for y in [3.0, 7.0, 8.0, 10.0, 14.0, 20.0, 28.0, 34.0] {
            let sd_p = notch_silhouette_sd(0.5, y + 0.5, w, body_h, bezel_h, shoulder_r, bot_r, glow_pad);
            let sd_b = y + 0.5 - bezel_h;
            assert!((sd_p - sd_b).abs() < 1e-3, "y={y}: sd_p={sd_p} vs sd_b={sd_b}");
            if sd_p > 0.0 {
                let d_logical = sd_p / s;
                let n_blend = smoothstep(0.5 / glow_pad);
                let pill_a = crate::border::active_glow_alpha(d_logical) * (1.0 - n_blend)
                    + active_glow_alpha(d_logical) * n_blend;
                let border_a = crate::border::active_glow_alpha(d_logical);
                assert!(
                    (pill_a - border_a).abs() < 0.005,
                    "seam jump at y={y}: pill_a={pill_a} border_a={border_a}"
                );
            }
        }
    }
}
