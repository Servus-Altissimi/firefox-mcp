# Notes for agents

To install the server for someone, follow `SETUP.md`. This file is for changing it.

- `src/server.rs` declares the tools. The work is in `src/browse.rs` (tabs, screenshots,
  logs, dialogs), `src/inspect.rs` (reading a page) and `src/act.rs` (input).
- `src/page.js` runs inside the page. Reach it through `Driver::run`.
- `Bidi` in `src/bidi.rs` is the seam to Firefox. `tests/tools.rs` swaps in a scripted
  fake, so protocol shapes in there have to match what Firefox really sends.
- `src/broker.rs` holds the one session Firefox allows. Nothing else may send
  `session.*` or `browser.close`.
- `src/launch.rs` finds, copies and starts profiles. It must never write to the
  profile it copies from.
- A mouse button that goes down has to come up on every way out, errors included.
- Page text reaches the agent as data. Keep the caps on what a tool returns.
- Every tool needs a test: `registration` checks the list.

Before you are done:

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo test --test live -- --ignored
```

The live tests start their own headless Firefox with a throwaway profile.
