# Syphon: cutover from C# to Rust + Tauri — handoff

Written 2026-12-11 for the next engineer (Gemini). Read this whole file, then `tauri/RESULTS-phase5.md`, `tauri/RESULTS-phase6.md` and `design/arachne-development-handoff.md`.

## What this task is

Syphon is a Windows download manager. The shipping app is C# / .NET 10 (WPF/Avalonia UI in `src/Syphon.Desktop`, WPF installer in `src/Syphon.Setup`). It is being rebuilt in Rust + Tauri under `tauri/`. Roadmap steps 1–4 are done (core engine, browser handoff, video/audio, music). **Step 5 is the cutover: make the Tauri app the thing users install, and retire the C# UI.** Nothing in step 5 has been started.

Do not start coding until the user has approved a written plan. Write the plan first (suggested path `docs/superpowers/plans/2026-12-xx-cutover.md`), show it, wait for a yes.

## State of the Tauri app (committed on `main`, HEAD `b60f757`, not pushed)

- `tauri/src-tauri` — app crate `syphon-tauri-spike` (the name and the `app.syphon.spike` identifier are still spike names; renaming is part of cutover). Windows are defined in `tauri.conf.json` (`main`, `float`, `done`, `add`, `connect`, `review`; all but main have `"create": false` and are built in `lib.rs` setup). Pages are plain HTML in `tauri/src/` (`index.html` is the main window).
- `tauri/core` (crate `syphon_coordinator`) — download engine. `tauri/engine` — engine process. `tauri/host` — native-messaging host for the browser extension.
- Every dialog now matches the approved designs in `design/arachne-popups.html`.
- Tests: 57 in the app crate, plus the core crate's tests. One core test, `a_busy_server_waits_without_holding_a_slot_then_completes`, is timing-sensitive and failed once under full load; it passes alone.

## What cutover must cover

Work out each of these from the code, then put them in the plan with a test or check for each:

1. **Rename away from "spike".** Product/crate/identifier names, window titles, data folder. Today the data folder defaults to `%LOCALAPPDATA%\SyphonSpike` and downloads to `Downloads\Syphon Spike` (`tauri/src-tauri/src/lib.rs`, `start_engine`). Decide the real names and set a real version (the config says `0.0.0`).
2. **Where data lives, and migration.** The C# app keeps its data in `%LOCALAPPDATA%\Syphon` (see `src/Syphon.Desktop/MainWindow.xaml.cs`: `download-preferences.json` and the coordinator store). The Tauri store is a different format under `<data>/store`. Decide: import the user's existing list and settings on first run, or start fresh. If importing, it must be read-only against the C# data (copy, never modify), safe to re-run, and tested on a copy.
3. **Installer.** `tauri/RESULTS-phase6.md` measured Tauri's NSIS bundler (91 MB, per-user, no elevation, silent install/uninstall worked) against the current WPF setup (215 MB). Its recommendation and the gaps it lists are the starting point. Known gaps: the sidecar and tool paths are not wired to the install folder; shortcuts, native-messaging registration and upgrade-over-existing were not covered. Build config is `tauri/src-tauri/nsis.conf.json`; payload is staged in `tauri/src-tauri/payload/{sidecar,tools}`.
4. **What the old installer did that the new one must still do.** Read `src/Syphon.Setup/WindowsIntegration.cs`: Uninstall registry entry, Start menu and optional desktop shortcut (target launched with `--open`), and the native messaging host registration under `HKCU\Software\Google\Chrome\NativeMessagingHosts\com.syphon.downloads` and the Edge equivalent. Also machine-wide vs per-user. Rollback on failure is in there too.
5. **Browser extension.** `extensions/syphon/manifest.json`. The Connect your browser window looks for the folder at `<app>/extensions/manifest.json` first, then an `extensions/syphon` folder in a parent directory (`find_extension` in `tauri/src-tauri/src/bridge.rs`). The installer must put the extension beside the app so that works. Confirm the extension talks to the Tauri host, not the old `src/Syphon.NativeHost`.
6. **Upgrade path.** A user with the C# build installed (`C:\Program Files\Syphon`) installs the new one. Decide: uninstall the old first, side by side, or in-place. Handle a running old app.
7. **Updates.** The C# app has an updater (`src/Syphon.Desktop/MainWindow.Update.cs`, `BackgroundUpdater`). Decide whether Tauri ships with one now or later; if later, say so in the plan.
8. **Code signing.** The current flow self-signs (`packaging/self-sign-installer.ps1`, `src/Syphon.Desktop/InstallerSignature.cs`). Keep the same level of trust or say what changes.
9. **Retire the C# UI.** Only after the above works. List what is removed and what stays (the sidecar and tools may still be needed; check `tauri/src-tauri/payload/sidecar`). Remove nothing until the user agrees.
10. **Release.** `packaging/PUBLISHING.md` describes the GitHub Release flow. Update it for the new installer. Do not publish anything.

## Known gaps in the Tauri app (not cutover, but worth a look first)

- Ctrl+N only focuses the link bar; it should open the Add download window.
- The "download from your browser" prompt still uses the old bottom-strip style.
- "Try a sample link" button is not built.
- In the Review window a settled track just drops off the list.
- Review and Add download's Inspect qualities have never run against real YouTube / yt-dlp.

## Rules for working in this repo

- **Never touch the user's installed C# app** (`C:\Program Files\Syphon`) **or its data** (`%LOCALAPPDATA%\Syphon`). Do not open that folder, do not write the registry for real. Tests use temp folders, 127.0.0.1 servers and random pipe names. Installer tests must run in a sandbox or VM, or against a throwaway install root and a throwaway registry hive.
- **Visual changes need an approved HTML mockup first.** Approved designs are in `design/`; implement those directly. Anything new gets four mockups for the user to choose from before it is built.
- **User-facing messages** are copied verbatim from the C# app.
- **Destination files are never overwritten or deleted**, except the duplicate prompt's Replace, which keeps a backup.
- **Commit on `main`** (branch only for risky work). **Commit and push only when the user asks.** No attribution lines in commit messages or PR descriptions.
- `src/Syphon.Core/packages.lock.json` can get dirtied by NuGet restores; discard it. The untracked `x` file in the repo root is not ours; leave it.

## Building and testing (Windows, Git Bash)

The D: drive on this machine is failing. Build on C:. From `tauri/`:

```bash
export PATH="/c/Users/GH0STHUNT3R/.cargo/bin:$PATH" CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_TARGET_DIR='C:\Users\GH0STHUNT3R\AppData\Local\Temp\claude\s\261785392901\scratchpad\target'
cargo test --offline --manifest-path src-tauri/Cargo.toml --lib     # app tests
cargo test --offline --manifest-path core/Cargo.toml                # core tests
cargo build --offline --manifest-path src-tauri/Cargo.toml          # run the app
```

Use any C: folder for `CARGO_TARGET_DIR` if that scratch path is gone. Never run `cargo add`; the build is offline.

To run the real app against throwaway data, set `SYPHON_SPIKE_DATA`, `SYPHON_SPIKE_DOWNLOADS` and `SYPHON_BROWSER_PIPE` (a random GUID) to temp locations first. To drive the pages, temporarily add `"additionalBrowserArgs": "--remote-debugging-port=9333"` to each window in `tauri.conf.json`, build, and connect over the Chrome DevTools protocol. Restore the config afterwards.

## First steps

1. Read the files named above.
2. Build and run the Tauri app on a clean data folder to see where it stands.
3. Draft the cutover plan covering the ten points, mark what you could not determine, and give it to the user for approval.
4. Only then start work, installer first (it decides the names and paths everything else depends on).
