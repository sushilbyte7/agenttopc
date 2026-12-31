//! Reusable non-stealing dark monospace viewer window for Visible mode `shell.exec`.
//! Runs on its own dedicated UI thread (lazy-started on first Visible command).
//! Never steals keyboard focus (`SW_SHOWNOACTIVATE`), never stacks windows, safely hides
//! on close (`×`), and auto-hides 2 seconds after the last command finishes unless focused.

use crate::config::save_config;
use crate::state::AppState;
use crate::win32::wide;
use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::atomic::{AtomicI32, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, EndPaint,
    InvalidateRect, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBRUSH,
    HDC, HFONT, PAINTSTRUCT, SRCCOPY,
};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, LoadLibraryW};
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetClientRect, GetForegroundWindow,
    GetMessageW, GetWindowRect, IsIconic, IsWindowVisible, KillTimer, LoadCursorW, MoveWindow,
    PostMessageW, RegisterClassW, SendMessageW, SetTimer, SetWindowPos, ShowWindow,
    SystemParametersInfoW, TranslateMessage, HWND_TOPMOST, IDC_ARROW, MSG, SPI_GETWORKAREA,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SW_HIDE,
    SW_SHOWNOACTIVATE, WM_ACTIVATE, WM_CLOSE, WM_DESTROY, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_SETFONT, WM_SETICON, WM_SIZE, WM_TIMER, WNDCLASSW,
    WS_CHILD, WS_EX_TOPMOST, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
};

static ICON_ICO_BYTES: &[u8] = include_bytes!("../assets/icon.ico");

const WM_APP_CONSOLE_FLUSH: u32 = 0x8000 + 70;
const WM_APP_CONSOLE_HIDE: u32 = 0x8000 + 71;
const WM_EXITSIZEMOVE: u32 = 0x0232;
const WM_CTLCOLORSTATIC: u32 = 0x0138;
const WM_CTLCOLOREDIT: u32 = 0x0133;
const WM_ERASEBKGND: u32 = 0x0014;
const TIMER_HIDE_ID: usize = 1;
const TIMER_TICK_ID: usize = 2;
const HIDE_DELAY_MS: u32 = 2000;
const TICK_INTERVAL_MS: u32 = 33;
const MAX_BUF_BYTES: usize = 200 * 1024;
const ICON_SMALL: WPARAM = 0;
const ICON_BIG: WPARAM = 1;

// Edit / RichEdit styles & messages
const ES_MULTILINE: u32 = 0x0004;
const ES_AUTOVSCROLL: u32 = 0x0040;
const ES_READONLY: u32 = 0x0800;
const EM_SETSEL: u32 = 0x00B1;
const EM_REPLACESEL: u32 = 0x00C2;
const EM_SCROLLCARET: u32 = 0x00B7;
const EM_SETLIMITTEXT: u32 = 0x00C5;
const EM_SETMARGINS: u32 = 0x00D3;
const EM_GETLINECOUNT: u32 = 0x00BA;
const EM_GETFIRSTVISIBLELINE: u32 = 0x00CE;
const EM_LINESCROLL: u32 = 0x00B6;
const EM_GETTEXTLENGTH: u32 = 0x000E;
const WM_GETTEXT: u32 = 0x000D;
const WM_SETFOCUS: u32 = 0x0007;
const WM_KEYUP: u32 = 0x0101;
const WM_KEYDOWN: u32 = 0x0100;
const GWLP_WNDPROC: i32 = -4;
const GWL_EXSTYLE: i32 = -20;
const EM_EXSETSEL: u32 = 0x0437;
const EM_SETBKGNDCOLOR: u32 = 0x0443;
const EM_SETCHARFORMAT: u32 = 0x0444;
const EM_GETSCROLLPOS: u32 = 0x04DD;
const EM_SETSCROLLPOS: u32 = 0x04DE;
const EC_LEFTMARGIN: usize = 0x0001;
const EC_RIGHTMARGIN: usize = 0x0002;
const SCF_SELECTION: WPARAM = 0x0001;
const CFM_COLOR: u32 = 0x4000_0000;

// Dark theme colors (Win32 COLORREF 0x00BBGGRR)
const BG_COLORREF: COLORREF = 0x000C_0B0B; // #0b0b0c
const DIV_COLORREF: COLORREF = 0x0032_2D28; // #282d32 subtle command divider
const TS_COLORREF: COLORREF = 0x009E_948B; // #8b949e muted timestamp
const CMD_COLORREF: COLORREF = 0x00FF_FFFF; // #ffffff crisp command
const OUT_COLORREF: COLORREF = 0x00E7_E4E4; // #e4e4e7 stdout
const ERR_COLORREF: COLORREF = 0x007B_7BFF; // #ff7b7b soft red stderr / error / timeout
const OK_COLORREF: COLORREF = 0x00B8_E27E; // #7ee2b8 mint [exit 0]

// Status strip colors (RGBA for tiny_skia)
const BAR_BG: (u8, u8, u8, u8) = (17, 19, 22, 255); // #111316
const BAR_HAIRLINE: (u8, u8, u8, u8) = (255, 255, 255, 24);
const MINT_RGBA: (u8, u8, u8, u8) = (126, 226, 184, 255);
const GREY_RGBA: (u8, u8, u8, u8) = (154, 160, 164, 255);
const TEXT_MUTED_RGBA: (u8, u8, u8, u8) = (163, 173, 177, 255);
const SB_BG_RGBA: (u8, u8, u8, u8) = (11, 11, 12, 255);
const SB_TRACK_RGBA: (u8, u8, u8, u8) = (23, 25, 30, 255);
const SB_THUMB_RGBA: (u8, u8, u8, u8) = (56, 62, 68, 255);
const SB_THUMB_HOT_RGBA: (u8, u8, u8, u8) = (88, 96, 104, 255);

#[repr(C)]
struct CharFormat2W {
    cb_size: u32,
    dw_mask: u32,
    dw_effects: u32,
    y_height: i32,
    y_offset: i32,
    cr_text_color: COLORREF,
    b_char_set: u8,
    b_pitch_and_family: u8,
    sz_face_name: [u16; 32],
    w_weight: u16,
    s_spacing: i16,
    cr_back_color: COLORREF,
    lcid: u32,
    dw_reserved: u32,
    s_style: i16,
    w_kerning: u16,
    b_underline_type: u8,
    b_animation: u8,
    b_rev_author: u8,
    b_underline_color: u8,
}

#[repr(C)]
struct CharRange {
    cp_min: i32,
    cp_max: i32,
}

