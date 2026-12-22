#!/usr/bin/env node
// The mini app's layout and behaviour gate (3.74): headless Chromium at 360, 390 and 430 px, every customer tab
// (services, shop, custom builder, servers, guide, orders) with a recorded API, asserting no script error, no
// horizontal overflow, a one-row header, no clipped button text, the custom plan's bar in view, plan entitlements,
// English digits, the price formula against shop.rs, and the music stopping on hide and on «بستن».
// 3.79: served with the binary's own CSP and media (kanki-fx.js, the logo loop and poster, the ambient mp3): the brand
// «KANKI VPN», one shared guide / downloads block under the services (the union of the owner's tiers: two BASIC
// accounts → the V2Ray clients once), the shop's tiers (3.80: crowns, no balls, no core names) with their colour and chips,
// the music (0.30, 400 ms fades) with its beat and the motes, the emblem pausing when hidden, reduced motion.
// 3.81: a 40-44 px one-row tab bar, the shop's slim tier strip, two sub-tabs and four plan rows ≤ 96 px (the first within
// 260 px of the top), «اشتراک من» cards ≤ 125 px whose VIP «کپی کد» copies a key never shown, music muted by default.
// Usage: node scripts/miniapp-audit.js   (exit 1 on any failure)
'use strict';
const fs = require('fs');
const path = require('path');
const { chromium } = require('playwright');

const ROOT = path.join(__dirname, '..');
const HTML = fs.readFileSync(path.join(ROOT, 'assets/bot/miniapp.html'), 'utf8').replace(/\{\{V\}\}/g, 'audit');
const FONT = fs.readFileSync(path.join(ROOT, 'assets/fonts/vazirmatn.woff'));
const MINI_RS = fs.readFileSync(path.join(ROOT, 'src/bot/miniapp.rs'), 'utf8');
const CSP = (MINI_RS.match(/pub const MINIAPP_CSP: &str = "([^"]+)";/) || [])[1];
if (!CSP) throw new Error('MINIAPP_CSP not found in src/bot/miniapp.rs');
const MEDIA = {
  '/assets/kanki-fx.js': ['application/javascript', 'assets/fx/kanki-fx.js'],
  '/assets/kanki-logo.webp': ['image/webp', 'assets/sub/kanki-logo.webp'],
  '/assets/kanki-ambient.mp3': ['audio/mpeg', 'assets/audio/kanki-ambient.mp3'],
};
for (const k of Object.keys(MEDIA)) MEDIA[k].push(fs.readFileSync(path.join(ROOT, MEDIA[k][1])));
const SHOTS = process.env.SHOTS || '';
const NOW = Math.floor(Date.now() / 1000);

// 3.78: the three tiers' catalog (shop.rs CURATED): four plans a tier: [tier, gb, days, users, toman, badge]
const CURATED = [
  ['basic', 30, 30, 1, 90000, ''], ['basic', 60, 30, 2, 140000, '🔥 پرفروش'], ['basic', 120, 60, 2, 250000, ''], ['basic', 200, 90, 3, 370000, '⭐ ویژه'],
  ['pro', 40, 30, 1, 140000, ''], ['pro', 80, 30, 2, 200000, '🔥 پرفروش'], ['pro', 160, 60, 2, 360000, ''], ['pro', 250, 90, 3, 520000, '⭐ ویژه'],
  ['vip', 50, 30, 1, 190000, ''], ['vip', 100, 30, 2, 270000, '🔥 پرفروش'], ['vip', 200, 60, 2, 470000, ''], ['vip', 300, 90, 3, 680000, '⭐ ویژه'],
];
const PRICING = {
  tiers: [[20, 1500], [50, 1000], [100, 1200], [0, 800]],
  services: { basic: { base: 25000, factor: 0.9, user: 20000, month: 30000, mult: 1 }, pro: { base: 37000, factor: 0.9, user: 20000, month: 30000, mult: 1 }, vip: { base: 50000, factor: 1, user: 25000, month: 35000, mult: 1 } },
  margin: 20, round: 5000, min_month: 0.65, long_month: 0.85, floor_pct: 15,
  gb: [10, 300], days: [15, 180, 15], users: 4, on: true,
};
const SHOP = {
  sales: true,
  plans: CURATED.map((p, i) => ({ id: i + 1, name: p[0], service: p[0], gb: p[1], days: p[2], conns: p[3], toman: p[4], badge: p[5], old_toman: 0, usd: 0 })),
  custom: Object.assign({}, PRICING, { floors: CURATED.map(p => [p[0], p[1], p[2], p[3], p[4]]) }),
  live: { total: 5, online: 5 },
  // 3.82: each tier's locations (the servers tagged for it in the panel)
  locs: { basic: [{ cc: 'DE', flag: '🇩🇪', fa: 'آلمان' }, { cc: 'NL', flag: '🇳🇱', fa: 'هلند' }], pro: [{ cc: 'DE', flag: '🇩🇪', fa: 'آلمان' }],
    vip: [{ cc: 'DE', flag: '🇩🇪', fa: 'آلمان' }, { cc: 'NL', flag: '🇳🇱', fa: 'هلند' }, { cc: 'SE', flag: '🇸🇪', fa: 'سوئد' }] },
};
const srv = (name, cc, iran, protocols) => ({ name, cc, iran, protocols });
const ACC = (o) => Object.assign({
  status: 'Active', used_gb: 30.15, limit_gb: 50, expires_ts: NOW + 20 * 86400, days_left: 20, connections: 2,
  link: 'https://sub.kanki.test/sub/x', v2link: 'https://sub.kanki.test/sub/x/v2', code: 'kanki-1-abcdef', hy2: true, upgrade: null, apk: '',
}, o);
const ME = {
  accounts: [
    ACC({ id: 1, name: 'sara', service: 'vip', tier: 'vip', strict: true, show: { v2: false, wg: false, code: true }, v2link: '', hy2: false, wg: false, awg: false, amz: false, links: null,
      apk: 'https://sub.kanki.test/sub/kanki-1-abcdef/app/arm64-v8a', win: 'https://kanki.test/win', page: 'https://sub.kanki.test/sub/h/s1',
      servers: [srv('de1', 'DE', false, ['wireguard', 'amneziawg', 'xray']), srv('nl1', 'NL', true, ['wireguard', 'amneziawg', 'hysteria2']), srv('fi1', 'FI', false, ['xray'])] }),
    ACC({ id: 2, name: 'nima', service: 'pro', tier: 'pro', strict: true, show: { v2: false, wg: true, code: false }, v2link: '', code: '', hy2: false, wg: true, awg: true, amz: true, links: null,
      page: 'https://sub.kanki.test/sub/h/n2',
      upgrade: { days_left: 20, ratio: 0.4, plans: [{ plan_id: 9, tier: 'vip', tier_name: '👑 VIP', name: 'VIP', gb: 50, days: 30, users: 1, price: 190000, credit: 55000, payable: 135000 }, { plan_id: 12, tier: 'vip', tier_name: '👑 VIP', name: 'VIP', gb: 300, days: 90, users: 3, price: 680000, credit: 55000, payable: 625000 }] },
      servers: [srv('de1', 'DE', false, ['wireguard', 'amneziawg', 'xray'])] }),
    ACC({ id: 3, name: 'mahtab', service: 'basic', tier: 'basic', strict: true, show: { v2: true, wg: false, code: false }, code: '', wg: false, awg: false, amz: false, links: 'vless://b', connections: 1,
      page: 'https://sub.kanki.test/sub/h/m3',
      upgrade: { days_left: 12, ratio: 0.3, plans: [{ plan_id: 5, tier: 'pro', tier_name: '⚡ PRO', name: 'PRO', gb: 40, days: 30, users: 1, price: 140000, credit: 20000, payable: 120000 }, { plan_id: 9, tier: 'vip', tier_name: '👑 VIP', name: 'VIP', gb: 50, days: 30, users: 1, price: 190000, credit: 20000, payable: 170000 }] },
      servers: [srv('de1', 'DE', false, ['xray', 'hysteria2']), srv('nl1', 'NL', false, ['xray'])] }),
  ],
  orders: [
    { id: 12, plan: 'VIP · 50 گیگ · 30 روزه · 1 کاربر', amount: '185000', status: 'done', method: 'card', created: NOW - 86400, kind: 'new' },
    { id: 13, plan: 'دلخواه BASIC · 75 گیگ · 60 روزه · 2 کاربره', amount: '310000', status: 'pending', method: 'card', created: NOW - 3600, kind: 'renew' },
    { id: 14, plan: 'ارتقا به VIP · nima', amount: '135000', status: 'pending', method: 'card', created: NOW - 600, kind: 'upgrade' },
  ],
  need_name: false, name_hint: '', trial: false, offer: 0, brand: 'کانکی', android_app: true, app_link: '', win_link: 'https://kanki.test/win', support: '@kanki_support', admin: false,
};
// the prices shop.rs pins in its tests (`shop::tests`): formula only, then with the curated floor
const PINNED_BARE = [['basic', 10, 15, 1, 40000], ['vip', 120, 90, 3, 470000], ['pro', 75, 45, 2, 195000], ['basic', 255, 105, 4, 610000], ['pro', 300, 180, 4, 905000]];
const PINNED_FLOOR = [['vip', 50, 30, 1, 220000], ['basic', 30, 30, 1, 105000], ['pro', 80, 30, 2, 285000]];

