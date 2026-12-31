use crate::config::{APP_NAME, VERSION};
use crate::server::stop_server;
use crate::state::{
    AppState, ReleaseCategory, ReleaseNotes, UpdateInfo, UpdateStatus, WhatsNewState,
    WM_APP_REFRESH, WM_APP_SHOW_UPDATE,
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

const DEFAULT_API_URL: &str =
    "https://api.github.com/repos/sushilbyte7/agenttopc/releases/latest";
const ALLOWED_DOWNLOAD_PREFIX: &str =
    "https://github.com/sushilbyte7/agenttopc/releases/download/";
const DEFAULT_RELEASES_PAGE: &str = "https://github.com/sushilbyte7/agenttopc/releases/latest";
const BUNDLED_CHANGES_MD: &str = include_str!("../CHANGES.md");
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const ASSET_NAME: &str = "AgentToPC.exe";
const CHECKSUMS_ASSET_NAME: &str = "SHA256SUMS.txt";
const MAX_CHECKSUMS_BYTES: usize = 64 * 1024;

pub fn is_allowed_download_url(url: &str) -> bool {
    let trimmed = url.trim();
    trimmed.starts_with(ALLOWED_DOWNLOAD_PREFIX)
        && !trimmed.chars().any(|c| c.is_whitespace() || c.is_control())
}

pub fn same_release_dir(a: &str, b: &str) -> bool {
    match (a.trim().rsplit_once('/'), b.trim().rsplit_once('/')) {
        (Some((dir_a, file_a)), Some((dir_b, file_b))) => {
            !file_a.is_empty() && !file_b.is_empty() && dir_a == dir_b
        }
        _ => false,
    }
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{:02x}", b);
    }
    out
}

/// Parses a standard SHA256SUMS.txt (`<64-hex>  <filename>` per line) and returns
/// the lowercase SHA-256 hex digest for `asset_name`.
pub fn parse_sha256_for_asset(sums_text: &str, asset_name: &str) -> Result<String, String> {
    let text = sums_text.strip_prefix('\u{feff}').unwrap_or(sums_text);
    let mut matched: Option<String> = None;
    let mut line_count = 0usize;

    for raw in text.lines() {
        let line = raw.trim_end_matches('\r');
        if line.trim().is_empty() {
            continue;
        }
        line_count += 1;
        // Standard GNU sha256sum format: 64 hex chars, two spaces, filename
        let Some((hash_part, file_part)) = line.split_once("  ") else {
            return Err("Checksums file is malformed.".to_string());
        };
        if hash_part.len() != 64 || !hash_part.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("Checksums file contains an invalid SHA-256 hash.".to_string());
        }
        if file_part.is_empty()
            || file_part.contains(['/', '\\'])
            || file_part.chars().any(|c| c.is_whitespace() || c.is_control())
        {
            return Err("Checksums file contains an invalid filename.".to_string());
        }
        if file_part == asset_name {
            let norm = hash_part.to_ascii_lowercase();
            if matched.is_some() {
                return Err(format!(
                    "Checksums file has duplicate entries for {}.",
                    asset_name
                ));
            }
            matched = Some(norm);
        }
    }

    if line_count == 0 {
        return Err("Checksums file is empty.".to_string());
    }
    matched.ok_or_else(|| format!("Checksums file is missing an entry for {}.", asset_name))
}

