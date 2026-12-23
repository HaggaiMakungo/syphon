//! A download already in Syphon: finding it, reusing it, and replacing its file only after the new
//! one is verified (`DuplicateDownloads.cs`, `EngineHost.FindDuplicate`).

use super::{Coordinator, CLOSING};
use crate::store::browser_identity;
use crate::{AcceptError, Acceptance, BrowserDownload, State, Task};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, MutexGuard};
use uuid::Uuid;

const REPLACED: &str = "Download complete. Replaced the previous file.";
const BOTH_KEPT: &str = "The original file changed since confirmation. Both files were kept.";

#[derive(Debug, Clone)]
pub struct Duplicate {
    /// Where the existing download or file is.
    pub destination: PathBuf,
    pub task: Option<Task>,
    pub on_disk: bool,
    pub can_replace: bool,
}

fn same_path(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

/// Length and write time, in the form the C# app records for a file nobody hashed.
fn stamp(path: &Path) -> Option<String> {
    let data = fs::metadata(path).ok().filter(|m| m.is_file())?;
    let since = data.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
    // .NET ticks: 100 ns since the year 1.
    Some(format!("metadata:{}:{}", data.len(), since.as_nanos() / 100 + 621_355_968_000_000_000))
}

fn digest(path: &Path) -> Result<String, String> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, 1);
    let mut file = options.open(path).map_err(|e| e.to_string())?;
    let (mut hasher, mut buffer) = (Sha256::new(), vec![0; 128 * 1024]);
    loop {
        match file.read(&mut buffer).map_err(|e| e.to_string())? {
            0 => return Ok(hex::encode(hasher.finalize())),
            read => hasher.update(&buffer[..read]),
        }
    }
}

/// Whether the file at `path` is still the one `identity` was taken from.
fn still(path: &Path, identity: &str) -> Result<bool, String> {
    Ok(match identity.starts_with("metadata:") {
        true => stamp(path).as_deref() == Some(identity),
        false => digest(path)? == identity,
    })
}

/// Moves `staged` over `target`, keeping what was there as `backup`.
#[cfg(windows)]
fn swap(staged: &Path, target: &Path, backup: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{ReplaceFileW, REPLACEFILE_IGNORE_MERGE_ERRORS};
    let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<u16>>();
    let (target, staged, backup) = (wide(target), wide(staged), wide(backup));
    // SAFETY: the three names are NUL-terminated and live across the call.
    let done = unsafe { ReplaceFileW(target.as_ptr(), staged.as_ptr(), backup.as_ptr(), REPLACEFILE_IGNORE_MERGE_ERRORS, std::ptr::null(), std::ptr::null()) };
    (done != 0).then_some(()).ok_or_else(|| std::io::Error::last_os_error().to_string())
}

#[cfg(not(windows))]
fn swap(staged: &Path, target: &Path, backup: &Path) -> Result<(), String> {
    fs::rename(target, backup).and_then(|()| fs::rename(staged, target)).map_err(|e| e.to_string())
}

impl Coordinator {
    /// Keep this from `find_duplicate` until the download is added, or the same link sent twice at
    /// once is missed. Never hold it while a person is being asked.
    pub fn adding(&self) -> MutexGuard<'_, ()> {
        self.shared.adding.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The download or file a plain link for `destination` would repeat.
    pub fn find_duplicate(&self, url: &str, destination: &Path) -> Option<Duplicate> {
        let url = syphon_engine::validate_url(url).ok()?.to_string().to_lowercase();
        let destination = std::path::absolute(destination).ok()?;
        let tasks = self.tasks();
        let at = |path: &Path| tasks.iter().filter(|t| same_path(&t.destination, path)).max_by_key(|t| t.state == State::Completed);
        let task = at(&destination)
            .or_else(|| tasks.iter().find(|t| !matches!(t.state, State::Cancelled | State::Failed) && t.url.to_lowercase() == url))
            .cloned();
        let destination = task.as_ref().map_or(destination, |t| t.destination.clone());
        let on_disk = destination.is_file();
        if task.is_none() && !on_disk {
            return None;
        }
        let owner = task.as_ref().map(|t| t.id);
        let can_replace = task.as_ref().is_none_or(|t| t.state == State::Completed)
            && !tasks.iter().any(|t| Some(t.id) != owner && t.state != State::Completed && same_path(&t.destination, &destination));
        Some(Duplicate { destination, task, on_disk, can_replace })
    }

