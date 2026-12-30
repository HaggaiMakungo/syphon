import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import { createRequire } from 'node:module';
import { downloadRequest, handoff } from '../extensions/syphon/handoff.js';
import { withBrowserContext } from '../extensions/syphon/request-context.js';
const { JSDOM } = createRequire(new URL('../.tools/extension-test/package.json', import.meta.url))('jsdom');
const code = name => fs.readFile(new URL(`../extensions/syphon/${name}`, import.meta.url), 'utf8');
const tick = (ms = 10) => new Promise(resolve => setTimeout(resolve, ms));

const GIF = 'https://video.twimg.com/tweet_video/GYWCeZAaMAQ32uh.mp4', OTHER = 'https://video.twimg.com/tweet_video/Abc-_123.mp4';
const post = (id, src, text) => `<article><a href="/u/status/${id}">1h</a>${text ? `<div data-testid="tweetText">${text}</div>` : ''}<video src="${src}"></video></article>`;

/** A page on X with the extension's code, and the requests its first player's panel makes. */
async function page(markup, { url = 'https://x.com/u/status/1', title = '', duration = 3, inspect = {}, stored = {} } = {}) {
  const dom = new JSDOM(`<title>${title}</title>${markup}`, { url, runScripts: 'outside-only' }), { window } = dom, requests = [], roots = new Map();
  const videos = [...window.document.querySelectorAll('video')];
  const attach = window.Element.prototype.attachShadow;
  window.Element.prototype.attachShadow = function (o) { const shadow = attach.call(this, o); if (this.hasAttribute('data-syphon-video-button')) roots.set(this, shadow); return shadow; };
  window.HTMLVideoElement.prototype.getBoundingClientRect = () => ({ width: 640, height: 360, top: 50, bottom: 410, left: 30, right: 670 });
  for (const video of videos) Object.defineProperties(video, { duration: { get: () => duration, configurable: true }, paused: { get: () => false },
    currentSrc: { get: () => video.src } });
  window.chrome = { runtime: { onMessage: { addListener() {}, removeListener() {} }, sendMessage: async m => {
    requests.push(m);
    if (m.type === 'syphon-video-claim') return { ok: true };
    return m.type === 'syphon-media-download' ? { status: 'accepted', message: 'Added to Syphon.' } : m.type === 'syphon-media-inspect' ? inspect : {};
  } }, storage: { local: { get: async () => ({ detectVideos: true, ...stored }), set: async () => {} }, onChanged: { addListener() {}, removeListener() {} } } };
  window.eval(await code('media-model.js'));
  return { window, videos, requests, media: window.SyphonMedia,
    async open() { window.eval(await code('video-button.js')); await tick(); await this.click('.trigger'); },
    root: () => [...roots.values()].at(-1), q: s => [...roots.values()].at(-1).querySelector(s),
    choice(label) { return [...this.root().querySelectorAll('.quality-choice')].find(b => b.querySelector('strong')?.textContent === label); },
    async click(target) { (typeof target === 'string' ? this.q(target) : target).click(); await tick(); },
    sent: () => requests.find(m => m.type === 'syphon-media-download'),
    close() { window.syphonVideoController?.stop(); window.close(); } };
}

test('only the address X gives its GIFs is a GIF', async () => {
  const p = await page('');
  try {
    assert.equal(p.media.xGif(GIF), 'GYWCeZAaMAQ32uh'); assert.equal(p.media.xGif(OTHER), 'Abc-_123');
    for (const url of ['https://video.twimg.com/ext_tw_video/1/pu/vid/x.mp4', 'https://video.twimg.com.evil.test/tweet_video/a.mp4', 'http://video.twimg.com/tweet_video/a.mp4',
      'https://video.twimg.com/tweet_video/a/b.mp4', 'https://u@video.twimg.com/tweet_video/a.mp4', 'blob:https://x.com/1', '', null]) assert.equal(p.media.xGif(url), null, String(url));
  } finally { p.close(); }
});

