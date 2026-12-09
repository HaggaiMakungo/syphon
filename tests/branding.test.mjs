import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
const root = new URL('../', import.meta.url);
const bytes = path => readFile(new URL(path, root));
const ribbon = size => bytes(`brand/charcoal-lavender-ribbon-${size}.png`);

test('extension deploys the approved lavender ribbon icons without changing identity or required permissions', async () => {
  const manifest = JSON.parse(await bytes('extensions/syphon/manifest.json'));
  assert.ok(manifest.key);
  assert.deepEqual(manifest.permissions.toSorted(), ['activeTab','contextMenus','nativeMessaging','storage','notifications'].toSorted());
  for (const size of [16,32,48,64,128]) {
    const name = `brand/icon-${size}.png`;
    assert.equal(manifest.icons[size], name);
    assert.equal(manifest.action.default_icon[size], name);
    const icon = await bytes('extensions/syphon/' + name);
    assert.equal(icon.readUInt32BE(16), size);
    assert.equal(icon.readUInt32BE(20), size);
    assert.equal(icon[25], 6, 'Compact icons need RGBA transparency rather than a solid dark tile.');
    assert.deepEqual(icon, await ribbon(size));
  }
  assert.deepEqual(manifest.web_accessible_resources, [{ resources: ['brand/icon-64.png','fonts/chivo.ttf','fonts/zalandosansexpanded.ttf','art/arachne-grain.png'], matches: ['http://*/*','https://*/*'] }]);
  assert.deepEqual(await bytes('extensions/syphon/icon.png'), await ribbon(64));
});

test('the desktop app and installer use the approved ribbon artwork from brand/', async () => {
  const app = (await bytes('src/Syphon.App/Syphon.App.csproj')).toString();
  assert.match(app, /ApplicationIcon>\.\.\/\.\.\/brand\/charcoal-lavender-ribbon\.ico</);
  assert.match(app, /Include="\.\.\/\.\.\/brand\/charcoal-lavender-ribbon\.ico" Link="Assets\/syphon-app\.ico"/);
  assert.match(app, /Include="\.\.\/\.\.\/brand\/charcoal-lavender-ribbon-32\.png" Link="Assets\/syphon-app-32\.png"/);
  const setup = (await bytes('src/Syphon.Setup/Syphon.Setup.csproj')).toString();
  assert.match(setup, /Include="\.\.\/\.\.\/brand\/charcoal-lavender-ribbon-32\.png" Link="Brand\/lavender\.png"/);
  const nativeIcon = await bytes('brand/charcoal-lavender-ribbon.ico');
  for (let i = 0; i < nativeIcon.readUInt16LE(4); i++) {
    const offset = nativeIcon.readUInt32LE(6 + i * 16 + 12);
    assert.equal(nativeIcon.readUInt32LE(offset), 40, 'Icon frames must be DIBs.');
    assert.equal(nativeIcon.readUInt32LE(offset + 16), 0, 'Icon frames must be uncompressed.');
  }
  assert.equal(nativeIcon.readUInt16LE(2), 1);
  assert(nativeIcon.readUInt16LE(4) > 1, 'Windows icon must retain its multiple resolutions.');
  const sizes = Array.from({ length: nativeIcon.readUInt16LE(4) }, (_, i) => nativeIcon[6 + i * 16] || 256);
  assert.deepEqual(sizes.toSorted((a, b) => a - b), [16, 20, 24, 32, 40, 48, 64, 96, 128, 256]);
  assert.deepEqual(await bytes('extensions/syphon/brand/emblem.png'), await ribbon(256));
  assert.deepEqual(await bytes('extensions/syphon/brand/wordmark.png'), await bytes('brand/syphon_wordmark_clean.png'));
});
