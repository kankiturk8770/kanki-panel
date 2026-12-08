# Refactor plan: tunnel extraction, cleanup, unified cores (panel 4.0)

Decisions from the owner (2026-12-08):
- `kanki-tunnel` is emptied and rebuilt from the panel's Rust tunnel code (BackPack wrapper removed).
- Tunnel kinds kept: `tcp`, `wss`, `kcp`, `hq`, `h2`, `game`, `faketcp`, AmneziaWG, kernel forward (NAT/GRE).
  Dropped: `tcpmux`, `ws`, `quic`, `cdn`, `dual`, KANKI-UP (udp2raw), Hysteria2 tunnel.
- Kanki DNS (panel, node, relay, subscription) and Iran Xray are deleted outright.
- One clean subiran stays on the panel/node side; the firewall guard lives on the node.
- Android app is not touched: every endpoint and JSON field it reads stays (tolerant readers already accept a missing `dns`).

## Target architecture

```
                 admin UI / bot / app
                        |
                  kanki-panel  (users, plans, quotas, devices, traffic, subscriptions, nodes, cores, backups)
                   |        \
  signed node API |         \ tunnel API v1 (bearer key, TLS)
                   |          \
              kanki-node        kanki-tunnel controller  (agents, routes, status/metrics; own SQLite)
       (Xray · Hy2 · WG · AWG,          |  signed agent API (per-agent token, HMAC, enrollment by join token)
        fw guard, subiran relay)  kanki-tunnel agent (Iran entry / foreign exit; engines + transports)
```

The panel knows routes only as data from the API: `{id, entry_agent, exit_agent, transport, ports, status}`
and agents as `{id, name, ref, public_host, version, online}`. `ref` links an agent to a panel node id, so the
panel resolves "Iran entry for node X port P" from the route list. No engine type, spec or transport code
stays in the panel.

## Phases (each one leaves every repo building, lint-clean and tested)

| Phase | Repo | Content |
|---|---|---|
| P1 | panel | Delete `src/dns`, `assets/dns`, `05-dns.js`, DNS routes/settings/firewall/certbot/access refs and the `dns` subscription block; delete Iran Xray deploy on tunnel servers; delete legacy VIP-tunnel / old relay / retired-core cleanups and `backup/vip-tunnel-*.tar.gz` |
| P2 | tunnel | New Rust crate: `engine`, kept transports, `awg`, `kfwd`, `probe`/`quality`/`meter`, `agent` (enrolled), `controller` (API v1, SQLite), `run <file>` standalone mode, `install.sh` (controller / agent) |
| P3 | panel | Delete `src/tunnel`; add `tunnelapi` client (config `TUNNEL_API_URL`, `TUNNEL_API_KEY`); rewire `twin`, `subiran`, `mtu` (chain-MTU removed), `monitor`, `servers`, `backup`, panel UI; `kanki-panel tunnel-export` writes old tunnels for `kanki-tunnel import` |
| P4 | panel | One core table per node: Xray, Hysteria2, WireGuard, AmneziaWG, each with installed / enabled / port / config, applied independently (one failing core never blocks the others) |
| P5 | panel | Subscriptions built from enabled cores + plan permissions; WireGuard only through tunnel entries; AmneziaWG direct and tunnel; duplicate variants removed (app endpoints kept); one subiran setting block |
| P6 | panel + tunnel | Installer: panel-only / node (signed join) / tunnel controller / tunnel agent enrollment |

Status (2026-12-08): P1–P6 done (see STATE.md).

## Contracts kept
- App: `/sub/me[/kind]`, `/sub/h/<hash>`, `/sub/<code>`, `/api/config/<id>/<proto>[/qr|/uri]`, `/api/app/*`, headers
  `X-Kanki-Sub`, `X-Kanki-Device`, `X-Kanki-Seal`. JSON readers are tolerant; removed fields are optional on the app side.
- Node API (signed) unchanged except the removed DNS/Xray-on-tunnel-server blocks.
- Database: user/plan/order/traffic tables untouched; obsolete settings keys are left unread (no destructive drop).

## Migration of a live fleet
1. Install the tunnel controller (`install.sh` → tunnel controller), note its API key.
2. On the old panel: `kanki-panel tunnel-export > tunnels.json`; on the controller: `kanki-tunnel import tunnels.json`.
3. Re-enroll each tunnel server with `install.sh` → tunnel agent (join token from the controller).
4. Update the panel; set `TUNNEL_API_URL` / `TUNNEL_API_KEY`. Tunnels on dropped transports are imported as the nearest
   kept one (`tcpmux`/`quic`/`dual` → `hq`/`h2`, `ws`/`cdn` → `wss`, KUP/Hy2 → `game`).

Old tunnel agents stop getting specs from a 4.0 panel: step 3 must happen in the same window.
