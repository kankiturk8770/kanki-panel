# STATE

## 4.2.1 — port 80 for renewals
- `certbot::keep_port80` (start of the agent and the panel, then every 12 h): firewall owner `cert` = `80/tcp` while a file in `/etc/letsencrypt/renewal` answers over HTTP (`renews_on_80`). Owner `acme` is only for the certificates Kanki takes itself (`.units`).

## 4.2.0 — no music, a new account page, one layout for every bot message, gifts in three taps
- Account link: `api::account_link` (`/sub/h/<hash>`) is the only one, for everything: `api::v2_client` (anything that does not ask for `text/html`) gets the subscription, a browser gets `assets/sub/sub.html`. A strict VIP account has none (404; `user_json.link` = ""), only its code. The Kanki app keeps `app-page.html`.
- `sub.html`: tabs link / apps / configs / Amnezia / WireGuard; configs come from `/sub/:code/v2l/:i[/qr]` when tapped (`link_tags`, `v2_list`), never in the markup.
- Bot texts: `fact()` (one line, one thing), `page()` (title, blocks, call); every message is made with them. Colours: `GREEN` / `BLUE` / `RED`, `STYLE_KEYS`, `paint()` = one colour a row; `ux_once` v13 clears the colours stored for the old layout.
- Gifts: `bot/quick.rs` («🎉 هدیه و کمپین»: who → how much → yes) over `campaign::quick` (the same one again within 10 minutes is refused, one `round` at a time).
- Gone: audio, `kanki-fx.js`, the panel-wide join token (a server joins with its own token, `JoinClaim`), bulk plans, `/api/sync`, clean-ups of versions before 4.0, unused CSS and translations. `scripts/*-audit.js` fail when sound, a canvas or a second link comes back.

