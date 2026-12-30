<p align="center">
  <img src="assets/icon.png" alt="AgentToPC icon" width="96">
</p>

<h1 align="center">AgentToPC</h1>

<p align="center">
  <b>Let an AI agent see and control your own Windows PC — only with your permission.</b>
</p>

<p align="center">
  <img src="https://img.shields.io/badge/version-1.4.0-7ee2b8" alt="Version 1.4.0">
  <img src="https://img.shields.io/badge/platform-Windows%2010%20%2F%2011-0c1012" alt="Windows 10 / 11">
  <img src="https://img.shields.io/badge/license-MIT-0c1012" alt="MIT license">
</p>

<p align="center">
  <a href="#get-started">Get started</a> ·
  <a href="#download-setup-or-portable">Download</a> ·
  <a href="#what-you-need">What you need</a> ·
  <a href="#using-the-app">Using the app</a> ·
  <a href="#permissions">Permissions</a> ·
  <a href="#staying-in-control">Staying in control</a> ·
  <a href="#common-problems">Common problems</a> ·
  <a href="#questions">Questions</a> ·
  <a href="#for-developers">For developers</a>
</p>

AgentToPC is a small, fast Windows app (about 2 MB). When you start it and
turn permissions **On**, your AI assistant can see your
screen, click, type, open approved apps, and work with files inside one folder
you choose. Nothing works until you allow it, and you can stop everything at
any moment.

| 👀 See and control | ⏸️ Pause all actions | 🛑 Kill switch | 🔒 Private by default |
|---|---|---|---|
| Separate switches for screen sharing, control, files, apps, device info, shell, and remote power. | Click **Pause** anytime and **all** agent actions stop — your settings stay untouched until you click **Resume**. | Press **`Ctrl+Alt+K`** anywhere and the app closes completely. Nothing keeps running. | Every permission starts **Off**. No microphone, no voice, no API key, no saved activity log. |

> [!IMPORTANT]
> **You are secured. Your PC will not be hacked through this app.**
>
> - **All permissions start Off.** Nothing can read your files, open apps, see
>   your screen, or click until you turn that switch On yourself.
> - **Private network only.** Your PC is reached through your own Tailscale
>   private network — only devices you approved can see it. Never forward port
>   `8765` to the public internet.
> - **Masked pairing code.** Your 6-digit pairing code is hidden as `******` by
>   default, with copy and show/hide buttons. Wrong codes are rejected and
>   rate-limited.
> - **One chosen folder only.** File access is restricted to the folder you
>   pick. Escaping that folder is blocked.
> - **No saved activity log.** Activity stays in memory for the current session
>   only. Nothing is written to a log file.
> - **Pause stops everything.** Pausing blocks screen, click, type, file,
>   shell, app, device, and power actions while keeping your settings exactly
>   as you set them.
> - **Emergency disconnect.** One click turns **every** permission Off, stops
>   the connection, and changes your pairing code.
> - **Kill switch anytime.** Press `Ctrl+Alt+K` anywhere in Windows and AgentToPC
>   exits completely.
>
> **Honest advice:** stay seated in front of your PC while screen sharing or
> control is On. If anything looks wrong, hit **Pause**, **Emergency
> disconnect**, or **`Ctrl+Alt+K`** first.

---

## Get started

Starting a fresh chat with your AI assistant? Copy the
prompt below and paste it as your first message. It will guide you step by step.

