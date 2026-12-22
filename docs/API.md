# REST API (4.3.0)

Auth header: `Authorization: Bearer <token>`. Create tokens in **Security > API tokens** and pick scopes:
`users:read`, `users:write`, `nodes`, `settings`, `backup`, `admin` (everything).

## Users
| Method | Path | Scope | Body / notes |
|---|---|---|---|
| GET | `/api/overview` | users:read | counts, online, per-protocol totals |
| GET | `/api/users` | users:read | list |
| POST | `/api/users` | users:write | `username, traffic_limit_gb, days or expires_ts, max_connections, protocols[], nodes[], notes, count` |
| PUT | `/api/users/:id` | users:write | same fields + `add_days`, `add_gb`, `enabled` |
| DELETE | `/api/users/:id` | users:write | |
| POST | `/api/users/:id/:action` | users:write | `extend {days,gb}`, `reset`, `toggle`, `enable`, `disable`, `regen` |
| POST | `/api/bulk/users` | users:write | `{ids:[..], action, days?, gb?, tier?}`: at most 1000 positive ids (a repeated id is changed once); the action (`extend`, `reset`, `toggle`, `enable`, `disable`, `regen`, `delete`, `upgrade`) and `tier` are checked first, `400` changes nobody |

Protocols: `wg`, `awg`, `hy2`, `xray`. Empty `nodes` = every node that accepts unassigned users.

## Nodes
| Method | Path | Scope |
|---|---|---|
| GET / POST | `/api/nodes` | nodes |
| PUT / DELETE | `/api/nodes/:id` | nodes |
| POST | `/api/nodes/:id/{toggle,drain,maint,sync,health,repair,update}` | nodes |
| POST | `/api/nodes/:id/assign-all` | nodes | node accepts unassigned users and is added to every user that has a node list |
| POST | `/api/nodes/:id/unassign-all` | nodes | the reverse (not allowed for `local`) |

Public (no auth): `POST /join/register` with `{token, node_token, address, endpoint, insecure, name}`. Called by the installer with the server's own token (its command in Servers); the panel checks the node answers on `address`, adds it and burns the token.

## Settings & backup
| Method | Path | Scope |
|---|---|---|
| GET / PUT | `/api/settings` | settings |
| POST | `/api/backup` `{passphrase}` | backup |
| POST | `/api/restore` (file body, headers `X-Passphrase`, `X-Full: 1`) | login session |
| GET / PUT | `/api/tgbackup` `{on, at "HH:MM" (Iran time), pass + current}`, POST `/api/tgbackup/send` | backup |
| GET / PUT / DELETE | `/api/app-msg` — PUT `{text (max 500), minutes (0 = until removed), users ("" = everyone, or usernames separated by commas)}` | settings |

## System
| Method | Path | Scope | Notes |
|---|---|---|---|
| GET | `/api/system` | admin | cpu %, load, memory, disk, uptime, service states |
| GET | `/api/live` | admin | `ts` (ms), `cpu_total` / `cpu_idle` (cumulative jiffies), `mem_*`, `swap_*`, `iface`, `net_rx` / `net_tx` (cumulative bytes), `tcp_est`, `tcp_listen`, `udp`, `load`, `cores`, `uptime`. Rates = difference between two samples |
| GET | `/api/logs?src=all&n=300` | admin | live log from journald. `src`: `all`, `panel`, `wireguard`, `amneziawg`, `hysteria2`, `xray`, `tunnel`, `web`, `node`, `system` (everything the machine logs). Returns `{src, lines:[{ts, p (priority 0-7), u (unit), m}]}` |
| POST | `/api/logs/clear` | login session | `{server: "local" \| <id> \| "all"}`: empties the logs of a server, or of every one: its journal and its log files |
| POST | `/api/services/:name/:action` | admin | `name`: `wireguard`, `amneziawg`, `hysteria2`, `web`, `panel`, `node`. `action`: `start`, `stop`, `restart` (`web` / `panel` / `node`: restart only) |

## Public (no auth)
| Path | What |
|---|---|
| `/sub/h/<hash>[?format=…]` | the account's link (`link` of a user): a browser gets the account page, an app its configs in the form it reads (known by its User-Agent). `format` names one: `links` (base64), `plain`, `clash`, `singbox`, `xray`, `wireguard`, `amneziawg` (one .conf, or a zip), `page`. Headers: `Subscription-Userinfo`, `Profile-Title`, `Profile-Update-Interval`, `Support-Url`, `Profile-Web-Page-Url`. `404` for a Kanki VPN account, whose `link` is empty: it has only `code` |
| `/sub/kanki-<id>-<code>` | the same, with the code (older links with another prefix keep working) |
| `/sub/…/v2l/<n>`, `/sub/…/v2l/<n>/qr` | the n-th V2Ray config of the account and its QR code; `/sub/…/v2all`: all of them, one a line |
| `/sub/kanki-<id>-<code>/raw` | base64 list for v2rayNG / Hiddify |
| `/sub/kanki-<id>-<code>/json` | JSON for apps; `app_msg` is `{id, text, until}` (unix seconds, 0 = no end) while an app message is active for this user, else `null`. The same JSON is inside the subscription page (`<script id="data">`) |
| `/api/config/:id/{wireguard,amneziawg,hysteria2}?sub=..&node=..` | config file; add `/qr` or `/uri` |

