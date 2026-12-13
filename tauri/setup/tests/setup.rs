//! Installing, going back, removing and cleaning up, against folders and registry files of their own.
#![cfg(windows)]

use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};
use syphon_setup::payload::{attach, wrong_file, Item, Manifest, Payload};
use syphon_setup::places::Places;
use syphon_setup::work::{check_root, install, uninstall, Failed, Order};

const ENTRY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Syphon";
const CHROME: &str = r"Software\Google\Chrome\NativeMessagingHosts\com.syphon.downloads";

struct Room {
    dir: PathBuf,
    _turn: MutexGuard<'static, ()>,
}

impl Drop for Room {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A folder of its own; one test at a time, as they share the stand-in's setting.
fn room(mode: &str) -> Room {
    static TURN: Mutex<()> = Mutex::new(());
    let turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    std::env::set_var("SYPHON_STAND_IN", mode);
    let dir = std::env::temp_dir().join(format!("syphon-setup-test-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(dir.join("temp")).unwrap();
    Room { dir, _turn: turn }
}

fn stand_in() -> PathBuf {
    let deps = std::env::current_exe().unwrap();
    deps.parent().unwrap().parent().unwrap().join("examples").join("stand_in.exe")
}

fn sum(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn manifest(installer: &[u8]) -> Manifest {
    let file = |path: &str, fill: u8, size: usize| Item { path: path.into(), size: size as u64, sha256: sum(&vec![fill; size]) };
    Manifest {
        version: "9.9.9".into(),
        sha256: sum(installer),
        files: vec![file("tools/one.bin", 1, 3_000_000), file("host/two.bin", 2, 1_000_000), file("extensions/manifest.json", 3, 20), file("syphon.exe", 4, 2_000_000)],
    }
}

/// A setup program carrying the stand-in.
fn package(room: &Room) -> Payload {
    let installer = std::fs::read(stand_in()).unwrap();
    let program = room.dir.join("Setup.exe");
    attach(&stand_in(), &manifest(&installer), &installer, &program).unwrap();
    Payload::open(&program).unwrap().unwrap()
}

/// An earlier copy, with a file this version no longer has.
fn earlier(root: &Path) {
    for (file, text) in [("syphon.exe", "old app"), ("uninstall.exe", "old uninstaller"), ("tools/one.bin", "old tool"), ("tools/dropped.bin", "dropped"), ("settings.json", "mine")] {
        std::fs::create_dir_all(root.join(file).parent().unwrap()).unwrap();
        std::fs::write(root.join(file), text).unwrap();
    }
}

fn read(path: PathBuf) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

fn go(room: &Room, root: &Path, cancel: &AtomicBool, seen: &dyn Fn(f64)) -> Result<(), Failed> {
    let temp = room.dir.join("temp");
    install(&package(room), &Order { root, all: false, desktop: false, temp: &temp, cancel }, &|percent, _| seen(percent))
}

#[test]
fn a_program_without_a_payload_only_removes() {
    let room = room("");
    assert!(Payload::open(&stand_in()).unwrap().is_none());
    let payload = package(&room);
    assert_eq!(payload.manifest.version, "9.9.9");
    let out = room.dir.join("out.exe");
    drop(payload.extract(&out).unwrap());
    assert_eq!(std::fs::read(&out).unwrap(), std::fs::read(stand_in()).unwrap());
}

#[test]
fn a_signature_added_after_the_payload_does_not_hide_it() {
    let room = room("");
    package(&room);
    let program = room.dir.join("Setup.exe");
    let mut bytes = std::fs::read(&program).unwrap();
    bytes.extend_from_slice(&[7; 9000]);
    std::fs::write(&program, bytes).unwrap();
    drop(Payload::open(&program).unwrap().unwrap().extract(&room.dir.join("out.exe")).unwrap());
}

#[test]
fn a_damaged_package_is_refused() {
    let room = room("");
    package(&room);
    let program = room.dir.join("Setup.exe");
    let mut bytes = std::fs::read(&program).unwrap();
    let at = bytes.len() - 5000;
    bytes[at] ^= 1;
    std::fs::write(&program, bytes).unwrap();
    assert!(Payload::open(&program).unwrap().unwrap().extract(&room.dir.join("out.exe")).is_err());
}

#[test]
fn a_first_install_puts_every_file_in_place_and_reports_progress() {
    let room = room("slow");
    let root = room.dir.join("My Apps").join("Syphon");
    let seen = Mutex::new(Vec::new());
    assert!(go(&room, &root, &AtomicBool::new(false), &|p| seen.lock().unwrap().push(p)).is_ok());
    assert_eq!(wrong_file(&root, &manifest(b"")), None);
    let seen = seen.into_inner().unwrap();
    assert!(seen.windows(2).all(|w| w[0] <= w[1]) && seen.iter().any(|p| (10.0..80.0).contains(p)) && seen.last() == Some(&100.0), "{seen:?}");
    assert!(std::fs::read_dir(room.dir.join("temp")).unwrap().next().is_none());
}

#[test]
fn an_update_replaces_the_program_and_leaves_everything_else() {
    let room = room("");
    let root = room.dir.join("Syphon");
    earlier(&root);
    assert!(go(&room, &root, &AtomicBool::new(false), &|_| {}).is_ok());
    assert_eq!(wrong_file(&root, &manifest(b"")), None);
    assert!(!root.join("tools/dropped.bin").exists() && !root.join(".syphon-previous").exists());
    assert_eq!(read(root.join("settings.json")), "mine");
}

#[test]
fn a_failed_or_damaged_update_brings_the_earlier_copy_back() {
    for mode in ["fail", "corrupt"] {
        let room = room(mode);
        let root = room.dir.join("Syphon");
        earlier(&root);
        assert!(matches!(go(&room, &root, &AtomicBool::new(false), &|_| {}), Err(Failed::Stopped(_))));
        for (file, text) in [("syphon.exe", "old app"), ("uninstall.exe", "old uninstaller"), ("tools/one.bin", "old tool"), ("tools/dropped.bin", "dropped"), ("settings.json", "mine")] {
            assert_eq!(read(root.join(file)), text, "{mode}: {file}");
        }
        assert!(!root.join("host").exists() && !root.join(".syphon-previous").exists());
    }
}

#[test]
fn cancelling_takes_a_first_install_away_again() {
    let room = room("slow");
    let root = room.dir.join("Syphon");
    let cancel = AtomicBool::new(false);
    let result = go(&room, &root, &cancel, &|p| if p > 10.0 { cancel.store(true, Ordering::SeqCst) });
    assert!(matches!(result, Err(Failed::Cancelled)));
    assert!(!root.exists());
}

#[test]
fn an_update_that_was_cut_off_is_put_right_by_the_next() {
    let room = room("fail");
    let root = room.dir.join("Syphon");
    earlier(&root);
    std::fs::create_dir(root.join(".syphon-previous")).unwrap();
    for name in ["syphon.exe", "uninstall.exe", "tools"] {
        std::fs::rename(root.join(name), root.join(".syphon-previous").join(name)).unwrap();
    }
    std::fs::write(root.join("syphon.exe"), "half").unwrap();
    assert!(go(&room, &root, &AtomicBool::new(false), &|_| {}).is_err());
    assert_eq!((read(root.join("syphon.exe")), read(root.join("tools/one.bin"))), ("old app".into(), "old tool".into()));
}

#[test]
fn a_cut_off_update_never_deletes_the_only_copy_left() {
    use std::os::windows::fs::OpenOptionsExt;
    let room = room("");
    let root = room.dir.join("Syphon");
    earlier(&root);
    let aside = root.join(".syphon-previous");
    std::fs::create_dir(&aside).unwrap();
    for name in ["syphon.exe", "uninstall.exe", "tools"] {
        std::fs::rename(root.join(name), aside.join(name)).unwrap();
    }
    let held = std::fs::OpenOptions::new().read(true).share_mode(1).open(aside.join("tools/one.bin")).unwrap();
    assert!(matches!(go(&room, &root, &AtomicBool::new(false), &|_| {}), Err(Failed::Refused(why)) if why == "Close any program using the Syphon folder, then try again."));
    drop(held);
    let kept = |file: &str| root.join(file).exists() || aside.join(file).exists();
    assert!(["syphon.exe", "uninstall.exe", "tools/one.bin", "tools/dropped.bin"].into_iter().all(kept));
}

#[test]
fn locked_previous_copy_reports_program_in_use_instead_of_write_permission() {
    use std::os::windows::fs::OpenOptionsExt;
    let room = room("");
    let root = room.dir.join("Syphon");
    earlier(&root);
    let aside = root.join(".syphon-previous");
    std::fs::create_dir_all(&aside).unwrap();
    let held = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .share_mode(0)
        .open(aside.join("in-use.lock"))
        .unwrap();
    let err = match go(&room, &root, &AtomicBool::new(false), &|_| {}) {
        Err(Failed::Refused(why)) => why,
        other => panic!("expected Refused, got {}", match other { Ok(()) => "Ok", Err(Failed::Cancelled) => "Cancelled", Err(Failed::Stopped(_)) => "Stopped", Err(Failed::Refused(_)) => unreachable!() }),
    };
    drop(held);
    assert_eq!(err, "Close any program using the Syphon folder, then try again.");
}

#[test]
fn removing_takes_the_program_and_leaves_what_is_not_its_own() {
    let room = room("");
    let root = room.dir.join("Syphon");
    assert!(go(&room, &root, &AtomicBool::new(false), &|_| {}).is_ok());
    std::fs::write(root.join("settings.json"), "mine").unwrap();
    std::fs::create_dir_all(root.join(".syphon-previous")).unwrap();
    std::fs::write(root.join(".syphon-previous").join("stale.bin"), "leftover").unwrap();
    let cache = room.dir.join("local").join("app.syphon.desktop");
    std::fs::create_dir_all(cache.join("EBWebView")).unwrap();
    std::fs::write(cache.join("EBWebView").join("cache.dat"), "wv2").unwrap();
    uninstall(&root, false, &room.dir.join("temp"), Some(&cache)).unwrap();
    assert!(!root.join("syphon.exe").exists() && !root.join("uninstall.exe").exists());
    assert!(!root.join(".syphon-previous").exists());
    assert!(!cache.exists());
    assert_eq!(read(root.join("settings.json")), "mine");
}

#[test]
fn only_a_folder_of_its_own_is_accepted() {
    let room = room("");
    let data = room.dir.join("data").join("Syphon");
    let check = |path: &Path| check_root(&path.to_string_lossy(), &data);
    let fill = |name: &str, file: &str| {
        let dir = room.dir.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(file), "{}").unwrap();
        dir
    };
    assert_eq!(check(&room.dir.join("new folder")), Ok(room.dir.join("new folder")));
    assert!(check(&fill("photos", "a.jpg")).is_err());
    assert!(check(&fill("older", ".syphon-install.json")).is_err());
    // The default folder already holds the downloads list and settings.
    fill("data\\Syphon", "settings.json");
    assert_eq!(check(&data), Ok(data.clone()));
    let copy = room.dir.join("installed");
    earlier(&copy);
    assert_eq!(check(&copy), Ok(copy.clone()));
    for text in ["", "Syphon", r"C:\", r"\\server\share\Syphon", r"C:\Apps\..\Windows", "C:\\Apps\" /x"] {
        assert!(check_root(text, &data).is_err(), "{text}");
    }
}

fn places(room: &Room) -> Places {
    let hive = |name: &str| winreg::RegKey::load_app_key(room.dir.join(name), false).unwrap();
    Places { user: hive("user.dat"), machine: hive("machine.dat"), local: room.dir.join("local"), programs: room.dir.join("programs") }
}

fn record(hive: &winreg::RegKey, key: &str, root: &Path, version: &str) {
    let (entry, _) = hive.create_subkey(key).unwrap();
    entry.set_value("InstallLocation", &format!("\"{}\"", root.display())).unwrap();
    entry.set_value("DisplayVersion", &version).unwrap();
}

#[test]
fn both_editions_are_found() {
    let room = room("");
    let places = places(&room);
    let (mine, old) = (room.dir.join("local").join("Syphon"), room.dir.join("programs").join("Syphon"));
    earlier(&mine);
    record(&places.user, ENTRY, &mine, "0.2.0");
    std::fs::create_dir_all(&old).unwrap();
    std::fs::write(old.join(".syphon-install.json"), r#"{"Product":"Syphon.Desktop","Version":"0.1.0-beta.27"}"#).unwrap();
    let found = places.installed();
    assert_eq!(found.iter().map(|c| (c.version.as_str(), c.older, c.machine)).collect::<Vec<_>>(), [("0.2.0", false, false), ("0.1.0-beta.27", true, true)]);
    assert!(places.broken().is_empty());
}

#[test]
fn a_copy_that_lost_files_can_still_be_repaired() {
    let room = room("");
    let places = places(&room);
    for lost in ["uninstall.exe", "syphon.exe"] {
        let root = room.dir.join(lost).join("Syphon");
        earlier(&root);
        std::fs::remove_file(root.join(lost)).unwrap();
        record(&places.user, ENTRY, &root, "0.2.0");
        assert_eq!(places.installed().len(), 1, "{lost}");
        assert_eq!(check_root(&root.to_string_lossy(), &room.dir.join("data")), Ok(root.clone()));
        assert!(go(&room, &root, &AtomicBool::new(false), &|_| {}).is_ok());
        assert_eq!(wrong_file(&root, &manifest(b"")), None);
    }
}

#[test]
fn only_records_of_missing_copies_are_cleaned() {
    let room = room("");
    let places = places(&room);
    let gone = room.dir.join("gone").join("Syphon");
    record(&places.user, ENTRY, &gone, "0.2.0");
    places.user.create_subkey(CHROME).unwrap().0.set_value("", &gone.join("host").join("com.syphon.downloads.json").as_os_str()).unwrap();
    // Another copy's connection, such as a development one, is not Setup's to remove.
    let other = room.dir.join("elsewhere").join("host.json");
    places.machine.create_subkey(CHROME).unwrap().0.set_value("", &other.as_os_str()).unwrap();
    assert_eq!(places.broken().len(), 2);
    assert_eq!(places.clean(false).unwrap(), 2);
    assert!(places.user.open_subkey(ENTRY).is_err() && places.user.open_subkey(CHROME).is_err());
    assert!(places.machine.open_subkey(CHROME).is_ok());
}

#[test]
fn a_drive_that_is_not_connected_is_not_a_broken_copy() {
    let room = room("");
    let places = places(&room);
    let Some(letter) = ('D'..='Z').rev().find(|l| !Path::new(&format!("{l}:\\")).exists()) else { return };
    record(&places.user, ENTRY, Path::new(&format!("{letter}:\\Apps\\Syphon")), "0.2.0");
    assert!(places.broken().is_empty());
}

#[test]
fn connecting_points_both_browsers_at_the_copy() {
    let room = room("");
    let places = places(&room);
    let root = room.dir.join("Syphon");
    assert!(places.connect(&root, false).is_err());
    std::fs::create_dir_all(root.join("host")).unwrap();
    std::fs::write(root.join("host/com.syphon.downloads.json"), "{}").unwrap();
    assert!(!places.connected(&root));
    places.connect(&root, false).unwrap();
    assert!(places.connected(&root));
}
