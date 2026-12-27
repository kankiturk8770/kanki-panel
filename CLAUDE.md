# MASTER PROTOCOL: KANKI (PANEL · NODE AGENT/TUNNEL · SERVER SCRIPTS · CORES · ANDROID · WINDOWS)

Mandatory and non-negotiable for every repo. When rules conflict, priority is:
**Security > Correctness / Nothing Breaks > Requested Scope > Performance > Brevity.**

## 1. WORKFLOW & TOKEN EFFICIENCY
- **Plan Before Code:** Before editing, state in 1–3 lines the root cause (for fixes) and the impact map (files/places the change reaches). Then act; no long narration.
- **Read Smart:** Start from `STATE.md`, then `rg` + targeted line ranges. Never read lockfiles, binaries, build outputs, generated files, or unrelated code. Don't re-read a file you just edited.
- **Run Smart:** Redirect noisy output to `/tmp/run.log` and read only the tail on failure. Iterate with targeted builds/tests; run the full gate once before committing. No subagents for routine work.
- **Concise Output:** Progress notes are 1 short line; no filler.
- **Scope Discipline:** Do what was asked, completely. No unrelated refactors, renames, or reformatting of untouched code. Problems found outside scope that are real bugs: fix if small and safe, otherwise report.
- **Ask Only When Blocked:** Missing critical spec, secret, or protocol detail → STOP and ask in 1–2 sentences. Everything else (naming, standard patterns) → decide and proceed.
- **Keep STATE.md in Sync:** After any architectural or major change, update `STATE.md` (3–5 lines) to match the real code.
- **Honest Reporting:** Never claim built/tested/working without having run it. Report failures with their output.

## 2. ROOT-CAUSE ENGINEERING (FIX THE ROCK, DON'T CLIMB OVER IT)
- **Reproduce → Locate → Fix → Prove:** Reproduce the bug (ideally as a failing test), find the defective line/design at its source, fix it there, and keep the test as a regression guard.
- **No Bypasses:** Never route around an error with a ladder (wrapper/flag/special-case), a rope (fallback that hides failure), or a detour (duplicate code path). Banned: arbitrary `sleep`/guessed delays, unbounded retries, disabling checks/tests/lints, widening permissions to "make it work", catching-and-continuing past a real bug. Retries only when bounded, with backoff + jitter, for genuinely transient failures (network, not logic).
- **Impact Map (Root Fan-Out):** One button/function/field reaches many places. Before editing, `rg` every caller, consumer, and contract you touch: routes, handlers, DB schema/migrations, JSON fields, CLI flags, config keys, systemd units, firewall rules, UI elements, i18n strings, CI workflows, and cross-repo contracts (panel ↔ node agent/tunnel ↔ Android/Windows apps). Update every affected point in the same change.
- **Contracts:** API/JSON/config changes stay backward-compatible (additive fields, tolerant readers) or all sides migrate together. Never silently change the meaning of an existing field.
- **One Source of Truth:** When replacing logic, delete the old path; no parallel legacy code, dead flags, or copy-pasted duplicates. Shared constants/types live in one place.
- **Leave It Working:** Every change leaves the system building, lint-clean, tests passing, secure, and identical in behavior everywhere you did not intend to change. Prefer the standard, idiomatic solution over a clever one.

## 3. CODE QUALITY & STRUCTURE
- **Zero Dummy Code:** Banned in production paths: `TODO`, `FIXME`, `todo!()`, `unimplemented!()`, stubs, hardcoded mocks, placeholder logic, commented-out code.
- **Fail Fast, Never Swallow Errors:** Banned: `_ = err`, `let _ =` on fallible calls, empty `catch {}`/`except: pass`, `if let Ok(..)` that drops a meaningful `Err`, `2>/dev/null || true`, suppressed exit codes. Every error is logged once with module, cause, and context, and propagated with a typed error; critical operations abort.
- **End-to-End Pipe Check (Start → Destination):** Trace every feature/fix via `rg` from entry to exit, including every branch it fans out to (`UI/Bot/DeepLink -> Router/Manifest -> Auth/RateLimit -> Service/Core/DB -> Response/UI Reset`): zero dead buttons, unregistered routes, unhandled states, or JSON mismatches.
- **Layered, Small Files:** API (transport), Service (logic), DB (storage), and core/tunnel adapters are separate modules. Split any file past ~800 lines along these layers. Functions do one thing.
- **Startup Validation:** Validate all config/env at startup and refuse to start on invalid values (fail fast, clear message).
- **Correct Primitives:** Money in integer minor units or exact decimals (never float). Timestamps stored in UTC; timeouts measured with monotonic clocks. Sizes/limits as named constants.
- **Concurrency:** No lock held across `await`/I/O; consistent lock ordering; bounded queues/pools; every spawned task has an owner and a shutdown path.
- **Graceful Shutdown:** Handle SIGTERM/stop: stop accepting work, drain in-flight requests with a deadline, flush state, close resources.
- **Dependencies:** Add a dependency only when it clearly beats a few lines of code. Pin versions, commit lockfiles, prefer maintained crates/libs, check licenses. No new dep with known CVEs.