```text
I want to connect you to my Windows PC using AgentToPC
(https://github.com/sushilbyte7/agenttopc), so you can see and
control my PC only with my permission. Please set this up with me:

1. Check what I already have. Ask if Tailscale is installed and
   connected on my PC, and if AgentToPC is installed.
2. If Tailscale is not installed, guide me to install it from
   tailscale.com/download and sign up (free plan), one step at a time.
3. Guide me to download AgentToPC-Setup.exe (recommended) or
   AgentToPC.exe (portable) from the latest GitHub release
   (https://github.com/sushilbyte7/agenttopc/releases/latest)
   and open it.
4. Tell me to open the Permissions page and turn On only the switches
   I want for this task.
5. Ask me for the connect info from the General page (Connect info
   button). I will pass the pairing code securely, never in public chat.
6. Fast path while connected: use paste for text >20 chars (not type);
   batch multiple reversible steps in one call (never batch terminal
   commands, delete, overwrite, install/uninstall, settings, or passwords);
   prefer keyboard shortcuts over menu clicks; pass returnFrame:true to get
   a screenshot with actions; pass expectTitle or expectProcess on
   type/click for safety.
7. After connecting, confirm what you can access and remind me I can
   click Pause, Emergency disconnect, or press Ctrl+Alt+K anytime.

Keep instructions short and simple, one step at a time, and never ask
me to share my pairing code with anyone else.
```
Prefer to set it up yourself? Follow the steps below — it takes about
5 minutes the first time.

### Step 1 — Install Tailscale

Tailscale creates a private, encrypted network between your PC and your AI
assistant, so your PC is never exposed to the public internet.

