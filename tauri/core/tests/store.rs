use serde_json::json;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::PathBuf;
use syphon_coordinator::*;
use uuid::Uuid;

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join("syphon-core-tests").join(format!("{name}-{}", Uuid::new_v4().simple()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn task(name: &str) -> Task {
    serde_json::from_value(json!({
        "Id": Uuid::new_v4(), "Url": format!("https://example.com/{name}"),
        "Destination": format!("C:/Fixture/{name}"), "PartPath": format!("C:/Fixture/.{name}.part")
    }))
    .unwrap()
}

#[test]
fn second_owner_is_refused_until_the_first_closes() {
    let dir = temp("owner");
    let first = Store::open(&dir).unwrap();
    assert!(matches!(Store::open(&dir), Err(StoreError::InUse)));
    drop(first);
    Store::open(&dir).unwrap();
}

#[test]
fn saved_received_equals_committed_and_speed_is_zero() {
    let dir = temp("snapshot");
    let mut t = task("a");
    (t.received, t.committed, t.bytes_per_second) = (500, 300, 9.0);
    let store = Store::open(&dir).unwrap();
    store.save(&t).unwrap();
    let saved = &store.load().unwrap()[0];
    assert_eq!((saved.received, saved.committed, saved.bytes_per_second), (300, 300, 0.0));
}

#[test]
fn load_keeps_insertion_order_after_updates_and_removals() {
    let dir = temp("order");
    let (mut a, b, c) = (task("a"), task("b"), task("c"));
    {
        let store = Store::open(&dir).unwrap();
        for t in [&a, &b, &c] {
            store.save(t).unwrap();
        }
        a.message = "changed".into();
        store.save(&a).unwrap();
        store.remove(b.id).unwrap();
        // save_many only updates rows that exist, as in C#.
        store.save_many(&[a.clone(), task("never-saved")]).unwrap();
    }
    let store = Store::open(&dir).unwrap();
    let loaded = store.load().unwrap();
    assert_eq!(loaded.iter().map(|t| t.id).collect::<Vec<_>>(), [a.id, c.id]);
    assert_eq!(loaded[0].message, "changed");
    store.remove_many(&[a.id, c.id]).unwrap();
    assert!(store.load().unwrap().is_empty());
}

#[test]
fn browser_receipt_keeps_its_first_task_and_matches_the_csharp_hash() {
    let dir = temp("receipt");
    let request = Uuid::new_v4();
    let mut first = task("video");
    first.browser_request_id = Some(request);
    first.media_format = Some("mp4".into());
    first.extra.insert("AudioStream".into(), json!(1));
    first.extra.insert("QualityHeight".into(), json!(720));
    let mut second = task("other");
    second.browser_request_id = Some(request);
    let store = Store::open(&dir).unwrap();
    store.save(&first).unwrap();
    store.save(&second).unwrap();
    let expected = hex::encode(Sha256::digest("https://example.com/video\nmedia:mp4::1\nheight:720".as_bytes()));
    assert_eq!(store.find_browser_request(request).unwrap(), Some((first.id, expected)));
    assert_eq!(store.find_browser_request(Uuid::new_v4()).unwrap(), None);
}

#[test]
fn newer_schema_is_refused_and_untouched() {
    let dir = temp("newer");
    let db = dir.join("tasks.db");
    rusqlite::Connection::open(&db).unwrap().execute_batch("CREATE TABLE x(y); PRAGMA user_version=10;").unwrap();
    let before = fs::read(&db).unwrap();
    let error = Store::open(&dir).err().unwrap();
    assert!(matches!(error, StoreError::Newer));
    assert_eq!(error.to_string(), "This download database needs a newer Syphon version.");
    assert_eq!(fs::read(&db).unwrap(), before);
}

#[test]
fn damaged_database_is_left_in_place() {
    let dir = temp("damaged");
    let db = dir.join("tasks.db");
    let garbage = vec![0x5au8; 4096];
    fs::write(&db, &garbage).unwrap();
    assert!(matches!(Store::open(&dir), Err(StoreError::Damaged)));
    assert_eq!(fs::read(&db).unwrap(), garbage);
}
