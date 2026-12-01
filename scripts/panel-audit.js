#!/usr/bin/env node
// The panel's and the account page's layout gate (3.78): headless Chromium at 360, 430 and 1280 px with a recorded API.
// Users: the three status tabs (🟢 Online · 👥 All · 🟠 Expired) in ONE row of three equal columns, protocol + sort
// below in two columns, a tier badge beside every user's name. Edit / New user: core fields two by two, the quick
// adds four in a row (English digits), the tier as three cards in one row, cores two by two, servers two by two
// (three on a desktop), the note with its label, the save button pinned in view. Plans: three tier tabs in one row.
// The browser's account page (sub.html): BASIC shows only the V2Ray fold, PRO and VIP the three. Everywhere: no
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
const NOW = Math.floor(Date.now() / 1000);

const user = (id, name, tier, protos, o) => Object.assign({
  id, username: name, subscription_id: 'c' + id, code: 'kanki-' + id + '-c', link: 'https://sub.kanki.test/sub/kanki-' + id,
  traffic_limit_gb: 50, traffic_used_gb: 12.5, used_bytes: 12.5 * 2 ** 30, expires_at: '', expires_ts: NOW + 20 * 86400,
  max_connections: 2, online_connections: 0, enabled: true, status: 'Active', protocols: protos, nodes: '', notes: '', tier,
  tg_id: 0, created_at: '', last_seen_at: '', last_seen_ts: NOW - 300, live: [], after_limit: {}, devices: [],
}, o || {});
const USERS = [
  user(1, 'mahtab87', 'vip', 'xray,hy2,kmix,awg,wg,dns', { online_connections: 1, live: [{ p: 'kmix', s: 'DE', cc: 'DE' }], notes: 'VIP customer' }),
  user(2, 'sara', 'pro', 'xray,hy2,awg,wg', { online_connections: 1, live: [{ p: 'awg', s: 'NL', cc: 'NL', t: 1 }] }),
  user(3, 'abcdefghijkl', 'basic', 'xray,hy2'),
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
const OVERVIEW = { users: 6, active: 5, online: 2, expired: 1, trials: 0, traffic_gb: 120 };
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
  await grid(p, where, '.uf-core', 2, 6);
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
    const tabs = await p.$$eval('#ust .uf', es => es.map(e => e.innerText.replace(/\s+/g, ' ').trim()));
    if (tabs.length !== 3 || !/^🟢 آنلاین/.test(tabs[0]) || !/^👥 همه/.test(tabs[1]) || !/^🟠 منقضی/.test(tabs[2])) fail(w, 'status tabs: ' + JSON.stringify(tabs));
    await grid(p, w + ' users', '#ust .uf', 3, 3);
    await grid(p, w + ' users', '.usel select', 2, 2);
    if (!(await p.$eval('#ust .uf.act', e => e.dataset.f === 'online'))) fail(w, 'the list does not open on «Online»');
    await p.click('#ust [data-f="all"]');
    await p.waitForTimeout(150);
    const badges = await p.$$eval('#ul .uchip', es => es.map(e => { const b = e.querySelector('.uc-h .tb'), c = e.getBoundingClientRect(); if (!b) return 'none'; const r = b.getBoundingClientRect(); return b.textContent + (r.right > c.right + 1 || r.left < c.left - 1 ? ' (out)' : ''); }));
    const want = ['👑 VIP', '⚡ PRO', '🛡️ BASIC', '🛡️ BASIC', '⚡ PRO', '🛡️ BASIC'];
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
    await p.click('#us_q [data-t="edit"]');
    await form(p, w + ' edit', false);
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
    for (const [tier, folds] of [['basic', ['v2']], ['pro', ['v2', 'am', 'wg']], ['vip', ['v2', 'am', 'wg']]]) {
      const ctx2 = await browser.newContext({ viewport: vp, deviceScaleFactor: 1 });
      const q = await ctx2.newPage();
      const errs = [];
      q.on('pageerror', e => errs.push(e.message));
      const basic = tier === 'basic';
      const data = { sub: 'kanki-1-x', username: 'mahtab87', status: 'Active', active: true, tier, tier_name: tier, limit_gb: 50, used_gb: 12.5, expires_ts: NOW + 20 * 86400, max_conn: 2, brand: 'KANKI VPN', support: '@kanki', link: 'https://sub.kanki.test/sub/h/abc',
        v2: [{ i: 0, cc: 'DE', flag: '🇩🇪', country: 'Germany', xray: 2, hy2: 1 }, { i: 1, cc: 'NL', flag: '🇳🇱', country: 'Netherlands', xray: 1, hy2: 0 }],
        wg: basic ? [] : [{ file: 'Iran.Germany.conf', proto: 'AWG', cc: 'DE', flag: '🇩🇪', country: 'Germany', iran: true, path: '/api/config/1/amneziawg', q: 'sub=x&node=n1' }, { file: 'Sweden.conf', proto: 'WG', cc: 'SE', flag: '🇸🇪', country: 'Sweden', iran: false, path: '/api/config/1/wireguard', q: 'sub=x&node=n4' }],
        amnezia: !basic, sections: { v2ray: true, amnezia: !basic, wg: !basic } };
      const html = SUB.replace(/\{\{TITLE\}\}/g, 'mahtab87').replace(/\{\{SUB\}\}/g, 'kanki-1-x').replace('{{DATA}}', JSON.stringify(data).replace(/</g, '\\u003c'));
      await q.route('**/*', r => new URL(r.request().url()).pathname === '/sub/kanki-1-x' ? r.fulfill({ status: 200, contentType: 'text/html; charset=utf-8', body: html }) : r.fulfill({ status: 404, body: '' }));
      await q.goto('https://sub.kanki.test/sub/kanki-1-x');
      await q.waitForSelector('.acc', { timeout: 5000 });
      const got = await q.$$eval('.acc', es => es.map(e => e.dataset.k));
      if (got.join() !== folds.join()) fail(`${w} sub ${tier}`, 'folds ' + JSON.stringify(got));
      await clean(q, `${w} sub ${tier}`, 'body');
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
