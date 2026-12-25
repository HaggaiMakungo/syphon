//! Stands in for yt-dlp and Node.js in tests. `fake.json` beside the executable says what to do;
//! every call's arguments are appended to `calls.jsonl` there. A call with `--output` (a download)
//! follows the `download` object instead, when there is one. `responses` answers particular calls:
//! the first whose `when` is part of the last argument is used instead. `signed_in` replaces the
//! whole script for a call with `--cookies`. When `--match-filters`
//! contains `duration>=A` or `duration<=B` clauses, `duration` in the script is checked against
//! them; a missing or out-of-range duration skips writing the output file and exits 0.

use std::io::Write;
use std::time::Duration;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let [flag, ms] = args.as_slice() {
        if flag == "--fake-child" {
            std::thread::sleep(Duration::from_millis(ms.parse().unwrap_or_default()));
            return;
        }
    }
    let exe = std::env::current_exe().expect("exe");
    let folder = exe.parent().expect("folder");
    let mut script: serde_json::Value = std::fs::read(folder.join("fake.json")).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
    let mut calls = std::fs::OpenOptions::new().create(true).append(true).open(folder.join("calls.jsonl")).expect("calls");
    writeln!(calls, "{}", serde_json::json!(args)).expect("calls");
    let last = args.last().map(String::as_str).unwrap_or_default();
    let fallback_duration = script
        .get("duration")
        .and_then(|v| v.as_f64())
        .or_else(|| script["stdout"].as_str().and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok()).and_then(|v| v["duration"].as_f64()));
    if args.iter().any(|a| a == "--cookies") && script["signed_in"].is_object() {
        script = script["signed_in"].take();
    }
    let matched = script["responses"].as_array().and_then(|all| all.iter().find(|r| r["when"].as_str().is_some_and(|w| last.contains(w)))).cloned();
    if let Some(response) = matched {
        script = response;
    } else if args.iter().any(|a| a == "--output") && script["download"].is_object() {
        script = script["download"].take();
    }

    if let Some(ms) = script["child_sleep_ms"].as_u64() {
        let child = std::process::Command::new(&exe).args(["--fake-child", &ms.to_string()]).spawn().expect("child");
        std::fs::write(folder.join("child.txt"), format!("{}\n", child.id())).expect("child id");
    }
    std::fs::write(folder.join("pid.txt"), format!("{}\n", std::process::id())).expect("process id");

    let mut out = std::io::stdout();
    if let Some(text) = script["stderr"].as_str() {
        eprint!("{text}");
    }
    if let Some(text) = script["stdout"].as_str() {
        let _ = out.write_all(text.as_bytes());
    }
    if let Some(count) = script["stdout_bytes"].as_u64() {
        let _ = out.write_all(&vec![b'x'; count as usize]);
    }
    for line in script["lines"].as_array().into_iter().flatten() {
        let _ = writeln!(out, "{}", line.as_str().unwrap_or_default());
    }
    let _ = out.flush();
    let skipped = args
        .iter()
        .position(|a| a == "--match-filters")
        .and_then(|i| args.get(i + 1))
        .is_some_and(|filter| {
            let duration = match script.get("duration") {
                Some(v) => v.as_f64(),
                None => fallback_duration,
            };
            filter.split('&').map(str::trim).any(|clause| {
                if let Some(min) = clause.strip_prefix("duration>=").and_then(|v| v.parse::<f64>().ok()) {
                    duration.is_none_or(|d| d < min)
                } else if let Some(max) = clause.strip_prefix("duration<=").and_then(|v| v.parse::<f64>().ok()) {
                    duration.is_none_or(|d| d > max)
                } else {
                    false
                }
            })
        });
    if !skipped {
        if let Some(write) = script["write"].as_object() {
            if let Some(at) = args.iter().position(|a| a == "--output").and_then(|i| args.get(i + 1)) {
                let file = at.replace("%(ext)s", write["ext"].as_str().unwrap_or_default()).replace("%%", "%");
                match write.get("from").and_then(|from| from.as_str()) {
                    Some(from) => std::fs::copy(from, file).map(drop).expect("output"),
                    None => std::fs::write(file, vec![1_u8; write["bytes"].as_u64().unwrap_or_default() as usize]).expect("output"),
                }
            }
        }
    }
    if let Some(ms) = script["sleep_ms"].as_u64() {
        std::thread::sleep(Duration::from_millis(ms));
    }
    std::process::exit(script["exit"].as_i64().unwrap_or_default() as i32);
}
