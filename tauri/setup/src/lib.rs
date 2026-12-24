//! Syphon Setup: the approved screens, with the stock installer doing the work behind them.
#![cfg(windows)]

pub mod payload;
pub mod places;
pub mod process;
pub mod work;

use payload::Payload;
use places::{Copy, Places};
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tauri::{Emitter, Manager};
use work::{Failed, Order};

const TEMP: &str = "Syphon-Setup-";

struct Setup {
    payload: Option<Payload>,
    /// The install folder this program was started from to remove, if that is why it was started.
    removing: Option<PathBuf>,
    temp: PathBuf,
    busy: AtomicBool,
    cancel: AtomicBool,
}

type Shared<'a> = tauri::State<'a, Arc<Setup>>;

/// The computer, or in a test build a folder standing in for it.
fn places() -> Places {
    #[cfg(debug_assertions)]
    if let Some(dir) = std::env::var_os("SYPHON_SETUP_TEST").map(PathBuf::from) {
        let hive = |name: &str| winreg::RegKey::load_app_key(dir.join(name), false).expect("test registry");
        return Places { user: hive("user.dat"), machine: hive("machine.dat"), local: dir.join("local"), programs: dir.join("programs") };
    }
    Places::real()
}

fn version_of(places: &Places, root: &Path) -> String {
    places.installed().into_iter().find(|c| places::same(&c.root, root)).map_or_else(|| env!("CARGO_PKG_VERSION").into(), |c| c.version)
}

fn shortcut(app: &tauri::AppHandle, machine: bool) -> bool {
    let desktop = if machine { std::env::var_os("PUBLIC").map(|p| PathBuf::from(p).join("Desktop")) } else { app.path().desktop_dir().ok() };
    desktop.is_some_and(|d| d.join("Syphon.lnk").exists())
}

/// Everything the first screen needs to decide which it is.
#[tauri::command]
fn begin(app: tauri::AppHandle, setup: Shared) -> Value {
    let places = places();
    let copies = places.installed();
    let removing = setup.removing.as_ref().map(|root| {
        let found = copies.iter().find(|c| places::same(&c.root, root)).cloned();
        found.unwrap_or_else(|| Copy { version: String::new(), root: root.clone(), machine: root.starts_with(&places.programs), older: false })
    });
    let version = match (&setup.payload, &removing) {
        (Some(payload), _) => payload.manifest.version.clone(),
        (None, Some(copy)) => version_of(&places, &copy.root),
        _ => env!("CARGO_PKG_VERSION").into(),
    };
    json!({
        "version": version,
        "package": setup.payload.is_some(),
        "removing": removing,
        "copies": copies.iter().map(|c| {
            let mut copy = json!(c);
            copy["desktop"] = json!(shortcut(&app, c.machine));
            copy
        }).collect::<Vec<_>>(),
        "broken": places.broken(),
        "folder": places.default_root(false),
        "folderAll": places.default_root(true),
        "need": setup.payload.as_ref().map(|p| p.manifest.size()),
    })
}

#[tauri::command]
fn space(folder: String) -> Option<u64> {
    process::free(Path::new(folder.trim()))
}

#[tauri::command]
async fn browse(folder: String, window: tauri::WebviewWindow) -> Option<String> {
    let start = Path::new(folder.trim()).ancestors().find(|p| p.is_dir()).map(Path::to_path_buf);
    let mut dialog = rfd::AsyncFileDialog::new().set_title("Choose the Syphon installation folder").set_parent(&window);
    if let Some(start) = start {
        dialog = dialog.set_directory(start);
    }
    let picked = dialog.pick_folder().await?.path().to_path_buf();
    // A folder with other things in it gets one of its own for Syphon.
    let shared = !places::remains(&picked) && std::fs::read_dir(&picked).is_ok_and(|mut d| d.next().is_some());
    Some(if shared { picked.join("Syphon") } else { picked }.to_string_lossy().into_owned())
}

#[derive(Deserialize)]
struct Wanted {
    folder: String,
    all: bool,
    desktop: bool,
}

fn not_running() -> Result<(), String> {
    #[cfg(debug_assertions)]
    if std::env::var_os("SYPHON_SETUP_TEST").is_some_and(|_| std::env::var_os("SYPHON_SETUP_TEST_RUNNING").is_none()) {
        return Ok(());
    }
    match process::syphon_running() {
        true => Err("Syphon is still running. Select Close Syphon, then retry. Your downloads and history will be preserved.".into()),
        false => Ok(()),
    }
}

