#!/usr/bin/env node
// The panel's and the account page's layout gate (3.79): headless Chromium at 360, 430 and 1280 px with a recorded API.
// Users: the four states (Online · Offline · All · Finished) on ONE line each, in one row of four equal columns (two by two
// on a phone), sort + protocol in two columns, every name whole on its card with its tier crown and one word on the time
// left. Users stand in two equal columns everywhere (the list, the usage in «Traffic», the trials), in one on a phone. The user's
// window: a head and a foot that stay, the tier only shown, the devices once each behind one line. Edit / New user: the
// same head and foot whatever is scrolled, the quick adds, the tier as three cards that set the cores, the servers by
// tier or by hand, one save button and no other. The browser's account page (sub.html,
// served with the panel's own CSP): the ring and the facts, the tabs a tier has, a link or a config asked for only when it
// is tapped, the QR window, both languages and themes, nothing that plays or draws by itself, no CSP or console error. Everywhere: no
// horizontal overflow, no clipped button text, no script error.
// Usage: node scripts/panel-audit.js   (exit 1 on any failure)
'use strict';
const fs = require('fs');
const path = require('path');
const { chromium } = require('playwright');

const ROOT = path.join(__dirname, '..');
// the very order the program serves them in
const JS_ORDER = [...fs.readFileSync(path.join(ROOT, 'src/panel/api/page.rs'), 'utf8').matchAll(/include_str!\("[./]*\/assets\/panel\/js\/([\w-]+\.js)"\)/g)].map((m) => m[1]);
const PANEL_JS = JS_ORDER.map((f) => fs.readFileSync(path.join(ROOT, 'assets/panel/js', f), 'utf8')).join('');
const PANEL_CSS = [...fs.readFileSync(path.join(ROOT, 'src/panel/api/page.rs'), 'utf8').matchAll(/include_str!\("[./]*\/(assets\/panel\/css\/[\w-]+\.css)"\)/g)].map((m) => fs.readFileSync(path.join(ROOT, m[1]), 'utf8')).join('');
const INDEX = fs.readFileSync(path.join(ROOT, 'assets/panel/index.html'), 'utf8');
const SUB = fs.readFileSync(path.join(ROOT, 'assets/sub/sub.html'), 'utf8');
// the policy and the media exactly as the binary sends them
const API_RS = fs.readFileSync(path.join(ROOT, 'src/panel/api/page.rs'), 'utf8');
const SUB_CSP = (API_RS.match(/pub const SUB_CSP: &str = "([^"]+)";/) || [])[1];
if (!SUB_CSP) throw new Error('SUB_CSP not found in src/panel/api/page.rs');
const MEDIA = {
  '/assets/kanki-logo.webp': ['image/webp', 'assets/sub/kanki-logo.webp'],
  '/assets/vazirmatn.woff': ['font/woff', 'assets/fonts/vazirmatn.woff'],
};
for (const k of Object.keys(MEDIA)) MEDIA[k].push(fs.readFileSync(path.join(ROOT, MEDIA[k][1])));
const SHOTS = process.env.SHOTS || '';
const NOW = Math.floor(Date.now() / 1000);