/// Validates downloaded payload bytes against minimum size, expected GitHub asset size,
/// Windows PE "MZ" header, and SHA-256 entry from the release's SHA256SUMS.txt.
pub fn verify_asset_bytes(
    bytes: &[u8],
    expected_size: u64,
    sums_text: &str,
    asset_name: &str,
) -> Result<(), String> {
    if bytes.len() < 1024 {
        return Err("Downloaded file is too small or empty.".to_string());
    }
    if expected_size > 0 && bytes.len() as u64 != expected_size {
        return Err(format!(
            "Size mismatch: got {} bytes, expected {} bytes.",
            bytes.len(),
            expected_size
        ));
    }
    if !(bytes[0] == b'M' && bytes[1] == b'Z') {
        return Err("Downloaded file is not a valid Windows executable.".to_string());
    }
    let expected_hash = parse_sha256_for_asset(sums_text, asset_name)?;
    let actual_hash = sha256_hex(bytes);
    if actual_hash != expected_hash {
        return Err("SHA-256 checksum mismatch. Update aborted.".to_string());
    }
    Ok(())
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
            DEFAULT_API_URL,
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
        .unwrap_or(DEFAULT_RELEASES_PAGE)
        .to_string();
    let published_at = format_release_date(
        v.get("published_at").and_then(|x| x.as_str()).unwrap_or(""),
    );
    let body = v
        .get("body")
        .and_then(|x| x.as_str())
        .unwrap_or("")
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
    if !is_allowed_download_url(&download_url) {
        return Err("Update failed: untrusted download URL.".to_string());
    }
    let checksums_url = assets
        .iter()
        .find(|a| {
            a.get("name")
                .and_then(|n| n.as_str())
                .map(|n| n.eq_ignore_ascii_case(CHECKSUMS_ASSET_NAME))
                .unwrap_or(false)
        })
        .and_then(|a| a.get("browser_download_url").and_then(|x| x.as_str()))
        .map(|s| s.to_string());
    if let Some(ref c_url) = checksums_url {
        if !is_allowed_download_url(c_url) || !same_release_dir(&download_url, c_url) {
            return Err("Update failed: untrusted checksums URL.".to_string());
        }
    }
    let size = asset.get("size").and_then(|x| x.as_u64()).unwrap_or(0);
    Ok(Some(UpdateInfo {
        version: ver_clean,
        html_url,
        download_url,
        checksums_url,
        size,
        published_at,
        body,
    }))
}

fn format_release_date(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() >= 10 && trimmed.as_bytes()[4] == b'-' && trimmed.as_bytes()[7] == b'-' {
        trimmed[..10].to_string()
    } else {
        String::new()
    }
}

fn strip_markdown_inline(raw: &str) -> String {
    // Convert [text](url) -> text, then remove common emphasis/code markers.
    let mut out = String::with_capacity(raw.len());
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '[' {
            if let Some(close_b) = chars[i + 1..].iter().position(|&c| c == ']') {
                let end_b = i + 1 + close_b;
                if end_b + 1 < chars.len() && chars[end_b + 1] == '(' {
                    if let Some(close_p) = chars[end_b + 2..].iter().position(|&c| c == ')') {
                        for &c in &chars[i + 1..end_b] {
                            out.push(c);
                        }
                        i = end_b + 2 + close_p + 1;
                        continue;
                    }
                }
            }
        }
        let ch = chars[i];
        if ch != '`' {
            out.push(ch);
        }
        i += 1;
    }
    out.replace("**", "")
        .replace("__", "")
        .trim()
        .to_string()
}

fn clean_heading_title(raw: &str) -> String {
    let stripped = strip_markdown_inline(raw);
    let cleaned = stripped
        .trim_matches(|c: char| !c.is_alphanumeric() && c != ' ' && c != '&' && c != '/' && c != '-')
        .trim();
    cleaned.to_string()
}

fn is_ignored_heading(title: &str) -> bool {
    let low = title.to_ascii_lowercase();
    low.is_empty()
        || low.starts_with("full changelog")
        || low == "downloads"
        || low == "checksums"
        || low == "sha256"
        || low == "install"
        || low == "installation"
}

