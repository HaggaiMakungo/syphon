# Publishing a Syphon beta

The installer, unpacked-extension ZIP and source archives are GitHub Release assets. GitHub Pages contains only the lightweight static site and links to those assets. Users need the installer; source downloads are optional.

## Preserve build identity

Use the clean application revision recorded by the installer build, not an arbitrary later documentation commit, for the release tag and application source archive. Keep the installer unchanged after signing. Match its size and SHA-256 against the versioned build receipt.

Keep the native and FFmpeg source companions named in that receipt alongside the installer. Export the application archive with `git -c core.autocrlf=false archive` from the recorded revision. Verify ZIP file contents against Git blob identities, not just the archive filename.

Create `SHA256SUMS.txt` covering each uploaded asset except itself. Avoid including private keys, local credentials, user downloads, private research or inspiration material.

## Release first

Create a draft marked as a prerelease. Upload all selected assets. Compare GitHub's recorded SHA-256 digest and size to the local inventory for every upload. Reuse an existing upload only when both match; do not silently replace a different published artifact.

Publish only after uploads and release notes are checked. Explain self-signing, optional source downloads, manual browser-extension setup and remaining acceptance limits. Keep historical build-time receipts unchanged and describe later publication in a separate release record.

### Release notes layout (`0.2.0-beta.3+`)

GitHub lists the release files after the notes, so the notes must put the download first. Each version in `RELEASE-NOTES.md` has, in this order:

1. One or two sentences on what the version is for.
2. `## Download`: a bold link to the installer, its size and the supported Windows versions, then one line for people already on the previous version (it arrives as an update) and the SmartScreen note.
3. `## What changed`: a short list.
4. `Install`, `Browser extension`, `Known limits` and `Files in this release`, each folded in `<details>` with a bold `<summary>`. Leave a blank line after `<summary>` and before `</details>`, or GitHub shows the markdown inside as plain text.

The release body is that version's section without its `#` title, because GitHub shows the release title above it.

## Build the Pages site

`prepare_public_page.py` requires a published matching prerelease record from GitHub. It validates release-asset identities, replaces local download links with their actual GitHub URLs, removes preview labels and adds the application source link. The site's `release.json` records the published URLs.

Example (paths are local staging directories):

```text
python packaging/prepare_public_page.py --preview <verified-preview> --release-files <published-assets> --release-record <github-release.json> --output <new-site-directory>
```

Publish only that small directory to the `gh-pages` branch root, including `.nojekyll`. Configure Pages to deploy from that branch. Keep binaries and source archives out of the Pages branch.

Run `tests/release_page_browser_test.mjs` against the site with its fourth argument set to `public`. It checks desktop/mobile layout, keyboard access, fonts/images and release download responses. Check the anonymous release API as well as the public page before reporting publication complete.

## Scope of evidence

A published prerelease is not clean-machine certification, trusted code signing, legal certification or a promise of byte-identical dependency rebuilds. Preserve the exact acceptance status in the release notes. Browser store publication is a separate task.

## Tauri NSIS installer (`0.2.0-beta.1+`)

Build the per-user Windows NSIS installer from `tauri/` with:

```powershell
./packaging/build-tauri-installer.ps1 -OutputDirectory artifacts/tauri-installer-0.2.0-beta.1
```

This builds `syphon-host.exe` (`tauri/host`), stages `extensions/syphon` and the bundled media tools (`ffmpeg.exe`, `ffprobe.exe`, `yt-dlp.exe`, `node.exe`), compiles the NSIS installer via `tauri/src-tauri/nsis.conf.json` (with `tauri/src-tauri/windows/hooks.nsh`), and writes `Syphon-Setup-<version>-win-x64.exe` plus `SHA256SUMS.txt`.

To apply the local self-signed Authenticode signature (requires PowerShell 7):

```powershell
pwsh -File packaging/self-sign-installer.ps1 `
  -Installer artifacts/tauri-installer-0.2.0-beta.1/Syphon-Setup-0.2.0-beta.1-win-x64.exe `
  -OutputDirectory artifacts/tauri-installer-0.2.0-beta.1-signed
```

### Update signing (`0.2.0-beta.2+`)

From 0.2.0-beta.2, Syphon checks `https://haggaimakungo.github.io/syphon/updates/latest.json` at startup and every 12 hours. It installs an update only if the installer's size, SHA-256 and update signature all match that file, and only if the installer comes from this repository's releases.

The update key is separate from the Authenticode certificate. Its public half is `tauri/src-tauri/updater.pub`; while that file is empty, Syphon never offers an update. The maintainer creates the key once and keeps the private half and its password out of the repository, with a backup. Without that key, installed copies can't be updated any more.

```powershell
cd tauri
npx tauri signer generate -w "$env:USERPROFILE\.syphon\updater.key"
```

Put the printed public key in `tauri/src-tauri/updater.pub` before building the release.

Sign the installer exactly as it will be published, so after self-signing, because that changes the file:

```powershell
./packaging/sign-update.ps1 -Installer artifacts/<signed-folder>/Syphon-Setup-<version>-win-x64.exe -KeyPath "$env:USERPROFILE\.syphon\updater.key"
```

It refuses an installer whose version differs from `tauri.conf.json`, and a key that doesn't match `updater.pub`. It writes `<installer>.sig` and `latest.json` next to the installer. After the release and its installer are public, put `latest.json` at `updates/latest.json` on the `gh-pages` branch. Publishing it earlier would offer a file that can't be downloaded yet.

During an update, Syphon starts the downloaded installer with `/S /UPDATE /NS /R /ARGS --open|--background /CurrentUser|/AllUsers /D=<install folder>` and quits. Setup waits up to 30 seconds for Syphon to close, installs over the same folder without new shortcuts, and opens Syphon again.

### Cloud build workflow (`build-installer.yml`)

To build the unsigned installer cleanly on GitHub-hosted `windows-2025` runners, trigger **Build unsigned installer** (`.github/workflows/build-installer.yml`) manually via **Actions → Run workflow** on the target commit.

It runs three jobs without caches:
1. `ffmpeg`: builds `ffmpeg.exe` and `ffprobe.exe` from pinned sources and uploads them alongside `ffmpeg-source-and-logs` (inputs, recipes, patches, build record, commands, and `build.log`).
2. `ytdlp`: builds `yt-dlp.exe` from pinned inputs and uploads it alongside `ytdlp-source-and-logs` (inputs, `build-record.json`, notices, and `build.log`).
3. `installer`: fetches pinned `node.exe`, runs the locked Rust test suites, builds the unsigned installer via `packaging/build-tauri-installer.ps1 -DependencyRoot ...`, and uploads `syphon-installer` containing `Syphon-Setup-<version>-win-x64.exe`, `SHA256SUMS.txt`, and `build-manifest.json`.
