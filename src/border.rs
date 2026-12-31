use crate::state::{AppState, WM_APP_BORDER_SYNC};
use crate::win32::{screen_size, wide};
use std::sync::atomic::Ordering;
use std::sync::{Arc, OnceLock};
use std::time::Instant;
use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, AC_SRC_ALPHA,
    AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, KillTimer, RegisterClassW, SetTimer,
    SetWindowDisplayAffinity, SetWindowPos, ShowWindow, UpdateLayeredWindow, HWND_TOPMOST,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_HIDE, SW_SHOWNOACTIVATE, ULW_ALPHA, WNDCLASSW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

const WDA_EXCLUDEFROMCAPTURE: u32 = 0x0000_0011;
const TIMER_TICK: usize = 1;
const TIMER_INTERVAL_MS: u32 = 33; // ~30 fps during animations / active breathing

// Exact reference design tokens extracted from live Muse overlay (logical CSS px, scaled by DPI)
pub const BEZEL_W: f32 = 6.0;
pub const FILLET_R: f32 = 12.0; // measured 11.88 CSS px (rms 0.23px)
const BEZEL_RGB: (f32, f32, f32) = (11.0 / 255.0, 11.0 / 255.0, 12.0 / 255.0); // #0b0b0c

const ACTIVE_GLOW_RGB: (f32, f32, f32) = (228.0 / 255.0, 219.0 / 255.0, 210.0 / 255.0); // #E4DBD2
const ACTIVE_FALLOFF_PX: f32 = 14.0;
// Tight hugging rim: preserves exact 0.49 peak from live Muse while fading fast with zero fog.
const ACTIVE_GLOW_STOPS: [(f32, f32); 8] = [
    (0.0, 0.49),
    (1.0, 0.34),
    (2.0, 0.21),
    (3.5, 0.12),
    (5.5, 0.065),
    (8.0, 0.032),
    (11.0, 0.012),
    (14.0, 0.00),
];

const PAUSED_GLOW_RGB: (f32, f32, f32) = (138.0 / 255.0, 141.0 / 255.0, 145.0 / 255.0); // #8a8d91
const PAUSED_INTENSITY_SCALE: f32 = 0.35; // 35% of Active intensity
const PAUSED_SPREAD_RATIO: f32 = 0.5; // half of Active spread (13px)

// Animation timings
const MORPH_DURATION_SECS: f32 = 0.52;
const PAUSE_FADE_SECS: f32 = 0.28;
const BREATH_PERIOD_SECS: f32 = 3.5;
const BREATH_DEPTH: f32 = 0.13; // ~13% subtle opacity variation (1.00 .. 0.87)

struct BorderCtx {
    state: Arc<AppState>,
    w: i32,
    h: i32,
    scale: f32,
    visible: bool,
    timer_on: bool,
    /// Linear progress for show/hide morph: 0.0 = hidden, 1.0 = fully shown
    show_t: f32,
    show_target: f32,
    /// Linear progress for Active <-> Paused cross-fade: 0.0 = Active, 1.0 = Paused
    pause_mix: f32,
    /// Accumulated time (seconds) for Active slow breathing
    breath_t: f32,
    last_tick: Instant,
    reassert_counter: u32,
    hdc_mem: *mut core::ffi::c_void,
    hbm: *mut core::ffi::c_void,
    bits: *mut u32,
}

unsafe impl Send for BorderCtx {}
unsafe impl Sync for BorderCtx {}

static BORDER_STATE: OnceLock<std::sync::Mutex<Option<BorderCtx>>> = OnceLock::new();