extern "system" {
    fn CreateSolidBrush(color: u32) -> HBRUSH;
    fn SetTextColor(hdc: HDC, color: u32) -> u32;
    fn SetBkColor(hdc: HDC, color: u32) -> u32;
    fn HideCaret(hwnd: HWND) -> i32;
    fn SetWindowLongPtrW(hwnd: HWND, index: i32, new_long: isize) -> isize;
    fn GetWindowLongPtrW(hwnd: HWND, index: i32) -> isize;
    fn GetLastError() -> u32;
    fn UpdateWindow(hwnd: HWND) -> i32;
    fn CallWindowProcW(prev: isize, hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT;
    fn OpenClipboard(hwnd: HWND) -> i32;
    fn EmptyClipboard() -> i32;
    fn CloseClipboard() -> i32;
    fn SetClipboardData(format: u32, mem: isize) -> isize;
    fn GlobalAlloc(flags: u32, bytes: usize) -> isize;
    fn GlobalLock(mem: isize) -> *mut c_void;
    fn GlobalUnlock(mem: isize) -> i32;
    fn CreateFontW(
        c_height: i32,
        c_width: i32,
        c_escapement: i32,
        c_orientation: i32,
        c_weight: i32,
        b_italic: u32,
        b_underline: u32,
        b_strike_out: u32,
        i_char_set: u32,
        i_out_precision: u32,
        i_clip_precision: u32,
        i_quality: u32,
        i_pitch_and_family: u32,
        psz_face_name: *const u16,
    ) -> HFONT;
    fn DwmSetWindowAttribute(
        hwnd: HWND,
        attr: u32,
        pv_attr: *const c_void,
        cb_attr: u32,
    ) -> i32;
}

#[derive(Clone, Copy)]
enum RunKind {
    Divider,
    Timestamp,
    Command,
    Stdout,
    Stderr,
    ExitOk,
    ExitErr,
    Muted,
}

impl RunKind {
    fn colorref(self) -> COLORREF {
        match self {
            RunKind::Divider => DIV_COLORREF,
            RunKind::Timestamp => TS_COLORREF,
            RunKind::Command => CMD_COLORREF,
            RunKind::Stdout => OUT_COLORREF,
            RunKind::Stderr => ERR_COLORREF,
            RunKind::ExitOk => OK_COLORREF,
            RunKind::ExitErr => ERR_COLORREF,
            RunKind::Muted => TS_COLORREF,
        }
    }
}

enum ConsoleEvent {
    Begin { ts: String, cmd: String },
    Output { text: String, is_err: bool },
    End { footer: String, kind: RunKind },
}

struct SharedQueue {
    events: Mutex<VecDeque<ConsoleEvent>>,
    hwnd: Mutex<isize>,
}

static SHARED: OnceLock<SharedQueue> = OnceLock::new();
static APP_STATE: OnceLock<Arc<AppState>> = OnceLock::new();

pub fn set_app_state(state: Arc<AppState>) {
    let _ = APP_STATE.set(state);
}

pub fn hide_now() {
    if let Some(s) = SHARED.get() {
        let hwnd = *s.hwnd.lock().unwrap();
        if hwnd != 0 {
            unsafe {
                PostMessageW(hwnd as HWND, WM_APP_CONSOLE_HIDE, 0, 0);
            }
        }
    }
}

fn primary_work_area() -> (i32, i32, i32, i32) {
    let mut rc: RECT = unsafe { std::mem::zeroed() };
    let ok = unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut rc as *mut _ as _, 0) };
    if ok != 0 && rc.right > rc.left && rc.bottom > rc.top {
        (rc.left, rc.top, rc.right, rc.bottom)
    } else {
        (0, 0, 1280, 720)
    }
}

fn initial_console_rect(saved: Option<[i32; 4]>) -> (i32, i32, i32, i32) {
    let (wl, wt, wr, wb) = primary_work_area();
    let wa_w = (wr - wl).max(400);
    let wa_h = (wb - wt).max(260);
    if let Some([sx, sy, sw, sh]) = saved {
        let w = sw.clamp(360, wa_w);
        let h = sh.clamp(220, wa_h);
        let x = sx.clamp(wl, (wr - w).max(wl));
        let y = sy.clamp(wt, (wb - h).max(wt));
        return (x, y, w, h);
    }
    // Default: ~75% width x 72% height of primary work area, centered.
    let w = ((wa_w as f32) * 0.75).round() as i32;
    let h = ((wa_h as f32) * 0.72).round() as i32;
    let x = wl + (wa_w - w) / 2;
    let y = wt + (wa_h - h) / 2;
    (x, y, w, h)
}

fn shared() -> &'static SharedQueue {
    SHARED.get_or_init(|| {
        let q = SharedQueue {
            events: Mutex::new(VecDeque::new()),
            hwnd: Mutex::new(0),
        };
        thread::spawn(run_window_thread);
        q
    })
}

fn push_event(ev: ConsoleEvent) {
    let s = shared();
    if let Ok(mut q) = s.events.lock() {
        q.push_back(ev);
    }
    let hwnd = *s.hwnd.lock().unwrap();
    if hwnd != 0 {
        unsafe {
            PostMessageW(hwnd as HWND, WM_APP_CONSOLE_FLUSH, 0, 0);
        }
    }
}

fn local_hms() -> (u32, u32, u32) {
    #[repr(C)]
    #[derive(Default)]
    struct SystemTimeWin {
        year: u16,
        month: u16,
        day_of_week: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        milliseconds: u16,
    }
    extern "system" {
        fn GetLocalTime(lp: *mut SystemTimeWin);
    }
    let mut st = SystemTimeWin::default();
    unsafe {
        GetLocalTime(&mut st);
    }
    (st.hour as u32, st.minute as u32, st.second as u32)
}

pub fn normalize_crlf(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + raw.len() / 16);
    let mut prev_cr = false;
    for ch in raw.chars() {
        match ch {
            '\r' => {
                out.push_str("\r\n");
                prev_cr = true;
            }
            '\n' => {
                if !prev_cr {
                    out.push_str("\r\n");
                }
                prev_cr = false;
            }
            '\0' => {
                prev_cr = false;
            }
            c => {
                out.push(c);
                prev_cr = false;
            }
        }
    }
    out
}

#[cfg(test)]
pub fn cap_buffer(buf: &mut String, max_bytes: usize) -> bool {
    if buf.len() <= max_bytes {
        return false;
    }
    let mut cut = buf.len() - max_bytes;
    while cut < buf.len() && !buf.is_char_boundary(cut) {
        cut += 1;
    }
    if let Some(rel) = buf[cut..].find('\n') {
        cut += rel + 1;
    }
    buf.drain(..cut);
    true
}

pub fn begin_command(cmd_preview: &str) {
    let (hh, mm, ss) = local_hms();
    let single = cmd_preview.replace(['\r', '\n'], " ");
    let ts = format!("[{:02}:{:02}:{:02}] ", hh, mm, ss);
    let cmd = format!("> {}\r\n", single);
    push_event(ConsoleEvent::Begin { ts, cmd });
}

pub fn append_output(bytes: &[u8]) {
    append_stream(bytes, false);
}

pub fn append_stderr(bytes: &[u8]) {
    append_stream(bytes, true);
}