## 4.1.0 — the port book, tunnels that heal, campaigns, a smaller panel
- `servers/ports.rs`: `book` (every `Hold` of every server), `free(app, what)`, `holder`/`refusal`, `tunnel_fits`; `GET /api/ports`. Used by cores, `tunnelapi/routes.rs` (auto port), `xray/panel.rs`, `subiran.rs`; in the page `pbLoad`/`pbHolder`/`xrFreePort` (`03-xray.js`).
- `tunnelapi`: `strays` (agents whose server is gone), `sweep` (24 h, without tunnels), `health_in` = the panel's servers only.
- Xray: `vless_enc` + `enc_private`/`enc_public` (`mlkem768x25519plus`); encrypted links stay out of the AmneziaVPN backup; `relay_of` compares the target.
- `bot/campaign.rs` (`deal_of` = the one place a purchase's discount is decided, `deliver` once a person through `campaign_gifts`, `round` every minute), code rules in `code_rule`; mini app tab «کمپین». Tests: `campaign_tests.rs`, `miniapp-audit.js`.
- Bot, against cheating: `Wait::Receipt` carries its `Quoted` (plan, price, deal); `orders.proof` = one order a receipt (`RECEIPT_USED`), `proof_look` = the same picture again (only told to the admin); `shop::custom_good` in `plan_on_sale`; `users.gift_gb`/`gift_days` (`txn::gift`, `renew_plan`) and `orders.pct` keep gifts and discounts out of `upgrade::basis`.
- Pages: `#bots` (Settings), logs = `logsPanel` on the dashboard (`#dash/logs`; `#logs`, `#bot`, `#plans` lead there), core pages open on their servers. `N()` no longer changes digits. `panel.css`: `.redline`, `.warnbox`, slim `.ku-stats`, `.kcb` as wide as its words.
- Account files: `WgRoute.awg` → `Amz.[Iran.]<CODE>`; `sections.wg` = a plain WireGuard file exists.
- Needs kanki-tunnel 4.1.0 for the healing part; any 4.x agent works with it.

## 4.0.0 — one place for each thing, nothing by itself
- Installs: panel = no core; `core/setup.rs` `Job` runs the embedded installer in the background (`KANKI_ADD_CORE`, `KANKI_DEPS`, `KANKI_OS_UPGRADE`); `servers::missing_cores` → `SyncReq.install` → `cores::install_missing` (one core at a time, failures shown in `switches.cores.*.setup`). Iran = no cores (`access::IRAN_NO_CORES`).
- Addresses: `agents::main_of` / `cdn_of` / `set_cdn` are the only source (Xray's `XServer.cdn` is a copy filled on load); `tunnelapi::follow_address` re-dials tunnels; `routes::set_via` turns `via` into dial/host/sni.
- Firewall: `core/fw.rs` (rules, `reason`, `due`: idle 10 min → closed) on the server, `agents/firewall.rs` (switch, confirm, `/api/firewall`) in the panel, page `05-firewall.js`. UDP 32768–60999 counts only when a config or an owner names it.
- Core settings: `vpn/corecfg.rs` (keys in `api::SETTING_KEYS`), Hysteria2's go out as `SyncReq.hy2_conf` → `hy2::settle` (restart only on change, rolled back when refused).
- `core/events.rs` = the log (looks every 20 s, 3 bad looks open a fault, `after` = what was done before); texts in `06-logs.js` `EV`. `core/selfup.rs` = previous program kept and taken back. `agents/upkeep.rs` = OS updates, restart, deps.
- Plans: `core/plans.rs` (`GONE` = 3 until the last open purchase is over; `plan_was` on orders keeps what upgrades and lists need). Report bot owns faults and the daily backup (`bot/monitor.rs`).
- Pages: `assets/panel/js` in name order (list in `api.rs`), tokens at the top of `panel.css`. Tests: `live.yml` = `panel-pages.js`, `panel-audit.js`, `miniapp-audit.js`, `cores_live.py` (real cores on a throwaway machine).

## 3.89.0 — the app buys and renews only in the bot (with Android 1.53.0)
- `appapi`: TON orders, quote, order status, toman handover + status and the app-order TON watcher removed (404); catalog `ton_enabled`/`toman_enabled` = false (old apps hide them). `app_orders` rows kept (history, upgrade credit), still swept.
- `POST /api/app/renew {activation_code, device_id?}` → `t.me/<bot>?start=rn_<token>` (22 chars, 30 min, single use, `app_intents` with plan_id 0 + target + trial offer). `take_renew` (UPDATE … RETURNING, one winner under races).
- Bot: `/start rn_<token>` → `renew_intent` (Pending renew/app/offer → that account's plans, every payment method; `rpl` keeps a handed-over target even when not the payer's own; owner unchanged); `/start buy` → `open_shop` (shared with the «buy» button). `pay_intent` gone.

## 3.88.0 — domain change (`src/servers/domain.rs`)
- Panel `POST /api/servers/:id/domain {domain}`: valid name, not local/other node's, one at a time (`Busy`), resolves to the server (`pointing`), then node `/agent/domain` (signed, 300 s), then `apply` (node address/endpoint/insecure=0, TServer domain/addr, `xray::panel::rename_address`).
- `agents/ktupdate.rs`: `run_update_all` fetches the kanki-tunnel release (sha256 checked, cached in DATA_DIR/kt), opens a 15 min window (`kt_until`), installs it on the panel host; agent answers carry `kt` (sha); agents with kanki-tunnel and another sha take it from `/tunnel/kanki-tunnel` (signed), `install` keeps `.prev`, resets shared dirs to 0755, restarts enabled kt units.
- Node `/agent/domain`: `certbot::ensure` first (fail = nothing changed), TLS files 0640, renewal hook `kanki.sh`, `DOMAIN`/`HY2_INSECURE` in kanki.env, Caddy reload, Hysteria try-restart, old cert forgotten, `restart_self`.

## 3.87.2 — server add / join / address fixes
- `xray::panel::runs_on` (Xray on + server listed + role) is the one rule for `cfg_for` and the Xray switch in `cores_state`; `ensure_server` switches Xray on; no inbound or domain is needed any more.
- install.sh `node_ready`: register only after `http://127.0.0.1:$NODE_PORT/agent/info` answers (≤ 60 s); the node's startup cleanups made the first join meet Caddy's 502.
- `nodes_edit`: a changed address/token/insecure is probed (`sync::probe_info` under a one-off `ProbePin`) before it is saved; the answered pin replaces the old ones (`take_probe_pin`).

## 3.87.0
- Released as 3.87.0 (servers only update to a higher version; the 4.0 work had shipped as 3.85.3).
- x25519-dalek 3 (curve25519-dalek 5.1, RUSTSEC-2026-0620 gone); chrono dropped for `util::civil`/`unix_of`; rcgen test-only. `cargo audit` clean.
- install.sh `tune_net`: one /etc/sysctl.d/99-kanki.conf (backlog, UDP buffers, conntrack_max, fq+BBR when the kernel takes them), fails loudly; kanki-tunnel's agent install writes the same.
- 3.87.1: connection limit in `src/vpn/connlimit.rs`: blocked devices in ipsets `kanki-lim-{wg,awg}{4,6}` (hash:ip,port, swapped in atomically), `KANKI-LIMIT` holds one fixed rule per core; ipset comes from install.sh or `sys::apt_ensure` (shared with ufw/certbot). An old per-device chain is replaced on the first round.

## 4.0 P4–P6 — cores, subscriptions, installers (done)
- P4: each core (wg, awg, hy2, xray) is switched per server (`servers::cores_state`, `/api/servers/:id/cores`); the node applies each one on its own (`cores::apply`, a failing core is retried, never blocks the others).
- P5: WireGuard only through a tunnel (`wg_direct_for_app` and the junk-packet direct config removed; `/api/config/.../wireguard` to a server reached straight = 403). `twin_protos` gives no second «(تانل)» entry for a core whose tunnel entry is the main endpoint's host (`api::host_of_endpoint`). Subiran's page diagnoses from the controller (`tunnel_detail.iran_agent/panel_agent/configured`, state «missing»); saving wakes `tunnelapi::refresh_loop` (`tunnelapi::wake`), the only task that changes the relay's tunnel.
- P6: `install.sh` menu 10/11 run kanki-tunnel's installer (controller / agent with join token, `KANKI_TUNNEL_REPO`). Old engine docs, examples and lab scripts deleted; README/INSTALL.md describe kanki-tunnel.

## 4.0 P3b — tunnels live in kanki-tunnel (done)
- `src/tunnel/` deleted. `tunnelapi/` = controller client (`/api/tunnel-api` url/key/pin, key sealed), a 10 s `Snapshot` of tunnels/agents/routes, pure queries (`port_entry_in`, `carried_to_in`, `health_in`), `routes.rs` (`/api/tunnels` list/POST/PUT/DELETE with known fields only, `/api/tunnels/agents/:sid/join|DELETE`). Server "local" = agent "panel".
- `agents/` = panel server registry + node agent (`tunnel-agent` CLI): reports, firewall guard (keeps `/var/lib/kanki-tunnel/fw.json` wants), removals, update-all; no tunnel engine. Old `tun_list` setting dropped at start.
- subiran's hidden tunnel is one controller tunnel (`SubIran.tunnel_id`, `subiran::reconcile_tunnel`). Ports a controller tunnel carries are never moved by the panel (409 on `set_ports`).
- UI: `12-tunnels.js` rewritten for the controller (map, list, one form for link/awg/fwd, agent install commands, controller settings); `15-routes.js` and agent sync/restart buttons removed; mini-app paths reads `tunnelapi::view`.

## 4.0 P3a — Iran Xray removed (done)
- `access::server_refusal`/`server_allows`: Xray never runs on a server with `loc = "iran"` (`IRAN_NO_XRAY`), with or without a VPN node; its VPN cores keep following the role. `xray::panel::cfg_for` returns None there, so the agent removes Xray on its next round.
- `servers::cores_state` takes Xray's `can`/`why` from the same rule (no dead switch); `/api/servers/:key/cores` refuses `xray: true` with 409.

## 4.0 P1 — Kanki DNS removed (done)
- `src/dns/`, `assets/dns/`, `05-dns.js` deleted; SNI parser kept as `core/sni.rs` (subiran); `xray::usage::count_usage` holds the per-user traffic checkpoint.
- Cores: `access::VIP_PROTOS` = PRO_PROTOS = xray, hy2, awg, wg; `api::USER_PROTOS` = wg, awg, hy2, xray; stored `users.tier` is authoritative (`User::service`).
- `db::RETIRED_CORES` += dns (`mig_400_cores` drops `dns_*`, `allow_plain_http_kdns`, `vip_tunnels`); unknown CLI commands (e.g. `dns`) are refused.
- Panel UI, app page and security page carry no DNS core; the WireGuard `dns` resolver setting and Xray's own DNS stay.

## 3.85.3 — firewall guard lockout fixed (done)
- `fw::guard_tick(None, …)` also expires an unconfirmed guard; agent calls it on every round without a panel answer.
- `State.prior` (`Policies` from /etc/default/ufw) restored by `fw::undo` on roll back / off / ufw-off-by-hand; failed undo keeps guard on and retries; `enable` undoes a half turn-on.
- `ssh_ports` (30 s cache, fresh before enable): `sshd -T`, ListenAddress ports, `ssh.socket`/`sshd.socket` Listen; `delete_rule` refuses SSH. `close_all` turns the guard off. Live test `scripts/fw_guard_live.sh` covers both.

## 3.85.2 — connection-path security review (done)
- Node info cleaned (`sync::clean_info`, also in `api::node_info`); `14-servers.js` health list escaped. Nodes get `hy2::code_key(code)`, never the code (`hy2::allowed_name` on `/hy2/auth`).
- `http://` nodes: `node_call` seals body (`sign::seal_body`, header `x-kanki-enc: 1`, signed over the sealed bytes) when info has `seal`; `node_signed` opens it after `sign::verify` and seals the reply.
- `util::limit_key`: IPv6 as /64 in `limit::hit/over` and the login lock. Refused hy2 ACL: `hy2::acl_off` -> info `hy2_acl_off` -> red health item; retry after 6 h.

## 3.85.1 — IPv4-mapped block removed (done)
- `::ffff:0:0/96` out of hy2 `ACL`, xray `PRIVATE_NETS`, hy2t `ACL_PRIVATE`: Go treats it as 0.0.0.0/0 (all IPv4 refused, no client connected). The 3.85.0 ACL is in `OLD_ACLS` and is replaced on sync. ip6tables lists (isolate.rs) keep it (kernel, IPv6 only).

## 3.85.0 — CI green as non-root (done)
- `test_app_env` sets DATA_DIR to its temp dir (tests never touch /var/lib/kanki); certbot `Responder::start` makes the webroot, `on(port)` only serves.
- `fetch_update` (deprecated, clippy -D warnings) replaced by compare_exchange loops (certbot `Busy::take`, monitor test).
- faketcp raw-socket test is `#[ignore]` and run by release.yml under `sudo -E` (cargo runner).

## 3.85.0 — Phase 5 web UI / installer hardening (done)
- Panel JS: every id in an inline handler goes through `jsa()` (now also escapes \r, U+2028/9); pre-escaped `esc()` ids removed; `lsGet`/`lsSet` wrap storage; `endSession()` (timers, SWR, S.me) on logout/login; calm redraw syncs live values of unfocused controls, keeps `<details open>`; probe wait on `S.timer5`; look layer observes `#pg`/`#mbox` only.
- Forms: Xray/DNS add keep a server made in the form (`srvPickMade`, no orphan); DNS toggles kept in `DN.pend`; PUBG log = one `/api/dns/log?q=a|b|…` (`dns::panel::log_terms`); settings numbers checked in UI and `api::setting_value`; tunnel port lists capped (`PORTS_MAX`, `tunPortsOf` for kup/awg).
- Mini app: reload via `data-reload`, channel post sends the previewed `{text,kind}`, renewal locked to the account's tier (`trial` flag in account JSON). Sub pages: tiers basic/pro/vip, unlimited connections, fetch errors shown. install.sh: signature required when `KANKI_UPDATE_PUBKEY` is set, pinned menu download, certbot hooks on restore.

## 3.85.0 — Phase 4 hardening (done)
- Bot: private chats only; deliveries gated by `bot::delivers`/`may_deliver`; renewals stay in the account's tier (`renews_with`, miniapp `buy` 409); TON taken into `pay_tx` only at approval (`decide`, one txn), canonical hex `pay::tx_key`; failed gateway starts `'failed'`; admin inputs bounded (`plan_field`, `parse_discount`, `https_link`); upgrade invoices expire (`upgrade::still_good`/`prune`).
- Monitor/backup: `backup::sealed_archive` (single-flight), daily backup marked only after a send; lost first alerts re-sent; strangers rate-limited. `limit::trim(cap, locked, …)` never frees a locked IP nor wipes the table; counters saturate.
- Panel: `btn_icons` RMW under a lock, emoji picture via `body_capped`; port changes verified and rolled back (`apply_wg`/`apply_hy2`), `/api/node-ports` removed (only `/api/servers/:key/ports`); `bulk` checks ids/action first (`api::check_user_action`) + `spawn_sync`; `self_update` single-flight with capped, status-checked downloads; `endpoint_stale` parallel, IPv6-aware (`api::host_part`), cached 300 s; join probe pins dropped by a guard, expired leftovers forget their pins; `Db::proto_all` one transaction.
- Breaking: `POST /api/app/orders/:id/status` (was GET), mini app admin ask/preview are POST + nonce: kanki-app must follow (app not touched). docs/API.md at 3.85.0.

## 3.85.0 — Phase 3 hardening (done)
- Panel core: CLI parsed before side effects; sealed server tokens; fail-closed pins; `creds::init` -> Result (a stored but unreadable `cred_key` stops the start, never replaced); `Db::stored` (raw row); `util::body_capped` (shared capped reader, hy2 + clientdl); `access` switch RMW under `off_edit()`, damaged JSON never overwritten.
- Servers: edits validated whole before any write (`twin::check`/`check_core`/`valid_host` label rules, `put_opt`); missing node 404; `merge_ports` on a moved machine; own update signature handed out only if it verifies and names a version; direct/exitgeo/traffic loops idle while `migrate::frozen()`; exitgeo never looks up non-public IPs, `split_once("://")`.
- traffic: rx/tx counted independently, saturating; `pick` prefers a source still reporting. sublink: key in a process `OnceLock`, index rebuilt outside the lock with a generation (`Index::install`). clientdl: `app.http`, per-client single-flight, 600 s Cache-Control on the fallback. live: reports copied out before DB reads, `through_tunnel` once per node, cache built unlocked. netq: commands via `sys::run` (15 s), `/etc/sysctl.d` created; no `recv_tos` exists in the panel (nothing to change).

## 3.85.0 — Phase 2 tunnel hardening (done)
- Datagram mask (salamander) is now `salt|masked|HMAC-SHA256[..8]`, checked before unmasking: hq/kcp/dual/game/faketcp need agent ≥ 3.85.0 (`MASK_MAC_FROM`); obfs/faketcp peers KCP never answered are capped (64) and dropped in 10 s.
- Panel: one port rule `clash_with`/`own_clash` over `tunnel_needs` (now incl. hy2 + plain awg) for save/enable/rotate/probe; `servers_edit()`/`tunnels_edit()` locks for every list RMW; strict `host_field`/`path_field`/`port_list`; `GET /api/tunnels` masks `token`; «gone» reports need the removed token; nothing written while `migrate::frozen()`.
- Workers: `tunnel/sys.rs` (arg-array commands with timeouts) used by awg/hy2t/kfwd/kup/faketcp/GRE; awg/hy2/GRE exits isolate private addresses; kup counts by port, prunes state, atomic files; faketcp BPF port filter + held port + atomic seq/ack; link/h2/quic/hq/ws dials and handshakes time-boxed, slots held until `PROVEN_AFTER`.
- Not covered: `core/fw.rs` still builds `sh -c` strings (rules pass `valid_rule`); `kmix_hop_map` dropped from the spec (KANKI MIX is gone).

## 3.85.0 — Phase 1 hardening (done)
- sync.rs: one `db.immediate` transaction per round for peer counters + user traffic (`save_round`); counters clamped/saturating (`peer_delta`); off nodes' last traffic counted; `LIVE_FOR` 75 s; LIVE/sessions/login locks pruned; `Reading` drop guard; `after_limit_lock`; node answers need a success status (`answer_of`).
- wg.rs: KANKI-LIMIT built via `isolate::ensure_chain` + `top_jumps` (no `sh -c`, cached only on success); peers added with batched `addconf` (keys validated, no psk line when empty), removed in batches; `awg_params` reads `[Interface]` only. mtu.rs: `-w`, one apply at a time, done only on success.
- xray/panel.rs: `edit()`/`cfg_lock` and `ibt_lock` for settings RMW; CDN SNI/ALPN/authority; gRPC mode/authority and VMess ALPN in links; SS forced to tcp, UDP `port_busy`; `link_outbound` stricter; outbound secrets masked in `get_all` and restored on save (`unmask`); pinned Xray version only; reserved tags; `check_link_values`. amnezia.rs: one Interface + one Peer, real keys. hy2: `/dump/streams` capped.

## 3.85.0 — KANKI MIX removed everywhere (done; version bumped)
- Gone: `src/vpn/kmix.rs`, `src/vpn/kmix-server/` (Go), `assets/bin/kanki-mix-server`, `assets/panel/js/06-kmix.js`, all `/api/kmix*` routes, sub/SyncReq/SyncResp fields, tunnel profile `kmix`, Game-FEC classify/bulk lane (`netq` game TOS), install menu 4, CI Go step. Entries below that mention it are history.
- `db::RETIRED_CORES` (mtun, kping, kmix) + `retire_cores_once` (`mig_385_cores`); `migrate_phase3` keeps a stored tier when the list has only retired names (untiered old accounts still derive from them: nobody loses a tier); `migrate_access` no longer recomputes stored `basic`/`pro` tiers.
- Node purge: `sync::retire_gaming_core` (from `forget_retired`): unit, binary, /etc/kanki/kmix, NAT `kanki-mix-hop` rules (iptables -w, arg arrays), `fw::close("kmix")`.
- Cores: `servers::PROTOS` = wg, awg, hy2 (3 install ports; install.sh accepts a legacy 4th); `api::USER_PROTOS` = wg, awg, hy2, xray (4.0: dns removed).
