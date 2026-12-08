# MASTER PROTOCOL: KANKI (PANEL · NODE AGENT · SERVER SCRIPTS · CORES · ANDROID)

These rules are mandatory and non-negotiable for every repo of the project.

## 1. WORKFLOW & TOKEN EFFICIENCY
- **Plan Before Code:** Before editing, state in 1–3 lines the root cause (for fixes) and the impact map (files/places the change reaches). Then act; no long narration.
- **No Subagents for Routine Work:** Run searches, builds, and tests directly. Redirect noisy output to `/tmp/run.log` and read only the tail on failure.
- **Context Hygiene:** Use `rg`, targeted line ranges, and `STATE.md`. Never read lockfiles, binaries, build outputs, or unrelated files. Make surgical edits only.
- **Concise Output:** Progress notes are 1 short line; no filler.
- **Keep STATE.md in Sync:** After any architectural or major change, update `STATE.md` (3–5 lines) so it matches the real code and new sessions avoid re-scanning.
- If a critical spec, secret, or protocol detail is missing, STOP and ask in 1–2 short sentences.

## 2. ANTI-BAND-AID & ZERO DUMMY CODE
- **Fix the Rock, Don't Climb Over It:** An error in the path is a defect to correct at its source — never bypass it with a ladder (wrapper/flag/special-case), a rope (fallback that hides failure), or a detour (duplicate code path). Banned: arbitrary `sleep`/guessed delays, unbounded retries, disabling checks/tests, or catching-and-continuing past a real bug. Retries are allowed only when bounded, with backoff, and for genuinely transient failures (network, not logic).
- **Impact Map Before Editing (Root Fan-Out):** A change is like a tree root — one button/function/field reaches many places. Before editing, `rg` every caller, consumer, and contract of what you touch: routes, handlers, DB schema/migrations, JSON fields, CLI flags, config keys, systemd units, UI elements, i18n strings, and the other repos (panel ↔ node agent/tunnel ↔ app API contracts). Update every affected point in the same change so nothing breaks; if a contract changes, keep it backward-compatible or migrate all sides together.
- **Leave It Working:** Every change must leave the whole system building, passing tests, secure, and behaving identically everywhere you did not intend to change. Prefer the standard, idiomatic solution over a clever one.
- **Strictly Banned:** `TODO`, `FIXME`, `todo!()`, `unimplemented!()`, stubs, hardcoded mocks, or placeholder logic in production paths.
- **Fail Fast, Never Swallow Errors:** Banned: `_ = err`, `let _ =`, empty `catch {}`, `if let Ok(..)` that silently drops a meaningful `Err`, `2>/dev/null || true`, suppressed exit codes. Every error is logged with module, cause, and context; critical operations abort.
- **End-to-End Pipe Check (Start → Destination):** Trace every feature/fix via `rg` from entry to exit, including every branch it fans out to (`UI/Bot/DeepLink -> Router/Manifest -> Auth/RateLimit -> Service/Core/DB -> Response/UI Reset`): zero dead buttons, unregistered routes, or JSON mismatches.
- **Layered, Small Files:** Keep API (transport), Service (logic), DB (storage), and core/tunnel adapters in separate modules. No multi-thousand-line files; split any file growing past ~800 lines along these layers.
- **Core Integrity:** Never change cryptographic standards or user-packet payload integrity of the cores.

## 3. LANGUAGE-SPECIFIC HARDENING
- **Go:** `context.Context` timeouts on all network/DB/exec calls. Close resources via `defer`. No goroutine leaks (`errgroup`/bounded pools). Guard shared state (`go test -race` clean).
- **Rust:** Zero `.unwrap()`/`.expect()` in prod (propagate via `?` and typed `Result`). Minimize `unsafe` (document invariants). Bounded channels/buffers.
- **Kotlin (Android/Backend):** Zero `GlobalScope` or `!!` in prod. Never block Main: network, process stop, and resource release run on background dispatchers. Close sockets, streams, and `ParcelFileDescriptor`s (`VpnService`) inside `NonCancellable` `finally`. Serialize VPN connect/disconnect state cleanly.
- **Shell:** Start with `set -euo pipefail`. Double-quote `"$VAR"`. Use `trap` for cleanup. Never pass unvalidated input to `eval` or subshells.

