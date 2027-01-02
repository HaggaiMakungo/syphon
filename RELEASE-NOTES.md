# Syphon 0.2.0-beta.8

Pre-release for Windows x64. Clips take up less space, and Syphon no longer turns invisible.

## Download

**[Syphon-Setup-0.2.0-beta.8-win-x64.exe](https://github.com/HaggaiMakungo/syphon/releases/download/v0.2.0-beta.8/Syphon-Setup-0.2.0-beta.8-win-x64.exe)** · 76 MB · Windows 10 and 11, x64

On 0.2.0-beta.2 or later, you don't need to download anything: Syphon offers this version by itself, so choose **Update now**. The installer is self-signed, so SmartScreen may warn you. Choose **More info**, then **Run anyway**.

## What changed

- **Smaller clips.** Clips were saved at a higher quality than they needed, so a short clip could take up more space than the same part of the full video. In our tests they are now about 40 to 45% smaller, with no difference we could see. Fast, busy scenes can still come out a little larger than the original. Clips you have already saved stay as they are.
- **Syphon no longer turns invisible.** If WebView2, the Microsoft component that draws Syphon's windows, crashed, the windows stayed open but nothing showed in them. Syphon now opens them again within a few seconds, and your downloads keep running. Anything you were typing in them is lost. If they can't be brought back, Syphon tells you in a message.

The browser extension hasn't changed since 0.2.0-beta.7.

<details>
<summary><b>Install</b></summary>

- **From 0.2.0-beta.2 or later:** Syphon offers this version by itself, 20 seconds after it starts or at the next 12-hour check. Choose **Update now**. You can also choose **Check for updates now** in Settings.
- **From 0.2.0-beta.1 or Beta 20:** download `Syphon-Setup-0.2.0-beta.8-win-x64.exe` from this release and run it. A normal install needs no administrator approval, and it keeps your downloads and settings. If Beta 20 is installed, leave **Uninstall the older version afterwards** ticked to remove it.

Syphon needs WebView2, which comes with Windows 11 and up-to-date Windows 10. If it is missing, setup downloads it, so you need an internet connection.

</details>

<details>
<summary><b>Browser extension</b></summary>

- **Edge:** get [Syphon this](https://microsoftedge.microsoft.com/addons/detail/syphon-this/nfehkbmdcmpjcjmmbdcebbkjbaegflgm) from the store. The store has version 0.12.1, the newest. If you already have the store copy, Edge updates it by itself.
- **Chrome or Opera:** open `chrome://extensions` or `opera://extensions`, turn on **Developer mode**, choose **Load unpacked** and select the `extensions` folder inside Syphon's install folder. The same extension is attached here as `Syphon-Extension-for-0.2.0-beta.8.zip`.
- **Already loaded by hand:** setup replaces the files in Syphon's install folder. Choose **Reload** on Syphon this in the browser's extensions page, or restart the browser. It should then show "Version 0.12.1".

</details>

<details>
<summary><b>Known limits</b></summary>

- **Clips are video only, and start again if interrupted.** Some qualities can't be cut, so the Clip tab leaves them out.
- **GIFs made from videos** are up to 15 seconds long, 480 pixels wide and 15 frames a second, with no sound. For longer videos, save the video or a clip instead. Some videos use a format (AV1) that can't be made into a GIF. The extension's popup always saves the video; use the **Syphon this** button to choose GIF.
- **Save GIF needs a moving picture.** Still pictures are refused, and some sites block saving their pictures from outside the page.
- **Self-signed installer.** GitHub Actions built it from commit `BUILD-COMMIT`, and we signed it with Syphon's own self-signed certificate. Windows doesn't trust that certificate, so SmartScreen may warn you: choose **More info**, then **Run anyway**. We plan to apply to SignPath Foundation for trusted signing.
- **Testing so far.** Automated tests passed on GitHub. On the development PC, we also tried the smaller clips in a local build, and crashed WebView2 on purpose during a download. We haven't tried it on a clean Windows install, on a PC without WebView2, or as an update started from Beta 20. If **Update now** fails, Syphon stays as it was: download the installer from this release instead.
- **Video sites vary.** Syphon can't download private, members-only or DRM-protected videos and does not try to get around that. It doesn't record live streams.

</details>

<details>
<summary><b>Files in this release</b></summary>

| File | What it is |
|---|---|
| `Syphon-Setup-0.2.0-beta.8-win-x64.exe` | The installer. This is the only file you need. |
| `Syphon-Setup-0.2.0-beta.8-win-x64.exe.sig` | The installer's update signature. Syphon checks it before installing an update. |
| `build-manifest.json` | GitHub's build record: the commit, tool versions, and every installed file with its checksum. It lists the installer as built, before signing. |
| `SELF-SIGNING.txt` | The installer's checksums before and after signing, and the certificate we used. |
| `Syphon-0.2.0-beta.8-source.zip` | Syphon's source code at commit `BUILD-COMMIT`. |
| `Syphon-Extension-for-0.2.0-beta.8.zip` | The browser extension, for loading by hand. |
| `Syphon-FFmpeg-9.0.2-source-and-build-materials.zip` | Source, recipes, patches and build log for the bundled FFmpeg and FFprobe. |
| `Syphon-yt-dlp-2026.12.12-source-and-build-materials.zip` | yt-dlp's source, its pinned Python packages, the recipe and the build log. |
| `THIRD-PARTY-NOTICES.md`, `LICENSE.txt` | Licences. |
| `SHA256SUMS.txt` | SHA-256 checksums of every other file. |

The native source behind yt-dlp's Python runtime (CPython, PyInstaller's bootloader, curl and the other compiled packages) hasn't changed since Beta 20. It is published with that release as [`Syphon-native-source-and-build-materials.zip`](https://github.com/HaggaiMakungo/syphon/releases/download/v0.1.0-beta.20/Syphon-native-source-and-build-materials.zip), SHA-256 `86e3a2e4835c215b8bffe5cf9f291a63b7adb9c9e65b55458e5f6ba84ab77415`.

You only need the source files to rebuild Syphon or its tools. Syphon's own code is MIT licensed. The bundled tools keep their own licences, listed in `THIRD-PARTY-NOTICES.md`.

</details>

---

# Syphon 0.2.0-beta.7

Pre-release for Windows x64. Syphon now works with Opera.

## Download

**[Syphon-Setup-0.2.0-beta.7-win-x64.exe](https://github.com/HaggaiMakungo/syphon/releases/download/v0.2.0-beta.7/Syphon-Setup-0.2.0-beta.7-win-x64.exe)** · 76 MB · Windows 10 and 11, x64

On 0.2.0-beta.2 or later, you don't need to download anything: Syphon offers this version by itself, so choose **Update now**. The installer is self-signed, so SmartScreen may warn you. Choose **More info**, then **Run anyway**.

## What changed

- **Syphon works with Opera.** Setup and Help have an **Opera** tab beside Chrome and Edge, with the steps for adding the extension by hand.
- **Ready for the Opera add-ons store.** The store gives its copy of the extension a different ID, and this is the first version that accepts it. The extension isn't in that store yet.
- **YouTube qualities show on the first visit.** When you clicked through to a video, or from one video to the next, the **Syphon this** panel could say it couldn't list the qualities until you refreshed the page.

The YouTube fix needs extension 0.12.1: see **Browser extension** below.

<details>
<summary><b>Install</b></summary>

- **From 0.2.0-beta.2 or later:** Syphon offers this version by itself, 20 seconds after it starts or at the next 12-hour check. Choose **Update now**. You can also choose **Check for updates now** in Settings.
- **From 0.2.0-beta.1 or Beta 20:** download `Syphon-Setup-0.2.0-beta.7-win-x64.exe` from this release and run it. A normal install needs no administrator approval, and it keeps your downloads and settings. If Beta 20 is installed, leave **Uninstall the older version afterwards** ticked to remove it.

Syphon needs WebView2, which comes with Windows 11 and up-to-date Windows 10. If it is missing, setup downloads it, so you need an internet connection.

</details>

<details>
<summary><b>Browser extension</b></summary>

- **Edge:** get [Syphon this](https://microsoftedge.microsoft.com/addons/detail/syphon-this/nfehkbmdcmpjcjmmbdcebbkjbaegflgm) from the store. The store has version 0.12.1, with the YouTube fix above. If you already have the store copy, Edge updates it by itself.
- **Chrome or Opera:** open `chrome://extensions` or `opera://extensions`, turn on **Developer mode**, choose **Load unpacked** and select the `extensions` folder inside Syphon's install folder. The same extension is attached here as `Syphon-Extension-for-0.2.0-beta.7.zip`.
- **Already loaded by hand:** setup replaces the files in Syphon's install folder. Choose **Reload** on Syphon this in the browser's extensions page, or restart the browser. It should then show "Version 0.12.1".

</details>

<details>
<summary><b>Known limits</b></summary>

- **Clips are video only, and start again if interrupted.** Some qualities can't be cut, so the Clip tab leaves them out.
- **GIFs made from videos** are up to 15 seconds long, 480 pixels wide and 15 frames a second, with no sound. For longer videos, save the video or a clip instead. Some videos use a format (AV1) that can't be made into a GIF. The extension's popup always saves the video; use the **Syphon this** button to choose GIF.
- **Save GIF needs a moving picture.** Still pictures are refused, and some sites block saving their pictures from outside the page.
- **Self-signed installer.** GitHub Actions built it from commit `63415ae`, and we signed it with Syphon's own self-signed certificate. Windows doesn't trust that certificate, so SmartScreen may warn you: choose **More info**, then **Run anyway**. We plan to apply to SignPath Foundation for trusted signing.
- **Testing so far.** Automated tests passed on GitHub and on the development PC. We haven't tried it on a clean Windows install, on a PC without WebView2, or as an update started from Beta 20. If **Update now** fails, Syphon stays as it was: download the installer from this release instead.
- **Video sites vary.** Syphon can't download private, members-only or DRM-protected videos and does not try to get around that. It doesn't record live streams.

</details>

<details>
<summary><b>Files in this release</b></summary>

| File | What it is |
|---|---|
| `Syphon-Setup-0.2.0-beta.7-win-x64.exe` | The installer. This is the only file you need. |
| `Syphon-Setup-0.2.0-beta.7-win-x64.exe.sig` | The installer's update signature. Syphon checks it before installing an update. |
| `build-manifest.json` | GitHub's build record: the commit, tool versions, and every installed file with its checksum. It lists the installer as built, before signing. |
| `SELF-SIGNING.txt` | The installer's checksums before and after signing, and the certificate we used. |
| `Syphon-0.2.0-beta.7-source.zip` | Syphon's source code at commit `63415ae`. |
| `Syphon-Extension-for-0.2.0-beta.7.zip` | The browser extension, for loading by hand. |
| `Syphon-FFmpeg-9.0.2-source-and-build-materials.zip` | Source, recipes, patches and build log for the bundled FFmpeg and FFprobe. |
| `Syphon-yt-dlp-2026.12.12-source-and-build-materials.zip` | yt-dlp's source, its pinned Python packages, the recipe and the build log. |
| `THIRD-PARTY-NOTICES.md`, `LICENSE.txt` | Licences. |
| `SHA256SUMS.txt` | SHA-256 checksums of every other file. |

The native source behind yt-dlp's Python runtime (CPython, PyInstaller's bootloader, curl and the other compiled packages) hasn't changed since Beta 20. It is published with that release as [`Syphon-native-source-and-build-materials.zip`](https://github.com/HaggaiMakungo/syphon/releases/download/v0.1.0-beta.20/Syphon-native-source-and-build-materials.zip), SHA-256 `86e3a2e4835c215b8bffe5cf9f291a63b7adb9c9e65b55458e5f6ba84ab77415`.

You only need the source files to rebuild Syphon or its tools. Syphon's own code is MIT licensed. The bundled tools keep their own licences, listed in `THIRD-PARTY-NOTICES.md`.

</details>

---

# Syphon 0.2.0-beta.6

Pre-release for Windows x64. Save GIFs from almost anywhere: turn a short video into a GIF, or right-click a GIF on any page.

## Download

**[Syphon-Setup-0.2.0-beta.6-win-x64.exe](https://github.com/HaggaiMakungo/syphon/releases/download/v0.2.0-beta.6/Syphon-Setup-0.2.0-beta.6-win-x64.exe)** · 76 MB · Windows 10 and 11, x64

On 0.2.0-beta.2 or later, you don't need to download anything: Syphon offers this version by itself, so choose **Update now**. The installer is self-signed, so SmartScreen may warn you. Choose **More info**, then **Run anyway**.

## What changed

- **Turn short videos into GIFs.** On a video of up to 15 seconds, **Syphon this** shows **GIF** below the qualities in the Video tab. It works on YouTube Shorts and other sites as well as X.
- **Save GIFs from any page.** Right-click a picture and choose **Save GIF**. Real GIF files are saved exactly as they are, at any length, and moving WebP pictures are turned into GIFs. On GIPHY and Tenor you get the full-size GIF, even from a small preview. It also works on short videos that play directly on a page.

- **Downloads from pages with very long addresses** no longer fail when browser sign-in is on.

These need extension 0.12.0: see **Browser extension** below. GIFs go in your Images folder.

<details>
<summary><b>Install</b></summary>

- **From 0.2.0-beta.2 or later:** Syphon offers this version by itself, 20 seconds after it starts or at the next 12-hour check. Choose **Update now**. You can also choose **Check for updates now** in Settings.
- **From 0.2.0-beta.1 or Beta 20:** download `Syphon-Setup-0.2.0-beta.6-win-x64.exe` from this release and run it. A normal install needs no administrator approval, and it keeps your downloads and settings. If Beta 20 is installed, leave **Uninstall the older version afterwards** ticked to remove it.

Syphon needs WebView2, which comes with Windows 11 and up-to-date Windows 10. If it is missing, setup downloads it, so you need an internet connection.

</details>

<details>
<summary><b>Browser extension</b></summary>

- **Edge:** get [Syphon this](https://microsoftedge.microsoft.com/addons/detail/syphon-this/nfehkbmdcmpjcjmmbdcebbkjbaegflgm) from the store. The store has version 0.9.0 until Microsoft approves a newer one, so GIFs, the Clip tab and the Shorts fix arrive there later. To have them now, load the extension by hand as for Chrome, and remove the store copy so you don't have two.
- **Chrome:** open `chrome://extensions`, turn on **Developer mode**, choose **Load unpacked** and select the `extensions` folder inside Syphon's install folder. The same extension is attached here as `Syphon-Extension-for-0.2.0-beta.6.zip`.
- **Already loaded by hand:** setup replaces the files in Syphon's install folder. Choose **Reload** on Syphon this in the browser's extensions page, or restart the browser. It should then show "Version 0.12.0".

</details>

<details>
<summary><b>Known limits</b></summary>

- **Clips are video only, and start again if interrupted.** Some qualities can't be cut, so the Clip tab leaves them out.
- **GIFs made from videos** are up to 15 seconds long, 480 pixels wide and 15 frames a second, with no sound. For longer videos, save the video or a clip instead. Some videos use a format (AV1) that can't be made into a GIF. The extension's popup always saves the video; use the **Syphon this** button to choose GIF.
- **Save GIF needs a moving picture.** Still pictures are refused, and some sites block saving their pictures from outside the page.
- **Self-signed installer.** GitHub Actions built it from commit `21b7be2`, and we signed it with Syphon's own self-signed certificate. Windows doesn't trust that certificate, so SmartScreen may warn you: choose **More info**, then **Run anyway**. We plan to apply to SignPath Foundation for trusted signing.
- **Testing so far.** Automated tests passed on GitHub and on the development PC. We haven't tried it on a clean Windows install, on a PC without WebView2, or as an update started from Beta 20. If **Update now** fails, Syphon stays as it was: download the installer from this release instead.
- **Video sites vary.** Syphon can't download private, members-only or DRM-protected videos and does not try to get around that. It doesn't record live streams.

</details>

<details>
<summary><b>Files in this release</b></summary>

| File | What it is |
|---|---|
| `Syphon-Setup-0.2.0-beta.6-win-x64.exe` | The installer. This is the only file you need. |
| `Syphon-Setup-0.2.0-beta.6-win-x64.exe.sig` | The installer's update signature. Syphon checks it before installing an update. |
| `build-manifest.json` | GitHub's build record: the commit, tool versions, and every installed file with its checksum. It lists the installer as built, before signing. |
| `SELF-SIGNING.txt` | The installer's checksums before and after signing, and the certificate we used. |
| `Syphon-0.2.0-beta.6-source.zip` | Syphon's source code at commit `21b7be2`. |
| `Syphon-Extension-for-0.2.0-beta.6.zip` | The browser extension, for loading by hand. |
| `Syphon-FFmpeg-9.0.2-source-and-build-materials.zip` | Source, recipes, patches and build log for the bundled FFmpeg and FFprobe. |
| `Syphon-yt-dlp-2026.12.12-source-and-build-materials.zip` | yt-dlp's source, its pinned Python packages, the recipe and the build log. |
| `THIRD-PARTY-NOTICES.md`, `LICENSE.txt` | Licences. |
| `SHA256SUMS.txt` | SHA-256 checksums of every other file. |

The native source behind yt-dlp's Python runtime (CPython, PyInstaller's bootloader, curl and the other compiled packages) hasn't changed since Beta 20. It is published with that release as [`Syphon-native-source-and-build-materials.zip`](https://github.com/HaggaiMakungo/syphon/releases/download/v0.1.0-beta.20/Syphon-native-source-and-build-materials.zip), SHA-256 `86e3a2e4835c215b8bffe5cf9f291a63b7adb9c9e65b55458e5f6ba84ab77415`.

You only need the source files to rebuild Syphon or its tools. Syphon's own code is MIT licensed. The bundled tools keep their own licences, listed in `THIRD-PARTY-NOTICES.md`.

</details>

---

# Syphon 0.2.0-beta.5

Pre-release for Windows x64. Save GIFs from X, keep just part of a video, see more of your downloads at once, and get the extension from the Edge Add-ons store.

## Download

**[Syphon-Setup-0.2.0-beta.5-win-x64.exe](https://github.com/HaggaiMakungo/syphon/releases/download/v0.2.0-beta.5/Syphon-Setup-0.2.0-beta.5-win-x64.exe)** · 76 MB · Windows 10 and 11, x64

On 0.2.0-beta.2 or 0.2.0-beta.3, you don't need to download anything: Syphon offers this version by itself, so choose **Update now**. The installer is self-signed, so SmartScreen may warn you. Choose **More info**, then **Run anyway**.

## What changed

- **Save GIFs from X.** **Syphon this** on a GIF now offers a real GIF, which loops anywhere, or the original MP4, which is smaller and sharper. GIFs go in your Images folder. This also needs extension 0.11.0.
- **Save a clip of a video.** The panel that opens from **Syphon this** on a video has a **Clip** tab. Pick a start and an end, and Syphon saves only that part. It needs extension 0.11.0: see **Browser extension** below.
- **Videos on X work better.** They are saved from your timeline as well as from a post, and are named after the post. If a public video fails with your browser sign-in, on any site, Syphon tries again without it. Browser sign-in no longer fails on sites whose cookies contain quotes or commas, which includes X.
- **YouTube Shorts** are now recognised by the extension.
- **The extension is in the Edge Add-ons store.** [Get Syphon this](https://microsoftedge.microsoft.com/addons/detail/syphon-this/nfehkbmdcmpjcjmmbdcebbkjbaegflgm), with no Developer mode needed. Setup and Help now take Edge users straight there. Chrome still needs the manual steps.
- **More downloads fit on screen.** Rows are shorter, the percentage stays visible when you select a download, and the backgrounds are plainer.
- **Syphon's windows act like an app, not a web page.** Dragging no longer highlights text, and the browser's right-click menu and shortcuts are gone. Text fields still work as usual.
- **Spotify playlists pause when YouTube limits downloads.** They keep their matches and offer **Try again**, instead of sending every song to Review. More song titles match, too.
- **yt-dlp 2026.12.12**, for the latest fixes to video sites.

<details>
<summary><b>Install</b></summary>

- **From 0.2.0-beta.2 or 0.2.0-beta.3:** Syphon offers this version by itself, 20 seconds after it starts or at the next 12-hour check. Choose **Update now**. You can also choose **Check for updates now** in Settings.
- **From 0.2.0-beta.1 or Beta 20:** download `Syphon-Setup-0.2.0-beta.5-win-x64.exe` from this release and run it. A normal install needs no administrator approval, and it keeps your downloads and settings. If Beta 20 is installed, leave **Uninstall the older version afterwards** ticked to remove it.

Syphon needs WebView2, which comes with Windows 11 and up-to-date Windows 10. If it is missing, setup downloads it, so you need an internet connection.

</details>

<details>
<summary><b>Browser extension</b></summary>

- **Edge:** get [Syphon this](https://microsoftedge.microsoft.com/addons/detail/syphon-this/nfehkbmdcmpjcjmmbdcebbkjbaegflgm) from the store. The store has version 0.9.0 until Microsoft approves 0.11.0, so GIFs, the Clip tab and the Shorts fix arrive there later. To have them now, load the extension by hand as for Chrome, and remove the store copy so you don't have two.
- **Chrome:** open `chrome://extensions`, turn on **Developer mode**, choose **Load unpacked** and select the `extensions` folder inside Syphon's install folder. The same extension is attached here as `Syphon-Extension-for-0.2.0-beta.5.zip`.
- **Already loaded by hand:** setup replaces the files in Syphon's install folder. Choose **Reload** on Syphon this in the browser's extensions page, or restart the browser. It should then show "Version 0.11.0".

</details>

<details>
<summary><b>Known limits</b></summary>

- **Clips are video only, and start again if interrupted.** Some qualities can't be cut, so the Clip tab leaves them out.
- **GIFs are for X only,** up to 15 seconds, 480 pixels wide and 15 frames a second. Longer ones can be saved as MP4. The extension's popup always saves the MP4; use the button on the GIF itself to choose.
- **Self-signed installer.** GitHub Actions built it from commit `3bcddf2`, and we signed it with Syphon's own self-signed certificate. Windows doesn't trust that certificate, so SmartScreen may warn you: choose **More info**, then **Run anyway**. We plan to apply to SignPath Foundation for trusted signing.
- **Testing so far.** Automated tests passed on GitHub and on the development PC. We haven't tried it on a clean Windows install, on a PC without WebView2, or as an update started from Beta 20. If **Update now** fails, Syphon stays as it was: download the installer from this release instead.
- **Video sites vary.** Syphon can't download private, members-only or DRM-protected videos and does not try to get around that. It doesn't record live streams.

</details>

<details>
<summary><b>Files in this release</b></summary>

| File | What it is |
|---|---|
| `Syphon-Setup-0.2.0-beta.5-win-x64.exe` | The installer. This is the only file you need. |
| `Syphon-Setup-0.2.0-beta.5-win-x64.exe.sig` | The installer's update signature. Syphon checks it before installing an update. |
| `build-manifest.json` | GitHub's build record: the commit, tool versions, and every installed file with its checksum. It lists the installer as built, before signing. |
| `SELF-SIGNING.txt` | The installer's checksums before and after signing, and the certificate we used. |
| `Syphon-0.2.0-beta.5-source.zip` | Syphon's source code at commit `3bcddf2`. |
| `Syphon-Extension-for-0.2.0-beta.5.zip` | The browser extension, for loading by hand. |
| `Syphon-FFmpeg-9.0.2-source-and-build-materials.zip` | Source, recipes, patches and build log for the bundled FFmpeg and FFprobe. |
| `Syphon-yt-dlp-2026.12.12-source-and-build-materials.zip` | yt-dlp's source, its pinned Python packages, the recipe and the build log. |
| `THIRD-PARTY-NOTICES.md`, `LICENSE.txt` | Licences. |
| `SHA256SUMS.txt` | SHA-256 checksums of every other file. |

The native source behind yt-dlp's Python runtime (CPython, PyInstaller's bootloader, curl and the other compiled packages) hasn't changed since Beta 20. It is published with that release as [`Syphon-native-source-and-build-materials.zip`](https://github.com/HaggaiMakungo/syphon/releases/download/v0.1.0-beta.20/Syphon-native-source-and-build-materials.zip), SHA-256 `86e3a2e4835c215b8bffe5cf9f291a63b7adb9c9e65b55458e5f6ba84ab77415`.

You only need the source files to rebuild Syphon or its tools. Syphon's own code is MIT licensed. The bundled tools keep their own licences, listed in `THIRD-PARTY-NOTICES.md`.

</details>

---

# Syphon 0.2.0-beta.3

Pre-release for Windows x64. It gets Syphon ready for the browser extension from the Microsoft Edge Add-ons store, and it is the first version that 0.2.0-beta.2 can install by itself.

## Download

**[Syphon-Setup-0.2.0-beta.3-win-x64.exe](https://github.com/HaggaiMakungo/syphon/releases/download/v0.2.0-beta.3/Syphon-Setup-0.2.0-beta.3-win-x64.exe)** · 76 MB · Windows 10 and 11, x64

On 0.2.0-beta.2, you don't need to download anything: Syphon offers this version by itself, so choose **Update now**. The installer is self-signed, so SmartScreen may warn you. Choose **More info**, then **Run anyway**.

## What changed

- **Syphon accepts the extension from the Edge Add-ons store** as well as the one you load by hand. The store gives its copy a different ID, and earlier versions only let in the hand-loaded one. The store listing is in Microsoft's review.
- **Browser extension 0.9.0.** The popup shows its version as "Version 0.9.0" instead of "Beta 20 · 0.8.5". Its help for connecting the app now points to the Syphon website instead of Developer mode.

<details>
<summary><b>Install</b></summary>

- **From 0.2.0-beta.2:** Syphon offers this version by itself, 20 seconds after it starts or at the next 12-hour check. Choose **Update now**. You can also choose **Check for updates now** in Settings.
- **From 0.2.0-beta.1 or Beta 20:** download `Syphon-Setup-0.2.0-beta.3-win-x64.exe` from this release and run it. A normal install needs no administrator approval, and it keeps your downloads and settings. If Beta 20 is installed, leave **Uninstall the older version afterwards** ticked to remove it.

Syphon needs WebView2, which comes with Windows 11 and up-to-date Windows 10. If it is missing, setup downloads it, so you need an internet connection.

</details>

<details>
<summary><b>Browser extension</b></summary>

If you loaded the extension by hand, setup replaces its files in Syphon's install folder. Open `edge://extensions` or `chrome://extensions` and choose **Reload** on Syphon this, or restart the browser. It should then show "Version 0.9.0".

If you haven't loaded it yet, open `chrome://extensions` or `edge://extensions`, turn on **Developer mode**, choose **Load unpacked** and select the `extensions` folder inside Syphon's install folder. The same extension is attached here as `Syphon-Extension-for-0.2.0-beta.3.zip`. Once the Edge Add-ons listing is live, you can install it from there instead.

</details>

<details>
<summary><b>Known limits</b></summary>

- **This is the first update from inside Syphon.** The update check, download and checks passed automated tests, but no installed copy has updated itself before. If **Update now** fails, Syphon stays as it was: download the installer from this release instead.
- **Self-signed installer.** GitHub Actions built it from commit `a3dab23`, and we signed it with Syphon's own self-signed certificate. Windows doesn't trust that certificate, so SmartScreen may warn you: choose **More info**, then **Run anyway**. We plan to apply to SignPath Foundation for trusted signing.
- **Testing so far.** Automated tests passed on GitHub and on the development PC. We haven't tried it on a clean Windows install, at display scaling above 100%, on a PC without WebView2, or as an update started from Beta 20.
- **Video sites vary.** Syphon can't download private, members-only or DRM-protected videos and does not try to get around that. It doesn't record live streams.

</details>

<details>
<summary><b>Files in this release</b></summary>

| File | What it is |
|---|---|
| `Syphon-Setup-0.2.0-beta.3-win-x64.exe` | The installer. This is the only file you need. |
| `Syphon-Setup-0.2.0-beta.3-win-x64.exe.sig` | The installer's update signature. Syphon checks it before installing an update. |
| `build-manifest.json` | GitHub's build record: the commit, tool versions, and every installed file with its checksum. It lists the installer as built, before signing. |
| `SELF-SIGNING.txt` | The installer's checksums before and after signing, and the certificate we used. |
| `Syphon-0.2.0-beta.3-source.zip` | Syphon's source code at commit `a3dab23`. |
| `Syphon-Extension-for-0.2.0-beta.3.zip` | The browser extension, for loading by hand. |
| `Syphon-FFmpeg-9.0.2-source-and-build-materials.zip` | Source, recipes, patches and build log for the bundled FFmpeg and FFprobe. |
| `Syphon-yt-dlp-2026.11.23-source-and-build-materials.zip` | yt-dlp's source, its pinned Python packages, the recipe and the build log. |
| `THIRD-PARTY-NOTICES.md`, `LICENSE.txt` | Licences. |
| `SHA256SUMS.txt` | SHA-256 checksums of every other file. |

The native source behind yt-dlp's Python runtime (CPython, PyInstaller's bootloader, curl and the other compiled packages) hasn't changed since Beta 20. It is published with that release as [`Syphon-native-source-and-build-materials.zip`](https://github.com/HaggaiMakungo/syphon/releases/download/v0.1.0-beta.20/Syphon-native-source-and-build-materials.zip), SHA-256 `86e3a2e4835c215b8bffe5cf9f291a63b7adb9c9e65b55458e5f6ba84ab77415`.

You only need the source files to rebuild Syphon or its tools. Syphon's own code is MIT licensed. The bundled tools keep their own licences, listed in `THIRD-PARTY-NOTICES.md`.

</details>

---

# Syphon 0.2.0-beta.2

Pre-release for Windows x64.

This version adds updates inside Syphon. After you install it, you won't need to download the next version by hand.

## What changed

- **Syphon checks for updates.** It looks for a newer version 20 seconds after it starts, then every 12 hours. When it finds one, it asks first.
- **Update now** downloads the installer in the background. Syphon installs it only if its size, checksum and signature all match what we published. Then Syphon closes, installs the new version in the same folder and opens again.
- **Skip this version** stops Syphon offering that version again. **Remind me later** hides it until the next check.
- **If downloads are running,** Syphon asks before installing. They are paused and can be resumed when Syphon opens again.
- **Settings has an Updates group** with **Check for updates now** and a switch to turn the check off. It uses the same setting as Beta 20.

## Install

1. Download `Syphon-Setup-0.2.0-beta.2-win-x64.exe` from this release.
2. Run it. A normal install needs no administrator approval. It installs over 0.2.0-beta.1 and keeps your downloads and settings.
3. If Beta 20 is installed, leave **Uninstall the older version afterwards** ticked to remove it. Your downloads and settings are kept either way.

0.2.0-beta.1 can't update itself, so install this version by hand. Beta 20 may offer it as an update. We haven't tested that route yet, so downloading the installer yourself is safer.

Syphon needs WebView2, which comes with Windows 11 and up-to-date Windows 10. If it is missing, setup downloads it, so you need an internet connection.

## Browser extension

The extension hasn't changed since 0.2.0-beta.1. If you loaded it then, you don't need to do anything.

If you haven't loaded it yet, open `chrome://extensions` or `edge://extensions`, turn on **Developer mode**, choose **Load unpacked** and select the `extensions` folder inside Syphon's install folder. Setup can open that folder for you at the end. The same extension is attached here as `Syphon-Extension-for-0.2.0-beta.2.zip`. It is not in the browser stores yet.

## Known limits

- **Updating hasn't been tried end to end.** The update check, download and checks passed automated tests. No installed copy has updated itself yet, because this is the first version that can. The first real update will be from this version to the next.
- **Self-signed installer.** GitHub Actions built it from commit `2efd04c`, and we signed it with Syphon's own self-signed certificate. Windows doesn't trust that certificate, so SmartScreen may warn you: choose **More info**, then **Run anyway**. We plan to apply to SignPath Foundation for trusted signing.
- **Testing so far.** Automated tests passed on GitHub and on the development PC. We haven't tried it on a clean Windows install, at display scaling above 100%, on a PC without WebView2, or as an update started from Beta 20.
- **Video sites vary.** Syphon can't download private, members-only or DRM-protected videos and does not try to get around that. It doesn't record live streams.

## Files in this release

| File | What it is |
|---|---|
| `Syphon-Setup-0.2.0-beta.2-win-x64.exe` | The installer. This is the only file you need. |
| `Syphon-Setup-0.2.0-beta.2-win-x64.exe.sig` | The installer's update signature. Syphon checks it before installing an update. |
| `build-manifest.json` | GitHub's build record: the commit, tool versions, and every installed file with its checksum. It lists the installer as built, before signing. |
| `SELF-SIGNING.txt` | The installer's checksums before and after signing, and the certificate we used. |
| `Syphon-0.2.0-beta.2-source.zip` | Syphon's source code at commit `2efd04c`. |
| `Syphon-Extension-for-0.2.0-beta.2.zip` | The browser extension, for loading by hand. |
| `Syphon-FFmpeg-9.0.2-source-and-build-materials.zip` | Source, recipes, patches and build log for the bundled FFmpeg and FFprobe. |
| `Syphon-yt-dlp-2026.11.23-source-and-build-materials.zip` | yt-dlp's source, its pinned Python packages, the recipe and the build log. |
| `THIRD-PARTY-NOTICES.md`, `LICENSE.txt` | Licences. |
| `SHA256SUMS.txt` | SHA-256 checksums of every other file. |

The native source behind yt-dlp's Python runtime (CPython, PyInstaller's bootloader, curl and the other compiled packages) hasn't changed since Beta 20. It is published with that release as [`Syphon-native-source-and-build-materials.zip`](https://github.com/HaggaiMakungo/syphon/releases/download/v0.1.0-beta.20/Syphon-native-source-and-build-materials.zip), SHA-256 `86e3a2e4835c215b8bffe5cf9f291a63b7adb9c9e65b55458e5f6ba84ab77415`.

You only need the source files to rebuild Syphon or its tools. Syphon's own code is MIT licensed. The bundled tools keep their own licences, listed in `THIRD-PARTY-NOTICES.md`.

---

# Syphon 0.1.0-beta.20 — your loading program

Released 28 October 2026 · Windows x64.

Videos, music, images, software, whole archives. Whatever you need for what comes next.

## What changed

- A rebuilt desktop interface, rounded windows, Phosphor icons and the restored smooth Syphon logo.
- A floating monitor for one download or the whole queue, with expanded and compact views.
- A quick, repeating fill animation in the taskbar and tray while downloads run, with a completion shimmer.
- Redesigned New Download, batch, file details, history, speed-limit, confirmation and browser-connection windows.
- A compact browser companion with page-link selection, media detection, better video titles and outside-click dismissal.
- Images and Compressed join Videos, Music, Documents, Programs and Misc as default download folders. Custom destinations stay yours.
- Broader supported video-page extraction, including Facebook page URLs; available formats depend on the source.
- The app starts in the tray. Opening New Download does not reveal the main window. Open folder selects the downloaded item.
- Statistics use the space available in a maximized window.
- Download safety, duplicate handling, completion controls and verified update support from the preceding release are retained.

## Fixes

The tray popup could lose focus while already closing and call Close a second time, terminating the app. The close transition is now guarded and covered by a regression test. Open folder now uses the Windows shell selection API for completed files. Window border handling, page alignment, transfer-card overflow and icon animation refreshes were also revised.

## Install and browser setup

Use the Windows x64 installer from this release. It includes the application runtime, FFmpeg, FFprobe, yt-dlp, Node and the unpacked extension. WebView2 is downloaded if absent. Setup preserves downloaded files, history and preferences by default.

For Chrome, Edge or Vivaldi, enable browser integration in setup, open the browser’s extensions page, enable Developer mode and load the included Extensions folder under Program Files\Syphon. Reload an existing extension and refresh open pages after upgrading. Store distribution is not available yet.

## Checks and limits

Engine, browser, packaging, desktop workflow, update and tray-lifecycle tests were run on the development PC. The final installer is checked by extracting its payload, validating hashes and running its bundled media tools. This is not clean-machine or VM certification.

The installer uses the existing local self-signed certificate without a timestamp. It is not publicly trusted; Windows warnings may remain. No private key or trust-store modification is included.

Source support varies. Private, inaccessible and DRM-protected media may be unavailable; this release does not bypass DRM or record live streams. Media jobs can restart on Resume. Ordinary-file bandwidth caps do not govern media subprocesses.

The release includes SHA-256 checksums, the exact application source revision, and the matching native-runtime and FFmpeg source/build-material archives. Those source archives are optional for running Syphon. Original application code is MIT; bundled components retain their own licences.
