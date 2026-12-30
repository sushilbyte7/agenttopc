use crate::config::{APP_NAME, VERSION};
use crate::state::{AppState, PAUSED_ERROR};
use crate::win32;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

#[derive(Debug)]
pub enum ToolError {
    Permission(String),
    BadRequest(String),
    Internal(String),
}

pub fn tools_list() -> Value {
    json!([
        {"name": "device.info", "permission": "device",
         "description": "Hostname, Windows version, CPU count, RAM, screen size."},
        {"name": "device.shutdown", "permission": "power",
         "description": "Shut down this PC remotely. Args {delaySeconds} default 30 (Windows shows a notice; cancellable). Pairing code required."},
        {"name": "device.shutdown_cancel", "permission": "power",
         "description": "Cancel a pending device.shutdown (shutdown /a)."},
        {"name": "files.list", "permission": "files",
         "description": "List files in the approved folder only."},
        {"name": "files.read", "permission": "files",
         "description": "Read a text file from the approved folder. Args: {name} (alias: {path}). Traversal blocked, 1MB limit."},
        {"name": "files.write", "permission": "files",
         "description": "Write a text file in the approved folder only. Args: {name, content} (alias: {path}). Traversal blocked, 1MB limit, creates parent folders."},
        {"name": "files.mkdir", "permission": "files",
         "description": "Create a folder inside the approved folder. Args: {name} (alias: {path}). Traversal blocked."},
        {"name": "shell.exec", "permission": "shell",
         "description": "DANGEROUS, default OFF: run a shell command on this PC. Args: {command, timeoutSeconds 1-120 default 30}. Runs in the approved folder; returns exit code + capped stdout/stderr."},
        {"name": "apps.list", "permission": "apps",
         "description": "List apps found in Start Menu shortcuts (name + path)."},
        {"name": "apps.open", "permission": "apps",
         "description": "Launch an app. Args: {name} (from apps.list) or {path}."},
        {"name": "screen.size", "permission": "screen_control",
         "description": "Primary screen width/height in pixels."},
        {"name": "screen.screenshot", "permission": "screen_control",
         "description": "Screenshot as base64 image. Args: {maxWidth} optional (default 1280). Border excluded from capture."},
        {"name": "screen.frame", "permission": "screen_sharing",
         "description": "Latest live-sharing frame (1280px, target 10fps) as base64 + ageMs/fps/foreground. Args {maxWidth,quality} optional: different size = fresh capture at that size."},
        {"name": "screen.frame_region", "permission": "screen_sharing",
         "description": "Cropped zoom frame {x,y,w,h} normalized, upscaled 2x — read small text / aim clicks precisely. Optional {maxWidth,quality}."},
        {"name": "screen.frame_config", "permission": "screen_sharing",
         "description": "Set live frame {maxWidth 640-1920, quality 20-92, fps 1-15}. Returns active settings."},
        {"name": "screen.cursor_move", "permission": "screen_control",
         "description": "Move mouse to normalized {x,y} 0.0-1.0 (no click)."},
        {"name": "screen.tap", "permission": "screen_control",
         "description": "Mouse click at normalized {x,y}. Optional {button:'right'}. Pass returnFrame:true to get a screenshot with the result instead of a separate screenshot call. Pass expectTitle or expectProcess so the action fails safely if the wrong window is in front."},
        {"name": "screen.long_press", "permission": "screen_control",
         "description": "Mouse press-and-hold at {x,y}, optional {durationMs} default 600. Pass returnFrame:true to get a screenshot with the result instead of a separate screenshot call."},
        {"name": "screen.swipe", "permission": "screen_control",
         "description": "Mouse drag {x1,y1,x2,y2,durationMs} (scroll by dragging scrollbar / select text). Pass returnFrame:true to get a screenshot with the result instead of a separate screenshot call."},
        {"name": "screen.type", "permission": "screen_control",
         "description": "Type text with the keyboard (unicode). Args: {text}. For text longer than ~20 characters use paste, not type. Typing long text is slow and can garble characters. Pass expectTitle or expectProcess so the action fails safely if the wrong window is in front. Pass returnFrame:true to get a screenshot with the result instead of a separate screenshot call."},
        {"name": "screen.key", "permission": "screen_control",
         "description": "Press a key or combo: 'enter','esc','tab','ctrl+c','alt+tab','win+d', arrows, F1-F12. Prefer keyboard shortcuts (Ctrl+T, Ctrl+L, Ctrl+S, Alt+Tab) over clicking through menus. Pass returnFrame:true to get a screenshot with the result instead of a separate screenshot call."},
        {"name": "screen.back", "permission": "screen_control",
         "description": "Back navigation (Alt+Left)."},
        {"name": "screen.home", "permission": "screen_control",
         "description": "Show desktop (Win+D)."},
        {"name": "screen.click", "permission": "screen_control",
         "description": "Atomic move+settle+click {x,y,button:left|right|middle,double:bool,settleMs}. Returns actual cursor pixel coords + foreground window. Pass returnFrame:true to get a screenshot with the result instead of a separate screenshot call. Pass expectTitle or expectProcess so the action fails safely if the wrong window is in front."},
        {"name": "screen.click_verify", "permission": "screen_control",
         "description": "Click {x,y,...} then hash a region around the point before/after: returns changed bool + foreground before/after. Pass returnFrame:true to get a screenshot with the result instead of a separate screenshot call. Pass expectTitle or expectProcess so the action fails safely if the wrong window is in front."},
        {"name": "screen.type_fast", "permission": "screen_control",
         "description": "Paste text instantly via clipboard Ctrl+V {text,restoreClipboard:true}. For text longer than ~20 characters use paste, not type. Typing long text is slow and can garble characters. Pass expectTitle or expectProcess so the action fails safely if the wrong window is in front. Pass returnFrame:true to get a screenshot with the result instead of a separate screenshot call."},
        {"name": "screen.paste_text", "permission": "screen_control",
         "description": "Alias of screen.type_fast. For text longer than ~20 characters use paste, not type. Typing long text is slow and can garble characters."},
        {"name": "screen.scroll", "permission": "screen_control",
         "description": "Mouse wheel at {x,y,dy} (dy>0 down, 120=one notch, e.g. 600). Pass returnFrame:true to get a screenshot with the result instead of a separate screenshot call."},
        {"name": "screen.actions", "permission": "screen_control",
         "description": "BATCH: {actions:[{type:click|tap|move|key|type|paste|wait|swipe|scroll|long_press, ...}], stopOnError:true} executed server-side in ONE call. Max 50 steps. Batch multiple reversible steps in one call instead of one call per step. Never batch terminal commands, delete, overwrite, install/uninstall, settings changes or passwords — do those one at a time and check the result. Pass returnFrame:true to get a screenshot with the result instead of a separate screenshot call."}
    ])
}

fn tool_permission(name: &str) -> Option<&'static str> {
    match name {
        "device.info" => Some("device"),
        "device.shutdown" | "device.shutdown_cancel" => Some("power"),
        "files.list" | "files.read" | "files.write" | "files.mkdir" => Some("files"),
        "shell.exec" => Some("shell"),
        "apps.list" | "apps.open" => Some("apps"),
        "screen.frame" | "screen.frame_region" | "screen.frame_config" => Some("screen_sharing"),
        "screen.size"
        | "screen.screenshot"
        | "screen.cursor_move"
        | "screen.tap"
        | "screen.long_press"
        | "screen.swipe"
        | "screen.type"
        | "screen.key"
        | "screen.back"
        | "screen.home"
        | "screen.click"
        | "screen.click_verify"
        | "screen.type_fast"
        | "screen.paste_text"
        | "screen.scroll"
        | "screen.actions" => Some("screen_control"),
        _ => None,
    }
}

