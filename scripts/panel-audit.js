#!/usr/bin/env node
// The panel's and the account page's layout gate (3.79): headless Chromium at 360, 430 and 1280 px with a recorded API.
// Users: the three status pills (● Online · All · ● Expired) on ONE line each (≤ 48 px, CSS dots, no emoji) in one
// row of three equal columns, protocol + sort below in two columns, every name whole on its own row with the tier
// badge (V2Ray / PRO / VIP) and the status below. The user's sheet: a two-row sticky head with nothing overlapping,
// the latest device only until «+N دستگاه دیگر» opens up to five. Edit / New user: an opaque sticky head (nothing
// scrolled shows through), core fields two by two, the quick adds four in a row (English digits), the tier as three
// cards, only the user's own cores (whole names) until «سایر هسته‌ها (+N)», the servers as a summary until «تغییر
// سرورها», the save button pinned in view. Plans: three tier tabs in one row. The browser's account page (sub.html,
// served with the panel's own CSP and media): folds by tier, the tier badge, Persian expiry with English digits, the
// logo loop and its poster, the speaker toggle, the QR modal, no «KANKI PING», no CSP or console error. Everywhere: no
// horizontal overflow, no clipped button text, no script error.
// Usage: node scripts/panel-audit.js   (exit 1 on any failure)
'use strict';
const fs = require('fs');
const path = require('path');
const { chromium } = require('playwright');

const ROOT = path.join(__dirname, '..');
const JS_ORDER = ['01-vpn-and-user-form', '02-components', '03-xray', '05-dns', '06-kmix', '08-translations', '09-base-login-shell',
  '10-dashboard-users-servers-settings', '11-bot-chat-traffic-ports', '12-tunnels', '13-menu', '14-servers', '15-routes',
  '16-vpn-services', '17-look-map-menu', '18-start'];
const PANEL_JS = JS_ORDER.map(f => fs.readFileSync(path.join(ROOT, 'assets/panel/js', f + '.js'), 'utf8')).join('');
const PANEL_CSS = fs.readFileSync(path.join(ROOT, 'assets/panel/panel.css'), 'utf8');
const INDEX = fs.readFileSync(path.join(ROOT, 'assets/panel/index.html'), 'utf8');
const SUB = fs.readFileSync(path.join(ROOT, 'assets/sub/sub.html'), 'utf8');
// the policy and the media exactly as the binary sends them
const API_RS = fs.readFileSync(path.join(ROOT, 'src/panel/api.rs'), 'utf8');
const SUB_CSP = (API_RS.match(/pub const SUB_CSP: &str = "([^"]+)";/) || [])[1];
if (!SUB_CSP) throw new Error('SUB_CSP not found in src/panel/api.rs');
const MEDIA = {
  '/assets/kanki-fx.js': ['application/javascript', 'assets/fx/kanki-fx.js'],
  '/assets/kanki-logo.mp4': ['video/mp4', 'assets/sub/kanki-logo.mp4'],
  '/assets/kanki-logo-poster.webp': ['image/webp', 'assets/sub/kanki-logo-poster.webp'],
  '/assets/kanki-ambient.mp3': ['audio/mpeg', 'assets/audio/kanki-ambient.mp3'],
  '/assets/vazirmatn.woff': ['font/woff', 'assets/fonts/vazirmatn.woff'],
};
for (const k of Object.keys(MEDIA)) MEDIA[k].push(fs.readFileSync(path.join(ROOT, MEDIA[k][1])));
const SHOTS = process.env.SHOTS || '';
const NOW = Math.floor(Date.now() / 1000);

