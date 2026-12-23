//! The task database, as `DownloadStore.cs`: one owner per folder, one JSON snapshot per task.

use crate::{Clip, Task};
use rusqlite::{params, Connection, ErrorCode, OptionalExtension};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::path::Path;
use uuid::Uuid;

const SCHEMA: i64 = 9;
const UPSERT: &str = "INSERT INTO tasks(id,snapshot) VALUES(?1,?2) ON CONFLICT(id) DO UPDATE SET snapshot=excluded.snapshot";

#[derive(Debug)]
pub enum StoreError {
    /// Another Syphon (this app or the C# one) holds the folder.
    InUse,
    Newer,
    Damaged,
    Io(String),
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            StoreError::InUse => "Syphon's download history is already open in another window.",
            StoreError::Newer => "This download database needs a newer Syphon version.",
            StoreError::Damaged => "Syphon's saved history database is damaged. The original files have been left in place. Preserve tasks.db and its journal files before attempting recovery.",
            StoreError::Io(message) => message,
        })
    }
}

impl std::error::Error for StoreError {}

impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        match e.sqlite_error_code() {
            Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase) => StoreError::Damaged,
            _ => StoreError::Io(e.to_string()),
        }
    }
}

impl From<std::io::Error> for StoreError {
    fn from(e: std::io::Error) -> Self {
        StoreError::Io(e.to_string())
    }
}

pub struct Store {
    // Declared first so the database closes before the folder is released.
    connection: Connection,
    _ownership: File,
}

/// The C# app opens `session.lock` with `FileShare.None`; share mode 0 is the same lock.
#[cfg(windows)]
fn own(path: &Path) -> Result<File, StoreError> {
    use std::os::windows::fs::OpenOptionsExt;
    OpenOptions::new().read(true).write(true).create(true).truncate(false).share_mode(0).open(path).map_err(|e| match e.raw_os_error() {
        Some(32 | 33) => StoreError::InUse,
        _ => e.into(),
    })
}

#[cfg(not(windows))]
fn own(path: &Path) -> Result<File, StoreError> {
    let file = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(path)?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(std::fs::TryLockError::WouldBlock) => Err(StoreError::InUse),
        Err(std::fs::TryLockError::Error(e)) => Err(e.into()),
    }
}

fn snapshot(task: &Task) -> Result<String, StoreError> {
    // Only committed bytes are trusted after a restart.
    let saved = Task { received: task.committed, bytes_per_second: 0.0, ..task.clone() };
    serde_json::to_string(&saved).map_err(|e| StoreError::Io(e.to_string()))
}

/// `BrowserIdentityHash`: the link plus the media choices that make it a different download.
fn identity_hash(task: &Task) -> String {
    browser_identity(&task.url, task.media_format.as_deref(), task.video_stream, task.audio_stream, task.youtube_format.as_deref(), task.quality_height, task.clip)
}

pub(crate) fn browser_identity(url: &str, format: Option<&str>, video: Option<i32>, audio: Option<i32>, youtube: Option<&str>, height: Option<i32>, clip: Option<Clip>) -> String {
    let number = |value: Option<i32>| value.map(|v| v.to_string()).unwrap_or_default();
    let mut identity = url.to_string();
    if let Some(format) = format {
        identity += &format!("\nmedia:{format}:{}:{}", number(video), number(audio));
    }
    if let Some(youtube) = youtube {
        identity += &format!("\nyoutube:{youtube}");
    }
    if let Some(height) = height {
        identity += &format!("\nheight:{height}");
    }
    if let Some(clip) = clip {
        identity += &format!("\nclip:{}-{}", clip.start, clip.end);
    }
    url_hash(&identity)
}

pub(crate) fn url_hash(identity: &str) -> String {
    hex::encode(Sha256::digest(identity.as_bytes()))
}