fn extract_bullet_text(line: &str) -> Option<String> {
    let t = line.trim();
    if let Some(rest) = t
        .strip_prefix("- ")
        .or_else(|| t.strip_prefix("* "))
        .or_else(|| t.strip_prefix("• "))
        .or_else(|| t.strip_prefix("+ "))
    {
        let txt = strip_markdown_inline(rest);
        if !txt.is_empty() {
            return Some(txt);
        }
    }
    // Numbered list item like "1. Foo"
    let bytes = t.as_bytes();
    let mut j = 0;
    while j < bytes.len() && bytes[j].is_ascii_digit() {
        j += 1;
    }
    if j > 0 && j + 1 < bytes.len() && bytes[j] == b'.' && bytes[j + 1] == b' ' {
        let txt = strip_markdown_inline(&t[j + 2..]);
        if !txt.is_empty() {
            return Some(txt);
        }
    }
    None
}

pub fn parse_release_notes(markdown: &str) -> Vec<ReleaseCategory> {
    let mut categories: Vec<ReleaseCategory> = Vec::new();
    let mut cur_title = String::new();
    let mut cur_items: Vec<String> = Vec::new();
    let mut in_code_block = false;

    let flush = |cats: &mut Vec<ReleaseCategory>, title: &mut String, items: &mut Vec<String>| {
        if !items.is_empty() {
            let t = if title.is_empty() {
                "Changes".to_string()
            } else {
                title.clone()
            };
            if !is_ignored_heading(&t) {
                if let Some(existing) = cats.iter_mut().find(|c| c.title.eq_ignore_ascii_case(&t)) {
                    existing.items.append(items);
                } else {
                    cats.push(ReleaseCategory {
                        title: t,
                        items: std::mem::take(items),
                    });
                }
            } else {
                items.clear();
            }
        }
        items.clear();
    };

    for raw_line in markdown.lines() {
        let line = raw_line.trim();
        if line.starts_with("```") {
            in_code_block = !in_code_block;
            continue;
        }
        if in_code_block || line.is_empty() {
            continue;
        }

        // Markdown heading (# / ## / ### / ####)
        if line.starts_with('#') {
            let heading = line.trim_start_matches('#').trim();
            flush(&mut categories, &mut cur_title, &mut cur_items);
            cur_title = clean_heading_title(heading);
            continue;
        }

        // Standalone bold category line like "**Bug fixes**" or "**Bug fixes:**"
        if line.starts_with("**") && line.ends_with("**") && line.len() > 4 && !line[2..line.len()-2].contains("**") {
            flush(&mut categories, &mut cur_title, &mut cur_items);
            cur_title = clean_heading_title(line);
            continue;
        }

        if let Some(bullet) = extract_bullet_text(line) {
            cur_items.push(bullet);
        }
    }
    flush(&mut categories, &mut cur_title, &mut cur_items);
    categories
}