fn smoothstep(x: f32) -> f32 {
    let t = x.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Evaluates CSS `cubic-bezier(x1, y1, x2, y2)` at normalized time `x` in `[0, 1]`.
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

pub fn active_glow_alpha(d_logical: f32) -> f32 {
    if d_logical <= 0.0 {
        return ACTIVE_GLOW_STOPS[0].1;
    }
    if d_logical >= ACTIVE_FALLOFF_PX {
        return 0.0;
    }
    for win in ACTIVE_GLOW_STOPS.windows(2) {
        let (d0, a0) = win[0];
        let (d1, a1) = win[1];
        if d_logical <= d1 {
            let f = (d_logical - d0) / (d1 - d0);
            return a0 + (a1 - a0) * f;
        }
    }
    0.0
}

pub fn paused_glow_alpha(d_logical: f32) -> f32 {
    active_glow_alpha(d_logical / PAUSED_SPREAD_RATIO) * PAUSED_INTENSITY_SCALE
}

fn breath_factor(breath_t: f32, pause_eased: f32) -> f32 {
    let wave = 0.5 * (1.0 - (std::f32::consts::TAU * breath_t / BREATH_PERIOD_SECS).cos());
    let active_mul = 1.0 - BREATH_DEPTH * wave;
    active_mul * (1.0 - pause_eased) + 1.0 * pause_eased
}

/// Signed distance to the inner rounded rectangle (`sd > 0` inside bezel/fillet, `sd < 0` inside screen area).
fn inner_rrect_sd(px: f32, py: f32, w: f32, h: f32, frame_w: f32, fillet_r: f32) -> f32 {
    let inner_hw = (w * 0.5 - frame_w).max(0.0);
    let inner_hh = (h * 0.5 - frame_w).max(0.0);
    let r = fillet_r.min(inner_hw).min(inner_hh).max(0.0);
    let qx = (px - w * 0.5).abs() - (inner_hw - r);
    let qy = (py - h * 0.5).abs() - (inner_hh - r);
    let out_x = qx.max(0.0);
    let out_y = qy.max(0.0);
    let outside = (out_x * out_x + out_y * out_y).sqrt();
    let inside = qx.max(qy).min(0.0);
    outside + inside - r
}

#[derive(Clone, Copy)]
struct FrameParams {
    w: f32,
    h: f32,
    scale: f32,
    frame_w: f32,
    fillet_r: f32,
    show_eased: f32,
    pause_eased: f32,
    breath_mul: f32,
    glow_r: f32,
    glow_g: f32,
    glow_b: f32,
}

impl FrameParams {
    fn from_ctx(ctx: &BorderCtx) -> Self {
        let show_eased = morph_ease(ctx.show_t);
        let pause_eased = smoothstep(ctx.pause_mix);
        let breath_mul = breath_factor(ctx.breath_t, pause_eased);
        let glow_r = ACTIVE_GLOW_RGB.0 * (1.0 - pause_eased) + PAUSED_GLOW_RGB.0 * pause_eased;
        let glow_g = ACTIVE_GLOW_RGB.1 * (1.0 - pause_eased) + PAUSED_GLOW_RGB.1 * pause_eased;
        let glow_b = ACTIVE_GLOW_RGB.2 * (1.0 - pause_eased) + PAUSED_GLOW_RGB.2 * pause_eased;
        // Snap settled bezel width to integer physical px (matches Muse 8px @ 1.25x) so the
        // first glow row gets full peak brightness instead of a 50% anti-aliased smear.
        let raw_fw = BEZEL_W * ctx.scale * show_eased;
        let frame_w = if show_eased >= 0.999 {
            raw_fw.round()
        } else {
            raw_fw
        };
        Self {
            w: ctx.w as f32,
            h: ctx.h as f32,
            scale: ctx.scale,
            frame_w,
            fillet_r: FILLET_R * ctx.scale * show_eased,
            show_eased,
            pause_eased,
            breath_mul,
            glow_r,
            glow_g,
            glow_b,
        }
    }
}

#[inline]
fn compose_pixel(px: f32, py: f32, p: &FrameParams) -> u32 {
    if p.show_eased <= 0.0005 {
        return 0;
    }
    let sd = inner_rrect_sd(px, py, p.w, p.h, p.frame_w, p.fillet_r);
    let bezel_cov = (sd + 0.5).clamp(0.0, 1.0);
    let a_b = bezel_cov * p.show_eased;

    let a_g = if bezel_cov < 1.0 {
        let d_logical = (-sd).max(0.0) / p.scale;
        let ga = active_glow_alpha(d_logical) * (1.0 - p.pause_eased)
            + paused_glow_alpha(d_logical) * p.pause_eased;
        ga * p.breath_mul * p.show_eased
    } else {
        0.0
    };

    if a_b <= 0.0 && a_g <= 0.0 {
        return 0;
    }

    // Porter-Duff source-over: bezel (#0b0b0c) over soft glow
    let inv_b = 1.0 - a_b;
    let out_a = (a_b + a_g * inv_b).clamp(0.0, 1.0);
    let out_r = (BEZEL_RGB.0 * a_b + p.glow_r * a_g * inv_b).clamp(0.0, 1.0);
    let out_g = (BEZEL_RGB.1 * a_b + p.glow_g * a_g * inv_b).clamp(0.0, 1.0);
    let out_b = (BEZEL_RGB.2 * a_b + p.glow_b * a_g * inv_b).clamp(0.0, 1.0);

    let ai = (out_a * 255.0).round() as u32;
    let ri = (out_r * 255.0).round() as u32;
    let gi = (out_g * 255.0).round() as u32;
    let bi = (out_b * 255.0).round() as u32;
    (ai << 24) | (ri << 16) | (gi << 8) | bi
}

fn render_and_push(hwnd: HWND, ctx: &mut BorderCtx) {
    if ctx.bits.is_null() || ctx.w <= 0 || ctx.h <= 0 {
        return;
    }
    let w = ctx.w as usize;
    let h = ctx.h as usize;
    let buf = unsafe { std::slice::from_raw_parts_mut(ctx.bits, w * h) };
    let p = FrameParams::from_ctx(ctx);

    // Only touch the perimeter band; the interior stays permanently 0 (transparent).
    let band = ((BEZEL_W + FILLET_R.max(ACTIVE_FALLOFF_PX)) * ctx.scale).ceil() as usize + 2;
    let top_h = band.min(h);
    let bot_y0 = h.saturating_sub(band).max(top_h);
    let left_w = band.min(w);
    let right_x0 = w.saturating_sub(band).max(left_w);

    // Top band: clear out the live pill window span (clamped away from screen corner fillets)
    // so the border never draws bezel or glow behind the pill and never double-blends.
    let cutout = if ctx.state.pill_cutout_active.load(Ordering::Acquire) {
        let safe = ((BEZEL_W + FILLET_R) * ctx.scale).ceil() as i32;
        let cl = ctx.state.pill_cutout_left.load(Ordering::Acquire).max(safe);
        let cr = ctx
            .state
            .pill_cutout_right
            .load(Ordering::Acquire)
            .min(ctx.w - safe);
        if cr > cl {
            Some((cl as usize, cr as usize))
        } else {
            None
        }
    } else {
        None
    };
    for y in 0..top_h {
        let py = y as f32 + 0.5;
        let row = y * w;
        if let Some((cl, cr)) = cutout {
            for x in 0..cl.min(w) {
                buf[row + x] = compose_pixel(x as f32 + 0.5, py, &p);
            }
            for x in cl.min(w)..cr.min(w) {
                buf[row + x] = 0;
            }
            for x in cr.min(w)..w {
                buf[row + x] = compose_pixel(x as f32 + 0.5, py, &p);
            }
        } else {
            for x in 0..w {
                buf[row + x] = compose_pixel(x as f32 + 0.5, py, &p);
            }
        }
    }
    // Bottom band
    for y in bot_y0..h {
        let py = y as f32 + 0.5;
        let row = y * w;
        for x in 0..w {
            buf[row + x] = compose_pixel(x as f32 + 0.5, py, &p);
        }
    }
    // Left + right straight bands (compute each horizontal profile once)
    if bot_y0 > top_h {
        let mid_py = h as f32 * 0.5;
        let mut left_prof = vec![0u32; left_w];
        for (x, slot) in left_prof.iter_mut().enumerate() {
            *slot = compose_pixel(x as f32 + 0.5, mid_py, &p);
        }
        let right_w = w - right_x0;
        let mut right_prof = vec![0u32; right_w];
        for (i, slot) in right_prof.iter_mut().enumerate() {
            *slot = compose_pixel((right_x0 + i) as f32 + 0.5, mid_py, &p);
        }
        for y in top_h..bot_y0 {
            let row = y * w;
            buf[row..row + left_w].copy_from_slice(&left_prof);
            buf[row + right_x0..row + w].copy_from_slice(&right_prof);
        }
    }

    let size = SIZE {
        cx: ctx.w,
        cy: ctx.h,
    };
    let pt_src = POINT { x: 0, y: 0 };
    let pt_dst = POINT { x: 0, y: 0 };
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

fn ensure_surface(hwnd: HWND, ctx: &mut BorderCtx) {
    if !ctx.bits.is_null() {
        return;
    }
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi > 0 {
        ctx.scale = (dpi as f32 / 96.0).clamp(1.0, 4.0);
    }
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: ctx.w,
            biHeight: -ctx.h, // top-down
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
            // Zero-init all pixels (interior stays alpha=0 permanently).
            std::ptr::write_bytes(bits as *mut u32, 0, (ctx.w * ctx.h) as usize);
            ctx.hdc_mem = hdc as _;
            ctx.hbm = hbm as _;
            ctx.bits = bits as *mut u32;
        } else if !hdc.is_null() {
            DeleteDC(hdc);
        }
    }
}