const user = (id, name, tier, protos, o) => Object.assign({
  id, username: name, subscription_id: 'c' + id, code: 'kanki-' + id + '-c', link: 'https://sub.kanki.test/sub/kanki-' + id,
  traffic_limit_gb: 50, traffic_used_gb: 12.5, used_bytes: 12.5 * 2 ** 30, expires_at: '', expires_ts: NOW + 20 * 86400,
  max_connections: 2, online_connections: 0, enabled: true, status: 'Active', protocols: protos, nodes: '', notes: '', tier, strict: false,
  tg_id: 0, created_at: '', last_seen_at: '', last_seen_ts: NOW - 300, live: [], after_limit: {}, devices: [],
}, o || {});
const USERS = [
  user(1, 'mahtab87', 'vip', 'xray,hy2,awg,wg', { online_connections: 1, live: [{ p: 'wg', s: 'DE', cc: 'DE' }], notes: 'VIP customer' }),
  user(2, 'sara', 'pro', 'xray,hy2,awg,wg', { online_connections: 1, live: [{ p: 'awg', s: 'NL', cc: 'NL', t: 1 }],
    devices: [{ app: 'v2rayNG', kind: 'android', ip: '5.1.1.1', last: NOW - 60 }, { app: 'v2rayNG', kind: 'android', ip: '5.1.1.1', last: NOW - 7200 },
      { app: 'AmneziaVPN', kind: 'ios', ip: '5.1.1.2', last: NOW - 600 }, { app: 'V2Box', kind: 'ios', ip: '5.1.1.3', last: NOW - 3600 },
      { app: 'Kanki Android', kind: 'android', ip: '5.1.1.4', last: NOW - 86400, kanki: true }, { app: 'v2rayN', kind: 'windows', ip: '5.1.1.5', last: NOW - 2 * 86400 },
      { app: 'Hiddify', kind: 'android', ip: '5.1.1.6', last: NOW - 3 * 86400 }] }),
  user(3, 'abcdefghijkl', 'basic', 'xray,hy2'),
  user(7, 'Wmwmwmwmwmwm', 'vip', 'xray,hy2,awg,wg', { online_connections: 2, live: [{ p: 'xray', s: 'DE', cc: 'DE' }] }),
  user(4, 'nima', 'basic', 'xray,hy2', { status: 'Expired', expires_ts: NOW - 86400 }),
  user(5, 'oldgamer', 'gaming', 'awg,wg'),
  user(6, 'olduser', 'v2ray', 'xray', { traffic_limit_gb: 0, max_connections: 0 }),
  user(8, 'closed', 'basic', 'xray,hy2', { enabled: false, status: 'Disabled' }),
];
const NODES = [
  { id: 'local', name: 'Main', role: 'hybrid', cc: 'DE', allowed_tiers: ['basic', 'pro', 'vip'], accept_all: true, enabled: true, online: true, info: {} },
  { id: 'n2', name: 'Netherlands-Amsterdam', role: 'antifilter', cc: 'NL', allowed_tiers: ['basic', 'pro', 'vip'], accept_all: true, enabled: true, online: true, info: {} },
  { id: 'n3', name: 'VIP-Frankfurt', role: 'hybrid', cc: 'DE', allowed_tiers: ['vip'], accept_all: true, enabled: true, online: true, info: {} },
  { id: 'n4', name: 'Sweden', role: 'gaming', cc: 'SE', allowed_tiers: ['pro', 'vip'], accept_all: true, enabled: true, online: true, info: {} },
  { id: 'ir', name: 'Iran entry', role: 'iran', cc: 'IR', allowed_tiers: ['basic', 'pro', 'vip'], accept_all: true, enabled: true, online: true, info: {} },
];
const TRIALS = [1, 2, 3].map((i) => ({ id: 20 + i, username: 'trial' + i, source: i % 2 ? 'app' : 'bot', device: 'd' + i, tg_id: i % 2 ? 0 : 987654321, left_s: 5000 * i, used_mb: 20 * i, quota_mb: 500, online: i === 1 }));
const ME = { version: '3.78.0', lang: 'fa', theme: 'dark', color: 'gold', panel_name: 'Kanki', default_tier: 'vip', def_gb: 30, def_days: 30, def_conns: 1, user: 'admin', scopes: ['*'] };
const OVERVIEW = { users: 7, active: 6, online: 3, expired: 1, trials: 0, traffic_gb: 120 };
const SETTINGS = Object.assign({}, ME, { upgrade_credit_pct: '85', pricing: JSON.stringify({ services: { basic: { base: 25000, mult: 1 }, pro: { base: 37000, mult: 1.1 }, vip: { base: 50000, mult: 1 } } }) });

const fails = [];
const fail = (where, what) => fails.push(`${where}: ${what}`);

async function panel(browser, vp) {
  const ctx = await browser.newContext({ viewport: vp, deviceScaleFactor: 1, isMobile: vp.width < 600, hasTouch: vp.width < 600 });
  await ctx.addInitScript(() => { try { localStorage.setItem('kk_lang', 'fa'); localStorage.setItem('kk_theme', 'dark'); } catch (e) { /* storage off */ } });
  const p = await ctx.newPage();
  const errors = [];
  p.on('pageerror', e => errors.push('pageerror: ' + e.message));
  const posts = [];
  await p.route('**/*', async (r) => {
    const u = new URL(r.request().url()), m = r.request().method();
    const json = (v) => r.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify(v) });
    if (u.pathname === '/') return r.fulfill({ status: 200, contentType: 'text/html; charset=utf-8', body: INDEX.replace(/<script src="\/assets\/kanki-hub\.js[^"]*"><\/script>/, '') });
    if (u.pathname.startsWith('/assets/kanki-panel.js')) return r.fulfill({ status: 200, contentType: 'text/javascript', body: PANEL_JS });
    if (u.pathname.startsWith('/assets/kanki-panel.css')) return r.fulfill({ status: 200, contentType: 'text/css', body: PANEL_CSS });
    if (m !== 'GET') { posts.push([m, u.pathname, r.request().postData()]); return json({ ok: true }); }
    const map = { '/api/me': ME, '/api/users': USERS, '/api/overview': OVERVIEW, '/api/nodes': NODES, '/api/settings': SETTINGS, '/api/trials': { trials: TRIALS, devices_claimed: 0 }, '/api/live': { rx: 1, tx: 1 }, '/api/servers/traffic': { servers: [] } };
    if (map[u.pathname]) return json(map[u.pathname]);
    if (u.pathname.startsWith('/api/')) return json({});
    return r.fulfill({ status: 404, body: '' });
  });
  await p.goto('https://panel.kanki.test/#users');
  await p.waitForSelector('#ust .uf-b', { timeout: 15000 });
  await p.evaluate(() => document.fonts && document.fonts.ready);
  return { p, ctx, errors, posts };
}

// no horizontal overflow, no clipped button text inside `root`
async function clean(p, where, root) {
  const issues = await p.evaluate((root) => {
    const out = [], de = document.documentElement;
    if (de.scrollWidth > window.innerWidth + 1) out.push(`page overflow ${de.scrollWidth} > ${window.innerWidth}`);
    const scope = document.querySelector(root) || document;
    if (scope.scrollWidth > scope.clientWidth + 1 && root !== 'body') out.push(`${root} overflows ${scope.scrollWidth} > ${scope.clientWidth}`);
    for (const b of scope.querySelectorAll('button, k-select, label.uf-core, label.uf-srv, .tb')) {
      if (!b.offsetParent) continue;
      if (b.scrollWidth > b.clientWidth + 2) out.push(`clipped «${b.textContent.trim().slice(0, 30)}» ${b.scrollWidth}>${b.clientWidth}`);
      const r = b.getBoundingClientRect();
      if (r.right > window.innerWidth + 1 || r.left < -1) out.push(`out of the screen «${b.textContent.trim().slice(0, 30)}»`);
    }
    return out;
  }, root);
  issues.forEach(x => fail(where, x));
}

