use crate::config::{APP_NAME, VERSION};
use crate::server::stop_server;
use crate::state::{AppState, UpdateInfo, UpdateStatus, WM_APP_REFRESH};
use serde_json::Value;
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

const DEFAULT_API_URL: &str =
    "https://api.github.com/repos/sushilbyte7/muse-connect/releases/latest";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const ASSET_NAME: &str = "MuseConnect.exe";

fn api_url() -> String {
    std::env::var("MUSE_UPDATE_API_URL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_API_URL.to_string())
}

pub fn cleanup_old_exe() {
    if let Ok(exe) = std::env::current_exe() {
        let old = PathBuf::from(format!("{}.old", exe.to_string_lossy()));
        if old.exists() {
            let _ = fs::remove_file(old);
        }
    }
}

fn parse_version(raw: &str) -> Vec<u64> {
    let clean = raw.trim().trim_start_matches(['v', 'V']);
    // Ignore pre-release suffixes like "-beta" after numeric parts
    let main = clean.split('-').next().unwrap_or(clean);
    main.split('.')
        .map(|p| p.trim().parse::<u64>().unwrap_or(0))
        .collect()
}

pub fn is_newer_version(candidate: &str, current: &str) -> bool {
    let a = parse_version(candidate);
    let b = parse_version(current);
    let n = a.len().max(b.len());
    for i in 0..n {
        let av = *a.get(i).unwrap_or(&0);
        let bv = *b.get(i).unwrap_or(&0);
        if av != bv {
            return av > bv;
        }
    }
    false
}

fn fetch_latest_release() -> Result<Option<UpdateInfo>, String> {
    let url = api_url();
    let ua = format!("{}/{}", APP_NAME.replace(' ', ""), VERSION);
    let out = Command::new("curl.exe")
        .args([
            "-sSL",
            "--fail",
            "--max-time",
            "15",
            "-A",
            &ua,
            "-H",
            "Accept: application/vnd.github+json",
            &url,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("Could not start update check: {}", e))?;
    if !out.status.success() {
        return Err("Update check failed (network or server error).".to_string());
    }
    let body = String::from_utf8_lossy(&out.stdout);
    let v: Value =
        serde_json::from_str(&body).map_err(|_| "Invalid release response.".to_string())?;
    let tag = v
        .get("tag_name")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .trim();
    if tag.is_empty() {
        return Err("Release response missing tag_name.".to_string());
    }
    let ver_clean = tag.trim_start_matches(['v', 'V']).to_string();
    if !is_newer_version(&ver_clean, VERSION) {
        return Ok(None);
    }
    let html_url = v
        .get("html_url")
        .and_then(|x| x.as_str())
        .unwrap_or("https://github.com/sushilbyte7/muse-connect/releases/latest")
        .to_string();
    let assets = v
        .get("assets")
        .and_then(|x| x.as_array())
        .ok_or_else(|| "Release has no assets.".to_string())?;
    let asset = assets
        .iter()
        .find(|a| {
            a.get("name")
                .and_then(|n| n.as_str())
                .map(|n| n.eq_ignore_ascii_case(ASSET_NAME))
                .unwrap_or(false)
        })
        .ok_or_else(|| format!("Release {} does not contain {}.", tag, ASSET_NAME))?;
    let download_url = asset
        .get("browser_download_url")
        .and_then(|x| x.as_str())
        .ok_or_else(|| "Release asset missing download URL.".to_string())?
        .to_string();
    let size = asset.get("size").and_then(|x| x.as_u64()).unwrap_or(0);
    Ok(Some(UpdateInfo {
        version: ver_clean,
        html_url,
        download_url,
        size,
    }))
}

/// Perform one silent update check in the background. No popups on failure or latest.
pub fn check_now_async(state: Arc<AppState>, silent: bool) {
    {
        let mut st = state.update_status.lock().unwrap();
        if matches!(*st, UpdateStatus::Checking | UpdateStatus::Downloading { .. }) {
            return;
        }
        *st = UpdateStatus::Checking;
    }
    state.notify_ui(WM_APP_REFRESH);

    thread::spawn(move || match fetch_latest_release() {
        Ok(Some(info)) => {
            *state.available_update.lock().unwrap() = Some(info.clone());
            *state.update_status.lock().unwrap() = UpdateStatus::Available(info.clone());
            state.log(format!("Update available: {} {}", APP_NAME, info.version));
            state.notify_ui(WM_APP_REFRESH);
        }
        Ok(None) => {
            *state.available_update.lock().unwrap() = None;
            *state.update_status.lock().unwrap() = UpdateStatus::UpToDate;
            state.notify_ui(WM_APP_REFRESH);
        }
        Err(e) => {
            if silent {
                *state.update_status.lock().unwrap() = UpdateStatus::Idle;
            } else {
                *state.update_status.lock().unwrap() = UpdateStatus::Error(e.clone());
            }
            state.log(format!("Update check skipped: {}", e));
            state.notify_ui(WM_APP_REFRESH);
        }
    });
}

/// Starts silent startup + 24-hour update check loop (respects `check_updates` toggle).
pub fn start_update_scheduler(state: Arc<AppState>) {
    thread::spawn(move || {
        // Brief startup delay so dashboard renders first
        thread::sleep(Duration::from_secs(2));
        loop {
            let enabled = state.cfg.lock().unwrap().check_updates;
            if enabled {
                check_now_async(state.clone(), true);
            }
            // Check again in 24 hours (sleep in short chunks to exit promptly)
            for _ in 0..(24 * 60) {
                if state.quitting.load(Ordering::SeqCst) {
                    return;
                }
                thread::sleep(Duration::from_secs(60));
            }
        }
    });
}

/// Downloads, size-verifies, replaces running EXE via `.old` rename, relaunches, and exits.
/// On any failure, keeps old EXE running with a clear error message and leaves no broken state.
pub fn download_and_install_async(state: Arc<AppState>) {
    let info = match state.available_update.lock().unwrap().clone() {
        Some(i) => i,
        None => return,
    };
    {
        let mut st = state.update_status.lock().unwrap();
        if matches!(*st, UpdateStatus::Downloading { .. }) {
            return;
        }
        *st = UpdateStatus::Downloading {
            version: info.version.clone(),
            downloaded: 0,
            total: info.size,
        };
    }
    state.notify_ui(WM_APP_REFRESH);

    thread::spawn(move || {
        let exe = match std::env::current_exe() {
            Ok(p) => p,
            Err(e) => {
                *state.update_status.lock().unwrap() =
                    UpdateStatus::Error(format!("Cannot locate running EXE: {}", e));
                state.notify_ui(WM_APP_REFRESH);
                return;
            }
        };
        let temp_path = PathBuf::from(format!("{}.update.tmp", exe.to_string_lossy()));
        let old_path = PathBuf::from(format!("{}.old", exe.to_string_lossy()));
        let _ = fs::remove_file(&temp_path);

        // Background progress watcher
        let stop_watch = Arc::new(AtomicBool::new(false));
        let stop_w = stop_watch.clone();
        let tp_w = temp_path.clone();
        let st_w = state.clone();
        let ver_w = info.version.clone();
        let total_w = info.size;
        let watcher = thread::spawn(move || {
            while !stop_w.load(Ordering::Relaxed) {
                let got = fs::metadata(&tp_w).map(|m| m.len()).unwrap_or(0);
                *st_w.update_status.lock().unwrap() = UpdateStatus::Downloading {
                    version: ver_w.clone(),
                    downloaded: got,
                    total: total_w,
                };
                st_w.notify_ui(WM_APP_REFRESH);
                thread::sleep(Duration::from_millis(120));
            }
        });

        let ua = format!("{}/{}", APP_NAME.replace(' ', ""), VERSION);
        let dl = Command::new("curl.exe")
            .args([
                "-sSL",
                "--fail",
                "--max-time",
                "180",
                "-A",
                &ua,
                "-o",
                &temp_path.to_string_lossy(),
                &info.download_url,
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .output();

        stop_watch.store(true, Ordering::Relaxed);
        let _ = watcher.join();

        let fail = |msg: String| {
            let _ = fs::remove_file(&temp_path);
            state.log(format!("Update failed: {}", msg));
            *state.update_status.lock().unwrap() = UpdateStatus::Error(msg);
            state.notify_ui(WM_APP_REFRESH);
        };

        let out = match dl {
            Ok(o) => o,
            Err(e) => {
                fail(format!("Download failed to start: {}", e));
                return;
            }
        };
        if !out.status.success() {
            fail("Download failed (check connection or release URL).".to_string());
            return;
        }

        let got_size = fs::metadata(&temp_path).map(|m| m.len()).unwrap_or(0);
        if got_size < 1024 {
            fail("Downloaded file is too small or empty.".to_string());
            return;
        }
        if info.size > 0 && got_size != info.size {
            fail(format!(
                "Size mismatch: got {} bytes, expected {} bytes.",
                got_size, info.size
            ));
            return;
        }
        // Verify PE "MZ" header so an HTML error page can never replace the EXE
        let mut is_pe = false;
        if let Ok(bytes) = fs::read(&temp_path) {
            is_pe = bytes.len() >= 2 && bytes[0] == b'M' && bytes[1] == b'Z';
        }
        if !is_pe {
            fail("Downloaded file is not a valid Windows executable.".to_string());
            return;
        }

        // Rename running EXE -> .old, move temp -> running EXE, relaunch, exit old process
        let _ = fs::remove_file(&old_path);
        if let Err(e) = fs::rename(&exe, &old_path) {
            fail(format!("Could not prepare update swap: {}", e));
            return;
        }
        if let Err(e) = fs::rename(&temp_path, &exe) {
            // Cross-volume fallback
            if fs::copy(&temp_path, &exe).is_err() {
                let _ = fs::rename(&old_path, &exe);
                fail(format!("Could not install new EXE (rolled back): {}", e));
                return;
            }
            let _ = fs::remove_file(&temp_path);
        }

        state.log(format!(
            "Updated to {} {}. Relaunching...",
            APP_NAME, info.version
        ));
        state.quitting.store(true, Ordering::SeqCst);
        stop_server(&state);

        // Relaunch new EXE cleanly
        if let Err(e) = Command::new(&exe).spawn() {
            // Roll back so user is never left without a working app
            let _ = fs::remove_file(&exe);
            let _ = fs::rename(&old_path, &exe);
            fail(format!("Relaunch failed (rolled back): {}", e));
            return;
        }

        std::process::exit(0);
    });
}