fn needs_timer(ctx: &BorderCtx) -> bool {
    let show_anim = (ctx.show_target - ctx.show_t).abs() > 0.001;
    let target_mix = if ctx.state.sharing_paused.load(Ordering::SeqCst) {
        1.0
    } else {
        0.0
    };
    let pause_anim = (target_mix - ctx.pause_mix).abs() > 0.001;
    let active_breathing = ctx.visible && ctx.show_target > 0.5 && target_mix < 0.5;
    show_anim || pause_anim || active_breathing
}

fn set_timer_state(hwnd: HWND, ctx: &mut BorderCtx, want: bool) {
    if want && !ctx.timer_on {
        unsafe {
            SetTimer(hwnd, TIMER_TICK, TIMER_INTERVAL_MS, None);
        }
        ctx.timer_on = true;
    } else if !want && ctx.timer_on {
        unsafe {
            KillTimer(hwnd, TIMER_TICK);
        }
        ctx.timer_on = false;
    }
}

fn sync_border(hwnd: HWND) {
    if let Some(m) = BORDER_STATE.get() {
        if let Ok(mut guard) = m.lock() {
            if let Some(ctx) = guard.as_mut() {
                let active = ctx.state.server_running.load(Ordering::SeqCst)
                    && (ctx.state.perm("screen_sharing") || ctx.state.perm("screen_control"));
                let paused = ctx.state.sharing_paused.load(Ordering::SeqCst);
                let target_mix = if paused { 1.0 } else { 0.0 };

                if active {
                    ensure_surface(hwnd, ctx);
                    ctx.show_target = 1.0;
                    ctx.last_tick = Instant::now();
                    if !ctx.visible {
                        ctx.pause_mix = target_mix;
                        ctx.breath_t = ctx.state.start_instant.elapsed().as_secs_f32() % BREATH_PERIOD_SECS;
                        ctx.show_t = 0.0;
                        ctx.visible = true;
                        render_and_push(hwnd, ctx);
                        unsafe {
                            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                            SetWindowPos(
                                hwnd,
                                HWND_TOPMOST,
                                0,
                                0,
                                0,
                                0,
                                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
                            );
                        }
                    } else {
                        ctx.breath_t = ctx.state.start_instant.elapsed().as_secs_f32() % BREATH_PERIOD_SECS;
                        render_and_push(hwnd, ctx);
                    }
                    let want = needs_timer(ctx);
                    set_timer_state(hwnd, ctx, want);
                } else if ctx.visible {
                    ctx.show_target = 0.0;
                    ctx.last_tick = Instant::now();
                    set_timer_state(hwnd, ctx, true);
                } else {
                    ctx.show_t = 0.0;
                    ctx.show_target = 0.0;
                    set_timer_state(hwnd, ctx, false);
                }
            }
        }
    }
}