fn clamp01(v: f64) -> f64 {
    v.clamp(0.0, 1.0)
}

fn get_f64(args: &Value, key: &str, default: Option<f64>) -> Result<f64, ToolError> {
    if let Some(v) = args.get(key) {
        if let Some(f) = v.as_f64() {
            return Ok(f);
        }
        if let Some(s) = v.as_str() {
            if let Ok(f) = s.parse::<f64>() {
                return Ok(f);
            }
        }
    }
    default.ok_or_else(|| ToolError::BadRequest(format!("missing or invalid arg: {}", key)))
}

fn get_u64(args: &Value, key: &str, default: u64) -> u64 {
    args.get(key)
        .and_then(|v| v.as_u64().or_else(|| v.as_f64().map(|f| f as u64)))
        .unwrap_or(default)
}

fn get_i64(args: &Value, key: &str, default: i64) -> i64 {
    args.get(key)
        .and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)))
        .unwrap_or(default)
}

fn get_str<'a>(args: &'a Value, key: &str) -> &'a str {
    args.get(key).and_then(|v| v.as_str()).unwrap_or("")
}

fn get_bool(args: &Value, key: &str, default: bool) -> bool {
    args.get(key).and_then(|v| v.as_bool()).unwrap_or(default)
}

fn get_file_arg(args: &Value) -> Result<String, ToolError> {
    let raw = args
        .get("name")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            args.get("path")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
        })
        .unwrap_or("");
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ToolError::BadRequest(
            "missing required argument: 'name' (or 'path')".to_string(),
        ));
    }
    Ok(trimmed.to_string())
}

fn clean_display_path(p: &Path) -> String {
    let s = p.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        s.to_string()
    }
}

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn is_disallowed_absolute_or_drive_rel(raw: &str) -> bool {
    if raw.starts_with('/') || raw.starts_with('\\') {
        return true;
    }
    // Block Windows drive prefixes like "C:\foo" or "C:foo"
    let b = raw.as_bytes();
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
        return true;
    }
    Path::new(raw).is_absolute()
}

fn is_reserved_windows_name(segment: &str) -> bool {
    let trimmed = segment.trim_end_matches(['.', ' ']);
    if trimmed.is_empty() {
        return false;
    }
    let stem = trimmed.split('.').next().unwrap_or(trimmed);
    let upper = stem.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

fn has_blocked_segment(raw: &str) -> Option<&'static str> {
    for seg in raw.split(['/', '\\']) {
        if seg.contains(':') {
            return Some("NTFS alternate data streams are blocked: ':' is not allowed in paths");
        }
        if is_reserved_windows_name(seg) {
            return Some("reserved Windows device name is blocked");
        }
    }
    None
}

fn safe_approved_path(state: &AppState, name: &str, allow_root: bool) -> Result<PathBuf, ToolError> {
    let folder = PathBuf::from(state.approved_folder());
    fs::create_dir_all(&folder)
        .map_err(|e| ToolError::Internal(format!("could not create approved folder: {}", e)))?;
    let base_canon = fs::canonicalize(&folder).unwrap_or_else(|_| normalize_lexical(&folder));

    if is_disallowed_absolute_or_drive_rel(name) {
        return Err(ToolError::Permission(
            "path outside approved folder is blocked: use a relative path inside the approved folder".to_string(),
        ));
    }
    if let Some(msg) = has_blocked_segment(name) {
        return Err(ToolError::Permission(msg.to_string()));
    }

    // Normalize both '/' and '\' separators cleanly for Windows.
    let norm_rel = name.replace('/', "\\");
    let joined = normalize_lexical(&base_canon.join(Path::new(&norm_rel)));
    if !joined.starts_with(&base_canon) {
        return Err(ToolError::Permission(
            "path traversal blocked: approved folder only".to_string(),
        ));
    }

    let resolved = if joined.exists() {
        let canon = fs::canonicalize(&joined)
            .map_err(|e| ToolError::Permission(format!("cannot access path: {}", e)))?;
        if !canon.starts_with(&base_canon) {
            return Err(ToolError::Permission(
                "path traversal blocked: approved folder only".to_string(),
            ));
        }
        canon
    } else {
        // Check existing ancestor for symlink/junction escape outside approved folder
        let mut anc = joined.as_path();
        while let Some(p) = anc.parent() {
            if p.exists() {
                let p_canon = fs::canonicalize(p)
                    .map_err(|e| ToolError::Permission(format!("cannot access path: {}", e)))?;
                if !p_canon.starts_with(&base_canon) {
                    return Err(ToolError::Permission(
                        "path traversal blocked: approved folder only".to_string(),
                    ));
                }
                break;
            }
            anc = p;
        }
        joined
    };

    if !allow_root && resolved == base_canon {
        return Err(ToolError::Permission(
            "cannot read or write the approved folder itself; provide a file name inside it".to_string(),
        ));
    }
    Ok(resolved)
}

fn region_hash(x: f64, y: f64) -> Result<String, String> {
    let rx = (x - 0.15).clamp(0.02, 0.68);
    let ry = (y - 0.15).clamp(0.02, 0.68);
    let (data, _, _, _, _) = win32::capture_screen(
        480,
        40,
        Some(win32::Region {
            x: rx,
            y: ry,
            w: 0.30,
            h: 0.30,
        }),
    )?;
    let digest = Sha256::digest(&data);
    Ok(digest[..8].iter().map(|b| format!("{:02x}", b)).collect())
}

/// Fail-closed check invoked both on entry AND immediately before every side effect.
fn ensure_allowed(state: &AppState, perm: &str) -> Result<(), ToolError> {
    if state.sharing_paused.load(Ordering::SeqCst) {
        return Err(ToolError::Permission(PAUSED_ERROR.to_string()));
    }
    if !state.perm(perm) {
        return Err(ToolError::Permission(format!(
            "permission '{}' is OFF in the agent dashboard",
            perm
        )));
    }
    Ok(())
}

fn has_shell_metachar(s: &str) -> bool {
    s.chars().any(|c| {
        matches!(
            c,
            '&' | '|' | ';' | '<' | '>' | '^' | '$' | '%' | '`' | '"' | '\'' | '\r' | '\n' | '\0'
        )
    })
}

