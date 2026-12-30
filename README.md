<p align="center"><img src="brand/charcoal-lavender-ribbon-64.png" width="64" alt="Syphon"></p>

# Syphon

**A free download manager for Windows.** Get the file, the video or the whole playlist.

Paste a link, or send it from Chrome, Edge or Opera. Syphon downloads it, sorts it into the right folder and keeps going if your connection drops.

**[Download Syphon](https://haggaimakungo.github.io/syphon/)** · [Release notes for 0.2.0-beta.3](https://github.com/HaggaiMakungo/syphon/releases/tag/v0.2.0-beta.3) · Windows 10 and 11, x64

The current version is a pre-release. It has been tested on the developer's PC but not yet on a clean Windows install. Beta 20, the last version of the older C# app, stays on its [release page](https://github.com/HaggaiMakungo/syphon/releases/tag/v0.1.0-beta.20).

<p align="center"><img src="https://haggaimakungo.github.io/syphon/assets/syphon-floating.png" width="470" alt="Syphon's floating window: four downloads on the left, and the speed graph for the selected one on the right."></p>

## What it does

**Spotify playlists, saved as MP3s.** Paste a Spotify track or playlist. Syphon finds each song on YouTube, shows you the matches to check, and saves MP3s with the cover art and tags filled in.

**A playlist is one download.** A 40-video course shows up as one item with its own progress, saved in order. Open it to see each video.

**Expired links can be refreshed.** Some links stop working partway through. Get a new one from the same page and Syphon carries on from where it stopped, if the site allows it.

**Free, with nothing attached.** No trial, licence key or account. The code is public, and Syphon only goes online to download what you asked for.

It also checks before it saves:

- If a site sends a login page instead of your video, Syphon tells you and doesn't save an HTML file called `video.mp4`.
- The same link twice is one download. Syphon asks what you want, or follows the choice you saved.
- Quitting while something is downloading asks first. The X button can keep Syphon in the tray instead, and downloads carry on.
- Paste the SHA-256 from a website and **Check file** compares it with the finished file.
- With **Use browser sign-in** switched on, Syphon uses your browser session for sites that need you signed in. It is off until you turn it on.
- The floating window stays on screen while the main one is closed.

Finished files go into Videos, Music, Images, Documents, Programs, Compressed or Misc, or a folder you choose. Two downloads run at once by default, and large files can use up to four connections.

## Installing

Windows may show a SmartScreen warning, because the installer is self-signed for now. Choose **More info**, then **Run anyway**.

1. **Run the installer.** It installs for your account, so you don't need administrator approval. If Beta 20 is installed, Syphon copies its downloads list and settings the first time it starts, and setup can remove the old version.
2. **Add the browser extension.** Setup and Syphon's Help both walk you through it.
   - **Edge:** get [Syphon this](https://microsoftedge.microsoft.com/addons/detail/syphon-this/nfehkbmdcmpjcjmmbdcebbkjbaegflgm) from the Edge Add-ons store.
   - **Chrome or Opera:** open `chrome://extensions` or `opera://extensions`, turn on **Developer mode**, choose **Load unpacked** and pick the `extensions` folder in Syphon's install folder.
3. **Send it something.** Click **Syphon this** on a page with a video or a file, or paste a link into Syphon.

The installer includes FFmpeg, FFprobe and yt-dlp, so you don't need to install them. If WebView2 is missing, setup downloads it, so it needs an internet connection.

## Limits

- **Resuming depends on the site.** A download continues where it stopped only if the server supports it. Otherwise Syphon has to start it again.
- **Some videos can't be downloaded.** Syphon doesn't get around DRM, and it can't save private or members-only videos or record live streams. Supported sites vary.
- **0.2.0-beta.1 can't update itself.** If you have it, install 0.2.0-beta.2 yourself from the [releases page](https://github.com/HaggaiMakungo/syphon/releases). From 0.2.0-beta.2 on, Syphon checks for updates at startup and every 12 hours, and installs one only when you choose **Update now**. You can turn the check off in Settings.
- **Your list is stored on your PC.** Download links and history live in `%LOCALAPPDATA%\Syphon\tasks.db`. Links can contain access tokens, so treat that file as private.
- **A checksum shows what you downloaded.** It proves the file came from the publisher only if you compare it with a checksum you trust.

## Build it yourself

The current app is in [`tauri/`](tauri/): Rust for the engine and the app, with the windows in plain HTML. You need Windows x64, Rust 1.99.1 and Node with npm.

```powershell
# Run each test suite.
foreach ($crate in 'engine', 'core', 'host', 'setup', 'src-tauri') {
  cargo test --locked --manifest-path "tauri\$crate\Cargo.toml"
}

# Start the app in development.
cd tauri
npm ci
npm run dev
```

Downloading videos and music needs FFmpeg, FFprobe and yt-dlp. The installer is built on GitHub Actions by [`build-installer.yml`](.github/workflows/build-installer.yml), which builds those tools from pinned sources and then runs [`packaging/build-tauri-installer.ps1`](packaging/build-tauri-installer.ps1).

The older C# app is still in `src/`, and [CONTRIBUTING.md](CONTRIBUTING.md) still describes building it.

## Around the repository

| Path | What lives there |
|---|---|
| `tauri/engine` | HTTP transfers, connections, checkpoints and speed limits |
| `tauri/core` | The queue, saved history, recovery, video and music handling |
| `tauri/src-tauri` | The desktop app: windows, tray and browser connection |
| `tauri/src` | The app's windows, in HTML |
| `tauri/host` | The native host that connects the browser extension |
| `tauri/setup` | The installer and uninstaller |
| `extensions/syphon` | The Chrome, Edge and Opera extension |
| `packaging` | Pinned build inputs and installer assembly |
| `src`, `tests` | The older C# app (Beta 20) and its tests |

## Code signing policy

Releases up to now are self-signed. We plan to apply to SignPath Foundation for free code signing for open-source projects.

- Committer, reviewer and approver: [HaggaiMakungo](https://github.com/HaggaiMakungo)
- Every release is approved by hand before it is signed.

## Privacy

This program will not transfer any information to other networked systems unless specifically requested by the user or the person installing or operating it.

Two browser extension features are off until you turn them on. With "Show Syphon beside videos" on, Syphon asks a video's site which qualities it offers when the video plays. With "Use browser sign-in" on, Syphon sends that site's own cookies with its requests to the site.

Syphon checks for updates by reading a small file from haggaimakungo.github.io, 20 seconds after it starts and then every 12 hours. GitHub, which hosts that site, sees your IP address, as it would for any visit. You can turn the check off in Settings.

The browser extension, Syphon this, sends nothing to us or to any other server. When you use it, it passes the link or page you chose to the Syphon app on your PC, through the browser's native messaging. It keeps its settings and your last handoff in the browser's own storage for extensions. Neither Syphon nor the extension has analytics, tracking or an account.

## License

Syphon's original code is [MIT licensed](LICENSE). Bundled dependencies retain their [own licenses and notices](THIRD-PARTY-NOTICES.md). Source-material collection and the remaining distribution work are tracked separately; the project license does not replace those obligations.
