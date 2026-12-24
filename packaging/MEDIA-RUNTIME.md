# Supported private yt-dlp runtime

## Pre-RC cookie isolation patch

The current build additionally sets `YoutubeDLCookieJar`'s policy to `DomainStrictNonDomain` so host-only cookies cannot be sent to subdomains, and preserves that policy when the requests transport prepares its merged cookie jar. The reproducible patches are in `build_ytdlp.py`; `scripts/check-cookie-policy.py` tests the actual jar against host, unrelated-domain, path, and HTTPS boundaries, requests preparation and redirect copying, and curl's subdomain flag before freezing the executable. The previous build failed the host-only check; a jar-only fix also failed the requests transport check. The input archive and wheels are unchanged. The updated binary and native-input build record are pinned in the dependency lock and retained build record.

Authenticated media uses a user-restricted temporary Netscape cookie jar, preserving domain, path, secure and expiry fields. Cookie values are excluded from process arguments and task history. Normal completion, failure and cancellation remove the jar; an abrupt system crash can leave a restricted temporary file. Referrer headers sent through the extractor use only the origin to avoid leaking page query tokens to media CDNs.

## 0.2.0-beta.4 runtime refresh

0.2.0-beta.4 builds yt-dlp 2026.12.12 from tag commit 86991dfea6bcfd83eb25c29579026f60460aed13. Upstream requires EJS 0.9.0 exactly, so that wheel replaces 0.8.0; its checksum matches the tagged upstream requirements. Every other input is unchanged, including all compiled packages, so the published native source materials still apply.

## Beta 23 runtime refresh

Beta 23 builds yt-dlp 2026.11.23 from tag commit 6f73a8d1664a58cdef8c25f01ffb5ab9cf730408. It uses the same upstream-pinned EJS 0.8.0 wheel and retains the reviewed Python 3.13.16, OpenSSL 3.5.9, and urllib3 2.8.0 inputs. The current build lock and record identify the exact binary and source archive. Node.js is updated to 24.22.3 with its published checksum and Windows signature verified.

The sections below preserve the history of earlier releases.

Beta 10 replaces the upstream Windows x64 executable with a clearly identified **Syphon-local build of stable yt-dlp 2026.08.19**, using Python **3.13.16** and OpenSSL **3.5.9**. End users still install no Python dependency. FFmpeg, FFprobe and Node inputs are unchanged. The upstream stable and current nightly Windows x64 recipes still select Python 3.10; changing release channels would not resolve the runtime support issue.

## Reviewed inputs and identity

`packaging/yt-dlp-build.win-x64.json` locks all 22 build inputs: the official Python.org private embeddable package, the full upstream yt-dlp source archive and 20 Windows wheels. Python's archive matches its published SHA-256; wheel hashes match the retained tagged upstream requirements except the explicitly updated urllib3 2.8.0 wheel in Beta 16. `packaging/yt-dlp-build-record.win-x64.json` records the exact local output and runtime. The binary remains at upstream code version 2026.08.19 and release code head 594bd50c2c78ac432f81600d309fdc4e0a92d82c; its source archive is the tag commit 3a08beaf031ab68f966401ead017ac81fe8486cf.

Local modifications are confined to version.py: VARIANT is syphon_win_x64_py313, ORIGIN is HaggaiMakungo/syphon, and UPDATE_HINT directs users to Syphon setup. CHANNEL remains stable to avoid an invalid-channel startup error. This does not create an upstream release or enable tool self-update. All other source files come from the retained tag; lazy extractors and the executable are generated with the upstream scripts. The builder uses direct script entry because the isolated interpreter does not add the current directory to sys.path.

The reviewed output is 20,944,536 bytes, SHA-256 d7a74ab51f7d599c7de22678cb7cb327e21b00e7d9a5453e15828269fde7059b. The dependency lock now names that exact local binary and build variant. Old beta 9 lock/source manifests remain historical snapshots; the 44-archive baseline must not be relabelled as proof of this new binary's complete source set.

## Offline build

Stage the files named by the build lock in a dedicated input directory. Downloads are a separate explicit operation; the builder never resolves latest or installs into system Python. Then:

```powershell
python tests/yt_dlp_build_test.py
python packaging/build_ytdlp.py --inputs D:/Syphon-build-inputs --work D:/new-dedicated-build-directory
```

Every input's hash/length is checked before workspace creation or code execution. A fresh work directory is mandatory. Archive links, absolute paths and traversal are rejected. The private interpreter's _pth isolates build dependencies; wheel contents are unpacked into that interpreter without global installation. Upstream source/build code is intentionally executed only after input verification. The work directory retains build.log, build-record.json, runtime-inspection.txt and exact notice files. The original supplemental evidence is historical; current Beta 16 coverage is indexed in packaging/dependency-review.win-x64.json and yt-dlp-wheel-source-inventory.win-x64.json. This is partial evidence, not source-distribution approval.

The official Python embeddable package DLLs also retain their publisher signatures; package hashes alone are not a substitute for publisher authentication. Cross-machine byte-for-byte reproducibility, GPG/Sigstore verification and complete native source coverage are not claimed.

## Runtime and packaging gates

`packaging/media_runtime.py` first verifies the executable against the release lock, then invokes it with user configuration/plugins/cache disabled and a deliberately unsupported local scheme. Expected exit 1 is checked along with Python >=3.13.16, OpenSSL >=3.5.9, urllib3 >=2.8.0 and the local variant. This probe makes no remote media request. Older Python/OpenSSL and absent runtime output are rejected by regression tests. Installer builds run both the test suites and this runtime gate before publishing.

The local runtime includes websockets 17.0.1 rather than the old Python <3.11 branch's 16.1.1. Runtime reports SQLite 3.50.4. Crypto, curl, Brotli, requests and EJS remain present. Original upstream aggregate notices are preserved, with exact Python/wheel notices under licenses/yt-dlp-runtime and both build-record/input manifests in the installer. OpenSSL runtime now belongs to the 3.x family described by the aggregate; exact supplemental runtime notices accompany it. Curl's BoringSSL is a separate dependency.

## Release limits

This runtime is used in the locally self-signed evaluation installer. The replacement FFmpeg source build has a separate completed engineering review (see FFMPEG.md). The identified Python/native source-material mapping gaps are closed in NATIVE-SOURCE-CLOSURE.md; reproducibility and legal certification are not claimed. Source collection and runtime support are separate release gates. No public binary release, system Python installation, app installation, registry or user download/history modification is part of this change.

References: [upstream stable release](https://github.com/yt-dlp/yt-dlp/releases/tag/2026.08.19), [Python 3.13.16](https://www.python.org/downloads/release/python-31316/), [upstream build recipe](https://github.com/yt-dlp/yt-dlp/blob/3a08beaf031ab68f966401ead017ac81fe8486cf/.github/workflows/build.yml).

## Beta 16 networking update

urllib3 2.7.0 is replaced by 2.8.0 to address GHSA-8988-9cw3-xx77, GHSA-gh4c-6fx4-qh6g and GHSA-vxq7-64xx-v4gw. The pinned wheel, retained notice, local build record and runtime gate all identify the replacement. No other build input changed. See [DEPENDENCY-REVIEW.md](DEPENDENCY-REVIEW.md) for the exact scope and remaining native source gaps.

Beta17 isolates build PATH/cache and rejects external native origins. All75 native files now match pinned inputs; the43 host-supplied UCRT/API DLLs in historical Beta16 are absent. Python/wheel source inputs and runtime versions are unchanged.