fn append_stream(bytes: &[u8], is_err: bool) {
    if bytes.is_empty() {
        return;
    }
    let lossy = String::from_utf8_lossy(bytes);
    let text = normalize_crlf(&lossy);
    if !text.is_empty() {
        push_event(ConsoleEvent::Output { text, is_err });
    }
}

pub fn end_command(exit_code: Option<i32>, timed_out: bool) {
    let (footer, kind) = if timed_out {
        ("[timed out]\r\n".to_string(), RunKind::ExitErr)
    } else if let Some(code) = exit_code {
        let k = if code == 0 {
            RunKind::ExitOk
        } else {
            RunKind::ExitErr
        };
        (format!("[exit {}]\r\n", code), k)
    } else {
        ("[finished]\r\n".to_string(), RunKind::Muted)
    };
    push_event(ConsoleEvent::End { footer, kind });
}

#[derive(Clone, Copy)]
struct ChromeSnap {
    active_cmds: usize,
    user_focused: bool,
    hide_deadline: Option<Instant>,
    total_lines: i32,
    first_visible_line: i32,
    visible_lines: i32,
    sb_hover: bool,
    sb_dragging: bool,
}

struct WindowState {
    edit: HWND,
    is_richedit: bool,
    bg_brush: HBRUSH,
    font: HFONT,
    icon_big: windows_sys::Win32::UI::WindowsAndMessaging::HICON,
    icon_small: windows_sys::Win32::UI::WindowsAndMessaging::HICON,
    ui_font: fontdue::Font,
    glyph_cache: std::collections::HashMap<(u8, u32, char), (fontdue::Metrics, Vec<u8>)>,
    total_utf16_len: usize,
    has_commands: bool,
    active_cmds: usize,
    user_focused: bool,
    timer_on: bool,
    tick_on: bool,
    hide_deadline: Option<Instant>,
    sb_hover: bool,
    sb_dragging: bool,
    sb_drag_offset_y: f32,
    copy_hover: bool,
    copy_rect: (f32, f32, f32, f32),
    copied_at: Option<Instant>,
    scale: f32,
}

static BG_BRUSH: AtomicIsize = AtomicIsize::new(0);
static EDIT_HWND: AtomicIsize = AtomicIsize::new(0);
static ORIG_EDIT_WNDPROC: AtomicIsize = AtomicIsize::new(0);
static STATUS_H_PX: AtomicI32 = AtomicI32::new(28);
static SB_W_PX: AtomicI32 = AtomicI32::new(12);

unsafe extern "system" fn edit_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let orig = ORIG_EDIT_WNDPROC.load(Ordering::Relaxed);
    let res = if orig != 0 {
        CallWindowProcW(orig, hwnd, msg, wparam, lparam)
    } else {
        DefWindowProcW(hwnd, msg, wparam, lparam)
    };
    if matches!(
        msg,
        WM_SETFOCUS | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_MOUSEMOVE | WM_KEYDOWN | WM_KEYUP
    ) {
        HideCaret(hwnd);
    }
    res
}

unsafe fn copy_edit_all_to_clipboard(edit: HWND) -> bool {
    let len = SendMessageW(edit, EM_GETTEXTLENGTH, 0, 0).max(0) as usize;
    if len == 0 {
        return false;
    }
    let mut buf = vec![0u16; len + 2];
    let got = SendMessageW(edit, WM_GETTEXT, buf.len(), buf.as_mut_ptr() as LPARAM).max(0) as usize;
    if got == 0 {
        return false;
    }
    buf.truncate(got);
    buf.push(0);
    let byte_len = buf.len() * 2;
    let hmem = GlobalAlloc(0x0002 /* GMEM_MOVEABLE */, byte_len);
    if hmem == 0 {
        return false;
    }
    let ptr = GlobalLock(hmem) as *mut u16;
    if ptr.is_null() {
        return false;
    }
    std::ptr::copy_nonoverlapping(buf.as_ptr(), ptr, buf.len());
    GlobalUnlock(hmem);
    if OpenClipboard(std::ptr::null_mut()) != 0 {
        EmptyClipboard();
        SetClipboardData(13 /* CF_UNICODETEXT */, hmem);
        CloseClipboard();
        true
    } else {
        false
    }
}

unsafe impl Send for WindowState {}

static WIN_STATE: OnceLock<Mutex<Option<WindowState>>> = OnceLock::new();

fn win_state() -> &'static Mutex<Option<WindowState>> {
    WIN_STATE.get_or_init(|| Mutex::new(None))
}

unsafe fn set_hide_timer(hwnd: HWND, st: &mut WindowState, want: bool) {
    if want {
        SetTimer(hwnd, TIMER_HIDE_ID, HIDE_DELAY_MS, None);
        SetTimer(hwnd, TIMER_TICK_ID, TICK_INTERVAL_MS, None);
        st.timer_on = true;
        st.tick_on = true;
        st.hide_deadline = Some(Instant::now() + Duration::from_millis(HIDE_DELAY_MS as u64));
    } else {
        if st.timer_on {
            KillTimer(hwnd, TIMER_HIDE_ID);
            st.timer_on = false;
        }
        if st.tick_on {
            KillTimer(hwnd, TIMER_TICK_ID);
            st.tick_on = false;
        }
        st.hide_deadline = None;
    }
}

unsafe fn is_window_or_child_focused(hwnd: HWND, edit: HWND) -> bool {
    let fg = GetForegroundWindow();
    !fg.is_null() && (fg == hwnd || fg == edit)
}

unsafe fn set_sel_color(edit: HWND, color: COLORREF) {
    let mut cf: CharFormat2W = std::mem::zeroed();
    cf.cb_size = std::mem::size_of::<CharFormat2W>() as u32;
    cf.dw_mask = CFM_COLOR;
    cf.cr_text_color = color;
    SendMessageW(
        edit,
        EM_SETCHARFORMAT,
        SCF_SELECTION,
        &cf as *const _ as LPARAM,
    );
}

unsafe fn append_colored_run(st: &mut WindowState, text: &str, kind: RunKind) {
    if text.is_empty() {
        return;
    }
    let chunk_u16 = text.encode_utf16().count();
    let max_u16 = MAX_BUF_BYTES;
    if st.total_utf16_len + chunk_u16 > max_u16 {
        let trim = ((st.total_utf16_len + chunk_u16) - max_u16 + 4096).min(st.total_utf16_len);
        if st.is_richedit {
            let rng = CharRange {
                cp_min: 0,
                cp_max: trim as i32,
            };
            SendMessageW(st.edit, EM_EXSETSEL, 0, &rng as *const _ as LPARAM);
        } else {
            SendMessageW(st.edit, EM_SETSEL, 0, trim as LPARAM);
        }
        let empty = wide("");
        SendMessageW(st.edit, EM_REPLACESEL, 0, empty.as_ptr() as LPARAM);
        st.total_utf16_len = st.total_utf16_len.saturating_sub(trim);
    }

    let end = if st.is_richedit {
        SendMessageW(st.edit, EM_GETTEXTLENGTH, 0, 0).max(0) as usize
    } else {
        st.total_utf16_len
    };
    if st.is_richedit {
        let rng = CharRange {
            cp_min: end as i32,
            cp_max: end as i32,
        };
        SendMessageW(st.edit, EM_EXSETSEL, 0, &rng as *const _ as LPARAM);
        set_sel_color(st.edit, kind.colorref());
    } else {
        SendMessageW(st.edit, EM_SETSEL, end, end as LPARAM);
    }
    let text_w = wide(text);
    SendMessageW(st.edit, EM_REPLACESEL, 0, text_w.as_ptr() as LPARAM);
    st.total_utf16_len = end + chunk_u16;
    SendMessageW(st.edit, EM_SCROLLCARET, 0, 0);
}

