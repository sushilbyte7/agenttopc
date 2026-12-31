//! Reusable non-stealing dark monospace viewer window for Visible mode `shell.exec`.
//! Runs on its own dedicated UI thread (lazy-started on first Visible command).
//! Never steals keyboard focus (`SW_SHOWNOACTIVATE`), never stacks windows, safely hides
//! on close (`×`), and auto-hides 2 seconds after the last command finishes unless focused.

use crate::config::save_config;
use crate::state::AppState;
use crate::win32::wide;
use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{DeleteObject, HBRUSH, HDC, HFONT};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetClientRect, GetForegroundWindow,
    GetMessageW, GetWindowRect, KillTimer, LoadCursorW, MoveWindow, PostMessageW, RegisterClassW,
    SendMessageW, SetTimer, SetWindowPos, SetWindowTextW, ShowWindow, SystemParametersInfoW,
    TranslateMessage, HWND_TOPMOST, IDC_ARROW, MSG, SPI_GETWORKAREA, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SW_HIDE, SW_SHOWNOACTIVATE, WM_ACTIVATE, WM_CLOSE, WM_DESTROY, WM_SETFONT,
    WM_SIZE, WM_TIMER, WNDCLASSW, WS_CHILD, WS_OVERLAPPEDWINDOW, WS_VISIBLE, WS_VSCROLL,
};

const WM_APP_CONSOLE_FLUSH: u32 = 0x8000 + 70;
const WM_APP_CONSOLE_HIDE: u32 = 0x8000 + 71;
const WM_EXITSIZEMOVE: u32 = 0x0232;
const WM_CTLCOLORSTATIC: u32 = 0x0138;
const WM_CTLCOLOREDIT: u32 = 0x0133;
const TIMER_HIDE_ID: usize = 1;
const HIDE_DELAY_MS: u32 = 2000;
const MAX_BUF_BYTES: usize = 200 * 1024;

// Edit control styles/messages
const ES_MULTILINE: u32 = 0x0004;
const ES_AUTOVSCROLL: u32 = 0x0040;
const ES_READONLY: u32 = 0x0800;
const EM_SETSEL: u32 = 0x00B1;
const EM_REPLACESEL: u32 = 0x00C2;
const EM_SCROLLCARET: u32 = 0x00B7;
const EM_SETLIMITTEXT: u32 = 0x00C5;
const EM_SETMARGINS: u32 = 0x00D3;
const EC_LEFTMARGIN: usize = 0x0001;
const EC_RIGHTMARGIN: usize = 0x0002;

// Dark theme colors (Win32 COLORREF 0x00BBGGRR)
const BG_COLORREF: u32 = 0x000C_0B0B; // #0b0b0c
const FG_COLORREF: u32 = 0x00E4_E4E7; // soft crisp light grey