const user = (id, name, tier, protos, o) => Object.assign({
  id, username: name, subscription_id: 'c' + id, code: 'kanki-' + id + '-c', link: 'https://sub.kanki.test/sub/kanki-' + id,
  traffic_limit_gb: 50, traffic_used_gb: 12.5, used_bytes: 12.5 * 2 ** 30, expires_at: '', expires_ts: NOW + 20 * 86400,
  max_connections: 2, online_connections: 0, enabled: true, status: 'Active', protocols: protos, nodes: '', notes: '', tier,
  tg_id: 0, created_at: '', last_seen_at: '', last_seen_ts: NOW - 300, live: [], after_limit: {}, devices: [],
}, o || {});
const USERS = [
  user(1, 'mahtab87', 'vip', 'xray,hy2,kmix,awg,wg,dns', { online_connections: 1, live: [{ p: 'kmix', s: 'DE', cc: 'DE' }], notes: 'VIP customer' }),
  user(2, 'sara', 'pro', 'xray,hy2,awg,wg', { online_connections: 1, live: [{ p: 'awg', s: 'NL', cc: 'NL', t: 1 }],
    devices: [{ app: 'v2rayNG', kind: 'android', ip: '5.1.1.1', last: NOW - 60 }, { app: 'v2rayNG', kind: 'android', ip: '5.1.1.1', last: NOW - 7200 },
      { app: 'AmneziaVPN', kind: 'ios', ip: '5.1.1.2', last: NOW - 600 }, { app: 'V2Box', kind: 'ios', ip: '5.1.1.3', last: NOW - 3600 },
      { app: 'Kanki Android', kind: 'android', ip: '5.1.1.4', last: NOW - 86400, kanki: true }, { app: 'v2rayN', kind: 'windows', ip: '5.1.1.5', last: NOW - 2 * 86400 },
      { app: 'Hiddify', kind: 'android', ip: '5.1.1.6', last: NOW - 3 * 86400 }] }),
  user(3, 'abcdefghijkl', 'basic', 'xray,hy2'),
  user(7, 'Wmwmwmwmwmwm', 'vip', 'xray,hy2,kmix,awg,wg,dns', { online_connections: 2, live: [{ p: 'xray', s: 'DE', cc: 'DE' }] }),
  user(4, 'nima', 'basic', 'xray,hy2', { status: 'Expired', expires_ts: NOW - 86400 }),
  user(5, 'oldgamer', 'gaming', 'kmix,awg,wg,dns'),
  user(6, 'olduser', 'v2ray', 'xray', { traffic_limit_gb: 0 }),
];
const NODES = [
  { id: 'local', name: 'Main', role: 'hybrid', cc: 'DE', allowed_tiers: ['basic', 'pro', 'vip'], accept_all: true, enabled: true, online: true, info: {} },
  { id: 'n2', name: 'Netherlands-Amsterdam', role: 'antifilter', cc: 'NL', allowed_tiers: ['basic', 'pro', 'vip'], accept_all: true, enabled: true, online: true, info: {} },
  { id: 'n3', name: 'VIP-Frankfurt', role: 'hybrid', cc: 'DE', allowed_tiers: ['vip'], accept_all: true, enabled: true, online: true, info: {} },
  { id: 'n4', name: 'Sweden', role: 'gaming', cc: 'SE', allowed_tiers: ['pro', 'vip'], accept_all: true, enabled: true, online: true, info: {} },
  { id: 'ir', name: 'Iran entry', role: 'iran', cc: 'IR', allowed_tiers: ['basic', 'pro', 'vip'], accept_all: true, enabled: true, online: true, info: {} },
];
const CURATED = [['basic', 30, 30, 1, 90000], ['basic', 60, 30, 2, 140000], ['basic', 120, 60, 2, 250000], ['basic', 200, 90, 3, 370000],
  ['pro', 40, 30, 1, 140000], ['pro', 80, 30, 2, 200000], ['pro', 160, 60, 2, 360000], ['pro', 250, 90, 3, 520000],
  ['vip', 50, 30, 1, 190000], ['vip', 100, 30, 2, 270000], ['vip', 200, 60, 2, 470000], ['vip', 300, 90, 3, 680000]];
