import { copyFile, mkdir } from 'node:fs/promises';

const root = new URL('../', import.meta.url);
const icons = new URL('design/brand/arachne/', root);
const source = size => new URL('charcoal-lavender-ribbon-' + size + '.png', icons);
const ico = new URL('charcoal-lavender-ribbon.ico', icons);

for (const prefix of ['src/Syphon.Desktop/DesktopAssets/brand/', 'extensions/syphon/brand/']) {
  await mkdir(new URL(prefix, root), { recursive: true });
  for (const size of [16, 24, 32, 48, 64, 128])
    await copyFile(source(size), new URL(prefix + 'icon-' + size + '.png', root));
  await copyFile(source(256), new URL(prefix + 'emblem.png', root));
  await copyFile(new URL('design/brand/syphon_wordmark_clean.png', root), new URL(prefix + 'wordmark.png', root));
}
for (const [file, destination] of [
  [source(256), 'src/Syphon.Desktop/Assets/Brand/syphon_window_icon.png'],
  [source(256), 'src/Syphon.Desktop/Assets/Brand/syphon_emblem_transparent.png'],
  [ico, 'src/Syphon.Desktop/Assets/Brand/syphon_windows.ico'],
  [source(64), 'extensions/syphon/icon.png'],
  [source(32), 'src/Syphon.Arachne/assets/syphon-app-32.png'],
  [ico, 'src/Syphon.Arachne/assets/syphon-app.ico'],
]) await copyFile(file, new URL(destination, root));
