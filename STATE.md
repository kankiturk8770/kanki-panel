# STATE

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
- `db::RETIRED_CORES` += dns (`mig_400_cores` drops `dns_*`, `allow_plain_http_kdns`, `vip_tunnels`); nodes retire `kanki-dns.service` (`sync::forget_retired`); unknown CLI commands (e.g. `dns`) are refused.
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

## 3.84.1 — the toman status is bound to the device (done; version bumped; with app 1.50.0)
- `POST /api/app/toman-intent` requires `device_id` (400 `invalid_device_id`); `app_intents.dev` = `intent_device_hash` (HMAC with
  the panel's device key, label `kanki-app-intent-v1:`, never the trial's hash). Status moved to `POST /api/app/toman-intent/status
  {token, device_id}` (device id in the body, not the URL): 404 for any other device, a token alone, or a pre-3.84.1 token.

## 3.84.0 — the app reads its toman purchase itself; no «back to the app» link (done; version bumped; with app 1.50.0)
- `GET /api/app/toman-intent/{token}/status` (read-only, rate limit `app_status`): `pending` / `paid` (+ `activation_code`,
  `expires_at`) / `rejected` / `expired`; 404 malformed or unknown. `Pending.intent` → `appapi::intent_order` links the receipt's
  order (`app_intents.oid`, only a used token); `fulfill` → `intent_delivered` saves the delivered account (`app_intents.uid`).
- Removed: `return_link`, `GET /app/return`, its limit and public-path entries, the delivery's «📱 بازگشت به اپلیکیشن» button;
  table `app_returns` dropped. Tests `the_app_reads_its_toman_purchase_by_its_token`,
  `an_app_purchase_goes_straight_to_the_toman_payment_and_the_app_sees_it`.

## 3.83.0 — clean VIP delivery / renewal keyboard (done; version bumped; with app 1.49.0)
- `Bot::delivery` for a VIP account (`shows_code`): body without the device line, keyboard `vip_delivery_kb`: 📋 کپی کد فعال‌سازی اپ ·
  🤖 دانلود اندروید | 💻 دانلود ویندوز (`app_dl_target`: bot file, else `app_link`/`win_link`; missing ones dropped) · 👤 مدیریت اشتراک |
  💬 پشتیبانی; no device chooser / iPhone / account page / video tutorial. An order from the app adds «📱 بازگشت به اپلیکیشن».
  BASIC/PRO delivery unchanged. Test `the_vip_delivery_keyboard_is_short_and_clean`.

## 3.82.3 — the app trial's first-purchase offer (done; version bumped)
- `appapi::device_offer(app, device_id)`: a device with an `app_trials` row (keyed hash) gets `app_offer_pct` (15; 0 = off, ≤ 50) until
  `expires + app_offer_hours` (24) — tied to the device, not the account (finished trials are deleted within 20 s). `POST /api/app/offer
  {device_id}` → `{pct, until, plans:[{id, toman, offer_toman}]}` or `{pct:0}`. Quote / orders / toman-intent take `device_id`;
  `best_discount` = the better of offer and code (never stacked; a code is spent only when used). `app_intents.pct` → `take_intent` →
  bot `pay_intent` `Pending.percent`. Admin: bot › تست رایگان (درصد / مهلت تخفیف اپ). Tests `the_trial_offer_is_the_devices_own_and_priced_here`,
  `an_app_handover_with_the_trial_offer_is_priced_with_it`.

## 3.82.2 — market rates by priority (done; version bumped)
- `pay::read_markets` lists sources in priority order; `pay::agree` takes the FIRST source within 15% of the median of all that
  answered (was: the median). USD/toman (USDT on Iranian markets): Nobitex → Wallex → Exir. TON/USD: CoinGecko → TonAPI → Exir → Wallex.
  Not used: Binance TONUSDT (status BREAK, stale 1.60), OKX/Gate/KuCoin/Bitget/MEXC (no TON pair), Tetherland (no public API doc; not
  reachable from outside Iran). Cache 5 min, last price 2 h, then the admin's `usd_rate` (unchanged). From a non-Iranian host only Exir answers
  for the dollar (Nobitex/Wallex refuse the connection): set `usd_rate`. Live check: `cargo test live_markets -- --ignored --nocapture`.

## 3.82.1 — read-only price quote for the app's step-2 payment screen (done; version bumped)
- `POST /api/app/quote {plan_id | gb,days,users, discount_code?}` (`appapi::quote`, `deny_unknown_fields`, rate limit `app_api`): the
  same pricing as `order_create` (cached `pay::rates`, `discounted`, `ton_nano`) → `amount_toman, discount_pct, usd_amount,
  usd_toman_rate, ton_usd_rate, ton_amount, ton_enabled`. Makes no order, spends no discount use. 404 `unknown_plan`, 400
  `invalid_discount_code`/`invalid_body`, 403 `sales_closed`, 503 `rate_unavailable`. Test `a_quote_prices_like_an_order_and_changes_nothing`.

