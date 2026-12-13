mod bridge;
mod completion;
#[cfg(windows)]
mod drag;
mod float;
mod migrate;
mod renew;
mod settings;
mod sheets;
#[cfg(windows)]
mod system;

use bridge::{Engine, Offers};
use std::sync::Arc;
use std::time::Duration;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Emitter, Manager};

/// One message from the page; the reply goes back as an `engine` event.
#[tauri::command]
async fn engine_send(line: String, app: tauri::AppHandle) -> Result<(), String> {
    let engine = app.try_state::<Arc<Engine>>().ok_or("The download engine is not running.")?.inner().clone();
    app.emit("engine", engine.handle(&line).await).map_err(|e| e.to_string())
}

/// The same, answered to the caller only: the floating window asks this way, so its replies stay out of the main page.
#[tauri::command]
async fn engine_call(line: String, app: tauri::AppHandle) -> Result<String, String> {
    let engine = app.try_state::<Arc<Engine>>().ok_or("The download engine is not running.")?.inner().clone();
    Ok(engine.handle(&line).await)
}

/// Windows on their way out: still visible while they fade, but to everything else already closed.
static LEAVING: std::sync::Mutex<Vec<(String, u64)>> = std::sync::Mutex::new(Vec::new());
static LEFT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn leaving() -> std::sync::MutexGuard<'static, Vec<(String, u64)>> {
    LEAVING.lock().unwrap_or_else(|e| e.into_inner())
}

fn is_up(window: &tauri::WebviewWindow) -> bool {
    window.is_visible().unwrap_or(false) && !leaving().iter().any(|(label, _)| label == window.label())
}

/// Shows one of the small windows; its page fades in (motion.js).
fn bring_up(window: &tauri::WebviewWindow) -> tauri::Result<()> {
    leaving().retain(|(label, _)| label != window.label());
    window.show()?;
    window.emit("motion", serde_json::json!({ "label": window.label(), "leave": false }))
}

/// Lets the page fade out, then hides the window, unless it was brought up again meanwhile.
fn put_away(window: &tauri::WebviewWindow) -> tauri::Result<()> {
    if !is_up(window) {
        return Ok(());
    }
    let this = LEFT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    leaving().push((window.label().into(), this));
    window.emit("motion", serde_json::json!({ "label": window.label(), "leave": true }))?;
    let window = window.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(220));
        // On the window's own thread, as bring_up is, so the two cannot cross.
        let _ = window.clone().run_on_main_thread(move || {
            let mut leaving = leaving();
            let before = leaving.len();
            leaving.retain(|(_, n)| *n != this);
            let still = leaving.len() != before;
            drop(leaving);
            if still {
                let _ = window.hide();
            }
        });
    });
    Ok(())
}

/// The floating window's size, and the height of its collapsed strip.
const FLOAT: (f64, f64, f64) = (470.0, 300.0, 120.0);

/// Shows the floating window, or puts it away.
#[tauri::command]
fn float_toggle(app: tauri::AppHandle) -> tauri::Result<()> {
    match app.get_webview_window("float") {
        Some(float) if is_up(&float) => put_away(&float),
        _ => show_float(&app),
    }
}

/// Puts the floating window in the main window's lower right corner and brings it forward.
fn show_float(app: &tauri::AppHandle) -> tauri::Result<()> {
    let (Some(main), Some(float)) = (app.get_webview_window("main"), app.get_webview_window("float")) else { return Ok(()) };
    if is_up(&float) {
        bring_up(&float)?;
        return float.set_focus();
    }
    // A minimised or hidden window has no place on screen to measure from.
    if main.is_minimized()? || !main.is_visible()? {
        place_float(&float)?;
        bring_up(&float)?;
        return float.set_focus();
    }
    FLOAT_PLACED.store(true, std::sync::atomic::Ordering::SeqCst);
    let (at, size, scale) = (main.outer_position()?, main.outer_size()?, main.scale_factor()?);
    let (height, px) = (f64::from(float.inner_size()?.height), |v: f64| v * scale);
    let x = f64::from(at.x) + f64::from(size.width) - px(FLOAT.0 + 16.0);
    let y = f64::from(at.y) + f64::from(size.height) - px(32.0) - height;
    float.set_position(tauri::PhysicalPosition::new(x as i32, y as i32))?;
    bring_up(&float)?;
    float.set_focus()
}

