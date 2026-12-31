# Changelog

## 2.0.2
## Bug fixes
- Removed a 2-second connection delay when agents connect via localhost; commands now return in about 56ms in both Stealth and Visible modes

## 2.0.1
## Bug fixes
- Visible mode command window now always appears above your active window instead of opening behind it, without stealing focus

## 2.0.0
## New features
- First-run setup guide: a short three-step walkthrough on first launch, reopenable anytime from the General page
- Permission presets: save your regular set, apply it in one click, or turn everything off while staying connected
- Copy connect info and Setup guide right on the pairing code card; address lines removed
- Visible command window is now large and readable, with colours, Copy, and a hide countdown
- Expanded notch shows live mode with one-click Stealth/Visible switch and tooltips
## Improvements
- Notch flicker fixed; dragged pill glides back to centre after 5 seconds and always launches centred
- Chevron opens the notch options on hover; mode switching is live with a toast
- Pairing code no longer changes on Stop or restart — only Regenerate and Emergency disconnect change it
- Dashboard is larger (880x620), toasts sit bottom-centre, sidebar shows live status, About page refreshed
- Glow hugs the border and pill as a tight rim with no fog; border routes around the pill
- README rewritten with hero banner, three layers of security, and a how-it-works diagram
## Security fixes
- Background capture no longer runs while disconnected; border and pill stay hidden until connected
- Self-updater verifies downloads with SHA-256 checksums and relaunches reliably
- Bounded request workers so a flood of requests cannot exhaust the app

## 1.4.0
## New features
- Stealth and Visible modes: Stealth works fast in the background, Visible shows every action live in the notch, a live terminal window, and the activity log
- Starts hidden in the system tray and disconnected; press Connect when you want your agent to join
- If an update is available at Windows start, the dashboard opens showing the update notice, still disconnected
- Local and Tailscale addresses are masked with stars, with an eye button to reveal them
- Connecting agents now learn the fast path automatically: paste, batch, shortcuts, and safety rules are in the tool descriptions, README, and connect info
## Improvements
- Visible terminal window stays readable for 2 seconds after a command finishes, never steals focus, and runs as fast as Stealth
- Dashboard window edge is pure black in every state, no white border on focus loss
- Dead code and old naming removed, no behaviour change
## Security fixes
- Updater only downloads from this repo's GitHub releases
- Activity log no longer records typed text or commands
- Test switches have no effect in release builds

## 1.3.0
### New features (5)
- Renamed to AgentToPC with a new icon
- Fused top notch with Agent Working/Paused, Pause/Resume, Stop and Open dashboard; drag it along the top edge
- Grey screen border with soft glow replacing the rainbow border; dim static glow while paused
- Plug-to-connect Connect/Connected button
- What's new opens inside the app with categories and bullets, no browser redirect
### Improvements (4)
- Much faster screen capture with DXGI and automatic fallback
- Faster clicks, typing and paste; long text pastes instantly
- Lower idle CPU and RAM use
- Settings, permissions, folder and autostart migrate automatically from Muse Connect
### Bug fixes (3)
- Fixed wake-up delay on the first screenshot after idle
- Fixed dashboard slowdown while screen sharing
- Fixed taskbar/Search clicks being blocked while sharing

## v1.2.1

- Compact default window (760x534).
- New copy icon.
- Internal name cleanup.
- README guide.

## v1.2.0

Replaced the Python app with the native Rust desktop app at the repo root.

- Three-page sidebar UI (`General`, `Permissions`, `About`) with deep-black glass palette, bundled Space Grotesk + Inter fonts, masked pairing code (`******`) with copy/reveal tooltips, folder picker, and compact floating pill that expands upward near the taskbar.
- **Per-user installer** (`MuseConnect-Setup.exe`): strictly per-user (no admin override prompt), removes autostart Run entry on uninstall, keeps config and approved folder.
- **Auto-refreshing IPs**: Local and Tailscale addresses update automatically when Wi-Fi changes, Tailscale turns on later, or the PC wakes from sleep.
- **File access hardening**: `files.list` now shows subfolders (`isDir`, `type: "folder"`); blocks Windows reserved device names (`CON`, `NUL`, `AUX`, `PRN`, `COM1-9`, `LPT1-9`) and NTFS alternate data streams (`:`).
- **Pause everywhere**: dashboard **Pause** button works even when Screen Sharing is Off; Pause blocks **all** agent actions (screen, click, type, files, shell, apps, device, power) without changing permission toggles.
- **Emergency disconnect**: turns all 7 permissions Off, stops the server and drops sockets immediately, and rotates the pairing code.
- **Allowlisted `apps.open`**: Start Menu `.lnk`/`.url` shortcuts only; rejects arbitrary executables and shell metacharacters.
- **Hardened `shell.exec`**: concurrent stdout/stderr pipe draining, 20 KB output cap with explicit truncation marker and byte count, timeout with full process-tree kill.
- **No persistent activity log**: session-only in-memory log; deletes any legacy `activity-log.txt` on startup, exit, and kill switch.
- **Single-instance guard**: focuses existing dashboard instead of starting a second copy.
- **Self-update** from the **About** page and `"Made with love by Sushil"` footer.
- Removed Python version (`desktop/` and `mcp/`).

## v1.1.0

- Redesigned black-and-grey dashboard with Space Grotesk + Inter fonts (bundled privately).
- Smooth 4x-supersampled rounded cards, buttons, toggle pills, and floating control bar.
- New app icon (`icon.ico` + `icon.png`) and explicit Windows `AppUserModelID`.
- Added Remote Power warning popup before enabling Off -> On; defaults to Off for new users.
- Dark scrollbars across dashboard, Activity log, and panel.
- Removed voice, microphone, and Gemini chat features; simplified control-bar panel.
- Changed kill switch hotkey to `Ctrl+Alt+K`.
- Replaced hardcoded runtime app-name strings with `APP_NAME`.
- Updated README with "You are secured" guide and v1.1.0 notes.

## v1.0.0

First release of Muse Connect.

- Redesigned dark dashboard, fully in English.
- Pause Screen Share: hide your screen from the AI with one click.
- Kill switch `Ctrl+Alt+K`: closes the app completely.
- Permission toggles for sharing, control, files, shell and power.
- Emergency Disconnect with instant pairing-code change.
- File writing and shell commands for the AI (shell is OFF by default).
- Pairing-code rate limiting and persistent settings.
