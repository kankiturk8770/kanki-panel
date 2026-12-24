#!/usr/bin/env node
// The mini app's layout and behaviour gate: headless Chromium at phone widths and on a desktop, every view with a recorded
// API, asserting no script error, no horizontal overflow, a one-row header, no clipped button, English digits, the slider's
// price against shop.rs, only what an account's tier gives, and what each button asks of the panel. Served with the
// binary's own CSP.
// Usage: node scripts/miniapp-audit.js   (exit 1 on any failure; SHOTS=<dir> keeps a picture of each view)
'use strict';
const fs = require('fs');
const path = require('path');
const { chromium } = require('playwright');

const ROOT = path.join(__dirname, '..');
const read = (p) => fs.readFileSync(path.join(ROOT, p), 'utf8');
// the page as the program puts it together (src/bot/miniapp.rs)
const HTML = read('assets/bot/miniapp.html').replace('{{CSS}}', () => read('assets/bot/miniapp.css')).replace('{{JS}}', () => read('assets/bot/miniapp.js'));
const CSP = (read('src/bot/miniapp.rs').match(/pub const MINIAPP_CSP: &str = "([^"]+)";/) || [])[1];
if (!CSP) throw new Error('MINIAPP_CSP not found in src/bot/miniapp.rs');
const FILES = {
  '/assets/kanki-logo.webp': ['image/webp', fs.readFileSync(path.join(ROOT, 'assets/sub/kanki-logo.webp'))],
  '/assets/vazirmatn.woff': ['font/woff', fs.readFileSync(path.join(ROOT, 'assets/fonts/vazirmatn.woff'))],
};
const SHOTS = process.env.SHOTS || '';
const NOW = Math.floor(Date.now() / 1000);

// ---- what the panel answers (`shop` and `me` of src/bot/miniapp.rs)
// the curated plans of shop.rs: [tier, gb, days, users, toman, badge]
const CURATED = [
  ['basic', 30, 30, 1, 90000, ''], ['basic', 60, 30, 2, 140000, '🔥 پرفروش'], ['basic', 120, 60, 2, 250000, ''], ['basic', 200, 90, 3, 370000, '⭐ به‌صرفه‌ترین'],
  ['pro', 40, 30, 1, 140000, ''], ['pro', 80, 30, 2, 200000, '🔥 پرفروش'], ['pro', 160, 60, 2, 360000, ''], ['pro', 250, 90, 3, 520000, '⭐ به‌صرفه‌ترین'],
  ['vip', 50, 30, 1, 190000, ''], ['vip', 100, 30, 2, 270000, '🔥 پرفروش'], ['vip', 200, 60, 2, 470000, ''], ['vip', 300, 90, 3, 680000, '⭐ به‌صرفه‌ترین'],
];
const svc = (base, factor, user, month) => ({ base, factor, user, month, mult: 1 });
const SHOP = {
  sales: true,
  plans: CURATED.map(([service, gb, days, conns, toman, badge], i) => ({ id: i + 1, service, gb, days, conns, toman, badge, old_toman: 0 })),
  custom: {
    on: true, tiers: [[20, 1500], [50, 1000], [100, 1200], [0, 800]], services: { basic: svc(25000, 0.9, 20000, 30000), pro: svc(37000, 0.9, 20000, 30000), vip: svc(50000, 1, 25000, 35000) },
    margin: 20, round: 5000, min_month: 0.65, long_month: 0.85, floor_pct: 15, gb: [10, 300], days: [15, 180, 15], users: 4, floors: CURATED.map((p) => p.slice(0, 5)),
  },
  live: { total: 5, online: 5 },
  locs: { basic: [{ flag: '🇩🇪', fa: 'آلمان' }, { flag: '🇳🇱', fa: 'هلند' }], pro: [{ flag: '🇩🇪', fa: 'آلمان' }], vip: [{ flag: '🇩🇪', fa: 'آلمان' }, { flag: '🇸🇪', fa: 'سوئد' }] },
};
const srv = (name, cc, iran, protocols) => ({ name, cc, iran, protocols });
const up = (plan_id, tier, gb, price, credit) => ({ plan_id, tier, name: tier, gb, days: 30, users: 1, price, credit, payable: price - credit });
const ACC = (o) => Object.assign({
  status: 'Active', trial: false, used_gb: 30.15, limit_gb: 50, start_ts: NOW - 40 * 86400, expires_ts: NOW + 20 * 86400, days_left: 20, connections: 2,
  v2link: '', code: '', wg: false, awg: false, amz: false, page: 'https://sub.kanki.test/sub/h/s1', app: ['', ''], upgrade: null,
}, o);
const VIP = ACC({ id: 1, name: 'sara', tier: 'vip', code: 'kanki-1-abcdef', app: ['https://sub.kanki.test/sub/x/app/arm64-v8a', '/sub/x/app/windows'],
  servers: [srv('de1', 'DE', false, ['wireguard', 'amneziawg', 'xray']), srv('nl1', 'NL', true, ['xray'])] });
