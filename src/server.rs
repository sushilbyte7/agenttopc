use crate::config::VERSION;
use crate::state::{AppState, CapturedFrame, PAUSED_ERROR};
use crate::tools::{call_tool, tools_list, ToolError};
use crate::win32;
use serde_json::{json, Value};
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

enum AuthResult {
    Ok,
    Unauthorized,
    RateLimited,
}

fn check_auth(state: &AppState, req: &Request, ip: &str) -> AuthResult {
    {
        let mut lim = state.auth_limiter.lock().unwrap();
        if lim.is_blocked(ip) {
            return AuthResult::RateLimited;
        }
    }
    let token = req
        .headers()
        .iter()
        .find(|h| h.field.equiv("X-Bridge-Token"))
        .map(|h| h.value.as_str())
        .unwrap_or("");
    let expected = state.pairing_code();
    let ok = token.as_bytes().ct_eq(expected.as_bytes()).unwrap_u8() == 1;
    let mut lim = state.auth_limiter.lock().unwrap();
    if ok {
        lim.record_success(ip);
        drop(lim);
        state.mark_agent_connected();
        AuthResult::Ok
    } else {
        let just_blocked = lim.record_failure(ip);
        drop(lim);
        if just_blocked {
            state.log(format!(
                "Too many wrong codes from {} — blocked for 60s",
                ip
            ));
        }
        AuthResult::Unauthorized
    }
}

fn respond_json(req: Request, code: u16, body: Value) {
    let bytes = serde_json::to_vec(&body).unwrap_or_else(|_| b"{}".to_vec());
    let header = Header::from_bytes("Content-Type", "application/json").unwrap();
    let resp = Response::from_data(bytes)
        .with_status_code(StatusCode(code))
        .with_header(header);
    let _ = req.respond(resp);
}

fn normalize_ip(addr: std::net::IpAddr) -> String {
    match addr {
        std::net::IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => v4.to_string(),
            None => v6.to_string(),
        },
        std::net::IpAddr::V4(v4) => v4.to_string(),
    }
}

fn handle_request(state: Arc<AppState>, mut req: Request) {
    if !state.server_running.load(Ordering::SeqCst) {
        return respond_json(req, 503, json!({ "error": "bridge stopped" }));
    }
    let ip = req
        .remote_addr()
        .map(|a| normalize_ip(a.ip()))
        .unwrap_or_else(|| "unknown".to_string());
    let path = req.url().split('?').next().unwrap_or("/").to_string();
    let method = req.method().clone();

    if method == Method::Get && path == "/tools" {
        match check_auth(&state, &req, &ip) {
            AuthResult::Ok => {
                respond_json(
                    req,
                    200,
                    json!({
                        "name": "agenttopc-desktop",
                        "version": VERSION,
                        "tools": tools_list(),
                    }),
                );
            }
            AuthResult::Unauthorized => respond_json(
                req,
                401,
                json!({ "error": "unauthorized: wrong or missing X-Bridge-Token" }),
            ),
            AuthResult::RateLimited => respond_json(
                req,
                429,
                json!({ "error": "too many failed pairing-code attempts; try again in 60 seconds" }),
            ),
        }
        return;
    }

    if method == Method::Get && path == "/stream" {
        match check_auth(&state, &req, &ip) {
            AuthResult::Ok => {}
            AuthResult::Unauthorized => {
                return respond_json(
                    req,
                    401,
                    json!({ "error": "unauthorized: wrong or missing X-Bridge-Token" }),
                );
            }
            AuthResult::RateLimited => {
                return respond_json(
                    req,
                    429,
                    json!({ "error": "too many failed pairing-code attempts; try again in 60 seconds" }),
                );
            }
        }
        if state.sharing_paused.load(Ordering::SeqCst) {
            return respond_json(req, 403, json!({ "error": PAUSED_ERROR }));
        }
        if !state.perm("screen_sharing") {
            return respond_json(
                req,
                403,
                json!({ "error": "Screen Sharing is OFF in the agent dashboard" }),
            );
        }
        stream_mjpeg(state, req, ip);
        return;
    }

    if method == Method::Post && path == "/tools/call" {
        match check_auth(&state, &req, &ip) {
            AuthResult::Ok => {}
            AuthResult::Unauthorized => {
                state.log(format!("Rejected wrong pairing code from {}", ip));
                return respond_json(
                    req,
                    401,
                    json!({ "error": "unauthorized: wrong or missing X-Bridge-Token" }),
                );
            }
            AuthResult::RateLimited => {
                return respond_json(
                    req,
                    429,
                    json!({ "error": "too many failed pairing-code attempts; try again in 60 seconds" }),
                );
            }
        }
        let mut raw = Vec::new();
        if let Err(e) = req.as_reader().take(4 * 1024 * 1024).read_to_end(&mut raw) {
            return respond_json(req, 400, json!({ "error": format!("bad body: {}", e) }));
        }
        let payload: Value = if raw.is_empty() {
            json!({})
        } else {
            match serde_json::from_slice(&raw) {
                Ok(v) => v,
                Err(e) => {
                    return respond_json(req, 400, json!({ "error": format!("bad JSON: {}", e) }));
                }
            }
        };
        let name = payload
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let args = payload
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));

        let fc = state.frame_calls.load(Ordering::Relaxed);
        let log_this = name != "screen.frame" || fc % 100 == 0;

        match call_tool(&state, &name, &args) {
            Ok(result) => {
                if log_this {
                    state.log(format!("{} ok", name));
                }
                respond_json(req, 200, json!({ "tool": name, "result": result }))
            }
            Err(ToolError::Permission(msg)) => {
                state.log(format!("{} blocked (permission off)", name));
                respond_json(req, 403, json!({ "error": msg }))
            }
            Err(ToolError::BadRequest(msg)) => {
                state.log(format!("{} failed", name));
                respond_json(req, 500, json!({ "error": msg }))
            }
            Err(ToolError::Internal(msg)) => {
                state.log(format!("{} failed", name));
                respond_json(req, 500, json!({ "error": msg }))
            }
        }
        return;
    }

    respond_json(req, 404, json!({ "error": "not found" }));
}

