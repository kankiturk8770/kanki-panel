# STATE

## 4.6.8 — AmneziaWG: whole packets through a tunnel, and an update that never costs a server its module
- `vpn/mtu.rs`: a config and an interface never go below 1280 (`MIN`). What a sync says for `wg0` / `awg0` can (`Plan::tcp`, AmneziaWG's random bytes counted): then only TCP is clamped to it, both ways (`mss_rules`), as a packet that may not be cut would not get into a smaller interface. An agent older than this leaves such a size alone.
- `install.sh`: `renew_amneziawg` = `awg_source` (PPA, headers of the running and the next kernel) → `awg_fits` (builds a copy in a dkms tree of its own; where that fails the package is held back and nothing changes) → `awg_install` → the module is exchanged. `awg_dkms` writes `/etc/dkms/amneziawg.conf` first: Ubuntu's 5.15 kernels before 5.15.0-94 need it, and a package that 4.6.7 left half installed is finished with it by the first apt call. `os_upgrade` goes the same way.
- `renew_due`: a failed update is tried once a day, and at once by a new version of the program (`version` in `setup::Job`'s state). `scripts/old_kernels.sh` (`live.yml`, Ubuntu 22.04) builds the PPA's package for 5.15.0-25 and 5.15.0-91.
- `vpn/awgconf.rs` `DATA_PAD`: `S4` of a new set is 12 to 20, what a config of 1280 leaves free in an AmneziaWG link of the default size (`tunnelapi::AWG_MTU`). 4.6.7 went up to 24; servers that have it keep it, a change would cost every customer a new file.

## 4.6.7 — AmneziaWG 3.1 by itself, three kinds of trial, the update message
- `vpn/awgconf.rs`: `fresh(3)` = the official 3.1 set (H1 to H4 = 1 to 4 only together with `HeaderProtectionKey`). `newest()` / `level()` are measured again when another module or `awg` is running. `vpn/awgsign.rs` makes I1 and I2 (`quic`: a real Initial, RFC 9001, coalesced with 0-RTT; `dns`, `stun`), the same ones for the same key and site; `corecfg.rs` `awg_sign` empty = automatic = QUIC from generation 2 on.
- `servers/awgset.rs` `renew_awg_loop`: a server of level 3 or more with older values gets `fresh(3)` once (`awg_settled`), `take_news` tells the owner once (`awg_news`). `servers/cores.rs` `renew_amneziawg` updates the packages (install.sh with `KANKI_AWG_RENEW`), at most once a day; the module is never taken out while another interface uses it.
- `bot/sales/trial.rs`: a trial is an account of one tier with `notes = 'trial'`; `bot_users.trial_used` = had one. `mig_467_trials` cleared it once. Each kind has its size (`trial_<tier>_mb`, `trial_<tier>_hours`); a change of kind takes the new one's (`as_kind`). It goes `TRIAL_KEEP_SECS` after its end. `admin_trial.rs` = the owner's page.
- `bot/sales/carried.rs`: `/start off_<CODE>` keeps the code with the person (`bot_users`) and every price asks `with_carried`; `deal.rs` stays the one place that says what a code gives.
- `bot/sales/refresh.rs`: `notices` / `notice_to`; `upd:go:<id>` writes a message once, `tell_notices` marks before it sends. Whoever adds a way to deliver a service adds its steps in `steps` and its button in `upd_message`.

## 4.6.6 — nobody closes a port alone, nothing is half done, and people in two columns
- `fw/`: without `fw.json.lock` nothing is changed: `sync`, `close_unused`, `guard_tick` and `report` leave the round and put it into `fw/left.rs` (`Left`); `again_loop` (panel and agent) takes it up every `AGAIN_SECS`. Every ufw call goes through `ufw.rs` `ufw()`.
- `db/accounts.rs`: whatever reads an account and writes what follows from it (`create_user`, `promote_trial`, `renew_plan`, `gift`) runs in `immediate` (`BEGIN IMMEDIATE`), never in `with`. `finished_trials` reads the open orders once; orders that do not read = no trial is taken.
- Online: `live::snapshot(app)` is made once per answer (`UserViewCtx.live`). Lists, the overview, the trials and the account page run off the async workers (`users.rs` `off_workers`). `sub_page_of` reads the usable servers and the V2Ray links once (`Usable`).
- Written once a minute: `last_seen` of who is online (`status.rs` `note_seen`, all in one transaction; whom `usage::count_report` counted has it already) and an app's last visit (`subscription/noted.rs`, forgotten when the account or its code goes).
- `servers/ports.rs` `tunnel_needs`: an AmneziaWG tunnel of kanki-tunnel 4.3.5 takes its UDP port on both ends, a wrapped one the link port and the port of the wrap too. `tunnel_fits` counts what the present config names as well (an older controller names one end).
- Page: every account is online or offline, and «Finished» is whoever is not active (`ustate != 'active'`, a disabled one too). People stand in two equal columns from 620 px (`.uchips`, `.trls`, `.trul`, `.ugrid2`, `.ckrow.two`; `panel-audit.js` measures it), a page is at most 1120 px wide (`.ku`).

## 4.6.5 — the tunnel's ports are read once, under its lock
- `util::SharedLock` (`LOCK_SH | LOCK_NB`): `fw::tunnel_wants` takes kanki-tunnel's `fw.json.lock` before its state, as the tunnel does with ours, and whoever closes ports or turns the guard on (`sync`, `close_unused`, `guard_tick`) holds it to the end. Neither side waits for the other's lock, so they cannot block each other. Lock busy = the ports are unknown = nothing is closed and the guard is not turned on this round.
- `labeled_with`, `needed_with`, `unused_with` are handed the tunnels' ports. They read them again by themselves: when that second read failed, every tunnel port counted as needed by nobody. `report` and `udp_in_use` only look: one read, no lock (`tunnel_ports`).
- `awgconf::check_set` refuses `RandomTrailers = on` with a range in H1 to H4 (3 to 8 % loss in amneziawg-go). `fresh` never makes it.
- Lists: `users_json` reads what is not in a user's row once (`UserViewCtx`: `sub_origin`, `after_limit_all`, `devices::all_by_user`); `GET /api/users` runs off the async workers. Something new in `user_json_with` that asks the database per user belongs in `UserViewCtx`.
- Round: `Db::node_peers` = a server's peers in one query, private keys not read. `desired_for` hands them on, `Tally::count` counts by them; only a user who is new on the server goes through `ensure_peer`.
- `PRAGMA synchronous=NORMAL` (WAL): a crash of the panel loses nothing; a power cut may take back the last seconds, never half a change. `TOUCH_EVERY` (60 s): `sessions.last_seen` and `api_tokens.last_used` are written once a minute, so a session ends up to a minute earlier than its idle limit after its last request.
- `release.yml`: every cargo command with `--locked`, and `cargo audit` before the tests.

## 4.6.4 — an app's ping is no device
- `places::Real` (WireGuard, AmneziaWG, and Hysteria2 of a node from before 4.3): a key is in use after `IN_USE` (24 KB) without a pause of `NEW_AFTER`, or when data was noted `NOTED` (3) times at least `NEXT_AFTER` (20 s) apart, which is an idle phone's keepalives. The app's series is 20 to 40 handshakes, up to 12 KB.
- `hy2meter::Device::in_use`: `PING` = 16 KB since the login; a login that was over within `BRIEF` seconds, moved less than 64 KB and has been quiet for 30 s is not reported any more. This runs on the node: a server counts right once it runs 4.6.4 itself.
- `xray/panel/status.rs`: `Flow` = a user's traffic on a server in one stretch (bytes, reports). `Flow::real` = 16 KB, or 3 reports over 25 s; the tunnel's device (`UNLISTED`) needs it, and an address needs it once (`Addr::real`, set in `note_ips`) together with being used again `GOES_ON` seconds after it came or being the only network listed. It lasts until the address was not listed for `IP_FRESH`.
- `Db::conn_limit_on` and `User::places` = how many devices an account may have now: the round (`sync`), the app's and the page's `max_conn` and the bot's account card all ask them (0 = no limit, also while the switch is off). `users.max_conn` is what was sold, for the admin.

## 4.6.3 — deleted is deleted, at once
- `agents/removal.rs`: only a connected server (heard from within `CONNECTED_SECS`) gets a tombstone (`tun_removed`, `tun_removed_tok`), so its agent can be told a signed «gone»; it goes `REMOVED_SECS` after the agent was last heard (`removal_loop`). Of one that is off nothing is kept, but its bare id while the tunnel controller may still have it (`tunnelapi::may_have`; `tunnelapi::sweep` works by it). After that a report of the server gets 404 and removes nothing there. The VPN part is asked once (`spawn_node_removal`); `nodes_leftover` is no more.
- `servers::purge_server` puts what left the panel (`cleanup::Gone::parts` before and after) into the removal; `17-removals.js` shows it in a window when the server is off. A new kind of thing kept by server belongs in `parts` and in `PART` there.
- `certbot::delete_files` deletes a certificate without certbot; `subiran::pass::relay_gone` has the panel let the relay's go at once.
- `auth::forget_servers` (called by `cleanup::forget_gone`): the audit names no server that is not in the panel (`SERVER_PATHS`), nor the address a deleted one joined from; the chain is built again, a break stays a break. `cleanup::unnamed` does it for the request that deletes. A new route that names a server belongs in `SERVER_PATHS`.

## 4.6.2 — what is deleted is gone, from 0 to 100
- `panel/cleanup.rs`: `forget_gone` = the one list of what the panel keeps by a server's id (settings, users' lists, Xray entry / inbounds / rules / WARP accounts, subscription relay, orders, counters, history, pins, events). Every way of deleting ends in `forget_server(app, &Gone)` (`Gone::of` is read before), a deleted part (Xray, an inbound) in `tidy`, and `sweep` runs the same at start and daily. `Live::read` fails instead of taking a list that cannot be read for «no server». A new per-server store belongs in `forget_gone`.
- `leave_addresses`: an endpoint, the default address or an inbound's link address that led to nothing but the deleted server goes back to the server's own (event `own_address`); one that another server still uses or that resolves to one stays.
- Events: `events::keep_only`; a deleted tunnel's rows go when the controller's list no longer has it (`tunnelapi::forget_tunnels`). `tunnelapi::sweep` takes the agent of a server deleted here off at once, with its tunnels. Report bot: `monitor_gone.rs` ends the alert of what was deleted.
- «Cannot be read» is never «nothing»: a setting kept as JSON goes through `Db::read_json` (Err = it is there and does not read), `json` (default, logged) and `save_json` (never written over then); accounts and servers through `read_users` / `read_nodes`. The start stops on an unreadable big setting (`panel/stored.rs`) or key (`creds::kept_key`), a round of `sync_all` asks no server, a report gets 503 (the server keeps what it runs), and counting goes on from now (`counted::cursor`). Anything new follows this.
- `fw/`: `ufw_status` is a Result: a ufw that does not answer is not one that is off (the guard took it for that and opened the server). A rule it did not take is asked for again after `AGAIN_SECS`. `tunnelapi/copy.rs`: readings of the controller are numbered, an older answer never replaces a newer one. `App::traffic` holds the servers' network counters. `xray::deploy` holds the API lock only while it touches Xray. `selfup::keep_prev`: the same program put in twice keeps the way back.
- What a server reports is not trusted by the page: `agents::firewall::clean`, `kBadge` escapes; `panel-pages.js` opens every page once more with hostile texts.
- Names: `util::addrs_of` (direct, exitgeo, auto_link) says a failure once per change, not every round. `certbot::forget_relayed`: the panel's certificate of a former relay domain goes. `xray::panel::rule_on`: a server's config names its own inbounds only, so deleting another server's restarts nothing here.
- On the deleted server: `admin/leftover.rs` (rules: `isolate` / `connlimit` / `mtu` `::clear`, `hy2conf::hop(None)`; web server only when it serves the node alone; users, group, `HARDENED` drop-ins). Its certificate: `domain::served` (hook + settings) says what this server shows, `certbot::forget` deletes only what Kanki took (`.ours`, its webroot, or install.sh's pre-hook) and nothing that is still shown.
- Hysteria2 sessions: `hy2meter` keeps the pass each device came in with; one whose pass is no longer the account's is closed (`to_end`), also after the agent started again (`started_with`). Links: `sublink::Index` reads the accounts again at once when `txn::codes_made` says a code was made, and only then or when 5 s old.
- `sys::group_pid`: only a missing or empty cgroup means «stopped»; anything unreadable asks systemctl.

## 4.6.1 — what the servers and the panel say to each other
- `nodecall.rs`: a node's answer is read up to `NODE_ANSWER_MAX` (64 MiB, what an agent signs at most) and dropped there; before, a server that was taken over could fill the panel's memory within the time limit of a sync.
- `sign::refusal_words`: a refusal is told with its reason on both sides (the panel's events and log, the agent's journal). A clock more than 5 minutes off is named; it read «the answer is not signed», or only «401». The reason is for reading: an unsigned refusal still counts for nothing.
- `agents/ktupdate.rs`: kanki-tunnel's program is taken only with its signature (`release::TUNNEL_KEY`, the same key as `KT_PUBKEY` in its install.sh) and never an older one: the panel checks on download, every agent again before it installs. `resume`: an update under way whose signature this panel does not hold is fetched again at start. A new key: the panel's release first, then kanki-tunnel's.
- `report.rs` `sealed_json` / `agent.rs` `open_answer`: the answer to a report is sealed with the server's token when the agent asks for it (`"seal": true`, inside the signed report); it holds the Xray users' keys, and on the reserve address (`cdn.rs`) the CDN opens the TLS. The report itself (state, traffic by user number, log lines) is only signed.
- `sign::SIZE`: a node reads more than 2 MB only when the panel signed for that size beforehand, up to `NODE_SYNC_MAX` (32 MiB); a sync of some 6000 users ended at 2 MB before.
- `App::http_insecure` (a client that checked no certificate, used by nothing since the pins) is gone.

## 4.6.0 — the panel in one design, phone first
- One of each control, in `02-controls.js`: `k-select`, `k-tabs`, `saveBar` (shown only while something is not saved), windows (`modal` = `.mh` · `.mbody` · `.mfoot`; `#ask` is a layer of its own), `kAsk`/`kPrompt`, `kMenu`, `kBadge`, `kTech`/`kCopy`. No native `<select>`, no second save button, no browser question: `panel-pages.js` fails on each.
- Look: `assets/panel/css/{1-base,2-parts,3-pages}.css` (`PANEL_CSS` in `api/page.rs`), script: `assets/panel/js` in name order (`PANEL_JS`), a page or a window a file. A page adds only what no other has; the rest is `kPanel`, `kRow`, `kFold`, `setf`/`inField`/`swField`.
- One place for each thing: a user's tier in the edit form, the direct domains in Settings ← Addresses, inbounds in their own tab, cores on/off in «همه‌ی هسته‌ها».
- Bots: `POST /api/bot/pause?bot=mon` stops the report bot and keeps its token (`mon_paused`, `bot/monitor.rs` `awake()`); `/api/overview` has `trial_protocols` (why a core has more accounts than users).

## 4.5.3 — a reboot opens nothing, and nobody is shut out for another's port
- `vpn/kept.rs` = what a server keeps of the last sync (`last-sync.json`) and how it comes back without the panel: isolation → block list → hop ports → per interface MTU, then keys. `xray::heal_guards` puts both Xray guards back (`guard::heal`, one mutex), at the start and with every `status()`.
- Device limit: an endpoint that is a tunnel's (private, or an address of ours: `agents::own_ips`) is one device and never in the block list (`connlimit::own_address`). `hy2meter::Door` = one `/online` list for all logins (1 s fresh, 30 s as a fallback).
- Firewall: `fw::tunnel_wants` is None when kanki-tunnel's state does not read (`.bak` first): nothing is closed then. `fw::udp_in_use` = every UDP port taken here, ranges too; `hy2conf::hop` leaves those out and stands last in PREROUTING.
- Services: `Restart=on-failure` + `RestartForceExitStatus=0` (`admin::SERVICE_RULES` = install.sh `unit_file`); the program restarts itself through systemd (`util::restart_me`), so `RestartSteps` counts crashes only. The tests in `core/setup.rs` hold install.sh and the program together (unit, Hysteria's drop-in, certificate hook, `update`).

## 4.5.2 — back to 4.5.0
- The nine commits of 4.5.1 (`f21a109` to `6425321`) are reverted whole; the code is 4.5.0's and the work stays in the history.
- `db::migrate::migrate_labels_back`: where 4.5.1 ran (mark `plan_labels_v2`), its plan label is taken back once and the mark goes.

## 4.5.0 — configs named by country and number, an MTU that fits every tunnel
- `panel/api/v2.rs` = the one list of an account's V2Ray configs (Xray and Hysteria2) for the subscription, the page, the bots and the app: `v2_confs` groups by country, straight → CDN → tunnel, numbered on: `🇸🇪 Sweden · 1`, `… · 4 (🇮🇷 Tunnel)`, `… (CDN)`, the admin's own name of an address as `(note)`. `xray/panel/links.rs::links_meta` only says where each link goes (`LinkMeta`); `client::with_name` writes the name into a link.
- `vpn/mtu.rs`: a config through an AmneziaWG or GRE tunnel fits that tunnel too: `tunnelapi::narrowest` over every way that brings the port, from the `mtu` both ends report (kanki-tunnel 4.3; before it, the setting or 1360, wrapped 1500). The report names the tunnel that sets the limit. The tunnel form leaves the MTU empty = automatic.

## 4.4.0 — a lean bot, one place for gifts, one receipt at a time
- `src/bot/sales/` (module `crate::bot`): one file a task, `Bot` in `mod.rs` is the state they share. Buying: `buy` (menus, invoice) → `checkout` (`METHODS` card/ton/stars) → `receipt` | `ton` | `stars` → `order` (`new_order`, `decide`) → `deliver` (one transaction). `callback.rs` = every button, `message.rs` = every text; owner: `admin.rs` (menu, `CHANGES` → audit `telegram:<id>`), `admin_{money,users,plans,settings,look,guides}`, `apps`, `gift`. Tests: `sales/tests/` by theme; `walk()` taps every button of the owner's and the customer's pages.
- One open receipt: `order::in_review` (an order `pending`) is asked by `shut()` (chat), `miniapp::seller`, `on_pre_checkout` and inside `new_order`'s transaction.
- Price: `crate::deal` (`best`, `still_open`, `code_pct`, `refusal`, `spend`): a code or the first-purchase offer, never both, nothing on an upgrade. `orders.deal` = `code:<X>` | `offer`; `discounts.uses_left<0` = no limit, `tg` = one person only.
- Gifts: `gift.rs` (`Draft`, `To`, tables `gifts` / `gift_to`, `tell_gifts` marks before it sends).
- Mini app: `bot/miniapp.rs` (customers only, `Result<Response, Response>` handlers) + `assets/bot/miniapp.{html,css,js}` joined into one page; `scripts/miniapp-audit.js` checks every view and what each button asks.
- Out: `/api/app/*`, `/api/plans`, `/api/discounts`, `/api/campaigns`, `/api/channel`, `/api/app-msg`, `/tg/api/admin/*`, the internal tokens, `api_key`. `db::migrate::migrate_lean` turns paid `app_orders` into `orders` and drops the tables and `GONE_KEYS`; old columns (`plans.usd`, `orders.discount` …) stay unused for a rollback to 4.3. Before the first drop the whole database is copied to `kanki.db.before-4.4` (`clean_db` removes it after 14 days). `core/db/layout_4_2_1.sql` = the tables of an installed panel, for the test of that update.
- Xray ≥ 26.12 takes only flat outbounds: `xray::panel::client::flat` (hand-written ones), `nested` (AmneziaVPN reads the older form); `settings.multiplex` instead of `mux`.
- CI: the build runs `bot_tour` and keeps its messages (artifact `bot-tour`, drawn by `scripts/bot_tour.js`).
- Folders instead of big files: `core/{db,util,fw,certbot}`, `panel/{api,auth,admin,backup}`, `servers/servers`, `subscription/subiran`, `vpn/sync`, `agents`; long tests beside their file (`*_tests.rs`).

## 4.3.0 — nobody is cut off, every core whole, one link for every app
- Device limit: `vpn/places.rs` (pure, `round` / `judge`). Nothing is closed beforehand; more devices than places active together in 3 windows (≥ 25 s) → the newest are closed until a kept one is gone (75 s). `UNLISTED` = Xray traffic without an address. Hysteria2: every login its own id (`hy2meter.rs`, `name~n`). WireGuard: a device = its address (`sync::key_devices`), blocked by ip:port (`connlimit.rs`).
- Accounting: `core/counted.rs` (`Counted{run,users}`): counters are read, never reset, with the process they belong to and the last ones of the one before; Xray over gRPC (`xray/grpc.rs`). The numbers of deleted users rest 600 s; `usage::Fresh` = a server's first report after an account was made is its baseline.
- Servers: `vpn/apply.rs` keeps the last sync on disk (0600) for a reboot; `nodecall.rs` = signed calls. Certificates restart nobody (`certbot::READS_AGAIN`). `core/journal.rs` empties the logs (`POST /api/logs/clear`, other servers through `upkeep::LOGS`).
- AmneziaWG `vpn/awgconf.rs` (every parameter of generations 1–3.1, `servers/awgset.rs` per server, tried on `kanki-try` first); Hysteria2 `vpn/hy2conf.rs`.
- Xray: `src/xray/{live,meter,grpc,guard,install,tool}.rs`, `src/xray/panel/` (`model` data · `inbounds`+`more` · `outs` · `route` balancers, DNS, lists · `warp` · `build` config · `links` · `client` `Link`/`read_link` · `api`). Users, inbounds, outbounds and rules change live (`adu/rmu/adi/ado/adrules`), the rest restarts. `tool.rs` = the pinned Xray as the panel's checker: what it refuses is not saved. UI `03-xray.js` + `15-xray-options.js` (`xf` forms).
- Subscription: `subscription/formats/` (`Format::of_app` by User-Agent or `?format=`; `clash`, `singbox` per version, `tunnel::WgConf` = the only builder of a WireGuard/AmneziaWG config, `zip`). `clientdl.rs`: `/dl/app/<name>`.
- Bots: `fa_digits`/`en_body` on everything read and sent.
- CI: `live.yml` parts cores, wg, awg, hy2, xray, devices-*, admin (`life_live.py`), xray-options, core-options, apps (`options_live.py`, real mihomo and sing-box); `release.yml` asks Xray, mihomo and five sing-box versions about our configs, and runs `kernel_tests.sh` (firewall guard, limit sets, MTU rules as root).
- REALITY needs an X25519MLKEM768 key in the client's greeting (`links::REALITY_FPS`; `support-x25519mlkem768` for mihomo).

## 4.2.1 — port 80 for renewals
- `certbot::keep_port80` (start of the agent and the panel, then every 12 h): firewall owner `cert` = `80/tcp` while a file in `/etc/letsencrypt/renewal` answers over HTTP (`renews_on_80`). Owner `acme` is only for the certificates Kanki takes itself (`.units`).

## 4.2.0 — no music, a new account page, one layout for every bot message, gifts in three taps
- Account link: `api::account_link` (`/sub/h/<hash>`) is the only one, for everything: `api::v2_client` (anything that does not ask for `text/html`) gets the subscription, a browser gets `assets/sub/sub.html`. A strict VIP account has none (404; `user_json.link` = ""), only its code. The Kanki app keeps `app-page.html`.
- `sub.html`: tabs link / apps / configs / Amnezia / WireGuard; configs come from `/sub/:code/v2l/:i[/qr]` when tapped (`link_tags`, `v2_links`), never in the markup.
- Bot texts: `fact()` (one line, one thing), `page()` (title, blocks, call); every message is made with them. Colours: `GREEN` / `BLUE` / `RED`, `STYLE_KEYS`, `paint()` = one colour a row; `ux_once` v13 clears the colours stored for the old layout.
- Gone: audio, `kanki-fx.js`, the panel-wide join token (a server joins with its own token, `JoinClaim`), bulk plans, `/api/sync`, clean-ups of versions before 4.0, unused CSS and translations. `scripts/*-audit.js` fail when sound, a canvas or a second link comes back.

## 4.1.0 — the port book, tunnels that heal, campaigns, a smaller panel
- `servers/ports.rs`: `book` (every `Hold` of every server), `free(app, what)`, `holder`/`refusal`, `tunnel_fits`; `GET /api/ports`. Used by cores, `tunnelapi/routes.rs` (auto port), `xray/panel.rs`, `subiran.rs`; in the page `pbLoad`/`pbHolder`/`xrFreePort` (`03-xray.js`).
- `tunnelapi`: `strays` (agents whose server is gone), `sweep` (24 h, without tunnels), `health_in` = the panel's servers only.
- Xray: `vless_enc` + `enc_private`/`enc_public` (`mlkem768x25519plus`); encrypted links stay out of the AmneziaVPN backup; `relay_of` compares the target.
- Bot, against cheating: `Wait::Receipt` carries its `Quoted` (plan, price, deal); `orders.proof` = one order a receipt, `proof_look` = the same picture again (only told to the admin); `shop::custom_good` in `plan_on_sale`; `users.gift_gb`/`gift_days` (`txn::gift`, `renew_plan`) and `orders.pct` keep gifts and discounts out of `upgrade::basis`.
- Pages: `#bots` (Settings), logs = `logsPanel` on the dashboard (`#dash/logs`; `#logs`, `#bot`, `#plans` lead there), core pages open on their servers. `N()` no longer changes digits.
- Account files: `WgRoute.awg` → `Amz.[Iran.]<CODE>`; `sections.wg` = a plain WireGuard file exists.
- Needs kanki-tunnel 4.1.0 for the healing part; any 4.x agent works with it.

## 4.0.0 — one place for each thing, nothing by itself
- Installs: panel = no core; `core/setup.rs` `Job` runs the embedded installer in the background (`KANKI_ADD_CORE`, `KANKI_DEPS`, `KANKI_OS_UPGRADE`); `servers::missing_cores` → `SyncReq.install` → `cores::install_missing` (one core at a time, failures shown in `switches.cores.*.setup`). Iran = no cores (`access::IRAN_NO_CORES`).
- Addresses: `agents::main_of` / `cdn_of` / `set_cdn` are the only source (Xray's `XServer.cdn` is a copy filled on load); `tunnelapi::follow_address` re-dials tunnels; `routes::set_via` turns `via` into dial/host/sni.
- Firewall: `core/fw.rs` (rules, `reason`, `due`: idle 10 min → closed) on the server, `agents/firewall.rs` (switch, confirm, `/api/firewall`) in the panel, page `05-firewall.js`. UDP 32768–60999 counts only when a config or an owner names it.
- Core settings: `vpn/corecfg.rs` (keys in `api::SETTING_KEYS`), Hysteria2's go out as `SyncReq.hy2_conf` → `hy2::settle` (restart only on change, rolled back when refused).
- `core/events.rs` = the log (looks every 20 s, 3 bad looks open a fault, `after` = what was done before); texts in `06-logs.js` `EV`. `core/selfup.rs` = previous program kept and taken back. `agents/upkeep.rs` = OS updates, restart, deps.
- Plans: `core/plans.rs` (`GONE` = 3 until the last open purchase is over; `plan_was` on orders keeps what upgrades and lists need). Report bot owns faults and the daily backup (`bot/monitor.rs`).
- Tests: `live.yml` = `panel-pages.js`, `panel-audit.js`, `miniapp-audit.js`, `cores_live.py` (real cores on a throwaway machine).

Older versions: `docs/CHANGES.md`.
