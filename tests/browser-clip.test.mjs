import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import { createRequire } from 'node:module';
import { downloadRequest, handoff } from '../extensions/syphon/handoff.js';
import { withBrowserContext } from '../extensions/syphon/request-context.js';
const { JSDOM } = createRequire(new URL('../.tools/extension-test/package.json', import.meta.url))('jsdom');
const code = name => fs.readFile(new URL(`../extensions/syphon/${name}`, import.meta.url), 'utf8');
const tick = (ms = 10) => new Promise(resolve => setTimeout(resolve, ms));

/// A YouTube page whose player keeps its own time, with the Clip tab one click away.
async function player({ duration = 634.57, time = 21, quality, reply, rect, markup } = {}) {
  const dom = new JSDOM(markup ?? '<div id="movie_player"><video src="blob:https://www.youtube.com/1"></video></div>',
    { url: 'https://www.youtube.com/watch?v=YE7VzlLtp-4', runScripts: 'outside-only' });
  const { window } = dom, video = window.document.querySelector('video'), requests = [], seeks = [];
  let root, paused = false, now = time;
  const attach = window.Element.prototype.attachShadow;
  window.Element.prototype.attachShadow = function (o) { const shadow = attach.call(this, o); if (this.hasAttribute('data-syphon-video-button')) root = shadow; return shadow; };
  window.HTMLVideoElement.prototype.getBoundingClientRect = () => rect ?? { width: 640, height: 360, top: 50, bottom: 410, left: 30, right: 670 };
  Object.defineProperties(video, {
    duration: { get: () => duration, configurable: true },
    paused: { get: () => paused, configurable: true },
    currentTime: { get: () => now, set: v => { now = v; seeks.push(v); setTimeout(() => video.dispatchEvent(new window.Event('seeked')), 0); }, configurable: true }
  });
  video.pause = () => { paused = true; video.dispatchEvent(new window.Event('pause')); };
  video.play = async () => { paused = false; video.dispatchEvent(new window.Event('play')); };
  window.chrome = { runtime: { onMessage: { addListener() {}, removeListener() {} }, sendMessage: async m => {
    requests.push(m);
    if (m.type === 'syphon-video-claim') return { ok: true };
    if (m.type === 'syphon-player-info') return { media: { duration, subtitles: [], qualities: quality ?? [
      { height: 2160, codec: 'av01.0.12M.08', youtubeFormat: '401' }, { height: 1080, codec: 'avc1.640028', youtubeFormat: '137' }] } };
    if (m.type === 'syphon-media-download') return reply ?? { status: 'accepted', message: 'Added to Syphon.' };
    return {};
  } }, storage: { local: { get: async () => ({ detectVideos: true }), set: async () => {} }, onChanged: { addListener() {}, removeListener() {} } } };
  window.eval(await code('media-model.js')); window.eval(await code('video-button.js')); await tick();
  const q = selector => root.querySelector(selector);
  const tab = label => [...root.querySelectorAll('[role=tab]')].find(t => t.textContent === label);
  const type = async (selector, value) => { q(selector).value = value; q(selector).dispatchEvent(new window.Event('change', { bubbles: true })); await tick(); };
  const open = async () => { q('.trigger').click(); await tick(); tab('Clip').click(); await tick(); };
  return { window, video, requests, seeks, q, tab, type, open, root: () => root, setTime: v => { now = v; }, isPaused: () => paused,
    close() { window.syphonVideoController?.stop(); window.close(); } };
}

test('clip times are read, written and limited', async () => {
  const dom = new JSDOM('', { runScripts: 'outside-only' });
  try {
    dom.window.eval(await code('media-model.js'));
    const m = dom.window.SyphonMedia, plain = v => ({ ...v });
    for (const [text, seconds] of [['0:21', 21], ['21', 21], [' 1:02:03.5 ', 3723.5], ['1:23.46', 83.5], ['90:00', 5400]]) assert.equal(m.clipTime(text), seconds, text);
    for (const text of ['', 'abc', '-1', '1:2:3:4', '1:75', '1::2', '1e3', 'NaN']) assert(Number.isNaN(m.clipTime(text)), text);
    for (const [seconds, text] of [[0, '0:00'], [21, '0:21'], [59.95, '1:00'], [83.5, '1:23.5'], [3723.5, '1:02:03.5']]) assert.equal(m.clipLabel(seconds), text);
    assert.deepEqual(plain(m.defaultClip(21.04, 634.57)), { start: 21, end: 51 });
    assert.deepEqual(plain(m.defaultClip(620, 634.57)), { start: 620, end: 634.5 });
    assert.deepEqual(plain(m.defaultClip(634.4, 634.57)), { start: 604.5, end: 634.5 });
    assert.deepEqual(plain(m.defaultClip(5, 6)), { start: 5, end: 6 });
    assert.equal(m.clipError({ start: 21, end: 51 }, 634.57), '');
    assert.equal(m.clipError({ start: 51, end: 21 }, 634.57), 'The end must be after the start.');
    assert.equal(m.clipError({ start: 1.3, end: 2.3 }, 60), '', 'tenths do not subtract exactly');
    assert.equal(m.clipError({ start: 21, end: 21.5 }, 634.57), 'Clips must be at least 1 second long.');
    assert.equal(m.clipError({ start: 21, end: 700 }, 634.57), 'The video ends at 10:34.5.');
    assert.equal(m.clipError({ start: NaN, end: 30 }, 634.57), 'Enter a time like 1:23.');
    assert.deepEqual(plain(m.clipRange({ start: 21, end: 51 }, 634)), { from: 0, to: 120 });
    assert.deepEqual(plain(m.clipRange({ start: 600, end: 634 }, 634)), { from: 514, to: 634 });
    assert.deepEqual(plain(m.clipRange({ start: 0, end: 20 }, 45)), { from: 0, to: 45 });
    const wide = m.clipRange({ start: 100, end: 500 }, 634); assert(wide.from <= 100 && wide.to >= 500);
  } finally { dom.window.close(); }
});