const TG_STUB = `(() => {
  const ev = {};
  window.__tg = { closed: false, sent: [] };
  window.Telegram = { WebApp: {
    initData: 'query_id=audit&user=%7B%22id%22%3A1%7D&hash=0', platform: 'android', version: '8.0', isActive: true, viewportHeight: 780, colorScheme: 'dark',
    themeParams: {}, ready() {}, expand() {}, close() { window.__tg.closed = true; },
    setHeaderColor() {}, setBackgroundColor() {}, setBottomBarColor() {}, openLink() {}, downloadFile() {},
    isVersionAtLeast() { return true; }, onEvent(n, f) { (ev[n] = ev[n] || []).push(f); }, offEvent() {},
    HapticFeedback: { impactOccurred() {}, notificationOccurred() {}, selectionChanged() {} },
    BackButton: { show() {}, hide() {}, onClick() {}, offClick() {} },
  } };
  window.__tgFire = (n) => (ev[n] || []).forEach(f => f());
  let hidden = false;
  Object.defineProperty(document, 'hidden', { configurable: true, get: () => hidden });
  Object.defineProperty(document, 'visibilityState', { configurable: true, get: () => hidden ? 'hidden' : 'visible' });
  window.__setHidden = (h) => { hidden = h; document.dispatchEvent(new Event('visibilitychange')); };
})();`;

// 4.1: the bot's admin and the occasion campaigns, over a small stand-in of the panel's own routes
const CAMPS = () => {
  const st = { list: [], next: 1, sent: [] };
  const occ = [['yalda', 'شب یلدا', '🍉', '1405/09/30 00:00', '1405/10/02 00:00', false, false], ['nowruz', 'عید نوروز', '🌱', '1406/01/01 00:00', '1406/01/14 00:00', false, false],
    ['chaharshanbe', 'چهارشنبه‌سوری', '🔥', '1405/12/25 00:00', '1405/12/27 00:00', false, false], ['school', 'شروع مدرسه و دانشگاه', '🎒', '1406/07/01 00:00', '1406/07/06 00:00', false, false],
    ['fetr', 'عید فطر', '🌙', '1405/12/19 00:00', '1405/12/22 00:00', false, true], ['newyear', 'کریسمس و سال نو میلادی', '🎄', '1405/10/04 00:00', '1405/10/13 00:00', true, false],
    ['custom', 'مناسبت دلخواه', '🎉', '1405/10/01 10:00', '1405/10/04 00:00', true, false]]
    .map(o => ({ key: o[0], name: o[1], sign: o[2], starts_fa: o[3], ends_fa: o[4], now: o[5], about: o[6] }));
  const say = (k) => k.kind === 'discount' ? `\u2066${k.pct}%\u2069 تخفیف` : [k.gb ? `\u2066${k.gb} GB\u2069 حجم هدیه` : '', k.days ? `${k.days} روز اضافه` : ''].filter(Boolean).join(' + ');
  st.answer = (b) => {
    st.sent.push([b.method, b.path, b.body]);
    const id = +(b.path.match(/^\/api\/campaigns\/(\d+)$/) || [])[1];
    if (b.path === '/api/settings') return b.method === 'GET' ? { upgrade_credit_pct: '85', trial_on: '1' } : { ok: true };
    if (b.path === '/api/overview') return { sales: 12, revenue: 3400000, active: 40, pending_orders: 1 };
    if (b.path === '/api/bot') return { online: true, username: 'kanki_bot' };
    if (b.path === '/api/discounts') return b.method === 'GET' ? [{ code: 'OFF20', percent: 20, uses: 9, expires: 0, per_user: 1, min_toman: 100000, applies: 'new', tiers: 'pro,vip' }] : { ok: true };
    if (b.path === '/api/campaigns' && b.method === 'GET') return { list: st.list, occasions: occ, reach: { all: 184, buyers: 120 }, now_fa: '1405/10/01 10:00' };
    if (b.path === '/api/campaigns') { const k = Object.assign({ used: 0, ran: 0 }, b.body, { id: b.body.id || st.next++, phase: 'draft', starts_fa: b.body.starts || '1405/10/01 10:00', ends_fa: b.body.ends, sign: '🍉' });
      k.gives = say(k); st.list = st.list.filter(x => x.id !== k.id).concat(k); return { ok: true, id: k.id }; }
    if (id && b.method === 'PUT') { st.list.find(x => x.id === id).phase = b.body.act === 'start' ? 'running' : 'stopped'; return { ok: true }; }
    if (id && b.method === 'DELETE') { st.list = st.list.filter(x => x.id !== id); return { ok: true }; }
    return null;
  };
  return st;
};

const fails = [];
const fail = (where, what) => { fails.push(`${where}: ${what}`); };