const PLANS = CURATED.map((p, i) => ({ id: i + 1, name: p[0].toUpperCase() + ' · ' + p[1] + ' گیگ · ' + p[2] + ' روزه · ' + p[3] + ' کاربر', service: p[0], gb: p[1], days: p[2], conns: p[3], toman: p[4], usd: 0, active: i !== 2, countries: 0, category: '', style: '', badge: '', old_toman: 0 }));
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
    const map = { '/api/me': ME, '/api/users': USERS, '/api/overview': OVERVIEW, '/api/nodes': NODES, '/api/plans': PLANS, '/api/settings': SETTINGS, '/api/trials': { trials: [], devices_claimed: 0 } };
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
  for (const nm of shown0) if (!['Xray', 'Hysteria2', 'AmneziaWG', 'WireGuard', 'KANKI MIX', 'Kanki DNS'].includes(nm)) fail(where, 'core label: ' + nm);
  const clipped = await p.$$eval('.uf-core .nm b', es => es.filter(e => e.offsetParent && e.scrollWidth > e.clientWidth + 1).map(e => e.textContent));
  if (clipped.length) fail(where, 'clipped core names ' + JSON.stringify(clipped));
  if (want0 < 6) {
    const lbl = await p.$eval('#uf_cmore', e => e.offsetParent ? e.textContent.trim() : '');
    if (lbl.replace(/[۰-۹]/g, d => String(d.charCodeAt(0) - 0x06F0)) !== `سایر هسته‌ها (+${6 - want0}) ▾`) fail(where, 'other cores toggle: ' + JSON.stringify(lbl));
    await p.click('#uf_cmore');
    await p.waitForTimeout(60);
    if ((await p.$$eval('.uf-core', es => es.filter(e => e.offsetParent).length)) !== 6) fail(where, 'other cores did not open');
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
  // PRO: AmneziaWG and WireGuard on, KANKI MIX and DNS locked off; the VIP-only server dimmed in «Auto»
  await p.click('#uf_tier [data-tier="pro"]');
  await p.waitForTimeout(80);
  const st = await p.$$eval('.f_pr', es => es.map(e => e.value + ':' + (e.checked ? 1 : 0) + (e.disabled ? 'x' : '')).join(' '));
  if (st !== 'xray:1 hy2:1 awg:1 wg:1 kmix:0x dns:0x') fail(where, 'PRO cores: ' + st);
  if (!(await p.$eval('.uf-srv[data-tiers="vip"]', e => e.classList.contains('dim') && !e.querySelector('input').checked))) fail(where, 'the VIP-only server is not left out for PRO');
}

