#![windows_subsystem = "windows"]

mod border;
mod config;
mod console_view;
mod dxgi;
mod pill;
mod server;
mod state;
mod tools;
mod ui;
mod updater;
mod win32;

use config::{APP_ID, APP_NAME};
use state::AppState;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::thread;
use win32::wide;
use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
};
use windows_sys::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, FindWindowW, GetMessageW, SetForegroundWindow, ShowWindow, TranslateMessage,
    MSG, SW_RESTORE, SW_SHOW, WM_HOTKEY,
};

fn spawn_killswitch_hotkey(state: Arc<AppState>) {
    thread::spawn(move || unsafe {
        const VK_K: u32 = 0x4B;
        if RegisterHotKey(
            std::ptr::null_mut(),
            1,
            MOD_CONTROL | MOD_ALT | MOD_NOREPEAT,
            VK_K,
        ) == 0
        {
            state.log("Kill switch shortcut (Ctrl+Alt+K) could not be registered");
            return;
        }
        state.log("Kill switch active — Ctrl+Alt+K closes the app");
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            if msg.message == WM_HOTKEY {
                state.quitting.store(true, Ordering::SeqCst);
                state.sharing_paused.store(true, Ordering::SeqCst);
                state.set_perm("screen_control", false);
                state.set_perm("screen_sharing", false);
                server::stop_server(&state);
                state.delete_legacy_activity_logs();
                state.log("Kill switch (Ctrl+Alt+K) — closing app");
                let hwnd = *state.ui_hwnd.lock().unwrap();
                if hwnd != 0 {
                    windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(hwnd as _, 0x0010 /* WM_CLOSE */, 0, 0);
                }
                let bh = *state.border_hwnd.lock().unwrap();
                if bh != 0 {
                    windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(bh as _, 0x0010, 0, 0);
                }
                let ph = *state.pill_hwnd.lock().unwrap();
                if ph != 0 {
                    windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(ph as _, 0x0010, 0, 0);
                }
                std::process::exit(0);
            }
        }
    });
}

fn main() {
    unsafe {
        // Per-monitor V2 DPI awareness before creating any window
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        // Explicit Windows AppUserModelID for taskbar icon grouping
        let _ = SetCurrentProcessExplicitAppUserModelID(wide(APP_ID).as_ptr());
    }

    let started_hidden = std::env::args().any(|a| {
        matches!(a.as_str(), "--autostart" | "--tray" | "--minimized")
    });
    let updated_relaunch = std::env::args().any(|a| a == "--updated");

    // Single-instance guard:
    // - After self-update (`--updated`), wait up to ~3.5s for the old process to exit and release
    //   the mutex so the new EXE never aborts during the handoff.
    // - On a normal double-launch, focus the existing dashboard and exit cleanly.
    let _single_instance = unsafe {
        let max_attempts = if updated_relaunch { 35 } else { 1 };
        let mut handle = std::ptr::null_mut();
        for attempt in 0..max_attempts {
            let h = CreateMutexW(
                std::ptr::null(),
                0,
                wide("Local\\AgentToPCDesktopAgentSingleInstance").as_ptr(),
            );
            if !h.is_null() && GetLastError() == ERROR_ALREADY_EXISTS {
                windows_sys::Win32::Foundation::CloseHandle(h);
                if updated_relaunch && attempt + 1 < max_attempts {
                    std::thread::sleep(std::time::Duration::from_millis(100));
                    continue;
                }
                let existing =
                    FindWindowW(wide("AgentToPCRustDashboard").as_ptr(), std::ptr::null());
                if !existing.is_null() {
                    ShowWindow(existing, SW_SHOW);
                    ShowWindow(existing, SW_RESTORE);
                    SetForegroundWindow(existing);
                }
                return;
            }
            handle = h;
            break;
        }
        handle
    };
    updater::cleanup_old_exe();
    let state = AppState::new();
    console_view::set_app_state(state.clone());
    if let Some(warn) = state.config_warning.lock().unwrap().clone() {
        state.log(format!("Warning: {}", warn));
    }
    state.started_hidden.store(started_hidden, Ordering::SeqCst);
    // Migrate legacy autostart entry names; create AgentToPCAgent only if enabled.
    config::migrate_autostart(&state.cfg.lock().unwrap());
    state.delete_legacy_activity_logs();
    let _ = state.approved_folder();
    state.log(format!("{} started", APP_NAME));

    // Cache local/Tailscale IPs immediately on startup (never spawn ipconfig in WM_PAINT)
    *state.cached_ips.lock().unwrap() = win32::local_ips();

    // Auto-refresh IPs in background so Wi-Fi / Tailscale / sleep-wake changes show up without restart.
    {
        let st_ip = state.clone();
        thread::spawn(move || {
            while !st_ip.quitting.load(Ordering::SeqCst) {
                for _ in 0..10 {
                    if st_ip.quitting.load(Ordering::SeqCst) {
                        return;
                    }
                    thread::sleep(std::time::Duration::from_millis(500));
                }
                let fresh = win32::local_ips();
                let changed = {
                    let mut cur = st_ip.cached_ips.lock().unwrap();
                    if *cur != fresh {
                        *cur = fresh;
                        true
                    } else {
                        false
                    }
                };
                if changed {
                    st_ip.notify_ui(state::WM_APP_REFRESH);
                }
            }
        });
    }

    // Bridge always starts DISCONNECTED until the user manually clicks Connect.
    // Start background capture worker (idle until screen_sharing is ON).
    server::start_capture_thread(state.clone());

    // Start silent update check scheduler (startup + every 24h when enabled)
    updater::start_update_scheduler(state.clone());

    // Register global Ctrl+Alt+K kill switch hotkey
    spawn_killswitch_hotkey(state.clone());

    // Create screen border overlay + floating pill bar + dashboard glass window
    let _border = border::create_border_window(state.clone());
    let _pill = pill::create_pill_window(state.clone());
    let _dash = ui::create_dashboard_window(state.clone());
    state.log("Dashboard ready");

    // Win32 message loop
    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
