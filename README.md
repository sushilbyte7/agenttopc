# Muse Connect

**Let an AI agent see and control your own Windows PC — only with your permission.**

Muse Connect is a small Windows app. When you start it and turn on
sharing, your AI assistant (for example Muse) can see your screen,
click, type, open apps and work on your PC for you — like a person
sitting at your computer. You stay in control the whole time:

- **Pause Screen Share** — one click and the AI cannot see your screen.
- **Kill switch: `Ctrl+Alt+Shift+K`** — press it anywhere and the app
  closes completely. Nothing keeps running in the background.
- **Permission toggles** — screen sharing, screen control, files,
  shell commands and remote power are separate switches. Dangerous
  ones are OFF by default.
- **Emergency Disconnect** — stops everything and changes the pairing
  code instantly.

No coding knowledge is needed. Follow the steps below exactly and you
will be set up in about 10 minutes.

---

## New here? Copy-paste this prompt to your AI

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
3. Guide me to download Muse Connect (green Code button, Download
   ZIP), extract it, and start desktop/run_agent.bat.
4. Tell me to click Start Bridge in the dashboard and tick Screen
   Sharing and Screen Control only when I am ready.
5. Then ask me for the connect info (dashboard button: Copy connect
   info). I will give you the pairing code through your secure entry
   page, never in plain chat.
6. If you need to join my Tailscale network, send me the device
   approval link and wait while I approve it.
7. After connecting, test it: tell me what you see on my screen and
   confirm the Pause button and the Ctrl+Alt+Shift+K kill switch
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

You do **not** need: a credit card, a paid account, coding knowledge,
or any extra software beyond Python and Tailscale.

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

1. On this GitHub page, click the green **Code** button, then
   **Download ZIP**.
2. Right-click the downloaded ZIP and choose **Extract All**.
3. Open the extracted folder, then open the **`desktop`** folder inside it.

## Step 3 — Start the app

1. Double-click **`run_agent.bat`**.
2. If Windows shows a blue "Windows protected your PC" box, click
   **More info**, then **Run anyway**. (This happens because the app is
   not code-signed yet.)
3. The **Muse Connect** dashboard opens. You will see a big
   **pairing code** (6 numbers). Keep this window open.

## Step 4 — Turn on sharing (only when you want help)

In the dashboard:

1. Click **Start Bridge**.
2. Tick **Screen Sharing** if the AI only needs to *see* your screen.
3. Also tick **Screen Control** if the AI should *click and type* for you.
4. Leave **Shell Commands** and **Remote Power** OFF unless you fully
   trust your AI assistant — shell commands can run anything on your PC.

Sharing and control stay OFF until you tick them. Nothing is shared
just because the app is open.

## Step 5 — Connect your AI assistant

1. In the dashboard, click **Copy connect info**.
2. Give that information to your AI assistant when it asks how to
   connect to your PC. It contains the address and the pairing code.
3. **Never share your pairing code with anyone else.** Anyone with the
   code and network access can control your PC while sharing is ON.

That's it — your assistant can now see and use your PC while you watch.

---

## Staying in control

| You want to… | Do this |
|---|---|
| Hide your screen for a moment | Click **Pause Screen Share**. The AI sees nothing until you click **Resume**. |
| Stop everything right now | Press **`Ctrl+Alt+Shift+K`** anywhere in Windows. The app closes completely. |
| Cut the AI off and change the code | Click **EMERGENCY DISCONNECT**. |
| Finish for the day | Untick **Screen Sharing** and **Screen Control**, or close the app. |

The AI cannot pause, resume, or restart sharing by itself. Only you,
sitting at the PC, can do that.

## Common problems

**"Python was not found" when I double-click run_agent.bat**
Install Python from [python.org](https://www.python.org/downloads/)
and tick **"Add python.exe to PATH"** during setup, then try again.

**My AI assistant cannot connect**
Check three things: Tailscale says **Connected**, the dashboard says
**Bridge running**, and **Screen Sharing** is ticked. Also make sure
you gave the assistant the *current* pairing code — it changes if you
click Regenerate or Emergency Disconnect.

**The AI can see the screen but cannot click**
Tick **Screen Control** as well. Sharing alone is view-only.

**Windows asks about the firewall**
Allow access on **private** networks only.

**The app does not start with Windows**
Tick **Start with Windows** in the dashboard if you want it to open
automatically after login. Sharing still stays OFF until you turn it on.

---

## For developers

- The desktop agent is a single Python file:
  [`desktop/bridge_agent.py`](desktop/bridge_agent.py) (standard library only).
- Full tool list, permissions and protocol details:
  [`desktop/README.md`](desktop/README.md)
- An MCP wrapper for AI clients is in [`mcp/`](mcp/README.md).
- Security model and honest limitations: [`SECURITY.md`](SECURITY.md)
- Build a single-file `.exe` with `desktop/build_exe.bat`.

## License

[MIT](LICENSE)
