//! What is on disk after a crash, and how a finished download becomes the destination file.
//! Ports `RecoverAsync`, `RecoverSegmentsAsync`, `AssembleSegmentsAsync` and `PublishAsync`.

use crate::{State, Task};
use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use syphon_engine::{publish_new_file, segment_path, Block, DownloadError, Failure, Segment};
use tokio_util::sync::CancellationToken;

const LARGEST_BLOCK: u32 = 2 * 1024 * 1024;
pub const FOLDER_UNAVAILABLE: &str = "The download folder is not available. Reconnect the drive, then Resume.";
const NO_IDENTITY: &str = "This server did not provide a strong file identity and size. Restart required.";

/// Why saved progress cannot be trusted; the text is shown to the user.
type Check = Result<(), String>;

fn text(error: io::Error) -> String {
    error.to_string()
}

fn open_part(path: &Path) -> io::Result<File> {
    OpenOptions::new().read(true).write(true).open(path)
}

fn ordered(segments: &[Segment]) -> Vec<&Segment> {
    let mut ordered: Vec<&Segment> = segments.iter().collect();
    ordered.sort_by_key(|s| s.start);
    ordered
}

struct Messages {
    invalid: &'static str,
    incomplete: &'static str,
    modified: &'static str,
    coverage: &'static str,
}

/// Reads the first `committed` bytes, checking each block's place and hash, and hands them to `each`.
fn verify_blocks(file: &mut File, blocks: &[Block], committed: u64, say: &Messages, mut each: impl FnMut(&[u8]) -> Check) -> Check {
    let mut buffer = vec![0u8; 64 * 1024];
    let mut position = 0u64;
    for block in blocks {
        if block.offset != position || block.length == 0 || block.length > LARGEST_BLOCK || u64::from(block.length) > committed - position {
            return Err(say.invalid.into());
        }
        let mut hasher = Sha256::new();
        let mut remaining = block.length as usize;
        while remaining > 0 {
            let count = file.read(&mut buffer[..remaining.min(64 * 1024)]).map_err(text)?;
            if count == 0 {
                return Err(say.incomplete.into());
            }
            hasher.update(&buffer[..count]);
            each(&buffer[..count])?;
            remaining -= count;
        }
        if hex::encode(hasher.finalize()) != block.sha256 {
            return Err(say.modified.into());
        }
        position += u64::from(block.length);
    }
    if position != committed {
        return Err(say.coverage.into());
    }
    Ok(())
}

/// Drops bytes written after the last checkpoint.
fn truncate(file: &File, length: u64) -> io::Result<()> {
    if file.metadata()?.len() > length {
        file.set_len(length)?;
        file.sync_all()?;
    }
    Ok(())
}

fn hash_file(path: &Path, cancel: &CancellationToken) -> io::Result<(u64, String)> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    let mut length = 0u64;
    loop {
        if cancel.is_cancelled() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "Cancelled."));
        }
        let count = file.read(&mut buffer)?;
        if count == 0 {
            return Ok((length, hex::encode(hasher.finalize())));
        }
        hasher.update(&buffer[..count]);
        length += count as u64;
    }
}

fn matches(path: &Path, length: u64, sha256: &str, cancel: &CancellationToken) -> io::Result<bool> {
    if !path.is_file() {
        return Ok(false);
    }
    let (found_length, found) = hash_file(path, cancel)?;
    Ok(found_length == length && found == sha256)
}