test('a GIF is found on its own post, and an ordinary video there still uses the page', async () => {
  const p = await page(post(1, GIF)), other = await page(post(1, 'blob:https://x.com/1'));
  try {
    const found = p.media.collect(p.videos[0]);
    assert.deepEqual({ ...found.gif }, { url: GIF, id: 'GYWCeZAaMAQ32uh' });
    assert.deepEqual([...found.options].map(o => o.url), [GIF]);
    const video = other.media.collect(other.videos[0]);
    assert.equal(video.gif, undefined); assert.equal(video.options[0].url, 'https://x.com/u/status/1');
  } finally { p.close(); other.close(); }
});

test('each GIF keeps its own address and its own post\'s text', async () => {
  const p = await page(post(1, GIF, 'First\n one https://t.co/abc') + post(2, OTHER), { title: 'U on X: "First one" / X' });
  try {
    assert.deepEqual(p.videos.map(v => p.media.collect(v).gif.id), ['GYWCeZAaMAQ32uh', 'Abc-_123']);
    assert.deepEqual(p.videos.map(v => p.media.gifTitle(v)), ['First one', 'x-gif-Abc-_123'], 'a reply is not named after the post');
  } finally { p.close(); }
});

test('without its text, a post is named from the page title, but only on its own page', async () => {
  const title = '(3) U on X: "Silly "Magolor" doods https://t.co/x" / X';
  const own = await page(post(1, GIF), { title }), home = await page(post(1, GIF), { title: '(3) Home / X', url: 'https://x.com/home' }), photo = await page(post(1, GIF), { title, url: 'https://x.com/u/status/1/photo/1' });
  const link = await page(post(1, GIF, 'https://t.co/abc'), { url: 'https://x.com/home' });
  try {
    assert.equal(own.media.gifTitle(own.videos[0]), 'Silly "Magolor" doods');
    assert.equal(photo.media.gifTitle(photo.videos[0]), 'Silly "Magolor" doods');
    assert.equal(home.media.gifTitle(home.videos[0]), 'x-gif-GYWCeZAaMAQ32uh');
    assert.equal(link.media.gifTitle(link.videos[0]), 'x-gif-GYWCeZAaMAQ32uh');
  } finally { for (const p of [own, home, photo, link]) p.close(); }
});

test('a GIF in a quoted post is named after that post, and the other way round', async () => {
  const quote = (text, video) => `<div role="link" tabindex="0">${text ? `<div data-testid="tweetText">${text}</div>` : ''}${video ? `<video src="${GIF}"></video>` : ''}</div>`;
  const outer = (text, own, quoted) => `<article><a href="/u/status/1">1h</a>${text ? `<div data-testid="tweetText">${text}</div>` : ''}${own ? `<video src="${GIF}"></video>` : ''}${quoted}</article>`;
  const title = 'U on X: "Outer words" / X';
  for (const [markup, expected] of [[outer('Outer words', false, quote('Quoted words', true)), 'Quoted words'], [outer('', true, quote('Quoted words', false)), 'Outer words'],
    [outer('Outer words', false, quote('', true)), 'x-gif-GYWCeZAaMAQ32uh']]) {
    const p = await page(markup, { title });
    try { assert.equal(p.media.gifTitle(p.videos[0]), expected); } finally { p.close(); }
  }
});

test('emoji stay in the name, and an odd link does not stop the GIF being found', async () => {
  const p = await page(post(1, GIF, 'So <img alt="😂"> true').replace('<article>', '<article><a href="/u/status/">odd</a>'));
  try { assert.equal(p.media.gifTitle(p.videos[0]), 'So 😂 true'); assert(p.media.collect(p.videos[0]).gif); } finally { p.close(); }
});

test('the button says when a GIF is being sent, and is ready again afterwards', async () => {
  const p = await page(post(1, GIF));
  try {
    await p.open(); let answer; const send = p.window.chrome.runtime.sendMessage;
    p.window.chrome.runtime.sendMessage = m => m.type === 'syphon-media-download' ? new Promise(done => { answer = done; }) : send(m);
    await p.click('.confirm'); assert.match(p.q('.confirm').textContent, /Sending…/); assert.equal(p.q('.confirm').disabled, true);
    answer({ status: 'unavailable', message: 'Update Syphon to save GIFs.' }); await tick();
    assert.match(p.q('.confirm').textContent, /Continue in Syphon/); assert.match(p.root().textContent, /Update Syphon to save GIFs\./);
  } finally { p.close(); }
});