test('Clip is only inside the panel, and starts at the time the panel was opened', async () => {
  const p = await player();
  try {
    assert.equal(p.q('.trigger').textContent.includes('Clip'), false);
    assert.equal(p.q('.toolbar').querySelectorAll('button').length, 2);
    p.q('.trigger').click(); await tick();
    assert.deepEqual([...p.root().querySelectorAll('[role=tab]')].map(t => t.textContent), ['Video', 'Audio', 'Captions', 'Clip']);
    p.setTime(26); p.tab('Clip').click(); await tick();
    assert.equal(p.q('.clip-start').value, '0:21'); assert.equal(p.q('.clip-end').value, '0:51');
    assert.deepEqual(p.seeks, [], 'opening the tab leaves the video alone');
  } finally { p.close(); }
});

test('changing a time shows that frame, and closing puts the video back', async () => {
  const p = await player();
  try {
    await p.open(); p.setTime(24);
    await p.type('.clip-end', '1:10');
    assert.equal(p.isPaused(), true); assert.equal(p.video.currentTime, 70);
    p.q('.clip-handle').dispatchEvent(new p.window.KeyboardEvent('keydown', { key: 'ArrowRight', bubbles: true })); await tick();
    assert.equal(p.q('.clip-start').value, '0:21.5'); assert.equal(p.video.currentTime, 21.5);
    p.q('.dismiss').click(); await tick();
    assert.equal(p.video.currentTime, 24); assert.equal(p.isPaused(), false);
  } finally { p.close(); }
});

test('moving to another tab also puts the video back, and a clip only changes when asked', async () => {
  const p = await player();
  try {
    await p.open(); await p.type('.clip-start', '0:30'); assert.equal(p.video.currentTime, 30);
    p.tab('Video').click(); await tick(); assert.equal(p.video.currentTime, 21);
    p.tab('Clip').click(); await tick(); assert.equal(p.q('.clip-start').value, '0:30');
    p.setTime(40); p.q('.clip-use-start').click(); await tick(); assert.equal(p.q('.clip-start').value, '0:40');
  } finally { p.close(); }
});

test('Play clip stops at the end of the clip', async () => {
  const p = await player();
  try {
    await p.open(); p.setTime(5); p.q('.clip-play').click(); await tick();
    assert.equal(p.video.currentTime, 21); assert.equal(p.isPaused(), false);
    p.setTime(51.2); await tick(150);
    assert.equal(p.isPaused(), true); assert.equal(p.video.currentTime, 51);
  } finally { p.close(); }
});

test('a clip is sent with its times and without qualities that cannot be cut', async () => {
  const p = await player();
  try {
    await p.open();
    assert.deepEqual([...p.q('.clip-quality').options].map(o => o.textContent), ['Best available', '1080p']);
    p.q('.clip-quality').selectedIndex = 1; p.q('.clip-quality').dispatchEvent(new p.window.Event('change', { bubbles: true }));
    p.q('.confirm').click(); await tick();
    const sent = p.requests.find(r => r.type === 'syphon-media-download');
    assert.deepEqual({ ...sent.clip }, { start: 21, end: 51 });
    assert.equal(sent.youtubeFormat, '137'); assert.equal(sent.format, 'mp4'); assert.equal(sent.quality, '1080p · 0:30 clip'); assert.equal(sent.estimatedBytes, undefined);
    p.tab('Video').click(); p.q('.option').click(); p.q('.confirm').click(); await tick();
    assert.equal(p.requests.filter(r => r.type === 'syphon-media-download').at(-1).clip, undefined);
  } finally { p.close(); }
});

