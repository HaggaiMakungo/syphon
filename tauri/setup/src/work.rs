//! Installing, updating and removing, with the stock installer doing the copying.

use crate::payload::{wrong_file, Manifest, Payload};
use crate::places::{present, remains, same, OLDER_MARK};
use crate::process::{self, Running};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

/// The copy being replaced waits here until the new one is known to be good.
const ASIDE: &str = ".syphon-previous";

pub enum Failed {
    /// Nothing was started; the person can correct it and go on.
    Refused(String),
    Cancelled,
    /// It was started and undone.
    Stopped(String),
}

fn refused<T>(why: &str) -> Result<T, Failed> {
    Err(Failed::Refused(why.into()))
}

/// Checks a folder and returns it tidied up. `data` is where downloads and settings are kept, which the install shares.
pub fn check_root(text: &str, data: &Path) -> Result<PathBuf, String> {
    let text = text.trim().trim_end_matches(['\\', '/']).replace('/', "\\");
    let path = PathBuf::from(&text);
    if !path.is_absolute() || text.starts_with(r"\\") || text.contains(['"', '<', '>', '|', '?', '*']) || path.components().any(|c| c == std::path::Component::ParentDir) {
        return Err("Choose a full path on a local drive.".into());
    }
    if text.len() < 8 || path.parent().is_none() {
        return Err("Choose a dedicated application folder.".into());
    }
    for part in path.ancestors().filter(|p| p.exists()) {
        use std::os::windows::fs::MetadataExt;
        if fs::symlink_metadata(part).is_ok_and(|m| m.file_attributes() & 0x400 != 0) {
            return Err("Choose a folder without symbolic links or directory junctions.".into());
        }
    }
    if path.join(OLDER_MARK).exists() {
        return Err("An older version of Syphon is installed in this folder. Choose another folder, or uninstall it first.".into());
    }
    if !same(&path, data) && !remains(&path) && !path.join(ASIDE).exists() && fs::read_dir(&path).is_ok_and(|mut d| d.next().is_some()) {
        return Err("Choose an empty folder or an existing Syphon installation.".into());
    }
    Ok(path)
}

pub struct Order<'a> {
    pub root: &'a Path,
    pub all: bool,
    pub desktop: bool,
    pub temp: &'a Path,
    pub cancel: &'a AtomicBool,
}

fn move_all(tops: &[String], from: &Path, to: &Path) -> Result<(), String> {
    let mut moved = Vec::new();
    for top in tops.iter().filter(|t| from.join(t).exists()) {
        if fs::rename(from.join(top), to.join(top)).is_err() {
            for back in moved {
                let _ = fs::rename(to.join(back), from.join(back));
            }
            return Err(format!("Setup could not replace {top}. Close any program using the Syphon folder, then try again."));
        }
        moved.push(top);
    }
    Ok(())
}

fn remove_dir_retry(dir: &Path, attempts: usize) -> io::Result<()> {
    for attempt in 0..attempts {
        if !dir.exists() {
            return Ok(());
        }
        match fs::remove_dir_all(dir) {
            Ok(()) => return Ok(()),
            Err(e) if attempt + 1 == attempts => return Err(e),
            Err(_) => std::thread::sleep(std::time::Duration::from_millis(250)),
        }
    }
    Ok(())
}

fn remove_all(tops: &[String], root: &Path) {
    for top in tops {
        let path = root.join(top);
        let _ = if path.is_dir() { fs::remove_dir_all(&path) } else { fs::remove_file(&path) };
    }
}

/// Takes away what was put down and returns the copy that was there before.
fn undo(tops: &[String], root: &Path, existed: bool) {
    remove_all(tops, root);
    let aside = root.join(ASIDE);
    if aside.is_dir() {
        let _ = move_all(tops, &aside, root);
        let _ = fs::remove_dir(&aside);
    }
    if !existed {
        let _ = fs::remove_dir(root);
    }
}

/// How far along the copying is: by what is in the folder, or for a copy replaced in place by what was written.
fn fraction(root: &Path, manifest: &Manifest, replaced_in_place: bool, running: &Running) -> f64 {
    let done = if replaced_in_place {
        running.written().unwrap_or(0)
    } else {
        manifest.files.iter().filter_map(|f| fs::metadata(root.join(&f.path)).ok()).map(|m| m.len()).sum()
    };
    (done as f64 / manifest.size().max(1) as f64).min(1.0)
}

pub fn install(payload: &Payload, order: &Order, progress: &dyn Fn(f64, &str)) -> Result<(), Failed> {
    let (root, manifest) = (order.root, &payload.manifest);
    let needed = manifest.size() + 100 * 1024 * 1024;
    if process::free(root).is_some_and(|free| free < needed) {
        return refused(&format!("Setup needs at least {} MB free on this drive.", needed / 1_048_576));
    }
    progress(0.0, "Verifying the installer and available space…");
    let installer = order.temp.join(format!("Syphon-{}.exe", uuid::Uuid::new_v4().simple()));
    let held = payload.extract(&installer).map_err(|e| Failed::Refused(e.to_string()))?;
    let result = copy(&installer, payload, order, progress);
    drop(held);
    let _ = fs::remove_file(&installer);
    result
}

