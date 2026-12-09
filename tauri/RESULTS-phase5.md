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

| | Tauri app (demo mode) | Current Qt app |
|---|---|---|
| Time until a window handle exists, median of 5 | 112 ms (range 94-234) | not measured |
| Idle private memory, app plus WebView2 processes | about 176 MB across 6 processes | not measured |
| Idle working set, same processes | about 400 MB (WebView2 shares pages) | 32 MB, but that instance is in the background with no window |

The Qt comparison is missing: the only running instance was the user's own, in the background, so a like-for-like cold start would have needed closing it. The window handle appears before the page has painted, so 112 ms is a lower bound for "usable".
