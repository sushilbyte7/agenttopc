# Muse Connect — Desktop Agent for Windows (v1.1.0)

Let an AI agent see and control your own Windows PC — with your permission,
visibly, and with an instant stop button. The agent runs a small HTTP tool
server on port 8765; an AI client calls tools such as `screen.frame`,
`screen.click`, and `screen.type` with your pairing code.

Highlights: **Pause Screen Share** (the AI cannot see the screen while
paused, and cannot unpause — only you can, on this PC), a clipboard-paste
crash fix, `files.write` / `files.mkdir`, an optional `shell.exec` tool
(default OFF), pairing-code rate limiting, config stored in `%APPDATA%` so
the pairing code survives reinstalls, and a clean English UI and docs.
See [../CHANGES.md](../CHANGES.md) for the full list.

> **Status: working prototype, not a finished product.** This software gives
> remote control of your PC. Read [../SECURITY.md](../SECURITY.md) first and
> never expose port 8765 directly to the public internet.

## Setup (5 minutes, all free)

1. **Install Python** from <https://www.python.org/downloads/> — during
   install, tick **"Add python.exe to PATH"**. (Only needed to build/run;
   the finished EXE runs without Python.)
2. Unzip this folder anywhere, e.g. `Desktop\MuseConnectDesktop`.
3. Either double-click **`run_agent.bat`** to run directly from source, or
   double-click **`build_exe.bat`** — it installs PyInstaller (free) and
   builds `dist\MuseConnect.exe`. Wait for "Done!", then run the EXE.
4. Windows SmartScreen may warn because the EXE is unsigned (normal for
   personal builds): click **More info → Run anyway**.
5. Note the **pairing code** shown in the dashboard, then press
   **Start Bridge**. Windows Firewall will ask — allow access on
   **Private networks**.
6. Turn on only the permissions you want (see below). Screen Control and
   Screen Sharing default to **OFF**.

## Pairing code and config

- Settings and the pairing code are stored in
  `%APPDATA%\UniversalBridge\bridge_config.json`, so they **survive
  reinstalls, updates, and moving the folder**. A config left next to an
  older copy of the agent is copied over automatically on first run.
- The pairing code only changes when **you** press **Regenerate** in the
  dashboard, or when **Emergency Disconnect** runs. Restarting the agent or
  the PC does **not** change it.
- Treat the code like a password. Every request must send it in the
  `X-Bridge-Token` header. Wrong or missing code → `401`. After **10 failed
  attempts from the same IP within 60 seconds**, that IP is blocked for
  60 seconds (`429`).

## Permissions (dashboard toggles, enforced server-side)

| Permission | Tools | Default |
|---|---|---|
| File Access | `files.list`, `files.read`, `files.write`, `files.mkdir` (approved folder only) | ON |
| App Launch | `apps.list`, `apps.open` | ON |
| Device Info | `device.info` | ON |
| Screen Control | mouse, keyboard, `screen.screenshot` | **OFF** |
| Screen Sharing | `screen.frame`, `screen.frame_region`, `screen.frame_config`, `GET /stream` | **OFF** |
| Remote Power | `device.shutdown`, `device.shutdown_cancel` | ON |
| **Shell Commands (DANGEROUS)** | `shell.exec` — runs commands on this PC | **OFF** |

A disabled permission returns `403`, enforced by the server, not just hidden
in the UI. Only enable **Shell Commands** if you fully trust the AI client:
anyone holding the pairing code could then run arbitrary commands as you.

The approved folder is `%USERPROFILE%\UniversalBridgeFiles` by default. File
tools cannot escape it (path traversal is blocked), reads/writes are capped
at 1 MB, and everything is written to the activity log in that folder.

## Pause Screen Share

Press **Pause Screen Share** in the dashboard at any time — for example when
you open something private while the AI is connected.

- While paused, `screen.frame`, `screen.frame_region`,
  `screen.screenshot`, and `GET /stream` all return **403** with the error
  "Screen sharing is PAUSED by the user on this PC…" and **no image**.
- Control tools (click, type, keys, actions) **keep working**, so an
  in-progress task is not broken — the AI is simply blind until you resume.
- The dashboard shows a red **PAUSED** label and the floating control bar
  shows "PAUSED - screen hidden" with an orange dot.
- **The AI cannot unpause.** There is deliberately no tool for it; only the
  **Resume Screen Share** button on this PC ends the pause.
- Pause and resume are written to the activity log.

## Visible control and emergency stop

While Screen Control or Screen Sharing is ON, a rainbow border frames the
screen and a floating **"Control computer"** pill bar appears at the top:

- **Black stop button** = emergency disconnect: server stops, control and
  sharing turn OFF, and the pairing code is regenerated immediately.
- **Pause/play button** = pause or resume screen sharing. While paused, the
  AI cannot see the screen, but control tools keep working. Only you can
  resume sharing on this PC.
