// The mini app, for customers: their services, the shop, their orders and the guide. The page only shows what the panel sends
// (`/tg/api/me`, `/tg/api/shop`) and asks for one thing at a time; a purchase, a file or a trial then goes on in the chat.
//
// One state (`S`), one function a view that returns its HTML, one `render()`. Every button carries `data-tap="what"` and
// `data-v="which"`; one listener runs `TAPS[what](which, button)`. Whatever comes from the panel is escaped with `esc`.
(() => {
'use strict';
const byId = (id) => document.getElementById(id);
const query = new URLSearchParams(location.search);
const tg = () => window.Telegram && window.Telegram.WebApp;

const S = {
  view: query.get('buy') ? 'shop' : 'mine', // mine | shop | orders | guide | servers | upgrade
  acc: 0, // the account the guide and the servers page are about
  os: /iPhone|iPad|Mac/.test(navigator.userAgent) ? 'i' : /Windows/.test(navigator.userAgent) ? 'w' : 'a',
  renew: Number(query.get('renew')) || 0, // the account a purchase renews
  upgrade: 0, // the account the upgrade page is about
  tier: query.get('shop') || '',
  custom: query.get('tab') === 'custom',
  want: { gb: 50, days: 30, users: 1 }, // the custom plan
  open: {}, // which folding part is open, by its key
  from: {}, // where each switch's pill was
  me: null,
  shop: null,
};

// ---------------------------------------------------------------- words and numbers (always English digits)
const esc = (s) => String(s == null ? '' : s).replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
const digits = (s) => String(s).replace(/[۰-۹]/g, (d) => d.charCodeAt(0) - 0x06F0).replace(/٫/g, '.');
const ltr = (x) => `<span class="ltr">${x}</span>`;
const key = (x) => `<span class="key">${x}</span>`;
const money = (n) => Math.round(n).toLocaleString('en-US');
const gigs = (x) => (x >= 100 ? Math.round(x) : Math.round(x * 100) / 100);
const daysOf = (d) => (d > 0 ? `${d} روزه` : 'نامحدود');
const dateOf = (ts) => digits(new Date(ts * 1000).toLocaleDateString('fa-IR-u-nu-latn', { year: 'numeric', month: '2-digit', day: '2-digit' })).replace(/[‎‏]/g, '');
const flagOf = (cc) => (/^[A-Z]{2}$/.test(cc) ? String.fromCodePoint(...[...cc].map((c) => 0x1F1A5 + c.charCodeAt(0))) : '🌐');

const TIERS = {
  basic: { name: 'V2Ray', title: `اشتراک ${ltr('V2Ray')} · به‌صرفه`, color: '#CBD5E1', edge: '#64748B', os: 'همه‌ی دستگاه‌ها', apps: 'V2Box · v2rayNG · Hiddify' },
  pro: { name: 'Amnezia', title: `${ltr('Amnezia')} و ${ltr('WireGuard')} · حرفه‌ای`, color: '#F97316', edge: '#C2410C', os: 'همه‌ی دستگاه‌ها', apps: 'AmneziaVPN · WireGuard' },
  vip: { name: 'Kanki VPN', title: `اپلیکیشن ${ltr('Kanki VPN')} · اختصاصی`, color: '#F5B73B', edge: '#B45309', os: 'اندروید · ویندوز', apps: 'Kanki VPN' },
};
const tierOf = (k) => (TIERS[k] ? k : 'vip');
const STATUS = { Active: ['فعال', 'var(--ok)'], Limited: ['حجم تمام شده', 'var(--warn)'], Expired: ['زمان تمام شده', 'var(--warn)'], Disabled: ['غیرفعال', 'var(--bad)'] };
const ORDER = {
  pending: ['در انتظار تأیید', 'var(--warn)'], waiting: ['در انتظار پرداخت', 'var(--warn)'], paid: ['پرداخت شد', 'var(--ok)'], approved: ['تأیید شد', 'var(--ok)'],
  done: ['فعال شد', 'var(--ok)'], rejected: ['رسید رد شد', 'var(--bad)'], failed: ['پرداخت ناموفق', 'var(--bad)'], expired: ['منقضی شد', 'var(--bad)'],
  error: ['پشتیبانی پیگیری می‌کند', 'var(--bad)'],
};
const KIND = { new: 'خرید', renew: 'تمدید', upgrade: 'ارتقا' };
const COUNTRY = { TR: 'ترکیه', DE: 'آلمان', NL: 'هلند', SE: 'سوئد', GB: 'انگلیس', FI: 'فنلاند', FR: 'فرانسه', US: 'آمریکا', CA: 'کانادا', AE: 'امارات', IR: 'ایران', AM: 'ارمنستان', RU: 'روسیه', PL: 'لهستان', AT: 'اتریش', CH: 'سوئیس', IT: 'ایتالیا', ES: 'اسپانیا', RO: 'رومانی', BG: 'بلغارستان', LV: 'لتونی', LT: 'لیتوانی', EE: 'استونی', NO: 'نروژ', DK: 'دانمارک', CZ: 'چک', HU: 'مجارستان', GR: 'یونان', CY: 'قبرس', GE: 'گرجستان', AZ: 'آذربایجان', KZ: 'قزاقستان', JP: 'ژاپن', SG: 'سنگاپور', HK: 'هنگ‌کنگ', IN: 'هند' };
// what the panel answers, for the customer
const WHY = {
  name: 'لطفاً ابتدا نام کانفیگ را وارد کنید',
  'join the channel': 'لطفاً ابتدا عضو کانال شوید؛ لینک آن در چت ربات ارسال شد',
  'the bot is off': 'ربات در حال حاضر در دسترس نیست؛ کمی بعد امتحان کنید',
  'sales are off': 'فروش در حال حاضر بسته است',
  'receipt in review': 'رسید قبلی شما در حال بررسی است؛ بعد از نتیجه می‌توانید دوباره خرید کنید',
  'no trial': 'تست رایگان قبلاً دریافت شده است',
  'not delivered': 'ربات نتوانست در چت پیام بفرستد؛ ربات را در تلگرام استارت کنید و دوباره امتحان کنید',
  'not part of this account': 'برای این سرویس فعال نیست',
  'no WireGuard or AmneziaWG config': 'برای این سرویس فعال نیست',
};

// ---------------------------------------------------------------- the panel
// the signed init data: from Telegram's script, else from the page's address (the script may not load in Iran)
function initData() {
  const w = tg();
  if (w && w.initData) return w.initData;
  const m = location.hash.slice(1).match(/(?:^|&)tgWebAppData=([^&]*)/);
  return m ? decodeURIComponent(m[1]) : '';
}
const nonce = () => [...crypto.getRandomValues(new Uint8Array(18))].map((x) => x.toString(16).padStart(2, '0')).join('');

// a GET, or with a body a change: a POST with its own one-time number
async function api(path, body) {
  const headers = { 'X-Tg-Init': initData() };
  if (body) Object.assign(headers, { 'X-Tg-Nonce': nonce(), 'Content-Type': 'application/json' });
  const r = await fetch(path, { method: body ? 'POST' : 'GET', headers, body: body && JSON.stringify(body), cache: 'no-store' });
  const j = await r.json().catch(() => ({}));
  if (!r.ok) throw Object.assign(new Error(j.error || String(r.status)), { why: j.why });
  return j;
}

function buzz(kind) {
  const h = tg() && tg().HapticFeedback;
  if (h && kind === 'tap') h.impactOccurred('light');
  else if (h) h.notificationOccurred(kind);
}
let toastTimer = 0;
function toast(text) {
  const e = byId('toast');
  e.textContent = text;
  e.classList.add('on');
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => e.classList.remove('on'), 2600);
}
const close = () => (tg() ? tg().close() : window.close());

// a change from a button: the button waits for the answer, which is said in words; with `after` the page ends there
async function ask(button, path, body, said, after) {
  button.disabled = true;
  try {
    const r = await api(path, body);
    buzz('success');
    if (said) toast(said);
    if (after) setTimeout(close, 1400);
    return r;
  } catch (e) {
    buzz('error');
    toast(e.message === 'bad name' ? String(e.why).replace(/<[^>]+>/g, '').split('\n')[0] : WHY[e.message] || 'انجام نشد؛ لطفاً دوباره امتحان کنید');
    if (/name$/.test(e.message) && byId('name')) byId('name').focus();
    return null;
  } finally {
    button.disabled = false;
  }
}

async function copy(text) {
  try {
    await navigator.clipboard.writeText(text);
  } catch (e) {
    // an older WebView: through a hidden field
    const x = document.createElement('textarea');
    x.value = text;
    x.style.cssText = 'position:fixed;top:-100px';
    document.body.appendChild(x);
    x.select();
    const done = document.execCommand('copy');
    x.remove();
    if (!done) return toast('کپی نشد؛ دوباره امتحان کنید');
  }
  buzz('success');
  toast('✓ کپی شد');
}

// ---------------------------------------------------------------- the pieces of a page
const ICONS = {
  shield: '<path d="M12 3 4.5 6v5.6c0 4.5 3.1 8.3 7.5 9.4 4.4-1.1 7.5-4.9 7.5-9.4V6z"/><path d="m9 12 2.2 2.2L15.5 10"/>',
  copy: '<rect x="8.5" y="8.5" width="11.5" height="11.5" rx="2.6"/><path d="M15.5 8.5V6.4A2.4 2.4 0 0 0 13.1 4H6.4A2.4 2.4 0 0 0 4 6.4v6.7a2.4 2.4 0 0 0 2.4 2.4h2.1"/>',
  send: '<path d="M20.5 3.5 10.6 13.4"/><path d="M20.5 3.5 14.4 20.6l-3.8-7.2-7.2-3.8z"/>',
  download: '<path d="M12 3.5v11.5"/><path d="m7.5 10.5 4.5 4.5 4.5-4.5"/><path d="M4.5 19.5h15"/>',
  server: '<rect x="3.5" y="4" width="17" height="7" rx="2.2"/><rect x="3.5" y="13" width="17" height="7" rx="2.2"/><path d="M7.5 7.5h.01M7.5 16.5h.01M11 7.5h5.5M11 16.5h5.5"/>',
  book: '<path d="M12 6.5C10.2 5 7.6 4.5 4 4.5v14c3.6 0 6.2.5 8 2 1.8-1.5 4.4-2 8-2v-14c-3.6 0-6.2.5-8 2z"/><path d="M12 6.5v14"/>',
  sliders: '<path d="M4 7h9M17 7h3M4 17h3M11 17h9"/><circle cx="15" cy="7" r="2.2"/><circle cx="9" cy="17" r="2.2"/>',
  bag: '<path d="M5.5 8h13l-1 12h-11z"/><path d="M9 8V6.8a3 3 0 0 1 6 0V8"/>',
  list: '<path d="M9 6.5h11M9 12h11M9 17.5h11"/><path d="M4.5 6.5h.01M4.5 12h.01M4.5 17.5h.01"/>',
  refresh: '<path d="M19.5 12a7.5 7.5 0 0 1-13.1 5"/><path d="M4.5 12a7.5 7.5 0 0 1 13.1-5"/><path d="M17.8 3.5v3.7h-3.7M6.2 20.5v-3.7h3.7"/>',
  up: '<path d="M12 19.5v-14"/><path d="m6.5 11 5.5-5.5 5.5 5.5"/>',
  user: '<circle cx="12" cy="8.5" r="3.8"/><path d="M4.8 20a7.2 7.2 0 0 1 14.4 0"/>',
  time: '<circle cx="12" cy="12" r="8.5"/><path d="M12 7.5V12l3 2"/>',
  data: '<ellipse cx="12" cy="6" rx="7.5" ry="2.8"/><path d="M4.5 6v6c0 1.5 3.4 2.8 7.5 2.8s7.5-1.3 7.5-2.8V6"/><path d="M4.5 12v6c0 1.5 3.4 2.8 7.5 2.8s7.5-1.3 7.5-2.8v-6"/>',
  link: '<path d="M10 14a4 4 0 0 0 5.7.3l3-3a4 4 0 0 0-5.7-5.7l-1.2 1.2"/><path d="M14 10a4 4 0 0 0-5.7-.3l-3 3a4 4 0 0 0 5.7 5.7l1.2-1.2"/>',
  key: '<circle cx="8" cy="15" r="4"/><path d="m11 12 8.5-8.5M16.5 6.5l2.5 2.5M14 9l2 2"/>',
  gift: '<rect x="4" y="9" width="16" height="11.5" rx="2"/><path d="M3 9h18M12 9v11.5"/><path d="M12 9c-1.5-3.5-5.5-4-5.5-1.5S10 9 12 9c2 0 5.5 0 5.5-1.5S13.5 5.5 12 9z"/>',
  phone: '<rect x="6.5" y="2.5" width="11" height="19" rx="2.5"/><path d="M11 18.5h2"/>',
  desk: '<rect x="3" y="4.5" width="18" height="12" rx="2"/><path d="M8.5 20.5h7M12 16.5v4"/>',
  play: '<rect x="3" y="5" width="18" height="14" rx="3"/><path d="m10.2 9.2 4.8 2.8-4.8 2.8z"/>',
  down: '<path d="m6.5 9.5 5.5 5.5 5.5-5.5"/>',
};
const icon = (k) => (TIERS[k] ? crown(k) : `<svg class="i" viewBox="0 0 24 24" aria-hidden="true">${ICONS[k]}</svg>`);
const badge = (k) => `<span class="ic">${icon(k)}</span>`;
// a tier's crown, the same drawing as in the panel and the subscription page
const crown = (k) => {
  const { color, edge, name } = TIERS[k], ball = (x, y) => `<circle cx="${x}" cy="${y}" r="1.7"/>`;
  return `<svg class="crown" width="18" height="18" viewBox="0 0 24 24" role="img" aria-label="${name}" fill="${color}" stroke="${edge}" stroke-width=".9" stroke-linejoin="round">` +
    `<path d="M3.2 8.7 7.5 12.4 12 5.6l4.5 6.8 4.3-3.7-1.6 8.6H4.8z"/><rect x="4.4" y="17.3" width="15.2" height="2.8" rx="1.2"/>${ball(3.2, 7.9)}${ball(12, 4.4)}${ball(20.8, 7.9)}</svg>`;
};
const tap = (what, v) => `data-tap="${what}" data-v="${esc(v == null ? '' : v)}"`;
// a button: its words, what it does, on what, its icon and class
const button = (words, what, v, ic, cls) => `<button type="button" class="btn ${cls || ''}" ${tap(what, v)}>${ic ? icon(ic) : ''}<span class="cut">${words}</span></button>`;
const link = (words, href, cls) => `<a class="btn ${cls || ''}" href="${esc(href)}" target="_blank" rel="noopener" ${tap('open')}>${icon('download')}<span class="cut">${words}</span></a>`;
const acts = (list) => { const l = list.filter(Boolean).join(''); return l && `<div class="acts">${l}</div>`; };
const words = (title, small) => `<div class="t"><b class="cut">${title}</b>${small ? `<small class="cut">${small}</small>` : ''}</div>`;
const empty = (ic, title, text, more) => `<div class="card empty">${badge(ic)}<b>${title}</b><p>${text}</p>${more || ''}</div>`;

// a switch: [value, words, icon, colour] each; the pill slides from where it was
function choice(name, items, now) {
  const i = Math.max(0, items.findIndex((x) => x[0] === now)), from = S.from[name] == null ? i : Math.min(S.from[name], items.length - 1);
  S.from[name] = i;
  return `<div class="seg" role="tablist" style="${pill(items.length, i, from, items[i][3])}"><i></i>${options(name, items, now)}</div>`;
}
const pill = (n, i, from, color) => `--n:${n};--i:${i};--p:${from}${color ? `;--c:${color}` : ''}`;
const options = (name, items, now) => items.map(([v, w, ic]) =>
  `<button type="button" role="tab" aria-selected="${v === now}" class="${v === now ? 'on' : ''}" ${tap(name, v)}>${icon(ic)}<span class="cut">${w}</span></button>`).join('');

// ---------------------------------------------------------------- views
const list = () => S.me.accounts;
const accountOf = (id) => list().find((u) => u.id === Number(id));
const selling = () => S.shop && S.shop.sales && (S.shop.custom.on || S.shop.plans.length > 0);
const reviewing = () => (S.me.in_review ? `<div class="card line" style="--ac:var(--warn)">${badge('time')}<div class="t"><b>رسید شما در حال بررسی است</b><small>بعد از تأیید یا رد آن می‌توانید دوباره خرید کنید.</small></div></div>` : '');

const VIEWS = {
  mine() {
    if (!list().length) {
      return empty('shield', 'هنوز اشتراکی ندارید', 'پس از خرید اشتراک، اطلاعات سرویس و راه‌های اتصال اینجا نمایش داده می‌شود.', acts([button('بازگشت به ربات', 'close', '', 'send', 'pri')]));
    }
    return list().map(service).join('') +
      `<button type="button" class="card line go" ${tap('go', 'servers')}>${badge('server')}${words('سرورها و فایل‌های اتصال', 'لینک، بکاپ و فایل هر سرور')}${icon('down')}</button>`;
  },

  orders() {
    const l = S.me.orders;
    if (!l.length) return empty('list', 'سفارشی ثبت نشده است', 'سفارش‌های شما پس از خرید اینجا نمایش داده می‌شود.');
    return `<div class="card"><h2>${icon('list')}سفارش‌های من</h2>${l.map((o) => {
      const [said, color] = ORDER[o.status] || [esc(o.status), 'var(--hint)'];
      const small = [KIND[o.kind] || KIND.new, Number(o.amount) > 0 && `${money(o.amount)} تومان`, o.created && dateOf(o.created), ltr(`#${o.id}`)].filter(Boolean).join(' · ');
      return `<div class="line">${words(esc(digits(o.plan || 'سفارش')), small)}<span class="dot" style="--dc:${color}"></span><small>${said}</small></div>`;
    }).join('')}</div>`;
  },

  // the servers of one account: everything at once first, then the files that are one a country
  servers() {
    const u = list()[S.acc];
    if (!u) return VIEWS.mine();
    const all = [
      u.v2link && ['link', `لینک اشتراک ${ltr('V2Ray')}`, 'همه‌ی سرورها در یک لینک', button('کپی', 'copy', u.v2link, 'copy', 'sm') + button('به چت', 'send', `${u.id}|cfg:v`, 'send', 'sm')],
      u.code && ['key', 'کد فعال‌سازی اپلیکیشن', 'همه‌ی سرورها با یک کد', button('کپی', 'copy', u.code, 'copy', 'sm')],
      u.amz && ['shield', `بکاپ ${ltr('AmneziaVPN')}`, 'همه‌ی سرورها در یک فایل', (canDownload() ? button('دانلود', 'backup', u.id, 'download', 'sm') : '') + button('به چت', 'send', `${u.id}|amz:${S.os}`, 'send', 'sm')],
    ].filter(Boolean);
    const each = countries(u).filter((c) => (u.wg && c.wg) || (u.awg && c.awg));
    const { online, total } = (S.shop && S.shop.live) || { online: 0, total: 0 };
    let h = accounts() + `<div class="facts"><span>${icon('time')}انقضا: <b>${u.expires_ts > 0 ? dateOf(u.expires_ts) : 'نامحدود'}</b></span><span>${icon('user')}ظرفیت: <b>${u.connections || 1} کاربر</b></span>`;
    if (total > 0) h += `<span><i class="dot" style="--dc:var(--${online < total ? 'warn' : 'ok'})"></i>${online < total ? `${online} از ${total} سرور آنلاین` : 'همه‌ی سرورها آنلاین هستند'}</span>`;
    h += '</div>';
    if (!all.length && !each.length) return h + empty('server', 'هنوز سروری برای این سرویس فعال نیست', 'چند دقیقه بعد دوباره بررسی کنید.');
    if (all.length) h += `<div class="card">${all.map(([ic, title, small, buttons]) => `<div class="line">${badge(ic)}${words(title, small)}</div><div class="acts" style="margin-bottom:12px">${buttons}</div>`).join('')}</div>`;
    if (each.length) {
      h += `<div class="card"><h2>${icon('server')}فایل جداگانه‌ی هر سرور</h2><p>فایل به چت تلگرام ارسال می‌شود؛ با برنامه‌ی ${ltr('AmneziaVPN')} باز کنید.</p>` + each.map((c) =>
        `<div class="line"><span class="flag">${flagOf(c.cc)}</span>${words(esc(COUNTRY[c.cc] || c.name), c.direct && c.iran ? 'مستقیم و تونل' : c.iran ? 'از مسیر داخلی' : 'مستقیم')}` +
        (u.wg && c.wg ? button('فایل عادی', 'send', `${u.id}|cfg:w:${c.cc}`, '', 'sm') : '') + (u.awg && c.awg ? button('ضدفیلتر', 'send', `${u.id}|cfg:a:${c.cc}`, '', 'sm') : '') + '</div>').join('') + '</div>';
    }
    return h;
  },

  // the guide, the same three services as the bot's education center: on the chosen device, what to install and how. The
  // customer's own service is open, with its link, file or code
  guide() {
    const u = list()[S.acc], cards = guides(u);
    let h = accounts() + choice('os', [['a', 'اندروید', 'phone', '#34d399'], ['i', 'آیفون', 'phone', '#93c5fd'], ['w', 'ویندوز', 'desk', '#38bdf8']], S.os);
    const seen = `${u ? u.id : 0}:${S.os}`;
    if (S.open[seen] == null) S.open[seen] = Math.max(0, cards.findIndex((c) => c.own));
    h += cards.map((c, i) => `<div class="card fold${S.open[seen] === i ? ' open' : ''}" style="--ac:${TIERS[c.tier].color}">` +
      `<button type="button" aria-expanded="${S.open[seen] === i}" ${tap('fold', `${seen}|${i}`)}>${badge(c.tier)}${words(ltr(c.app), c.small)}${c.own ? '<span class="best">سرویس شما</span>' : ''}${icon('down')}</button>` +
      `<div><div>${c.steps.length ? `<ol>${c.steps.map((x) => `<li><span>${x}</span></li>`).join('')}</ol>` : `<p>${c.none}</p>`}${acts(c.buttons)}</div></div></div>`).join('');
    return h;
  },

  // the upgrade of one account: each higher plan with the credit of what is left (priced by the panel)
  upgrade() {
    const u = accountOf(S.upgrade);
    if (!u || !u.upgrade) return VIEWS.mine();
    const g = u.upgrade;
    return reviewing() + `<div class="card" style="--ac:${TIERS[tierOf(u.tier)].color}"><h2>${icon('up')}ارتقای اشتراک ${ltr(esc(u.name))}</h2><p>سطح فعلی: ${TIERS[tierOf(u.tier)].name} · باقی‌مانده: ${Math.max(0, g.days_left)} روز</p>` +
      '<p>اعتبار باقی‌مانده از قیمت پلن جدید کم می‌شود. پس از پرداخت، همین اشتراک ارتقا می‌یابد و <b>دوره و حجم کامل تازه</b> شروع می‌شود؛ روزهای باقی‌مانده جمع نمی‌شوند.</p></div>' +
      (g.plans.length ? g.plans.map((q) => {
        const T = TIERS[tierOf(q.tier)];
        return `<div class="card up" style="--ac:${T.color}"><div class="line">${badge(tierOf(q.tier))}${words(`${gigs(q.gb)} گیگ · ${T.name}`, `${daysOf(q.days)} · ${q.users} کاربر`)}</div>` +
          `<div class="inv"><div><span>قیمت پلن</span><b>${money(q.price)} تومان</b></div><div><span>اعتبار اشتراک فعلی</span><b class="ltr">-${money(q.credit)}</b></div><div><span>مبلغ قابل پرداخت</span><b>${money(q.payable)} تومان</b></div></div>` +
          acts([button('ارتقا و پرداخت', 'upgradeTo', q.plan_id, 'up', 'pri')]) + '</div>';
      }).join('') : empty('bag', 'فعلاً پلنی برای ارتقا نیست', 'لطفاً کمی بعد دوباره سر بزنید.'));
  },

  shop() {
    if (!selling()) return empty('bag', 'فروش در حال حاضر بسته است', 'لطفاً کمی بعد دوباره سر بزنید.');
    const { plans, custom, locs } = S.shop, mine = accountOf(S.renew);
    // a renewal stays in its account's tier (a free trial takes any); the upgrade moves it to another
    const tiers = mine && !mine.trial ? [tierOf(mine.tier)] : Object.keys(TIERS).filter((k) => custom.on || plans.some((p) => p.service === k));
    if (!tiers.includes(S.tier)) S.tier = tiers.includes('vip') ? 'vip' : tiers[0];
    const T = TIERS[S.tier], own = plans.filter((p) => p.service === S.tier);
    if (!custom.on || !own.length) S.custom = custom.on;
    let h = reviewing();
    if (S.me.need_name && !mine) h += `<div class="card"><h2>${icon('user')}نام کانفیگ شما</h2><input class="in" id="name" maxlength="12" autocomplete="off" autocapitalize="off" spellcheck="false" placeholder="${esc(S.me.name_hint || 'mahtab')}"><p style="margin:8px 0 0">3 تا 12 حرف انگلیسی یا عدد، با یک حرف شروع شود.${S.me.name_hint ? ` برای ${ltr(esc(S.me.name_hint))} خالی بگذارید.` : ''}</p></div>`;
    if (S.me.offer > 0 && !mine) h += `<div class="card line"><span class="ic big">${S.me.offer}%</span>${words('تخفیف خرید اول شما', 'هنگام پرداخت خودکار اعمال می‌شود.')}</div>`;
    if (S.me.trial && !mine) h += `<div class="card line">${badge('gift')}${words('تست رایگان', 'یک بار برای هر حساب')}${button('دریافت', 'trial', '', '', 'sm pri')}</div>`;
    if (mine) h += `<div class="card line">${badge('refresh')}${words(`تمدید ${ltr(esc(mine.name))}`, 'حجم و زمان به همین سرویس اضافه می‌شود.')}${button('سرویس جدید', 'fresh', '', '', 'sm')}</div>`;
    if (tiers.length > 1) h += choice('tier', tiers.map((k) => [k, TIERS[k].name, k, TIERS[k].color]), S.tier);
    h += `<div class="strip"><b><span class="cut">${T.title}</span><span title="${esc((locs[S.tier] || []).map((x) => x.fa).join(' · '))}">${(locs[S.tier] || []).slice(0, 6).map((x) => esc(x.flag)).join('')}</span></b><small class="cut">${T.os} — ${ltr(T.apps)}</small></div>`;
    if (custom.on && own.length) h += choice('kind', [['plans', 'پلن‌ها', 'bag'], ['custom', 'پلن دلخواه', 'sliders']], S.custom ? 'custom' : 'plans');
    return h + (S.custom ? builder(mine) : own.map((p) => planRow(p, !mine)).join(''));
  },
};

// what is left of one thing: its words, the amount and a bar (`part` of 1), red when little is left
const meter = (name, left, part, low) => `<div class="meter${low ? ' low' : ''}"><small>${name}</small><b>${left}</b>` +
  `<div class="bar" role="progressbar" aria-label="${name}" aria-valuemin="0" aria-valuemax="100" aria-valuenow="${Math.round(part * 100)}"><span style="--v:${part.toFixed(3)}"></span></div></div>`;
const ENDLESS = 3000; // days: an account that long has no end
const LOW = { part: 0.2, days: 3 };
function meters(u) {
  const left = Math.max(0, u.limit_gb - u.used_gb), limited = u.limit_gb > 0, volume = limited ? Math.min(1, left / u.limit_gb) : 1;
  const ends = u.days_left >= 0 && u.days_left <= ENDLESS, whole = Math.max(1, u.expires_ts - u.start_ts);
  const time = ends ? Math.min(1, Math.max(0, u.expires_ts - Date.now() / 1000) / whole) : 1;
  return meter('حجم باقی‌مانده', limited ? `${gigs(left)} از ${gigs(u.limit_gb)} گیگ` : 'نامحدود', volume, volume < LOW.part) +
    meter('زمان باقی‌مانده', ends ? `${u.days_left} از ${Math.max(u.days_left, Math.round(whole / 86400))} روز` : 'نامحدود', time, ends && u.days_left < LOW.days);
}

// one account on «اشتراک من»: only what its tier delivers; the activation code is copied, never written on the page
function service(u) {
  const k = tierOf(u.tier), [said, color] = STATUS[u.status] || STATUS.Active, app = S.os === 'w' ? u.app[1] || u.app[0] : u.app[0] || u.app[1];
  const buttons = [
    u.v2link && button('کپی لینک', 'copy', u.v2link, 'copy') + button('ارسال به چت', 'send', `${u.id}|cfg:v`, 'send'),
    !u.v2link && u.amz && button('بکاپ Amnezia', ...(canDownload() ? ['backup', u.id] : ['send', `${u.id}|amz:${S.os}`]), 'download', 'tint'),
    !u.v2link && (u.wg || u.awg || u.amz) && link('کانفیگ‌ها', u.page, 'tint'),
    u.code && button('کپی کد', 'copy', u.code, 'copy', 'tint'),
    u.code && app && link('دانلود اپ', app, 'tint'),
    selling() && button('تمدید', 'renew', u.id, 'refresh', 'tint renew'),
    selling() && u.upgrade && u.upgrade.plans.length > 0 && button('ارتقا', 'upgrade', u.id, 'up', 'tint'),
  ];
  return `<article class="card svc" style="--ac:${TIERS[k].color}"><div class="line"><bdi class="name">${esc(u.name)}</bdi>${crown(k)}<span class="state" style="--dc:${color}"><i class="dot"></i>${said}</span></div>${meters(u)}${acts(buttons)}</article>`;
}

const accounts = () => (list().length > 1 ? `<div class="chips">${list().map((u, i) => button(ltr(esc(u.name)), 'account', i, tierOf(u.tier), `sm${i === S.acc ? ' on' : ''}`)).join('')}</div>` : '');

// the countries of an account's servers, each once
function countries(u) {
  const by = new Map();
  for (const s of u.servers) {
    const cc = (s.cc || '').toUpperCase() || '?';
    if (!by.has(cc)) by.set(cc, { cc, name: s.name });
    const c = by.get(cc);
    c[s.iran ? 'iran' : 'direct'] = true;
    c.wg = c.wg || s.protocols.includes('wireguard');
    c.awg = c.awg || s.protocols.includes('amneziawg');
  }
  return [...by.values()];
}

// Telegram saves a file itself since 8.0; an older one gets it in the chat
const canDownload = () => Boolean(tg() && tg().downloadFile && tg().isVersionAtLeast && tg().isVersionAtLeast('8.0'));

// the apps on each device: a store where there is one, else the panel's own download of the latest release
const STORES = {
  amnezia: { a: [['https://play.google.com/store/apps/details?id=org.amnezia.vpn', 'Google Play'], ['/dl/app/amnezia-apk', 'فایل APK']], i: [['https://apps.apple.com/app/amneziavpn/id1600529900', 'App Store']], w: [['/dl/app/amnezia-win', 'دانلود AmneziaVPN']] },
  v2ray: { a: [['/dl/app/v2rayng-apk', 'دانلود v2rayNG']], i: [['https://apps.apple.com/app/v2box-v2ray-client/id6446814690', 'App Store']], w: [['/dl/app/hiddify-win', 'دانلود Hiddify'], ['/dl/app/v2rayn-win', 'v2rayN']] },
};
const stores = (app) => STORES[app][S.os].map(([href, w]) => link(w, href));
// a tutorial comes in the chat, as Telegram keeps its video: the ones the owner pinned to this app and device, then the page
// of the bot's education center with everything in words
const lessons = (app, page) => (S.me.lessons || []).filter((g) => g.for.includes(`${app}:${S.os}`))
  .map((g, i, all) => button(all.length > 1 ? esc(g.title) : 'آموزش ویدیویی', 'lesson', `gd:${g.id}`, 'play')).concat(button('آموزش متنی در چت', 'lesson', page, 'book'));

// the three services on the chosen device; `u` (it may be missing) is the account whose link, file or code they carry
function guides(u) {
  const { me, os } = S, mine = u || {}, page = `ed:${os === 'w' ? 'd' : os}`, own = Object.keys(TIERS).includes(mine.tier) ? mine.tier : '';
  const sell = (k) => k !== own && selling() && button('خرید این سرویس', 'want', k, 'bag');
  const file = os === 'a' ? (mine.app && mine.app[0]) || me.app_link : mine.app && mine.app[1];
  const paste = { a: `دکمه‌ی ${key('+')} و سپس ${key('Import config from Clipboard')}`, i: `${key('Configs')}، دکمه‌ی ${key('+')} و سپس ${key('Add subscription')}`, w: `${key('New profile')} و سپس ${key('Add from clipboard')}` }[os];
  return [
    os === 'i' ? { tier: 'vip', app: 'Kanki VPN', small: 'ویژه‌ی اندروید و ویندوز', steps: [], none: `این اپلیکیشن برای اندروید و ویندوز است. روی آیفون از سرویس ${ltr('Amnezia')} یا ${ltr('V2Ray')} استفاده کنید.`, buttons: [] } : {
      tier: 'vip', app: 'Kanki VPN', small: 'اپ اختصاصی؛ اتصال با یک کد',
      steps: ['برنامه را دانلود و نصب کنید.', 'کد فعال‌سازی را کپی و در برنامه وارد کنید؛ همه‌ی سرورها خودکار اضافه می‌شوند.', 'دکمه‌ی اتصال را بزنید.'],
      buttons: [file ? link('دانلود برنامه', file, 'pri') : me.android_app && button('دریافت فایل نصب در چت', 'lesson', 'app:a', 'download', 'pri'), mine.code && button('کپی کد فعال‌سازی', 'copy', mine.code, 'copy'), ...lessons('k', 'app:a'), sell('vip')],
    },
    {
      tier: 'pro', app: 'AmneziaVPN', small: 'همه‌ی سرورها در یک فایل بکاپ',
      steps: ['برنامه را نصب کنید.', `فایل بکاپ سرویس را دریافت${os === 'i' ? ` و در ${key('Files')} ذخیره` : ''} کنید.`, `در برنامه: ${key('Settings › Backup › Restore from backup')} را بزنید و فایل را انتخاب کنید.`],
      buttons: [...stores('amnezia'), mine.amz && canDownload() && button('دانلود بکاپ', 'backup', mine.id, 'download', 'pri'), mine.amz && button('بکاپ به چت', 'send', `${mine.id}|amz:${os}`, 'send', canDownload() ? '' : 'pri'), ...lessons('z', page), sell('pro')],
    },
    {
      tier: 'basic', app: 'V2Ray', small: `${{ a: 'v2rayNG', i: 'V2Box', w: 'Hiddify' }[os]}؛ همه در یک لینک`,
      steps: ['برنامه را نصب کنید.', '«لینک اشتراک» را کپی کنید.', `در برنامه ${paste} را بزنید و وصل شوید.`],
      buttons: [...stores('v2ray'), mine.v2link && button('کپی لینک اشتراک', 'copy', mine.v2link, 'copy', 'pri'), ...lessons('v', page), sell('basic')],
    },
  ].map((c) => Object.assign(c, { own: c.tier === own }));
}

// ---------------------------------------------------------------- the shop's prices
// what the first-purchase offer leaves of a price, as the panel counts it (`Deal::off`)
const offered = (toman, fresh) => (fresh && S.me.offer > 0 ? Math.floor((toman * (100 - S.me.offer) + 50) / 100) : toman);

// a custom plan's price: the same steps, in the same order, as shop.rs `Pricing::price` (scripts/miniapp-audit.js holds both
// to the same numbers); the panel prices the purchase itself again
function customPrice(P, tier, gb, days, users) {
  const s = P.services[tier] || P.services.vip;
  const volume = (g) => {
    let sum = 0, from = 0;
    for (const [to, rate] of P.tiers) {
      const top = to > 0 ? to : Infinity;
      sum += Math.max(0, Math.min(g, top) - from) * rate;
      if (g <= top) break;
      from = top;
    }
    return sum;
  };
  const months = (d) => (d <= 30 ? Math.max(d / 30, P.min_month) : 1 + (P.long_month * (d - 30)) / 30);
  const raw = (g, d, u) => (d <= 30 ? s.base * Math.max(d / 30, P.min_month) : s.base + (d / 30 - 1) * s.month) + s.factor * volume(g) + (Math.max(1, u) - 1) * s.user * months(d);
  const mine = raw(gb, days, users);
  // never under a listed plan that gives no more than this one
  const listed = P.floors.filter(([k, g, d, , t]) => k === tier && g > 0 && d > 0 && t > 0);
  const floor = listed.filter(([, g, d, u]) => g <= gb + 1e-9 && d <= days && Math.max(1, u) <= users)
    .reduce((best, [, g, d, u, t]) => { const at = raw(g, d, Math.max(1, u)); return Math.max(best, t * Math.max(1, at > 0 ? mine / at : 1)); }, 0);
  const price = Math.max(mine * (1 + P.margin / 100) * (s.mult > 0 ? s.mult : 1), floor * (1 + P.floor_pct / 100));
  // and never over the cheapest listed plan that gives at least as much
  const cap = Math.min(...listed.filter(([, g, d, u]) => g + 1e-9 >= gb && d >= days && Math.max(1, u) >= users).map((f) => f[4]));
  return Math.min(cap, Math.max(1, Math.ceil(price / P.round - 1e-9)) * P.round);
}
window.kankiPrice = (tier, gb, days, users, P) => customPrice(P || S.shop.custom, tier, gb, days, users);

function planRow(p, fresh) {
  const now = offered(p.toman, fresh), was = Math.max(p.old_toman, now < p.toman ? p.toman : 0), off = was > now ? Math.round((1 - now / was) * 100) : 0;
  const tag = esc(p.badge.replace(/^[^\p{L}]+/u, '')); // the badge's words, as on the bot's button
  return `<div class="card plan${tag ? ' feat' : ''}"><div class="t"><b>${p.gb > 0 ? `${gigs(p.gb)} گیگ` : 'نامحدود'}${tag && `<span class="tag">${tag}</span>`}</b><small class="cut">${daysOf(p.days)} · ${p.conns || 1} کاربر${off ? ` · <span class="off">${ltr(`${off}%`)}</span>` : ''}</small></div>` +
    `<div class="price">${off ? `<s>${money(was)}</s>` : ''}<strong>${money(now)} <small>ت</small></strong></div>${button('خرید', 'plan', p.id, '', 'sm pri')}</div>`;
}

// the custom plan: what each slider is, its ends and its words
const sliders = (C, mine) => ({
  gb: { ic: 'data', name: 'حجم', min: C.gb[0], max: C.gb[1], step: 5, say: (v) => `${v} گیگ` },
  days: { ic: 'time', name: 'مدت', min: C.days[0], max: C.days[1], step: C.days[2] || 15, say: daysOf },
  users: { ic: 'user', name: 'تعداد کاربر', min: Math.min(C.users, (mine && mine.connections) || 1), max: C.users, step: 1, say: (v) => `${v} کاربر` },
});
function builder(mine) {
  const C = S.shop.custom, all = sliders(C, mine), w = S.want;
  for (const k of Object.keys(all)) w[k] = Math.min(all[k].max, Math.max(all[k].min, w[k]));
  const parts = Object.entries(all).filter(([, x]) => x.max > x.min).map(([k, x]) =>
    `<div class="sl"><div class="line">${icon(x.ic)}<span>${x.name}</span><b id="v_${k}"></b></div><input type="range" data-range="${k}" min="${x.min}" max="${x.max}" step="${x.step}" value="${w[k]}" aria-label="${x.name}">` +
    `<div class="ends"><small>${x.say(x.min)}</small><small>${x.say(x.max)}</small></div></div>`).join('');
  return `<div class="card"><h2>${icon('sliders')}پلن دلخواه</h2>${parts}</div><div class="room"></div>` +
    `<div class="foot" role="region" aria-label="قیمت پلن دلخواه"><div class="price"><small id="sum"></small><strong><span id="price"></span> <small>تومان</small></strong><small id="rate"></small></div>${button('خرید اشتراک', 'build', '', 'bag', 'pri')}</div>`;
}
// the sliders' words, fills and the price, in place (the page is not drawn again under the finger)
function priceNow() {
  const mine = accountOf(S.renew), all = sliders(S.shop.custom, mine), w = S.want;
  for (const e of document.querySelectorAll('[data-range]')) {
    const k = e.dataset.range, x = all[k];
    byId(`v_${k}`).textContent = x.say(w[k]);
    e.style.setProperty('--f', `${((w[k] - x.min) / (x.max - x.min)) * 100}%`);
  }
  byId('sum').textContent = Object.keys(all).map((k) => all[k].say(w[k])).join(' · ');
  // the size of a listed plan costs what the list says; any other size has the custom plans' own rate
  const listed = S.shop.plans.some((p) => p.service === S.tier && p.gb === w.gb && p.days === w.days && (p.conns || 1) === w.users);
  byId('rate').textContent = listed ? 'هم‌قیمت پلن آماده' : 'تعرفه‌ی پلن دلخواه';
  byId('price').textContent = money(offered(customPrice(S.shop.custom, S.tier, w.gb, w.days, w.users), !mine));
}

// ---------------------------------------------------------------- one page, one listener
function tabs() {
  const has = list().length > 0;
  return [has && ['mine', 'اشتراک من', 'shield'], selling() && ['shop', 'فروشگاه', 'bag'], S.me.orders.length > 0 && ['orders', 'سفارش‌ها', 'list'], ['guide', 'راهنما', 'book']].filter(Boolean);
}
function render() {
  const items = tabs(), now = { servers: 'mine', upgrade: 'mine' }[S.view] || S.view;
  byId('app').innerHTML = VIEWS[S.view]();
  // the shop takes its tier's colour
  document.documentElement.style.setProperty('--tc', S.view === 'shop' && S.tier ? TIERS[S.tier].color : '#34d399');
  const nav = byId('nav'), i = Math.max(0, items.findIndex((x) => x[0] === now)), from = S.from.nav == null ? i : S.from.nav;
  S.from.nav = i;
  nav.hidden = items.length < 2;
  nav.style.cssText = pill(items.length, i, from);
  nav.innerHTML = `<i></i>${options('go', items, now)}`;
  if (byId('price')) priceNow();
}
function go(view) {
  S.view = view;
  render();
  window.scrollTo(0, 0);
}
const buy = (what, b) => {
  const body = Object.assign(what, S.renew ? { renew: S.renew } : {}, byId('name') ? { name: byId('name').value.trim() } : {});
  return ask(b, '/tg/api/buy', body, 'صفحه‌ی پرداخت در چت ربات ارسال شد', true);
};

const TAPS = {
  close,
  go: (v) => { S.renew = 0; go(v); },
  account: (v) => { S.acc = Number(v); render(); },
  os: (v) => { S.os = v; render(); },
  tier: (v) => { S.tier = v; render(); },
  kind: (v) => { S.custom = v === 'custom'; render(); },
  copy,
  open: (v, a, event) => {
    if (!tg() || !tg().openLink) return;
    event.preventDefault();
    tg().openLink(a.href);
  },
  fold: (v, b) => {
    const [at, i] = v.split('|');
    S.open[at] = S.open[at] === Number(i) ? -1 : Number(i);
    // (in place, so it opens smoothly)
    document.querySelectorAll('.fold').forEach((f, n) => {
      f.classList.toggle('open', n === S.open[at]);
      f.firstElementChild.setAttribute('aria-expanded', String(n === S.open[at]));
    });
  },
  send: (v, b) => { const [uid, what] = v.split('|'); return ask(b, '/tg/api/send', { uid: Number(uid), what }, '✓ به چت تلگرام ارسال شد'); },
  lesson: (v, b) => ask(b, '/tg/api/send', { what: v }, '✓ به چت تلگرام ارسال شد'),
  want: (v) => { S.renew = 0; S.tier = v; S.custom = false; go('shop'); },
  backup: async (v, b) => {
    const r = await ask(b, '/tg/api/file', { uid: Number(v), p: S.os });
    if (r) tg().downloadFile({ url: r.url, file_name: `${accountOf(v).name.replace(/[^A-Za-z0-9_-]/g, '')}.backup` });
  },
  renew: (v) => { S.renew = Number(v); S.tier = tierOf(accountOf(v).tier); S.custom = false; go('shop'); },
  fresh: () => { S.renew = 0; render(); },
  upgrade: (v) => { S.upgrade = Number(v); go('upgrade'); },
  upgradeTo: (v, b) => ask(b, '/tg/api/upgrade', { uid: S.upgrade, plan: Number(v) }, 'فاکتور ارتقا در چت ربات ارسال شد', true),
  plan: (v, b) => buy({ pid: Number(v) }, b),
  build: (v, b) => buy({ svc: S.tier, gb: S.want.gb, days: S.want.days, users: S.want.users }, b),
  trial: (v, b) => ask(b, '/tg/api/trial', byId('name') ? { name: byId('name').value.trim() } : {}, 'تست رایگان در چت ربات ارسال شد', true),
};
document.addEventListener('click', (event) => {
  const b = event.target.closest('[data-tap]');
  if (!b || b.disabled) return;
  buzz('tap');
  TAPS[b.dataset.tap](b.dataset.v, b, event);
});
document.addEventListener('input', (event) => {
  const k = event.target.dataset.range;
  if (!k) return;
  S.want[k] = Number(event.target.value);
  priceNow();
});

// ---------------------------------------------------------------- the start
// Telegram's own bars in the page's colour. Its script may come late, or not at all in Iran: the page only waits for a
// signature to ask with
function dress() {
  const w = tg();
  if (!w) return false;
  w.ready();
  w.expand();
  if (w.isVersionAtLeast && w.isVersionAtLeast('6.1')) {
    w.setHeaderColor('#050b0a');
    w.setBackgroundColor('#050b0a');
  }
  if (/ios|macos/.test(w.platform)) S.os = 'i';
  else if (/tdesktop|weba|webk/.test(w.platform)) S.os = 'w';
  else if (w.platform === 'android') S.os = 'a';
  if (S.me) render();
  return true;
}
async function load() {
  const fail = (text) => { byId('app').innerHTML = empty('shield', 'باز نشد', text); };
  if (!initData()) return fail('این صفحه فقط از داخل ربات تلگرام باز می‌شود.');
  try {
    [S.me, S.shop] = await Promise.all([api('/tg/api/me'), api('/tg/api/shop').catch(() => null)]);
  } catch (e) {
    return fail(e.message === 'open this page from the bot' ? 'لطفاً این صفحه را دوباره از ربات باز کنید.' : 'اتصال برقرار نشد؛ کمی بعد دوباره باز کنید.');
  }
  document.title = `پنل کاربری · ${S.me.brand}`;
  if (!accountOf(S.renew)) S.renew = 0;
  // someone without an account starts in the shop
  if (S.view === 'mine' && !list().length && selling()) S.view = 'shop';
  render();
}
(async () => {
  const later = (ms) => new Promise((ok) => setTimeout(ok, ms));
  for (let i = 0; i < 16 && !initData(); i++) await later(100);
  load();
  for (let i = 0; i < 30 && !dress(); i++) await later(100);
})();
})();
