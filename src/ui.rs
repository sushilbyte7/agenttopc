use crate::config::{
    default_approved_folder, ensure_windows_autostart, save_config, APP_NAME, VERSION,
};
use crate::server::{start_server, stop_server};
use crate::state::{
    AppState, UpdateStatus, WhatsNewState, WM_APP_LOG_FLUSH, WM_APP_REFRESH, WM_APP_SHOW_UPDATE,
};
use crate::updater;
use crate::win32::{clipboard_set_text, pick_folder, screen_size, shell_open, wide};
use fontdue::{Font, FontSettings};
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, OnceLock};
use std::time::Instant;
use tiny_skia::{Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform};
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
    DestroyIcon, DestroyMenu, DestroyWindow, DrawIconEx, GetClientRect, GetCursorPos,
    GetWindowRect, IsZoomed, KillTimer, LoadCursorW, PostQuitMessage, RegisterClassW, SetCursor,
    SetForegroundWindow, SetTimer, SetWindowPos, ShowWindow, SystemParametersInfoW, TrackPopupMenu,
    DI_NORMAL, HICON, HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCAPTION, HTCLIENT, HTLEFT, HTRIGHT,
    HTTOP, HTTOPLEFT, HTTOPRIGHT, HWND_TOP, IDC_ARROW, IDC_HAND, LR_DEFAULTCOLOR, MF_SEPARATOR,
    MF_STRING, SPI_GETWORKAREA, SW_HIDE, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE, SW_SHOW,
    TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_NONOTIFY, TPM_RETURNCMD, WM_CLOSE, WM_DESTROY,
    WM_GETMINMAXINFO, WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_NCCALCSIZE, WM_NCHITTEST, WM_PAINT, WM_RBUTTONUP, WM_SETICON, WM_SIZE,
    WM_TIMER, WNDCLASSW, WS_EX_APPWINDOW, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU,
    WS_THICKFRAME,
};

// Bundled fonts (single standalone EXE, zero external files)
pub(crate) static FONT_DISPLAY_BYTES: &[u8] =
    include_bytes!("../assets/fonts/SpaceGrotesk-Bold.ttf");
pub(crate) static FONT_BODY_BYTES: &[u8] = include_bytes!("../assets/fonts/Inter-Regular.ttf");
pub(crate) static FONT_BODY_BOLD_BYTES: &[u8] = include_bytes!("../assets/fonts/Inter-Bold.ttf");
static ICON_ICO_BYTES: &[u8] = include_bytes!("../assets/icon.ico");

const WM_TRAY_ICON: u32 = 0x8000 + 50;
const TRAY_ID: u32 = 1;
const IDM_OPEN: usize = 1001;
const IDM_PAUSE: usize = 1002;
const IDM_QUIT: usize = 1003;
const IDM_MODE: usize = 1004;
const IDM_STATUS: usize = 1005;
const ANIM_TIMER_ID: usize = 7;
const ANIM_TICK_MS: u32 = 16;
const LOG_FLUSH_TIMER_ID: usize = 8;
const LOG_FLUSH_MS: u32 = 85;

// Exact palette from attached HTML design boards (100% original Rust implementation)
const BG_HEX_BGR: u32 = 0x0007_0605; // #050607 Win32 COLORREF (0x00BBGGRR)
const TEXT_HEX_BGR: u32 = 0x00FF_FFFF;
const BG_GLASS: (u8, u8, u8, u8) = (5, 6, 7, 238); // #050607 deep near-black glass
const SIDEBAR_BG: (u8, u8, u8, u8) = (12, 16, 18, 246); // #0c1012
const SIDEBAR_DIVIDER: (u8, u8, u8, u8) = (255, 255, 255, 20); // #ffffff14
const CARD_BG: (u8, u8, u8, u8) = (17, 19, 21, 240); // #ffffff0c over #050607
const CARD_HOVER: (u8, u8, u8, u8) = (26, 29, 32, 244);
const CARD_BORDER: (u8, u8, u8, u8) = (255, 255, 255, 23); // #ffffff17
const MINT: (u8, u8, u8, u8) = (126, 226, 184, 255); // #7ee2b8
const MINT_HOVER: (u8, u8, u8, u8) = (148, 236, 198, 255);
const MINT_PRESS: (u8, u8, u8, u8) = (102, 202, 160, 255);
const MINT_INK: (u8, u8, u8, u8) = (6, 35, 26, 255); // #06231a
const NAV_SELECTED_BG: (u8, u8, u8, u8) = (24, 46, 39, 235); // #7ee2b81f over #0c1012
const NAV_HOVER_BG: (u8, u8, u8, u8) = (22, 28, 30, 220);
const SECONDARY: (u8, u8, u8, u8) = (32, 35, 38, 242); // #ffffff14 over card
const SECONDARY_HOVER: (u8, u8, u8, u8) = (46, 50, 54, 246);
const SECONDARY_PRESS: (u8, u8, u8, u8) = (25, 28, 30, 248);
const SECONDARY_BORDER: (u8, u8, u8, u8) = (255, 255, 255, 34); // #ffffff22
const TOGGLE_OFF_TRACK: (u8, u8, u8, u8) = (58, 66, 70, 255); // #3a4246
const TOGGLE_OFF_TRACK_HOVER: (u8, u8, u8, u8) = (74, 83, 88, 255);
const TOGGLE_OFF_KNOB: (u8, u8, u8, u8) = (255, 255, 255, 255);
const TOGGLE_ON_KNOB: (u8, u8, u8, u8) = (6, 35, 26, 255); // #06231a
const TEXT_PRIMARY: (u8, u8, u8, u8) = (255, 255, 255, 255);
const TEXT_MUTED: (u8, u8, u8, u8) = (163, 173, 177, 255); // #a3adb1
const PAUSED_GREY: (u8, u8, u8, u8) = (154, 160, 164, 255); // #9aa0a4
const DANGER_SOLID: (u8, u8, u8, u8) = (201, 53, 63, 255); // #c9353f
const DANGER_SOLID_HOVER: (u8, u8, u8, u8) = (220, 70, 80, 255);
const DANGER_SOLID_PRESS: (u8, u8, u8, u8) = (172, 42, 50, 255);
const DANGER_TEXT: (u8, u8, u8, u8) = (255, 123, 123, 255); // #ff7b7b
const DANGER_OUTLINE: (u8, u8, u8, u8) = (255, 123, 123, 102); // #ff7b7b66
const DANGER_ROW_BG: (u8, u8, u8, u8) = (40, 18, 20, 240); // #ff5a5a1c over bg
const KILL_BG: (u8, u8, u8, u8) = (12, 16, 18, 0);
const KILL_HOVER: (u8, u8, u8, u8) = (48, 22, 24, 210);
const KILL_PRESS: (u8, u8, u8, u8) = (64, 28, 30, 230);
const HEART_RED: (u8, u8, u8, u8) = (255, 95, 109, 255); // #ff5f6d
const TOOLTIP_BG: (u8, u8, u8, u8) = (23, 28, 31, 250); // #171c1f
const TOOLTIP_BORDER: (u8, u8, u8, u8) = (255, 255, 255, 42); // #ffffff2a
const PROG_TRACK: (u8, u8, u8, u8) = (34, 34, 34, 255); // #222
const PROG_FILL: (u8, u8, u8, u8) = (47, 107, 85, 255); // #2f6b55
const DISABLED_BG: (u8, u8, u8, u8) = (28, 32, 35, 145);
const DISABLED_FG: (u8, u8, u8, u8) = (126, 134, 138, 170);

// Spacious default window (880x620 logical) with smaller min size (760x534 logical); clamped to work area.
const BASE_CLIENT_W: f32 = 880.0;
const BASE_CLIENT_H: f32 = 620.0;
const SIDEBAR_W: f32 = 216.0;
const CAPTION_H: f32 = 34.0;
const MIN_WIN_W: f32 = 800.0;
const MIN_WIN_H: f32 = 534.0;
const LOG_DRAWER_EXTRA_H: f32 = 112.0;

// Global 5-step type scale (logical px)
const FS_TITLE: f32 = 22.0;
const FS_MODAL: f32 = 16.0;
const FS_HEAD: f32 = 13.0;
const FS_BODY: f32 = 12.0;
const FS_CAPTION: f32 = 11.0;

