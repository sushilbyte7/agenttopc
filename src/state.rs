use crate::config::{
    config_path, default_approved_folder, exe_dir, load_config_checked, new_pairing_code,
    old_appdata_config_paths, save_config, Config,
};
use std::collections::{HashMap, VecDeque};
use std::fs::{create_dir_all, remove_file};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

pub const PAUSED_ERROR: &str = "Paused by the user on this PC. \
All agent actions are blocked until the user resumes.";

#[derive(Clone)]
pub struct CapturedFrame {
    pub data: Arc<Vec<u8>>,
    pub format: &'static str,
    pub width: u32,
    pub height: u32,
    pub captured_at: Instant,
    pub seq: u64,
    pub capture_path: &'static str,
}

pub struct FrameSlot {
    pub frame: Option<CapturedFrame>,
    pub next_seq: u64,
}

pub struct AuthRateLimiter {
    pub failures: HashMap<String, Vec<Instant>>,
    pub blocked_until: HashMap<String, Instant>,
}

impl AuthRateLimiter {
    pub fn new() -> Self {
        Self {
            failures: HashMap::new(),
            blocked_until: HashMap::new(),
        }
    }

    pub fn is_blocked(&mut self, ip: &str) -> bool {
        if let Some(until) = self.blocked_until.get(ip) {
            if Instant::now() < *until {
                return true;
            }
            self.blocked_until.remove(ip);
        }
        false
    }

    pub fn record_success(&mut self, ip: &str) {
        self.failures.remove(ip);
    }

    /// Returns true if this IP just got blocked (10 failures within 60s).
    pub fn record_failure(&mut self, ip: &str) -> bool {
        let now = Instant::now();
        let entry = self.failures.entry(ip.to_string()).or_default();
        entry.retain(|t| now.duration_since(*t).as_secs() < 60);
        entry.push(now);
        if entry.len() >= 10 {
            entry.clear();
            self.blocked_until
                .insert(ip.to_string(), now + std::time::Duration::from_secs(60));
            return true;
        }
        false
    }
}

