# KANKI-PANEL MASTER RULES (RUST / SHELL / WEB)

## 1. Token Discipline & Silent Execution
- Silent mode: zero narration between tool calls. Respond ONLY after green build/tests (max 8 bullets: Changed, Wired & Hardened, Verified).
- NO subagents for routine grep/builds/tests. Redirect logs: `cmd >/tmp/run.log 2>&1 || tail -n 35 /tmp/run.log`.
- Never read full large files, lockfiles, or unrelated modules. Use `rg` + targeted line ranges and `STATE.md` to locate code. Surgical edits only.
- If a critical spec or secret is missing, stop and ask in 1–2 short lines.

## 2. End-to-End Pipe Rule (Zero Half-Wired Features)
- Whenever adding or modifying a feature, trace ONLY its exact pipe from entry to exit using `rg`:
  `UI/Bot/App -> Router -> Auth/RateLimit Middleware -> Handler -> Core/DB/Migration -> Response/Callback`.
- Verify every valve along that pipe is open: route registered, auth/public allowlist updated, DB schema/migration applied, JSON/form fields match callers (`sub.html`, `miniapp.html`, Android app), and dead callers cleaned up.
- Strictly banned: `TODO`, `FIXME`, `todo!()`, `unimplemented!()`, fake stubs, hardcoded mocks in prod, or swallowed errors (`let _ =`, empty catch).

## 3. Tiered Real Testing (Smart Effort, Zero Fake Coverage)
- **Cosmetic/Copy/CSS only:** Compile + lint + `node --check`. Write ZERO new tests.
- **Standard feature/wiring:** Write 1 compact, real flow test proving input actually reaches DB/core and returns the expected output (no mocking the logic under test).
- **Critical paths (Auth, TON/Payments, Trials/DeviceLock, DB writes, VPN configs/sublinks):** Mandatory real edge-case tests covering 401/403 IDOR, replay/double-spend, race/rollback, and malformed inputs.
- Iterate with targeted tests (`cargo test <mod>`); run full `cargo clippy --all-targets -D warnings && cargo test` ONCE before commit.

## 4. Hardening & Zero-Trust Security
- **Rust:** Zero `.unwrap()`/`.expect()` in prod (use `?`/`Result`); bound channels/buffers; document any `unsafe`.
- **Shell:** `set -euo pipefail`, double-quote `"$VAR"`, `trap` cleanup, zero `eval` on external input.
- **Security:** Validate & size-limit all API/bot/webhook inputs. Never trust client IDs, prices, or roles—enforce server-side ownership. Parameterized SQL only; system commands (`ip`, `iptables`, `wg`, `sysctl`) as strict arg arrays. Never hardcode or log secrets/keys/tokens. Enforce rate limits, upstream timeouts, and atomic DB transactions.
- Keep `STATE.md` updated in 3–5 lines after each milestone so future sessions avoid full codebase scans.