1. Download Tailscale from [tailscale.com/download](https://tailscale.com/download)
   and install it.
2. Sign in (the free plan is enough) and make sure it shows **Connected**.

### Step 2 — Download AgentToPC

Download from the
**[latest GitHub release](https://github.com/sushilbyte7/agenttopc/releases/latest)**.
There are two files — both contain the same app, pick the one that suits you
(see [Setup or portable](#download-setup-or-portable) below).

### Step 3 — Open the app and turn on permissions

1. Open AgentToPC. The dashboard shows three pages: **General**,
   **Permissions**, and **About**.
2. On the **Permissions** page, turn **On** only the switches you want for
   this task. Everything starts Off.
3. On the **General** page, click **Connect info** and pass that information
   to your AI assistant securely — never in a public chat.

### Step 4 — Stay in control

While your AI works, a soft grey bezel border frames your screen and a fused
top notch lets you **Pause**, **Stop**, or open the dashboard. Click **Pause** to stop all
actions without losing your settings, **Emergency disconnect** to cut the
connection completely, or press **`Ctrl+Alt+K`** to close the app instantly.

---

## Download: Setup or portable?

Both files are the same app. The only difference is how it gets onto your PC.

| File | What it is | Best for |
|---|---|---|
| **`AgentToPC-Setup.exe`** ⭐ recommended | **Installer.** Run it once and AgentToPC installs on your PC like a normal app: Start Menu entry, optional desktop shortcut, and clean uninstall from Windows Settings. No admin rights needed. | Most people — install once, then open it from the Start Menu or desktop whenever you need it. |
| **`AgentToPC.exe`** | **Portable.** A single file that runs directly — nothing is installed. Double-click it and the app opens. Delete the file and it is gone. | Trying the app without installing, or keeping it on a USB drive. |

Notes for both:

- **Windows 10 or 11 only.** No extra software or runtime to install.
- The files are **not code-signed yet**, so Windows may show a
  "Windows protected your PC" box the first time. Click **More info**, then
  **Run anyway**.
- Your settings and chosen folder are kept in `%APPDATA%\AgentToPC\` and
  survive updates and uninstalls.
- Updates: the **About** page can check for a new version and update the app
  for you. Nothing installs by itself.

Free and open source under the [MIT license](LICENSE).

---

## What you need

| Requirement | Why it is needed |
|---|---|
| **Windows 10 or 11 PC** | AgentToPC is a native Windows app. Nothing else to install. |
| **Free Tailscale account** | Creates a private, encrypted network between your PC and your AI assistant. The free plan is enough. |
| **Internet connection** | Both your PC and your AI assistant need to be online while connected. |
| **An AI assistant that can connect** | Connects to AgentToPC over your private network using your pairing code. |
| **About 5 minutes** | First-time setup only. After that, launching takes one click. |

---

## How it works

```text
Your AI assistant ──(private Tailscale connection)──► AgentToPC on your PC
        ▲                                                        │
        └─────────  screen, clicks, typing, files  ──────────────┘
                     only while you allow it
```

Your Local and Tailscale addresses refresh automatically on the **General**
page when your Wi-Fi changes, Tailscale turns on later, or your PC wakes from
sleep — no restart needed.

---

## Using the app

The dashboard has a clean sidebar with three pages. **Emergency disconnect**
and **Kill switch** are always visible at the bottom of the sidebar.

### General

- **Bridge status** — shows whether the connection is active, with a
  **Start Bridge** / **Stop Bridge** button.
- **Pairing code** — masked as `******`, with **Copy** and **Show/Hide**
  buttons and a **Regenerate** button to make a new code.
- **Local / Tailscale addresses** — refresh automatically. **Connect info**
  copies everything your AI assistant needs to connect.
- **Pause / Resume** — stops all agent actions instantly while keeping every
  permission setting unchanged. Works even when Screen Sharing is Off.
- **Start with Windows** — optional autostart toggle.
- **Activity log** — collapsible, current session only, kept in memory.

### Permissions

All 7 switches start **Off** (see [Permissions](#permissions) below).

- **File Access** shows your chosen folder with **Change** (folder picker)
  and **Reset to default**. Changes apply immediately.
- **Remote Power** sits at the bottom in red and asks for confirmation before
  turning On.

### About

- Shows the running **version** and update status, with **See what is new**,
  **Update**, and **Check now**.
- **Look for new versions** toggle — silent check only, nothing installs by
  itself.
- **Quit** — closes the app completely and stops the connection.

While screen sharing is active, a soft grey bezel border frames the screen
(dimmer when paused) and a fused top notch lets you **Pause/Resume**, hit
emergency stop, or open the dashboard. Closing the dashboard with **×** hides it to
the system tray — double-click the tray icon (or the app icon) to reopen it.
Opening the app twice never creates a second copy; the existing window comes
to the front.

---

## For AI agents

When connected to AgentToPC, follow these rules to stay fast and safe:

- **Paste vs type:** For text longer than ~20 characters use paste (`screen.type_fast` / `screen.paste_text`), not `screen.type`. Typing long text is slow and can garble characters.
- **Batch safely:** Batch multiple reversible steps in one `screen.actions` call instead of one call per step. Never batch terminal commands, delete, overwrite, install/uninstall, settings changes, or passwords — do those one at a time and check the result.
- **Keyboard shortcuts:** Prefer keyboard shortcuts (`Ctrl+T`, `Ctrl+L`, `Ctrl+S`, `Alt+Tab`) over clicking through menus.
- **Return frame inline:** Pass `returnFrame:true` to action tools to get a screenshot with the result instead of making a separate screenshot call.
- **Window safety guard:** Pass `expectTitle` or `expectProcess` on `type`/`click` actions so the action fails safely if the wrong window is in front.

---

## Permissions

| Permission | Default | What it allows |
|---|---|---|
| **Screen Sharing** | Off | Live view and frame captures (shows grey border + top notch) |
| **Screen Control** | Off | Mouse clicks, scrolling, keyboard typing, screenshots |
| **File Access** | Off | List files and folders, read, write, and create folders inside your one approved folder only |
| **App Launch** | Off | List and launch Start Menu shortcuts only — arbitrary programs and scripts are blocked |
| **Device Info** | Off | Hostname, Windows version, CPU count, memory, screen size |
| **Shell Commands** | Off | Run commands inside the approved folder, with timeout and output limits |
| **Remote Power** | Off | Schedule or cancel a Windows shutdown (warning popup before enabling) |

Turn On only what the current task needs, and turn it Off again when the task
is done.

---

## Staying in control

| You want to… | Do this |
|---|---|
| Pause everything briefly without losing settings | Click **Pause** (General page, floating pill, or tray menu). Every action stops until you click **Resume** — all toggles stay untouched. |
| Cut the AI off completely right now | Click **Emergency disconnect** in the sidebar. Turns **every** permission Off, stops the connection, and changes your pairing code. |
| Close the app immediately from anywhere | Press **`Ctrl+Alt+K`**. Nothing keeps running in the background. |
| Exit cleanly | Right-click the tray icon → **Quit Completely**, or click **Quit** on the **About** page. |
| Change your pairing code | Click **Regenerate** on the **General** page, then pass the new connect info to your AI assistant. |

---

## Common problems

**Windows shows "Windows protected your PC"**
The app is not code-signed yet. Click **More info**, then **Run anyway**.

**My AI assistant cannot connect**
Check that Tailscale shows **Connected**, the **General** page shows the
bridge as active, and the pairing code matches. If you clicked **Regenerate**
or **Emergency disconnect**, the code changed — send the new **Connect info**.

**My Wi-Fi or Tailscale address changed**
Wait a few seconds — the **General** page refreshes Local and Tailscale
addresses automatically, including right after waking from sleep.

**Windows asks about the firewall**
Tick **Private networks** only, leave **Public networks** unticked, and click
**Allow access**.

**Actions say "Paused" even though toggles are On**
Click **Resume** on the **General** page, the floating pill, or the tray menu.
Pausing blocks all actions while keeping your settings unchanged.

**The dashboard disappeared**
It is probably hidden in the system tray. Double-click the tray icon, or
double-click the app icon again — the existing window comes to the front.

---

## Questions

**Do I need an API key or any other software?**
No. AgentToPC is a single native Windows app. No API key, no microphone,
no voice features. You only need Tailscale for the private connection.

**Setup or portable — which should I download?**
**`AgentToPC-Setup.exe`** for normal use: it installs the app with Start
Menu and desktop shortcuts and a clean uninstall. **`AgentToPC.exe`** if
you want to run it without installing anything. Same app either way.

**Does it save my activity log to disk?**
No. Activity is kept in memory for the current session only.

**Can I accidentally open two copies?**
No. A single-instance guard brings the existing window to the front instead
of starting a second tray icon, pill, or server.

**Does updating or uninstalling delete my settings?**
No. Your config (`%APPDATA%\AgentToPC\`) and chosen folder survive both.
Uninstalling removes only the app and its autostart entry.

**Does it work on Mac or Linux?**
No. AgentToPC is Windows 10/11 only.

**Is my pairing code safe to share?**
Share it only with your own AI assistant, through a secure/private channel —
never in public chat, screenshots, or posts. If it ever leaks, click
**Regenerate** or **Emergency disconnect** to change it instantly.

---

## For developers

Build from source on Windows with Rust (stable MSVC or GNU toolchain):

```powershell
cargo test
cargo build --release
```

Output binary: `target\release\AgentToPC.exe` (the portable file).

Build the per-user installer (requires [Inno Setup 6](https://jrsoftware.org/isinfo.php)):

```powershell
ISCC.exe installer\AgentToPC.iss
```

Output installer: `installer\AgentToPC-Setup.exe` (the Setup file).

Releases are built automatically by GitHub Actions: pushing a version tag
(for example `v1.4.0`) builds both files on a Windows runner and publishes
the GitHub release with them attached. The tag must match the version in
`Cargo.toml`.

Project layout:

- `src/` — Rust source (`main.rs`, `ui.rs`, `pill.rs`, `border.rs`,
  `server.rs`, `tools.rs`, `config.rs`, `state.rs`, `updater.rs`, `win32.rs`)
- `assets/` — app icon and bundled fonts with their licences
- `installer/` — Inno Setup script (`AgentToPC.iss`)
- `.github/workflows/` — release build automation

Protocol endpoints (auth header `X-Bridge-Token: <pairing code>`):

- `GET /tools` — list tools and required permissions
- `POST /tools/call` — invoke a tool `{ "name": "...", "arguments": { ... } }`
- `GET /stream` — MJPEG live screen stream (requires Screen Sharing On and
  not paused)

---

Made with ❤ by Sushil · Free software under the [MIT licence](LICENSE).
