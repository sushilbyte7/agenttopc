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
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, KillTimer, RegisterClassW, SetTimer,
    SetWindowDisplayAffinity, SetWindowPos, ShowWindow, UpdateLayeredWindow, HWND_TOPMOST,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_HIDE, SW_SHOWNOACTIVATE, ULW_ALPHA, WNDCLASSW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

const WDA_EXCLUDEFROMCAPTURE: u32 = 0x0000_0011;
const TIMER_TICK: usize = 1;
const THICK: i32 = 7;

struct BorderCtx {
    state: Arc<AppState>,
    w: i32,
    h: i32,
    visible: bool,
    timer_on: bool,
    phase: f32,
    /// 0.0 = full multicolor rainbow, 1.0 = calm grey (paused)
    pause_mix: f32,
    last_tick: Instant,
    reassert_counter: u32,
    hdc_mem: *mut core::ffi::c_void,
    hbm: *mut core::ffi::c_void,
    bits: *mut u32,
}

unsafe impl Send for BorderCtx {}
unsafe impl Sync for BorderCtx {}

static BORDER_STATE: OnceLock<std::sync::Mutex<Option<BorderCtx>>> = OnceLock::new();

fn rainbow_color(u: f32) -> (f32, f32, f32) {
    // Design stops: #ff5f6d, #ffc371, #7ee2b8, #4facfe, #b57bff, #ff5f6d
    const STOPS: [(f32, f32, f32); 5] = [
        (255.0 / 255.0, 95.0 / 255.0, 109.0 / 255.0),  // #ff5f6d
        (255.0 / 255.0, 195.0 / 255.0, 113.0 / 255.0), // #ffc371
        (126.0 / 255.0, 226.0 / 255.0, 184.0 / 255.0), // #7ee2b8
        (79.0 / 255.0, 172.0 / 255.0, 254.0 / 255.0),  // #4facfe
        (181.0 / 255.0, 123.0 / 255.0, 255.0 / 255.0), // #b57bff
    ];
    let t = u.rem_euclid(1.0) * STOPS.len() as f32;
    let idx = (t.floor() as usize) % STOPS.len();
    let next = (idx + 1) % STOPS.len();
    let f = t - t.floor();
    let (r0, g0, b0) = STOPS[idx];
    let (r1, g1, b1) = STOPS[next];
    (r0 + (r1 - r0) * f, g0 + (g1 - g0) * f, b0 + (b1 - b0) * f)
}

fn premult_bgra(r: f32, g: f32, b: f32, a: f32) -> u32 {
    let ai = (a.clamp(0.0, 1.0) * 255.0).round() as u32;
    let ri = (r.clamp(0.0, 1.0) * ai as f32).round() as u32;
    let gi = (g.clamp(0.0, 1.0) * ai as f32).round() as u32;
    let bi = (b.clamp(0.0, 1.0) * ai as f32).round() as u32;
    (ai << 24) | (ri << 16) | (gi << 8) | bi
}

