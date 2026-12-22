# Installation guide

## 1. Publish the code
1. Create a **public** GitHub repo and push this project to the `main` branch.
2. Open the **Actions** tab and wait for the `build` workflow to finish (green).
3. **Releases** now has a `latest` release with `kanki-panel`, `kanki-panel.sha256` and `version.txt`.

## 2. Main panel server
Ubuntu 22.04 / 24.04, as root:
```bash
bash <(curl -fsSL https://raw.githubusercontent.com/kankiturk8770/kanki-panel/main/install.sh)
```
Choose **1**. The installer asks for:

| Question | Notes |
|---|---|
| GitHub repo | `user/repo` (saved for updates) |
| Panel domain + email | Must point straight to the server (no Cloudflare proxy). Port 80 free for SSL. |
| Panel HTTPS port | default 2053 (pick another free port if 2053 is taken; 443 only if nothing else uses it) |
| Admin username / password | password min 12 chars |
| Public host for users | empty = panel domain |
| Server name | shown to users on the subscription page |
| Internal panel port | local only, random by default |
| Telegram bot token + admin IDs | optional, can be set later |

A summary is shown before anything is installed. No VPN core is installed on the panel server.

## 3. Extra servers
The panel runs on one server; every other server is a node of it.
1. In the panel: **Servers > Add server**: a name, Abroad or Inside Iran, the cores to install, optionally a domain (for a
   real SSL certificate), and the firewall (on by default). A server inside Iran only carries tunnels.
2. Run the one command it shows on the new server, as root (Ubuntu / Debian). It installs the server agent and only the
   cores you ticked, on ports no other server of the panel uses. The installer and the program come from the panel itself.
3. From then on everything is done in the panel: **Cores** adds or stops a core, **Servers** holds its addresses, updates
   and removal.

## 4. Day-to-day: `kanki`
| # | Action |
|---|---|
| 3 | Update to the latest release |
| 4 | Set / change / remove the Telegram sales bot |
| 5 | Reset admin login (also disables 2FA) |
| 6 | Service status |
| 7 | Uninstall |
| 8 | Change the ports of the cores |
| 9 | Restore the panel from a backup file |
| 10 | Install the tunnel controller (kanki-tunnel) |
| 11 | Install a tunnel agent (join token from the panel) |
| 12 | Go back to the previous version |

## Files on the server
| Path | What |
|---|---|
| `/etc/kanki/kanki.env` | install settings (ports, domain, secrets) |
| `/var/lib/kanki/kanki.db` | database |
| `/etc/kanki/tls/` | certificate used by Caddy / Hysteria2 |
| `/etc/wireguard/wg0.conf`, `/etc/amnezia/amneziawg/awg0.conf` | WG / AWG servers |
| `/etc/hysteria/config.yaml` | Hysteria2 |
| `/etc/caddy/Caddyfile` | HTTPS front |

## Locked out?
```bash
kanki-panel reset-admin <user> <pass>   # forgot password / lost 2FA phone
kanki-panel reset-security              # blocked by IP allow/deny list
systemctl restart kanki-panel
```

## Tunnels (kanki-tunnel)
Tunnels run on their own program, kanki-tunnel: one controller and one agent on every server a tunnel touches
(the Iran entry, the server abroad, and the panel server when a tunnel ends there).
1. Install the controller once (any server the panel and the agents can reach): `kanki` › **10**, or
   `bash <(curl -fsSL https://raw.githubusercontent.com/kankiturk8770/kanki-tunnel/main/install.sh) controller --public-url https://HOST:7443`.
   It prints its admin key and certificate pin.
2. In the panel: **Tunnels › ⋯ › Tunnel controller**: the address, the admin key and the pin.
3. **Tunnels › Tunnel agents**: press **Install command** on each server and run that line there as root
   (or `kanki` › **11** with the same values). The agent shows as Connected within seconds.
4. **Tunnels › + Tunnel**: entry, exit, kind (Kanki link, AmneziaWG, kernel NAT/GRE) and the ports to carry.
   Open the tunnel port in the listening server's cloud firewall; the node's firewall guard keeps it open by itself.
5. Point your users at the entry server's address (node Endpoint) so they connect through it; traffic leaves from the exit.
   WireGuard is given to users only through a tunnel.

Files of kanki-tunnel: `/etc/kanki-tunnel/` (agent and controller settings, 0600), `/var/lib/kanki-tunnel/`
(controller database, the agent's last state), units `kanki-tunnel-controller` and `kanki-tunnel-agent`.