## Servers and cores (scope `nodes`)
| Method | Path | Notes |
|---|---|---|
| GET | `/api/servers` | every server: `main` and `cdn` address, agent, VPN part, `switches.cores.<core>` = `{can, on, why, installed, setup}`, ports |
| POST | `/api/servers` `{name, loc: iran\|abroad, domain?, cores[], firewall?}` | a new server and its one command (login session) |
| PUT | `/api/servers/:key` `{name?, loc?, addr?, cdn?, ssl?}` | `addr` = the main address, `cdn` = its domain behind a CDN; tunnels dialed at the old one follow |
| DELETE | `/api/servers/:key?tunnels=1` | the whole server; without `tunnels=1` a `409` lists the tunnels that would go with it |
| POST | `/api/servers/:key/cores` `{wg?, awg?, hy2?, xray?: bool}` | switches cores; one that is not there is installed alone |
| POST | `/api/servers/:key/ports` `{wg?, awg?, hy2?}` | moves a port; the old one closes |
| POST | `/api/servers/:key/upkeep` `{what: os\|reboot\|deps}` | operating system updates, a restart, Caddy and Hysteria2 (login session) |
| GET | `/api/firewall` | every server's firewall: `want, on, confirmed, active, note, ports [[rule, [reason]]], unused, manual` |
| POST | `/api/firewall/guard` `{on}`, `/api/firewall/:id/guard` `{on}` | all servers, one server (login session) |
| POST | `/api/firewall/:id/close` `{rules: ["8443/tcp"]}` | closes ports nothing uses (the server checks each one again) |
| GET | `/api/ports` | `{used: [{server, port, udp, kind, id, name}], free: {wg, awg, hy2, xray, tunnel}}`: every held port, and a free one for each thing |
| POST | `/api/update-all` | the panel, every server, their cores and kanki-tunnel |
| GET | `/api/update/check?cached=1` | `{current, latest, available, servers: [names on an older version], error}` |

## The log (scope `admin`)
`GET /api/events?limit&level=1|2|3&sid&open=1&before` → `{open, events: [{id, ts, last, n, level, server, sid, kind, args, open, closed}]}`;
`args.after = {what, secs}` is what was done to that server just before. `DELETE /api/events` removes the ones that are over.

## Tunnels (scope `nodes`)
Tunnels live on the kanki-tunnel controller; the panel passes changes on.

| Method | Path | Notes |
|---|---|---|
| GET | `/api/tunnels` | `{configured, error, servers, tunnels, routes, strays}`; `strays`: agents whose server was deleted, with the tunnels that still name them |
| POST / PUT / DELETE | `/api/tunnels`, `/api/tunnels/:id` | the controller's fields; `via`: `main` or `cdn` = which address of the listening server is dialed (`cdn`: WSS on 443, 2053, 2083, 2087, 2096 or 8443) |
| POST / DELETE | `/api/tunnels/agents/:sid/join`, `/api/tunnels/agents/:sid` | a server's install command, its removal (a stray one goes with its tunnels) |
| GET / PUT | `/api/tunnel-api` `{url, key, pin}` | the controller |

## v2.5 additions
| Method | Path | Notes |
|---|---|---|
| PUT | `/api/plans/:id` `{active?, toman?, name?}` | show / hide or edit a plan |
| GET / POST | `/api/discounts` `{code, percent, uses, hours}` | list / add codes (`hours` 0 = no end) |
| DELETE | `/api/discounts/:code` | remove a code |
| GET / POST | `/api/campaigns`, PUT / DELETE `/api/campaigns/:id` `{act: start\|stop}` | occasion campaigns (scope `settings`) |
| GET / PUT | `/api/channel` | smart channel settings: `on, id, hours, kinds, sign, code, auto_offer` |
| POST | `/api/channel/preview` `{kind}` | build a post (`auto` or a kind) without sending |
| POST | `/api/channel/post` `{text, kind?}` | publish to the channel |
| POST | `/api/db/clean` | clean and compact the database |


