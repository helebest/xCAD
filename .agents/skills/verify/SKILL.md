---
name: verify
description: Prove a change works before saying done. Run unit/integration tests, run diff-triggered checks, exercise the real xCAD app, and write .verify/evidence.md. Use before every commit and before saying a task is finished.
---

# Verify

## Run Commands (Cross-Platform: Windows / macOS / Linux)
- **Build WASM + Check**: `pnpm build:wasm`
- **Tests + Lint**: `pnpm verify:test` (runs `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo nextest run --workspace`, `pnpm -r test`, and `pnpm -r typecheck`)
- **Diff Triggers**: `node .verify/triggers.mjs`
- **Real App**: `pnpm dev` (starts `xcad-server` on `http://127.0.0.1:8090` and `@xcad/web` on `http://127.0.0.1:5173`)

## Steps
1. Run `pnpm build:wasm` and `pnpm verify:test`. Copy the exact test summary lines for Rust and Web, including failed and skipped counts (`skipped` MUST be `0`).
2. Run `node .verify/triggers.mjs`. It reads `.verify/checks.json` from the resolved base branch, verifies no locked verification files were tampered with, scans for leaked secrets, and prints every check triggered by your diff. Execute every triggered check.
3. Start the real app (`pnpm dev` or target binary) and test the user flow your change touches like a QA engineer (browser subagent / headless check for UI & WebGL, `curl`/`fetch` for HTTP/WS APIs). Test the happy path plus at least 2 failure/edge cases. Stop background dev servers cleanly after testing.
4. Save screenshots, HTTP responses, or terminal transcripts to `.verify/proof/`.
5. Write `.verify/evidence.md` using the exact format below. Fill every field honestly.

## `.verify/evidence.md` Format
```text
VERDICT: PASS or FAIL
CHANGE: <one-line summary of the change>
TESTS: rust(<passed> passed, <failed> failed, <skipped> skipped); web(<passed> passed, <failed> failed, <skipped> skipped)
TRIGGERED: <check-id>: pass/fail - <one line of concrete proof>; ...
E2E: <what you exercised in the running app, observed behavior, and proof file path in .verify/proof/>
NOT CHECKED: <what could not be verified and why, or "none">
Verified-by: e2e,unit,checks(<n>)
```

Never write `VERDICT: PASS` if any test failed, any test was skipped, or any triggered check failed.