fn delete(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

fn delete_segments(task: &Task) -> io::Result<()> {
    task.segments.iter().try_for_each(|s| delete(&segment_path(&task.part_path, s.index)))
}

/// Deletes only this task's unfinished files, never its destination.
pub fn delete_partials(task: &Task) -> io::Result<()> {
    delete(&task.part_path)?;
    if task.media_format.is_some() {
        crate::media::cleanup_partials(&task.part_path)?;
    }
    delete_segments(task)
}

fn validate_coverage(task: &Task) -> Check {
    let total = match (task.total, &task.etag, &task.effective_url) {
        (Some(total), Some(_), Some(_)) if (2..=64).contains(&task.segments.len()) => total,
        _ => return Err("The download range manifest is invalid. Restart required.".into()),
    };
    let mut end = 0u64;
    let mut seen = std::collections::HashSet::new();
    for s in ordered(&task.segments) {
        if !seen.insert(s.index) || s.start != end || s.length == 0 || s.length > total - end || s.committed > s.length {
            return Err("Download ranges overlap or have gaps. Restart required.".into());
        }
        end += s.length;
    }
    if end != total || task.segments.iter().map(|s| s.committed).sum::<u64>() != task.committed {
        return Err("Download coverage is inconsistent. Restart required.".into());
    }
    Ok(())
}

/// Brings a saved task back in line with the files on disk. Runs on open and before each attempt.
pub fn recover(task: Task) -> Task {
    recover_until(task, &CancellationToken::new()).expect("never cancelled")
}

/// `recover`, giving up when `cancel` fires; nothing it found is then reported.
pub fn recover_until(task: Task, cancel: &CancellationToken) -> Option<Task> {
    let recovered = recover_checked(task, cancel);
    (!cancel.is_cancelled()).then_some(recovered)
}

fn recover_checked(task: Task, cancel: &CancellationToken) -> Task {
    let mut task = task;
    if task.state == State::Completed {
        // Leftover segments are cleanup only.
        let _ = delete_segments(&task);
        task.connections = 0;
        return task;
    }
    // Media that was still being made has nothing to keep: the transfer starts again, and removes
    // its own scratch file when it does.
    if task.media_format.is_some() && task.sha256.is_none() {
        (task.received, task.committed, task.total) = (0, 0, None);
        (task.blocks, task.connections, task.bytes_per_second) = (Vec::new(), 0, 0.0);
        return task;
    }
    if task.publication_pending {
        if let Some(digest) = &task.sha256 {
            match matches(&task.destination, task.committed, digest, cancel) {
                Ok(true) => {
                    let _ = delete_segments(&task);
                    task.state = State::Completed;
                    task.publication_pending = false;
                    task.connections = 0;
                    task.received = task.committed;
                    task.message = "Download complete.".into();
                    return task;
                }
                Ok(false) => {}
                Err(e) => return failed(task, e.to_string()),
            }
        }
    }
    // A drive that is not plugged in: the progress may be intact, so keep it for when it is back.
    // With nothing saved yet, the transfer simply creates the folder.
    let started = task.committed > 0 || !task.segments.is_empty();
    if started && !task.part_path.parent().is_some_and(Path::is_dir) {
        task.state = State::Failed;
        task.received = task.committed;
        task.bytes_per_second = 0.0;
        task.connections = 0;
        task.retry_at = None;
        task.message = FOLDER_UNAVAILABLE.into();
        return task;
    }
    let result = if task.segments.is_empty() { recover_single(&mut task, cancel) } else { recover_segments(&mut task, cancel) };
    match result {
        Ok(()) => task,
        Err(message) => failed(task, message),
    }
}

fn failed(mut task: Task, message: String) -> Task {
    task.state = State::Failed;
    task.restart_required = true;
    task.received = task.committed;
    task.bytes_per_second = 0.0;
    task.connections = 0;
    task.message = message;
    task
}

/// Stops a verification part-way; the caller sees the cancellation, not this error.
fn stop_on(cancel: &CancellationToken) -> impl FnMut(&[u8]) -> Check + '_ {
    move |_| if cancel.is_cancelled() { Err("Cancelled.".into()) } else { Ok(()) }
}

fn settle(task: &mut Task, keep: &[State], verified: &str) {
    task.received = task.committed;
    task.bytes_per_second = 0.0;
    task.connections = 0;
    task.retry_at = None;
    if !task.restart_required && !matches!(task.state, State::Failed | State::Cancelled) {
        task.message = verified.into();
    }
    if !keep.contains(&task.state) {
        task.state = State::Paused;
    }
}

fn recover_single(task: &mut Task, cancel: &CancellationToken) -> Check {
    if !task.part_path.is_file() {
        if task.committed > 0 || task.sha256.is_some() {
            return Err("The partial file is missing. Restart required.".into());
        }
    } else {
        let mut file = open_part(&task.part_path).map_err(text)?;
        if file.metadata().map_err(text)?.len() < task.committed {
            return Err("The partial file is shorter than its checkpoint. Restart required.".into());
        }
        let say = Messages {
            invalid: "The checkpoint is invalid. Restart required.",
            incomplete: "The partial file is incomplete. Restart required.",
            modified: "The partial file was modified. Restart required.",
            coverage: "The checkpoint coverage is invalid. Restart required.",
        };
        verify_blocks(&mut file, &task.blocks, task.committed, &say, stop_on(cancel))?;
        truncate(&file, task.committed).map_err(text)?;
    }
    if task.committed > 0 && task.sha256.is_none() && (task.etag.is_none() || task.total.is_none()) {
        task.restart_required = true;
        task.state = State::Paused;
        task.received = task.committed;
        task.message = NO_IDENTITY.into();
        return Ok(());
    }
    settle(task, &[State::Queued, State::Cancelled, State::Failed], "Progress verified. Resume when ready.");
    Ok(())
}

const SEGMENT: Messages = Messages {
    invalid: "A part checkpoint is invalid. Restart required.",
    incomplete: "A download part is incomplete. Restart required.",
    modified: "A download part was modified. Restart required.",
    coverage: "A part checkpoint has missing coverage. Restart required.",
};

