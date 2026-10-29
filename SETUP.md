# Setup: firefox-mcp

Set this up for me. This is a Rust MCP server that drives a real Firefox. Do the
following from the directory this file is in.

## 1. Prerequisites

- Linux.
- Rust 1.88 or newer (`cargo`). If missing, install from https://rustup.rs
  (`curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh`).
- Firefox, with `firefox` on `PATH`.

## 2. Build and install the binary

```sh
cargo install --path .
```

This puts `firefox-mcp` in `~/.cargo/bin`.

## 3. Ask which browser to drive

- A separate Firefox with its own empty profile. This is the default and needs no
  settings.
- A copy of one of my profiles, so that you have my logins. Set `FIREFOX_MCP_PROFILE`
  to its name in `about:profiles`.
- My everyday browser. I then have to start it with
  `firefox --remote-debugging-port 9222`.

## 4. Register it

Add a stdio server to the config of the MCP client I use, with the variables from
step 3 if there are any:

```json
"firefox": {
  "command": "firefox-mcp",
  "env": { "FIREFOX_MCP_PROFILE": "NAME" }
}
```

Leave `env` out for the default. Use the full path (`~/.cargo/bin/firefox-mcp`, written
out) if the client cannot find the bare name. Add `"FIREFOX_MCP_HEADLESS": "1"` if I do
not want to see a window.

## 5. Verify

Restart the client and call the `status` tool. It should report the Firefox it
connected to. The first call can take a few seconds, because it starts the browser.
