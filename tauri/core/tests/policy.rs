use std::fs;
use std::time::Duration;
use syphon_coordinator::*;
use syphon_engine::{DownloadError, Failure};

fn error(failure: Failure, transient: bool, message: &str) -> DownloadError {
    DownloadError { transient, ..DownloadError::new(failure, message) }
}

#[test]
fn delay_doubles_from_one_second_with_jitter_and_caps_at_thirty() {
    let options = TransferOptions::default();
    for (attempt, base) in [(1, 1.0), (2, 2.0), (3, 4.0), (4, 8.0), (5, 16.0)] {
        for _ in 0..50 {
            let delay = retry_delay(attempt, None, &options).as_secs_f64();
            assert!(delay >= base * 0.8 - 0.001 && delay <= base * 1.2 + 0.001, "attempt {attempt}: {delay}");
        }
    }
    for _ in 0..50 {
        let capped = retry_delay(40, None, &options);
        assert!(capped >= Duration::from_secs(24) && capped <= Duration::from_secs(30), "{capped:?}");
    }
    let spread: std::collections::HashSet<u128> = (0..50).map(|_| retry_delay(1, None, &options).as_millis()).collect();
    assert!(spread.len() > 1, "no jitter");
}

#[test]
fn retry_after_is_a_floor_capped_at_five_minutes() {
    let options = TransferOptions::default();
    assert_eq!(retry_delay(1, Some(Duration::from_secs(40)), &options), Duration::from_secs(40));
    assert_eq!(retry_delay(1, Some(Duration::from_secs(900)), &options), Duration::from_secs(300));
    assert!(retry_delay(5, Some(Duration::from_secs(1)), &options) >= Duration::from_secs(12));
}

#[test]
fn failures_are_explained_as_the_current_app_explains_them() {
    let permission = "This link needs permission or may have expired. Get a fresh download link.";
    let gone = "This file is no longer available at that link. Check the link or get a new one.";
    let retried = "The connection is still unavailable after retrying. Resume to try again.";
    let slow = "The server is taking too long to respond. Resume to try again.";
    let tls = "A secure connection could not be verified. Check your clock and the website\u{2019}s certificate.";
    for (failure, transient, code, message) in [
        (Failure::HttpStatus(401), false, "http-401", permission),
        (Failure::HttpStatus(403), false, "http-403", permission),
        (Failure::HttpStatus(404), false, "http-404", gone),
        (Failure::HttpStatus(410), false, "http-410", gone),
        (Failure::HttpStatus(418), false, "http-418", "The server refused this download. Check the link and try again."),
        (Failure::HttpStatus(429), true, "http-429", retried),
        (Failure::HttpStatus(503), true, "server", retried),
        (Failure::HttpStatus(408), true, "network", retried),
        (Failure::Network, true, "network", retried),
        (Failure::Timeout, true, "network", slow),
        (Failure::SecureConnection, false, "tls", tls),
    ] {
        assert_eq!(classify(&error(failure, transient, "raw")), (code.to_string(), message.to_string()), "{failure:?}");
    }
    let checksum = error(Failure::ServerChanged, false, "The downloaded file failed SHA-256 checksum verification.");
    assert_eq!(classify(&checksum), ("integrity".into(), checksum.message.clone()));
    let space = error(Failure::FileSystem, false, "Not enough disk space. Free up at least 1 more bytes.");
    assert_eq!(classify(&space), ("disk-full".into(), space.message.clone()));
}

#[test]
fn required_space_counts_the_second_copy_made_by_assembly() {
    assert_eq!(required_space(100, 30, false), 70);
    assert_eq!(required_space(100, 30, true), 170);
    assert_eq!(required_space(100, 200, false), 0);
}

#[test]
fn too_little_space_says_how_much_to_free() {
    let part = std::env::temp_dir().join("not-created-yet").join("a.part");
    ensure_space(&part, 1).unwrap();
    let message = ensure_space(&part, u64::MAX).unwrap_err().message;
    assert!(message.starts_with("Not enough disk space. Free up at least "), "{message}");
    assert!(message.ends_with(" more bytes on the destination drive, then Resume. Saved download parts have been retained."), "{message}");
    let digits = message.split_whitespace().nth(8).unwrap();
    assert!(digits.contains(','), "grouped like the C# message: {digits}");
}

#[cfg(windows)]
#[test]
fn zone_identifier_marks_the_file_without_credentials() {
    let dir = std::env::temp_dir().join("syphon-core-tests").join(format!("motw-{}", uuid::Uuid::new_v4().simple()));
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("a.bin");
    fs::write(&file, b"x").unwrap();
    mark_of_the_web(&file, "https://user:secret@example.com/a?q=1#frag", Some("ftp://example.com/page"));
    let mark = fs::read_to_string(format!("{}:Zone.Identifier", file.display())).unwrap();
    assert_eq!(mark, "[ZoneTransfer]\r\nZoneId=3\r\nHostUrl=https://example.com/a?q=1\r\nReferrerUrl=\r\n");
    mark_of_the_web(&file, "https://example.com/a", None);
    assert!(!fs::read_to_string(format!("{}:Zone.Identifier", file.display())).unwrap().contains("Referrer"));
}
