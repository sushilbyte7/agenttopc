<p align="center">
  <img src="assets/icon.png" width="96" alt="Muse Connect icon">
</p>

# Muse Connect

**Let an AI agent see and control your own Windows PC — only with your permission.**

![Version](https://img.shields.io/badge/version-1.2.0-7ee2b8)
![Platform](https://img.shields.io/badge/platform-Windows%2010%20%2F%2011-0c1012)
![License](https://img.shields.io/badge/license-MIT-0c1012)

[Get started](#copy-paste-this-prompt-to-your-ai) ·
[What you need](#what-you-need-and-why) ·
[How it works](#how-it-works) ·
[Download](#download) ·
[Using the app](#using-the-app) ·
[Permissions](#permissions-at-a-glance) ·
[Staying in control](#staying-in-control) ·
[Common problems](#common-problems) ·
[Questions](#questions) ·
[For developers](#for-developers)

Muse Connect is a fast, small Windows desktop app built in Rust. When you
start it and turn permissions **On**, your AI assistant (for example Muse)
can see your screen, click, type, open approved Start Menu apps, work with
files inside one chosen folder, and help you on your PC — only within the
permissions you allow.

| 👀 See and control | ⏸️ Pause all actions | 🛑 Kill switch | 🔒 Private by default |
|---|---|---|---|
| Separate switches for screen sharing, control, files, apps, device info, shell, and remote power. | Click **Pause** anytime and **all** agent actions stop — your toggles stay untouched until you click **Resume**. | Press **`Ctrl+Alt+K`** anywhere and the app closes completely. Nothing keeps running. | Every permission starts **Off**. Single-instance, no microphone, no voice, no API key, no saved activity log file. |

> [!IMPORTANT]
> **Status: version 1.2.0, Windows 10/11 only.**
> The installer and portable EXE are not code-signed yet, so Windows may
> show a "Windows protected your PC" box on first start — click **More info**,
> then **Run anyway**. Keep your PC reachable only inside your private
> Tailscale network, never on the public internet.

> [!IMPORTANT]
> **You are secured. Your PC will not be hacked through this app.**
>
> - **All permissions start Off.** Nothing can read your files, open apps,
>   see your screen, or click until you turn that switch On yourself.
> - **Private network only.** Reach your PC through your own Tailscale
>   private network — only devices you approved can see it. Never forward
>   port `8765` to the public internet.
> - **Masked pairing code.** Your 6-digit pairing code is hidden as
>   `******` by default, with copy and show/hide icon buttons. Wrong codes
>   get rejected and rate-limited (`429`).
> - **No saved activity log.** Activity stays in memory for the current
>   session only — no `activity-log.txt` is written to disk or exposed
>   to the AI agent.
> - **One chosen folder only.** File access is restricted to the folder
>   you pick (traversal, absolute paths, reserved device names, and NTFS
>   alternate data streams are blocked).
> - **Pause stops everything.** Pausing blocks screen, click, type, file,
>   shell, app, device, and power actions while keeping your settings
>   exactly as you set them.
> - **Emergency disconnect.** One click turns **every** permission Off,
>   stops the bridge server, drops the connection, and rotates the pairing
>   code.
> - **Kill switch anytime.** Press `Ctrl+Alt+K` anywhere in Windows and
>   Muse Connect exits completely.
>
> **Honest advice:** stay seated in front of your PC while screen sharing
> or control is On. If anything looks wrong, hit **Pause**, **Emergency
> disconnect**, or **`Ctrl+Alt+K`** first.

---

## Copy-paste this prompt to your AI

Starting a fresh chat with your AI assistant (for example Muse)? Copy the
prompt below and paste it as your first message.

```text
I want to connect you to my Windows PC using Muse Connect
(https://github.com/sushilbyte7/muse-connect), so you can see and
control my PC only with my permission. Please set this up with me:

1. Check what I already have. Ask if Tailscale is installed and
   connected on my PC, and if Muse Connect is installed.
2. If Tailscale is not installed, guide me to install it from
   tailscale.com/download and sign up (free plan), one step at a time.
3. Guide me to download MuseConnect-Setup.exe (recommended) or
   MuseConnect.exe (portable) from the latest GitHub release
   (https://github.com/sushilbyte7/muse-connect/releases/latest)
   and open it.
4. Tell me to open the Permissions page and turn On only the switches
   I want for this task.
5. Ask me for the connect info from the General page (Connect info
   button). I will pass the pairing code securely, never in public chat.
6. After connecting, confirm what you can access and remind me I can
   click Pause, Emergency disconnect, or press Ctrl+Alt+K anytime.

Keep instructions short and simple, one step at a time, and never ask
me to share my pairing code with anyone else.
```

---

## What you need (and why)

| Requirement | Why it is needed |
|---|---|
| **Windows 10 or 11 PC** | Muse Connect is a native Windows desktop app built in Rust. No extra runtime needed. |
| **Free Tailscale account** | Creates a private, encrypted network between your PC and your AI assistant. The free plan is enough. |
| **Internet connection** | Both your PC and your AI assistant need to be online while connected. |
| **An AI assistant that can connect** (for example Muse) | Connects to Muse Connect over your private network using the pairing code and header `X-Bridge-Token`. |
| **About 5 minutes** | First-time setup only. After that, launching takes one click. |

---

## How it works

```text
Your AI assistant  ──(private Tailscale connection)──►  Muse Connect on your PC
        ▲                                                        │
        └─────────  screen, clicks, typing, files  ──────────────┘
                    only while you allow it
```

Local and Tailscale addresses refresh automatically on the **General**
page when your Wi-Fi changes, Tailscale turns on later, or your PC wakes
from sleep — no restart needed.

---

## Download

Get the latest release from **[GitHub Releases (latest)](https://github.com/sushilbyte7/muse-connect/releases/latest)**:

| File | Recommended for | Details |
|---|---|---|
| **`MuseConnect-Setup.exe`** *(recommended)* | Most users | Per-user installer — no admin rights needed. Adds Start Menu shortcut, optional desktop shortcut, and clean uninstall (removes autostart entry, keeps your config and approved folder). |
| **`MuseConnect.exe`** *(portable)* | Portable use | Single standalone EXE. Nothing to install — just double-click and run. |

Free and open source under the [MIT license](LICENSE).

---

## Using the app

Muse Connect has a clean three-page sidebar layout:

- **General**
  - Bridge status dot (`Bridge active` / `Bridge stopped`) and **Start Bridge** / **Stop Bridge** button.
  - Masked **Pairing code** (`******`) with **Copy** icon, **Show/Hide** eye icon (with hover tooltips), and **Regenerate** button.
  - Auto-refreshing **Local** and **Tailscale** addresses and a **Connect info** copy button.
  - **Screen sharing** row with **Pause** / **Resume** — works even when Screen Sharing is Off so you can pause all agent actions anytime without touching your toggles.
  - **Start with Windows** toggle and collapsible **Activity log** (in-memory only, current session).
- **Permissions**
  - All 7 switches start **Off**: Screen Sharing, Screen Control, File Access, App Launch, Device Info, Shell Commands, and Remote Power.
  - **File Access** shows your chosen folder with **Change** (Windows folder picker) and **Reset to default** on one line. Changes apply immediately and survive restart.
  - **Remote Power** is at the bottom in red alert style and shows a confirmation popup before turning On.
- **About**
  - Shows the running version, update check status, **See what is new**, **Update**, and **Check now**.
  - **Look for new versions** toggle (silent GitHub release check; nothing installs by itself).
  - **Quit** button (closes completely and stops the server) and MIT licence credit.

While screen sharing is active, a rainbow border frames the screen (turns
calm grey when paused) and a compact floating pill lets you **Pause/Resume**,
open the dashboard, or hit emergency stop. Closing the dashboard with **×**
hides it to the system tray; double-click the tray icon to reopen.

---

## Permissions at a glance

| Permission | Default | What it allows |
|---|---|---|
| **Screen Sharing** | Off | Live view and frame captures (shows rainbow border + floating pill) |
| **Screen Control** | Off | Mouse clicks, scrolling, keyboard typing, screenshots |
| **File Access** | Off | List files and folders, read, write, and create folders inside your one approved folder only |
| **App Launch** | Off | List and launch Start Menu shortcuts only (arbitrary executables/scripts and shell metacharacters are blocked) |
| **Device Info** | Off | Hostname, Windows version, CPU count, memory, screen size |
| **Shell Commands** | Off | Run commands inside the approved folder with timeout, concurrent output draining, process-tree kill, and 20 KB output cap |
| **Remote Power** | Off | Schedule or cancel a cancellable Windows shutdown (warning popup before enabling) |

---

## Staying in control

| You want to… | Do this |
|---|---|
| Pause everything briefly without losing settings | Click **Pause** (General page, floating pill, or tray menu). Every action returns `403` until you click **Resume** — all toggles stay untouched. |
| Cut the AI off completely right now | Click **Emergency disconnect** in the sidebar (or stop circle on the pill). Turns **every** permission Off, stops the server, drops connections, and rotates the pairing code. |
| Close the app immediately from anywhere | Press **`Ctrl+Alt+K`**. Nothing keeps running in the background. |
| Exit cleanly | Right-click the tray icon → **Quit Completely**, or click **Quit** on the **About** page. |

---

## Common problems

**Windows shows "Windows protected your PC"**
The app is not code-signed yet. Click **More info**, then **Run anyway**.

**My AI assistant cannot connect**
Check that Tailscale shows **Connected**, the **General** page shows
**Bridge active**, and the pairing code matches (use **Connect info** if
you regenerated it or clicked **Emergency disconnect**).

**My Wi-Fi or Tailscale address changed**
Wait a few seconds — the **General** page refreshes Local and Tailscale
addresses automatically (also right after waking from sleep).

**Windows asks about the firewall**
Tick **Private networks** only, leave **Public networks** unticked, and
click **Allow access**.

**Actions return "Paused" even though toggles are On**
Click **Resume** on the **General** page, the floating pill, or the tray
menu. Pausing blocks all actions while keeping your settings unchanged.

---

## Questions

**Does it have Python dependencies or need an API key?**
No. Muse Connect is a native Rust Windows app. No Python, no API key, no
microphone, and no voice features.

**Does it save my activity log to disk?**
No. Activity is kept in memory for the current session only. Any older
`activity-log.txt` files are deleted automatically on startup and exit.

**Can I accidentally open two copies?**
No. A single-instance guard brings the existing window to the front
instead of starting a second tray icon, pill, or server.

**Does self-update delete my settings?**
No. Your config (`%APPDATA%\MuseConnect\bridge_config.json`) and chosen
folder survive both updates and uninstalls. Uninstalling removes only the
app and its autostart registry entry.

**Does it work on Mac or Linux?**
No. Muse Connect is Windows 10/11 only.

---

## For developers

Build from source on Windows with Rust (stable MSVC or GNU toolchain):

```powershell
cargo test
cargo build --release
```

Output binary: `target\release\MuseConnect.exe`

Build the per-user installer (requires [Inno Setup 6](https://jrsoftware.org/isinfo.php)):

```powershell
ISCC.exe installer\MuseConnect.iss
```

Output installer: `installer\MuseConnect-Setup.exe`

Project layout:
- `src/` — Rust source (`main.rs`, `ui.rs`, `pill.rs`, `border.rs`, `server.rs`, `tools.rs`, `config.rs`, `state.rs`, `updater.rs`, `win32.rs`)
- `assets/` — app icon (`icon.ico`, `icon.png`) and bundled Space Grotesk + Inter fonts with OFL licences
- `installer/` — Inno Setup script (`MuseConnect.iss`)

Protocol endpoints (auth header `X-Bridge-Token: <pairing code>`):
- `GET /tools` — list tools and required permissions
- `POST /tools/call` — invoke tool `{ "name": "...", "arguments": { ... } }`
- `GET /stream` — MJPEG live screen stream (requires Screen Sharing On and not paused)

---

<p align="center"><sub>Made with ❤ by Sushil · Free software under the MIT licence.</sub></p>
