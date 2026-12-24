// What motion.css cannot do by itself. Loaded by every Syphon window and by Setup.
(() => {
  const root = document.documentElement, DAY = 864e5;
  const remembered = () => { try { return Number(localStorage.still) || 0; } catch { return 0; } };
  if (Date.now() - remembered() < DAY) root.classList.add('still');

  /** Plays one movement; does nothing where motion is off. */
  window.play = (node, frames, ms, easing = 'cubic-bezier(.2,.8,.2,1)', delay = 0) => {
    const t = Number(getComputedStyle(root).getPropertyValue('--t'));
    return t && node ? node.animate(frames, { duration: ms * t, delay: delay * t, easing, fill: 'backwards' }) : null;
  };

  // Watches how smoothly movements are drawn. Three of the last four under about 30 frames a second
  // turns them off here and, for a day, in the other windows. One slow moment does not.
  const recent = [];
  let watching = false, next = 0;
  window.judgeMotion = gap => {
    recent.push(gap > 32); if (recent.length > 4) recent.shift();
    if (recent.filter(Boolean).length < 3) return;
    root.classList.add('still');
    try { localStorage.still = Date.now(); } catch { /* only this window, then */ }
  };
  document.addEventListener('transitionrun', () => {
    const now = performance.now();
    if (watching || now < next || document.hidden || root.classList.contains('still')) return;
    watching = true;
    let first = 0, frames = 0;
    const frame = at => {
      first ||= at;
      if (at - first < 240) { frames++; return requestAnimationFrame(frame); }
      watching = false; next = performance.now() + 1000;
      // A gap this long is a sleeping or covered window, not a slow one.
      if (at - first < 1500 && !document.hidden) judgeMotion((at - first) / frames);
    };
    requestAnimationFrame(frame);
  }, true);

  // An app, not a web page: no browser menu outside text fields, and no refresh, print, find bar and the like.
  // Only the browser's own action is stopped; Syphon's shortcuts still hear the key.
  const typing = 'textarea, input:not([type=checkbox], [type=radio], [type=button], [type=range])';
  document.addEventListener('contextmenu', e => { if (!e.target.closest?.(typing)) e.preventDefault(); }, true);
  document.addEventListener('keydown', e => {
    const key = e.key.toLowerCase(), ctrl = e.ctrlKey && !e.altKey;
    if (['f3', 'f5', 'f7', 'browserback', 'browserforward', 'browserrefresh'].includes(key) || (ctrl && 'fghjoprsu'.includes(key))
      || (e.altKey && !e.ctrlKey && ['arrowleft', 'arrowright'].includes(key))) e.preventDefault();
  }, true);

  // Something on its way out can still be seen, but no longer used.
  for (const kind of ['click', 'keydown', 'pointerdown']) document.addEventListener(kind, e => {
    if (e.target.closest?.('.sheet[hidden], .pop[hidden], [inert]')) { e.preventDefault(); e.stopImmediatePropagation(); }
  }, true);

  // Syphon's small windows fade in after they are shown, and out before they are hidden (see put_away in lib.rs).
  const win = window.__TAURI__?.window?.getCurrentWindow?.();
  if (!win || win.label === 'main') return;
  let left = 0;
  const go = gone => { left = gone ? performance.now() : 0; root.classList.toggle('gone', gone); };
  root.classList.add('gone');
  window.__TAURI__.event.listen('motion', e => { if (e.payload.label === win.label) go(e.payload.leave); });
  // Never leaves a window invisible, should that message be missed.
  for (const kind of ['focus', 'pointermove', 'keydown']) addEventListener(kind, () => {
    if (root.classList.contains('gone') && performance.now() - left > 600) go(false);
  });

  // Signals the backend once listeners are attached (receiving any queued payload) and once painted.
  let painted = false;
  window.syphonWindowPainted = (fitAfter = false) => {
    if (painted) return;
    painted = true;
    const send = () => requestAnimationFrame(() => requestAnimationFrame(() =>
      window.__TAURI__.core.invoke('popup_painted', { label: win.label }).catch(() => {})));
    if (fitAfter && typeof window.__syphonAfterFit === 'function') {
      Promise.race([window.__syphonAfterFit(), new Promise(done => setTimeout(done, 250))]).then(send, send);
    } else {
      send();
    }
  };
  window.syphonPopupReady = (onOpen, options = {}) => {
    const { invoke } = window.__TAURI__.core;
    const sendPaint = () => window.syphonWindowPainted(!!options.fit);
    window.__TAURI__.event.listen('popup-open', e => onOpen(e.payload)).then(() =>
      invoke('popup_ready', { label: win.label }).then(async res => {
        if (res?.pending) await onOpen(res.payload);
        else if (options.onEmpty) await options.onEmpty();
        sendPaint();
      }).catch(() => sendPaint())
    );
  };
})();