(async () => {
  const browser = await chromium.launch();
  for (const vp of [{ width: 360, height: 780 }, { width: 430, height: 932 }, { width: 1280, height: 800 }]) {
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
    const badges = await p.$$eval('#ul .uchip', es => es.map(e => { const b = e.querySelector('.uc-h2 .tb'), c = e.getBoundingClientRect(); if (!b) return 'none'; const r = b.getBoundingClientRect(); return b.textContent + (r.right > c.right + 1 || r.left < c.left - 1 ? ' (out)' : ''); }));
    const want = ['VIP', 'PRO', 'V2Ray', 'V2Ray', 'PRO', 'V2Ray', 'VIP'];
    // every name whole on row 1 (never «s…»), the badge and the status on row 2
    const names = await p.$$eval('#ul .uchip', es => es.map(e => { const n = e.querySelector('.uc-h .nm'), r = n.getBoundingClientRect(), b = e.querySelector('.uc-h2').getBoundingClientRect();
      return { t: n.textContent, cut: n.scrollWidth > n.clientWidth + 1 || getComputedStyle(n).textOverflow === 'ellipsis', below: b.top >= r.bottom - 1 }; }));
    for (const n of names) if (n.cut || !n.below) fail(w, 'user name cut or badge row not below it: ' + JSON.stringify(n));
    if (names.map(n => n.t).sort().join() !== USERS.map(u => u.username).sort().join()) fail(w, 'names on the cards: ' + JSON.stringify(names.map(n => n.t)));
    if (SHOTS) await p.screenshot({ path: `${SHOTS}/panel-users-${w}.png` });
    if (badges.slice().sort().join() !== want.slice().sort().join()) fail(w, 'tier badges: ' + JSON.stringify(badges));
    const cls = await p.$$eval('#ul .uchip .tb', es => es.map(e => e.className));
    if (!cls.includes('tb tb-vip') || !cls.includes('tb tb-pro') || !cls.includes('tb tb-basic')) fail(w, 'badge colours: ' + JSON.stringify(cls));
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
    // plans
    await p.evaluate(() => { location.hash = '#plans'; });
    await p.waitForSelector('.pl-c', { timeout: 5000 });
    await grid(p, w + ' plans', '#pl_tabs button', 3, 3);
    const first = await p.$eval('#pl_tabs button', e => e.dataset.pt);
    if (first !== 'vip') fail(w, 'plans: the first tab is ' + first);
    if ((await p.$$('.pl-c')).length !== 4) fail(w, 'plans: not 4 VIP plans');
    await clean(p, w + ' plans', 'body');
    errors.forEach(e => fail(w, e));
    await ctx.close();
    // the browser's account page, by tier
    for (const [tier, folds, badge] of [['basic', ['v2'], '🔵 V2Ray'], ['pro', ['v2', 'am', 'wg'], '🟣 PRO'], ['vip', ['v2', 'am', 'wg'], '🟡 VIP']]) {
      const ctx2 = await browser.newContext({ viewport: vp, deviceScaleFactor: 1 });
      const q = await ctx2.newPage();
      const errs = [];
      q.on('pageerror', e => errs.push(e.message));
      q.on('console', m => { if (m.type() === 'error') errs.push('console: ' + m.text()); });
      const basic = tier === 'basic';
      const data = { sub: 'kanki-1-x', username: 'mahtab87', status: 'Active', active: true, tier, tier_name: tier, limit_gb: 50, used_gb: 12.5, expires_ts: NOW + 20 * 86400, max_conn: 2, brand: 'KANKI VPN', support: '@kanki', link: 'https://sub.kanki.test/sub/h/abc',
        v2: [{ i: 0, cc: 'DE', flag: '🇩🇪', country: 'Germany', xray: 2, hy2: 1 }, { i: 1, cc: 'NL', flag: '🇳🇱', country: 'Netherlands', xray: 1, hy2: 0 }],
        wg: basic ? [] : [{ file: 'Iran.Germany.conf', proto: 'AWG', cc: 'DE', flag: '🇩🇪', country: 'Germany', iran: true, path: '/api/config/1/amneziawg', q: 'sub=x&node=n1' }, { file: 'Sweden.conf', proto: 'WG', cc: 'SE', flag: '🇸🇪', country: 'Sweden', iran: false, path: '/api/config/1/wireguard', q: 'sub=x&node=n4' }],
        amnezia: !basic, sections: { v2ray: true, amnezia: !basic, wg: !basic } };
      const html = SUB.replace(/\{\{TITLE\}\}/g, 'mahtab87').replace(/\{\{SUB\}\}/g, 'kanki-1-x').replace(/\{\{V\}\}/g, 'audit').replace('{{DATA}}', JSON.stringify(data).replace(/</g, '\\u003c'));
      await q.route('**/*', r => {
        const pn = new URL(r.request().url()).pathname;
        if (pn === '/sub/kanki-1-x') return r.fulfill({ status: 200, headers: { 'content-type': 'text/html; charset=utf-8', 'content-security-policy': SUB_CSP }, body: html });
        if (MEDIA[pn]) return r.fulfill({ status: 200, headers: { 'content-type': MEDIA[pn][0], 'accept-ranges': 'bytes', 'cache-control': 'public, max-age=604800, immutable' }, body: MEDIA[pn][2] });
        if (pn === '/sub/kanki-1-x/qr') return r.fulfill({ status: 200, contentType: 'image/svg+xml', body: '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 2 2"><rect width="1" height="1"/></svg>' });
        return r.fulfill({ status: 404, body: '' });
      });
      await q.goto('https://sub.kanki.test/sub/kanki-1-x');
      await q.waitForSelector('.acc', { timeout: 5000 });
      const where = `${w} sub ${tier}`;
      const got = await q.$$eval('.acc', es => es.map(e => e.dataset.k));
      if (got.join() !== folds.join()) fail(where, 'folds ' + JSON.stringify(got));
      // the tier's badge beside the name, the expiry in Persian with English digits, the brand, no KANKI PING
      const sum = await q.evaluate(() => ({ tier: document.getElementById('tier').textContent, exp: document.getElementById('exp').textContent, txt: document.body.innerText, html: document.documentElement.outerHTML }));
      if (sum.tier !== badge) fail(where, 'tier badge ' + JSON.stringify(sum.tier));
      if (!/^\d+ روز$/.test(sum.exp)) fail(where, 'expiry ' + JSON.stringify(sum.exp));
      if (/KANKI PING/i.test(sum.html) || !/KANKI VPN/.test(sum.txt) || /[۰-۹]/.test(sum.txt)) fail(where, 'brand or digits');
      // the emblem: the loop plays (or keeps its poster), circular, no hard box; the toggle and the motes are there
      await q.waitForFunction(() => { const v = document.querySelector('video.kfx-logo'); return v && v.readyState >= 2; }, null, { timeout: 5000 }).catch(() => null);
      const fx = await q.evaluate(() => { const v = document.querySelector('video.kfx-logo'), e = v.parentNode.getBoundingClientRect();
        return { ready: v.readyState, poster: v.poster, round: getComputedStyle(v).borderRadius, w: e.width, st: window.KankiFX && window.KankiFX.state(), snd: !!document.querySelector('#snd svg'), cv: !!document.querySelector('canvas.kfx-motes') }; });
      if (fx.ready < 2 || !/kanki-logo-poster\.webp$/.test(fx.poster) || fx.round !== '50%' || fx.w < 64 || fx.w > 84) fail(where, 'emblem ' + JSON.stringify(fx));
      if (!fx.st || fx.st.err || !fx.snd || !fx.cv || fx.st.motes < 26 || fx.st.motes > 32 || fx.st.dpr > 1.5) fail(where, 'fx ' + JSON.stringify(fx));
      // the primary copy, then the QR modal with its frame and scan line
      await q.click('#cpl').catch(() => null);
      await q.click('#qrl');
      await q.waitForTimeout(250);
      const qr = await q.evaluate(() => ({ on: document.getElementById('mod').classList.contains('on'), corners: document.querySelectorAll('.qf i').length, scan: !!document.querySelector('.qr .scan'), src: document.getElementById('qi').getAttribute('src') }));
      if (!qr.on || qr.corners !== 4 || !qr.scan || qr.src !== '/sub/kanki-1-x/qr') fail(where, 'QR modal ' + JSON.stringify(qr));
      if (SHOTS) await q.screenshot({ path: `${SHOTS}/sub-${tier}-${w}-qr.png` });
      await q.click('#mc');
      // one fold open at a time, opened with the grid-row transition
      // (a single fold opens by itself)
      if (!(await q.$eval('.acc', e => e.classList.contains('open')))) await q.click('.acc .ah');
      await q.waitForTimeout(420);
      if (!(await q.$eval('.acc', e => e.classList.contains('open') && getComputedStyle(e.querySelector('.ab')).gridTemplateRows !== '0px'))) fail(where, 'the first fold did not open');
      if (SHOTS) await q.screenshot({ path: `${SHOTS}/sub-${tier}-${w}.png`, fullPage: true });
      await clean(q, where, 'body');
      errs.forEach(e => fail(`${w} sub ${tier}`, e));
      await ctx2.close();
    }
  }
  await browser.close();
  if (fails.length) {
    console.log(`panel audit: ${fails.length} failure(s)`);
    fails.forEach(f => console.log(' - ' + f));
    process.exit(1);
  }
  console.log('panel audit: all checks passed (360, 430, 1280 px; users list, edit and new user, plans, sub.html by tier)');
})().catch(e => { console.error(e); process.exit(1); });
