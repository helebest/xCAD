# xCAD Workspace Guidelines

## 1. Project Overview & Commands

**xCAD** is an enterprise-grade, cross-platform (Windows, macOS, Linux) browser-based 2D/3D CAD viewing, precision measurement, and collaborative review platform.

- **Stack**:
  - Rust Cargo Workspace (`crates/*`): `xcad-core` (shared native + `wasm32-unknown-unknown` core), `xcad-storage`, `xcad-dwg-sandbox`, `xcad-vectorizer`, `xcad-server` (Axum).
  - pnpm Workspace (`packages/*`): `xcad-wasm-worker`, `@xcad/sdk` (zero-framework TypeScript + WebGL2), `@xcad/web` (Vue 3 + TypeScript + Vite).
- **Install Dependencies**: `pnpm install`
- **Build WASM Core**: `pnpm build:wasm` (compiles `xcad-core` to `wasm32-unknown-unknown` and checks `< 256 KiB` bundle size)
- **Run All Verification Tests**: `pnpm verify:test` (runs `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo nextest run --workspace`, `pnpm -r test`, and `pnpm -r typecheck`)
- **Build All Packages**: `pnpm -r build`
- **Run Dev App**: `pnpm dev` (starts `xcad-server` on `http://127.0.0.1:8090` and `@xcad/web` on `http://127.0.0.1:5173`)
- **Triggered Checks**: `pnpm verify:triggers` (`node .verify/triggers.mjs`; for explicitly human-authorized harness/locked-file changes, run `node .verify/triggers.mjs --allow-locked` and include `Locked-files-authorized: <reason>` in the commit message)
- **Gate Self-Tests**: `pnpm test:gates` (`node .verify/test_gates.mjs`)

## 2. Definition of Done (Verification Mandate)

- You are done when `.verify/evidence.md` says `VERDICT: PASS` for this change. Not when it looks done.
- Before you say done, use the `verify` skill (`.agents/skills/verify/SKILL.md`). Every time. Even for "small" changes.
- Never edit tests, `.verify/`, `.agents/hooks.json`, or `.agents/skills/verify/` to make something pass.
- A skipped test is a failed test (`skipped` count must be `0`). Say which one and why.
- If verify fails 3 times, stop and write what blocks you in `.verify/NEEDS-HUMAN.md`.
- Every commit message MUST end with the `Verified-by:` trailer line from `.verify/evidence.md` (or `Verified-by: none - <explicit reason>` when explicitly authorized).

## 3. Branch & Pull Request Policy

- **Never commit directly on `main` and never `git push` directly to `main` (or use `--no-verify`)**. Both Antigravity's `PreToolUse` gate (`.verify/commit_gate.mjs`) and Git's local hooks (`.githooks/` via `core.hooksPath`) enforce this policy.
- Always work on a dedicated topic branch (`feat/*`, `fix/*`, `docs/*`, `chore/*`), push that branch to `origin`, open a Pull Request (`gh pr create`), wait for GitHub Actions CI (`ubuntu-latest`, `macos-latest`, `windows-latest`) to pass, and merge via PR (`gh pr merge`).

## 4. Scoped Engineering Rules (`.agents/rules/`)

Read and follow the matching domain rule files before modifying files in their scope:

- **Always On**: `.agents/rules/clean_room_guides.md` (100% original implementation, `xCAD` namespace, permissive asset/dependency licensing).
- **Rust (`*.rs`, `Cargo.toml`)**: `.agents/rules/rust_guidelines.md` (zero-warning clippy, no production `unwrap`/`expect`, native + `wasm32` compatibility, `XCF1` 8-byte alignment).
- **Frontend & SDK (`*.ts`, `*.tsx`, `*.vue`, `package.json`)**: `.agents/rules/frontend_sdk_guidelines.md` (framework-free `@xcad/sdk`, explicit WebGL2 `dispose()`, `Float64` CPU coordinate math, zero skipped tests).
- **UI Design (`*.vue`, `*.css`, `*.html`, `packages/xcad-web/**`)**: `.agents/rules/ui_design_rules.md` (semantic CSS token whitelist, typography/radius rules, Remix Icons, floating capsule workbench topology).

