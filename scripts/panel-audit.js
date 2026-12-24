#!/usr/bin/env node
// The panel's and the account page's layout gate (3.79): headless Chromium at 360, 430 and 1280 px with a recorded API.
// Users: the three status pills (● Online · All · ● Expired) on ONE line each (≤ 48 px, CSS dots, no emoji) in one
// row of three equal columns, protocol + sort below in two columns, every name whole on its own row with the tier
// badge (V2Ray / PRO / VIP) and the status below. The user's sheet: a two-row sticky head with nothing overlapping,
// the latest device only until «+N دستگاه دیگر» opens up to five. Edit / New user: an opaque sticky head (nothing
// scrolled shows through), core fields two by two, the quick adds four in a row (English digits), the tier as three
// cards, only the user's own cores (whole names) until «سایر هسته‌ها (+N)», the servers as a summary until «تغییر
// سرورها», the save button pinned in view. Plans: three tier tabs in one row. The browser's account page (sub.html,
// served with the panel's own CSP): the first tab in sight without a scroll, «time left» as a part of the real period, the
// tabs a tier has (they stay at the top of a long list), the visitor's own system among the apps, a link or a config asked
// for only when it is tapped, the QR window, both languages and themes (dark until the visitor chooses), nothing that plays
// or draws by itself, no CSP or console error. Everywhere: no horizontal overflow, no clipped button text, no script error.
// Usage: node scripts/panel-audit.js [width …]   (360, 430, 1280; all by default, each may run by itself; exit 1 on any failure)
'use strict';
const fs = require('fs');
const path = require('path');
const { chromium } = require('playwright');

