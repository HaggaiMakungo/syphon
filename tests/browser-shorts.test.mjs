// The live Shorts page keeps an empty, hidden watch player beside the visible Shorts player.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import { createRequire } from 'node:module';
import { readYoutubePlayer } from '../extensions/syphon/player-metadata.js';
const { JSDOM } = createRequire(new URL('../.tools/extension-test/package.json', import.meta.url))('jsdom');
const id = 'yO7ciM9Fj6Q', other = 'YE7VzlLtp-4';

async function shortsPage() {
  const dom = new JSDOM(`<div id="shorts-player"><video id="short" src="blob:https://www.youtube.com/6"></video></div>
    <div id="movie_player"><video id="watch"></video></div>`, { url: `https://www.youtube.com/shorts/${id}`, runScripts: 'outside-only' });
  dom.window.HTMLVideoElement.prototype.getBoundingClientRect = function () {
    return this.id === 'short' ? { width: 351, height: 624, top: 64, bottom: 688, left: 400, right: 751 } : { width: 0, height: 0, top: 0, bottom: 0, left: 0, right: 0 };
  };
  dom.window.eval(await fs.readFile(new URL('../extensions/syphon/media-model.js', import.meta.url), 'utf8'));
  return dom;
}

test('a Short is offered even with the hidden watch player on the page', async () => {
  const { window } = await shortsPage();
  try {
    const short = window.document.querySelector('#short');
    const [option] = window.SyphonMedia.collect(short).options;
    assert.equal(option?.url, `https://www.youtube.com/watch?v=${id}`);
    assert.equal(option.youtube, true);
    assert.equal(window.SyphonMedia.mainPlayer(window.document.querySelectorAll('video')), short);
  } finally { window.close(); }
});

test('player details come from the player that shows the page\'s video', () => {
  const saved = [globalThis.document, globalThis.location, globalThis.ytInitialPlayerResponse];
  const response = videoId => ({ videoDetails: { videoId }, playabilityStatus: { status: 'OK' } });
  const players = { '#movie_player': { getPlayerResponse: () => response(other) }, '#shorts-player': { getPlayerResponse: () => response(id) } };
  try {
    globalThis.document = { querySelector: selector => players[selector] ?? null };
    globalThis.ytInitialPlayerResponse = response(other);
    globalThis.location = { href: `https://www.youtube.com/shorts/${id}` };
    assert.equal(readYoutubePlayer().videoId, id);
    globalThis.location = { href: `https://www.youtube.com/watch?v=${other}` };
    assert.equal(readYoutubePlayer().videoId, other);
  } finally { [globalThis.document, globalThis.location, globalThis.ytInitialPlayerResponse] = saved; }
});
