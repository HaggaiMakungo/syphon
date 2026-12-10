# Phase 5: size, startup and memory (Windows x64, measured 2026-12-09)

## Current install (0.1.0-beta.28, Qt + .NET)

| Part | Size |
|---|---|
| App (Qt + .NET, without media tools) | 198 MB |
| Media tools (node 90, ffmpeg 34, ffprobe 34, yt-dlp 20) | 177 MB |
| Native messaging host (self-contained .NET) | 77 MB |
| Uninstall.exe | 69 MB |
| Licenses (mostly Qt SBOMs) | 41 MB |
| Extensions and misc | 1 MB |
| **Installed total** | **564 MB** |
| Installer download | 215 MB |

The media tools are 31% of the install and are the same under any UI framework.

## Tauri pieces measured

| Part | Size |
|---|---|
| Tauri app executable | 4.0 MB |
| Rust native messaging host | 0.6 MB (replaces the 77 MB .NET host) |
| .NET sidecar, framework-dependent | 1.0 MB (needs a runtime) |
| .NET sidecar, self-contained | 79 MB (trimming fails: reflection JSON in `DownloadStore`) |
| Media tools zipped | 82 MB (from 177 MB) |

## Projected installs

| Option | Installed size |
|---|---|
| A. Tauri + self-contained .NET sidecar + Rust host + tools | about 265 MB |
| B. Tauri + Rust engine (coordinator ported) + Rust host + tools | about 182 MB |
| B without node (needs yt-dlp to work with another JS runtime; unverified) | about 92 MB |

These are sums of measured parts plus an installer of a few MB; no full Tauri installer was built (Phase 6).

## Startup and memory

Both apps, 5 alternating launches each, installed Qt app (0.1.0-beta.28) against the Tauri release build with
its .NET sidecar running. Each window's own pixels were sampled with `PrintWindow` until the frame was within 2%
of its final state. Medians; sampling is only accurate to about 0.1 s.

| | Tauri app | Current Qt app |
|---|---|---|
| Window appears | 0.17 s (blank) | 3.2 s |
| Window painted | 1.7 s (1.5-2.6) | 3.7 s (3.0-3.9) |
| Idle private memory, whole process tree | 183 MB | 207 MB |
| Idle working set, whole process tree | 463 MB (WebView2 shares pages) | 341 MB |

Caveats: this is a warm file cache, not a start after reboot. The Qt app was loading 68 real downloads and has every
screen and feature; the spike loads 1 download and has one screen, so expect the gap to narrow. Working set counts
shared pages once per process, which inflates the multi-process figure.