- **Voice control** remains available in the expanded chat panel. Local voice
  commands need no API key: "open notepad", "type hello", "press enter",
  "press control c", "scroll down", "screenshot", "show desktop", "go back",
  "stop". Speak English; Windows speech recognition does not support Roman
  Urdu dictation.
- **Click "Control computer"** = chat panel expands (type or speak). Drag
  the bar to move it. The bar and border never steal focus.

### Chat in the bar — honest explanation

The bar **cannot embed Muse itself**. Two real options:

1. **Free Gemini key:** get one at <https://aistudio.google.com/apikey>,
   paste it in the dashboard, and save. The bar then chats with Gemini, and
   Gemini can control this PC with the bridge tools. The key is stored only
   in your local config file, never logged, and sent only to Google.
2. **Muse:** press **Send to Muse** in the panel — your typed/spoken
   message is copied and muse.ai opens; paste with Ctrl+V. Muse controls
   this PC through the bridge using your pairing code and address. The bar
   cannot dial Muse; Muse connects **in** to this PC. Use
   **Copy connect info** in the dashboard to copy the addresses + code.

## Reaching the PC from another network (Tailscale)

On the same Wi-Fi, the dashboard shows your LAN address
(`http://192.168.x.x:8765`). From anywhere else, put the PC and the AI
client on the same private network with [Tailscale](https://tailscale.com)
(free):

1. Install Tailscale on the PC and sign in.
2. The PC gets a private `100.x.x.x` address and a MagicDNS name like
   `desktop-xxxx.tailnet-name.ts.net`. The AI client can then reach
   `http://<tailscale-ip>:8765` from anywhere on your tailnet.
3. **Recommended — Tailscale Serve (HTTPS):** on the PC run
   `tailscale serve --bg --https=8443 http://127.0.0.1:8765`
   The bridge is then reachable over HTTPS at
   `https://<magicdns-name>:8443`, still only inside your tailnet, and the
   pairing code travels encrypted instead of plain HTTP.
4. **Never port-forward port 8765 to the public internet**, and never put a
   public tunnel in front of it without authentication. The bridge speaks
   plain HTTP and the pairing code is only 6 digits.

MCP clients (Cursor, Claude Desktop, …) can use the wrapper in
[`../mcp/`](../mcp/README.md): point `BRIDGE_URL` at the PC's address.

## Protocol

- `GET /tools` — tool discovery
- `POST /tools/call` — `{"name":"screen.tap","arguments":{"x":0.5,"y":0.5}}`
- `GET /stream` — MJPEG live stream (target 10 fps; JPEG if Pillow is
  installed, otherwise PNG frames)
- Header `X-Bridge-Token: <pairing code>` on every request.
  Wrong/missing → **401**; permission OFF or sharing paused → **403**;
  too many failed codes → **429**.

PowerShell test (replace IP + code):

```powershell
curl.exe http://100.x.x.x:8765/tools -H "X-Bridge-Token: 123456"
curl.exe -X POST http://100.x.x.x:8765/tools/call -H "X-Bridge-Token: 123456" `
  -H "Content-Type: application/json" `
  -d '{\"name\":\"device.info\",\"arguments\":{}}'
```

### Tools

Coordinates are normalized `0.0–1.0` over the primary monitor. Every
`screen.*` result includes the foreground window `{title, pid}` and the
actual cursor position, so the controller knows where input landed.

| Tool | Permission | Notes |
|---|---|---|
| `device.info` | Device Info | hostname, Windows version, RAM, screen size |
| `device.shutdown` | Remote Power | `{delaySeconds}` default 30; Windows shows a notice; cancellable |
| `device.shutdown_cancel` | Remote Power | cancel a pending shutdown |
| `files.list` | File Access | approved folder only |
| `files.read` | File Access | `{name}`; traversal blocked; 1 MB limit |
| `files.write` | File Access | `{name, content}`; traversal blocked; 1 MB limit; creates parent folders |
| `files.mkdir` | File Access | `{name}`; traversal blocked |
| `shell.exec` | **Shell (dangerous, default OFF)** | `{command, timeoutSeconds 1–120, default 30}`; runs in the approved folder; returns exit code + stdout/stderr capped at 20,000 chars each; the command (not its output) is logged |
| `apps.list` / `apps.open` | App Launch | Start Menu shortcuts; open by `{name}` or `{path}` |
| `screen.size` | Screen Control | primary monitor pixels |
| `screen.screenshot` | Screen Control | base64 image; `{maxWidth, quality}` optional; border hidden during capture; **403 while paused** |
| `screen.frame` | Screen Sharing | latest live frame + `ageMs`/`fps`; `{maxWidth, quality}` = fresh capture at that size; **403 while paused** |
| `screen.frame_region` | Screen Sharing | crop `{x,y,w,h}` upscaled 2x for small text/buttons; **403 while paused** |
| `screen.frame_config` | Screen Sharing | set `{maxWidth 640–1920, quality 20–92, fps 1–15}` |
| `screen.cursor_move` | Screen Control | move mouse, no click |
| `screen.tap` | Screen Control | click; optional `{button:"right"}` |
| `screen.click` | Screen Control | atomic move → settle → click `{x,y,button,double,settleMs}` |
| `screen.click_verify` | Screen Control | click, then hash the region before/after; returns `changed` |
| `screen.long_press` | Screen Control | press-and-hold, `{durationMs}` default 600 |
| `screen.swipe` | Screen Control | mouse drag `{x1,y1,x2,y2,durationMs}` |
| `screen.scroll` | Screen Control | wheel at `{x,y,dy}` (120 = one notch) |
| `screen.type` | Screen Control | type text (unicode), max 5,000 chars |
| `screen.type_fast` / `screen.paste_text` | Screen Control | clipboard paste (Ctrl+V), exact for long text, restores your clipboard; falls back to typing if the clipboard is busy |
| `screen.key` | Screen Control | `enter`, `esc`, `ctrl+c`, `alt+tab`, `win+d`, arrows, F1–F12 |
| `screen.back` / `screen.home` | Screen Control | Alt+Left / Win+D |
| `screen.actions` | Screen Control | batch up to 50 steps (`click/move/key/type/paste/wait/swipe/scroll/long_press`) in one call; per-step `ok/ms/foreground`; `stopOnError` default true |

### Control best practices

1. Use `screen.frame` while sharing is ON; `screen.screenshot` only when it is off.
2. Before typing: click the field, check the frame + `foreground.title`, then
   `screen.type_fast`, and verify the text landed in the right field before Enter.
3. For modal/state-changing clicks use `screen.click_verify`; keyboard flows
   (Tab/Enter) beat clicks inside modals.
4. Batch only safe, predictable sequences with `screen.actions`; verify after
   anything irreversible (send/post/delete).
5. Small target or small text: `screen.frame_region` first, click its center.
6. If a frame request returns the PAUSED error, stop and wait for the user to
   resume — do not retry in a loop.

## Auto-start and remote shutdown

- **Start with Windows + bridge auto-on** (dashboard checkbox, default ON):
  the agent registers in the HKCU Run key, starts at login, and starts the
  bridge server automatically, so the PC can be reached (and shut down)
  remotely after a reboot. Untick to remove the Run entry.
- `device.shutdown` needs the pairing code and the Remote Power permission;
  Windows shows a notice and `device.shutdown_cancel` can stop it.

## Troubleshooting

| Symptom | Cause / fix |
|---|---|
| `401 unauthorized` | Wrong pairing code. Copy the current code from the dashboard (it changes only on Regenerate / Emergency Disconnect). |
| `429 too many failed attempts` | 10 wrong codes from your IP in 60s. Wait 60 seconds, then use the correct code. |
| `403 permission … is OFF` | Turn that permission ON in the dashboard. |
| `403 Screen sharing is PAUSED…` | The user paused sharing on the PC. Only the Resume button on the PC ends it. |
| Connection refused / timeout | Agent not running or bridge not started; wrong IP; firewall blocking. Allow the agent on **Private networks**; check both devices are on the same Wi-Fi/tailnet. |
| SmartScreen "unknown publisher" | The EXE is unsigned. **More info → Run anyway**, or run from source with `run_agent.bat`. |
| Clicks do nothing in Task Manager / installers | Admin windows cannot be clicked unless the agent itself runs as administrator (right-click → Run as administrator). |
| Second monitor not visible | Primary monitor only (known limit). |
| Voice does not work | Dashboard → **Test voice** shows the exact reason. Speech pack: Settings → Time & Language → Speech (install English). Mic: Settings → Privacy → Microphone (allow desktop apps). |
| Bar/border not visible | Dashboard → **Show bar/border** test button. Control/sharing must be ON for them to stay. |

## Known limits

- Plain HTTP (no TLS) — safe on a private network like Tailscale (Serve adds
  HTTPS), unsafe on the open internet. Never port-forward.
- 6-digit pairing code (rate-limited since v1.0.0, but still prototype-grade).
- Primary monitor only; admin windows need the agent run as administrator;
  games with anti-cheat may block synthetic input — do not use this to cheat.
- Voice dictation depends on the Windows speech pack; English works best.
- Frames are fast, but AI decision time is seconds — great for tasks, not
  real-time gaming.
- `bridge_agent.py` is pure Python standard library; no pip packages needed
  to run (PyInstaller is only for building the EXE).

## License

[MIT](../LICENSE).

## Kill switch shortcut

Press **Ctrl+Alt+K** anywhere in Windows (or the dashboard **KILL SWITCH** button): screen sharing and control turn OFF immediately, the bridge server stops, and the Muse Connect app **closes completely** - nothing keeps running in the background. The AI cannot trigger or block it. Start the app again manually when you want it back (if "Start with Windows" is ON, it will also start at next login).
