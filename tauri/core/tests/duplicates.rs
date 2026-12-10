//! A link or name already in Syphon: finding it, reusing it, and replacing its file.

use std::fs;
use std::path::{Path, PathBuf};
use syphon_coordinator::*;
use syphon_engine::testserver::{start, Behavior, Server};
use uuid::Uuid;

const SIZE: u64 = 300_000;
const REPLACED: &str = "Download complete. Replaced the previous file.";
const CHANGED: &str = "The original file changed since confirmation. Both files were kept.";

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join("syphon-core-tests").join(format!("duplicates-{name}-{}", Uuid::new_v4().simple()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

async fn open(dir: &Path) -> Coordinator {
    Coordinator::open(&dir.join("store"), TransferOptions::default()).await.unwrap()
}

/// Serves different bytes for each `salt`.
async fn serve(salt: u8) -> Server {
    let mut behavior = Behavior::new(SIZE);
    behavior.salt = salt;
    start(behavior, 0).await
}

fn request(folder: &Path, url: &str, name: &str) -> BrowserDownload {
    BrowserDownload { request_id: Uuid::new_v4(), url: url.into(), folder: folder.into(), filename: Some(name.into()), ..Default::default() }
}

async fn download(c: &Coordinator, folder: &Path, url: &str, name: &str) -> Task {
    let id = c.accept(request(folder, url, name)).unwrap().task_id;
    c.wait_idle(id).await;
    let task = c.get(id).unwrap();
    assert_eq!(task.state, State::Completed, "{task:?}");
    task
}

/// A download that is to take `old`'s place, not yet started.
fn staged(c: &Coordinator, old: &Task, url: &str) -> Uuid {
    let staged = c.next_numbered(&old.destination, true, 120).unwrap();
    let folder = staged.parent().unwrap().to_path_buf();
    let name = staged.file_name().unwrap().to_str().unwrap().to_string();
    let id = c.accept_paused(request(&folder, url, &name)).unwrap().task_id;
    c.configure_replacement(id, &old.destination, Some(old.id)).unwrap();
    id
}

fn backup(id: Uuid, destination: &Path) -> PathBuf {
    destination.with_file_name(format!("file (replaced {}).bin", id.simple()))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_same_link_or_name_is_found() {
    let d = temp("found");
    let (c, server, other) = (open(&d).await, serve(0).await, serve(1).await);
    let folder = d.join("in");
    let target = folder.join("file.bin");
    assert!(c.find_duplicate(&server.url(), &target).is_none());

    let first = download(&c, &folder, &server.url(), "file.bin").await;
    for (url, destination) in [(server.url(), folder.join("else.bin")), (other.url(), folder.join("FILE.bin"))] {
        let found = c.find_duplicate(&url, &destination).unwrap();
        assert_eq!((found.task.unwrap().id, found.destination, found.on_disk, found.can_replace), (first.id, first.destination.clone(), true, true));
    }
    assert_eq!(c.next_numbered(&target, false, 0).unwrap(), folder.join("file (2).bin"));
    assert_eq!(c.next_numbered(&folder.join("new.bin"), false, 0).unwrap(), folder.join("new.bin"));
    assert_eq!(c.next_numbered(&folder.join("new.bin"), true, 10).unwrap(), folder.join("ne (2).bin"));

    // A file nobody downloaded counts too; an unfinished download cannot be replaced.
    fs::write(folder.join("mine.txt"), b"mine").unwrap();
    let found = c.find_duplicate("http://127.0.0.1:9/mine.txt", &folder.join("mine.txt")).unwrap();
    assert!(found.task.is_none() && found.on_disk && found.can_replace);
    let waiting = c.add("http://127.0.0.1:9/later.bin", &folder.join("later.bin"), true).unwrap();
    let found = c.find_duplicate("http://127.0.0.1:9/later.bin", &folder.join("x.bin")).unwrap();
    assert_eq!((found.task.unwrap().id, found.on_disk, found.can_replace), (waiting.id, false, false));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn using_the_existing_download_gives_a_receipt_and_no_new_task() {
    let d = temp("existing");
    let (c, server) = (open(&d).await, serve(0).await);
    let first = download(&c, &d.join("in"), &server.url(), "file.bin").await;
    let again = request(&d.join("in"), &server.url(), "file.bin");
    let used = c.use_existing(first.id, again.clone()).unwrap();
    assert_eq!((used.task_id, c.tasks().len()), (first.id, 1));
    assert_eq!(c.browser_status(again.request_id).unwrap().unwrap().task_id, first.id);
    assert_eq!(c.use_existing(first.id, again.clone()).unwrap().task_id, first.id);
    let other = BrowserDownload { url: "http://127.0.0.1:9/other".into(), ..again };
    assert!(c.use_existing(first.id, other).is_err());
    assert!(c.use_existing(Uuid::new_v4(), request(&d, &server.url(), "file.bin")).is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_replacement_takes_the_old_name_and_keeps_the_old_bytes() {
    let d = temp("replace");
    let (c, server, newer) = (open(&d).await, serve(0).await, serve(1).await);
    let first = download(&c, &d.join("in"), &server.url(), "file.bin").await;
    let old_bytes = fs::read(&first.destination).unwrap();

    let id = staged(&c, &first, &newer.url());
    assert_eq!(fs::read(&first.destination).unwrap(), old_bytes);
    c.resume(id).unwrap();
    c.wait_idle(id).await;
    let (new, old) = (c.get(id).unwrap(), c.get(first.id).unwrap());
    assert_eq!((new.state, &new.destination, new.message.as_str(), new.replacement_target), (State::Completed, &first.destination, REPLACED, None));
    assert_ne!(fs::read(&first.destination).unwrap(), old_bytes);
    assert_eq!((&old.destination, fs::read(&old.destination).unwrap()), (&backup(id, &first.destination), old_bytes));
    assert_eq!(fs::read_dir(d.join("in")).unwrap().count(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_original_changed_meanwhile_is_left_alone() {
    let d = temp("changed");
    let (c, server, newer) = (open(&d).await, serve(0).await, serve(1).await);
    let first = download(&c, &d.join("in"), &server.url(), "file.bin").await;
    let id = staged(&c, &first, &newer.url());
    fs::write(&first.destination, b"edited").unwrap();
    c.resume(id).unwrap();
    c.wait_idle(id).await;
    let new = c.get(id).unwrap();
    assert_eq!((new.state, new.message.as_str()), (State::Completed, CHANGED), "{new:?}");
    assert_eq!(fs::read(&first.destination).unwrap(), b"edited");
    assert_eq!(fs::metadata(&new.destination).unwrap().len(), SIZE);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_replacement_leaves_the_original() {
    let d = temp("failed");
    let (c, server) = (open(&d).await, serve(0).await);
    let first = download(&c, &d.join("in"), &server.url(), "file.bin").await;
    let old_bytes = fs::read(&first.destination).unwrap();
    let mut behavior = Behavior::new(SIZE);
    behavior.status = Some(404);
    let gone = start(behavior, 0).await;
    let id = staged(&c, &first, &gone.url());
    c.resume(id).unwrap();
    c.wait_idle(id).await;
    assert_eq!(c.get(id).unwrap().state, State::Failed);
    assert_eq!((fs::read(&first.destination).unwrap(), c.get(first.id).unwrap().destination), (old_bytes, first.destination));
}

#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_replacement_left_unfinished_is_finished_on_reopening() {
    let d = temp("reopen");
    let (c, server, newer) = (open(&d).await, serve(0).await, serve(1).await);
    let first = download(&c, &d.join("in"), &server.url(), "file.bin").await;
    // Downloaded completely, but closed before the files were swapped.
    let id = staged(&c, &first, &newer.url());
    {
        use std::os::windows::fs::OpenOptionsExt;
        let _in_use = fs::OpenOptions::new().read(true).share_mode(0).open(&first.destination).unwrap();
        c.resume(id).unwrap();
        c.wait_idle(id).await;
    }
    assert!(c.get(id).unwrap().replacement_target.is_some());
    c.close().await;

    let c = open(&d).await;
    finalized(&c, id).await;
    let new = c.get(id).unwrap();
    assert_eq!((&new.destination, new.message.as_str()), (&first.destination, REPLACED));
    assert_eq!(c.get(first.id).unwrap().destination, backup(id, &first.destination));
}

async fn finalized(c: &Coordinator, id: Uuid) {
    for _ in 0..2000 {
        if c.get(id).unwrap().replacement_target.is_none() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("the replacement was never finished: {:?}", c.get(id));
}

/// Hashing what is left over can take minutes; the window must not wait for it.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn opening_does_not_wait_for_a_leftover_replacement() {
    use std::os::windows::fs::OpenOptionsExt;
    let d = temp("startup");
    let mut large = Behavior::new(96 * 1024 * 1024);
    large.salt = 1;
    let (c, server, newer) = (open(&d).await, serve(0).await, start(large, 0).await);
    let first = download(&c, &d.join("in"), &server.url(), "file.bin").await;
    let id = staged(&c, &first, &newer.url());
    {
        let _in_use = fs::OpenOptions::new().read(true).share_mode(0).open(&first.destination).unwrap();
        c.resume(id).unwrap();
        c.wait_idle(id).await;
    }
    c.close().await;

    let c = open(&d).await;
    assert!(c.get(id).unwrap().replacement_target.is_some(), "open() waited for the files to be hashed and swapped");
    finalized(&c, id).await;
    assert_eq!(c.get(id).unwrap().destination, first.destination);
}