test('bad times, live streams and ads cannot be sent', async () => {
  let p = await player();
  try {
    await p.open(); await p.type('.clip-end', '0:10');
    assert.match(p.q('.clip-error').textContent, /end must be after the start/); assert.equal(p.q('.confirm').disabled, true);
    await p.type('.clip-end', '99:00'); assert.match(p.q('.clip-error').textContent, /video ends at 10:34.5/);
    await p.type('.clip-end', '0:40'); assert.equal(p.q('.clip-error').hidden, true); assert.equal(p.q('.confirm').disabled, false);
  } finally { p.close(); }
  p = await player({ duration: Infinity });
  try { await p.open(); assert.match(p.q('.clip-blocked').textContent, /Live streams can’t be clipped/); assert.equal(p.q('.clip-start'), null); assert.equal(p.q('.confirm').disabled, true); } finally { p.close(); }
  p = await player({ duration: NaN });
  try { await p.open(); assert.match(p.q('.clip-blocked').textContent, /length isn’t known/); } finally { p.close(); }
  p = await player({ markup: '<div id="movie_player" class="ad-showing"><video src="blob:https://www.youtube.com/1"></video></div>' });
  try {
    await p.open(); assert.match(p.q('.clip-blocked').textContent, /ad to finish/);
    p.window.document.querySelector('#movie_player').className = ''; p.setTime(3);
    p.video.dispatchEvent(new p.window.Event('loadedmetadata')); await tick();
    assert.equal(p.q('.clip-start').value, '0:03', 'the ad\'s own time is not used');
  } finally { p.close(); }
});

test('typing in the panel does not reach the page\'s shortcuts, and clicking the video keeps it open', async () => {
  const p = await player();
  try {
    await p.open(); let heard = 0; p.window.document.addEventListener('keydown', () => heard++);
    p.q('.clip-start').dispatchEvent(new p.window.KeyboardEvent('keydown', { key: '5', bubbles: true, composed: true })); assert.equal(heard, 0);
    const click = (x, y) => p.window.document.body.dispatchEvent(new p.window.MouseEvent('click', { bubbles: true, clientX: x, clientY: y }));
    click(100, 200); assert.equal(p.q('.panel').hidden, false);
    click(900, 700); assert.equal(p.q('.panel').hidden, true);
  } finally { p.close(); }
});

test('on a vertical video the panel opens beside the picture', async () => {
  const p = await player({ rect: { width: 351, height: 624, top: 64, bottom: 688, left: 200, right: 551 } });
  try { await p.open(); assert.equal(p.q('.video-example').classList.contains('beside'), true); } finally { p.close(); }
});

test('a clip crosses the handoff as its own action, so an older app refuses it', async () => {
  const url = 'https://www.youtube.com/watch?v=YE7VzlLtp-4', options = { format: 'mp4', clip: { start: 21, end: 51.5 } };
  const request = downloadRequest(url, undefined, options);
  assert.equal(request.action, 'clip'); assert.equal(request.clipStart, 21); assert.equal(request.clipEnd, 51.5);
  const whole = downloadRequest(url, undefined, { format: 'mp4' });
  assert.equal(whole.action, 'download'); assert.equal('clipStart' in whole, false);
  for (const clip of [{ start: 5, end: 5.5 }, { start: -1, end: 5 }, { start: 5, end: Infinity }, { start: '1', end: 5 }, {}])
    assert.throws(() => downloadRequest(url, undefined, { format: 'mp4', clip }));
  assert.throws(() => downloadRequest(url, undefined, { ...options, format: 'mp3' })); assert.throws(() => downloadRequest(url, undefined, { clip: options.clip }));

  const state = {}, api = { storage: { local: { get: async () => state, set: async v => Object.assign(state, v) } },
    action: { setBadgeText: async () => {}, setBadgeBackgroundColor: async () => {}, setTitle: async () => {} },
    runtime: { sendNativeMessage: async (_, r) => ({ version: 1, requestId: r.requestId, status: 'unavailable', message: refusal }) } };
  let refusal;
  for (refusal of ['Invalid original download page.', 'Invalid download options.', 'Unsupported Syphon browser request.'])
    assert.equal((await handoff(api, request)).message, 'Update Syphon to save clips. Whole videos still download.');
  assert.equal(state.lastHandoff.request.clipEnd, 51.5, 'a retry keeps the clip');
  assert.equal((await handoff(api, whole)).message, 'Unsupported Syphon browser request.');
});

test('a clip carries the browser sign-in like any download', async () => {
  const api = { storage: { local: { get: async () => ({ useBrowserSignin: true }) } }, permissions: { contains: async () => true }, cookies: { getAll: async () => [] } };
  const wire = await withBrowserContext(api, downloadRequest('https://vimeo.com/1', undefined, { format: 'mp4', clip: { start: 0, end: 2 } }));
  assert.equal(wire.context.url, 'https://vimeo.com/1');
});