// the elements of `sel` sit in exactly `n` columns of one row each `per` (rows of equal tops)
async function grid(p, where, sel, cols, count) {
  const r = await p.$$eval(sel, es => es.filter(e => e.offsetParent).map(e => { const b = e.getBoundingClientRect(); return [Math.round(b.top), Math.round(b.left), Math.round(b.width)]; }));
  if (count != null && r.length !== count) return fail(where, `${sel}: ${r.length} items, want ${count}`);
  const rows = {};
  r.forEach(x => { (rows[x[0]] = rows[x[0]] || []).push(x); });
  const sizes = Object.keys(rows).sort((a, b) => a - b).map(k => rows[k].length);
  const want = []; for (let i = 0; i < r.length; i += cols) want.push(Math.min(cols, r.length - i));
  if (sizes.join() !== want.join()) fail(where, `${sel}: rows ${JSON.stringify(sizes)}, want ${JSON.stringify(want)}`);
  const ws = r.map(x => x[2]);
  if (Math.max(...ws) - Math.min(...ws) > 2 && cols > 1) fail(where, `${sel}: unequal widths ${JSON.stringify(ws)}`);
}

// a window: its head and its foot do not move when what is between them scrolls, and nothing scrolled shows through
async function frame(p, where, button) {
  const seen = [];
  for (const y of [0, 260, 1e6]) {
    await p.$eval('#mbox .mbody', (e, y) => { e.scrollTop = y; }, y);
    await p.waitForTimeout(60);
    seen.push(await p.evaluate((sel) => {
      const m = document.getElementById('mbox').getBoundingClientRect(), h = document.querySelector('#mbox > .mh'), r = h.getBoundingClientRect(), b = document.querySelector(sel).getBoundingClientRect(), x = document.querySelector('#mbox > .mh .mx').getBoundingClientRect();
      const hits = [0.15, 0.5, 0.85].map((f) => { const e = document.elementFromPoint(r.left + r.width * f, r.top + r.height * 0.75); return !!(e && h.contains(e)); });
      return { top: Math.round(r.top), foot: Math.round(b.top), hits, ok: r.top >= m.top - 1 && b.height > 30 && b.bottom <= Math.min(m.bottom, window.innerHeight) + 1 && x.height > 30 && x.bottom <= r.bottom + 1 };
    }, button));
  }
  if (seen.some((x) => !x.ok || x.hits.includes(false) || x.top !== seen[0].top || x.foot !== seen[0].foot)) fail(where, 'the head or the foot moves: ' + JSON.stringify(seen));
  await p.$eval('#mbox .mbody', (e) => { e.scrollTop = 0; });
}

async function form(p, where, isNew) {
  await p.waitForSelector('#f_save', { timeout: 5000 });
  await p.waitForTimeout(250);
  const ids = ['f_name', 'f_conn', 'f_en', 'f_gb', 'f_date', 'f_time', 'f_note'].concat(isNew ? ['f_count'] : ['s_rg']);
  for (const id of ids) if (!(await p.$('#' + id))) fail(where, 'missing #' + id);
  const q = await p.$$eval('#qg button, #qd button', (es) => es.map((e) => e.textContent.trim()));
  if (q.join('|') !== '+20|+50|+100|نامحدود|+30|+60|+90|+365|نامحدود') fail(where, 'quick adds: ' + q.join('|'));
  await grid(p, where, '#uf_tier button', 3, 3);
  await frame(p, where, '#f_save');
  // one way to save: the window's own button
  if ((await p.$$('#mbox .btn[id]')).length !== 1 || (await p.$('#ksave'))) fail(where, 'more than one save button');
  // a quick add goes on top of what is there, and the date follows
  const at = await p.evaluate(() => [document.getElementById('f_gb').value, document.getElementById('f_date').value]);
  await p.click('#qg [data-qg="20"]');
  await p.click('#qd [data-qd="30"]');
  const to = await p.evaluate(() => [document.getElementById('f_gb').value, document.getElementById('f_date').value, document.getElementById('f_prev').textContent]);
  if (+to[0] !== +at[0] + 20 || to[1] === at[1] || !/\d/.test(to[2])) fail(where, 'quick add: ' + JSON.stringify([at, to]));
  await p.evaluate((v) => { for (const [id, x] of [['f_gb', v[0]], ['f_date', v[1]]]) { const e = document.getElementById(id); e.value = x; e.dispatchEvent(new Event('input', { bubbles: true })); } }, at);
  // the cores: all four with their whole names, the ones outside the tier locked
  const cores = await p.$$eval('.uf-core', (es) => es.filter((e) => e.offsetParent).map((e) => { const b = e.querySelector('.nm b'); return b.textContent + (b.scrollWidth > b.clientWidth + 1 ? ' (cut)' : ''); }));
  if (cores.join() !== 'Xray,Hysteria2,AmneziaWG,WireGuard') fail(where, 'cores: ' + cores.join());
  // the servers: by the tier until the admin chooses by hand
  if ((await p.$eval('#uf_srvs', (e) => e.dataset.auto)) !== '1') fail(where, 'the servers are not on «Auto»');
  if ((await p.$$('.uf-srv')).length !== 4) fail(where, 'servers: an Iran entry is offered, or one is missing');
  await clean(p, where, '#mbox');
  // PRO: AmneziaWG and WireGuard on; the VIP-only server left out in «Auto»
  await p.click('#uf_tier [data-tier="pro"]');
  await p.waitForTimeout(80);
  const st = await p.$$eval('.f_pr', (es) => es.map((e) => e.value + ':' + (e.checked ? 1 : 0) + (e.disabled ? 'x' : '')).join(' '));
  // 3.82: a new PRO account is AmneziaWG + WireGuard only; an account from before keeps its V2Ray on its own tier
  const wantPro = isNew ? 'xray:0x hy2:0x awg:1 wg:1' : 'xray:1 hy2:1 awg:1 wg:1';
  if (st !== wantPro) fail(where, 'PRO cores: ' + st);
  if (!(await p.$eval('.uf-srv[data-tiers="vip"]', (e) => e.classList.contains('dim') && !e.querySelector('input').checked))) fail(where, 'the VIP-only server is not left out for PRO');
}

