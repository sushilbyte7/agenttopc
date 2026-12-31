<p align="center">
  <img src="assets/readme/hero.svg" alt="AgentToPC — give your local PC access to AI, let AI control your PC, only with your permission" width="100%">
</p>

<h2 align="center">Give your local PC access to AI — let AI control your PC, only with your permission</h2>

<p align="center">
  <img src="https://img.shields.io/github/v/release/sushilbyte7/agenttopc?color=7ee2b8&label=version" alt="Latest version">
  <img src="https://img.shields.io/badge/platform-Windows%2010%20%2F%2011-0c1012" alt="Windows 10 / 11">
  <img src="https://img.shields.io/badge/license-MIT-0c1012" alt="MIT license">
</p>

<p align="center">
  <a href="#get-started">Get started</a> ·
  <a href="#download">Download</a> ·
  <a href="#how-it-works">How it works</a> ·
  <a href="#using-the-app">Using the app</a> ·
  <a href="#permissions">Permissions</a> ·
  <a href="#staying-in-control">Staying in control</a> ·
  <a href="#common-problems">Common problems</a> ·
  <a href="#questions">Questions</a> ·
  <a href="#for-developers">For developers</a>
</p>

AgentToPC is a small, fast Windows app (about 3 MB). It starts hidden in the
system tray, disconnected. When you press **Connect** and turn permissions
**On**, your AI assistant can see your screen, click, type, open approved
apps, run commands, and work with files inside one folder you choose.
Nothing works until you allow it, and you can stop everything at any moment.

| 👀 See and control | ⏸️ Pause all actions | 🛑 Kill switch | 🔒 Private by default |
|---|---|---|---|
| Separate switches for screen sharing, control, files, apps, device info, shell, and remote power. | Click **Pause** anytime and **all** agent actions stop — your settings stay untouched until you click **Resume**. | Press **`Ctrl+Alt+K`** anywhere and the app closes completely. Nothing keeps running. | Every permission starts **Off**. No account, no cloud server, no microphone, no saved activity log. |

## Three layers of security — nothing goes anywhere without you

Every action has to pass three independent layers. If any one of them says
no, nothing happens.

| Layer | What guards you |
|---|---|
| **1. You connect, you allow** | The app starts disconnected and every permission starts **Off**. No agent can reach your PC, see your screen, or touch a file until you press **Connect** and turn that switch On yourself. |
| **2. Private network + pairing code** | Your PC is reachable only inside your own Tailscale private network, and every request must carry your 6-digit pairing code. Wrong codes are rejected and rate-limited. File access stays inside the one folder you chose — escaping it is blocked. |
| **3. You can stop everything instantly** | **Pause** blocks all actions while keeping your settings. The red **Stop** on the top notch disconnects and turns every permission Off. **Emergency disconnect** does that and changes your pairing code. **`Ctrl+Alt+K`** closes the app completely, from anywhere. |

Nothing is sent anywhere on its own: no account, no cloud server, no saved
activity log, no microphone, no voice. Screen and files go only to the AI
assistant you connected, only while you allow it.

> **Honest advice:** stay seated in front of your PC while screen sharing or
> control is On. If anything looks wrong, hit **Pause**, **Emergency
> disconnect**, or **`Ctrl+Alt+K`** first. Never forward port `8765` to the
> public internet.

---

## Get started

Starting a fresh chat with your AI assistant? Copy the prompt below and
paste it as your first message. It will guide you step by step.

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
5. Ask me for the connect info from the General page (Copy connect
   info button). I will pass the pairing code securely, never in
   public chat.
6. Fast path while connected: use paste for text >20 chars (not type);
   batch multiple reversible steps in one call (never batch terminal
   commands, delete, overwrite, install/uninstall, settings, or
   passwords); prefer keyboard shortcuts over menu clicks; pass
   returnFrame:true to get a screenshot with actions; pass expectTitle
   or expectProcess on type/click for safety.
7. After connecting, confirm what you can access and remind me I can
   click Pause, Emergency disconnect, or press Ctrl+Alt+K anytime.