impl Store {
    pub fn open(directory: &Path) -> Result<Self, StoreError> {
        fs::create_dir_all(directory)?;
        let ownership = own(&directory.join("session.lock"))?;
        let connection = Connection::open(directory.join("tasks.db"))?;
        let check: String = connection.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
        if check != "ok" {
            return Err(StoreError::Damaged);
        }
        let version: i64 = connection.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version > SCHEMA {
            return Err(StoreError::Newer);
        }
        connection.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;")?;
        connection.execute_batch(
            "BEGIN;
             CREATE TABLE IF NOT EXISTS tasks (position INTEGER PRIMARY KEY AUTOINCREMENT, id TEXT UNIQUE NOT NULL, snapshot TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS browser_receipts (request_id TEXT PRIMARY KEY, url_hash TEXT NOT NULL, task_id TEXT NOT NULL);
             PRAGMA user_version=9;
             COMMIT;",
        )?;
        Ok(Self { connection, _ownership: ownership })
    }

    pub fn load(&self) -> Result<Vec<Task>, StoreError> {
        let mut query = self.connection.prepare("SELECT snapshot FROM tasks ORDER BY position")?;
        let rows = query.query_map([], |r| r.get::<_, String>(0))?;
        rows.map(|row| serde_json::from_str(&row?).map_err(|_| StoreError::Io("A saved task could not be read.".into())))
            .collect()
    }

    /// The task and its browser receipt commit together.
    pub fn save(&self, task: &Task) -> Result<(), StoreError> {
        let transaction = self.connection.unchecked_transaction()?;
        transaction.execute(UPSERT, params![task.id.to_string(), snapshot(task)?])?;
        if let Some(request) = task.browser_request_id {
            transaction.execute(
                "INSERT INTO browser_receipts(request_id,url_hash,task_id) VALUES(?1,?2,?3) ON CONFLICT(request_id) DO NOTHING",
                params![request.to_string(), identity_hash(task), task.id.to_string()],
            )?;
        }
        Ok(transaction.commit()?)
    }

    /// Remembers that `request` was answered with `task`.
    pub fn register_receipt(&self, request: Uuid, task: Uuid, hash: &str) -> Result<(), StoreError> {
        self.connection.execute(
            "INSERT INTO browser_receipts(request_id,url_hash,task_id) VALUES(?1,?2,?3) ON CONFLICT(request_id) DO NOTHING",
            params![request.to_string(), hash, task.to_string()],
        )?;
        Ok(())
    }

    pub fn save_many(&self, tasks: &[Task]) -> Result<(), StoreError> {
        let transaction = self.connection.unchecked_transaction()?;
        for task in tasks {
            transaction.execute("UPDATE tasks SET snapshot=?2 WHERE id=?1", params![task.id.to_string(), snapshot(task)?])?;
        }
        Ok(transaction.commit()?)
    }

    pub fn remove(&self, id: Uuid) -> Result<(), StoreError> {
        self.remove_many(&[id])
    }

    pub fn remove_many(&self, ids: &[Uuid]) -> Result<(), StoreError> {
        let transaction = self.connection.unchecked_transaction()?;
        for id in ids {
            transaction.execute("DELETE FROM tasks WHERE id=?1", params![id.to_string()])?;
        }
        Ok(transaction.commit()?)
    }

    /// The task and link hash first accepted for a browser request.
    pub fn find_browser_request(&self, request: Uuid) -> Result<Option<(Uuid, String)>, StoreError> {
        let row: Option<(String, String)> = self
            .connection
            .query_row("SELECT task_id,url_hash FROM browser_receipts WHERE request_id=?1", params![request.to_string()], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        row.map(|(task, hash)| Ok((Uuid::parse_str(&task).map_err(|_| StoreError::Damaged)?, hash))).transpose()
    }

    /// One-time read-only import of a C# `tasks.db` into `store_dir/tasks.db`.
    /// Never modifies `legacy_db` or its `-wal`/`-shm` sidecar files.
    pub fn import_legacy(legacy_db: &Path, store_dir: &Path) -> Result<bool, StoreError> {
        let target = store_dir.join("tasks.db");
        if target.exists() || !legacy_db.is_file() {
            return Ok(false);
        }
        fs::create_dir_all(store_dir)?;
        let _ownership = own(&store_dir.join("session.lock"))?;
        let staged = store_dir.join(".import-tasks.db");
        let sidecar = |base: &Path, suffix: &str| {
            let mut os = base.as_os_str().to_os_string();
            os.push(suffix);
            std::path::PathBuf::from(os)
        };
        let clean_staged = || {
            let _ = fs::remove_file(&staged);
            for suffix in ["-wal", "-shm"] {
                let _ = fs::remove_file(sidecar(&staged, suffix));
            }
        };
        clean_staged();
        if let Err(e) = fs::copy(legacy_db, &staged) {
            clean_staged();
            return Err(e.into());
        }
        for suffix in ["-wal", "-shm"] {
            let src = sidecar(legacy_db, suffix);
            if src.is_file() {
                if let Err(e) = fs::copy(&src, sidecar(&staged, suffix)) {
                    clean_staged();
                    return Err(e.into());
                }
            }
        }
        let check = (|| -> Result<(), StoreError> {
            let conn = Connection::open(&staged)?;
            let quick: String = conn.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
            if quick != "ok" {
                return Err(StoreError::Damaged);
            }
            let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
            if version > SCHEMA {
                return Err(StoreError::Newer);
            }
            // Fold any copied WAL frames into the standalone database file before renaming.
            let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); PRAGMA journal_mode=DELETE;");
            Ok(())
        })();
        if let Err(e) = check {
            clean_staged();
            return Err(e);
        }
        for suffix in ["-wal", "-shm"] {
            let _ = fs::remove_file(sidecar(&staged, suffix));
        }
        if let Err(e) = fs::rename(&staged, &target) {
            clean_staged();
            return Err(e.into());
        }
        Ok(true)
    }
}