test('the panel offers GIF first, then MP4, and sends the address itself', async () => {
  for (const [label, format, quality] of [['GIF', 'gif', 'GIF'], ['MP4', 'mp4', 'MP4 · original GIF']]) {
    const p = await page(post(1, GIF, 'Silly doods'));
    try {
      await p.open();
      assert.equal(p.q('h2').textContent, 'Save this GIF'); assert.equal(p.q('h1').textContent, 'Silly doods');
      assert.equal(p.root().querySelectorAll('[role=tab]').length, 0);
      assert.deepEqual([...p.root().querySelectorAll('.quality-choice')].map(b => b.textContent), ['GIFLoops anywhere', 'MP4Smaller file, best quality']);
      assert.equal(p.choice('GIF').getAttribute('aria-pressed'), 'true'); assert.equal(p.q('.confirm').disabled, false);
      if (format === 'mp4') { await p.click(p.choice('MP4')); assert.equal(p.choice('GIF').getAttribute('aria-pressed'), 'false'); }
      await p.click('.confirm');
      const { type, ...sent } = JSON.parse(JSON.stringify(p.sent()));
      assert.deepEqual(sent, { url: GIF, title: 'Silly doods', showOptions: true, quality, format });
      assert(!p.requests.some(m => ['syphon-media-inspect', 'syphon-media-sources'].includes(m.type)), 'nothing needs looking up');
    } finally { p.close(); }
  }
});

test('a GIF over 15 seconds can only be saved as MP4', async () => {
  const long = await page(post(1, GIF), { duration: 20 }), edge = await page(post(1, GIF), { duration: 15.04 }), unknown = await page(post(1, GIF), { duration: NaN });
  try {
    for (const p of [long, edge, unknown]) await p.open();
    assert.equal(long.choice('GIF').disabled, true); assert.equal(long.choice('MP4').getAttribute('aria-pressed'), 'true');
    assert.match(long.root().textContent, /GIFs can be up to 15 seconds\./);
    await long.click('.confirm'); assert.equal(long.sent().format, 'mp4');
    for (const p of [edge, unknown]) { assert.equal(p.choice('GIF').disabled, false); assert.equal(p.choice('GIF').getAttribute('aria-pressed'), 'true'); }
  } finally { for (const p of [long, edge, unknown]) p.close(); }
});

test('the usual tabs come back when the player moves to an ordinary video', async () => {
  const p = await page(post(1, GIF));
  try {
    await p.open(); await p.click(p.choice('MP4'));
    p.videos[0].src = 'https://video.twimg.com/ext_tw_video/1/pu/vid/x.mp4'; p.videos[0].dispatchEvent(new p.window.Event('loadedmetadata')); await tick();
    await p.click('.trigger');
    assert.equal(p.root().querySelectorAll('[role=tab]').length, 4); assert.doesNotMatch(p.root().textContent, /Save this GIF/);
    p.videos[0].src = GIF; p.videos[0].dispatchEvent(new p.window.Event('loadedmetadata')); await tick(); await p.click('.trigger');
    assert.equal(p.choice('GIF').getAttribute('aria-pressed'), 'true', 'the next GIF starts afresh');
  } finally { p.close(); }
});

test('an app without GIFs says to update, and other refusals keep their words', async () => {
  const refuse = async format => {
    const store = {}, request = downloadRequest(GIF, undefined, { format });
    const api = { storage: { local: { get: async () => store, set: async v => Object.assign(store, v) } }, action: { setBadgeText: async () => {}, setBadgeBackgroundColor: async () => {}, setTitle: async () => {} },
      runtime: { sendNativeMessage: async (_, m) => ({ version: 1, requestId: m.requestId, status: 'unavailable', message: 'Unsupported media output or stream selection.' }) } };
    return (await handoff(api, request)).message;
  };
  assert.equal(downloadRequest(GIF, undefined, { format: 'gif' }).format, 'gif');
  assert.equal(await refuse('gif'), 'Update Syphon to save GIFs.');
  assert.equal(await refuse('mp4'), 'Unsupported media output or stream selection.');
});