fn read_pipe_capped(mut pipe: impl Read, cap: usize) -> (Vec<u8>, usize) {
    let mut kept = Vec::with_capacity(cap.min(64 * 1024));
    let mut total = 0usize;
    let mut buf = [0u8; 8192];
    loop {
        match pipe.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                total = total.saturating_add(n);
                if kept.len() < cap {
                    let take = (cap - kept.len()).min(n);
                    kept.extend_from_slice(&buf[..take]);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    (kept, total)
}

fn format_capped_output(kept: &[u8], orig_bytes: usize, cap: usize) -> (String, bool) {
    let truncated = orig_bytes > cap;
    let mut text = String::from_utf8_lossy(kept).to_string();
    if truncated {
        text.push_str(&format!(
            "\n...[truncated: {} bytes total, showing first {} bytes]",
            orig_bytes,
            kept.len()
        ));
    }
    (text, truncated)
}

/// Checks optional `expectTitle` and `expectProcess` guards against current foreground window.
/// Returns Err((message, expected_json, actual_json)) if mismatched.
fn check_foreground_guard(args: &Value) -> Result<(), (String, Value, Value)> {
    let exp_title = args
        .get("expectTitle")
        .and_then(|v| v.as_str())
        .map(|s| s.trim())
        .filter(|s| !s.is_empty());
    let exp_proc = args
        .get("expectProcess")
        .and_then(|v| v.as_str())
        .map(|s| s.trim())
        .filter(|s| !s.is_empty());
    if exp_title.is_none() && exp_proc.is_none() {
        return Ok(());
    }
    let fg = win32::foreground_window();
    let act_title = fg.get("title").and_then(|v| v.as_str()).unwrap_or("");
    let act_proc = fg.get("process").and_then(|v| v.as_str()).unwrap_or("");
    let mut mismatch = Vec::new();
    if let Some(et) = exp_title {
        if !act_title.to_lowercase().contains(&et.to_lowercase()) {
            mismatch.push(format!("title expected '{}', got '{}'", et, act_title));
        }
    }
    if let Some(ep) = exp_proc {
        let want = ep.to_lowercase().trim_end_matches(".exe").to_string();
        let got = act_proc.to_lowercase().trim_end_matches(".exe").to_string();
        if got != want && !got.contains(&want) {
            mismatch.push(format!("process expected '{}', got '{}'", ep, act_proc));
        }
    }
    if mismatch.is_empty() {
        Ok(())
    } else {
        let expected = json!({
            "title": exp_title,
            "process": exp_proc,
        });
        let msg = format!("foreground guard blocked action: {}", mismatch.join("; "));
        Err((msg, expected, fg))
    }
}

fn capture_frame_obj(state: &AppState, args: &Value) -> Result<Value, ToolError> {
    let cur_w = state.frame_width.load(Ordering::Relaxed);
    let cur_q = state.frame_quality.load(Ordering::Relaxed) as u64;
    let mw = args
        .get("frameMaxWidth")
        .or_else(|| args.get("maxWidth"))
        .and_then(|v| v.as_u64())
        .unwrap_or(cur_w as u64) as u32;
    let q = args
        .get("frameQuality")
        .or_else(|| args.get("quality"))
        .and_then(|v| v.as_u64())
        .unwrap_or(cur_q) as u8;
    let t0 = Instant::now();
    ensure_allowed(state, "screen_control")?;
    let (data, fmt, w, h, cap_path) =
        win32::capture_screen(mw, q, None).map_err(ToolError::Internal)?;
    Ok(json!({
        "format": fmt,
        "width": w,
        "height": h,
        "ageMs": 0,
        "captureMs": t0.elapsed().as_millis() as u64,
        "capturePath": cap_path,
        "fps": state.stream_fps.load(Ordering::Relaxed),
        "base64": B64.encode(data)
    }))
}

fn maybe_attach_frame(state: &AppState, args: &Value, res: &mut Value) -> Result<(), ToolError> {
    if get_bool(args, "returnFrame", false) {
        let frame = capture_frame_obj(state, args)?;
        if let Some(obj) = res.as_object_mut() {
            obj.insert("frame".to_string(), frame);
        }
    }
    Ok(())
}

fn run_one_action(state: &AppState, step: &Value) -> Result<(), (ToolError, Option<Value>, Option<Value>)> {
    ensure_allowed(state, "screen_control").map_err(|e| (e, None, None))?;
    if let Err((msg, exp, act)) = check_foreground_guard(step) {
        return Err((ToolError::Permission(msg), Some(exp), Some(act)));
    }
    let t = get_str(step, "type").to_lowercase();
    match t.as_str() {
        "click" | "tap" => {
            let x = clamp01(get_f64(step, "x", None).map_err(|e| (e, None, None))?);
            let y = clamp01(get_f64(step, "y", None).map_err(|e| (e, None, None))?);
            let btn = step.get("button").and_then(|v| v.as_str()).unwrap_or("left");
            let double = get_bool(step, "double", false);
            let settle = get_u64(step, "settleMs", 15);
            let hold = get_u64(step, "holdMs", 10);
            ensure_allowed(state, "screen_control").map_err(|e| (e, None, None))?;
            win32::mouse_click_norm(x, y, btn, hold, double, settle);
        }
        "move" | "cursor_move" => {
            let x = clamp01(get_f64(step, "x", None).map_err(|e| (e, None, None))?);
            let y = clamp01(get_f64(step, "y", None).map_err(|e| (e, None, None))?);
            ensure_allowed(state, "screen_control").map_err(|e| (e, None, None))?;
            win32::mouse_move_norm(x, y);
        }
        "key" => {
            let key = get_str(step, "key");
            ensure_allowed(state, "screen_control").map_err(|e| (e, None, None))?;
            win32::press_key(key).map_err(|e| (ToolError::BadRequest(e), None, None))?;
        }
        "type" => {
            let txt: String = get_str(step, "text").chars().take(5000).collect();
            ensure_allowed(state, "screen_control").map_err(|e| (e, None, None))?;
            if txt.chars().count() > 20 {
                let _ = win32::paste_text(&txt, true);
            } else {
                let _ = win32::type_text(&txt);
            }
        }
        "paste" | "type_fast" | "paste_text" => {
            let txt: String = get_str(step, "text").chars().take(10000).collect();
            let restore = get_bool(step, "restoreClipboard", true);
            ensure_allowed(state, "screen_control").map_err(|e| (e, None, None))?;
            win32::paste_text(&txt, restore);
        }
        "wait" => {
            let ms = get_u64(step, "ms", 300).min(10000);
            thread::sleep(Duration::from_millis(ms));
        }
        "swipe" | "drag" => {
            let x1 = clamp01(get_f64(step, "x1", None).map_err(|e| (e, None, None))?);
            let y1 = clamp01(get_f64(step, "y1", None).map_err(|e| (e, None, None))?);
            let x2 = clamp01(get_f64(step, "x2", None).map_err(|e| (e, None, None))?);
            let y2 = clamp01(get_f64(step, "y2", None).map_err(|e| (e, None, None))?);
            let dur = get_u64(step, "durationMs", 300);
            ensure_allowed(state, "screen_control").map_err(|e| (e, None, None))?;
            win32::mouse_drag_norm(x1, y1, x2, y2, dur);
        }
        "scroll" => {
            let x = clamp01(get_f64(step, "x", Some(0.5)).map_err(|e| (e, None, None))?);
            let y = clamp01(get_f64(step, "y", Some(0.5)).map_err(|e| (e, None, None))?);
            let dy = get_i64(step, "dy", 600) as i32;
            ensure_allowed(state, "screen_control").map_err(|e| (e, None, None))?;
            win32::mouse_scroll_norm(x, y, dy);
        }
        "long_press" => {
            let x = clamp01(get_f64(step, "x", None).map_err(|e| (e, None, None))?);
            let y = clamp01(get_f64(step, "y", None).map_err(|e| (e, None, None))?);
            let dur = get_u64(step, "durationMs", 600);
            ensure_allowed(state, "screen_control").map_err(|e| (e, None, None))?;
            win32::mouse_click_norm(x, y, "left", dur, false, 15);
        }
        other => {
            return Err((
                ToolError::BadRequest(format!("unknown action type: {}", other)),
                None,
                None,
            ))
        }
    }
    Ok(())
}

fn describe_action(name: &str, args: &Value) -> Option<String> {
    let label = match name {
        "shell.exec" => "Running command".to_string(),
        "apps.open" => {
            let n = args
                .get("name")
                .and_then(|v| v.as_str())
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    args.get("path")
                        .and_then(|v| v.as_str())
                        .and_then(|p| Path::new(p).file_stem().and_then(|s| s.to_str()))
                })
                .unwrap_or("app");
            let short: String = n.chars().take(18).collect();
            format!("Opening {}", short)
        }
        "apps.list" => "Listing apps".to_string(),
        "files.list" => "Listing files".to_string(),
        "files.read" => "Reading file".to_string(),
        "files.write" => "Writing file".to_string(),
        "files.mkdir" => "Creating folder".to_string(),
        "screen.type_fast" | "screen.paste_text" => "Pasting text".to_string(),
        "screen.type" => {
            if get_str(args, "text").chars().count() > 20 {
                "Pasting text".to_string()
            } else {
                "Typing text".to_string()
            }
        }
        "screen.key" => {
            let k: String = get_str(args, "key").chars().take(14).collect();
            if k.is_empty() {
                "Pressing key".to_string()
            } else {
                format!("Pressing {}", k)
            }
        }
        "screen.click" | "screen.click_verify" | "screen.tap" => "Clicking screen".to_string(),
        "screen.long_press" => "Holding click".to_string(),
        "screen.swipe" => "Dragging screen".to_string(),
        "screen.scroll" => "Scrolling".to_string(),
        "screen.actions" => "Running batch".to_string(),
        "screen.screenshot" => "Taking screenshot".to_string(),
        "screen.back" => "Going back".to_string(),
        "screen.home" => "Showing desktop".to_string(),
        "device.info" => "Reading PC info".to_string(),
        "device.shutdown" => "Scheduling shutdown".to_string(),
        "device.shutdown_cancel" => "Cancelling shutdown".to_string(),
        _ => return None,
    };
    Some(label)
}