extern "system" {
    fn CreateSolidBrush(color: u32) -> HBRUSH;
    fn SetTextColor(hdc: HDC, color: u32) -> u32;
    fn SetBkColor(hdc: HDC, color: u32) -> u32;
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

enum ConsoleEvent {
    Begin { header: String },
    Output { text: String },
    End { footer: String },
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

pub fn cap_buffer(buf: &mut String, max_bytes: usize) -> bool {
    if buf.len() <= max_bytes {
        return false;
    }
    let mut cut = buf.len() - max_bytes;
    while cut < buf.len() && !buf.is_char_boundary(cut) {
        cut += 1;
    }
    // Prefer trimming at a clean newline boundary when available
    if let Some(rel) = buf[cut..].find('\n') {
        cut += rel + 1;
    }
    buf.drain(..cut);
    true
}

pub fn begin_command(cmd_preview: &str) {
    let (hh, mm, ss) = local_hms();
    let single = cmd_preview.replace(['\r', '\n'], " ");
    let header = format!("[{:02}:{:02}:{:02}] > {}\r\n", hh, mm, ss, single);
    push_event(ConsoleEvent::Begin { header });
}

pub fn append_output(bytes: &[u8]) {
    if bytes.is_empty() {
        return;
    }
    let lossy = String::from_utf8_lossy(bytes);
    let text = normalize_crlf(&lossy);
    if !text.is_empty() {
        push_event(ConsoleEvent::Output { text });
    }
}

pub fn end_command(exit_code: Option<i32>, timed_out: bool) {
    let footer = if timed_out {
        "\r\n[timed out]\r\n\r\n".to_string()
    } else if let Some(code) = exit_code {
        format!("\r\n[exit {}]\r\n\r\n", code)
    } else {
        "\r\n[finished]\r\n\r\n".to_string()
    };
    push_event(ConsoleEvent::End { footer });
}

struct WindowState {
    edit: HWND,
    bg_brush: HBRUSH,
    font: HFONT,
    buffer: String,
    active_cmds: usize,
    user_focused: bool,
    timer_on: bool,
}

static BG_BRUSH: AtomicIsize = AtomicIsize::new(0);
static EDIT_HWND: AtomicIsize = AtomicIsize::new(0);

unsafe impl Send for WindowState {}

static WIN_STATE: OnceLock<Mutex<Option<WindowState>>> = OnceLock::new();

fn win_state() -> &'static Mutex<Option<WindowState>> {
    WIN_STATE.get_or_init(|| Mutex::new(None))
}

unsafe fn set_hide_timer(hwnd: HWND, st: &mut WindowState, want: bool) {
    if want {
        SetTimer(hwnd, TIMER_HIDE_ID, HIDE_DELAY_MS, None);
        st.timer_on = true;
    } else if st.timer_on {
        KillTimer(hwnd, TIMER_HIDE_ID);
        st.timer_on = false;
    }
}

unsafe fn is_window_or_child_focused(hwnd: HWND, edit: HWND) -> bool {
    let fg = GetForegroundWindow();
    !fg.is_null() && (fg == hwnd || fg == edit)
}

unsafe fn append_text_to_edit(st: &mut WindowState, chunk: &str) {
    let prev_utf16_len = st.buffer.encode_utf16().count();
    st.buffer.push_str(chunk);
    let trimmed = cap_buffer(&mut st.buffer, MAX_BUF_BYTES);
    if trimmed {
        let full_w = wide(&st.buffer);
        SetWindowTextW(st.edit, full_w.as_ptr());
        let end = st.buffer.encode_utf16().count();
        SendMessageW(st.edit, EM_SETSEL, end, end as LPARAM);
    } else {
        let chunk_w = wide(chunk);
        SendMessageW(st.edit, EM_SETSEL, prev_utf16_len, prev_utf16_len as LPARAM);
        SendMessageW(st.edit, EM_REPLACESEL, 0, chunk_w.as_ptr() as LPARAM);
    }
    SendMessageW(st.edit, EM_SCROLLCARET, 0, 0);
}

unsafe fn show_no_activate(hwnd: HWND) {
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
    {
        let Ok(mut guard) = win_state().lock() else {
            return;
        };
        let Some(st) = guard.as_mut() else {
            return;
        };
        for ev in pending {
            match ev {
                ConsoleEvent::Begin { header } => {
                    st.active_cmds += 1;
                    set_hide_timer(hwnd, st, false);
                    need_show = true;
                    append_text_to_edit(st, &header);
                }
                ConsoleEvent::Output { text } => {
                    append_text_to_edit(st, &text);
                }
                ConsoleEvent::End { footer } => {
                    st.active_cmds = st.active_cmds.saturating_sub(1);
                    append_text_to_edit(st, &footer);
                    let focused = st.user_focused || is_window_or_child_focused(hwnd, st.edit);
                    if st.active_cmds == 0 && !focused {
                        set_hide_timer(hwnd, st, true);
                    }
                }
            }
        }
    }
    if need_show {
        show_no_activate(hwnd);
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
                MoveWindow(
                    edit,
                    0,
                    0,
                    (rc.right - rc.left).max(1),
                    (rc.bottom - rc.top).max(1),
                    1,
                );
            }
            0
        }
        WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT => {
            let hdc = wparam as HDC;
            SetTextColor(hdc, FG_COLORREF);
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
                    } else if st.active_cmds == 0 {
                        set_hide_timer(hwnd, st, true);
                    }
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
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
        let cls = wide("AgentToPCConsoleView");
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(console_wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: std::ptr::null_mut(),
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
            0,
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
        let font_h = -(15.0 * scale).round() as i32;
        let font_name = wide("Consolas");
        let font = CreateFontW(
            font_h,
            0,
            0,
            0,
            400, // FW_NORMAL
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

        let edit = CreateWindowExW(
            0,
            wide("EDIT").as_ptr(),
            wide("").as_ptr(),
            WS_CHILD | WS_VISIBLE | WS_VSCROLL | ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL,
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
            let pad = (10.0 * scale).round() as isize;
            SendMessageW(edit, EM_SETMARGINS, EC_LEFTMARGIN | EC_RIGHTMARGIN, (pad << 16) | pad);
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
            (rc.right - rc.left).max(1),
            (rc.bottom - rc.top).max(1),
            1,
        );

        let bg_brush = CreateSolidBrush(BG_COLORREF);
        BG_BRUSH.store(bg_brush as isize, Ordering::Relaxed);
        EDIT_HWND.store(edit as isize, Ordering::Relaxed);
        *win_state().lock().unwrap() = Some(WindowState {
            edit,
            bg_brush,
            font,
            buffer: String::with_capacity(16 * 1024),
            active_cmds: 0,
            user_focused: false,
            timer_on: false,
        });

        if let Some(s) = SHARED.get() {
            *s.hwnd.lock().unwrap() = hwnd as isize;
        }
        // Drain any events queued while the window was being created.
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
}
