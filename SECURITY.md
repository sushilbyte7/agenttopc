# Security — read this before running Muse Connect

Muse Connect gives a paired AI client **remote control of your PC** within
only the permissions you enable. Treat the pairing code like a password to
your device.

## Rules for safe use

1. **Never expose port 8765 to the public internet.** The bridge speaks
   plain HTTP (no TLS) and uses a 6-digit pairing code — always use it over
   a private network such as Tailscale or a trusted home LAN.
2. **All permissions start OFF.** Turn on only the switches your current
   task needs, and turn them off right after.
3. **Keep Shell Commands and Remote Power OFF** unless you fully trust the
   connected AI client. Remote Power shows a confirmation popup before
   enabling and schedules a cancellable shutdown delay (30 seconds default).
4. **Use Pause anytime.** Pausing blocks **every** agent action (screen,
   click, type, files, shell, apps, device, and power) while keeping your
   settings unchanged. The AI cannot resume — only you can.
5. **Use Emergency disconnect** if anything looks wrong. It turns all 7
   permissions OFF, stops the HTTP server, drops connections, and rotates
   the pairing code immediately.
6. **Kill switch `Ctrl+Alt+K`** closes the app completely from anywhere in
   Windows.
7. **Approve only a folder you are comfortable sharing.** File access is
   confined to that folder (traversal, absolute paths, drive prefixes,
   reserved Windows device names, and NTFS alternate data streams are
   blocked).
8. **Regenerate the pairing code** if it is ever exposed. Your config is
   stored at `%APPDATA%\MuseConnect\bridge_config.json`.

## Protections in v1.2.0

- **Fail-closed enforcement** at every action boundary (checked on entry
  and immediately before each side effect, including per-step inside
  `screen.actions` batches).
- **Constant-time token comparison** and per-IP rate limiting: 10 failed
  attempts within 60 seconds blocks that IP for 60 seconds (`429`).
- **Allowlisted `apps.open`**: only Start Menu `.lnk`/`.url` shortcuts
  returned by `scan_apps()`, rejecting arbitrary executables, scripts, and
  shell metacharacters.
- **No persistent activity log**: activity is kept in memory for the
  current session only; any legacy `activity-log.txt` is deleted on
  startup, clean exit, and kill switch.
- **Safe `shell.exec`**: concurrent stdout/stderr draining (no 64 KB
  deadlock), 20 KB output cap with explicit truncation marker and byte
  count, timeout enforcement, and full process-tree termination.
- **Single-instance guard**: prevents duplicate tray icons, pills, or
  competing servers.
- **Per-user installer**: no admin privileges required; uninstall removes
  the autostart Run entry while preserving your config and approved folder.

## Known limitations

- 6-digit pairing code, even with rate limiting, is intended for private
  networks only.
- Plain HTTP (no built-in TLS — use Tailscale inside your private tailnet).
- Windows EXE and installer are unsigned (SmartScreen will warn).
- Self-update verifies file size and PE header (`MZ`), not yet a
  cryptographic signature or SHA-256 checksum.
- Primary monitor only; elevated/admin windows block non-elevated input.

## Reporting a problem

Open an issue on this repository without including your pairing code, IP
addresses, or screenshots that show them.
