<p align="center">
  <img src="desktop/icon.png" width="96" alt="Muse Connect icon">
</p>

# Muse Connect

**Let an AI agent see and control your own Windows PC — only with your permission.**

![Version](https://img.shields.io/badge/version-1.1.0-5ec4f2)
![Platform](https://img.shields.io/badge/platform-Windows%2010%20%2F%2011-17191e)
![License](https://img.shields.io/badge/license-MIT-17191e)

[Get started](#copy-paste-this-prompt-to-your-muse) ·
[What you need](#what-you-need-and-why) ·
[How it works](#how-it-works) ·
[Download](#download) ·
[Permissions](#permissions-at-a-glance) ·
[Staying in control](#staying-in-control) ·
[Common problems](#common-problems) ·
[Questions](#questions) ·
[For developers](#for-developers)

Muse Connect is a small Windows app. When you start it and turn sharing
**On**, your AI assistant (for example Muse) can see your screen, click,
type, open apps and work on your PC for you — like a person sitting at
your computer.

| 👀 See and control | ⏸️ Pause anytime | 🛑 Kill switch | 🔒 Private by default |
|---|---|---|---|
| Your AI sees your screen, clicks, types and opens apps — only for the permissions you turn On. | One click on **Pause Screen Share** and the AI sees nothing. Only you can resume it. | Press **`Ctrl+Alt+K`** anywhere and the app closes completely. Nothing keeps running. | Sharing is **Off** until you turn it On. Dangerous permissions start Off. No microphone, no voice, no API key. |

> [!IMPORTANT]
> **Status: version 1.1.0, Windows 10/11 only.**
> The app is not code-signed yet, so Windows may show a
> "Windows protected your PC" box on first start — click **More info**,
> then **Run anyway**. Your PC is reachable only inside your private
> Tailscale network, only with the current pairing code, and only for
> permissions you turned On.

> [!IMPORTANT]
> **You are secured. Your PC will not be hacked through this app.**
>
> - **Nothing runs without you.** The bridge only works after you press
>   **Start Bridge** yourself. Close the app and the connection is gone.
> - **Private network only.** Your PC is reached through your own
>   Tailscale private network — only devices you approved can even see
>   it. It is never open to the public internet.
> - **Pairing code is the key.** Every connection needs your 6-digit
>   pairing code. Wrong code, no entry. Regenerate the code anytime and
>   the old one stops working instantly.
> - **You control every permission.** Screen Sharing, Screen Control
>   and Remote Power are separate switches, all Off by default. Turn
>   on only what the task needs, turn it off right after.
> - **No microphone, no voice, no API key.** The app cannot listen to
>   you. It only sees the screen when you allow it.
> - **Kill switch anytime.** Press `Ctrl+Alt+K` or the Pause
>   button and sharing stops in one second.
>
> **One honest advice:** while screen sharing is On, stay seated in
> front of your PC and watch what is happening — just like you would
> if a person was sitting at your computer. If anything looks wrong,
> hit Pause or `Ctrl+Alt+K` first and ask questions later.

Nothing is shared just because the app is open. No coding knowledge is
needed. Follow the steps below exactly and you will be set up in about
10 minutes.

---

## Copy-paste this prompt to your Muse

Starting a fresh chat with your AI assistant (for example Muse)?
Copy the prompt below and paste it as your first message. Your
assistant will guide you through the whole setup, step by step, and
get ready to pair with your PC.

```text
I want to connect you to my Windows PC using Muse Connect
(https://github.com/sushilbyte7/muse-connect), so you can see and
control my PC with my permission. Please set this up with me:

1. First, check what I already have. Ask me if Tailscale is installed
   and connected on my PC, and if the Muse Connect app is downloaded.
2. If Tailscale is not installed, guide me to install it from
   tailscale.com/download and create a free account, one step at a
   time. Wait for me to confirm each step before moving on.
3. Guide me to download MuseConnect.exe from the latest GitHub
   release (github.com/sushilbyte7/muse-connect/releases/latest)
   and start it.
4. Tell me to click Start Bridge in the dashboard and turn Screen
   Sharing and Screen Control On only when I am ready.
5. Then ask me for the connect info (dashboard button: Copy connect
   info). I will give you the pairing code through your secure entry
   page, never in plain chat.
6. If you need to join my Tailscale network, send me the device
   approval link and wait while I approve it.
7. After connecting, test it: tell me what you see on my screen and
   confirm the Pause button and the Ctrl+Alt+K kill switch
   work, so I know I can stop you anytime.

Keep instructions short and simple, one step at a time, and never ask
me to share my pairing code with anyone else.
```

---

## What you need (and why)

| Requirement | Why it is needed |
|---|---|
| **Windows 10 or 11 PC** | Muse Connect is a Windows app. It uses Windows features to see the screen, click and type. |
| **Python 3.10 or newer** (free) | The app is written in Python, so your PC needs Python to run it. Download from [python.org](https://www.python.org/downloads/) and tick **"Add python.exe to PATH"** during installation. Nothing else to install — the app uses only built-in Python parts. |
| **Free Tailscale account** | Tailscale creates a private, encrypted connection between your PC and your AI assistant. Without it, your PC would have to be reachable from the open internet, which is unsafe. The free plan is enough. |
| **Internet connection** | Your AI assistant connects to your PC over the internet through Tailscale. Both sides must be online while you use it. |
| **An AI assistant that can connect** (for example Muse) | Muse Connect is the PC side. Your assistant is the other side — it receives your screen and sends clicks and typing back. |
| **About 10 minutes** | First-time setup only. After that, starting is one double-click. |

---

## How it works

```text
Your AI assistant  ──(private Tailscale connection)──►  Muse Connect on your PC
        ▲                                                        │
        └──────────────  screen, clicks, typing  ────────────────┘
                         only while you allow it
```

Your PC is never open to the public internet. The AI can reach it only
through your private Tailscale network, only with the current pairing
code, and only for the permissions you have turned On.

---

## Download

| Way | What you get | What you need |
|---|---|---|
| **Download the `.exe`** (recommended) | One ready-to-run app file from the [latest release](https://github.com/sushilbyte7/muse-connect/releases/latest). Download `MuseConnect.exe` and double-click it. | Nothing — no Python, no install |
| **ZIP from GitHub** | The full app folder. Extract and double-click `desktop/run_agent.bat`. | Python 3.10 or newer |

There is no installer and no paid version. Everything is free and
open source under the [MIT license](LICENSE).

---

## Step 1 — Install Tailscale and make your account

Tailscale makes a private, safe connection between your PC and your AI
assistant, so nobody else on the internet can reach your PC.

1. Go to [tailscale.com/download](https://tailscale.com/download) and
   download Tailscale for Windows.
2. Install it (just click Next through the installer).
3. When it asks you to log in, choose **Sign up** and create a free
   account. You can sign up with your Google, Microsoft or GitHub
   account — no card needed.
4. After login, Tailscale shows **Connected**. Leave it running.

> Your AI assistant also needs to be on the same Tailscale network.
> If your assistant gives you a device approval link or asks you to
> approve a new device, approve it in your Tailscale admin page:
> [login.tailscale.com/admin/machines](https://login.tailscale.com/admin/machines)

## Step 2 — Download Muse Connect

1. Go to the [latest release](https://github.com/sushilbyte7/muse-connect/releases/latest)
   and download **`MuseConnect.exe`** from the Assets list.
2. That is the whole app — one file, nothing to install.

## Step 3 — Start the app

1. Double-click **`MuseConnect.exe`**.
2. If Windows shows a blue "Windows protected your PC" box, click
   **More info**, then **Run anyway**. (This happens because the app is
   not code-signed yet.)
3. The **Muse Connect** dashboard opens. You will see a big
   **pairing code** (6 numbers). Keep this window open.

## Step 4 — Turn on sharing (only when you want help)

In the dashboard:

1. Click **Start Bridge**.
2. If Windows Firewall asks for permission, tick **Private networks**
   only, leave **Public networks** unticked, and click **Allow access**.
3. Turn **Screen Sharing On** if the AI only needs to *see* your screen.
4. Also turn **Screen Control On** if the AI should *click and type*
   for you.
5. Leave **Shell Commands** and **Remote Power** Off unless you fully
   trust your AI assistant — shell commands can run anything on your
   PC, and remote power can shut it down. Turning Remote Power On
   shows a warning first, because most people never need it.

A small floating bar appears while sharing is on, so you always know
the AI can see your screen. Its buttons let you pause or stop sharing
without opening the dashboard.

## Step 5 — Connect your AI assistant

1. In the dashboard, click **Copy connect info**.
2. Give that information to your AI assistant when it asks how to
   connect to your PC. It contains the address and the pairing code.
3. **Never share your pairing code with anyone else.** Anyone with the
   code and network access can control your PC while sharing is On.

That's it — your assistant can now see and use your PC while you watch.

---

## Permissions at a glance

| Permission | Default | What it allows |
|---|---|---|
| File access | On | List, read and write files — only inside the approved folder shown in the dashboard |
| App launch | On | Open apps on your PC |
| Device info | On | Read basic PC details (Windows version, screen size, memory) |
| Shell commands | **Off** | Run commands on your PC. Enable only if you fully trust the AI |
| Screen sharing | **Off** | See your screen (live view and screenshots) |
| Screen control | **Off** | Click, type and use the mouse and keyboard |
| Remote power | **Off** | Shut down the PC or cancel a shutdown. Most people never need this |

Every permission can be turned Off again at any time, and the change
takes effect immediately.

---

## Staying in control

| You want to… | Do this |
|---|---|
| Hide your screen for a moment | Click **Pause Screen Share** (dashboard or floating bar). The AI sees nothing until you click **Resume**. |
| Stop everything right now | Press **`Ctrl+Alt+K`** anywhere in Windows. The app closes completely. |
| Cut the AI off and change the code | Click **Emergency Disconnect**. |
| Finish for the day | Turn **Screen Sharing** and **Screen Control** Off, or close the app. |

The AI cannot pause, resume, or restart sharing by itself. Only you,
sitting at the PC, can do that.

---

## Common problems

**"Python was not found" when I double-click run_agent.bat**
Install Python from [python.org](https://www.python.org/downloads/)
and tick **"Add python.exe to PATH"** during setup, then try again.

**My AI assistant cannot connect**
Check three things: Tailscale says **Connected**, the dashboard says
the bridge is running, and **Screen Sharing** is On. Also make sure
you gave the assistant the *current* pairing code — it changes if you
click Regenerate or Emergency Disconnect.

**The AI can see the screen but cannot click**
Turn **Screen Control** On as well. Sharing alone is view-only.

**Windows asks about the firewall**
Tick **Private networks** only, leave **Public networks** unticked,
and click **Allow access**. Your Tailscale connection is private, so
public access is never needed.

**The pairing code is rejected**
The code may have changed (Regenerate, Emergency Disconnect, or a
fresh start). Copy the connect info again from the dashboard and give
the new code to your assistant through its secure entry page.

**The app does not start with Windows**
Turn **Start with Windows** On in the dashboard if you want it to open
automatically after login. Sharing still stays Off until you turn it
On yourself.

---

## Questions

**Does it listen to my microphone?**
No. There is no voice or microphone feature at all.

**Do I need an API key or a paid account?**
No. You need only Python (free), a free Tailscale account, and an AI
assistant that can connect.

**Can strangers reach my PC?**
No. Your PC is reachable only inside your private Tailscale network,
only with the current pairing code, and only for permissions you
turned On. Keep the pairing code private.

**Does it work on Mac or Linux?**
Not yet. Muse Connect is Windows-only.

**What changed in version 1.1.0?**
A redesigned black-and-grey dashboard, a new app icon, smoother
rounded shapes everywhere, a warning before Remote Power can be
turned On, dark scrollbars — and the voice, microphone and Gemini
chat features were removed to keep the app simple and trustworthy.

---

## For developers

- The desktop agent is a single Python file:
  [`desktop/bridge_agent.py`](desktop/bridge_agent.py) (standard
  library only; Pillow is optional and only improves image encoding
  and shape smoothing when present).
- Fonts are bundled in `desktop/fonts/` (Space Grotesk and Inter,
  with their OFL licences).
- Full tool list, permissions and protocol details:
  [`desktop/README.md`](desktop/README.md)
- An MCP wrapper for AI clients is in [`mcp/`](mcp/README.md).
- Security model and honest limitations: [`SECURITY.md`](SECURITY.md)
- Build a single-file `.exe` with `desktop/build_exe.bat`.

## License

[MIT](LICENSE)