test('sign-in is never read or sent for a GIF on X', async () => {
  const read = [], api = { storage: { local: { get: async () => ({ useBrowserSignin: true }) } }, permissions: { contains: async () => true }, cookies: { getAll: async q => { read.push(q.url); return []; } } };
  for (const format of ['gif', 'mp4']) assert.equal((await withBrowserContext(api, downloadRequest(GIF, undefined, { format }))).context, undefined);
  assert.deepEqual(read, []);
  assert((await withBrowserContext(api, downloadRequest('https://video.twimg.com/ext_tw_video/1/x.mp4', undefined, { format: 'mp4' }))).context);
});

const VIDEO = 'blob:https://x.com/1', REASON = 'The media server returned HTTP 403 and refused access.';
const pressed = p => p.root().querySelector('.media-tab-content:not([hidden]) [aria-pressed="true"]')?.textContent;

test('an ordinary X video is named after its post, says why it has no qualities, and is ready to save', async () => {
  const markup = post(1, VIDEO, 'Not a <img alt="🌴"> GIF').replace('<video', '<video aria-label="Embedded video"');
  const p = await page(markup, { title: '(3) Home / X', inspect: { status: 'rejected', message: REASON } });
  try {
    await p.open(); await tick(50);
    assert.equal(p.q('h1').textContent, 'Not a 🌴 GIF');
    assert(p.root().textContent.includes(REASON)); assert.match(pressed(p), /Best available/);
    await p.click('.confirm'); assert.equal(p.sent().url, 'https://x.com/u/status/1'); assert.equal(p.sent().title, 'Not a 🌴 GIF');
  } finally { p.close(); }
  const bare = await page(post(1, VIDEO).replace('<video', '<video aria-label="Embedded video"'), { url: 'https://x.com/u/status/9' });
  try { await bare.open(); assert.equal(bare.q('h1').textContent, 'Video from x.com'); } finally { bare.close(); }
});

test('Best available is chosen until a person picks, or has a preferred quality', async () => {
  const media = { qualities: [{ height: 1080, codec: 'avc1', youtubeFormat: 'a' }, { height: 720, codec: 'avc1', youtubeFormat: 'b' }] };
  const reply = { requestId: 'looked-up', media };
  for (const [stored, expected] of [[{}, /^Best available/], [{ preferredVideoQuality: 720 }, /^720p/], [{ preferredVideoQuality: 480 }, null]]) {
    const p = await page(post(1, VIDEO), { inspect: reply, stored });
    try {
      await p.open(); await tick(50);
      if (!expected) { assert.equal(pressed(p), undefined, 'a missing preferred quality is not silently replaced'); assert.equal(p.q('.confirm').disabled, true); continue; }
      assert.match(pressed(p), expected);
      await p.click([...p.root().querySelectorAll('[role=tab]')].find(t => t.textContent === 'Audio')); await p.click([...p.root().querySelectorAll('[role=tab]')].find(t => t.textContent === 'Video'));
      assert.match(pressed(p), expected, 'still chosen after looking at another tab');
      await p.click('.confirm'); assert.equal(p.sent().inspectionId, 'looked-up'); assert.equal(p.sent().format, 'mp4');
    } finally { p.close(); }
  }
  const p = await page(post(1, VIDEO), { inspect: reply });
  try { await p.open(); await tick(50); await p.click([...p.root().querySelectorAll('.quality-choice')].find(b => b.textContent.startsWith('1080p'))); await p.click(p.root().querySelector('[role=tab]')); assert.match(pressed(p), /^1080p/); } finally { p.close(); }
});

test('a video on X is saved from its own post, wherever it is shown', async () => {
  const link = (id, rest = '') => `<a href="/u/status/${id}${rest}">x</a>`, dated = id => `<a href="/u/status/${id}"><time>1h</time></a>`, video = n => `<video src="blob:https://x.com/${n}"></video>`;
  const quote = `<div role="link"><a href="/v/status/7/photo/1">x</a>${video(3)}</div>`;
  const timeline = `<article>${link(9, '/photo/1')}${dated(1)}${video(1)}</article><article>${link(2, '/analytics')}${video(2)}</article><article>${quote}${dated(3)}</article><article>${video(4)}</article>`;
  const home = await page(timeline, { url: 'https://x.com/home' }), replies = await page(`<article>${dated(1)}</article><article>${dated(5)}${video(1)}</article>`), old = await page(`<article>${dated(1)}${video(1)}</article>`, { url: 'https://twitter.com/home' });
  const urls = p => p.videos.map(v => p.media.collect(v).options.find(o => o.kind === 'video')?.url);
  try {
    assert.deepEqual(urls(home).slice(0, 3), [1, 2, 3].map(id => `https://x.com/u/status/${id}`));
    assert.deepEqual(urls(replies), ['https://x.com/u/status/5'], 'a reply, not the post above it');
    assert.deepEqual(urls(old), ['https://twitter.com/u/status/1']);
    await old.open(); await old.click('.confirm'); assert.equal(old.sent().url, 'https://twitter.com/u/status/1');
  } finally { for (const p of [home, replies, old]) p.close(); }
});