fn read_file_capped(path: &Path, cap: usize) -> (Vec<u8>, usize) {
    let Ok(f) = fs::File::open(path) else {
        return (Vec::new(), 0);
    };
    read_pipe_capped(f, cap)
}

fn escape_cmd_echo(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '^' | '&' | '|' | '<' | '>' | '%' => {
                out.push('^');
                out.push(ch);
            }
            '\r' | '\n' => out.push(' '),
            _ => out.push(ch),
        }
    }
    out
}

pub fn call_tool(state: &Arc<AppState>, name: &str, args: &Value) -> Result<Value, ToolError> {
    let visible = state.is_visible_mode();
    let action_label = if visible {
        describe_action(name, args)
    } else {
        None
    };
    if let Some(ref lbl) = action_label {
        state.set_action(lbl.clone());
        state.log(lbl.clone());
    }
    let res = call_tool_impl(state, name, args);
    if action_label.is_some() {
        state.finish_action();
    }
    let mut result = res?;
    if name.starts_with("screen.") {
        if let Some(obj) = result.as_object_mut() {
            obj.entry("foreground")
                .or_insert_with(win32::foreground_window);
            if !obj.contains_key("cursor") {
                obj.insert(
                    "cursor".to_string(),
                    win32::cursor_pos().unwrap_or(Value::Null),
                );
            }
        }
    }
    Ok(result)
}