async function page(browser, vp, opt) {
  opt = opt || {};
  const ctx = await browser.newContext({ viewport: vp, deviceScaleFactor: 1, hasTouch: true, isMobile: true, reducedMotion: opt.rm ? 'reduce' : 'no-preference', userAgent: 'Mozilla/5.0 (Linux; Android 14) AppleWebKit/537.36 Chrome/126 Mobile Safari/537.36' });
  await ctx.grantPermissions(['clipboard-read', 'clipboard-write'], { origin: 'https://kanki.test' });
  await ctx.addInitScript(TG_STUB);
  const p = await ctx.newPage();
  const errors = [];
  p.on('pageerror', e => errors.push('pageerror: ' + e.message));
  p.on('console', m => { if (m.type() === 'error' && !/Failed to load resource/.test(m.text())) errors.push('console: ' + m.text()); });
  p.on('requestfailed', rq => { if (/\/assets\//.test(rq.url())) errors.push('asset failed: ' + rq.url()); });
  await p.route('**/*', async (r) => {
    const u = new URL(r.request().url());
    if (u.hostname === 'telegram.org') return r.fulfill({ status: 200, contentType: 'text/javascript', body: '' });
    if (u.pathname === '/tg/') return r.fulfill({ status: 200, headers: { 'content-type': 'text/html; charset=utf-8', 'content-security-policy': CSP }, body: HTML });
    if (MEDIA[u.pathname]) return r.fulfill({ status: 200, headers: { 'content-type': MEDIA[u.pathname][0], 'accept-ranges': 'bytes' }, body: MEDIA[u.pathname][2] });
    if (u.pathname === '/assets/vazirmatn.woff') return r.fulfill({ status: 200, contentType: 'font/woff', body: FONT });
    if (u.pathname === '/tg/api/me') return r.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify(opt.me || ME) });
    if (u.pathname === '/tg/api/admin/whoami') return r.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify({ admin: !!opt.camps }) });
    if (opt.camps && u.pathname === '/tg/api/admin/panel') {
      const v = opt.camps.answer(JSON.parse(r.request().postData() || '{}'));
      return r.fulfill({ status: v ? 200 : 404, contentType: 'application/json', body: JSON.stringify(v || { error: 'not found' }) });
    }
    if (u.pathname === '/tg/api/shop') return r.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify(opt.shop || SHOP) });
    if (u.pathname.startsWith('/tg/api/')) {
      const h = r.request().headers();
      if (r.request().method() !== 'POST' || !h['x-tg-init'] || !/^[0-9a-f]{36}$/.test(h['x-tg-nonce'] || '')) return r.fulfill({ status: 403, contentType: 'application/json', body: '{"error":"forbidden"}' });
      return r.fulfill({ status: 200, contentType: 'application/json', body: '{"ok":true}' });
    }
    return r.fulfill({ status: 404, body: '' });
  });
  await p.goto('https://kanki.test/tg/' + (opt.q || '') + '#tgWebAppData=' + encodeURIComponent('query_id=audit&hash=0'));
  await p.waitForSelector(opt.wait || '.k-svc', { timeout: 10000 });
  await p.evaluate(() => document.fonts && document.fonts.ready);
  return { p, ctx, errors };
}

// the checks every screen must pass
async function geometry(p, where) {
  await p.waitForTimeout(380); // the sliding pills settle
  const r = await p.evaluate(() => {
    const out = { issues: [] };
    const de = document.documentElement;
    if (de.scrollWidth > window.innerWidth) out.issues.push(`horizontal overflow ${de.scrollWidth} > ${window.innerWidth}`);
    const hdr = document.getElementById('hdr').getBoundingClientRect();
    if (hdr.height > 64) out.issues.push(`header ${hdr.height}px tall`);
    const parts = ['.hdr .logo', '.hdr .bn', '#snd', '#cls'].map(s => [s, document.querySelector(s)]);
    for (const [s, e] of parts) {
      if (!e) { out.issues.push(`${s} missing`); continue; }
      const b = e.getBoundingClientRect();
      if (b.top < hdr.top - 1 || b.bottom > hdr.bottom + 1) out.issues.push(`${s} outside the header row`);
      if (e.scrollWidth > e.clientWidth + 2) out.issues.push(`${s} clipped (${e.scrollWidth} > ${e.clientWidth})`);
    }
    const rects = parts.filter(x => x[1]).map(([s, e]) => [s, e.getBoundingClientRect()]);
    for (let i = 0; i < rects.length; i++) for (let j = i + 1; j < rects.length; j++) {
      const a = rects[i][1], b = rects[j][1];
      if (a.left < b.right - 1 && b.left < a.right - 1 && a.top < b.bottom - 1 && b.top < a.bottom - 1) out.issues.push(`header overlap ${rects[i][0]} / ${rects[j][0]}`);
    }
    const bn = document.querySelector('.hdr .bn');
    if (bn && bn.textContent.replace(/\s+/g, ' ').trim() !== 'KANKI VPN') out.issues.push('brand is not «KANKI VPN»: ' + bn.textContent);
    if (/KANKI PING/i.test(document.documentElement.outerHTML)) out.issues.push('«KANKI PING» in the page');
    if (document.querySelector('#cls') && !/بستن/.test(document.querySelector('#cls').textContent)) out.issues.push('close pill without «بستن»');
    for (const b of document.querySelectorAll('button, a.k-btn')) {
      if (!b.offsetParent && getComputedStyle(b).position !== 'fixed') continue;
      const cs = getComputedStyle(b);
      if (cs.visibility === 'hidden' || cs.display === 'none') continue;
      const r = b.getBoundingClientRect();
      // what is written in it, not the light that runs over it (a wide pseudo-element)
      const rg = document.createRange(); rg.selectNodeContents(b); const tx = rg.getBoundingClientRect();
      if (tx.width && (tx.left < r.left - 1 || tx.right > r.right + 1) && ![...b.querySelectorAll('*')].some(e => getComputedStyle(e).textOverflow === 'ellipsis')) out.issues.push(`clipped button «${b.textContent.trim().slice(0, 40)}» ${Math.round(tx.width)}>${Math.round(r.width)}`);
      // (the rail of the admin's parts scrolls inside itself)
      if (!b.closest('.ad-tabs') && (r.right > window.innerWidth + 1 || r.left < -1)) out.issues.push(`button out of the screen «${b.textContent.trim().slice(0, 30)}»`);
      for (const s of b.querySelectorAll('span')) if (s.scrollWidth > s.clientWidth + 2 && getComputedStyle(s).overflow === 'hidden') out.issues.push(`clipped label «${s.textContent.trim().slice(0, 30)}»`);
    }
    // every icon sits on the middle line of its button (aligned with the Persian label)
    for (const b of document.querySelectorAll('.k-btn, .pill, .nav button, .seg button')) {
      if (!b.offsetParent && getComputedStyle(b).position !== 'fixed') continue;
      const ic = b.querySelector('svg'); const lb = b.querySelector('span');
      if (!ic || !lb || getComputedStyle(b).flexDirection === 'column') continue;
      const ri = ic.getBoundingClientRect(), rl = lb.getBoundingClientRect();
      if (Math.abs((ri.top + ri.bottom) / 2 - (rl.top + rl.bottom) / 2) > 3) out.issues.push(`icon off the text line in «${b.textContent.trim().slice(0, 30)}»`);
    }
    // the stat pills of a plan card: light values on a dark tint (never grey on dark)
    for (const v of document.querySelectorAll('.k-stats b')) {
      if (getComputedStyle(v).color !== 'rgb(248, 250, 252)') out.issues.push('plan stat value not high-contrast: ' + getComputedStyle(v).color);
    }
    // every switch: its sliding pill lies exactly on the tab that is on, and only the pill is drawn (no second box)
    for (const sg of document.querySelectorAll('.seg, #nav:not([hidden])')) {
      const ind = sg.querySelector('.ind'), on = sg.querySelector('button.on'), btns = sg.querySelectorAll('button');
      if (!ind || !on) { out.issues.push('a switch without its pill or its «on» tab'); continue; }
      const a = ind.getBoundingClientRect(), b = on.getBoundingClientRect();
      if (Math.abs(a.left - b.left) > 3 || Math.abs(a.right - b.right) > 3) out.issues.push(`switch pill off its tab «${on.textContent.trim()}»: pill ${a.left | 0}–${a.right | 0}, tab ${b.left | 0}–${b.right | 0}`);
      const w0 = btns[0].getBoundingClientRect().width;
      for (const x of btns) if (Math.abs(x.getBoundingClientRect().width - w0) > 1) out.issues.push(`switch tabs of unequal width («${x.textContent.trim()}»)`);
      const cs = getComputedStyle(on);
      const clear = cs.backgroundColor === 'rgba(0, 0, 0, 0)' || cs.backgroundColor === 'transparent';
      if (cs.backgroundImage !== 'none' || !clear || cs.boxShadow !== 'none') out.issues.push(`a second box drawn on «${on.textContent.trim()}»`);
    }
    // a one-button row reads right to left: the icon at the right, the button at the left
    for (const rw of document.querySelectorAll('.k-row.inl')) {
      if (!rw.offsetParent) continue;
      const ic = rw.querySelector('.k-ic').getBoundingClientRect(), bt = rw.querySelector('.bs').getBoundingClientRect();
      if (getComputedStyle(rw).direction !== 'rtl' || ic.left < bt.right) out.issues.push('a download row laid out left to right');
    }
    const txt = document.body.innerText;
    if (/[۰-۹]/.test(txt)) out.issues.push('Persian digits on screen: ' + (txt.match(/.{0,12}[۰-۹].{0,12}/) || [''])[0]);
    return out;
  });
  r.issues.forEach(x => fail(where, x));
}

