# Agent contract (read first)

Project: Alloy, a client for personal Telegram and Facebook Messenger accounts, connected directly from the device (Rust core + Tauri 2 + Svelte 5). Architecture: `docs/decisions/0016-on-device-connectors.md` (the Matrix rows in `docs/PLAN.md` are history). Workflow and traceability: `docs/TRACKING.md`.

Architecture facts every change must respect:
- Telegram is an in-process connector on grammers (`crates/alloy-telegram`). Messenger is a separate AGPL-3.0 Go sidecar, `sidecars/alloy-meta`, speaking NDJSON over stdio to `crates/alloy-sidecar`; it is never linked into the Apache-2.0 code.
- The connector contract is `crates/alloy-connector`; the engine (`crates/alloy-engine`) drives it and maps to the store. All data lives in the local SQLite store `crates/alloy-store`; its migrations are append-only and checksummed — never edit an applied migration, add a new one.
- There is no Matrix, no homeserver, no Synapse and no E2EE verification UI. End-to-end encryption, where a network has it, is the network's own.
- `just sidecar` must run before any build of `alloy-app`: tauri-build copies `apps/alloy/src-tauri/binaries/alloy-meta-<triple>` and fails when it is missing (`just sidecar-android` for Android).
- Connector tests: `cargo test -p alloy-connector --features testing`, `cargo test -p alloy-engine --features testing`, `cargo test -p alloy-sidecar --features fake-sidecar`; sidecar: `( cd sidecars/alloy-meta && go vet ./... && go test ./... )`.

1. Work is defined by a GitHub issue: `gh issue view <N>`. Stay inside its **Owned paths**.
2. Do NOT call `scripts/board.sh` or `gh project`/`gh issue` write commands (GitHub GraphQL rate limit; the orchestrator is the single board writer). Read the issue with `gh issue view <N>` only; report findings in your final message.
3. Commit the change set you own as soon as it is done: `git add` the **explicit paths you changed** and `git commit` with `type(scope): summary` plus `Refs #<N>`, then `git push origin main`. Stage explicit paths, not the whole tree — the worktree is shared with sibling agents and their uncommitted work is not yours. NEVER run `git reset`, `git stash`, `git checkout`/`git restore`, `git rebase` or `git rm`, never force-push or rewrite published history, and never delete or revert files you did not create; unexpected files belong to the user or a sibling agent. One commit per issue. If `index.lock` exists, wait and retry — never remove it.
4. Use `CARGO_TARGET_DIR=/tmp/alloy-target` — one shared target dir for the whole team, so cargo's own lock serialises builds instead of every agent rebuilding the same crates. Kill any command running > 5 min and investigate. **Clean up before your final report**: `rm -rf` temp files and anything you started (docker containers/images, dev servers); never leave build output behind (`scripts/clean-artifacts.sh` removes leftovers).
5. **Checks share one machine: run the smallest one that can fail.** No placeholder code or fake tests; if something can't be done, say so with the reason.
   - While editing UI files: `just t src/lib/<file you changed> ...` runs only the tests that depend on them. For an audit, name it: `just t src/lib/tokens-audit.test.ts`. `just types` checks types and translations; run it once, when your change is finished, not after every edit.
   - Rust: fmt/clippy `-D warnings`/tests for your own crate only, through the queue: `scripts/once.sh cargo test -p <crate>`.
   - The full suites (`just gate-ui`, workspace clippy and tests) belong to the orchestrator, once per round. Workers and reviewers do not run them; a reviewer reads the reported result and runs only a test it doubts.
   - Never call `vitest`, `svelte-check` or `cargo test` directly. The recipes run one check at a time and skip one that already passed on the same files, so waiting for the queue is normal.
   - Use the dev server you were given; do not start another. Close every browser you open, and take screenshots only of the screen you changed.
6. Final report: files changed, exact commands and real output, the commit SHA(s), anything incomplete. Each commit carries `Refs #<N>`; a change set that spans your area and someone else's is committed by its author with the other's lines named in the commit body.
7. No iOS work (decision D10). Targets: macOS/Windows/Linux + Android.
8. UI work must follow `docs/decisions/0001-ui-visual-language.md` (no emoji/decorative icons, toggle theme switch, per-user name colors, Telegram-style bubbles).
9. **Tests start from real use, not the happy path.** Before writing the passing case, write the tests for the conditions below that your change can meet, watch them fail or prove they hold, and only then call the work done. A change tested only with tidy input, a live connection and one of everything is not done. A reviewer rejects it.
   - **Connection:** the network drops mid-send, mid-upload, mid-download and mid-sync; a request times out; the connection comes back halfway through; rate limits (`FLOOD_WAIT`, Messenger throttling); the same event arrives twice or out of order; the server answers with an error or a partial result.
   - **Size:** chat, group, pack and file names of 255+ characters, with no spaces, emoji, combining marks, right-to-left text and zero-width characters; messages of 4,096+ characters, a single 10,000-character word, hundreds of lines; empty input; 0-byte and very large files.
   - **Volume and long sessions:** thousands of chats, tens of thousands of messages in one chat, hundreds of sticker packs; rapid repeats (double-click, key held down, tap spam); several accounts; hours of use, scrolling back and forth. Memory and handles must stay bounded across thousands of mount/unmount or open/close cycles.
   - **State:** the app quits or crashes mid-operation (in-flight outbox rows, `.part` files); rows and JSON written by older versions; two operations on the same thing at once; logout or account removal while work is in flight; a full disk or unwritable folder; a cache file evicted under you.
   - **Bad input:** corrupt or truncated media; a file whose extension lies about its type; network payloads missing optional fields.
   - **UI:** a 390 px phone width and a very wide window; long Vietnamese strings; large text; reduced motion; keyboard only; a screen reader name for every control.

   Name the conditions you covered, and the ones that cannot apply, in your final report.
