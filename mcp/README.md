# Muse Connect — MCP Server (free, zero dependencies)

This wrapper turns the Muse Connect app/agent into a standard **MCP
(Model Context Protocol)** server, so **Cursor, Claude Desktop**, and other
MCP clients can use the bridge tools directly — live screen frame, tap,
swipe, files, apps, and more. Nothing paid: Python standard library only,
nothing to install.

The `screen_frame` tool returns a fresh frame from live screen sharing
immediately, without the screenshot rate limit. The server instructions tell
the AI to always use `screen_frame` first and `screen_screenshot` only as a
fallback. The rainbow border shows that AI control is active.

Note for ChatGPT: ChatGPT cannot connect to a local MCP server directly;
that needs a public HTTPS relay and usually ChatGPT Plus. This wrapper is
for Cursor/Claude, which connect for free.

## First, prepare the device

1. Open the Muse Connect app/agent and press **Start Bridge**.
2. Turn on the permissions you need: **Screen Control** (rainbow border,
   tap/swipe/click) and **Screen Sharing** (for the live frame). On the
   desktop agent, make sure screen sharing is not **paused** — while paused,
   frame requests return 403 by design.
3. Note the pairing code (press **Regenerate** if an old code was ever
   shared).
4. Device address: the Tailscale `100.x.x.x` IP (works from anywhere on your
   tailnet), or the `192.168.x.x` LAN IP on the same Wi-Fi. With Tailscale
   Serve on the desktop agent, the HTTPS MagicDNS address also works.

## Test the connection first

Install Tailscale on this PC too and sign in with the same account, then:

```
curl.exe http://100.x.x.x:8765/tools -H "X-Bridge-Token: <pairing-code>"
```

In Windows PowerShell, write **`curl.exe`**, not `curl` — PowerShell's
`curl` is a different command and does not accept headers this way. If the
tools list comes back, the connection is ready. A 401 means the pairing
code is wrong; no reply at all means check the bridge/Tailscale.

## Connect in Cursor

Cursor Settings → MCP → Add new MCP server, or in `~/.cursor/mcp.json`:

```json
{
  "mcpServers": {
    "universal-bridge": {
      "command": "python3",
      "args": ["/path/to/muse_connect_mcp.py"],
      "env": {
        "BRIDGE_URL": "http://100.x.x.x:8765",
        "BRIDGE_TOKEN": "<pairing-code>"
      }
    }
  }
}
```

On Windows, use `python` instead of `python3` and your real path, for
example `C:\\Users\\you\\universal-bridge-english\\mcp\\muse_connect_mcp.py`.

## Connect in Claude Desktop

Settings → Developer → Edit Config (`claude_desktop_config.json`): add the
same `mcpServers` block, then restart Claude Desktop.

## Test

In the client, write: *"Use Muse Connect to call device_info and
screen_frame, and tell me what is on the screen."*
The live frame reaches the model as a real image (with its age in `ageMs`),
so it can tap/click in the right place. If `screen_frame` returns 403,
Screen Sharing is OFF (or paused on the desktop agent) — turn it on/resume
it on the device, or the `screen_screenshot` fallback will be used (slower).

## Security

- The pairing code lives only in your client config file, never hard-coded.
- Every permission is controlled on the device: toggle OFF = tool blocked
  (403). Emergency Disconnect stops everything, including the stream.
- Every call is recorded in the device activity log.
- The server instructions include safety rules: never tap/click without
  looking first, no messages/posts/purchases/deletes without permission,
  and stop on banking screens.