/// Once it has a place, it comes back where it was left.
static FLOAT_PLACED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The lower right corner of the screen, clear of the taskbar, the first time it is needed.
fn place_float(float: &tauri::WebviewWindow) -> tauri::Result<()> {
    if FLOAT_PLACED.load(std::sync::atomic::Ordering::SeqCst) {
        return Ok(());
    }
    let Some(screen) = float.primary_monitor()? else { return Ok(()) };
    let (area, scale, size) = (screen.work_area(), screen.scale_factor(), float.outer_size()?);
    let margin = (16.0 * scale) as i32;
    float.set_position(tauri::PhysicalPosition::new(
        area.position.x + area.size.width as i32 - size.width as i32 - margin,
        area.position.y + area.size.height as i32 - size.height as i32 - margin,
    ))?;
    FLOAT_PLACED.store(true, std::sync::atomic::Ordering::SeqCst);
    Ok(())
}

/// A download started: the window appears, but the keyboard stays with whatever has it.
fn float_appear(app: &tauri::AppHandle) -> tauri::Result<()> {
    let Some(float) = app.get_webview_window("float") else { return Ok(()) };
    if is_up(&float) {
        return Ok(());
    }
    place_float(&float)?;
    let window = float.clone();
    // On the window's own thread, so that nothing comes between showing it and giving the keyboard back.
    float.run_on_main_thread(move || {
        #[cfg(windows)]
        let before = unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
        let _ = bring_up(&window);
        #[cfg(windows)]
        unsafe {
            use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, SetForegroundWindow};
            if GetForegroundWindow() != before {
                let _ = SetForegroundWindow(before);
            }
        }
    })
}

#[tauri::command]
fn float_hide(app: tauri::AppHandle) -> tauri::Result<()> {
    app.get_webview_window("float").map_or(Ok(()), |float| put_away(&float))
}

/// Collapses to the strip or back, keeping the footer where it is so the button stays under the pointer.
#[tauri::command]
fn float_compact(compact: bool, app: tauri::AppHandle) -> tauri::Result<()> {
    let Some(float) = app.get_webview_window("float") else { return Ok(()) };
    let (at, scale) = (float.outer_position()?, float.scale_factor()?);
    let shift = ((FLOAT.1 - FLOAT.2) * scale).round() as i32;
    float.set_size(tauri::LogicalSize::new(FLOAT.0, if compact { FLOAT.2 } else { FLOAT.1 }))?;
    float.set_position(tauri::PhysicalPosition::new(at.x, at.y + if compact { shift } else { -shift }))
}

#[tauri::command]
fn float_pin(on: bool, app: tauri::AppHandle) -> tauri::Result<()> {
    app.get_webview_window("float").map_or(Ok(()), |float| float.set_always_on_top(on))
}

/// "Quit Syphon" on the question asked when closing during downloads.
#[tauri::command]
fn quit(app: tauri::AppHandle) {
    app.exit(0);
}

/// The windows that open on request, each with what to show: the link for Add download, the group for Review.
const POPUPS: [&str; 7] = ["add", "connect", "review", "offer", "renew", "pick", "duplicate"];

#[tauri::command]
fn popup_open(label: String, payload: Option<serde_json::Value>, app: tauri::AppHandle) -> Result<(), String> {
    let label = POPUPS.iter().find(|l| **l == label).ok_or("No such window.")?;
    let window = app.get_webview_window(label).ok_or("The window is not available.")?;
    // A browser offer is sent again as its details arrive; that must not take the keyboard back.
    let was_open = is_up(&window);
    if !was_open {
        let _ = window.center();
    }
    // What to show goes first, so the window never appears with what it showed last time.
    app.emit_to(*label, "popup-open", payload.unwrap_or(serde_json::Value::Null)).map_err(|e| e.to_string())?;
    bring_up(&window).map_err(|e| e.to_string())?;
    if !was_open || *label != "offer" {
        let _ = window.set_focus();
    }
    Ok(())
}