unsafe extern "system" fn border_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    const WM_TIMER: u32 = 0x0113;
    const WM_DESTROY: u32 = 0x0002;
    match msg {
        WM_APP_BORDER_SYNC => {
            sync_border(hwnd);
            0
        }
        WM_TIMER => {
            if let Some(m) = BORDER_STATE.get() {
                if let Ok(mut guard) = m.lock() {
                    if let Some(ctx) = guard.as_mut() {
                        if ctx.visible {
                            let now = Instant::now();
                            let dt = now.duration_since(ctx.last_tick).as_secs_f32().clamp(0.0, 0.1);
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
                            let paused = ctx.state.sharing_paused.load(Ordering::SeqCst);
                            let target_mix = if paused { 1.0 } else { 0.0 };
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

                            // Subtle slow breathing only while Active (phase-locked with pill.rs)
                            if ctx.show_target > 0.5 && ctx.pause_mix < 0.999 {
                                ctx.breath_t = ctx.state.start_instant.elapsed().as_secs_f32() % BREATH_PERIOD_SECS;
                                dirty = true;
                            }

                            if dirty {
                                render_and_push(hwnd, ctx);
                            }

                            // Finish hiding once hide morph completes
                            if ctx.show_target <= 0.0 && ctx.show_t <= 0.001 {
                                ctx.visible = false;
                                ctx.show_t = 0.0;
                                ShowWindow(hwnd, SW_HIDE);
                                set_timer_state(hwnd, ctx, false);
                                return 0;
                            }

                            // Stop timer completely when Paused and settled (zero idle CPU redraw)
                            if !needs_timer(ctx) {
                                set_timer_state(hwnd, ctx, false);
                                return 0;
                            }

                            ctx.reassert_counter += 1;
                            if ctx.reassert_counter % 60 == 0 {
                                SetWindowPos(
                                    hwnd,
                                    HWND_TOPMOST,
                                    0,
                                    0,
                                    0,
                                    0,
                                    SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
                                );
                                let ph = *ctx.state.pill_hwnd.lock().unwrap();
                                if ph != 0 {
                                    SetWindowPos(
                                        ph as HWND,
                                        HWND_TOPMOST,
                                        0,
                                        0,
                                        0,
                                        0,
                                        SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
                                    );
                                }
                            }
                        } else {
                            set_timer_state(hwnd, ctx, false);
                        }
                    }
                }
            }
            0
        }
        WM_DESTROY => {
            if let Some(m) = BORDER_STATE.get() {
                if let Ok(mut guard) = m.lock() {
                    if let Some(ctx) = guard.as_mut() {
                        set_timer_state(hwnd, ctx, false);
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

pub fn create_border_window(state: Arc<AppState>) -> HWND {
    let (w, h) = screen_size();
    let _ = BORDER_STATE.set(std::sync::Mutex::new(Some(BorderCtx {
        state: state.clone(),
        w,
        h,
        scale: 1.0,
        visible: false,
        timer_on: false,
        show_t: 0.0,
        show_target: 0.0,
        pause_mix: if state.sharing_paused.load(Ordering::SeqCst) {
            1.0
        } else {
            0.0
        },
        breath_t: 0.0,
        last_tick: Instant::now(),
        reassert_counter: 0,
        hdc_mem: std::ptr::null_mut(),
        hbm: std::ptr::null_mut(),
        bits: std::ptr::null_mut(),
    })));

    let class_name = wide("AgentToPCBorderClass");
    let hinst = unsafe { GetModuleHandleW(std::ptr::null()) };
    let wc = WNDCLASSW {
        style: 0,
        lpfnWndProc: Some(border_wndproc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinst,
        hIcon: std::ptr::null_mut(),
        hCursor: std::ptr::null_mut(),
        hbrBackground: std::ptr::null_mut(),
        lpszMenuName: std::ptr::null(),
        lpszClassName: class_name.as_ptr(),
    };
    unsafe {
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
            class_name.as_ptr(),
            wide("AgentToPC Border").as_ptr(),
            WS_POPUP,
            0,
            0,
            w,
            h,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinst,
            std::ptr::null(),
        );
        if !hwnd.is_null() {
            // Exclude border from all screenshots / live stream captures (Win10 2004+/Win11).
            #[cfg(debug_assertions)]
            let exclude = std::env::var("AGENTTOPC_BORDER_CAPTURE_PROOF").is_err();
            #[cfg(not(debug_assertions))]
            let exclude = true;
            if exclude {
                SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
            }
            *state.border_hwnd.lock().unwrap() = hwnd as isize;
            sync_border(hwnd);
        }
        hwnd
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f32, b: f32, eps: f32) -> bool {
        (a - b).abs() <= eps
    }

    #[test]
    fn active_glow_matches_exact_stops() {
        for &(d, expected) in &ACTIVE_GLOW_STOPS {
            assert!(
                approx(active_glow_alpha(d), expected, 1e-4),
                "d={d} got {} expected {expected}",
                active_glow_alpha(d)
            );
        }
        assert_eq!(active_glow_alpha(30.0), 0.0);
    }

    #[test]
    fn paused_glow_is_dimmer_and_half_spread() {
        assert!(approx(paused_glow_alpha(0.0), 0.49 * 0.35, 1e-4));
        assert!(approx(paused_glow_alpha(5.0), active_glow_alpha(10.0) * 0.35, 1e-4));
        assert_eq!(paused_glow_alpha(7.0), 0.0);
        assert_eq!(paused_glow_alpha(13.0), 0.0);
    }

    #[test]
    fn cubic_bezier_matches_reference_curve() {
        assert_eq!(morph_ease(0.0), 0.0);
        assert_eq!(morph_ease(1.0), 1.0);
        let mut prev = 0.0;
        for i in 1..20 {
            let v = morph_ease(i as f32 / 20.0);
            assert!(v >= prev, "non-monotonic at step {i}");
            prev = v;
        }
        // Fast ease-out should be well past linear halfway
        assert!(morph_ease(0.5) > 0.75, "ease(0.5)={}", morph_ease(0.5));
    }

    #[test]
    fn inner_rrect_geometry_6px_bezel_12px_fillet() {
        let w = 400.0;
        let h = 300.0;
        // Straight edge midpoint (x=6, y=150) lies on sd=0
        assert!(approx(inner_rrect_sd(6.0, 150.0, w, h, 6.0, 12.0), 0.0, 1e-4));
        assert!(approx(inner_rrect_sd(200.0, 6.0, w, h, 6.0, 12.0), 0.0, 1e-4));
        // Outer bezel pixel is positive (inside bezel)
        assert!(inner_rrect_sd(3.0, 150.0, w, h, 6.0, 12.0) > 0.0);
        // Corner fillet arc: center is (18, 18), radius 12 -> diagonal point is (18 - 12/sqrt(2), 18 - 12/sqrt(2))
        let off = 12.0 * std::f32::consts::FRAC_1_SQRT_2;
        assert!(approx(
            inner_rrect_sd(18.0 - off, 18.0 - off, w, h, 6.0, 12.0),
            0.0,
            1e-3
        ));
        // Corner outside the arc (at 7,7) must be inside the #0b0b0c fillet
        assert!(inner_rrect_sd(7.0, 7.0, w, h, 6.0, 12.0) > 0.0);
    }

    #[test]
    fn compose_pixel_colors_and_breath() {
        let active = FrameParams {
            w: 400.0,
            h: 300.0,
            scale: 1.0,
            frame_w: 6.0,
            fillet_r: 12.0,
            show_eased: 1.0,
            pause_eased: 0.0,
            breath_mul: 1.0,
            glow_r: ACTIVE_GLOW_RGB.0,
            glow_g: ACTIVE_GLOW_RGB.1,
            glow_b: ACTIVE_GLOW_RGB.2,
        };
        // Bezel pixel (2, 150): opaque #0b0b0c
        assert_eq!(compose_pixel(2.0, 150.0, &active), 0xFF0B_0B0C);
        // Interior pixel (100, 150): transparent
        assert_eq!(compose_pixel(100.0, 150.0, &active), 0);
        // Peak glow pixel right at bezel inner edge (6.5, 150.0): warm #E4DBD2 glow (~0.415 at 0.5px)
        let peak_px = compose_pixel(6.5, 150.0, &active);
        let peak_a = (peak_px >> 24) & 0xFF;
        assert!(peak_a >= 100 && peak_a <= 128, "unexpected active peak alpha {peak_a}");
        // 1px inside bezel edge (7.0, 150.0): tight fast falloff (~0.34)
        let glow_px = compose_pixel(7.0, 150.0, &active);
        let ga = (glow_px >> 24) & 0xFF;
        let gr = (glow_px >> 16) & 0xFF;
        let gg = (glow_px >> 8) & 0xFF;
        let gb = glow_px & 0xFF;
        assert!(ga >= 80 && ga <= 96, "unexpected active glow alpha at 1px {ga}");
        assert!(gr >= gg && gg >= gb, "expected warm #E4DBD2 tint, got ({gr},{gg},{gb})");

        // Paused frame: cooler #8a8d91, much dimmer
        let paused = FrameParams {
            pause_eased: 1.0,
            glow_r: PAUSED_GLOW_RGB.0,
            glow_g: PAUSED_GLOW_RGB.1,
            glow_b: PAUSED_GLOW_RGB.2,
            ..active
        };
        let p_px = compose_pixel(7.0, 150.0, &paused);
        let pa = (p_px >> 24) & 0xFF;
        let pr = (p_px >> 16) & 0xFF;
        let pb = p_px & 0xFF;
        assert!(pa >= 15 && pa < ga / 2, "unexpected paused alpha {pa} vs active {ga}");
        assert!(pb >= pr, "expected cooler #8a8d91 tint, got ({pr}, {pb})");

        // Breath stays in [0.87, 1.00] while Active and is exact 1.0 when Paused
        let min_b = breath_factor(BREATH_PERIOD_SECS * 0.5, 0.0);
        let max_b = breath_factor(0.0, 0.0);
        assert!(approx(max_b, 1.0, 1e-4));
        assert!(approx(min_b, 0.87, 1e-4));
        assert!(approx(breath_factor(BREATH_PERIOD_SECS * 0.5, 1.0), 1.0, 1e-4));
    }
}
