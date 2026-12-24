# Third-party materials in Syphon

The root MIT license covers original Syphon code contributed to this project. It does not replace or relicense third-party software, fonts, icons, source archives or other materials carrying their own notices.

The installer retains component notices in `licenses/`, and frontend/font notices alongside the corresponding application assets. The source tree retains the originals under `packaging/licenses`, frontend font directories and generated asset notice files.

## Tauri / Rust desktop build (`0.2.0-beta.1`+)

| Material | Existing licensing/notice evidence |
|---|---|
| Syphon | Original Syphon code is licensed under the MIT License (`LICENSE`, copied to `licenses/LICENSE.txt`). |
| FFmpeg and FFprobe | Uses the reviewed Syphon FFmpeg 9.0.2 source build, with GPL/version-3 enabled and nonfree disabled. Exact FFmpeg, LAME, x264, libxml2, zlib, libwebp and build-tool notices are retained under `licenses/ffmpeg-source-build` and `licenses/FFmpeg-source-build.txt`. |
| yt-dlp and runtime | The project source has its own Unlicense notice (`licenses/yt-dlp-LICENSE.txt`). The standalone executable bundles other code (`licenses/yt-dlp-THIRD-PARTY.txt`); its upstream release describes the combined executable as GPLv3+. Python/wheel notices (`licenses/yt-dlp-runtime`) and curl/zlib notices (`licenses/curl-8.21.0-COPYING.txt`, `licenses/curl-zlib-1.3.1-LICENSE.txt`) are included. |
| Node.js | Original Node license and bundled third-party notices (`licenses/node-LICENSE.txt`). |
| WebView2 loader | Microsoft WebView2 SDK license and notice (`licenses/WebView2-SDK-LICENSE.txt`, `licenses/WebView2-SDK-NOTICE.txt`) for `WebView2LoaderStatic.lib` embedded via `webview2-com-sys`. |
| Browser extension | Inter (`extensions/fonts/Inter-LICENSE.txt`), Phosphor icons (`extensions/Phosphor-Icons-LICENSE.txt`), Tabler icons (`extensions/Tabler-Icons-LICENSE.txt`), Chivo (`extensions/fonts/chivo-OFL.txt`), and Zalando Sans Expanded (`extensions/fonts/zalandosansexpanded-OFL.txt`). |
| Chivo font | SIL Open Font License 1.1 (`licenses/chivo-OFL.txt`, from `https://github.com/Omnibus-Type/Chivo`, commit `b5918472a52bf2a1710cc571d84c4a90181ea90d`). |
| Zalando Sans Expanded font | SIL Open Font License 1.1 (`licenses/zalando-sans-OFL.txt`, from `https://github.com/zalando/sans`, commit `8de85e2d3cc870792a38949c5244d3482bfbdca9`). |
| Rust crates | Generated per binary with `cargo-about` (`packaging/about.toml`, `packaging/generate_rust_notices.py`) from `tauri/src-tauri/Cargo.lock`, `tauri/setup/Cargo.lock`, and `tauri/host/Cargo.lock` into `licenses/rust-src-tauri.txt`, `licenses/rust-setup.txt`, and `licenses/rust-host.txt`. |

## C# / .NET build (Beta 20 and earlier)

| Material | Existing licensing/notice evidence |
|---|---|
| FFmpeg and FFprobe | Beta 14 uses the reviewed Syphon FFmpeg 9.0.2 source build, with GPL/version-3 enabled and nonfree disabled. Exact FFmpeg, LAME, x264, libxml2, zlib, libwebp and build-tool notices are retained under `licenses/ffmpeg-source-build`, alongside build/input, compatibility and engineering-review records. |
| yt-dlp | The project source has its own Unlicense notice. The standalone executable also bundles other code; its upstream release describes the combined executable as GPLv3+. Both the original project and third-party notices remain included. |
| Node.js | Original Node license and bundled third-party notices remain included. |
| .NET runtime and WPF | Original runtime/WPF licenses and third-party notices remain included (`packaging/licenses/dotnet-runtime-*`, `packaging/licenses/dotnet-wpf-*`). |
| WebView2 SDK/bootstrapper | Microsoft SDK license/notice and the original bootstrapper remain subject to their own terms (`packaging/licenses/WebView2-SDK-*`). |
| Frontend libraries, icons and fonts | Existing package/font/icon notices remain with the assets. |

These entries identify retained evidence; they are not an exhaustive application SBOM. Exact bundled binary versions and hashes are recorded in `packaging/dependencies.win-x64.json` and the generated package provenance. Original source materials and unresolved vendor/bundled input gaps are tracked in the source manifests under `packaging/`; current native source/recipe mapping is closed in `packaging/NATIVE-SOURCE-CLOSURE.md`; older manifests remain historical.

The reviewed FFmpeg source/build archive is identified in `packaging/ffmpeg-source-evidence.win-x64.json` and retained beside the local Beta 14 installer. It includes exact library sources, patches, compiler/assembler source and build context, configuration, logs and a runnable recipe. See `packaging/FFMPEG.md`. Earlier vendor-build source manifests describe historical binaries and must not be used as the source identity for Beta 14. Engineering source-material review is not legal or patent clearance for this package or other dependencies.

Choosing MIT for Syphon's original code does not close those third-party distribution requirements. The current installer remains a local beta candidate, pending the documented public-release checks.

Upstream references: [FFmpeg](https://www.ffmpeg.org/legal.html), [yt-dlp 2026.12.12](https://github.com/yt-dlp/yt-dlp/blob/2026.12.12/README.md#licensing).

Beta 10 uses a Syphon-local yt-dlp build with Python 3.13.16. Exact Python/wheel notices are retained under packaging/licenses/yt-dlp-runtime and included in the installer alongside original upstream notices and build/input records. See packaging/MEDIA-RUNTIME.md for scope and remaining source-material gaps.

The current native source companion supplies exact CPython, custom bootloader, curl-linked and other native-wheel source/recipe evidence. Exact curl8.21.0 and zlib1.3.1 copyright texts supplement the preserved original aggregate under packaging/licenses; copies accompany the unchanged Beta16 candidate. This does not relicense third-party code or claim byte-identical reproduction.