fn recover_segments(task: &mut Task, cancel: &CancellationToken) -> Check {
    validate_coverage(task)?;
    for segment in ordered(&task.segments) {
        let (path, start) = location(task, segment);
        if !path.is_file() {
            if segment.committed != 0 {
                return Err("A committed download part is missing. Restart required.".into());
            }
            continue;
        }
        let mut file = open_part(&path).map_err(text)?;
        if segment.committed > 0 && file.metadata().map_err(text)?.len() < start + segment.committed {
            return Err("A download part is shorter than its checkpoint. Restart required.".into());
        }
        file.seek(SeekFrom::Start(start)).map_err(text)?;
        verify_blocks(&mut file, &segment.blocks, segment.committed, &SEGMENT, stop_on(cancel))?;
        // A shared file runs on into the next segment, so only a segment's own file is trimmed.
        if !task.single_file {
            truncate(&file, segment.committed).map_err(text)?;
        }
    }
    // A crashed assembly is disposable: the committed segment files are the source of truth.
    if let (Some(digest), Some(total)) = (&task.sha256, task.total) {
        if !matches(&task.part_path, total, digest, cancel).map_err(text)? {
            task.sha256 = None;
        }
    }
    settle(task, &[State::Failed, State::Cancelled], "Download parts verified. Resume when ready.");
    Ok(())
}

fn restart(message: impl Into<String>) -> DownloadError {
    DownloadError::new(Failure::ServerChanged, message)
}

/// Where a segment's bytes are: at its offset in the part file, or from the start of its own file.
fn location(task: &Task, segment: &Segment) -> (PathBuf, u64) {
    match task.single_file {
        true => (task.part_path.clone(), segment.start),
        false => (segment_path(&task.part_path, segment.index), 0),
    }
}

/// Verifies every segment in order and returns the SHA-256 of the whole file. Segments that have
/// files of their own are joined into the part file; a shared file is already in place.
pub fn assemble(task: &Task, cancel: &CancellationToken) -> Result<String, DownloadError> {
    validate_coverage(task).map_err(restart)?;
    if task.segments.iter().any(|s| s.committed != s.length) {
        return Err(restart("Download coverage is incomplete. Restart required."));
    }
    let say = Messages { incomplete: "A part is incomplete. Restart required.", modified: "A part changed during assembly. Restart required.", ..SEGMENT };
    let mut output = match task.single_file {
        true => None,
        false => Some(File::create(&task.part_path)?),
    };
    let mut hasher = Sha256::new();
    for segment in ordered(&task.segments) {
        let (path, start) = location(task, segment);
        if !path.is_file() {
            return Err(restart("A committed download part is missing. Restart required."));
        }
        let mut input = open_part(&path)?;
        if input.metadata()?.len() < start + segment.committed {
            return Err(restart("A download part is shorter than its checkpoint. Restart required."));
        }
        input.seek(SeekFrom::Start(start))?;
        let mut write_error = None;
        let verified = verify_blocks(&mut input, &segment.blocks, segment.committed, &say, |bytes| {
            if cancel.is_cancelled() {
                return Err(String::new());
            }
            hasher.update(bytes);
            output.as_mut().map_or(Ok(()), |file| file.write_all(bytes)).map_err(|e| {
                write_error = Some(e);
                String::new()
            })
        });
        if cancel.is_cancelled() {
            return Err(DownloadError::new(Failure::Cancelled, "Cancelled. Unfinished data is retained."));
        }
        if let Some(e) = write_error {
            return Err(e.into());
        }
        verified.map_err(restart)?;
        if !task.single_file {
            truncate(&input, segment.committed)?;
        }
    }
    match &output {
        Some(file) => file.sync_all()?,
        // Anything past the end would not be part of the download.
        None => {
            let total = task.total.unwrap_or(task.committed);
            let file = open_part(&task.part_path)?;
            truncate(&file, total)?;
        }
    }
    Ok(hex::encode(hasher.finalize()))
}

/// Verifies the completed part file, records the intent through `journal`, then renames without overwriting.
pub fn publish(task: &Task, cancel: &CancellationToken, journal: impl FnOnce() -> Result<(), DownloadError>) -> Result<(), DownloadError> {
    let digest = task.sha256.as_deref().unwrap_or_default();
    let same = matches(&task.part_path, task.committed, digest, cancel);
    if cancel.is_cancelled() {
        return Err(DownloadError::new(Failure::Cancelled, "Cancelled. Unfinished data is retained."));
    }
    if !same? {
        return Err(restart("The completed partial file changed. Restart required."));
    }
    if let Some(expected) = task.expected_sha256.as_ref().or(task.server_sha256.as_ref()) {
        if !expected.eq_ignore_ascii_case(digest) {
            return Err(restart("The downloaded file failed SHA-256 checksum verification."));
        }
    }
    journal()?;
    publish_new_file(&task.part_path, &task.destination)
}