// 4.2: the browser's account page, by tier: one card (who, how much is left, six facts), then tabs of rows. The V2Ray
// one has the link, the apps and every config by itself; the PRO one the backup, its Amnezia files (straight and through
// Iran), its WireGuard files (always through Iran) and the apps; an account from before the strict tiers has all of
// them. Persian and English, night and day, no digit but English ones, nothing that plays.
const LINKS = ['vless://a@192.0.2.1:443?type=xhttp&security=reality#SE1', 'vless://c@192.0.2.3:2087?type=ws&security=tls#SE2', 'vless://a@192.0.2.9:443?type=xhttp&security=reality#SE3', 'hysteria2://b@192.0.2.2:8443#NL1'];
const V2 = [{ cc: 'SE', name: '🇸🇪 Sweden · 1', tags: ['VLESS', 'REALITY', 'XHTTP'] }, { cc: 'SE', name: '🇸🇪 Sweden · 2 (CDN)', tags: ['VLESS', 'TLS', 'WS'] }, { cc: 'SE', name: '🇸🇪 Sweden · 3 (🇮🇷 Tunnel)', tags: ['VLESS', 'REALITY', 'XHTTP'] }, { cc: 'NL', name: '🇳🇱 Netherlands · 1 (a rather long note for a phone)', tags: ['HY2'] }];
const wgFile = (file, proto, cc, flag, country, fa, iran, n) => ({ file, proto, cc, flag, country, fa, iran, path: `/api/config/1/${proto === 'WG' ? 'wireguard' : 'amneziawg'}`, q: 'sub=x&node=' + n });
const WG = [wgFile('Amz.DE.conf', 'AWG', 'DE', '🇩🇪', 'Germany', 'آلمان', false, 'n1'), wgFile('Iran.Germany.conf', 'WG', 'DE', '🇩🇪', 'Germany', 'آلمان', true, 'n1~t'), wgFile('Amz.Iran.DE.conf', 'AWG', 'DE', '🇩🇪', 'Germany', 'آلمان', true, 'n1~t'), wgFile('Iran.Sweden.conf', 'WG', 'SE', '🇸🇪', 'Sweden', 'سوئد', true, 'n4~t')];
const ACCOUNTS = [
  { key: 'v2ray', tier: 'basic', v2: true, wg: false, tabs: ['link', 'apps', 'conf'], apps: { a: 'v2rayNG,Hiddify,v2RayTun,FlClash', i: 'Streisand,V2Box,Happ,Shadowrocket', w: 'v2rayN,Hiddify,FlClash', m: 'Hiddify,v2rayN,FlClash,Streisand', l: 'v2rayN,Hiddify,FlClash' } },
  { key: 'pro', tier: 'pro', v2: false, wg: true, tabs: ['am', 'wg', 'apps'], apps: { a: 'AmneziaVPN,AmneziaWG,WireGuard', i: 'AmneziaVPN,AmneziaWG,WireGuard', w: 'AmneziaVPN,AmneziaWG,WireGuard', m: 'AmneziaVPN,AmneziaWG,WireGuard', l: 'AmneziaVPN,WireGuard' } },
  { key: 'old', tier: 'vip', v2: true, wg: true, tabs: ['link', 'apps', 'conf', 'am', 'wg'], apps: { a: 'v2rayNG,Hiddify,v2RayTun,FlClash,AmneziaVPN,AmneziaWG,WireGuard', i: 'Streisand,V2Box,Happ,Shadowrocket,AmneziaVPN,AmneziaWG,WireGuard', w: 'v2rayN,Hiddify,FlClash,AmneziaVPN,AmneziaWG,WireGuard', m: 'Hiddify,v2rayN,FlClash,Streisand,AmneziaVPN,AmneziaWG,WireGuard', l: 'v2rayN,Hiddify,FlClash,AmneziaVPN,WireGuard' } },
  { key: 'ended', tier: 'basic', v2: true, wg: false, tabs: ['link', 'apps', 'conf'], over: { active: false, status: 'Limited', used_gb: 30, v2: [], last_seen: 0 } },
];