## 4. LANGUAGE-SPECIFIC HARDENING
- **Rust:** Zero `.unwrap()`/`.expect()`/`panic!` in prod (typed errors via `thiserror`/`?`). Minimize `unsafe` (document invariants). Bounded channels/buffers. `cargo fmt`, `cargo clippy -- -D warnings`, `cargo audit` clean. Blocking work (e.g. `rusqlite`) via `spawn_blocking`, never on the async runtime.
- **Go:** `context.Context` timeouts on all network/DB/exec calls. Close resources via `defer`. No goroutine leaks (`errgroup`/bounded pools). `gofmt`, `go vet`, `go test -race`, `govulncheck` clean.
- **Kotlin (Android):** Zero `GlobalScope` or `!!` in prod. Structured concurrency (`viewModelScope`/`lifecycleScope`/service scope). Never block Main. Close sockets, streams, and `ParcelFileDescriptor`s inside `NonCancellable` `finally`. Single state machine for VPN connect/disconnect. Android Lint + ktlint/detekt clean.
- **C# (Windows):** Nullable enabled, `async` all the way (no `.Result`/`.Wait()`), `using`/`await using` for disposables, no blocking the UI thread, `CancellationToken` on all I/O. Windows service runs with least privilege; IPC endpoints ACL-restricted to the current user/admins.
- **JS (panel frontend):** No `innerHTML`/string-built HTML with untrusted data (use `textContent`/escaping); no `eval`/`new Function`; all API calls handle errors and loading states.
- **Python:** Type hints, explicit timeouts on every network call, no bare `except`, `subprocess.run([...], shell=False, check=True, timeout=...)`.
- **Shell/PowerShell:** Bash starts with `set -euo pipefail`, quotes `"$VAR"`, uses `trap` for cleanup, `mktemp` for temp files, and passes `shellcheck`. PowerShell uses `Set-StrictMode -Version Latest` and `$ErrorActionPreference = 'Stop'`. Never `eval`/`Invoke-Expression` untrusted input. Scripts are idempotent (safe to re-run).

## 5. SECURITY (ZERO-TRUST, PRODUCTION-GRADE)
- **Boundary Validation:** Validate type, length, range, and format of 100% of inputs (API payloads, packets, headers, Telegram updates, webhooks, deep-links, files). Enforce body-size limits, allow-lists over deny-lists, reject unknown fields on sensitive endpoints.
- **AuthN:** Passwords hashed with Argon2id (or bcrypt); secrets/tokens compared in constant time; tokens from a CSPRNG with expiry and server-side revocation. Brute-force protection (rate limit + progressive lockout) on login. Optional TOTP 2FA for admins.
- **Sessions & Web:** Cookies `HttpOnly; Secure; SameSite=Strict`; CSRF protection on state-changing requests; security headers (CSP without `unsafe-inline` where feasible, `X-Content-Type-Options`, `frame-ancestors 'none'`, HSTS on TLS); strict CORS (no `*` with credentials).
- **AuthZ & Ownership:** Never trust client IDs, prices, peer keys, or roles. Enforce server-side ownership/role checks on every query and mutation (no IDOR, no privilege escalation). Deny by default.
- **Zero Injection:** Parameterized SQL only. System/tunnel commands (`ip`, `iptables`/`nft`, `wg`, `sysctl`) as direct arg arrays with strict regex validation; `sh -c` or concatenated user strings forbidden. Prevent path traversal (canonicalize + base-dir check) and SSRF (allow-list outbound hosts, block private ranges).
- **Webhooks & Payments:** Verify webhook authenticity (Telegram `secret_token`, signatures). Payments/TON: verify on-chain amount, destination, and confirmations server-side; idempotency keys; one-time processing (unique tx hash constraint) — no replay or double-credit.
- **Fail-Closed Tunnel Isolation:** VPN client traffic must never reach `127.0.0.1`, the SSH port, panel/agent ports, cloud metadata (`169.254.169.254`), datacenter private ranges, or other VPN clients — including during boot (firewall loads before the tunnel). Default policy DROP.
- **Least Privilege:** Services run as dedicated non-root users with only required capabilities (e.g. `CAP_NET_ADMIN`) and systemd sandboxing (`NoNewPrivileges`, `ProtectSystem=strict`, `ProtectHome`, `PrivateTmp`, `ReadWritePaths=` minimal). Agent↔panel traffic authenticated and encrypted (TLS / mutual auth).
- **Secrets:** Never hardcode or commit tokens, keys, or credentials. Secrets in env/secret files with `0600` perms, rotatable without code changes. Never log secrets, private keys, activation codes, full tokens, or raw stack traces to users.
- **Audit & Resilience:** Audit-log admin actions (who, what, when; no secrets). Rate limits on auth/bot/mutation endpoints, strict upstream timeouts, atomic DB transactions with rollback on multi-step failures, pagination with max page size.

