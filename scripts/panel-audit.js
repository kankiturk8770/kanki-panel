#!/usr/bin/env node
// The panel's and the account page's layout gate (3.79): headless Chromium at 360, 430 and 1280 px with a recorded API.
// Users: the three status pills (● Online · All · ● Expired) on ONE line each (≤ 48 px, CSS dots, no emoji) in one
// row of three equal columns, protocol + sort below in two columns, every name whole on its own row with the tier
// badge (V2Ray / PRO / VIP) and the status below. The user's sheet: a two-row sticky head with nothing overlapping,
// the latest device only until «+N دستگاه دیگر» opens up to five. Edit / New user: an opaque sticky head (nothing
// scrolled shows through), core fields two by two, the quick adds four in a row (English digits), the tier as three
// cards, only the user's own cores (whole names) until «سایر هسته‌ها (+N)», the servers as a summary until «تغییر
// سرورها», the save button pinned in view. Plans: three tier tabs in one row. The browser's account page (sub.html,
// served with the panel's own CSP and media): 3.81 one tabbed panel by tier (V2Ray · Amnezia · WireGuard · دانلودها), the
// VIP app bar whose «کپی کد» copies a key that is never shown, a compact first screen, the tier badge, Persian expiry with English digits, the
// logo loop and its poster, the speaker toggle, the QR modal, no «KANKI PING», no CSP or console error. Everywhere: no
// horizontal overflow, no clipped button text, no script error.
// Usage: node scripts/panel-audit.js   (exit 1 on any failure)
'use strict';
const fs = require('fs');
const path = require('path');
const { chromium } = require('playwright');