const PRO = ACC({ id: 2, name: 'nima', tier: 'pro', wg: true, awg: true, amz: true, page: 'https://sub.kanki.test/sub/h/n2', upgrade: { days_left: 20, plans: [up(9, 'vip', 50, 190000, 55000)] },
  servers: [srv('de1', 'DE', false, ['wireguard', 'amneziawg']), srv('de1', 'DE', true, ['amneziawg']), srv('tr1', 'TR', true, ['amneziawg'])] });
const BASIC = ACC({ id: 3, name: 'mahtab', tier: 'basic', v2link: 'https://sub.kanki.test/sub/h/m3', page: 'https://sub.kanki.test/sub/h/m3', connections: 1,
  upgrade: { days_left: 12, plans: [up(5, 'pro', 40, 140000, 20000), up(9, 'vip', 50, 190000, 20000)] }, servers: [srv('de1', 'DE', false, ['xray', 'hysteria2'])] });
const ME = {
  accounts: [VIP, PRO, BASIC],
  orders: [
    { id: 14, plan: 'ارتقا به VIP · nima', amount: '135000', status: 'pending', created: NOW - 600, kind: 'upgrade' },
    { id: 12, plan: 'VIP · 50 گیگ · 30 روزه · 1 کاربر', amount: '185000', status: 'done', created: NOW - 86400, kind: 'new' },
  ],
  need_name: false, name_hint: '', trial: false, offer: 0, in_review: false, brand: 'کانکی', android_app: true, app_link: '', support: '@kanki_support',
  lessons: [{ id: 1, title: 'اتصال روی اندروید', for: ['v:a', 'z:a'] }, { id: 2, title: 'کد ورود', for: ['k:a', 'k:w'] }, { id: 3, title: 'کد ورود 2', for: ['k:w'] }],
};
// the prices shop.rs pins in its tests: [tier, gb, days, users, toman], by the formula alone and with the listed plans under it
const PINNED = [
  [['basic', 10, 15, 1, 40000], ['vip', 120, 90, 3, 470000], ['pro', 75, 45, 2, 195000], ['basic', 255, 105, 4, 610000], ['pro', 300, 180, 4, 905000]],
  [['vip', 50, 30, 1, 190000], ['basic', 30, 30, 1, 90000], ['pro', 80, 30, 2, 200000], ['pro', 75, 30, 2, 200000], ['vip', 55, 30, 1, 235000]],
];

const TELEGRAM = `(() => {
  window.__tg = { closed: false, opened: [], files: [] };
  window.Telegram = { WebApp: {
    initData: 'query_id=audit&hash=0', platform: 'android', version: '8.0', ready() {}, expand() {}, close() { window.__tg.closed = true; },
    setHeaderColor() {}, setBackgroundColor() {}, openLink(u) { window.__tg.opened.push(u); }, downloadFile(f) { window.__tg.files.push(f); },
    isVersionAtLeast(v) { return parseFloat(v) <= 8; }, HapticFeedback: { impactOccurred() {}, notificationOccurred() {} },
  } };
})();`;