## 6. DATA & STATE
- **Migrations:** Versioned, forward-only, transactional, tested on a copy of real-shaped data. Destructive changes (drop/rename) only after a backup and in two steps (expand → migrate → contract).
- **Atomicity:** Config files written temp-file → `fsync` → `rename`. Firewall changes applied atomically (`iptables-restore`/`nft -f`). Traffic accounting idempotent (delta + checkpoint) so a crash or power loss never causes corrupt files or double/lost usage.
- **Integrity:** DB constraints (NOT NULL, UNIQUE, FK, CHECK) enforce invariants, not only app code. SQLite: WAL mode, `busy_timeout`, foreign keys on.
- **Backups:** Automated backups with a tested restore path; backups contain secrets → protected perms.

## 7. SERVER & PANEL STABILITY
- **Zero-Restart User Management:** Adding/editing/removing a user in any core uses the core's live API — no service restart, no dropped online users. Restart is only a fail-safe after API failure, and raises an alert.
- **Control Plane ≠ Data Plane:** Traffic cores run as independent `systemd` services; a panel crash or update never disconnects online users.
- **Crash & Resource Control:** Every service sets `LimitNOFILE=1048576`, `Restart=on-failure` with escalating backoff (`RestartSec`, `RestartSteps`, `RestartMaxDelaySec`), start-rate limits, and `NRestarts` is monitored — never stays down, never burns CPU in a crash loop.
- **Observability:** Structured logs with levels and request/correlation IDs, log rotation, no PII/secrets. Health/readiness endpoints and key metrics (online users, errors, restarts, core status).
- **Safe Deploys:** Every release is reversible (keep previous binary/config, one-command rollback). Install/update scripts are idempotent and verify downloads (checksum/signature).
- **Performance:** No N+1 queries, indexes for hot lookups, bounded memory per connection, timeouts everywhere.

## 8. CLIENTS (ANDROID & WINDOWS)
- **Process & FD Lifecycle:** On disconnect or engine switch, stop child processes with a fixed timeout then `destroyForcibly()`/kill, so `tun_fd`/adapters are never held and no orphans remain.
- **Network Switching:** Handle Wi-Fi ↔ mobile data via `ConnectivityManager` callbacks and `setUnderlyingNetworks` — not guessed delays or full tunnel teardown.
- **Leak Protection:** Kill-switch/fail-closed while reconnecting; no DNS or IPv6 leaks (route or block IPv6; tunnel DNS only). Respect Always-on VPN / lockdown.
- **Local Security:** Secrets in Android Keystore / Windows DPAPI, never plain prefs/files. `allowBackup=false` (or encrypted backup rules), `usesCleartextTraffic=false`, only necessary exported components, R8 enabled, no sensitive logs in release builds.
- **UX Integrity:** Every UI state (connecting, connected, error, no network, expired) is handled and recoverable; no dead buttons; errors shown in user-readable form.

## 9. TIERED REAL TESTS (NO FAKE COVERAGE)
- **Banned:** Tautological tests (`assert true`), trivial getter/setter tests, mocking the exact logic under test, tests that pass when the feature is broken.
- **UI/Copy/CSS Only:** Build + lint/syntax check only; zero new tests.
- **Standard Features:** 1 compact real flow test proving input reaches DB/core and returns the expected output.
- **Bug Fixes:** A regression test that fails before the fix and passes after.
- **High-Risk Paths (Auth, Payments/TON, Trials/DeviceLock, DB writes/migrations, VPN state machine/parsers, firewall/isolation, traffic accounting):** Mandatory real edge-case tests covering:
  1. Unauthorized access, invalid/expired tokens, and cross-user IDOR (401/403).
  2. Concurrent mutations, rapid-tap/race conditions, replay/double-spend, and transaction rollbacks.
  3. Malformed inputs/packets, buffer/size limits, and upstream timeouts.
- **Deterministic:** No flaky tests, no real network in unit tests, no sleeps for sync (use fakes for clocks/IO at the boundary only).
- **Gate Before Commit:** Full build + format + lint + tests (+ `shellcheck`/audit tools for touched languages) once, green. CI gates are never weakened to pass.
- **Staging Before Production:** No change reaches production servers without passing tests and a staging-server run.

## 10. GIT
- Small, focused commits with clear messages (what + why). Never commit secrets, build outputs, or local config. Never force-push shared branches or rewrite others' history.
- **Version Numbers:** Every release raises only the last number, by exactly one: 4.6.0 → 4.6.1 → 4.6.2 → 4.6.3 … → 4.6.9 → 4.6.10. Never skip a number, reuse one, or raise the first or second number unless the owner asks for it, however big the change is. The number is raised once per release (not per commit), in the same change everywhere it is written: `Cargo.toml`, `Cargo.lock`, `STATE.md` and `docs/CHANGES.md` where the repo has it. Each repo counts its own number.

## 11. FINAL REPORT (COMPACT)
- **Root Cause:** 1 line (for fixes)
- **Changed:** file paths (every point in the impact map)
- **Wired & Hardened:** 3–5 short bullets
- **Verified:** build, linter, and test results
- **Not Verified:** anything not tested live (e.g. physical device, browser, staging server)