    /// `destination`, or `name (2)` and so on while a file, folder or download has it. `always`
    /// numbers even a free name; `max_len` shortens the stem to fit, 0 for no limit.
    pub fn next_numbered(&self, destination: &Path, always: bool, max_len: usize) -> Result<PathBuf, String> {
        let full = std::path::absolute(destination).map_err(|_| "Choose a destination filename.")?;
        let folder = full.parent().ok_or("Choose a destination filename.")?;
        let stem = full.file_stem().and_then(|s| s.to_str()).ok_or("Choose a destination filename.")?;
        let extension = full.extension().and_then(|e| e.to_str()).map(|e| format!(".{e}")).unwrap_or_default();
        let taken: Vec<PathBuf> = self.tasks().into_iter().map(|t| t.destination).collect();
        let numbered = |number: u32| {
            let suffix = format!(" ({number})");
            let room = max_len.checked_sub(suffix.len() + extension.len()).filter(|_| max_len > 0);
            let stem: String = match max_len {
                0 => stem.into(),
                _ => stem.chars().take(room.unwrap_or(1).max(1)).collect(),
            };
            folder.join(format!("{stem}{suffix}{extension}"))
        };
        let mut candidate = if always { numbered(2) } else { full.clone() };
        let mut number = if always { 3 } else { 2 };
        while candidate.symlink_metadata().is_ok() || taken.iter().any(|t| same_path(t, &candidate)) {
            if number > 10_000 {
                return Err("Too many files have that name. Choose a different filename or folder.".into());
            }
            candidate = numbered(number);
            number += 1;
        }
        Ok(candidate)
    }

    /// Answers a browser request with a download already here, keeping its receipt.
    pub fn use_existing(&self, task_id: Uuid, request: BrowserDownload) -> Result<Acceptance, AcceptError> {
        let url = syphon_engine::validate_url(&request.url).map_err(|e| AcceptError::Rejected(e.message))?;
        let hash = browser_identity(url.as_str(), request.format.as_deref(), request.video_stream, request.audio_stream, request.youtube_format.as_deref(), request.quality_height, request.clip);
        let unavailable = |e: String| AcceptError::Unavailable(e);
        let mut inner = self.shared.lock();
        if inner.closing {
            return Err(unavailable(CLOSING.into()));
        }
        let store = inner.store.as_ref().ok_or_else(|| unavailable(CLOSING.into()))?;
        if let Some((saved, saved_hash)) = store.find_browser_request(request.request_id).map_err(|e| unavailable(e.to_string()))? {
            if saved_hash != hash {
                return Err(AcceptError::Rejected("This request ID already belongs to a different link.".into()));
            }
            return Ok(Acceptance { task_id: saved, task: inner.tasks.get(&saved).cloned() });
        }
        if !inner.tasks.contains_key(&task_id) {
            return Err(AcceptError::Rejected("The existing task was removed.".into()));
        }
        store.register_receipt(request.request_id, task_id, &hash).map_err(|e| unavailable(e.to_string()))?;
        if let Some(context) = request.context {
            inner.contexts.insert(task_id, Arc::new(context));
            inner.change(task_id, |t| t.requires_browser_context = true).map_err(unavailable)?;
        }
        Ok(Acceptance { task_id, task: inner.tasks.get(&task_id).cloned() })
    }

    /// Records that the paused download `task_id` is to take `target`'s place once verified.
    pub fn configure_replacement(&self, task_id: Uuid, target: &Path, old: Option<Uuid>) -> Result<(), String> {
        let target = std::path::absolute(target).map_err(|_| "Choose a destination filename.")?;
        let mut inner = self.shared.lock();
        let task = inner.tasks.get(&task_id).ok_or("This download no longer exists.")?;
        if inner.workers.contains_key(&task_id) || task.state != State::Paused {
            return Err("Replacement must be configured before downloading.".into());
        }
        let folder = task.destination.parent().ok_or("Choose a destination filename.")?;
        if !target.parent().is_some_and(|p| same_path(p, folder)) || same_path(&target, &task.destination) {
            return Err("Replacement must use a separate file in the same folder.".into());
        }
        if inner.tasks.values().any(|t| Some(t.id) != old && t.id != task_id && same_path(&t.destination, &target) && t.state != State::Completed) {
            return Err("Another download is using the replacement file.".into());
        }
        let owner = old.map(|id| inner.tasks.get(&id).filter(|t| t.state == State::Completed).ok_or("Only a completed existing download can be replaced.")).transpose()?;
        let expected = match target.is_file() {
            true => owner.and_then(|t| t.sha256.clone()).or_else(|| stamp(&target)),
            false => None,
        };
        let stem = target.file_stem().and_then(|s| s.to_str()).ok_or("Choose a destination filename.")?;
        let extension = target.extension().and_then(|e| e.to_str()).map(|e| format!(".{e}")).unwrap_or_default();
        let backup = target.with_file_name(format!("{stem} (replaced {}){extension}", task_id.simple()));
        inner.change(task_id, |t| {
            t.replacement_target = Some(target);
            t.replacement_old_task_id = old;
            t.replacement_expected_sha256 = expected;
            t.replacement_backup = Some(backup);
        })
    }