fn log_viewer_error(msg: &str) {
    if let Some(app) = APP_STATE.get() {
        app.log(msg.to_string());
    }
}

/// Ensures the command viewer is visible, un-minimized, strictly `WS_EX_TOPMOST` above the
/// user's active window without stealing keyboard focus, and keeps border/pill above the viewer.
unsafe fn show_no_activate(hwnd: HWND) {
    if IsIconic(hwnd) != 0 {
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
    let flags = SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW;
    if SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, flags) == 0 {
        let err = GetLastError();
        log_viewer_error(&format!(
            "Command viewer failed to stay on top (Win32 error {})",
            err
        ));
    }
    // Verify WS_EX_TOPMOST actually took effect; retry once via GWL_EXSTYLE if cleared.
    let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
    if (ex & WS_EX_TOPMOST as isize) == 0 {
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex | WS_EX_TOPMOST as isize);
        let ok = SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            flags | SWP_FRAMECHANGED,
        );
        let ex_after = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        if ok == 0 || (ex_after & WS_EX_TOPMOST as isize) == 0 {
            log_viewer_error(&format!(
                "Command viewer could not enable topmost (exStyle=0x{:X})",
                ex_after
            ));
        }
    }
    if IsWindowVisible(hwnd) == 0 {
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
    // Keep border and pill strictly above the command viewer: pill > border > viewer > user app.
    if let Some(app) = APP_STATE.get() {
        let bh = *app.border_hwnd.lock().unwrap();
        if bh != 0 && IsWindowVisible(bh as HWND) != 0 {
            SetWindowPos(
                bh as HWND,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
            );
        }
        let ph = *app.pill_hwnd.lock().unwrap();
        if ph != 0 && IsWindowVisible(ph as HWND) != 0 {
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
}

fn should_arm_hide_timer(saw_end: bool, active_cmds: usize, focused: bool) -> bool {
    saw_end && active_cmds == 0 && !focused
}

unsafe fn flush_events(hwnd: HWND) {
    let pending: Vec<ConsoleEvent> = {
        let Some(s) = SHARED.get() else { return };
        let Ok(mut q) = s.events.lock() else { return };
        q.drain(..).collect()
    };
    if pending.is_empty() {
        return;
    }
    let mut need_show = false;
    let mut saw_end = false;
    {
        let Ok(mut guard) = win_state().lock() else {
            return;
        };
        let Some(st) = guard.as_mut() else {
            return;
        };
        for ev in pending {
            match ev {
                ConsoleEvent::Begin { ts, cmd } => {
                    st.active_cmds += 1;
                    set_hide_timer(hwnd, st, false);
                    need_show = true;
                    if st.has_commands {
                        append_colored_run(
                            st,
                            "\r\n────────────────────────────────────────────────────────────\r\n",
                            RunKind::Divider,
                        );
                    }
                    st.has_commands = true;
                    append_colored_run(st, &ts, RunKind::Timestamp);
                    append_colored_run(st, &cmd, RunKind::Command);
                }
                ConsoleEvent::Output { text, is_err } => {
                    append_colored_run(
                        st,
                        &text,
                        if is_err {
                            RunKind::Stderr
                        } else {
                            RunKind::Stdout
                        },
                    );
                }
                ConsoleEvent::End { footer, kind } => {
                    st.active_cmds = st.active_cmds.saturating_sub(1);
                    append_colored_run(st, &footer, kind);
                    saw_end = true;
                }
            }
        }
    }
    // Always enforce topmost & paint BEFORE arming the 2s hide countdown so even the
    // first lazy-created command is guaranteed to be seen for the full 2 seconds.
    if need_show || (saw_end && IsWindowVisible(hwnd) == 0) {
        show_no_activate(hwnd);
        InvalidateRect(hwnd, std::ptr::null(), 0);
        UpdateWindow(hwnd);
    }
    if saw_end {
        if let Ok(mut guard) = win_state().lock() {
            if let Some(st) = guard.as_mut() {
                let focused = st.user_focused || is_window_or_child_focused(hwnd, st.edit);
                if should_arm_hide_timer(saw_end, st.active_cmds, focused) {
                    set_hide_timer(hwnd, st, true);
                }
            }
        }
    }
    InvalidateRect(hwnd, std::ptr::null(), 0);
}

fn fill_px_rect(pm: &mut tiny_skia::Pixmap, x: f32, y: f32, w: f32, h: f32, col: (u8, u8, u8, u8)) {
    if w <= 0.0 || h <= 0.0 || col.3 == 0 {
        return;
    }
    let Some(rect) = tiny_skia::Rect::from_xywh(x, y, w, h) else {
        return;
    };
    let mut paint = tiny_skia::Paint::default();
    paint.set_color_rgba8(col.0, col.1, col.2, col.3);
    pm.fill_rect(rect, &paint, tiny_skia::Transform::identity(), None);
}

fn fill_px_rrect(
    pm: &mut tiny_skia::Pixmap,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    col: (u8, u8, u8, u8),
) {
    if w <= 0.0 || h <= 0.0 || col.3 == 0 {
        return;
    }
    let r = r.min(w * 0.5).min(h * 0.5).max(0.0);
    let mut pb = tiny_skia::PathBuilder::new();
    let k = 0.5522848 * r;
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
    let Some(path) = pb.finish() else {
        return;
    };
    let mut paint = tiny_skia::Paint::default();
    paint.set_color_rgba8(col.0, col.1, col.2, col.3);
    paint.anti_alias = true;
    pm.fill_path(
        &path,
        &paint,
        tiny_skia::FillRule::Winding,
        tiny_skia::Transform::identity(),
        None,
    );
}

fn draw_ui_text(
    pm: &mut tiny_skia::Pixmap,
    font: &fontdue::Font,
    cache: &mut std::collections::HashMap<(u8, u32, char), (fontdue::Metrics, Vec<u8>)>,
    bold_key: u8,
    px: f32,
    x: f32,
    baseline_y: f32,
    text: &str,
    col: (u8, u8, u8, u8),
) {
    let key_px = (px * 2.0).round() as u32;
    let mut cx = x;
    let pw = pm.width() as i32;
    let ph = pm.height() as i32;
    let data = pm.data_mut();
    for ch in text.chars() {
        let entry = cache
            .entry((bold_key, key_px, ch))
            .or_insert_with(|| font.rasterize(ch, px));
        let (m, bmp) = entry;
        let gx = (cx + m.xmin as f32).round() as i32;
        let gy = (baseline_y - m.ymin as f32 - m.height as f32).round() as i32;
        for row in 0..m.height {
            let dy = gy + row as i32;
            if dy < 0 || dy >= ph {
                continue;
            }
            for c in 0..m.width {
                let dx = gx + c as i32;
                if dx < 0 || dx >= pw {
                    continue;
                }
                let a = bmp[row * m.width + c] as f32 / 255.0;
                if a <= 0.002 {
                    continue;
                }
                let sa = a * (col.3 as f32 / 255.0);
                let idx = ((dy * pw + dx) * 4) as usize;
                let inv = 1.0 - sa;
                data[idx] = (col.0 as f32 * sa + data[idx] as f32 * inv).round() as u8;
                data[idx + 1] = (col.1 as f32 * sa + data[idx + 1] as f32 * inv).round() as u8;
                data[idx + 2] = (col.2 as f32 * sa + data[idx + 2] as f32 * inv).round() as u8;
                data[idx + 3] = 255;
            }
        }
        cx += m.advance_width;
    }
}

unsafe fn blit_strip(hwnd: HWND, pm: &tiny_skia::Pixmap, dst_x: i32, dst_y: i32) {
    let w = pm.width() as i32;
    let h = pm.height() as i32;
    if w <= 0 || h <= 0 {
        return;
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
        bmiColors: [std::mem::zeroed(); 1],
    };
    let hdc_win = GetDC_local(hwnd);
    if hdc_win.is_null() {
        return;
    }
    let hdc_mem = CreateCompatibleDC(hdc_win);
    let mut bits: *mut c_void = std::ptr::null_mut();
    let hbm = CreateDIBSection(hdc_mem, &bmi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
    if !hbm.is_null() && !bits.is_null() {
        SelectObject(hdc_mem, hbm);
        let dst = std::slice::from_raw_parts_mut(bits as *mut u32, (w * h) as usize);
        let src = pm.data();
        for i in 0..(w * h) as usize {
            let p = &src[i * 4..i * 4 + 4];
            dst[i] = ((p[3] as u32) << 24)
                | ((p[0] as u32) << 16)
                | ((p[1] as u32) << 8)
                | (p[2] as u32);
        }
        BitBlt(hdc_win, dst_x, dst_y, w, h, hdc_mem, 0, 0, SRCCOPY);
    }
    if !hbm.is_null() {
        DeleteObject(hbm as _);
    }
    if !hdc_mem.is_null() {
        DeleteDC(hdc_mem);
    }
    ReleaseDC_local(hwnd, hdc_win);
}

extern "system" {
    #[link_name = "GetDC"]
    fn GetDC_local(hwnd: HWND) -> HDC;
    #[link_name = "ReleaseDC"]
    fn ReleaseDC_local(hwnd: HWND, hdc: HDC) -> i32;
}

unsafe fn query_scroll_metrics(edit: HWND, edit_h: i32, scale: f32) -> (i32, i32, i32) {
    let total = SendMessageW(edit, EM_GETLINECOUNT, 0, 0).max(1) as i32;
    let first = SendMessageW(edit, EM_GETFIRSTVISIBLELINE, 0, 0).max(0) as i32;
    let line_px = (18.5 * scale).max(12.0);
    let visible = ((edit_h as f32 / line_px).floor() as i32).max(1);
    (total, first, visible)
}

unsafe fn sb_thumb_geom(edit_h: f32, snap: ChromeSnap, scale: f32) -> Option<(f32, f32, f32)> {
    if snap.total_lines <= snap.visible_lines {
        return None;
    }
    let ty = 4.0 * scale;
    let th = (edit_h - 8.0 * scale).max(12.0);
    let max_first = (snap.total_lines - snap.visible_lines).max(1) as f32;
    let ratio = (snap.visible_lines as f32 / snap.total_lines as f32).clamp(0.10, 1.0);
    let thumb_h = (th * ratio).max(22.0 * scale).min(th);
    let frac = (snap.first_visible_line as f32 / max_first).clamp(0.0, 1.0);
    let thumb_y = ty + (th - thumb_h) * frac;
    Some((ty, th, thumb_y))
}

unsafe fn paint_chrome(hwnd: HWND, st: &mut WindowState, hdc: HDC) {
    let mut rc = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    GetClientRect(hwnd, &mut rc);
    let cw = (rc.right - rc.left).max(1);
    let ch = (rc.bottom - rc.top).max(1);
    let s = st.scale;
    let bar_h = STATUS_H_PX.load(Ordering::Relaxed).max(20);
    let sb_w = SB_W_PX.load(Ordering::Relaxed).max(8);
    let edit_h = (ch - bar_h).max(1);

    let (total_lines, first_line, visible_lines) = query_scroll_metrics(st.edit, edit_h, s);
    let snap = ChromeSnap {
        active_cmds: st.active_cmds,
        user_focused: st.user_focused || is_window_or_child_focused(hwnd, st.edit),
        hide_deadline: st.hide_deadline,
        total_lines,
        first_visible_line: first_line,
        visible_lines,
        sb_hover: st.sb_hover,
        sb_dragging: st.sb_dragging,
    };

    // 1. Paint dark custom right scrollbar strip
    if let Some(mut sb_pm) = tiny_skia::Pixmap::new(sb_w as u32, edit_h as u32) {
        sb_pm.fill(tiny_skia::Color::from_rgba8(
            SB_BG_RGBA.0,
            SB_BG_RGBA.1,
            SB_BG_RGBA.2,
            255,
        ));
        let track_w = (6.0 * s).max(4.0);
        let tx = ((sb_w as f32) - track_w) * 0.5;
        let ty = 4.0 * s;
        let th = (edit_h as f32 - 8.0 * s).max(12.0);
        fill_px_rrect(&mut sb_pm, tx, ty, track_w, th, track_w * 0.5, SB_TRACK_RGBA);
        if let Some((_, track_h, thumb_y)) = sb_thumb_geom(edit_h as f32, snap, s) {
            let ratio = (snap.visible_lines as f32 / snap.total_lines as f32).clamp(0.10, 1.0);
            let thumb_h = (track_h * ratio).max(22.0 * s).min(track_h);
            let tcol = if snap.sb_dragging || snap.sb_hover {
                SB_THUMB_HOT_RGBA
            } else {
                SB_THUMB_RGBA
            };
            fill_px_rrect(
                &mut sb_pm,
                tx,
                thumb_y,
                track_w,
                thumb_h,
                track_w * 0.5,
                tcol,
            );
        }
        let _ = hdc;
        blit_strip(hwnd, &sb_pm, cw - sb_w, 0);
    }

    // 2. Paint slim bottom status strip
    if let Some(mut bar_pm) = tiny_skia::Pixmap::new(cw as u32, bar_h as u32) {
        bar_pm.fill(tiny_skia::Color::from_rgba8(BAR_BG.0, BAR_BG.1, BAR_BG.2, 255));
        fill_px_rect(&mut bar_pm, 0.0, 0.0, cw as f32, 1.0, BAR_HAIRLINE);

        let (dot_col, label, frac) = if snap.active_cmds > 0 {
            (MINT_RGBA, "Running...".to_string(), None)
        } else if snap.user_focused {
            (
                MINT_RGBA,
                "Paused (focused) \u{2014} click outside to auto-hide".to_string(),
                None,
            )
        } else if let Some(deadline) = snap.hide_deadline {
            let rem_ms = deadline
                .saturating_duration_since(Instant::now())
                .as_millis() as f32;
            let f = (rem_ms / HIDE_DELAY_MS as f32).clamp(0.0, 1.0);
            let secs = (rem_ms / 1000.0).ceil().clamp(1.0, 2.0) as u32;
            (
                GREY_RGBA,
                format!("Hiding in {}s \u{00B7} Click window to keep open", secs),
                Some(f),
            )
        } else {
            (
                GREY_RGBA,
                "Click window to keep open".to_string(),
                None,
            )
        };

        if let Some(f) = frac {
            fill_px_rect(
                &mut bar_pm,
                0.0,
                0.0,
                (cw as f32) * f,
                2.0,
                (126, 226, 184, 185),
            );
        }

        let dot_d = 6.0 * s;
        let dx = 12.0 * s;
        let dy = (bar_h as f32 - dot_d) * 0.5;
        fill_px_rrect(&mut bar_pm, dx, dy, dot_d, dot_d, dot_d * 0.5, dot_col);
        let px = 11.5 * s;
        let base_y = bar_h as f32 * 0.5 + 4.0 * s;
        draw_ui_text(
            &mut bar_pm,
            &st.ui_font,
            &mut st.glyph_cache,
            1,
            px,
            dx + dot_d + 8.0 * s,
            base_y,
            &label,
            TEXT_MUTED_RGBA,
        );

        // Quiet right-aligned Copy ghost link on bottom status strip
        let copied = st
            .copied_at
            .map(|t| t.elapsed().as_secs_f32() < 1.6)
            .unwrap_or(false);
        let c_lbl = if copied { "Copied" } else { "Copy" };
        let c_w = 50.0 * s;
        let c_h = (bar_h as f32 - 6.0 * s).max(16.0);
        let c_x = cw as f32 - c_w - 8.0 * s;
        let c_y = (bar_h as f32 - c_h) * 0.5;
        st.copy_rect = (c_x, (ch - bar_h) as f32 + c_y, c_w, c_h);
        if st.copy_hover || copied {
            fill_px_rrect(
                &mut bar_pm,
                c_x,
                c_y,
                c_w,
                c_h,
                5.0 * s,
                if copied {
                    (24, 46, 39, 220)
                } else {
                    (255, 255, 255, 22)
                },
            );
        }
        let mut tw = 0.0f32;
        for ch_g in c_lbl.chars() {
            let (m, _) = st
                .glyph_cache
                .entry((1, (px * 2.0).round() as u32, ch_g))
                .or_insert_with(|| st.ui_font.rasterize(ch_g, px));
            tw += m.advance_width;
        }
        let c_col = if copied {
            MINT_RGBA
        } else if st.copy_hover {
            (255, 255, 255, 255)
        } else {
            TEXT_MUTED_RGBA
        };
        draw_ui_text(
            &mut bar_pm,
            &st.ui_font,
            &mut st.glyph_cache,
            1,
            px,
            c_x + (c_w - tw) * 0.5,
            base_y,
            c_lbl,
            c_col,
        );

        blit_strip(hwnd, &bar_pm, 0, ch - bar_h);
    }
}

unsafe fn scroll_edit_to_y(hwnd: HWND, st: &WindowState, my: f32) {
    let mut rc = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    GetClientRect(hwnd, &mut rc);
    let bar_h = STATUS_H_PX.load(Ordering::Relaxed).max(20);
    let edit_h = (rc.bottom - rc.top - bar_h).max(1);
    let (total, first, visible) = query_scroll_metrics(st.edit, edit_h, st.scale);
    if total <= visible {
        return;
    }
    let ty = 4.0 * st.scale;
    let th = (edit_h as f32 - 8.0 * st.scale).max(12.0);
    let ratio = (visible as f32 / total as f32).clamp(0.10, 1.0);
    let thumb_h = (th * ratio).max(22.0 * st.scale).min(th);
    let movable = (th - thumb_h).max(1.0);
    let frac = ((my - st.sb_drag_offset_y - ty) / movable).clamp(0.0, 1.0);
    let target_line = (frac * (total - visible) as f32).round() as i32;
    let delta = target_line - first;
    if delta != 0 {
        SendMessageW(st.edit, EM_LINESCROLL, 0, delta as LPARAM);
    }
    // Also support pixel scroll fallback for RichEdit
    let mut pt = POINT { x: 0, y: 0 };
    if st.is_richedit && SendMessageW(st.edit, EM_GETSCROLLPOS, 0, &mut pt as *mut _ as LPARAM) != 0 {
        let _ = SendMessageW(st.edit, EM_SETSCROLLPOS, 0, &pt as *const _ as LPARAM);
    }
}

unsafe extern "system" fn console_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_APP_CONSOLE_FLUSH => {
            flush_events(hwnd);
            0
        }
        WM_APP_CONSOLE_HIDE => {
            if let Ok(mut g) = win_state().lock() {
                if let Some(st) = g.as_mut() {
                    st.user_focused = false;
                    set_hide_timer(hwnd, st, false);
                }
            }
            ShowWindow(hwnd, SW_HIDE);
            0
        }
        WM_EXITSIZEMOVE => {
            let mut wr = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            if GetWindowRect(hwnd, &mut wr) != 0 {
                let w = wr.right - wr.left;
                let h = wr.bottom - wr.top;
                if w >= 320 && h >= 180 {
                    if let Some(app) = APP_STATE.get() {
                        let mut cfg = app.cfg.lock().unwrap();
                        cfg.console_rect = Some([wr.left, wr.top, w, h]);
                        save_config(&cfg);
                    }
                }
            }
            0
        }
        WM_ERASEBKGND => 1,
        WM_SIZE => {
            let edit = EDIT_HWND.load(Ordering::Relaxed) as HWND;
            if !edit.is_null() {
                let mut rc = RECT {
                    left: 0,
                    top: 0,
                    right: 0,
                    bottom: 0,
                };
                GetClientRect(hwnd, &mut rc);
                let cw = (rc.right - rc.left).max(1);
                let ch = (rc.bottom - rc.top).max(1);
                let bar_h = STATUS_H_PX.load(Ordering::Relaxed).max(20);
                let sb_w = SB_W_PX.load(Ordering::Relaxed).max(8);
                MoveWindow(edit, 0, 0, (cw - sb_w).max(1), (ch - bar_h).max(1), 1);
            }
            InvalidateRect(hwnd, std::ptr::null(), 0);
            0
        }
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            if let Ok(mut g) = win_state().lock() {
                if let Some(st) = g.as_mut() {
                    paint_chrome(hwnd, st, hdc);
                }
            }
            EndPaint(hwnd, &ps);
            0
        }
        WM_LBUTTONDOWN => {
            let x = (lparam & 0xFFFF) as i16 as f32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as f32;
            let mut rc = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            GetClientRect(hwnd, &mut rc);
            let sb_w = SB_W_PX.load(Ordering::Relaxed).max(8) as f32;
            let bar_h = STATUS_H_PX.load(Ordering::Relaxed).max(20) as f32;
            let edit_h = (rc.bottom - rc.top) as f32 - bar_h;
            let mut copy_clicked = false;
            if y >= edit_h {
                if let Ok(mut g) = win_state().lock() {
                    if let Some(st) = g.as_mut() {
                        let (cx, cy, cw_b, ch_b) = st.copy_rect;
                        if x >= cx && x <= cx + cw_b && y >= cy && y <= cy + ch_b {
                            if copy_edit_all_to_clipboard(st.edit) {
                                st.copied_at = Some(Instant::now());
                                if !st.tick_on {
                                    SetTimer(hwnd, TIMER_TICK_ID, 120, None);
                                    st.tick_on = true;
                                }
                                copy_clicked = true;
                            }
                        }
                    }
                }
                if copy_clicked {
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                }
            } else if x >= (rc.right - rc.left) as f32 - sb_w - 2.0 && y <= edit_h {
                SetCapture(hwnd);
                if let Ok(mut g) = win_state().lock() {
                    if let Some(st) = g.as_mut() {
                        st.sb_dragging = true;
                        let (total, first, visible) =
                            query_scroll_metrics(st.edit, edit_h as i32, st.scale);
                        let snap = ChromeSnap {
                            active_cmds: st.active_cmds,
                            user_focused: st.user_focused,
                            hide_deadline: st.hide_deadline,
                            total_lines: total,
                            first_visible_line: first,
                            visible_lines: visible,
                            sb_hover: true,
                            sb_dragging: true,
                        };
                        if let Some((_, th, thumb_y)) = sb_thumb_geom(edit_h, snap, st.scale) {
                            let ratio = (visible as f32 / total as f32).clamp(0.10, 1.0);
                            let thumb_h = (th * ratio).max(22.0 * st.scale).min(th);
                            if y >= thumb_y && y <= thumb_y + thumb_h {
                                st.sb_drag_offset_y = y - thumb_y;
                            } else {
                                st.sb_drag_offset_y = thumb_h * 0.5;
                                scroll_edit_to_y(hwnd, st, y);
                            }
                        }
                    }
                }
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
            0
        }
        WM_MOUSEMOVE => {
            let x = (lparam & 0xFFFF) as i16 as f32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as f32;
            let mut rc = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            GetClientRect(hwnd, &mut rc);
            let sb_w = SB_W_PX.load(Ordering::Relaxed).max(8) as f32;
            let over_sb = x >= (rc.right - rc.left) as f32 - sb_w - 2.0;
            let mut dirty = false;
            if let Ok(mut g) = win_state().lock() {
                if let Some(st) = g.as_mut() {
                    let (cx, cy, cw_b, ch_b) = st.copy_rect;
                    let over_copy = x >= cx && x <= cx + cw_b && y >= cy && y <= cy + ch_b;
                    if st.copy_hover != over_copy {
                        st.copy_hover = over_copy;
                        dirty = true;
                    }
                    if st.sb_dragging {
                        scroll_edit_to_y(hwnd, st, y);
                        dirty = true;
                    } else if st.sb_hover != over_sb {
                        st.sb_hover = over_sb;
                        dirty = true;
                    }
                }
            }
            if dirty {
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
            0
        }
        WM_LBUTTONUP => {
            ReleaseCapture();
            if let Ok(mut g) = win_state().lock() {
                if let Some(st) = g.as_mut() {
                    st.sb_dragging = false;
                }
            }
            InvalidateRect(hwnd, std::ptr::null(), 0);
            0
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam >> 16) & 0xFFFF) as i16;
            let lines = -(delta as i32) / 40;
            let edit = EDIT_HWND.load(Ordering::Relaxed) as HWND;
            if !edit.is_null() && lines != 0 {
                SendMessageW(edit, EM_LINESCROLL, 0, lines as LPARAM);
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
            0
        }
        WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT => {
            let hdc = wparam as HDC;
            SetTextColor(hdc, OUT_COLORREF);
            SetBkColor(hdc, BG_COLORREF);
            return BG_BRUSH.load(Ordering::Relaxed) as LRESULT;
        }
        WM_ACTIVATE => {
            let activated = (wparam & 0xFFFF) != 0;
            if let Ok(mut g) = win_state().lock() {
                if let Some(st) = g.as_mut() {
                    st.user_focused = activated;
                    if activated {
                        set_hide_timer(hwnd, st, false);
                        HideCaret(st.edit);
                    } else if st.active_cmds == 0 {
                        set_hide_timer(hwnd, st, true);
                    }
                }
            }
            InvalidateRect(hwnd, std::ptr::null(), 0);
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_TIMER if wparam == TIMER_TICK_ID => {
            if let Ok(mut g) = win_state().lock() {
                if let Some(st) = g.as_mut() {
                    HideCaret(st.edit);
                    if let Some(t) = st.copied_at {
                        if t.elapsed().as_secs_f32() >= 1.6 {
                            st.copied_at = None;
                            if st.hide_deadline.is_none() && st.tick_on {
                                KillTimer(hwnd, TIMER_TICK_ID);
                                st.tick_on = false;
                            }
                        }
                    }
                }
            }
            InvalidateRect(hwnd, std::ptr::null(), 0);
            0
        }
        WM_TIMER if wparam == TIMER_HIDE_ID => {
            if let Ok(mut g) = win_state().lock() {
                if let Some(st) = g.as_mut() {
                    let focused = st.user_focused || is_window_or_child_focused(hwnd, st.edit);
                    if st.active_cmds == 0 && !focused {
                        set_hide_timer(hwnd, st, false);
                        ShowWindow(hwnd, SW_HIDE);
                    } else {
                        set_hide_timer(hwnd, st, false);
                    }
                }
            }
            0
        }
        WM_CLOSE => {
            if let Ok(mut g) = win_state().lock() {
                if let Some(st) = g.as_mut() {
                    st.user_focused = false;
                    set_hide_timer(hwnd, st, false);
                }
            }
            ShowWindow(hwnd, SW_HIDE);
            0
        }
        WM_DESTROY => {
            BG_BRUSH.store(0, Ordering::Relaxed);
            EDIT_HWND.store(0, Ordering::Relaxed);
            if let Ok(mut g) = win_state().lock() {
                if let Some(mut st) = g.take() {
                    set_hide_timer(hwnd, &mut st, false);
                    if !st.font.is_null() {
                        DeleteObject(st.font as _);
                    }
                    if !st.bg_brush.is_null() {
                        DeleteObject(st.bg_brush as _);
                    }
                    if !st.icon_big.is_null() {
                        windows_sys::Win32::UI::WindowsAndMessaging::DestroyIcon(st.icon_big);
                    }
                    if !st.icon_small.is_null() {
                        windows_sys::Win32::UI::WindowsAndMessaging::DestroyIcon(st.icon_small);
                    }
                }
            }
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn run_window_thread() {
    unsafe {
        let hinst = GetModuleHandleW(std::ptr::null());
        // Load RichEdit library so semantic per-run colors work natively.
        let re_dll = LoadLibraryW(wide("msftedit.dll").as_ptr());
        let icon_big = crate::ui::load_icon_from_ico_bytes(ICON_ICO_BYTES, 48);
        let icon_small = crate::ui::load_icon_from_ico_bytes(ICON_ICO_BYTES, 16);

        let cls = wide("AgentToPCConsoleView");
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(console_wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: icon_big,
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            hbrBackground: CreateSolidBrush(BG_COLORREF),
            lpszMenuName: std::ptr::null(),
            lpszClassName: cls.as_ptr(),
        };
        RegisterClassW(&wc);

        let saved_rect = APP_STATE
            .get()
            .and_then(|s| s.cfg.lock().unwrap().console_rect);
        let (init_x, init_y, init_w, init_h) = initial_console_rect(saved_rect);

        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST,
            cls.as_ptr(),
            wide("AgentToPC - Running command").as_ptr(),
            WS_OVERLAPPEDWINDOW,
            init_x,
            init_y,
            init_w,
            init_h,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinst,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            return;
        }
        if !icon_big.is_null() {
            SendMessageW(hwnd, WM_SETICON, ICON_BIG, icon_big as LPARAM);
        }
        if !icon_small.is_null() {
            SendMessageW(hwnd, WM_SETICON, ICON_SMALL, icon_small as LPARAM);
        }

        // Enable dark title bar on Windows 10/11
        let dark: i32 = 1;
        let _ = DwmSetWindowAttribute(
            hwnd,
            20, // DWMWA_USE_IMMUTABLE_DARK_MODE
            &dark as *const _ as *const c_void,
            std::mem::size_of::<i32>() as u32,
        );

        let dpi = GetDpiForWindow(hwnd);
        let scale = if dpi > 0 { dpi as f32 / 96.0 } else { 1.0 };
        let status_h = (28.0 * scale).round() as i32;
        let sb_w = (12.0 * scale).round() as i32;
        STATUS_H_PX.store(status_h, Ordering::Relaxed);
        SB_W_PX.store(sb_w, Ordering::Relaxed);

        let font_h = -(15.0 * scale).round() as i32;
        let font_name = wide("Consolas");
        let font = CreateFontW(
            font_h,
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0x31, // FIXED_PITCH | FF_MODERN
            font_name.as_ptr(),
        );

        let is_richedit = !re_dll.is_null();
        let edit_cls = wide(if is_richedit { "RICHEDIT50W" } else { "EDIT" });
        // Intentionally NO WS_VSCROLL so no classic white Win32 scrollbar ever appears.
        let edit = CreateWindowExW(
            0,
            edit_cls.as_ptr(),
            wide("").as_ptr(),
            WS_CHILD | WS_VISIBLE | ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL,
            0,
            0,
            740,
            300,
            hwnd,
            std::ptr::null_mut(),
            hinst,
            std::ptr::null(),
        );
        if !edit.is_null() {
            if !font.is_null() {
                SendMessageW(edit, WM_SETFONT, font as WPARAM, 1);
            }
            SendMessageW(edit, EM_SETLIMITTEXT, 512 * 1024, 0);
            if is_richedit {
                SendMessageW(edit, EM_SETBKGNDCOLOR, 0, BG_COLORREF as LPARAM);
                set_sel_color(edit, OUT_COLORREF);
            }
            let pad = (12.0 * scale).round() as isize;
            SendMessageW(edit, EM_SETMARGINS, EC_LEFTMARGIN | EC_RIGHTMARGIN, (pad << 16) | pad);
            let prev = SetWindowLongPtrW(edit, GWLP_WNDPROC, edit_subclass_proc as *const () as isize);
            ORIG_EDIT_WNDPROC.store(prev, Ordering::Relaxed);
            HideCaret(edit);
        }

        let mut rc = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        GetClientRect(hwnd, &mut rc);
        MoveWindow(
            edit,
            0,
            0,
            (rc.right - rc.left - sb_w).max(1),
            (rc.bottom - rc.top - status_h).max(1),
            1,
        );

        let font_opts = fontdue::FontSettings {
            scale: 20.0,
            ..fontdue::FontSettings::default()
        };
        let ui_font = fontdue::Font::from_bytes(crate::ui::FONT_BODY_BYTES, font_opts)
            .expect("bundled Inter font");

        let bg_brush = CreateSolidBrush(BG_COLORREF);
        BG_BRUSH.store(bg_brush as isize, Ordering::Relaxed);
        EDIT_HWND.store(edit as isize, Ordering::Relaxed);
        *win_state().lock().unwrap() = Some(WindowState {
            edit,
            is_richedit,
            bg_brush,
            font,
            icon_big,
            icon_small,
            ui_font,
            glyph_cache: std::collections::HashMap::new(),
            total_utf16_len: 0,
            has_commands: false,
            active_cmds: 0,
            user_focused: false,
            timer_on: false,
            tick_on: false,
            hide_deadline: None,
            sb_hover: false,
            sb_dragging: false,
            sb_drag_offset_y: 0.0,
            copy_hover: false,
            copy_rect: (0.0, 0.0, 0.0, 0.0),
            copied_at: None,
            scale,
        });

        if let Some(s) = SHARED.get() {
            *s.hwnd.lock().unwrap() = hwnd as isize;
        }
        flush_events(hwnd);

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_crlf_handles_mixed_endings() {
        assert_eq!(normalize_crlf("a\nb\r\nc\rd"), "a\r\nb\r\nc\r\nd");
        assert_eq!(normalize_crlf("ok\0!"), "ok!");
    }

    #[test]
    fn cap_buffer_trims_to_limit_on_newline() {
        let mut s = "line1\nline2\nline3\nline4\n".to_string();
        assert!(cap_buffer(&mut s, 14));
        assert!(s.len() <= 14);
        assert!(!s.contains("line1"));
        assert!(s.ends_with("line4\n"));
    }

    #[test]
    fn hide_timer_arms_only_after_idle_and_unfocused() {
        assert!(!should_arm_hide_timer(false, 0, false));
        assert!(!should_arm_hide_timer(true, 1, false));
        assert!(!should_arm_hide_timer(true, 0, true));
        assert!(should_arm_hide_timer(true, 0, false));
    }
}
