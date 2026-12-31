#!/usr/bin/env node
// Every page and every form of the panel, opened in a headless Chromium against a recorded API (sample data, no
// server): Persian and English, night and day, a phone and a desktop; and once more with a text in every field that tries
// to become HTML or script (a server someone broke into can report any text). It fails on a script error, a request the sample
// API does not know, a page wider than its screen, text cut off in a button, a digit that is not an English one, and a
// text without its Persian.
// Usage: node scripts/panel-pages.js [page …]    SHOTS=<dir> keeps a picture of each.
'use strict';
const fs = require('fs');
const path = require('path');
const vm = require('vm');
const { chromium } = require('playwright');

const ROOT = path.join(__dirname, '..');
const read = (f) => fs.readFileSync(path.join(ROOT, f), 'utf8');
// the very order the program serves them in
const FILES = [...read('src/panel/api/page.rs').matchAll(/include_str!\("[./]*\/assets\/panel\/js\/([\w-]+\.js)"\)/g)].map((m) => m[1]);
const ALL = fs.readdirSync(path.join(ROOT, 'assets/panel/js')).filter((f) => f.endsWith('.js')).sort();
const JS = FILES.map((f) => read('assets/panel/js/' + f)).join('');
const CSS = [...read('src/panel/api/page.rs').matchAll(/include_str!\("[./]*\/(assets\/panel\/css\/[\w-]+\.css)"\)/g)].map((m) => read(m[1])).join('');
const INDEX = read('assets/panel/index.html');
const FONT = fs.readFileSync(path.join(ROOT, 'assets/fonts/vazirmatn.woff'));
const SHOTS = process.env.SHOTS || '';
const NOW = Math.floor(Date.now() / 1000);
const GB = 2 ** 30;
const TABS = Math.min(12, require('os').cpus().length * 3);
const bad = [];
const fail = (where, what) => { bad.push(`${where}: ${what}`); };

