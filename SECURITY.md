# Security — read this before running Muse Connect

Muse Connect gives an AI client **remote control of your PC**: it can see
the screen, click, type, open apps, read and write approved files, shut the
PC down, and — only if you enable it — run shell commands. Treat the pairing
code like a password to the device.

## Rules for safe use

1. **Never expose port 8765 to the public internet.** No port forwarding, no
   public tunnel without authentication in front of it. The bridge speaks
   plain HTTP (no TLS) and the pairing code is only 6 digits — on the open
   internet that is brute-forceable, even with rate limiting.
2. **Use a private network.** Same Wi-Fi, or a mesh VPN such as Tailscale,
   where only your own devices can reach the bridge. Tailscale Serve adds
   HTTPS inside your tailnet (see desktop/README.md).
3. **Keep screen control and screen sharing OFF** until you actually want
   the AI to act. They default to OFF; leave them that way.
4. **Keep Shell Commands OFF** unless you fully trust the AI client. With
   `shell.exec` enabled, anyone holding the pairing code can run arbitrary
   commands as you. It defaults to OFF in v1.0.0.
5. **Use Pause Screen Share** when you open something private while the AI
   is connected. While paused, no screen image leaves the PC, and the AI
   cannot unpause — only the Resume button on this PC can.
6. **Watch the border.** The rainbow border means screen control is live.
   If you see it when you did not expect it, hit emergency disconnect.
7. **Regenerate the pairing code** if it was ever shared in a screenshot,
   chat, video, or stream. Emergency disconnect also regenerates it. The
   code is stored in `%APPDATA%\UniversalBridge\bridge_config.json` and
   otherwise survives restarts and reinstalls.
8. **Only approve a files folder you are comfortable sharing.** File access
   (including `files.write`) is limited to that folder, but everything in it
   is readable and writable by whoever holds the code.
9. **Remote shutdown** needs the pairing code and the Remote Power
   permission; it runs with a cancellable delay (30 seconds by default).

## Protections

- Permission toggles enforced server-side (`403` when off), including the
  new default-OFF shell permission.
- Pause Screen Share enforced server-side for every image path
  (`screen.frame`, `screen.frame_region`, `screen.screenshot`, `/stream`).
- Constant-time pairing-code comparison, and per-IP rate limiting: 10 failed
  codes within 60 seconds blocks that IP for 60 seconds (`429`).
- File tools confined to the approved folder (traversal blocked, 1 MB cap);
  `shell.exec` runs in that folder with a timeout and capped output.
- The activity log records tool names, character counts, and `shell.exec`
  commands — never typed text, file contents, or command output.

## Known prototype limitations

- 6-digit pairing code, even with rate limiting, is prototype-grade.
- Plain HTTP, no TLS (use Tailscale Serve for HTTPS on your tailnet).
- Windows EXE is unsigned (SmartScreen will warn).
- Primary monitor only; admin windows need the agent run as administrator.

## Reporting a problem

Open an issue on this repository — without including your pairing
code, IP addresses, or screenshots that show them.