const YOUTUBE = 'https://www.youtube.com/shorts/dQw4w9WgXcQ', WATCH = 'https://www.youtube.com/watch?v=dQw4w9WgXcQ';
const QUALITIES = [{ height: 1080, codec: 'avc1', youtubeFormat: '137', estimatedBytes: 9 }, { height: 720, codec: 'avc1', youtubeFormat: '136' }];
const site = '<video src="https://files.test/cat.mp4"></video>', files = { url: 'https://files.test/watch.html' };
const inspected = qualities => ({ status: 'ready', requestId: '11111111-1111-4111-8111-111111111111', media: { duration: 10, title: 'Cat', hasAudio: true, qualities } });
const rows = p => [...p.root().querySelectorAll('.media-tab-content:not([hidden]) .quality-choice strong')].map(s => s.textContent);

test('a GIF is a choice only for a short video that can be converted', async () => {
  const p = await page(site, files), { gifChoice } = p.media;
  const clips = [{ url: WATCH, kind: 'video', supported: true, youtube: true, label: 'Best available', format: 'mp4', videoStream: 0, audioStream: 1, youtubeFormat: '137', requestedHeight: 1080, qualityHeight: 1080, estimatedBytes: 9, title: 'Cat' }];
  try {
    for (const seconds of [1, 15, 15.5]) {
      const choice = JSON.parse(JSON.stringify(gifChoice(clips, seconds)));
      assert.deepEqual(choice, { url: WATCH, kind: 'video', supported: true, youtube: true, label: 'GIF', format: 'gif', note: 'No sound, up to 480 px wide', title: 'Cat' });
    }
    for (const seconds of [16, Infinity, NaN, 0]) assert.equal(gifChoice(clips, seconds), null, String(seconds));
    assert.equal(gifChoice([], 10), null);
  } finally { p.close(); }
});

test('the Video tab ends with GIF, which is never chosen for you', async () => {
  let kept; const p = await page(site, { ...files, duration: 10, inspect: inspected([{ height: 720, codec: 'h264', videoStream: 0, audioStream: 1, estimatedBytes: 5 }, { height: 480, codec: 'h264', videoStream: 2, audioStream: 1 }]) });
  p.window.chrome.storage.local.set = async v => { kept = v; };
  try {
    await p.open(); await tick(50);
    assert.deepEqual(rows(p).filter(l => l === 'GIF'), ['GIF']); assert.equal(rows(p).at(-1), 'GIF');
    assert.equal(p.choice('GIF').getAttribute('aria-pressed'), 'false'); assert.match(p.choice('GIF').textContent, /No sound, up to 480 px wide$/);
    await p.click(p.choice('GIF')); assert.equal(p.choice('GIF').getAttribute('aria-pressed'), 'true');
    await p.click('.confirm');
    const sent = p.sent(); assert.equal(sent.url, 'https://files.test/cat.mp4'); assert.equal(sent.format, 'gif'); assert.equal(sent.quality, 'GIF');
    for (const key of ['videoStream', 'audioStream', 'youtubeFormat', 'qualityHeight', 'estimatedBytes', 'clip']) assert.equal(sent[key], undefined, key);
    assert.equal(kept, undefined, 'the usual quality stays');
    for (const name of ['Audio', 'Clip']) { await p.click([...p.root().querySelectorAll('[role=tab]')].find(t => t.textContent === name)); assert.doesNotMatch(p.root().querySelector('.media-tab-content:not([hidden])').textContent, /GIF/); }
  } finally { p.close(); }
});

