# MASTER PROTOCOL: GO, RUST, KOTLIN, SHELL & INFRASTRUCTURE

## 1. TOKEN EFFICIENCY & TARGETED WORKFLOW
- **No Subagents for Routine Work:** Run searches, builds, and tests directly. Redirect noisy command output to `/tmp/run.log` and read only the tail on failure.
- **Context Hygiene:** Use `rg`, targeted line ranges, and `STATE.md` (when present). Never read lockfiles, binaries, build outputs, or unchanged files. Make surgical edits only.
- **Concise Output:** Keep any progress notes to 1 short line; no filler or long explanations.
- **Keep Context Fresh:** Update STATE.md in 3–5 lines after major changes so new sessions avoid re-scanning the codebase.

## 2. ZERO DUMMY CODE & END-TO-END WIRING
- **Strictly Banned:** `TODO`, `FIXME`, `todo!()`, `unimplemented!()`, stub functions, hardcoded mocks, or placeholder logic in production paths.
- **No Swallowed Errors:** Ignoring errors (`_ = err`, `let _ =`, empty `catch {}`, suppressed exit codes) is forbidden.
- **End-to-End Pipe Check:** For every feature or fix, trace its exact path via `rg` from entry to exit (`UI/Bot/DeepLink -> Router/Manifest -> Auth/RateLimit -> Core/DB -> Response/UI Reset`) so every valve is connected and zero dead buttons, unregistered routes, or JSON mismatches remain.
- If a critical spec, secret, or protocol detail is missing, STOP and ask in 1–2 short sentences.

## 3. LANGUAGE-SPECIFIC HARDENING
- **Go:** Enforce `context.Context` timeouts on all network/DB/exec calls. Close resources via `defer`. Prevent goroutine leaks (`errgroup`/bounded pools). Guard shared state (`go test -race` clean).
- **Rust:** Zero `.unwrap()` or `.expect()` in prod (propagate via `?` and typed `Result`). Minimize `unsafe` (document invariants). Use bounded channels/buffers.
- **Kotlin (Android/Backend):** Zero `GlobalScope` or `!!` in prod. Close all sockets, streams, and `ParcelFileDescriptor`s (`VpnService`) inside `NonCancellable` `finally`. Never block Main; serialize VPN connect/disconnect state cleanly.
- **Shell:** Start with `set -euo pipefail`. Double-quote `"$VAR"`. Use `trap` for cleanup. Never pass unvalidated input to `eval` or subshells.

## 4. API, VPN, PANEL & BOT SECURITY (ZERO-TRUST)
- **Boundary Validation:** Validate and size-limit 100% of inputs (API payloads, packets, headers, Telegram updates, webhooks, deep-links).
- **Zero-Trust Auth & Ownership:** Never trust client IDs, prices, peer keys, or roles. Enforce server-side ownership checks on every query/mutation (no IDOR or privilege escalation).
- **Zero Injection:** Parameterized SQL only. Execute system/tunnel commands (`ip`, `iptables`, `wg`, `sysctl`) as strict arg arrays—never concatenate user strings into shell commands.
- **Secrets & Privacy:** Never hardcode tokens, keys, or credentials. Never log secrets, private keys, activation codes, or raw stack traces.
- **Resilience:** Enforce rate limits on auth/bot/mutation endpoints, strict upstream timeouts, and atomic DB transactions with rollback on multi-step failures.

## 5. TIERED REAL TESTS (NO FAKE COVERAGE)
- **Banned:** Tautological tests (`assert true`), trivial getter/setter tests, or mocking the exact logic under test.
- **UI/Copy/CSS Only:** Build + lint/syntax check only; write zero new tests.
- **Standard Features:** Write 1 compact real flow test proving input reaches DB/core and returns the expected output.
- **High-Risk Paths (Auth, Payments/TON, Trials/DeviceLock, DB writes, VPN state machine/parsers):** Mandatory real edge-case tests covering:
  1. Unauthorized access, invalid tokens, and cross-user IDOR (401/403).
  2. Concurrent mutations, rapid-tap/race conditions, replay/double-spend, and transaction rollbacks.
  3. Malformed inputs/packets, buffer limits, and upstream timeouts.
- Iterate with targeted test modules; run the full build/lint/test suite once before committing.

## 6. FINAL REPORT (COMPACT)
- **Changed:** file paths
- **Wired & Hardened:** 3–5 short bullets
- **Verified:** build, linter, and test results
- **Not Verified:** anything not tested live (e.g. physical device or browser)