#[tauri::command]
fn popup_hide(label: String, app: tauri::AppHandle) -> tauri::Result<()> {
    match POPUPS.contains(&label.as_str()).then(|| app.get_webview_window(&label)).flatten() {
        Some(window) => put_away(&window),
        None => Ok(()),
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct PopupPlacement {
    x: i32,
    y: i32,
    height: f64,
}

/// Limits a popup height to the monitor's work area and shifts it back inside if its edges overflow.
fn fit_popup_placement(
    requested_height: f64,
    scale: f64,
    pos: (i32, i32),
    outer_width: i32,
    work: (i32, i32, i32, i32),
) -> PopupPlacement {
    let scale = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
    let (work_x, work_y, work_w, work_h) = work;
    let max_logical = (f64::from(work_h) / scale).floor().max(1.0);
    let min_logical = 120.0_f64.min(max_logical);
    let requested = if requested_height.is_finite() { requested_height } else { min_logical };
    let height = requested.clamp(min_logical, 700.0).min(max_logical);
    let phys_h = ((height * scale).round() as i32).min(work_h);
    let phys_w = outer_width.max(0);
    let x = if phys_w >= work_w {
        work_x
    } else {
        pos.0.min(work_x + work_w - phys_w).max(work_x)
    };
    let y = pos.1.min(work_y + work_h - phys_h).max(work_y);
    PopupPlacement { x, y, height }
}

/// The window is as tall as its page; it grows when more of the form unfolds.
#[tauri::command]
fn popup_fit(label: String, height: f64, app: tauri::AppHandle) -> tauri::Result<()> {
    let Some(window) = POPUPS.contains(&label.as_str()).then(|| app.get_webview_window(&label)).flatten() else { return Ok(()) };
    let scale = window.scale_factor()?;
    let width = window.inner_size()?.width as f64 / scale;
    let monitor = match window.current_monitor()? {
        Some(m) => Some(m),
        None => window.primary_monitor()?,
    };
    let Some(monitor) = monitor else {
        return window.set_size(tauri::LogicalSize::new(width, height.clamp(120.0, 700.0)));
    };
    let area = monitor.work_area();
    let pos = window.outer_position()?;
    let outer = window.outer_size()?;
    let fitted = fit_popup_placement(
        height,
        scale,
        (pos.x, pos.y),
        outer.width as i32,
        (area.position.x, area.position.y, area.size.width as i32, area.size.height as i32),
    );
    window.set_size(tauri::LogicalSize::new(width, fitted.height))?;
    if fitted.x != pos.x || fitted.y != pos.y {
        window.set_position(tauri::PhysicalPosition::new(fitted.x, fitted.y))?;
    }
    Ok(())
}

#[tauri::command]
fn done_hide(app: tauri::AppHandle) -> tauri::Result<()> {
    app.get_webview_window("done").map_or(Ok(()), |done| put_away(&done))
}

/// Hands the finished file to whatever it is dropped on. Called while the button is still down.
#[tauri::command]
async fn drag_file(task: String, app: tauri::AppHandle) -> Result<(), String> {
    const FAILED: &str = "Could not prepare the file for drag and drop.";
    let path = app.try_state::<Arc<Engine>>().ok_or(FAILED)?.completed_file(&task)?;
    #[cfg(windows)]
    {
        let (sent, ended) = tokio::sync::oneshot::channel();
        let window = app.get_webview_window("done").ok_or(FAILED)?;
        // Windows runs the drag on the window's thread, after this call has left it.
        app.run_on_main_thread(move || {
            let result = window.hwnd().ok().map(|handle| drag::start(windows::Win32::Foundation::HWND(handle.0), &path));
            let _ = sent.send(matches!(result, Some(Ok(()))));
        })
        .map_err(|_| FAILED)?;
        if !ended.await.unwrap_or(false) {
            return Err(FAILED.into());
        }
    }
    #[cfg(not(windows))]
    let _ = path;
    Ok(())
}

/// The main window's minimise button.
#[tauri::command]
fn minimise(app: tauri::AppHandle) -> tauri::Result<()> {
    let Some(window) = app.get_webview_window("main") else { return Ok(()) };
    if app.try_state::<Arc<Engine>>().is_some_and(|engine| engine.to_tray()) {
        window.hide()
    } else {
        window.minimize()
    }
}

/// The icon in the notification area, with the C# app's menu.
fn start_tray(app: &tauri::AppHandle) -> tauri::Result<()> {
    let item = |id: &str, text: &str| MenuItem::with_id(app, id, text, true, None::<&str>);
    let line = || PredefinedMenuItem::separator(app);
    let menu = Menu::with_items(app, &[
        &item("show", "Show Syphon")?, &item("float", "Show floating transfers")?, &line()?,
        &item("pause", "Pause all")?, &item("resume", "Resume all")?, &line()?, &item("quit", "Quit")?,
    ])?;
    let mut tray = TrayIconBuilder::with_id("syphon").tooltip("Syphon").menu(&menu).show_menu_on_left_click(false);
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.on_menu_event(|app, event| {
        let engine = app.try_state::<Arc<Engine>>().map(|engine| engine.inner().clone());
        match event.id.as_ref() {
            "show" => bring_forward(app),
            "float" => {
                let _ = show_float(app);
            }
            "pause" => {
                if let Some(engine) = engine {
                    tauri::async_runtime::spawn(async move { engine.pause_all().await });
                }
            }
            "resume" => {
                if let Some(engine) = engine {
                    // Inside the runtime, which the downloads' tasks need.
                    tauri::async_runtime::spawn(async move { engine.resume_all() });
                }
            }
            "quit" => app.exit(0),
            _ => {}
        }
    })
    .on_tray_icon_event(|tray, event| {
        if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
            bring_forward(tray.app_handle());
        }
    })
    .build(app)?;
    Ok(())
}

#[tauri::command]
fn show_main(app: tauri::AppHandle) {
    bring_forward(&app);
}

/// Set when the browser wanted the window before it existed, so it does not start minimised.
static WANTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Shows the window and gives it the keyboard.
fn bring_forward(app: &tauri::AppHandle) {
    match app.get_webview_window("main") {
        Some(window) => {
            let show = window.clone();
            let _ = window.run_on_main_thread(move || {
                let _ = show.unminimize();
                let _ = show.show();
                let _ = show.set_focus();
            });
        }
        None => WANTED.store(true, std::sync::atomic::Ordering::SeqCst),
    }
}

#[cfg(windows)]
fn pipe_name() -> Result<String, String> {
    match std::env::var("SYPHON_BROWSER_PIPE") {
        Ok(name) if !name.trim().is_empty() => Ok(name.trim().to_string()),
        _ => syphon_coordinator::default_pipe_name().map_err(|e| e.to_string()),
    }
}

#[cfg(windows)]
fn instance_names(pipe: &str) -> (String, String) {
    let clean: String = pipe.chars().map(|c| if c == '\\' { '_' } else { c }).collect();
    (format!("Local\\{clean}.Tauri.Desktop"), format!("Local\\{clean}.Tauri.Wake"))
}

#[cfg(windows)]
struct InstanceGuard {
    mutex: usize,
    event: usize,
}

#[cfg(windows)]
impl Drop for InstanceGuard {
    fn drop(&mut self) {
        use windows::Win32::Foundation::{CloseHandle, HANDLE};
        use windows::Win32::System::Threading::ReleaseMutex;
        unsafe {
            if self.mutex != 0 {
                let _ = ReleaseMutex(HANDLE(self.mutex as *mut _));
                let _ = CloseHandle(HANDLE(self.mutex as *mut _));
            }
            if self.event != 0 {
                let _ = CloseHandle(HANDLE(self.event as *mut _));
            }
        }
    }
}

#[cfg(windows)]
enum Instance {
    Primary(InstanceGuard),
    Duplicate,
}

#[cfg(windows)]
fn wide_z(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Ensures one desktop process owns the folder per pipe name; a second start asks the first forward unless silent.
#[cfg(windows)]
fn claim_instance(pipe: &str, quiet: bool) -> Instance {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{CloseHandle, WAIT_ABANDONED, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{CreateEventW, CreateMutexW, SetEvent, WaitForSingleObject};
    use windows::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, ASFW_ANY};

    let (mutex_name, event_name) = instance_names(pipe);
    let mutex_w = wide_z(&mutex_name);
    let event_w = wide_z(&event_name);
    unsafe {
        let Ok(mutex) = CreateMutexW(None, false, PCWSTR(mutex_w.as_ptr())) else {
            return Instance::Primary(InstanceGuard { mutex: 0, event: 0 });
        };
        let wait = WaitForSingleObject(mutex, 0);
        if wait == WAIT_OBJECT_0 || wait == WAIT_ABANDONED {
            let event = CreateEventW(None, false, false, PCWSTR(event_w.as_ptr())).ok().map_or(0, |h| h.0 as usize);
            return Instance::Primary(InstanceGuard { mutex: mutex.0 as usize, event });
        }
        if !quiet {
            let _ = AllowSetForegroundWindow(ASFW_ANY);
            if let Ok(event) = CreateEventW(None, false, false, PCWSTR(event_w.as_ptr())) {
                let _ = SetEvent(event);
                let _ = CloseHandle(event);
            }
        }
        let _ = CloseHandle(mutex);
        Instance::Duplicate
    }
}

#[cfg(windows)]
fn listen_for_wake(app: &tauri::AppHandle, event_raw: usize) {
    use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{WaitForSingleObject, INFINITE};
    let app = app.clone();
    std::thread::spawn(move || unsafe {
        let event = HANDLE(event_raw as *mut _);
        while WaitForSingleObject(event, INFINITE) == WAIT_OBJECT_0 {
            bring_forward(&app);
        }
    });
}

/// The pipe the native host sends browser downloads to, kept open until the app exits.
#[cfg(windows)]
struct Handoff(std::sync::Mutex<Option<syphon_coordinator::PipeServer>>);

#[cfg(windows)]
fn start_handoff(app: &tauri::AppHandle, engine: &Engine) -> Result<(), String> {
    let name = pipe_name()?;
    let receiver = Arc::new(engine.receiver());
    // Inside the runtime, which the server's task and pipe need.
    let server = tauri::async_runtime::block_on(async { syphon_coordinator::serve(&name, receiver) }).map_err(|e| e.to_string())?;
    app.manage(Handoff(std::sync::Mutex::new(Some(server))));
    Ok(())
}

#[cfg(not(windows))]
fn start_handoff(_: &tauri::AppHandle, _: &Engine) -> Result<(), String> {
    Ok(())
}

/// Lets Setup ask Syphon to quit, as the tray menu does, before it replaces or removes the program.
#[cfg(windows)]
fn listen_for_setup(app: &tauri::AppHandle) {
    use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject, INFINITE};
    let app = app.clone();
    std::thread::spawn(move || unsafe {
        let Ok(event) = CreateEventW(None, false, false, windows::core::w!("Local\\Syphon.SetupClose")) else { return };
        WaitForSingleObject(event, INFINITE);
        app.exit(0);
    });
}

/// The options window for a browser download: shown by the app itself, so it needs neither the main
/// window nor its page, and a main window hidden in the tray stays hidden.
fn show_offer(app: &tauri::AppHandle, view: Option<serde_json::Value>) {
    let Some(window) = app.get_webview_window("offer") else {
        // The browser's request can arrive before the windows are built, when it is what started the app.
        let (app, view) = (app.clone(), view);
        std::thread::spawn(move || {
            for _ in 0..100 {
                std::thread::sleep(Duration::from_millis(100));
                if app.get_webview_window("offer").is_some() {
                    return show_offer(&app, view);
                }
            }
        });
        return;
    };
    let Some(view) = view else {
        let _ = window.set_always_on_top(false);
        let _ = put_away(&window);
        return;
    };
    let was_open = is_up(&window);
    if !was_open {
        let _ = window.center();
    }
    // Its details first, so it never appears with those of the download before it.
    let _ = app.emit_to("offer", "popup-open", view);
    let _ = bring_up(&window);
    if !was_open {
        // Over the browser it was asked from, which has the keyboard.
        let _ = window.set_always_on_top(true);
        let _ = window.set_focus();
    }
}

/// Shows a window the app decided to open, its content first. `again` shows one that is already up.
fn show_prompt(window: &tauri::WebviewWindow, content: serde_json::Value, again: bool) {
    let up = is_up(window);
    if up && !again {
        return;
    }
    if !up {
        let _ = window.center();
    }
    let _ = window.emit_to(window.label(), "popup-open", content);
    let _ = bring_up(window);
    let _ = window.set_focus();
}

/// The global shortcuts and the sign-in entry, kept in step with `settings.json`.
#[cfg(windows)]
struct Windows {
    file: std::path::PathBuf,
    keys: Option<system::Hotkeys>,
    /// Which shortcuts another program has.
    taken: std::sync::Mutex<[bool; 2]>,
}

#[cfg(windows)]
impl Windows {
    const SAVED: [&'static str; 2] = ["HotkeyAdd", "HotkeyFloat"];

    /// The shortcuts chosen; empty text is one turned off.
    fn chosen(&self) -> [String; 2] {
        let all: serde_json::Value = std::fs::read_to_string(&self.file).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        std::array::from_fn(|i| all[Self::SAVED[i]].as_str().unwrap_or(system::DEFAULTS[i]).to_string())
    }

    fn hold(&self, keys: &[String; 2]) -> [bool; 2] {
        let wanted = std::array::from_fn(|i| Some(keys[i].clone()).filter(|k| !k.is_empty()));
        let taken = self.keys.as_ref().map_or([true; 2], |k| k.hold(wanted));
        *self.taken.lock().unwrap_or_else(|e| e.into_inner()) = taken;
        taken
    }

    fn user() -> winreg::RegKey {
        winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
    }

    fn program() -> Result<String, String> {
        std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).map_err(|e| e.to_string())
    }
}

#[cfg(windows)]
impl bridge::System for Windows {
    fn view(&self) -> serde_json::Value {
        let startup = Self::program().is_ok_and(|p| system::starts_with_windows(&Self::user(), &p));
        let taken = *self.taken.lock().unwrap_or_else(|e| e.into_inner());
        serde_json::json!({ "startup": startup, "hotkeys": self.chosen(), "hotkeysTaken": taken })
    }

    fn set(&self, name: &str, value: &serde_json::Value) -> Result<(), String> {
        if name == "startup" {
            return system::set_start_with_windows(&Self::user(), &Self::program()?, value == &serde_json::Value::Bool(true))
                .map_err(|e| format!("Settings could not be saved: {e}"));
        }
        let which = usize::from(name == "hotkeyFloat");
        let key = value.as_str().unwrap_or_default();
        let before = self.chosen();
        let mut keys = before.clone();
        keys[which] = key.to_string();
        if !key.is_empty() && system::parse(key).is_none() {
            return Err("Use Ctrl or Alt with a letter, a number or F1 to F12.".into());
        }
        if !key.is_empty() && key == keys[1 - which] {
            return Err(format!("{key} is already the other shortcut."));
        }
        if self.hold(&keys)[which] {
            self.hold(&before);
            return Err(format!("{key} is already used by another program."));
        }
        settings::write(&self.file, Self::SAVED[which], serde_json::Value::String(key.into()))
    }

    fn pause(&self, on: bool) {
        self.hold(&if on { Default::default() } else { self.chosen() });
    }
}

/// Holds the shortcuts, or lets go of them while a new one is being typed.
#[tauri::command]
fn hotkeys_pause(on: bool, app: tauri::AppHandle) {
    if let Some(system) = app.try_state::<Arc<Engine>>().as_ref().and_then(|engine| engine.system.as_ref()) {
        system.pause(on);
    }
}

/// A shortcut was pressed: the Add window with any copied link, or the floating window.
#[cfg(windows)]
fn shortcut(app: &tauri::AppHandle, which: usize) {
    let app = app.clone();
    let handle = app.clone();
    let _ = handle.run_on_main_thread(move || {
        if which == 0 {
            match app.get_webview_window("add") {
                // What is already being typed stays.
                Some(add) if is_up(&add) => {
                    let _ = add.set_focus();
                }
                _ => {
                    let link = system::copied_link().map(serde_json::Value::String);
                    let _ = popup_open("add".into(), link, app.clone());
                }
            }
        } else if let Some(float) = app.get_webview_window("float") {
            if is_up(&float) {
                let _ = put_away(&float);
            } else {
                let _ = place_float(&float).and_then(|_| bring_up(&float)).and_then(|_| float.set_focus());
            }
        }
    });
}

/// Opens the coordinator and keeps the page's list current.
fn start_engine(app: &tauri::AppHandle) -> tauri::Result<()> {
    let env_dir = |primary: &str, legacy: &str| {
        std::env::var_os(primary).or_else(|| std::env::var_os(legacy)).map(std::path::PathBuf::from)
    };
    let data = match env_dir("SYPHON_DATA", "SYPHON_SPIKE_DATA") {
        Some(dir) => dir,
        None => app.path().local_data_dir()?.join("Syphon"),
    };
    let downloads = match env_dir("SYPHON_DOWNLOADS", "SYPHON_SPIKE_DOWNLOADS") {
        Some(dir) => dir,
        None => app.path().download_dir()?,
    };
    // If this fails, adding a download reports why.
    let _ = std::fs::create_dir_all(&downloads);
    let migration_notice = migrate::from_csharp(&data);
    let (page, window) = (app.clone(), app.clone());
    let offers = Offers::new(move |line| { let _ = page.emit("engine", line); }, move || bring_forward(&window));
    let shower = app.clone();
    offers.on_offer(move |view| show_offer(&shower, view));
    let mut engine = tauri::async_runtime::block_on(Engine::open(&data.join("store"), downloads, Arc::new(offers)));
    if let Err(reason) = start_handoff(app, &engine) {
        engine.notice = Some(format!("Browser handoff is off: {reason}"));
    }
    if let Some(note) = migration_notice {
        engine.notice = Some(match engine.notice {
            Some(existing) => format!("{existing} {note}"),
            None => note,
        });
    }
    // Owned by the window, so it stays on top of it until answered.
    let owner = app.clone();
    engine.pick_folder = Some(Box::new(move |start| {
        let mut dialog = rfd::AsyncFileDialog::new().set_title("Choose default download folder").set_directory(start);
        // Owned by the window the person is in, so it is not hidden behind an options window.
        let focused = ["offer", "add", "main"].iter().filter_map(|label| owner.get_webview_window(label)).find(|w| w.is_focused().unwrap_or(false));
        if let Some(window) = focused.or_else(|| owner.get_webview_window("main")) {
            dialog = dialog.set_parent(&window);
        }
        let picked = dialog.pick_folder();
        Box::pin(async move { picked.await.map(|folder| folder.path().to_path_buf()) })
    }));
    #[cfg(windows)]
    {
        let presses = app.clone();
        let windows = Windows { file: data.join("settings.json"), keys: system::Hotkeys::start(move |which| shortcut(&presses, which)), taken: Default::default() };
        windows.hold(&windows.chosen());
        engine.system = Some(Box::new(windows));
    }
    let engine = Arc::new(engine);
    app.manage(engine.clone());
    let handle = app.clone();
    std::thread::spawn(move || {
        let mut last = serde_json::Value::Null;
        loop {
            let rows = engine.rows();
            // The completion window comes up on its own, wherever the main one is.
            let announcing = engine.completion_waiting();
            // So does the floating one, while there are downloads to follow.
            match engine.float_cue(announcing) {
                Some(float::Cue::Show) => {
                    let _ = float_appear(&handle);
                }
                Some(float::Cue::Hide) => {
                    let _ = handle.get_webview_window("float").map(|float| put_away(&float));
                }
                None => {}
            }
            if announcing {
                if let Some(done) = handle.get_webview_window("done") {
                    if !is_up(&done) {
                        let _ = done.center();
                        let _ = bring_up(&done);
                        let _ = done.set_focus();
                    }
                }
            }
            // A refused link asks for a new one where the person is, not in the main window.
            if engine.renewal_waiting() {
                if let Some(renew) = handle.get_webview_window("renew") {
                    if !is_up(&renew) {
                        let _ = renew.center();
                    }
                    let _ = bring_up(&renew);
                    let _ = renew.set_focus();
                }
            }
            // What the browser sent that needs choosing, and repeats of what is already here.
            if let Some(pick) = handle.get_webview_window("pick") {
                if let Some(url) = engine.sheet_waiting() {
                    show_prompt(&pick, serde_json::Value::String(url), true);
                }
            }
            if let Some(duplicate) = handle.get_webview_window("duplicate") {
                let found = engine.duplicate_current();
                if !found.is_null() && !is_up(&duplicate) {
                    show_prompt(&duplicate, found, false);
                }
            }
            if rows != last {
                last = rows;
                let _ = handle.emit("engine", serde_json::json!({ "event": "tasks", "tasks": last }).to_string());
            }
            std::thread::sleep(Duration::from_millis(400));
        }
    });
    Ok(())
}

pub fn run() {
    let demo = std::env::var_os("SYPHON_DEMO").is_some();
    let background = std::env::args().any(|a| a == "--background" || a == "--startup");
    #[cfg(windows)]
    let instance = if demo {
        None
    } else {
        match pipe_name().map(|pipe| claim_instance(&pipe, background)) {
            Ok(Instance::Primary(guard)) => Some(guard),
            Ok(Instance::Duplicate) => return,
            Err(_) => None,
        }
    };
    #[cfg(windows)]
    let wake_event = instance.as_ref().map(|g| g.event).filter(|&h| h != 0);

    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![engine_send, engine_call, float_toggle, float_hide, float_compact, float_pin, show_main, minimise, done_hide, drag_file, quit, popup_open, popup_hide, popup_fit, hotkeys_pause])
        .setup(move |app| {
            // Demo mode (screenshots, CI): mock data and no engine. The window is built here, not from
            // config, so the flag can be injected before the page script runs.
            let open = std::env::args().any(|a| a == "--open");
            let config = app.config().app.windows[0].clone();
            let mut builder = tauri::WebviewWindowBuilder::from_config(app.handle(), &config)?;
            // Before the window, so no message arrives early.
            if !demo {
                #[cfg(windows)]
                if let Some(raw) = wake_event {
                    listen_for_wake(app.handle(), raw);
                }
                start_engine(app.handle())?;
                if background && !open && !WANTED.load(std::sync::atomic::Ordering::SeqCst) {
                    builder = builder.visible(false);
                }
            }
            if demo {
                builder = builder.initialization_script("window.__SYPHON_DEMO = true;");
            }
            let window = builder.build()?;
            // Hidden until asked for, so that it has followed the downloads since the app started.
            if !demo {
                tauri::WebviewWindowBuilder::from_config(app.handle(), &app.config().app.windows[1])?.build()?;
                tauri::WebviewWindowBuilder::from_config(app.handle(), &app.config().app.windows[2])?.build()?;
                for window in &app.config().app.windows[3..] {
                    tauri::WebviewWindowBuilder::from_config(app.handle(), window)?.build()?;
                }
                start_tray(app.handle())?;
                #[cfg(windows)]
                listen_for_setup(app.handle());
            }
            // How the native host or Windows startup launches the app: out of the way until something needs an answer.
            if open || (!demo && WANTED.load(std::sync::atomic::Ordering::SeqCst)) {
                bring_forward(app.handle());
            }
            if let Some(path) = std::env::var_os("SYPHON_DEMO_GEOMETRY") {
                // Lets a screenshot script crop the window out of a full-screen capture on any OS.
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_secs(4));
                    if let (Ok(pos), Ok(size)) = (window.outer_position(), window.inner_size()) {
                        let scale = window.scale_factor().unwrap_or(1.0);
                        let text = format!("{{\"x\":{},\"y\":{},\"w\":{},\"h\":{},\"scale\":{}}}", pos.x, pos.y, size.width, size.height, scale);
                        let _ = std::fs::write(path, text);
                    }
                });
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while running Syphon")
        .run(|app, event| {
            // Closing keeps downloads going in the notification area, if that was chosen; otherwise
            // it asks before interrupting any.
            if let tauri::RunEvent::WindowEvent { label, event: tauri::WindowEvent::CloseRequested { api, .. }, .. } = &event {
                if let (true, Some(engine)) = (label == "main", app.try_state::<Arc<Engine>>()) {
                    if engine.to_tray() {
                        api.prevent_close();
                        if let Some(window) = app.get_webview_window("main") {
                            let _ = window.hide();
                        }
                    } else if engine.downloading() {
                        api.prevent_close();
                        // It may have been closed from the taskbar while minimised.
                        bring_forward(app);
                        let _ = app.emit("engine", serde_json::json!({ "event": "closing" }).to_string());
                    }
                }
            }
            // Alt+F4 on the completion window puts that download behind it and keeps the window for the next.
            if let tauri::RunEvent::WindowEvent { label, event: tauri::WindowEvent::CloseRequested { api, .. }, .. } = &event {
                if label == "done" {
                    api.prevent_close();
                    if let Some(engine) = app.try_state::<Arc<Engine>>() {
                        engine.completion_dismiss_shown();
                    }
                    if let Some(window) = app.get_webview_window("done") {
                        let _ = put_away(&window);
                    }
                }
            }
            // Closing the expired-link window also stops waiting for its file.
            if let tauri::RunEvent::WindowEvent { label, event: tauri::WindowEvent::CloseRequested { .. }, .. } = &event {
                if let (true, Some(engine)) = (label == "renew", app.try_state::<Arc<Engine>>()) {
                    engine.renewal_dismiss();
                }
            }
            // Alt+F4 on a question is a no.
            if let tauri::RunEvent::WindowEvent { label, event: tauri::WindowEvent::CloseRequested { .. }, .. } = &event {
                if let Some(engine) = app.try_state::<Arc<Engine>>() {
                    let engine = engine.inner().clone();
                    let message = match label.as_str() {
                        "duplicate" => Some(serde_json::json!({ "cmd": "duplicate", "offer": engine.duplicate_current()["offer"], "choice": "cancel" })),
                        "pick" => Some(serde_json::json!({ "cmd": "collection-cancel" })),
                        _ => None,
                    };
                    if let Some(message) = message {
                        tauri::async_runtime::spawn(async move { engine.handle(&message.to_string()).await });
                    }
                }
            }
            // Closing one of these from the keyboard only hides it, ready for the next.
            if let tauri::RunEvent::WindowEvent { label, event: tauri::WindowEvent::CloseRequested { api, .. }, .. } = &event {
                if POPUPS.contains(&label.as_str()) {
                    api.prevent_close();
                    if let Some(window) = app.get_webview_window(label) {
                        let _ = put_away(&window);
                    }
                }
            }
            // The hidden floating window must not keep the app running once the main one has closed.
            if let tauri::RunEvent::WindowEvent { label, event: tauri::WindowEvent::Destroyed, .. } = &event {
                if label == "main" {
                    app.exit(0);
                }
            }
            if let tauri::RunEvent::Exit = event {
                #[cfg(windows)]
                if let Some(server) = app.try_state::<Handoff>().and_then(|h| h.0.lock().unwrap_or_else(|e| e.into_inner()).take()) {
                    tauri::async_runtime::block_on(server.close());
                }
                if let Some(engine) = app.try_state::<Arc<Engine>>() {
                    tauri::async_runtime::block_on(engine.close());
                }
            }
        });
    #[cfg(windows)]
    drop(instance);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_popup_limits_height_to_work_area_and_shifts_up() {
        let work = (0, 0, 1518, 760);
        // Fits on 125% screen: requested 520 logical -> 650 physical, pushed above bottom edge.
        let fit = fit_popup_placement(520.0, 1.25, (400, 300), 675, work);
        assert_eq!(fit, PopupPlacement { x: 400, y: 110, height: 520.0 });

        // Taller than work area at 150% (760 / 1.5 = 506 logical -> 759 physical): height capped, shifted to y=1.
        let tall = fit_popup_placement(620.0, 1.5, (400, 200), 810, work);
        assert_eq!(tall, PopupPlacement { x: 400, y: 1, height: 506.0 });

        // Secondary monitor offset & right edge clamping.
        let right = fit_popup_placement(200.0, 1.0, (2900, 900), 500, (1920, 40, 1280, 720));
        assert_eq!(right, PopupPlacement { x: 2700, y: 560, height: 200.0 });
    }

    #[cfg(windows)]
    #[test]
    fn instance_names_follow_pipe_and_avoid_csharp_lock() {
        let (mutex, wake) = instance_names("Syphon.Browser.abcdef012345.Rust");
        assert_eq!(mutex, r"Local\Syphon.Browser.abcdef012345.Rust.Tauri.Desktop");
        assert_eq!(wake, r"Local\Syphon.Browser.abcdef012345.Rust.Tauri.Wake");
        assert_ne!(mutex, r"Local\Syphon.Browser.abcdef012345.Desktop");

        let (custom, _) = instance_names(r"\\.\pipe\test-pipe");
        assert!(!custom.strip_prefix(r"Local\").unwrap().contains('\\'));
    }
}
