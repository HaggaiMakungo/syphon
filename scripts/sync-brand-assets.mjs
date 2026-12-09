import { copyFile, mkdir } from 'node:fs/promises';

const root = new URL('../', import.meta.url);
const icons = new URL('brand/', root);
const source = size => new URL('charcoal-lavender-ribbon-' + size + '.png', icons);

const prefix = 'extensions/syphon/brand/';
await mkdir(new URL(prefix, root), { recursive: true });
for (const size of [16, 24, 32, 48, 64, 128])
  await copyFile(source(size), new URL(prefix + 'icon-' + size + '.png', root));
await copyFile(source(256), new URL(prefix + 'emblem.png', root));
await copyFile(new URL('brand/syphon_wordmark_clean.png', root), new URL(prefix + 'wordmark.png', root));
await copyFile(source(64), new URL('extensions/syphon/icon.png', root));
