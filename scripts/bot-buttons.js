#!/usr/bin/env node
// The three buttons of the bot's «buy» menu stand under one another, and Telegram centres a button's text: they line up
// only when their texts are equally wide. Measured with the fonts of a phone's kind in a real browser, straight from the
// bot's source. Usage: node scripts/bot-buttons.js
'use strict';
const fs = require('fs');
const path = require('path');
const { chromium } = require('playwright');

const src = fs.readFileSync(path.join(__dirname, '..', 'src/bot/sales/plan.rs'), 'utf8');
const table = src.slice(src.indexOf('const SERVICES:'));
const un = (s) => s.replace(/\\u\{([0-9A-Fa-f]+)\}/g, (_, h) => String.fromCodePoint(parseInt(h, 16)));
const labels = [...table.slice(0, table.indexOf('\n];')).matchAll(/\(\s*"(basic|pro|vip)",\s*"([^"]*)"/g)].map((m) => un(m[2]));
const FONTS = ['Vazirmatn', 'Noto Sans Arabic', 'DejaVu Sans'];
const font = fs.readFileSync(path.join(__dirname, '..', 'assets/fonts/vazirmatn.woff')).toString('base64');

(async () => {
  if (labels.length !== 3) throw new Error('the three buttons were not found in sales/plan.rs: ' + labels.length);
  const b = await chromium.launch({ args: ['--no-sandbox', '--disable-gpu'] });
  const p = await b.newPage();
  await p.setContent(`<style>@font-face{font-family:Vazirmatn;src:url(data:font/woff;base64,${font})}span{white-space:pre;font-size:16px;font-weight:500}</style><div dir="rtl" id="x"></div>`);
  await p.evaluate(() => document.fonts.load('16px Vazirmatn', 'سلام'));
  const widths = (list) => p.evaluate(([l, fonts]) => fonts.map((f) => l.map((t) => {
    const s = document.createElement('span');
    s.style.fontFamily = `"${f}", sans-serif`;
    s.textContent = t;
    document.getElementById('x').replaceChildren(s);
    return Math.round(s.getBoundingClientRect().width);
  })), [list, FONTS]);
  let bad = 0;
  (await widths(labels)).forEach((w, i) => {
    const off = (Math.max(...w) - Math.min(...w)) / Math.max(...w);
    console.log(`${FONTS[i]}: ${w.join(' · ')} px, ${(off * 100).toFixed(1)}% apart`);
    if (off > 0.05) bad++;
  });
  await b.close();
  if (bad) { console.log('✕ the buttons do not line up'); process.exit(1); }
})().catch((e) => { console.error(e); process.exit(1); });
