const { invoke } = window.__TAURI__.core;
const el = id => document.getElementById(id);
const safe = text => String(text ?? '').replace(/[&<>"]/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]));

const TICK = '<svg viewBox="0 0 12 12"><path d="M2.5 6.5l2.4 2.4L9.5 3.5"/></svg>';
const GLOBE = '<svg viewBox="0 0 16 16"><circle cx="8" cy="8" r="5.5"/><path d="M2.5 8h11M8 2.5c2 2 2 9 0 11M8 2.5c-2 2-2 9 0 11"/></svg>';
const BOOK = '<svg viewBox="0 0 16 16"><path d="M3 3.5h4a1 1 0 011 1V13a1 1 0 00-1-1H3zM13 3.5H9a1 1 0 00-1 1V13a1 1 0 011-1h4z"/></svg>';
const LOGO = '<img class="logo" src="shared/brand/ribbon.png" alt="">';
const RING = 2 * Math.PI * 22;
const RINGS = id => `<svg width="54" height="54" viewBox="0 0 54 54"><circle cx="27" cy="27" r="22" fill="none" stroke="#ffffff1c" stroke-width="6"/><circle ${id} class="arc" cx="27" cy="27" r="22" fill="none" stroke="#bcadff" stroke-width="6" stroke-linecap="round" stroke-dasharray="${RING}" transform="rotate(-90 27 27)"/></svg>`;

// kind: fresh, update, repair, or older (replacing the C# app's copy).
let drawn = '', info, view = '', kind = 'fresh', picked = 0, target = null;
let folder = '', touched = false, all = false, desktop = true, dropOlder = true, showBrowser = false, freeText = '';
let problem = '', busy = false, percent = 0, doing = '', cleaned = 0, why = '', browser = 'Chrome', said = '', opened = false;

const RAILS = {
  fresh: ['Welcome', 'Location', 'Install', 'Browser', 'Finish'],
  update: ['Manage', 'Review', 'Update', 'Finish'],
  repair: ['Manage', 'Review', 'Repair', 'Finish'],
  older: ['Manage', 'Review', 'Update', 'Browser', 'Finish'],
  cleanup: ['Review', 'Clean up', 'Finish'],
  remove: ['Confirm removal', 'Removing', 'Done'],
};
const AT = { welcome: 0, manage: 0, location: 1, install: 2, stopped: 2, cancelled: 2, browser: 3, guide: 3, cleanup: 0, cleaned: 2, uninstall: 0, removing: 1, removed: 2 };
const TITLES = { manage: 'Manage Syphon', uninstall: 'Uninstall Syphon', removing: 'Uninstall Syphon', removed: 'Uninstall Syphon', guide: 'Connect your browser' };
// Heading while reviewing, while working, when done, and the button that starts it.
const WORDS = {
  fresh: ['Installation location', 'Installing Syphon', 'Installation complete', 'Install'],
  update: ['Upgrade or reinstall Syphon', 'Updating Syphon', 'Syphon has been updated', 'Upgrade / reinstall'],
  repair: ['Repair Syphon', 'Repairing Syphon', 'Syphon has been repaired', 'Repair'],
};
WORDS.older = WORDS.update;
const RUNNING = /still running/, WAITING = 'Waiting for Syphon to save its downloads and close…', CLOSED = 'Syphon has closed. You can continue.';
const CANCELLING = 'Cancelling safely…';

const button = (text, act, look = '', off = false) => `<button type="button" class="pill ${look}" data-do="${act}" ${off ? 'disabled' : ''} ${/pri|dn/.test(look) ? 'style="padding:0 18px"' : ''}>${text}</button>`;
const main = (text, act, off) => button(text, act, 'pri', off);
const gap = '<span class="spc"></span>';
const check = (act, on, text, note, off) => `<button type="button" class="chk" role="checkbox" aria-checked="${on}" data-do="${act}" ${off ? 'disabled' : ''}><span class="cb">${TICK}</span><span><b>${text}</b>${note ? `<small>${note}</small>` : ''}</span></button>`;
// The screens fill the window, so a message takes the place of the explanations (see .tight).
const failure = () => problem ? `<div class="err${problem === WAITING || problem === CLOSED ? ' calm' : ''}" role="alert"><span>${safe(problem)}</span>${RUNNING.test(problem) ? button('Close Syphon', 'close-syphon', '', busy) : ''}</div>` : '';
const banner = (look, mark, title, text) => `<div class="banner2 ${look}"><span class="ic">${mark}</span><span><b>${title}</b><small>${text}</small></span></div>`;
const amount = bytes => bytes >= 1073741824 ? `${(bytes / 1073741824).toFixed(1)} GB` : `${Math.round(bytes / 1048576)} MB`;
const kept = () => kind === 'update' || kind === 'repair';
const taskStep = () => percent < 88 ? 0 : percent < 95 ? 1 : percent < 100 ? 2 : 3;

const VIEWS = {
  welcome: () => [
    `<h3>Welcome to Syphon</h3><p>Set up your download workspace.</p><div class="facts"><div class="fact"><i></i>Installs to your user folder, no administrator needed</div><div class="fact"><i></i>Adds the browser connection for Chrome, Edge and Opera</div><div class="fact"><i></i>Your downloads stay in your own folders</div></div>`,
    button('Cancel', 'close', 'ghost') + gap + main('Continue', 'location')],

  location() {
    const fresh = kind === 'fresh';
    const lines = [`<h3 class="${fresh ? '' : 'long'}">${WORDS[kind][0]}</h3><p class="aside">${fresh ? 'Syphon installs here. Keep the default or choose another folder.' : `Installed: ${safe(target.version)} · Package: ${safe(info.version)}`}</p>`,
      `<div class="field2"><input id="folder" value="${safe(folder)}" aria-label="Installation folder" spellcheck="false" ${kept() ? 'readonly' : ''}>${kept() ? '' : button('Browse…', 'browse')}</div>`,
      `<p class="space" id="space">${kept() ? 'The existing installation folder and browser connection will be kept.' : freeText || '&nbsp;'}</p>`];
    if (!kept()) lines.push(check('all', all, 'Install Syphon for all users', 'Needs administrator approval.'));
    if (kind === 'older') lines.push(check('drop', dropOlder, 'Uninstall the older version afterwards', 'Your downloads and settings are preserved.'));
    lines.push(check('desktop', desktop, 'Create a desktop shortcut', '', kind === 'repair'));
    return [lines.join('') + failure(), button('Back', 'back', 'ghost', busy) + gap + main(WORDS[kind][3], 'install', busy)];
  },

  install: () => [
    `<h3>${WORDS[kind][1]}</h3><div class="hero gauge"><span><b id="percent"></b><small id="doing"></small></span>${RINGS('id="ring"')}</div><div class="stack">${['Copying program files', 'Registering the browser connection', 'Creating shortcuts'].map((text, i) => { const step = taskStep(); return `<div class="task ${i < step ? 'done' : i === step ? 'now' : ''}"><i>${i < step ? '✓' : ''}</i>${text}</div>`; }).join('')}</div>`,
    button('Cancel', 'cancel', 'ghost', all || taskStep() > 0 || doing === CANCELLING) + gap + main('Installing…', '', true)],

  browser: () => [
    `<h3>Connect your browser</h3>${banner('warn small', GLOBE, 'Chrome, Edge and Opera', 'Enabling integration registers the Syphon desktop connection. You can install the browser extension separately or skip integration for now.')}<div class="stack"><button type="button" class="opt pri" data-do="connect"><span class="ic">${GLOBE}</span><b>Enable desktop integration now</b></button><button type="button" class="opt" data-do="guide"><span class="ic">${BOOK}</span><b>Review browser instructions</b></button></div>${failure()}`,
    button('Skip integration for now', 'finish', 'ghost', busy) + gap + main('Connect browser', 'connect', busy)],

  finish: () => [
    `<div class="hero"><span class="emblem">${RINGS('')}${LOGO}</span><span class="words"><b>${WORDS[kind][2]}</b><small>${kind === 'fresh' ? 'Syphon is ready.' : 'Your downloads, history and preferences were preserved.'}</small></span></div><p>${kept() && !showBrowser ? 'Open Syphon now, or finish setup and launch it later. Your previous browser connection choice was preserved.' : 'Open Syphon to start downloading, or finish setup and launch it later. Your downloads remain in your own folders.'}</p><div class="lbl">INSTALLED TO</div><div class="path">${safe(folder)}</div>${failure()}`,
    button('Close Setup', 'close', 'ghost') + gap + main(opened ? 'Syphon opened' : 'Open Syphon', 'open', opened)],

  stopped: () => [
    banner('bad', '!', 'Setup needs attention', `Setup stopped before completing. ${!kept() ? 'Nothing was changed outside the install folder.' : all ? 'Some files may have been replaced.' : 'Your previous installation was preserved.'} Go back to Location and try again.`) + `<div class="err"><span>${safe(why)}</span></div>`,
    button('Close Setup', 'close', 'ghost') + gap + main('Back to Location', 'location')],

  cancelled: () => [
    banner('warn', '✕', 'Installation canceled', `${kept() ? 'Your previous installation was preserved. ' : ''}Close Setup and run it again when you’re ready.`),
    gap + main('Close Setup', 'close')],

  manage: () => [
    `<h3>Manage Syphon</h3><p>Syphon is installed on this computer. Choose a copy to repair, upgrade or remove.</p><div class="lbl">CHOOSE AN INSTALLED COPY</div><div class="rows">${info.copies.map((c, i) => `<button type="button" class="pickrow" aria-pressed="${i === picked}" data-pick="${i}"><span class="rd"></span><span><b>Syphon ${safe(c.version)}</b><small>${safe(c.root)}</small></span></button>`).join('')}</div><p class="space">Installed: ${safe(info.copies[picked].version)} · Package: ${safe(info.version)}</p>${failure()}`,
    button('Cancel', 'close', 'ghost') + gap + button('Uninstall Syphon', 'ask-remove', 'dnl') + button('Repair installation', 'repair', '', info.copies[picked].older) + main('Update / reinstall', 'update')],

  cleanup: () => [
    `<h3>Broken setup entries found</h3><p>Setup found records for installations whose folders are missing. Cleanup removes those records only. Your files, downloads, and other installations stay in place.</p><div class="rows">${info.broken.map(b => `<div class="rowtile"><span><b>${safe(b.title)}</b><small>${safe(b.root)}</small></span><span class="tag">Missing folder</span></div>`).join('')}</div>${failure()}`,
    button('Close Setup', 'close', 'ghost', busy) + gap + button('Continue setup', 'carry-on', '', busy) + main('Clean up broken setup entries', 'clean', busy)],

  cleaned: () => [
    banner('ok', '✓', 'Setup entries cleaned up', `Cleaned ${cleaned} broken setup ${cleaned === 1 ? 'entry' : 'entries'}. No folders or personal files were deleted. Other installations and development connections were left intact.`),
    button('Close Setup', 'close', 'ghost') + gap + main('Continue setup', 'carry-on')],

  uninstall: () => [
    `<h3>Uninstall Syphon?</h3><div class="two"><div class="col"><div class="lbl">WHAT GETS REMOVED</div><p>Syphon, bundled media tools, shortcuts, and its browser connection.</p></div><div class="col"><div class="lbl">WHAT STAYS</div><p>Downloaded files, history, and personal settings. Remove the browser extension separately in your browser.</p></div></div><div class="lbl aside">INSTALLATION</div><div class="path">${target.version ? `Syphon ${safe(target.version)}` : 'Version unavailable'}\n${safe(target.root)}</div>${failure()}`,
    button('Cancel', 'keep', 'ghost', busy) + gap + button(problem && !RUNNING.test(problem) && problem !== WAITING && problem !== CLOSED ? 'Retry removal' : 'Uninstall Syphon', 'remove', 'dng', busy)],

  removing: () => [
    `<h3>Removing Syphon</h3><div class="stack"><div class="task now"><i></i>Removing application files. Keeping your downloads and history…</div></div>`,
    gap + button('Removing…', '', 'dng', true)],

  removed: () => [
    banner('ok', '✓', 'Syphon has been removed', 'Application and shortcuts removed. Your downloads and history were kept. You can remove the extension separately in your browser.'),
    gap + main('Close Setup', 'close')],

  guide: () => [
    `<div class="card"><div class="what"><div><b>Set up browser integration</b><span>${browser} setup</span></div><div class="seg" role="group" aria-label="Browser">${['Chrome', 'Edge', 'Opera'].map(b => `<button type="button" aria-pressed="${b === browser}" data-browser="${b}">${b}</button>`).join('')}</div></div></div>
     ${browser === 'Edge' ? `<div class="card"><div class="stp"><span class="num">1</span><div>Open Syphon this in the Edge Add-ons store.<br>${button('Open store page', 'open-store')}</div></div>
     <div class="stp"><span class="num">2</span><div>Choose Get, then Add extension. If you loaded it by hand before, remove that copy.</div></div>
     <div class="stp"><span class="num">3</span><div>Open the Syphon extension and click Check connection.</div></div></div>`
    : `<div class="card"><div class="stp"><span class="num">1</span><div>Open the extensions page.<div class="field2"><input readonly value="${extensionsPage()}" aria-label="Extensions page">${button('Copy address', 'copy-address')}</div></div></div>
     <div class="stp"><span class="num">2</span><div>Turn on Developer mode.</div></div>
     <div class="stp"><span class="num">3</span><div>Choose Load unpacked and select the Syphon extension folder below.<div class="field2"><input readonly value="${safe(extensionFolder())}" aria-label="Extension folder"></div>${button('Open folder', 'open-extension')}${button('Copy folder path', 'copy-extension')}</div></div>
     <div class="stp"><span class="num">4</span><div>Open the Syphon extension and click Check connection.</div></div></div>`}`,
    `<span class="note" role="status">${safe(said)}</span>` + gap + main('Back to Setup', 'guide-done')],
};
const extensionsPage = () => `${browser.toLowerCase()}://extensions`;
const extensionFolder = () => `${folder}\\extensions`;

/** Makes a part of the page match its new text while keeping what has not changed, so ticks and messages can move. */
function patch(node, html) {
  const wanted = document.createElement(node.nodeName);
  wanted.innerHTML = html;
  match(node, wanted);
}
function match(old, wanted) {
  const had = [...old.childNodes], next = [...wanted.childNodes];
  next.forEach((n, i) => {
    const o = had[i];
    if (!o) return old.append(n);
    if (o.nodeName !== n.nodeName || o.dataset?.do !== n.dataset?.do) return o.replaceWith(n);
    if (o.nodeType !== 1) { if (o.data !== n.data) o.data = n.data; return; }
    for (const { name } of [...o.attributes]) if (!n.hasAttribute(name)) o.removeAttribute(name);
    for (const { name, value } of n.attributes) if (o.getAttribute(name) !== value) o.setAttribute(name, value);
    if (o.nodeName === 'INPUT' && o.value !== n.value) o.value = n.value;
    match(o, n);
  });
  had.slice(next.length).forEach(n => n.remove());
}
/** Puts a new screen in; the one before it leaves in the direction of travel. */
function turn(content, way) {
  const old = el('well').lastElementChild, next = document.createElement('div');
  next.innerHTML = content;
  if (old) {
    [...el('well').children].forEach(v => v !== old && v.remove());
    old.inert = true;
    old.querySelectorAll('[id]').forEach(n => n.removeAttribute('id'));
    const going = play(old, [{ opacity: 1, translate: '0' }, { opacity: 0, translate: `${-12 * way}px` }], 150, 'ease-in');
    going ? going.onfinish = () => old.remove() : old.remove();
    play(next, [{ opacity: 0, translate: `${12 * way}px` }, { opacity: 1, translate: '0' }], 248, undefined, 128);
  }
  el('well').append(next);
  return next;
}
/** The one longer moment: the ring closes, then the ribbon settles in its place. */
function celebrate() {
  const ring = document.querySelector('.emblem svg');
  play(ring, [{ opacity: 1, scale: 1 }, { opacity: 1, scale: 1, offset: .55 }, { opacity: 0, scale: 1.12 }], 630, 'ease-out');
  play(ring.querySelector('.arc'), [{ strokeDashoffset: RING * .12 }, { strokeDashoffset: 0 }], 300, 'ease-out');
  play(document.querySelector('.emblem .logo'), [{ opacity: 0, scale: .8 }, { opacity: 1, scale: 1 }], 420, undefined, 330);
  play(document.querySelector('.words'), [{ opacity: 0, translate: '0 4px' }, { opacity: 1, translate: '0' }], 390, undefined, 360);
}

function draw(focus = true) {
  const [content, dock] = VIEWS[view]();
  const baseSteps = RAILS[/^(uninstall|remov)/.test(view) ? 'remove' : /^clean/.test(view) ? 'cleanup' : view === 'manage' ? 'update' : kind];
  const steps = (kind === 'update' || kind === 'repair') && showBrowser && !baseSteps.includes('Browser')
    ? [...baseSteps.slice(0, -1), 'Browser', 'Finish']
    : baseSteps;
  const at = view === 'finish' ? steps.length - 1 : AT[view];
  document.title = el('title').textContent = TITLES[view] ?? 'Syphon Setup';
  el('rail').hidden = view === 'guide';
  patch(el('rail'), `<div class="mark" style="translate: 0 ${at * 36}px"></div>` + steps.map((s, i) => `<span class="${i === at ? 'on' : i < at ? 'done' : ''}"><i>${i < at ? '✓' : i + 1}</i>${s}</span>`).join(''));
  const turned = view !== drawn, way = drawn === 'guide' || (view !== 'guide' && AT[view] < AT[drawn]) ? -1 : 1;
  const page = turned ? turn(content, way) : el('well').lastElementChild;
  page.className = `view${view === 'guide' ? ' tall' : ''}${problem ? ' tight' : ''}`;
  if (turned) {
    el('dock').innerHTML = dock;
    if (drawn) [...el('dock').children].forEach(b => play(b, [{ opacity: 0 }, { opacity: getComputedStyle(b).opacity }], 285, 'ease-out'));
    if (view === 'finish') celebrate();
  } else {
    patch(page, content); patch(el('dock'), dock);
  }
  drawn = view;
  document.querySelector('.close').disabled = busy;
  if (view === 'install') gauge();
  if (focus) (el('dock').querySelector('.pri:not(:disabled), .dng:not(:disabled)') ?? el('dock').querySelector('button:not(:disabled)'))?.focus({ preventScroll: true });
}
function show(next) {
  view = next; problem = ''; said = ''; draw();
  if (next === 'location') measure();
}
/** The moving parts, changed in place so the spinner does not start over. */
function gauge() {
  el('percent').textContent = `${Math.round(percent)}%`;
  el('doing').textContent = doing;
  el('ring').style.strokeDashoffset = RING * (1 - percent / 100);
}

async function measure() {
  const asked = folder, free = await invoke('space', { folder });
  if (asked !== folder) return;
  freeText = [info.need && `Needs about <b>${amount(info.need)}</b>`, free != null && `<b>${amount(free)}</b> free on this drive`].filter(Boolean).join(' · ');
  if (view === 'location' && !kept()) el('space').innerHTML = freeText;
}

/** One piece of slow work, with its failure shown where the person is. */
async function work(run) {
  if (busy) return;
  busy = true; problem = ''; draw(false);
  try { await run(); } catch (error) { problem = String(error); }
  busy = false; draw();
}

function start() {
  folder = info.folder; kind = 'fresh'; all = false; desktop = true; touched = false; showBrowser = false;
  picked = Math.min(picked, Math.max(0, info.copies.length - 1));
  show(info.copies.length ? 'manage' : 'welcome');
}
function change(wanted) {
  target = info.copies[picked];
  kind = target.older ? 'older' : wanted;
  all = !target.older && target.machine;
  folder = target.older ? info.folder : target.root;
  desktop = target.desktop; dropOlder = true; touched = false; showBrowser = false;
  show('location');
}
const say = text => { said = text; draw(false); };
const copy = (text, done) => navigator.clipboard.writeText(text).then(() => say(done), error => say(String(error)));
const older = () => invoke('uninstall_older', { folder: target.root });

const ACTS = {
  close() { if (!busy) invoke('leave'); },
  location: () => show('location'),
  back: start,
  'carry-on': start,
  async browse() {
    const chosen = await invoke('browse', { folder });
    if (!chosen) return;
    folder = chosen; touched = true; problem = ''; draw(false); measure();
  },
  all() { all = !all; if (!touched) folder = all ? info.folderAll : info.folder; draw(false); measure(); },
  desktop() { desktop = !desktop; draw(false); },
  drop() { dropOlder = !dropOlder; draw(false); },
  update: () => change('update'),
  repair: () => change('repair'),
  cancel() { invoke('cancel'); doing = CANCELLING; draw(false); },
  async install() {
    if (busy) return;
    busy = true; problem = ''; percent = 0; doing = 'Verifying the installer and available space…'; view = 'install'; draw(false);
    let result;
    try { result = await invoke('install', { wanted: { folder, all, desktop } }); }
    catch (error) { busy = false; show('location'); problem = String(error); return draw(); }
    busy = false;
    if (result.end === 'stopped') { why = result.why; return show('stopped'); }
    if (result.end === 'cancelled') return show('cancelled');
    folder = result.root;
    showBrowser = !kept() || !result.connected;
    if (!showBrowser) return show('finish');
    show('browser');
    if (kind === 'older' && dropOlder) older().catch(error => { problem = String(error); draw(false); });
  },
  connect: () => work(async () => { await invoke('connect', { folder, machine: all }); view = 'finish'; }),
  finish: () => show('finish'),
  guide: () => show('guide'),
  'guide-done': () => show('browser'),
  async open() {
    problem = '';
    try { await invoke('open_syphon', { folder }); opened = true; } catch (error) { problem = String(error); }
    draw();
  },
  clean: () => work(async () => { cleaned = await invoke('clean'); info = await invoke('begin'); view = 'cleaned'; }),
  'ask-remove'() { target = info.copies[picked]; show('uninstall'); },
  keep: () => info.package ? start() : invoke('leave'),
  async remove() {
    if (busy) return;
    // The C# app has its own uninstaller with its own window, so this one steps aside.
    if (target.older) return older().then(() => invoke('leave'), error => { problem = String(error); draw(); });
    busy = true; problem = ''; view = 'removing'; draw(false);
    try { await invoke('uninstall', { folder: target.root, machine: target.machine }); view = 'removed'; }
    catch (error) { view = 'uninstall'; problem = String(error); }
    busy = false; draw();
  },
  async 'close-syphon'() {
    if (busy) return;
    busy = true; problem = WAITING; draw(false);
    try { await invoke('close_syphon'); problem = CLOSED; } catch (error) { problem = String(error); }
    busy = false; draw();
  },
  'copy-address': () => copy(extensionsPage(), 'Extensions page address copied.'),
  'copy-extension': () => copy(extensionFolder(), 'Extension folder path copied.'),
  'open-store': () => invoke('open_store').then(() => say('Opened the store page in Edge.'), error => say(String(error))),
  'open-extension': () => invoke('open_extension', { folder }).then(() => say('Opened extension folder.'), error => say(String(error))),
};

document.addEventListener('click', e => {
  const b = e.target.closest('button');
  if (!b || b.disabled) return;
  if (b.dataset.pick) { picked = Number(b.dataset.pick); problem = ''; draw(false); return document.querySelector(`[data-pick="${picked}"]`).focus(); }
  if (b.dataset.browser) { browser = b.dataset.browser; said = ''; draw(false); return document.querySelector(`[data-browser=${browser}]`).focus(); }
  const act = b.dataset.do;
  ACTS[act]?.();
  // Redrawing must not lose the keyboard's place on a checkbox.
  if (['all', 'desktop', 'drop'].includes(act)) document.querySelector(`[data-do=${act}]`)?.focus();
});
document.addEventListener('input', e => {
  if (e.target.id === 'folder') { folder = e.target.value; touched = true; measure(); }
});
document.addEventListener('keydown', e => {
  if (e.key === 'Enter' && e.target.id === 'folder') ACTS.install();
  if (e.key === 'Escape' && view === 'guide') ACTS['guide-done']();
});
document.addEventListener('contextmenu', e => { if (e.target.tagName !== 'INPUT') e.preventDefault(); });

window.__TAURI__.event.listen('progress', ({ payload }) => {
  if (view !== 'install') return;
  const before = taskStep();
  percent = Math.max(percent, payload.percent);
  if (doing !== CANCELLING) doing = payload.text;
  taskStep() === before ? gauge() : draw(false);
});

invoke('begin').then(found => {
  info = found;
  el('version').textContent = `${info.version} · Windows x64`;
  if (info.removing) { target = info.removing; return show('uninstall'); }
  if (info.broken.length) return show('cleanup');
  start();
});