/// Runs slow work off the window's thread.
async fn away<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(work).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn install(wanted: Wanted, app: tauri::AppHandle, setup: Shared<'_>) -> Result<Value, String> {
    let setup = setup.inner().clone();
    if setup.busy.swap(true, Ordering::SeqCst) {
        return Err("Setup is already working.".into());
    }
    setup.cancel.store(false, Ordering::SeqCst);
    let job = setup.clone();
    let result = away(move || {
        not_running()?;
        let payload = job.payload.as_ref().ok_or("This copy of Setup has nothing to install.")?;
        let places = places();
        let root = work::check_root(&wanted.folder, &places.default_root(false))?;
        let order = Order { root: &root, all: wanted.all, desktop: wanted.desktop, temp: &job.temp, cancel: &job.cancel };
        let tell = |percent: f64, text: &str| {
            let _ = app.emit("progress", json!({ "percent": percent, "text": text }));
        };
        Ok(match work::install(payload, &order, &tell) {
            Ok(()) => json!({ "end": "done", "root": root, "connected": places.connected(&root) }),
            Err(Failed::Cancelled) => json!({ "end": "cancelled" }),
            Err(Failed::Stopped(why)) => json!({ "end": "stopped", "why": why }),
            Err(Failed::Refused(why)) => return Err(why),
        })
    })
    .await;
    setup.busy.store(false, Ordering::SeqCst);
    result?
}

#[tauri::command]
fn cancel(setup: Shared) {
    setup.cancel.store(true, Ordering::SeqCst);
}

#[tauri::command]
async fn uninstall(folder: PathBuf, machine: bool, setup: Shared<'_>) -> Result<(), String> {
    let setup = setup.inner().clone();
    if setup.busy.swap(true, Ordering::SeqCst) {
        return Err("Setup is already working.".into());
    }
    let job = setup.clone();
    let result = away(move || not_running().and_then(|_| work::uninstall(&folder, machine, &job.temp, Some(&places().webview_cache())))).await;
    setup.busy.store(false, Ordering::SeqCst);
    result?
}

/// The C# app is removed by its own uninstaller, in its own window.
#[tauri::command]
fn uninstall_older(folder: PathBuf) -> Result<(), String> {
    if !places().installed().iter().any(|c| c.older && places::same(&c.root, &folder)) {
        return Err("Setup cannot verify this folder as an existing Syphon installation.".into());
    }
    process::shell(&folder.join("Uninstall.exe"), "--uninstall", false, false).map(drop).map_err(|e| e.to_string())
}

/// Does one change to the all-users half of the registry in a second, approved copy of this program.
fn approved(args: &str) -> Result<(), String> {
    let program = std::env::current_exe().map_err(|e| e.to_string())?;
    match process::shell(&program, args, true, true).map_err(|e| e.to_string())?.finish() {
        0 => Ok(()),
        _ => Err("Windows did not allow the change.".into()),
    }
}

#[tauri::command]
async fn connect(folder: PathBuf, machine: bool) -> Result<(), String> {
    away(move || {
        if !machine {
            return places().connect(&folder, false).map_err(|e| e.to_string());
        }
        approved(&format!("--connect-all \"{}\"", folder.display()))?;
        places().follow(&folder).map_err(|e| e.to_string())
    })
    .await?
}

#[tauri::command]
async fn clean() -> Result<usize, String> {
    away(|| {
        let found = places().broken();
        // First, because what is found there can depend on this user's records.
        if found.iter().any(|b| b.machine) {
            approved("--clean-all")?;
        }
        places().clean(false).map_err(|e| format!("Cleanup stopped: {e}"))?;
        Ok(found.len())
    })
    .await?
}

#[tauri::command]
async fn close_syphon() -> Result<(), String> {
    away(process::close_syphon).await?
}

#[tauri::command]
fn open_syphon(folder: PathBuf) -> Result<(), String> {
    process::shell(&folder.join("syphon.exe"), "--open", false, false).map(drop).map_err(|e| e.to_string())
}

#[tauri::command]
fn open_extension(folder: PathBuf) -> Result<(), String> {
    let folder = folder.join("extensions");
    if !folder.is_dir() {
        return Err("The extension folder is missing.".into());
    }
    std::process::Command::new("explorer.exe").arg(folder).spawn().map(drop).map_err(|e| e.to_string())
}

/// The extension's page in the Edge Add-ons store, opened in Edge whatever the usual browser is.
const EDGE_STORE: &str = "microsoft-edge:https://microsoftedge.microsoft.com/addons/detail/syphon-this/nfehkbmdcmpjcjmmbdcebbkjbaegflgm";