async function tab(p, t) {
  // 3.81: «سرورها» is no longer in the bar: it opens from the link under the «اشتراک من» cards
  if (t === 'srv') { await tab(p, 'sub'); await p.click('.k-guide[data-tab="srv"]'); await p.waitForTimeout(420); return; }
  await p.click(`[data-nav="${t}"]`);
  await p.waitForTimeout(420);
}
// no visible text node (nor a label) holds the raw activation key
async function noKey(p, where) {
  const hits = await p.evaluate(() => { const out = [], tw = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT); let n;
    while ((n = tw.nextNode())) { const e = n.parentElement; if (e && e.closest('script')) continue; if (/kanki-\d/.test(n.nodeValue)) out.push(n.nodeValue.trim()); }
    return out.concat([...document.querySelectorAll('[aria-label],[title]')].map(e => (e.getAttribute('aria-label') || '') + (e.getAttribute('title') || '')).filter(t => /kanki-\d/.test(t))); });
  if (hits.length) fail(where, 'the raw activation key is on the page: ' + JSON.stringify(hits));
}

(async () => {
  const browser = await chromium.launch({ args: ['--no-sandbox', '--disable-gpu', '--autoplay-policy=no-user-gesture-required'] });
  for (const vp of [{ width: 360, height: 780 }, { width: 390, height: 844 }, { width: 412, height: 915 }, { width: 430, height: 932 }, { width: 1280, height: 800 }]) {
    const w = `${vp.width}x${vp.height}`;
    const { p, ctx, errors } = await page(browser, vp);
    // the tab bar: every customer tab, one row
    const navs = await p.$$eval('[data-nav]', bs => bs.map(b => b.dataset.nav));
    if (navs.join() !== 'sub,shop,ord,app') fail(w, 'tabs: ' + JSON.stringify(navs));
    // 3.81: one sleek row, 40-44 px, each icon beside its label (never stacked)
    const nav = await p.$eval('#nav', e => ({ h: e.getBoundingClientRect().height, side: Array.from(e.querySelectorAll('button')).every(b => { const i = b.querySelector('svg').getBoundingClientRect(), t = b.querySelector('span').getBoundingClientRect();
      return Math.abs((i.top + i.bottom) / 2 - (t.top + t.bottom) / 2) < 4 && b.getBoundingClientRect().height <= 38; }) }));
    if (nav.h > 44 || nav.h < 38 || !nav.side) fail(w, 'tab bar: ' + JSON.stringify(nav));

    await geometry(p, w + ' services');
    // copy: toast + no error
    await p.click('[data-copy]');
    await p.waitForTimeout(150);
    if (!/کپی شد/.test(await p.$eval('#toast', e => e.textContent))) fail(w, 'copy toast missing');
    // 3.80 «اشتراک من»: compact cards — name, crown, state dot and «GB · روز» on one row; the details fold away
    // when there are two or more; ONE shared link to the guide at the bottom (no guide / downloads in the cards)
    if (!(await p.$eval('[data-nav="sub"]', e => /اشتراک من/.test(e.textContent)))) fail(w, 'first tab is not «اشتراک من»');
    const cards = await p.$$eval('.k-mini', es => es.map(e => { const h = e.querySelector('.k-ch'), n = h.querySelector('.k-cn'), c = h.querySelector('.kc'), d = h.querySelector('.k-dot'), s = h.querySelector('.k-sum');
      const mid = x => { const r = x.getBoundingClientRect(); return (r.top + r.bottom) / 2; };
      return { t: n.textContent, crown: c ? c.getAttribute('class') : '', sum: s.textContent, one: Math.abs(mid(c) - mid(d)) < 8 && Math.abs(mid(d) - mid(s)) < 10, cut: n.scrollWidth > n.clientWidth + 1,
        h: Math.round(e.getBoundingClientRect().height), open: !!e.querySelector('.acc.open'), emoji: /[🔵🟣🟡]/u.test(e.textContent), qa: e.querySelectorAll('.k-qa').length }; }));
    if (cards.map(x => x.t).join() !== 'sara,nima,mahtab' || cards.some(x => !x.one || x.cut || x.emoji || x.open || x.qa < 2)) fail(w, 'compact cards: ' + JSON.stringify(cards));
    if (cards.map(x => x.crown).join() !== 'kc kc-vip,kc kc-pro,kc kc-basic') fail(w, 'card crowns: ' + JSON.stringify(cards.map(x => x.crown)));
    if (cards.some(x => !/^\d+(\.\d+)? GB · (\d+ روز|بی‌پایان)$/.test(x.sum.replace(/[\u2066-\u2069]/g, '')))) fail(w, 'card summaries: ' + JSON.stringify(cards.map(x => x.sum)));
    if (cards.some(x => x.h > 125)) fail(w, 'a card is taller than 125 px: ' + JSON.stringify(cards.map(x => x.h)));
    if ((await p.$$('.k-guide[data-tab="srv"]')).length !== 1 || (await p.$$('.k-shared')).length || (await p.$$('.k-mini .k-det')).length) fail(w, 'not ONE servers link, or a details fold');
    // the actions on one row; VIP copies its code from «کپی کد» without ever showing it
    const qas = await p.$$eval('.k-mini', es => es.map(e => { const q = Array.from(e.querySelectorAll('.k-qa')); return { n: q.map(b => b.textContent.trim()).join('|'), row: new Set(q.map(b => Math.round(b.getBoundingClientRect().top))).size, cut: q.some(b => { const s = b.querySelector('span'); return s.scrollWidth > s.clientWidth + 1; }) }; }));
    // 3.82: strictly the tier's own — Kanki VPN: the code and the app; آمنزیا و وایرگارد: the backup and the configs page;
    // V2Ray: the link. Never another tier's action, never a raw key
    const wantQa = ['کپی کد|دانلود اپ|تمدید', 'بکاپ آمنزیا|کانفیگ‌ها|تمدید|ارتقا', 'کپی لینک|ارسال به چت|تمدید|ارتقا'];
    if (qas.map(x => x.n).join(' / ') !== wantQa.join(' / ') || qas.some(x => x.row !== 1 || x.cut)) fail(w, 'card actions: ' + JSON.stringify(qas));
    const links = await p.$$eval('.k-mini a.k-qa', es => es.map(e => e.getAttribute('href')));
    if (links.join() !== 'https://sub.kanki.test/sub/kanki-1-abcdef/app/arm64-v8a,https://sub.kanki.test/sub/h/n2') fail(w, 'card links: ' + JSON.stringify(links));
    await noKey(p, w + ' services');
    await p.click('.k-mini .k-qa.key');
    await p.waitForTimeout(200);
    const kc = await p.evaluate(() => navigator.clipboard.readText().catch(e => 'ERR ' + e));
    if (kc !== 'kanki-1-abcdef') fail(w, 'VIP «کپی کد» copied ' + JSON.stringify(kc));
    if (SHOTS) await p.screenshot({ path: `${SHOTS}/mini-services-${w}.png`, fullPage: true });
    // a send-to-chat button is a labelled POST with init data and a nonce
    await p.click('[data-send]');
    await p.waitForTimeout(250);
    if (!/ارسال شد/.test(await p.$eval('#toast', e => e.textContent))) fail(w, 'send to chat did not confirm');

    await tab(p, 'shop');
    await geometry(p, w + ' shop');
    // 3.80: three tier tabs in one row, crowns only (Silver V2Ray | Orange PRO | jeweled Gold VIP), no balls or emojis;
    // each tier its own two 30-day plans, plain copy (no core names), platform / app chips and its colour on the page
    {
      const tabs = await p.$$eval('[data-svc]', bs => bs.map(b => { const c = b.querySelector('.kc'); return [b.dataset.svc, Math.round(b.getBoundingClientRect().top), b.querySelector('span').textContent.trim(), c ? c.getAttribute('class') : '', /\p{Extended_Pictographic}/u.test(b.querySelector('span').textContent)]; }));
      if (tabs.map(t => t[0]).join() !== 'basic,pro,vip' || tabs.map(t => t[2].replace(/[\u2066-\u2069]/g, '')).join() !== 'V2Ray,آمنزیا / وایرگارد,Kanki VPN' || tabs.some(t => t[4])) fail(w, 'shop: tier tabs ' + JSON.stringify(tabs));
      if (tabs.map(t => t[3]).join() !== 'kc kc-basic,kc kc-pro,kc kc-vip') fail(w, 'shop: tab crowns ' + JSON.stringify(tabs.map(t => t[3])));
      if (new Set(tabs.map(t => t[1])).size !== 1) fail(w, 'shop: tier tabs wrap onto two rows');
      if ((await p.$$('.k-plan')).length !== 4) fail(w, 'shop: VIP opens without its 4 plan cards');
      const want = { vip: 'اندروید · ویندوز — Kanki VPN', pro: 'اندروید · آیفون · ویندوز — AmneziaVPN · WireGuard', basic: 'آیفون · اندروید · ویندوز — V2Box · v2rayNG · v2rayN' };
      const name = { vip: 'اپلیکیشن Kanki VPN · اختصاصی', pro: 'اشتراک آمنزیا و وایرگارد · حرفه‌ای', basic: 'اشتراک V2Ray · اقتصادی' };
      const flags = { vip: '🇩🇪🇳🇱🇸🇪', pro: '🇩🇪', basic: '🇩🇪🇳🇱' };
      for (const t of ['pro', 'basic', 'vip']) {
        await p.click(`[data-svc="${t}"]`);
        await p.waitForTimeout(350);
        // 3.81: 40 px tier bar, one slim strip (≤ 58 px, two lines), two sub-tabs, four plan rows ≤ 96 px with no tier
        // pill / stat boxes / filler line, and the first plan within 260 px of the top so 3-4 rows show at once
        const sh = await p.evaluate(() => {
          const r = x => x.getBoundingClientRect(), seg = document.querySelector('[data-svc]').closest('.seg'), st = document.querySelector('.k-strip'), pl = Array.from(document.querySelectorAll('.k-plan'));
          return { seg: r(seg).height, strip: r(st).height, b: st.querySelector('b .t').textContent.replace(/[\u2066-\u2069]/g, ''), locs: (st.querySelector('.k-locs') || { textContent: '' }).textContent, sm: st.querySelector('small').textContent.replace(/[\u2066-\u2069]/g, ''),
            stripCut: st.querySelector('small span').getBoundingClientRect().width > st.querySelector('small').clientWidth + 1, kinds: Array.from(document.querySelectorAll('[data-cat]')).map(b => b.textContent.trim()).join('|'),
            first: r(pl[0]).top + window.scrollY, hs: pl.map(e => Math.round(r(e).height)),
            junk: pl.filter(e => e.querySelector('.k-badge, .k-stats, .k-feat, .k-rib') || /VIP|PRO|V2Ray|اپلیکیشن کانکی|یک لینک اشتراک/.test(e.textContent)).length,
            row: pl.every(e => { const a = r(e.querySelector('.k-pv')), b = r(e.querySelector('.k-buy')); return Math.abs((a.top + a.bottom) / 2 - (b.top + b.bottom) / 2) < 8 && b.height <= 37; }),
            sub: pl.map(e => e.querySelector('.k-pv small').textContent.replace(/[\u2066-\u2069]/g, '')), price: pl.map(e => e.querySelector('.k-pp strong').textContent.replace(/[\u2066-\u2069]/g, '')),
            tags: pl.map(e => (e.querySelector('.k-tag') || { textContent: '' }).textContent).join('|') };
        });
        if (sh.seg > 42 || sh.strip > 58 || sh.b !== name[t] || sh.sm !== want[t] || sh.locs !== flags[t] || sh.stripCut) fail(w, `shop ${t}: tier bar / strip ${JSON.stringify(sh)}`);
        if (sh.kinds !== 'پلن‌ها|پلن دلخواه') fail(w, `shop ${t}: sub-tabs ${sh.kinds}`);
        if (sh.hs.length !== 4 || sh.hs.some(h => h > 96) || sh.junk || !sh.row) fail(w, `shop ${t}: plan rows ${JSON.stringify({ hs: sh.hs, junk: sh.junk, row: sh.row })}`);
        if (sh.first > 260) fail(w, `shop ${t}: the first plan starts at ${sh.first} px (> 260)`);
        if (sh.tags !== '|پرفروش||ویژه' || sh.sub.some(x => !/^\d+ روزه · \d کاربر$/.test(x)) || sh.price.some(x => !/^\d{2,3},000 ت$/.test(x))) fail(w, `shop ${t}: plan text ${JSON.stringify(sh)}`);
        const txt = await p.$eval('#app', e => e.innerText);
        for (const bad of ['Xray', 'Hysteria2', 'AWG', 'DNS', '🔵', '🟣', '🟡', 'Basic']) if (txt.includes(bad)) fail(w, `shop ${t}: «${bad}»`);
        const tc = await p.evaluate(() => getComputedStyle(document.documentElement).getPropertyValue('--tc').trim());
        const col = { basic: '#CBD5E1', pro: '#F97316', vip: '#F5B73B' }[t];
        if (tc.toUpperCase() !== col) fail(w, `shop ${t}: page colour ${tc}`);
        if (SHOTS && vp.width === 360) await p.screenshot({ path: `${SHOTS}/mini-shop-${t}.png` });
        await geometry(p, `${w} shop ${t}`);
      }
    }
    // 30 روزه ⇄ پلن دلخواه: the next painted frame already holds the new view, fully opaque (never a blank page)
    for (const k of ['*custom*', 'all', '*custom*', 'all']) {
      const blank = await p.evaluate((k) => new Promise((ok) => {
        document.querySelector(`[data-cat="${k}"]`).click();
        requestAnimationFrame(() => {
          const a = document.getElementById('app'), r = a.getBoundingClientRect();
          const kids = Array.from(a.children);
          const faded = kids.some(e => +getComputedStyle(e).opacity < 0.99);
          ok(r.height < 300 || !kids.length || faded || !document.querySelector(k === 'all' ? '.k-plan' : '#gr') ? `height ${r.height}, faded ${faded}` : '');
        });
      }), k);
      if (blank) fail(w, `blank frame switching to ${k}: ${blank}`);
    }
    // the custom builder: the bar is fixed in view at the top and the bottom of the page, the price moves live
    await p.click('[data-cat="*custom*"]');
    await p.waitForTimeout(400);
    // every slider runs left to right like its labels: a tap at the left end gives the minimum, at the right end the
    // maximum, and the minimum label sits at the left, the maximum at the right
    for (const id of ['#gr', '#dr', '#ur']) {
      const g = await p.$eval(id, (e) => { e.scrollIntoView({ block: 'center' }); const r = e.getBoundingClientRect(), row = e.parentNode.querySelector('.k-sle');
        const [a, b] = row ? Array.from(row.children).map(x => x.getBoundingClientRect()) : [null, null];
        return { l: r.left, r: r.right, y: r.top + r.height / 2, min: e.min, max: e.max, dir: getComputedStyle(e).direction, la: a && a.left, lb: b && b.right, ra: a && a.right, rb: b && b.left }; });
      if (g.dir !== 'ltr') fail(w, `${id} is not left to right`);
      if (!(g.ra < g.rb) || g.la > g.l + (g.r - g.l) * 0.25 || g.lb < g.r - (g.r - g.l) * 0.25) fail(w, `${id} labels not at the ends they mean`);
      await p.mouse.click(g.l + 3, g.y);
      const vmin = await p.$eval(id, e => e.value);
      await p.mouse.click(g.r - 3, g.y);
      const vmax = await p.$eval(id, e => e.value);
      if (vmin !== g.min || vmax !== g.max) fail(w, `${id}: left end gives ${vmin} (min ${g.min}), right end ${vmax} (max ${g.max})`);
      const shown = await p.$eval(id, e => e.style.getPropertyValue('--f'));
      if (shown !== '100%') fail(w, `${id}: the fill does not follow the thumb (${shown})`);
    }
    // the last slider («تعداد کاربر») clears the fixed bar when the page is scrolled to its end
    await p.evaluate(() => window.scrollTo(0, 1e6));
    await p.waitForTimeout(150);
    const clear = await p.evaluate(() => { const u = document.getElementById('ur').closest('.k-sl').getBoundingClientRect(), b = document.getElementById('cbar').getBoundingClientRect(); return [u.bottom, b.top]; });
    if (clear[0] > clear[1] - 4) fail(w, `«تعداد کاربر» under the buy bar: ${clear[0]} > ${clear[1]}`);
    await geometry(p, w + ' builder');
    const price0 = await p.$eval('#tp', e => e.textContent);
    await p.$eval('#gr', e => { e.value = String(+e.min + 50); e.dispatchEvent(new Event('input', { bubbles: true })); });
    const price1 = await p.$eval('#tp', e => e.textContent);
    if (price0 === price1) fail(w, 'builder price did not change while sliding');
    for (const y of [0, 100000]) {
      await p.evaluate(y => window.scrollTo(0, y), y);
      await p.waitForTimeout(120);
      const ok = await p.evaluate(() => { const b = document.getElementById('cbar'); if (!b) return false; const r = b.getBoundingClientRect(); return r.top >= 0 && r.bottom <= window.innerHeight + 1 && r.height > 40 && getComputedStyle(b).position === 'fixed'; });
      if (!ok) fail(w, 'builder bar not inside the viewport at scroll ' + y);
    }
    // the same prices as shop.rs
    const bad = await p.evaluate(([bare, floor, P]) => {
      const out = [];
      const p0 = Object.assign({}, P, { floors: [] });
      for (const [s, g, d, u, t] of bare) { const v = window.kankiPrice(s, g, d, u, p0); if (v !== t) out.push(`${s} ${g}/${d}/${u}: ${v} ≠ ${t}`); }
      for (const [s, g, d, u, t] of floor) { const v = window.kankiPrice(s, g, d, u); if (v !== t) out.push(`${s} ${g}/${d}/${u}: ${v} ≠ ${t}`); }
      return out;
    }, [PINNED_BARE, PINNED_FLOOR, SHOP.custom]);
    bad.forEach(x => fail(w, 'price differs from shop.rs: ' + x));
    await p.evaluate(() => window.scrollTo(0, 0));

    await tab(p, 'srv');
    await geometry(p, w + ' servers');
    // the v2ray-only account: no WireGuard / Amnezia anywhere, no broken «Z» badge
    await p.click('[data-acc="2"]');
    await p.waitForTimeout(300);
    const v2txt = await p.$eval('#app', e => e.innerText);
    if (/WireGuard|Amnezia|AWG|\bWG\b/.test(v2txt)) fail(w, 'servers: a V2Ray account sees WireGuard / Amnezia');
    if ((await p.$$eval('#app *', es => es.filter(e => e.children.length === 0 && e.textContent.trim() === 'Z').length)) > 0) fail(w, 'servers: a «Z» badge');
    if (/توی چت/.test(v2txt)) fail(w, 'servers: informal copy');
    await geometry(p, w + ' servers v2ray');
    await tab(p, 'app');
    const apptxt = await p.$eval('#app', e => e.innerText);
    if (/WireGuard|Amnezia|Kanki VPN/.test(apptxt)) fail(w, 'guide: a V2Ray account sees apps of other plans');
    if (!/v2rayNG/.test(apptxt) || !(await p.$('a[href="/dl/v2rayng-apk"]')) || (await p.$('a[href*="github.com"]'))) fail(w, 'guide: the direct v2rayNG download is missing');
    await geometry(p, w + ' guide v2ray');
    await p.click('[data-acc="0"]');
    await p.waitForTimeout(350);
    // 3.82: a Kanki VPN account's guide is the app alone (no AmneziaVPN, no V2Ray app), opened, with its APK
    const vipApps = await p.$$eval('.acc.app .nm b', es => es.map(e => e.textContent.trim()));
    if (vipApps.join() !== 'Kanki VPN') fail(w, 'guide vip: apps ' + JSON.stringify(vipApps));
    if (!(await p.$('.acc.app.open a[href*="/app/arm64-v8a"]'))) fail(w, 'guide: no direct APK download');
    await geometry(p, w + ' guide vip');
    // the آمنزیا و وایرگارد account: AmneziaVPN only (no V2Ray app, no Kanki app), its APK through /dl/
    await p.click('[data-acc="1"]');
    await p.waitForTimeout(350);
    const proApps = await p.$$eval('.acc.app .nm b', es => es.map(e => e.textContent.trim()));
    if (proApps.join() !== 'AmneziaVPN') fail(w, 'guide pro: apps ' + JSON.stringify(proApps));
    if ((await p.$$('.ltr-chip')).length < 1) fail(w, 'guide: English UI terms are not isolated');
    if (!(await p.$('a[href="/dl/amnezia-apk"]')) || (await p.$('a[href*="github.com"]'))) fail(w, 'guide: AmneziaVPN APK through /dl/');
    // every app card's icon is a square badge, never a stretched bar
    for (const pl of ['a', 'i', 'w']) {
      await p.click(`[data-p="${pl}"]`);
      await p.waitForTimeout(300);
      const boxes = await p.$$eval('.acc.app .acc-h > .k-ic', es => es.map(e => { const r = e.getBoundingClientRect(); return [r.width, r.height]; }));
      if (!boxes.length) fail(w, 'guide: no app icons');
      for (const [bw, bh] of boxes) if (bw > 44 || Math.abs(bw - bh) > 1) fail(w, `guide ${pl}: icon box ${bw}×${bh}`);
      const pr = await p.$$eval('.k-row:not(.in)', es => es.filter(e => e.offsetParent).map(e => { const t = e.querySelector('.t b'), bs = e.querySelector('.bs'); return [t.getBoundingClientRect().height, bs.getBoundingClientRect().top >= t.getBoundingClientRect().bottom - 1]; }));
      for (const [h, below] of pr) if (h > 26 || !below) fail(w, 'a stacked row with its title on more than one line or buttons beside it');
    }
    await p.click('[data-p="a"]');
    await p.waitForTimeout(300);
    for (const pl of ['i', 'w']) {
      await p.click(`[data-p="${pl}"]`);
      await p.waitForTimeout(350);
      await geometry(p, `${w} guide ${pl}`);
    }
    await tab(p, 'ord');
    await geometry(p, w + ' orders');
    const otxt = await p.$eval('#app', e => e.innerText);
    if (!/185,000/.test(otxt) || !/14\d\d\/\d\d\/\d\d/.test(otxt)) fail(w, 'orders: amounts or dates not in English digits: ' + otxt.slice(0, 120));

    // the music (kanki-fx.js): the ambient mp3 at 0.30 after a 400 ms fade, its bass as --beat, stops within 150 ms on
    // hide and on Telegram's deactivation, comes back, and is gone after «بستن»; the emblem pauses while hidden
    await tab(p, 'sub');
    // 3.81: muted by default — nothing stored, nothing plays, not even after a tap anywhere; only the speaker starts it
    let st0 = await p.evaluate(() => Object.assign(window.kankiSound.state(), { kept: localStorage.getItem('kk_snd') }));
    await p.mouse.click(5, 300);
    await p.waitForTimeout(500);
    st0 = Object.assign(st0, { after: await p.evaluate(() => window.kankiSound.state()) });
    if (st0.on || st0.live || st0.kept !== null || st0.after.on || st0.after.live || !st0.after.paused) fail(w, 'music is not muted by default: ' + JSON.stringify(st0));
    if (!(await p.$('#snd svg path[d^="M16 9.5"]'))) fail(w, 'the speaker does not show muted at first');
    const tapAt = Date.now();
    await p.click('#snd');
    await p.waitForFunction(() => window.kankiSound.state().live && window.kankiSound.state().ctx === 'running', null, { timeout: 8000 }).catch(() => null);
    if (Date.now() - tapAt > 1500) fail(w, `music started ${Date.now() - tapAt} ms after the tap`);
    let st = await p.evaluate(() => window.kankiSound.state());
    if (!st.live || st.ctx !== 'running' || !/\/assets\/kanki-ambient\.mp3$/.test(st.src) || st.paused) fail(w, 'music did not start from the ambient loop: ' + JSON.stringify(st));
    await p.waitForTimeout(700);
    st = await p.evaluate(() => window.kankiSound.state());
    if (Math.abs(st.gain - 0.30) > 0.03) fail(w, 'music not at 0.30 after the fade-in: ' + st.gain);
    if (!(await p.$('#snd.on svg path[d^="M18.3"]'))) fail(w, 'music pill shows no speaker with waves while playing');
    // the beat moves with the music; the motes are drawn behind the glass
    const beats = [];
    for (let i = 0; i < 10; i++) { beats.push(await p.evaluate(() => +getComputedStyle(document.documentElement).getPropertyValue('--beat'))); await p.waitForTimeout(90); }
    if (beats.some(b => !(b >= 0 && b <= 1)) || Math.max(...beats) - Math.min(...beats) < 0.01) fail(w, '--beat does not follow the music: ' + JSON.stringify(beats));
    if (st.motes < 26 || st.motes > 32 || st.dpr > 1.5 || !st.raf) fail(w, 'motes: ' + JSON.stringify(st));
    const cv = await p.$eval('canvas.kfx-motes', e => { const c = getComputedStyle(e); return c.position + ' ' + c.pointerEvents + ' ' + c.zIndex; }).catch(() => '');
    if (cv !== 'fixed none -1') fail(w, 'motes canvas: ' + cv);
    if (!(await p.$eval('.hdr .logo img', e => e.complete && e.naturalWidth === 256 && getComputedStyle(e).borderRadius === '50%'))) fail(w, 'the static K emblem');
    if (await p.$('video')) fail(w, 'a video is still on the page');
    await p.evaluate(() => window.__setHidden(true));
    await p.waitForTimeout(150);
    st = await p.evaluate(() => window.kankiSound.state());
    if (st.live || !st.paused || st.gain > 0.01 || st.raf) fail(w, 'music, motes or emblem still running when hidden: ' + JSON.stringify(st));
    await p.evaluate(() => window.__setHidden(false));
    await p.waitForTimeout(500);
    st = await p.evaluate(() => window.kankiSound.state());
    if (!st.live || !st.raf) fail(w, 'music, motes or emblem did not come back when shown again: ' + JSON.stringify(st));
    await p.evaluate(() => window.__tgFire('deactivated'));
    await p.waitForTimeout(150);
    st = await p.evaluate(() => window.kankiSound.state());
    if (st.live || !st.paused) fail(w, 'music still playing after Telegram deactivated');
    await p.evaluate(() => window.__tgFire('activated'));
    await p.waitForTimeout(500);
    st = await p.evaluate(() => window.kankiSound.state());
    if (!st.live) fail(w, 'music did not come back after Telegram activated');
    await p.click('#cls');
    st = await p.evaluate(() => window.kankiSound.state());
    const closed = await p.evaluate(() => window.__tg.closed);
    if (st.live || !st.paused || st.ctx !== 'none' || !closed) fail(w, '«بستن» did not stop the music and close: ' + JSON.stringify(st) + ' closed=' + closed);
    // muted stays muted
    await p.click('#snd');
    await p.mouse.click(5, 300);
    await p.waitForTimeout(300);
    st = await p.evaluate(() => window.kankiSound.state());
    if (st.live || st.on) fail(w, 'muted music started: ' + JSON.stringify(st));
    if (st.err) fail(w, 'audio error: ' + st.err);
    // the choice is kept: a new page of the same browser opens muted
    if ((await p.evaluate(() => localStorage.getItem('kk_snd'))) !== '0') fail(w, 'the muted choice is not kept');

    errors.forEach(e => fail(w, e));
    await ctx.close();
    {
      const { p, ctx, errors } = await page(browser, vp);
    // 3.78 (own page: its tap closes the app): the upgrade of the BASIC account: the higher plans with price, credit and payable; a tap posts plan + uid
      {
        const ups = await p.$$eval('[data-upv]', bs => bs.map(b => +b.dataset.upv));
        if (ups.join() !== '2,3') fail(w, 'upgrade buttons on ' + JSON.stringify(ups) + ' (want the PRO and the BASIC account)');
        await p.click('[data-upv="3"]');
        await p.waitForTimeout(350);
        if ((await p.$$('.k-upq')).length !== 2) fail(w, 'upgrade view: not 2 target plans');
        const inv = await p.$eval('.k-upq .k-inv', e => e.innerText).catch(() => '');
        if (!/140,000/.test(inv) || !/-20,000/.test(inv) || !/120,000/.test(inv) || /[۰-۹]/.test(inv)) fail(w, 'upgrade invoice: ' + JSON.stringify(inv));
        if (!/دوره و حجم کامل تازه/.test(await p.$eval('#app', e => e.innerText))) fail(w, 'upgrade view: the fresh-period note is missing');
        await geometry(p, w + ' upgrade');
        const req = p.waitForRequest(r => r.url().endsWith('/tg/api/upgrade'));
        await p.click('[data-upq="5"]');
        const body = JSON.parse((await req).postData() || '{}');
        if (body.uid !== 3 || body.plan !== 5 || Object.keys(body).sort().join() !== 'plan,uid') fail(w, 'upgrade post body ' + JSON.stringify(body));
        await p.waitForTimeout(250);
        if (!/فاکتور ارتقا/.test(await p.$eval('#toast', e => e.textContent))) fail(w, 'upgrade: no confirmation');
        await p.evaluate(() => { window.__tg.closed = false; });
      }

      errors.forEach(e => fail(w + ' upgrade', e));
      await ctx.close();
    }
  }
  // a new customer (no service yet): the shop alone, no tab bar; and the admins' page for someone who is not one
  {
    const { p, ctx, errors } = await page(browser, { width: 360, height: 780 }, { me: Object.assign({}, ME, { accounts: [], orders: [], trial: true, offer: 15, need_name: true }), wait: '.k-plan' });
    if (!(await p.$eval('#nav', e => e.hidden))) fail('new customer', 'a tab bar with a single tab');
    await geometry(p, 'new customer shop');
    await p.click('[data-cat="*custom*"]');
    await p.waitForTimeout(400);
    await geometry(p, 'new customer builder');
    errors.forEach(e => fail('new customer', e));
    await ctx.close();
  }
  // two BASIC accounts: one shared guide / downloads block with the V2Ray clients only (no PRO / VIP apps)
  for (const vp of [{ width: 360, height: 780 }, { width: 430, height: 932 }, { width: 1280, height: 800 }]) {
    const two = Object.assign({}, ME, { accounts: [ME.accounts[2], Object.assign({}, ME.accounts[2], { id: 4, name: 'mahtab2' })] });
    const { p, ctx, errors } = await page(browser, vp, { me: two });
    const w = `two basic ${vp.width}`;
    if ((await p.$$('.k-guide')).length !== 1 || (await p.$$('.k-mini .acc')).length) fail(w, 'two cards: ONE servers link, no folds');
    await tab(p, 'srv');
    if (!/لینک اشتراک یکپارچه/.test(await p.$eval('#app', e => e.innerText))) fail(w, 'the servers link');
    await tab(p, 'app');
    const txt = await p.$eval('#app', e => e.innerText);
    if (!/v2rayNG/.test(txt) || /AmneziaVPN|WireGuard|Kanki VPN/.test(txt)) fail(w, 'BASIC downloads: ' + txt.replace(/\s+/g, ' ').slice(0, 200));
    await geometry(p, w);
    if (SHOTS) await p.screenshot({ path: `${SHOTS}/mini-two-basic-${vp.width}.png`, fullPage: true });
    errors.forEach(e => fail(w, e));
    await ctx.close();
  }
  // reduced motion: no motes, the emblem still (its poster), the beat fixed
  {
    const { p, ctx, errors } = await page(browser, { width: 360, height: 780 }, { rm: true });
    await p.waitForTimeout(400);
    const st = await p.evaluate(() => window.kankiSound.state());
    if (!st.rm || st.motes || st.raf || (await p.$('canvas.kfx-motes'))) fail('reduced motion', JSON.stringify(st));
    errors.forEach(e => fail('reduced motion', e));
    await ctx.close();
  }
  {
    const { p, ctx, errors } = await page(browser, { width: 360, height: 780 }, { q: '?admin=bot', wait: '.empty' });
    if (!(await p.$eval('#nav', e => e.hidden))) fail('admin page', 'the customer tab bar is shown');
    await geometry(p, 'admin page');
    errors.forEach(e => fail('admin page', e));
    await ctx.close();
  }
  // 4.1: a campaign from the occasion to its start, stop and delete; the rules of a discount code; the shop's prices
  for (const vp of [{ width: 360, height: 780 }, { width: 430, height: 932 }]) {
    const w = 'campaigns ' + vp.width, camps = CAMPS();
    const { p, ctx, errors } = await page(browser, vp, { q: '?admin=bot', wait: '[data-at="camp"]', camps });
    p.on('dialog', d => d.accept());
    const shot = async (n) => { if (SHOTS) await p.screenshot({ path: `${SHOTS}/mini-camp-${n}-${vp.width}.png`, fullPage: true }); };
    const last = (m, path) => camps.sent.filter(x => x[0] === m && x[1] === path).pop();
    await p.click('[data-at="camp"]');
    await p.waitForSelector('#cp_new');
    await p.click('#cp_new');
    await p.waitForSelector('.cocc');
    if ((await p.$$('.cocc button')).length !== 7) fail(w, 'the occasions are not listed');
    await geometry(p, w + ' occasions');
    await shot('occasions');
    await p.click('[data-oc="yalda"]');
    await p.waitForSelector('#cp_save');
    await geometry(p, w + ' form');
    await shot('form');
    // a percent off: 25%, only VIP, only new purchases
    await p.fill('[data-cf="pct"]', '25');
    await p.click('[data-cn="applies"][data-cv="new"]');
    await p.click('[data-ct="vip"]');
    if ((await p.inputValue('[data-cf="pct"]')) !== '25') fail(w, 'a field is lost when another choice is tapped');
    await p.click('#cp_save');
    await p.waitForSelector('.ccard.draft');
    const made = (last('POST', '/api/campaigns') || [])[2] || {};
    if (made.pct !== '25' || made.applies !== 'new' || made.tiers !== 'vip' || made.kind !== 'discount' || made.ends !== '1405/10/02 00:00') fail(w, 'what was saved: ' + JSON.stringify(made));
    // a gift to every account
    await p.click('#cp_new');
    await p.click('[data-oc="custom"]');
    await p.click('[data-cn="kind"][data-cv="gift"]');
    await p.fill('[data-cf="title"]', 'قدردانی');
    await p.fill('[data-cf="gb"]', '5');
    if (!/184/.test(await p.$eval('#app', e => e.innerText))) fail(w, 'the gift does not say how many accounts get it');
    await geometry(p, w + ' gift');
    await shot('gift');
    await p.click('#cp_save');
    await p.waitForFunction(() => document.querySelectorAll('.ccard').length === 2);
    await p.click('[data-cg="1"]');
    await p.waitForSelector('.ccard.running');
    if (JSON.stringify((last('PUT', '/api/campaigns/1') || [])[2]) !== '{"act":"start"}') fail(w, 'start was not asked for');
    await geometry(p, w + ' list');
    await shot('list');
    if (await p.$('[data-cd="1"]')) fail(w, 'a running campaign offers a delete button');
    await p.click('[data-cs="1"]');
    await p.waitForSelector('.ccard.stopped');
    await p.click('[data-cd="2"]');
    await p.waitForFunction(() => document.querySelectorAll('.ccard').length === 1);
    // a code with its own rules
    await p.click('[data-at="disc"]');
    await p.waitForSelector('#dc_add');
    await geometry(p, w + ' codes');
    await shot('codes');
    await p.fill('#dc_c', 'ONCE');
    await p.fill('#dc_m', '50000');
    await p.click('#dc_a [data-v="renew"]');
    await p.click('#dc_t [data-v="pro"]');
    await p.click('#dc_add');
    await p.waitForTimeout(300);
    const code = (last('POST', '/api/discounts') || [])[2] || {};
    if (code.per_user !== 1 || code.min_toman !== 50000 || code.applies !== 'renew' || code.tiers !== 'pro') fail(w, 'the code: ' + JSON.stringify(code));
    // the other parts of the bot's settings draw too
    for (const t of ['ov', 'ref', 'pay', 'sales']) { await p.click(`[data-at="${t}"]`); await p.waitForTimeout(250); await geometry(p, w + ' ' + t); }
    errors.forEach(e => fail(w, e));
    await ctx.close();
  }
  {
    // the customer's shop while a campaign runs: its banner, the price before and after (as the panel sent it)
    const shop = JSON.parse(JSON.stringify(SHOP));
    shop.campaigns = [{ title: 'شب یلدا', sign: '🍉', gives: '25% تخفیف', applies: 'new', ends_fa: '1405/10/02 00:00' }];
    shop.plans.forEach(x => { x.deals = { new: { pct: 25, toman: Math.round(x.toman * .75), title: 'شب یلدا', bonus: '' }, renew: { pct: 0, toman: x.toman, title: '', bonus: '' } }; });
    const { p, ctx, errors } = await page(browser, { width: 360, height: 780 }, { shop });
    await tab(p, 'shop');
    const txt = await p.$eval('#app', e => e.innerText);
    if (!/شب یلدا/.test(txt) || !/142,500/.test(txt) || !/190,000/.test(txt)) fail('campaign shop', txt.replace(/\s+/g, ' ').slice(0, 300));
    await geometry(p, 'campaign shop');
    if (SHOTS) await p.screenshot({ path: `${SHOTS}/mini-camp-shop.png`, fullPage: true });
    errors.forEach(e => fail('campaign shop', e));
    await ctx.close();
  }
  await browser.close();
  if (fails.length) {
    console.error('mini app audit: ' + fails.length + ' failure(s)\n' + fails.map(x => ' - ' + x).join('\n'));
    process.exit(1);
  }
  console.log('mini app audit: all checks passed (360, 390, 412, 430, 1280 px; 4 tabs + servers; compact shop (plans ≤ 96 px, first ≤ 260 px); muted by default; shared guide; tier colours; sliders; music, beat, motes and emblem lifecycle; reduced motion; prices)');
})().catch(e => { console.error(e); process.exit(1); });
