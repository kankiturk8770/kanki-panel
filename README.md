# Kanki Panel

A **WireGuard · AmneziaWG · Hysteria2 · Xray** panel written in Rust: one program that is the panel, the agent of every
server and the Telegram sales bot. Tunnels between servers run on their own program,
[kanki-tunnel](https://github.com/kankiturk8770/kanki-tunnel).

## Install
Ubuntu 22.04 / 24.04, as root:
```bash
bash <(curl -fsSL https://raw.githubusercontent.com/kankiturk8770/kanki-panel/main/install.sh)
```
Choose **1**. Only the panel is installed: no VPN core comes by itself. Afterwards `kanki` opens the menu (update, status,
go back to the previous version, reset the admin, uninstall). The whole guide is in [docs/INSTALL.md](docs/INSTALL.md).

Every other server is added in the panel (**Servers › Add server**) with one command, and gets exactly the cores that were
ticked. A core can be added or stopped later with its switch (**Cores**). A server inside Iran only carries tunnels.

## The panel
| Section | What is there |
|---|---|
| Dashboard | open faults, the panel server's load, every server with CPU, RAM and disk, every log at the bottom (each fault with its cause, what was changed, the programs' own lines); traffic by server and user |
| Users | accounts, configs, devices, trials |
| Servers | addresses (one main, one CDN), cores, operating system updates, replace or delete a server |
| Tunnels | the kanki-tunnel controller: map, list, one form for every kind |
| Cores | servers × cores with switches; each core's servers, tunnel configs and settings |
| Firewall | one switch per server, every open port with what it is for, unused ports |
| Settings | the look, addresses, new users, updates, the two bots, security, backup and move |

Nothing updates by itself: a new version shows in a band at the top, and **Update all** updates the panel, every server and
its cores (and, if ticked, the operating systems). An update that does not start takes the previous version back.

## The two bots
The panel holds only their tokens and admins (**Settings › Bots**).
- **Sales bot**: everything about selling, managed in Telegram: plans, prices, payments (card to card, TON, Stars), renewals,
  trials, invites, gifts and discount codes.
- **Report bot** (second token): faults of servers and tunnels, and one encrypted backup a day. The sales bot never sends these.

## Project layout
```
install.sh        installer and the `kanki` menu
src/core/         database, events (the log), firewall, certificates, kernel settings, releases
src/panel/        the panel's API: users, settings, login, backup, update
src/servers/      servers, their cores, domains, traffic
src/vpn/          WireGuard, AmneziaWG, Hysteria2: settings, users, limits, isolation, MTU
src/xray/         Xray on a server and in the panel
src/agents/       what each server's agent reports and is asked
src/tunnelapi/    client of the kanki-tunnel controller
src/bot/          sales bot, mini app, report bot, plans and payments
src/subscription/ subscription pages, the Iran relay, devices
assets/           the pages (panel, mini app, account page), fonts
scripts/          tests that need a browser or a machine of their own
```

## Tests
GitHub Actions runs all of them on every push; a release is published only from `main` and only when the build is green.
- `cargo test`, `cargo clippy -D warnings`, `shellcheck`
- `scripts/panel-pages.js`: every page and form, phone and desktop, day and night, two languages
- `scripts/panel-audit.js`, `scripts/miniapp-audit.js`: the users' pages, the account page, the mini app
- `scripts/cores_live.py`: the panel installed on a throwaway machine, every core switched on and used by a client

## Command line
```
kanki-panel reset-admin <user> <pass>    forgotten password or lost 2FA
kanki-panel reset-security               locked out by the IP lists
kanki-panel set-bot <token> <admin_ids>  the sales bot
kanki-panel version
```

More: [REST API](docs/API.md) · [Changes](docs/CHANGES.md) · [Installation](docs/INSTALL.md)