struct MjpegReader {
    state: Arc<AppState>,
    last_seq: u64,
    pending: Vec<u8>,
    pos: usize,
    sent: u64,
    finished: bool,
}

impl Read for MjpegReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.pos < self.pending.len() {
            let n = (self.pending.len() - self.pos).min(buf.len());
            buf[..n].copy_from_slice(&self.pending[self.pos..self.pos + n]);
            self.pos += n;
            return Ok(n);
        }
        if self.finished {
            return Ok(0);
        }
        loop {
            if !self.state.perm("screen_sharing")
                || self.state.sharing_paused.load(Ordering::SeqCst)
                || self.state.quitting.load(Ordering::SeqCst)
                || !self.state.server_running.load(Ordering::SeqCst)
            {
                self.finished = true;
                return Ok(0);
            }
            let now_ms = self.state.start_instant.elapsed().as_millis() as u64;
            self.state.last_frame_poll_ms.store(now_ms, Ordering::Release);
            let guard = self.state.latest_frame.lock().unwrap();
            let frame = if guard.frame.as_ref().map(|f| f.seq) == Some(self.last_seq)
                || guard.frame.is_none()
            {
                let (g, _) = self
                    .state
                    .frame_cond
                    .wait_timeout(guard, Duration::from_millis(1000))
                    .unwrap();
                g.frame.clone()
            } else {
                guard.frame.clone()
            };
            if let Some(f) = frame {
                if f.seq != self.last_seq {
                    self.last_seq = f.seq;
                    self.sent += 1;
                    let ctype = if f.format == "jpeg" {
                        "image/jpeg"
                    } else {
                        "image/png"
                    };
                    self.pending.clear();
                    let _ = write!(
                        self.pending,
                        "--frame\r\nContent-Type: {}\r\nContent-Length: {}\r\n\r\n",
                        ctype,
                        f.data.len()
                    );
                    self.pending.extend_from_slice(&f.data);
                    self.pending.extend_from_slice(b"\r\n");
                    self.pos = 0;
                    let n = self.pending.len().min(buf.len());
                    buf[..n].copy_from_slice(&self.pending[..n]);
                    self.pos = n;
                    return Ok(n);
                }
            }
        }
    }
}

impl Drop for MjpegReader {
    fn drop(&mut self) {
        self.state.log(format!(
            "Screen viewer disconnected ({} frames sent)",
            self.sent
        ));
    }
}

