//! Reads a completed file and compares its SHA-256, without changing the download's record
//! (`DownloadFileVerifier`).

use crate::{State, Task};
use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read};
use std::path::Path;
use tokio_util::sync::CancellationToken;

const CANCELLED: &str = "File check cancelled.";
const FAILED: &str = "The file could not be checked.";

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Verification {
    pub sha256: String,
    pub length: u64,
    /// Whether the file is still what was downloaded, when that was recorded.
    pub matches_recorded: Option<bool>,
    /// Whether it is what the publisher's checksum describes, when one was given.
    pub matches_expected: Option<bool>,
}

fn is_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Others may read the file meanwhile, but not write or delete it.
fn open(path: &Path) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, 1);
    options.open(path)
}

fn explain(error: std::io::Error) -> String {
    match error.kind() {
        ErrorKind::NotFound => "The downloaded file could not be found at its saved location.",
        ErrorKind::PermissionDenied => "Syphon does not have permission to read this file.",
        _ => "The file could not be read. It may be open for editing in another app.",
    }
    .into()
}

pub async fn verify_file(task: &Task, expected: Option<&str>, cancel: CancellationToken) -> Result<Verification, String> {
    if task.state != State::Completed {
        return Err("Only completed downloads can be checked.".into());
    }
    let expected = expected.map(str::trim).filter(|e| !e.is_empty()).map(str::to_ascii_lowercase);
    if expected.as_deref().is_some_and(|e| !is_sha256(e)) {
        return Err("Enter a SHA-256 checksum containing exactly 64 hexadecimal characters.".into());
    }
    let (path, recorded) = (task.destination.clone(), task.sha256.clone().filter(|s| is_sha256(s)));
    let reading = tokio::task::spawn_blocking(move || {
        let stop = || if cancel.is_cancelled() { Err(CANCELLED.to_string()) } else { Ok(()) };
        stop()?;
        let mut file = open(&path).map_err(explain)?;
        let (mut hasher, mut length, mut buffer) = (Sha256::new(), 0u64, vec![0; 128 * 1024]);
        loop {
            stop()?;
            let read = file.read(&mut buffer).map_err(explain)?;
            if read == 0 {
                break;
            }
            hasher.update(&buffer[..read]);
            length += read as u64;
        }
        let sha256 = hex::encode(hasher.finalize());
        Ok(Verification {
            matches_recorded: recorded.map(|r| r.eq_ignore_ascii_case(&sha256)),
            matches_expected: expected.map(|e| e == sha256),
            sha256,
            length,
        })
    });
    reading.await.unwrap_or_else(|_| Err(FAILED.into()))
}