#[derive(Clone, Debug)]
pub struct UpdateInfo {
    pub version: String,
    pub html_url: String,
    pub download_url: String,
    pub checksums_url: Option<String>,
    pub size: u64,
    pub published_at: String,
    pub body: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseCategory {
    pub title: String,
    pub items: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseNotes {
    pub version: String,
    pub date: String,
    pub html_url: String,
    pub categories: Vec<ReleaseCategory>,
    pub is_bundled_fallback: bool,
}

#[derive(Clone, Debug)]
pub enum WhatsNewState {
    Idle,
    Loading,
    Ready(ReleaseNotes),
}

#[derive(Clone, Debug)]
pub enum UpdateStatus {
    Idle,
    Checking,
    UpToDate,
    Available(UpdateInfo),
    Downloading {
        version: String,
        downloaded: u64,
        total: u64,
    },
    Error(String),
}

pub struct AppState {
    pub cfg: Mutex<Config>,
    pub server_running: AtomicBool,
    pub sharing_paused: AtomicBool,
    pub quitting: AtomicBool,
    pub frame_width: AtomicU32,
    pub frame_quality: AtomicU32,
    pub frame_fps_target: AtomicU32,
    pub stream_fps: AtomicU32,
    pub frame_calls: AtomicU64,
    pub last_frame_poll_ms: AtomicU64,
    pub latest_frame: Mutex<FrameSlot>,
    pub frame_cond: Condvar,
    pub capture_wake: (Mutex<bool>, Condvar),
    pub auth_limiter: Mutex<AuthRateLimiter>,
    pub logs: Mutex<VecDeque<String>>,
    pub log_version: AtomicU64,
    pub log_dirty: AtomicBool,
    pub log_last_notify_ms: AtomicU64,
    pub start_instant: Instant,
    pub ui_hwnd: Mutex<isize>,
    pub border_hwnd: Mutex<isize>,
    pub pill_hwnd: Mutex<isize>,
    /// Live top-edge cutout span (physical screen X) owned by the pill window so
    /// border.rs never draws bezel or glow behind/under the pill.
    pub pill_cutout_active: AtomicBool,
    pub pill_cutout_left: AtomicI32,
    pub pill_cutout_right: AtomicI32,
    pub server_handle: Mutex<Option<Arc<tiny_http::Server>>>,
    pub cached_ips: Mutex<Vec<String>>,
    pub update_status: Mutex<UpdateStatus>,
    pub available_update: Mutex<Option<UpdateInfo>>,
    pub whats_new: Mutex<WhatsNewState>,
    pub cached_release_notes: Mutex<Option<ReleaseNotes>>,
    /// True if launched silently with Windows (--autostart/--tray) and dashboard hasn't opened yet.
    pub started_hidden: AtomicBool,
    /// Live action label shown on the notch in Visible mode (cleared after brief hold).
    pub current_action: Mutex<Option<(String, Instant)>>,
    /// Warning surfaced in UI/log if existing config file was damaged on load (file left untouched).
    pub config_warning: Mutex<Option<String>>,
}

pub const WM_APP_REFRESH: u32 = 0x8000 + 42;
pub const WM_APP_BORDER_SYNC: u32 = 0x8000 + 43;
pub const WM_APP_PILL_SYNC: u32 = 0x8000 + 44;
pub const WM_APP_LOG_FLUSH: u32 = 0x8000 + 45;
pub const WM_APP_SHOW_UPDATE: u32 = 0x8000 + 46;

impl AppState {
    pub fn new() -> Arc<Self> {
        let (cfg, warn) = load_config_checked();
        Arc::new(Self {
            cfg: Mutex::new(cfg),
            server_running: AtomicBool::new(false),
            sharing_paused: AtomicBool::new(false),
            quitting: AtomicBool::new(false),
            frame_width: AtomicU32::new(1280),
            frame_quality: AtomicU32::new(55),
            frame_fps_target: AtomicU32::new(10),
            stream_fps: AtomicU32::new(0),
            frame_calls: AtomicU64::new(0),
            last_frame_poll_ms: AtomicU64::new(0),
            latest_frame: Mutex::new(FrameSlot {
                frame: None,
                next_seq: 1,
            }),
            frame_cond: Condvar::new(),
            capture_wake: (Mutex::new(false), Condvar::new()),
            auth_limiter: Mutex::new(AuthRateLimiter::new()),
            logs: Mutex::new(VecDeque::with_capacity(400)),
            log_version: AtomicU64::new(0),
            log_dirty: AtomicBool::new(false),
            log_last_notify_ms: AtomicU64::new(0),
            start_instant: Instant::now(),
            ui_hwnd: Mutex::new(0),
            border_hwnd: Mutex::new(0),
            pill_hwnd: Mutex::new(0),
            pill_cutout_active: AtomicBool::new(false),
            pill_cutout_left: AtomicI32::new(0),
            pill_cutout_right: AtomicI32::new(0),
            server_handle: Mutex::new(None),
            cached_ips: Mutex::new(Vec::new()),
            update_status: Mutex::new(UpdateStatus::Idle),
            available_update: Mutex::new(None),
            whats_new: Mutex::new(WhatsNewState::Idle),
            cached_release_notes: Mutex::new(None),
            started_hidden: AtomicBool::new(false),
            current_action: Mutex::new(None),
            config_warning: Mutex::new(warn),
        })
    }

    pub fn is_visible_mode(&self) -> bool {
        self.cfg.lock().unwrap().visible_mode
    }

    pub fn set_action(&self, label: impl Into<String>) {
        if !self.is_visible_mode() {
            return;
        }
        *self.current_action.lock().unwrap() = Some((label.into(), Instant::now()));
        self.notify_pill();
    }

    pub fn finish_action(&self) {
        if !self.is_visible_mode() {
            return;
        }
        // Reset timestamp so notch keeps the plain-word label readable briefly before reverting.
        if let Some(slot) = self.current_action.lock().unwrap().as_mut() {
            slot.1 = Instant::now();
        }
        self.notify_pill();
    }

    pub fn log(&self, msg: impl AsRef<str>) {
        let (hh, mm, ss, _ymd) = format_now();
        let line = format!("{:02}:{:02}:{:02}  {}", hh, mm, ss, msg.as_ref());
        {
            let mut logs = self.logs.lock().unwrap();
            if logs.len() >= 400 {
                logs.pop_front();
            }
            logs.push_back(line);
        }
        self.log_version.fetch_add(1, Ordering::Relaxed);
        self.log_dirty.store(true, Ordering::Release);
        // Activity log is strictly in-memory for the current session only (never persisted to disk).
        // Coalesce/throttle log UI notifications to ~12 Hz (80ms) so rapid tool calls never stall on repaints.
        let now_ms = self.start_instant.elapsed().as_millis() as u64;
        let last_ms = self.log_last_notify_ms.load(Ordering::Relaxed);
        if now_ms.saturating_sub(last_ms) >= 80
            && self
                .log_last_notify_ms
                .compare_exchange(last_ms, now_ms, Ordering::AcqRel, Ordering::Relaxed)
                .is_ok()
        {
            self.notify_ui(WM_APP_LOG_FLUSH);
        }
    }

    /// Delete any legacy or leftover activity-log.txt in agent/config/exe folders.
    pub fn delete_legacy_activity_logs(&self) {
        let mut dirs: Vec<PathBuf> = Vec::new();
        dirs.push(PathBuf::from(self.cfg.lock().unwrap().approved_folder.clone()));
        dirs.push(PathBuf::from(default_approved_folder()));
        if let Some(p) = config_path().parent() {
            dirs.push(p.to_path_buf());
        }
        for old_cfg in old_appdata_config_paths() {
            if let Some(p) = old_cfg.parent() {
                dirs.push(p.to_path_buf());
            }
        }
        if let Ok(home) = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")) {
            // Migration: remove leftover activity-log.txt from legacy approved folders.
            dirs.push(PathBuf::from(&home).join("MuseConnectFiles"));
            dirs.push(PathBuf::from(&home).join("UniversalBridgeFiles"));
        }
        dirs.push(exe_dir());
        for dir in dirs {
            let p = dir.join("activity-log.txt");
            if p.exists() {
                let _ = remove_file(p);
            }
        }
    }

    /// Stop server and turn EVERY permission OFF without rotating pairing code (notch red Stop).
    pub fn stop_without_rotate(&self, source: &str) {
        self.sharing_paused.store(false, Ordering::SeqCst);
        {
            let mut cfg = self.cfg.lock().unwrap();
            for key in [
                "files",
                "apps",
                "device",
                "screen_control",
                "screen_sharing",
                "power",
                "shell",
            ] {
                cfg.permissions.set(key, false);
            }
            save_config(&cfg);
        }
        crate::server::stop_server(self);
        self.clear_frame();
        self.log(format!(
            "Stopped ({}) — permissions off, pairing code kept",
            source
        ));
        self.notify_border();
        self.notify_pill();
        self.notify_ui(WM_APP_REFRESH);
    }

    /// Saves current enabled permissions as a reusable preset (never includes `power`).
    pub fn save_permission_preset(&self) -> usize {
        let mut cfg = self.cfg.lock().unwrap();
        let mut preset = cfg.permissions.clone();
        preset.power = false; // Remote Power always requires its red confirmation popup.
        let count = [
            preset.screen_sharing,
            preset.screen_control,
            preset.files,
            preset.apps,
            preset.device,
            preset.shell,
        ]
        .iter()
        .filter(|&&b| b)
        .count();
        cfg.saved_preset = Some(preset);
        save_config(&cfg);
        drop(cfg);
        self.log(format!("Saved preset ({} on)", count));
        self.notify_ui(WM_APP_REFRESH);
        count
    }

    /// Applies saved permission preset in one click (never turns `power` ON).
    pub fn apply_permission_preset(&self) -> Option<usize> {
        let (count, sharing_on) = {
            let mut cfg = self.cfg.lock().unwrap();
            let preset = cfg.saved_preset.clone()?;
            for key in [
                "screen_sharing",
                "screen_control",
                "files",
                "apps",
                "device",
                "shell",
            ] {
                cfg.permissions.set(key, preset.get(key));
            }
            let c = [
                preset.screen_sharing,
                preset.screen_control,
                preset.files,
                preset.apps,
                preset.device,
                preset.shell,
            ]
            .iter()
            .filter(|&&b| b)
            .count();
            save_config(&cfg);
            (c, cfg.permissions.screen_sharing)
        };
        if !sharing_on {
            self.sharing_paused.store(false, Ordering::SeqCst);
            self.clear_frame();
        }
        self.log(format!("Applied preset ({} on)", count));
        self.notify_border();
        self.notify_pill();
        self.notify_ui(WM_APP_REFRESH);
        Some(count)
    }

    /// Returns true if the 6 non-power permissions currently match the saved preset.
    pub fn preset_matches_current(&self) -> bool {
        let cfg = self.cfg.lock().unwrap();
        let Some(ref preset) = cfg.saved_preset else {
            return false;
        };
        [
            "screen_sharing",
            "screen_control",
            "files",
            "apps",
            "device",
            "shell",
        ]
        .iter()
        .all(|k| cfg.permissions.get(k) == preset.get(k))
    }

    /// Turns all 7 permissions OFF without disconnecting, rotating the pairing code,
    /// or erasing the saved preset.
    pub fn turn_all_perms_off(&self) {
        {
            let mut cfg = self.cfg.lock().unwrap();
            for key in [
                "screen_sharing",
                "screen_control",
                "files",
                "apps",
                "device",
                "shell",
                "power",
            ] {
                cfg.permissions.set(key, false);
            }
            save_config(&cfg);
        }
        self.sharing_paused.store(false, Ordering::SeqCst);
        self.clear_frame();
        self.log("All permissions turned off — connection and pairing code kept");
        self.notify_border();
        self.notify_pill();
        self.notify_ui(WM_APP_REFRESH);
    }

    /// Turn EVERY permission OFF, clear paused, stop server, clear frames, and rotate pairing code.
    pub fn emergency_disconnect(&self, source: &str) {
        self.sharing_paused.store(false, Ordering::SeqCst);
        {
            let mut cfg = self.cfg.lock().unwrap();
            for key in [
                "files",
                "apps",
                "device",
                "screen_control",
                "screen_sharing",
                "power",
                "shell",
            ] {
                cfg.permissions.set(key, false);
            }
            cfg.pairing_code = new_pairing_code();
            save_config(&cfg);
        }
        crate::server::stop_server(self);
        self.clear_frame();
        self.log(format!(
            "Emergency disconnect ({}) — permissions off, pairing code changed",
            source
        ));
        self.notify_border();
        self.notify_pill();
        self.notify_ui(WM_APP_REFRESH);
    }

    pub fn notify_ui(&self, msg: u32) {
        let hwnd = *self.ui_hwnd.lock().unwrap();
        if hwnd != 0 {
            unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(
                    hwnd as _, msg, 0, 0,
                );
            }
        }
    }