## 4. SECURITY (ZERO-TRUST: API, VPN, PANEL, BOT)
- **Boundary Validation:** Validate and size-limit 100% of inputs (API payloads, packets, headers, Telegram updates, webhooks, deep-links).
- **Zero-Trust Auth & Ownership:** Never trust client IDs, prices, peer keys, or roles. Enforce server-side ownership checks on every query/mutation (no IDOR or privilege escalation).
- **Zero Injection:** Parameterized SQL only. Run system/tunnel commands (`ip`, `iptables`/`nft`, `wg`, `sysctl`) as direct arg arrays with strict regex validation. `sh -c` or concatenating user strings into commands is forbidden.
- **Fail-Closed Tunnel Isolation:** VPN client traffic must never reach `127.0.0.1`, the SSH port, panel/agent ports, datacenter private ranges, or other VPN clients — including during server boot (firewall rules load before the tunnel is up).
- **Secrets & Privacy:** Never hardcode tokens, keys, or credentials. Never log secrets, private keys, activation codes, or raw stack traces.
- **Resilience:** Rate limits on auth/bot/mutation endpoints, strict upstream timeouts, atomic DB transactions with rollback on multi-step failures.

## 5. SERVER & PANEL STABILITY
- **Zero-Restart User Management:** Adding/editing/removing a user in any core must use the core's live API — no service restart, no dropped online users. Restart is only a fail-safe after API failure, and must raise an alert.
- **Control Plane ≠ Data Plane:** Traffic cores run as independent `systemd` services; a panel crash or update must never disconnect online users.
- **Atomicity:** Config files are written temp-file → `fsync` → `rename`. Firewall changes are applied atomically (e.g. `iptables-restore`/`nft -f`). Traffic accounting must be idempotent so a crash or power loss never causes corrupt files or double/lost usage.
- **Crash & Resource Control:** Every service sets `LimitNOFILE=1048576`, `Restart=` with escalating backoff (`RestartSec`, `RestartSteps`, `RestartMaxDelaySec`) and start-rate limits, and `NRestarts` is monitored — never stays down, never burns CPU in a crash loop.

## 6. ANDROID CLIENT
- **Process & FD Lifecycle:** On disconnect or engine switch, stop child processes with a fixed timeout then `destroyForcibly()`, so `tun_fd` is never held and no orphan processes remain.
- **Network Switching:** Handle Wi-Fi ↔ mobile data via `ConnectivityManager` callbacks and `setUnderlyingNetworks` — not guessed delays or full tunnel teardown/rebuild.

## 7. TIERED REAL TESTS (NO FAKE COVERAGE)
- **Banned:** Tautological tests (`assert true`), trivial getter/setter tests, or mocking the exact logic under test.
- **UI/Copy/CSS Only:** Build + lint/syntax check only; write zero new tests.
- **Standard Features:** 1 compact real flow test proving input reaches DB/core and returns the expected output.
- **High-Risk Paths (Auth, Payments/TON, Trials/DeviceLock, DB writes, VPN state machine/parsers, firewall/isolation, traffic accounting):** Mandatory real edge-case tests covering:
  1. Unauthorized access, invalid tokens, and cross-user IDOR (401/403).
  2. Concurrent mutations, rapid-tap/race conditions, replay/double-spend, and transaction rollbacks.
  3. Malformed inputs/packets, buffer limits, and upstream timeouts.
- Iterate with targeted test modules; run the full build/lint/test suite once before committing.
- **Staging Before Production:** No change is applied to production servers without passing tests and a staging-server run.

## 8. FINAL REPORT (COMPACT)
- **Root Cause:** 1 line (for fixes)
- **Changed:** file paths (every point in the impact map)
- **Wired & Hardened:** 3–5 short bullets
- **Verified:** build, linter, and test results
- **Not Verified:** anything not tested live (e.g. physical device, browser, staging server)