Keep instructions short and simple, one step at a time, and never ask
me to share my pairing code with anyone else.
```

Prefer to set it up yourself? It takes about 5 minutes the first time. On
first launch the app opens a short **setup guide** that walks you through
the same steps.

### Step 1 — Install Tailscale

Tailscale creates a private, encrypted network between your PC and your AI
assistant, so your PC is never exposed to the public internet.

1. Download Tailscale from [tailscale.com/download](https://tailscale.com/download)
   and install it.
2. Sign in (the free plan is enough) and make sure it shows **Connected**.

### Step 2 — Download AgentToPC

Download from the
**[latest GitHub release](https://github.com/sushilbyte7/agenttopc/releases/latest)**.
There are two files — both contain the same app, pick the one that suits
you (see [Download](#download) below).

### Step 3 — Connect and turn on permissions

1. Open AgentToPC and follow the setup guide, or go straight to the
   **Permissions** page and turn **On** only the switches you want for
   this task. Everything starts Off.
2. On the **General** page, click the **Connect** plug.
3. Click **Copy connect info** and pass it to your AI assistant securely —
   never in a public chat.

### Step 4 — Stay in control

While your AI works, a soft grey border frames your screen and a fused top
notch shows what it is doing. Click **Pause** to stop all actions without
losing your settings, the red **Stop** to disconnect, **Emergency
disconnect** to cut everything and change your code, or press
**`Ctrl+Alt+K`** to close the app instantly.

---

## Download

Both files are the same app. The only difference is how it gets onto your PC.

| File | What it is | Best for |
|---|---|---|
| **`AgentToPC-Setup.exe`** ⭐ recommended | **Installer.** Installs like a normal app: Start Menu entry, optional desktop shortcut, clean uninstall from Windows Settings. No admin rights needed. | Most people — install once, open from Start Menu or desktop. |
| **`AgentToPC.exe`** | **Portable.** A single file that runs directly — nothing is installed. Delete the file and it is gone. | Trying the app, or keeping it on a USB drive. |

Notes for both:

- **Windows 10 or 11 only.** No extra software or runtime to install.
- The files are **not code-signed yet**, so Windows may show a
  "Windows protected your PC" box the first time. Click **More info**, then
  **Run anyway**.
- Your settings and chosen folder are kept in `%APPDATA%\AgentToPC\` and
  survive updates and uninstalls.
- Updates: the **About** page can check for a new version and update the
  app for you, verifying the download against the release `SHA256SUMS.txt`
  checksum first. Nothing installs by itself.

Free and open source under the [MIT license](LICENSE).

## What you need

| Requirement | Why it is needed |
|---|---|
| **Windows 10 or 11 PC** | AgentToPC is a native Windows app. Nothing else to install. |
| **Free Tailscale account** | Private, encrypted network between your PC and your AI assistant. The free plan is enough. |
| **Internet connection** | Both your PC and your AI assistant need to be online while connected. |
| **An AI assistant that can connect** | Connects over your private network using your pairing code. |
| **About 5 minutes** | First-time setup only. After that, launching takes one click. |

---

## How it works

<p align="center">
  <img src="assets/readme/how-it-works.svg" alt="Your AI assistant connects through your private Tailscale network to AgentToPC on your PC — screen, clicks, typing and files flow back, only while you allow it" width="100%">
</p>

1. **You press Connect** in AgentToPC and turn On only the permissions the
   task needs. Until then, nothing can reach your PC.
2. **Your AI assistant connects privately** through your own Tailscale
   network, using your pairing code. Your PC is never exposed to the
   public internet.
3. **It works while you watch** — screen, clicks, typing, and files flow
   between your assistant and your PC. Pause, stop, or disconnect the
   moment you want; your settings stay exactly as you left them.

Connect info always carries your current addresses. If your Wi-Fi changes,
Tailscale turns on later, or your PC wakes from sleep, copy fresh
**Connect info** from the **General** page — no restart needed.

---

## Using the app

The dashboard has a clean sidebar with three pages. **Emergency disconnect**
and **Kill switch** are always visible at the bottom, with a status line
showing whether you are disconnected, connected, or paused.

### General

- **Connect plug** — click to connect or disconnect. The app always starts
  disconnected; nothing can reach your PC until you connect.
- **Pairing code** — masked as `******`, with **Copy**, **Show/Hide**, and
  **Regenerate**. The code stays the same across restarts and stops; it
  changes only when you regenerate it or use Emergency disconnect.
- **Copy connect info** — copies everything your AI assistant needs, in one
  click. **Setup guide** reopens the first-run instructions anytime.
- **Stealth / Visible mode** — Stealth works silently in the background.
  Visible shows a live notch and a large command window so you can watch
  every action. Both are equally fast, and switching works live, mid-task.
- **Agent activity + Pause / Resume** — Pause stops all agent actions
  instantly while keeping every permission setting unchanged.
- **Start with Windows** — optional autostart toggle. The app still starts
  hidden and disconnected.
- **Activity log** — collapsible, current session only, kept in memory,
  with Copy and Clear. Typed text and commands are never recorded.

### Permissions

All 7 switches start **Off** (see [Permissions](#permissions) below).
**Save preset** stores your regular set and **Apply preset** turns it back
on in one click (Remote Power is never part of a preset). **All off**
clears every switch while staying connected.

- **File Access** shows your chosen folder with **Change** (folder picker)
  and **Reset to default**. Changes apply immediately.
- **Remote Power** sits at the bottom in red and asks for confirmation
  before turning On.

### About

- Shows the running **version**, with **Check now**, **What's new**
  (always available), and **Update** when a new version exists.
- **Look for new versions** toggle — silent check only, nothing installs
  by itself.
- **Quit** — closes the app completely and stops the connection.

While connected with Screen Sharing on, a soft grey bezel border frames the
screen (dimmer when paused) and a fused top notch shows what the agent is
doing. Hover its arrow for the mode switch and dashboard, **Pause/Resume**
in one click, or hit the red **Stop** to disconnect and turn every
permission Off (your pairing code stays the same). The border and notch
never appear in screenshots the agent takes.

Closing the dashboard with **×** hides it to the system tray — double-click
the tray icon (or the app icon) to reopen it. Opening the app twice never
creates a second copy; the existing window comes to the front.

---

## For AI agents

When connected to AgentToPC, follow these rules to stay fast and safe:

- **Paste vs type:** For text longer than ~20 characters use paste
  (`screen.type_fast` / `screen.paste_text`), not `screen.type`. Typing
  long text is slow and can garble characters.
- **Batch safely:** Batch multiple reversible steps in one `screen.actions`
  call instead of one call per step. Never batch terminal commands,
  delete, overwrite, install/uninstall, settings changes, or passwords —
  do those one at a time and check the result.
- **Keyboard shortcuts:** Prefer keyboard shortcuts (`Ctrl+T`, `Ctrl+L`,
  `Ctrl+S`, `Alt+Tab`) over clicking through menus.
- **Return frame inline:** Pass `returnFrame:true` to action tools to get a
  screenshot with the result instead of a separate screenshot call.
- **Window safety guard:** Pass `expectTitle` or `expectProcess` on
  `type`/`click` actions so the action fails safely if the wrong window
  is in front.

---

## Permissions

| Permission | Default | What it allows |
|---|---|---|
| **Screen Sharing** | Off | Live view and frame captures (shows grey border + top notch) |
| **Screen Control** | Off | Mouse clicks, scrolling, keyboard typing, screenshots |
| **File Access** | Off | List, read, write, and create folders inside your one approved folder only |
| **App Launch** | Off | List and launch Start Menu shortcuts only — arbitrary programs and scripts are blocked |
| **Device Info** | Off | Hostname, Windows version, CPU count, memory, screen size |
| **Shell Commands** | Off | Run commands inside the approved folder, with timeout and output limits |
| **Remote Power** | Off | Schedule or cancel a Windows shutdown (warning popup before enabling) |

Turn On only what the current task needs, and turn it Off again when the
task is done.

---

## Staying in control

| You want to… | Do this |
|---|---|
| Pause everything briefly without losing settings | Click **Pause** (General page, top notch, or tray menu). Every action stops until you click **Resume** — all toggles stay untouched. |
| Disconnect and turn every permission Off | Click the red **Stop** on the top notch. Your pairing code stays the same. |
| Cut the AI off completely and change the code | Click **Emergency disconnect** in the sidebar. |
| Close the app immediately from anywhere | Press **`Ctrl+Alt+K`**. Nothing keeps running in the background. |
| Exit cleanly | Right-click the tray icon → **Quit Completely**, or click **Quit** on the **About** page. |
| Change your pairing code | Click **Regenerate** on the **General** page, then pass the new connect info to your AI assistant. |

---

## Common problems

**Windows shows "Windows protected your PC"**
The app is not code-signed yet. Click **More info**, then **Run anyway**.

**My AI assistant cannot connect**
Check that Tailscale shows **Connected**, the **General** page shows
**Connected**, and the pairing code matches. If you clicked **Regenerate**
or **Emergency disconnect**, the code changed — send fresh **Connect info**.

**My Wi-Fi or Tailscale address changed**
Copy fresh **Connect info** from the **General** page and pass it to your
AI assistant again. No restart needed.

**Windows asks about the firewall**
Tick **Private networks** only, leave **Public networks** unticked, and
click **Allow access**.

**Actions say "Paused" even though toggles are On**
Click **Resume** on the **General** page, the top notch, or the tray menu.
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
No. Activity is kept in memory for the current session only, and typed
text and commands are never recorded.

**Can I accidentally open two copies?**
No. A single-instance guard brings the existing window to the front
instead of starting a second tray icon, notch, or server.

**Does updating or uninstalling delete my settings?**
No. Your config (`%APPDATA%\AgentToPC\`) and chosen folder survive both.
Uninstalling removes only the app and its autostart entry.

**Does it work on Mac or Linux?**
No. AgentToPC is Windows 10/11 only.

**Is my pairing code safe to share?**
Share it only with your own AI assistant, through a secure/private
channel — never in public chat, screenshots, or posts. If it ever leaks,
click **Regenerate** or **Emergency disconnect** to change it instantly.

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
(for example `v1.4.0`) runs the tests, builds both files plus
`SHA256SUMS.txt` on a Windows runner, and publishes the GitHub release with
notes taken from `CHANGES.md`. The tag must match the version in
`Cargo.toml`.

Project layout:

- `src/` — Rust source (`main.rs`, `ui.rs`, `pill.rs`, `border.rs`,
  `server.rs`, `tools.rs`, `config.rs`, `state.rs`, `updater.rs`,
  `console_view.rs`, `win32.rs`)
- `assets/` — app icon, README artwork, and bundled fonts with licences
- `installer/` — Inno Setup script (`AgentToPC.iss`)
- `.github/workflows/` — release build automation

Protocol endpoints (auth header `X-Bridge-Token: <pairing code>`):

- `GET /tools` — list tools and required permissions
- `POST /tools/call` — invoke a tool `{ "name": "...", "arguments": { ... } }`
- `GET /stream` — MJPEG live screen stream (requires Screen Sharing On
  and not paused)

---

Made with ❤ by Sushil · Free software under the [MIT licence](LICENSE).