    pub fn notify_border(&self) {
        let hwnd = *self.border_hwnd.lock().unwrap();
        if hwnd != 0 {
            unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(
                    hwnd as _,
                    WM_APP_BORDER_SYNC,
                    0,
                    0,
                );
            }
        }
    }

    pub fn notify_pill(&self) {
        let hwnd = *self.pill_hwnd.lock().unwrap();
        if hwnd != 0 {
            unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(
                    hwnd as _,
                    WM_APP_PILL_SYNC,
                    0,
                    0,
                );
            }
        }
    }

    pub fn perm(&self, name: &str) -> bool {
        self.cfg.lock().unwrap().permissions.get(name)
    }

    pub fn set_perm(&self, name: &str, value: bool) {
        {
            let mut cfg = self.cfg.lock().unwrap();
            cfg.permissions.set(name, value);
            save_config(&cfg);
        }
        let friendly = match name {
            "screen_sharing" => "Screen Sharing",
            "screen_control" => "Screen Control",
            "files" => "File Access",
            "apps" => "App Launch",
            "device" => "Device Info",
            "shell" => "Shell Commands",
            "power" => "Remote Power",
            other => other,
        };
        self.log(format!(
            "{} turned {}",
            friendly,
            if value { "on" } else { "off" }
        ));
        if name == "screen_sharing" {
            if !value {
                self.sharing_paused.store(false, Ordering::SeqCst);
                self.clear_frame();
            }
            self.notify_border();
            self.notify_pill();
        }
        self.notify_ui(WM_APP_REFRESH);
    }

    pub fn set_sharing_paused(&self, paused: bool, source: &str) {
        self.sharing_paused.store(paused, Ordering::SeqCst);
        if paused {
            self.clear_frame();
            self.log(format!("Paused — all agent requests blocked ({})", source));
        } else {
            self.log(format!("Resumed — agent requests allowed ({})", source));
        }
        self.notify_border();
        self.notify_pill();
        self.notify_ui(WM_APP_REFRESH);
    }

    pub fn clear_frame(&self) {
        {
            let mut slot = self.latest_frame.lock().unwrap();
            slot.frame = None;
        }
        self.stream_fps.store(0, Ordering::Relaxed);
        self.frame_cond.notify_all();
    }

    /// Wakes the single-owner background capture thread immediately (e.g. on first poll after idle).
    pub fn wake_capture(&self) {
        let (lock, cvar) = &self.capture_wake;
        if let Ok(mut pending) = lock.lock() {
            *pending = true;
            cvar.notify_all();
        }
    }

    pub fn regenerate_code(&self) -> String {
        let code = new_pairing_code();
        {
            let mut cfg = self.cfg.lock().unwrap();
            cfg.pairing_code = code.clone();
            save_config(&cfg);
        }
        self.log("Pairing code changed");
        self.notify_ui(WM_APP_REFRESH);
        code
    }

    pub fn pairing_code(&self) -> String {
        self.cfg.lock().unwrap().pairing_code.clone()
    }

    pub fn mark_setup_seen(&self) {
        let mut cfg = self.cfg.lock().unwrap();
        if !cfg.setup_seen {
            cfg.setup_seen = true;
            save_config(&cfg);
        }
    }

    pub fn mark_agent_connected(&self) {
        let changed = {
            let mut cfg = self.cfg.lock().unwrap();
            if !cfg.has_connected {
                cfg.has_connected = true;
                save_config(&cfg);
                true
            } else {
                false
            }
        };
        if changed {
            self.notify_ui(WM_APP_REFRESH);
        }
    }

    pub fn approved_folder(&self) -> String {
        let folder = self.cfg.lock().unwrap().approved_folder.clone();
        let _ = create_dir_all(&folder);
        let welcome = Path::new(&folder).join("welcome.txt");
        if !welcome.exists() {
            let _ = std::fs::write(
                welcome,
                format!(
                    "{} approved folder.\nOnly files in this folder can be listed/read by the AI.\n",
                    crate::config::APP_NAME
                ),
            );
        }
        folder
    }
}

fn format_now() -> (u32, u32, u32, String) {
    // Use Windows GetLocalTime for accurate local timestamps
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
    if st.year == 0 {
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        return (
            ((secs / 3600) % 24) as u32,
            ((secs / 60) % 60) as u32,
            (secs % 60) as u32,
            "1970-01-01".to_string(),
        );
    }
    (
        st.hour as u32,
        st.minute as u32,
        st.second as u32,
        format!("{:04}-{:02}-{:02}", st.year, st.month, st.day),
    )
}
