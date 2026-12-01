#!/usr/bin/env node
// The mini app's layout and behaviour gate (3.74): headless Chromium at 360, 390 and 430 px, every customer tab
// (services, shop, custom builder, servers, guide, orders) with a recorded API, asserting no script error, no
// horizontal overflow, a one-row header, no clipped button text, the custom plan's bar in view, plan entitlements,
// English digits, the price formula against shop.rs, and the music stopping on hide and on «بستن».
// 3.79: served with the binary's own CSP and media (kanki-fx.js, the logo loop and poster, the ambient mp3): the brand
// «KANKI VPN», one shared guide / downloads block under the services (the union of the owner's tiers: two BASIC
// accounts → the V2Ray clients once), the shop's tiers (3.80: crowns, no balls, no core names) with their colour and chips,
// the music (0.30, 400 ms fades) with its beat and the motes, the emblem pausing when hidden, reduced motion.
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
};
const srv = (name, cc, iran, protocols) => ({ name, cc, iran, protocols });
const ACC = (o) => Object.assign({
  status: 'Active', used_gb: 30.15, limit_gb: 50, expires_ts: NOW + 20 * 86400, days_left: 20, connections: 2,
  link: 'https://sub.kanki.test/sub/x', v2link: 'https://sub.kanki.test/sub/x/v2', code: 'kanki-1-abcdef', hy2: true, upgrade: null, apk: '',
}, o);
const ME = {
  accounts: [
    ACC({ id: 1, name: 'sara', service: 'vip', tier: 'vip', wg: true, awg: true, amz: true, links: 'vless://a', apk: 'https://sub.kanki.test/sub/kanki-1-abcdef/app/arm64-v8a',
      servers: [srv('de1', 'DE', false, ['wireguard', 'amneziawg', 'xray']), srv('nl1', 'NL', true, ['wireguard', 'amneziawg', 'hysteria2']), srv('fi1', 'FI', false, ['xray'])] }),
    ACC({ id: 2, name: 'nima', service: 'pro', tier: 'pro', wg: true, awg: true, amz: true, links: 'vless://p',
      upgrade: { days_left: 20, ratio: 0.4, plans: [{ plan_id: 9, tier: 'vip', tier_name: '👑 VIP', name: 'VIP', gb: 50, days: 30, users: 1, price: 190000, credit: 55000, payable: 135000 }, { plan_id: 12, tier: 'vip', tier_name: '👑 VIP', name: 'VIP', gb: 300, days: 90, users: 3, price: 680000, credit: 55000, payable: 625000 }] },
      servers: [srv('de1', 'DE', false, ['wireguard', 'amneziawg', 'xray'])] }),
    ACC({ id: 3, name: 'mahtab', service: 'basic', tier: 'basic', wg: false, awg: false, amz: false, links: 'vless://b', connections: 1,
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

const fails = [];
const fail = (where, what) => { fails.push(`${where}: ${what}`); };

async function page(browser, vp, opt) {
  opt = opt || {};
  const ctx = await browser.newContext({ viewport: vp, deviceScaleFactor: 1, hasTouch: true, isMobile: true, reducedMotion: opt.rm ? 'reduce' : 'no-preference', userAgent: 'Mozilla/5.0 (Linux; Android 14) AppleWebKit/537.36 Chrome/126 Mobile Safari/537.36' });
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
    if (u.pathname === '/tg/api/admin/whoami') return r.fulfill({ status: 200, contentType: 'application/json', body: '{"admin":false}' });
    if (u.pathname === '/tg/api/shop') return r.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify(SHOP) });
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
      if (b.scrollWidth > b.clientWidth + 2) out.issues.push(`clipped button «${b.textContent.trim().slice(0, 40)}» ${b.scrollWidth}>${b.clientWidth}`);
      const r = b.getBoundingClientRect();
      if (r.right > window.innerWidth + 1 || r.left < -1) out.issues.push(`button out of the screen «${b.textContent.trim().slice(0, 30)}»`);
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
  await p.click(`[data-nav="${t}"]`);
  await p.waitForTimeout(420);
}

(async () => {
  const browser = await chromium.launch({ args: ['--autoplay-policy=no-user-gesture-required'] });
  for (const vp of [{ width: 360, height: 780 }, { width: 390, height: 844 }, { width: 412, height: 915 }, { width: 430, height: 932 }, { width: 1280, height: 800 }]) {
    const w = `${vp.width}x${vp.height}`;
    const { p, ctx, errors } = await page(browser, vp);
    // the tab bar: every customer tab, one row
    const navs = await p.$$eval('[data-nav]', bs => bs.map(b => b.dataset.nav));
    for (const t of ['sub', 'shop', 'srv', 'app', 'ord']) if (!navs.includes(t)) fail(w, 'tab missing: ' + t);
    const navH = await p.$eval('#nav', e => e.getBoundingClientRect().height);
    if (navH > 64) fail(w, 'tab bar wraps: ' + navH);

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
    if (cards.some(x => x.h > 190)) fail(w, 'a card is not compact: ' + JSON.stringify(cards.map(x => x.h)));
    if ((await p.$$('.k-guide[data-tab="app"]')).length !== 1 || (await p.$$('.k-shared')).length) fail(w, 'not ONE shared guide link');
    await p.click('.k-mini .k-det .acc-h');
    await p.waitForTimeout(400);
    if (!(await p.$eval('.k-mini .k-det', e => e.classList.contains('open')))) fail(w, 'card details did not open');
    await geometry(p, w + ' services (open details)');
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
      if (tabs.map(t => t[0]).join() !== 'basic,pro,vip' || tabs.map(t => t[2]).join() !== 'V2Ray,PRO,VIP' || tabs.some(t => t[4])) fail(w, 'shop: tier tabs ' + JSON.stringify(tabs));
      if (tabs.map(t => t[3]).join() !== 'kc kc-basic,kc kc-pro,kc kc-vip') fail(w, 'shop: tab crowns ' + JSON.stringify(tabs.map(t => t[3])));
      if (new Set(tabs.map(t => t[1])).size !== 1) fail(w, 'shop: tier tabs wrap onto two rows');
      if ((await p.$$('.k-plan')).length !== 2) fail(w, 'shop: VIP opens without its 2 thirty-day plan cards');
      const want = { vip: 'Kanki VPN|AmneziaVPN|V2Box|v2rayN', pro: 'AmneziaVPN|V2Box|v2rayN', basic: 'v2rayNG|V2Box|v2rayN' };
      for (const t of ['pro', 'basic', 'vip']) {
        await p.click(`[data-svc="${t}"]`);
        await p.waitForTimeout(350);
        if ((await p.$$('.k-plan')).length !== 2) fail(w, `shop ${t}: not 2 thirty-day plan cards`);
        const chips = await p.$$eval('.k-tier .k-chips', es => es.map(e => Array.from(e.children).map(c => c.textContent).join('|')));
        if (chips.length !== 2 || chips[1] !== want[t] || !/^اندروید\|آیفون\|ویندوز/.test(chips[0])) fail(w, `shop ${t}: chips ${JSON.stringify(chips)}`);
        const txt = await p.$eval('#app', e => e.innerText);
        for (const bad of ['Xray', 'Hysteria2', 'KankiMix', 'KANKI MIX', 'AWG', 'DNS', '🔵', '🟣', '🟡', 'Basic']) if (txt.includes(bad)) fail(w, `shop ${t}: «${bad}»`);
        const tc = await p.evaluate(() => getComputedStyle(document.documentElement).getPropertyValue('--tc').trim());
        const col = { basic: '#CBD5E1', pro: '#F97316', vip: '#F5B73B' }[t];
        if (tc.toUpperCase() !== col) fail(w, `shop ${t}: page colour ${tc}`);
        if (SHOTS && vp.width === 360) await p.screenshot({ path: `${SHOTS}/mini-shop-${t}.png` });
        await geometry(p, `${w} shop ${t}`);
      }
    }
    // 30 روزه ⇄ پلن دلخواه: the next painted frame already holds the new view, fully opaque (never a blank page)
    for (const k of ['*custom*', '1', '*custom*', '1']) {
      const blank = await p.evaluate((k) => new Promise((ok) => {
        document.querySelector(`[data-cat="${k}"]`).click();
        requestAnimationFrame(() => {
          const a = document.getElementById('app'), r = a.getBoundingClientRect();
          const kids = Array.from(a.children);
          const faded = kids.some(e => +getComputedStyle(e).opacity < 0.99);
          ok(r.height < 300 || !kids.length || faded || !document.querySelector(k === '1' ? '.k-plan' : '#gr') ? `height ${r.height}, faded ${faded}` : '');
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
    const first = await p.$eval('.acc.app', e => e.innerText);
    if (!/Kanki VPN/.test(first) || !/پیشنهادی/.test(first)) fail(w, 'guide: the Kanki app is not first and recommended');
    if (!(await p.$('.acc.app.open a[href*="/app/arm64-v8a"]'))) fail(w, 'guide: no direct APK download');
    if ((await p.$$('.ltr-chip')).length < 1) fail(w, 'guide: English UI terms are not isolated');
    if (!(await p.$('a[href="/dl/amnezia-apk"]')) || (await p.$('a[href*="github.com"]'))) fail(w, 'guide: AmneziaVPN APK through /dl/');
    await geometry(p, w + ' guide vip');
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
    const tapAt = Date.now();
    await p.mouse.click(5, 300);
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
    if ((await p.$$('.k-guide')).length !== 1 || (await p.$$('.k-mini .acc.open')).length) fail(w, 'two cards: ONE guide link, details folded');
    await p.click('.k-guide');
    await p.waitForTimeout(400);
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
  await browser.close();
  if (fails.length) {
    console.error('mini app audit: ' + fails.length + ' failure(s)\n' + fails.map(x => ' - ' + x).join('\n'));
    process.exit(1);
  }
  console.log('mini app audit: all checks passed (360, 390, 412, 430, 1280 px; 6 tabs; shared guide; tier colours; sliders; music, beat, motes and emblem lifecycle; reduced motion; prices)');
})().catch(e => { console.error(e); process.exit(1); });
