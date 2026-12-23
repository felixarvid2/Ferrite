// Ferrite: zoom a fullscreen video and keep the zoom.
//
// In fullscreen, pinching with two fingers (Android, touch screens) or
// Ctrl + mouse wheel / touchpad pinch (desktop) zooms the video itself, not
// the page, like "pinch to zoom" in the YouTube app. Two fingers also move the
// zoomed picture. The zoom stays when the fingers are lifted, for the next
// video and the next time a video goes fullscreen on the same site (stored in
// the site's localStorage). Near 1x it snaps back to the whole picture and near
// "fill" it snaps to exactly filling the screen. The player's own controls are
// not zoomed. Shared by the desktop browser (inject.rs) and Android
// (BrowserActivity), injected at document start in every frame.
(() => {
  'use strict';
  const FLAG = Symbol.for('ferrite.videoZoom');
  if (window[FLAG] || !/^https?:$/.test(location.protocol)) return;
  window[FLAG] = true;

  const KEY = 'ferrite.videoZoom';
  const ATTR = 'data-ferrite-zoom';
  const MAX = 5;
  const SNAP = 0.06;

  let saved = 1;
  try {
    const v = parseFloat(localStorage.getItem(KEY));
    if (v >= 1 && v <= MAX) saved = v;
  } catch (_) { /* storage blocked */ }

  // Current zoom of the active fullscreen video: scale and offset in px.
  let s = 1, x = 0, y = 0;
  let video = null;
  let style = null;
  let gesture = null; // {d0, mx0, my0, s0, x0, y0}
  let swallow = false; // eat events until every finger is up
  let label = null, labelTimer = 0;

  const fsElement = () => document.fullscreenElement || document.webkitFullscreenElement || null;

  // The largest video in the fullscreen element, if it covers at least half of it.
  function findVideo() {
    const fs = fsElement();
    if (!fs) return null;
    const list = fs.tagName === 'VIDEO' ? [fs] : Array.from(fs.querySelectorAll('video'));
    let best = null, area = 0;
    for (const v of list) {
      const a = v.offsetWidth * v.offsetHeight;
      if (a > area) { best = v; area = a; }
    }
    const fa = Math.max(1, fs.clientWidth * fs.clientHeight || innerWidth * innerHeight);
    return best && area >= fa * 0.5 ? best : null;
  }

  // Size of the picture inside the element (object-fit: contain) and of the box.
  function geometry(v) {
    const bw = v.offsetWidth || 1, bh = v.offsetHeight || 1;
    const vw = v.videoWidth, vh = v.videoHeight;
    if (!vw || !vh) return { bw, bh, cw: bw, ch: bh, fill: 1 };
    const r = Math.min(bw / vw, bh / vh);
    const cw = vw * r, ch = vh * r;
    return { bw, bh, cw, ch, fill: Math.min(MAX, Math.max(bw / cw, bh / ch)) };
  }

  function clamp() {
    if (!video) return;
    const g = geometry(video);
    const lx = Math.max(0, (s * g.cw - g.bw) / 2), ly = Math.max(0, (s * g.ch - g.bh) / 2);
    x = Math.min(lx, Math.max(-lx, x));
    y = Math.min(ly, Math.max(-ly, y));
  }

  function render() {
    if (!style) {
      style = document.createElement('style');
      style.setAttribute('data-ferrite', 'video-zoom');
    }
    if (!style.isConnected) (document.head || document.documentElement).appendChild(style);
    style.textContent = s === 1 && x === 0 && y === 0 ? '' :
      `video[${ATTR}]{transform:translate(${x}px,${y}px) scale(${s})!important;` +
      `transform-origin:50% 50%!important}`;
  }

  function attach() {
    const v = findVideo();
    if (v === video) return;
    if (video) video.removeAttribute(ATTR);
    video = v;
    if (!video) return;
    video.setAttribute(ATTR, '');
    s = saved; x = 0; y = 0;
    clamp();
    render();
  }

  function detach() {
    if (video) video.removeAttribute(ATTR);
    video = null;
    gesture = null;
    s = 1; x = 0; y = 0;
    if (style) style.textContent = '';
  }

  function onFullscreen() {
    if (fsElement()) attach(); else detach();
  }

  function show(text) {
    const fs = fsElement();
    if (!fs) return;
    if (!label) {
      label = document.createElement('div');
      label.setAttribute('data-ferrite', 'video-zoom-label');
      label.style.cssText = 'position:fixed;left:50%;top:12%;transform:translateX(-50%);' +
        'z-index:2147483647;pointer-events:none;padding:6px 14px;border-radius:16px;' +
        'background:rgba(0,0,0,.65);color:#fff;font:500 14px/1.4 system-ui,sans-serif;' +
        'transition:opacity .25s;opacity:0';
    }
    if (label.parentNode !== fs) fs.appendChild(label);
    label.textContent = text;
    label.style.opacity = '1';
    clearTimeout(labelTimer);
    labelTimer = setTimeout(() => { if (label) label.style.opacity = '0'; }, 900);
  }

  function describe(fill) {
    if (s === 1) return 'Original';
    if (Math.abs(s - fill) < 1e-6) return 'Zoomed to fill';
    return s.toFixed(1) + '\u00d7';
  }

  // Zoom to `ns` keeping the picture point under (mx, my) (relative to the box centre) in place.
  function zoomAt(ns, mx, my, s0, x0, y0) {
    const px = (mx - x0) / s0, py = (my - y0) / s0;
    s = Math.min(MAX, Math.max(1, ns));
    x = mx - s * px;
    y = my - s * py;
    clamp();
    render();
  }

  function finish() {
    if (!video) return;
    const { fill } = geometry(video);
    if (Math.abs(s - 1) < SNAP) { s = 1; x = 0; y = 0; }
    else if (fill > 1 && Math.abs(s - fill) / fill < SNAP) s = fill;
    clamp();
    render();
    saved = s;
    try { localStorage.setItem(KEY, String(s)); } catch (_) { /* storage blocked */ }
    show(describe(fill));
  }

  function centreOffset(cx, cy) {
    const r = video.getBoundingClientRect();
    return [cx - (r.left + r.width / 2) + x, cy - (r.top + r.height / 2) + y];
  }

  // --- touch: two fingers zoom and move ---------------------------------
  function stop(e) {
    e.stopImmediatePropagation();
    if (e.cancelable) e.preventDefault();
  }

  function begin(e) {
    if (!video || !video.isConnected) attach();
    if (!video) return false;
    const [a, b] = e.touches;
    const [mx, my] = centreOffset((a.clientX + b.clientX) / 2, (a.clientY + b.clientY) / 2);
    gesture = { d0: Math.hypot(a.clientX - b.clientX, a.clientY - b.clientY) || 1, mx0: mx, my0: my, s0: s, x0: x, y0: y };
    return true;
  }

  addEventListener('touchstart', (e) => {
    if (!fsElement()) return;
    if (e.touches.length >= 2 && begin(e)) { swallow = true; stop(e); return; }
    if (swallow) stop(e);
  }, { capture: true, passive: false });

  addEventListener('touchmove', (e) => {
    if (!swallow) return;
    stop(e);
    if (!gesture || e.touches.length < 2 || !video) return;
    const [a, b] = e.touches;
    const d = Math.hypot(a.clientX - b.clientX, a.clientY - b.clientY) || 1;
    const [mx, my] = centreOffset((a.clientX + b.clientX) / 2, (a.clientY + b.clientY) / 2);
    const g = gesture;
    // Scale by the change in finger distance, and keep the picture point that
    // was under the fingers' midpoint at the start under the midpoint now.
    s = Math.min(MAX, Math.max(1, g.s0 * d / g.d0));
    const px = (g.mx0 - g.x0) / g.s0, py = (g.my0 - g.y0) / g.s0;
    x = mx - s * px; y = my - s * py;
    clamp();
    render();
  }, { capture: true, passive: false });

  const end = (e) => {
    if (!swallow) return;
    stop(e);
    if (gesture && e.touches.length < 2) { gesture = null; finish(); }
    if (e.touches.length === 0) swallow = false;
  };
  addEventListener('touchend', end, { capture: true, passive: false });
  addEventListener('touchcancel', end, { capture: true, passive: false });

  // Pointer and click events of the gesture's fingers must not reach the player
  // (a tap there shows the controls or pauses).
  for (const type of ['pointerdown', 'pointermove', 'pointerup', 'pointercancel', 'click', 'dblclick', 'contextmenu']) {
    addEventListener(type, (e) => {
      if (swallow && (e.pointerType === undefined || e.pointerType === 'touch')) e.stopImmediatePropagation();
    }, { capture: true });
  }

  // --- desktop: Ctrl + wheel, touchpad pinch ------------------------------
  let wheelTimer = 0;
  addEventListener('wheel', (e) => {
    if (!e.ctrlKey || !fsElement()) return;
    if (!video || !video.isConnected) attach();
    if (!video) return;
    stop(e);
    const [mx, my] = centreOffset(e.clientX, e.clientY);
    // A mouse wheel notch (deltaY ~100) is about 1.23x; touchpad pinches send small deltas.
    const step = Math.exp(-Math.max(-25, Math.min(25, e.deltaY)) / 120);
    zoomAt(s * step, mx, my, s, x, y);
    clearTimeout(wheelTimer);
    wheelTimer = setTimeout(finish, 250);
  }, { capture: true, passive: false });

  document.addEventListener('fullscreenchange', onFullscreen, true);
  document.addEventListener('webkitfullscreenchange', onFullscreen, true);
  addEventListener('resize', () => { if (video) { clamp(); render(); } });
  // A new video (YouTube reuses the element, other players replace it).
  document.addEventListener('loadedmetadata', () => {
    if (!fsElement()) return;
    if (!video || !video.isConnected) attach(); else { clamp(); render(); }
  }, true);
})();
