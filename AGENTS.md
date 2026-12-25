# Agent Fast-Path Guide

- **Narrow Cargo tests:** Do not run the full suite across all 5 crates during iteration. Run only the crate and test you changed, e.g. `cargo test --manifest-path tauri/core/Cargo.toml --test <file> <filter>`.
- **Keep dev builds lean:** Set `CARGO_INCREMENTAL=0` and `CARGO_PROFILE_DEV_DEBUG=0` (or merge PR #5's `tauri/.cargo/config.toml`). Do not switch `CARGO_TARGET_DIR` mid-session — keep one target dir per crate.
- **No blind `sleep` polling:** Never wrap builds or runs in `for i in $(seq 115); do ... sleep 5; done` or `until grep ...` loops. Run long builds as background commands and wait for completion notifications.
- **Scope searches:** Target specific folders (`tauri/core`, `tauri/engine`, `ui/`, `packaging/`). `.rgignore` excludes `target/`, `artifacts/`, `.tools/`, `design/`, `UI_References/`, and lockfiles.
- **Disk check:** Before a release or installer build, verify free space on `C:` (low-disk machines have hit 0 GB mid-build).