// ------------------------------------------------------------------ the sample panel
const stats = (cpu, mem, disk, os) => ({ cpu, cores: 1, load: [cpu / 100, 0.1, 0.1], mem_used: mem * GB / 100, mem_total: GB, disk_used: disk * GB / 5, disk_total: 20 * GB, swap_used: 0, swap_total: 0, uptime: 864000, tcp: 40, udp: 30, os: os || { updates: 0, security: 0, reboot: false, jobs: {} } });
const services = (down) => ['wireguard', 'amneziawg', 'hysteria2', 'node', 'web'].map((key) => ({ key, unit: key + '.service', active: key !== down, state: key === down ? 'failed' : 'active' }));
const sw = (o) => Object.fromEntries(['wg', 'awg', 'hy2', 'xray'].map((c) => [c, Object.assign({ can: true, on: true, why: '', installed: true }, (o || {})[c])]));
const srv = (key, name, cc, o) => Object.assign({
  key, name, cc, loc: cc === 'IR' ? 'iran' : 'abroad', local: false, main: key + '.example.com', cdn: '', domain: key + '.example.com', ssl: true,
  agent: { id: key, online: true, last_seen: NOW - 3, version: '4.0.0', ip: '192.0.2.10', addr: '', can_update: false, stats: stats(12, 40, 22) },
  node: { id: 'node-' + key, name, enabled: true, online: true, last_sync: NOW - 5, users: 27, users_by: { wg: 20, awg: 20, hy2: 12 }, endpoint: key + '.example.com', effective_endpoint: key + '.example.com', endpoint_mode: 'custom', address: 'https://' + key + '.example.com:2096', accept_all: true, note: '', role: 'hybrid', allowed_tiers: ['basic', 'pro', 'vip'], sync_state: 'synced', cc,
    info: { version: '4.0.0', services: services(), stats: stats(12, 40, 22), wg_port: '51820', awg_port: '51821', hy2_port: '8443', wg_pub: 'x', awg_pub: 'x', awg: [['Jc', '4'], ['Jmin', '40'], ['Jmax', '70'], ['S1', '15']], hy2_sni: key + '.example.com', installed: ['wg', 'awg', 'hy2'] } },
  ports: { wg: 51820, awg: 51821, hy2: 8443 }, jobs: { tunnels: 2, tunnels_up: 2, xray: 3, xray_on: true, subsrv: false }, command: null, planned: [51820, 51821, 8443],
  switches: { cores: sw(), role: 'hybrid', installing: false, vpn_part: true },
  tunnel: { name: '', on: true, main_via: 'direct', ports: [{ core: 'wg', proto: 'WireGuard', carried: true, host: 'ir1.example.com', via: 51830, port: 51820, tcp: false }] },
}, o || {});
const IR = { cc: 'IR', loc: 'iran', node: null, ports: {}, jobs: { tunnels: 3, tunnels_up: 2 }, switches: { cores: sw({ wg: { can: false, on: false }, awg: { can: false, on: false }, hy2: { can: false, on: false }, xray: { can: false, on: false } }), role: 'iran' } };
const SERVERS = [
  srv('local', 'Panel', 'DE', { local: true, main: '', agent: { id: 'local', online: true, last_seen: NOW, version: '4.0.0', addr: '' }, jobs: { tunnels: 0 },
    node: Object.assign(srv('local', 'Panel', 'DE').node, { id: 'local', enabled: false, users: 0, info: { version: '4.0.0', services: [{ key: 'panel', unit: 'kanki-panel.service', active: true, state: 'active' }, { key: 'web', unit: 'caddy.service', active: true, state: 'active' }], stats: stats(31, 68, 39, { updates: 14, security: 3, reboot: true, jobs: {} }), installed: [] } }),
    switches: { cores: sw({ wg: { on: false, installed: false }, awg: { on: false, installed: false }, hy2: { on: false, installed: false }, xray: { on: false } }), role: 'hybrid', vpn_part: true } }),
  srv('se1', 'Sweden', 'SE', { cdn: 'cdn.example.com' }),
  srv('nl1', 'NETHERLANDS-LONG-NAME', 'NL', { switches: { cores: sw({ hy2: { setup: { state: 'failed', tail: 'E: no network' } }, xray: { on: false } }), role: 'hybrid', vpn_part: true } }),
  srv('tr1', 'TURKEY', 'TR', { agent: { id: 'tr1', online: false, last_seen: NOW - 900, version: '3.9.0', ip: '192.0.2.12', can_update: true, stats: null }, node: Object.assign(srv('tr1', 'TURKEY', 'TR').node, { online: false }) }),
  srv('ir1', 'IRAN 1', 'IR', IR),
];
const tserv = (s) => ({ id: s.key, name: s.name, local: s.local, addr: '', host: s.main, main: s.main, cdn: s.cdn, online: s.key !== 'tr1', last_seen: NOW - 2, version: '4.0.0', loc: s.loc, loc_guess: false, cc: s.cc, agent: { enrolled: true, online: s.key !== 'tr1', version: '4.0.1', seen_ip: '192.0.2.10', seen_at: NOW - 3, join_exp: 0 } });
const st = (up, rtt) => ({ error: up ? '' : 'connection refused', links: up ? 4 : 0, want: 4, listening: true, rtt_ms: rtt, rx_bytes: 12 * GB, tx_bytes: 2 * GB, since: NOW - 9000 });
const tun = (id, name, exit, transport, up, o) => Object.assign({ id, name, entry: 'ir1', exit, kind: 'link', mode: 'reverse', transport, port: 20001, conns: 4, tcp: ['443'], udp: ['51820', '51821'], target: '', sni: '', host: '', path: '', dial: 'ir1.example.com', bind: '', frag: false, fec: '', dup: false, enabled: true, created: NOW - 90000, awg: null, fwd: null, via: 'main', needs: [['ir1', 20001, false]], carries: { tcp: [[443, 443]], udp: [[51820, 51820]] }, state: up ? 'up' : 'down', entry_status: st(up, 84), exit_status: st(up, 84), judged: { bad: !up, window: { ping: 84, loss: 0.4, jit: 3, n: 60, max: 120 } } }, o || {});
const TUNNELS = [tun('a1', 'Sweden-udp', 'se1', 'hq', true), tun('a2', 'Netherlands', 'nl1', 'wss', true, { port: 2053 }), tun('a3', 'Turkey-game', 'tr1', 'faketcp', false), tun('a4', 'Sweden-awg', 'se1', 'tcp', true, { kind: 'awg', awg: { port: 51900, profile: 'classic', mtu: 1280, keepalive: 25, wrap: false, routes: [], src_routes: [], fwd_tcp: [], fwd_udp: ['51821'], fwd_target: '' } })];
const inbound = (id, remark, o) => Object.assign({ id, remark, server: 'se1', enabled: true, protocol: 'vless', port: 443, listen: '', network: 'tcp', security: 'reality', flow: 'xtls-rprx-vision', dest: 'www.example.org:443', names: 'www.example.org', short_ids: 'ab12', public: 'pub', private: 'set', spx: '/', fp: 'chrome', sniffing: true, sniff_dest: ['http', 'tls', 'quic'], only: [], fallbacks: [], clients: 27, traffic: 43 * GB, state: '', cdn: false, cdn_address: '', cdn_unfit: '', alpn: '', link_host: '', link_port: 0, total_gb: 0, expire: 0, relay: '' }, o || {});
const more = (o) => Object.assign({ strategy: '', redirect: '', frag: '', frag_len: '', frag_wait: '', noise: '', reply: false, net: '', wg_secret: '', wg_address: '', wg_peer: '', wg_psk: '', wg_endpoint: '', wg_reserved: '', wg_mtu: 0, wg_keepalive: 0, mux: 0, xudp: 0, xudp443: '', via: '', from: '', warp: [], sock: {}, json: {} }, o || {});
const out = (tag, kind, o) => Object.assign({ tag, kind, address: '', port: 0, user: '', pass: '', link: '', json: '', more: more(), error: null }, o || {});
const inMore = (o) => Object.assign({ tls_max: '', ciphers: '', curves: '', ech: '', ech_keys: '', ech_list: '', max_client: '', mldsa: false, mldsa_seed: '', mldsa_verify: '', free_mb: 0, then_kb: 0, xhttp: {}, headers: {}, mask: {}, sock: {}, kcp_cwnd: 0, kcp_window: 0, sniff_skip: '', sniff_skip_ip: '', ext: [], reset: '', to: '', to_port: 0, nets: '', user: '', pass: '', json: {} }, o || {});
const XRAY = {
  on: true, version: '', pinned: 'v26.12.22', defaults: { handshake: 4, conn_idle: 300, uplink_only: 2, downlink_only: 5 }, targets: ['www.example.org:443', 'www.example.net:443'], log_level: 'warning', access_log: false, dns: '', ipv4: false, handshake: 0, conn_idle: 0, uplink_only: 0, downlink_only: 0,
  agents: SERVERS.map((s) => ({ id: s.key, name: s.name, loc: s.loc })), block_private: true, block_bt: false, block_ads: false, block_ir: false, default_out: '', domain_strategy: 'AsIs', outs: [out('warp', 'warp', { more: more({ warp: ['se1'] }) }), out('de', 'link', { link: 'vless://b831381d-6324-4d53-ad4f-8cda48b30811@de.example.com:443?security=reality#de', more: more({ via: 'warp', mux: 8, frag: 'tlshello', frag_len: '100-200', frag_wait: '10-20' }) }), out('home', 'wireguard', { more: more({ wg_endpoint: 'home.example.com:51820', wg_secret: '••••' }), error: 'home: the MTU is 1280 to 1500' })],
  balancers: [{ tag: 'best', members: ['warp', 'de'], how: 'leastPing', fallback: 'direct' }], probe_url: '', probe_every: 0, probe_default: 'https://www.gstatic.com/generate_204', geo: '', geos: ['iran', 'loyalsoldier'], block_malware: false, extra: {},
  dns_more: { servers: [{ address: 'https://1.1.1.1/dns-query', port: 0, domains: '', expect: '', skip: false, strategy: '', out: 'warp' }, { address: '192.0.2.53', port: 53, domains: 'geosite:category-ir', expect: 'geoip:ir', skip: true, strategy: '', out: '' }], hosts: '', strategy: '', client_ip: '', no_cache: false, stale: true, parallel: false, no_fallback: false },
  outbounds: '', rules: '', rule_list: [{ name: 'streams', off: false, outbound: 'best', domain: 'geosite:netflix', ip: '', port: '', network: '', protocol: '', source: '192.0.2.0/24', source_port: '', inbound: ['i1'], users: [] }],
  online: [{ name: 'mahtab87', server: 'Sweden' }], users: 27, user_list: [{ id: 1, name: 'mahtab87' }, { id: 2, name: 'sara' }],
  inbounds: [inbound('i1', 'Sweden-Reality'), inbound('i2', 'Sweden-CDN', { port: 2087, network: 'ws', security: 'tls', dest: '', cdn: true, cdn_live: true, relay: '' }), inbound('i3', 'Old', { enabled: false, port: 2083, relay: 'www.example.org:443' }),
    inbound('i4', 'Sweden-XHTTP', { port: 8443, network: 'xhttp', security: 'none', refused: 'apps with a new Xray refuse VLESS without TLS, REALITY or its own encryption', more: inMore({ xhttp: { scMaxEachPostBytes: 1000000, xmux: { maxConcurrency: '16-32' } }, headers: { 'X-Powered-By': 'PHP/8.3' }, sock: { tcpCongestion: 'bbr' }, ext: [{ name: 'Relay', host: 'relay.example.com', port: 443, tls: 'tls', sni: '', fp: '', alpn: '' }], reset: 'month' }) }),
    inbound('i5', 'Home-proxy', { port: 1080, protocol: 'mixed', security: 'none', more: inMore({ user: 'admin', pass: 'set' }) }), inbound('i6', 'To-panel', { port: 2443, protocol: 'tunnel', security: 'none', more: inMore({ to: 'example.com', to_port: 443, nets: 'tcp' }) })],
  servers: [{ server: 'se1', name: 'Sweden', address: 'se1.example.com', effective: 'se1.example.com', domain: 'se1.example.com', cdn: 'cdn.example.com', ssl: true, status_at: NOW - 4, status: { active: true, core: 'v26.12.22', certs: ['se1.example.com'], cert_errors: {}, inbounds: 2, online: [], users: 27, taken: [] } }],
};
const user = (id, username, tier, o) => Object.assign({ id, username, subscription_id: 'c' + id, code: 'kanki-' + id, link: 'https://sub.example.com/sub/kanki-' + id, traffic_limit_gb: 50, traffic_used_gb: 12.5, used_bytes: 12.5 * GB, expires_at: '', expires_ts: NOW + 20 * 86400, max_connections: 2, online_connections: 0, enabled: true, status: 'Active', protocols: tier === 'pro' ? 'awg,wg' : 'xray,hy2,awg,wg', nodes: '', notes: '', tier, strict: true, tg_id: 0, created_at: '', last_seen_at: '', last_seen_ts: NOW - 300, live: [], after_limit: {}, devices: [] }, o || {});
const USERS = [user(1, 'mahtab87', 'vip', { online_connections: 1, live: [{ p: 'wg', s: 'SE', cc: 'SE', t: 1 }] }), user(2, 'sara', 'pro'), user(3, 'nima', 'basic', { status: 'Expired', expires_ts: NOW - 86400 }), user(4, 'olduser_with_long_name', 'basic', { traffic_limit_gb: 0, status: 'Disabled', enabled: false })];
const ev = (id, kind, level, server, args, o) => Object.assign({ id, ts: NOW - 600 * id, last: NOW - 600 * id, n: 1, level, server, sid: server, kind, args, open: false, closed: 0 }, o || {});
const EVENTS = [ev(1, 'server_offline', 3, 'TURKEY', { last: NOW - 900, error: 'timed out', after: { what: 'update', secs: 41 } }, { open: true }), ev(2, 'open_relay', 3, 'Sweden', { inbound: 'Old', target: 'www.example.org:443' }, { open: true }), ev(3, 'action', 1, 'Sweden', { what: 'update' }), ev(4, 'updated', 1, 'Sweden', { from: '3.89.0', to: '4.0.0' }), ev(5, 'cert_failed', 3, 'Sweden', { domain: 'de.example.com', days: 6, error: 'port 80 is closed' }, { closed: NOW - 100 }), ev(6, 'tunnel_bad', 2, 'IRAN 1', { name: 'Netherlands', ping: 420, loss: 8.1, jitter: 30 }, { closed: NOW - 200, n: 3 }), ev(7, 'core_down', 3, 'NETHERLANDS', { core: 'hy2', state: 'failed' }, { closed: NOW - 90 })];
const fwRow = (s, o) => Object.assign({ id: s.key, name: s.name, cc: s.cc, online: s.key !== 'tr1', want: true, on: true, confirmed: true, active: true, installed: true, note: '', ports: [['22/tcp', ['ssh']], ['443/tcp', ['xray']], ['2087/tcp', ['xray']], ['51820/udp', ['vpn', 'wg']], ['8443/udp', ['hy2', 'vpn']], ['2096/tcp', ['node']]], unused: [], manual: [] }, o || {});
const SETTINGS = { panel_name: 'Kanki Panel', lang: 'fa', theme: 'dark', color: 'gold', refresh: '15', dns: '1.1.1.1', mtu: '1380', mtu_auto: '1', mtu_budget: '1380', conn_limit_on: '1', wg_tunnel_on: '1', awg_compat: '0', domain: 'panel.example.com', https_port: '443', endpoint: '', sub_base: '', sub_domain: '', web_bind: '127.0.0.1', web_port: '8000', default_tier: 'vip', def_gb: '30', def_days: '30', def_conns: '1', update_repo: '', repo_env: false, endpoint_stale: false };
const API = {
  '/api/me': { user: 'admin', version: '4.0.0', panel_name: 'Kanki Panel', lang: 'fa', theme: 'dark', color: 'gold', refresh: 15, logo: '', totp_on: true, default_tier: 'vip', def_gb: '30', def_days: '30', def_conns: '1' },
  '/api/update/check': { current: '4.0.0', latest: '4.1.0', error: '', signed: true, available: true, servers: ['TURKEY'] },
  '/api/servers': { servers: SERVERS, clashes: [], core_off: {}, version: '4.0.0', panel: 'https://panel.example.com', repo: 'x/y' },
  '/api/nodes': SERVERS.filter((s) => s.node).map((s) => s.node),
  '/api/tunnels': { configured: true, at: NOW, error: '', routes: [], servers: SERVERS.map(tserv), tunnels: TUNNELS, strays: [{ id: 'gone1', name: 'Old Finland', seen_at: NOW - 9e6, online: false, tunnels: ['Finland-udp'] }] },
  '/api/ports': { used: [{ server: 'se1', port: 443, udp: false, kind: 'xray', id: 'i1', name: 'Sweden-Reality' }, { server: 'nl1', port: 24443, udp: false, kind: 'tunnel', id: 'a2', name: 'Netherlands' }], free: { wg: 51821, awg: 51822, hy2: 8444, xray: 2053, tunnel: 20002 } },
  '/api/tunnel-api': { url: 'https://tunnel.example.com:7443', key_set: true, pin: '', connected: true, error: '' },
  '/api/live': { host: 'panel', iface: 'eth0', kernel: '6.8', cores: 1, cpu_total: 1000, cpu_idle: 700, load: [0.3, 0.2, 0.1], mem_used: 0.68 * GB, mem_total: GB, swap_used: 0.3 * GB, swap_total: 2 * GB, net_rx: 9 * GB, net_tx: 7 * GB, tcp_est: 30, tcp_listen: 9, udp: 7, uptime: 1980000, ts: Date.now() },
  '/api/system': { cores: 1, cpu: 31, disk_used: 7.4 * GB, disk_total: 19 * GB, mem_used: GB / 2, mem_total: GB, load: [0.3], net_rx: 1, net_tx: 1, iface: 'eth0', uptime: 1980000, version: '4.0.0', services: [{ key: 'panel', unit: 'kanki-panel.service', active: true, state: 'active' }, { key: 'web', unit: 'caddy.service', active: true, state: 'active' }] },
  '/api/overview': { users: 27, active: 24, online: 3, expired: 2, disabled: 1, offline: 20, trials: 1, nodes: 4, nodes_online: 3, pending_orders: 0, protocols: { wg: 17, awg: 17, hy2: 12, xray: 25 }, trial_protocols: { wg: 3, awg: 3, hy2: 0, xray: 1 }, revenue: 1200000, sales: 9, traffic_gb: 510.6 },
  '/api/events': { events: EVENTS, open: 2 },
  '/api/logs': { lines: [{ ts: NOW - 60, u: 'kanki-panel.service', p: 6, m: 'server Sweden: synced' }, { ts: NOW - 30, u: 'caddy.service', p: 3, m: '{"level":"error","msg":"dial tcp: refused"}' }] },
  '/api/firewall': { servers: [fwRow(SERVERS[0], { want: false, on: false, confirmed: false, active: false }), fwRow(SERVERS[1]), fwRow(SERVERS[2], { want: false, on: false, unused: ['32827/udp', '33427/udp', '8080/tcp'], manual: ['8443/tcp ALLOW 192.0.2.4'] }), fwRow(SERVERS[3]), fwRow(SERVERS[4], { on: true, confirmed: false })] },
  '/api/users': USERS,
  '/api/trials': { devices_claimed: 4, trials: [{ id: 9, username: 'trial9', source: 'app', device: 'ab12cd', tg_id: 0, left_s: 5000, used_mb: 20, quota_mb: 500, online: true }] },
  '/api/plans': ['vip', 'pro', 'basic'].flatMap((service, k) => [1, 2].map((n) => ({ id: k * 10 + n, name: `${n * 50} گیگ · 30 روزه · ${n} کاربر`, service, gb: 50 * n, days: 30, conns: n, toman: 190000 * n, usd: 0, active: n === 1, countries: 0, category: '', style: '', badge: '', old_toman: 0 }))),
  '/api/bot': { token_set: true, token_masked: '123…abc', username: 'shop_bot', name: 'Shop', admins: '1', online: true, paused: false, error: '', conflict: false, mon_set: false, mon_online: false, mon_username: '', mon_masked: '', mon_admins: '', mon_error: '' },
  '/api/xray': XRAY,
  '/api/mtu': { auto: true, budget: 1380, manual: 1380, layers: [], xray_kcp: [{ id: 'k1', mtu: 1350, wire: 1378, cap: 1360, limit: 'Sweden-awg', fits: false }], rows: [{ node: 'Sweden', node_id: 'node-se1', core: 'wg', via: 'direct', cap: 1380, limit: '', overhead: 60, mtu: 1320, wire: 1380, fits: true }, { node: 'Sweden', node_id: 'node-se1', core: 'awg', via: 'tunnel', cap: 1360, limit: 'Sweden-awg', overhead: 80, mtu: 1280, wire: 1360, fits: true }] },
  '/api/settings': SETTINGS,
  '/api/security': { admin_user: 'admin', my_ip: '192.0.2.99', totp_on: true, force_2fa: false, https_only: true, ip_allow: '', ip_deny: '', session_hours: '24', scopes: [], current_session: 'a', sessions: [{ id: 'a', ip: '192.0.2.99', ua: 'Mozilla/5.0', username: 'admin', created: NOW - 999, last_seen: NOW - 5, expires: NOW + 999 }], tokens: [{ id: 1, name: 'script', prefix: 'kk_ab', scopes: 'nodes', created: NOW - 999, last_used: 0, expires: 0 }], logins: [{ ts: NOW - 99, username: 'admin', ip: '192.0.2.99', method: 'password', ok: true }], audit: [], audit_intact: true },
  '/api/tgbackup': { on: true, at: '09:00', bot: '', bot_set: false, bot_on: false, pass_set: true, pass_weak: false, pass_min: 12, cleaned: NOW - 9000, db_size: 2400000, last: NOW - 9000, status: 'ok' },
  '/api/migrate': { error: '' }, '/api/restore/check': { restored_at: 0, services: [], servers: [], sub_domain: '', moved_from: '', bot_conflict: false },
  '/api/panel-cdn': { domain: '', url: null, caddy: true, in_caddyfile: false },
  '/api/sub-iran': { agents: [{ id: 'ir1', name: 'IRAN 1', ip: '192.0.2.20', loc: 'iran', cdn: '' }], domain: 'sub.example.com', link: 'https://sub.example.com:2053', mode: 'passthrough', port: 2053, ready: true, server: 'ir1', status: { active: true, cert_end: NOW + 60 * 86400 },
    tunnel: 'up', tunnel_detail: null, tunnel_error: '', tunnel_port: 8447, loss: 100, way: { transport: 'tcp', mode: 'reverse', via: 'main', port: 0 }, panel: { main: 'panel.example.com', cdn: 'cdn.example.com' } },
  '/api/servers/direct': { base: 'example.com', servers: [{ node: 'node-se1', name: 'Sweden', cc: 'SE', host: 'se-d.example.com', ip: '192.0.2.10', ok: true, points_to: ['192.0.2.10'], via: 'direct' }] },
  '/api/servers/traffic': { now: NOW, today: 20808, servers: SERVERS.map((s) => ({ key: s.key, name: s.name, cc: s.cc, loc: s.loc, nic: 'eth0', online: true, at: NOW, since: NOW - 9e6, live: [120000, 45000], today: [2 * GB, GB], yesterday: [5 * GB, 2 * GB], d7: [30 * GB, 9 * GB], d30: [120 * GB, 40 * GB], total: [500 * GB, 120 * GB], days: Array.from({ length: 30 }, (_, i) => [20779 + i, (i % 7) * GB, (i % 5) * GB / 2]) })) },
};
const answer = (url) => {
  const p = url.pathname;
  if (API[p] !== undefined) return API[p];
  if (/^\/api\/users\/\d+/.test(p)) return { user: USERS[0], configs: [], devices: [] };
  if (/^\/api\/xray\/(config|inbounds)\//.test(p)) return { inbounds: [], clients: [], users: [], links: [] };
  if (/^\/api\/tunnels\/servers\/[^/]+\/(health|ports)$/.test(p)) return { online: true, seen: true, age: 3, version: '4.0.0', tunnels: [], issues: [], stats: stats(9, 9, 9), known: true, used: [] };
  if (/^\/api\/servers\/[^/]+\/command$/.test(p)) return { command: 'bash <(curl -fsSL https://example.com/i.sh)' };
  return undefined;
};

// ------------------------------------------------------------------ what is opened
// [name, hash, what to open there (runs in the page), the forms' own name]
const PAGES = [
  ['dash', '#dash'], ['logs', '#logs'], ['loglines', '#dash/logs', "$('[data-lk=lines]').click()"], ['traffic', '#traffic'], ['trafficdays', '#traffic', "$('[data-v=days]').click()"],
  ['users', '#users'], ['userlist', '#users', "$('#ust [data-f=all]').click()"], ['userselect', '#users', "$('#ust [data-f=all]').click();$('#selm').click();$('#ul [data-id]').click()"], ['newuser', '#users', 'newUser()'], ['bulkuser', '#users', "newUser();$('#modal .mbody').scrollTop=9999"], ['edituser', '#users', 'userEditModal(1)'], ['usersheet', '#users', 'editUser(1)'], ['userlink', '#users', "editUser(1,'link')"], ['newlink', '#users', "userEditModal(1);$('#s_rg').click()"], ['trials', '#trials'], ['trialsnone', '#trials', "window.api=function(){return Promise.resolve({devices_claimed:0,trials:[]})};trlLoad()"],
  ['bots', '#bots'], ['botform', '#bots', "$('[data-be=sales]').click()"], ['botson', '#bots', "Object.assign(S.bot,{paused:true,mon_set:true,mon_online:false,mon_username:'report_bot',mon_masked:'456…def',mon_admins:'1',mon_error:'Unauthorized'});botDraw()"],
  ['servers', '#nodes'], ['server', '#nodes', "srvOpen('se1')"], ['servercores', '#nodes', "SV.tab='net';srvOpen('nl1')"], ['serverctl', '#nodes', "SV.tab='ctl';srvOpen('local')"], ['serverpanel', '#nodes', "SV.tab='net';srvOpen('local')"], ['serveriran', '#nodes', "SV.tab='net';srvOpen('ir1')"],
  ['addserver', '#nodes', 'srvAdd()'], ['addiran', '#nodes', "srvAdd('iran')"], ['delserver', '#nodes', "srvDel('se1')"], ['updateall', '#nodes', 'updateAll()'],
  ['tunnels', '#tunnels'], ['tunnelopen', '#tunnels', "accToggle('tn','a1')"], ['tunnelone', '#tunnels', "$('#tn_f [data-f=ir1]').click()"], ['tunneledit', '#tunnels', "tunEdit('a2')"], ['tunnelnew', '#tunnels', 'tunEdit()'], ['tunnelapi', '#tunnels', 'tunApi()'], ['tunnelagentdel', '#tunnels', "tunAgentDel('ir1')"],
  ['cores', '#vpn'], ['mtu', '#vpn', "$('#mtu_d').open=true"], ['wg', '#wg'], ['wgsrv', '#wg', "accToggle('pv_wg','se1')"], ['wgtun', '#wg/tunnel'], ['wgset', '#wg/settings'], ['awgset', '#awg/settings'], ['awgsrv', '#awg', "accToggle('pv_awg','se1')"], ['hy2set', '#hy2/settings'], ['hy2srv', '#hy2'], ['hy2tun', '#hy2/tunnel'],
  ['xray', '#xray/status'], ['xrayservers', '#xray/servers', "accToggle('xr','se1')"], ['xraytun', '#xray/tunnel'], ['xrayin', '#xray/inbounds'], ['inbound', '#xray/inbounds', "xrInbound('i1')"], ['inboundnew', '#xray/inbounds', 'xrInbound()'], ['xrayclients', '#xray/inbounds', "xrClients('i1')"], ['xrayout', '#xray/outbounds'], ['xrayoutnew', '#xray/outbounds', "xrOutEdit(-1);$('#mbox .secc').open=true"], ['xrayoutlink', '#xray/outbounds', "xrOutEdit(1);$('#mbox .secc').open=true"], ['xrayoutwg', '#xray/outbounds', 'xrOutEdit(2)'], ['xraybal', '#xray/outbounds', 'xrBalEdit(0)'], ['xraydns', '#xray/dns'], ['xraydnsnew', '#xray/dns', 'xrDnsEdit(1)'], ['xrayrule', '#xray/routing', 'xrRuleEdit(0)'],
  ...['tr', 'sec', 'sn', 'lk', 'lim'].map((k) => ['inbound-' + k, '#xray/inbounds', `xrInbound('i4').then(function(){$('#xi_tabs [data-ft=${k}]').click();$$('#mbox .fsec.on .secc').forEach(function(x){x.open=true})})`]), ['inboundreality', '#xray/inbounds', "xrInbound('i1').then(function(){$('#xi_tabs [data-ft=sec]').click();$$('#mbox .fsec.on .secc').forEach(function(x){x.open=true})})"],
  ['inboundproxy', '#xray/inbounds', "xrInbound('i5')"], ['inboundtunnel', '#xray/inbounds', "xrInbound('i6')"], ['xrayroute', '#xray/routing'], ['xrayset', '#xray/settings'], ['xrayaddr', '#xray/servers', "xrSrvEdit('se1')"],
  ['firewall', '#firewall'], ['firewallopen', '#firewall', 'FW.open={nl1:true};fwDraw()'], ['firewallall', '#firewall', 'fwAll(1)'],
  ['settings', '#settings'], ['setnet', '#settings/net'], ['setnetnew', '#settings/net', "ST.iran.loss=null;stDraw('net')"], ['setnetoff', '#settings/net', "Object.assign(ST.iran,{server:'',ready:false,tunnel:''});stDraw('net')"],
  ['setnetcdn', '#settings/net', "Object.assign(ST.iran,{way:{transport:'wss',mode:'direct',via:'cdn',port:2083},tunnel_port:2083,tunnel:'down',loss:null,tunnel_detail:{port:2083,udp:false,dial:'cdn.example.com',configured:true,controller:'',iran:{links:0,error:'cdn.example.com: timed out'},panel:{links:0,error:''},iran_agent:{enrolled:true,online:true},panel_agent:{enrolled:true,online:true}}});stDraw('net')"], ['setnew', '#settings/newu'], ['setupd', '#settings/upd'],
  ['security', '#security'], ['seclogin', '#security/login'], ['secsess', '#security/sess'], ['secacc', '#security/acc'], ['backup', '#backup'], ['menuk', '#dash', 'kAcct(1)'],
  ['netchart', '#dash', "clearInterval(S.timer);NET.rx=[];NET.tx=[];NET.at=[];for(var i=0;i<30;i++){NET.rx.push(2e6*(1+Math.sin(i/3))+3e5);NET.tx.push(8e5*(1+Math.cos(i/4))+1e5);NET.at.push(1.7e12+i*2000)}NET.pt=.6;netDraw()"],
  ['pickmenu', '#tunnels', "var b=$('[onclick*=tunMenu]');b.scrollIntoView({block:'center'});new Promise(function(go){requestAnimationFrame(function(){requestAnimationFrame(function(){b.click();go()})})})"], ['picklong', '#xray/inbounds', "xrInbound('i1').then(function(){$('#xi_tabs [data-ft=sec]').click();$$('#mbox k-select').filter(function(x){return x.offsetParent}).sort(function(a,b){return b.options.length-a.options.length})[0]._b.click()})"],
  ['picker', '#users', "$('#srt')._b.click()"], ['dirty', '#settings', "var e=$('#pg input:not([type=file])');e.value='Panel 2';e.dispatchEvent(new Event('input',{bubbles:true}))"],
];
const VIEWS = [
  { name: 's', width: 360, height: 740, lang: 'fa', theme: 'light' },
  { name: 'm', width: 390, height: 844, lang: 'fa', theme: 'dark' },
  { name: 'd', width: 1366, height: 850, lang: 'fa', theme: 'dark' },
  { name: 'l', width: 1280, height: 800, lang: 'fa', theme: 'light' },
  { name: 'e', width: 1366, height: 850, lang: 'en', theme: 'light' },
  { name: 'x', width: 390, height: 844, lang: 'fa', theme: 'dark', hostile: () => false, otherIds: true },
  // (the ids too, so what a view opens by its id may not be there: `otherIds`)
  // the same with the fields that pick what is drawn left as they are: the other branches are drawn too
  { name: 'y', width: 1366, height: 850, lang: 'en', theme: 'dark', hostile: (k) => PICKS.has(k) },
];

// ------------------------------------------------------------------ a text that tries to get in
const HOSTILE = `x"'><img class=got-in src=x>');gotIn('`;
const PICKS = new Set(('id key kind state tier service transport mode network security protocol status lang theme color level what unit core via role loc cc entry exit node '
  + 'sid server outbound inbound members default_out tag how code current_session proto').split(' '));
function hostile(v, keep, k) {
  if (typeof v === 'string') return keep(k) ? v : v + HOSTILE;
  if (Array.isArray(v)) return v.map((x) => hostile(x, keep, k));
  return v && typeof v === 'object' ? Object.fromEntries(Object.entries(v).map(([n, x]) => [n, hostile(x, keep, n)])) : v;
}
// in the page: an element made of it, or a handler or an address it got out of its text in
function gotIn() {
  const out = [], e = document.querySelector('.got-in');
  if (e) out.push(`a text of a server or a user became HTML in ${e.parentElement.tagName}.${e.parentElement.className}`);
  for (const el of document.querySelectorAll('*')) for (const a of el.attributes) {
    if (/^on/.test(a.name) && /(^|[^\\])'\);gotIn\(/.test(a.value)) out.push(`a text got out into the script of ${a.name}: ${a.value.slice(0, 90)}`);
    if (/^(href|src)$/.test(a.name) && /^\s*javascript:/i.test(a.value)) out.push(`a javascript: address in ${a.name}`);
  }
  return [...new Set(out)];
}

// the page script with one more line in t(): it notes every text asked for in Persian that has none (whatever builds its key);
// names stay as they are
const NAMES = /^(Xray|Trojan|Shadowsocks|Hysteria2?|WireGuard|AmneziaWG|Kanki|Google|Cloudflare|Classic|Heavy|Mimic|Freedom|Blackhole|Reno|Salamander)\b/;
const T_HEAD = 'function t(k){';
if (JS.split(T_HEAD).length !== 2) throw new Error('t() of the page script was not found');
const JS_SAID = JS.replace(T_HEAD, () => `${T_HEAD}if(S.lang=='fa'&&/^[A-Z][a-z]+\\b/.test(k)&&!FA[k]&&!${NAMES}.test(k))(window.NO_FA=window.NO_FA||{})[k]=1;`);

// ------------------------------------------------------------------ texts: each has its Persian, and none is left over
function words() {
  if (FILES.join() !== ALL.join()) fail('files', `api.rs serves ${FILES.length} of the ${ALL.length} page files, or in another order`);
  const ctx = vm.createContext({});
  vm.runInContext(read('assets/panel/js/08-translations.js'), ctx);
  const have = new Set(Object.keys(ctx.FA));
  const src = FILES.filter((f) => !f.startsWith('08')).map((f) => read('assets/panel/js/' + f)).join('\n');
  const un = (s) => s.replace(/\\'/g, "'").replace(/\\"/g, '"').replace(/\\n/g, '\n');
  const STR = `(?:'((?:[^'\\\\]|\\\\.)*)'|"((?:[^"\\\\]|\\\\.)*)")`;
  const used = new Set();
  for (const m of src.matchAll(new RegExp(`\\bt\\(\\s*${STR}`, 'g'))) used.add(un(m[1] ?? m[2]));
  for (const m of src.matchAll(new RegExp(`\\bt\\([^()]*\\?\\s*${STR}\\s*:\\s*${STR}`, 'g'))) for (const i of [1, 2, 3, 4]) if (m[i] !== undefined) used.add(un(m[i]));
  for (const k of used) if (/[A-Za-z]{3}/.test(k) && !have.has(k)) fail('words', `no Persian for "${k}"`);
}

async function main() {
  words();
  const only = process.argv.slice(2);
  const browser = await chromium.launch({ args: ['--no-sandbox', '--disable-gpu'] });
  // every page of every screen is a job of its own; a few run side by side (each in its own tab), in the listed order
  const jobs = [];
  for (const v of VIEWS) {
    const cx = await browser.newContext({ viewport: { width: v.width, height: v.height }, deviceScaleFactor: 1 });
    await cx.addInitScript(([lang, theme]) => { localStorage.setItem('kk_lang', lang); localStorage.setItem('kk_theme', theme); }, [v.lang, v.theme]);
    for (const page of PAGES) if (!only.length || only.includes(page[0])) jobs.push([v, cx, page]);
  }
  const work = async () => { for (let j; (j = jobs.shift());) await check(...j); };
  await Promise.all(Array.from({ length: TABS }, work));
  await browser.close();
  bad.sort().forEach((x) => console.log('✕ ' + x));
  console.log(bad.length ? `${bad.length} problem(s)` : `every page is fine (${PAGES.length} views, ${VIEWS.length} screens)`);
  process.exit(bad.length ? 1 : 0);
}

// one page on one screen
async function check(v, cx, [name, hash, act]) {
  const where = `${name}/${v.name}`;
  const p = await cx.newPage();
  p.on('pageerror', (e) => fail(where, `script error: ${e.message}`));
  p.on('dialog', (d) => d.dismiss());
  await p.route('**/*', (r) => {
    const u = new URL(r.request().url());
    const send = (type, body) => r.fulfill({ status: 200, contentType: type, body });
    if (u.pathname === '/admin') return send('text/html; charset=utf-8', INDEX);
    if (u.pathname === '/assets/kanki-panel.js') return send('application/javascript; charset=utf-8', JS_SAID);
    if (u.pathname === '/assets/kanki-panel.css') return send('text/css; charset=utf-8', CSS);
    if (u.pathname === '/assets/vazirmatn.woff') return send('font/woff', FONT);
    if (u.pathname === '/api/qr') return send('image/svg+xml', '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 29 29"><path d="M1 1h7v7H1zM21 1h7v7h-7zM1 21h7v7H1zM11 11h8v8h-8z"/></svg>');
    const a = r.request().method() === 'GET' ? answer(u) : { ok: true };
    if (a === undefined) { fail(where, `unknown request ${r.request().method()} ${u.pathname}`); return r.fulfill({ status: 404, contentType: 'application/json', body: '{"error":"not found"}' }); }
    return send('application/json', JSON.stringify(v.hostile ? hostile(a, v.hostile) : a));
  });
  await p.goto('https://panel.example.com/admin' + hash);
  try {
    await p.waitForSelector('#pg > *', { timeout: 8000 });
    await p.waitForTimeout(350);
    if (act) { await p.evaluate(act); await p.waitForTimeout(350); }
  } catch (e) { if (!v.otherIds) fail(where, `did not open: ${e.message.split('\n')[0]}`); }
  if (v.hostile) {
    if (!(await p.$('#pg > *'))) fail(where, 'the page is empty');
    (await p.evaluate(gotIn)).forEach((x) => fail(where, x));
    return p.close();
  }
  const r = await p.evaluate((list) => {
    const w = document.documentElement.clientWidth, out = [];
    if (document.documentElement.scrollWidth > w + 1) {
      const e = [...document.querySelectorAll('body *')].filter((x) => { const b = x.getBoundingClientRect(); return b.width && (b.right > w + 1 || b.left < -1) && getComputedStyle(x).position !== 'fixed'; })[0];
      out.push(`wider than the screen (${document.documentElement.scrollWidth} > ${w})${e ? ': ' + e.tagName + '.' + e.className : ''}`);
    }
    const ask = document.querySelector('#ask.on #askbox'), win = ask || document.querySelector('#modal.on #mbox'), root = win || document.querySelector('#pg');
    if (document.querySelector('select')) out.push('a native <select>');
    if (list && !document.querySelector('#kpick .kp-o')) out.push('the list did not open');
    // a window: its head (with the close button) and its foot are in view, and only the middle scrolls
    if (win) {
      const H = window.innerHeight, x = win.querySelector('.mx'), f = win.querySelector('.mfoot'), b = win.querySelector('.mbody');
      if (!b) out.push('a window without a body');
      if (!f) out.push('a window without a foot');
      const mid = b && !list && b.scrollHeight > b.clientHeight + 1;
      if (mid) b.scrollTop = b.scrollHeight;
      for (const [n, e] of [['close button', x], ['foot', f]]) {
        const q = e && e.getBoundingClientRect();
        if (n === 'close button' && !e && !ask) out.push('a window without a close button');
        if (q && (q.top < 0 || q.bottom > H + 1 || !q.height)) out.push(`the ${n} of the window is not in view`);
      }
      if (mid) b.scrollTop = 0;
      if (win.scrollHeight > win.clientHeight + 2) out.push('the window itself is cut');
      // what is placed absolutely in the middle belongs to the middle: held by something outside, it does not scroll along
      const loose = b && [...b.querySelectorAll('*')].find((e) => e.offsetParent && !b.contains(e.offsetParent) && getComputedStyle(e).position === 'absolute');
      if (loose) out.push(`${loose.tagName}.${loose.className} does not scroll with the window`);
    }
    // one way to save at a time: the bar, or the button of the window
    if (win && document.querySelector('#ksave:not([hidden])')) out.push('the save bar is under a window');
    for (const b of root.querySelectorAll('button,.btn,.b2,h2,h3')) {
      if (b.offsetParent && !b.classList.contains('vh') && b.scrollWidth > b.clientWidth + 2 && getComputedStyle(b).overflow !== 'visible' && getComputedStyle(b).textOverflow !== 'ellipsis') out.push(`cut text in ${b.tagName}.${b.className}: "${b.textContent.trim().slice(0, 40)}"`);
    }
    // a control pushed out of the screen (nothing scrolls there, so it cannot be reached)
    for (const c of root.querySelectorAll('button,k-select,input,a.btn,a.b2')) {
      const b = c.getBoundingClientRect();
      if (!b.width || !c.offsetParent || (b.left >= -1 && b.right <= w + 1) || getComputedStyle(c).opacity === '0') continue;
      let a = c.parentElement;
      while (a && a.tagName !== 'K-TABS' && !/auto|scroll/.test(getComputedStyle(a).overflowX)) a = a.parentElement;
      if (!a || a === document.documentElement || a === document.body) out.push(`outside the screen: ${c.tagName}#${c.id}.${c.className} (${Math.round(b.left)}…${Math.round(b.right)} of ${w})`);
    }
    const far = root.innerText.match(/.{0,20}[۰-۹٠-٩].{0,20}/);
    if (far) out.push('digits that are not English: ' + far[0]);
    if (/\bundefined\b|\bNaN\b|\[object /.test(root.innerText)) out.push('a broken value in the text: ' + (root.innerText.match(/.{0,30}(undefined|NaN|\[object ).{0,20}/) || [''])[0]);
    if (/\bvv\d/.test(root.innerText)) out.push('a version with its v twice: ' + root.innerText.match(/.{0,20}\bvv\d.{0,12}/)[0]);
    if (document.documentElement.lang === 'fa' || localStorage.getItem('kk_lang') === 'fa') {
      const tw = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
      for (let n; (n = tw.nextNode());) {
        const s = n.textContent.trim(), e = n.parentElement;
        if (!/^[A-Z][a-z']+,?( [a-z(][a-z'()]*,?){2,}/.test(s) || !e || !e.offsetParent || e.closest('.ltr,[dir=ltr],pre,code,textarea,script,style')) continue;
        out.push('English in the Persian page: ' + s.slice(0, 60));
      }
    }
    for (const k of Object.keys(window.NO_FA || {})) out.push(`no Persian for "${k}"`);
    const err = document.querySelector('#toast.e');
    if (err && getComputedStyle(err).display !== 'none') out.push('an error message: ' + err.textContent.trim());
    return out;
  }, name.startsWith('pick'));
  r.forEach((x) => fail(where, x));
  if (SHOTS) await p.screenshot({ path: path.join(SHOTS, `${v.name}-${name}.png`), fullPage: !(await p.$('#modal.on,#ask.on,#kpick')) });
  await p.close();
}
main().catch((e) => { console.error(e); process.exit(1); });
