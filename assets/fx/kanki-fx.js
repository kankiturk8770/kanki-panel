/* Kanki FX (3.79), shared by the mini app (/tg/) and the browser's subscription page (/sub/…):
   - the ambient music: /assets/kanki-ambient.mp3 (57 s seamless loop, -16 LUFS) on one <audio>, volume 0.30 with a
     400 ms fade, the choice kept in localStorage «kk_snd»; muted by default (3.81): it plays only after the speaker is
     tapped (kk_snd = '1'), then on later visits at once when the browser allows it, else on the first tap (never an
     unhandled promise, never an AudioContext before a gesture);
   - --beat (0..1) on <html>: the music's bass through an AnalyserNode (fftSize 64), a slow breathing wave while muted,
     paused, blocked or without Web Audio; it drives the aurora, the card edges and the emblem's halo (CSS, opacity and
     transform only);
   - 28 luminous motes on one fixed canvas behind the glass (DPR at most 1.5, no pointer events), brighter and a little
     faster on a beat, tinted by tint();
   - the K shield loops (video.kfx-logo): paused while the page is hidden or with prefers-reduced-motion (the poster).
   Everything stops while the page is hidden. API: KankiFX.init({btn, active}) → {state, tint, away, back, halt}. */
(function () {
  'use strict';
  var RM = window.matchMedia ? window.matchMedia('(prefers-reduced-motion: reduce)') : { matches: false };
  var VOL = 0.30, FADE = 0.4, N = 28, SRC = '/assets/kanki-ambient.mp3', KEY = 'kk_snd';
  var F = { on: true, want: false, playing: false, blocked: false, aborted: 0, err: '', ctx: null, gain: null, an: null, bins: null,
    el: null, beat: 0.3, shown: -1, lvl: 0, avg: 0, env: 0, peak: 0.2, tint: '#34d399', raf: 0, cv: null, cx: null, spr: null,
    mot: [], dpr: 1, w: 0, h: 0, last: 0, vids: [], btn: null, opt: {}, ramp: 0, started: false };

  function note(where, e) { F.err = where + ': ' + ((e && (e.name || e.message)) || String(e)); }
  function store(v) { try { localStorage.setItem(KEY, v ? '1' : '0'); } catch (e) { note('storage', e); } }
  function stored() { try { return localStorage.getItem(KEY); } catch (e) { note('storage', e); return null; } }
  // in front: the page is shown and (in Telegram) the mini app is active
  function fg() { return !document.hidden && !(F.opt.active && F.opt.active() === false); }

  // ---------------------------------------------------------------- music
  function audio() {
    if (F.el) return F.el;
    var a = new Audio();
    a.loop = true;
    a.preload = F.on ? 'auto' : 'none';
    a.setAttribute('playsinline', '');
    a.src = SRC;
    // paused by the system (a call, another player): it comes back with the page
    a.addEventListener('pause', function () { if (F.playing) { F.playing = false; F.want = true; pill(); } });
    a.addEventListener('error', function () { note('media', a.error ? 'code ' + a.error.code : 'load'); F.playing = false; pill(); });
    F.el = a;
    return a;
  }
  // the Web Audio graph (made inside a tap, so it runs at once): element → analyser → gain → speakers
  function graph() {
    if (F.ctx && F.ctx.state !== 'closed') return F.ctx;
    var Ctor = window.AudioContext || window.webkitAudioContext;
    if (!Ctor) return null;
    try {
      var c = new Ctor(), s = c.createMediaElementSource(audio()), an = c.createAnalyser(), g = c.createGain();
      an.fftSize = 64; an.smoothingTimeConstant = 0.55;
      g.gain.value = F.playing ? Math.max(0.0001, audio().volume) : 0.0001;
      audio().volume = 1;
      s.connect(an); an.connect(g); g.connect(c.destination);
      F.ctx = c; F.an = an; F.gain = g; F.bins = new Uint8Array(an.frequencyBinCount);
      return c;
    } catch (e) { note('audio', e); return null; }
  }
  function level() { return F.gain ? F.gain.gain.value : F.el ? F.el.volume : 0; }
  // one fade (ms): on the gain when the graph exists, else on the element's volume (iOS keeps that at 1)
  function fadeTo(v, sec, done) {
    if (F.ramp) { cancelAnimationFrame(F.ramp); F.ramp = 0; }
    if (F.gain && F.ctx) {
      var g = F.gain.gain, t = F.ctx.currentTime;
      g.cancelScheduledValues(t); g.setValueAtTime(Math.max(0.0001, g.value), t); g.linearRampToValueAtTime(Math.max(0.0001, v), t + sec);
      if (done) setTimeout(done, sec * 1000 + 20);
      return;
    }
    var a = audio(), from = a.volume, t0 = performance.now();
    (function step(now) {
      var k = Math.min(1, (now - t0) / (sec * 1000));
      a.volume = Math.max(0, Math.min(1, from + (v - from) * k));
      if (k < 1) F.ramp = requestAnimationFrame(step); else { F.ramp = 0; if (done) done(); }
    })(t0);
    if (document.hidden && done) { a.volume = v; done(); }
  }
  function play(gesture) {
    if (!F.on || !fg()) return;
    F.want = true;
    var a = audio();
    if (gesture) graph();
    if (F.ctx && F.ctx.state === 'suspended') F.ctx.resume().catch(function (e) { note('resume', e); });
    if (F.playing && !a.paused) { fadeTo(VOL, FADE); return; }
    if (!F.gain) a.volume = 0;
    var p;
    try { p = a.play(); } catch (e) { note('play', e); return; }
    if (p && p.then) p.then(function () {
      F.playing = true; F.blocked = false; F.started = true;
      if (!F.on || !fg()) return halt(false);
      fadeTo(VOL, FADE); pill(); loop();
    }, function (e) {
      // autoplay refused: the first tap plays it; a pause() that came first is not an error
      if (e && e.name === 'NotAllowedError') F.blocked = true; else if (e && e.name === 'AbortError') F.aborted++; else note('play', e);
      pill();
    });
  }
  // stops: a 400 ms fade on a tap, 60 ms when the page goes away; `hard` closes the graph for good («بستن»)
  function halt(hard, sec) {
    var a = F.el;
    F.playing = false;
    if (hard) {
      if (a) { a.pause(); a.volume = 0; }
      if (F.ctx && F.ctx.state !== 'closed') F.ctx.close().catch(function (e) { note('close', e); });
      F.ctx = null; F.gain = null; F.an = null;
      pill(); return;
    }
    if (!a) return pill();
    fadeTo(0, sec == null ? FADE : sec, function () {
      if (F.playing) return;
      a.pause();
      if (F.ctx && F.ctx.state === 'running') F.ctx.suspend().catch(function (e) { note('suspend', e); });
    });
    pill();
  }
  // the page or the app went away (hidden, blurred, Telegram deactivated): the music stops in 60 ms and comes back
  function away() { if (F.playing) F.want = true; halt(false, 0.06); }
  function back() { if (F.on && F.want && fg()) play(false); loop(); }

  // the toggle: a speaker with waves while it plays (a steady glow), a speaker with a slash when muted
  var SPK = '<path d="M4 9.5h3.4L12 5.6v12.8l-4.6-3.9H4z" fill="currentColor" fill-opacity=".18"/>';
  function pill() {
    var b = F.btn; if (!b) return;
    b.innerHTML = '<svg class="i" viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round">' + SPK +
      (F.on ? '<path d="M15.5 9.2a4 4 0 0 1 0 5.6"/><path d="M18.3 6.6a7.6 7.6 0 0 1 0 10.8"/>' : '<path d="M16 9.5l5 5M21 9.5l-5 5"/>') + '</svg>';
    b.classList.toggle('on', F.playing); b.classList.toggle('off', !F.on);
    b.setAttribute('aria-pressed', String(F.on)); b.setAttribute('aria-label', F.on ? 'موسیقی: روشن' : 'موسیقی: خاموش');
  }

  // ---------------------------------------------------------------- the beat
  function beatNow(t) {
    var b;
    if (F.playing && F.an && F.ctx && F.ctx.state === 'running') {
      F.an.getByteFrequencyData(F.bins);
      var s = 0; for (var i = 1; i < 5; i++) s += F.bins[i];
      var x = s / 4 / 255;
      F.peak = Math.max(x, F.peak * 0.997, 0.08);
      F.avg = F.avg * 0.95 + x * 0.05;
      F.env = Math.max(Math.min(1, Math.max(0, x - F.avg * 1.02) * 7), F.env * 0.9);
      b = Math.min(1, 0.4 * (x / F.peak) + 0.6 * F.env);
    } else {
      // breathing: one slow wave every 5.2 s
      b = 0.28 + 0.22 * (0.5 + 0.5 * Math.sin(t / 1000 * 2 * Math.PI / 5.2));
    }
    F.beat += (b - F.beat) * (b > F.beat ? 0.45 : 0.1);
    var q = Math.round(F.beat * 100);
    if (q !== F.shown) { F.shown = q; document.documentElement.style.setProperty('--beat', (q / 100).toFixed(2)); }
  }

  // ---------------------------------------------------------------- the motes
  function sprite() {
    var c = document.createElement('canvas'); c.width = c.height = 32;
    var x = c.getContext('2d'), g = x.createRadialGradient(16, 16, 0, 16, 16, 16);
    g.addColorStop(0, 'rgba(255,255,255,.95)'); g.addColorStop(0.18, F.tint); g.addColorStop(0.5, F.tint + '55'); g.addColorStop(1, F.tint + '00');
    x.fillStyle = g; x.fillRect(0, 0, 32, 32);
    F.spr = c;
  }
  function mote(fresh) {
    return { x: Math.random() * F.w, y: fresh ? Math.random() * F.h : F.h + 10 + Math.random() * 40, r: 0.7 + Math.random() * 1.5,
      vy: 7 + Math.random() * 14, vx: (Math.random() - 0.5) * 7, ph: Math.random() * 6.28, a: 0.3 + Math.random() * 0.5 };
  }
  function size() {
    if (!F.cv) return;
    F.dpr = Math.min(1.5, window.devicePixelRatio || 1);
    F.w = window.innerWidth; F.h = window.innerHeight;
    F.cv.width = Math.round(F.w * F.dpr); F.cv.height = Math.round(F.h * F.dpr);
    F.cx.setTransform(F.dpr, 0, 0, F.dpr, 0, 0);
    if (!F.mot.length) for (var i = 0; i < N; i++) F.mot.push(mote(true));
  }
  function draw(t) {
    var dt = Math.min(0.05, F.last ? (t - F.last) / 1000 : 0.016); F.last = t;
    var x = F.cx, sp = 1 + F.beat * 0.9, al = 0.5 + F.beat * 0.75;
    x.clearRect(0, 0, F.w, F.h);
    x.globalCompositeOperation = 'lighter';
    for (var i = 0; i < F.mot.length; i++) {
      var m = F.mot[i];
      m.y -= m.vy * sp * dt; m.x += (m.vx + Math.sin(t / 1400 + m.ph) * 4) * dt;
      if (m.y < -12 || m.x < -12 || m.x > F.w + 12) { F.mot[i] = m = mote(false); }
      var s = m.r * 7 * (0.85 + F.beat * 0.35);
      x.globalAlpha = Math.min(1, m.a * al * (0.75 + 0.25 * Math.sin(t / 900 + m.ph)));
      x.drawImage(F.spr, m.x - s / 2, m.y - s / 2, s, s);
    }
    x.globalAlpha = 1; x.globalCompositeOperation = 'source-over';
  }
  function frame(t) {
    F.raf = 0;
    if (document.hidden || RM.matches) return;
    beatNow(t);
    if (F.cx) draw(t);
    F.raf = requestAnimationFrame(frame);
  }
  function loop() { if (!F.raf && !document.hidden && !RM.matches) { F.last = 0; F.raf = requestAnimationFrame(frame); } }

  // ---------------------------------------------------------------- the emblem
  function vids(go) {
    F.vids.forEach(function (v) {
      if (!go || RM.matches) { if (!v.paused) v.pause(); if (RM.matches && v.currentTime) v.currentTime = 0; return; }
      // a browser without H.264 keeps the poster (the first frame): not an error of the page
      if (v.paused && !v.dataset.still) { var p = v.play(); if (p && p.catch) p.catch(function (e) { if (e && e.name === 'NotSupportedError') v.dataset.still = '1'; else if (!e || e.name !== 'AbortError') note('logo', e); }); }
    });
  }

  function tint(c) {
    if (!/^#[0-9a-fA-F]{6}$/.test(c || '') || c === F.tint) return;
    F.tint = c; document.documentElement.style.setProperty('--tint', c);
    if (F.cx) sprite();
  }

  function init(opt) {
    F.opt = opt || {};
    var s = stored(); F.on = s === '1';
    F.btn = F.opt.btn || null;
    F.vids = Array.prototype.slice.call(document.querySelectorAll('video.kfx-logo'));
    F.vids.forEach(function (v) { v.muted = true; if (RM.matches) { v.removeAttribute('autoplay'); v.preload = 'none'; } });
    vids(!document.hidden);
    document.documentElement.style.setProperty('--beat', RM.matches ? '0.35' : '0.30');
    document.documentElement.style.setProperty('--tint', F.tint);
    if (!RM.matches) {
      var cv = document.createElement('canvas');
      cv.className = 'kfx-motes'; cv.setAttribute('aria-hidden', 'true');
      document.body.insertBefore(cv, document.body.firstChild);
      F.cv = cv; F.cx = cv.getContext('2d');
      if (F.cx) { sprite(); size(); window.addEventListener('resize', size, { passive: true }); } else { F.cv = null; }
    }
    pill();
    if (F.btn) F.btn.addEventListener('click', function () {
      F.on = !F.on; store(F.on);
      if (F.on) play(true); else { F.want = false; halt(false); }
    });
    // the first tap anywhere (not on the toggle or «بستن») starts the music the browser held back
    var first = function (e) {
      if (F.started && F.ctx) return off();
      var t = e.target;
      if (t && t.closest && t.closest('[data-kfx-skip]')) return;
      if (t && F.btn && (t === F.btn || F.btn.contains(t))) return;
      if (F.on) play(true);
    };
    var evs = ['pointerdown', 'touchend', 'keydown'];
    function off() { evs.forEach(function (k) { document.removeEventListener(k, first, true); }); }
    evs.forEach(function (k) { document.addEventListener(k, first, { capture: true, passive: true }); });
    document.addEventListener('visibilitychange', function () { vids(!document.hidden); if (document.hidden) away(); else back(); });
    window.addEventListener('pagehide', function () { halt(true); });
    if (RM.addEventListener) RM.addEventListener('change', function () { vids(!document.hidden); if (RM.matches && F.cv) F.cv.style.display = 'none'; loop(); });
    if (F.on) play(false);
    loop();
    return api;
  }
  var api = {
    init: init, tint: tint, away: away, back: back, halt: halt, play: play,
    state: function () {
      return { on: F.on, live: F.playing, want: F.want, blocked: F.blocked, ctx: F.ctx ? F.ctx.state : 'none', gain: level(),
        beat: +F.beat.toFixed(3), motes: F.cv ? F.mot.length : 0, dpr: F.dpr, raf: !!F.raf, rm: !!RM.matches, src: F.el ? F.el.currentSrc || F.el.src : '',
        paused: F.el ? F.el.paused : true, logos: F.vids.length, logoPlaying: F.vids.filter(function (v) { return !v.paused; }).length, err: F.err };
    }
  };
  window.KankiFX = api;
})();
