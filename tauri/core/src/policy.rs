//! When to try again, what to tell the person, and what must be true of the disk.
//! Ports `RetryDelay`, `FriendlyError`, `DownloadRecovery.Describe` and `DownloadSafety`.

use crate::{Task, TransferOptions};
use std::path::Path;
use std::time::Duration;
use syphon_engine::{validate_url, DownloadError, Failure};

const NO_SPACE: &str = "Not enough disk space.";

/// Doubles from the base delay with ±20% jitter; a server's `Retry-After` is a floor.
pub fn retry_delay(attempt: u32, retry_after: Option<Duration>, options: &TransferOptions) -> Duration {
    let maximum = options.retry_maximum_delay.as_secs_f64();
    let exponential = (options.retry_base_delay.as_secs_f64() * 2f64.powi(attempt.saturating_sub(1).min(64) as i32)).min(maximum);
    let jitter = 0.8 + (uuid::Uuid::new_v4().as_u128() % 4001) as f64 / 10_000.0;
    let delay = Duration::from_secs_f64((exponential * jitter).min(maximum));
    retry_after.map_or(delay, |server| delay.max(server.min(options.maximum_server_retry_delay)))
}

/// The stored failure code and the message shown to the person.
pub fn classify(error: &DownloadError) -> (String, String) {
    let (code, message): (String, &str) = match error.failure {
        Failure::HttpStatus(429) if error.transient => ("http-429".into(), RETRIED),
        Failure::HttpStatus(500..) if error.transient => ("server".into(), RETRIED),
        Failure::HttpStatus(_) | Failure::Network if error.transient => ("network".into(), RETRIED),
        Failure::HttpStatus(code) => (
            format!("http-{code}"),
            match code {
                401 | 403 => "This link needs permission or may have expired. Get a fresh download link.",
                404 | 410 => "This file is no longer available at that link. Check the link or get a new one.",
                _ => "The server refused this download. Check the link and try again.",
            },
        ),
        Failure::Timeout => ("network".into(), "The server is taking too long to respond. Resume to try again."),
        Failure::SecureConnection => ("tls".into(), "A secure connection could not be verified. Check your clock and the website\u{2019}s certificate."),
        Failure::ServerChanged if error.message.to_lowercase().contains("checksum") => ("integrity".into(), &error.message),
        Failure::FileSystem if error.message.starts_with(NO_SPACE) => ("disk-full".into(), &error.message),
        Failure::UnexpectedResponse if error.message == PAGE_INSTEAD => ("account-required".into(), &error.message),
        Failure::MediaTool => (error.code.clone().unwrap_or_else(|| "unknown".into()), &error.message),
        _ => ("unknown".into(), &error.message),
    };
    (code, message.to_string())
}

/// A signed-in download answered with a web page.
pub(crate) const PAGE_INSTEAD: &str = "The site returned a web page instead of the file. Send a fresh direct link from your browser.";

const RETRIED: &str = "The connection is still unavailable after retrying. Resume to try again.";

/// Why retrying cannot help: the person has to get a new link first.
pub(crate) fn needs_new_link(task: &Task) -> Option<&'static str> {
    let code = task.failure_code.clone().or_else(|| task.diagnostic.as_ref()?.strip_prefix("HTTP ").map(|n| format!("http-{n}")))?;
    match code.as_str() {
        "bot-check" if task.spotify_track.is_some() => None,
        "http-401" | "http-403" | "account-required" | "bot-check" => Some(
            "The source needs permission or the saved link has expired. Open the original page, sign in if needed, then send a fresh link with Syphon This. Enable browser sign-in in the extension when the site requires it.",
        ),
        "http-404" | "http-410" | "unavailable" => {
            Some("This item is no longer available at the saved link. Check the original page. If the item is still available, send a new link with Syphon This.")
        }
        _ => None,
    }
}