## 3.82.0 — three strict, independent tiers; old accounts untouched until their renewal (done; version bumped)
- `users.strict` (`db::migrate_strict`): existing rows 0 (keep protocols + 3.81 presentation), new rows 1 (column default). Renewal (`bot::service_tx`), upgrade (`upgrade::fulfil`, `txn::upgrade_tier`) and a panel tier change set strict=1 + `Tier::strict_protocols()` (basic xray,hy2 · pro awg,wg · vip all; `service_protocols("pro")` = awg/wg). Every surface reads `User::shows_v2/shows_wg/shows_code`; panel form keeps `TIER_WIDE` for a legacy account on its own tier.
- Names: `Tier::label/badge` = V2Ray · آمنزیا و وایرگارد · Kanki VPN (keys unchanged). Bot: `SERVICES` buttons + exact heads, `tier_head` appends `📍 لوکیشن‌ها` from `api::tier_locations` (enabled, serves users, tagged, role runs a tier core, not IR); `tier_label`; tier-scoped `keys_text`/`copy_rows`/`app_dl_rows`; «تست رایگان» (also old `trial:k`/`trial:v`) = ONE two-service trial account (`User::combo_trial`: notes trial, V2Ray + awg/wg, servers of basic or pro, page/delivery show both; a purchase over it takes the bought tier's strict list), 500 MB / 2 h (`bot_ux_v12` moves a saved 300/1024 MB, 3/24 h). The VIP trial is the app's only (`app_trial_mb/hours` 2048/48, sent in `/api/app/catalog` `trial.quota_mb/hours`). Plan names cleaned once (`plan_names_v382`, `db::clean_plan_name`).
- Pages: `web_data` sends only the tier's sections (+ `win`); sub.html: basic V2Ray·دانلودها, pro Amnezia·WireGuard·دانلودها (no hero link), vip bar + `#kdl` Android/Windows, no panel. Mini app: `show`/`strict`/`page`/`win` in account JSON, tier-scoped `.k-qa`, `shop.locs` flags in `.k-strip`. Tests: `the_three_strict_tiers_deliver_only_their_own`, `the_strict_column_keeps_old_accounts…`, `my_subscription_cards_get_only_their_tier`.

## 3.81.0 — compact layout pass: sub.html tabs + VIP bar, mini-app store rows, bot invoice bidi, music muted by default (done; version bumped)
- sub.html: hero kept; VIP-only `#kbar` (60 px: shield, «اپلیکیشن Kanki VPN», «کپی کد» → clipboard + «✓ کپی شد», APK icon) — the key is never a text node; ONE `.card.tp` with `#tbar` tabs (basic: V2Ray · دانلودها; pro/vip: + Amnezia · WireGuard), panes `#p-v2/#p-am/#p-wg/#p-dl`.
- Mini app: nav = sub · shop · ord · app (one row, 42 px; «سرورها» opens from the `.k-guide[data-tab=srv]` link and lights «اشتراک من»), tier bar `.seg.tsw` 40 px, `.k-strip` (≤ 58 px), sub-tabs `all` | `*custom*`, plan rows `.k-prow` (68 px); cards ≤ 125 px with `.k-qa.key` «کپی کد» (VIP), facts moved to the servers tab. kanki-fx.js: `kk_snd` must be '1' to play (muted by default).
- Bot: `plan_head` / `tier_label` build the invoice head from the plan's numbers (show_plan, upgrade invoice, app card intent); `pay_ton` = «💎 پرداخت TON» (`bot_ux_v10` clears a saved long label); VIP tier head platforms on 3 lines. Test `the_invoice_head_reads_right_to_left_and_the_ton_button_fits`. Audits: `node scripts/panel-audit.js`, `node scripts/miniapp-audit.js`.

## 3.80.0 — static K emblem, tier crowns, no balls / no core jargon, /dl/* client downloads, sub.html dashboard (done; version bumped)
- Media: `/assets/kanki-logo.webp` (256 px, 14 KB, `api::media`, week immutable); the MP4 loop and its poster are gone (files, routes, pages). kanki-fx.js unchanged (its `video.kfx-logo` path is now a no-op).
- `/dl/{v2rayn-win,v2rayng-apk,amnezia-win,amnezia-apk}` (`subscription/clientdl.rs`): 302 to the latest official GitHub release asset (`pick`, github.com/<repo>/releases/download only), cached 6 h, 5 s timeout, fixed fallback kept 10 min; on the sub domain's Caddy `@pub` and the Iran relay `PUBLIC` (exact paths); rate limit `dl`.
- `GET /sub/:code/v2all`: every V2Ray URI of the account, plain newline list (tier / server tags via `user_nodes`). `web_data`: v2 `{fa, n}` (no xray/hy2 counts), wg `fa`, VIP `code` + `apk` (`kanki_apk`).
- Crowns `crown(k)` (Silver V2Ray / Orange PRO / jeweled Gold VIP, gradients `#kcg-*`) in panel (`01-vpn-and-user-form.js`), mini app and sub.html. Panel user card = one row (online dot, name, crown, 7 px state dot `.uc-sd g|y|r`; no pills).
- Bot: `SERVICES` / `BUY_HEAD` ▫️ V2Ray · 🔸 PRO · 👑 VIP, no core names (`bot_ux_v9` clears a saved `txt_cats`). Mini app: «اشتراک من» compact cards (`svcCard`, `.k-qa`, details fold when 2+), one `.k-guide` link, shop chips, guide via /dl + stores. Audits: `node scripts/panel-audit.js`, `node scripts/miniapp-audit.js`.

## 3.79.0 — Cyber-Glass + audio-reactive mini app / sub page, compact panel users, V2Ray-first storefront (done; version bumped)
- Media in the binary (`api::media`: one byte range → 206, bad → 416, week-long immutable cache): `/assets/kanki-logo.mp4` (ADMIN pill removed, 320 px 24 fps, 119 KB), `/assets/kanki-logo-poster.webp`, `/assets/kanki-ambient.mp3` (Sweet.mp3 1:11–2:08, 1.5 s loop crossfade, −16 LUFS, 64 kbps), `/assets/kanki-fx.js` (music 0.30 / 400 ms fades / `kk_snd`, analyser → `--beat`, 28 motes, emblem pause). CSP: `miniapp::MINIAPP_CSP`, `api::SUB_CSP` (media-src / img-src 'self').
- Mini app: `KANKI VPN`, video emblem, synth engine replaced by kanki-fx; cards without guide/downloads, ONE `.k-shared` block from `entAll()` (union of tiers); shop order `TORDER` basic,pro,vip (🔵 #38BDF8 / 🟣 #A855F7 / 🟡 #F5B73B) with `pl` platform line, `fxTint()` colours page. sub.html: emblem, speaker, tier badge, «N روز», QR frame.
- Bot: `SERVICES` / `BUY_HEAD` V2Ray → PRO → VIP; top menu = 3 tiers + «🛍️ فروشگاه مینی‌اپ» + back (custom plan only inside a tier, locked to it; `shop_pair(renew, svc)` for a single tier).
- Panel: `#ust` one-line pills (CSS dots), cards name row + `.uc-h2` badge row (`TIER_SHORT`), sheet `.us-h1/.us-h2`, devices 1 + «+N دستگاه دیگر», edit form opaque head, cores chips (`#uf_cores`, «سایر هسته‌ها (+N)»), servers summary (`#uf_ssum`, «تغییر سرورها»).
- Tests: `api::media_tests` (ranges, budgets, faststart, CSP, no KANKI PING), bot `buy_shows_the_three_tiers_v2ray_first…`; audits `node scripts/panel-audit.js`, `node scripts/miniapp-audit.js` (SHOTS=dir for screenshots).

## 3.78.0 — three nested tiers (BASIC / PRO / VIP), server tier tags, panel overhaul, trade-in upgrades (done; version bumped)
- Tiers (`access::Tier` = basic < pro < vip; old names v2ray / gaming / game / combo still parse): basic = xray,hy2;
  pro = + awg,wg; vip = + kmix,dns + Kanki app code. Migration (`db::migrate_tiers`, `migrate_phase3`): plans
  v2ray→basic, game→pro, accounts = max(old tier, tier of their cores) (old gaming with KANKI MIX → vip), `nodes.allowed_tiers`
  (default all). `User::on` = explicit node list, else accept_all && node tagged for the tier → every builder follows.
  BASIC: no AmneziaVPN backup (`amnezia_configs` empty, sub.html `sections`), no WG files; app code / Kanki app VIP only.
- Shop: 12 curated plans (`shop::CURATED`, flag `plans_curated_v3`); pricing keys basic/pro/vip (+ per-tier `mult`, old
  keys read field by field); custom plans tier-aware; `/api/app/catalog` + app orders VIP only (`appapi::plan_for`).
- Upgrade engine `src/bot/upgrade.rs`: credit = floor5000(base × min(time, data ratio) × `upgrade_credit_pct`%), 0 under 3
  days / 10 %, cap floor5000(50 % target); hidden plan `upgrade:<uid>:<plan>`; `fulfil` resets expiry/quota/used in the
  order's transaction. Bot `upg:` (menu) → `upq:<uid>:<plan>` (invoice) ; mini app `POST /tg/api/upgrade {uid,plan}`
  (any price field → 400). Legacy `upgrade:<uid>` rows still deliver in place.
- Panel: Users tabs 🟢/👥/🟠 one 3-col row, tier badges, compact Edit/New user (`ufForm`, `ufServices`), Plans page
  (`#plans`, also `#trials` now routed), Settings › «Shop & upgrades», server tier chips (`POST /api/servers/:id/tiers`).
- Audits: `node scripts/panel-audit.js` (360/430/1280: users, edit/new user, plans, sub.html by tier) and
  `node scripts/miniapp-audit.js` (360–1280: tier tabs, upgrade view, prices = shop.rs).

## 3.77.7 — a Tonkeeper order shows the rates it was priced at (done; `main`; version bumped so servers update)
- `POST /api/app/orders` also returns `amount_toman` (int), `usd_amount` (2 dp), `usd_toman_rate` (int toman / USD),
  `ton_usd_rate` (3 dp USD / TON), all from the same cached `pay::rates` used for `ton_nano` (no extra market call; a
  client rate field is refused by `deny_unknown_fields`). `GET …/status` unchanged and read-only (no rate fields).
- Test: `an_order_is_paid_once_by_one_transaction_and_the_status_is_read_only` (even and uneven rates, nanoTON agreement).

## 3.77.2 — no abandoned orders, a deleted server is forgotten, restart noise is not an error (done; `main`)
- Dashboard «open orders» counts only orders that need the admin (`status='pending'`: a receipt, a short or late payment).
  `appapi::sweep` (every 20 s in `appapi::run`) deletes purchases nobody paid after `UNPAID_TTL` (6 h): bot orders still
  `waiting`, app TON orders still `pending`; expired toman tokens and return links. Receipts and delivered orders stay.
- A deleted server that does not answer: asked quietly (`sync::remote_call_quiet`) every minute for 15 minutes
  (`LEFTOVER_TTL`, was 72 h with an error line every 30 minutes), one log line when it is deleted, then forgotten.
- `/api/logs`: Caddy's «connection refused» to the panel's own port and «aborting with incomplete response» within
  −15…+60 s of a kanki-panel stop / start are marked `restart` and lowered to info (`admin::mark_restart_noise`); the
  dashboard and the live log do not count them as errors. A refusal far from a restart stays an error.
- Tests: `unpaid_purchases_go_by_themselves_and_receipts_stay`, `refusals_while_the_panel_restarts_are_not_errors_but_others_are`.

## 3.77.1 — the Kanki app's store reaches the panel through the subscription domain and the Iran relay (done; `main`)
- Root cause of «پنل خطا داد» in the app's store (1.46.0): the app talks to its subscription host, and that host's Caddy
  site forwarded only `/sub/* /api/config/* /assets/* /tg/*`, so every `/api/app/*` call got Caddy's 404. Now the site also
  forwards `/api/app/* /app/return` (`subdomain::block`; `ensure_on_start` rewrites the Caddyfile on the next start).
- Iran relay (`subiran`): `PUBLIC` has `/api/app/` and `/app/return`; `proxy_head` passes POST only under `/api/app/`, with
  one `Content-Length` of at most 4 KB (no chunked body), and `relay` forwards exactly that body. GET / HEAD as before.
- Tests: `the_relay_passes_an_app_post_with_its_body` (split body forwarded byte for byte, 409 passed back, a missing body
  gets 400 without reaching the panel), `head_is_rewritten_for_the_panel` (POST rules).

## 3.77.0 — One Users list (Online first) with trials apart, a clean sub page, readable WireGuard names, one all-in-one catalog, the Kanki app's API (done; `main`)
Kept as they were: payment verification and settlement, `Db::immediate` transactions, auth, rate limits, callback
checks, the mini app's POST + one-time nonce + `X-Tg-Init`. No rial gateway or checkout URL was added.

Panel
- «کاربران»: one list of every core's users (the Xray page's separate «Xray users» tab is gone; a user's full Xray client
  configs open from the user's configs sheet). Tabs `آنلاین` · `آفلاین` · `منقضی شده` · `همه`, opening on `آنلاین`.
- Trials apart: `/api/users` and `/api/overview` (users, active, online, expired …) never count a free trial (notes
  `trial`); `/api/overview` has `trials`. New page «کاربران تست» (`#trials`): `GET /api/trials` (source bot / app /
  panel, the device hash's first 12 characters, MB used / quota, seconds left, online), `DELETE /api/trials/:id` (409 for
  a customer's account). Finished trials go by themselves (bot loop, `clean_db`, and now `appapi::run` every 20 s).

Subscription
- Browsers get the new `assets/sub/sub.html` (dark emerald, `KANKI VPN`, English digits): a summary card (status, GB
  left, expiry, users, one «کپی لینک اشتراک», one QR modal) and three folds, one open at a time: V2Ray (Xray · Hysteria2)
  by exit country with one «کپی» per country (`GET /sub/:code/v2c/:i`, the links never in the page), the AmneziaVPN
  backup (`GET /sub/:code/amnezia/:platform`, platform from the browser) with Direct / Tunnel counts, WireGuard / AWG
  files each with flag, route badge (`مستقیم` / `🇮🇷→🇩🇪 تانل`) and «دانلود» · «کپی» · «QR». No KANKI MIX, no Kanki DNS,
  no data dump (the data block is a short summary), no address.
- The Kanki app's sealed page is unchanged (`assets/sub/app-page.html`, the old template: the app reads it).
- `/sub/:code/json` without the app's seal: no KANKI MIX, no Kanki DNS, no secret link (`web_only` + no `dns`).
- One link: `/sub/h/<hash>` gives a V2Ray client (v2rayNG, V2Box, Hiddify, Streisand, NekoBox …) the V2Ray subscription
  with `subscription-userinfo`, a browser the page. `GET /sub/:code/qr`: the QR of that link.
- WireGuard / AWG file names: `Sweden.conf`, `Iran.Germany.conf`, `Iran.NL.conf`, `UK.conf`; a second config of a
  route `Iran.DE2.conf`; an unknown exit `Server.conf` (never a server name or address); every stem
  `^[a-zA-Z0-9_.-]{1,15}$` (`api::wg_names`).
- AmneziaVPN backup names: `🇩🇪 AWG`, `🇮🇷→🇩🇪 AWG`, `🇸🇪 WG`, `🇮🇷→🇩🇪 Xray` (a repeat gets « 2»).

Bot and mini app
- Brand default `کانکی وی‌پی‌ان` (setting `brand_name` still wins; «Kanki VPN» counts as unset).
- Catalog: `CURATED` is four `vip` plans (20 GB·1 125k, 50 GB·1 185k 🔥, 50 GB·2 230k, 100 GB·2 320k ⭐), loaded once more
  by `curated_once` (flag `plans_curated_v2`). A custom plan is always `vip` (`shop::custom_plan`).
- «🛒 خرید اشتراک» with one service on sale opens straight on its plans (`UNIFIED_HEAD`), then «🎛️ ساخت پلن دلخواه»,
  «🛍️ فروشگاه مینی‌اپ», «↩️ بازگشت» (home); the service menu only while older plans of several services are on sale.
  The mini app shows no service switch with one service.
- Kept values (`Db::memo`: plans, price list, brand, the stored rates): `db::MEMO_TTL` = 30 s, dropped by any write.
- `/start pay_<token>` (from the app): the token is taken once, the plan's price is this panel's, the chat opens on
  the toman card payment (plan, amount, card, receipt); the order has `orders.src = 'app'`; on approval the delivery
  adds «📲 بازگشت به اپلیکیشن» → `https://<DOMAIN>/app/return?t=<one-time token>` → `kankivpn://activated?code=…`.

The Kanki app's API (`src/bot/appapi.rs`, rate-limited per address, 4 KB bodies, strict fields, `no-store`)
- `GET /api/app/catalog`: brand, `bot_username`, `ton_enabled`, `toman_enabled`, the four plans, the custom price
  list, `apk_url` (`app_link`, else `t.me/<bot>?start=app`), the trial's size.
- `POST /api/app/trial {device_id}`: 16–256 of `[a-z0-9-_.:]` after trim / lower case; HMAC-SHA256(panel key
  `app_device_key`, id) in `app_trials.device_hash` (UNIQUE), claimed in the same transaction as the account; 409
  `already_claimed` after (also after the trial is deleted); 5 an hour an address.
- `POST /api/app/orders` (TON only): `activation_code` or `new_account: true`, `plan_id` or `gb`/`days`/`users`,
  `discount_code`; priced here; `{order_id, ton_amount, ton_nano, wallet_address, memo (KANKI-APP-…), tonkeeper_uri}`.
- `GET /api/app/orders/{id}/status`: read only (pending / paid / expired; the activation code once paid).
- `POST /api/app/toman-intent`: a 22-character single-use token (30 min) → `bot_deep_link`; no code or price in it.
- Settlement (`appapi::run`, every 20 s): only `pay::incoming` transactions (finalized, not bounced, nothing sent
  back), into the order's own wallet, ≥ its nanoTON, exactly its memo, within its 2 hours, a hash never used
  (`pay_tx`, shared with the bot, and UNIQUE `app_orders.tx_hash`); `pending → paid`, the discount use and the
  account (new, or the code's own renewed, a trial promoted) in one `BEGIN IMMEDIATE` transaction.

Tests added: `appapi::tests::*` (one trial per device and 409, input and rate limit, eight claims at once make one,
catalog, toman intent single use with no secret in the link, matching payment only (underpaid, wrong memo, wallet, late,
early), bounced / unfinished never count, one transaction pays one order (replay, forged memo, the bot's ledger,
UNIQUE), renewal and trial promotion, the return link once), `flow_tests::{an_app_purchase_goes_straight_to_the_toman_
payment_and_back_to_the_app, buy_opens_straight_on_the_four_all_in_one_plans}`, `conf_name_tests::*`,
`amnezia_name_tests::*`, `account_page_tests::{the_account_page_leaks_no_secret_and_cannot_be_broken_out_of,
the_browser_page_never_shows_app_only_protocols, the_one_link_serves_v2ray_clients_and_browsers}`,
`users_page_tests::*`; the shop / catalog tests follow the four-plan catalog. `scripts/miniapp-audit.js` uses it too.

## 3.76.0 — Mini app from the owner's Android screenshots: switch pills on their tabs, music at once, tidy folds, clients per service (done; `main`)
- Switches («30 روزه / پلن دلخواه», services, devices): a legacy `.seg{grid-template-columns:repeat(3,1fr)}` made a
  two-tab switch three columns wide, and a legacy `.seg button.on` drew a second glowing box; now exactly `--n` equal
  columns, the pill uses the switch's own colour (`--c`), the «on» tab draws nothing of its own, height 34 px (services
  48 px). The audit asserts every pill lies on its tab, equal tab widths and no second box (it fails 18 times on 3.75).
- Music: 3.75's OfflineAudioContext (≈ 1,000 nodes) took seconds on Android, so the music came late. The same loop is
  now plain samples made by `kkSynth` (sine table, linear envelopes ≥ 20 ms / ≥ 140 ms, low-pass 1800 Hz, chorus, echo,
  tail fold with a 180 ms equal-power fade, 0.72 peak) in a Web Worker at 32 kHz the moment the page opens (≈ 0.4 s on a
  laptop; on the page's thread only without Worker), so the first tap plays at once: one looping buffer source → one
  gain (0.55, 0.5 s fade-in), unchanged stop on every exit. Measured: peak 0.72, seam 0.005, no clipping.
- Folds: opening one part of a card closes the others beside it (quick guide ⇄ apps; one app card a device).
- Download rows: their class was `.in`, the old input style (`direction:ltr`, a border): renamed `.inl`, right to left.
- Shop: under each service, its clients small with dashes — V2Ray `v2rayNG – V2Box – v2rayN`, WireGuard / Amnezia
  `AmneziaVPN – WireGuard – AmneziaWG`, VIP `Kanki VPN – v2rayNG – V2Box – AmneziaVPN – WireGuard` (the Kanki app only
  with VIP); the WireGuard / Amnezia copy no longer names the Kanki app.
- Bot: the welcome's and the name prompt's bullets are small red ♦️ (was ▫️).
- Audit: music ready before the first tap and playing within 600 ms of it, one open fold a card, RTL download rows,
  the client lists.

## 3.75.0 — Mini app fixes from the Android video: crackle-free music, sliders the right way round, square guide icons, stacked rows (done; `main`)
Only `assets/bot/miniapp.html` and its audit changed: no bot logic, pricing, schema or request security.

- Music: the live synth (a 50 ms timer spawning oscillators, filters and delays) starved Android's WebView audio
  thread while scrolling and crackled. The 8-bar loop (74 BPM, 25.95 s) is now rendered once in an
  `OfflineAudioContext(2, …, 44100)` at idle (or on the first tap): every note on linear ramps only (≥ 20 ms attack,
  ≥ 140 ms release, never a jump), conservative voice gains, low-pass 1800 Hz, chorus and echo inside the render; the
  1.5 s tail is folded back into the start (its last 180 ms on an equal-power fade), then both channels are scaled to a
  0.72 peak. Playback: `AudioContext({latencyHint:'playback'})`, one looping `AudioBufferSourceNode` → one `GainNode`
  → destination, gain 0.55 with a 0.5 s fade-in, resumed where it was left. Stop on hide / pagehide / beforeunload /
  blur / Telegram deactivated / «بستن»: gain to 0.0001 in 40 ms, source stopped, context suspended (closed on exit).
  Measured: peak 0.72, seam jump 0.003, no full-scale sample. Toggle: an 18 px speaker with waves (steady glow while
  playing), a speaker with a slash when muted.
- Builder: each slider and its min / max labels sit in a `dir="ltr"` block (min left, max right, fill from the left),
  so the thumb is always over the label it means; `.k-builder` has 104 px under it, «تعداد کاربر» clears the fixed bar.
- Guide: the accordion title has its own class (`.acc-t`); the old `.acc-h>span{flex:1}` had stretched the icon badge
  and the «پیشنهادی» tag. The icon is a fixed 38 px square with a 20 px icon. v2rayN step 3: «URL».
- Services / servers: credential rows are two lines — icon, title and subtitle (one line each), then the buttons side
  by side in equal widths; the app download rows stay inline (`row(..., inline)`). Latin names are `<span dir="ltr">`
  (`L()`), the per-server note isolates WireGuard / AmneziaWG before «؛».
- Shop: no blank frame — cards no longer carry `backdrop-filter` (re-rasterising a dozen blurred layers on every
  switch on Android) and the tab change animates position only (never opacity 0). VIP banner: «دسترسی یکپارچه به تمام
  سرویس‌ها (WG · AWG · Xray)، اپلیکیشن کانکی و DNS در یک اشتراک.». Plan cards show the volume once (the header); the
  pills hold days and users.
- Audit (`scripts/miniapp-audit.js`, now also 412×915): the pre-render (length, peak ≤ 0.75, seam, clipping), one
  looping source and no timer, the music icon, a tap at each slider end gives min / max with the labels at those ends,
  «تعداد کاربر» above the bar at the page end, square guide icons on all three platforms, stacked rows with one-line
  titles, and the next frame after «30 روزه» ⇄ «پلن دلخواه» holding the new, fully opaque view.

## 3.74.0 — English digits, bidi-locked bot buttons, a profit-floor pricing engine, instant taps, the Dark Luxury mini app (done; `main`)
Kept as they were: payment verification and settlement, `Db::immediate` transactions, auth, rate limits, callback
checks, the mini app's POST + one-time nonce + `X-Tg-Init`, the admin pricing / plan pages, the three tiers.

Digits and bidi (`bot.rs`)
- Every number in English digits: `fa_digits` now turns Persian / Arabic digits and the Persian decimal sign into
  ASCII, and `en_body` (in `call_res`, before `rtl_body`) does it for every text, caption, alert and button text that
  leaves the bot (an admin's own text too); copy and link values are untouched, no empty `reply_markup` is added.
- Buy menu: `‏🛡️ سرویس ⁦V2Ray⁩ | از 75,000 ت`, `‏⚡ سرویس ⁦WireGuard⁩ و ⁦Amnezia⁩ | از 99,000 ت`,
  `‏👑 سرویس ⁦VIP⁩ (کامل + اپ و ⁦DNS⁩) | از 125,000 ت` (VIP now shows its price), shop, back. Category headers isolate
  `⁦WireGuard / Amnezia⁩`, `⁦WG · AWG · Xray⁩`, `⁦DNS⁩`. Plan buttons start with an RLM: `‏🔥 50 گیگ · 30 روزه · 1 کاربر | 125,000 ت`.
  Default button texts with Latin names (WireGuard, AmneziaWG, Hysteria2, Xray, AmneziaVPN, TON) are isolated.
- Welcome: the structured three-point text; `ux_once` v7 resets the welcome, the buy header and those buttons once.

Pricing (`shop.rs`, the mini app's copy of it)
- months(d) = max(d/30, 0.65) up to 30 days, 1 + 0.85 × (d − 30)/30 beyond; time = base × max(d/30, 0.65) up to a
  month, base + (d/30 − 1) × per month beyond; extra users × per user × months(d) (multi-month plans keep margin).
- Custom = formula × (1 + margin), never under 115 % of any listed plan of the same service it covers (volume, days,
  users ≥), that plan's price stretched by the formula to the custom size; rounded UP to the step.
- Defaults margin 20 %, step 5,000; `pricing_once` (meta `pricing_v374`, from `kanki_plans_once`) moves a saved list
  still at 10 / 15 % and 1,000 to 20 % / 5,000, once; any other admin value stays. `to_json` carries `min_month`,
  `long_month`, `floor_pct` and `floors` (the active listed plans), so the mini app prices the same number.

Speed
- `on_callback`: every tap is answered at once (`tokio::join!` with the handler); only `ALERT_HEADS` (hw, cfg, amp,
  tchk, chk, ren, upg, ap, rj: handlers that may answer with their own alert) wait for the handler.
- `Db::memo` (new `Memo` in `Db`): a value kept ≤ 60 s while the stamp (`total_changes()`, `PRAGMA data_version`) is
  unchanged, so any write (an admin's save, a new custom plan, another process) is seen at once. Used for the bot's
  plans, the price list with its floors, the brand. `busy_timeout` 5 s next to WAL.
- `/tg/` is built once, gzipped, with a SHA-256 ETag and `no-cache` (304 when unchanged). The page paints the dark
  shell and a shimmer on the first frame, fetches `me` and `shop` at once and no longer waits for Telegram's script.

Mini app (`assets/bot/miniapp.html`)
- Header: one 52 px row — the Kanki logo, `KANKI PING` (geometric, tracked, luminous gradient), then two pills: the
  music toggle (animated 3-bar SVG equalizer / muted speaker) and «بستن» (stops the sound synchronously, then closes).
- Tabs (sticky, sliding pill): سرویس‌ها · فروشگاه · سرورها · راهنما · سفارش‌ها; a new customer gets the shop alone.
- Dark Luxury: `#090e1a`, frosted cards `rgba(17,25,44,.88)` with a 1 px `rgba(148,163,184,.14)` edge, `#f8fafc` / `#94a3b8`,
  accents V2Ray `#06b6d4`, WireGuard / Amnezia `#10b981`, VIP `#f59e0b`; Telegram's header / background in the same
  colour; one 18–20 px stroke icon set (no emoji in the chrome); shimmering border on پرفروش / ویژه and the offer;
  sliding segmented switches; animated meters; `scale(.97)` press + haptics; grid-row accordions; reduced-motion safe.
- Plan cards: high-contrast stat pills. Custom builder: live price + «خرید اشتراک» in a fixed bottom bar.
- Servers: unified access (V2Ray link, Kanki code, AmneziaVPN backup) + per-server WireGuard / AmneziaWG files only
  where they differ; a V2Ray account never sees WireGuard / Amnezia; no «Z» badge, no country-tap flicker.
- Guide: the Kanki app first and «پیشنهادی» (Android: direct APK `apk` from `/tg/api/me`, `/sub/<code>/app/<abi>`, and
  one-tap code copy), then only the plan's apps; «دانلود v2rayNG»; polite steps with every English UI term in
  `<span dir="ltr" class="ltr-chip">`. Services: labelled «ارسال به چت» beside «کپی»; dates `1405/09/05` (Persian
  calendar, English digits).
- Music: a 74 BPM, 8-bar (~26 s) Web Audio lo-fi loop — FM Rhodes Fmaj7 · Em7 · Dm9 · Cmaj7 → G13sus4, a plucked bell
  melody with human timing / velocity, sub-bass F2 → E2 → D2 → C2, brushes and a noise bed; low-pass 1800 Hz, chorus,
  dotted-eighth echo, compressor, master 0.38, 0.8 s fade-in, look-ahead scheduler. Starts on the first touch / tap /
  key / scroll unless muted (`kk_snd`). Stops (timers cleared, gain 0 within 60 ms, suspend; close on exit) on
  `visibilitychange` hidden, `pagehide`, `beforeunload`, `blur`, Telegram `deactivated` / minimised `viewportChanged`
  and «بستن»; comes back on show / focus / `activated` only if it was playing.

Gate: `scripts/miniapp-audit.js` (Playwright, 360×780 / 390×844 / 430×932, recorded API): every tab, no script error,
no horizontal overflow, header ≤ 64 px with no overlap or clipping, no clipped button or label, icons on the text line,
the builder bar inside the viewport at top and bottom, entitlements, English digits, the JS price equal to shop.rs's
pinned prices, the music's start / hide / show / deactivate / «بستن» / mute lifecycle; the shop-only and admin pages.
Tests added: `shop::tests::{the_formula_scales_users_with_time_and_never_prices_a_short_plan_as_a_fraction,
custom_prices_rise_with_every_choice_end_on_5000_and_stay_above_the_listed_plans (15–180 d × 1–4 users × 10–300 GB ×
3 tiers), the_old_margin_and_step_move_once_and_an_admins_own_values_stay, the_kept_price_list_follows_every_change_at_once}`,
`flow_tests::{a_tap_is_answered_at_once_and_only_an_alert_waits_for_its_handler,
persian_digits_never_reach_the_chat_and_no_empty_keyboard_is_added}`,
`miniapp::tests::the_page_goes_gzipped_with_an_etag_and_an_unchanged_one_is_not_sent_again`; the buy / category /
welcome tests follow the new texts.

## 3.73.0 — Bot and mini app overhaul: curated 12-plan catalog, calm copy, collapsible deliveries, premium mini app (done; `main`)
Kept as they were: payment verification and settlement (card, Zarinpal, crypto gateway, TON, Stars), `Db::immediate`
transactions, auth, rate limits, callback checks, the mini app's POST + one-time nonce + `X-Tg-Init`, the admin
pricing / plan pages (panel and mini app), and the three backend tiers (`v2ray`, `gaming` = plan service `game`, `vip`).

Catalog (`shop.rs`)
- `CURATED`: four plans a service, 30 days each — V2Ray 75k / 125k 🔥 / 155k / 225k ⭐, WireGuard / Amnezia 99k /
  160k 🔥 / 195k / 275k ⭐, VIP 125k / 185k 🔥 / 230k / 320k ⭐ (20 GB·1, 50 GB·1, 50 GB·2, 100 GB·2).
- `load_standard` is one `BEGIN IMMEDIATE` transaction: listed / retired plans no order points at are deleted, those an
  order points at are only retired (active 0, so `orders ⟶ plans` joins keep names and services), custom and upgrade
  plans (active 2) stay, the 12 are inserted; any error rolls everything back.
- `curated_once` (called from `kanki_plans_once` at bot start): runs until it succeeds once, then the meta flag
  `plans_curated_v1` stops it, so the admin's later price / volume edits are never overwritten. The panel's
  «standard plans» and the bot's `pkp` load the same curated list.

Bot (`bot.rs`)
- Brand: setting `brand_name` (bot keys; default «کانکی», «Kanki VPN» is treated as unset); `{brand}` in texts,
  invoice titles, app captions. No country names, «بدون قطعی», gaming/ping hype or «Kanki VPN» left in customer copy.
- Welcome: the owner's exact text; `ux_once` v6 resets the old welcome / menu texts and the back/shop button texts once.
- Buy: minimal header, one full-width button a service («🛡️ V2Ray — از ۷۵,۰۰۰ ت», «⚡ WireGuard / Amnezia — از ۹۹,۰۰۰ ت»,
  «👑 VIP (WG + AWG + Xray + اپ و DNS)»), «🛍️ فروشگاه مینی‌اپ», «↩️ بازگشت»; no custom-plan button there.
- Category: the owner's header (plus one first-purchase line when there is an offer), never the plan list; four
  buttons one a row («🔥 ۵۰ گیگ · ۳۰ روزه · ۱ کاربر | ۱۲۵,۰۰۰ ت», ≤ 41 characters: the owner's exact wording), then
  «🎛️ ساخت پلن دلخواه» and back.
- One icon a button: `one_icon` in `ik` (a web-app globe or trailing ↗ before / after the button's own icon goes).
- Deliveries (trial, purchase, service details, guides): code and link in `<blockquote expandable>`, each isolated
  `⁦<code>…</code>⁩` (a tap copies the bare value); native `copy_text` buttons («📋 کپی کد فعال‌سازی اپ», «📋 کپی لینک
  V2Ray», as for the tier: v2ray link only, gaming code only, vip both; never over 256 characters). `rtl_lines` puts a
  line's RLM inside an opening `<blockquote>`, not in front of it.
- Units and bidi: «گیگ» / «مگابایت», no trailing «.0», Persian digits on volumes / days / plan buttons; `ltr()` isolates
  `@support`, percents, `#order`, TON and Stars amounts (each on its own line). Stars: no dollar rate or formula,
  «روی دکمه پرداخت در پیام زیر بزنید». TON: rate line shortened.
- Connection guide: the «marked with ✅» line only when the device has apps. «سرویس‌های من»: «🟢 sara · 👑».
- Invites: the bot's username kept in `bot_username` (getMe at start and on use); with none known there is no link
  (never `https://t.me/?start=`), a retry note instead; «پاداش دریافتی»; one-tap copy of the invite link.
- One polite «شما» tone in trial, follow-up, expiry, win-back, referral, support, discounts, receipts and guides.
- Tier labels (`Tier::label`): «V2Ray», «WireGuard / Amnezia», «VIP».

Mini app (`assets/bot/miniapp.html`, `miniapp.rs` `/tg/api/me` + `brand`)
- Dashboard tab «سرویس‌های من»: a card per service — category badge, status pill, animated meters (volume, days),
  expiry and users, credential rows with one-tap copy (`✓ … کپی شد` + success haptic; async clipboard, else the copy
  command, else a prompt), WireGuard / Amnezia download or send-to-chat, and two folds: «⚡ راهنمای اتصال سریع» and
  «📲 دانلود اپلیکیشن‌ها» (Android / iOS / Windows pills); renew and upgrade per card.
- Shop: the three services by the bot's names, the curated cards with a shimmering border on 🔥 پرفروش / ⭐ ویژه,
  Persian units and digits (`fd`), the custom builder as «🎛️ ساخت پلن دلخواه».
- Compact controls, CTA sheen, view fade, GPU-only animations (transform / opacity / background-position), all off
  under `prefers-reduced-motion`; Telegram light / dark (`data-scheme`, `--tg-theme-*`); light haptic on every tap.
- Ambient sound: Web Audio only (no file, no URL): slow Cmaj9–Am9–Fmaj7–G6 pads with a soft bell, low-pass 900 Hz with a
  slow LFO, volume 0.13; starts on the first tap (unless muted), «🎵 / 🔇» pill in the header (`localStorage` kk_snd),
  fades out and suspends on `visibilitychange`, every voice stopped and disconnected after its bar.
- Request security unchanged (`act` / `api`: init data only in `X-Tg-Init`, POST + `X-Tg-Nonce`).

Tests added / changed: `shop::tests::{the_curated_plans_replace_the_old_ones_once_and_keep_history,
a_failed_catalog_load_changes_nothing_and_stays_pending}`, `flow_tests::{the_html_check_refuses_what_telegram_refuses,
units_digits_and_isolates}` (+ `tg_html_ok`: Telegram's tag set, nesting, no `<pre>`/quote in a quote, escapes, used on
every delivery, trial, service details and guide), the buy / category screens, copy buttons by tier, invite link with
and without a known username, Stars amount line. Mini app checked in Chromium at 360 and 430 px (dark and light): no
script error, no horizontal overflow, copy / send / fold / platform / shop / builder / sound toggle work.

## 3.72.0 — Zero-knowledge Iran relay, Kanki DNS over HTTPS only (switch), live Xray user changes (done; branch `ccr-94a1e97e-wsl617`)
Nothing a user has changes; every step works with not-yet-updated servers and apps.

Iran subscription relay: TLS passthrough (`subiran.rs`)
- The Iran agent (≥ `PASS_FROM` 3.72.0) no longer opens TLS: it reads only the ClientHello's server name (`sni_of`;
  another name is dropped before anything is sent on), puts a PROXY v2 header (`proxy_v2`, the client's address) in
  front and copies the encrypted bytes through the hidden tunnel's new second port (Iran 10856 → panel 10857). It holds
  no certificate (its old one is forgotten) and never sees a code, header or cookie.
- The panel's TLS listener (`panel_loop`, `panel_tls_one`) binds the panel's own address, takes only connections from
  the tunnel's local end (loopback / `PANEL_BIND`: the hidden tunnel's token authenticates the Iran server), requires the
  PROXY v2 header first (5 s; v1, LOCAL, UDP, UNIX, > 216 bytes refused), opens TLS with the panel's certificate, then
  hands the request to the same `relay()` as before: path filter, `X-Forwarded-For` + the signed `X-Kanki-Relay`, so the
  limits count each client, never the relay.
- Certificate: the panel takes it for the Iran domain with `certbot --webroot` (`certbot::ensure_webroot`); the Iran
  agent relays only `GET /.well-known/acme-challenge/<token>` from its port 80 (`acme_one`, nothing else, no headers
  passed) to the panel, which answers from its webroot (`/.well-known/acme-challenge/:token`). Renewals take the same
  way. Nothing to set in Caddy; the domain's A record stays on the Iran server and its port 80 must be free there.
- Rollout (`mode`): «terminate» (older agent, or the admin's own tunnel carries the panel: the 3.69 HMAC termination,
  still accepted), «acme» (new agent relays port 80 while the panel takes its certificate), «passthrough» (the panel's
  certificate has > 3 days). The switch happens by itself at the next sync after «Update all»; Settings › Iran link
  shows the mode. Certificate warnings in passthrough watch the panel's own certificate.

Kanki DNS registration (`dns/engine.rs`, `dns/doh.rs`, `dns/panel.rs`)
- Security › «ثبت DNS کانکی روی HTTP بی‌رمز» (`allow_plain_http_kdns`, default on): off → the apps get no
  `register_http`, the DNS servers answer 410 on `/kdns/r/…` (`DnsCfg.plain_register`, None from an older panel = open).
  Kanki VPN 1.45.2 registers over HTTPS first (kanki-app branch), so the switch can be turned off once users updated.
- Both `/kdns/r/<token>` and `/r/<token>`: only the 20-hex token shape, compared in constant time with every user's
  (`Engine::token_user`, no map lookup on the typed value); 10 wrong tokens per address in 10 minutes, then 429
  (`reg_allowed` / `reg_failed`, bounded table). The right token from another address is never affected.

Xray: revoked users (`xray/mod.rs`, `xray/panel.rs`)
- Checked on the pinned Xray-core: `RemoveUser` (`api rmu`) stops new connections of the user; a connection already
  open is not cut (Xray has no API to close one user's streams). Before 3.72 any user change rewrote the config and
  restarted Xray: every user was disconnected.
- Now a change of users alone (`same_but_users`) is done live (`user_diff`, `apply_users`: `rmu` / `adu`), nobody else is
  disconnected; a revoked user (deleted, disabled, out of days or volume) also gets a routing rule in front
  (`krevoked` → block) for the life of that Xray process. Any other config change still restarts Xray.
- Default policy when the admin set none (`POLICY_DEFAULT`): handshake 4 s, connIdle 120 s (Xray: 300), uplinkOnly 1 s,
  downlinkOnly 1 s. Enforced at once: no new connection, no new stream inside an open mux connection. After a timeout:
  an idle open connection within 120 s, a half-closed one within 1 s. A connection that keeps moving data lasts until
  its client closes it (cutting it would need killing sockets by address, which would cut others behind the same NAT).

Tests added: `subiran::pass_tests::{proxy_v2_carries_the_client_and_nothing_else_is_taken,
the_iran_relay_passes_tls_untouched_and_the_panel_answers (real TLS, recorded tunnel bytes: no code/path/cookie, wrong
SNI and missing PROXY header get nothing), only_acme_challenges_pass_port_80, the_server_name_is_read_from_a_real_client_hello}`,
`dns::engine::tests::plain_http_registration_is_limited_and_can_be_closed`, `xray::tests::users_alone_change_live_and_revoked_ones_are_blocked_first`,
`access_tests::the_audit_tab_reads_the_chain_the_changes_and_the_sign_ins` (401/403, last 100 changes newest first, last 50
sign-ins, chain intact then broken, the Kanki DNS switch through settings, DNS config and app data).

CI fix: the KANKI MIX relay tests put their game server on the machine's own address, a private one (10.x) on CI
runners, which 3.68 closed to users: the egress lab switch is read on first use (`sync.OnceValue`) and the package's
`TestMain` opens private ranges for its tests only.

Panel blinking, 3.72.1 (`09-base-login-shell.js`, `13-menu.js`, `17-look-map-menu.js`, `panel.css`)
- A page opened again is drawn once: the 3.71 cache's fresh answer only refreshes the copy (`swrFresh`), it no longer
  redraws the page a second time (every page blinked once and the core bar was rebuilt).
- The section bar is built once per section and kept (`TB`): moving WireGuard → KANKI MIX moves only the lit tab
  (`markTabs`, which now also moves the keyboard focus stop); the bar no longer restarts at the first core and slides
  (`scroll-behavior:smooth` removed from `.kcb-rail`, `railShow` scrolls at once and only when the tab is out of sight).
- A page part redrawn with exactly the HTML it shows is left alone (inside `#pg` only).
Checked in Chromium (390 px): 6 core taps → one draw each, the same bar element, no slide; all 20 pages, no script error.

Needs the owner: after «Update all», nothing; port 80 of the Iran server must be free (not a tunnel's) for the panel's
certificate. Turn off plain-HTTP Kanki DNS when users run Kanki VPN 1.45.2.

## 3.71.0 — Phase 4: account page safety, five-tab panel, dead code out, UI bugs from the video audit (done; branch `ccr-94a1e97e-wsl617`)
Kept as they were: the HttpOnly cookie login, step-up password prompts (`/api/security/*`, backup passphrase reveal),
`POST /api/users/:id/upgrade`, the server role selector, the default-tier selector, every API the bot / mini app uses.

Account page (`assets/sub/sub.html`, `api::sub_page_of`)
- No flash: the shell stays hidden (`html:not(.ready)`) until the script filled it, a spinner meanwhile, shown anyway
  after 3 s (CSS animation) or without JS (`<noscript>`). The English labels stay in the markup (the app's fallback
  reads «Data remaining»).
- No secret in the markup: Hysteria2 / Xray rows show `scheme://••••@host:port` (`mask_uri`); their copy buttons
  fetch the link when tapped (`data-fetch`: `/api/config/<id>/hysteria2?…`, new `GET /sub/:code/xl/:i`); «copy all»
  fetches them all. The browser's data block drops `nodes[].hy2` and `xray[].link` (`web_only`); the app's sealed
  page keeps them.
- Data block: `script_json` escapes `<`, `>`, `&`, U+2028/2029 as `\uXXXX`; the template is filled in one pass
  (`fill`), so a name holding `{{DATA}}` or `</script>` cannot break out.
- Three plans: `tier` / `tier_name` in the data; a plan pill; v2ray shows only the V2Ray card, gaming WG / AWG / DNS and
  the Kanki app, vip everything. Footer translated; relative times isolated (`۲ ثانیه پیش`, «همین الان» under 5 s).

Navigation (`13-menu.js`): five sections in the side menu and the phone bar (each a fifth of the width):
Home (Dashboard, Logs) · Users · Infrastructure (Servers + role, Cores, WG, AWG, HY2, KANKI MIX, Xray, DNS, Tunnels,
Ports & firewall) · Reports (Traffic, Bot, Audit) · Settings (Settings, Security, Backup & move). Live dots only on core tabs.

Removed
- `assets/panel/js/04-antidpi.js` (the Anti-DPI page): its inbound methods are the Xray editor's presets, its
  transports the Tunnels page; `#antidpi` redirects to `#xray/inbounds`; the cores page links both.
- Settings › Export & import (`stExport`, `stImport`, `ST_SKIP`, the `io` section, the Backup page's link to it): it
  duplicated Backup and wrote payment keys to a plain JSON file.
- 772 Persian strings no script or server answer used any more (`08-translations.js` 276 KB → 184 KB); the CSS of the
  removed parts. No shop / plan / discount / channel editor was left in the web UI; their APIs stay (the mini app).

Fixes
- Dashboard: errors of the last 30 min make it «Needs attention» with a readable line (`errText`: the message, host
  and error of a Caddy JSON line, not the raw object). CPU: smoothed and held near the load average; cores from
  `/proc/cpuinfo`, else `available_parallelism`.
- One server count (`fleet()`): every machine once; «VPN exits» = VPN part that serves users (not panel / iran roles,
  not off). Dashboard KPI, panel card and the cores page use it. Node `users` = users the server really serves with
  one of its cores, `users_by` per core (same as the cores' cards). KANKI MIX: one «online now» (live sessions when
  the servers report them).
- Users: opens on «All»; plan filter chips; a VIP upgrade box in the user window (`POST /api/users/:id/upgrade`);
  amounts `12.19 GB`; money `۲,۲۵۳,۰۰۰ تومان` (`money`).
- Mobile: one core per full-width row in the user form, plan buttons stacked, dark text on the gold VIP plan; protocol
  chips wrap under the name; list rows and stat titles wrap; page tabs scroll whole; the settings save bar sits above
  the phone bar and the page has room under its last card.
- Xray: no flow (no «Vision» badge) unless VLESS + TCP + TLS/REALITY; unique names (empty = `PROTOCOL-TRANSPORT`, a used
  one `-2`, `-3`, clones too).
- DNS › Services replaces the old tab at once (icons fill in later, only if still open). Tunnels: the map's Iran tab and
  the list's server filter are one choice. Ports: every server from `/api/servers` (Iran servers without a VPN part
  from what their agent reports listening, `agent.listen`); one name per machine (a server's node takes its name).
- Times: every panel date is Tehran time (the nightly backup at 03:00 showed as 04:30 in a browser on UTC+5).
- Texts: «2FA code required» and the other 2FA answers, «توقف», «باز», «گزارش‌ها»; «لاگ اتصال‌ها» was already right.
- Speed: refresh default 15 s (setting `refresh`; panels on 5 / 10 moved once), every page timer uses it
  (`refreshMs`); pages opened again show their last data at once (`SWR`, ≤ 2 min, dropped on any change) and redraw
  when the real answer differs; grey skeletons (`skel()`) instead of «Loading…».

Tests added: `account_page_tests::{the_account_page_leaks_no_secret_and_cannot_be_broken_out_of,
template_marks_are_filled_once_and_links_are_masked}`, `access_tests::inbound_names_are_unique_and_vision_is_only_where_it_works`.
Checked in Chromium (390 px): login, the five sections and every tab, no script error; the user form; the account page.

Reports › Audit (`p_audit`, from `GET /api/security`, admin login only): the last 100 changes (method, path, status, who,
from where, when), the last 50 sign-ins, and whether the audit's hash chain is intact.

## 3.70.0 — Phase 3: bot / mini app hardening, one account with three plans, server roles (done; branch `ccr-94a1e97e-wsl617`)
Nothing a user has changes: subscription codes (old ones and the 39-digit ones of 3.69), keyed credentials, links and
every protocol an account has today stay as they are. Only the stored tier name `combo` is now `vip`.

Mini app (`src/bot/miniapp.rs`, `assets/bot/miniapp.html`)
- Init data ONLY in `X-Tg-Init` (max 4 KiB); `?init=` is gone everywhere. `INIT_MAX_AGE` 24 h → 1 h.
- `/tg/api/{buy,trial,send,upgrade,file}` are POST with a JSON body (16 KiB cap) and a one-time `X-Tg-Nonce`
  (16–64 `[A-Za-z0-9_-]`, table `tg_nonces`): missing/bad 400, replayed 409. The admin bridge (non-GET),
  `/admin/buttons` POST and `/admin/paths` POST need a nonce too. GET on a changing route → 405.
- Customer routes take only init data signed by the SALES bot token (`who`); the report bot's never names a customer.
  Admin routes check the numeric id against the list of the bot that signed (`signed_by` → `Signer`): sales routes
  (gift, bridge, buttons save, ask, preview) only sales admins signed by the sales bot; paths/monitor/buttons read
  either bot's own admins. New `GET /tg/api/admin/whoami` (the admin pages open with it instead of `/tg/api/me`).
- `/tg/api/file`: `POST {uid,p}` → one-time ticket (`tg_tickets`, 120 s, bound to tg id + account + platform,
  deleted on use with `DELETE … RETURNING`); `GET ?t=` serves it (Telegram's downloadFile cannot send headers). The
  account is re-checked to still belong to the ticket holder. Other customers' accounts are 404 on every route.
- Bridge path check: only `[A-Za-z0-9/_.-]`, ≤ 128 bytes, no `..`, `//`, trailing `/`, `%`-escapes or `\`; an id
  after a prefix is one plain segment. Emoji ids digits only; the page loads emoji pictures as header-fetched blobs.
- Gift one-time keys persisted in SQLite (`gift_nonces`), no longer an in-memory map.

Payments and deliveries (`src/bot/bot.rs`, `pay.rs`, `shop.rs`, `core/db.rs`)
- `Db::immediate` = `BEGIN IMMEDIATE` … COMMIT / ROLLBACK; `db::txn::*` are the connection-level account changes
  (create_user, renew_plan, gift, promote_trial, upgrade_tier, use_payment); `Db` methods call them.
- `fulfill` → `deliver_tx` in ONE transaction: order `done` (never from `rejected`/`failed`), account
  create/renew/trial-convert/upgrade, discount `uses_left-1`, renewal bonus, referral bank, inviter reward, offer reset.
  Any error rolls all of it back, then the order is `error` and the admins told. Upgrade plans only pay their own
  account's upgrade (`upgrade:<id>` category, checked in `deliver_tx`, `pay`, `np_start`, receipts).
- Payment ledger `pay_tx(id PK)`: TON hashes, Stars charges, `np:<id>` / `zp:<ref_id>`; recorded in the same
  transaction that moves the order out of `waiting` (`claim_payment`); backfilled from paid orders at migration.
- TON: only `finality == finalized` (missing = not final), message destination = the transaction's wallet, `recent()`
  keeps only transactions of exactly our wallet, no successful bounce, exact comment (trim only; case and inner spaces
  count), integer nanoton ≥ the order's.
- Gateways: `gateway_state` → `GwState::{Paid, Waiting, Partial, Failed, Error}` (`np_state`, `zp_state`, 15 s
  timeouts). `partially_paid` → order `partial` + customer + admins; `failed`/`expired`/`refunded`, ZarinPal -51/-54/-55/-50
  → `failed` + customer; a failed verify call decides nothing.
- Receipts: rejection sets `rejected` + `decided` time; the customer gets a clear notice; after 2 rejected receipts in
  24 h no new receipt is taken (`REJECT_LIMIT`). Trial claim + account, prize claim + account: one transaction each.
- Referrals: self, missing inviter and loops (A↔B) give nothing; reward + bank inside the delivery transaction.

Three plans, one account (`src/core/access.rs`)
- `Tier::{V2ray, Gaming, Vip}`: v2ray = xray, hy2 · gaming = kmix, awg, wg, dns · vip = all six. `combo` reads as vip.
  `Tier::clamp/outside/upgrades_to/label`. `service_protocols`: game = admin's wg/awg choice + KANKI MIX + DNS always;
  vip = every core (no longer `default_protocols`).
- Panel: `POST /api/users` without tier/protocols uses setting `default_tier` (default vip) and exactly its cores;
  protocols outside the tier → 400 on create and edit; a tier change without a list takes the new tier's cores.
  «New user» settings section = a default-tier select (`default_tier`, validated); the user form locks out-of-tier cores.
- In-place upgrade: `POST /api/users/:id/upgrade {tier:"vip"}` (users:write) and the bot button «⬆️ ارتقا به ترکیبی VIP»
  (`upg:<id>`) / mini app `POST /tg/api/upgrade`. Price = vip − own service for what is left (`shop::upgrade_price`),
  paid with a hidden plan; id, code, credentials, quota, usage and expiry unchanged; only from v2ray/gaming, once.
- Migration (`migrate_phase3`): `combo` → `vip`; any account whose tier does not cover its protocols → `vip`.

Server roles
- `Role::{Gaming, Antifilter, Hybrid, Panel, Iran}`: gaming = kmix, wg, awg, dns · antifilter = xray, hy2 · panel/iran =
  no core and no VPN user (`Db::serves`). `panel` only for node `local`. Antifilter servers that had AmneziaWG on keep it
  (`antifilter_awg_keep`, set once; `access::node_allows`). Role select in the server's Cores tab.

Tests added
- `miniapp::tests::{changes_are_one_time_posts_from_the_sales_bot_only, the_backup_download_is_a_one_time_ticket_of_ones_own_account,
  admin_routes_check_the_signing_bots_own_admins}`; `flow_tests::{one_order_delivered_at_once_many_times_gives_one_account,
  a_failed_delivery_rolls_everything_back, an_upgrade_to_vip_keeps_the_same_account, a_trial_asked_at_once_many_times_is_given_once,
  rejected_receipts_stop_more_fake_ones, referrals_never_loop, gateway_answers_map_to_one_state_each}`, the TON test (exact comment,
  permanent ledger); `pay::tests` (finality missing, bounce, wrong destination); `access_tests::{a_369_database_keeps_every_user_and_payment,
  panel_and_iran_servers_carry_no_vpn_user, the_panel_upgrades_an_account_in_place}`; tier tests rewritten.

Not done / needs the owner
- No bot flow-map source exists in either repo; nothing to fix there (the bot's own texts were updated).
- The Kanki app needs no change: gaming accounts now carry `kmix` and `dns`, which the app already unlocks from the
  subscription data.
- Telegram's `answerCallbackQuery`/receipt photos are unchanged; ZarinPal is still checked when the customer taps
  «check» (NOWPayments every minute).

## 3.69.0 — Phase 2: supply chain, mutual fleet signing, Iran relay, KANKI MIX hops, authenticated backups (done; branch `ccr-94a1e97e-wsl617`)
Nothing a user has changes: existing subscription codes, WireGuard/AWG/KANKI MIX/Hysteria2/Xray credentials and links
stay byte for byte (only accounts made or renewed from now on get the new code length and keyed credentials).

Phase 1 re-check (fixed here)
- `/api/restore` (128 MiB): a login session is checked in the middleware before the body (an API token was buffered,
  then refused). `/api/apps` (200 MiB) was already pre-auth. Test: `auth::tests::strangers_cannot_fill_the_audit`.
- Leaks found and closed: `GET /api/tgbackup` returned the backup passphrase in plaintext; `GET /api/xray/config/:id`
  and `/api/xray/inbounds/:id/json` returned REALITY `privateKey` (now `xray::panel::mask_private`). Bot/report/AI/
  payment tokens were already masked. Panel JS already used the HttpOnly cookie + `X-Kanki-Admin` and step-up.

Supply chain (`src/core/release.rs`)
- Pinned SHA-256: Hysteria2 `app/v2.14.0` (amd64/arm64/arm/386, from its hashes.txt), Xray-core `v26.11.9` (3 zips,
  from the `.dgst` files), Caddy `2.11.9` (amd64/arm64/armv7 tarballs; release publishes SHA-512, SHA-256 computed from
  the same files). install.sh carries the same values (a test compares them).
- Hysteria2 (agent `hy2t::ensure_bin`, panel `/tunnel/hy2bin`, install.sh `hy2_install`): pinned release only, hash
  checked before the file is started or moved in place; `get.hy2.sh` (remote root script) removed everywhere. An already
  installed hysteria keeps running.
- Xray (`xray::install`): pinned release only, `sha256sum -c` before unzip/exec; `/tunnel/xraybin` hands out only the
  pinned zip. An installed Xray (`latest` or the admin's version) is kept, no restart; a new install of another version
  is refused with a message.
- Caddy fallback (no distro package): pinned GitHub tarball, hash checked, then run (no caddyserver.com build).
- `/tunnel/hy2bin/put` (agent uploads): 410; the `check` call always answers `have: true`, so agents of before never upload.
- Self-update (`admin::self_update`, node `/agent/update`, agent `update_from_panel`): minisign signature (Ed25519,
  plain or BLAKE2b-prehashed) verified with the key compiled in from `KANKI_UPDATE_PUBKEY` BEFORE `swap_program` runs
  `<file> version`; the version comes from the signed trusted comment (`kanki-panel <ver>`), downgrades refused. The
  signature is kept in `/etc/kanki/kanki-panel.minisig`, served to agents (`x-minisig` on `/tunnel/binary`,
  `/dl/kanki-panel.minisig`). A build without the key updates nothing by itself and auto-update stays off
  (`GET /api/auto-update` → `signed: false`, PUT on → 409).
- Release workflow: builds with `vars.KANKI_UPDATE_PUBKEY`, signs with `secrets.MINISIGN_SECRET_KEY` (a key made with
  `minisign -G -W`), verifies, publishes `kanki-panel.minisig`; without both set the publish job fails (no unsigned release).

Signing between panel, nodes and agents (`src/core/sign.rs`)
- Replies are signed: `x-kanki-rts`, `x-kanki-rsig` = HMAC-SHA256(token, "kanki-reply-v1\n rts\n request nonce\n status\n
  sha256(body)"). Nodes sign every `/agent/*` answer (`api::node_signed`); the panel signs its answers to agent reports,
  the «gone» of a removed server (its old token kept 60 days, sealed: `tun_removed_tok`), and `/tunnel/{binary,hy2bin,xraybin}`.
- Requests to `/tunnel/{binary,hy2bin,xraybin}` are signed by 3.69 agents; the body token is taken only until that server
  signed one (`TServer.signed_dl`).
- Ratchets persisted: agent `/var/lib/kanki/agent-sig.json` (`signed_ok`: the bare token never goes with a report again;
  `panel_signs`: unsigned/bad answers refused, the token never goes in a body again). Panel `node_sig` setting (sealed)
  per node id and address: `signed` (no `X-Node-Token` fallback ever again, also across panel restarts), `replies`
  (unsigned answers refused). A re-join (`forget_node_pins`) resets a node's entry.
- Replay floor: a signed request made before the program started (or before the newest time taken before a restart,
  kept in `<data>/sig-floor-{panel,node}`) is refused, so the in-memory nonce cache no longer reopens a 300 s window.
- Rollout: panel first, then «Update all». Nodes/agents of 3.65–3.68 keep syncing (unsigned answers accepted until
  the peer once signed).

Join and pins (`src/core/pin.rs`)
- Pins are SPKI (`sha256//<base64>`, curl's `--pinnedpubkey` form) with a mode: `ca` follows CA-valid renewals, `self`
  takes only the pinned key (a CA-valid cert with another key no longer replaces a self-signed pin). Old pin files
  (cert fingerprint) are read and upgraded on their first match.
- Join tokens: panel-wide and per-server commands 15 min, single use; the agent-driven VPN install (never leaves the
  signed channel) 45 min. Commands carry `KANKI_PANEL_PIN='ca|self:sha256//…'` (the panel probes its own public
  address, `servers::panel_pin`, cached 10 min): install.sh uses `curl --pinnedpubkey` for every panel call, the agent
  starts with that pin (`PANEL_PIN` in tunnel.env), no TOFU.

Iran subscription relay (`subiran`)
- Option chosen: HMAC-authenticated relay. The relay adds `X-Kanki-Relay: v1;ts;nonce;HMAC(relay_key, ts, nonce,
  client, method, target)` (`relay_key` = HMAC of the hidden tunnel's token, sent in `SubCfg`); the panel middleware
  takes that client address for the limits only when it checks out (120 s, nonce once, floor); otherwise the header is
  dropped and the request is taken as before. Clients cannot send the header through the relay (stripped).

KANKI MIX hops through Iran tunnels
- `tunnel::panel::kmix_hop_map`: a Kanki (engine) tunnel that carries a server's main KANKI MIX port also forwards the
  server's hop range (as it reports `kmix_hop`) from the same port numbers on the entry to the main port, added at each
  sync in `specs_for`; not when any of those entry ports is used by another tunnel there, and not for other kinds.
- Links through an Iran entry carry `ports=` only when that entry forwards them (`kmix_hops_at`), else none.

Backups (`src/panel/bkcrypt.rs`)
- New format `KANKIBK2`: AES-256-GCM, PBKDF2-HMAC-SHA256 600k, header as AAD. Old openssl AES-CBC (`Salted__`) and plain
  .tar.gz are still restored. A backup is never made without a passphrase.
- Passphrase lives in `/etc/kanki/backup.pass` (0600, `BACKUP_PASS_FILE` overrides); the old `tgb_pass` setting moves
  there once (same value, old backups open) and leaves the DB. Min 12 chars for a new one (step-up), never in a GET;
  `POST /api/tgbackup/reveal` with the password shows it. Bot/report-bot backups no longer used the raw setting.
- `GET /api/backup` (plain DB) → 410. Restores unpack in Rust (`bkcrypt::unpack`): no absolute path, no `..`, no
  link/hardlink/device, nothing written through a link, entry and size caps; certbot's tree keeps only relative links.
  install.sh uses `kanki-panel backup-unpack` (any format) instead of openssl + tar. The plain archive is wiped after sealing.

Accounts (`src/core/creds.rs`)
- New and regenerated codes: 39 digits (> 128 bits); bare-code lookup takes 10–39 digits. `users.cred = 1` accounts get
  Xray UUID/password/SS-2022 key and Hysteria2 password as HMAC-SHA256 under `cred_key` (sealed setting, travels in
  backups); `cred = 0` (every existing row) keeps the old derivation exactly.

Tests added
- `bkcrypt::tests` (GCM tamper/iteration cap, pass rules, Zip-Slip/symlink/hardlink/device/duplicate), `backup::pass_tests`
  (pass out of DB and GETs, reveal step-up, 12 chars, GET /api/backup 410), `release::tests` (real Ed25519 minisign
  sigs both modes, forged comment, wrong key/id, pins vs install.sh), `sign::tests` (floor, reply binding),
  `sign_tests::{the_panel_signs_its_answers_to_the_agents, agent_downloads_are_signed_and_cannot_go_back_to_the_body_token
  (incl. concurrent replays), node_answers_are_signed_and_the_ratchet_holds}`, `pin::tests` (SPKI, self vs CA mode,
  preset, legacy upgrade, probe), `subiran::tests::the_relay_signs_its_clients_address`, `creds::tests`,
  `access_tests::kmix_hop_ports_follow_the_iran_tunnel_or_stay_out_of_its_link`, `auto_update_tests` (off without key).

Needs the owner
- Make a minisign key (`minisign -G -W`), put the secret key in the repo secret `MINISIGN_SECRET_KEY` and the public
  key line in the repo variable `KANKI_UPDATE_PUBKEY`. Until then releases do not publish and servers update by hand.
- New pins must be added to `release.rs` and install.sh together when Hysteria2/Xray/Caddy are bumped.
- Not done: L4 SNI passthrough for the relay (HMAC chosen); `age` public-key backups (AES-GCM chosen).

## 3.68.0 — Phase 1 security hardening (done; branch `ccr-94a1e97e-wsl617`)
Nothing a user has changes: same subscription codes, same WireGuard/AWG/KANKI MIX/Hysteria2/Xray keys and links.

Relay and network
- `subiran::relay` (transport-generic) forwards `/sub/me`, `/sub/*`, `/api/config/*` with X-Kanki-Sub / Device / Seal /
  Authorization untouched; 60 s idle and 10 min caps. Test `the_app_headers_pass_the_relay` (real router, sealed answer).
- Firewall loop fixed: the guard counted wg/awg/hy2 ports of switched-off cores (`cores::switched_off`) and `report()`
  closed what the guard reopened every ~64 s. Deletion is verified (`ufw status`, then by rule number); rules that
  cannot be closed go to `gave_up` for 24 h.
- Egress isolation: KANKI MIX `internal/egress` (resolve once, no loopback/private/link-local/metadata; lab override
  `KMIX_LAB_ALLOW_PRIVATE=1` keeps loopback/metadata closed), Hysteria2 ACL widened (old ACL upgraded in place), Xray
  private nets always blocked, WG/AWG `KANKI-ISO-IN`/`KANKI-ISO-FWD` chains (iptables + ip6tables, self-healing).
  KANKI-LIMIT and the TCP MSS rules are rebuilt when a ufw reload dropped them.
- SSRF guard `util::public_host/public_url`: node add/join (`ALLOW_PRIVATE_NODES=1` for one private network), CDN test,
  REALITY test, DNS transparent forwarder. AI provider URLs are constants (nothing to guard).
- Tunnels may not listen on SSH or deliver to SSH/panel/node/Xray API ports (on save). KMIX hop range avoids every
  UDP port in use. Caddy configs are validated as a temp file before they replace the live one. Subscription-domain
  block: `/tg/api/admin/*` and `/assets/panel/*` denied; `/tunnel /join /dl` kept only while pre-3.9 agents use the
  domain (30 days after the last one seen). `NODE_BIND` defaults to 127.0.0.1 when Caddy fronts the node.
- `/kdns/r/<token>` over plain HTTP still works (the Android app uses `register_http`) but answers `Deprecation: true`.

Files and secrets
- Startup: data dir and `<data>/tmp` 0700; kanki.db(-wal,-shm), kanki.env, wg0/awg0 0600; Hysteria config
  root:hysteria 0640 (its service reads it). Units get PrivateTmp + NoNewPrivileges (new installs and a drop-in).
  UMask=0077 is not used: the panel writes files caddy and hysteria read.
- `util::write_private` (0600 from the first byte, fsync, rename, owner kept); KMIX users.json atomic 0600.
- Secrets sealed at rest (`core/secrets.rs`, AES-256-GCM, `KANKI_MASTER_KEY` in kanki.env, made once): the settings in
  `SEALED_SETTINGS` and peer privkey/psk; plaintext rows sealed at start; backups/moves carry them opened.
- VACUUM snapshots only in `<data>/tmp`, zeroed and removed; backup/restore work dirs moved out of /tmp.
- PSKs go to `wg set` on stdin. `GET /api/logs` lines redacted (`util::redact` + the panel's own secrets).

Auth and abuse
- PBKDF2 via `ring` at 600k rounds; old hashes open once and are rewritten; global 2-at-a-time gate.
- Min 12-char passwords; step-up (`current`) for policy, 2FA setup/disable, API tokens; `totp_pending` 10 min;
  enabling 2FA uses up its code; global 10/10 min 2FA throttle; `force_2fa` blocks login sessions until 2FA is on.
- Admin session = `kanki_session` cookie (HttpOnly, Secure, SameSite=Strict) that counts only with
  `X-Kanki-Admin: 1`; idle end `session_idle_min` (120); `X-Kanki-Token-Login: 1` still returns a token for scripts.
- API tokens must end (1-365 days; old ones got 90 days); legacy `api_key` removed (410).
- HTTPS-only for /api, /tg/api, /move, /join; pre-auth before any body over 1 MiB and /api/apps.
- Backup, move, db clean and service actions: login sessions only. Payment keys masked in GET /api/settings.
- CSP on /admin, `sandbox` CSP on every SVG; QR input max 2048/4096 bytes; `no-store` on every /sub answer.
- Limits: /sub/:code/app 5/min, /dl 20, /move 30, /join 10, /tunnel 600 per minute; bulk users max 1000; no
  limiter exemption; `client_ip` = rightmost hop only and only a real address.
- Audit rows hash-chained (`audit_broken`, shown as `audit_intact`); strangers' 401/403 not written; sensitive
  reads, /move, /join, bot-admin changes and CLI resets audited. `/hy2/auth` fail-closed without its key file unless
  `/etc/kanki/hy2-auth.keyless` marks a deliberately keyless Hysteria.
- /move: 30 min, token in `X-Kanki-Move`, one download, command wiped on expiry. Secrets on CLI via stdin
  (`features` tells install.sh). DoH header timeout 10 s / 30 min per connection; ACME responder max 64 at once.
- Auto-removal of offline servers off by default; leftover nodes asked for 72 h.

Revocation and KANKI MIX API
- Hysteria2: users that left the allow-list are kicked at each sync. KANKI MIX reload already drops a removed
  user's addresses and hints (packets stop decrypting). Xray: removed/over-limit users are taken out via its API
  (no new connections); Xray has no API to cut an open stream.
- KMIX `/traffic?clear=1` POST only; recordings max 5 min, ~10 MiB of events.

Not done (needs a decision or a live test)
- `install.sh` `set -euo pipefail`: kept `set -e`; switching a 1000-line installer to `-u` untested could break installs.
- `curl -k` in install.sh is left only where nothing secret is sent (reachability checks).

## 3.67.2 — bare subscription code in the header (done)
- `/sub/me[/<kind>]` with `X-Kanki-Sub: <digits>` (only the code part, 10–32 digits, no `kanki-<id>-`) finds the
  account by `Db::user_by_bare_code` (parameterized, exactly one match, constant-time compare); none or two → 404.
  The answer is the plain page (the app asks without `X-Kanki-Seal`, since the seal key needs the full code); the app
  reads the full code from it and logs in sealed as before. Test: `the_bare_code_in_the_header_finds_its_account`.
- Kanki app 1.45.1 depends on it only for bare codes; `kanki-<id>-<code>` and `/sub/h/` work on 3.65+.

## Phase 1 — server roles, user tiers, Xray CDN address, subscription status (done)

### Schema (forward-only, `src/core/db.rs` → `migrate_access`)
- `nodes.role TEXT NOT NULL DEFAULT 'hybrid'` — existing servers become `hybrid` (run everything, as before).
- `users.tier TEXT NOT NULL DEFAULT ''` — filled once from each account's protocols (`xray,hy2` → `v2ray`,
  WG/AWG/KANKI MIX only → `gaming`, anything else → `combo`); no protocol is removed. Idempotent on restart.

### Rules (`src/core/access.rs`)
- `Role`: `gaming` = kmix, wg, dns · `antifilter` = xray, hy2, awg · `hybrid` = all.
  Enforced as «effective off» in `cores::off_list` (sync + links), `kmix::settings`, `xray::panel::{runnable,cfg_for}`,
  `dns::panel::cfg_for`; switching a denied core on → 409 (`core`, `kmix`, Xray server/inbound, DNS server).
  The admin's own switches are never overwritten; back to `hybrid` restores them.
  An agent server is mapped to its role through its VPN node (`TServer.node`); without a node it is `hybrid`.
- `Tier`: `v2ray` = xray, hy2 · `gaming` = wg, awg, kmix · `combo` = all (incl. dns).
  Bulk «assign-all» (`api::assign_fits`) checks the tier; per-user manual edits stay free.
  Bot renewal with another tier → `combo` + union of protocols; trial → exactly the plan's tier.

### Xray
- `Inbound.cdn_address` (validated by `check_cdn_address`): links, subscription lines and client configs dial it,
  Host/SNI = the CDN domain; no direct / tunnel / server-CDN copies for that inbound.
- `client_config` / `user_client_configs`: full client JSON built from the share link (`link_outbound`), DNS from
  the panel's `dns` setting. Endpoints: `GET /api/xray/inbounds/:id/client/:uid`, `GET /sub/<code>/xjson`.
- `/api/xray/keys` adds `short_ids` and `uuid`.

### Subscription
- `/sub/<code>/{v2,xray,raw}`: status entry first (remaining GB and days, `⛔ <status>` when not active), only for
  accounts with Xray or Hysteria2; headers `subscription-userinfo` + `profile-title`. Hysteria2 links now also
  respect a switched-off (or role-denied) core.
- Domains are never hardcoded: addresses come from the Xray server settings, the node, the panel `DOMAIN` env and
  the `panel_name` setting.

### Tests
- `src/core/access.rs` (rules), `src/core/access_tests.rs` (HTTP: 401/403, bad input, role enforcement, tier
  guard incl. concurrent bulk edits, migration of an old DB, sub output), `xray::panel::cdn_tests`,
  `bot::flow_tests::purchases_follow_the_tier_and_upgrades_unlock_the_other_one`.

## Phase 2 — frontend (done)

### Backend additions for the UI
- `Role::Gaming` also runs AmneziaWG (gaming tier already had WG + AWG + KANKI MIX).
- Per-server switches for the agent cores: `access::{agent_off, set_agent_off, server_runs}` (setting `agent_core_off`);
  Xray (`xray::panel::{runnable,cfg_for}`) and DNS (`dns::panel::cfg_for`) run only where the switch is on.
- `POST /api/servers/:key/cores` (atomic, role-checked) and `switches` in `GET /api/servers`; `POST /api/servers`
  sets up Xray / DNS when ticked. `ensure_server` (Xray) / `ensure_exit` (DNS) create entries with nothing typed.
- Account page: `web_only` strips KANKI MIX from the browser page (rows and data block); `/sub/<code>/v2qr`.

### Admin panel (`assets/panel`)
- Users: «Edit» opens `userEditModal` (centered window, class `uedit`); the form has the tier selector
  (V2Ray / Gaming / Combo presets the cores) and one switch per core (Xray is a single switch, no inbound list);
  a core outside the tier is marked. «Xray users» filter tab on the Users page (`#users`, `goUsers('xray')`).
- Servers: Cores tab = six switches (`SW_CORES`, `srvCores`) posting to `/cores`; the add window has the same six.
- Xray: «Xray users» tab (`xrUsersTab`) with per-user configs (`xrUserCfgs`) and the full client config window
  (`xrClientCfg`: copy, copy link, download); the same `{ }` button in an inbound's user list; inbound form has
  «آدرس CDN (برای عبور ترافیک از CDN)» (`cdn_address`, hidden for REALITY / Shadowsocks / TCP / mKCP); the
  short-ID and key buttons use `/api/xray/keys` (`short_ids`).

### Account page (`assets/sub/sub.html`)
- Volume bar (what is left, orange < 30 %, red < 10 %), days count-down with its bar, status, connections.
- Cards only for this account's cores: V2Ray apps (sub link copy + QR + every Hysteria2 / Xray config),
  WireGuard / AmneziaWG (`.conf`, QR, keys per country), Kanki DNS. No KANKI MIX anywhere on the web page.

### Tests added
- `access_tests::one_switch_per_core_on_each_server` (401/403, bad input, atomic refusal, Xray/DNS off keeps settings),
  `api::account_page_tests` (KANKI MIX hidden for browsers, kept for the app; v2 QR access).

### Still open
- A role for an agent-only server (no VPN node yet) stays `hybrid` until its VPN part joins.
- Bot texts for the tiers.

## Phase 3 — 3.65.0: one server agent, signed requests, hashed sub links, Xray presets (done)

### Emergency chat removed
- `src/emergency/`, `assets/emergency/`, `/api/emergency*`, the `emer_*` settings (deleted by `db::migrate_access`, signing
  key and admin hash included), the sub data fields `emergency` / `emergency_key`, backup of `chat.db`, the UI page and
  translations. The Android app only parsed those fields (no UI), it tolerates their absence.
- Servers clean up after it on start (`sync::retire_emergency`, via `forget_retired`): service, unit, firewall port,
  `/etc/kanki/emergency.json`, `/var/lib/kanki/emergency`. Agents from before get `"emergency": {"mode":"off"}`.
- The logs that lived under it are their own page: `#logs` (`pLogs`); old `#emergency/...` links redirect there.

### Iran = abroad (`servers.rs`)
- `new_server(.., with_vpn)`: the VPN part is installed when it serves users or a VPN core is ticked — same rule for both
  locations (only the SSL default still differs: port 80 is often closed in Iran).
- `cores_state`: an agent server without its VPN part can switch every core (`can: true`); `vpn_part`, `installing`.
- `cores_set`: a VPN core switched on there calls `ask_vpn_install` (shared with `/complete`; agent must be connected and
  ≥ `SETUP_FROM`; cores merged into `TServer.cores`, switched on at `joined`); off removes it. `install_lock` serializes.
- Gone: `iran_relays`, `POST /api/servers/drop-iran-vpn`, the Iran-only UI branches (relay box, «relay mode» note,
  Iran-only steps, Iran-only «Remove the VPN»).

### Signed panel ↔ agent requests (`src/core/sign.rs`)
- Headers `x-kanki-ts`, `x-kanki-nonce`, `x-kanki-sig` = HMAC-SHA256(token, "kanki-sig-v1\n ts\n nonce\n METHOD\n path\n
  sha256(body)"); window `MAX_SKEW` = 300 s; replayed nonces refused (bounded cache, 50 000).
- Node: every `/agent/*` route behind `api::node_signed` (2 MiB cap). Unsigned / bare `X-Node-Token` → 401.
- Panel → node: `sync::node_call` signs; the bare token is sent only as a retry after a 401 from a node that never reported
  ≥ `SIGN_FROM` (3.65.0).
- Server agent → panel `/tunnel/agent` (`REPORT_PATH`): signed; the panel accepts the bare body token only until the server's
  first signed report (`TServer.signed` ratchet). The agent adds the token only if the panel answers 403 (older panel),
  re-tried without it every 10 min, never again once a signed report was taken.
- `/hy2/auth` (Hysteria cannot sign): loopback as before plus `?k=` key — `hy2::ensure_auth_key` adds it to Hysteria's auth URL
  once (rollback if Hysteria does not start) and keeps it in `/etc/kanki/hy2-auth.key` (0600).
- Connection reuse: `pin::{POOL_IDLE, TCP_KEEPALIVE}` on every panel/agent client; the agent reads its listeners every 15 s
  instead of every report.
- Not signed yet (token in body/header as before): `/tunnel/binary`, the hy2 tunnel binary, the Xray zip download, `auth.rs`
  agent routes.

### Subscription codes out of URLs (`src/subscription/sublink.rs`)
- `/sub/h/<hash>[/<kind>]`: hash = HMAC-SHA256(setting `sub_link_key`, code)[..40]; index cached, rebuilt at most every 5 s
  on a miss; a found user is re-checked against its current code. `v2_sub_link`, the bot, mini app and account page
  (`sub_hash`) hand out this form.
- `/sub/me[/<kind>]` with `X-Kanki-Sub: <code>` or `Authorization: Bearer <code>`.
- Both answer `Cache-Control: no-store`, `Referrer-Policy: no-referrer`; `/sub/<code>/…` keeps working.
- Still with the code in the URL: the account page's own config links (`/api/config/…?sub=`), part of the app contract.

### Xray presets (`03-xray.js`, `XR_PRESETS`)
- «REALITY مستقیم» VLESS/TCP/REALITY/vision/chrome · «مخصوص CDN» VLESS/XHTTP/TLS (marks `cdn_address`) · «مخصوص تانل ایران»
  VLESS/XHTTP auto/none · «مستقیم حرفه‌ای (Trojan)» Trojan/gRPC/TLS/fragment. No domain is filled in: the REALITY target
  and the CDN address are marked for the admin (`xrMark`); the old default/presets no longer prefill a REALITY target.
- `Inbound.fragment` (TLS only, cleared otherwise): links get `fragment=tlshello,100-200,10-20`; `client_config` adds a
  `fragment` freedom outbound and `sockopt.dialerProxy`.

### Tests
- `sign::tests` (pass once, every change refused, concurrent replay), `sign_tests` (node 401s incl. bare token, replay, body
  swap, other route, oversize 413; agent report ratchet; hy2 key), `access_tests::{an_iran_server_switches_on_vpn_cores_like_one_abroad
  (incl. two concurrent switches), the_subscription_works_without_its_code_in_the_url, the_four_xray_presets_save_and_the_fragment_reaches_the_clients}`,
  `servers::tests::iran_and_abroad_follow_the_same_rules`, `sublink::tests`, `hy2::tests::the_auth_url_gets_a_key_once`,
  migration test (emer_* deleted), `backup::tests::a_chat_database_in_an_old_backup_is_left_out`.

### Still open
- `REALITY_TARGETS` (the suggestion list in the Xray form) still names public sites; nothing is filled in from it by itself.
- Rollout order: update the panel first, then «Update all» (new nodes refuse the bare token of an older panel).

## Phase 4 — 3.66.0: the Telegram bot, clean and tier-aware (done)

### Right-to-left layout (`bot.rs`: `rtl_lines`, `rtl_body`)
- Every HTML text / caption the bot sends (`call_res`) gets U+200F in front of each line that holds Persian, so a line
  that starts with a Latin word (`1️⃣ v2rayNG …`) no longer flips and its period stays at the end. Outside every tag (a
  tapped `<code>` copies only its content); `<pre>` lines, Latin-only lines and plain-text calls are left alone; a text
  that would pass Telegram's limit (4096 / 1024) with the marks goes as it was.
- The fake Telegram of the tests strips the marks and counts them in `_rlm`.

### Purchase flow
- `SERVICES` buttons: «ضد فیلتر (V2Ray / Hysteria)», «گیمینگ (WireGuard / Amnezia / KankiMix)», «ترکیبی (همه سرویس‌ها)»; the
  lowest prices are lines of the text (`service_name`).
- Plans: one numbered line each in the text (`plan_line`), short numbered buttons (`plan_no` + `price_short`) in rows of 2
  (≤ 4 plans) or 3 (`grid`). `plan_button` is gone.
- Plan page: payment methods two a row, «کد تخفیف دارم» beside «بازگشت». Card number in `<code>` as digits only
  (`card_digits`); crypto coins three a row with a way back; prompts in short lines.
- «سرویس‌های من» / renewal: accounts two a row.

### Delivery (tier = `User::tier()`)
- `keys_text`: the Kanki activation code alone in `<code>` always; the V2Ray subscription link (hashed, `<code>`) only for
  `v2ray` / `combo` (`tier_has_sub`), first for a V2Ray account. Same in `account_text`, `delivery`, `trial_delivery`.
- `account_btn`: «🌐 صفحه‌ی حساب», a URL button to `sub_origin()/sub/h/<hash>` (origin from the panel's settings, never typed).
- `acct_kb` offers the V2Ray link only to its tiers; `cfg:<id>:v` of a gaming account answers why not.

### Setup guides
- Device menu: the tier's apps first (`tier_apps`) and marked ✅ (green), the first «(پیشنهادی)»; the tier named on top.
- v2rayNG (Android): 4 steps; buttons «دانلود مستقیم v2rayNG (arm64)» / «دانلود نسخه عمومی (Universal)» to the 2.4.2 files
  and the release page as fallback (`V2RAYNG_*`); no Google Play. The same buttons under the V2Ray link message.
- AmneziaVPN (Android): «دانلود از Google Play» (`AMNEZIA_PLAY`), 4 steps. iOS / Windows / WireGuard / Kanki app: the same short
  lines.

### Tests
- `flow_tests::the_delivery_and_the_guides_follow_the_tier` (code always, sub link only for v2ray/combo, hashed account
  button without the code, marks sent, gaming menu without V2Ray, v2rayNG buttons and URLs, AmneziaVPN Play and 4 steps),
  `persian_lines_start_right_to_left_and_nothing_else_changes`, `a_card_number_is_copied_as_digits`; the purchase tests now
  check the tier labels, the price lines, the numbered buttons and their 2–3 columns.

## Phase 5 — 3.67.0: KANKI MIX protocol 3 (server + panel), old apps unchanged (done)

### Routing hints and roaming (`internal/obfs/hints.go`, `internal/proto/hello.go`, `cmd/kanki-server/hello.go`)
- New kinds `KindHello` (0x09, client→server: session, version, caps, send time) and `KindHelloAck` (0x0A: the same +
  an 8-byte hint + its life). Both ride inside the obfs AEAD with the user's key; an old server drops unknown kinds
  silently, an old app never sends one. A hello older/newer than 2 min gets nothing (no replayed hint).
- A protocol 3 client puts the hint in front of its packets: `[8B hint][12B nonce][AEAD…]`. `Keyring.open` looks the
  hint up first (O(1) map → that one user's key), learns the new address for the answers, then the old way (known
  address, then the rate-limited scan of every key) for old clients. A hinted packet from a known address with an
  ended hint is still opened with that user's key.
- Hints: random, unique, `HintTTL` 10 min, the newest 4 per session, 200 000 in all; a removed user's hints end at
  `Keyring.Set`; expired ones pruned every minute.
- `HelloCapGaming`: every UDP flow of the session except DNS (port 53) is a game from its first packet; the session gets
  smart protection at once (`smartFromHello`: caps repair/copy/multi).

### Gaming path
- `limiter.go`: while a user's game plays (a game packet within 2 s), their TCP downloads are paced by a per-user token
  bucket on the read from the far server (TCP flow control, nothing dropped); AIMD from the app's loss reports (>15 ‰ ×0.7,
  <5 ‰ +96 KB/s, 160 KB/s–5 MB/s); no limit with no game.
- `internal/game/policy.go`: repairs in proportion to the measured loss — none under 4 ‰, else one per
  `round(1000 / (3·loss‰))` packets (1–64), at most every 2 on runs of loss, a copy at ≥ 200 ‰; down halfway per calm 4 s.
  `startPlan` (one per 16) only before the first measure or when reports stop.
- KCP: links say `fec=10-0` (parity default 0, `kmix_parity` default changed; `fec=0` alone is read by apps as 10-3).
  The server has a third listener without FEC for `KindKCP` without FEC framing (`obfs.Bare`, `FECFramed`: byte 4 =
  0xf1/0xf2), and answers framed KCP with `-fec-legacy` (the last parity above 0, setting `kmix_parity_legacy`, default 3),
  so links still on phones keep working. kcp-go also decodes either form on input.

### Panel
- Multiple Iran entries (`kmix::tunnel_entries`, `tunnel::panel::udp_entries`): every Iran server whose tunnel carries
  the KANKI MIX UDP port, nothing typed (3.61 rule kept). The first stays the `<id>@tunnel` entry; the others are entries
  `<id>~<k>@tunnel` (k = 2…4; the app reads any id ending in `@tunnel` as a tunnel entry) in the data block, the page and
  `/api/config/…kankimix?node=`; other protocols refuse them (404). The direct link's `alt` lists all of them (the app uses
  two). `NodeOpt.tun_skip` leaves an Iran server out (KANKI MIX page › Tunnel, a switch each; ids validated).
- Telemetry: Go `GET /health` (sessions, gaming, hinted, users, weighted average loss ‰ of the last minute, fec) +
  node-side `hop_state` (NAT rule really in place) → `SyncResp.kmix_health` (serde default: older nodes read as Null) on
  the signed `/agent/sync` → `kmix::note_health` (only known bounded numbers kept) → `GET /api/kmix` `servers[].health`.
  UI: status tiles «نشست‌های زنده» / «میانگین افت (بازی)», and a live line per server (sessions, gaming, fast roaming,
  loss, extra ports active).

### Tests
- Go: `hints_test.go` (O(1) roaming even with the IP's scans used up, old format beside, unknown/ended hints, removed
  user, load under `-race`), `hello_test.go` over real UDP (hello → hint, roam to a new socket, game from the first packet,
  DNS not, answers to the new address, replayed hello refused; old ping unchanged; KCP 10-0 and 10-3 both echo; limiter;
  health average), `game_test.go` (zero on clean, proportional cost, calm-down).
- Rust: `access_tests::{kmix_links_have_no_fec_and_one_entry_per_iran_tunnel, kmix_health_comes_with_the_sync_and_is_cleaned}`.

### Still open
- The client side (kanki-app `kmix-core`) does not send `KindHello` or hinted packets yet: until it does, every app uses
  the old path. The server side, the panel and the tests are ready for it.

## Phase 6 — 3.67.1: config downloads by header (done)
- `/api/config/<uid>/<proto>[/<extra>]` takes the subscription code from `X-Kanki-Sub` (or `Authorization: Bearer`)
  when `?sub=` is absent (app 1.45 never puts the code in a URL); the account must match the path's id; sealed
  answers use the same code. Tests: header ok, wrong code / other account's id / no code refused.

## 3.87.0
- Released as 3.87.0 (servers only update to a higher version; the 4.0 work had shipped as 3.85.3).
- x25519-dalek 3 (curve25519-dalek 5.1, RUSTSEC-2026-0620 gone); chrono dropped for `util::civil`/`unix_of`; rcgen test-only. `cargo audit` clean.
- install.sh `tune_net`: one /etc/sysctl.d/99-kanki.conf (backlog, UDP buffers, conntrack_max, fq+BBR when the kernel takes them), fails loudly; kanki-tunnel's agent install writes the same.
- 3.87.1: connection limit in `src/vpn/connlimit.rs`: blocked devices in ipsets `kanki-lim-{wg,awg}{4,6}` (hash:ip,port, swapped in atomically), `KANKI-LIMIT` holds one fixed rule per core; ipset comes from install.sh or `sys::apt_ensure` (shared with ufw/certbot). An old per-device chain is replaced on the first round.
