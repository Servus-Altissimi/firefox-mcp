# firefox-mcp

MCP server for driving a real [Firefox](https://www.firefox.com). It talks to Firefox directly over WebDriver BiDi, so there is no geckodriver and no add-on.

Clicks and key presses are real input, so pages react as they would to you. The agent reads a page as an outline in which every link, button and field has a short name like `e41`, and uses those to act.

There is a sibling for Ladybird: [ladybird-mcp](https://github.com/Servus-Altissimi/ladybird-mcp).

## Install

You need Rust 1.88 or newer, Linux, and `firefox` on your `PATH`.

```sh
cargo install --git https://github.com/Servus-Altissimi/firefox-mcp
claude mcp add --scope user firefox -- ~/.cargo/bin/firefox-mcp
```

To have an agent set it up, point it at [`SETUP.md`](SETUP.md).

## Which browser it drives

1. `FIREFOX_MCP_URL=ws://127.0.0.1:PORT` set: attach to that Firefox, and never start one.
2. No profile set and a Firefox is on port 9222: attach to it. To let an agent use your everyday browser, start it with `firefox --remote-debugging-port 9222`.
3. Otherwise: start its own, with the profile in `FIREFOX_MCP_PROFILE`. It stays open and later runs reuse it.

`FIREFOX_MCP_PROFILE` is a path, or the name of one of your Firefox profiles as shown in `about:profiles`. A named profile is copied to `~/.local/share/firefox-mcp/clones/` and the copy is driven, so the agent has your logins while your own browser stays open. Cookies and saved logins are copied again each time it starts while your browser is closed.

| Variable | Effect |
|---|---|
| `FIREFOX_MCP_URL` | Attach to this Firefox only |
| `FIREFOX_MCP_PROFILE` | Path or profile name, by default `~/.local/share/firefox-mcp/profile` |
| `FIREFOX_MCP_HEADLESS=1` | No window |
| `FIREFOX_MCP_STEALTH=0` | Stop hiding `navigator.webdriver` from pages |

## Tools

| Tool | |
|---|---|
| `status` | Connect and report the browser |
| `tabs` | List, open, close, activate, reload, back, forward |
| `navigate` | Load a URL |
| `snapshot` | Outline of the page with a ref per element |
| `find` | Find elements by css, xpath, role or text |
| `click` | Click a ref or a point |
| `type` | Type into a ref or the focused element |
| `press` | Key chords like `Control+a` |
| `mouse` | Move, down, up, drag, wheel |
| `scroll` | Scroll down until the page stops growing |
| `fill` | Fill a form in one call |
| `upload` | Put files into a file input |
| `screenshot` | Viewport, full page, region or element |
| `read` | Page text or HTML |
| `eval` | Run JavaScript in the page |
| `wait` | Wait for a selector, text or load |
| `logs` | Console and network |
| `dialog` | List, accept or dismiss alert, confirm and prompt |

`click` refuses when something covers the element, and says what it is. In a browser it started itself, sites asking for your location or to send notifications are refused, because that question would block the page.

An agent that drives a browser with your logins can do what you can do on those sites. Give it its own profile unless it needs yours.

## How it works

Firefox allows one WebDriver session, and keeps it when the program that opened it dies, which locks others out until Firefox restarts. So a small broker process holds the session for as long as Firefox runs, and every server connects to that. Restarting a server does not close the browser.

## Development

```sh
cargo test                             # offline
cargo test --test live -- --ignored    # real headless Firefox, with a throwaway profile
```