fn copy(installer: &Path, payload: &Payload, order: &Order, progress: &dyn Fn(f64, &str)) -> Result<(), Failed> {
    let (root, manifest) = (order.root, &payload.manifest);
    let (tops, existed) = (manifest.tops(), root.exists());
    let aside = root.join(ASIDE);
    if !order.all {
        let blocked = |_: io::Error| Failed::Refused("Setup can't write to this folder. Choose another folder, or turn on Install Syphon for all users.".into());
        fs::create_dir_all(root).map_err(blocked)?;
        // Left by a setup that was cut off.
        if aside.is_dir() {
            if present(root) {
                remove_dir_retry(&aside, 4).map_err(|_| Failed::Refused("Close any program using the Syphon folder, then try again.".into()))?;
            } else {
                undo(&tops, root, true);
                // What could not be put back is the only copy left, so it stays until it can be.
                if tops.iter().any(|top| aside.join(top).exists()) {
                    return refused("Close any program using the Syphon folder, then try again.");
                }
                if aside.is_dir() {
                    remove_dir_retry(&aside, 4).map_err(|_| Failed::Refused("Close any program using the Syphon folder, then try again.".into()))?;
                }
            }
        }
        fs::create_dir(&aside).map_err(blocked)?;
        if let Err(why) = move_all(&tops, root, &aside) {
            let _ = fs::remove_dir(&aside);
            return Err(Failed::Refused(why));
        }
    }
    let in_place = order.all && present(root);
    let args = format!(
        "/S {}{} /SKIPBROWSER /D={}",
        if order.all { "/AllUsers" } else { "/CurrentUser" },
        if order.desktop { "" } else { " /NS" },
        root.display()
    );
    let started = if order.all { process::shell(installer, &args, true, true) } else { process::start(installer, &args, Some(order.temp)) };
    let running = match started {
        Ok(running) => running,
        Err(why) => {
            if !order.all {
                undo(&tops, root, existed);
            }
            return Err(Failed::Refused(why.to_string()));
        }
    };
    let begun = Instant::now();
    let code = loop {
        if let Some(code) = running.wait(120) {
            break code;
        }
        // The uninstaller is written once every file is down; from then on it is quicker to finish.
        if order.cancel.load(Ordering::SeqCst) && !order.all && !root.join("uninstall.exe").exists() {
            running.stop();
            undo(&tops, root, existed);
            return Err(Failed::Cancelled);
        }
        let done = fraction(root, manifest, in_place, &running);
        let percent = 2.0 + done * 93.0;
        progress(percent, if done < 1.0 { "Installing Syphon and its tools…" } else { "Creating shortcuts…" });
        if begun.elapsed().as_secs() > 900 && !order.all {
            running.stop();
        }
    };
    progress(96.0, "Checking the installed files…");
    let problem = if code != 0 {
        Some(if process::syphon_running() {
            "Syphon was started while Setup was running. Close it, then try again.".to_string()
        } else {
            format!("The installer stopped with code {code}.")
        })
    } else if !root.join("uninstall.exe").is_file() {
        Some("The uninstaller is missing.".into())
    } else {
        wrong_file(root, manifest).map(|file| format!("{file} was not installed correctly."))
    };
    if let Some(problem) = problem {
        if !order.all {
            undo(&tops, root, existed);
        }
        return Err(Failed::Stopped(problem));
    }
    let _ = remove_dir_retry(&aside, 16);
    progress(100.0, "Syphon is installed.");
    Ok(())
}

/// Removes a copy with its own uninstaller, run from outside the folder so that nothing is left in use.
pub fn uninstall(root: &Path, all: bool, temp: &Path, cache: Option<&Path>) -> Result<(), String> {
    if !root.join("uninstall.exe").is_file() {
        return Err("The uninstaller is missing. Repair Syphon first, then uninstall it.".into());
    }
    let aside = root.join(ASIDE);
    if aside.exists() {
        remove_dir_retry(&aside, 16)
            .map_err(|e| format!("Syphon could not be removed completely ({e}). Close any program using the Syphon folder, then retry."))?;
    }
    let copy = temp.join(format!("Syphon-uninstall-{}.exe", uuid::Uuid::new_v4().simple()));
    fs::copy(root.join("uninstall.exe"), &copy).map_err(|e| format!("Setup could not start the uninstaller: {e}"))?;
    let args = format!("/S {} _?={}", if all { "/AllUsers" } else { "/CurrentUser" }, root.display());
    let running = if all { process::shell(&copy, &args, true, true) } else { process::start(&copy, &args, Some(temp)) };
    let code = running.map_err(|e| e.to_string())?.finish();
    let _ = fs::remove_file(&copy);
    if code != 0 || root.join("syphon.exe").exists() {
        return Err(format!("Syphon could not be removed completely (code {code}). Close any program using the Syphon folder, then retry."));
    }
    let _ = fs::remove_dir(root);
    if let Some(cache) = cache {
        let _ = fs::remove_dir_all(cache);
    }
    Ok(())
}
