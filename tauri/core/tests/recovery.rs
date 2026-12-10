use serde_json::json;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use syphon_coordinator::*;
use syphon_engine::Failure;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const ID: &str = "This server did not provide a strong file identity and size. Restart required.";

fn sha(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn data(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i % 251) as u8).collect()
}

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join("syphon-core-tests").join(format!("{name}-{}", Uuid::new_v4().simple()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn new_task(dir: &Path) -> Task {
    let mut t: Task = serde_json::from_value(json!({
        "Id": Uuid::new_v4(), "Url": "https://example.com/a.bin",
        "Destination": dir.join("a.bin"), "PartPath": dir.join(".a.bin.part")
    }))
    .unwrap();
    t.state = State::Downloading;
    t.etag = Some("\"v1\"".into());
    t.effective_url = Some(t.url.clone());
    t
}

/// Cuts `bytes` into blocks of at most 1000 bytes, as checkpoints would.
fn blocks(bytes: &[u8]) -> Vec<Block> {
    bytes
        .chunks(1000)
        .enumerate()
        .map(|(i, c)| Block { offset: i as u64 * 1000, length: c.len() as u32, sha256: sha(c) })
        .collect()
}

/// A single-connection task with `committed` of 5000 bytes on disk.
fn partial(name: &str) -> (PathBuf, Task, Vec<u8>) {
    let dir = temp(name);
    let all = data(5000);
    let mut t = new_task(&dir);
    t.total = Some(5000);
    t.committed = 3000;
    t.blocks = blocks(&all[..3000]);
    fs::write(&t.part_path, &all[..3000]).unwrap();
    (dir, t, all)
}

fn segment_file(t: &Task, index: u32) -> PathBuf {
    PathBuf::from(format!("{}.{index}", t.part_path.display()))
}

/// Two segments of 2500 bytes, the second `second` bytes committed.
fn segmented(name: &str, second: usize) -> (PathBuf, Task, Vec<u8>) {
    let dir = temp(name);
    let all = data(5000);
    let mut t = new_task(&dir);
    t.total = Some(5000);
    t.committed = 2500 + second as u64;
    t.segments = vec![
        Segment { index: 0, start: 0, length: 2500, committed: 2500, blocks: blocks(&all[..2500]) },
        Segment { index: 1, start: 2500, length: 2500, committed: second as u64, blocks: blocks(&all[2500..2500 + second]) },
    ];
    fs::write(segment_file(&t, 0), &all[..2500]).unwrap();
    fs::write(segment_file(&t, 1), &all[2500..2500 + second]).unwrap();
    (dir, t, all)
}

fn assert_failed(t: &Task, message: &str) {
    assert_eq!((t.state, t.restart_required, t.message.as_str()), (State::Failed, true, message));
}

#[test]
fn valid_blocks_pause_with_progress_verified() {
    let (_d, t, _) = partial("valid");
    let r = recover(t);
    assert_eq!((r.state, r.restart_required, r.received, r.message.as_str()), (State::Paused, false, 3000, "Progress verified. Resume when ready."));
}

#[test]
fn failed_and_cancelled_tasks_keep_their_state_and_message() {
    for state in [State::Failed, State::Cancelled] {
        let (_d, mut t, _) = partial("keep");
        t.state = state;
        t.message = "Why it stopped.".into();
        let r = recover(t);
        assert_eq!((r.state, r.message.as_str()), (state, "Why it stopped."));
    }
}

#[test]
fn extra_tail_is_truncated() {
    let (_d, t, all) = partial("tail");
    fs::write(&t.part_path, &all[..3400]).unwrap();
    let r = recover(t);
    assert_eq!(r.state, State::Paused);
    assert_eq!(fs::read(&r.part_path).unwrap(), &all[..3000]);
}

#[test]
fn shorter_than_checkpoint_fails() {
    let (_d, t, all) = partial("short");
    fs::write(&t.part_path, &all[..2000]).unwrap();
    assert_failed(&recover(t), "The partial file is shorter than its checkpoint. Restart required.");
}

#[test]
fn modified_block_fails() {
    let (_d, t, _) = partial("modified");
    let mut bytes = fs::read(&t.part_path).unwrap();
    bytes[1500] ^= 1;
    fs::write(&t.part_path, bytes).unwrap();
    assert_failed(&recover(t), "The partial file was modified. Restart required.");
}

#[test]
fn missing_part_with_commit_fails() {
    let (_d, t, _) = partial("missing");
    fs::remove_file(&t.part_path).unwrap();
    assert_failed(&recover(t), "The partial file is missing. Restart required.");
}

#[test]
fn block_over_2mib_or_gap_is_invalid() {
    let (_d, mut gap, _) = partial("gap");
    gap.blocks.remove(1);
    assert_failed(&recover(gap), "The checkpoint is invalid. Restart required.");

    let (_d, mut big, _) = partial("big");
    big.blocks = vec![Block { offset: 0, length: 2 * 1024 * 1024 + 1, sha256: String::new() }];
    assert_failed(&recover(big), "The checkpoint is invalid. Restart required.");

    let (_d, mut uncovered, _) = partial("uncovered");
    uncovered.blocks.pop();
    assert_failed(&recover(uncovered), "The checkpoint coverage is invalid. Restart required.");
}

#[test]
fn no_strong_identity_needs_a_restart() {
    let (_d, mut t, _) = partial("identity");
    t.etag = None;
    let r = recover(t);
    assert_eq!((r.state, r.restart_required, r.message.as_str()), (State::Paused, true, ID));
}

#[test]
fn pending_publication_with_matching_destination_completes() {
    let (_d, mut t, all) = partial("published");
    // Power was lost after the rename and before the Completed commit.
    (t.state, t.publication_pending, t.committed, t.sha256) = (State::Publishing, true, 5000, Some(sha(&all)));
    fs::remove_file(&t.part_path).unwrap();
    fs::write(&t.destination, &all).unwrap();
    let r = recover(t);
    assert_eq!((r.state, r.publication_pending, r.received, r.message.as_str()), (State::Completed, false, 5000, "Download complete."));
}

#[test]
fn unfinished_media_keeps_nothing() {
    let (_d, mut t, _) = partial("media");
    t.media_format = Some("mp4".into());
    let r = recover(t.clone());
    assert_eq!((r.received, r.committed, r.total, r.blocks.len(), r.restart_required), (0, 0, None, 0, false));
    // The scratch file is the transfer's to remove.
    assert!(r.part_path.is_file());
}

#[test]
fn segments_are_verified_truncated_and_paused() {
    let (_d, t, all) = segmented("segments", 1000);
    fs::write(segment_file(&t, 1), &all[2500..4000]).unwrap();
    let r = recover(t);
    assert_eq!((r.state, r.received, r.message.as_str()), (State::Paused, 3500, "Download parts verified. Resume when ready."));
    assert_eq!(fs::metadata(segment_file(&r, 1)).unwrap().len(), 1000);
}

#[test]
fn damaged_segments_fail() {
    let (_d, t, _) = segmented("seg-missing", 1000);
    fs::remove_file(segment_file(&t, 1)).unwrap();
    assert_failed(&recover(t), "A committed download part is missing. Restart required.");

    let (_d, t, _) = segmented("seg-modified", 1000);
    fs::write(segment_file(&t, 0), vec![0; 2500]).unwrap();
    assert_failed(&recover(t), "A download part was modified. Restart required.");

    let (_d, mut t, _) = segmented("seg-overlap", 1000);
    t.segments[1].start = 2000;
    assert_failed(&recover(t), "Download ranges overlap or have gaps. Restart required.");
}

#[test]
fn assembly_joins_the_parts_in_order() {
    let (_d, mut t, all) = segmented("assemble", 2500);
    t.segments.reverse();
    assert_eq!(assemble(&t, &CancellationToken::new()).unwrap(), sha(&all));
    assert_eq!(fs::read(&t.part_path).unwrap(), all);
}

#[test]
fn assembly_refuses_incomplete_or_changed_parts() {
    let (_d, t, _) = segmented("incomplete", 1000);
    assert_eq!(assemble(&t, &CancellationToken::new()).unwrap_err().message, "Download coverage is incomplete. Restart required.");

    let (_d, t, _) = segmented("changed", 2500);
    fs::write(segment_file(&t, 1), vec![0; 2500]).unwrap();
    let error = assemble(&t, &CancellationToken::new()).unwrap_err();
    assert_eq!((error.failure, error.message.as_str()), (Failure::ServerChanged, "A part changed during assembly. Restart required."));

    let (_d, t, _) = segmented("cancelled", 2500);
    let cancel = CancellationToken::new();
    cancel.cancel();
    assert_eq!(assemble(&t, &cancel).unwrap_err().failure, Failure::Cancelled);
}

/// A finished single-file task waiting to be published.
fn finished(name: &str) -> (PathBuf, Task, Vec<u8>) {
    let (dir, mut t, all) = partial(name);
    t.committed = 5000;
    t.sha256 = Some(sha(&all));
    fs::write(&t.part_path, &all).unwrap();
    (dir, t, all)
}

#[test]
fn publish_journals_then_moves_the_file() {
    let (_d, t, all) = finished("publish");
    let mut journalled = false;
    publish(&t, &CancellationToken::new(), || {
        journalled = !t.destination.exists();
        Ok(())
    })
    .unwrap();
    assert!(journalled, "the journal must be written before the rename");
    assert_eq!(fs::read(&t.destination).unwrap(), all);
    assert!(!t.part_path.exists());
}

#[test]
fn publish_never_overwrites() {
    let (_d, t, _) = finished("overwrite");
    fs::write(&t.destination, b"mine").unwrap();
    assert_eq!(publish(&t, &CancellationToken::new(), || Ok(())).unwrap_err().failure, Failure::DestinationExists);
    assert_eq!(fs::read(&t.destination).unwrap(), b"mine");
    assert!(t.part_path.exists());
}

#[test]
fn checksum_mismatch_blocks_publish() {
    for field in ["expected", "server"] {
        let (_d, mut t, _) = finished(field);
        let wrong = Some("0".repeat(64));
        if field == "expected" {
            t.expected_sha256 = wrong;
        } else {
            t.server_sha256 = wrong;
        }
        let error = publish(&t, &CancellationToken::new(), || panic!("must not journal")).unwrap_err();
        assert_eq!(error.message, "The downloaded file failed SHA-256 checksum verification.");
        assert!(!t.destination.exists());
    }
    // The checksum the user typed wins, in either letter case.
    let (_d, mut t, all) = finished("wins");
    t.server_sha256 = Some("0".repeat(64));
    t.expected_sha256 = Some(sha(&all).to_uppercase());
    publish(&t, &CancellationToken::new(), || Ok(())).unwrap();
}

#[test]
fn a_changed_completed_file_is_not_published() {
    let (_d, t, _) = finished("tampered");
    fs::write(&t.part_path, vec![0; 5000]).unwrap();
    assert_eq!(publish(&t, &CancellationToken::new(), || Ok(())).unwrap_err().message, "The completed partial file changed. Restart required.");
}

#[test]
fn delete_partials_never_touches_the_destination() {
    let (_d, t, _) = segmented("delete", 1000);
    fs::write(&t.part_path, b"x").unwrap();
    fs::write(&t.destination, b"mine").unwrap();
    delete_partials(&t).unwrap();
    assert!(!t.part_path.exists() && !segment_file(&t, 0).exists() && !segment_file(&t, 1).exists());
    assert!(t.destination.exists());
}

/// The same two segments sharing the part file; the second has `second` bytes committed.
fn shared(name: &str, second: usize) -> (PathBuf, Task, Vec<u8>) {
    let (dir, mut t, all) = segmented(name, second);
    t.single_file = true;
    for index in 0..2 {
        fs::remove_file(segment_file(&t, index)).unwrap();
    }
    fs::write(&t.part_path, &all[..2500 + second]).unwrap();
    (dir, t, all)
}

#[test]
fn shared_file_segments_are_verified_in_place() {
    let (_d, t, all) = shared("shared", 1000);
    // Bytes written after the last checkpoint stay: they are simply fetched again.
    fs::write(&t.part_path, &all[..4000]).unwrap();
    let r = recover(t);
    assert_eq!((r.state, r.received, r.message.as_str()), (State::Paused, 3500, "Download parts verified. Resume when ready."));
    assert_eq!(fs::metadata(&r.part_path).unwrap().len(), 4000);
}

#[test]
fn damaged_shared_file_fails() {
    let (_d, t, _) = shared("shared-missing", 1000);
    fs::remove_file(&t.part_path).unwrap();
    assert_failed(&recover(t), "A committed download part is missing. Restart required.");

    let (_d, t, all) = shared("shared-short", 1000);
    fs::write(&t.part_path, &all[..3000]).unwrap();
    assert_failed(&recover(t), "A download part is shorter than its checkpoint. Restart required.");

    let (_d, t, mut all) = shared("shared-modified", 1000);
    all[2600] ^= 1;
    fs::write(&t.part_path, &all[..3500]).unwrap();
    assert_failed(&recover(t), "A download part was modified. Restart required.");
}

#[test]
fn a_shared_file_is_verified_without_being_rewritten() {
    let (_d, t, all) = shared("shared-verify", 2500);
    let before = fs::metadata(&t.part_path).unwrap().modified().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(30));
    assert_eq!(assemble(&t, &CancellationToken::new()).unwrap(), sha(&all));
    assert_eq!(fs::metadata(&t.part_path).unwrap().modified().unwrap(), before);
}

#[test]
fn only_separate_part_files_need_room_for_a_second_copy() {
    let (_d, mut t, _) = segmented("copy", 1000);
    assert!(t.needs_second_copy());
    t.single_file = true;
    assert!(!t.needs_second_copy());
    t.segments.clear();
    t.single_file = false;
    assert!(!t.needs_second_copy());
}

#[test]
fn a_missing_download_folder_keeps_progress_for_later() {
    let (dir, mut t, _) = partial("unplugged");
    t.part_path = dir.join("drive").join(".a.bin.part");
    let r = recover(t.clone());
    assert_eq!((r.state, r.restart_required, r.message.as_str(), r.committed), (State::Failed, false, "The download folder is not available. Reconnect the drive, then Resume.", 3000));
    let (dir, mut s, _) = segmented("unplugged-parts", 1000);
    s.part_path = dir.join("drive").join(".a.bin.part");
    let r = recover(s);
    assert_eq!((r.state, r.restart_required, r.message.as_str()), (State::Failed, false, "The download folder is not available. Reconnect the drive, then Resume."));
}

#[test]
fn cancelled_recovery_reports_nothing() {
    let (_d, t, all) = partial("cancel-recover");
    let stop = CancellationToken::new();
    stop.cancel();
    assert!(recover_until(t.clone(), &stop).is_none());
    assert_eq!(fs::read(&t.part_path).unwrap(), &all[..3000]);
    assert_eq!(recover(t).state, State::Paused);
}

#[test]
fn cancelled_publish_neither_journals_nor_moves() {
    let (_d, t, _) = finished("cancel-publish");
    let stop = CancellationToken::new();
    stop.cancel();
    let error = publish(&t, &stop, || panic!("must not journal")).unwrap_err();
    assert_eq!(error.failure, Failure::Cancelled);
    assert!(!t.destination.exists() && t.part_path.exists());
}
