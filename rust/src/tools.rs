use crate::config::{APP_NAME, VERSION};
use crate::state::{AppState, PAUSED_ERROR};
use crate::win32;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs;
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
         "description": "Mouse click at normalized {x,y}. Optional {button:'right'}."},
        {"name": "screen.long_press", "permission": "screen_control",
         "description": "Mouse press-and-hold at {x,y}, optional {durationMs} default 600."},
        {"name": "screen.swipe", "permission": "screen_control",
         "description": "Mouse drag {x1,y1,x2,y2,durationMs} (scroll by dragging scrollbar / select text)."},
        {"name": "screen.type", "permission": "screen_control",
         "description": "Type text with the keyboard (unicode). Args: {text}. Desktop-only tool."},
        {"name": "screen.key", "permission": "screen_control",
         "description": "Press a key or combo: 'enter','esc','tab','ctrl+c','alt+tab','win+d', arrows, F1-F12."},
        {"name": "screen.back", "permission": "screen_control",
         "description": "Back navigation (Alt+Left)."},
        {"name": "screen.home", "permission": "screen_control",
         "description": "Show desktop (Win+D)."},
        {"name": "screen.click", "permission": "screen_control",
         "description": "Atomic move+settle+click {x,y,button:left|right|middle,double:bool,settleMs}. Returns actual cursor pixel coords + foreground window."},
        {"name": "screen.click_verify", "permission": "screen_control",
         "description": "Click {x,y,...} then hash a region around the point before/after: returns changed bool + foreground before/after."},
        {"name": "screen.type_fast", "permission": "screen_control",
         "description": "Paste text instantly via clipboard Ctrl+V {text,restoreClipboard:true}. Falls back to typing if clipboard busy."},
        {"name": "screen.paste_text", "permission": "screen_control",
         "description": "Alias of screen.type_fast."},
        {"name": "screen.scroll", "permission": "screen_control",
         "description": "Mouse wheel at {x,y,dy} (dy>0 down, 120=one notch, e.g. 600)."},
        {"name": "screen.actions", "permission": "screen_control",
         "description": "BATCH: {actions:[{type:click|tap|move|key|type|paste|wait|swipe|scroll|long_press, ...}], stopOnError:true} executed server-side in ONE call. Max 50 steps."}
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
    let (data, _, _, _) = win32::capture_screen(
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

fn run_one_action(step: &Value) -> Result<(), ToolError> {
    let t = get_str(step, "type").to_lowercase();
    match t.as_str() {
        "click" | "tap" => {
            let x = clamp01(get_f64(step, "x", None)?);
            let y = clamp01(get_f64(step, "y", None)?);
            let btn = step.get("button").and_then(|v| v.as_str()).unwrap_or("left");
            let double = get_bool(step, "double", false);
            let settle = get_u64(step, "settleMs", 60);
            win32::mouse_click_norm(x, y, btn, 0, double, settle);
        }
        "move" | "cursor_move" => {
            let x = clamp01(get_f64(step, "x", None)?);
            let y = clamp01(get_f64(step, "y", None)?);
            win32::mouse_move_norm(x, y);
        }
        "key" => {
            win32::press_key(get_str(step, "key")).map_err(ToolError::BadRequest)?;
        }
        "type" => {
            let txt: String = get_str(step, "text").chars().take(5000).collect();
            win32::type_text(&txt);
        }
        "paste" | "type_fast" | "paste_text" => {
            let txt: String = get_str(step, "text").chars().take(10000).collect();
            let restore = get_bool(step, "restoreClipboard", true);
            win32::paste_text(&txt, restore);
        }
        "wait" => {
            let ms = get_u64(step, "ms", 300).min(10000);
            thread::sleep(Duration::from_millis(ms));
        }
        "swipe" | "drag" => {
            let x1 = clamp01(get_f64(step, "x1", None)?);
            let y1 = clamp01(get_f64(step, "y1", None)?);
            let x2 = clamp01(get_f64(step, "x2", None)?);
            let y2 = clamp01(get_f64(step, "y2", None)?);
            let dur = get_u64(step, "durationMs", 300);
            win32::mouse_drag_norm(x1, y1, x2, y2, dur);
        }
        "scroll" => {
            let x = clamp01(get_f64(step, "x", Some(0.5))?);
            let y = clamp01(get_f64(step, "y", Some(0.5))?);
            let dy = get_i64(step, "dy", 600) as i32;
            win32::mouse_scroll_norm(x, y, dy);
        }
        "long_press" => {
            let x = clamp01(get_f64(step, "x", None)?);
            let y = clamp01(get_f64(step, "y", None)?);
            let dur = get_u64(step, "durationMs", 600);
            win32::mouse_click_norm(x, y, "left", dur, false, 60);
        }
        other => return Err(ToolError::BadRequest(format!("unknown action type: {}", other))),
    }
    Ok(())
}

pub fn call_tool(state: &Arc<AppState>, name: &str, args: &Value) -> Result<Value, ToolError> {
    let mut result = call_tool_impl(state, name, args)?;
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

    // Pause blocks every screen image endpoint regardless of toggles.
    if state.sharing_paused.load(Ordering::SeqCst)
        && matches!(name, "screen.frame" | "screen.frame_region" | "screen.screenshot")
    {
        return Err(ToolError::Permission(PAUSED_ERROR.to_string()));
    }

    if !state.perm(perm) {
        return Err(ToolError::Permission(format!(
            "permission '{}' is OFF in the agent dashboard",
            perm
        )));
    }

    match name {
        "device.info" => Ok(win32::device_info(VERSION)),

        "device.shutdown" => {
            let delay = get_i64(args, "delaySeconds", 30).clamp(0, 3600);
            let msg = format!("{}: remote shutdown requested", APP_NAME);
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
            let folder = state.approved_folder();
            let mut files = Vec::new();
            let entries = fs::read_dir(&folder).map_err(|e| ToolError::Internal(e.to_string()))?;
            let mut items: Vec<(String, u64)> = Vec::new();
            for entry in entries.flatten() {
                if let Ok(meta) = entry.metadata() {
                    if meta.is_file() {
                        items.push((
                            entry.file_name().to_string_lossy().to_string(),
                            meta.len(),
                        ));
                    }
                }
            }
            items.sort_by(|a, b| a.0.cmp(&b.0));
            for (n, sz) in items {
                files.push(json!({ "name": n, "sizeBytes": sz }));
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
                fs::create_dir_all(parent).map_err(|e| ToolError::Internal(e.to_string()))?;
            }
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
            state.log(format!("shell.exec (timeout {}s): {}", timeout_s, preview));

            let mut child = Command::new("cmd.exe")
                .args(["/C", &command])
                .current_dir(&folder)
                .creation_flags(0x0800_0000)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|e| ToolError::Internal(e.to_string()))?;

            let deadline = Instant::now() + Duration::from_secs(timeout_s);
            let mut timed_out = false;
            let exit_code = loop {
                match child.try_wait() {
                    Ok(Some(status)) => break status.code(),
                    Ok(None) => {
                        if Instant::now() >= deadline {
                            timed_out = true;
                            let _ = child.kill();
                            let _ = child.wait();
                            break None;
                        }
                        thread::sleep(Duration::from_millis(50));
                    }
                    Err(_) => break None,
                }
            };
            let output = child.wait_with_output().ok();
            let (raw_out, raw_err) = match output {
                Some(o) => (
                    String::from_utf8_lossy(&o.stdout).to_string(),
                    String::from_utf8_lossy(&o.stderr).to_string(),
                ),
                None => (String::new(), String::new()),
            };
            let cap = 20_000usize;
            let stdout_trunc = raw_out.chars().count() > cap;
            let stderr_trunc = raw_err.chars().count() > cap;
            let stdout: String = raw_out.chars().take(cap).collect();
            let stderr: String = raw_err.chars().take(cap).collect();
            Ok(json!({
                "exitCode": exit_code,
                "timedOut": timed_out,
                "cwd": folder,
                "stdout": stdout,
                "stderr": stderr,
                "stdoutTruncated": stdout_trunc,
                "stderrTruncated": stderr_trunc
            }))
        }

        "apps.list" => Ok(json!({ "apps": win32::scan_apps() })),

        "apps.open" => {
            let mut path = args
                .get("path")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            if path.is_none() {
                let wanted = get_str(args, "name").to_lowercase();
                if !wanted.is_empty() {
                    let apps = win32::scan_apps();
                    for a in &apps {
                        if a.get("name").and_then(|v| v.as_str()).map(|s| s.to_lowercase())
                            == Some(wanted.clone())
                        {
                            path = a.get("path").and_then(|v| v.as_str()).map(|s| s.to_string());
                            break;
                        }
                    }
                    if path.is_none() {
                        for a in &apps {
                            if a.get("name")
                                .and_then(|v| v.as_str())
                                .map(|s| s.to_lowercase().contains(&wanted))
                                .unwrap_or(false)
                            {
                                path = a.get("path").and_then(|v| v.as_str()).map(|s| s.to_string());
                                break;
                            }
                        }
                    }
                }
            }
            let p = path.ok_or_else(|| {
                ToolError::BadRequest("app not found; call apps.list first".to_string())
            })?;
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
            // Border window uses WDA_EXCLUDEFROMCAPTURE so it never appears in captures.
            let (data, fmt, w, h) =
                win32::capture_screen(max_w, q, None).map_err(ToolError::Internal)?;
            Ok(json!({
                "format": fmt,
                "width": w,
                "height": h,
                "base64": B64.encode(data)
            }))
        }

        "screen.frame" => {
            state.frame_calls.fetch_add(1, Ordering::Relaxed);
            let cur_w = state.frame_width.load(Ordering::Relaxed);
            let cur_q = state.frame_quality.load(Ordering::Relaxed) as u8;
            if let Some(want_w) = args.get("maxWidth").and_then(|v| v.as_u64()) {
                let want_w = want_w as u32;
                if want_w != cur_w {
                    let t0 = Instant::now();
                    let q = get_u64(args, "quality", cur_q as u64) as u8;
                    let (data, fmt, w, h) =
                        win32::capture_screen(want_w, q, None).map_err(ToolError::Internal)?;
                    return Ok(json!({
                        "format": fmt,
                        "width": w,
                        "height": h,
                        "ageMs": 0,
                        "captureMs": t0.elapsed().as_millis() as u64,
                        "fps": state.stream_fps.load(Ordering::Relaxed),
                        "base64": B64.encode(data)
                    }));
                }
            }
            let frame = {
                let guard = state.latest_frame.lock().unwrap();
                let (mut guard, _) = if guard.frame.is_none() {
                    state
                        .frame_cond
                        .wait_timeout(guard, Duration::from_millis(2000))
                        .unwrap()
                } else {
                    (guard, unsafe { std::mem::zeroed() })
                };
                if guard.frame.is_none() {
                    let _ = &mut guard;
                    None
                } else {
                    guard.frame.clone()
                }
            };
            let frame = frame.ok_or_else(|| {
                ToolError::Internal(
                    "Screen Sharing is ON but no frame yet; wait a second and retry.".to_string(),
                )
            })?;
            Ok(json!({
                "format": frame.format,
                "width": frame.width,
                "height": frame.height,
                "ageMs": frame.captured_at.elapsed().as_millis() as u64,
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
            let (data, fmt, w, h) =
                win32::capture_screen(max_w, q, Some(reg)).map_err(ToolError::Internal)?;
            Ok(json!({
                "format": fmt,
                "width": w,
                "height": h,
                "region": { "x": reg.x, "y": reg.y, "w": reg.w, "h": reg.h },
                "captureMs": t0.elapsed().as_millis() as u64,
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
            let pos = win32::mouse_move_norm(x, y);
            Ok(json!({ "moved": { "x": x, "y": y }, "cursor": pos }))
        }

        "screen.tap" => {
            let x = clamp01(get_f64(args, "x", None)?);
            let y = clamp01(get_f64(args, "y", None)?);
            let btn = args.get("button").and_then(|v| v.as_str()).unwrap_or("left");
            let pos = win32::mouse_click_norm(x, y, btn, 0, false, 60);
            Ok(json!({ "tapped": { "x": x, "y": y }, "cursor": pos }))
        }

        "screen.click" => {
            let x = clamp01(get_f64(args, "x", None)?);
            let y = clamp01(get_f64(args, "y", None)?);
            let btn = args.get("button").and_then(|v| v.as_str()).unwrap_or("left");
            let double = get_bool(args, "double", false);
            let settle = get_u64(args, "settleMs", 60);
            let pos = win32::mouse_click_norm(x, y, btn, 0, double, settle);
            let (px, py) = win32::norm_to_pixel(x, y);
            Ok(json!({
                "clicked": { "x": x, "y": y, "pixelX": px, "pixelY": py },
                "cursor": pos
            }))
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
            let restore = get_bool(args, "restoreClipboard", true);
            let method = win32::paste_text(text, restore);
            Ok(json!({ "pastedChars": text.chars().count(), "method": method }))
        }

        "screen.scroll" => {
            let x = clamp01(get_f64(args, "x", Some(0.5))?);
            let y = clamp01(get_f64(args, "y", Some(0.5))?);
            let dy = get_i64(args, "dy", 600) as i32;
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
            let t_start = Instant::now();
            for (i, step) in steps.iter().enumerate() {
                let t0 = Instant::now();
                let stype = step.get("type").and_then(|v| v.as_str()).unwrap_or("");
                match run_one_action(step) {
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
                    Err(e) => {
                        let emsg = match e {
                            ToolError::BadRequest(m)
                            | ToolError::Permission(m)
                            | ToolError::Internal(m) => m,
                        };
                        results.push(json!({
                            "i": i,
                            "type": stype,
                            "ok": false,
                            "ms": t0.elapsed().as_millis() as u64,
                            "error": emsg,
                            "foreground": win32::foreground_window()
                        }));
                        if stop_on_err {
                            break;
                        }
                    }
                }
            }
            Ok(json!({
                "steps": results,
                "completed": completed,
                "totalMs": t_start.elapsed().as_millis() as u64
            }))
        }

        "screen.long_press" => {
            let x = clamp01(get_f64(args, "x", None)?);
            let y = clamp01(get_f64(args, "y", None)?);
            let dur = get_u64(args, "durationMs", 600);
            win32::mouse_click_norm(x, y, "left", dur, false, 60);
            Ok(json!({ "longPressed": { "x": x, "y": y } }))
        }

        "screen.swipe" => {
            let x1 = clamp01(get_f64(args, "x1", None)?);
            let y1 = clamp01(get_f64(args, "y1", None)?);
            let x2 = clamp01(get_f64(args, "x2", None)?);
            let y2 = clamp01(get_f64(args, "y2", None)?);
            let dur = get_u64(args, "durationMs", 300);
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
            win32::type_text(text);
            Ok(json!({ "typedChars": text.chars().count() }))
        }

        "screen.key" => {
            let spec = get_str(args, "key");
            win32::press_key(spec).map_err(ToolError::BadRequest)?;
            Ok(json!({ "pressed": spec }))
        }

        "screen.back" => {
            win32::press_key("alt+left").map_err(ToolError::Internal)?;
            Ok(json!({ "action": "back" }))
        }

        "screen.home" => {
            win32::press_key("win+d").map_err(ToolError::Internal)?;
            Ok(json!({ "action": "home" }))
        }

        _ => Err(ToolError::BadRequest(format!("unimplemented tool: {}", name))),
    }
}