async function accountPages(browser, vp, w) {
  for (const c of ACCOUNTS) for (const [lang, theme] of [['fa', 'dark'], ['en', 'light']]) {
    const where = `${w} account ${c.key} ${lang}`;
    const ctx = await browser.newContext({ viewport: vp, deviceScaleFactor: 1, userAgent: 'Mozilla/5.0 (Linux; Android 14) AppleWebKit/537.36 Chrome/126 Mobile Safari/537.36' });
    await ctx.addInitScript(([l, t]) => { localStorage.setItem('kk_sub_lang', l); localStorage.setItem('kk_sub_theme', t); }, [lang, theme]);
    await ctx.grantPermissions(['clipboard-read', 'clipboard-write'], { origin: 'https://sub.kanki.test' }).catch(() => null);
    const q = await ctx.newPage();
    const errs = [], went = [];
    q.on('pageerror', e => errs.push(e.message));
    q.on('console', m => { if (m.type() === 'error' && !/v2rayng|v2box|streisand|hiddify|clash|scheme/i.test(m.text())) errs.push('console: ' + m.text()); });
    const data = Object.assign({ sub: 'kanki-1-x', username: 'mahtab87', status: 'Active', active: true, tier: c.tier, strict: c.key !== 'old', limit_gb: 30, used_gb: 5.54, expires_ts: NOW + 12 * 86400 - 60, max_conn: 2,
      last_seen: NOW - 4000, support: '@kanki', link: 'https://sub.kanki.test/sub/h/abc', v2: c.v2 ? V2 : [], wg: c.wg ? WG : [], amnezia: c.wg, sections: { v2ray: c.v2, amnezia: c.wg, wg: c.wg } }, c.over || {});
    const html = SUB.replace(/\{\{TITLE\}\}/g, 'mahtab87').replace('{{DATA}}', JSON.stringify(data).replace(/</g, '\\u003c'));
    const svg = '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 2 2"><rect width="1" height="1"/></svg>';
    await q.route('**/*', r => {
      const pn = new URL(r.request().url()).pathname;
      went.push(pn);
      if (pn === '/sub/kanki-1-x') return r.fulfill({ status: 200, headers: { 'content-type': 'text/html; charset=utf-8', 'content-security-policy': SUB_CSP }, body: html });
      if (MEDIA[pn]) return r.fulfill({ status: 200, headers: { 'content-type': MEDIA[pn][0] }, body: MEDIA[pn][2] });
      if (/\/qr$/.test(pn)) return r.fulfill({ status: 200, contentType: 'image/svg+xml', body: svg });
      const one = pn.match(/\/v2l\/(\d+)$/);
      if (one) return r.fulfill({ status: 200, contentType: 'text/plain; charset=utf-8', body: LINKS[+one[1]] });
      if (/\/v2all$/.test(pn)) return r.fulfill({ status: 200, contentType: 'text/plain; charset=utf-8', body: LINKS.join('\n') });
      if (/\/text$/.test(pn)) return r.fulfill({ status: 200, contentType: 'text/plain; charset=utf-8', body: '[Interface]' });
      return r.fulfill({ status: 404, body: '' });
    });
    await q.goto('https://sub.kanki.test/sub/kanki-1-x');
    await q.waitForSelector('#tabs button', { timeout: 5000 });
    const clip = async () => { await q.waitForTimeout(250); return q.evaluate(() => navigator.clipboard.readText().catch(e => 'ERR ' + e)); };
    // who, what is left of the volume and of the time (a bar each), and the four facts
    const top = await q.evaluate(() => ({ dir: document.documentElement.dir, th: document.documentElement.dataset.theme, un: document.getElementById('un').textContent, big: [...document.querySelectorAll('.big')].map(e => e.textContent).join('|'),
      pct: [...document.querySelectorAll('.br')].map(e => e.getAttribute('aria-valuenow')).join('|'), facts: [...document.querySelectorAll('.st dd')].map(e => e.textContent.trim()), bad: !!document.querySelector('.mt.bad'), logo: document.querySelector('.hd img').naturalWidth }));
    const ended = c.key === 'ended';
    if (top.dir !== (lang === 'fa' ? 'rtl' : 'ltr') || top.th !== theme || top.un !== 'mahtab87' || top.logo !== 256) fail(where, 'head ' + JSON.stringify(top));
    if (top.big !== (ended ? '0GB|12' : '24.46GB|12') + (lang === 'fa' ? 'روز' : 'days') || top.pct !== (ended ? '0|40' : '82|40') || top.bad !== ended || top.facts.length !== 4 || !/2/.test(top.facts[2])) fail(where, 'what is left ' + JSON.stringify(top));
    const tabs = await q.$$eval('#tabs button', es => es.map(e => e.dataset.t));
    if (tabs.join() !== c.tabs.join()) fail(where, 'tabs ' + tabs);
    for (const t of tabs) {
      await q.click(`#tabs [data-t="${t}"]`);
      await q.waitForTimeout(60);
      const st = await q.evaluate(() => {
        const cw = document.documentElement.clientWidth, out = [];
        if (document.documentElement.scrollWidth > cw) out.push('scrolls sideways');
        for (const b of document.querySelectorAll('main button, main a')) { const r = b.getBoundingClientRect(); if (r.width && !b.closest('.tabs') && (r.left < 0 || r.right > cw + 1)) out.push('outside: ' + b.textContent); if (b.scrollWidth > b.clientWidth + 1) out.push('cut: ' + b.textContent); }
        const tx = document.body.innerText;
        if (/[۰-۹]/.test(tx)) out.push('Persian digits');
        if (/undefined|NaN|\[object/.test(tx)) out.push('a broken value');
        if (/kanki-1-x/.test(tx)) out.push('the code is shown');
        if (document.querySelector('audio,video,canvas')) out.push('media');
        return out;
      });
      st.forEach(x => fail(`${where} ${t}`, x));
      if (SHOTS && lang === 'fa') await q.screenshot({ path: `${SHOTS}/account-${c.key}-${w}-${t}.png`, fullPage: true });
      if (SHOTS && lang === 'en' && t === tabs[0]) await q.screenshot({ path: `${SHOTS}/account-${c.key}-${w}-en.png`, fullPage: true });
    }
    if (c.v2) {
      await q.click('#tabs [data-t=link]');
      await q.click('#pane .row [data-a=lc]');
      if ((await clip()) !== data.link) fail(where, 'the link was not copied');
      await q.click('#pane [data-a=lq]');
      if (!(await q.$eval('#mod', e => e.classList.contains('on'))) || !/\/sub\/kanki-1-x\/qr$/.test(await q.$eval('#qi', e => e.src))) fail(where, 'QR of the link');
      await q.click('#mc');
      await q.click('#tabs [data-t=conf]');
      const n = await q.$$eval('#pane .row', es => es.length);
      if (n !== data.v2.length) fail(where, `${n} config rows`);
      if (n) {
        if ((await q.$eval('#pane .row .tgs', e => e.innerText.replace(/\s+/g, ' ').trim())) !== 'VLESS REALITY XHTTP') fail(where, 'tags of a config');
        await q.click('#pane [data-a=vc][data-i="1"]');
        if ((await clip()) !== LINKS[1]) fail(where, 'a config was not copied');
        await q.click('#pane [data-a=all]');
        if ((await clip()) !== LINKS.join('\n')) fail(where, 'copy all');
        await q.click('#pane [data-a=vq][data-i="2"]');
        if (!/\/v2l\/2\/qr$/.test(await q.$eval('#qi', e => e.src))) fail(where, 'QR of a config');
        await q.keyboard.press('Escape');
      } else if (!(await q.$('#pane .empty'))) fail(where, 'nothing says that there is no config');
    } else if (went.some(x => /v2l|v2all/.test(x))) fail(where, 'a V2Ray link was asked for');
    if (c.wg) {
      // plain WireGuard does not connect straight from Iran: its tab holds only its own files, all through Iran
      const files = async (t) => { await q.click(`#tabs [data-t=${t}]`); return q.$$eval('#pane .row', es => es.map(e => e.querySelector('.tag').textContent + ':' + e.querySelector('small').textContent).join('|')); };
      const [iran, straight] = lang === 'fa' ? ['از راه ایران', 'مستقیم'] : ['through Iran', 'direct'];
      const am = await files('am');
      if (!am.startsWith('VPN:') || !am.includes('|ZIP:') || !am.endsWith(`|AWG:${straight}|AWG:${iran}`)) fail(where, 'Amnezia rows ' + am);
      await q.click('#pane [data-a=wq]');
      if (!/\/api\/config\/1\/amneziawg\/qr$/.test(new URL(await q.$eval('#qi', e => e.src)).pathname)) fail(where, 'QR of a file');
      await q.click('#mc');
      const wg = await files('wg');
      if (!wg.startsWith('ZIP:') || !wg.endsWith(`|WG:${iran}|WG:${iran}`)) fail(where, 'WireGuard rows ' + wg);
      await q.click('#pane [data-a=wc]');
      if ((await clip()) !== '[Interface]') fail(where, 'a file was not copied');
    }
    if (c.apps) {
      await q.click('#tabs [data-t=apps]');
      for (const os of ['i', 'w', 'm', 'l', 'a']) {
        await q.click(`#pane [data-a=os][data-i=${os}]`);
        const got = await q.$$eval('.apps .m b', es => es.map(e => e.textContent).join());
        if (got !== c.apps[os]) fail(where, `apps on ${os}: ${got}`);
        const links = await q.$$eval('.apps a', es => es.map(e => e.getAttribute('href')));
        if (links.some(l => !/^(\/dl\/|https:\/\/(play\.google\.com|apps\.apple\.com|download\.wireguard\.com|www\.wireguard\.com\/install)\/)/.test(l))) fail(where, 'a download from elsewhere ' + links);
      }
      const adds = await q.$$eval('.apps [data-a=add]', es => es.map(e => e.dataset.u));
      if (c.v2 ? !(adds.length === 4 && adds.every(a => /^(v2rayng|hiddify|clash|v2raytun):\/\//.test(a) && (a.includes(data.link) || a.includes(encodeURIComponent(data.link))))) : adds.length) fail(where, 'one-tap import ' + JSON.stringify(adds));
    }
    // the choices are kept
    await q.click('#lg');
    await q.click('#th');
    const now = await q.evaluate(() => [document.documentElement.lang, document.documentElement.dataset.theme, localStorage.getItem('kk_sub_lang'), localStorage.getItem('kk_sub_theme')].join());
    const L2 = lang === 'fa' ? 'en' : 'fa', T2 = theme === 'dark' ? 'light' : 'dark';
    if (now !== [L2, T2, L2, T2].join()) fail(where, 'language or look: ' + now);
    errs.forEach(e => fail(where, e));
    await ctx.close();
  }
}

(async () => {
  const browser = await chromium.launch({ args: ['--no-sandbox', '--disable-gpu'] });
  for (const vp of [{ width: 360, height: 780 }, { width: 430, height: 932 }, { width: 1280, height: 800 }]) {
    const w = `${vp.width}`;
    const { p, ctx, errors, posts } = await panel(browser, vp);
    // the users list
    const tabs = await p.$$eval('#ust .uf-b', es => es.map(e => {
      const r = e.getBoundingClientRect(), d = e.querySelector('.dot'), l = e.querySelector('span:not(.dot)').getBoundingClientRect(), b = e.querySelector('b').getBoundingClientRect();
      return { t: e.innerText.replace(/\s+/g, ' ').trim(), h: r.height, dot: d ? d.className : '', one: Math.abs((l.top + l.bottom) / 2 - (b.top + b.bottom) / 2) < 3 && (!d || Math.abs(d.getBoundingClientRect().top + 4 - (l.top + l.bottom) / 2) < 4),
        emoji: /\p{Extended_Pictographic}/u.test(e.textContent) };
    }));
    if (tabs.length !== 4 || !/^آنلاین 3$/.test(tabs[0].t) || !/^آفلاین 5$/.test(tabs[1].t) || !/^همه 8$/.test(tabs[2].t) || !/^پایان‌یافته 2$/.test(tabs[3].t)) fail(w, 'status pills: ' + JSON.stringify(tabs));
    if (tabs.map(x => x.dot).join() !== ['dot g', 'dot n', '', 'dot y'].join()) fail(w, 'status dots: ' + JSON.stringify(tabs.map(x => x.dot)));
    for (const x of tabs) if (x.h > 48 || x.h < 36 || !x.one || x.emoji) fail(w, 'status pill not one compact line: ' + JSON.stringify(x));
    await grid(p, w + ' users', '#ust .uf-b', vp.width < 620 ? 2 : 4, 4);
    await grid(p, w + ' users', '.usel k-select', 2, 2);
    if (!(await p.$eval('#ust .uf-b.on', e => e.dataset.f === 'online'))) fail(w, 'the list does not open on «Online»');
    // each state lists its own: an account that is switched off is offline and finished, never in none of them
    for (const [f, names] of [['offline', 'abcdefghijkl,closed,nima,oldgamer,olduser'], ['finished', 'closed,nima'], ['all', USERS.map(u => u.username).sort().join()]]) {
      await p.click(`#ust [data-f="${f}"]`);
      await p.waitForTimeout(150);
      const got = await p.$$eval('#ul .uchip .nm', es => es.map(e => e.textContent).sort().join());
      if (got !== names || (await p.$eval('#ust .uf-b.on', e => e.dataset.f)) !== f) fail(w, `«${f}» lists ${got}`);
    }
    await grid(p, w + ' users cards', '#ul .uchip', vp.width < 620 ? 1 : 2, USERS.length);
    // a card: the online dot, the whole name, the tier crown; at the end the time left, or the state when it is not active
    const rows = await p.$$eval('#ul .uchip', es => es.map(e => { const h = e.querySelector('.uc-h'), n = h.querySelector('.nm'), c = h.querySelector('.ucr .kc'), d = h.querySelector('.dot'), end = h.lastElementChild,
      hr = h.getBoundingClientRect(), card = e.getBoundingClientRect(), cr = c && c.getBoundingClientRect(), er = end.getBoundingClientRect();
      return { t: n.textContent, crown: c ? c.getAttribute('class') : 'none', tip: c ? (c.querySelector('title') || {}).textContent : '', dot: d ? d.className.trim() : 'none', end: end.textContent.trim(), state: end.className.trim(),
        cut: n.scrollWidth > n.clientWidth + 1 || getComputedStyle(n).textOverflow === 'ellipsis', small: [...e.querySelectorAll('[data-q]')].some(b => { const r = b.getBoundingClientRect(); return r.width < 36 || r.height < 36; }),
        one: !!cr && cr.top >= hr.top - 1 && cr.bottom <= hr.bottom + 1, inside: !!cr && cr.left >= card.left - 1 && cr.right <= card.right + 1 && er.left >= card.left - 1 && er.right <= card.right + 1 }; }));
    for (const n of rows) if (n.cut || !n.one || !n.inside || n.small || !n.end) fail(w, 'user card row: ' + JSON.stringify(n));
    const want = ['Kanki VPN', 'آمنزیا و وایرگارد', 'Xray', 'Xray', 'آمنزیا و وایرگارد', 'Xray', 'Kanki VPN', 'Xray'];
    if (rows.map(n => n.tip).sort().join() !== want.slice().sort().join()) fail(w, 'tier crowns: ' + JSON.stringify(rows.map(n => n.tip)));
    if (!rows.some(n => n.crown === 'kc kc-vip') || !rows.some(n => n.crown === 'kc kc-pro') || !rows.some(n => n.crown === 'kc kc-basic')) fail(w, 'crown colours');
    const row = (name) => rows.find(n => n.t === name) || {};
    if (row('nima').state !== 'kbdg y' || row('mahtab87').state !== 'uc-left' || row('mahtab87').dot !== 'dot g' || row('nima').dot !== 'dot' || row('closed').state !== 'kbdg r') fail(w, 'states: ' + JSON.stringify(rows.map(n => n.t + ':' + n.dot + ':' + n.state)));
    if (rows.map(n => n.t).sort().join() !== USERS.map(u => u.username).sort().join()) fail(w, 'names on the cards: ' + JSON.stringify(rows.map(n => n.t)));
    if (/∞/.test(await p.$eval('#pg', e => e.innerText))) fail(w, '«∞» in place of a word');
    if (SHOTS) await p.screenshot({ path: `${SHOTS}/panel-users-${w}.png` });
    await clean(p, w + ' users', 'body');
    // the user's window: everything about them, the tier only shown (it is changed in the form)
    await p.click('#ul .uchip[data-id="2"] .uc-h');
    await p.waitForSelector('#mbox .us-f', { timeout: 5000 });
    await p.waitForTimeout(250);
    if (!(await p.$('#mbox .us-info .tb-pro')) || (await p.$('#mbox [data-tier], #mbox [data-upg]'))) fail(w, 'user window: the tier is not only shown');
    await clean(p, w + ' window', '#mbox');
    await frame(p, w + ' window', '#mbox .us-f [data-t=edit]');
    // the head: nothing overlapping (dot, name, state, switch, ✕)
    const ov = await p.evaluate(() => {
      const out = [], els = Array.from(document.querySelectorAll('#mbox > .mh > *')).filter(e => e.offsetParent && !e.classList.contains('sp'));
      for (let i = 0; i < els.length; i++) for (let j = i + 1; j < els.length; j++) {
        const a = els[i].getBoundingClientRect(), b = els[j].getBoundingClientRect();
        if (a.left < b.right - 1 && b.left < a.right - 1 && a.top < b.bottom - 1 && b.top < a.bottom - 1) out.push(els[i].className + ' / ' + els[j].className);
      }
      return out;
    });
    if (ov.length) fail(w, 'window head overlaps: ' + JSON.stringify(ov));
    // devices: one line with their number, each device once when it is opened (the repeat dropped)
    const dev = await p.$$('#mbox .mbody > details.secc');
    if (dev.length !== 1 || (await dev[0].evaluate(e => e.open)) || !/\(6\)/.test(await dev[0].$eval('summary', e => e.textContent))) fail(w, 'devices before they are opened');
    else {
      await (await dev[0].$('summary')).click();
      const n = await dev[0].$$eval('.krow', es => es.filter(e => e.offsetParent).map(e => e.innerText.replace(/\s+/g, ' ').trim()));
      if (n.length !== 6 || !/v2rayNG/.test(n[0]) || !/5\.1\.1\.1/.test(n[0])) fail(w, 'devices: ' + JSON.stringify(n));
      await clean(p, w + ' window devices', '#mbox');
    }
    if (SHOTS) await p.screenshot({ path: `${SHOTS}/panel-sheet-${w}.png` });
    await p.click('#mbox .us-f [data-t="edit"]');
    await form(p, w + ' edit', false);
    if (SHOTS) await p.screenshot({ path: `${SHOTS}/panel-edit-${w}.png` });
    await p.click('#f_save');
    await p.waitForTimeout(200);
    const put = posts.filter(x => x[0] === 'PUT' && x[1] === '/api/users/2').pop();
    const body = put ? JSON.parse(put[2]) : {};
    if (body.tier !== 'pro' || body.enabled !== true || JSON.stringify(body.nodes) !== '[]' || body.protocols.join() !== 'xray,hy2,awg,wg') fail(w, 'edit save body ' + JSON.stringify(body));
    await p.evaluate(() => window.closeModal && closeModal());
    await p.evaluate(() => newUser());
    await form(p, w + ' new', true);
    await p.evaluate(() => window.closeModal && closeModal());
    // 4.1: the old addresses of the logs, the bots and the plans lead to where those are now
    for (const [from, to, see] of [['#plans', '#bots', '#bt .bot'], ['#bot', '#bots', '#bt .bot'], ['#logs', '#dash/logs', '#dlogs']]) {
      await p.evaluate(h => { location.hash = h; }, from);
      await p.waitForSelector(see, { timeout: 5000 }).catch(() => fail(w, `${from}: nothing opened`));
      const now = await p.evaluate(() => location.hash);
      if (now !== to) fail(w, `${from} leads to ${now}, not ${to}`);
    }
    // the other lists of people stand like the main one
    for (const [hash, sel, n] of [['#traffic', '#tr_ul .urow', USERS.length], ['#trials', '#trl_l .trl', TRIALS.length]]) {
      await p.evaluate(h => { location.hash = h; }, hash);
      await p.waitForSelector(sel, { timeout: 5000 }).catch(() => null);
      await grid(p, w + ' ' + hash, sel, vp.width < 620 ? 1 : 2, n);
      await clean(p, w + ' ' + hash, 'body');
      if (SHOTS) await p.screenshot({ path: `${SHOTS}/panel-${hash.slice(1)}-${w}.png`, fullPage: true });
    }
    errors.forEach(e => fail(w, e));
    await ctx.close();
    await accountPages(browser, vp, w);
  }
  await browser.close();
  if (fails.length) {
    console.log(`panel audit: ${fails.length} failure(s)`);
    fails.forEach(f => console.log(' - ' + f));
    process.exit(1);
  }
  console.log('panel audit: all checks passed (360, 430, 1280 px; users list, edit and new user, moved pages, sub.html by tier)');
})().catch(e => { console.error(e); process.exit(1); });