const ROOT = path.join(__dirname, '..');
// the very order the program serves them in
const JS_ORDER = [...fs.readFileSync(path.join(ROOT, 'src/panel/api.rs'), 'utf8').matchAll(/include_str!\("\.\.\/\.\.\/assets\/panel\/js\/([\w-]+\.js)"\)/g)].map((m) => m[1]);
const PANEL_JS = JS_ORDER.map((f) => fs.readFileSync(path.join(ROOT, 'assets/panel/js', f), 'utf8')).join('');
const PANEL_CSS = fs.readFileSync(path.join(ROOT, 'assets/panel/panel.css'), 'utf8');
const INDEX = fs.readFileSync(path.join(ROOT, 'assets/panel/index.html'), 'utf8');
const SUB = fs.readFileSync(path.join(ROOT, 'assets/sub/sub.html'), 'utf8');
// the policy and the media exactly as the binary sends them
const API_RS = fs.readFileSync(path.join(ROOT, 'src/panel/api.rs'), 'utf8');
const SUB_CSP = (API_RS.match(/pub const SUB_CSP: &str = "([^"]+)";/) || [])[1];
if (!SUB_CSP) throw new Error('SUB_CSP not found in src/panel/api.rs');
const MEDIA = {
  '/assets/kanki-fx.js': ['application/javascript', 'assets/fx/kanki-fx.js'],
  '/assets/kanki-logo.webp': ['image/webp', 'assets/sub/kanki-logo.webp'],
  '/assets/kanki-ambient.mp3': ['audio/mpeg', 'assets/audio/kanki-ambient.mp3'],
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

(async () => {
  const browser = await chromium.launch({ args: ['--no-sandbox', '--disable-gpu'] });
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
    // (3.80) one row a card: online dot, the whole name, the tier crown; a 7 px state dot at the end; no text pill
    const rows = await p.$$eval('#ul .uchip', es => es.map(e => { const h = e.querySelector('.uc-h'), n = h.querySelector('.nm'), c = h.querySelector('.ucr .kc'), d = h.querySelector('.uc-sd'),
      hr = h.getBoundingClientRect(), r = n.getBoundingClientRect(), card = e.getBoundingClientRect(), cr = c && c.getBoundingClientRect(), dr = d && d.getBoundingClientRect();
      return { t: n.textContent, crown: c ? c.getAttribute('class') : 'none', tip: c ? (c.querySelector('title') || {}).textContent : '', state: d ? d.className : 'none', dw: dr ? Math.round(dr.width) : 0,
        cut: n.scrollWidth > n.clientWidth + 1 || getComputedStyle(n).textOverflow === 'ellipsis', pills: e.querySelectorAll('.uc-h2,.u-st,.tb').length,
        one: !!cr && Math.abs((cr.top + cr.bottom) / 2 - (dr.top + dr.bottom) / 2) < 12 && cr.top >= hr.top - 1 && cr.bottom <= hr.bottom + 1, inside: !!cr && cr.left >= card.left - 1 && cr.right <= card.right + 1 && dr.left >= card.left - 1 }; }));
    for (const n of rows) if (n.cut || !n.one || !n.inside || n.pills || n.dw !== 7 || !/^uc-sd (g|y|r)$/.test(n.state)) fail(w, 'user card row: ' + JSON.stringify(n));
    const want = ['Kanki VPN', 'آمنزیا و وایرگارد', 'V2Ray', 'V2Ray', 'آمنزیا و وایرگارد', 'V2Ray', 'Kanki VPN'];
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
    // the browser's account page, by tier
    // 3.82: the three strict tiers (V2Ray only · آمنزیا و وایرگارد only · the Kanki app only) and a VIP account from
    // before 3.82, which keeps everything it had (every tab and the app bar)
    const CASES = [
      ['basic', 'basic', true, ['V2Ray', 'دانلودها'], 'V2Ray'],
      ['pro', 'pro', true, ['Amnezia', 'WireGuard', 'دانلودها'], 'آمنزیا و وایرگارد'],
      ['vip', 'vip', true, [], 'Kanki VPN'],
      ['vip-old', 'vip', false, ['V2Ray', 'Amnezia', 'WireGuard', 'دانلودها'], 'Kanki VPN'],
    ];
    for (const [key, tier, strict, tabs, crownName] of CASES) {
      const ctx2 = await browser.newContext({ viewport: vp, deviceScaleFactor: 1, userAgent: 'Mozilla/5.0 (Linux; Android 14) AppleWebKit/537.36 Chrome/126 Mobile Safari/537.36' });
      const q = await ctx2.newPage();
      const errs = [];
      q.on('pageerror', e => errs.push(e.message));
      q.on('console', m => { if (m.type() === 'error') errs.push('console: ' + m.text()); });
      const vip = tier === 'vip';
      const showV2 = tier === 'basic' || !strict, showWg = strict ? tier === 'pro' : tier !== 'basic';
      const V2 = [{ i: 0, cc: 'NL', flag: '🇳🇱', country: 'Netherlands', fa: 'هلند', n: 1 }, { i: 1, cc: 'SE', flag: '🇸🇪', country: 'Sweden', fa: 'سوئد', n: 6 }, { i: 2, cc: 'TR', flag: '🇹🇷', country: 'Turkey', fa: 'ترکیه', n: 1 }];
      const WG = [{ file: 'Amz.DE.conf', proto: 'AWG', cc: 'DE', flag: '🇩🇪', country: 'Germany', fa: 'آلمان', iran: false, path: '/api/config/1/amneziawg', q: 'sub=x&node=n1' }, { file: 'Iran.Germany.conf', proto: 'WG', cc: 'DE', flag: '🇩🇪', country: 'Germany', fa: 'آلمان', iran: true, path: '/api/config/1/wireguard', q: 'sub=x&node=n1~t' }, { file: 'Amz.Iran.DE.conf', proto: 'AWG', cc: 'DE', flag: '🇩🇪', country: 'Germany', fa: 'آلمان', iran: true, path: '/api/config/1/amneziawg', q: 'sub=x&node=n1~t' }, { file: 'Iran.Sweden.conf', proto: 'WG', cc: 'SE', flag: '🇸🇪', country: 'Sweden', fa: 'سوئد', iran: true, path: '/api/config/1/wireguard', q: 'sub=x&node=n4~t' }];
      const data = { sub: 'kanki-1-x', username: 'mahtab87', status: 'Active', active: true, tier, tier_name: crownName, strict, limit_gb: 30, used_gb: 24.46, expires_ts: NOW + 12 * 86400 - 60, max_conn: 1, brand: 'KANKI VPN', support: '@kanki', link: 'https://sub.kanki.test/sub/h/abc',
        v2: showV2 ? V2 : [], wg: showWg ? WG : [], amnezia: showWg, sections: { v2ray: showV2, amnezia: showWg, wg: showWg },
        code: vip ? 'kanki-1-123456789012' : '', apk: vip ? '/sub/kanki-1-x/app/arm64-v8a' : '', win: vip ? 'https://example.com/KankiVPN-Setup.exe' : '' };
      const html = SUB.replace(/\{\{TITLE\}\}/g, 'mahtab87').replace(/\{\{SUB\}\}/g, 'kanki-1-x').replace(/\{\{V\}\}/g, 'audit').replace('{{DATA}}', JSON.stringify(data).replace(/</g, '\\u003c'));
      const ALL = 'vless://a@1.2.3.4:443#NL\nhy2://b@5.6.7.8:8443#SE';
      await q.route('**/*', r => {
        const pn = new URL(r.request().url()).pathname;
        if (pn === '/sub/kanki-1-x') return r.fulfill({ status: 200, headers: { 'content-type': 'text/html; charset=utf-8', 'content-security-policy': SUB_CSP }, body: html });
        if (MEDIA[pn]) return r.fulfill({ status: 200, headers: { 'content-type': MEDIA[pn][0], 'accept-ranges': 'bytes', 'cache-control': 'public, max-age=604800, immutable' }, body: MEDIA[pn][2] });
        if (pn === '/sub/kanki-1-x/qr') return r.fulfill({ status: 200, contentType: 'image/svg+xml', body: '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 2 2"><rect width="1" height="1"/></svg>' });
        if (pn === '/sub/kanki-1-x/v2all') return r.fulfill({ status: 200, contentType: 'text/plain; charset=utf-8', body: ALL });
        return r.fulfill({ status: 404, body: '' });
      });
      await ctx2.grantPermissions(['clipboard-read', 'clipboard-write'], { origin: 'https://sub.kanki.test' }).catch(() => null);
      await q.goto('https://sub.kanki.test/sub/kanki-1-x');
      await q.waitForSelector('#un', { timeout: 5000 });
      await q.waitForTimeout(150);
      const where = `${w} sub ${key}`;
      const ids = { V2Ray: 'p-v2', Amnezia: 'p-am', WireGuard: 'p-wg', 'دانلودها': 'p-dl' };
      const panes = async () => q.$$eval('#secs > .pane', es => es.map(e => e.id + ':' + (e.hidden || e.getBoundingClientRect().height === 0 ? 0 : 1)).join());
      const only = (k) => tabs.map(t => ids[t] + ':' + (ids[t] === k ? 1 : 0)).join();
      // the tabbed panel: exactly the tier's tabs on one row, the first open; a strict VIP has no panel at all
      const tb = await q.$$eval('#tbar button', es => es.map(e => { const r = e.getBoundingClientRect(); return { t: e.textContent.trim(), top: Math.round(r.top), h: r.height, cut: e.scrollWidth > e.clientWidth + 1, on: e.getAttribute('aria-selected') }; }));
      if (tb.map(x => x.t).join() !== tabs.join()) fail(where, 'tabs ' + JSON.stringify(tb.map(x => x.t)));
      if (tabs.length) {
        if (new Set(tb.map(x => x.top)).size !== 1 || tb.some(x => x.cut || x.h > 44) || tb[0].on !== 'true') fail(where, 'tab bar ' + JSON.stringify(tb));
        if ((await panes()) !== only(ids[tabs[0]])) fail(where, 'panes at load ' + (await panes()));
      } else if (!(await q.$eval('#tp', e => e.hidden && e.getBoundingClientRect().height === 0))) fail(where, 'a tabbed panel for a VIP account');
      for (const t of ['V2Ray', 'Amnezia', 'WireGuard']) if (!tabs.includes(t) && (await q.$(`#${ids[t]}`))) fail(where, 'a pane of another tier: ' + t);
      // compact: the first screen never scrolls sideways and stays short
      const ph = await q.evaluate(() => ({ h: document.documentElement.scrollHeight, sw: document.documentElement.scrollWidth, cw: document.documentElement.clientWidth }));
      if (ph.h > 1000 || ph.sw > ph.cw) fail(where, 'initial page ' + JSON.stringify(ph));
      // the activation key is never a visible text
      const keyText = await q.evaluate(() => { const out = [], tw = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT); let n;
        while ((n = tw.nextNode())) { const p = n.parentElement; if (p && p.closest('script')) continue; if (/kanki-/i.test(n.nodeValue)) out.push(n.nodeValue); }
        return out.concat([...document.querySelectorAll('[aria-label],[title]')].map(e => (e.getAttribute('aria-label') || '') + (e.getAttribute('title') || '')).filter(t => /kanki-/i.test(t))); });
      if (keyText.length) fail(where, 'the raw key is on the page ' + JSON.stringify(keyText));
      if (/kanki-1-123456789012/.test(await q.evaluate(() => document.body.innerText))) fail(where, 'the raw key in innerText');
      // the hero's subscription link only where V2Ray is delivered
      const heroLink = await q.$eval('#cpl', e => !e.parentNode.hidden && e.getBoundingClientRect().height > 0);
      if (heroLink !== showV2) fail(where, 'hero link shown: ' + heroLink);
      if (vip) {
        const kb = await q.evaluate(() => { const b = document.getElementById('kbar'), r = b.getBoundingClientRect(), c = document.getElementById('kcp');
          const d = [...document.querySelectorAll('#kdl a')].map(a => { const x = a.getBoundingClientRect(); return { href: a.getAttribute('href'), t: a.textContent.trim(), h: x.height, top: Math.round(x.top) }; });
          return { shown: !b.hidden, h: r.height, t: b.innerText.replace(/\s+/g, ' ').trim(), btn: c && c.textContent.trim(), cr: c && Math.round(c.getBoundingClientRect().top + c.getBoundingClientRect().height / 2), mid: Math.round(r.top + r.height / 2), d }; });
        if (!kb.shown || kb.h < 54 || kb.h > 64 || kb.btn !== 'کپی کد' || Math.abs(kb.cr - kb.mid) > 3 || !/اپلیکیشن Kanki VPN/.test(kb.t) || !/کد ورود مستقیم به برنامه/.test(kb.t)) fail(where, 'VIP bar ' + JSON.stringify(kb));
        if (kb.d.map(x => x.href).join() !== [data.apk, data.win].join() || kb.d.map(x => x.t).join() !== 'دانلود برای اندروید,دانلود برای ویندوز' || kb.d.some(x => x.h < 40) || new Set(kb.d.map(x => x.top)).size !== 1) fail(where, 'VIP downloads ' + JSON.stringify(kb.d));
        await q.click('#kcp');
        await q.waitForTimeout(300);
        const kc = await q.evaluate(() => navigator.clipboard.readText().catch(e => 'ERR ' + e));
        if (kc !== data.code) fail(where, 'copy code ' + JSON.stringify(kc));
        if ((await q.$eval('#kcp', e => e.textContent.trim())) !== '✓ کپی شد') fail(where, 'copy code: no «✓ کپی شد»');
      } else if (!(await q.$eval('#kbar', e => e.hidden && e.getBoundingClientRect().height === 0)) || !(await q.$eval('#kdl', e => e.hidden))) fail(where, 'the Kanki bar outside VIP');
      // the hero: name + crown + live dot on one row, the gauge, days + Persian date with English digits, no jargon
      const sum = await q.evaluate(() => { const c = document.querySelector('#crn .kc'), u = document.getElementById('un').getBoundingClientRect(), cr = c.getBoundingClientRect(), l = document.getElementById('live').getBoundingClientRect();
        return { crown: c.querySelector('title').textContent, tname: document.getElementById('tname').textContent, row: Math.abs((u.top + u.bottom) / 2 - (cr.top + cr.bottom) / 2) < 10 && Math.abs((l.top + l.bottom) / 2 - (cr.top + cr.bottom) / 2) < 10,
          left: document.getElementById('left').textContent, of: document.getElementById('of').textContent, days: document.getElementById('days').textContent, date: document.getElementById('date').textContent,
          txt: document.body.innerText, html: document.documentElement.outerHTML,
          img: (() => { const i = document.querySelector('.emb img'); const r = i.getBoundingClientRect(); return { ok: i.complete && i.naturalWidth === 256, round: getComputedStyle(i).borderRadius, w: r.width }; })() }; });
      if (sum.crown !== crownName || sum.tname !== crownName || !sum.row) fail(where, 'hero row ' + JSON.stringify({ c: sum.crown, t: sum.tname, row: sum.row }));
      if (sum.left !== '5.54GB' || !/^از\s*30 GB$/.test(sum.of) || sum.days !== '12 روز' || !/^تا \d{1,2} \S+ \d{4}$/.test(sum.date)) fail(where, 'telemetry ' + JSON.stringify([sum.left, sum.of, sum.days, sum.date]));
      if (/KANKI PING/i.test(sum.html) || !/KANKI VPN/.test(sum.txt) || /[۰-۹]/.test(sum.txt)) fail(where, 'brand or digits');
      for (const bad of ['Xray', 'Hysteria2', 'AWG', '🔵', '🟣', '🟡']) if (sum.txt.includes(bad)) fail(where, 'jargon or ball on the page: ' + bad);
      if (!showV2 && /V2Ray|v2rayNG|V2Box|v2rayN/.test(sum.txt.replace(/Kanki VPN/g, ''))) fail(where, 'V2Ray on a page without it');
      if (!showWg && /AmneziaVPN|WireGuard/.test(sum.txt)) fail(where, 'AmneziaVPN / WireGuard on a page without it');
      if (!sum.img.ok || sum.img.round !== '50%' || sum.img.w < 48 || sum.img.w > 56) fail(where, 'emblem ' + JSON.stringify(sum.img));
      if (await q.$('video')) fail(where, 'a video is still on the page');
      await q.waitForTimeout(1500);
      const arc = await q.evaluate(() => +document.getElementById('arc').getAttribute('stroke-dashoffset'));
      if (Math.abs(arc - 389.56 * (1 - 5.54 / 30)) > 1) fail(where, 'gauge ' + arc);
      const fx = await q.evaluate(() => ({ st: window.KankiFX && window.KankiFX.state(), snd: !!document.querySelector('#snd svg'), cv: !!document.querySelector('canvas.kfx-motes') }));
      if (!fx.st || fx.st.err || !fx.snd || !fx.cv || fx.st.motes < 26 || fx.st.motes > 32 || fx.st.dpr > 1.5) fail(where, 'fx ' + JSON.stringify(fx));
      if (showV2) {
        // copy all: the plain newline list of the endpoint, then the toast; the countries open
        await q.click('#cpa');
        await q.waitForTimeout(400);
        const clip = await q.evaluate(() => navigator.clipboard.readText().catch(e => 'ERR ' + e));
        if (clip !== ALL) fail(where, 'copy all ' + JSON.stringify(clip));
        if (!(await q.$eval('#toast', e => e.classList.contains('on') && /کپی شد/.test(e.textContent)))) fail(where, 'copy toast');
        await q.click('#v2d > button');
        const opened = await q.waitForFunction(() => { const e = document.getElementById('v2d'); return e.classList.contains('open') && getComputedStyle(e.querySelector('.fold')).gridTemplateRows !== '0px'; }, null, { timeout: 5000 }).then(() => true, () => false);
        if (!opened) fail(where, 'countries did not open');
      }
      if (showWg) {
        // Amnezia: the backup button, then its own files by country (straight and through Iran); no store buttons (those
        // live in «دانلودها»)
        await q.click('#t-am');
        if ((await panes()) !== only('p-am')) fail(where, 'Amnezia tab ' + (await panes()));
        const am = await q.$eval('#p-am', e => ({ b: e.querySelectorAll('button').length, a: e.querySelectorAll('a').length, t: e.innerText }));
        if (am.b !== 1 + 1 + 2 * 3 || am.a !== 0 || !/یک فایل برای آیفون، اندروید و ویندوز/.test(am.t) || !/فقط با برنامه‌ی AmneziaVPN/.test(am.t)) fail(where, 'Amnezia pane ' + JSON.stringify(am));
        // 4.1: plain WireGuard does not connect straight from Iran: its tab holds only its own files, all through Iran
        const kinds = await q.evaluate(() => ['p-am', 'p-wg'].map(id => [...document.querySelectorAll('#' + id + ' .file')].map(f => f.querySelector('.fn').textContent + ':' + f.querySelector('.tag').textContent).join('|')));
        if (kinds[0] !== 'Amz.DE.conf:مستقیم|Amz.Iran.DE.conf:از راه ایران' || kinds[1] !== 'Iran.Germany.conf:از راه ایران|Iran.Sweden.conf:از راه ایران') fail(where, 'files ' + JSON.stringify(kinds));
        await q.click('#t-wg');
        if ((await panes()) !== only('p-wg')) fail(where, 'WireGuard tab ' + (await panes()));
        if ((await q.$$('#p-wg .grp')).length !== 2) fail(where, 'WireGuard: one row a country');
        if ((await q.$$eval('#p-wg .grp .fold', es => es.filter(e => e.getBoundingClientRect().height > 2).length)) !== 0) fail(where, 'WireGuard files open by default');
        await q.click('#p-wg .grp .row-b');
        await q.waitForTimeout(400);
        if ((await q.$$eval('#p-wg .grp.open .file', es => es.filter(e => e.getBoundingClientRect().height > 20).length)) !== 1) fail(where, 'WireGuard country files');
      }
      if (tabs.length) {
        await q.click('#t-dl');
        if ((await panes()) !== only('p-dl')) fail(where, 'downloads tab ' + (await panes()));
        // downloads: only the clients of what the account has, through /dl/* and the official stores
        const apps = await q.$$eval('#osb .app .rt b', es => es.map(e => e.textContent));
        const wantApps = { basic: 'v2rayNG,V2Box', pro: 'AmneziaVPN,WireGuard', 'vip-old': 'Kanki VPN,AmneziaVPN,WireGuard,v2rayNG,V2Box' }[key];
        if (apps.join() !== wantApps) fail(where, 'android apps ' + JSON.stringify(apps));
        const hrefs = await q.$$eval('#osb a.bt', es => es.map(e => e.getAttribute('href')));
        if (hrefs.includes('/dl/v2rayng-apk') !== showV2 || hrefs.includes('/dl/amnezia-apk') !== showWg || hrefs.some(h => /github\.com/.test(h))) fail(where, 'download links ' + JSON.stringify(hrefs));
        await q.click('#seg [data-os="w"]');
        const win = await q.$$eval('#osb a.bt', es => es.map(e => e.getAttribute('href')));
        if (win.includes('/dl/v2rayn-win') !== showV2 || win.includes('/dl/amnezia-win') !== showWg || win.some(h => /wireguard-installer/.test(h)) !== showWg || win.includes(data.win || '-') !== (key === 'vip-old')) fail(where, 'windows links ' + JSON.stringify(win));
        await q.click('#seg [data-os="a"]');
      }
      if (showV2) {
        // the QR modal with its frame and scan line
        await q.click('#qrl');
        await q.waitForTimeout(250);
        const qr = await q.evaluate(() => ({ on: document.getElementById('mod').classList.contains('on'), corners: document.querySelectorAll('.qf i').length, scan: !!document.querySelector('.qr .scan'), src: document.getElementById('qi').getAttribute('src') }));
        if (!qr.on || qr.corners !== 4 || !qr.scan || qr.src !== '/sub/kanki-1-x/qr') fail(where, 'QR modal ' + JSON.stringify(qr));
        if (SHOTS) await q.screenshot({ path: `${SHOTS}/sub-${key}-${w}-qr.png` });
        await q.click('#mc');
      }
      if (tabs.length) {
        await q.click(`#t-${ids[tabs[0]].slice(2)}`);
        if ((await panes()) !== only(ids[tabs[0]])) fail(where, 'back to the first tab');
      }
      if (SHOTS) await q.screenshot({ path: `${SHOTS}/sub-${key}-${w}.png`, fullPage: true });
      await clean(q, where, 'body');
      errs.forEach(e => fail(`${w} sub ${key}`, e));
      await ctx2.close();
    }
  }
  await browser.close();
  if (fails.length) {
    console.log(`panel audit: ${fails.length} failure(s)`);
    fails.forEach(f => console.log(' - ' + f));
    process.exit(1);
  }
  console.log('panel audit: all checks passed (360, 430, 1280 px; users list, edit and new user, moved pages, sub.html by tier)');
})().catch(e => { console.error(e); process.exit(1); });