const ROOT = path.join(__dirname, '..');
// the very order the program serves them in
const JS_ORDER = [...fs.readFileSync(path.join(ROOT, 'src/panel/api/page.rs'), 'utf8').matchAll(/include_str!\("[./]*\/assets\/panel\/js\/([\w-]+\.js)"\)/g)].map((m) => m[1]);
const PANEL_JS = JS_ORDER.map((f) => fs.readFileSync(path.join(ROOT, 'assets/panel/js', f), 'utf8')).join('');
const PANEL_CSS = fs.readFileSync(path.join(ROOT, 'assets/panel/panel.css'), 'utf8');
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
  user(6, 'olduser', 'v2ray', 'xray', { traffic_limit_gb: 0 }),
];
const NODES = [
  { id: 'local', name: 'Main', role: 'hybrid', cc: 'DE', allowed_tiers: ['basic', 'pro', 'vip'], accept_all: true, enabled: true, online: true, info: {} },
  { id: 'n2', name: 'Netherlands-Amsterdam', role: 'antifilter', cc: 'NL', allowed_tiers: ['basic', 'pro', 'vip'], accept_all: true, enabled: true, online: true, info: {} },
  { id: 'n3', name: 'VIP-Frankfurt', role: 'hybrid', cc: 'DE', allowed_tiers: ['vip'], accept_all: true, enabled: true, online: true, info: {} },
  { id: 'n4', name: 'Sweden', role: 'gaming', cc: 'SE', allowed_tiers: ['pro', 'vip'], accept_all: true, enabled: true, online: true, info: {} },
  { id: 'ir', name: 'Iran entry', role: 'iran', cc: 'IR', allowed_tiers: ['basic', 'pro', 'vip'], accept_all: true, enabled: true, online: true, info: {} },
];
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
    const map = { '/api/me': ME, '/api/users': USERS, '/api/overview': OVERVIEW, '/api/nodes': NODES, '/api/settings': SETTINGS, '/api/trials': { trials: [], devices_claimed: 0 } };
    if (map[u.pathname]) return json(map[u.pathname]);
    if (u.pathname.startsWith('/api/')) return json({});
    return r.fulfill({ status: 404, body: '' });
  });
  await p.goto('https://panel.kanki.test/#users');
  await p.waitForSelector('#ust .uf', { timeout: 15000 });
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
    for (const b of scope.querySelectorAll('button, label.uf-core, label.uf-srv, .tb')) {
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

async function form(p, where, isNew) {
  await p.waitForSelector('#f_save', { timeout: 5000 });
  await p.waitForTimeout(250);
  const n = isNew ? 5 : 4; // name, status, quota, users, (count) — the expiry spans the row
  const top2 = await p.$$eval('.uf-g2 > div:not(.full)', es => es.map(e => Math.round(e.getBoundingClientRect().top)));
  if (top2.length !== n) fail(where, `core fields: ${top2.length}`);
  if (top2[0] !== top2[1] || top2[2] !== top2[3] || top2[1] === top2[2]) fail(where, 'core fields are not two by two: ' + JSON.stringify(top2));
  await grid(p, where, '#qg button', 4, 4);
  await grid(p, where, '#qd button', 4, 4);
  const q = await p.$$eval('#qg button, #qd button', es => es.map(e => e.textContent.trim()));
  if (q.join('|') !== '+20 GB|+50 GB|+100 GB|نامحدود|+30 روز|+60 روز|+90 روز|+365 روز') fail(where, 'quick adds: ' + q.join('|'));
  await grid(p, where, '#uf_tier button', 3, 3);
  // the head stays opaque and on top: whatever is scrolled under it never shows through
  await p.$eval('#mbox', (e) => { e.scrollTop = 220; });
  await p.waitForTimeout(80);
  const head = await p.evaluate(() => {
    const h = document.querySelector('#mbox > .mh'), r = h.getBoundingClientRect(), cs = getComputedStyle(h);
    const bg = cs.backgroundColor.match(/[\d.]+/g) || [];
    const hits = [0.15, 0.5, 0.85].map(f => { const e = document.elementFromPoint(r.left + r.width * f, r.top + r.height * 0.75); return !!(e && h.contains(e)); });
    return { opaque: bg.length === 3 || +bg[3] === 1, z: +cs.zIndex, hits, top: r.top };
  });
  if (!head.opaque || head.z < 5 || head.hits.includes(false)) fail(where, 'the sticky head lets scrolled content through: ' + JSON.stringify(head));
  await p.$eval('#mbox', (e) => { e.scrollTop = 0; });
  // the cores: only the user's own until «سایر هسته‌ها (+N)»; whole names
  const want0 = await p.$$eval('.f_pr', es => es.filter(e => e.checked).length);
  const shown0 = await p.$$eval('.uf-core', es => es.filter(e => e.offsetParent).map(e => e.querySelector('.nm b').textContent));
  if (shown0.length !== want0) fail(where, `cores: ${shown0.length} chips shown, the user has ${want0}`);
  for (const nm of shown0) if (!['Xray', 'Hysteria2', 'AmneziaWG', 'WireGuard'].includes(nm)) fail(where, 'core label: ' + nm);
  const clipped = await p.$$eval('.uf-core .nm b', es => es.filter(e => e.offsetParent && e.scrollWidth > e.clientWidth + 1).map(e => e.textContent));
  if (clipped.length) fail(where, 'clipped core names ' + JSON.stringify(clipped));
  if (want0 < 4) {
    const lbl = await p.$eval('#uf_cmore', e => e.offsetParent ? e.textContent.trim() : '');
    if (lbl.replace(/[۰-۹]/g, d => String(d.charCodeAt(0) - 0x06F0)) !== `سایر هسته‌ها (+${4 - want0}) ▾`) fail(where, 'other cores toggle: ' + JSON.stringify(lbl));
    await p.click('#uf_cmore');
    await p.waitForTimeout(60);
    if ((await p.$$eval('.uf-core', es => es.filter(e => e.offsetParent).length)) !== 4) fail(where, 'other cores did not open');
    await clean(p, where + ' cores open', '#mbox');
    await p.click('#uf_cmore');
  }
  // the servers: a summary until «تغییر سرورها»
  if (await p.$eval('#uf_sbox', e => !!e.offsetParent)) fail(where, 'the server grid is open before «تغییر سرورها»');
  const sum = await p.$eval('#uf_ssum', e => e.innerText.replace(/\s+/g, ' ').trim());
  if (!/خودکار \(بر اساس سطح\)/.test(sum) || !/🇩🇪/.test(sum)) fail(where, 'server summary: ' + JSON.stringify(sum));
  await p.click('#uf_smore');
  await p.waitForTimeout(60);
  await grid(p, where, '.uf-srv', p.viewportSize().width >= 900 ? 3 : 2, 4);
  if (!(await p.$('label[for="f_note"]')) || (await p.$eval('label[for="f_note"]', e => e.textContent.trim())) !== 'یادداشت') fail(where, 'the note has no «یادداشت» label');
  // the save button stays in view at the top and at the bottom of the window's content
  for (const y of [0, 1e6]) {
    await p.$eval('#mbox', (e, y) => { e.scrollTop = y; }, y);
    await p.waitForTimeout(80);
    const ok = await p.evaluate(() => { const b = document.getElementById('f_save').getBoundingClientRect(), m = document.getElementById('mbox').getBoundingClientRect(); return b.height > 30 && b.top >= m.top - 1 && b.bottom <= Math.min(m.bottom, window.innerHeight) + 1; });
    if (!ok) fail(where, 'save button not in view at scroll ' + y);
  }
  await clean(p, where, '#mbox');
  // PRO: AmneziaWG and WireGuard on; the VIP-only server dimmed in «Auto»
  await p.click('#uf_tier [data-tier="pro"]');
  await p.waitForTimeout(80);
  const st = await p.$$eval('.f_pr', es => es.map(e => e.value + ':' + (e.checked ? 1 : 0) + (e.disabled ? 'x' : '')).join(' '));
  // 3.82: a new PRO account is AmneziaWG + WireGuard only; an account from before keeps its V2Ray on its own tier
  const wantPro = /new/.test(where) ? 'xray:0x hy2:0x awg:1 wg:1' : 'xray:1 hy2:1 awg:1 wg:1';
  if (st !== wantPro) fail(where, 'PRO cores: ' + st);
  if (!(await p.$eval('.uf-srv[data-tiers="vip"]', e => e.classList.contains('dim') && !e.querySelector('input').checked))) fail(where, 'the VIP-only server is not left out for PRO');
}

// The browser's account page, by tier: one card (who, how much is left, one line of facts), then tabs of rows. The V2Ray
// one has the link, the apps and every config by itself; the PRO one the backup, its Amnezia files (straight and through
// Iran), its WireGuard files (always through Iran) and the apps; an account from before the strict tiers has all of
// them. Persian and English, night and day, no digit but English ones, nothing that plays.
const LINKS = ['vless://a@192.0.2.1:443?type=xhttp&security=reality#SE1', 'vless://c@192.0.2.3:2087?type=ws&security=tls#SE2', 'vless://a@192.0.2.9:443?type=xhttp&security=reality#SE3', 'hysteria2://b@192.0.2.2:8443#NL1', 'vless://a@192.0.2.1:2096?type=xhttp&security=reality#SE4'];
const v2 = (cc, flag, land, fa, n, via, port, tags, note) => ({ cc, flag, fa, n, via, port, tags, note: note || '', name: `${flag} ${land} · ${n}${{ tunnel: ' (🇮🇷 Tunnel)', cdn: ' (CDN)' }[via] || (note ? ` (${note})` : '')}` });
const V2 = [v2('SE', '🇸🇪', 'Sweden', 'سوئد', 1, 'direct', 443, ['VLESS', 'REALITY', 'XHTTP']), v2('SE', '🇸🇪', 'Sweden', 'سوئد', 2, 'cdn', 2087, ['VLESS', 'TLS', 'WS']), v2('SE', '🇸🇪', 'Sweden', 'سوئد', 3, 'tunnel', 443, ['VLESS', 'REALITY', 'XHTTP']), v2('NL', '🇳🇱', 'Netherlands', 'هلند', 1, 'direct', 8443, ['HY2'], 'a rather long note for a phone'), v2('SE', '🇸🇪', 'Sweden', 'سوئد', 4, 'direct', 2096, ['VLESS', 'REALITY', 'XHTTP'])];
// what each config's second line says
const WAYS = { fa: ['مستقیم · پورت 443', 'از راه CDN', 'از راه ایران', 'مستقیم · a rather long note for a phone', 'مستقیم · پورت 2096'], en: ['direct · port 443', 'through a CDN', 'through Iran', 'direct · a rather long note for a phone', 'direct · port 2096'] };
const wgFile = (file, proto, cc, flag, country, fa, iran, n) => ({ file, proto, cc, flag, country, fa, iran, path: `/api/config/1/${proto === 'WG' ? 'wireguard' : 'amneziawg'}`, q: 'sub=x&node=' + n });
const WG = [wgFile('Amz.DE.conf', 'AWG', 'DE', '🇩🇪', 'Germany', 'آلمان', false, 'n1'), wgFile('Iran.Germany.conf', 'WG', 'DE', '🇩🇪', 'Germany', 'آلمان', true, 'n1~t'), wgFile('Amz.Iran.DE.conf', 'AWG', 'DE', '🇩🇪', 'Germany', 'آلمان', true, 'n1~t'), wgFile('Iran.Sweden.conf', 'WG', 'SE', '🇸🇪', 'Sweden', 'سوئد', true, 'n4~t')];
const ACCOUNTS = [
  { key: 'v2ray', tier: 'basic', v2: true, wg: false, tabs: ['link', 'apps', 'conf'], apps: { a: 'v2rayNG,Hiddify,v2RayTun,FlClash', i: 'V2Box,Streisand,Happ,Shadowrocket', w: 'Hiddify,v2rayN,FlClash', m: 'Hiddify,v2rayN,FlClash,Streisand', l: 'Hiddify,v2rayN,FlClash' } },
  { key: 'pro', tier: 'pro', v2: false, wg: true, tabs: ['am', 'wg', 'apps'], apps: { a: 'AmneziaVPN,AmneziaWG,WireGuard', i: 'AmneziaVPN,AmneziaWG,WireGuard', w: 'AmneziaVPN,AmneziaWG,WireGuard', m: 'AmneziaVPN,AmneziaWG,WireGuard', l: 'AmneziaVPN,WireGuard' } },
  { key: 'old', tier: 'vip', v2: true, wg: true, tabs: ['link', 'apps', 'conf', 'am', 'wg'], apps: { a: 'v2rayNG,Hiddify,v2RayTun,FlClash,AmneziaVPN,AmneziaWG,WireGuard', i: 'V2Box,Streisand,Happ,Shadowrocket,AmneziaVPN,AmneziaWG,WireGuard', w: 'Hiddify,v2rayN,FlClash,AmneziaVPN,AmneziaWG,WireGuard', m: 'Hiddify,v2rayN,FlClash,Streisand,AmneziaVPN,AmneziaWG,WireGuard', l: 'Hiddify,v2rayN,FlClash,AmneziaVPN,WireGuard' } },
  { key: 'ended', tier: 'basic', v2: true, wg: false, tabs: ['link', 'apps', 'conf'], over: { active: false, status: 'Limited', used_gb: 30, v2: [], last_seen: 0, expires_ts: NOW + 4000 * 86400 } },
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
    const data = Object.assign({ sub: 'kanki-1-x', username: 'mahtab87', status: 'Active', active: true, tier: c.tier, strict: c.key !== 'old', limit_gb: 30, used_gb: 5.54, start_ts: NOW - 36 * 86400, expires_ts: NOW + 12 * 86400 - 60, max_conn: 2,
      last_seen: NOW - 4000, support: '@kanki', renew: 'https://t.me/kanki_test_bot?start=renew', link: 'https://sub.kanki.test/sub/h/abc', v2: c.v2 ? V2 : [], wg: c.wg ? WG : [], amnezia: c.wg, sections: { v2ray: c.v2, amnezia: c.wg, wg: c.wg } }, c.over || {});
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
    // who (by the brand), what is left of the volume and of the time (a bar each, the time of its own 48 days), the facts
    const top = await q.evaluate(() => ({ dir: document.documentElement.dir, th: document.documentElement.dataset.theme, un: document.getElementById('un').textContent, brand: /Kanki VPN/.test(document.getElementById('sub').textContent), big: [...document.querySelectorAll('.big')].map(e => e.textContent).join('|'),
      pct: [...document.querySelectorAll('.br')].map(e => e.getAttribute('aria-valuenow')).join('|'), facts: [...document.querySelectorAll('#st>*')].map(e => e.textContent.trim()), bad: !!document.querySelector('.mt.bad'), logo: document.querySelector('.hd img').naturalWidth,
      tabs: document.getElementById('tabs').getBoundingClientRect().bottom, row: document.querySelector('#pane .row').getBoundingClientRect().bottom, h: innerHeight, plan: (document.body.innerText.match(/کاربره|2 users/g) || []).length,
      foot: [...document.querySelectorAll('#ft a')].map(e => e.getAttribute('href') + (e.classList.contains('pr') ? '!' : '')).join(' ') }));
    const ended = c.key === 'ended';
    if (top.dir !== (lang === 'fa' ? 'rtl' : 'ltr') || top.th !== theme || top.un !== 'mahtab87' || top.logo !== 256 || !top.brand) fail(where, 'head ' + JSON.stringify(top));
    if (top.big !== (ended ? '0GB|∞' : '24.46GB|12' + (lang === 'fa' ? 'روز' : 'days')) || top.pct !== (ended ? '0|100' : '82|25') || top.bad !== ended || top.facts.length !== 3 || top.facts[1] !== (lang === 'fa' ? '2 کاربره' : '2 users') || top.plan !== 1) fail(where, 'what is left ' + JSON.stringify(top));
    if (top.tabs > top.h * 0.5 || top.row > top.h) fail(where, `the first tab is too low: tabs end at ${top.tabs}, its first row at ${top.row} of ${top.h}`);
    if (top.foot !== `https://t.me/kanki_test_bot?start=renew${ended ? '!' : ''} https://t.me/kanki`) fail(where, 'footer ' + top.foot);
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
      if ((await q.$$('#pane [data-a=lc]')).length !== 1) fail(where, 'more than one button copies the link');
      await q.click('#pane .row [data-a=lc]');
      if ((await clip()) !== data.link) fail(where, 'the link was not copied');
      await q.click('#pane [data-a=lq]');
      if (!(await q.$eval('#mod', e => e.classList.contains('on'))) || !/\/sub\/kanki-1-x\/qr$/.test(await q.$eval('#qi', e => e.src))) fail(where, 'QR of the link');
      await q.click('#mc');
      await q.click('#pane [data-a=auto]');
      if (!(await q.$('#pane .stp')) || !(await q.$('#tabs [data-t=apps][aria-selected=true]'))) fail(where, 'the way without copying does not open the apps');
      await q.click('#tabs [data-t=conf]');
      const n = await q.$$eval('#pane .row', es => es.length);
      if (n !== data.v2.length) fail(where, `${n} config rows`);
      if (n) {
        if ((await q.$eval('#pane .row .tgs', e => e.innerText.replace(/\s+/g, ' ').trim())) !== 'VLESS REALITY XHTTP') fail(where, 'tags of a config');
        const rows = await q.$$eval('#pane .row', es => es.map(e => [e.querySelector('b').textContent.trim(), e.querySelector('small').textContent.trim()]));
        if (rows.map(r => r[1]).join('|') !== WAYS[lang].join('|') || rows[2][0] !== (lang === 'fa' ? '🇸🇪 سوئد · 3' : '🇸🇪 Sweden · 3')) fail(where, 'names of the configs ' + JSON.stringify(rows));
        // far down the list the tabs are still there, and another tab starts at its own top
        await q.evaluate(() => { document.querySelector('.card').style.minHeight = '3000px'; window.scrollTo(0, 1200); });
        if (Math.abs(await q.$eval('#tabs', e => e.getBoundingClientRect().top)) > 1) fail(where, 'the tabs go away with the list');
        await q.click('#tabs [data-t=link]');
        const at = await q.evaluate(() => document.getElementById('pane').getBoundingClientRect().top - document.getElementById('tabs').getBoundingClientRect().bottom);
        if (at < 0 || at > 40) fail(where, 'another tab does not start at its top: ' + at);
        await q.click('#tabs [data-t=conf]');
        await q.evaluate(() => { document.querySelector('.card').style.minHeight = ''; });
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
      if ((await q.$$eval('#pane .hint', es => es.length)) !== 1) fail(where, 'nothing says which servers hold better');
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
        const got = await q.$$eval('.apps .m .nm', es => es.map(e => e.textContent).join());
        const said = await q.$$eval('.apps .row', es => es.map(e => (e.querySelector('small') || {}).textContent || ''));
        if (said.filter(x => /پیشنهاد ما|Our choice/.test(x)).length !== (c.v2 ? 1 : 0) + (c.wg ? 1 : 0)) fail(where, `our choice on ${os}: ${said.join('|')}`);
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

// a visitor who chose nothing yet: the brand's dark look (on a light phone too) and the apps of the system they came with
const VISITORS = [['a', 'Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 Chrome/126 Mobile Safari/537.36'], ['i', 'Mozilla/5.0 (iPhone; CPU iPhone OS 17_5 like Mac OS X) AppleWebKit/605.1.15 Version/17.5 Mobile/15E148 Safari/604.1'],
  ['w', 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/126 Safari/537.36'], ['m', 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 Version/17.5 Safari/605.1.15'],
  ['l', 'Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 Chrome/126 Safari/537.36'], ['a', 'Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 Chrome/126 Safari/537.36', true]];
async function visitors(browser) {
  const html = SUB.replace(/\{\{TITLE\}\}/g, 'x').replace('{{DATA}}', JSON.stringify({ sub: 'x', active: true, status: 'Active', link: 'https://sub.kanki.test/sub/h/abc', v2: [], wg: [], sections: { v2ray: true } }));
  await Promise.all(VISITORS.map(async ([os, userAgent, touch]) => {
    const ctx = await browser.newContext({ userAgent, colorScheme: 'light', hasTouch: !!touch, viewport: { width: 390, height: 844 } });
    const q = await ctx.newPage();
    await q.route('**/*', r => (new URL(r.request().url()).pathname === '/sub/x' ? r.fulfill({ status: 200, contentType: 'text/html; charset=utf-8', body: html }) : r.fulfill({ status: 404, body: '' })));
    await q.goto('https://sub.kanki.test/sub/x');
    await q.click('#tabs [data-t=apps]');
    const got = await q.evaluate(() => [document.documentElement.dataset.theme, document.querySelector('.seg [aria-pressed=true]').dataset.i].join());
    if (got !== 'dark,' + os) fail('visitor ' + userAgent.slice(13, 45), `${got}, not dark,${os}`);
    await ctx.close();
  }));
}

(async () => {
  const browser = await chromium.launch({ args: ['--no-sandbox', '--disable-gpu'] });
  const only = process.argv.slice(2).map(Number);
  await visitors(browser);
  for (const vp of [{ width: 360, height: 780 }, { width: 430, height: 932 }, { width: 1280, height: 800 }].filter(v => !only.length || only.includes(v.width))) {
    const w = `${vp.width}`;
    const { p, ctx, errors, posts } = await panel(browser, vp);
    // the users list
    const tabs = await p.$$eval('#ust .uf', es => es.map(e => {
      const r = e.getBoundingClientRect(), d = e.querySelector('.ufd'), l = e.querySelector('.ufl').getBoundingClientRect(), b = e.querySelector('b').getBoundingClientRect();
      return { t: e.innerText.replace(/\s+/g, ' ').trim(), h: r.height, dot: d ? d.className : '', one: Math.abs((l.top + l.bottom) / 2 - (b.top + b.bottom) / 2) < 3 && (!d || Math.abs(d.getBoundingClientRect().top + 4 - (l.top + l.bottom) / 2) < 4),
        emoji: /\p{Extended_Pictographic}/u.test(e.textContent) };
    }));
    if (tabs.length !== 3 || !/^آنلاین/.test(tabs[0].t) || !/^همه/.test(tabs[1].t) || !/^منقضی/.test(tabs[2].t)) fail(w, 'status pills: ' + JSON.stringify(tabs));
    if (tabs.length === 3 && (tabs[0].dot !== 'ufd g' || tabs[1].dot !== '' || tabs[2].dot !== 'ufd y')) fail(w, 'status dots: ' + JSON.stringify(tabs.map(x => x.dot)));
    for (const x of tabs) if (x.h > 48 || x.h < 36 || !x.one || x.emoji) fail(w, 'status pill not one compact line: ' + JSON.stringify(x));
    await grid(p, w + ' users', '#ust .uf', 3, 3);
    await grid(p, w + ' users', '.usel select', 2, 2);
    if (!(await p.$eval('#ust .uf.act', e => e.dataset.f === 'online'))) fail(w, 'the list does not open on «Online»');
    await p.click('#ust [data-f="all"]');
    await p.waitForTimeout(150);
    // (3.80) one row a card: online dot, the whole name, the tier crown; a 7 px state dot at the end; no text pill
    const rows = await p.$$eval('#ul .uchip', es => es.map(e => { const h = e.querySelector('.uc-h'), n = h.querySelector('.nm'), c = h.querySelector('.ucr .kc'), d = h.querySelector('.uc-sd'),
      hr = h.getBoundingClientRect(), r = n.getBoundingClientRect(), card = e.getBoundingClientRect(), cr = c && c.getBoundingClientRect(), dr = d && d.getBoundingClientRect();
      return { t: n.textContent, crown: c ? c.getAttribute('class') : 'none', tip: c ? (c.querySelector('title') || {}).textContent : '', state: d ? d.className : 'none', dw: dr ? Math.round(dr.width) : 0,
        cut: n.scrollWidth > n.clientWidth + 1 || getComputedStyle(n).textOverflow === 'ellipsis', pills: e.querySelectorAll('.uc-h2,.u-st,.tb').length,
        one: !!cr && Math.abs((cr.top + cr.bottom) / 2 - (dr.top + dr.bottom) / 2) < 12 && cr.top >= hr.top - 1 && cr.bottom <= hr.bottom + 1, inside: !!cr && cr.left >= card.left - 1 && cr.right <= card.right + 1 && dr.left >= card.left - 1 }; }));
    for (const n of rows) if (n.cut || !n.one || !n.inside || n.pills || n.dw !== 7 || !/^uc-sd (g|y|r)$/.test(n.state)) fail(w, 'user card row: ' + JSON.stringify(n));
    const want = ['Kanki VPN', 'امنزیا و وایرگارد', 'V2Ray', 'V2Ray', 'امنزیا و وایرگارد', 'V2Ray', 'Kanki VPN'];
    if (rows.map(n => n.tip).sort().join() !== want.slice().sort().join()) fail(w, 'tier crowns: ' + JSON.stringify(rows.map(n => n.tip)));
    if (!rows.some(n => n.crown === 'kc kc-vip') || !rows.some(n => n.crown === 'kc kc-pro') || !rows.some(n => n.crown === 'kc kc-basic')) fail(w, 'crown colours');
    if (rows.find(n => n.t === 'nima').state !== 'uc-sd y' || rows.find(n => n.t === 'mahtab87').state !== 'uc-sd g') fail(w, 'state dots: ' + JSON.stringify(rows.map(n => n.t + ':' + n.state)));
    if (rows.map(n => n.t).sort().join() !== USERS.map(u => u.username).sort().join()) fail(w, 'names on the cards: ' + JSON.stringify(rows.map(n => n.t)));
    if (SHOTS) await p.screenshot({ path: `${SHOTS}/panel-users-${w}.png` });
    await clean(p, w + ' users', 'body');
    // edit a user, then a new one
    // the user's sheet: its tier badge and the in-place raise to the tiers above (PRO → VIP only)
    await p.click('#ul .uchip[data-id="2"] [data-q="edit"]');
    await p.waitForSelector('#us_q', { timeout: 5000 });
    const up = await p.$$eval('[data-upg]', es => es.map(e => e.dataset.upg));
    if (up.join() !== 'vip' || !(await p.$('.us-upg .tb-pro'))) fail(w, 'user sheet: raise buttons ' + JSON.stringify(up));
    await clean(p, w + ' sheet', '#mbox');
    // the head: two rows, nothing overlapping (dot, name, switch, ✕ / status, tier, time left)
    const ov = await p.evaluate(() => {
      const out = [], els = Array.from(document.querySelectorAll('.us-h1 > *, .us-h2 > *')).filter(e => e.offsetParent);
      for (let i = 0; i < els.length; i++) for (let j = i + 1; j < els.length; j++) {
        const a = els[i].getBoundingClientRect(), b = els[j].getBoundingClientRect();
        if (a.left < b.right - 1 && b.left < a.right - 1 && a.top < b.bottom - 1 && b.top < a.bottom - 1) out.push(els[i].className + ' / ' + els[j].className);
      }
      return out;
    });
    if (ov.length) fail(w, 'sheet head overlaps: ' + JSON.stringify(ov));
    // devices: the latest one alone, «+4 دستگاه دیگر» opens the rest (5 distinct, the repeat dropped)
    const dv0 = await p.$$eval('.us-dev', es => es.filter(e => e.offsetParent).map(e => e.innerText.replace(/\s+/g, ' ').trim()));
    if (dv0.length !== 1 || !/v2rayNG/.test(dv0[0]) || !/5\.1\.1\.1/.test(dv0[0])) fail(w, 'devices before the toggle: ' + JSON.stringify(dv0));
    const dmb = await p.$eval('#us_dmb', e => e.textContent.replace(/\s+/g, ' ').trim()).catch(() => '');
    if (!/^\+[4۴] دستگاه دیگر ▾$/.test(dmb)) fail(w, 'devices toggle: ' + JSON.stringify(dmb));
    await p.click('#us_dmb');
    await p.waitForTimeout(60);
    const dv1 = await p.$$eval('.us-dev', es => es.filter(e => e.offsetParent).length);
    if (dv1 !== 5) fail(w, 'devices after the toggle: ' + dv1);
    await clean(p, w + ' sheet devices', '#mbox');
    if (SHOTS) await p.screenshot({ path: `${SHOTS}/panel-sheet-${w}.png` });
    await p.click('#us_q [data-t="edit"]');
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
