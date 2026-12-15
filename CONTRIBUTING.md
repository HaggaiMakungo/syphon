# Working on Syphon

The current app is in `tauri/`. It is written in Rust, and its windows are plain HTML pages in `tauri/src`. The older C# app (Beta 20) is still in `src/`; see [Working on the C# app](#working-on-the-c-app) at the end.

You need Windows x64, Git, Rust 1.99.1 (the version GitHub Actions builds with) and Node with npm.

## Running the app

```powershell
cd tauri
npm ci
$env:SYPHON_DATA = "$env:TEMP\syphon-dev\data"
$env:SYPHON_DOWNLOADS = "$env:TEMP\syphon-dev\downloads"
npm run dev
```

Set `SYPHON_DATA` and `SYPHON_DOWNLOADS` every time. Without them the development app uses the same download list as an installed Syphon (`%LOCALAPPDATA%\Syphon`) and saves into your real Downloads folder.

Videos and music need FFmpeg, FFprobe, yt-dlp and Node. The app looks for them in this order: the folder in `SYPHON_MEDIA_DIRECTORY` if you set it, a `tools` folder beside the app, the app's own folder, `C:\ffmpeg\bin` and `C:\Program Files\nodejs`, a `.tools\media` folder in any parent folder, and finally `PATH`.

To work on a window's layout, open `tauri/src/index.html` in a browser. Outside the app it fills itself with sample downloads, so you can change the page without building anything.

The browser extension talks to the app through a native host that only the installer registers. To test the extension against your changes, build and install the app.

## Tests

Each Rust package has its own tests. GitHub Actions runs all five:

```powershell
foreach ($crate in 'engine', 'core', 'host', 'setup', 'src-tauri') {
  cargo test --locked --manifest-path "tauri\$crate\Cargo.toml"
}
```

The extension's tests need Node 20 or later:

```powershell
node --test tests/browser-*.test.mjs
```

The scripts in `tauri/ci` check that the two apps can hand work to each other. Each runs in a temporary folder and never touches an installed Syphon, its data, the browser or the registry:

| Script | What it checks |
|---|---|
| `interop.ps1` | The C# and Rust apps can each take over the other's download history. |
| `handoff.ps1` | Both native hosts can hand a download to the Rust app. |
| `media.ps1` | Both native hosts can look up and download a video through the Rust app. |
| `music.ps1` | A playlist and a Spotify album download to the end, and the C# app can still read them. |

`tauri/engine` also has two small tools. `testserver` serves a test file with or without range support, and `syphon-dl` downloads one link from the command line.

Tests use their own folders. Never use your own download history or downloads as test data.

## Building the installer

GitHub Actions builds the installer with [`build-installer.yml`](.github/workflows/build-installer.yml). It builds FFmpeg, FFprobe and yt-dlp from pinned sources, runs every test suite, then calls [`packaging/build-tauri-installer.ps1`](packaging/build-tauri-installer.ps1). The run keeps the installer, the tools and their source as artifacts.

To attach one of those artifacts to a release without uploading it yourself, run [`attach-release-asset.yml`](.github/workflows/attach-release-asset.yml) by hand. It checks the file's SHA-256 before attaching it.

See [packaging/README.md](packaging/README.md) for the pinned inputs.

## Download history

The app keeps its list in `tasks.db`, a SQLite file at schema version 9, the same version as Beta 20. Both apps must be able to read it, so run `tauri/ci/interop.ps1` after changing how it is stored. Write changes to a download and its browser record together, and never overwrite a file that is already at the destination.

## Working on the C# app

The C# app builds with the .NET SDK pinned in `global.json`. `./bootstrap.ps1` downloads that SDK into this checkout's `.tools` folder without changing your system.

```powershell
./bootstrap.ps1
./build.ps1 -Test
./run.ps1
```

`./build.ps1 -Test` runs the standard checks. Add `-Internet` for public HTTPS tests, `-Media` for tests that need FFmpeg, FFprobe and yt-dlp, or `-Large` for a transfer over 4 GiB, which needs about 4.1 GiB of free space.

## Licence

Syphon's code is MIT licensed. Keep the third-party notices and the pinned input records intact when you change dependencies.