/// Assembly needs room for a second copy while the parts still exist.
pub fn required_space(total: u64, committed: u64, assembly: bool) -> u64 {
    total.saturating_sub(committed).saturating_add(if assembly { total } else { 0 })
}

fn grouped(number: u64) -> String {
    let digits = number.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// A drive that cannot be inspected is not treated as full.
pub fn ensure_space(path: &Path, bytes: u64) -> Result<(), DownloadError> {
    let Ok(path) = std::path::absolute(path) else { return Ok(()) };
    let Some(free) = path.ancestors().find(|p| p.is_dir()).and_then(|folder| fs4::available_space(folder).ok()) else { return Ok(()) };
    if free < bytes {
        return Err(DownloadError::new(
            Failure::FileSystem,
            format!("{NO_SPACE} Free up at least {} more bytes on the destination drive, then Resume. Saved download parts have been retained.", grouped(bytes - free)),
        ));
    }
    Ok(())
}

/// Whether two folders are on one drive, following links. Not being able to tell counts as no.
pub(crate) fn same_drive(one: &Path, other: &Path) -> bool {
    one == other || matches!((drive(one), drive(other)), (Some(a), Some(b)) if a == b)
}

#[cfg(windows)]
fn drive(folder: &Path) -> Option<u32> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS};
    // Folders only open with this flag; no access is needed to ask.
    let folder = std::fs::OpenOptions::new().access_mode(0).custom_flags(FILE_FLAG_BACKUP_SEMANTICS).open(folder).ok()?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the handle stays open during the call and `info` is ours to fill.
    (unsafe { GetFileInformationByHandle(folder.as_raw_handle(), &mut info) } != 0).then_some(info.dwVolumeSerialNumber)
}

#[cfg(not(windows))]
fn drive(folder: &Path) -> Option<u64> {
    std::fs::metadata(folder).ok().map(|m| std::os::unix::fs::MetadataExt::dev(&m))
}

fn safe_url(value: &str) -> String {
    // `validate_url` refuses credentials, so strip them first.
    let Ok(mut url) = value.parse::<reqwest::Url>() else { return String::new() };
    let _ = url.set_username("");
    let _ = url.set_password(None);
    url.set_fragment(None);
    validate_url(url.as_str()).map(|u| u.to_string()).unwrap_or_default()
}

/// Tells Windows the file came from the internet. Best effort: a drive without streams is not a failure.
pub fn mark_of_the_web(path: &Path, url: &str, referrer: Option<&str>) {
    if !cfg!(windows) {
        return;
    }
    let mut stream = path.as_os_str().to_owned();
    stream.push(":Zone.Identifier");
    let referrer = referrer.map_or(String::new(), |r| format!("ReferrerUrl={}\r\n", safe_url(r)));
    let _ = std::fs::write(stream, format!("[ZoneTransfer]\r\nZoneId=3\r\nHostUrl={}\r\n{referrer}", safe_url(url)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_on_one_drive_are_told_from_the_rest() {
        let root = std::env::temp_dir().join(format!("syphon-drive-{}", uuid::Uuid::new_v4().simple()));
        let (a, b) = (root.join("a"), root.join("b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        assert!(same_drive(&a, &b));
        assert!(!same_drive(&a, &root.join("missing")), "not being able to tell is a no");
        // PCs with a second drive, as the build servers have, can show the rest.
        #[cfg(windows)]
        for other in ('D'..='Z').map(|letter| std::path::PathBuf::from(format!("{letter}:\\"))).filter(|d| d.is_dir()) {
            if drive(&other) != drive(&a) {
                assert!(!same_drive(&a, &other));
                let link = root.join("link");
                let made = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(&link).arg(&other).output().unwrap();
                assert!(made.status.success(), "{made:?}");
                assert!(!same_drive(&a, &link), "a link counts as the drive it leads to");
                std::fs::remove_dir(&link).unwrap();
                break;
            }
        }
        std::fs::remove_dir_all(&root).unwrap();
    }
}