fn call_tool_impl(state: &Arc<AppState>, name: &str, args: &Value) -> Result<Value, ToolError> {
    let perm = tool_permission(name)
        .ok_or_else(|| ToolError::BadRequest(format!("unknown tool: {}", name)))?;

    // Pause blocks ALL agent actions (screen, click, type, file, shell, apps, device, power)
    // without modifying any permission toggle.
    ensure_allowed(state, perm)?;

    match name {
        "device.info" => Ok(win32::device_info(VERSION)),

        "device.shutdown" => {
            let delay = get_i64(args, "delaySeconds", 30).clamp(0, 3600);
            let msg = format!("{}: remote shutdown requested", APP_NAME);
            ensure_allowed(state, "power")?;
            Command::new("shutdown.exe")
                .args(["/s", "/t", &delay.to_string(), "/c", &msg])
                .output()
                .map_err(|e| ToolError::Internal(e.to_string()))?;
            state.log(format!("Remote shutdown scheduled in {}s (cancellable).", delay));
            Ok(json!({
                "scheduled": true,
                "delaySeconds": delay,
                "cancelWith": "device.shutdown_cancel"
            }))
        }

        "device.shutdown_cancel" => {
            ensure_allowed(state, "power")?;
            let out = Command::new("shutdown.exe")
                .args(["/a"])
                .output()
                .map_err(|e| ToolError::Internal(e.to_string()))?;
            let rc = out.status.code().unwrap_or(-1);
            state.log(format!("Remote shutdown cancel requested (rc={}).", rc));
            Ok(json!({
                "cancelled": rc == 0,
                "note": "rc!=0 usually means no shutdown was pending"
            }))
        }

        "files.list" => {
            let opt_sub = args
                .get("path")
                .and_then(|v| v.as_str())
                .or_else(|| args.get("name").and_then(|v| v.as_str()))
                .map(|s| s.trim())
                .filter(|s| !s.is_empty());
            let dir_path = match opt_sub {
                Some(sub) => safe_approved_path(state, sub, true)?,
                None => PathBuf::from(state.approved_folder()),
            };
            let folder = clean_display_path(&dir_path);
            let mut items: Vec<(bool, String, u64)> = Vec::new();
            let entries = fs::read_dir(&dir_path).map_err(|e| ToolError::Internal(e.to_string()))?;
            for entry in entries.flatten() {
                if let Ok(meta) = entry.metadata() {
                    let is_dir = meta.is_dir();
                    if is_dir || meta.is_file() {
                        items.push((
                            is_dir,
                            entry.file_name().to_string_lossy().to_string(),
                            if is_dir { 0 } else { meta.len() },
                        ));
                    }
                }
            }
            // Sort folders first, then files, case-insensitively.
            items.sort_by(|a, b| {
                b.0.cmp(&a.0)
                    .then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase()))
            });
            let mut files = Vec::new();
            for (is_dir, n, sz) in items {
                files.push(json!({
                    "name": n,
                    "sizeBytes": sz,
                    "isDir": is_dir,
                    "type": if is_dir { "folder" } else { "file" }
                }));
            }
            Ok(json!({ "folder": folder, "files": files }))
        }

        "files.read" => {
            let req_name = get_file_arg(args)?;
            let target = safe_approved_path(state, &req_name, false)?;
            if !target.exists() {
                return Err(ToolError::BadRequest(format!("file not found: {}", req_name)));
            }
            let meta = fs::metadata(&target)
                .map_err(|e| ToolError::Permission(format!("cannot read file metadata: {}", e)))?;
            if meta.is_dir() {
                return Err(ToolError::Permission(
                    "target is a folder, not a file".to_string(),
                ));
            }
            if meta.len() > 1024 * 1024 {
                return Err(ToolError::BadRequest("file larger than 1MB".to_string()));
            }
            ensure_allowed(state, "files")?;
            let bytes = fs::read(&target).map_err(|e| ToolError::Internal(e.to_string()))?;
            let content = String::from_utf8_lossy(&bytes).to_string();
            let fname = target
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default();
            Ok(json!({ "name": fname, "content": content }))
        }

        "files.write" => {
            let req_name = get_file_arg(args)?;
            let target = safe_approved_path(state, &req_name, false)?;
            if target.exists() && target.is_dir() {
                return Err(ToolError::Permission(
                    "cannot overwrite a folder; specify a file name".to_string(),
                ));
            }
            let content = get_str(args, "content");
            let data = content.as_bytes();
            if data.len() > 1024 * 1024 {
                return Err(ToolError::BadRequest("content larger than 1MB".to_string()));
            }
            if let Some(parent) = target.parent() {
                ensure_allowed(state, "files")?;
                fs::create_dir_all(parent).map_err(|e| ToolError::Internal(e.to_string()))?;
            }
            ensure_allowed(state, "files")?;
            fs::write(&target, data).map_err(|e| ToolError::Internal(e.to_string()))?;
            let display = clean_display_path(&target);
            state.log(format!("files.write: {} ({} bytes)", display, data.len()));
            let fname = target
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default();
            Ok(json!({
                "path": display,
                "name": fname,
                "bytesWritten": data.len()
            }))
        }

        "files.mkdir" => {
            let req_name = get_file_arg(args)?;
            let target = safe_approved_path(state, &req_name, true)?;
            ensure_allowed(state, "files")?;
            fs::create_dir_all(&target).map_err(|e| ToolError::Internal(e.to_string()))?;
            let display = clean_display_path(&target);
            state.log(format!("files.mkdir: {}", display));
            Ok(json!({
                "path": display,
                "created": true
            }))
        }

        "shell.exec" => {
            let command = get_str(args, "command").trim().to_string();
            if command.is_empty() {
                return Err(ToolError::BadRequest("command is required".to_string()));
            }
            let timeout_s = get_i64(args, "timeoutSeconds", 30).clamp(1, 120) as u64;
            let folder = state.approved_folder();
            let preview: String = command.chars().take(300).collect();
            if !state.is_visible_mode() {
                state.log(format!("shell.exec (timeout {}s)", timeout_s));
            }

            // Fail-closed re-check right before spawning command.
            ensure_allowed(state, "shell")?;
            const CAP_BYTES: usize = 20_000;
            let visible = state.is_visible_mode();
            if visible {
                // Visible mode: launch native conhost.exe (bypasses Windows Terminal cold-start overhead)
                // with a real visible CMD window titled "AgentToPC - Running command".
                let stamp = format!(
                    "{}_{}",
                    std::process::id(),
                    state.start_instant.elapsed().as_nanos()
                );
                let tmp = std::env::temp_dir();
                let bat_path = tmp.join(format!("agenttopc_cmd_{}.cmd", stamp));
                let out_path = tmp.join(format!("agenttopc_out_{}.tmp", stamp));
                let err_path = tmp.join(format!("agenttopc_err_{}.tmp", stamp));
                let rc_path = tmp.join(format!("agenttopc_rc_{}.tmp", stamp));
                // Use `call :agenttopc_run` so commands with quotes, spaces, pipes, parens, and unicode work safely;
                // redirect `>"<rc>" echo %RC%` so single-digit exit codes (0..9) are never parsed as fd redirects.
                let script = format!(
                    "@echo off\r\ntitle AgentToPC - Running command\r\necho ^> {}\r\necho.\r\ncall :agenttopc_run >\"{}\" 2>\"{}\"\r\nset \"RC=%ERRORLEVEL%\"\r\n>\"{}\" echo %RC%\r\nfor %%F in (\"{}\") do if %%~zF gtr 0 type \"{}\"\r\nfor %%F in (\"{}\") do if %%~zF gtr 0 type \"{}\"\r\nexit /b %RC%\r\n:agenttopc_run\r\n{}\r\n",
                    escape_cmd_echo(&preview),
                    out_path.to_string_lossy(),
                    err_path.to_string_lossy(),
                    rc_path.to_string_lossy(),
                    out_path.to_string_lossy(),
                    out_path.to_string_lossy(),
                    err_path.to_string_lossy(),
                    err_path.to_string_lossy(),
                    command,
                );
                fs::write(&bat_path, script).map_err(|e| ToolError::Internal(e.to_string()))?;

                let mut child = Command::new("conhost.exe")
                    .args(["cmd.exe", "/D", "/C", &bat_path.to_string_lossy()])
                    .current_dir(&folder)
                    .spawn()
                    .map_err(|e| {
                        let _ = fs::remove_file(&bat_path);
                        ToolError::Internal(e.to_string())
                    })?;

                let pid = child.id();
                let deadline = Instant::now() + Duration::from_secs(timeout_s);
                let mut timed_out = false;
                let proc_code = loop {
                    match child.try_wait() {
                        Ok(Some(status)) => break status.code(),
                        Ok(None) => {
                            if Instant::now() >= deadline {
                                timed_out = true;
                                let _ = Command::new("taskkill")
                                    .args(["/PID", &pid.to_string(), "/T", "/F"])
                                    .creation_flags(0x0800_0000)
                                    .output();
                                let _ = child.kill();
                                let _ = child.wait();
                                break None;
                            }
                            thread::sleep(Duration::from_millis(2));
                        }
                        Err(_) => break None,
                    }
                };
                let exit_code = if timed_out {
                    None
                } else {
                    fs::read_to_string(&rc_path)
                        .ok()
                        .and_then(|s| s.trim().parse::<i32>().ok())
                        .or(proc_code)
                };
                let (raw_out, orig_out_bytes) = read_file_capped(&out_path, CAP_BYTES);
                let (raw_err, orig_err_bytes) = read_file_capped(&err_path, CAP_BYTES);
                let _ = fs::remove_file(&bat_path);
                let _ = fs::remove_file(&out_path);
                let _ = fs::remove_file(&err_path);
                let _ = fs::remove_file(&rc_path);
                let (stdout, stdout_trunc) =
                    format_capped_output(&raw_out, orig_out_bytes, CAP_BYTES);
                let (stderr, stderr_trunc) =
                    format_capped_output(&raw_err, orig_err_bytes, CAP_BYTES);
                return Ok(json!({
                    "exitCode": exit_code,
                    "timedOut": timed_out,
                    "cwd": folder,
                    "stdout": stdout,
                    "stderr": stderr,
                    "stdoutTruncated": stdout_trunc,
                    "stderrTruncated": stderr_trunc,
                    "stdoutBytes": orig_out_bytes,
                    "stderrBytes": orig_err_bytes
                }));
            }

            let mut child = Command::new("cmd.exe")
                .args(["/C", &command])
                .current_dir(&folder)
                .creation_flags(0x0800_0000)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|e| ToolError::Internal(e.to_string()))?;

            // Drain stdout/stderr concurrently on reader threads so pipes never deadlock at >64 KB.
            let pid = child.id();
            let out_handle = child
                .stdout
                .take()
                .map(|pipe| thread::spawn(move || read_pipe_capped(pipe, CAP_BYTES)));
            let err_handle = child
                .stderr
                .take()
                .map(|pipe| thread::spawn(move || read_pipe_capped(pipe, CAP_BYTES)));

            let deadline = Instant::now() + Duration::from_secs(timeout_s);
            let mut timed_out = false;
            let exit_code = loop {
                match child.try_wait() {
                    Ok(Some(status)) => break status.code(),
                    Ok(None) => {
                        if Instant::now() >= deadline {
                            timed_out = true;
                            // Kill the entire process tree spawned by cmd.exe.
                            let _ = Command::new("taskkill")
                                .args(["/PID", &pid.to_string(), "/T", "/F"])
                                .creation_flags(0x0800_0000)
                                .output();
                            let _ = child.kill();
                            let _ = child.wait();
                            break None;
                        }
                        thread::sleep(Duration::from_millis(25));
                    }
                    Err(_) => break None,
                }
            };
            let (raw_out, orig_out_bytes) = out_handle
                .and_then(|h| h.join().ok())
                .unwrap_or_else(|| (Vec::new(), 0));
            let (raw_err, orig_err_bytes) = err_handle
                .and_then(|h| h.join().ok())
                .unwrap_or_else(|| (Vec::new(), 0));
            let (stdout, stdout_trunc) = format_capped_output(&raw_out, orig_out_bytes, CAP_BYTES);
            let (stderr, stderr_trunc) = format_capped_output(&raw_err, orig_err_bytes, CAP_BYTES);
            Ok(json!({
                "exitCode": exit_code,
                "timedOut": timed_out,
                "cwd": folder,
                "stdout": stdout,
                "stderr": stderr,
                "stdoutTruncated": stdout_trunc,
                "stderrTruncated": stderr_trunc,
                "stdoutBytes": orig_out_bytes,
                "stderrBytes": orig_err_bytes
            }))
        }

        "apps.list" => Ok(json!({ "apps": win32::scan_apps() })),

        "apps.open" => {
            // Strictly allowlisted to Start Menu shortcuts (.lnk/.url) returned by scan_apps().
            // Never accepts arbitrary executables, scripts, URLs, or shell metacharacters.
            let raw_path = args.get("path").and_then(|v| v.as_str()).map(|s| s.trim());
            let raw_name = args.get("name").and_then(|v| v.as_str()).map(|s| s.trim());
            if let Some(p) = raw_path {
                if has_shell_metachar(p) {
                    return Err(ToolError::Permission(
                        "apps.open blocked: path contains disallowed shell characters".to_string(),
                    ));
                }
            }
            if let Some(n) = raw_name {
                if has_shell_metachar(n) {
                    return Err(ToolError::Permission(
                        "apps.open blocked: name contains disallowed shell characters".to_string(),
                    ));
                }
            }

            let apps = win32::scan_apps();
            let mut chosen: Option<String> = None;

            if let Some(req_path) = raw_path.filter(|s| !s.is_empty()) {
                let req_canon = fs::canonicalize(req_path).ok();
                for a in &apps {
                    if let Some(ap) = a.get("path").and_then(|v| v.as_str()) {
                        let exact_str = ap.eq_ignore_ascii_case(req_path);
                        let exact_canon = match (&req_canon, fs::canonicalize(ap).ok()) {
                            (Some(rc), Some(ac)) => rc == &ac,
                            _ => false,
                        };
                        if exact_str || exact_canon {
                            chosen = Some(ap.to_string());
                            break;
                        }
                    }
                }
                if chosen.is_none() {
                    return Err(ToolError::Permission(
                        "apps.open blocked: path is not in the Start Menu app allowlist"
                            .to_string(),
                    ));
                }
            } else if let Some(wanted_raw) = raw_name.filter(|s| !s.is_empty()) {
                let wanted = wanted_raw.to_lowercase();
                for a in &apps {
                    if a.get("name")
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_lowercase())
                        == Some(wanted.clone())
                    {
                        chosen = a.get("path").and_then(|v| v.as_str()).map(|s| s.to_string());
                        break;
                    }
                }
                if chosen.is_none() {
                    for a in &apps {
                        if a.get("name")
                            .and_then(|v| v.as_str())
                            .map(|s| s.to_lowercase().contains(&wanted))
                            .unwrap_or(false)
                        {
                            chosen = a.get("path").and_then(|v| v.as_str()).map(|s| s.to_string());
                            break;
                        }
                    }
                }
            }

            let p = chosen.ok_or_else(|| {
                ToolError::BadRequest("app not found in allowlist; call apps.list first".to_string())
            })?;
            // Allowlist defense-in-depth: only .lnk/.url shortcuts OR exact allowlisted shell:AppsFolder\<AppID>
            let is_uwp = p.starts_with("shell:AppsFolder\\");
            let ext_ok = Path::new(&p)
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.eq_ignore_ascii_case("lnk") || e.eq_ignore_ascii_case("url"))
                .unwrap_or(false);
            if (!is_uwp && !ext_ok) || has_shell_metachar(&p) {
                return Err(ToolError::Permission(
                    "apps.open blocked: target is not an allowed Start Menu or Store app"
                        .to_string(),
                ));
            }
            // Fail-closed permission + pause re-check right before launching.
            ensure_allowed(state, "apps")?;
            win32::shell_open(&p).map_err(ToolError::Internal)?;
            Ok(json!({ "launched": p }))
        }

        "screen.size" => {
            let (w, h) = win32::screen_size();
            Ok(json!({ "width": w, "height": h }))
        }

        "screen.screenshot" => {
            let max_w = get_u64(args, "maxWidth", 1280) as u32;
            let q = get_u64(args, "quality", 70) as u8;
            ensure_allowed(state, "screen_control")?;
            // Border window uses WDA_EXCLUDEFROMCAPTURE so it never appears in captures.
            let (data, fmt, w, h, cap_path) =
                win32::capture_screen(max_w, q, None).map_err(ToolError::Internal)?;
            ensure_allowed(state, "screen_control")?;
            Ok(json!({
                "format": fmt,
                "width": w,
                "height": h,
                "capturePath": cap_path,
                "base64": B64.encode(data)
            }))
        }

        "screen.frame" => {
            state.frame_calls.fetch_add(1, Ordering::Relaxed);
            let now_ms = state.start_instant.elapsed().as_millis() as u64;
            let prev_poll_ms = state.last_frame_poll_ms.swap(now_ms, Ordering::AcqRel);
            let was_idle = prev_poll_ms == 0 || now_ms.saturating_sub(prev_poll_ms) >= 2000;
            let cur_w = state.frame_width.load(Ordering::Relaxed);
            let cur_q = state.frame_quality.load(Ordering::Relaxed) as u8;
            if let Some(want_w) = args.get("maxWidth").and_then(|v| v.as_u64()) {
                let want_w = want_w as u32;
                if want_w != cur_w {
                    let t0 = Instant::now();
                    let q = get_u64(args, "quality", cur_q as u64) as u8;
                    let (data, fmt, w, h, cap_path) =
                        win32::capture_screen(want_w, q, None).map_err(ToolError::Internal)?;
                    ensure_allowed(state, "screen_sharing")?;
                    return Ok(json!({
                        "format": fmt,
                        "width": w,
                        "height": h,
                        "ageMs": 0,
                        "captureMs": t0.elapsed().as_millis() as u64,
                        "capturePath": cap_path,
                        "fps": state.stream_fps.load(Ordering::Relaxed),
                        "base64": B64.encode(data)
                    }));
                }
            }
            // First poll after idle (>=2s): wake the single-owner capture thread via Condvar
            // and wait for a fresh frame (seq advanced) instead of racing capture_jpeg on two threads!
            if was_idle {
                let t0 = Instant::now();
                let prev_seq = {
                    let slot = state.latest_frame.lock().unwrap();
                    slot.frame.as_ref().map(|f| f.seq).unwrap_or(0)
                };
                state.wake_capture();
                let fresh = {
                    let guard = state.latest_frame.lock().unwrap();
                    let (guard, _) = state
                        .frame_cond
                        .wait_timeout_while(guard, Duration::from_millis(500), |s| {
                            s.frame.as_ref().map(|f| f.seq).unwrap_or(0) <= prev_seq
                        })
                        .unwrap();
                    guard.frame.clone()
                };
                ensure_allowed(state, "screen_sharing")?;
                if let Some(frame) = fresh {
                    return Ok(json!({
                        "format": frame.format,
                        "width": frame.width,
                        "height": frame.height,
                        "ageMs": frame.captured_at.elapsed().as_millis() as u64,
                        "captureMs": t0.elapsed().as_millis() as u64,
                        "capturePath": frame.capture_path,
                        "fps": state.stream_fps.load(Ordering::Relaxed),
                        "base64": B64.encode(&*frame.data)
                    }));
                }
                return Err(ToolError::Internal(
                    "Screen Sharing is ON but no frame yet; wait a second and retry.".to_string(),
                ));
            }
            let frame = {
                let guard = state.latest_frame.lock().unwrap();
                if guard.frame.is_none() {
                    let (guard, _) = state
                        .frame_cond
                        .wait_timeout(guard, Duration::from_millis(2000))
                        .unwrap();
                    guard.frame.clone()
                } else {
                    guard.frame.clone()
                }
            };
            let frame = frame.ok_or_else(|| {
                ToolError::Internal(
                    "Screen Sharing is ON but no frame yet; wait a second and retry.".to_string(),
                )
            })?;
            ensure_allowed(state, "screen_sharing")?;
            Ok(json!({
                "format": frame.format,
                "width": frame.width,
                "height": frame.height,
                "ageMs": frame.captured_at.elapsed().as_millis() as u64,
                "capturePath": frame.capture_path,
                "fps": state.stream_fps.load(Ordering::Relaxed),
                "base64": B64.encode(&*frame.data)
            }))
        }

        "screen.frame_region" => {
            let t0 = Instant::now();
            let reg = win32::Region {
                x: clamp01(get_f64(args, "x", None)?),
                y: clamp01(get_f64(args, "y", None)?),
                w: get_f64(args, "w", None)?.clamp(0.02, 1.0),
                h: get_f64(args, "h", None)?.clamp(0.02, 1.0),
            };
            let max_w = get_u64(args, "maxWidth", 1280) as u32;
            let q = get_u64(args, "quality", 75) as u8;
            let (data, fmt, w, h, cap_path) =
                win32::capture_screen(max_w, q, Some(reg)).map_err(ToolError::Internal)?;
            ensure_allowed(state, "screen_sharing")?;
            Ok(json!({
                "format": fmt,
                "width": w,
                "height": h,
                "region": { "x": reg.x, "y": reg.y, "w": reg.w, "h": reg.h },
                "captureMs": t0.elapsed().as_millis() as u64,
                "capturePath": cap_path,
                "base64": B64.encode(data)
            }))
        }

        "screen.frame_config" => {
            if let Some(v) = args.get("maxWidth").and_then(|v| v.as_u64()) {
                state
                    .frame_width
                    .store((v as u32).clamp(640, 1920), Ordering::Relaxed);
            }
            if let Some(v) = args.get("quality").and_then(|v| v.as_u64()) {
                state
                    .frame_quality
                    .store((v as u32).clamp(20, 92), Ordering::Relaxed);
            }
            if let Some(v) = args.get("fps").and_then(|v| v.as_u64()) {
                state
                    .frame_fps_target
                    .store((v as u32).clamp(1, 15), Ordering::Relaxed);
            }
            let mw = state.frame_width.load(Ordering::Relaxed);
            let q = state.frame_quality.load(Ordering::Relaxed);
            let fps = state.frame_fps_target.load(Ordering::Relaxed);
            state.log(format!("Frame config: {}px q{} target {} fps", mw, q, fps));
            Ok(json!({
                "maxWidth": mw,
                "quality": q,
                "fpsTarget": fps,
                "fpsActual": state.stream_fps.load(Ordering::Relaxed)
            }))
        }

        "screen.cursor_move" => {
            let x = clamp01(get_f64(args, "x", None)?);
            let y = clamp01(get_f64(args, "y", None)?);
            ensure_allowed(state, "screen_control")?;
            let pos = win32::mouse_move_norm(x, y);
            Ok(json!({ "moved": { "x": x, "y": y }, "cursor": pos }))
        }

        "screen.tap" => {
            let x = clamp01(get_f64(args, "x", None)?);
            let y = clamp01(get_f64(args, "y", None)?);
            let btn = args.get("button").and_then(|v| v.as_str()).unwrap_or("left");
            let settle = get_u64(args, "settleMs", 15);
            let hold = get_u64(args, "holdMs", 10);
            ensure_allowed(state, "screen_control")?;
            let pos = win32::mouse_click_norm(x, y, btn, hold, false, settle);
            let mut res = json!({ "tapped": { "x": x, "y": y }, "cursor": pos });
            maybe_attach_frame(state, args, &mut res)?;
            Ok(res)
        }

        "screen.click" => {
            let x = clamp01(get_f64(args, "x", None)?);
            let y = clamp01(get_f64(args, "y", None)?);
            let btn = args.get("button").and_then(|v| v.as_str()).unwrap_or("left");
            let double = get_bool(args, "double", false);
            let settle = get_u64(args, "settleMs", 15);
            let hold = get_u64(args, "holdMs", 10);
            ensure_allowed(state, "screen_control")?;
            let pos = win32::mouse_click_norm(x, y, btn, hold, double, settle);
            let (px, py) = win32::norm_to_pixel(x, y);
            let mut res = json!({
                "clicked": { "x": x, "y": y, "pixelX": px, "pixelY": py },
                "cursor": pos
            });
            maybe_attach_frame(state, args, &mut res)?;
            Ok(res)
        }

        "screen.click_verify" => {
            let x = clamp01(get_f64(args, "x", None)?);
            let y = clamp01(get_f64(args, "y", None)?);
            let btn = args.get("button").and_then(|v| v.as_str()).unwrap_or("left");
            let double = get_bool(args, "double", false);
            let settle = get_u64(args, "settleMs", 60);
            let wait_ms = get_u64(args, "waitMs", 450);
            let fg_before = win32::foreground_window();
            let hash_before = region_hash(x, y).map_err(ToolError::Internal)?;
            ensure_allowed(state, "screen_control")?;
            let pos = win32::mouse_click_norm(x, y, btn, 0, double, settle);
            thread::sleep(Duration::from_millis(wait_ms));
            let hash_after = region_hash(x, y).map_err(ToolError::Internal)?;
            let changed = hash_before != hash_after;
            let mut res = json!({
                "clicked": { "x": x, "y": y },
                "cursor": pos,
                "changed": changed,
                "hashBefore": hash_before,
                "hashAfter": hash_after,
                "foregroundBefore": fg_before
            });
            if let Some(exp) = args
                .get("expect_change")
                .or_else(|| args.get("expectChange"))
                .and_then(|v| v.as_bool())
            {
                res["expectChange"] = json!(exp);
                res["expectationMet"] = json!(changed == exp);
            }
            Ok(res)
        }

        "screen.type_fast" | "screen.paste_text" => {
            let text = get_str(args, "text");
            if text.chars().count() > 10_000 {
                return Err(ToolError::BadRequest(
                    "text too long (max 10000 chars)".to_string(),
                ));
            }
            if let Err((msg, expected, actual)) = check_foreground_guard(args) {
                return Err(ToolError::Permission(format!(
                    "{} (expected={}, actual={})",
                    msg, expected, actual
                )));
            }
            let restore = get_bool(args, "restoreClipboard", true);
            ensure_allowed(state, "screen_control")?;
            let method = win32::paste_text(text, restore);
            let mut res = json!({ "pastedChars": text.chars().count(), "method": method });
            maybe_attach_frame(state, args, &mut res)?;
            Ok(res)
        }

        "screen.scroll" => {
            let x = clamp01(get_f64(args, "x", Some(0.5))?);
            let y = clamp01(get_f64(args, "y", Some(0.5))?);
            let dy = get_i64(args, "dy", 600) as i32;
            ensure_allowed(state, "screen_control")?;
            win32::mouse_scroll_norm(x, y, dy);
            Ok(json!({ "scrolled": { "x": x, "y": y, "dy": dy } }))
        }

        "screen.actions" => {
            let steps = args
                .get("actions")
                .and_then(|v| v.as_array())
                .ok_or_else(|| ToolError::BadRequest("actions must be a non-empty list".to_string()))?;
            if steps.is_empty() {
                return Err(ToolError::BadRequest(
                    "actions must be a non-empty list".to_string(),
                ));
            }
            if steps.len() > 50 {
                return Err(ToolError::BadRequest("max 50 actions per batch".to_string()));
            }
            let stop_on_err = get_bool(args, "stopOnError", true);
            let mut results = Vec::new();
            let mut completed = 0usize;
            let mut failed_guard = false;
            let t_start = Instant::now();
            for (i, step) in steps.iter().enumerate() {
                let t0 = Instant::now();
                let stype = step.get("type").and_then(|v| v.as_str()).unwrap_or("");
                match run_one_action(state, step) {
                    Ok(()) => {
                        completed += 1;
                        results.push(json!({
                            "i": i,
                            "type": stype,
                            "ok": true,
                            "ms": t0.elapsed().as_millis() as u64,
                            "foreground": win32::foreground_window()
                        }));
                    }
                    Err((e, exp_opt, act_opt)) => {
                        let emsg = match e {
                            ToolError::BadRequest(m)
                            | ToolError::Permission(m)
                            | ToolError::Internal(m) => m,
                        };
                        let mut entry = json!({
                            "i": i,
                            "type": stype,
                            "ok": false,
                            "ms": t0.elapsed().as_millis() as u64,
                            "error": emsg,
                            "foreground": win32::foreground_window()
                        });
                        if let Some(exp) = exp_opt {
                            entry["expected"] = exp;
                            failed_guard = true;
                        }
                        if let Some(act) = act_opt {
                            entry["actual"] = act;
                        }
                        results.push(entry);
                        if stop_on_err || failed_guard {
                            break;
                        }
                    }
                }
            }
            let mut res = json!({
                "steps": results,
                "completed": completed,
                "totalMs": t_start.elapsed().as_millis() as u64
            });
            maybe_attach_frame(state, args, &mut res)?;
            Ok(res)
        }

        "screen.long_press" => {
            let x = clamp01(get_f64(args, "x", None)?);
            let y = clamp01(get_f64(args, "y", None)?);
            let dur = get_u64(args, "durationMs", 600);
            ensure_allowed(state, "screen_control")?;
            win32::mouse_click_norm(x, y, "left", dur, false, 60);
            Ok(json!({ "longPressed": { "x": x, "y": y } }))
        }

        "screen.swipe" => {
            let x1 = clamp01(get_f64(args, "x1", None)?);
            let y1 = clamp01(get_f64(args, "y1", None)?);
            let x2 = clamp01(get_f64(args, "x2", None)?);
            let y2 = clamp01(get_f64(args, "y2", None)?);
            let dur = get_u64(args, "durationMs", 300);
            ensure_allowed(state, "screen_control")?;
            win32::mouse_drag_norm(x1, y1, x2, y2, dur);
            Ok(json!({ "swiped": true }))
        }

        "screen.type" => {
            let text = get_str(args, "text");
            if text.chars().count() > 5000 {
                return Err(ToolError::BadRequest(
                    "text too long (max 5000 chars)".to_string(),
                ));
            }
            if let Err((msg, expected, actual)) = check_foreground_guard(args) {
                return Err(ToolError::Permission(format!(
                    "{} (expected={}, actual={})",
                    msg, expected, actual
                )));
            }
            ensure_allowed(state, "screen_control")?;
            let char_count = text.chars().count();
            let mut res = if char_count > 20 {
                let method = win32::paste_text(text, true);
                json!({
                    "typedChars": char_count,
                    "method": method,
                    "clipboardRestored": true
                })
            } else {
                let (typed, sent, expected_ev) = win32::type_text(text);
                json!({
                    "typedChars": typed,
                    "method": "typed",
                    "sentEvents": sent,
                    "expectedEvents": expected_ev
                })
            };
            maybe_attach_frame(state, args, &mut res)?;
            Ok(res)
        }

        "screen.key" => {
            let spec = get_str(args, "key");
            ensure_allowed(state, "screen_control")?;
            win32::press_key(spec).map_err(ToolError::BadRequest)?;
            let mut res = json!({ "pressed": spec });
            maybe_attach_frame(state, args, &mut res)?;
            Ok(res)
        }

        "screen.back" => {
            ensure_allowed(state, "screen_control")?;
            win32::press_key("alt+left").map_err(ToolError::Internal)?;
            Ok(json!({ "action": "back" }))
        }

        "screen.home" => {
            ensure_allowed(state, "screen_control")?;
            win32::press_key("win+d").map_err(ToolError::Internal)?;
            Ok(json!({ "action": "home" }))
        }

        _ => Err(ToolError::BadRequest(format!("unimplemented tool: {}", name))),
    }
}

