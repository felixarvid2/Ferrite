// Ferrite for Android: media playback in the page <-> the app.
//
// Reports to the app whether this frame plays audio or video (for background
// play, the media notification and picture-in-picture), and takes commands from
// it: play, pause, seek, and picture-in-picture layout (the playing video over
// the whole window, nothing else shown). `ferriteMedia` is the
// WebMessageListener object the app adds to every frame; messages are JSON.
//
// With background play on, YouTube is told the page stays visible: it pauses
// itself when the page is hidden (app in the background, screen off). The app
// decides whether playback really continues.
(() => {
  'use strict';
  const port = window.ferriteMedia;
  const FLAG = Symbol.for('ferrite.mediaBridge');
  if (!port || window[FLAG]) return;
  window[FLAG] = true;

  let keepVisible = false;
  if (/(^|\.)(youtube\.com|youtube-nocookie\.com)$/.test(location.hostname)) {
    const P = Document.prototype;
    for (const [name, value] of [['hidden', false], ['webkitHidden', false],
      ['visibilityState', 'visible'], ['webkitVisibilityState', 'visible']]) {
      const d = Object.getOwnPropertyDescriptor(P, name);
      if (!d || !d.get || !d.configurable) continue;
      const get = d.get;
      Object.defineProperty(P, name, {
        configurable: true, enumerable: d.enumerable,
        get() { return keepVisible ? value : get.call(this); },
      });
    }
    for (const t of ['visibilitychange', 'webkitvisibilitychange']) {
      addEventListener(t, (e) => { if (keepVisible) e.stopImmediatePropagation(); }, true);
    }
  }

  // --- state ---------------------------------------------------------------
  let current = null; // the element this frame reports on
  let last = '';

  function send(obj) {
    try { port.postMessage(JSON.stringify(obj)); } catch (_) { /* frame going away */ }
  }

  function report() {
    const m = current;
    const s = m ? {
      playing: !m.paused && !m.ended,
      audible: !m.muted && m.volume > 0,
      video: m.tagName === 'VIDEO' && m.videoWidth > 0,
      w: m.videoWidth || 0,
      h: m.videoHeight || 0,
    } : { playing: false, audible: false, video: false, w: 0, h: 0 };
    const j = JSON.stringify(s);
    if (j === last) return;
    last = j;
    send(s);
  }

  function onMedia(e) {
    const m = e.target;
    if (!(m instanceof HTMLMediaElement)) return;
    if (e.type === 'play' || e.type === 'playing' || !current) {
      if (m !== current && pipOn) pip(false);
      current = m;
    } else if (m !== current) {
      return;
    }
    report();
  }
  for (const t of ['play', 'playing', 'pause', 'ended', 'volumechange', 'loadedmetadata', 'resize', 'emptied']) {
    document.addEventListener(t, onMedia, true);
  }

  // --- picture-in-picture layout -------------------------------------------
  const PIP = 'data-ferrite-pip';
  const ANC = 'data-ferrite-pip-ancestor';
  let pipOn = false;
  let pipStyle = null;

  function pip(on) {
    for (const el of document.querySelectorAll(`[${PIP}],[${ANC}]`)) {
      el.removeAttribute(PIP);
      el.removeAttribute(ANC);
    }
    pipOn = false;
    if (pipStyle) pipStyle.textContent = '';
    const v = current;
    if (!on || !v || v.tagName !== 'VIDEO') return;
    pipOn = true;
    v.setAttribute(PIP, '');
    document.documentElement.setAttribute(PIP, '');
    // Ancestors must not clip the video or make `position: fixed` relative to them.
    for (let el = v.parentElement; el && el !== document.documentElement; el = el.parentElement) el.setAttribute(ANC, '');
    if (!pipStyle) {
      pipStyle = document.createElement('style');
      pipStyle.setAttribute('data-ferrite', 'pip');
    }
    if (!pipStyle.isConnected) (document.head || document.documentElement).appendChild(pipStyle);
    pipStyle.textContent =
      `html[${PIP}],html[${PIP}] body{overflow:hidden!important;background:#000!important}` +
      `html[${PIP}] body{visibility:hidden!important}` +
      `html[${PIP}] [${ANC}]{transform:none!important;filter:none!important;perspective:none!important;` +
      `contain:none!important;will-change:auto!important;overflow:visible!important;clip-path:none!important}` +
      `html[${PIP}] video[${PIP}]{visibility:visible!important;position:fixed!important;left:0!important;top:0!important;` +
      `right:auto!important;bottom:auto!important;width:100vw!important;height:100vh!important;max-width:none!important;` +
      `max-height:none!important;margin:0!important;transform:none!important;object-fit:contain!important;` +
      `z-index:2147483647!important;background:#000!important}`;
  }

  // --- commands from the app -----------------------------------------------
  port.addEventListener('message', (e) => {
    let c;
    try { c = JSON.parse(e.data); } catch (_) { return; }
    const m = current;
    switch (c && c.cmd) {
      case 'config': keepVisible = c.background === true; break;
      case 'play': if (m) m.play().catch(() => {}); break;
      case 'pause': if (m) m.pause(); break;
      case 'seek':
        if (m && Number.isFinite(m.duration)) {
          m.currentTime = Math.max(0, Math.min(m.duration, m.currentTime + (Number(c.by) || 0)));
        }
        break;
      case 'pip': pip(c.on === true); break;
    }
  });

  // The first message gives the app this frame's reply channel (and it answers with config).
  send({ hello: true });
})();