#[tauri::command]
fn open_store() -> Result<(), String> {
    std::process::Command::new("rundll32.exe").args(["url.dll,FileProtocolHandler", EDGE_STORE]).spawn().map(drop).map_err(|e| e.to_string())
}

#[tauri::command]
fn leave(window: tauri::WebviewWindow) {
    // Closing the window, rather than only ending, lets go of the page's files so they can be deleted.
    let _ = window.destroy();
}

/// Folders left by earlier runs. One still in use stays.
fn sweep() {
    for entry in std::fs::read_dir(std::env::temp_dir()).into_iter().flatten().flatten() {
        if entry.file_name().to_string_lossy().starts_with(TEMP) && entry.metadata().is_ok_and(|m| m.modified().is_ok_and(|t| t.elapsed().is_ok_and(|e| e.as_secs() > 3600))) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

fn quoted_after(flag: &str) -> Option<PathBuf> {
    std::env::args_os().skip_while(|a| a != flag).nth(1).map(PathBuf::from)
}

pub fn run() {
    let flag = |name: &str| std::env::args().any(|a| a.eq_ignore_ascii_case(name));
    // The approved copy's two jobs.
    if let Some(root) = quoted_after("--connect-all") {
        std::process::exit(i32::from(places().connect(&root, true).is_err()));
    }
    if flag("--clean-all") {
        std::process::exit(i32::from(places().clean(true).is_err()));
    }

    let program = std::env::current_exe().expect("own path");
    let payload = match Payload::open(&program) {
        Ok(payload) => payload,
        Err(why) => {
            rfd::MessageDialog::new().set_title("Syphon Setup").set_description(why.to_string()).set_level(rfd::MessageLevel::Error).show();
            std::process::exit(1);
        }
    };
    let temp = std::env::temp_dir().join(format!("{TEMP}{}", uuid::Uuid::new_v4().simple()));
    sweep();
    let _ = std::fs::create_dir_all(&temp);

    // Asked to be silent, or with nothing to draw the screens with: the stock installer does it all.
    if let Some(payload) = payload.as_ref().filter(|_| flag("/S") || tauri::webview_version().is_err()) {
        // Syphon started this update and is quitting: the installer would refuse to replace it while it runs.
        if flag("/S") && flag("/UPDATE") && process::wait_for_syphon(30).is_err() {
            let _ = std::fs::remove_dir_all(&temp);
            std::process::exit(3);
        }
        let installer = temp.join("Syphon-installer.exe");
        let code = payload.extract(&installer).map_err(|e| e.to_string()).and_then(|held| {
            let args = if flag("/S") { silent_args(&raw_args(), &places()) } else { raw_args() };
            let all = args.split_whitespace().any(|a| a.eq_ignore_ascii_case("/AllUsers"));
            let running = if all { process::shell(&installer, &args, true, false) } else { process::start(&installer, &args, None) };
            let code = running.map_err(|e| e.to_string())?.finish();
            drop(held);
            Ok(code)
        });
        let _ = std::fs::remove_dir_all(&temp);
        std::process::exit(code.unwrap_or(2) as i32);
    }

    // The copy in the install folder cannot delete itself, so it carries on from a temporary one.
    let removing = quoted_after("--remove").or_else(|| {
        let root = program.parent()?.parent()?;
        (payload.is_none() && places::present(root)).then(|| root.to_path_buf())
    });
    if let (Some(root), None) = (&removing, quoted_after("--remove")) {
        let copy = temp.join("Syphon Setup.exe");
        if std::fs::copy(&program, &copy).is_ok() && std::process::Command::new(&copy).arg("--remove").arg(root).current_dir(&temp).spawn().is_ok() {
            return;
        }
    }

    let left = temp.clone();
    let setup = Arc::new(Setup { payload, removing, temp: temp.clone(), busy: AtomicBool::new(false), cancel: AtomicBool::new(false) });
    let state = setup.clone();
    let code = tauri::Builder::default()
        .manage(setup)
        .invoke_handler(tauri::generate_handler![begin, space, browse, install, cancel, uninstall, uninstall_older, connect, clean, close_syphon, open_syphon, open_extension, open_store, leave])
        .setup(move |app| {
            let config = app.config().app.windows[0].clone();
            tauri::WebviewWindowBuilder::from_config(app.handle(), &config)?.data_directory(temp.join("view")).build()?;
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while running Syphon Setup")
        .run_return(move |_, event| {
            // Closing half way would leave a copy that is neither old nor new.
            if let tauri::RunEvent::WindowEvent { event: tauri::WindowEvent::CloseRequested { api, .. }, .. } = &event {
                if state.busy.load(Ordering::SeqCst) {
                    api.prevent_close();
                }
            }
        });
    // The page's own processes hold their files for a moment after the window has gone.
    for _ in 0..40 {
        if std::fs::remove_dir_all(&left).is_ok() || !left.exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(125));
    }
    std::process::exit(code);
}

/// The command line after the program's own name, untouched: `/D=` takes the rest of the line, spaces and all.
fn raw_args() -> String {
    use std::os::windows::ffi::OsStringExt;
    let line = unsafe {
        let start = windows_sys::Win32::System::Environment::GetCommandLineW();
        let len = (0..).take_while(|i| *start.add(*i) != 0).count();
        std::ffi::OsString::from_wide(std::slice::from_raw_parts(start, len)).to_string_lossy().into_owned()
    };
    after_program(&line).to_string()
}

fn after_program(line: &str) -> &str {
    match line.strip_prefix('"') {
        Some(rest) => rest.split_once('"').map_or("", |(_, args)| args),
        None => line.split_once(' ').map_or("", |(_, args)| args),
    }
    .trim_start()
}

/// Normalizes `/S` arguments so silent installs match the UI defaults without altering browser connections.
pub fn silent_args(raw: &str, places: &Places) -> String {
    let (before_d, dir_arg) = match raw
        .char_indices()
        .find(|(i, _)| (*i == 0 || raw[..*i].ends_with(char::is_whitespace)) && raw[*i..].get(..3).is_some_and(|p| p.eq_ignore_ascii_case("/D=")))
    {
        Some((i, _)) => (&raw[..i], Some(raw[i + 3..].trim().trim_matches('"').to_string())),
        None => (raw, None),
    };

    let mut tokens: Vec<String> = before_d.split_whitespace().map(str::to_string).collect();
    let has = |list: &[String], flag: &str| list.iter().any(|t| t.eq_ignore_ascii_case(flag));
    let all = has(&tokens, "/AllUsers");
    if !all && !has(&tokens, "/CurrentUser") {
        tokens.push("/CurrentUser".into());
    }
    if !has(&tokens, "/SKIPBROWSER") {
        tokens.push("/SKIPBROWSER".into());
    }

    if let Some(dir) = dir_arg.filter(|d| !d.is_empty()) {
        tokens.push(format!("/D={dir}"));
    } else if !places.installed().iter().any(|c| !c.older && c.machine == all) {
        tokens.push(format!("/D={}", places.default_root(all).display()));
    }
    tokens.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rest_of_the_command_line_is_passed_on_untouched() {
        assert_eq!(after_program(r#""C:\a b\Setup.exe" /S /D=C:\My Apps\Syphon"#), r"/S /D=C:\My Apps\Syphon");
        assert_eq!(after_program(r"Setup.exe /S"), "/S");
        assert_eq!(after_program("Setup.exe"), "");
    }

    #[test]
    fn silent_args_match_ui_defaults_and_keep_d_last_unquoted() {
        let dir = std::env::temp_dir().join(format!("syphon-silent-args-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let hive = |name: &str| winreg::RegKey::load_app_key(dir.join(name), false).unwrap();
        let places = Places { user: hive("user.dat"), machine: hive("machine.dat"), local: dir.join("local"), programs: dir.join("programs") };

        assert_eq!(
            silent_args("/S", &places),
            format!("/S /CurrentUser /SKIPBROWSER /D={}", places.default_root(false).display())
        );
        assert_eq!(
            silent_args("/S /AllUsers", &places),
            format!("/S /AllUsers /SKIPBROWSER /D={}", places.default_root(true).display())
        );
        assert_eq!(
            silent_args(r#"/S /D="C:\My Apps\Syphon""#, &places),
            r"/S /CurrentUser /SKIPBROWSER /D=C:\My Apps\Syphon"
        );
        assert_eq!(
            silent_args("/S /AllUsers /SKIPBROWSER /D=C:\\My Apps\\Syphon", &places),
            "/S /AllUsers /SKIPBROWSER /D=C:\\My Apps\\Syphon"
        );

        // With an existing CurrentUser copy installed, `/S` without `/D=` lets NSIS update that copy.
        let existing = dir.join("custom");
        std::fs::create_dir_all(&existing).unwrap();
        std::fs::write(existing.join("syphon.exe"), "x").unwrap();
        let (entry, _) = places.user.create_subkey(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Syphon").unwrap();
        entry.set_value("InstallLocation", &format!("\"{}\"", existing.display())).unwrap();
        assert_eq!(silent_args("/S", &places), "/S /CurrentUser /SKIPBROWSER");

        drop(places);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