fn smoothstep(x: f32) -> f32 {
    let t = x.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn render_and_push(hwnd: HWND, ctx: &mut BorderCtx) {
    if ctx.bits.is_null() || ctx.w <= 0 || ctx.h <= 0 {
        return;
    }
    let w = ctx.w as usize;
    let h = ctx.h as usize;
    let t = THICK as usize;
    let buf = unsafe { std::slice::from_raw_parts_mut(ctx.bits, w * h) };
    // Clear previous pixels only along the 4 strips
    let mix = smoothstep(ctx.pause_mix);
    // Paused calm grey from design: #777f83
    let (gr, gg, gb) = (119.0 / 255.0, 127.0 / 255.0, 131.0 / 255.0);
    let alpha = 0.94 - 0.10 * mix;

    let color_at = |u: f32, phase: f32| -> u32 {
        let (rr, rg, rb) = rainbow_color(phase + u);
        let r = rr * (1.0 - mix) + gr * mix;
        let g = rg * (1.0 - mix) + gg * mix;
        let b = rb * (1.0 - mix) + gb * mix;
        premult_bgra(r, g, b, alpha)
    };

    let wf = w.max(1) as f32;
    let hf = h.max(1) as f32;
    let phase = ctx.phase;

    // Top + bottom bars
    for x in 0..w {
        let c = color_at(x as f32 / wf, phase);
        for y in 0..t.min(h) {
            buf[y * w + x] = c;
            buf[(h - 1 - y) * w + x] = c;
        }
    }
    // Left + right bars (excluding corners already filled)
    for y in t..h.saturating_sub(t) {
        let c = color_at(y as f32 / hf, phase);
        let row = y * w;
        for x in 0..t.min(w) {
            buf[row + x] = c;
            buf[row + w - 1 - x] = c;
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

fn ensure_surface(ctx: &mut BorderCtx) {
    if !ctx.bits.is_null() {
        return;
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
            // Zero-init interior pixels (alpha=0)
            std::ptr::write_bytes(bits as *mut u32, 0, (ctx.w * ctx.h) as usize);
            ctx.hdc_mem = hdc as _;
            ctx.hbm = hbm as _;
            ctx.bits = bits as *mut u32;
        } else if !hdc.is_null() {
            DeleteDC(hdc);
        }
    }
}

fn sync_border(hwnd: HWND) {
    if let Some(m) = BORDER_STATE.get() {
        if let Ok(mut guard) = m.lock() {
            if let Some(ctx) = guard.as_mut() {
                let active = ctx.state.perm("screen_sharing") || ctx.state.perm("screen_control");
                let paused = ctx.state.sharing_paused.load(Ordering::SeqCst);
                let target_mix = if paused { 1.0 } else { 0.0 };
                if active {
                    ensure_surface(ctx);
                    if !ctx.visible {
                        ctx.pause_mix = target_mix;
                        ctx.visible = true;
                        ctx.last_tick = Instant::now();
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
                        render_and_push(hwnd, ctx);
                    }
                    if !ctx.timer_on {
                        unsafe {
                            SetTimer(hwnd, TIMER_TICK, 33, None);
                        }
                        ctx.timer_on = true;
                    }
                } else if ctx.visible {
                    ctx.visible = false;
                    if ctx.timer_on {
                        unsafe {
                            KillTimer(hwnd, TIMER_TICK);
                        }
                        ctx.timer_on = false;
                    }
                    unsafe {
                        ShowWindow(hwnd, SW_HIDE);
                    }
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

                            let paused = ctx.state.sharing_paused.load(Ordering::SeqCst);
                            let target_mix = if paused { 1.0 } else { 0.0 };
                            let diff = target_mix - ctx.pause_mix;
                            let transitioning = diff.abs() > 0.002;
                            if transitioning {
                                // Smooth ~280ms transition between rainbow and grey
                                let step = dt / 0.28;
                                if diff > 0.0 {
                                    ctx.pause_mix = (ctx.pause_mix + step).min(1.0);
                                } else {
                                    ctx.pause_mix = (ctx.pause_mix - step).max(0.0);
                                }
                            } else {
                                ctx.pause_mix = target_mix;
                            }

                            // Drift rainbow only while not fully paused
                            if ctx.pause_mix < 0.999 {
                                ctx.phase = (ctx.phase + dt * 0.12) % 1.0;
                                render_and_push(hwnd, ctx);
                            } else if transitioning {
                                render_and_push(hwnd, ctx);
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
                            }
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
        visible: false,
        timer_on: false,
        phase: 0.0,
        pause_mix: if state.sharing_paused.load(Ordering::SeqCst) {
            1.0
        } else {
            0.0
        },
        last_tick: Instant::now(),
        reassert_counter: 0,
        hdc_mem: std::ptr::null_mut(),
        hbm: std::ptr::null_mut(),
        bits: std::ptr::null_mut(),
    })));

    let class_name = wide("MuseConnectBorderClass");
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
            wide("Muse Connect Border").as_ptr(),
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
            // (MUSE_BORDER_CAPTURE_PROOF is used only by local screenshot verification.)
            if std::env::var("MUSE_BORDER_CAPTURE_PROOF").is_err() {
                SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
            }
            *state.border_hwnd.lock().unwrap() = hwnd as isize;
            sync_border(hwnd);
        }
        hwnd
    }
}
