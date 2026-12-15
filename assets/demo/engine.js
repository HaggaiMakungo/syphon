// A stand-in for Syphon's engine, so the floating window can run on the release page.
// The window itself is the app's own float.html; only the downloads here are made up.
(() => {
  const MB = 1024 * 1024, GB = 1024 * MB, GLOW = 8000, LEAVE = 600, HISTORY = 60, SLOTS = 2;
  const RESTART_AFTER = 48000, QUIET = 20000;

  const size = b => b >= GB ? (b / GB).toFixed(2) + ' GB' : b >= MB ? Math.round(b / MB) + ' MB' : Math.round(b / 1024) + ' KB';
  const speed = s => (s / MB).toFixed(1) + ' MB/s';
  // A wandering speed rather than a flat line: three slow waves on top of each other.
  const wave = (base, p) => t => base * (1 + .11 * Math.sin(t * .8 + p) + .06 * Math.sin(t * 2.1 + p * 3) + .035 * Math.sin(t * 4.7 + p * 7));

  const start = performance.now();
  let last = start, lastTouch = -Infinity, tally = new Map(), hidden = new Set(), seen = new Set();
  const task = (id, name, total, received, state, base, p) => ({ id, name, total, received, state, rate: wave(base, p), history: [], doneAt: 0, startedAt: -Infinity });
  const tasks = [
    task('a', 'ancient_hymnal.iso', 6.81 * GB, 3.86 * GB, 'active', 8.1 * MB, 0),
    task('b', '08 · Fourier series.mp4', 175 * MB, 124 * MB, 'active', 3.3 * MB, 2),
    task('c', 'design-kit-v4.fig', 286 * MB, 177 * MB, 'paused', 5.2 * MB, 4),
    task('d', '09 · Sampling.mp4', 212 * MB, 0, 'queued', 4.6 * MB, 5),
  ];
  // The two running downloads arrive with half a minute of graph behind them.
  for (const t of tasks.filter(t => t.state === 'active')) for (let i = HISTORY; i > 0; i--) t.history.push(t.rate(-i / 2));

  const running = () => tasks.filter(t => t.state === 'active').length;
  function fillSlots(now) {
    for (const t of tasks) if (t.state === 'queued' && running() < SLOTS) { t.state = 'active'; t.startedAt = now; }
  }

  function step(now) {
    const dt = Math.min(1, (now - last) / 1000), secs = (now - start) / 1000;
    last = now;
    for (const t of tasks) {
      const connecting = t.state === 'active' && now - t.startedAt < 1200;
      const s = t.state === 'active' && !connecting ? t.rate(secs) : 0;
      t.current = s;
      if (s) t.received = Math.min(t.total, t.received + s * dt);
      if (t.state === 'active' && t.received >= t.total) { t.state = 'done'; t.doneAt = now; tally.set(t.id, t.total); }
      t.history.push(t.state === 'active' ? s : 0);
      if (t.history.length > HISTORY) t.history.shift();
    }
    fillSlots(now);
  }

  function row(t, now) {
    const kind = t.state, fraction = kind === 'done' ? 1 : t.received / t.total, pct = Math.floor(fraction * 100) + '%';
    const connecting = kind === 'active' && now - t.startedAt < 1200;
    const age = now - t.doneAt;
    return {
      id: t.id, name: t.name, kind, fraction, problem: null, restartRequired: false, history: t.history.slice(),
      state: kind === 'done' ? 'Done' : kind === 'queued' ? 'Queued' : pct,
      headline: kind === 'done' ? 'Completed' : kind === 'queued' ? 'Queued' : kind === 'paused' ? 'Paused' : connecting ? 'Connecting…' : speed(t.current),
      meta: kind === 'done' ? 'Finished · ' + size(t.total) : kind === 'queued' ? size(t.total) + ' · waiting for a free slot' : `${size(t.received)} of ${size(t.total)} · ${pct}`,
      justDone: kind === 'done' && age < GLOW, leaving: kind === 'done' && age >= GLOW,
    };
  }

  function view() {
    const now = performance.now();
    step(now);
    if (now - start > RESTART_AFTER && now - lastTouch > QUIET) parent.postMessage({ syphon: 'restart' }, '*');
    const rows = [], newlyFinished = [];
    for (const t of tasks) {
      if (hidden.has(t.id) || (t.state === 'done' && now - t.doneAt >= GLOW + LEAVE)) continue;
      const r = row(t, now);
      if (t.state === 'done' && !seen.has(t.id)) { seen.add(t.id); newlyFinished.push({ id: t.id, name: t.name }); }
      rows.push(r);
    }
    const unfinished = tasks.filter(t => t.state !== 'done' && !hidden.has(t.id)).length;
    const total = rows.reduce((a, r) => a + (r.kind === 'active' ? r.history.at(-1) : 0), 0);
    return {
      rows, newlyFinished,
      summary: {
        speed: speed(total), active: rows.filter(r => r.kind === 'active').length, queued: rows.filter(r => r.kind === 'queued').length,
        attention: 0, allDone: tally.size > 0 && unfinished === 0, finishedCount: tally.size, finishedSize: size([...tally.values()].reduce((a, b) => a + b, 0)),
      },
    };
  }

  const NOTHING = "This is a preview, so there's no file to open.";
  function handle(m) {
    const t = tasks.find(x => x.id === m.task), now = performance.now();
    if (m.cmd !== 'float') lastTouch = now;
    switch (m.cmd) {
      case 'float': return view();
      case 'float-primary':
        if (t?.state === 'active') { t.state = 'paused'; fillSlots(now); }
        else if (t?.state === 'paused') { t.state = running() < SLOTS ? 'active' : 'queued'; t.startedAt = now; }
        return null;
      case 'float-hide': hidden.add(m.task); return null;
      case 'float-restore': hidden.delete(m.task); return null;
      case 'remove': { const i = tasks.indexOf(t); if (i >= 0) tasks.splice(i, 1); fillSlots(now); return null; }
      case 'open': case 'open-downloads': throw NOTHING;
      default: return null;
    }
  }

  const tell = (what, extra) => parent.postMessage({ syphon: what, ...extra }, '*');
  window.__TAURI__ = {
    core: {
      invoke: async (command, args) => {
        if (command === 'engine_call') {
          const message = JSON.parse(args.line);
          try { return JSON.stringify({ ok: true, result: handle(message) }); }
          catch (error) { return JSON.stringify({ ok: false, error }); }
        }
        lastTouch = performance.now();
        if (command === 'float_compact') tell('compact', { compact: args.compact });
        if (command === 'float_hide') tell('close');
        return null;
      },
    },
    event: { listen: async () => () => {} },
  };
  addEventListener('pointermove', () => { lastTouch = performance.now(); });
})();