fn stream_mjpeg(state: Arc<AppState>, req: Request, ip: String) {
    state.log(format!("Screen viewer connected ({})", ip));
    let reader = MjpegReader {
        state,
        last_seq: 0,
        pending: Vec::new(),
        pos: 0,
        sent: 0,
        finished: false,
    };
    let h1 = Header::from_bytes(
        "Content-Type",
        "multipart/x-mixed-replace; boundary=frame",
    )
    .unwrap();
    let h2 = Header::from_bytes("Cache-Control", "no-cache").unwrap();
    let resp = Response::new(StatusCode(200), vec![h1, h2], reader, None, None);
    let _ = req.respond(resp);
}

const MAX_NORMAL_WORKERS: usize = 12;
const MAX_STREAM_WORKERS: usize = 4;

static ACTIVE_NORMAL_WORKERS: AtomicUsize = AtomicUsize::new(0);
static ACTIVE_STREAM_WORKERS: AtomicUsize = AtomicUsize::new(0);

struct SlotGuard(&'static AtomicUsize);

impl SlotGuard {
    fn try_acquire(counter: &'static AtomicUsize, max: usize) -> Option<Self> {
        let mut cur = counter.load(Ordering::Relaxed);
        loop {
            if cur >= max {
                return None;
            }
            match counter.compare_exchange_weak(cur, cur + 1, Ordering::AcqRel, Ordering::Relaxed) {
                Ok(_) => return Some(Self(counter)),
                Err(actual) => cur = actual,
            }
        }
    }
}

impl Drop for SlotGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

#[repr(C)]
struct SockAddrIn6 {
    sin6_family: u16,
    sin6_port: u16,
    sin6_flowinfo: u32,
    sin6_addr: [u8; 16],
    sin6_scope_id: u32,
}

/// Binds a dual-stack IPv6 listener (`[::]:port` with `IPV6_V6ONLY = 0`) so IPv4
/// (`127.0.0.1`, LAN, Tailscale IPv4) and IPv6 (`::1`, Tailscale IPv6) both connect
/// immediately without the Windows ~2s loopback refusal delay.
/// Returns `None` if IPv6 is unavailable so callers fall back to `0.0.0.0:port`.
fn bind_dual_stack(port: u16) -> Option<std::net::TcpListener> {
    use std::os::windows::io::FromRawSocket;
    const AF_INET6: i32 = 23;
    const SOCK_STREAM: i32 = 1;
    const IPPROTO_TCP: i32 = 6;
    const IPPROTO_IPV6: i32 = 41;
    const IPV6_V6ONLY: i32 = 27;
    const INVALID_SOCKET: usize = !0;
    const SOMAXCONN: i32 = 128;

    #[repr(C)]
    struct WsaData {
        _bytes: [u64; 52], // 416 bytes, covers x86 (400B) and x64 (408B) WSADATA
    }

    #[link(name = "ws2_32")]
    extern "system" {
        fn WSAStartup(version_req: u16, data: *mut WsaData) -> i32;
        fn socket(af: i32, kind: i32, protocol: i32) -> usize;
        fn setsockopt(
            s: usize,
            level: i32,
            optname: i32,
            optval: *const i32,
            optlen: i32,
        ) -> i32;
        fn bind(s: usize, name: *const SockAddrIn6, namelen: i32) -> i32;
        fn listen(s: usize, backlog: i32) -> i32;
        fn closesocket(s: usize) -> i32;
    }

    unsafe {
        let mut wsa = WsaData { _bytes: [0u64; 52] };
        if WSAStartup(0x0202, &mut wsa) != 0 {
            return None;
        }
        let s = socket(AF_INET6, SOCK_STREAM, IPPROTO_TCP);
        if s == INVALID_SOCKET {
            return None;
        }
        let v6only: i32 = 0;
        if setsockopt(s, IPPROTO_IPV6, IPV6_V6ONLY, &v6only, 4) != 0 {
            closesocket(s);
            return None;
        }
        let addr = SockAddrIn6 {
            sin6_family: AF_INET6 as u16,
            sin6_port: port.to_be(),
            sin6_flowinfo: 0,
            sin6_addr: [0u8; 16], // ::
            sin6_scope_id: 0,
        };
        if bind(s, &addr, std::mem::size_of::<SockAddrIn6>() as i32) != 0 {
            closesocket(s);
            return None;
        }
        if listen(s, SOMAXCONN) != 0 {
            closesocket(s);
            return None;
        }
        Some(std::net::TcpListener::from_raw_socket(s as _))
    }
}

pub fn start_server(state: Arc<AppState>) -> Result<String, String> {
    if state.server_running.load(Ordering::SeqCst) {
        return Ok("already running".to_string());
    }
    let port = state.cfg.lock().unwrap().port;
    let server = if let Some(listener) = bind_dual_stack(port) {
        match Server::from_listener(listener, None) {
            Ok(srv) => srv,
            Err(_) => {
                let addr = format!("0.0.0.0:{}", port);
                Server::http(&addr).map_err(|e| e.to_string())?
            }
        }
    } else {
        let addr = format!("0.0.0.0:{}", port);
        Server::http(&addr).map_err(|e| e.to_string())?
    };
    let server = Arc::new(server);
    *state.server_handle.lock().unwrap() = Some(server.clone());
    state.server_running.store(true, Ordering::SeqCst);
    state.log(format!("Connected — ready on port {}", port));
    state.wake_capture();
    state.notify_border();
    state.notify_pill();
    state.notify_ui(crate::state::WM_APP_REFRESH);

    let st = state.clone();
    thread::spawn(move || {
        for req in server.incoming_requests() {
            if !st.server_running.load(Ordering::SeqCst) {
                break;
            }
            let is_stream = req.method() == &Method::Get
                && req.url().split('?').next().unwrap_or("/") == "/stream";
            let guard = if is_stream {
                SlotGuard::try_acquire(&ACTIVE_STREAM_WORKERS, MAX_STREAM_WORKERS)
            } else {
                SlotGuard::try_acquire(&ACTIVE_NORMAL_WORKERS, MAX_NORMAL_WORKERS)
            };
            let Some(slot) = guard else {
                respond_json(
                    req,
                    503,
                    json!({ "error": "server busy; try again shortly" }),
                );
                continue;
            };
            let s = st.clone();
            thread::spawn(move || {
                let _slot = slot;
                handle_request(s, req);
            });
        }
        st.server_running.store(false, Ordering::SeqCst);
        st.clear_frame();
        st.notify_border();
        st.notify_pill();
        st.notify_ui(crate::state::WM_APP_REFRESH);
    });
    Ok(format!("running on port {}", port))
}

pub fn stop_server(state: &AppState) {
    if state.server_running.swap(false, Ordering::SeqCst) {
        if let Some(srv) = state.server_handle.lock().unwrap().take() {
            srv.unblock();
            // Wake the OS accept() immediately so tiny_http exits and drops the listening socket.
            let port = state.cfg.lock().unwrap().port;
            if let Ok(addr) = format!("127.0.0.1:{}", port).parse() {
                let _ = std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(80));
            }
        }
        state.clear_frame();
        state.log("Disconnected");
        state.notify_border();
        state.notify_pill();
        state.notify_ui(crate::state::WM_APP_REFRESH);
    }
}

