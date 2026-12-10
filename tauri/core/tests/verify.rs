//! Checking a finished file against its recorded and its publisher's SHA-256.

use sha2::{Digest, Sha256};
use std::fs;
use std::path::PathBuf;
use syphon_coordinator::*;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const WRONG_LENGTH: &str = "Enter a SHA-256 checksum containing exactly 64 hexadecimal characters.";

fn hash(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// A completed download of `content`, with its record as publication leaves it.
fn finished(content: &[u8]) -> (Task, PathBuf) {
    let dir = std::env::temp_dir().join("syphon-core-tests").join(format!("verify-{}", Uuid::new_v4().simple()));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("a.bin");
    fs::write(&path, content).unwrap();
    let mut task: Task = serde_json::from_value(serde_json::json!({ "Id": Uuid::new_v4(), "Url": "https://example.com/a.bin", "Destination": &path, "PartPath": dir.join(".a.part") })).unwrap();
    (task.state, task.sha256) = (State::Completed, Some(hash(content)));
    (task, path)
}

async fn check(task: &Task, expected: Option<&str>) -> Result<Verification, String> {
    verify_file(task, expected, CancellationToken::new()).await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_finished_file_is_compared_with_both_checksums() {
    let content = vec![7u8; 300_000];
    let (mut task, path) = finished(&content);
    let found = check(&task, None).await.unwrap();
    assert_eq!((found.sha256.as_str(), found.length, found.matches_recorded, found.matches_expected), (hash(&content).as_str(), 300_000, Some(true), None));
    let published = format!("  {}\r\n", hash(&content).to_uppercase());
    assert_eq!(check(&task, Some(&published)).await.unwrap().matches_expected, Some(true));
    assert_eq!(check(&task, Some("   ")).await.unwrap().matches_expected, None);

    let mut changed = content.clone();
    changed[1000] ^= 1;
    fs::write(&path, &changed).unwrap();
    let found = check(&task, Some(&hash(&content))).await.unwrap();
    assert_eq!((found.matches_recorded, found.matches_expected), (Some(false), Some(false)));

    task.sha256 = None;
    assert_eq!(check(&task, None).await.unwrap().matches_recorded, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn what_cannot_be_checked_says_why() {
    let (mut task, path) = finished(b"content");
    assert_eq!(check(&task, Some(&"a".repeat(63))).await.unwrap_err(), WRONG_LENGTH);
    assert_eq!(check(&task, Some(&"g".repeat(64))).await.unwrap_err(), WRONG_LENGTH);

    let stopped = CancellationToken::new();
    stopped.cancel();
    assert_eq!(verify_file(&task, None, stopped).await.unwrap_err(), "File check cancelled.");

    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        let editing = fs::OpenOptions::new().write(true).share_mode(0).open(&path).unwrap();
        assert_eq!(check(&task, None).await.unwrap_err(), "The file could not be read. It may be open for editing in another app.");
        drop(editing);
    }

    fs::remove_file(&path).unwrap();
    assert_eq!(check(&task, None).await.unwrap_err(), "The downloaded file could not be found at its saved location.");
    task.state = State::Paused;
    assert_eq!(check(&task, None).await.unwrap_err(), "Only completed downloads can be checked.");
}