#[cfg(test)]
mod tests {
    use super::{format_capped_output, has_shell_metachar, read_pipe_capped};

    #[test]
    fn pipe_cap_counts_total_bytes() {
        let data = vec![b'A'; 50_000];
        let (kept, total) = read_pipe_capped(&data[..], 20_000);
        assert_eq!(kept.len(), 20_000);
        assert_eq!(total, 50_000);
        let (txt, trunc) = format_capped_output(&kept, total, 20_000);
        assert!(trunc);
        assert!(txt.contains("50000 bytes total"));
        assert!(txt.contains("truncated"));
    }

    #[test]
    fn pipe_under_cap_not_truncated() {
        let data = b"hello world";
        let (kept, total) = read_pipe_capped(&data[..], 20_000);
        let (txt, trunc) = format_capped_output(&kept, total, 20_000);
        assert!(!trunc);
        assert_eq!(txt, "hello world");
    }

    #[test]
    fn rejects_shell_metachars() {
        assert!(has_shell_metachar("calc.exe & whoami"));
        assert!(has_shell_metachar("foo|bar"));
        assert!(has_shell_metachar("foo;bar"));
        assert!(has_shell_metachar("foo$(id)"));
        assert!(!has_shell_metachar(
            r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\Accessories\Notepad.lnk"
        ));
    }

    #[test]
    fn rejects_reserved_names_and_ads() {
        use super::has_blocked_segment;
        for bad in [
            "CON",
            "con.txt",
            "NUL",
            "aux.log",
            "PRN",
            "COM1",
            "com9.dat",
            "LPT1",
            "lpt9.txt",
            "sub/nul.txt",
            "file.txt:stream",
            "sub/a:b",
        ] {
            assert!(has_blocked_segment(bad).is_some(), "should block {}", bad);
        }
        for good in ["notes.txt", "console.txt", "sub/my_file.md", "report.2026.csv"] {
            assert!(has_blocked_segment(good).is_none(), "should allow {}", good);
        }
    }
}