    /// Swaps a completed replacement into place. Anything unexpected keeps both files. Reads whole
    /// files, so call it off the async threads.
    pub fn finalize_replacement(&self, task_id: Uuid) -> Result<Task, String> {
        let task = self.get(task_id).ok_or("This download no longer exists.")?;
        let (Some(target), true) = (task.replacement_target.clone(), task.state == State::Completed) else { return Ok(task) };
        let backup = task.replacement_backup.clone().ok_or(BOTH_KEPT)?;
        let sha = task.sha256.clone().ok_or("Replacement has no verified checksum. The original file was kept.")?;
        let expected = task.replacement_expected_sha256.as_deref();
        // Hashing large files never holds the lock.
        let stamps = || [stamp(&task.destination), stamp(&target), stamp(&backup)];
        let before = stamps();
        let [staged_stamp, target_stamp, backup_stamp] = &before;
        let staged = staged_stamp.is_some() && digest(&task.destination)? == sha;
        let published = staged_stamp.is_none()
            && target_stamp.is_some()
            && digest(&target)? == sha
            && match expected {
                Some(identity) => backup_stamp.is_some() && still(&backup, identity)?,
                None => true,
            };
        if !staged && !published {
            return Err("Replacement file changed. The original file was kept.".into());
        }
        if let (true, Some(identity)) = (staged, expected) {
            if target_stamp.is_none() || backup_stamp.is_some() || !still(&target, identity)? {
                return Err(BOTH_KEPT.into());
            }
        }

        let mut inner = self.shared.lock();
        if inner.closing {
            return Err(CLOSING.into());
        }
        let now = inner.tasks.get(&task_id).ok_or("This download no longer exists.")?;
        if now.state != State::Completed || now.replacement_target.as_ref() != Some(&target) {
            return Err("The replacement changed during verification. Both files were kept.".into());
        }
        let old = task.replacement_old_task_id.and_then(|id| inner.tasks.get(&id).cloned());
        if let Some(owner) = &old {
            if owner.state != State::Completed || inner.workers.contains_key(&owner.id) || (!published && !same_path(&owner.destination, &target)) {
                return Err("The existing download changed during replacement. Both files were kept.".into());
            }
        }
        if inner.tasks.values().any(|t| t.id != task_id && Some(t.id) != task.replacement_old_task_id && t.state != State::Completed && same_path(&t.destination, &target)) {
            return Err("Another download is using the original file. Both files were kept.".into());
        }
        if stamps() != before {
            return Err("A file changed during replacement verification. Both files were kept.".into());
        }
        if staged {
            match expected {
                Some(_) => swap(&task.destination, &target, &backup)?,
                // Never over a file that was not there when the person confirmed.
                None => {
                    if target_stamp.is_some() {
                        return Err("A new file appeared at the replacement location. Both files were kept.".into());
                    }
                    syphon_engine::publish_new_file(&task.destination, &target).map_err(|e| e.message)?;
                }
            }
        }
        let mut updated = inner.tasks[&task_id].clone();
        updated.destination = target;
        (updated.replacement_target, updated.replacement_backup, updated.replacement_expected_sha256, updated.replacement_old_task_id) = (None, None, None, None);
        updated.message = REPLACED.into();
        let mut changed = vec![updated.clone()];
        if let Some(mut owner) = old {
            owner.message = match backup.is_file() {
                true => "Replaced by a fresh download. Previous bytes retained.",
                false => "Replaced by a fresh download. The previous file was already missing.",
            }
            .into();
            owner.destination = backup;
            changed.push(owner);
        }
        // One commit, so no record is left pointing at the other's file.
        inner.store.as_ref().ok_or(CLOSING)?.save_many(&changed).map_err(|e| e.to_string())?;
        inner.tasks.extend(changed.into_iter().map(|t| (t.id, t)));
        drop(inner);
        self.shared.notify();
        Ok(updated)
    }

    /// `finalize_replacement` for a download that just completed or was found at startup; what went
    /// wrong is left on the task.
    pub(super) fn finish_replacement(&self, id: Uuid) {
        if let Err(reason) = self.finalize_replacement(id) {
            // Closing is no reason to record: the next start tries again.
            if reason == CLOSING {
                return;
            }
            let _ = self.shared.lock().change(id, |t| t.message = reason);
            self.shared.notify();
        }
    }
}