const fails = [];
const check = (ok, where, what) => { if (!ok) fails.push(`${where}: ${typeof what === 'string' ? what : JSON.stringify(what)}`); };
const same = (got, want, where) => check(JSON.stringify(got) === JSON.stringify(want), where, `got ${JSON.stringify(got)}, want ${JSON.stringify(want)}`);
const bare = (t) => t.replace(/[⁦-⁩‎‏]/g, '').replace(/\s+/g, ' ').trim();

// the page of one customer: { p, asked } (`asked` = every POST: [path, body]); o = { me, shop, q, refuse, wait, bare: no Telegram }
async function open(browser, vp, o, run) {
  const ctx = await browser.newContext({ viewport: vp, deviceScaleFactor: 1, hasTouch: true, isMobile: vp.width < 600, userAgent: 'Mozilla/5.0 (Linux; Android 14) AppleWebKit/537.36 Chrome/126 Mobile Safari/537.36' });
  await ctx.grantPermissions(['clipboard-read', 'clipboard-write'], { origin: 'https://kanki.test' });
  if (!o.bare) await ctx.addInitScript(TELEGRAM);
  const p = await ctx.newPage(), where = `${o.name} ${vp.width}`, asked = [];
  p.on('pageerror', (e) => check(false, where, 'script error: ' + e.message));
  p.on('console', (m) => { if (m.type() === 'error' && !/Failed to load resource/.test(m.text())) check(false, where, 'console: ' + m.text()); });
  await p.route('**/*', (r) => {
    const rq = r.request(), u = new URL(rq.url()), h = rq.headers(), json = (status, body) => r.fulfill({ status, contentType: 'application/json', body: JSON.stringify(body) });
    if (u.hostname === 'telegram.org') return r.fulfill({ status: 200, contentType: 'text/javascript', body: '' });
    if (u.pathname === '/tg/') return r.fulfill({ status: 200, headers: { 'content-type': 'text/html; charset=utf-8', 'content-security-policy': CSP }, body: HTML });
    if (FILES[u.pathname]) return r.fulfill({ status: 200, contentType: FILES[u.pathname][0], body: FILES[u.pathname][1] });
    if (!h['x-tg-init']) return json(401, { error: 'open this page from the bot' });
    if (u.pathname === '/tg/api/me') return json(200, o.me || ME);
    if (u.pathname === '/tg/api/shop') return json(200, o.shop || SHOP);
    if (rq.method() !== 'POST' || !/^[0-9a-f]{36}$/.test(h['x-tg-nonce'] || '')) return json(400, { error: 'nonce' });
    asked.push([u.pathname, JSON.parse(rq.postData())]);
    if (o.refuse) return json(409, { error: o.refuse });
    return json(200, u.pathname === '/tg/api/file' ? { url: 'https://kanki.test/tg/api/file?t=x' } : { ok: true });
  });
  await p.goto('https://kanki.test/tg/' + (o.q || '') + (o.bare ? '' : '#tgWebAppData=x'));
  await p.waitForSelector(o.wait || '.svc', { timeout: 15000 }).catch(() => check(false, where, 'the page did not open'));
  await p.evaluate(() => document.fonts.ready);
  await run(p, where, asked);
  await ctx.close();
}
const see = async (p, where, view) => {
  await p.waitForTimeout(350); // (the pills settle)
  await layout(p, `${where} ${view}`);
  if (SHOTS) await p.screenshot({ path: `${SHOTS}/mini-${where.replace(/ /g, '-')}-${view}.png`, fullPage: true });
};
const tap = async (p, what, v) => { await p.click(`[data-tap="${what}"]${v == null ? '' : `[data-v="${v}"]`}`); };
const text = async (p) => bare(await p.$eval('#app', (e) => e.innerText));
const toast = async (p, re, where) => { await p.waitForTimeout(200); const t = await p.$eval('#toast', (e) => e.textContent); check(re.test(t), where, `toast «${t}»`); };