fn extract_bundled_section(md: &str, version: &str) -> String {
    let target = version.trim().trim_start_matches(['v', 'V']);
    let mut collecting = false;
    let mut out = String::new();
    for line in md.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("## ") {
            let ver = rest.trim().trim_start_matches(['v', 'V']);
            if collecting {
                break;
            }
            if ver == target || ver.starts_with(&format!("{} ", target)) {
                collecting = true;
                continue;
            }
        } else if collecting {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

pub fn bundled_release_notes() -> ReleaseNotes {
    let section = extract_bundled_section(BUNDLED_CHANGES_MD, VERSION);
    let mut categories = parse_release_notes(&section);
    if categories.is_empty() {
        // Fallback: plain non-empty lines from the current version section
        let items: Vec<String> = section
            .lines()
            .map(strip_markdown_inline)
            .filter(|s| !s.is_empty())
            .collect();
        if !items.is_empty() {
            categories.push(ReleaseCategory {
                title: "Changes".to_string(),
                items,
            });
        }
    }
    if categories.is_empty() {
        categories.push(ReleaseCategory {
            title: "Changes".to_string(),
            items: vec![format!("Running {} version {}.", APP_NAME, VERSION)],
        });
    }
    ReleaseNotes {
        version: VERSION.to_string(),
        date: String::new(),
        html_url: format!(
            "https://github.com/sushilbyte7/agenttopc/releases/tag/v{}",
            VERSION
        ),
        categories,
        is_bundled_fallback: true,
    }
}

fn fetch_release_notes_remote() -> Result<ReleaseNotes, String> {
    let ua = format!("{}/{}", APP_NAME.replace(' ', ""), VERSION);
    let out = Command::new("curl.exe")
        .args([
            "-sSL",
            "--fail",
            "--max-time",
            "10",
            "-A",
            &ua,
            "-H",
            "Accept: application/vnd.github+json",
            DEFAULT_API_URL,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err("network error".to_string());
    }
    let raw = String::from_utf8_lossy(&out.stdout);
    let v: Value = serde_json::from_str(&raw).map_err(|_| "invalid json".to_string())?;
    let tag = v
        .get("tag_name")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .trim()
        .trim_start_matches(['v', 'V']);
    let version = if tag.is_empty() {
        VERSION.to_string()
    } else {
        tag.to_string()
    };
    let date = format_release_date(
        v.get("published_at").and_then(|x| x.as_str()).unwrap_or(""),
    );
    let html_url = v
        .get("html_url")
        .and_then(|x| x.as_str())
        .unwrap_or(DEFAULT_RELEASES_PAGE)
        .to_string();
    let body = v.get("body").and_then(|x| x.as_str()).unwrap_or("");
    let categories = parse_release_notes(body);
    if categories.is_empty() {
        return Err("empty release notes".to_string());
    }
    Ok(ReleaseNotes {
        version,
        date,
        html_url,
        categories,
        is_bundled_fallback: false,
    })
}

/// Loads release notes for the in-app What's new modal.
/// Uses cached/prefetched notes first, fetches from GitHub if missing,
/// and falls back seamlessly to the bundled CHANGES.md when offline or on failure.
pub fn load_whats_new_async(state: Arc<AppState>) {
    // 1. Return in-memory cached notes immediately if available
    if let Some(cached) = state.cached_release_notes.lock().unwrap().clone() {
        *state.whats_new.lock().unwrap() = WhatsNewState::Ready(cached);
        state.notify_ui(WM_APP_REFRESH);
        return;
    }

    // 2. Reuse body from already-fetched available update (zero extra network call)
    if let Some(info) = state.available_update.lock().unwrap().clone() {
        let categories = parse_release_notes(&info.body);
        if !categories.is_empty() {
            let notes = ReleaseNotes {
                version: info.version,
                date: info.published_at,
                html_url: info.html_url,
                categories,
                is_bundled_fallback: false,
            };
            *state.cached_release_notes.lock().unwrap() = Some(notes.clone());
            *state.whats_new.lock().unwrap() = WhatsNewState::Ready(notes);
            state.notify_ui(WM_APP_REFRESH);
            return;
        }
    }

    *state.whats_new.lock().unwrap() = WhatsNewState::Loading;
    state.notify_ui(WM_APP_REFRESH);

    thread::spawn(move || {
        let notes = match fetch_release_notes_remote() {
            Ok(n) => {
                *state.cached_release_notes.lock().unwrap() = Some(n.clone());
                n
            }
            Err(_) => bundled_release_notes(),
        };
        *state.whats_new.lock().unwrap() = WhatsNewState::Ready(notes);
        state.notify_ui(WM_APP_REFRESH);
    });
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
            // If started hidden with Windows, surface the dashboard once to show the update notice
            // while keeping the bridge disconnected until the user presses Connect.
            if state.started_hidden.swap(false, Ordering::SeqCst) {
                state.notify_ui(WM_APP_SHOW_UPDATE);
            } else {
                state.notify_ui(WM_APP_REFRESH);
            }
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
            state.log(format!("Update check skipped — {}", e));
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

fn fetch_checksums(url: &str) -> Result<String, String> {
    if !is_allowed_download_url(url) {
        return Err("Update blocked: untrusted checksums address.".to_string());
    }
    let ua = format!("{}/{}", APP_NAME.replace(' ', ""), VERSION);
    let out = Command::new("curl.exe")
        .args([
            "-sSL",
            "--fail",
            "--max-time",
            "20",
            "-A",
            &ua,
            url,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("Could not download checksums file: {}", e))?;
    if !out.status.success() {
        return Err("Could not download checksums file (network or release error).".to_string());
    }
    if out.stdout.len() > MAX_CHECKSUMS_BYTES {
        return Err("Checksums file is unexpectedly large.".to_string());
    }
    String::from_utf8(out.stdout).map_err(|_| "Checksums file is not valid UTF-8.".to_string())
}

/// Downloads, checksum-verifies, replaces running EXE via `.old` rename, relaunches, and exits.
/// On any failure, deletes the temp download, keeps old EXE running with a clear error message,
/// and leaves no broken state.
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
        let abort_early = |msg: String| {
            state.log(format!("Update aborted — {}", msg));
            *state.update_status.lock().unwrap() = UpdateStatus::Error(msg);
            state.notify_ui(WM_APP_REFRESH);
        };
        if !is_allowed_download_url(&info.download_url) {
            abort_early("Update blocked: untrusted download address.".to_string());
            return;
        }
        let checksums_url = match info.checksums_url.as_deref() {
            Some(u) => u,
            None => {
                abort_early(format!(
                    "Release {} is missing {}. Cannot verify update.",
                    info.version, CHECKSUMS_ASSET_NAME
                ));
                return;
            }
        };
        if !is_allowed_download_url(checksums_url)
            || !same_release_dir(&info.download_url, checksums_url)
        {
            abort_early("Update blocked: untrusted checksums address.".to_string());
            return;
        }
        let sums_text = match fetch_checksums(checksums_url) {
            Ok(t) => t,
            Err(e) => {
                abort_early(e);
                return;
            }
        };
        if let Err(e) = parse_sha256_for_asset(&sums_text, ASSET_NAME) {
            abort_early(e);
            return;
        }
        let exe = match std::env::current_exe() {
            Ok(p) => p,
            Err(e) => {
                abort_early(format!("Cannot locate running EXE: {}", e));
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
            state.log(format!("Update failed — {}", msg));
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

        let bytes = match fs::read(&temp_path) {
            Ok(b) => b,
            Err(e) => {
                fail(format!("Could not read downloaded file: {}", e));
                return;
            }
        };
        if let Err(msg) = verify_asset_bytes(&bytes, info.size, &sums_text, ASSET_NAME) {
            fail(msg);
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
        stop_server(&state);

        // Pass --updated so the new EXE waits for this process to exit and release the
        // single-instance mutex. Keep `quitting = false` until spawn succeeds so a rollback
        // leaves capture and IP-refresh threads alive.
        if let Err(e) = Command::new(&exe).arg("--updated").spawn() {
            // Roll back so user is never left without a working app.
            let _ = fs::remove_file(&exe);
            let _ = fs::rename(&old_path, &exe);
            state.quitting.store(false, Ordering::SeqCst);
            fail(format!(
                "Relaunch failed (rolled back): {}. Press Connect or restart the app.",
                e
            ));
            return;
        }

        state.quitting.store(true, Ordering::SeqCst);
        std::process::exit(0);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_groups_categories_and_skips_empty() {
        let md = r#"
## New features
- Added **in-app** What's new panel
- Added `notch` glow

## Empty section

## Bug fixes
- Fixed [scroll](https://example.com) jump
- Fixed crash on pause
* Fixed icon clipping
• Fixed tray tooltip

## Improvements
1. Faster startup
2. Cleaner spacing

## Full Changelog
https://github.com/example/compare/v1...v2
"#;
        let cats = parse_release_notes(md);
        assert_eq!(cats.len(), 3);
        assert_eq!(cats[0].title, "New features");
        assert_eq!(cats[0].items.len(), 2);
        assert_eq!(cats[0].items[0], "Added in-app What's new panel");
        assert_eq!(cats[0].items[1], "Added notch glow");
        assert_eq!(cats[1].title, "Bug fixes");
        assert_eq!(cats[1].items.len(), 4);
        assert_eq!(cats[1].items[0], "Fixed scroll jump");
        assert_eq!(cats[2].title, "Improvements");
        assert_eq!(cats[2].items.len(), 2);
    }

    #[test]
    fn parse_bold_headings_and_leading_bullets() {
        let md = "- Quick tweak\n\n**Security**\n- Hardened auth\n";
        let cats = parse_release_notes(md);
        assert_eq!(cats.len(), 2);
        assert_eq!(cats[0].title, "Changes");
        assert_eq!(cats[0].items, vec!["Quick tweak"]);
        assert_eq!(cats[1].title, "Security");
        assert_eq!(cats[1].items, vec!["Hardened auth"]);
    }

    #[test]
    fn bundled_changelog_loads_for_current_version() {
        let notes = bundled_release_notes();
        assert_eq!(notes.version, VERSION);
        assert!(notes.is_bundled_fallback);
        assert!(!notes.categories.is_empty());
        assert!(!notes.categories[0].items.is_empty());
    }

    #[test]
    fn date_formatter_extracts_iso_day() {
        assert_eq!(format_release_date("2026-12-27T10:22:33Z"), "2026-12-27");
        assert_eq!(format_release_date(""), "");
        assert_eq!(format_release_date("invalid"), "");
    }

    #[test]
    fn download_url_allowlist_locks_to_repo_releases() {
        assert!(is_allowed_download_url(
            "https://github.com/sushilbyte7/agenttopc/releases/download/v1.3.1/AgentToPC.exe"
        ));
        for bad in [
            "http://github.com/sushilbyte7/agenttopc/releases/download/v1.3.1/AgentToPC.exe",
            "https://github.com/otheruser/agenttopc/releases/download/v1.3.1/AgentToPC.exe",
            "https://github.com/sushilbyte7/otherrepo/releases/download/v1.3.1/AgentToPC.exe",
            "https://evil.example/AgentToPC.exe",
            "https://github.com/sushilbyte7/agenttopc/releases/download/v1.3.1/AgentToPC.exe --output x",
            "file:///C:/temp/AgentToPC.exe",
            "",
        ] {
            assert!(!is_allowed_download_url(bad), "should refuse {}", bad);
        }
    }

    fn make_fake_pe(len: usize) -> Vec<u8> {
        let mut buf = vec![0x90u8; len];
        buf[0] = b'M';
        buf[1] = b'Z';
        buf
    }

    #[test]
    fn sha256_hex_matches_known_vector() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn verify_asset_bytes_passes_for_matching_hash() {
        let payload = make_fake_pe(2048);
        let hash = sha256_hex(&payload);
        let sums = format!(
            "{}  AgentToPC-Setup.exe\n{}  AgentToPC.exe\n",
            "0".repeat(64),
            hash
        );
        assert!(verify_asset_bytes(&payload, payload.len() as u64, &sums, ASSET_NAME).is_ok());
    }

    #[test]
    fn verify_asset_bytes_rejects_wrong_hash_and_single_byte_tamper() {
        let payload = make_fake_pe(2048);
        let hash = sha256_hex(&payload);
        let sums = format!("{}  AgentToPC.exe\n", hash);

        let mut tampered = payload.clone();
        tampered[512] ^= 0x01;
        let err = verify_asset_bytes(&tampered, tampered.len() as u64, &sums, ASSET_NAME)
            .unwrap_err();
        assert!(err.contains("SHA-256 checksum mismatch"), "got: {}", err);

        let wrong_sums = format!("{}  AgentToPC.exe\n", "a".repeat(64));
        let err2 = verify_asset_bytes(&payload, payload.len() as u64, &wrong_sums, ASSET_NAME)
            .unwrap_err();
        assert!(err2.contains("SHA-256 checksum mismatch"), "got: {}", err2);
    }

    #[test]
    fn parse_sha256_rejects_missing_malformed_and_duplicate_entries() {
        let good_hash = "a".repeat(64);
        assert!(parse_sha256_for_asset(&format!("{}  AgentToPC-Setup.exe\n", good_hash), ASSET_NAME)
            .unwrap_err()
            .contains("missing"));
        assert!(parse_sha256_for_asset("", ASSET_NAME).is_err());
        assert!(parse_sha256_for_asset("   \n\r\n", ASSET_NAME).is_err());
        assert!(parse_sha256_for_asset(&format!("{} AgentToPC.exe\n", good_hash), ASSET_NAME).is_err());
        assert!(parse_sha256_for_asset("not-a-hash  AgentToPC.exe\n", ASSET_NAME).is_err());
        assert!(parse_sha256_for_asset(&format!("{}  ../AgentToPC.exe\n", good_hash), ASSET_NAME).is_err());
        let dup = format!("{}  AgentToPC.exe\n{}  AgentToPC.exe\n", good_hash, "b".repeat(64));
        assert!(parse_sha256_for_asset(&dup, ASSET_NAME)
            .unwrap_err()
            .contains("duplicate"));
    }

    #[test]
    fn parse_sha256_handles_bom_crlf_and_uppercase_hex() {
        let payload = make_fake_pe(2048);
        let upper = sha256_hex(&payload).to_ascii_uppercase();
        let sums = format!("\u{feff}{}  AgentToPC.exe\r\n", upper);
        assert!(verify_asset_bytes(&payload, payload.len() as u64, &sums, ASSET_NAME).is_ok());
    }

    #[test]
    fn same_release_dir_enforces_matching_release_tag() {
        assert!(same_release_dir(
            "https://github.com/sushilbyte7/agenttopc/releases/download/v1.4.1/AgentToPC.exe",
            "https://github.com/sushilbyte7/agenttopc/releases/download/v1.4.1/SHA256SUMS.txt"
        ));
        assert!(!same_release_dir(
            "https://github.com/sushilbyte7/agenttopc/releases/download/v1.4.1/AgentToPC.exe",
            "https://github.com/sushilbyte7/agenttopc/releases/download/v1.4.0/SHA256SUMS.txt"
        ));
        assert!(!same_release_dir(
            "https://github.com/sushilbyte7/agenttopc/releases/download/v1.4.1/AgentToPC.exe",
            "https://github.com/sushilbyte7/agenttopc/releases/download/v1.4.1/"
        ));
    }

    #[test]
    fn tampered_temp_file_is_rejected_and_original_preserved() {
        let dir = std::env::temp_dir().join(format!(
            "agenttopc_sha_test_{}",
            std::process::id()
        ));
        let _ = fs::create_dir_all(&dir);
        let old_exe = dir.join("AgentToPC.exe");
        let tmp_exe = dir.join("AgentToPC.exe.update.tmp");
        let old_bytes = make_fake_pe(1500);
        fs::write(&old_exe, &old_bytes).unwrap();

        let new_bytes = make_fake_pe(2048);
        let sums = format!("{}  AgentToPC.exe\n", sha256_hex(&new_bytes));
        let mut tampered = new_bytes.clone();
        tampered[1024] ^= 0x40;
        fs::write(&tmp_exe, &tampered).unwrap();

        let read_back = fs::read(&tmp_exe).unwrap();
        let res = verify_asset_bytes(&read_back, new_bytes.len() as u64, &sums, ASSET_NAME);
        assert!(res.is_err());
        let _ = fs::remove_file(&tmp_exe);

        assert!(!tmp_exe.exists());
        assert_eq!(fs::read(&old_exe).unwrap(), old_bytes);
        let _ = fs::remove_dir_all(&dir);
    }
}