test('a page video is sent as a GIF by its page, with best available still first', async () => {
  const p = await page(post(1, 'blob:https://x.com/1', 'Jump'), { duration: 8, inspect: inspected(QUALITIES) });
  try {
    await p.open(); await tick(50);
    assert.match(pressed(p), /Best available/); assert.equal(rows(p).at(-1), 'GIF');
    await p.click(p.choice('GIF')); await p.click('.confirm');
    assert.equal(p.sent().url, 'https://x.com/u/status/1'); assert.equal(p.sent().format, 'gif'); assert.equal(p.sent().youtubeFormat, undefined);
  } finally { p.close(); }
});

test('GIF is not offered for long, live, protected, ad or AV1-only videos', async () => {
  const shorts = '<div id="shorts-player" class="ad-showing"><video src="blob:https://www.youtube.com/1"></video></div>';
  const cases = { long: [site, { ...files, duration: 60 }], live: [site, { ...files, duration: Infinity }], unknown: [site, { ...files, duration: NaN }],
    av1: [site, { ...files, duration: 8, inspect: inspected([{ height: 720, codec: 'av1', videoStream: 0 }]) }], ad: [shorts, { url: YOUTUBE, duration: 8 }],
    fine: [shorts.replace('ad-showing', ''), { url: YOUTUBE, duration: 8 }], locked: [site, { ...files, duration: 8 }] };
  for (const [name, [markup, options]] of Object.entries(cases)) {
    const p = await page(markup, options);
    if (name === 'locked') Object.defineProperty(p.videos[0], 'mediaKeys', { value: {} });
    try { await p.open(); await tick(50); assert.equal(!!p.choice('GIF'), name === 'fine', name); } finally { p.close(); }
  }
});

test('GIF goes away, and cannot be sent, when the video turns out longer', async () => {
  const p = await page(site, { ...files, duration: 10 });
  try {
    await p.open(); await tick(50); await p.click(p.choice('GIF')); assert.equal(p.q('.confirm').disabled, false);
    Object.defineProperty(p.videos[0], 'duration', { get: () => 60 }); p.videos[0].dispatchEvent(new p.window.Event('loadedmetadata')); await tick();
    assert.equal(p.choice('GIF'), undefined); assert.equal(p.q('.confirm').disabled, true);
    await p.click('.confirm'); assert.equal(p.sent(), undefined);
  } finally { p.close(); }
});

test('a picture is a request of its own, and an older app says to update', async () => {
  const picture = downloadRequest('https://media.tenor.com/WlMtHcJhyNcAAAA1/cat.webp', undefined, { format: 'gif', picture: true, showOptions: true });
  assert.equal(picture.action, 'gif'); assert.equal(picture.format, 'gif'); assert.equal(picture.picture, undefined);
  assert.throws(() => downloadRequest('https://a.test/a.webp', undefined, { format: 'mp4', picture: true }));
  const say = async (request, message) => {
    const store = {}, api = { storage: { local: { get: async () => store, set: async v => Object.assign(store, v) } }, action: { setBadgeText: async () => {}, setBadgeBackgroundColor: async () => {}, setTitle: async () => {} },
      runtime: { sendNativeMessage: async (_, m) => ({ version: 1, requestId: m.requestId, status: 'rejected', message }) } };
    return (await handoff(api, request)).message;
  };
  for (const message of ['Unsupported Syphon browser request.', 'Invalid original download page.', 'Invalid download options.', 'Invalid video inspection reference.', 'Browser sign-in is supported for downloads and media inspection.'])
    assert.equal(await say(picture, message), 'Update Syphon to save GIFs.', message);
  assert.equal(await say(picture, 'Download cancelled.'), 'Download cancelled.');
  const old = 'Invalid media selection.';
  assert.equal(await say(downloadRequest(WATCH, undefined, { format: 'gif' }), old), 'Update Syphon to save GIFs.');
  assert.equal(await say(downloadRequest(WATCH, undefined, { format: 'mp4' }), old), old);
  const signed = { storage: { local: { get: async () => ({ useBrowserSignin: true }) } }, permissions: { contains: async () => true }, cookies: { getAll: async () => [] } };
  assert.equal((await withBrowserContext(signed, picture)).context.url, picture.url);
});