// what every view must keep to
async function layout(p, where) {
  // (the width asked for: a page that is too wide makes a phone's own window wider)
  const issues = await p.evaluate((wide) => {
    const out = [], shown = (e) => e.offsetParent || getComputedStyle(e).position === 'fixed', box = (e) => e.getBoundingClientRect();
    if (document.documentElement.scrollWidth > wide || innerWidth > wide) out.push(`overflow ${Math.max(document.documentElement.scrollWidth, innerWidth)} > ${wide}`);
    const head = box(document.querySelector('header'));
    if (head.height !== 52) out.push(`header ${head.height}px`);
    const parts = [...document.querySelector('header').children].map(box).sort((a, b) => a.left - b.left);
    parts.forEach((r, i) => { if (r.top < head.top || r.bottom > head.bottom || (i && r.left < parts[i - 1].right - 1)) out.push('header parts overlap'); });
    for (const b of document.querySelectorAll('button, a.btn')) {
      if (!shown(b)) continue;
      const r = box(b), name = b.textContent.trim().slice(0, 30);
      if (r.left < -1 || r.right > wide + 1) out.push(`off the screen: «${name}»`);
      for (const s of b.querySelectorAll('b.cut, small.cut')) if (s.scrollWidth > s.clientWidth + 1) out.push(`clipped: «${s.textContent}»`);
      if (r.height < 32) out.push(`too small to tap: «${name}» ${r.height}px`);
      for (const s of b.querySelectorAll('span.cut')) if (s.scrollWidth > s.clientWidth + 1) out.push(`clipped: «${name}»`);
      const ic = b.querySelector('svg'), sp = b.querySelector('span.cut');
      if (ic && shown(ic) && sp && !b.closest('.fold, .go')) { const a = box(ic), c = box(sp); if (Math.abs(a.top + a.bottom - c.top - c.bottom) > 6) out.push(`icon off its line: «${name}»`); }
    }
    for (const s of document.querySelectorAll('.seg:not([hidden])')) {
      const on = s.querySelector('.on'), pill = s.querySelector('i');
      if (!on || Math.abs(box(on).left - box(pill).left) > 3 || Math.abs(box(on).right - box(pill).right) > 3) out.push(`the pill is off «${on ? on.textContent : ''}»`);
    }
    const t = document.body.innerText;
    if (/[۰-۹]/.test(t)) out.push('Persian digits: ' + t.match(/.{0,12}[۰-۹].{0,12}/)[0]);
    if (/undefined|NaN|\[object/.test(t)) out.push('a broken value: ' + t.match(/.{0,20}(undefined|NaN|\[object).{0,20}/)[0]);
    if (/kanki-\d/.test(t)) out.push('the activation code is written on the page');
    if (document.querySelector('audio, video, canvas')) out.push('something plays');
    return out;
  }, p.viewportSize().width);
  issues.forEach((x) => check(false, where, x));
}

async function services(p, where, asked) {
  same(await p.$$eval('#nav button', (b) => b.map((x) => x.dataset.v)), ['mine', 'shop', 'orders', 'guide'], where + ' tabs');
  await see(p, where, 'services');
  const cards = await p.$$eval('.svc', (es) => es.map((e) => [e.querySelector('.name').textContent, [...e.querySelectorAll('.btn')].map((b) => b.textContent.trim()).join('|'), e.getBoundingClientRect().height <= 190,
    new Set([...e.querySelectorAll('.btn')].map((b) => Math.round(b.getBoundingClientRect().top))).size]));
  same(cards, [['sara', 'کپی کد|دانلود اپ|تمدید', true, 1], ['nima', 'بکاپ Amnezia|کانفیگ‌ها|تمدید|ارتقا', true, 1], ['mahtab', 'کپی لینک|ارسال به چت|تمدید|ارتقا', true, 1]], where + ' cards');
  // the two bars: the volume left, and the days left of the whole 60-day period
  const bars = await p.$$eval('.svc:first-child .meter', (es) => es.map((e) => [e.innerText.replace(/\s+/g, ' ').trim(), Number(e.querySelector('.bar').getAttribute('aria-valuenow')), e.classList.contains('low'), Math.round(100 * e.querySelector('.bar span').getBoundingClientRect().width / e.querySelector('.bar').clientWidth)]));
  same(bars, [['حجم باقی‌مانده 19.85 از 50 گیگ', 40, false, 40], ['زمان باقی‌مانده 20 از 60 روز', 33, false, 33]], where + ' bars');
  await tap(p, 'copy', VIP.code);
  await toast(p, /کپی شد/, where);
  same(await p.evaluate(() => navigator.clipboard.readText()), VIP.code, where + ' the copied code');
  await tap(p, 'send', '3|cfg:v');
  await toast(p, /ارسال شد/, where);
  await tap(p, 'backup', '2');
  await p.waitForTimeout(200);
  same(asked, [['/tg/api/send', { uid: 3, what: 'cfg:v' }], ['/tg/api/file', { uid: 2, p: 'a' }]], where + ' asked');
  same(await p.evaluate(() => window.__tg.files), [{ url: 'https://kanki.test/tg/api/file?t=x', file_name: 'nima.backup' }], where + ' the backup');
  await p.click('.svc a.btn');
  same(await p.evaluate(() => window.__tg.opened), [VIP.app[0]], where + ' the app');
}

// the servers of each account: the tier's own things only, and one file a country
async function servers(p, where, asked) {
  await tap(p, 'go', 'servers');
  await see(p, where, 'servers-vip');
  check(/کد فعال‌سازی/.test(await text(p)) && !/WireGuard|Amnezia|V2Ray/.test(await text(p)), where, 'servers of a VIP: ' + await text(p));
  await tap(p, 'account', '1');
  await see(p, where, 'servers-pro');
  same(await p.$$eval('[data-tap="send"]', (b) => b.map((x) => x.dataset.v)), ['2|amz:a', '2|cfg:w:DE', '2|cfg:a:DE', '2|cfg:a:TR'], where + ' files');
  check(/آلمان مستقیم و تونل/.test(await text(p)) && /ترکیه از مسیر داخلی/.test(await text(p)), where, 'countries: ' + await text(p));
  asked.length = 0;
  await tap(p, 'send', '2|cfg:a:TR');
  await p.waitForTimeout(150);
  same(asked, [['/tg/api/send', { uid: 2, what: 'cfg:a:TR' }]], where + ' a file');
  await tap(p, 'account', '2');
  await see(p, where, 'servers-basic');
  check(/لینک اشتراک/.test(await text(p)) && !/WireGuard|Amnezia/.test(await text(p)), where, 'servers of a V2Ray account');
}

// the three services on every device, the customer's own one open: with its link, file or code, its tutorial and the rest in the chat
async function guide(p, where, asked) {
  await tap(p, 'go', 'guide');
  const CHAT = 'آموزش متنی در چت', FILM = 'آموزش ویدیویی';
  for (const [i, os, at, buttons] of [
    [2, 'a', 2, ['دانلود v2rayNG', 'کپی لینک اشتراک', FILM, CHAT]], [2, 'i', 2, ['App Store', 'کپی لینک اشتراک', CHAT]], [2, 'w', 2, ['دانلود Hiddify', 'v2rayN', 'کپی لینک اشتراک', CHAT]],
    [1, 'a', 1, ['Google Play', 'فایل APK', 'دانلود بکاپ', 'بکاپ به چت', FILM, CHAT]], [1, 'i', 1, ['App Store', 'دانلود بکاپ', 'بکاپ به چت', CHAT]],
    [0, 'a', 0, ['دانلود برنامه', 'کپی کد فعال‌سازی', FILM, CHAT]], [0, 'w', 0, ['دانلود برنامه', 'کپی کد فعال‌سازی', 'کد ورود', 'کد ورود 2', CHAT]], [0, 'i', 0, []]]) {
    await tap(p, 'account', String(i));
    await tap(p, 'os', os);
    await see(p, where, `guide-${ME.accounts[i].tier}-${os}`);
    same(await p.$$eval('.fold b', (es) => es.map((e) => e.textContent).join()), 'Kanki VPN,AmneziaVPN,V2Ray', `${where} guide ${i} ${os}`);
    same(await p.$$eval('.fold', (es) => es.map((e) => [e.classList.contains('open'), Boolean(e.querySelector('.best'))])), [0, 1, 2].map((n) => [n === at, n === at]), `${where} the open card ${i} ${os}`);
    same(await p.$$eval('.fold.open .btn', (es) => es.map((e) => e.textContent)), buttons, `${where} buttons ${i} ${os}`);
    // another service is offered, never with a link, file or code of this account
    check(await p.$$eval('.fold:not(.open)', (es) => es.every((e) => !e.querySelector('[data-tap="copy"], [data-tap="backup"], [data-tap="send"]'))), where, 'a card carries what its account has not');
    check(!(await p.$('a[href*="github.com"]')), where, 'a download that leaves for GitHub');
    check(await p.$$eval('.fold', (es) => es.every((e, n) => e.querySelectorAll('li').length === 3 || n === 0)) && (os !== 'i' || /اندروید و ویندوز/.test(await text(p))), where, 'a card without its steps');
  }
  // one part open at a time
  await tap(p, 'account', '2');
  await tap(p, 'os', 'a');
  await p.locator('.fold > button').nth(1).click();
  same(await p.$$eval('.fold', (es) => es.map((e) => e.classList.contains('open'))), [false, true, false], where + ' folds');
  asked.length = 0;
  await p.waitForTimeout(350);
  await p.click('.fold.open [data-tap="lesson"]');
  await toast(p, /ارسال شد/, where);
  await p.click('.fold.open [data-v="ed:a"]');
  await p.waitForTimeout(150);
  same(asked, [['/tg/api/send', { what: 'gd:1' }], ['/tg/api/send', { what: 'ed:a' }]], where + ' the tutorials asked for');
  await p.click('.fold.open [data-tap="want"]');
  same(await p.$eval('[data-tap="tier"].on', (e) => e.dataset.v), 'pro', where + ' the shop of that service');
}

async function shop(p, where, asked) {
  await tap(p, 'go', 'shop');
  for (const [tier, color, title, flags] of [['pro', '#F97316', 'Amnezia و WireGuard · حرفه‌ای🇩🇪', 1], ['basic', '#CBD5E1', 'اشتراک V2Ray · به‌صرفه🇩🇪🇳🇱', 2], ['vip', '#F5B73B', 'اپلیکیشن Kanki VPN · اختصاصی🇩🇪🇸🇪', 2]]) {
    await tap(p, 'tier', tier);
    await see(p, where, `shop-${tier}`);
    const s = await p.evaluate(() => ({ color: getComputedStyle(document.documentElement).getPropertyValue('--tc').trim(), title: document.querySelector('.strip b').textContent, first: document.querySelector('.plan').getBoundingClientRect().top + scrollY,
      rows: [...document.querySelectorAll('.plan')].map((e) => [e.querySelector('.t').innerText, e.querySelector('strong').textContent, e.getBoundingClientRect().height <= 96]) }));
    same([s.color, bare(s.title), s.first <= 260], [color, title, true], `${where} shop ${tier} ${flags} ${s.first}`);
    const want = CURATED.filter((x) => x[0] === tier).map(([, gb, days, users, toman, badge]) => [`${gb} گیگ${badge && ' ' + badge.split(' ')[1]} ${days} روزه · ${users} کاربر`, `${toman.toLocaleString('en-US')} ت`, true]);
    same(s.rows.map((r) => [bare(r[0]), r[1], r[2]]), want, `${where} plans of ${tier}`);
  }
  // the custom plan: every slider from end to end, the price moves under the finger, the bar stays in view
  await tap(p, 'kind', 'custom');
  await see(p, where, 'custom');
  // 50 GB, 30 days, 1 user is on the list: the same price here; any other size says that it is the custom plans' own
  same(await p.evaluate(() => [document.getElementById('price').textContent, document.getElementById('rate').textContent]), ['190,000', 'هم‌قیمت پلن آماده'], where + ' a listed size');
  for (const k of ['gb', 'days', 'users']) {
    const e = await p.$(`[data-range="${k}"]`);
    await e.evaluate((x) => x.scrollIntoView({ block: 'center' }));
    const b = await e.boundingBox(), ends = [];
    for (const x of [b.x + 3, b.x + b.width - 3]) { await p.mouse.click(x, b.y + b.height / 2); ends.push([await e.evaluate((z) => z.value), await p.$eval('#price', (z) => z.textContent)]); }
    same([ends[0][0], ends[1][0], ends[0][1] !== ends[1][1]], [await e.getAttribute('min'), await e.getAttribute('max'), true], `${where} slider ${k}`);
    same(await e.evaluate((x) => x.style.getPropertyValue('--f')), '100%', `${where} fill of ${k}`);
  }
  await p.evaluate(() => scrollTo(0, 1e6));
  await p.waitForTimeout(120);
  check(await p.evaluate(() => { const f = document.querySelector('.foot').getBoundingClientRect(), last = [...document.querySelectorAll('.sl')].pop().getBoundingClientRect(); return f.bottom <= innerHeight + 1 && last.bottom < f.top; }), where, 'the last slider is under the price bar');
  const off = await p.evaluate(([plain, floors]) => { const out = [], P = Object.assign({}, window.__P, { floors: [] });
    for (const [t, g, d, u, want] of plain) { const v = window.kankiPrice(t, g, d, u, P); if (v !== want) out.push([t, g, d, u, v, want]); }
    for (const [t, g, d, u, want] of floors) { const v = window.kankiPrice(t, g, d, u); if (v !== want) out.push([t, g, d, u, v, want]); }
    return out; }, PINNED).catch((e) => [String(e)]);
  same(off, [], where + ' prices against shop.rs');
  same(await p.$eval('#rate', (e) => e.textContent), 'تعرفه‌ی پلن دلخواه', where + ' the rate of a custom size');
  asked.length = 0;
  await tap(p, 'build');
  await toast(p, /صفحه‌ی پرداخت/, where);
  same(asked, [['/tg/api/buy', { svc: 'vip', gb: 300, days: 180, users: 4 }]], where + ' the custom plan asked for');
}

async function rest(p, where, asked) {
  await tap(p, 'go', 'orders');
  await see(p, where, 'orders');
  check(/ارتقا · 135,000 تومان · 14\d\d\/\d\d\/\d\d · #14 .*در انتظار تأیید/.test(await text(p)), where, 'orders: ' + await text(p));
  // a renewal is offered its own tier only, the upgrade the higher ones
  await tap(p, 'go', 'mine');
  await tap(p, 'renew', '3');
  await see(p, where, 'renewal');
  check(/تمدید mahtab/.test(await text(p)) && !(await p.$('[data-tap="tier"]')) && (await p.$$('.plan')).length === 4, where, 'a renewal: ' + await text(p));
  asked.length = 0;
  await tap(p, 'plan', '1');
  await p.waitForTimeout(150);
  await tap(p, 'go', 'mine');
  await tap(p, 'upgrade', '3');
  await see(p, where, 'upgrade');
  check(/قیمت پلن 140,000 تومان اعتبار اشتراک فعلی -20,000 مبلغ قابل پرداخت 120,000 تومان/.test(await text(p)), where, 'the upgrade: ' + await text(p));
  await tap(p, 'upgradeTo', '5');
  await toast(p, /فاکتور ارتقا/, where);
  same(asked, [['/tg/api/buy', { pid: 1, renew: 3 }], ['/tg/api/upgrade', { uid: 3, plan: 5 }]], where + ' asked');
  await tap(p, 'close');
  check(await p.evaluate(() => window.__tg.closed), where, '«بستن» does not close');
}

(async () => {
  const browser = await chromium.launch({ args: ['--no-sandbox', '--disable-gpu'] });
  const phone = { width: 360, height: 780 };
  const sizes = [phone, { width: 412, height: 915 }, { width: 430, height: 932 }, { width: 1280, height: 800 }];
  for (const vp of sizes) {
    await open(browser, vp, { name: 'customer' }, async (p, where, asked) => {
      await p.evaluate((P) => { window.__P = P; }, SHOP.custom);
      await services(p, where, asked);
      await servers(p, where, asked);
      await guide(p, where, asked);
      await shop(p, where, asked);
      await rest(p, where, asked);
    });
  }
  const fresh = Object.assign({}, ME, { accounts: [], orders: [], trial: true, offer: 15, need_name: true, name_hint: 'sara' });
  await open(browser, phone, { name: 'newcomer', me: fresh, wait: '.plan' }, async (p, where, asked) => {
    same(await p.$$eval('#nav button', (b) => b.map((x) => x.dataset.v)), ['shop', 'guide'], where + ' tabs');
    await see(p, where, 'shop');
    // the first-purchase offer: the price before and after, as the panel counts it
    check(/15% تخفیف خرید اول/.test(await text(p)) && /50 گیگ 30 روزه · 1 کاربر · 15% 190,000 161,500 ت/.test(await text(p)), where, 'the offer: ' + await text(p));
    await p.fill('#name', 'mahtab');
    await tap(p, 'plan', '9');
    await p.waitForTimeout(150);
    await p.fill('#name', '');
    await tap(p, 'trial');
    await toast(p, /تست رایگان در چت/, where);
    same(asked, [['/tg/api/buy', { pid: 9, name: 'mahtab' }], ['/tg/api/trial', { name: '' }]], where + ' asked');
  });
  // a receipt is looked at: said on the page, and the panel's refusal in words
  await open(browser, phone, { name: 'review', q: '?buy=1&shop=basic&tab=custom', me: Object.assign({}, ME, { in_review: true }), refuse: 'receipt in review', wait: '.foot' }, async (p, where) => {
    await see(p, where, 'shop');
    check(/رسید شما در حال بررسی است/.test(await text(p)) && await p.$eval('[data-tap="tier"].on', (e) => e.dataset.v) === 'basic', where, await text(p));
    await tap(p, 'build');
    await toast(p, /در حال بررسی است/, where);
    check(!(await p.evaluate(() => window.__tg.closed)) && !(await p.$('[data-tap="build"]:disabled')), where, 'a refused purchase leaves the page usable');
  });
  // ended, full and unlimited accounts, a name with HTML in it, a trial that renews with any tier
  const odd = [ACC({ id: 7, name: '<b>x</b>', tier: 'basic', status: 'Expired', days_left: 0, trial: true, v2link: 'https://x/sub/h/1', servers: [] }), ACC({ id: 8, name: 'full', tier: 'pro', status: 'Limited', used_gb: 50, servers: [] }), ACC({ id: 9, name: 'free', tier: 'vip', limit_gb: 0, days_left: -1, expires_ts: 0, code: 'kanki-9-x', servers: [] })];
  await open(browser, phone, { name: 'odd', me: Object.assign({}, ME, { accounts: odd }) }, async (p, where) => {
    await see(p, where, 'services');
    const t = await text(p);
    check(/<b>x<\/b> .*زمان تمام شده/.test(t) && /حجم تمام شده/.test(t) && /حجم باقی‌مانده نامحدود زمان باقی‌مانده نامحدود/.test(t) && !(await p.$('.name b')), where, t);
    await tap(p, 'go', 'servers');
    await tap(p, 'account', '1');
    await see(p, where, 'no-servers');
    check(/هنوز سروری/.test(await text(p)), where, await text(p));
    await tap(p, 'go', 'mine');
    await tap(p, 'renew', '7');
    check((await p.$$('[data-tap="tier"]')).length === 3, where, 'a trial renews with any tier');
  });
  await open(browser, phone, { name: 'closed', me: Object.assign({}, ME, { accounts: [], orders: [] }), shop: Object.assign({}, SHOP, { sales: false }), wait: '.empty' }, async (p, where) => { await see(p, where, 'page'); });
  await open(browser, phone, { name: 'outside', bare: true, wait: '.empty' }, async (p, where) => {
    check(/فقط از داخل ربات/.test(await text(p)), where, await text(p));
    await layout(p, where);
  });
  await browser.close();
  if (fails.length) {
    console.error(`mini app audit: ${fails.length} failure(s)\n` + fails.map((x) => ' - ' + x).join('\n'));
    process.exit(1);
  }
  console.log('mini app audit: every view, button and price is right (360, 412, 430 and 1280 px)');
})().catch((e) => { console.error([...fails, e.stack].join('\n')); process.exit(1); });