## Server roles, user tiers, Xray CDN address (Phase 1)
- Server role: `POST /api/servers/:key/role` (scope `nodes`) `{"role": "gaming" | "antifilter" | "hybrid"}`. `gaming` runs only WireGuard; `antifilter` only Xray, Hysteria2 and AmneziaWG; `hybrid` (every server from before) runs everything. A core the role does not run counts as off (no service, no link); switching it on answers `409`. Servers (`GET /api/servers`) show `node.role`; `core_off` is the effective list.
- User tier: `tier` on `POST /api/users` and `PUT /api/users/:id`: `v2ray` (Xray + Hysteria2), `gaming` (WireGuard + AmneziaWG) or `combo` (everything). A new user with a tier and no `protocols` gets that tier's protocols. Users show `tier`. Existing accounts got the tier their protocols already made.
- «Give everyone» `POST /api/protocols/:proto/assign-all` (scope `users:write`) only adds the protocol to users whose tier has it. One user's own protocols can still be changed by hand.
- Bot purchases: a plan enables only its tier's cores. A renewal stays in the account's own tier (a trial takes any plan): the bot lists only that tier's plans and refuses another tier's; moving to another tier is the upgrade.
- Xray inbound `cdn_address` (in `POST /api/xray/inbounds`): a domain behind the CDN or a clean CDN IP (then the CDN domain comes from `host` or the server's CDN domain). When set, every link, subscription line and client config of the inbound dials it; only CDN-capable inbounds (WS / HTTPUpgrade / XHTTP / gRPC, CDN ports, not REALITY / Shadowsocks) take it. `cdn_only` (3.85, needs `cdn_address`): the agent lets only Cloudflare's addresses reach the inbound's port, and only then does Xray take the user's address from `CF-Connecting-IP`.
- `GET /api/xray/inbounds/:id/client/:uid` (scope `nodes`): `{link, config}`, the share link and the full Xray client config of one inbound for one user. `POST /api/xray/keys` also returns `short_ids` (2, 4, 8 and 16 hex digits) and a `uuid`.
- Subscriptions `/sub/<code>/v2`, `/xray`, `/raw`: for accounts with Xray or Hysteria2 the first line is a status entry whose name shows the remaining volume and days (refreshed on every update); headers `subscription-userinfo` and `profile-title` (`base64:` of «panel name · user»). `/sub/<code>/xjson`: every Xray link as a full client config (JSON array).

## Phase 2 additions
- `POST /api/servers/:key/cores` (scope `nodes`) `{"wg"?, "awg"?, "xray"?, "hy2"?: bool}`: switches the given cores of one server at once (all checked first, `409` with the reason when one cannot run there). A core switched off keeps its settings (Xray inbounds, the DNS entry); Xray and DNS switched on for the first time get a server entry with nothing to type. `GET /api/servers` gives each server `switches: {role, cores: {core: {can, on, why}}}`. `POST /api/servers` takes `xray` and `dns` in `cores` too.
- Server roles: `gaming` now runs AmneziaWG as well (WireGuard, AmneziaWG). New servers stay `hybrid`; the per-core switches are the normal way to choose what a server runs.
- `GET /sub/<code>/v2qr`: QR code (SVG) of the combined V2Ray subscription link (accounts with Xray or Hysteria2).

## 3.89.0 changes
- The Kanki app sells nothing by itself: `POST /api/app/orders`, `/api/app/quote`, `/api/app/orders/:id/status`, `/api/app/toman-intent` and `/api/app/toman-intent/status` are removed (`404`); the catalog's `ton_enabled` and `toman_enabled` are always `false`. Every purchase and renewal is made in the bot, with every way of paying the bot has.
- `POST /api/app/renew` `{activation_code, device_id?}` (rate limit `app_order`, 20 in 10 minutes): `{bot_deep_link: "https://t.me/<bot>?start=rn_<22 letters and digits>", expires_at}`. The token works once for 30 minutes and is bound to the code's account (and to the app trial's offer of `device_id`); `400 invalid_body` / `invalid_device_id`, `403 sales_closed`, `404 unknown_activation_code`, `503 bot_unavailable`. The bot opens on that account's renewal plans; the account's owner never changes.
- Bot `/start buy`: the shop, as the «buy» button.

## 3.85.0 changes
- App orders: `POST /api/app/orders/:id/status` `{device_id}` (was `GET`): answers only the device that made the order; any other device, or the id alone, gets `404 unknown_order`. A paid order shows the account's code for a day after delivery.
- Mini app admin: `POST /tg/api/admin/ask` `{key}` and `POST /tg/api/admin/preview` (were `GET`) need the `X-Tg-Nonce` header (16–64 of `A-Z a-z 0-9 _ -`), used once: a repeated nonce gets `409`. `GET` answers `405`.
- Mini app `POST /tg/api/buy`: a renewal (`renew`: one of the buyer's own accounts; anyone else's is refused) with a plan (`pid`) or a custom plan (`svc`) of another tier gets `409` before anything is made; an upgrade is the way to another tier.
- `POST /api/servers/:key/ports` is the one route that changes a server's WireGuard / AmneziaWG / Hysteria2 ports (`/api/node-ports/:id` is gone). A port that does not come up is put back and the answer says so.
- `POST /api/protocols/:proto/assign-all` / `unassign-all` change every account in one transaction (`500` changes nothing).