// Spring parameters (mass-1 damped harmonic oscillator)
const FEEDBACK_OMEGA: f32 = 32.0;
const FEEDBACK_ZETA: f32 = 1.0;
const TOGGLE_OMEGA: f32 = 22.0;
const TOGGLE_ZETA: f32 = 0.82;
const PANEL_OPEN_OMEGA: f32 = 15.0;
const PANEL_OPEN_ZETA: f32 = 0.78;
const PANEL_CLOSE_OMEGA: f32 = 19.0;
const PANEL_CLOSE_ZETA: f32 = 1.0;
const PRESS_SHRINK: f32 = 0.028; // softer press for normal/large buttons
const PRESS_SHRINK_ICON: f32 = 0.05; // crisp press for small square icon buttons

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Page {
    General,
    Permissions,
    About,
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
    fn new(initial: f32, omega: f32, zeta: f32) -> Self {
        Self {
            pos: initial,
            vel: 0.0,
            target: initial,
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
        let substeps = 4;
        let h = dt.clamp(0.0, 0.05) / substeps as f32;
        let w2 = self.omega * self.omega;
        let c = 2.0 * self.zeta * self.omega;
        for _ in 0..substeps {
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

// Exact spring presets (stiffness k, damping c) from designbookmark.com/motion-src/shared/tokens.css
const PC_FOLLOW: (f32, f32) = (900.0, 50.0);
const PC_SETTLE: (f32, f32) = (280.0, 22.0);
const PC_SOFT: (f32, f32) = (260.0, 24.0);
const PC_TRAIL: (f32, f32) = (190.0, 19.0);
const PC_POP: (f32, f32) = (520.0, 16.0);

#[inline]
fn pc_unit(n: f32) -> f32 {
    n.clamp(0.0, 1.0)
}

#[inline]
fn pc_smooth(t: f32) -> f32 {
    let u = pc_unit(t);
    u * u * (3.0 - 2.0 * u)
}

fn is_reduced_motion() -> bool {
    let mut anim_on: i32 = 1;
    unsafe {
        // SPI_GETCLIENTAREAANIMATION (0x1042)
        let _ = SystemParametersInfoW(0x1042, 0, &mut anim_on as *mut i32 as *mut _, 0);
    }
    anim_on == 0
}

#[derive(Clone, Copy)]
struct PlugSpring {
    x: f32,
    v: f32,
    t: f32,
    k: f32,
    c: f32,
}

impl PlugSpring {
    fn new(x: f32, preset: (f32, f32)) -> Self {
        Self { x, v: 0.0, t: x, k: preset.0, c: preset.1 }
    }
    fn tune(&mut self, preset: (f32, f32), reduced: bool) {
        self.k = preset.0;
        self.c = if reduced { 2.0 * preset.0.sqrt() } else { preset.1 };
    }
    fn snap(&mut self, v: f32) {
        self.x = v;
        self.t = v;
        self.v = 0.0;
    }
    fn is_settled(&self) -> bool {
        (self.x - self.t).abs() < 0.0008 && self.v.abs() < 0.005
    }
    fn step_sub(&mut self, dt: f32) {
        let a = -self.k * (self.x - self.t) - self.c * self.v;
        self.v += a * dt;
        self.x += self.v * dt;
    }
}

struct PlugConnectAnim {
    pull: PlugSpring,
    force: PlugSpring,
    slack: PlugSpring,
    arm: PlugSpring,
    label: PlugSpring,
    press: PlugSpring,
    connected: bool,
    goal: bool,
    burst: f32,
    wind: f32,
    held: bool,
    drag_start_x: f32,
    drag_start_t: f32,
    drag_went: bool,
}

impl PlugConnectAnim {
    fn new(connected: bool) -> Self {
        let v = if connected { 1.0 } else { 0.0 };
        Self {
            pull: PlugSpring::new(v, PC_SETTLE),
            force: PlugSpring::new(0.0, PC_POP),
            slack: PlugSpring::new(0.0, PC_TRAIL),
            arm: PlugSpring::new(v, PC_SOFT),
            label: PlugSpring::new(v, PC_SETTLE),
            press: PlugSpring::new(1.0, PC_SETTLE),
            connected,
            goal: connected,
            burst: 1.0,
            wind: 0.0,
            held: false,
            drag_start_x: 0.0,
            drag_start_t: v,
            drag_went: false,
        }
    }

    fn latch(&mut self, value: bool, reduced: bool) {
        if self.connected == value {
            return;
        }
        self.connected = value;
        self.label.t = if value { 1.0 } else { 0.0 };
        if !reduced {
            self.force.v = if value { 99.0 } else { -46.0 };
            self.slack.v = if value { -84.0 } else { 118.0 };
            self.press.v = if value { 1.05 } else { 0.7 };
            if value {
                self.burst = 0.0;
            }
        }
    }

    fn set(&mut self, value: bool, reduced: bool) {
        self.goal = value;
        if reduced {
            let v = if value { 1.0 } else { 0.0 };
            self.wind = 0.0;
            self.pull.snap(v);
            self.force.snap(0.0);
            self.slack.snap(0.0);
            self.arm.snap(v);
            self.label.snap(v);
            self.press.snap(1.0);
            self.connected = value;
            self.burst = 1.0;
            return;
        }
        self.wind = if value && self.pull.x < 0.26 { 0.135 } else { 0.0 };
        self.pull.tune(PC_SETTLE, false);
        self.pull.t = if self.wind > 0.0 {
            -0.19
        } else if value {
            1.0
        } else {
            0.0
        };
        if !value {
            self.latch(false, false);
        }
    }

    fn pointer_down(&mut self, x: f32, reduced: bool) {
        if self.held {
            return;
        }
        self.held = true;
        self.wind = 0.0;
        self.drag_start_x = x;
        self.drag_start_t = self.pull.x;
        self.drag_went = false;
        if !reduced {
            self.press.t = 0.96;
            self.pull.tune(PC_FOLLOW, false);
            self.pull.t = self.pull.x;
        }
    }

    fn pointer_move(&mut self, x: f32, px_per_51: f32, reduced: bool) {
        if !self.held {
            return;
        }
        let dx = x - self.drag_start_x;
        if !self.drag_went && dx.abs() < 4.0 {
            return;
        }
        self.drag_went = true;
        let denom = px_per_51.max(12.0);
        let p = self.drag_start_t + dx / denom;
        let u = pc_unit(p);
        self.pull.t = u + 0.19 * ((p - u) * 1.9).tanh();
        self.press.t = 1.0;
        if self.pull.t < 0.58 {
            self.latch(false, reduced);
        }
        if reduced {
            self.pull.snap(pc_unit(p));
            self.arm.snap(pc_unit(p));
        }
    }

    fn pointer_up(&mut self) -> Option<bool> {
        if !self.held {
            return None;
        }
        self.held = false;
        self.press.t = 1.0;
        Some(if self.drag_went {
            self.pull.t > 0.48
        } else {
            !self.goal
        })
    }

    fn is_settled(&self) -> bool {
        !self.held
            && self.wind <= 0.0
            && self.burst >= 0.45
            && self.pull.is_settled()
            && self.force.is_settled()
            && self.slack.is_settled()
            && self.arm.is_settled()
            && self.label.is_settled()
            && self.press.is_settled()
    }

    fn step(&mut self, dt: f32, reduced: bool) {
        let clamped_dt = dt.clamp(0.0, 1.0 / 30.0);
        if reduced {
            if !self.held {
                let v = if self.goal { 1.0 } else { 0.0 };
                self.pull.snap(v);
                self.force.snap(0.0);
                self.slack.snap(0.0);
                self.arm.snap(v);
                self.label.snap(v);
                self.press.snap(1.0);
                self.connected = self.goal;
                self.burst = 1.0;
                self.wind = 0.0;
            }
            return;
        }
        let sub = 4;
        let h = clamped_dt / sub as f32;
        for _ in 0..sub {
            if self.wind > 0.0 {
                self.wind -= h;
                if self.wind <= 0.0 {
                    self.wind = 0.0;
                    self.pull.t = 1.0;
                }
            }
            if self.pull.x > 0.956 && (self.held || self.goal) {
                self.latch(true, false);
            }
            if !self.held && !self.goal && self.pull.x < 0.69 {
                self.latch(false, false);
            }
            self.burst += h;
            self.arm.t = pc_unit(self.pull.x);
            self.pull.step_sub(h);
            self.force.step_sub(h);
            self.slack.step_sub(h);
            self.arm.step_sub(h);
            self.label.step_sub(h);
            self.press.step_sub(h);
        }
        if self.is_settled() {
            self.pull.snap(self.pull.t);
            self.force.snap(0.0);
            self.slack.snap(0.0);
            self.arm.snap(self.arm.t);
            self.label.snap(self.label.t);
            self.press.snap(1.0);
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
    WinMin,
    WinMax,
    WinClose,
    NavGeneral,
    NavPermissions,
    NavAbout,
    EmergencyDisconnect,
    KillSwitch,
    StartStopBridge,
    CopyCodeIcon,
    ToggleRevealCode,
    Regenerate,
    CopyConnectInfo,
    OpenSetupGuide,
    SetupModalClose,
    SetupModalBody,
    SetupGoPermissions,
    SetupConnect,
    OpenConfigFolder,
    DismissConfigWarn,
    PauseResume,
    ModeStealth,
    ModeVisible,
    Autostart,
    ToggleLog,
    LogCopy,
    LogClear,
    LogScrollbar,
    PageScrollbar,
    Perm(&'static str),
    SavePreset,
    ApplyPreset,
    AllPermsOff,
    ChangeFolder,
    ResetFolder,
    PowerCancel,
    PowerTurnOn,
    ToggleCheckUpdates,
    CheckUpdatesNow,
    SeeWhatsNew,
    AboutGitHub,
    AboutReportIssue,
    WhatsNewClose,
    WhatsNewOpenGitHub,
    WhatsNewScrollbar,
    WhatsNewBackdrop,
    WhatsNewBody,
    DoUpdate,
    QuitApp,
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
    hit_anims: HashMap<HitId, HitAnim>,
    toggle_anims: HashMap<HitId, SpringVal>,
    hovered: Option<HitId>,
    hover_since: Option<Instant>,
    pressed: Option<HitId>,
    focus_id: Option<HitId>,
    scale: f32,
    win_w: i32,
    win_h: i32,
    active_page: Page,
    code_revealed: bool,
    code_copied_at: Option<Instant>,
    connect_info_copied_at: Option<Instant>,
    about_hero_icon: Option<(f32, f32, f32)>,
    plug: PlugConnectAnim,
    page_scroll: f32,
    page_max_scroll: f32,
    dragging_page_scroll: bool,
    page_scroll_drag_start_y: f32,
    page_scroll_drag_start_val: f32,
    log_expanded: bool,
    log_anim: SpringVal,
    log_scroll: f32,
    log_max_scroll: f32,
    log_rect: (f32, f32, f32, f32),
    dragging_log_scroll: bool,
    log_drag_start_y: f32,
    log_drag_start_val: f32,
    power_modal_open: bool,
    setup_modal_open: bool,
    whats_new_modal_open: bool,
    config_warn_dismissed: bool,
    whats_new_scroll: f32,
    whats_new_max_scroll: f32,
    whats_new_rect: (f32, f32, f32, f32),
    dragging_whats_new_scroll: bool,
    whats_new_drag_start_y: f32,
    whats_new_drag_start_val: f32,
    toast: Option<(String, Instant, bool)>,
    timer_active: bool,
    log_timer_active: bool,
    last_anim_tick: Instant,
    icon_big: HICON,
    icon_small: HICON,
    icon_tray_on: HICON,
    icon_tray_off: HICON,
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

fn effective_scale(hwnd: HWND) -> f32 {
    #[cfg(debug_assertions)]
    if let Ok(val) = std::env::var("AGENTTOPC_TEST_SCALE") {
        if let Ok(parsed) = val.parse::<f32>() {
            if (0.75..=2.5).contains(&parsed) {
                return parsed;
            }
        }
    }
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi > 0 {
        dpi as f32 / 96.0
    } else {
        1.0
    }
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

fn trim_working_set() {
    extern "system" {
        fn GetCurrentProcess() -> *mut core::ffi::c_void;
        fn SetProcessWorkingSetSize(h: *mut core::ffi::c_void, min: usize, max: usize) -> i32;
    }
    unsafe {
        SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

fn ensure_anim_timer(hwnd: HWND, ctx: &mut UiCtx) {
    if !ctx.timer_active {
        ctx.last_anim_tick = Instant::now();
        unsafe {
            SetTimer(hwnd, ANIM_TIMER_ID, ANIM_TICK_MS, None);
        }
        ctx.timer_active = true;
    }
}

fn stop_anim_timer(hwnd: HWND, ctx: &mut UiCtx) {
    if ctx.timer_active {
        unsafe {
            KillTimer(hwnd, ANIM_TIMER_ID);
        }
        ctx.timer_active = false;
    }
}

fn get_hit_anim(ctx: &UiCtx, id: HitId) -> (f32, f32) {
    match ctx.hit_anims.get(&id) {
        Some(a) => (a.hover.pos.clamp(0.0, 1.0), a.press.pos.clamp(0.0, 1.2)),
        None => (0.0, 0.0),
    }
}

fn get_toggle_pos(ctx: &mut UiCtx, id: HitId, on: bool) -> f32 {
    let target = if on { 1.0 } else { 0.0 };
    ctx.toggle_anims
        .entry(id)
        .or_insert_with(|| SpringVal::new(target, TOGGLE_OMEGA, TOGGLE_ZETA))
        .pos
}

fn update_hover_press_springs(
    hwnd: HWND,
    ctx: &mut UiCtx,
    new_hover: Option<HitId>,
    new_press: Option<HitId>,
) {
    let mut changed = false;
    if new_hover != ctx.hovered {
        if let Some(old) = ctx.hovered {
            ctx.hit_anims
                .entry(old)
                .or_insert_with(HitAnim::new)
                .hover
                .set_target(0.0, FEEDBACK_OMEGA, FEEDBACK_ZETA);
            changed = true;
        }
        if let Some(nh) = new_hover {
            ctx.hit_anims
                .entry(nh)
                .or_insert_with(HitAnim::new)
                .hover
                .set_target(1.0, FEEDBACK_OMEGA, FEEDBACK_ZETA);
            ctx.hover_since = Some(Instant::now());
            changed = true;
        } else {
            ctx.hover_since = None;
        }
        ctx.hovered = new_hover;
    }
    if new_press != ctx.pressed {
        if let Some(old) = ctx.pressed {
            ctx.hit_anims
                .entry(old)
                .or_insert_with(HitAnim::new)
                .press
                .set_target(0.0, FEEDBACK_OMEGA, FEEDBACK_ZETA);
            changed = true;
        }
        if let Some(np) = new_press {
            ctx.hit_anims
                .entry(np)
                .or_insert_with(HitAnim::new)
                .press
                .set_target(1.0, FEEDBACK_OMEGA, FEEDBACK_ZETA);
            changed = true;
        }
        ctx.pressed = new_press;
    }
    let running = ctx.state.server_running.load(Ordering::SeqCst);
    if !ctx.plug.held && ctx.plug.goal != running {
        ctx.plug.set(running, is_reduced_motion());
        changed = true;
    }
    if changed {
        ensure_anim_timer(hwnd, ctx);
    }
}

pub(crate) fn load_icon_from_ico_bytes(ico: &[u8], target_px: i32) -> HICON {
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
            1,
            0x0003_0000,
            target_px,
            target_px,
            LR_DEFAULTCOLOR,
        )
    }
}

/// Builds a crisp 32x32 tray icon featuring the AgentToPC interlocking mark
/// with a subtle bottom-right status dot (mint = Connected, grey = Disconnected).
fn create_tray_state_icon(connected: bool) -> HICON {
    use windows_sys::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject};
    use windows_sys::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, ICONINFO};

    let sz = 32usize;
    let mut pm = Pixmap::new(sz as u32, sz as u32).unwrap();
    // Solid black rounded squircle background
    fill_rrect(&mut pm, 0.0, 0.0, 32.0, 32.0, 6.8, (0, 0, 0, 255));
    // Two interlocking white frames (top-left & bottom-right)
    stroke_rrect(&mut pm, 4.5, 4.5, 13.5, 13.5, 2.5, 2.4, (255, 255, 255, 255));
    stroke_rrect(&mut pm, 13.5, 13.5, 13.5, 13.5, 2.5, 4.2, (0, 0, 0, 255));
    stroke_rrect(&mut pm, 13.5, 13.5, 13.5, 13.5, 2.5, 2.4, (255, 255, 255, 255));
    // Bottom-left over-crossing: A over B
    fill_rect(&mut pm, 11.2, 16.0, 4.8, 3.8, (255, 255, 255, 255));
    // Status dot badge at bottom-right (black ring + mint/grey dot)
    let dot_col = if connected {
        (126, 226, 184, 255) // mint #7ee2b8
    } else {
        (138, 141, 145, 255) // grey #8a8d91
    };
    fill_rrect(&mut pm, 19.0, 19.0, 13.0, 13.0, 6.5, (0, 0, 0, 255));
    fill_rrect(&mut pm, 21.0, 21.0, 9.0, 9.0, 4.5, dot_col);

    // Convert RGBA -> top-down BGRA bitmap + empty AND mask
    let mut bgra = vec![0u8; sz * sz * 4];
    let src = pm.data();
    for i in 0..(sz * sz) {
        bgra[i * 4] = src[i * 4 + 2];
        bgra[i * 4 + 1] = src[i * 4 + 1];
        bgra[i * 4 + 2] = src[i * 4];
        bgra[i * 4 + 3] = src[i * 4 + 3];
    }
    let mask_bytes = vec![0u8; (sz * sz) / 8];
    unsafe {
        let hbm_color = CreateBitmap(sz as i32, sz as i32, 1, 32, bgra.as_ptr() as _);
        let hbm_mask = CreateBitmap(sz as i32, sz as i32, 1, 1, mask_bytes.as_ptr() as _);
        let ii = ICONINFO {
            fIcon: 1,
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: hbm_mask,
            hbmColor: hbm_color,
        };
        let icon = CreateIconIndirect(&ii);
        if !hbm_color.is_null() {
            DeleteObject(hbm_color as _);
        }
        if !hbm_mask.is_null() {
            DeleteObject(hbm_mask as _);
        }
        icon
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
        let hdwm: HMODULE = LoadLibraryW(wide("dwmapi.dll").as_ptr());
        if !hdwm.is_null() {
            if let Some(proc) = GetProcAddress(hdwm, b"DwmExtendFrameIntoClientArea\0".as_ptr()) {
                let func: FnDwmExtend = std::mem::transmute(proc);
                let _ = func(
                    hwnd,
                    &Margins {
                        cx_left: -1,
                        cx_right: -1,
                        cy_top: -1,
                        cy_bottom: -1,
                    },
                );
            }
            if let Some(proc) = GetProcAddress(hdwm, b"DwmSetWindowAttribute\0".as_ptr()) {
                let func: FnDwmSetAttr = std::mem::transmute(proc);
                let dark: i32 = 1;
                let round: i32 = 2; // DWMWCP_ROUND
                let border_col: u32 = 0xFFFF_FFFE; // DWMWA_COLOR_NONE (suppress Windows active/inactive border)
                let caption_col: u32 = BG_HEX_BGR;
                let text_col: u32 = TEXT_HEX_BGR;
                let acrylic: i32 = 3; // DWMSBT_TRANSIENTWINDOW
                let _ = func(hwnd, 20, &dark as *const _ as _, 4);
                let _ = func(hwnd, 33, &round as *const _ as _, 4);
                let _ = func(hwnd, 34, &border_col as *const _ as _, 4);
                let _ = func(hwnd, 35, &caption_col as *const _ as _, 4);
                let _ = func(hwnd, 36, &text_col as *const _ as _, 4);
                if func(hwnd, 38, &acrylic as *const _ as _, 4) == 0 {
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
            let hmod: HMODULE = LoadLibraryW(wide("user32.dll").as_ptr());
            if !hmod.is_null() {
                if let Some(proc) = GetProcAddress(hmod, b"SetWindowCompositionAttribute\0".as_ptr())
                {
                    let func: FnSetWinCompAttr = std::mem::transmute(proc);
                    let mut policy = AccentPolicy {
                        accent_state: 4,
                        accent_flags: 2,
                        gradient_color: 0xEE07_0605,
                        animation_id: 0,
                    };
                    let mut data = WinCompAttrData {
                        attrib: 19,
                        pv_data: &mut policy as *mut _ as _,
                        cb_data: std::mem::size_of::<AccentPolicy>(),
                    };
                    let _ = func(hwnd, &mut data);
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

fn stroke_line(
    pm: &mut Pixmap,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    width: f32,
    col: (u8, u8, u8, u8),
) {
    let mut pb = PathBuilder::new();
    pb.move_to(x0, y0);
    pb.line_to(x1, y1);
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

fn draw_heart(pm: &mut Pixmap, cx: f32, cy: f32, sz: f32, col: (u8, u8, u8, u8)) {
    let r = sz * 0.5;
    let mut pb = PathBuilder::new();
    pb.move_to(cx, cy + r * 0.85);
    pb.cubic_to(
        cx - r * 1.15,
        cy + r * 0.15,
        cx - r * 1.15,
        cy - r * 0.85,
        cx,
        cy - r * 0.25,
    );
    pb.cubic_to(
        cx + r * 1.15,
        cy - r * 0.85,
        cx + r * 1.15,
        cy + r * 0.15,
        cx,
        cy + r * 0.85,
    );
    pb.close();
    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(color(col));
        paint.anti_alias = true;
        pm.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }
}

fn draw_checkmark(pm: &mut Pixmap, cx: f32, cy: f32, sz: f32, col: (u8, u8, u8, u8), lw: f32) {
    let r = sz * 0.45;
    let mut pb = PathBuilder::new();
    pb.move_to(cx - r * 0.85, cy + r * 0.05);
    pb.line_to(cx - r * 0.2, cy + r * 0.72);
    pb.line_to(cx + r * 0.9, cy - r * 0.62);
    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(color(col));
        paint.anti_alias = true;
        let st = Stroke {
            width: lw,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Stroke::default()
        };
        pm.stroke_path(&path, &paint, &st, Transform::identity(), None);
    }
}

fn draw_chevron_small(pm: &mut Pixmap, cx: f32, cy: f32, sz: f32, up: bool, col: (u8, u8, u8, u8), lw: f32) {
    let dir = if up { -1.0 } else { 1.0 };
    let mut pb = PathBuilder::new();
    pb.move_to(cx - sz * 0.65, cy - dir * sz * 0.32);
    pb.line_to(cx, cy + dir * sz * 0.35);
    pb.line_to(cx + sz * 0.65, cy - dir * sz * 0.32);
    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(color(col));
        paint.anti_alias = true;
        let st = Stroke {
            width: lw,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Stroke::default()
        };
        pm.stroke_path(&path, &paint, &st, Transform::identity(), None);
    }
}

// Original minimal vector icons for sidebar & action buttons
fn draw_icon_home(pm: &mut Pixmap, cx: f32, cy: f32, sz: f32, col: (u8, u8, u8, u8), lw: f32) {
    let r = sz * 0.5;
    let mut pb = PathBuilder::new();
    pb.move_to(cx - r * 0.92, cy - r * 0.08);
    pb.line_to(cx, cy - r * 0.88);
    pb.line_to(cx + r * 0.92, cy - r * 0.08);
    pb.move_to(cx - r * 0.68, cy - r * 0.25);
    pb.line_to(cx - r * 0.68, cy + r * 0.82);
    pb.line_to(cx + r * 0.68, cy + r * 0.82);
    pb.line_to(cx + r * 0.68, cy - r * 0.25);
    if let Some(p) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(color(col));
        paint.anti_alias = true;
        let st = Stroke {
            width: lw,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Stroke::default()
        };
        pm.stroke_path(&p, &paint, &st, Transform::identity(), None);
    }
}

fn draw_icon_shield(pm: &mut Pixmap, cx: f32, cy: f32, sz: f32, col: (u8, u8, u8, u8), lw: f32) {
    let r = sz * 0.5;
    let mut pb = PathBuilder::new();
    pb.move_to(cx, cy - r * 0.88);
    pb.line_to(cx + r * 0.72, cy - r * 0.55);
    pb.line_to(cx + r * 0.72, cy + r * 0.05);
    pb.cubic_to(
        cx + r * 0.72,
        cy + r * 0.48,
        cx + r * 0.35,
        cy + r * 0.76,
        cx,
        cy + r * 0.92,
    );
    pb.cubic_to(
        cx - r * 0.35,
        cy + r * 0.76,
        cx - r * 0.72,
        cy + r * 0.48,
        cx - r * 0.72,
        cy + r * 0.05,
    );
    pb.line_to(cx - r * 0.72, cy - r * 0.55);
    pb.close();
    if let Some(p) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(color(col));
        paint.anti_alias = true;
        let st = Stroke {
            width: lw,
            line_join: LineJoin::Round,
            ..Stroke::default()
        };
        pm.stroke_path(&p, &paint, &st, Transform::identity(), None);
    }
}

fn draw_icon_info(pm: &mut Pixmap, cx: f32, cy: f32, sz: f32, col: (u8, u8, u8, u8), lw: f32) {
    let r = sz * 0.45;
    stroke_rrect(pm, cx - r, cy - r, r * 2.0, r * 2.0, r, lw, col);
    fill_rrect(pm, cx - lw * 0.55, cy - r * 0.48, lw * 1.1, lw * 1.1, lw * 0.55, col);
    stroke_line(pm, cx, cy - r * 0.08, cx, cy + r * 0.46, lw, col);
}

fn draw_icon_copy(pm: &mut Pixmap, cx: f32, cy: f32, sz: f32, col: (u8, u8, u8, u8), lw: f32) {
    // Matches the copy icon on sushil.app (Lucide "copy", 24x24 viewBox, ink bounds [2..22]):
    //   <rect width="14" height="14" x="8" y="8" rx="2" ry="2" />
    //   <path d="M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2" />
    let u = sz / 20.0;
    let px = |vx: f32| cx + (vx - 12.0) * u;
    let py = |vy: f32| cy + (vy - 12.0) * u;

    let mut paint = Paint::default();
    paint.set_color(color(col));
    paint.anti_alias = true;
    let st = Stroke {
        width: lw,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    };

    // Foreground rounded square: x=8, y=8, w=14, h=14, rx=2, ry=2 (centered on path stroke)
    let (x0, y0, x1, y1) = (px(8.0), py(8.0), px(22.0), py(22.0));
    let r = 2.0 * u;
    let k = 0.5522848 * r;
    let mut front = PathBuilder::new();
    front.move_to(x0 + r, y0);
    front.line_to(x1 - r, y0);
    front.cubic_to(x1 - r + k, y0, x1, y0 + r - k, x1, y0 + r);
    front.line_to(x1, y1 - r);
    front.cubic_to(x1, y1 - r + k, x1 - r + k, y1, x1 - r, y1);
    front.line_to(x0 + r, y1);
    front.cubic_to(x0 + r - k, y1, x0, y1 - r + k, x0, y1 - r);
    front.line_to(x0, y0 + r);
    front.cubic_to(x0, y0 + r - k, x0 + r - k, y0, x0 + r, y0);
    front.close();
    if let Some(p) = front.finish() {
        pm.stroke_path(&p, &paint, &st, Transform::identity(), None);
    }

    // Background offset rounded corner edges
    let mut back = PathBuilder::new();
    back.move_to(px(4.0), py(16.0));
    back.cubic_to(px(2.9), py(16.0), px(2.0), py(15.1), px(2.0), py(14.0));
    back.line_to(px(2.0), py(4.0));
    back.cubic_to(px(2.0), py(2.9), px(2.9), py(2.0), px(4.0), py(2.0));
    back.line_to(px(14.0), py(2.0));
    back.cubic_to(px(15.1), py(2.0), px(16.0), py(2.9), px(16.0), py(4.0));
    if let Some(p) = back.finish() {
        pm.stroke_path(&p, &paint, &st, Transform::identity(), None);
    }
}

fn draw_icon_eye(
    pm: &mut Pixmap,
    cx: f32,
    cy: f32,
    sz: f32,
    revealed: bool,
    col: (u8, u8, u8, u8),
    lw: f32,
) {
    let rx = sz * 0.48;
    let ry = sz * 0.34;
    let mut pb = PathBuilder::new();
    pb.move_to(cx - rx, cy);
    pb.cubic_to(cx - rx * 0.5, cy - ry * 1.45, cx + rx * 0.5, cy - ry * 1.45, cx + rx, cy);
    pb.cubic_to(cx + rx * 0.5, cy + ry * 1.45, cx - rx * 0.5, cy + ry * 1.45, cx - rx, cy);
    pb.close();
    if let Some(p) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(color(col));
        paint.anti_alias = true;
        let st = Stroke {
            width: lw,
            line_join: LineJoin::Round,
            ..Stroke::default()
        };
        pm.stroke_path(&p, &paint, &st, Transform::identity(), None);
    }
    let pr = sz * 0.14;
    fill_rrect(pm, cx - pr, cy - pr, pr * 2.0, pr * 2.0, pr, col);
    if revealed {
        stroke_line(pm, cx - rx * 0.78, cy + ry * 1.05, cx + rx * 0.78, cy - ry * 1.05, lw, col);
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

fn fit_path_ellipsis(
    fonts: &Fonts,
    cache: &mut HashMap<(u8, u32, char), (fontdue::Metrics, Vec<u8>)>,
    which: u8,
    px: f32,
    text: &str,
    max_w: f32,
) -> String {
    if measure_text(fonts, cache, which, px, text, 0.0) <= max_w {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut keep = chars.len();
    while keep > 6 {
        keep -= 1;
        let cand = format!("...{}", chars[chars.len() - keep..].iter().collect::<String>());
        if measure_text(fonts, cache, which, px, &cand, 0.0) <= max_w {
            return cand;
        }
    }
    "...".to_string()
}

fn fit_right_ellipsis(
    fonts: &Fonts,
    cache: &mut HashMap<(u8, u32, char), (fontdue::Metrics, Vec<u8>)>,
    which: u8,
    px: f32,
    text: &str,
    max_w: f32,
) -> String {
    if measure_text(fonts, cache, which, px, text, 0.0) <= max_w {
        return text.to_string();
    }
    let mut shown = text.to_string();
    while !shown.is_empty() {
        shown.pop();
        let cand = format!("{}\u{2026}", shown.trim_end());
        if measure_text(fonts, cache, which, px, &cand, 0.0) <= max_w {
            return cand;
        }
    }
    "\u{2026}".to_string()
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

fn wrap_lines(
    fonts: &Fonts,
    cache: &mut HashMap<(u8, u32, char), (fontdue::Metrics, Vec<u8>)>,
    which: u8,
    px: f32,
    max_w: f32,
    text: &str,
) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        let candidate = if line.is_empty() {
            word.to_string()
        } else {
            format!("{} {}", line, word)
        };
        if measure_text(fonts, cache, which, px, &candidate, 0.0) <= max_w || line.is_empty() {
            line = candidate;
        } else {
            lines.push(line);
            line = word.to_string();
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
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
    outline: Option<(u8, u8, u8, u8)>,
    enabled: bool,
) {
    let (bg, text_col, sc) = if !enabled {
        (DISABLED_BG, DISABLED_FG, 1.0)
    } else {
        let bh = lerp_col(fill, hfill, hover_t);
        let c = lerp_col(bh, pfill, press_t.clamp(0.0, 1.0));
        (c, fg, (1.0 - PRESS_SHRINK * press_t).clamp(0.92, 1.02))
    };
    let cx = x + w * 0.5;
    let cy = y + h * 0.5;
    let sw = w * sc;
    let sh = h * sc;
    let sx = cx - sw * 0.5;
    let sy = cy - sh * 0.5;
    if bg.3 > 0 {
        fill_rrect(pm, sx, sy, sw, sh, r * sc, bg);
    }
    if let Some(oc) = outline {
        let ocol = if enabled { oc } else { CARD_BORDER };
        stroke_rrect(pm, sx, sy, sw, sh, r * sc, 1.0, ocol);
    }
    draw_text_centered(pm, fonts, cache, 2, px * sc, sx, sy, sw, sh, label, text_col);
    if enabled {
        hits.push(HitRect { id, x, y, w, h });
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_toggle(
    pm: &mut Pixmap,
    hits: &mut Vec<HitRect>,
    toggle_t: f32,
    hover_t: f32,
    press_t: f32,
    id: HitId,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
) {
    let sc = (1.0 - 0.05 * press_t).clamp(0.92, 1.02);
    let cx = x + w * 0.5;
    let cy = y + h * 0.5;
    let sw = w * sc;
    let sh = h * sc;
    let sx = cx - sw * 0.5;
    let sy = cy - sh * 0.5;
    let off_track = lerp_col(TOGGLE_OFF_TRACK, TOGGLE_OFF_TRACK_HOVER, hover_t);
    let on_track = lerp_col(MINT, MINT_HOVER, hover_t * 0.5);
    let track_col = lerp_col(off_track, on_track, toggle_t);
    let knob_col = lerp_col(TOGGLE_OFF_KNOB, TOGGLE_ON_KNOB, toggle_t);
    fill_rrect(pm, sx, sy, sw, sh, sh * 0.5, track_col);
    let inset = 3.0 * (sh / 26.0);
    let knob_d = sh - inset * 2.0;
    let travel = (sw - inset * 2.0 - knob_d).max(0.0);
    let knob_x = sx + inset + travel * toggle_t.clamp(-0.08, 1.08);
    let knob_w = knob_d * (1.0 + 0.14 * press_t.clamp(0.0, 1.0));
    let adj_x = (knob_x - (knob_w - knob_d) * toggle_t.clamp(0.0, 1.0))
        .clamp(sx + inset * 0.7, sx + sw - inset * 0.7 - knob_w);
    fill_rrect(pm, adj_x, sy + inset, knob_w, knob_d, knob_d * 0.5, knob_col);
    hits.push(HitRect { id, x, y, w, h });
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

fn split_log_entry(line: &str) -> (&str, &str) {
    // Preserve full HH:MM:SS timestamp for aligned tabular column
    if line.len() >= 9 {
        let b = line.as_bytes();
        if b[2] == b':' && b[5] == b':' && b[8] == b' ' {
            return (&line[..8], line[9..].trim());
        }
    }
    if line.len() >= 6 {
        let b = line.as_bytes();
        if b[2] == b':' && b[5] == b' ' {
            return (&line[..5], line[6..].trim());
        }
    }
    ("", line)
}

fn log_row_dot_color(msg: &str) -> (u8, u8, u8, u8) {
    let low = msg.to_ascii_lowercase();
    if low.contains("paused") || low.contains("skipped") || low.contains("scheduled") {
        (245, 196, 81, 255) // warm amber
    } else if low.contains("blocked")
        || low.contains("failed")
        || low.contains("error")
        || low.contains("denied")
        || low.contains("rejected")
        || low.contains("wrong pairing")
        || low.contains("warning")
        || low.contains("could not")
        || low.contains("timed out")
    {
        DANGER_TEXT
    } else if low.contains(" ok")
        || low.ends_with("ok")
        || low.contains("connected")
        || low.contains("ready")
        || low.contains("started")
        || low.contains("resumed")
        || low.contains("turned on")
        || low.contains("saved")
        || low.contains("applied")
        || low.contains("available")
        || low.contains("copied")
        || low.contains("switched")
        || low.contains("updated")
        || low.contains("created")
        || low.contains("active")
        || low.contains("cancelled")
    {
        MINT
    } else {
        (138, 148, 152, 220)
    }
}

fn draw_tabular_time(
    pm: &mut Pixmap,
    fonts: &Fonts,
    cache: &mut HashMap<(u8, u32, char), (fontdue::Metrics, Vec<u8>)>,
    px: f32,
    x: f32,
    y: f32,
    ts: &str,
    col: (u8, u8, u8, u8),
    clip: Option<(f32, f32, f32, f32)>,
) {
    let mut cx = x;
    let digit_w = px * 0.58;
    let colon_w = px * 0.30;
    for ch in ts.chars() {
        let cell = if ch == ':' { colon_w } else { digit_w };
        let mut buf = [0u8; 4];
        let s = ch.encode_utf8(&mut buf);
        let gw = measure_text(fonts, cache, 1, px, s, 0.0);
        draw_text(pm, fonts, cache, 1, px, cx + (cell - gw) * 0.5, y, s, col, 0.0, clip);
        cx += cell;
    }
}

fn render_card(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, bg: (u8, u8, u8, u8), border: (u8, u8, u8, u8)) {
    fill_rrect(pm, x, y, w, h, r, bg);
    // Faint 1px top-edge inner glass highlight on primary cards/modals (never alters outer pure-black edge)
    if h >= 28.0 && w > r * 2.0 + 6.0 {
        let hi_x = x + r * 0.7;
        let hi_w = (w - r * 1.4).max(1.0);
        fill_rect(pm, hi_x, y + 1.0, hi_w, 1.0, (255, 255, 255, 16));
    }
    stroke_rrect(pm, x, y, w, h, r, 1.0, border);
}

/// Renders only the scrollable main content area (below custom window buttons strip).
fn build_rrect_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
    if w <= 0.0 || h <= 0.0 {
        return None;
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
    pb.finish()
}

#[allow(clippy::too_many_arguments)]
fn draw_plug_connect(
    pm: &mut Pixmap,
    hits: &mut Vec<HitRect>,
    fonts: &Fonts,
    cache: &mut HashMap<(u8, u32, char), (fontdue::Metrics, Vec<u8>)>,
    plug: &PlugConnectAnim,
    hover: f32,
    bx: f32,
    by: f32,
    bw: f32,
    bh: f32,
    s: f32,
) {
    // Hitbox stays fixed at unscaled button rect so hover/click targets never jitter during press spring.
    hits.push(HitRect {
        id: HitId::StartStopBridge,
        x: bx,
        y: by,
        w: bw,
        h: bh,
    });

    let sc = plug.press.x.clamp(0.86, 1.12);
    let bw_s = bw * sc;
    let bh_s = bh * sc;
    let bx_s = bx + (bw - bw_s) * 0.5;
    let by_s = by + (bh - bh_s) * 0.5;
    let br_s = 12.0 * s * sc;

    // App dark button surface + subtle hover tint + hairline border
    let bg = lerp_col(SECONDARY, SECONDARY_HOVER, hover.clamp(0.0, 1.0));
    let border = if plug.connected {
        lerp_col(SECONDARY_BORDER, MINT, 0.35)
    } else {
        SECONDARY_BORDER
    };
    render_card(pm, bx_s, by_s, bw_s, bh_s, br_s, bg, border);

    // Clip plug SVG cleanly inside button rounded rect (equivalent to CSS overflow: hidden)
    let mut mask_opt = tiny_skia::Mask::new(pm.width(), pm.height());
    if let Some(ref mut mask) = mask_opt {
        if let Some(clip_path) = build_rrect_path(
            bx_s + 1.0,
            by_s + 1.0,
            bw_s - 2.0,
            bh_s - 2.0,
            (br_s - 1.0).max(0.0),
        ) {
            mask.fill_path(&clip_path, FillRule::Winding, true, Transform::identity());
        }
    }
    let mask_ref = mask_opt.as_ref();

    // Map SVG viewBox 120x64 into left portion of button (wire exits cleanly from left edge)
    let svg_k = bh_s / 64.0;
    let svg_tx = bx_s + 4.0 * s * sc;
    let svg_ty = by_s;
    let base_xf = Transform::from_scale(svg_k, svg_k).post_translate(svg_tx, svg_ty);

    let wire_col = (130, 130, 130, 255); // grey wire
    let muted_col = (154, 154, 154, 255); // grey boots & pins
    let housing_col = (255, 255, 255, 255); // white housing
    let band_col = (0, 0, 0, 36); // 14% dark band on white housing
    let led_col = lerp_col(wire_col, MINT, pc_unit(plug.label.x));

    // Exact render math from plug-connect.js
    let p = plug.pull.x.clamp(-0.23, 1.18);
    let q = pc_unit(p);
    let a = plug.arm.x;
    let xr = 82.0 - 21.0 * q + plug.force.x + 3.0 * (p - q);
    let yr = 32.0 + plug.slack.x * 0.18;
    let xl = xr - 43.0 * (1.0 - p.min(1.0));
    let yl = yr + 3.0 * (1.0 - q) + plug.slack.x * 0.52;
    let tilt = (q - 1.0) * 9.0 + plug.slack.x * 0.65;
    let sock_rot = (1.0 - a) * 6.0;
    let pin = pc_unit((1.0 - q) * 43.0 / 13.0);

    let wire_st = Stroke {
        width: 4.5,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    };
    let mut wp = Paint::default();
    wp.set_color(color(wire_col));
    wp.anti_alias = true;

    // cableL: M-6 32 C7 (32+slack) (xl-41) (yl+12*(1-a)+slack) (xl-26) (yl-tilt*0.44)
    let mut cable_l = PathBuilder::new();
    cable_l.move_to(-6.0, 32.0);
    cable_l.cubic_to(
        7.0,
        32.0 + plug.slack.x,
        xl - 41.0,
        yl + 12.0 * (1.0 - a) + plug.slack.x,
        xl - 26.0,
        yl - tilt * 0.44,
    );
    if let Some(path) = cable_l.finish() {
        pm.stroke_path(&path, &wp, &wire_st, base_xf, mask_ref);
    }

    // cableR: M(xr+25) (yr+2.4*(1-a)) Q(xr+34) (yr+6*(1-a)+slack) 115 32
    let mut cable_r = PathBuilder::new();
    cable_r.move_to(xr + 25.0, yr + 2.4 * (1.0 - a));
    cable_r.quad_to(xr + 34.0, yr + 6.0 * (1.0 - a) + plug.slack.x, 115.0, 32.0);
    if let Some(path) = cable_r.finish() {
        pm.stroke_path(&path, &wp, &wire_st, base_xf, mask_ref);
    }

    // Socket group: translate(xr, yr) rotate((1-a)*6)
    let sock_xf = Transform::from_rotate(sock_rot)
        .post_translate(xr, yr)
        .post_concat(base_xf);
    let mut mp = Paint::default();
    mp.set_color(color(muted_col));
    mp.anti_alias = true;
    let mut hp = Paint::default();
    hp.set_color(color(housing_col));
    hp.anti_alias = true;
    let mut bp = Paint::default();
    bp.set_color(color(band_col));
    bp.anti_alias = true;

    if let Some(path) = build_rrect_path(22.0, -5.0, 8.0, 10.0, 3.0) {
        pm.fill_path(&path, &mp, FillRule::Winding, sock_xf, mask_ref);
    }
    // Socket housing: M1-12h12q11 0 11 11v2q0 11-11 11H1q-2 0-2-2v-20q0-2 2-2
    let mut sh = PathBuilder::new();
    sh.move_to(1.0, -12.0);
    sh.line_to(13.0, -12.0);
    sh.quad_to(24.0, -12.0, 24.0, -1.0);
    sh.line_to(24.0, 1.0);
    sh.quad_to(24.0, 12.0, 13.0, 12.0);
    sh.line_to(1.0, 12.0);
    sh.quad_to(-1.0, 12.0, -1.0, 10.0);
    sh.line_to(-1.0, -10.0);
    sh.quad_to(-1.0, -12.0, 1.0, -12.0);
    sh.close();
    if let Some(path) = sh.finish() {
        pm.fill_path(&path, &hp, FillRule::Winding, sock_xf, mask_ref);
    }
    if let Some(path) = build_rrect_path(2.0, -12.0, 3.0, 24.0, 1.0) {
        pm.fill_path(&path, &bp, FillRule::Winding, sock_xf, mask_ref);
    }
    if let Some(path) = build_rrect_path(13.0 - 2.6, -2.6, 5.2, 5.2, 2.6) {
        let mut lp = Paint::default();
        lp.set_color(color(led_col));
        lp.anti_alias = true;
        pm.fill_path(&path, &lp, FillRule::Winding, sock_xf, mask_ref);
    }

    // Jack group: translate(xl, yl) rotate(tilt)
    let jack_xf = Transform::from_rotate(tilt)
        .post_translate(xl, yl)
        .post_concat(base_xf);
    // Pins rect: x=-3, y=-7, width=3+13*pin, height=14, rx=2.8
    if let Some(path) = build_rrect_path(-3.0, -7.0, 3.0 + 13.0 * pin, 14.0, 2.8) {
        pm.fill_path(&path, &mp, FillRule::Winding, jack_xf, mask_ref);
    }
    // Notches: M5-3h3m-3 6h3
    let notch_a = pc_smooth((pin - 0.56) * 5.0);
    if notch_a > 0.01 {
        let mut np = Paint::default();
        np.set_color(color((bg.0, bg.1, bg.2, (notch_a * 255.0).round() as u8)));
        np.anti_alias = true;
        let nst = Stroke {
            width: 2.0,
            line_cap: LineCap::Round,
            ..Stroke::default()
        };
        let mut nb = PathBuilder::new();
        nb.move_to(5.0, -3.0);
        nb.line_to(8.0, -3.0);
        nb.move_to(5.0, 3.0);
        nb.line_to(8.0, 3.0);
        if let Some(path) = nb.finish() {
            pm.stroke_path(&path, &np, &nst, jack_xf, mask_ref);
        }
    }
    // Jack boot: x=-30, y=-5, w=8, h=10, rx=3
    if let Some(path) = build_rrect_path(-30.0, -5.0, 8.0, 10.0, 3.0) {
        pm.fill_path(&path, &mp, FillRule::Winding, jack_xf, mask_ref);
    }
    // Jack housing: M-2-12h-11q-11 0-11 11v2q0 11 11 11h11q2 0 2-2v-20q0-2-2-2
    let mut jh = PathBuilder::new();
    jh.move_to(-2.0, -12.0);
    jh.line_to(-13.0, -12.0);
    jh.quad_to(-24.0, -12.0, -24.0, -1.0);
    jh.line_to(-24.0, 1.0);
    jh.quad_to(-24.0, 12.0, -13.0, 12.0);
    jh.line_to(-2.0, 12.0);
    jh.quad_to(0.0, 12.0, 0.0, 10.0);
    jh.line_to(0.0, -10.0);
    jh.quad_to(0.0, -12.0, -2.0, -12.0);
    jh.close();
    if let Some(path) = jh.finish() {
        pm.fill_path(&path, &hp, FillRule::Winding, jack_xf, mask_ref);
    }
    // Jack band: x=-6, y=-12, w=3, h=24, rx=1
    if let Some(path) = build_rrect_path(-6.0, -12.0, 3.0, 24.0, 1.0) {
        pm.fill_path(&path, &bp, FillRule::Winding, jack_xf, mask_ref);
    }

    // Flash burst: 6 mint radial lines on connect
    let bt = pc_unit(plug.burst / 0.42);
    let flash_a = 1.0 - pc_smooth((bt - 0.25) / 0.75);
    if flash_a > 0.01 {
        let fsc = 0.67 + 0.76 * (1.0 - (1.0 - bt).powi(3));
        let mut fp = Paint::default();
        fp.set_color(color((MINT.0, MINT.1, MINT.2, (flash_a * 255.0).round() as u8)));
        fp.anti_alias = true;
        let fst = Stroke {
            width: 2.3,
            line_cap: LineCap::Round,
            ..Stroke::default()
        };
        let flash_base = Transform::from_scale(fsc, fsc)
            .post_translate(xr, yr)
            .post_concat(base_xf);
        let mut line = PathBuilder::new();
        line.move_to(0.0, 0.0);
        line.line_to(0.0, -6.0);
        if let Some(lp) = line.finish() {
            for deg in [0.0_f32, 32.0, -32.0, 148.0, 180.0, 212.0] {
                let fxf = Transform::from_translate(0.0, -17.0)
                    .post_rotate(deg)
                    .post_concat(flash_base);
                pm.stroke_path(&lp, &fp, &fst, fxf, mask_ref);
            }
        }
    }

    // Vertical sliding label: "Connect" (disconnected) <-> "Connected" (connected, mint)
    // Right after cableR tip (x=117.25 in SVG coords) with tight 7px gap and balanced right padding
    let lbl_x = svg_tx + 117.25 * svg_k + 7.0 * s * sc;
    let lbl_h = 22.0 * s * sc;
    let lbl_y = by_s + (bh_s - lbl_h) * 0.5;
    let lbl_w = (bx_s + bw_s - 6.0 * s * sc - lbl_x).max(0.0);
    let lbl_clip = Some((lbl_x, lbl_y, lbl_w, lbl_h));
    let base_y = lbl_y + lbl_h * 0.72;
    let off_dy = -1.05 * lbl_h * plug.label.x;
    let on_dy = 1.05 * lbl_h * (1.0 - plug.label.x);
    draw_text(
        pm,
        fonts,
        cache,
        2,
        13.0 * s * sc,
        lbl_x,
        base_y + off_dy,
        "Connect",
        TEXT_PRIMARY,
        0.0,
        lbl_clip,
    );
    draw_text(
        pm,
        fonts,
        cache,
        2,
        13.0 * s * sc,
        lbl_x,
        base_y + on_dy,
        "Connected",
        MINT,
        0.0,
        lbl_clip,
    );
}

fn render_page_content(ctx: &mut UiCtx, cw: u32, ch: u32, s: f32, main_x_abs: f32, top_abs: f32) -> (Pixmap, f32) {
    let mut pm = Pixmap::new(cw.max(100), ch.max(100)).unwrap();
    ctx.about_hero_icon = None;
    let pad_x = 26.0 * s;
    let iw = cw as f32 - pad_x * 2.0;
    let oy = -ctx.page_scroll;
    let mut y = 6.0 * s + oy;
    let mut page_hits: Vec<HitRect> = Vec::new();
    let sharing_on = ctx.state.perm("screen_sharing");
    let paused = ctx.state.sharing_paused.load(Ordering::SeqCst);
    let copied_recently = ctx
        .code_copied_at
        .map(|t| t.elapsed().as_secs_f32() < 1.8)
        .unwrap_or(false);

    match ctx.active_page {
        Page::General => {
            // Header row: "General" + Plug to connect ("Connect" / "Connected"), hugging content symmetrically
            let plug_h = 46.0 * s;
            let svg_k_base = plug_h / 64.0;
            let lbl_max_w = measure_text(&ctx.fonts, &mut ctx.glyph_cache, 2, 13.0 * s, "Connect", 0.0)
                .max(measure_text(&ctx.fonts, &mut ctx.glyph_cache, 2, 13.0 * s, "Connected", 0.0));
            // Left visual offset to disconnected jack boot (4 + 9*svg_k ≈ 10.5px) matches right padding (11px)
            let plug_w = (4.0 * s + 117.25 * svg_k_base + 7.0 * s + lbl_max_w + 11.0 * s).ceil();
            let plug_x = pad_x + iw - plug_w;
            let plug_y = y;
            draw_text(
                &mut pm,
                &ctx.fonts,
                &mut ctx.glyph_cache,
                0,
                22.0 * s,
                pad_x,
                y + 30.0 * s,
                "General",
                TEXT_PRIMARY,
                0.0,
                None,
            );
            let (h_ss, _p_ss) = get_hit_anim(ctx, HitId::StartStopBridge);
            draw_plug_connect(
                &mut pm,
                &mut page_hits,
                &ctx.fonts,
                &mut ctx.glyph_cache,
                &ctx.plug,
                h_ss,
                plug_x,
                plug_y,
                plug_w,
                plug_h,
                s,
            );
            y += 56.0 * s;

            // Surface warning if existing config file was damaged/truncated on load (preserved untouched).
            let mut warn_banner_h = 0.0_f32;
            if !ctx.config_warn_dismissed {
                if let Some(warn) = ctx.state.config_warning.lock().unwrap().clone() {
                    let wh = 30.0 * s;
                    render_card(&mut pm, pad_x, y, iw, wh, 10.0 * s, DANGER_ROW_BG, DANGER_OUTLINE);
                    let x_sz = 22.0 * s;
                    let x_btn_x = pad_x + iw - 6.0 * s - x_sz;
                    let x_btn_y = y + (wh - x_sz) * 0.5;
                    let of_w = 82.0 * s;
                    let of_h = 22.0 * s;
                    let of_x = x_btn_x - 4.0 * s - of_w;
                    let of_y = y + (wh - of_h) * 0.5;
                    let max_ww = (of_x - (pad_x + 12.0 * s) - 8.0 * s).max(120.0 * s);
                    let short_w = fit_path_ellipsis(&ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, &warn, max_ww);
                    draw_text(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, pad_x + 12.0 * s, y + 19.0 * s, &short_w, DANGER_TEXT, 0.0, None);
                    let (h_of, _p_of) = get_hit_anim(ctx, HitId::OpenConfigFolder);
                    if h_of > 0.02 {
                        fill_rrect(&mut pm, of_x, of_y, of_w, of_h, 6.0 * s, (255, 123, 123, (30.0 * h_of) as u8));
                    }
                    stroke_rrect(&mut pm, of_x, of_y, of_w, of_h, 6.0 * s, 1.0, (255, 123, 123, 95));
                    draw_text_centered(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, of_x, of_y, of_w, of_h, "Open folder", DANGER_TEXT);
                    page_hits.push(HitRect { id: HitId::OpenConfigFolder, x: of_x, y: of_y, w: of_w, h: of_h });
                    let (h_dw, _p_dw) = get_hit_anim(ctx, HitId::DismissConfigWarn);
                    if h_dw > 0.02 {
                        fill_rrect(&mut pm, x_btn_x, x_btn_y, x_sz, x_sz, 6.0 * s, (255, 123, 123, (30.0 * h_dw) as u8));
                    }
                    draw_text_centered(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 2, FS_BODY * s, x_btn_x, x_btn_y - 0.5 * s, x_sz, x_sz, "\u{00D7}", lerp_col(DANGER_TEXT, TEXT_PRIMARY, h_dw * 0.6));
                    page_hits.push(HitRect { id: HitId::DismissConfigWarn, x: x_btn_x, y: x_btn_y, w: x_sz, h: x_sz });
                    warn_banner_h = wh + 8.0 * s;
                    y += warn_banner_h;
                }
            }

            // --- Pairing code card (compact, no address lines; Copy connect info + Setup guide) ---
            let card_h = 128.0 * s;
            render_card(&mut pm, pad_x, y, iw, card_h, 14.0 * s, CARD_BG, CARD_BORDER);
            let cp = pad_x + 18.0 * s;
            let cw_in = iw - 36.0 * s;

            draw_text(
                &mut pm,
                &ctx.fonts,
                &mut ctx.glyph_cache,
                1,
                11.5 * s,
                cp,
                y + 21.0 * s,
                "Pairing code",
                TEXT_MUTED,
                0.0,
                None,
            );

            // Masked code ****** (or revealed code) on left; Copy, Eye, Regenerate on right
            let code_real = ctx.state.pairing_code();
            let code_disp = if ctx.code_revealed {
                code_real
            } else {
                "******".to_string()
            };
            draw_text(
                &mut pm,
                &ctx.fonts,
                &mut ctx.glyph_cache,
                0,
                30.0 * s,
                cp,
                y + 62.0 * s,
                &code_disp,
                TEXT_PRIMARY,
                5.0 * s,
                None,
            );
            if copied_recently {
                let cw_lbl = measure_text(&ctx.fonts, &mut ctx.glyph_cache, 0, 30.0 * s, &code_disp, 5.0 * s);
                draw_text(
                    &mut pm,
                    &ctx.fonts,
                    &mut ctx.glyph_cache,
                    2,
                    11.5 * s,
                    cp + cw_lbl + 12.0 * s,
                    y + 56.0 * s,
                    "Copied",
                    MINT,
                    0.0,
                    None,
                );
            }

            let ic_sz = 36.0 * s;
            let ic_y = y + 32.0 * s;
            let regen_w = 104.0 * s;
            let regen_x = cp + cw_in - regen_w;
            let eye_x = regen_x - 8.0 * s - ic_sz;
            let copy_x = eye_x - 8.0 * s - ic_sz;

            // Copy icon button (turns mint with checkmark for 1.8s after copy, matching States board!)
            let (h_cc, p_cc) = get_hit_anim(ctx, HitId::CopyCodeIcon);
            let cc_sc = (1.0 - PRESS_SHRINK_ICON * p_cc).clamp(0.92, 1.02);
            let (cc_bg, cc_border, cc_fg) = if copied_recently {
                (MINT, MINT, MINT_INK)
            } else {
                (
                    lerp_col(lerp_col(SECONDARY, SECONDARY_HOVER, h_cc), SECONDARY_PRESS, p_cc),
                    SECONDARY_BORDER,
                    TEXT_PRIMARY,
                )
            };
            let cx_r = copy_x + ic_sz * (1.0 - cc_sc) * 0.5;
            let cy_r = ic_y + ic_sz * (1.0 - cc_sc) * 0.5;
            render_card(&mut pm, cx_r, cy_r, ic_sz * cc_sc, ic_sz * cc_sc, 10.0 * s * cc_sc, cc_bg, cc_border);
            if copied_recently {
                draw_checkmark(&mut pm, copy_x + ic_sz * 0.5, ic_y + ic_sz * 0.5, 16.0 * s * cc_sc, cc_fg, 1.9 * s);
            } else {
                draw_icon_copy(&mut pm, copy_x + ic_sz * 0.5, ic_y + ic_sz * 0.5, 15.0 * s * cc_sc, cc_fg, 1.45 * s);
            }
            page_hits.push(HitRect {
                id: HitId::CopyCodeIcon,
                x: copy_x,
                y: ic_y,
                w: ic_sz,
                h: ic_sz,
            });

            // Eye icon button
            let (h_ey, p_ey) = get_hit_anim(ctx, HitId::ToggleRevealCode);
            let ey_sc = (1.0 - PRESS_SHRINK_ICON * p_ey).clamp(0.92, 1.02);
            let ey_bg = lerp_col(lerp_col(SECONDARY, SECONDARY_HOVER, h_ey), SECONDARY_PRESS, p_ey);
            let ex_r = eye_x + ic_sz * (1.0 - ey_sc) * 0.5;
            let ey_r = ic_y + ic_sz * (1.0 - ey_sc) * 0.5;
            render_card(&mut pm, ex_r, ey_r, ic_sz * ey_sc, ic_sz * ey_sc, 10.0 * s * ey_sc, ey_bg, SECONDARY_BORDER);
            draw_icon_eye(
                &mut pm,
                eye_x + ic_sz * 0.5,
                ic_y + ic_sz * 0.5,
                16.5 * s * ey_sc,
                ctx.code_revealed,
                if ctx.code_revealed { MINT } else { TEXT_PRIMARY },
                1.45 * s,
            );
            page_hits.push(HitRect {
                id: HitId::ToggleRevealCode,
                x: eye_x,
                y: ic_y,
                w: ic_sz,
                h: ic_sz,
            });

            // Regenerate button (rounded secondary button matching design)
            let (h_rg, p_rg) = get_hit_anim(ctx, HitId::Regenerate);
            draw_button(
                &mut pm,
                &mut page_hits,
                &ctx.fonts,
                &mut ctx.glyph_cache,
                h_rg,
                p_rg,
                HitId::Regenerate,
                regen_x,
                ic_y,
                regen_w,
                ic_sz,
                10.0 * s,
                "Regenerate",
                12.5 * s,
                SECONDARY,
                SECONDARY_HOVER,
                SECONDARY_PRESS,
                TEXT_PRIMARY,
                Some(SECONDARY_BORDER),
                true,
            );

            // Divider
            fill_rect(&mut pm, cp, y + 81.0 * s, cw_in, 1.0, CARD_BORDER);

            // Compact footer row: Copy connect info button + small Setup guide link
            let ci_w = 144.0 * s;
            let ci_h = 30.0 * s;
            let ci_x = cp;
            let ci_y = y + 90.0 * s;
            let (h_ci, p_ci) = get_hit_anim(ctx, HitId::CopyConnectInfo);
            let ci_sc = (1.0 - PRESS_SHRINK * p_ci).clamp(0.92, 1.02);
            let ci_bg = lerp_col(lerp_col(SECONDARY, SECONDARY_HOVER, h_ci), SECONDARY_PRESS, p_ci);
            let csx = ci_x + ci_w * (1.0 - ci_sc) * 0.5;
            let csy = ci_y + ci_h * (1.0 - ci_sc) * 0.5;
            render_card(&mut pm, csx, csy, ci_w * ci_sc, ci_h * ci_sc, 9.0 * s * ci_sc, ci_bg, SECONDARY_BORDER);
            draw_icon_copy(&mut pm, csx + 18.0 * s * ci_sc, csy + ci_h * 0.5 * ci_sc, 12.5 * s * ci_sc, TEXT_PRIMARY, 1.3 * s);
            draw_text(
                &mut pm,
                &ctx.fonts,
                &mut ctx.glyph_cache,
                1,
                11.5 * s * ci_sc,
                csx + 31.0 * s * ci_sc,
                csy + ci_h * 0.5 * ci_sc + 4.0 * s * ci_sc,
                "Copy connect info",
                TEXT_PRIMARY,
                0.0,
                None,
            );
            page_hits.push(HitRect {
                id: HitId::CopyConnectInfo,
                x: ci_x,
                y: ci_y,
                w: ci_w,
                h: ci_h,
            });

            // Small "Setup guide" link beside Copy connect info
            let sg_lbl = "Setup guide";
            let sg_w = measure_text(&ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, sg_lbl, 0.0) + FS_BODY * s;
            let sg_x = ci_x + ci_w + 10.0 * s;
            let (h_sg, _p_sg) = get_hit_anim(ctx, HitId::OpenSetupGuide);
            let sg_col = lerp_col(TEXT_MUTED, MINT, h_sg);
            draw_text_centered(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, sg_x, ci_y, sg_w, ci_h, sg_lbl, sg_col);
            page_hits.push(HitRect {
                id: HitId::OpenSetupGuide,
                x: sg_x,
                y: ci_y,
                w: sg_w,
                h: ci_h,
            });

            y += card_h + 8.0 * s;

            // Quiet safety line until an agent has connected successfully at least once
            let has_connected = ctx.state.cfg.lock().unwrap().has_connected;
            let server_on = ctx.state.server_running.load(Ordering::SeqCst);
            if !has_connected {
                let hint_h = 20.0 * s;
                let (prefix, suffix) = if server_on {
                    ("Connected \u{2014} waiting for your AI agent to make its first call. ", "")
                } else {
                    ("No agent connected yet \u{2014} open ", " to get started.")
                };
                draw_text(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, pad_x + 4.0 * s, y + 13.0 * s, prefix, TEXT_MUTED, 0.0, None);
                let pw = measure_text(&ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, prefix, 0.0);
                let lnk_w = measure_text(&ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, "Setup guide", 0.0);
                let lnk_col = lerp_col(MINT, MINT_HOVER, h_sg);
                draw_text(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, pad_x + 4.0 * s + pw, y + 13.0 * s, "Setup guide", lnk_col, 0.0, None);
                if !suffix.is_empty() {
                    draw_text(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, pad_x + 4.0 * s + pw + lnk_w, y + 13.0 * s, suffix, TEXT_MUTED, 0.0, None);
                }
                page_hits.push(HitRect {
                    id: HitId::OpenSetupGuide,
                    x: pad_x,
                    y,
                    w: iw,
                    h: hint_h,
                });
                y += hint_h + 6.0 * s;
            }

            // --- Stealth / Visible mode selector (near top of General page) ---
            let mode_h = 58.0 * s;
            let mode_gap = 8.0 * s;
            let opt_w = (iw - mode_gap) * 0.5;
            let vis_on = ctx.state.is_visible_mode();

            // Stealth option (default, Recommended)
            let (h_st, _p_st) = get_hit_anim(ctx, HitId::ModeStealth);
            let st_bg = if !vis_on {
                NAV_SELECTED_BG
            } else {
                lerp_col(CARD_BG, CARD_HOVER, h_st)
            };
            let st_bdr = if !vis_on {
                lerp_col(CARD_BORDER, MINT, 0.55)
            } else {
                CARD_BORDER
            };
            render_card(&mut pm, pad_x, y, opt_w, mode_h, 12.0 * s, st_bg, st_bdr);
            let st_lbl_col = if !vis_on { MINT } else { TEXT_PRIMARY };
            draw_text(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 2, FS_HEAD * s, pad_x + 14.0 * s, y + 23.0 * s, "Stealth", st_lbl_col, 0.0, None);
            let st_w = measure_text(&ctx.fonts, &mut ctx.glyph_cache, 2, FS_HEAD * s, "Stealth", 0.0);
            draw_text(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, pad_x + 20.0 * s + st_w, y + 22.5 * s, "Recommended", MINT, 0.0, None);
            draw_text(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, pad_x + 14.0 * s, y + 42.0 * s, "Fast, runs silently in background", TEXT_MUTED, 0.0, None);
            // Tiny radio dot top-right
            let rd_d = 14.0 * s;
            let rd_y = y + 12.0 * s;
            let st_rd_x = pad_x + opt_w - 14.0 * s - rd_d;
            stroke_rrect(&mut pm, st_rd_x, rd_y, rd_d, rd_d, rd_d * 0.5, 1.4 * s, if !vis_on { MINT } else { (110, 120, 125, 210) });
            if !vis_on {
                fill_rrect(&mut pm, st_rd_x + 4.0 * s, rd_y + 4.0 * s, 6.0 * s, 6.0 * s, 3.0 * s, MINT);
            }
            page_hits.push(HitRect { id: HitId::ModeStealth, x: pad_x, y, w: opt_w, h: mode_h });

            // Visible option
            let vx = pad_x + opt_w + mode_gap;
            let (h_vi, _p_vi) = get_hit_anim(ctx, HitId::ModeVisible);
            let vi_bg = if vis_on {
                NAV_SELECTED_BG
            } else {
                lerp_col(CARD_BG, CARD_HOVER, h_vi)
            };
            let vi_bdr = if vis_on {
                lerp_col(CARD_BORDER, MINT, 0.55)
            } else {
                CARD_BORDER
            };
            render_card(&mut pm, vx, y, opt_w, mode_h, 12.0 * s, vi_bg, vi_bdr);
            let vi_lbl_col = if vis_on { MINT } else { TEXT_PRIMARY };
            draw_text(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 2, FS_HEAD * s, vx + 14.0 * s, y + 23.0 * s, "Visible", vi_lbl_col, 0.0, None);
            let vis_sub = fit_right_ellipsis(
                &ctx.fonts,
                &mut ctx.glyph_cache,
                1,
                FS_CAPTION * s,
                "Fast, shows live notch + command window",
                opt_w - 28.0 * s,
            );
            draw_text(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, vx + 14.0 * s, y + 42.0 * s, &vis_sub, TEXT_MUTED, 0.0, None);
            let vi_rd_x = vx + opt_w - 14.0 * s - rd_d;
            stroke_rrect(&mut pm, vi_rd_x, rd_y, rd_d, rd_d, rd_d * 0.5, 1.4 * s, if vis_on { MINT } else { (110, 120, 125, 210) });
            if vis_on {
                fill_rrect(&mut pm, vi_rd_x + 4.0 * s, rd_y + 4.0 * s, 6.0 * s, 6.0 * s, 3.0 * s, MINT);
            }
            page_hits.push(HitRect { id: HitId::ModeVisible, x: vx, y, w: opt_w, h: mode_h });

            y += mode_h + 8.0 * s;

            // --- Agent activity row (honest copy: Pause blocks all agent actions) ---
            let sh_h = 56.0 * s;
            render_card(&mut pm, pad_x, y, iw, sh_h, 14.0 * s, CARD_BG, CARD_BORDER);
            draw_text(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 2, FS_HEAD * s, cp, y + 23.0 * s, "Agent activity", TEXT_PRIMARY, 0.0, None);
            let (dot_col, st_sub, st_col) = if paused {
                (PAUSED_GREY, "Paused \u{2014} all actions blocked (permissions kept)", TEXT_MUTED)
            } else if server_on && (has_connected || sharing_on) {
                (MINT, "Active", TEXT_MUTED)
            } else {
                (PAUSED_GREY, "Waiting for agent", TEXT_MUTED)
            };
            fill_rrect(&mut pm, cp, y + 34.0 * s, 7.0 * s, 7.0 * s, 3.5 * s, dot_col);
            draw_text(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, cp + FS_BODY * s, y + 41.0 * s, st_sub, st_col, 0.0, None);
            let pb_w = 108.0 * s;
            let (h_pr, p_pr) = get_hit_anim(ctx, HitId::PauseResume);
            draw_button(
                &mut pm,
                &mut page_hits,
                &ctx.fonts,
                &mut ctx.glyph_cache,
                h_pr,
                p_pr,
                HitId::PauseResume,
                cp + cw_in - pb_w,
                y + 11.0 * s,
                pb_w,
                34.0 * s,
                10.0 * s,
                if paused { "Resume" } else { "Pause" },
                12.5 * s,
                if paused { MINT } else { SECONDARY },
                if paused { MINT_HOVER } else { SECONDARY_HOVER },
                if paused { MINT_PRESS } else { SECONDARY_PRESS },
                if paused { MINT_INK } else { TEXT_PRIMARY },
                if paused { Some(MINT) } else { Some(SECONDARY_BORDER) },
                true,
            );
            y += sh_h + 8.0 * s;

            // --- Start with Windows row ---
            let au_h = 54.0 * s;
            render_card(&mut pm, pad_x, y, iw, au_h, 14.0 * s, CARD_BG, CARD_BORDER);
            draw_text(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 2, FS_HEAD * s, cp, y + 23.0 * s, "Start with Windows", TEXT_PRIMARY, 0.0, None);
            draw_text(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, cp, y + 40.0 * s, "Open in tray after sign-in", TEXT_MUTED, 0.0, None);
            let autostart = ctx.state.cfg.lock().unwrap().autostart_bridge;
            let t_auto = get_toggle_pos(ctx, HitId::Autostart, autostart);
            let (h_auto, p_auto) = get_hit_anim(ctx, HitId::Autostart);
            draw_toggle(
                &mut pm,
                &mut page_hits,
                t_auto,
                h_auto,
                p_auto,
                HitId::Autostart,
                cp + cw_in - 46.0 * s,
                y + 14.0 * s,
                46.0 * s,
                26.0 * s,
            );
            y += au_h + 8.0 * s;

            // --- Activity log card (collapsed by default; fits inside 880x620 with zero outer scrollbar) ---
            let log_bar_h = 42.0 * s;
            // Shrink drawer slightly if the damaged-config banner is visible so total height stays <= main_h.
            let max_extra = if warn_banner_h > 0.0 {
                (ch as f32 - (y - oy) - log_bar_h - 14.0 * s).clamp(52.0 * s, LOG_DRAWER_EXTRA_H * s)
            } else {
                LOG_DRAWER_EXTRA_H * s
            };
            let extra_h = max_extra * ctx.log_anim.pos.clamp(0.0, 1.05);
            let log_card_h = log_bar_h + extra_h;
            let (h_log, p_log) = get_hit_anim(ctx, HitId::ToggleLog);
            let log_bg = lerp_col(CARD_BG, CARD_HOVER, h_log * 0.7 + p_log * 0.25);
            render_card(&mut pm, pad_x, y, iw, log_card_h, 14.0 * s, log_bg, CARD_BORDER);

            draw_text(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 2, FS_HEAD * s, cp, y + 25.5 * s, "Activity log", TEXT_PRIMARY, 0.0, None);
            let log_count = ctx.state.logs.lock().unwrap().len();
            let badge = if ctx.log_expanded {
                format!("{} entries, collapse", log_count)
            } else {
                format!("{} entries, expand", log_count)
            };
            let bw = measure_text(&ctx.fonts, &mut ctx.glyph_cache, 1, FS_BODY * s, &badge, 0.0);
            let bx = cp + cw_in - bw - 14.0 * s;
            draw_text(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 1, FS_BODY * s, bx, y + 25.5 * s, &badge, TEXT_MUTED, 0.0, None);
            draw_chevron_small(&mut pm, cp + cw_in - 4.0 * s, y + 21.0 * s, 4.5 * s, ctx.log_expanded, TEXT_MUTED, 1.4 * s);

            // Header hit rect excludes compact Copy / Clear ghost links when expanded
            let mut toggle_w = iw;
            if ctx.log_expanded {
                let clr_lbl = "Clear";
                let cpy_lbl = "Copy";
                let clr_w = measure_text(&ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, clr_lbl, 0.0) + 14.0 * s;
                let cpy_w = measure_text(&ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, cpy_lbl, 0.0) + 14.0 * s;
                let lnk_h = 22.0 * s;
                let lnk_y = y + (log_bar_h - lnk_h) * 0.5;
                let clr_x = bx - 12.0 * s - clr_w;
                let cpy_x = clr_x - 4.0 * s - cpy_w;
                let (h_cp, _p_cp) = get_hit_anim(ctx, HitId::LogCopy);
                let (h_cl, _p_cl) = get_hit_anim(ctx, HitId::LogClear);
                if h_cp > 0.02 {
                    fill_rrect(&mut pm, cpy_x, lnk_y, cpy_w, lnk_h, 6.0 * s, (255, 255, 255, (20.0 * h_cp) as u8));
                }
                if h_cl > 0.02 {
                    fill_rrect(&mut pm, clr_x, lnk_y, clr_w, lnk_h, 6.0 * s, (255, 123, 123, (24.0 * h_cl) as u8));
                }
                draw_text_centered(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, cpy_x, lnk_y, cpy_w, lnk_h, cpy_lbl, lerp_col(TEXT_MUTED, MINT, h_cp));
                draw_text_centered(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, clr_x, lnk_y, clr_w, lnk_h, clr_lbl, lerp_col(TEXT_MUTED, DANGER_TEXT, h_cl));
                toggle_w = (cpy_x - pad_x - 4.0 * s).max(120.0 * s);
                page_hits.push(HitRect { id: HitId::ToggleLog, x: pad_x, y, w: toggle_w, h: log_bar_h });
                page_hits.push(HitRect { id: HitId::ToggleLog, x: bx - 4.0 * s, y, w: (pad_x + iw) - (bx - 4.0 * s), h: log_bar_h });
                page_hits.push(HitRect { id: HitId::LogCopy, x: cpy_x, y: lnk_y, w: cpy_w, h: lnk_h });
                page_hits.push(HitRect { id: HitId::LogClear, x: clr_x, y: lnk_y, w: clr_w, h: lnk_h });
            } else {
                page_hits.push(HitRect {
                    id: HitId::ToggleLog,
                    x: pad_x,
                    y,
                    w: toggle_w,
                    h: log_bar_h,
                });
            }

            if extra_h > 18.0 * s {
                let lx = cp;
                let ly_top = y + log_bar_h;
                let lw = cw_in;
                let lh = (extra_h - 8.0 * s).max(1.0);
                ctx.log_rect = (main_x_abs + lx, top_abs + ly_top, lw, lh);
                let logs: Vec<String> = ctx.state.logs.lock().unwrap().iter().cloned().collect();
                let line_h = 20.5 * s;
                let sb_w = 6.0 * s;
                if logs.is_empty() {
                    draw_text(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 1, FS_BODY * s, lx, ly_top + 20.0 * s, "No activity yet", TEXT_MUTED, 0.0, None);
                    ctx.log_max_scroll = 0.0;
                } else {
                    let total_h = logs.len() as f32 * line_h + 4.0 * s;
                    ctx.log_max_scroll = (total_h - lh).max(0.0);
                    if ctx.log_scroll <= 4.0 * s && !ctx.dragging_log_scroll {
                        ctx.log_scroll = 0.0;
                    }
                    ctx.log_scroll = ctx.log_scroll.clamp(0.0, ctx.log_max_scroll);

                    let clip_r = (lx, ly_top, lw - sb_w - 10.0 * s, lh);
                    let fade_f = ctx.log_anim.pos.clamp(0.0, 1.0);
                    let fade_a = (fade_f * 255.0).round() as u8;
                    let mut lpy = ly_top - ctx.log_scroll;
                    for line in logs.iter().rev() {
                        if lpy + line_h >= ly_top + 2.0 && lpy + 4.0 * s <= ly_top + lh {
                            if lpy >= ly_top {
                                fill_rect(&mut pm, lx, lpy, lw - sb_w - 10.0 * s, 1.0, (255, 255, 255, (16.0 * fade_f) as u8));
                            }
                            let (ts, msg) = split_log_entry(line);
                            let dc = log_row_dot_color(msg);
                            let dot_d = 5.5 * s;
                            let dot_y = lpy + (line_h - dot_d) * 0.5;
                            if dot_y >= ly_top && dot_y + dot_d <= ly_top + lh {
                                fill_rrect(&mut pm, lx, dot_y, dot_d, dot_d, dot_d * 0.5, (dc.0, dc.1, dc.2, (dc.3 as f32 * fade_f) as u8));
                            }
                            let ts_x = lx + 12.0 * s;
                            let msg_x = if !ts.is_empty() {
                                draw_tabular_time(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, FS_CAPTION * s, ts_x, lpy + 14.5 * s, ts, (163, 173, 177, fade_a), Some(clip_r));
                                ts_x + 56.0 * s
                            } else {
                                ts_x
                            };
                            draw_text(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, msg_x, lpy + 14.5 * s, msg, (255, 255, 255, fade_a), 0.0, Some(clip_r));
                        }
                        lpy += line_h;
                    }
                    if ctx.log_max_scroll > 0.0 && lh > 24.0 * s {
                        let tx = lx + lw - sb_w;
                        let ty = ly_top + 4.0 * s;
                        let th = lh - 8.0 * s;
                        fill_rrect(&mut pm, tx, ty, sb_w, th, sb_w * 0.5, (23, 25, 30, 220));
                        let ratio = (lh / total_h).clamp(0.14, 1.0);
                        let thumb_h = (th * ratio).max(18.0 * s);
                        let thumb_y = ty + (th - thumb_h) * (ctx.log_scroll / ctx.log_max_scroll);
                        let tc = if ctx.dragging_log_scroll || ctx.hovered == Some(HitId::LogScrollbar) {
                            (84, 92, 98, 240)
                        } else {
                            (52, 58, 64, 230)
                        };
                        fill_rrect(&mut pm, tx, thumb_y, sb_w, thumb_h, sb_w * 0.5, tc);
                        page_hits.push(HitRect {
                            id: HitId::LogScrollbar,
                            x: tx - 4.0 * s,
                            y: ty,
                            w: sb_w + 8.0 * s,
                            h: th,
                        });
                    }
                }
            } else {
                ctx.log_rect = (0.0, 0.0, 0.0, 0.0);
            }
            y += log_card_h + 10.0 * s;
        }

        Page::Permissions => {
            draw_text(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 0, FS_TITLE * s, pad_x, y + 26.0 * s, "Permissions", TEXT_PRIMARY, 0.0, None);
            let on_count = [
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
            let count_txt = format!("{} of 7 ON", on_count);
            let cw_pill = measure_text(&ctx.fonts, &mut ctx.glyph_cache, 2, FS_CAPTION * s, &count_txt, 0.0) + FS_TITLE * s;
            let ch_pill = 24.0 * s;
            let cx_pill = pad_x + iw - cw_pill;
            let cy_pill = y + 7.0 * s;
            let (pill_bg, pill_bdr, pill_fg) = if on_count > 0 {
                (NAV_SELECTED_BG, lerp_col(CARD_BORDER, MINT, 0.5), MINT)
            } else {
                (CARD_BG, CARD_BORDER, TEXT_MUTED)
            };
            render_card(&mut pm, cx_pill, cy_pill, cw_pill, ch_pill, ch_pill * 0.5, pill_bg, pill_bdr);
            draw_text_centered(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 2, FS_CAPTION * s, cx_pill, cy_pill, cw_pill, ch_pill, &count_txt, pill_fg);
            y += 40.0 * s;

            // Compact one-click preset bar (excludes Remote Power — its red warning always applies)
            let saved_preset = ctx.state.cfg.lock().unwrap().saved_preset.clone();
            let preset_matches = ctx.state.preset_matches_current();
            let preset_h = 42.0 * s;
            render_card(&mut pm, pad_x, y, iw, preset_h, 12.0 * s, CARD_BG, CARD_BORDER);
            let pr_label = match &saved_preset {
                Some(p) => {
                    let mut names = Vec::new();
                    for (k, lbl) in [
                        ("screen_sharing", "Sharing"),
                        ("screen_control", "Control"),
                        ("files", "Files"),
                        ("apps", "Apps"),
                        ("device", "Device"),
                        ("shell", "Shell"),
                    ] {
                        if p.get(k) {
                            names.push(lbl);
                        }
                    }
                    if names.is_empty() {
                        "Preset: none ON (excludes Power)".to_string()
                    } else {
                        format!("Preset: {}", names.join(", "))
                    }
                }
                None => "Save your regular set for 1-click apply (excludes Power)".to_string(),
            };
            let pr_btn_h = 28.0 * s;
            let pr_btn_y = y + (preset_h - pr_btn_h) * 0.5;
            let apply_w = 102.0 * s;
            let save_w = 94.0 * s;
            let all_off_w = 64.0 * s;
            let apply_x = pad_x + iw - 14.0 * s - apply_w;
            let save_x = apply_x - 8.0 * s - save_w;
            let left_btn_edge = if on_count > 0 {
                let all_off_x = save_x - 8.0 * s - all_off_w;
                let (h_ao, p_ao) = get_hit_anim(ctx, HitId::AllPermsOff);
                draw_button(&mut pm, &mut page_hits, &ctx.fonts, &mut ctx.glyph_cache, h_ao, p_ao, HitId::AllPermsOff, all_off_x, pr_btn_y, all_off_w, pr_btn_h, 8.0 * s, "All off", FS_CAPTION * s, SECONDARY, SECONDARY_HOVER, SECONDARY_PRESS, TEXT_MUTED, Some(CARD_BORDER), true);
                all_off_x
            } else {
                save_x
            };
            let pr_max_w = (left_btn_edge - (pad_x + 16.0 * s) - 10.0 * s).max(80.0 * s);
            let pr_disp = fit_right_ellipsis(&ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, &pr_label, pr_max_w);
            draw_text(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, pad_x + 16.0 * s, y + preset_h * 0.5 + 4.0 * s, &pr_disp, TEXT_MUTED, 0.0, None);

            let (h_sv, p_sv) = get_hit_anim(ctx, HitId::SavePreset);
            draw_button(&mut pm, &mut page_hits, &ctx.fonts, &mut ctx.glyph_cache, h_sv, p_sv, HitId::SavePreset, save_x, pr_btn_y, save_w, pr_btn_h, 8.0 * s, "Save preset", FS_CAPTION * s, SECONDARY, SECONDARY_HOVER, SECONDARY_PRESS, TEXT_PRIMARY, Some(SECONDARY_BORDER), true);

            let has_preset = saved_preset.is_some();
            let can_apply = has_preset && !preset_matches;
            let apply_lbl = if has_preset && preset_matches {
                "Preset active"
            } else {
                "Apply preset"
            };
            let (h_ap, p_ap) = get_hit_anim(ctx, HitId::ApplyPreset);
            draw_button(
                &mut pm,
                &mut page_hits,
                &ctx.fonts,
                &mut ctx.glyph_cache,
                h_ap,
                p_ap,
                HitId::ApplyPreset,
                apply_x,
                pr_btn_y,
                apply_w,
                pr_btn_h,
                8.0 * s,
                apply_lbl,
                11.2 * s,
                if can_apply {
                    MINT
                } else if has_preset {
                    SECONDARY
                } else {
                    DISABLED_BG
                },
                if can_apply { MINT_HOVER } else { SECONDARY },
                if can_apply { MINT_PRESS } else { SECONDARY },
                if can_apply {
                    MINT_INK
                } else if has_preset {
                    TEXT_MUTED
                } else {
                    DISABLED_FG
                },
                if has_preset && !can_apply {
                    Some(CARD_BORDER)
                } else {
                    None
                },
                can_apply,
            );
            y += preset_h + 10.0 * s;

            let folder = ctx.state.cfg.lock().unwrap().approved_folder.clone();
            let def_folder = default_approved_folder();
            let is_custom = !folder
                .trim_end_matches(['\\', '/'])
                .eq_ignore_ascii_case(def_folder.trim_end_matches(['\\', '/']));

            let rows: [(&'static str, &str, &str, bool); 7] = [
                ("screen_sharing", "Screen Sharing", "Live stream and frame captures", false),
                ("screen_control", "Screen Control", "Mouse, keyboard, screenshots", false),
                ("files", "File Access", "Read and write files only inside one approved folder", false),
                ("apps", "App Launch", "List and open Start Menu apps", false),
                ("device", "Device Info", "Hostname, OS, memory, screen size", false),
                ("shell", "Shell Commands", "Runs commands on this PC", false),
                ("power", "Remote Power", "Shut down or cancel shutdown", true),
            ];

            for (key, title, desc, is_power) in rows {
                let is_files = key == "files";
                let rh = if is_files { 84.0 * s } else { 52.0 * s };
                let bg = if is_power { DANGER_ROW_BG } else { CARD_BG };
                let bdr = if is_power { DANGER_OUTLINE } else { CARD_BORDER };
                render_card(&mut pm, pad_x, y, iw, rh, 14.0 * s, bg, bdr);

                let rx = pad_x + 18.0 * s;
                let riw = iw - 36.0 * s;
                let tcol = if is_power { DANGER_TEXT } else { TEXT_PRIMARY };
                draw_text(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 2, FS_HEAD * s, rx, y + 21.5 * s, title, tcol, 0.0, None);
                draw_text(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, rx, y + 38.5 * s, desc, TEXT_MUTED, 0.0, None);

                if is_files {
                    // Folder path + Change + Reset to default all on ONE horizontal line!
                    let btn_change_w = 78.0 * s;
                    let btn_reset_w = 116.0 * s;
                    let btn_h = 28.0 * s;
                    let btn_y = y + 48.0 * s;
                    let reset_x = rx + riw - btn_reset_w;
                    let change_x = reset_x - 8.0 * s - btn_change_w;
                    let path_max_w = (change_x - rx - 12.0 * s).max(100.0 * s);
                    let path_disp = fit_path_ellipsis(
                        &ctx.fonts,
                        &mut ctx.glyph_cache,
                        1,
                        11.0 * s,
                        &folder,
                        path_max_w,
                    );
                    draw_text(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, rx, btn_y + 18.0 * s, &path_disp, TEXT_PRIMARY, 0.0, None);

                    let (h_ch, p_ch) = get_hit_anim(ctx, HitId::ChangeFolder);
                    draw_button(
                        &mut pm,
                        &mut page_hits,
                        &ctx.fonts,
                        &mut ctx.glyph_cache,
                        h_ch,
                        p_ch,
                        HitId::ChangeFolder,
                        change_x,
                        btn_y,
                        btn_change_w,
                        btn_h,
                        8.0 * s,
                        "Change",
                        11.0 * s,
                        SECONDARY,
                        SECONDARY_HOVER,
                        SECONDARY_PRESS,
                        TEXT_PRIMARY,
                        Some(SECONDARY_BORDER),
                        true,
                    );
                    let (h_rs, p_rs) = get_hit_anim(ctx, HitId::ResetFolder);
                    draw_button(
                        &mut pm,
                        &mut page_hits,
                        &ctx.fonts,
                        &mut ctx.glyph_cache,
                        h_rs,
                        p_rs,
                        HitId::ResetFolder,
                        reset_x,
                        btn_y,
                        btn_reset_w,
                        btn_h,
                        8.0 * s,
                        "Reset to default",
                        11.0 * s,
                        SECONDARY,
                        SECONDARY_HOVER,
                        SECONDARY_PRESS,
                        if is_custom { TEXT_PRIMARY } else { TEXT_MUTED },
                        Some(SECONDARY_BORDER),
                        true,
                    );
                }

                let tid = HitId::Perm(key);
                let on = ctx.state.perm(key);
                let tpos = get_toggle_pos(ctx, tid, on);
                let (ht, pt) = get_hit_anim(ctx, tid);
                draw_toggle(
                    &mut pm,
                    &mut page_hits,
                    tpos,
                    ht,
                    pt,
                    tid,
                    rx + riw - 46.0 * s,
                    if is_files { y + 12.0 * s } else { y + (rh - 26.0 * s) * 0.5 },
                    46.0 * s,
                    26.0 * s,
                );
                y += rh + 7.0 * s;
            }
            y += 6.0 * s;
        }

        Page::About => {
            draw_text(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 0, FS_TITLE * s, pad_x, y + 26.0 * s, "About", TEXT_PRIMARY, 0.0, None);
            y += 46.0 * s;

            let upd = ctx.state.update_status.lock().unwrap().clone();
            // Compact centered hero card (~200px) with brand icon, version, Check now & What's new
            let hero_h = 200.0 * s;
            render_card(&mut pm, pad_x, y, iw, hero_h, 14.0 * s, CARD_BG, CARD_BORDER);

            let icon_sz = 46.0 * s;
            let icon_x = pad_x + (iw - icon_sz) * 0.5;
            let icon_y = y + 20.0 * s;
            ctx.about_hero_icon = Some((main_x_abs + icon_x, top_abs + icon_y, icon_sz));
            // Whisper-thin 1px light outline around the 46px squircle icon so it seats cleanly on the card.
            stroke_rrect(&mut pm, icon_x - 0.5, icon_y - 0.5, icon_sz + 1.0, icon_sz + 1.0, 10.5 * s, 1.0, (255, 255, 255, 28));

            draw_text_centered(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 0, FS_MODAL * s, pad_x, y + 74.0 * s, iw, 22.0 * s, APP_NAME, TEXT_PRIMARY);
            let v_title = format!("Version {}", VERSION);
            draw_text_centered(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 2, FS_BODY * s, pad_x, y + 97.0 * s, iw, 18.0 * s, &v_title, TEXT_MUTED);

            let by = y + 144.0 * s;
            let bh = 36.0 * s;
            match &upd {
                UpdateStatus::Available(info) => {
                    let sub = format!("{} {} is here", APP_NAME, info.version);
                    draw_text_centered(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, pad_x, y + 116.0 * s, iw, 18.0 * s, &sub, MINT);
                    let w1 = 112.0 * s;
                    let w2 = 104.0 * s;
                    let w3 = 108.0 * s;
                    let gap = 10.0 * s;
                    let total_w = w1 + w2 + w3 + gap * 2.0;
                    let bx = pad_x + (iw - total_w) * 0.5;
                    let (h_sn, p_sn) = get_hit_anim(ctx, HitId::SeeWhatsNew);
                    draw_button(&mut pm, &mut page_hits, &ctx.fonts, &mut ctx.glyph_cache, h_sn, p_sn, HitId::SeeWhatsNew, bx, by, w1, bh, 10.0 * s, "What's new", FS_BODY * s, SECONDARY, SECONDARY_HOVER, SECONDARY_PRESS, TEXT_PRIMARY, Some(SECONDARY_BORDER), true);
                    let (h_u, p_u) = get_hit_anim(ctx, HitId::DoUpdate);
                    draw_button(&mut pm, &mut page_hits, &ctx.fonts, &mut ctx.glyph_cache, h_u, p_u, HitId::DoUpdate, bx + w1 + gap, by, w2, bh, 10.0 * s, "Update", FS_BODY * s, MINT, MINT_HOVER, MINT_PRESS, MINT_INK, Some(MINT), true);
                    let (h_cn, p_cn) = get_hit_anim(ctx, HitId::CheckUpdatesNow);
                    draw_button(&mut pm, &mut page_hits, &ctx.fonts, &mut ctx.glyph_cache, h_cn, p_cn, HitId::CheckUpdatesNow, bx + w1 + w2 + gap * 2.0, by, w3, bh, 10.0 * s, "Check now", FS_BODY * s, SECONDARY, SECONDARY_HOVER, SECONDARY_PRESS, TEXT_PRIMARY, Some(SECONDARY_BORDER), true);
                }
                UpdateStatus::Downloading {
                    version,
                    downloaded,
                    total,
                } => {
                    let pct = if *total > 0 {
                        ((*downloaded as f32 / *total as f32) * 100.0).clamp(0.0, 100.0)
                    } else {
                        0.0
                    };
                    let sub = format!("Downloading {} {}...", APP_NAME, version);
                    draw_text_centered(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, pad_x, y + 116.0 * s, iw, 18.0 * s, &sub, TEXT_MUTED);
                    let pw_b = 186.0 * s;
                    let bx = pad_x + (iw - pw_b) * 0.5;
                    render_card(&mut pm, bx, by, pw_b, bh, 10.0 * s, PROG_TRACK, SECONDARY_BORDER);
                    let fw = (pw_b * (pct / 100.0)).max(12.0 * s).min(pw_b);
                    fill_rrect(&mut pm, bx, by, fw, bh, 10.0 * s, PROG_FILL);
                    let lbl = format!("Downloading {:.0}%", pct);
                    draw_text_centered(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 2, FS_BODY * s, bx, by, pw_b, bh, &lbl, TEXT_PRIMARY);
                }
                UpdateStatus::Checking => {
                    draw_text_centered(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, pad_x, y + 116.0 * s, iw, 18.0 * s, "Checking for new versions...", TEXT_MUTED);
                    let w1 = 114.0 * s;
                    let w2 = 114.0 * s;
                    let gap = 10.0 * s;
                    let bx = pad_x + (iw - (w1 + w2 + gap)) * 0.5;
                    draw_button(&mut pm, &mut page_hits, &ctx.fonts, &mut ctx.glyph_cache, 0.0, 0.0, HitId::CheckUpdatesNow, bx, by, w1, bh, 10.0 * s, "Checking...", FS_BODY * s, SECONDARY, SECONDARY, SECONDARY, TEXT_MUTED, Some(SECONDARY_BORDER), false);
                    let (h_sn, p_sn) = get_hit_anim(ctx, HitId::SeeWhatsNew);
                    draw_button(&mut pm, &mut page_hits, &ctx.fonts, &mut ctx.glyph_cache, h_sn, p_sn, HitId::SeeWhatsNew, bx + w1 + gap, by, w2, bh, 10.0 * s, "What's new", FS_BODY * s, SECONDARY, SECONDARY_HOVER, SECONDARY_PRESS, TEXT_PRIMARY, Some(SECONDARY_BORDER), true);
                }
                UpdateStatus::Error(_err) => {
                    let msg = format!("Update failed. Version {} keeps running.", VERSION);
                    draw_text_centered(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, pad_x + FS_BODY * s, y + 116.0 * s, iw - 24.0 * s, 18.0 * s, &msg, DANGER_TEXT);
                    let w1 = 114.0 * s;
                    let w2 = 114.0 * s;
                    let gap = 10.0 * s;
                    let bx = pad_x + (iw - (w1 + w2 + gap)) * 0.5;
                    let (h_cn, p_cn) = get_hit_anim(ctx, HitId::CheckUpdatesNow);
                    draw_button(&mut pm, &mut page_hits, &ctx.fonts, &mut ctx.glyph_cache, h_cn, p_cn, HitId::CheckUpdatesNow, bx, by, w1, bh, 10.0 * s, "Check now", FS_BODY * s, SECONDARY, SECONDARY_HOVER, SECONDARY_PRESS, TEXT_PRIMARY, Some(SECONDARY_BORDER), true);
                    let (h_sn, p_sn) = get_hit_anim(ctx, HitId::SeeWhatsNew);
                    draw_button(&mut pm, &mut page_hits, &ctx.fonts, &mut ctx.glyph_cache, h_sn, p_sn, HitId::SeeWhatsNew, bx + w1 + gap, by, w2, bh, 10.0 * s, "What's new", FS_BODY * s, SECONDARY, SECONDARY_HOVER, SECONDARY_PRESS, TEXT_PRIMARY, Some(SECONDARY_BORDER), true);
                }
                UpdateStatus::UpToDate | UpdateStatus::Idle => {
                    draw_text_centered(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, pad_x, y + 116.0 * s, iw, 18.0 * s, "You are on the latest version", TEXT_MUTED);
                    let w1 = 114.0 * s;
                    let w2 = 114.0 * s;
                    let gap = 10.0 * s;
                    let bx = pad_x + (iw - (w1 + w2 + gap)) * 0.5;
                    let (h_cn, p_cn) = get_hit_anim(ctx, HitId::CheckUpdatesNow);
                    draw_button(&mut pm, &mut page_hits, &ctx.fonts, &mut ctx.glyph_cache, h_cn, p_cn, HitId::CheckUpdatesNow, bx, by, w1, bh, 10.0 * s, "Check now", FS_BODY * s, SECONDARY, SECONDARY_HOVER, SECONDARY_PRESS, TEXT_PRIMARY, Some(SECONDARY_BORDER), true);
                    let (h_sn, p_sn) = get_hit_anim(ctx, HitId::SeeWhatsNew);
                    draw_button(&mut pm, &mut page_hits, &ctx.fonts, &mut ctx.glyph_cache, h_sn, p_sn, HitId::SeeWhatsNew, bx + w1 + gap, by, w2, bh, 10.0 * s, "What's new", FS_BODY * s, SECONDARY, SECONDARY_HOVER, SECONDARY_PRESS, TEXT_PRIMARY, Some(SECONDARY_BORDER), true);
                }
            }
            y += hero_h + 10.0 * s;

            let card_x = pad_x + 18.0 * s;
            let card_iw = iw - 36.0 * s;

            // Compact links row: GitHub & Report an issue
            let lk_h = 46.0 * s;
            render_card(&mut pm, pad_x, y, iw, lk_h, 14.0 * s, CARD_BG, CARD_BORDER);
            draw_text(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 2, FS_HEAD * s, card_x, y + lk_h * 0.5 + 4.5 * s, "Links", TEXT_PRIMARY, 0.0, None);
            let ri_w = 128.0 * s;
            let gh_w = 92.0 * s;
            let lk_bh = 28.0 * s;
            let lk_by = y + (lk_h - lk_bh) * 0.5;
            let ri_x = card_x + card_iw - ri_w;
            let gh_x = ri_x - 8.0 * s - gh_w;
            let (h_gh, p_gh) = get_hit_anim(ctx, HitId::AboutGitHub);
            draw_button(&mut pm, &mut page_hits, &ctx.fonts, &mut ctx.glyph_cache, h_gh, p_gh, HitId::AboutGitHub, gh_x, lk_by, gh_w, lk_bh, 8.0 * s, "GitHub", FS_CAPTION * s, SECONDARY, SECONDARY_HOVER, SECONDARY_PRESS, TEXT_PRIMARY, Some(SECONDARY_BORDER), true);
            let (h_ri, p_ri) = get_hit_anim(ctx, HitId::AboutReportIssue);
            draw_button(&mut pm, &mut page_hits, &ctx.fonts, &mut ctx.glyph_cache, h_ri, p_ri, HitId::AboutReportIssue, ri_x, lk_by, ri_w, lk_bh, 8.0 * s, "Report an issue", FS_CAPTION * s, SECONDARY, SECONDARY_HOVER, SECONDARY_PRESS, TEXT_PRIMARY, Some(SECONDARY_BORDER), true);
            y += lk_h + 10.0 * s;

            // Look for new versions toggle row
            let cu_h = 62.0 * s;
            render_card(&mut pm, pad_x, y, iw, cu_h, 14.0 * s, CARD_BG, CARD_BORDER);
            draw_text(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 2, FS_HEAD * s, card_x, y + 25.0 * s, "Look for new versions", TEXT_PRIMARY, 0.0, None);
            draw_text(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, card_x, y + 44.0 * s, "Asks GitHub a few times a day; nothing is installed by itself", TEXT_MUTED, 0.0, None);
            let cu_on = ctx.state.cfg.lock().unwrap().check_updates;
            let t_cu = get_toggle_pos(ctx, HitId::ToggleCheckUpdates, cu_on);
            let (h_cu, p_cu) = get_hit_anim(ctx, HitId::ToggleCheckUpdates);
            draw_toggle(&mut pm, &mut page_hits, t_cu, h_cu, p_cu, HitId::ToggleCheckUpdates, card_x + card_iw - 46.0 * s, y + 18.0 * s, 46.0 * s, 26.0 * s);
            y += cu_h + 10.0 * s;

            // Quit row
            let q_h = 58.0 * s;
            render_card(&mut pm, pad_x, y, iw, q_h, 14.0 * s, CARD_BG, CARD_BORDER);
            draw_text(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 2, FS_HEAD * s, card_x, y + 24.0 * s, "Quit", TEXT_PRIMARY, 0.0, None);
            draw_text(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, card_x, y + 42.0 * s, "Closes the app and stops the background server", TEXT_MUTED, 0.0, None);
            let (h_q, p_q) = get_hit_anim(ctx, HitId::QuitApp);
            draw_button(&mut pm, &mut page_hits, &ctx.fonts, &mut ctx.glyph_cache, h_q, p_q, HitId::QuitApp, card_x + card_iw - 110.0 * s, y + 11.0 * s, 110.0 * s, 36.0 * s, 10.0 * s, "Quit", FS_BODY * s, SECONDARY, SECONDARY_HOVER, SECONDARY_PRESS, TEXT_PRIMARY, Some(SECONDARY_BORDER), true);
            y += q_h + 12.0 * s;

            // MIT licence line
            draw_text(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, pad_x + 2.0 * s, y + 11.0 * s, "Free software under the MIT licence.", TEXT_MUTED, 0.0, None);
            y += 24.0 * s;

            // Bottom centered: "Made with <vector heart> by Sushil"
            let left_txt = "Made with ";
            let right_txt = " by Sushil";
            let lw_t = measure_text(&ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, left_txt, 0.0);
            let rw_t = measure_text(&ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, right_txt, 0.0);
            let heart_sz = 11.0 * s;
            let total_ft = lw_t + heart_sz + 3.0 * s + rw_t;
            let fx = pad_x + (iw - total_ft) * 0.5;
            let fy = y + 10.0 * s;
            draw_text(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, fx, fy, left_txt, TEXT_MUTED, 0.0, None);
            draw_heart(&mut pm, fx + lw_t + heart_sz * 0.5 + 1.0 * s, fy - 3.6 * s, heart_sz, HEART_RED);
            draw_text(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, fx + lw_t + heart_sz + 3.0 * s, fy, right_txt, TEXT_MUTED, 0.0, None);
            y += 18.0 * s;
        }
    }

    let total_content_h = y - oy;
    for mut h in page_hits {
        if h.y + h.h >= 0.0 && h.y <= ch as f32 {
            h.x += main_x_abs;
            h.y += top_abs;
            ctx.hits.push(h);
        }
    }
    (pm, total_content_h)
}

fn draw_window_buttons(pm: &mut Pixmap, ctx: &mut UiCtx, wf: f32, s: f32) {
    let bw = 42.0 * s;
    let bh = CAPTION_H * s;
    let close_x = wf - bw;
    let max_x = close_x - bw;
    let min_x = max_x - bw;

    // Minimize
    let (h_m, _) = get_hit_anim(ctx, HitId::WinMin);
    if h_m > 0.01 {
        fill_rect(pm, min_x, 0.0, bw, bh, (255, 255, 255, (24.0 * h_m) as u8));
    }
    stroke_line(pm, min_x + bw * 0.5 - 5.0 * s, bh * 0.5, min_x + bw * 0.5 + 5.0 * s, bh * 0.5, 1.2 * s, lerp_col(TEXT_MUTED, TEXT_PRIMARY, h_m));
    ctx.hits.push(HitRect { id: HitId::WinMin, x: min_x, y: 0.0, w: bw, h: bh });

    // Maximize / Restore
    let (h_x, _) = get_hit_anim(ctx, HitId::WinMax);
    if h_x > 0.01 {
        fill_rect(pm, max_x, 0.0, bw, bh, (255, 255, 255, (24.0 * h_x) as u8));
    }
    let sq = 9.0 * s;
    stroke_rrect(pm, max_x + (bw - sq) * 0.5, (bh - sq) * 0.5, sq, sq, 1.0 * s, 1.15 * s, lerp_col(TEXT_MUTED, TEXT_PRIMARY, h_x));
    ctx.hits.push(HitRect { id: HitId::WinMax, x: max_x, y: 0.0, w: bw, h: bh });

    // Close (to tray)
    let (h_c, _) = get_hit_anim(ctx, HitId::WinClose);
    if h_c > 0.01 {
        fill_rect(pm, close_x, 0.0, bw, bh, (DANGER_SOLID.0, DANGER_SOLID.1, DANGER_SOLID.2, (235.0 * h_c) as u8));
    }
    let r = 4.5 * s;
    let cx = close_x + bw * 0.5;
    let cy = bh * 0.5;
    let xcol = lerp_col(TEXT_MUTED, TEXT_PRIMARY, h_c);
    stroke_line(pm, cx - r, cy - r, cx + r, cy + r, 1.25 * s, xcol);
    stroke_line(pm, cx + r, cy - r, cx - r, cy + r, 1.25 * s, xcol);
    ctx.hits.push(HitRect { id: HitId::WinClose, x: close_x, y: 0.0, w: bw, h: bh });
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
    let sb_w = SIDEBAR_W * s;
    let cap_h = CAPTION_H * s;

    // --- Left Sidebar (#0c1012) ---
    fill_rect(&mut pm, 0.0, 0.0, sb_w, hf, SIDEBAR_BG);
    fill_rect(&mut pm, sb_w - 1.0, 0.0, 1.0, hf, SIDEBAR_DIVIDER);

    // Top brand row — interlocking-frames icon drawn into pixmap so it dims cleanly behind modals
    {
        let ix = 18.0 * s;
        let iy = 18.0 * s;
        let isz = 24.0 * s;
        let k = isz / 32.0;
        fill_rrect(&mut pm, ix, iy, isz, isz, 6.8 * k, (0, 0, 0, 255));
        stroke_rrect(&mut pm, ix + 4.5 * k, iy + 4.5 * k, 13.5 * k, 13.5 * k, 2.5 * k, 2.4 * k, (255, 255, 255, 255));
        stroke_rrect(&mut pm, ix + 13.5 * k, iy + 13.5 * k, 13.5 * k, 13.5 * k, 2.5 * k, 4.2 * k, (0, 0, 0, 255));
        stroke_rrect(&mut pm, ix + 13.5 * k, iy + 13.5 * k, 13.5 * k, 13.5 * k, 2.5 * k, 2.4 * k, (255, 255, 255, 255));
        fill_rect(&mut pm, ix + 11.2 * k, iy + 16.0 * k, 4.8 * k, 3.8 * k, (255, 255, 255, 255));
    }
    draw_text(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 0, FS_MODAL * s, 50.0 * s, 35.0 * s, APP_NAME, TEXT_PRIMARY, 0.0, None);

    // Nav items: General, Permissions, About
    let has_update = ctx.state.available_update.lock().unwrap().is_some();
    let navs = [
        (Page::General, HitId::NavGeneral, "General"),
        (Page::Permissions, HitId::NavPermissions, "Permissions"),
        (Page::About, HitId::NavAbout, "About"),
    ];
    let mut ny = 64.0 * s;
    let nav_x = 14.0 * s;
    let nav_w = sb_w - 28.0 * s;
    let nav_h = 42.0 * s;
    for (page, nid, label) in navs {
        let selected = ctx.active_page == page;
        let (hv, pr) = get_hit_anim(ctx, nid);
        let sc = (1.0 - 0.03 * pr).clamp(0.95, 1.01);
        let sw = nav_w * sc;
        let sh = nav_h * sc;
        let sx = nav_x + (nav_w - sw) * 0.5;
        let sy = ny + (nav_h - sh) * 0.5;

        let bg = if selected {
            lerp_col(NAV_SELECTED_BG, (32, 58, 49, 240), hv * 0.4)
        } else {
            lerp_col((0, 0, 0, 0), NAV_HOVER_BG, hv)
        };
        if bg.3 > 0 {
            fill_rrect(&mut pm, sx, sy, sw, sh, 10.0 * s * sc, bg);
        }
        let fg = if selected { MINT } else { TEXT_PRIMARY };
        let icx = sx + 22.0 * s;
        let icy = sy + sh * 0.5;
        match page {
            Page::General => draw_icon_home(&mut pm, icx, icy, 15.0 * s * sc, fg, 1.45 * s),
            Page::Permissions => draw_icon_shield(&mut pm, icx, icy, 15.0 * s * sc, fg, 1.45 * s),
            Page::About => draw_icon_info(&mut pm, icx, icy, 15.0 * s * sc, fg, 1.45 * s),
        }
        draw_text(
            &mut pm,
            &ctx.fonts,
            &mut ctx.glyph_cache,
            if selected { 2 } else { 1 },
            13.5 * s * sc,
            sx + 40.0 * s,
            icy + 4.5 * s * sc,
            label,
            fg,
            0.0,
            None,
        );
        // Small mint dot next to About when an update is available
        if page == Page::About && has_update {
            fill_rrect(&mut pm, sx + sw - 18.0 * s, icy - 4.0 * s, 8.0 * s, 8.0 * s, 4.0 * s, MINT);
        }
        ctx.hits.push(HitRect { id: nid, x: nav_x, y: ny, w: nav_w, h: nav_h });
        ny += nav_h + 6.0 * s;
    }

    // Bottom-anchored sidebar status line + safety buttons + mini keycap pills
    let btn_h = 40.0 * s;
    let keycap_h = 18.0 * s;
    let footer_bottom_pad = 16.0 * s;
    let keycap_y = hf - footer_bottom_pad - keycap_h;
    let kill_y = keycap_y - 8.0 * s - btn_h;
    let em_y = kill_y - 8.0 * s - btn_h;
    let div_y = em_y - 16.0 * s;
    let status_y = div_y - 26.0 * s;

    // Quiet live status micro-line above divider (visible on all pages)
    let sb_running = ctx.state.server_running.load(Ordering::SeqCst);
    let sb_paused = ctx.state.sharing_paused.load(Ordering::SeqCst);
    let sb_visible = ctx.state.is_visible_mode();
    let (sb_dot, sb_txt) = if !sb_running {
        (PAUSED_GREY, "Disconnected")
    } else if sb_paused {
        (PAUSED_GREY, "Paused")
    } else if sb_visible {
        (MINT, "Connected \u{00B7} Visible")
    } else {
        (MINT, "Connected \u{00B7} Stealth")
    };
    fill_rrect(&mut pm, nav_x + 4.0 * s, status_y + 5.5 * s, 7.0 * s, 7.0 * s, 3.5 * s, sb_dot);
    draw_text(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, nav_x + 17.0 * s, status_y + 12.0 * s, sb_txt, TEXT_MUTED, 0.0, None);

    fill_rect(&mut pm, nav_x, div_y, nav_w, 1.0, SIDEBAR_DIVIDER);

    let (h_em, p_em) = get_hit_anim(ctx, HitId::EmergencyDisconnect);
    draw_button(
        &mut pm,
        &mut ctx.hits,
        &ctx.fonts,
        &mut ctx.glyph_cache,
        h_em,
        p_em,
        HitId::EmergencyDisconnect,
        nav_x,
        em_y,
        nav_w,
        btn_h,
        10.0 * s,
        "Emergency disconnect",
        12.0 * s,
        DANGER_SOLID,
        DANGER_SOLID_HOVER,
        DANGER_SOLID_PRESS,
        TEXT_PRIMARY,
        Some(DANGER_SOLID),
        true,
    );

    let (h_k, p_k) = get_hit_anim(ctx, HitId::KillSwitch);
    draw_button(
        &mut pm,
        &mut ctx.hits,
        &ctx.fonts,
        &mut ctx.glyph_cache,
        h_k,
        p_k,
        HitId::KillSwitch,
        nav_x,
        kill_y,
        nav_w,
        btn_h,
        10.0 * s,
        "Kill switch: close",
        12.0 * s,
        KILL_BG,
        KILL_HOVER,
        KILL_PRESS,
        DANGER_TEXT,
        Some(DANGER_OUTLINE),
        true,
    );

    // Mini keycap pills for Ctrl + Alt + K
    let caps = ["Ctrl", "Alt", "K"];
    let cap_pad = 10.0 * s;
    let cap_gap = 4.0 * s;
    let cap_ws: [f32; 3] = [
        measure_text(&ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, caps[0], 0.0) + cap_pad,
        measure_text(&ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, caps[1], 0.0) + cap_pad,
        measure_text(&ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, caps[2], 0.0) + cap_pad,
    ];
    let plus_w = measure_text(&ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, "+", 0.0) + cap_gap * 2.0;
    let caps_total = cap_ws[0] + cap_ws[1] + cap_ws[2] + plus_w * 2.0;
    let mut kx = nav_x + (nav_w - caps_total) * 0.5;
    for i in 0..3 {
        render_card(&mut pm, kx, keycap_y, cap_ws[i], keycap_h, 4.5 * s, (22, 26, 29, 240), (255, 255, 255, 34));
        draw_text_centered(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, kx, keycap_y - 0.5 * s, cap_ws[i], keycap_h, caps[i], TEXT_MUTED);
        kx += cap_ws[i];
        if i < 2 {
            draw_text_centered(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, kx, keycap_y - 0.5 * s, plus_w, keycap_h, "+", (118, 128, 132, 200));
            kx += plus_w;
        }
    }

    // --- Window buttons strip (right top only — NO title text!) ---
    draw_window_buttons(&mut pm, ctx, wf, s);

    // --- Scrollable Main Content Area ---
    let main_w = (wf - sb_w).max(200.0) as u32;
    let main_h = (hf - cap_h).max(160.0) as u32;
    let (content_pm, total_h) = render_page_content(ctx, main_w, main_h, s, sb_w, cap_h);
    ctx.page_max_scroll = (total_h - main_h as f32).max(0.0);
    ctx.page_scroll = ctx.page_scroll.clamp(0.0, ctx.page_max_scroll);

    // Blit content_pm directly onto pm at (sb_w, cap_h) using alpha-over
    let sx0 = sb_w.round() as i32;
    let sy0 = cap_h.round() as i32;
    let dst_w = w as usize;
    let src_w = content_pm.width() as usize;
    let src_h = (content_pm.height() as usize).min((h as usize).saturating_sub(sy0 as usize));
    let src_data = content_pm.data();
    let dst_data = pm.data_mut();
    for row in 0..src_h {
        let dy = sy0 as usize + row;
        for col in 0..src_w {
            let dx = sx0 + col as i32;
            if dx < 0 || dx >= w as i32 {
                continue;
            }
            let si = (row * src_w + col) * 4;
            let sa = src_data[si + 3] as f32 / 255.0;
            if sa <= 0.002 {
                continue;
            }
            let di = (dy * dst_w + dx as usize) * 4;
            let da = dst_data[di + 3] as f32 / 255.0;
            dst_data[di] = ((src_data[si] as f32 / 255.0
                + (dst_data[di] as f32 / 255.0) * (1.0 - sa))
                .clamp(0.0, 1.0)
                * 255.0)
                .round() as u8;
            dst_data[di + 1] = ((src_data[si + 1] as f32 / 255.0
                + (dst_data[di + 1] as f32 / 255.0) * (1.0 - sa))
                .clamp(0.0, 1.0)
                * 255.0)
                .round() as u8;
            dst_data[di + 2] = ((src_data[si + 2] as f32 / 255.0
                + (dst_data[di + 2] as f32 / 255.0) * (1.0 - sa))
                .clamp(0.0, 1.0)
                * 255.0)
                .round() as u8;
            dst_data[di + 3] = ((sa + da * (1.0 - sa)).clamp(0.0, 1.0) * 255.0).round() as u8;
        }
    }

    // Thin dark page scrollbar (only shown when content overflows vertically)
    if ctx.page_max_scroll > 1.0 {
        let sw = 6.0 * s;
        let tx = wf - sw - 5.0 * s;
        let ty = cap_h + 6.0 * s;
        let th = hf - cap_h - 14.0 * s;
        fill_rrect(&mut pm, tx, ty, sw, th, sw * 0.5, (23, 25, 30, 190));
        let ratio = (main_h as f32 / total_h).clamp(0.12, 1.0);
        let thumb_h = (th * ratio).max(24.0 * s);
        let thumb_y = ty + (th - thumb_h) * (ctx.page_scroll / ctx.page_max_scroll);
        let tc = if ctx.dragging_page_scroll || ctx.hovered == Some(HitId::PageScrollbar) {
            (84, 92, 98, 240)
        } else {
            (52, 58, 64, 225)
        };
        fill_rrect(&mut pm, tx, thumb_y, sw, thumb_h, sw * 0.5, tc);
        ctx.hits.push(HitRect { id: HitId::PageScrollbar, x: tx - 4.0 * s, y: ty, w: sw + 8.0 * s, h: th });
    }

    // Outer window edge matches window background (#050607) so no grey hairline shows
    stroke_rrect(&mut pm, 0.0, 0.0, wf, hf, 10.0 * s, 2.0, (5, 6, 7, 255));

    // Hover tooltips for Copy & Eye icon buttons!
    if !ctx.power_modal_open && !ctx.setup_modal_open && !ctx.whats_new_modal_open {
        let tip_txt = match ctx.hovered {
            Some(HitId::CopyCodeIcon) => Some("Copy code"),
            Some(HitId::ToggleRevealCode) => {
                if ctx.code_revealed {
                    Some("Hide code")
                } else {
                    Some("Show code")
                }
            }
            _ => None,
        };
        let show_tip = tip_txt.is_some()
            && ctx
                .hover_since
                .map(|t| t.elapsed().as_secs_f32() >= 0.08)
                .unwrap_or(false);
        if show_tip {
            if let (Some(text), Some(hid)) = (tip_txt, ctx.hovered) {
                if let Some(hr) = ctx.hits.iter().find(|r| r.id == hid) {
                    let tw = measure_text(&ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, text, 0.0) + FS_MODAL * s;
                    let th = 24.0 * s;
                    let tx = (hr.x + (hr.w - tw) * 0.5).clamp(8.0 * s, wf - tw - 8.0 * s);
                    let ty = (hr.y - th - 6.0 * s).max(4.0 * s);
                    render_card(&mut pm, tx, ty, tw, th, 6.0 * s, TOOLTIP_BG, TOOLTIP_BORDER);
                    draw_text_centered(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, tx, ty, tw, th, text, TEXT_PRIMARY);
                }
            }
        }
    }

    // Toast notification: bottom-centre dark glass pill, 200ms fade+slide in/out, 2.4s total,
    // never rendered under a modal scrim.
    if let Some((msg, at, is_err)) = &ctx.toast {
        let elapsed = at.elapsed().as_secs_f32();
        if elapsed >= 2.4 {
            ctx.toast = None;
        } else if !ctx.power_modal_open && !ctx.setup_modal_open && !ctx.whats_new_modal_open {
            let fade_t = if is_reduced_motion() {
                1.0
            } else if elapsed < 0.2 {
                let u = (elapsed / 0.2).clamp(0.0, 1.0);
                1.0 - (1.0 - u) * (1.0 - u)
            } else if elapsed > 2.2 {
                let u = ((2.4 - elapsed) / 0.2).clamp(0.0, 1.0);
                u * u
            } else {
                1.0
            };
            let th = 32.0 * s;
            let icon_space = 18.0 * s;
            let tw = icon_space + measure_text(&ctx.fonts, &mut ctx.glyph_cache, 2, FS_BODY * s, msg, 0.0) + 26.0 * s;
            let tx = sb_w + (wf - sb_w - tw) * 0.5;
            let slide = (1.0 - fade_t) * 8.0 * s;
            let ty = hf - 48.0 * s + slide;
            let a = |base: u8| -> u8 { (base as f32 * fade_t).round().clamp(0.0, 255.0) as u8 };
            fill_rrect(&mut pm, tx, ty + 2.0 * s, tw, th, th * 0.5, (0, 0, 0, a(110)));
            fill_rrect(&mut pm, tx, ty, tw, th, th * 0.5, (23, 28, 31, a(246)));
            stroke_rrect(&mut pm, tx, ty, tw, th, th * 0.5, 1.0, (255, 255, 255, a(44)));
            if *is_err {
                fill_rrect(&mut pm, tx + 13.0 * s, ty + (th - 8.0 * s) * 0.5, 8.0 * s, 8.0 * s, 4.0 * s, (255, 123, 123, a(255)));
            } else {
                draw_checkmark(&mut pm, tx + 17.0 * s, ty + th * 0.5, 10.5 * s, (126, 226, 184, a(255)), 1.7 * s);
            }
            draw_text(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 2, FS_BODY * s, tx + FS_HEAD * s + icon_space, ty + th * 0.5 + 4.0 * s, msg, (255, 255, 255, a(255)), 0.0, None);
        }
    }

    // --- Remote Power Confirmation Modal (exact design text & colors) ---
    if ctx.power_modal_open {
        ctx.hits.clear();
        fill_rect(&mut pm, 0.0, 0.0, wf, hf, (0, 0, 0, 196));
        let mw = 420.0 * s;
        let mh = 196.0 * s;
        let mx = (sb_w + (wf - sb_w - mw) * 0.5).max(sb_w + 16.0 * s);
        let my = (hf - mh) * 0.5;
        render_card(&mut pm, mx, my, mw, mh, 14.0 * s, (18, 22, 24, 255), DANGER_OUTLINE);
        draw_text(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 2, FS_MODAL * s, mx + 24.0 * s, my + 38.0 * s, "Turn on Remote Power?", DANGER_TEXT, 0.0, None);
        draw_wrapped(
            &mut pm,
            &ctx.fonts,
            &mut ctx.glyph_cache,
            1,
            12.5 * s,
            mx + 24.0 * s,
            my + 68.0 * s,
            mw - 48.0 * s,
            18.0 * s,
            "Remote Power lets the connected agent shut down this PC or cancel a shutdown. Only turn this on if you need it.",
            TEXT_PRIMARY,
        );
        let bw = 116.0 * s;
        let bh = 38.0 * s;
        let by = my + mh - 56.0 * s;
        let (h_c, p_c) = get_hit_anim(ctx, HitId::PowerCancel);
        draw_button(&mut pm, &mut ctx.hits, &ctx.fonts, &mut ctx.glyph_cache, h_c, p_c, HitId::PowerCancel, mx + 24.0 * s, by, bw, bh, 10.0 * s, "Cancel", FS_BODY * s, SECONDARY, SECONDARY_HOVER, SECONDARY_PRESS, TEXT_PRIMARY, Some(SECONDARY_BORDER), true);
        let (h_on, p_on) = get_hit_anim(ctx, HitId::PowerTurnOn);
        draw_button(&mut pm, &mut ctx.hits, &ctx.fonts, &mut ctx.glyph_cache, h_on, p_on, HitId::PowerTurnOn, mx + 24.0 * s + bw + 10.0 * s, by, bw, bh, 10.0 * s, "Turn on", FS_BODY * s, DANGER_SOLID, DANGER_SOLID_HOVER, DANGER_SOLID_PRESS, TEXT_PRIMARY, Some(DANGER_SOLID), true);
    }

    // --- First-run / reusable "Connect an AI agent" Setup Modal ---
    if ctx.setup_modal_open && !ctx.power_modal_open && !ctx.whats_new_modal_open {
        ctx.hits.clear();
        fill_rect(&mut pm, 0.0, 0.0, wf, hf, (0, 0, 0, 204));
        ctx.hits.push(HitRect { id: HitId::SetupModalClose, x: 0.0, y: 0.0, w: wf, h: hf });

        let mw = (wf - sb_w - 40.0 * s).min(524.0 * s).max(360.0 * s);
        let mh = (hf - 84.0 * s).min(388.0 * s).max(300.0 * s);
        let mx = (sb_w + (wf - sb_w - mw) * 0.5).max(sb_w + 16.0 * s);
        let my = (hf - mh) * 0.5;
        render_card(&mut pm, mx, my, mw, mh, 14.0 * s, (16, 20, 22, 255), CARD_BORDER);
        ctx.hits.push(HitRect { id: HitId::SetupModalBody, x: mx, y: my, w: mw, h: mh });

        let pad = 22.0 * s;
        let hdr_h = 68.0 * s;
        let ftr_h = 56.0 * s;
        draw_text(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 0, FS_MODAL * s, mx + pad, my + 31.0 * s, "Connect an AI agent", TEXT_PRIMARY, 0.0, None);
        draw_text(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, mx + pad, my + 52.0 * s, "Three quick steps to get set up", TEXT_MUTED, 0.0, None);

        // Close X button
        let cx_sz = 28.0 * s;
        let cx_x = mx + mw - pad - cx_sz + 4.0 * s;
        let cx_y = my + 18.0 * s;
        let (h_sx, p_sx) = get_hit_anim(ctx, HitId::SetupModalClose);
        let x_bg = lerp_col((0, 0, 0, 0), SECONDARY_HOVER, h_sx);
        if x_bg.3 > 0 {
            fill_rrect(&mut pm, cx_x, cx_y, cx_sz, cx_sz, 8.0 * s, x_bg);
        }
        let x_col = lerp_col(TEXT_MUTED, TEXT_PRIMARY, (h_sx + p_sx * 0.2).clamp(0.0, 1.0));
        draw_text_centered(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 2, FS_MODAL * s, cx_x, cx_y - 1.0 * s, cx_sz, cx_sz, "\u{00D7}", x_col);
        ctx.hits.push(HitRect { id: HitId::SetupModalClose, x: cx_x, y: cx_y, w: cx_sz, h: cx_sz });

        fill_rect(&mut pm, mx + 1.0, my + hdr_h, mw - 2.0, 1.0, CARD_BORDER);

        // Three setup step rows
        let row_h = 72.0 * s;
        let row_gap = 10.0 * s;
        let mut sy = my + hdr_h + 16.0 * s;
        let rx = mx + pad;
        let rw = mw - pad * 2.0;

        let info_copied = ctx
            .connect_info_copied_at
            .map(|t| t.elapsed().as_secs_f32() < 2.2)
            .unwrap_or(false);
        let setup_running = ctx.state.server_running.load(Ordering::SeqCst);

        let steps = [
            ("1", "Turn on permissions", "All toggles start Off. Turn on only what you need.", HitId::SetupGoPermissions, "Permissions", 118.0 * s, false, false),
            ("2", "Copy connect info", "Paste it into your AI agent. Keep it private.", HitId::CopyConnectInfo, if info_copied { "Copied" } else { "Copy connect info" }, 134.0 * s, info_copied, false),
            ("3", "Click Connect", "Nothing can connect until you press Connect.", HitId::SetupConnect, if setup_running { "Connected" } else { "Connect" }, 118.0 * s, setup_running, true),
        ];

        for (num, title, desc, bid, blbl, bw, show_check_tint, is_connect) in steps {
            render_card(&mut pm, rx, sy, rw, row_h, 12.0 * s, CARD_BG, CARD_BORDER);
            let b_sz = 26.0 * s;
            let bx = rx + 14.0 * s;
            let by = sy + (row_h - b_sz) * 0.5;
            fill_rrect(&mut pm, bx, by, b_sz, b_sz, b_sz * 0.5, NAV_SELECTED_BG);
            draw_text_centered(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 2, FS_BODY * s, bx, by, b_sz, b_sz, num, MINT);

            let tx = bx + b_sz + 12.0 * s;
            let max_tw = (rx + rw - (bw + 22.0 * s) - tx).max(120.0 * s);
            draw_text(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 2, FS_HEAD * s, tx, sy + 27.0 * s, title, TEXT_PRIMARY, 0.0, None);
            let d_lines = wrap_lines(&ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, max_tw, desc);
            for (li, ln) in d_lines.iter().take(2).enumerate() {
                draw_text(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, tx, sy + 44.0 * s + li as f32 * 14.5 * s, ln, TEXT_MUTED, 0.0, None);
            }

            let bh = 32.0 * s;
            let btn_x = rx + rw - 12.0 * s - bw;
            let btn_y = sy + (row_h - bh) * 0.5;
            let (hb, pb) = get_hit_anim(ctx, bid);
            if show_check_tint {
                fill_rrect(&mut pm, btn_x, btn_y, bw, bh, 9.0 * s, NAV_SELECTED_BG);
                stroke_rrect(&mut pm, btn_x, btn_y, bw, bh, 9.0 * s, 1.0, lerp_col(CARD_BORDER, MINT, 0.55));
                let lw = measure_text(&ctx.fonts, &mut ctx.glyph_cache, 2, FS_CAPTION * s, blbl, 0.0);
                let ic_w = 14.0 * s;
                let gx = btn_x + (bw - (ic_w + lw)) * 0.5;
                draw_checkmark(&mut pm, gx + 5.0 * s, btn_y + bh * 0.5, 10.0 * s, MINT, 1.7 * s);
                draw_text(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 2, FS_CAPTION * s, gx + ic_w, btn_y + bh * 0.5 + 4.0 * s, blbl, MINT, 0.0, None);
                if !is_connect {
                    ctx.hits.push(HitRect { id: bid, x: btn_x, y: btn_y, w: bw, h: bh });
                }
            } else {
                let (bg, bgh, bgp, fg, bdr) = if is_connect {
                    (MINT, MINT_HOVER, MINT_PRESS, MINT_INK, None)
                } else {
                    (SECONDARY, SECONDARY_HOVER, SECONDARY_PRESS, TEXT_PRIMARY, Some(SECONDARY_BORDER))
                };
                draw_button(&mut pm, &mut ctx.hits, &ctx.fonts, &mut ctx.glyph_cache, hb, pb, bid, btn_x, btn_y, bw, bh, 9.0 * s, blbl, FS_CAPTION * s, bg, bgh, bgp, fg, bdr, true);
            }
            sy += row_h + row_gap;
        }

        // Footer divider + hint + Got it button
        let ftr_y = my + mh - ftr_h;
        fill_rect(&mut pm, mx + 1.0, ftr_y, mw - 2.0, 1.0, CARD_BORDER);
        draw_text(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, mx + pad, ftr_y + ftr_h * 0.5 + 4.0 * s, "Reopen anytime from Setup guide", TEXT_MUTED, 0.0, None);

        let gb_w = 104.0 * s;
        let gb_h = 34.0 * s;
        let gb_x = mx + mw - pad - gb_w;
        let gb_y = ftr_y + (ftr_h - gb_h) * 0.5;
        let (h_gb, p_gb) = get_hit_anim(ctx, HitId::SetupModalClose);
        // Single focal point per state: while disconnected Step 3 Connect is the lone solid-mint CTA.
        if setup_running {
            draw_button(&mut pm, &mut ctx.hits, &ctx.fonts, &mut ctx.glyph_cache, h_gb, p_gb, HitId::SetupModalClose, gb_x, gb_y, gb_w, gb_h, 10.0 * s, "Done", FS_BODY * s, MINT, MINT_HOVER, MINT_PRESS, MINT_INK, None, true);
        } else {
            draw_button(&mut pm, &mut ctx.hits, &ctx.fonts, &mut ctx.glyph_cache, h_gb, p_gb, HitId::SetupModalClose, gb_x, gb_y, gb_w, gb_h, 10.0 * s, "Got it", FS_BODY * s, SECONDARY, SECONDARY_HOVER, SECONDARY_PRESS, TEXT_PRIMARY, Some(SECONDARY_BORDER), true);
        }
    }

    // --- In-app What's New Modal (fits cleanly inside 760x534, scrollable) ---
    if ctx.whats_new_modal_open {
        ctx.hits.clear();
        fill_rect(&mut pm, 0.0, 0.0, wf, hf, (0, 0, 0, 204));
        // Clicking dimmed backdrop closes modal
        ctx.hits.push(HitRect { id: HitId::WhatsNewBackdrop, x: 0.0, y: 0.0, w: wf, h: hf });

        let mw = (wf - sb_w - 40.0 * s).min(524.0 * s).max(360.0 * s);
        let mh = (hf - 68.0 * s).min(436.0 * s).max(260.0 * s);
        let mx = (sb_w + (wf - sb_w - mw) * 0.5).max(sb_w + 16.0 * s);
        let my = (hf - mh) * 0.5;
        render_card(&mut pm, mx, my, mw, mh, 14.0 * s, (16, 20, 22, 255), CARD_BORDER);
        // Swallow clicks inside the modal body so they don't hit the backdrop
        ctx.hits.push(HitRect { id: HitId::WhatsNewBody, x: mx, y: my, w: mw, h: mh });

        let wn_state = ctx.state.whats_new.lock().unwrap().clone();

        // Header
        let hdr_h = 68.0 * s;
        let ftr_h = 54.0 * s;
        let pad = 22.0 * s;
        draw_text(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 0, FS_MODAL * s, mx + pad, my + 31.0 * s, "What's new", TEXT_PRIMARY, 0.0, None);

        // Subtitle: version + date (or bundled changelog notice)
        let sub_txt = match &wn_state {
            WhatsNewState::Ready(n) => {
                if !n.date.is_empty() {
                    format!("Version {}  \u{00B7}  {}", n.version, n.date)
                } else if n.is_bundled_fallback {
                    format!("Version {}  \u{00B7}  Bundled changelog", n.version)
                } else {
                    format!("Version {}", n.version)
                }
            }
            WhatsNewState::Loading => "Fetching release notes...".to_string(),
            WhatsNewState::Idle => format!("Version {}", VERSION),
        };
        draw_text(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, mx + pad, my + 52.0 * s, &sub_txt, TEXT_MUTED, 0.0, None);

        // Header close X button
        let cx_sz = 28.0 * s;
        let cx_x = mx + mw - pad - cx_sz + 4.0 * s;
        let cx_y = my + 18.0 * s;
        let (h_wx, p_wx) = get_hit_anim(ctx, HitId::WhatsNewClose);
        let x_bg = lerp_col((0, 0, 0, 0), SECONDARY_HOVER, h_wx);
        if x_bg.3 > 0 {
            fill_rrect(&mut pm, cx_x, cx_y, cx_sz, cx_sz, 8.0 * s, x_bg);
        }
        let x_col = lerp_col(TEXT_MUTED, TEXT_PRIMARY, (h_wx + p_wx * 0.2).clamp(0.0, 1.0));
        draw_text_centered(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 2, FS_MODAL * s, cx_x, cx_y - 1.0 * s, cx_sz, cx_sz, "\u{00D7}", x_col);
        ctx.hits.push(HitRect { id: HitId::WhatsNewClose, x: cx_x, y: cx_y, w: cx_sz, h: cx_sz });

        // Header divider
        fill_rect(&mut pm, mx + 1.0, my + hdr_h, mw - 2.0, 1.0, CARD_BORDER);

        // Scrollable content area
        let body_y = my + hdr_h + 1.0;
        let body_h = (mh - hdr_h - ftr_h - 2.0).max(60.0 * s);
        let body_clip = Some((mx + 2.0 * s, body_y, mw - 4.0 * s, body_h));
        let inner_w = mw - pad * 2.0 - 12.0 * s; // reserve space for thin scrollbar
        ctx.whats_new_rect = (mx, body_y, mw, body_h);

        match &wn_state {
            WhatsNewState::Loading => {
                ctx.whats_new_max_scroll = 0.0;
                ctx.whats_new_scroll = 0.0;
                draw_text_centered(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 1, FS_BODY * s, mx, body_y, mw, body_h, "Loading release notes...", TEXT_MUTED);
            }
            WhatsNewState::Ready(notes) => {
                // Pre-wrap all bullets to measure exact scrollable height
                let line_h = 17.5 * s;
                let bullet_gap = 5.0 * s;
                let cat_gap = 14.0 * s;
                let text_x = mx + pad + 12.0 * s;
                let wrap_w = (inner_w - 12.0 * s).max(120.0 * s);

                let mut wrapped_cats: Vec<(String, Vec<Vec<String>>)> = Vec::with_capacity(notes.categories.len());
                let mut total_h = 14.0 * s; // top pad
                for (ci, cat) in notes.categories.iter().enumerate() {
                    if cat.items.is_empty() {
                        continue;
                    }
                    if ci > 0 {
                        total_h += cat_gap;
                    }
                    total_h += 24.0 * s; // category heading height
                    let mut cat_lines = Vec::with_capacity(cat.items.len());
                    for item in &cat.items {
                        let ls = wrap_lines(&ctx.fonts, &mut ctx.glyph_cache, 1, FS_BODY * s, wrap_w, item);
                        total_h += ls.len() as f32 * line_h + bullet_gap;
                        cat_lines.push(ls);
                    }
                    wrapped_cats.push((format!("{} ({})", cat.title, cat.items.len()), cat_lines));
                }
                total_h += 10.0 * s; // bottom pad

                ctx.whats_new_max_scroll = (total_h - body_h).max(0.0);
                ctx.whats_new_scroll = ctx.whats_new_scroll.clamp(0.0, ctx.whats_new_max_scroll);

                let mut cy = body_y + 14.0 * s - ctx.whats_new_scroll;
                for (ci, (heading, cat_lines)) in wrapped_cats.iter().enumerate() {
                    if ci > 0 {
                        cy += cat_gap;
                    }
                    // Category heading (bold + mint accent with count in brackets)
                    if cy + 20.0 * s >= body_y && cy - 20.0 * s <= body_y + body_h {
                        draw_text(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 2, FS_HEAD * s, mx + pad, cy + 13.0 * s, heading, MINT, 0.0, body_clip);
                    }
                    cy += 24.0 * s;

                    for lines in cat_lines {
                        let dot_y = cy + 8.5 * s;
                        if dot_y >= body_y && dot_y <= body_y + body_h {
                            fill_rrect(&mut pm, mx + pad + 2.0 * s, dot_y - 2.0 * s, 4.0 * s, 4.0 * s, 2.0 * s, MINT);
                        }
                        for ln in lines {
                            if cy + line_h >= body_y && cy - 4.0 * s <= body_y + body_h {
                                draw_text(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 1, FS_BODY * s, text_x, cy + 12.0 * s, ln, TEXT_PRIMARY, 0.0, body_clip);
                            }
                            cy += line_h;
                        }
                        cy += bullet_gap;
                    }
                }

                // Thin dark modal scrollbar when content overflows
                if ctx.whats_new_max_scroll > 1.0 && body_h > 32.0 * s {
                    let sb_w = 5.0 * s;
                    let sb_x = mx + mw - 10.0 * s;
                    let sb_y = body_y + 8.0 * s;
                    let sb_h = body_h - 16.0 * s;
                    let thumb_h = (sb_h * (body_h / total_h)).max(28.0 * s).min(sb_h);
                    let thumb_y = sb_y + (sb_h - thumb_h) * (ctx.whats_new_scroll / ctx.whats_new_max_scroll);
                    let tc = if ctx.dragging_whats_new_scroll || ctx.hovered == Some(HitId::WhatsNewScrollbar) {
                        (120, 130, 136, 220)
                    } else {
                        (76, 84, 88, 175)
                    };
                    fill_rrect(&mut pm, sb_x, sb_y, sb_w, sb_h, sb_w * 0.5, (255, 255, 255, 16));
                    fill_rrect(&mut pm, sb_x, thumb_y, sb_w, thumb_h, sb_w * 0.5, tc);
                    ctx.hits.push(HitRect { id: HitId::WhatsNewScrollbar, x: sb_x - 4.0 * s, y: sb_y, w: sb_w + 8.0 * s, h: sb_h });
                }
            }
            WhatsNewState::Idle => {
                ctx.whats_new_max_scroll = 0.0;
                ctx.whats_new_scroll = 0.0;
            }
        }

        // Footer divider
        let ftr_y = my + mh - ftr_h;
        fill_rect(&mut pm, mx + 1.0, ftr_y, mw - 2.0, 1.0, CARD_BORDER);

        // Subtle "Open on GitHub" link on left
        let gh_lbl = "Open on GitHub";
        let gh_w = measure_text(&ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, gh_lbl, 0.0) + FS_BODY * s;
        let gh_h = 30.0 * s;
        let gh_x = mx + pad - 6.0 * s;
        let gh_y = ftr_y + (ftr_h - gh_h) * 0.5;
        let (h_gh, _p_gh) = get_hit_anim(ctx, HitId::WhatsNewOpenGitHub);
        let gh_col = lerp_col(TEXT_MUTED, MINT, h_gh);
        draw_text_centered(&mut pm, &ctx.fonts, &mut ctx.glyph_cache, 1, FS_CAPTION * s, gh_x, gh_y, gh_w, gh_h, gh_lbl, gh_col);
        ctx.hits.push(HitRect { id: HitId::WhatsNewOpenGitHub, x: gh_x, y: gh_y, w: gh_w, h: gh_h });

        // Close button on right
        let cb_w = 96.0 * s;
        let cb_h = 34.0 * s;
        let cb_x = mx + mw - pad - cb_w;
        let cb_y = ftr_y + (ftr_h - cb_h) * 0.5;
        let (h_wc, p_wc) = get_hit_anim(ctx, HitId::WhatsNewClose);
        draw_button(&mut pm, &mut ctx.hits, &ctx.fonts, &mut ctx.glyph_cache, h_wc, p_wc, HitId::WhatsNewClose, cb_x, cb_y, cb_w, cb_h, 10.0 * s, "Close", FS_BODY * s, SECONDARY, SECONDARY_HOVER, SECONDARY_PRESS, TEXT_PRIMARY, Some(SECONDARY_BORDER), true);
    }

    // Subtle mint keyboard focus ring (Tab / Shift+Tab navigation)
    if let Some(fid) = ctx.focus_id {
        if let Some(hr) = ctx.hits.iter().rev().find(|h| h.id == fid) {
            stroke_rrect(
                &mut pm,
                hr.x - 1.5 * s,
                hr.y - 1.5 * s,
                hr.w + 3.0 * s,
                hr.h + 3.0 * s,
                10.0 * s,
                1.5,
                (126, 226, 184, 165),
            );
        }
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
    for (i, px) in src.chunks_exact(4).enumerate() {
        let r = px[0] as u32;
        let g = px[1] as u32;
        let b = px[2] as u32;
        let a = px[3] as u32;
        dst[i] = (a << 24) | (r << 16) | (g << 8) | b;
    }
    let mut ps: PAINTSTRUCT = unsafe { std::mem::zeroed() };
    unsafe {
        if !ctx.power_modal_open && !ctx.setup_modal_open && !ctx.whats_new_modal_open {
            let s = ctx.scale;
            if let Some((hx, hy, hsz)) = ctx.about_hero_icon {
                if !ctx.icon_big.is_null() && hy >= CAPTION_H * s - 4.0 && hy + hsz <= h as f32 {
                    DrawIconEx(
                        ctx.hdc_mem as _,
                        hx.round() as i32,
                        hy.round() as i32,
                        ctx.icon_big,
                        hsz.round() as i32,
                        hsz.round() as i32,
                        0,
                        std::ptr::null_mut(),
                        DI_NORMAL,
                    );
                }
            }
        }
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

fn show_toast(hwnd: HWND, ctx: &mut UiCtx, msg: &str) {
    ctx.toast = Some((msg.to_string(), Instant::now(), false));
    ensure_anim_timer(hwnd, ctx);
}

fn show_error_toast(hwnd: HWND, ctx: &mut UiCtx, msg: &str) {
    ctx.toast = Some((msg.to_string(), Instant::now(), true));
    ensure_anim_timer(hwnd, ctx);
}

fn handle_click(hwnd: HWND, ctx: &mut UiCtx, id: HitId) {
    match id {
        HitId::WinMin | HitId::WinMax | HitId::WinClose => {
            // Dispatched outside UI_STATE lock in WM_LBUTTONUP to avoid WM_SIZE mutex deadlock!
        }
        HitId::NavGeneral => {
            ctx.active_page = Page::General;
            ctx.page_scroll = 0.0;
            ctx.toast = None;
            ctx.focus_id = None;
        }
        HitId::NavPermissions => {
            ctx.active_page = Page::Permissions;
            ctx.page_scroll = 0.0;
            ctx.toast = None;
            ctx.focus_id = None;
        }
        HitId::NavAbout => {
            ctx.active_page = Page::About;
            ctx.page_scroll = 0.0;
            ctx.toast = None;
            ctx.focus_id = None;
        }
        HitId::StartStopBridge => {
            ctx.toast = None;
            if ctx.state.server_running.load(Ordering::SeqCst) {
                stop_server(&ctx.state);
            } else if let Err(e) = start_server(ctx.state.clone()) {
                ctx.state.log(format!("Server start failed: {}", e));
                show_error_toast(hwnd, ctx, "Could not start server");
            }
            let now_running = ctx.state.server_running.load(Ordering::SeqCst);
            ctx.plug.set(now_running, is_reduced_motion());
            ensure_anim_timer(hwnd, ctx);
            update_tray_tooltip(hwnd, ctx);
            ctx.state.notify_pill();
        }
        HitId::SetupConnect => {
            ctx.toast = None;
            if !ctx.state.server_running.load(Ordering::SeqCst) {
                if let Err(e) = start_server(ctx.state.clone()) {
                    ctx.state.log(format!("Server start failed: {}", e));
                }
                let now_running = ctx.state.server_running.load(Ordering::SeqCst);
                ctx.plug.set(now_running, is_reduced_motion());
                ensure_anim_timer(hwnd, ctx);
                update_tray_tooltip(hwnd, ctx);
                ctx.state.notify_pill();
            }
        }
        HitId::OpenConfigFolder => {
            if let Some(dir) = crate::config::config_path().parent() {
                let _ = shell_open(&dir.to_string_lossy());
            }
        }
        HitId::DismissConfigWarn => {
            ctx.config_warn_dismissed = true;
        }
        HitId::CopyCodeIcon => {
            let code = ctx.state.pairing_code();
            clipboard_set_text(&code);
            ctx.code_copied_at = Some(Instant::now());
            ensure_anim_timer(hwnd, ctx);
        }
        HitId::ToggleRevealCode => {
            ctx.code_revealed = !ctx.code_revealed;
        }
        HitId::OpenSetupGuide => {
            ctx.setup_modal_open = true;
            ctx.toast = None;
        }
        HitId::SetupModalClose => {
            ctx.setup_modal_open = false;
            ctx.state.mark_setup_seen();
        }
        HitId::SetupGoPermissions => {
            ctx.setup_modal_open = false;
            ctx.state.mark_setup_seen();
            ctx.active_page = Page::Permissions;
            ctx.page_scroll = 0.0;
            ctx.toast = None;
            sync_toggle_targets_from_state(hwnd, ctx);
        }
        HitId::SetupModalBody => {}
        HitId::Regenerate => {
            ctx.state.regenerate_code();
            ctx.code_copied_at = None;
            show_toast(hwnd, ctx, "Code regenerated");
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
            lines.push(String::new());
            lines.push("Fast path:".to_string());
            lines.push("- Use paste (screen.type_fast) for text >20 chars, not type.".to_string());
            lines.push("- Batch reversible steps in screen.actions; never batch shell, delete, overwrite, install, settings, or passwords.".to_string());
            lines.push("- Prefer keyboard shortcuts (Ctrl+T, Ctrl+L, Ctrl+S, Alt+Tab) over clicking menus.".to_string());
            lines.push("- Pass returnFrame:true on action tools instead of a separate screenshot call.".to_string());
            lines.push("- Pass expectTitle or expectProcess on type/click so wrong-window actions fail safely.".to_string());
            clipboard_set_text(&lines.join("\n"));
            ctx.connect_info_copied_at = Some(Instant::now());
            ensure_anim_timer(hwnd, ctx);
            ctx.state.log("Connect info copied to clipboard.");
            if !ctx.setup_modal_open {
                show_toast(hwnd, ctx, "Connect info copied");
            }
        }
        HitId::Perm(key) => {
            let cur = ctx.state.perm(key);
            if key == "power" && !cur {
                ctx.power_modal_open = true;
                ctx.toast = None;
            } else {
                let next = !cur;
                let sp = ctx
                    .toggle_anims
                    .entry(id)
                    .or_insert_with(|| SpringVal::new(if cur { 1.0 } else { 0.0 }, TOGGLE_OMEGA, TOGGLE_ZETA));
                sp.set_target(if next { 1.0 } else { 0.0 }, TOGGLE_OMEGA, TOGGLE_ZETA);
                ensure_anim_timer(hwnd, ctx);
                ctx.toast = None;
                ctx.state.set_perm(key, next);
                update_tray_tooltip(hwnd, ctx);
            }
        }
        HitId::PowerCancel => {
            ctx.power_modal_open = false;
        }
        HitId::PowerTurnOn => {
            ctx.power_modal_open = false;
            ctx.toast = None;
            ctx.toggle_anims
                .entry(HitId::Perm("power"))
                .or_insert_with(|| SpringVal::new(0.0, TOGGLE_OMEGA, TOGGLE_ZETA))
                .set_target(1.0, TOGGLE_OMEGA, TOGGLE_ZETA);
            ensure_anim_timer(hwnd, ctx);
            ctx.state.set_perm("power", true);
        }
        HitId::ChangeFolder => {
            // Handled outside UI_STATE lock in WM_LBUTTONUP so modal picker never blocks repaints.
        }
        HitId::ResetFolder => {
            let def = default_approved_folder();
            {
                let mut cfg = ctx.state.cfg.lock().unwrap();
                cfg.approved_folder = def.clone();
                save_config(&cfg);
            }
            let _ = ctx.state.approved_folder();
            ctx.state.log(format!("Approved folder reset to default: {}", def));
            show_toast(hwnd, ctx, "Reset to default folder");
        }
        HitId::PauseResume => {
            let paused = ctx.state.sharing_paused.load(Ordering::SeqCst);
            let next_paused = !paused;
            ctx.state.set_sharing_paused(next_paused, "dashboard");
            show_toast(hwnd, ctx, if next_paused { "Agent paused" } else { "Agent resumed" });
            update_tray_tooltip(hwnd, ctx);
        }
        HitId::SavePreset => {
            let n = ctx.state.save_permission_preset();
            show_toast(hwnd, ctx, &format!("Preset saved ({} ON, excludes Power)", n));
        }
        HitId::ApplyPreset => {
            if !ctx.state.preset_matches_current() {
                if let Some(n) = ctx.state.apply_permission_preset() {
                    sync_toggle_targets_from_state(hwnd, ctx);
                    show_toast(hwnd, ctx, &format!("Preset applied ({} ON)", n));
                }
            }
        }
        HitId::AllPermsOff => {
            ctx.state.turn_all_perms_off();
            sync_toggle_targets_from_state(hwnd, ctx);
            update_tray_tooltip(hwnd, ctx);
            show_toast(hwnd, ctx, "All permissions turned off");
        }
        HitId::LogCopy => {
            let text = ctx
                .state
                .logs
                .lock()
                .unwrap()
                .iter()
                .rev()
                .cloned()
                .collect::<Vec<_>>()
                .join("\n");
            if !text.is_empty() {
                clipboard_set_text(&text);
                show_toast(hwnd, ctx, "Activity log copied");
            }
        }
        HitId::LogClear => {
            ctx.state.logs.lock().unwrap().clear();
            ctx.log_scroll = 0.0;
            ctx.log_max_scroll = 0.0;
            show_toast(hwnd, ctx, "Activity log cleared");
        }
        HitId::ModeStealth => {
            let mut cfg = ctx.state.cfg.lock().unwrap();
            if cfg.visible_mode {
                cfg.visible_mode = false;
                save_config(&cfg);
                drop(cfg);
                *ctx.state.current_action.lock().unwrap() = None;
                crate::console_view::hide_now();
                ctx.state.log("Switched to Stealth mode");
                ctx.state.notify_pill();
                update_tray_tooltip(hwnd, ctx);
                show_toast(hwnd, ctx, "Switched to Stealth (live)");
            }
        }
        HitId::ModeVisible => {
            let mut cfg = ctx.state.cfg.lock().unwrap();
            if !cfg.visible_mode {
                cfg.visible_mode = true;
                save_config(&cfg);
                drop(cfg);
                ctx.state.log("Switched to Visible mode");
                ctx.state.notify_pill();
                update_tray_tooltip(hwnd, ctx);
                show_toast(hwnd, ctx, "Switched to Visible (live)");
            }
        }
        HitId::Autostart => {
            let cur = ctx.state.cfg.lock().unwrap().autostart_bridge;
            let next = !cur;
            ctx.toggle_anims
                .entry(id)
                .or_insert_with(|| SpringVal::new(if cur { 1.0 } else { 0.0 }, TOGGLE_OMEGA, TOGGLE_ZETA))
                .set_target(if next { 1.0 } else { 0.0 }, TOGGLE_OMEGA, TOGGLE_ZETA);
            ensure_anim_timer(hwnd, ctx);
            {
                let mut cfg = ctx.state.cfg.lock().unwrap();
                cfg.autostart_bridge = next;
                save_config(&cfg);
            }
            let res = ensure_windows_autostart(next);
            ctx.state.log(if res.is_ok() {
                if next {
                    "Start with Windows turned on"
                } else {
                    "Start with Windows turned off"
                }
            } else {
                "Start with Windows could not be changed"
            });
        }
        HitId::ToggleLog => {
            ctx.log_expanded = !ctx.log_expanded;
            if ctx.log_expanded {
                ctx.log_anim.set_target(1.0, PANEL_OPEN_OMEGA, PANEL_OPEN_ZETA);
                ctx.log_scroll = 0.0;
            } else {
                ctx.log_anim.set_target(0.0, PANEL_CLOSE_OMEGA, PANEL_CLOSE_ZETA);
            }
            ensure_anim_timer(hwnd, ctx);
        }
        HitId::ToggleCheckUpdates => {
            let cur = ctx.state.cfg.lock().unwrap().check_updates;
            let next = !cur;
            ctx.toggle_anims
                .entry(id)
                .or_insert_with(|| SpringVal::new(if cur { 1.0 } else { 0.0 }, TOGGLE_OMEGA, TOGGLE_ZETA))
                .set_target(if next { 1.0 } else { 0.0 }, TOGGLE_OMEGA, TOGGLE_ZETA);
            ensure_anim_timer(hwnd, ctx);
            {
                let mut cfg = ctx.state.cfg.lock().unwrap();
                cfg.check_updates = next;
                save_config(&cfg);
            }
            if next {
                updater::check_now_async(ctx.state.clone(), true);
            }
        }
        HitId::CheckUpdatesNow => {
            updater::check_now_async(ctx.state.clone(), false);
        }
        HitId::SeeWhatsNew => {
            ctx.whats_new_modal_open = true;
            ctx.whats_new_scroll = 0.0;
            ctx.toast = None;
            updater::load_whats_new_async(ctx.state.clone());
        }
        HitId::AboutGitHub => {
            let _ = shell_open("https://github.com/sushilbyte7/agenttopc");
        }
        HitId::AboutReportIssue => {
            let _ = shell_open("https://github.com/sushilbyte7/agenttopc/issues");
        }
        HitId::WhatsNewClose | HitId::WhatsNewBackdrop => {
            ctx.whats_new_modal_open = false;
            ctx.dragging_whats_new_scroll = false;
        }
        HitId::WhatsNewOpenGitHub => {
            let url = match ctx.state.whats_new.lock().unwrap().clone() {
                WhatsNewState::Ready(n) => n.html_url,
                _ => ctx
                    .state
                    .available_update
                    .lock()
                    .unwrap()
                    .as_ref()
                    .map(|i| i.html_url.clone())
                    .unwrap_or_else(|| {
                        format!(
                            "https://github.com/sushilbyte7/agenttopc/releases/tag/v{}",
                            VERSION
                        )
                    }),
            };
            let _ = shell_open(&url);
        }
        HitId::WhatsNewScrollbar | HitId::WhatsNewBody => {}
        HitId::DoUpdate => {
            updater::download_and_install_async(ctx.state.clone());
        }
        HitId::EmergencyDisconnect => {
            for k in [
                "files",
                "apps",
                "device",
                "screen_control",
                "screen_sharing",
                "power",
                "shell",
            ] {
                ctx.toggle_anims
                    .entry(HitId::Perm(k))
                    .or_insert_with(|| SpringVal::new(0.0, TOGGLE_OMEGA, TOGGLE_ZETA))
                    .set_target(0.0, TOGGLE_OMEGA, TOGGLE_ZETA);
            }
            ensure_anim_timer(hwnd, ctx);
            ctx.state.emergency_disconnect("dashboard");
            ctx.plug.set(false, is_reduced_motion());
            show_toast(hwnd, ctx, "Disconnected — all permissions off");
            update_tray_tooltip(hwnd, ctx);
        }
        HitId::KillSwitch => quit_completely(hwnd, ctx, "dashboard kill switch"),
        HitId::QuitApp => quit_completely(hwnd, ctx, "about page quit"),
        HitId::LogScrollbar | HitId::PageScrollbar => {}
    }
}

fn quit_completely(hwnd: HWND, ctx: &mut UiCtx, source: &str) {
    stop_anim_timer(hwnd, ctx);
    ctx.state.quitting.store(true, Ordering::SeqCst);
    ctx.state.sharing_paused.store(true, Ordering::SeqCst);
    ctx.state.set_perm("screen_control", false);
    ctx.state.set_perm("screen_sharing", false);
    stop_server(&ctx.state);
    ctx.state.delete_legacy_activity_logs();
    ctx.state
        .log(format!("App closed ({})", source));
    remove_tray_icon(hwnd, ctx);
    unsafe {
        let bh = *ctx.state.border_hwnd.lock().unwrap();
        if bh != 0 {
            DestroyWindow(bh as _);
        }
        let ph = *ctx.state.pill_hwnd.lock().unwrap();
        if ph != 0 {
            DestroyWindow(ph as _);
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
    let running = ctx.state.server_running.load(Ordering::SeqCst);
    nid.hIcon = if running && !ctx.icon_tray_on.is_null() {
        ctx.icon_tray_on
    } else if !ctx.icon_tray_off.is_null() {
        ctx.icon_tray_off
    } else {
        ctx.icon_small
    };
    let tip = wide(&format!(
        "{} — {}",
        APP_NAME,
        if running { "Connected" } else { "Disconnected" }
    ));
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
    let running = ctx.state.server_running.load(Ordering::SeqCst);
    let paused = ctx.state.sharing_paused.load(Ordering::SeqCst);
    let vis = ctx.state.is_visible_mode();
    let status = if !running {
        "Disconnected"
    } else if paused {
        "Paused"
    } else if vis {
        "Connected \u{00B7} Visible"
    } else {
        "Connected \u{00B7} Stealth"
    };
    let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = TRAY_ID;
    nid.uFlags = NIF_TIP | NIF_ICON;
    nid.hIcon = if running && !ctx.icon_tray_on.is_null() {
        ctx.icon_tray_on
    } else if !ctx.icon_tray_off.is_null() {
        ctx.icon_tray_off
    } else {
        ctx.icon_small
    };
    let tip = wide(&format!("{} \u{2014} {}", APP_NAME, status));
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
        let running = ctx.state.server_running.load(Ordering::SeqCst);
        let paused = ctx.state.sharing_paused.load(Ordering::SeqCst);
        let vis = ctx.state.is_visible_mode();
        let status_hdr = if !running {
            format!("{} \u{00B7} Disconnected", APP_NAME)
        } else if paused {
            format!("{} \u{00B7} Paused", APP_NAME)
        } else if vis {
            format!("{} \u{00B7} Connected (Visible)", APP_NAME)
        } else {
            format!("{} \u{00B7} Connected (Stealth)", APP_NAME)
        };
        let hdr_txt = wide(&status_hdr);
        let open_txt = wide("Open Dashboard");
        let pause_txt = wide(if paused {
            "Resume Agent"
        } else {
            "Pause Agent"
        });
        let mode_txt = wide(if vis {
            "Switch to Stealth"
        } else {
            "Switch to Visible"
        });
        let quit_txt = wide("Quit Completely");

        AppendMenuW(menu, MF_STRING | 0x0001 /* MF_GRAYED */, IDM_STATUS, hdr_txt.as_ptr());
        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
        AppendMenuW(menu, MF_STRING, IDM_OPEN, open_txt.as_ptr());
        AppendMenuW(menu, MF_STRING, IDM_PAUSE, pause_txt.as_ptr());
        AppendMenuW(menu, MF_STRING, IDM_MODE, mode_txt.as_ptr());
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
                ctx.state.set_sharing_paused(!p, "tray");
                update_tray_tooltip(hwnd, ctx);
            }
            IDM_MODE => {
                let next_vis = {
                    let mut cfg = ctx.state.cfg.lock().unwrap();
                    cfg.visible_mode = !cfg.visible_mode;
                    save_config(&cfg);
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
                ctx.state.notify_pill();
                update_tray_tooltip(hwnd, ctx);
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
            IDM_QUIT => quit_completely(hwnd, ctx, "tray"),
            _ => {}
        }
    }
}

fn sync_toggle_targets_from_state(hwnd: HWND, ctx: &mut UiCtx) {
    let mut changed = false;
    for key in [
        "screen_sharing",
        "screen_control",
        "files",
        "apps",
        "device",
        "shell",
        "power",
    ] {
        let target = if ctx.state.perm(key) { 1.0 } else { 0.0 };
        let sp = ctx
            .toggle_anims
            .entry(HitId::Perm(key))
            .or_insert_with(|| SpringVal::new(target, TOGGLE_OMEGA, TOGGLE_ZETA));
        if (sp.target - target).abs() > 0.01 {
            sp.set_target(target, TOGGLE_OMEGA, TOGGLE_ZETA);
            changed = true;
        }
    }
    let (auto, cu) = {
        let cfg = ctx.state.cfg.lock().unwrap();
        (cfg.autostart_bridge, cfg.check_updates)
    };
    for (id, on) in [(HitId::Autostart, auto), (HitId::ToggleCheckUpdates, cu)] {
        let target = if on { 1.0 } else { 0.0 };
        let sp = ctx
            .toggle_anims
            .entry(id)
            .or_insert_with(|| SpringVal::new(target, TOGGLE_OMEGA, TOGGLE_ZETA));
        if (sp.target - target).abs() > 0.01 {
            sp.set_target(target, TOGGLE_OMEGA, TOGGLE_ZETA);
            changed = true;
        }
    }
    let running = ctx.state.server_running.load(Ordering::SeqCst);
    if !ctx.plug.held && ctx.plug.goal != running {
        ctx.plug.set(running, is_reduced_motion());
        changed = true;
    }
    if changed {
        ensure_anim_timer(hwnd, ctx);
    }
}

unsafe extern "system" fn wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        0x0085 /* WM_NCPAINT */ => 0,
        0x0086 /* WM_NCACTIVATE */ => 1, // prevent DefWindowProcW from painting classic white frame on focus loss
        WM_NCCALCSIZE => {
            if wparam != 0 && IsZoomed(hwnd) != 0 {
                // Clamp maximized frameless window strictly to work area (no taskbar overlap / edge clipping!)
                #[repr(C)]
                struct NcCalcSizeParams {
                    rgrc: [RECT; 3],
                    lppos: *mut core::ffi::c_void,
                }
                let params = lparam as *mut NcCalcSizeParams;
                if !params.is_null() {
                    let (wl, wt, wr, wb) = work_area();
                    (*params).rgrc[0].left = wl;
                    (*params).rgrc[0].top = wt;
                    (*params).rgrc[0].right = wr;
                    (*params).rgrc[0].bottom = wb;
                }
            }
            0
        }
        WM_NCHITTEST => {
            let sx = (lparam & 0xFFFF) as i16 as i32;
            let sy = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            let mut wr: RECT = std::mem::zeroed();
            GetWindowRect(hwnd, &mut wr);
            let x = (sx - wr.left) as f32;
            let y = (sy - wr.top) as f32;
            let w = (wr.right - wr.left) as f32;
            let h = (wr.bottom - wr.top) as f32;
            let s = effective_scale(hwnd);

            if IsZoomed(hwnd) == 0 {
                let b = 6.0 * s;
                let left = x < b;
                let right = x >= w - b;
                let top = y < b;
                let bottom = y >= h - b;
                if top && left {
                    return HTTOPLEFT as LRESULT;
                }
                if top && right {
                    return HTTOPRIGHT as LRESULT;
                }
                if bottom && left {
                    return HTBOTTOMLEFT as LRESULT;
                }
                if bottom && right {
                    return HTBOTTOMRIGHT as LRESULT;
                }
                if left {
                    return HTLEFT as LRESULT;
                }
                if right {
                    return HTRIGHT as LRESULT;
                }
                if top {
                    return HTTOP as LRESULT;
                }
                if bottom {
                    return HTBOTTOM as LRESULT;
                }
            }
            // Top caption drag strip (excluding right-side window buttons)
            let cap_h = CAPTION_H * s;
            let win_btns_w = 42.0 * 3.0 * s;
            if y < cap_h && x >= SIDEBAR_W * s && x < w - win_btns_w {
                return HTCAPTION as LRESULT;
            }
            if y < cap_h && x < SIDEBAR_W * s {
                return HTCAPTION as LRESULT;
            }
            HTCLIENT as LRESULT
        }
        WM_GETMINMAXINFO => {
            #[repr(C)]
            struct MinMaxInfo {
                reserved: POINT,
                max_size: POINT,
                max_pos: POINT,
                min_track: POINT,
                max_track: POINT,
            }
            let s = effective_scale(hwnd);
            let (wl, wt, wr, wb) = work_area();
            let mmi = lparam as *mut MinMaxInfo;
            if !mmi.is_null() {
                (*mmi).min_track.x = (MIN_WIN_W * s).round() as i32;
                (*mmi).min_track.y = (MIN_WIN_H * s).round() as i32;
                (*mmi).max_size.x = wr - wl;
                (*mmi).max_size.y = wb - wt;
                (*mmi).max_pos.x = wl;
                (*mmi).max_pos.y = wt;
            }
            0
        }
        WM_SIZE => {
            if let Some(m) = UI_STATE.get() {
                if let Ok(mut g) = m.lock() {
                    if let Some(ctx) = g.as_mut() {
                        let mut rc: RECT = std::mem::zeroed();
                        GetClientRect(hwnd, &mut rc);
                        ctx.win_w = (rc.right - rc.left).max(1);
                        ctx.win_h = (rc.bottom - rc.top).max(1);
                        ctx.scale = effective_scale(hwnd);
                    }
                }
            }
            InvalidateRect(hwnd, std::ptr::null(), 0);
            0
        }
        WM_TIMER => {
            if wparam == ANIM_TIMER_ID {
                let mut need_repaint = false;
                if let Some(m) = UI_STATE.get() {
                    if let Ok(mut g) = m.lock() {
                        if let Some(ctx) = g.as_mut() {
                            let now = Instant::now();
                            let dt = now
                                .duration_since(ctx.last_anim_tick)
                                .as_secs_f32()
                                .clamp(0.001, 0.05);
                            ctx.last_anim_tick = now;
                            let mut active = false;

                            for a in ctx.hit_anims.values_mut() {
                                if !a.is_settled() {
                                    a.step(dt);
                                    need_repaint = true;
                                    if !a.is_settled() {
                                        active = true;
                                    }
                                }
                            }
                            for sp in ctx.toggle_anims.values_mut() {
                                if !sp.is_settled() {
                                    sp.step(dt);
                                    need_repaint = true;
                                    if !sp.is_settled() {
                                        active = true;
                                    }
                                }
                            }
                            if !ctx.log_anim.is_settled() {
                                ctx.log_anim.step(dt);
                                need_repaint = true;
                                if !ctx.log_anim.is_settled() {
                                    active = true;
                                }
                            }
                            if !ctx.plug.is_settled() {
                                ctx.plug.step(dt, is_reduced_motion());
                                need_repaint = true;
                                if !ctx.plug.is_settled() {
                                    active = true;
                                }
                            }
                            if let Some(t) = ctx.hover_since {
                                if t.elapsed().as_secs_f32() < 0.12 {
                                    active = true;
                                } else if matches!(
                                    ctx.hovered,
                                    Some(HitId::CopyCodeIcon | HitId::ToggleRevealCode)
                                ) {
                                    need_repaint = true;
                                }
                            }
                            if let Some(t) = ctx.code_copied_at {
                                if t.elapsed().as_secs_f32() >= 1.8 {
                                    ctx.code_copied_at = None;
                                    need_repaint = true;
                                } else {
                                    active = true;
                                }
                            }
                            if let Some(t) = ctx.connect_info_copied_at {
                                if t.elapsed().as_secs_f32() >= 2.2 {
                                    ctx.connect_info_copied_at = None;
                                    need_repaint = true;
                                } else {
                                    active = true;
                                }
                            }
                            if let Some((_, at, _)) = &ctx.toast {
                                let el = at.elapsed().as_secs_f32();
                                if el >= 2.4 {
                                    ctx.toast = None;
                                    need_repaint = true;
                                } else {
                                    if el < 0.22 || el > 2.18 {
                                        need_repaint = true;
                                    }
                                    active = true;
                                }
                            }
                            if !active {
                                stop_anim_timer(hwnd, ctx);
                            }
                        }
                    }
                }
                if need_repaint {
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                }
            } else if wparam == LOG_FLUSH_TIMER_ID {
                let mut need_repaint = false;
                if let Some(m) = UI_STATE.get() {
                    if let Ok(mut g) = m.lock() {
                        if let Some(ctx) = g.as_mut() {
                            KillTimer(hwnd, LOG_FLUSH_TIMER_ID);
                            ctx.log_timer_active = false;
                            let dirty = ctx.state.log_dirty.swap(false, Ordering::AcqRel);
                            if dirty && ctx.active_page == Page::General {
                                need_repaint = true;
                            }
                        }
                    }
                }
                if need_repaint {
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                }
            }
            0
        }
        WM_APP_LOG_FLUSH => {
            if let Some(m) = UI_STATE.get() {
                if let Ok(mut g) = m.lock() {
                    if let Some(ctx) = g.as_mut() {
                        if !ctx.log_timer_active && ctx.active_page == Page::General {
                            SetTimer(hwnd, LOG_FLUSH_TIMER_ID, LOG_FLUSH_MS, None);
                            ctx.log_timer_active = true;
                        }
                    }
                }
            }
            0
        }
        WM_APP_REFRESH => {
            if let Some(m) = UI_STATE.get() {
                if let Ok(mut g) = m.lock() {
                    if let Some(ctx) = g.as_mut() {
                        sync_toggle_targets_from_state(hwnd, ctx);
                        update_tray_tooltip(hwnd, ctx);
                    }
                }
            }
            InvalidateRect(hwnd, std::ptr::null(), 0);
            0
        }
        WM_APP_SHOW_UPDATE => {
            if let Some(m) = UI_STATE.get() {
                if let Ok(mut g) = m.lock() {
                    if let Some(ctx) = g.as_mut() {
                        ctx.active_page = Page::About;
                        ctx.page_scroll = 0.0;
                        ctx.toast = None;
                        sync_toggle_targets_from_state(hwnd, ctx);
                        update_tray_tooltip(hwnd, ctx);
                    }
                }
            }
            ShowWindow(hwnd, SW_SHOW);
            ShowWindow(hwnd, SW_RESTORE);
            SetForegroundWindow(hwnd);
            InvalidateRect(hwnd, std::ptr::null(), 0);
            0
        }
        0x0218 /* WM_POWERBROADCAST */ => {
            // Refresh Local/Tailscale IPs promptly after wake from sleep/hibernate
            if wparam == 0x0012 || wparam == 0x0007 {
                if let Some(m) = UI_STATE.get() {
                    if let Ok(g) = m.lock() {
                        if let Some(ctx) = g.as_ref() {
                            let st = ctx.state.clone();
                            std::thread::spawn(move || {
                                let fresh = crate::win32::local_ips();
                                let mut cur = st.cached_ips.lock().unwrap();
                                if *cur != fresh {
                                    *cur = fresh;
                                    drop(cur);
                                    st.notify_ui(WM_APP_REFRESH);
                                }
                            });
                        }
                    }
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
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
        WM_KEYDOWN => {
            if let Some(m) = UI_STATE.get() {
                if let Ok(mut g) = m.lock() {
                    if let Some(ctx) = g.as_mut() {
                        match wparam {
                            0x1B /* Escape */ => {
                                // Remote Power Escape ALWAYS cancels, never confirms.
                                if ctx.power_modal_open {
                                    ctx.power_modal_open = false;
                                    ctx.focus_id = None;
                                    InvalidateRect(hwnd, std::ptr::null(), 0);
                                } else if ctx.setup_modal_open {
                                    ctx.setup_modal_open = false;
                                    ctx.focus_id = None;
                                    ctx.state.mark_setup_seen();
                                    InvalidateRect(hwnd, std::ptr::null(), 0);
                                } else if ctx.whats_new_modal_open {
                                    ctx.whats_new_modal_open = false;
                                    ctx.focus_id = None;
                                    ctx.dragging_whats_new_scroll = false;
                                    InvalidateRect(hwnd, std::ptr::null(), 0);
                                } else if ctx.focus_id.is_some() {
                                    ctx.focus_id = None;
                                    InvalidateRect(hwnd, std::ptr::null(), 0);
                                }
                            }
                            0x09 /* Tab */ => {
                                extern "system" {
                                    fn GetKeyState(vk: i32) -> i16;
                                }
                                let shift = (GetKeyState(0x10) as u16 & 0x8000) != 0;
                                let mut ids: Vec<HitId> = Vec::new();
                                for h in &ctx.hits {
                                    if matches!(
                                        h.id,
                                        HitId::SetupModalBody
                                            | HitId::WhatsNewBody
                                            | HitId::WhatsNewBackdrop
                                            | HitId::LogScrollbar
                                            | HitId::PageScrollbar
                                            | HitId::WhatsNewScrollbar
                                            | HitId::WinMin
                                            | HitId::WinMax
                                            | HitId::WinClose
                                    ) {
                                        continue;
                                    }
                                    if !ids.contains(&h.id) {
                                        ids.push(h.id);
                                    }
                                }
                                if !ids.is_empty() {
                                    let next_idx = match ctx.focus_id.and_then(|f| ids.iter().position(|x| *x == f)) {
                                        Some(i) if shift => (i + ids.len() - 1) % ids.len(),
                                        Some(i) => (i + 1) % ids.len(),
                                        None if shift => ids.len() - 1,
                                        None => 0,
                                    };
                                    ctx.focus_id = Some(ids[next_idx]);
                                    InvalidateRect(hwnd, std::ptr::null(), 0);
                                }
                            }
                            0x0D /* Enter */ | 0x20 /* Space */ => {
                                if let Some(fid) = ctx.focus_id {
                                    handle_click(hwnd, ctx, fid);
                                    InvalidateRect(hwnd, std::ptr::null(), 0);
                                }
                            }
                            _ => {}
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
                        if ctx.dragging_whats_new_scroll && ctx.whats_new_max_scroll > 0.0 {
                            let dy = y - ctx.whats_new_drag_start_y;
                            let ratio = dy / ctx.whats_new_rect.3.max(1.0);
                            ctx.whats_new_scroll = (ctx.whats_new_drag_start_val
                                + ratio * ctx.whats_new_max_scroll)
                                .clamp(0.0, ctx.whats_new_max_scroll);
                            need_repaint = true;
                        } else if ctx.dragging_log_scroll && ctx.log_max_scroll > 0.0 && ctx.log_expanded {
                            let dy = y - ctx.log_drag_start_y;
                            let ratio = dy / ctx.log_rect.3.max(1.0);
                            ctx.log_scroll = (ctx.log_drag_start_val + ratio * ctx.log_max_scroll)
                                .clamp(0.0, ctx.log_max_scroll);
                            need_repaint = true;
                        } else if ctx.dragging_page_scroll && ctx.page_max_scroll > 0.0 {
                            let dy = y - ctx.page_scroll_drag_start_y;
                            let ratio = dy / (ctx.win_h as f32 - CAPTION_H * ctx.scale).max(1.0);
                            ctx.page_scroll = (ctx.page_scroll_drag_start_val
                                + ratio * ctx.page_max_scroll)
                                .clamp(0.0, ctx.page_max_scroll);
                            need_repaint = true;
                        } else if ctx.plug.held {
                            let svg_k = (46.0 * ctx.scale) / 64.0;
                            let px_per_51 = 51.0 * svg_k;
                            ctx.plug.pointer_move(x, px_per_51, is_reduced_motion());
                            ensure_anim_timer(hwnd, ctx);
                            need_repaint = true;
                        } else {
                            let h = find_hit(&ctx.hits, x, y);
                            if h != ctx.hovered {
                                let p = ctx.pressed;
                                update_hover_press_springs(hwnd, ctx, h, p);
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
                        ctx.focus_id = None;
                        let h = find_hit(&ctx.hits, x, y);
                        if h == Some(HitId::WhatsNewScrollbar) {
                            ctx.dragging_whats_new_scroll = true;
                            ctx.whats_new_drag_start_y = y;
                            ctx.whats_new_drag_start_val = ctx.whats_new_scroll;
                        } else if h == Some(HitId::LogScrollbar) {
                            ctx.dragging_log_scroll = true;
                            ctx.log_drag_start_y = y;
                            ctx.log_drag_start_val = ctx.log_scroll;
                        } else if h == Some(HitId::PageScrollbar) {
                            ctx.dragging_page_scroll = true;
                            ctx.page_scroll_drag_start_y = y;
                            ctx.page_scroll_drag_start_val = ctx.page_scroll;
                        } else if h == Some(HitId::StartStopBridge) {
                            ctx.plug.pointer_down(x, is_reduced_motion());
                            ensure_anim_timer(hwnd, ctx);
                        }
                        let hv = ctx.hovered;
                        update_hover_press_springs(hwnd, ctx, hv, h);
                    }
                }
            }
            InvalidateRect(hwnd, std::ptr::null(), 0);
            0
        }
        WM_LBUTTONUP => {
            let x = (lparam & 0xFFFF) as i16 as f32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as f32;
            let mut post_action: Option<HitId> = None;
            if let Some(m) = UI_STATE.get() {
                if let Ok(mut g) = m.lock() {
                    if let Some(ctx) = g.as_mut() {
                        ctx.dragging_log_scroll = false;
                        ctx.dragging_page_scroll = false;
                        ctx.dragging_whats_new_scroll = false;
                        let was = ctx.pressed;
                        let now_hit = find_hit(&ctx.hits, x, y);
                        update_hover_press_springs(hwnd, ctx, now_hit, None);
                        if ctx.plug.held {
                            let drag_went = ctx.plug.drag_went;
                            if let Some(target_on) = ctx.plug.pointer_up() {
                                if drag_went || now_hit == Some(HitId::StartStopBridge) {
                                    let cur = ctx.state.server_running.load(Ordering::SeqCst);
                                    if target_on != cur {
                                        ctx.toast = None;
                                        if target_on {
                                            if let Err(e) = start_server(ctx.state.clone()) {
                                                ctx.state.log(format!("Server start failed: {}", e));
                                            }
                                        } else {
                                            stop_server(&ctx.state);
                                        }
                                        ctx.state.notify_pill();
                                        update_tray_tooltip(hwnd, ctx);
                                    }
                                }
                                let actual = ctx.state.server_running.load(Ordering::SeqCst);
                                ctx.plug.set(actual, is_reduced_motion());
                                ensure_anim_timer(hwnd, ctx);
                            }
                        } else if let Some(id) = was {
                            if now_hit == Some(id) {
                                match id {
                                    HitId::WinMin
                                    | HitId::WinMax
                                    | HitId::WinClose
                                    | HitId::ChangeFolder => {
                                        if id == HitId::WinClose {
                                            stop_anim_timer(hwnd, ctx);
                                        }
                                        post_action = Some(id);
                                    }
                                    _ => handle_click(hwnd, ctx, id),
                                }
                            }
                        }
                    }
                }
            }
            // Execute window-state transitions & modal pickers AFTER releasing UI_STATE lock!
            match post_action {
                Some(HitId::WinMin) => {
                    ShowWindow(hwnd, SW_MINIMIZE);
                }
                Some(HitId::WinMax) => {
                    if IsZoomed(hwnd) != 0 {
                        ShowWindow(hwnd, SW_RESTORE);
                    } else {
                        ShowWindow(hwnd, SW_MAXIMIZE);
                    }
                }
                Some(HitId::WinClose) => {
                    ShowWindow(hwnd, SW_HIDE);
                    trim_working_set();
                }
                Some(HitId::ChangeFolder) => {
                    if let Some(chosen) =
                        pick_folder(hwnd as isize, "Choose approved folder for File Access")
                    {
                        if let Some(m) = UI_STATE.get() {
                            if let Ok(mut g) = m.lock() {
                                if let Some(ctx) = g.as_mut() {
                                    {
                                        let mut cfg = ctx.state.cfg.lock().unwrap();
                                        cfg.approved_folder = chosen.clone();
                                        save_config(&cfg);
                                    }
                                    let _ = ctx.state.approved_folder();
                                    ctx.state.log(format!("Approved folder changed to: {}", chosen));
                                    show_toast(hwnd, ctx, "Folder updated");
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
            InvalidateRect(hwnd, std::ptr::null(), 0);
            0
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam >> 16) & 0xFFFF) as i16 as f32;
            let mut pt = POINT { x: 0, y: 0 };
            GetCursorPos(&mut pt);
            let mut wr: RECT = std::mem::zeroed();
            GetWindowRect(hwnd, &mut wr);
            let cx = (pt.x - wr.left) as f32;
            let cy = (pt.y - wr.top) as f32;
            if let Some(m) = UI_STATE.get() {
                if let Ok(mut g) = m.lock() {
                    if let Some(ctx) = g.as_mut() {
                        let step = (-delta / 120.0) * 48.0 * ctx.scale;
                        let (lx, ly, lw, lh) = ctx.log_rect;
                        let over_log = ctx.active_page == Page::General
                            && ctx.log_expanded
                            && cx >= lx
                            && cx <= lx + lw
                            && cy >= ly
                            && cy <= ly + lh;
                        if ctx.whats_new_modal_open {
                            if ctx.whats_new_max_scroll > 0.0 {
                                ctx.whats_new_scroll = (ctx.whats_new_scroll + step)
                                    .clamp(0.0, ctx.whats_new_max_scroll);
                            }
                        } else if over_log && ctx.log_max_scroll > 0.0 {
                            ctx.log_scroll = (ctx.log_scroll + step).clamp(0.0, ctx.log_max_scroll);
                        } else if ctx.page_max_scroll > 0.0 {
                            ctx.page_scroll =
                                (ctx.page_scroll + step).clamp(0.0, ctx.page_max_scroll);
                        }
                    }
                }
            }
            InvalidateRect(hwnd, std::ptr::null(), 0);
            0
        }
        WM_TRAY_ICON => {
            let ev = (lparam & 0xFFFF) as u32;
            match ev {
                WM_LBUTTONUP | WM_LBUTTONDBLCLK => {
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
            ShowWindow(hwnd, SW_HIDE);
            if let Some(m) = UI_STATE.get() {
                if let Ok(mut g) = m.lock() {
                    if let Some(ctx) = g.as_mut() {
                        stop_anim_timer(hwnd, ctx);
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
                        stop_anim_timer(hwnd, ctx);
                        remove_tray_icon(hwnd, ctx);
                        if !ctx.hbm.is_null() {
                            DeleteObject(ctx.hbm as _);
                            ctx.hbm = std::ptr::null_mut();
                        }
                        if !ctx.hdc_mem.is_null() {
                            DeleteDC(ctx.hdc_mem as _);
                            ctx.hdc_mem = std::ptr::null_mut();
                        }
                        for ic in [ctx.icon_big, ctx.icon_small] {
                            if !ic.is_null() {
                                DestroyIcon(ic);
                            }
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

pub fn create_dashboard_window(state: Arc<AppState>) -> HWND {
    let font_opts = FontSettings {
        scale: 20.0,
        ..FontSettings::default()
    };
    let fonts = Fonts {
        display: Font::from_bytes(FONT_DISPLAY_BYTES, font_opts)
            .expect("bundled SpaceGrotesk font"),
        body: Font::from_bytes(FONT_BODY_BYTES, font_opts).expect("bundled Inter font"),
        body_bold: Font::from_bytes(FONT_BODY_BOLD_BYTES, font_opts)
            .expect("bundled Inter-Bold font"),
    };
    let icon_big = load_icon_from_ico_bytes(ICON_ICO_BYTES, 48);
    let icon_small = load_icon_from_ico_bytes(ICON_ICO_BYTES, 16);
    let icon_tray_on = create_tray_state_icon(true);
    let icon_tray_off = create_tray_state_icon(false);

    let (wl, wt, wr, wb) = work_area();
    let wa_w = wr - wl;
    let wa_h = wb - wt;
    extern "system" {
        fn GetDpiForSystem() -> u32;
    }
    let sys_dpi = unsafe { GetDpiForSystem() };
    let init_scale = if sys_dpi > 0 {
        (sys_dpi as f32 / 96.0).clamp(1.0, 2.5)
    } else {
        1.0
    };
    let init_w = ((BASE_CLIENT_W * init_scale).round() as i32).min((wa_w - 40).max(400));
    let init_h = ((BASE_CLIENT_H * init_scale).round() as i32).min((wa_h - 40).max(320));

    let mut toggle_anims = HashMap::new();
    for key in [
        "screen_sharing",
        "screen_control",
        "files",
        "apps",
        "device",
        "shell",
        "power",
    ] {
        let on = state.perm(key);
        toggle_anims.insert(
            HitId::Perm(key),
            SpringVal::new(if on { 1.0 } else { 0.0 }, TOGGLE_OMEGA, TOGGLE_ZETA),
        );
    }
    let (auto, cu) = {
        let cfg = state.cfg.lock().unwrap();
        (cfg.autostart_bridge, cfg.check_updates)
    };
    toggle_anims.insert(
        HitId::Autostart,
        SpringVal::new(if auto { 1.0 } else { 0.0 }, TOGGLE_OMEGA, TOGGLE_ZETA),
    );
    toggle_anims.insert(
        HitId::ToggleCheckUpdates,
        SpringVal::new(if cu { 1.0 } else { 0.0 }, TOGGLE_OMEGA, TOGGLE_ZETA),
    );

    let _ = UI_STATE.set(std::sync::Mutex::new(Some(UiCtx {
        state: state.clone(),
        fonts,
        glyph_cache: HashMap::new(),
        hits: Vec::new(),
        hit_anims: HashMap::new(),
        toggle_anims,
        hovered: None,
        hover_since: None,
        pressed: None,
        focus_id: None,
        scale: 1.0,
        win_w: init_w,
        win_h: init_h,
        active_page: Page::General,
        code_revealed: false, // Masked ****** by default
        code_copied_at: None,
        connect_info_copied_at: None,
        about_hero_icon: None,
        plug: PlugConnectAnim::new(state.server_running.load(Ordering::SeqCst)),
        page_scroll: 0.0,
        page_max_scroll: 0.0,
        dragging_page_scroll: false,
        page_scroll_drag_start_y: 0.0,
        page_scroll_drag_start_val: 0.0,
        log_expanded: false, // Collapsed by default
        log_anim: SpringVal::new(0.0, PANEL_CLOSE_OMEGA, PANEL_CLOSE_ZETA),
        log_scroll: 0.0,
        log_max_scroll: 0.0,
        log_rect: (0.0, 0.0, 0.0, 0.0),
        dragging_log_scroll: false,
        log_drag_start_y: 0.0,
        log_drag_start_val: 0.0,
        power_modal_open: false,
        setup_modal_open: !state.cfg.lock().unwrap().setup_seen,
        whats_new_modal_open: false,
        config_warn_dismissed: false,
        whats_new_scroll: 0.0,
        whats_new_max_scroll: 0.0,
        whats_new_rect: (0.0, 0.0, 0.0, 0.0),
        dragging_whats_new_scroll: false,
        whats_new_drag_start_y: 0.0,
        whats_new_drag_start_val: 0.0,
        toast: None,
        timer_active: false,
        log_timer_active: false,
        last_anim_tick: Instant::now(),
        icon_big,
        icon_small,
        icon_tray_on,
        icon_tray_off,
        tray_added: false,
        hdc_mem: std::ptr::null_mut(),
        hbm: std::ptr::null_mut(),
        bits: std::ptr::null_mut(),
        surf_w: 0,
        surf_h: 0,
    })));

    let class_name = wide("AgentToPCRustDashboard");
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
        // Window title set for taskbar/Alt-Tab only — visually frameless so app name appears ONCE in sidebar!
        let title = wide(APP_NAME);
        let hwnd = CreateWindowExW(
            WS_EX_APPWINDOW,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_POPUP | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_SYSMENU,
            wl + 40,
            wt + 40,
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
                    hwnd,
                    WM_SETICON,
                    1,
                    icon_big as isize,
                );
            }
            if !icon_small.is_null() {
                windows_sys::Win32::UI::WindowsAndMessaging::SendMessageW(
                    hwnd,
                    WM_SETICON,
                    0,
                    icon_small as isize,
                );
            }
            enable_glass_blur(hwnd);
            let scale = effective_scale(hwnd);

            let target_w = ((BASE_CLIENT_W * scale).round() as i32).min(wa_w - 24);
            let target_h = ((BASE_CLIENT_H * scale).round() as i32).min(wa_h - 24);
            let tx = wl + ((wa_w - target_w) / 2).max(0);
            let ty = wt + ((wa_h - target_h) / 2).max(0);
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
            if !state.started_hidden.load(Ordering::SeqCst) {
                ShowWindow(hwnd, SW_SHOW);
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
        }
        hwnd
    }
}