pub fn start_capture_thread(state: Arc<AppState>) {
    let sleep_or_wake = |st: &AppState, dur: Duration| -> bool {
        if dur.is_zero() {
            return false;
        }
        let (lock, cvar) = &st.capture_wake;
        if let Ok(guard) = lock.lock() {
            let (mut g, _) = cvar.wait_timeout_while(guard, dur, |w| !*w).unwrap();
            let woke = *g;
            *g = false;
            return woke;
        }
        thread::sleep(dur);
        false
    };

    thread::spawn(move || {
        let mut frames = 0u32;
        let mut window_start = Instant::now();
        let mut was_active = false;
        let mut last_cfg: Option<(u32, u8)> = None;
        let mut last_gdi_hash: Option<(u64, u32, u8)> = None;
        let mut force_next = false;
        while !state.quitting.load(Ordering::SeqCst) {
            let running = state.server_running.load(Ordering::SeqCst);
            let sharing = state.perm("screen_sharing");
            let paused = state.sharing_paused.load(Ordering::SeqCst);
            if !running || !sharing || paused {
                if was_active {
                    state.clear_frame();
                    crate::dxgi::reset();
                    was_active = false;
                    last_cfg = None;
                    last_gdi_hash = None;
                }
                frames = 0;
                window_start = Instant::now();
                let _ = sleep_or_wake(&state, Duration::from_millis(200));
                continue;
            }
            if !was_active {
                was_active = true;
                last_cfg = None;
                last_gdi_hash = None;
                state.log("Screen sharing started (memory only)");
            }
            // Consume any wake signal raised by screen.frame() so we force a fresh capture immediately.
            let pending_wake = {
                let (lock, _) = &state.capture_wake;
                lock.lock().map(|mut g| std::mem::replace(&mut *g, false)).unwrap_or(false)
            };
            let wake_now = force_next || pending_wake;
            force_next = false;

            let t0 = Instant::now();
            let mw = state.frame_width.load(Ordering::Relaxed);
            let q = state.frame_quality.load(Ordering::Relaxed) as u8;
            let configured_fps = state.frame_fps_target.load(Ordering::Relaxed).max(1);
            // Adaptive idle FPS: if no agent polled screen.frame / /stream for >=2s, drop to 2 fps!
            let now_ms = state.start_instant.elapsed().as_millis() as u64;
            let last_poll = state.last_frame_poll_ms.load(Ordering::Acquire);
            let is_idle = !wake_now && (last_poll == 0 || now_ms.saturating_sub(last_poll) >= 2000);
            let target_fps = if is_idle { configured_fps.min(2) } else { configured_fps };
            let frame_interval_ms = (1000 / target_fps).clamp(16, 500);
            let has_frame = { state.latest_frame.lock().unwrap().frame.is_some() };
            let force_encode = wake_now || !has_frame || last_cfg != Some((mw, q));
            let acquire_timeout_ms = if wake_now { 25 } else if is_idle { 50 } else { frame_interval_ms };

            // Single-owner DXGI capture loop: blocks efficiently when idle (~3% CPU on active desktop).
            match crate::dxgi::capture_stream_tick(mw, q, acquire_timeout_ms, force_encode) {
                crate::dxgi::StreamTick::Frame {
                    jpeg,
                    width,
                    height,
                    path,
                } => {
                    if state.sharing_paused.load(Ordering::SeqCst)
                        || !state.perm("screen_sharing")
                    {
                        state.clear_frame();
                        last_cfg = None;
                        continue;
                    }
                    last_cfg = Some((mw, q));
                    last_gdi_hash = None;
                    // CRITICAL: drop latest_frame MutexGuard immediately before sleeping!
                    {
                        let mut slot = state.latest_frame.lock().unwrap();
                        let seq = slot.next_seq;
                        slot.next_seq += 1;
                        slot.frame = Some(CapturedFrame {
                            data: Arc::new(jpeg),
                            format: "jpeg",
                            width,
                            height,
                            captured_at: Instant::now(),
                            seq,
                            capture_path: path,
                        });
                    }
                    state.frame_cond.notify_all();
                    frames += 1;
                    let el = window_start.elapsed().as_secs_f64();
                    if el >= 2.0 {
                        state
                            .stream_fps
                            .store((frames as f64 / el).round() as u32, Ordering::Relaxed);
                        frames = 0;
                        window_start = Instant::now();
                    }
                    let target = Duration::from_millis(frame_interval_ms as u64);
                    let elapsed = t0.elapsed();
                    if elapsed < target && sleep_or_wake(&state, target - elapsed) {
                        force_next = true;
                    }
                }
                crate::dxgi::StreamTick::Unchanged => {
                    let target = Duration::from_millis(frame_interval_ms as u64);
                    let elapsed = t0.elapsed();
                    if elapsed < target && sleep_or_wake(&state, target - elapsed) {
                        force_next = true;
                    }
                }
                crate::dxgi::StreamTick::Fallback => {
                    // Automatic GDI fallback when DXGI unavailable (lock/UAC/RDP/driver reset).
                    match win32::capture_screen_bgra(mw, None) {
                        Ok((bgra, width, height)) => {
                            if state.sharing_paused.load(Ordering::SeqCst)
                                || !state.perm("screen_sharing")
                            {
                                state.clear_frame();
                                last_gdi_hash = None;
                                continue;
                            }
                            let hash = win32::frame_hash(&bgra);
                            let cur_key = (hash, mw, q);
                            let has_fr = { state.latest_frame.lock().unwrap().frame.is_some() };
                            if !wake_now && last_gdi_hash == Some(cur_key) && has_fr {
                                let target = Duration::from_millis(frame_interval_ms as u64);
                                let elapsed = t0.elapsed();
                                if elapsed < target && sleep_or_wake(&state, target - elapsed) {
                                    force_next = true;
                                }
                                continue;
                            }
                            match win32::encode_bgra_jpeg(&bgra, width, height, q) {
                                Ok(data) => {
                                    if state.sharing_paused.load(Ordering::SeqCst)
                                        || !state.perm("screen_sharing")
                                    {
                                        state.clear_frame();
                                        last_gdi_hash = None;
                                        continue;
                                    }
                                    last_gdi_hash = Some(cur_key);
                                    last_cfg = Some((mw, q));
                                    {
                                        let mut slot = state.latest_frame.lock().unwrap();
                                        let seq = slot.next_seq;
                                        slot.next_seq += 1;
                                        slot.frame = Some(CapturedFrame {
                                            data: Arc::new(data),
                                            format: "jpeg",
                                            width,
                                            height,
                                            captured_at: Instant::now(),
                                            seq,
                                            capture_path: "gdi",
                                        });
                                    }
                                    state.frame_cond.notify_all();
                                    frames += 1;
                                    let el = window_start.elapsed().as_secs_f64();
                                    if el >= 2.0 {
                                        state.stream_fps.store(
                                            (frames as f64 / el).round() as u32,
                                            Ordering::Relaxed,
                                        );
                                        frames = 0;
                                        window_start = Instant::now();
                                    }
                                }
                                Err(_e) => {
                                    state.log("Screen sharing encode failed");
                                    let _ = sleep_or_wake(&state, Duration::from_millis(500));
                                }
                            }
                        }
                        Err(_e) => {
                            state.log("Screen sharing capture failed");
                            let _ = sleep_or_wake(&state, Duration::from_millis(500));
                        }
                    }
                    let target = Duration::from_millis(frame_interval_ms as u64);
                    let elapsed = t0.elapsed();
                    if elapsed < target && sleep_or_wake(&state, target - elapsed) {
                        force_next = true;
                    }
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slot_guard_enforces_limit_and_releases_on_drop() {
        static TEST_CNT: AtomicUsize = AtomicUsize::new(0);
        let g1 = SlotGuard::try_acquire(&TEST_CNT, 2).expect("slot 1");
        let g2 = SlotGuard::try_acquire(&TEST_CNT, 2).expect("slot 2");
        assert!(SlotGuard::try_acquire(&TEST_CNT, 2).is_none());
        drop(g1);
        let g3 = SlotGuard::try_acquire(&TEST_CNT, 2).expect("slot 3 after drop");
        assert_eq!(TEST_CNT.load(Ordering::Relaxed), 2);
        drop(g2);
        drop(g3);
        assert_eq!(TEST_CNT.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn normalize_ip_unmaps_ipv4_mapped_v6() {
        let mapped: std::net::IpAddr = "::ffff:127.0.0.1".parse().unwrap();
        assert_eq!(normalize_ip(mapped), "127.0.0.1");
        let v6: std::net::IpAddr = "::1".parse().unwrap();
        assert_eq!(normalize_ip(v6), "::1");
        let v4: std::net::IpAddr = "100.64.1.2".parse().unwrap();
        assert_eq!(normalize_ip(v4), "100.64.1.2");
    }

    #[test]
    fn dual_stack_accepts_ipv4_and_ipv6_loopback() {
        let Some(listener) = bind_dual_stack(0) else {
            // Host has IPv6 disabled — fallback path handles this in start_server.
            return;
        };
        let port = listener.local_addr().unwrap().port();
        for addr in [
            format!("127.0.0.1:{}", port),
            format!("[::1]:{}", port),
        ] {
            let t0 = Instant::now();
            let sock_addr: std::net::SocketAddr = addr.parse().unwrap();
            let stream = std::net::TcpStream::connect_timeout(&sock_addr, Duration::from_secs(1))
                .expect("dual-stack listener must accept both IPv4 and IPv6");
            let dt = t0.elapsed();
            drop(stream);
            assert!(
                dt < Duration::from_millis(200),
                "connect to {} took {:?}",
                addr,
                dt
            );
        }
    }
}
