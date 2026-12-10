# Phase 6: installer options (Windows x64, measured 2026-12-09)

## Built and tested: Tauri's NSIS bundler

Payload: Tauri app, self-contained .NET sidecar (79 MB), media tools (177 MB). Config: `tauri/src-tauri/nsis.conf.json`
(`installMode: currentUser`, lzma). Stage `src-tauri/payload/{sidecar,tools}` first, then
`npx tauri build --config src-tauri/nsis.conf.json`.

| | Current WPF setup | NSIS (Tauri bundler) |
|---|---|---|
| Installer download | 215 MB | 91 MB |
| Installed size | 564 MB | 258 MB (206 files) |
| Uninstaller | 69 MB | 0.08 MB |
| Silent install | not measured | 17 s, exit 0 |
| Silent uninstall | not measured | exit 0, files removed |
| Launch after install | n/a | window created |
| Elevation | needed for Program Files | none (per-user) |

The built app was launched from the installed folder in demo mode only. Not covered: the real engine from the installed location (the sidecar and tool paths are not wired to the install folder yet), shortcuts, native messaging registration, repair/update, and any signing.

## Not built: a custom Tauri setup app

Rendering the setup with the Arachne step cards means a second Tauri app that unpacks a compressed payload.
Expected cost: about 4 MB for the setup and a few more for the payload wrapper, installer near 90 MB, same as NSIS.
What it must reimplement that NSIS gives for free: extraction with progress, the uninstall registry entry, shortcuts,
upgrade and repair, running-app detection, rollback on failure, and native messaging registration. The current
WPF setup already contains that logic in C#, which would have to be ported or called as a sidecar.

## Recommendation

Use the NSIS bundler for the shipping installer. It already cuts the download by 124 MB and the uninstaller from
69 MB to 0.08 MB with no installer code of our own. Tauri allows NSIS hooks and a custom template, so branding and
the registration steps can be added there. Build the custom Tauri setup only if the step-card installer
design is a hard requirement; the framework change does not need it.
