mod bridge;
mod completion;
#[cfg(windows)]
mod drag;
mod float;
mod migrate;
mod renew;
#[cfg_attr(not(windows), allow(dead_code))]
mod revive;
mod settings;
mod sheets;
#[cfg(windows)]
mod system;
mod update;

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
    small_windows().forget(window.label());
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

/// The windows that open on request, each with what to show: the link for Add download, the group for Review.
const POPUPS: [&str; 7] = ["add", "connect", "review", "offer", "renew", "pick", "duplicate"];

#[derive(Debug, Clone, PartialEq)]
struct ShowTarget {
    center: bool,
    focus: bool,
    restore_focus: bool,
    always_on_top: Option<bool>,
    only_if_hidden: bool,
    is_float: bool,
}

#[derive(Debug, Clone, PartialEq)]
struct ShowTicket {
    gen: u64,
    target: ShowTarget,
}

#[derive(Debug, Clone, Default)]
struct WindowSlot {
    built: bool,
    building: bool,
    ready: bool,
    painted: bool,
    pending_content: Option<serde_json::Value>,
    pending_show: Option<ShowTicket>,
    /// How it was last opened and what it was given to show, until it is put away.
    last: Option<(ShowTarget, Option<serde_json::Value>)>,
    gen: u64,
}

#[derive(Debug, Clone, PartialEq)]
enum OpenPlan {
    Build { gen: u64 },
    Wait { gen: u64, schedule_timeout: bool },
    EmitAndWait { gen: u64, schedule_timeout: bool, emit_content: serde_json::Value },
    ShowReady { emit_content: Option<serde_json::Value>, ticket: ShowTicket },
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
struct ReadyReply {
    pending: bool,
    payload: serde_json::Value,
}

/// Coordinates lazy building, single-flight creation, buffered content, and pre-show readiness for the 9 small windows.
#[derive(Default)]
struct SmallWindows {
    slots: std::sync::Mutex<std::collections::HashMap<String, WindowSlot>>,
    /// Set while every window is being replaced: what is asked for meanwhile waits for `release`.
    held: std::sync::atomic::AtomicBool,
}

impl SmallWindows {
    fn lock(&self) -> std::sync::MutexGuard<'_, std::collections::HashMap<String, WindowSlot>> {
        self.slots.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Requests a small window to be opened (and built if missing). Never holds the lock across `.build()`.
    fn request_open(&self, label: &str, target: ShowTarget, content: Option<serde_json::Value>) -> OpenPlan {
        let mut map = self.lock();
        let slot = map.entry(label.to_string()).or_default();
        let shown = content.clone().or_else(|| slot.last.take().and_then(|(_, content)| content));
        slot.last = Some((target.clone(), shown.clone()));
        if self.is_held() {
            slot.gen += 1;
            slot.pending_show = Some(ShowTicket { gen: slot.gen, target });
            slot.pending_content = shown;
            return OpenPlan::Wait { gen: slot.gen, schedule_timeout: false };
        }
        if slot.built && slot.ready && slot.painted {
            slot.gen += 1;
            slot.pending_show = None;
            slot.pending_content = None;
            return OpenPlan::ShowReady { emit_content: content, ticket: ShowTicket { gen: slot.gen, target } };
        }
        // A repeat keeps its place: the engine's loop asks every 400 ms, and starting the wait again
        // each time would mean the fallback never shows the window.
        let waiting = slot.pending_show.is_some();
        if !waiting {
            slot.gen += 1;
        }
        let gen = slot.gen;
        let schedule_timeout = slot.built && !waiting;
        slot.pending_show = Some(ShowTicket { gen, target });
        if let Some(payload) = content {
            if slot.ready {
                // Page already attached `popup-open`; deliver directly while still waiting for first paint.
                return OpenPlan::EmitAndWait { gen, schedule_timeout, emit_content: payload };
            }
            slot.pending_content = Some(payload);
        }
        if !slot.built && !slot.building {
            slot.building = true;
            return OpenPlan::Build { gen };
        }
        OpenPlan::Wait { gen, schedule_timeout }
    }

    /// Records the outcome of `.build()`. Returns `Some(gen)` if a show is still wanted and needs a timeout fallback.
    fn finish_build(&self, label: &str, ok: bool) -> Option<u64> {
        let mut map = self.lock();
        let slot = map.entry(label.to_string()).or_default();
        slot.building = false;
        slot.built = ok;
        if !ok {
            slot.pending_show = None;
            slot.pending_content = None;
            return None;
        }
        slot.pending_show.as_ref().map(|t| t.gen)
    }

    /// Marks the page's event listeners as ready and hands back the latest queued content, if any.
    fn mark_ready(&self, label: &str) -> ReadyReply {
        let mut map = self.lock();
        let slot = map.entry(label.to_string()).or_default();
        slot.ready = true;
        match slot.pending_content.take() {
            Some(payload) => ReadyReply { pending: true, payload },
            None => ReadyReply { pending: false, payload: serde_json::Value::Null },
        }
    }

    /// Marks the page's first paint complete and consumes any pending show request (if not withdrawn).
    fn mark_painted(&self, label: &str) -> Option<ShowTicket> {
        let mut map = self.lock();
        let slot = map.entry(label.to_string()).or_default();
        slot.ready = true;
        slot.painted = true;
        slot.pending_show.take()
    }

    /// Fallback after 3s: returns the show target and any undelivered content if `gen` is still current.
    fn take_timeout_show(&self, label: &str, gen: u64) -> Option<(ShowTicket, Option<serde_json::Value>)> {
        let mut map = self.lock();
        let slot = map.get_mut(label)?;
        if !slot.built || slot.pending_show.as_ref().is_none_or(|t| t.gen != gen) {
            return None;
        }
        let ticket = slot.pending_show.take()?;
        let content = slot.pending_content.take();
        Some((ticket, content))
    }

    /// Cancels a pending open/build/show (e.g. offer withdrawn before its window finished building).
    fn withdraw(&self, label: &str) {
        let mut map = self.lock();
        let slot = map.entry(label.to_string()).or_default();
        slot.gen += 1;
        slot.pending_show = None;
        slot.pending_content = None;
        slot.last = None;
    }

    /// The window was put away, so what it showed is over.
    fn forget(&self, label: &str) {
        if let Some(slot) = self.lock().get_mut(label) {
            slot.last = None;
        }
    }

    /// Whether nothing has replaced or withdrawn this showing since it was decided.
    fn is_current(&self, label: &str, gen: u64) -> bool {
        self.lock().get(label).is_some_and(|s| s.gen == gen)
    }

    fn is_held(&self) -> bool {
        self.held.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Forgets every window, all of them being replaced. Those in `up`, or on their way to being shown,
    /// are kept with what they showed, until `release`.
    fn hold(&self, up: &[String]) {
        let mut map = self.lock();
        self.held.store(true, std::sync::atomic::Ordering::SeqCst);
        for (label, slot) in map.iter_mut() {
            let wanted = slot.pending_show.is_some() || up.contains(label);
            let last = slot.last.take().filter(|_| wanted);
            *slot = WindowSlot { gen: slot.gen + 1, ..Default::default() };
            if let Some((target, content)) = last {
                slot.pending_show = Some(ShowTicket { gen: slot.gen, target: target.clone() });
                slot.pending_content = content.clone();
                slot.last = Some((target, content));
            }
        }
    }

    /// Lets windows be built again, and says which to open and with what.
    fn release(&self) -> Vec<(String, ShowTarget, Option<serde_json::Value>)> {
        let mut map = self.lock();
        self.held.store(false, std::sync::atomic::Ordering::SeqCst);
        map.iter_mut()
            .filter_map(|(label, slot)| slot.pending_show.take().map(|ticket| (label.clone(), ticket.target, slot.pending_content.take())))
            .collect()
    }

    fn is_pending(&self, label: &str) -> bool {
        self.lock().get(label).is_some_and(|s| s.building || s.pending_show.is_some())
    }
}

static SMALL_WINDOWS: std::sync::OnceLock<SmallWindows> = std::sync::OnceLock::new();

fn small_windows() -> &'static SmallWindows {
    SMALL_WINDOWS.get_or_init(SmallWindows::default)
}

fn is_small_label(label: &str) -> bool {
    label == "float" || label == "done" || POPUPS.contains(&label)
}

/// Applies `ShowTarget` (position, focus/restore-focus, alwaysOnTop, fade-in) on the main thread.
fn show_window_now(app: &tauri::AppHandle, label: &str, ticket: ShowTicket) {
    let Some(window) = app.get_webview_window(label) else { return };
    let app_handle = app.clone();
    let label_owned = label.to_string();
    let _ = window.clone().run_on_main_thread(move || {
        // Checked here, where windows are shown and hidden, so one withdrawn meanwhile stays away.
        if !small_windows().is_current(&label_owned, ticket.gen) {
            return;
        }
        let target = ticket.target;
        let Some(window) = app_handle.get_webview_window(&label_owned) else { return };
        if target.only_if_hidden && is_up(&window) {
            return;
        }
        if target.is_float {
            let positioned = if target.focus {
                position_float_by_main(&app_handle, &window)
            } else {
                place_float(&window)
            };
            let _ = positioned;
        } else if target.center && !is_up(&window) {
            let _ = window.center();
        }
        if let Some(top) = target.always_on_top {
            let _ = window.set_always_on_top(top);
        }
        if target.restore_focus {
            #[cfg(windows)]
            let (before, hwnd) = unsafe {
                use windows::Win32::Foundation::HWND;
                use windows::Win32::UI::WindowsAndMessaging::{
                    GetForegroundWindow, GetWindowLongPtrW, SetWindowLongPtrW, GWL_EXSTYLE, WS_EX_NOACTIVATE,
                };
                let before = GetForegroundWindow();
                let hwnd = window.hwnd().ok().map(|h| HWND(h.0));
                if let Some(h) = hwnd {
                    let _ = SetWindowLongPtrW(h, GWL_EXSTYLE, GetWindowLongPtrW(h, GWL_EXSTYLE) | (WS_EX_NOACTIVATE.0 as isize));
                }
                (before, hwnd)
            };
            let _ = bring_up(&window);
            #[cfg(windows)]
            unsafe {
                use windows::Win32::UI::WindowsAndMessaging::{
                    GetForegroundWindow, GetWindowLongPtrW, SetForegroundWindow, SetWindowLongPtrW, GWL_EXSTYLE, WS_EX_NOACTIVATE,
                };
                if GetForegroundWindow() != before && !before.0.is_null() {
                    let _ = SetForegroundWindow(before);
                }
                if let Some(h) = hwnd {
                    let deferred_win = window.clone();
                    let raw_h = h.0 as isize;
                    std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_millis(250));
                        let _ = deferred_win.run_on_main_thread(move || {
                            let h = windows::Win32::Foundation::HWND(raw_h as *mut _);
                            // Only this flag: anything else may have changed since.
                            let _ = SetWindowLongPtrW(h, GWL_EXSTYLE, GetWindowLongPtrW(h, GWL_EXSTYLE) & !(WS_EX_NOACTIVATE.0 as isize));
                        });
                    });
                }
            }
        } else {
            #[cfg(windows)]
            if target.focus && target.is_float {
                if let Ok(h) = window.hwnd() {
                    unsafe {
                        use windows::Win32::Foundation::HWND;
                        use windows::Win32::UI::WindowsAndMessaging::{
                            GetWindowLongPtrW, SetWindowLongPtrW, GWL_EXSTYLE, WS_EX_NOACTIVATE,
                        };
                        let h = HWND(h.0);
                        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
                        if (ex & (WS_EX_NOACTIVATE.0 as isize)) != 0 {
                            let _ = SetWindowLongPtrW(h, GWL_EXSTYLE, ex & !(WS_EX_NOACTIVATE.0 as isize));
                        }
                    }
                }
            }
            let _ = bring_up(&window);
            if target.focus {
                let _ = window.set_focus();
            }
        }
    });
}

fn arm_show_timeout(app: &tauri::AppHandle, label: &str, gen: u64) {
    let app = app.clone();
    let label = label.to_string();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(3)).await;
        if let Some((ticket, content)) = small_windows().take_timeout_show(&label, gen) {
            if let Some(payload) = content {
                let _ = app.emit_to(&label, "popup-open", payload);
            }
            show_window_now(&app, &label, ticket);
        }
    });
}

/// Builds a small window off the main thread when missing, and opens it cleanly once ready (or after 3s).
fn build_small_window(app: &tauri::AppHandle, label: &str) -> tauri::Result<tauri::WebviewWindow> {
    if let Some(existing) = app.get_webview_window(label) {
        return Ok(existing);
    }
    let config = app
        .config()
        .app
        .windows
        .iter()
        .find(|w| w.label == label)
        .ok_or_else(|| tauri::Error::AssetNotFound(label.into()))?
        .clone();
    let mut builder = tauri::WebviewWindowBuilder::from_config(app, &config)?;
    if label == "float" {
        builder = builder.focused(false);
    }
    let window = builder.build()?;
    watch_window(&window);
    if POPUPS.contains(&label) || label == "done" {
        let _ = window.center();
    }
    Ok(window)
}

/// One way in for opening any of the nine small windows (`float`, `done`, and `POPUPS`). Says whether
/// the window must still be built. Decided at once, not in a task, so that requests and withdrawals
/// count in the order they were made.
fn request_small_window(app: &tauri::AppHandle, label: &str, target: ShowTarget, content: Option<serde_json::Value>) -> Result<bool, String> {
    if !is_small_label(label) {
        return Err("No such window.".into());
    }
    match small_windows().request_open(label, target, content) {
        OpenPlan::Build { .. } => return Ok(true),
        OpenPlan::Wait { gen, schedule_timeout } => {
            if schedule_timeout {
                arm_show_timeout(app, label, gen);
            }
        }
        OpenPlan::EmitAndWait { gen, schedule_timeout, emit_content } => {
            if schedule_timeout {
                arm_show_timeout(app, label, gen);
            }
            app.emit_to(label, "popup-open", emit_content).map_err(|e| e.to_string())?;
        }
        OpenPlan::ShowReady { emit_content, ticket } => {
            if let Some(payload) = emit_content {
                app.emit_to(label, "popup-open", payload).map_err(|e| e.to_string())?;
            }
            show_window_now(app, label, ticket);
        }
    }
    Ok(false)
}

async fn finish_small_window(app: tauri::AppHandle, label: String) -> Result<(), String> {
    tokio::task::spawn_blocking(move || {
        let _building = BUILDING.lock().unwrap_or_else(|e| e.into_inner());
        // Asked for just before every window had to be replaced; `release` opens it again.
        if small_windows().is_held() {
            return Ok(());
        }
        let built = build_small_window(&app, &label).map(|_| ());
        if let Some(gen) = small_windows().finish_build(&label, built.is_ok()) {
            arm_show_timeout(&app, &label, gen);
        }
        built.map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Held while a window is built, and while all of them are replaced.
static BUILDING: std::sync::Mutex<()> = std::sync::Mutex::new(());

static CRASHES: std::sync::LazyLock<std::sync::Mutex<revive::Crashes>> = std::sync::LazyLock::new(Default::default);

/// Set while Syphon has no windows but is not quitting: closing the last one would otherwise end it.
static WINDOWLESS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The windows could not be brought back; asking for one tries again.
static LOST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn crashes() -> std::sync::MutexGuard<'static, revive::Crashes> {
    CRASHES.lock().unwrap_or_else(|e| e.into_inner())
}

/// Notices if WebView2 crashes under this window.
fn watch_window(window: &tauri::WebviewWindow) {
    #[cfg(windows)]
    {
        let (app, generation) = (window.app_handle().clone(), crashes().generation());
        let _ = revive::watch(window, move || {
            let verdict = crashes().reported(generation, std::time::Instant::now());
            let app = app.clone();
            // Not on this thread, the windows' own, which has to be free to close them.
            match verdict {
                revive::Verdict::Ignore => {}
                revive::Verdict::Replace => drop(std::thread::spawn(move || replace_windows(&app, true))),
                revive::Verdict::GiveUp => drop(std::thread::spawn(move || replace_windows(&app, false))),
            }
        });
    }
    #[cfg(not(windows))]
    let _ = window;
}

/// Where the main window was, for the one that replaces it.
#[derive(Clone, Copy)]
struct Place {
    at: tauri::PhysicalPosition<i32>,
    size: tauri::PhysicalSize<u32>,
    visible: bool,
    minimised: bool,
    maximised: bool,
}

impl Place {
    fn of(window: &tauri::WebviewWindow) -> tauri::Result<Place> {
        Ok(Place {
            at: window.outer_position()?,
            size: window.inner_size()?,
            visible: window.is_visible()?,
            minimised: window.is_minimized()?,
            maximised: window.is_maximized()?,
        })
    }
}

static MAIN_PLACE: std::sync::Mutex<Option<Place>> = std::sync::Mutex::new(None);

/// Where the floating window was left, for the one that replaces it.
static FLOAT_LEFT: std::sync::Mutex<Option<tauri::PhysicalPosition<i32>>> = std::sync::Mutex::new(None);

/// Swaps every window for a new one after WebView2 crashed, leaving downloads and everything else
/// running. Without `again`, or if none can be made, says so in a message that needs no WebView2.
fn replace_windows(app: &tauri::AppHandle, again: bool) {
    use std::sync::atomic::Ordering::SeqCst;
    let building = BUILDING.lock().unwrap_or_else(|e| e.into_inner());
    WINDOWLESS.store(true, SeqCst);
    WANTED.store(false, SeqCst);
    let windows = app.webview_windows();
    if let Some(place) = windows.get("main").and_then(|main| Place::of(main).ok()) {
        *MAIN_PLACE.lock().unwrap_or_else(|e| e.into_inner()) = Some(place);
    }
    if let (true, Some(float)) = (FLOAT_PLACED.load(SeqCst), windows.get("float")) {
        if let (Ok(at), Ok(size), Ok(scale)) = (float.outer_position(), float.outer_size(), float.scale_factor()) {
            // It comes back full height, its foot where it was.
            let y = at.y + size.height as i32 - (FLOAT.1 * scale).round() as i32;
            *FLOAT_LEFT.lock().unwrap_or_else(|e| e.into_inner()) = Some(tauri::PhysicalPosition::new(at.x, y));
            FLOAT_PLACED.store(false, SeqCst);
        }
    }
    let up: Vec<String> = windows.iter().filter(|(label, window)| is_small_label(label) && is_up(window)).map(|(label, _)| label.clone()).collect();
    drop(windows);
    small_windows().hold(&up);
    clear_windows(app);
    // What made it crash, too little memory most likely, may take a while to pass.
    let back = again && [1, 3, 10, 30, 60].iter().any(|wait| {
        std::thread::sleep(Duration::from_secs(*wait));
        let built = rebuild_main(app);
        if built.is_err() {
            clear_windows(app);
        }
        built.is_ok()
    });
    if !back {
        LOST.store(true, SeqCst);
        drop(building);
        rfd::MessageDialog::new()
            .set_level(rfd::MessageLevel::Error)
            .set_title("Syphon")
            .set_description("Syphon's windows stopped working and couldn't be opened again. Syphon is still running, and so are your downloads.\n\nThis can happen when the PC runs out of memory or disk space. Close some programs, then click Syphon's icon in the notification area to try again.")
            .show();
        return;
    }
    WINDOWLESS.store(false, SeqCst);
    let waiting = small_windows().release();
    drop(building);
    for (label, target, content) in waiting {
        // Back where they were, without taking the keyboard from whatever has it now.
        open_small_window(app, &label, ShowTarget { focus: false, restore_focus: true, ..target }, content);
    }
    if WANTED.swap(false, SeqCst) {
        bring_forward(app);
    }
}

/// Closes every window and waits until they are gone, so their names are free again.
fn clear_windows(app: &tauri::AppHandle) {
    for window in app.webview_windows().values() {
        let _ = window.destroy();
    }
    leaving().clear();
    for _ in 0..100 {
        if app.webview_windows().is_empty() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn rebuild_main(app: &tauri::AppHandle) -> tauri::Result<()> {
    let config = app.config().app.windows[0].clone();
    let window = tauri::WebviewWindowBuilder::from_config(app, &config)?.visible(false).focused(false).build()?;
    watch_window(&window);
    let Some(place) = *MAIN_PLACE.lock().unwrap_or_else(|e| e.into_inner()) else { return window.show() };
    // A minimised window is parked off the screen and a maximised one fills it: neither is a place to go back to.
    if !place.minimised && !place.maximised {
        window.set_size(place.size)?;
        window.set_position(place.at)?;
    }
    if place.maximised {
        window.maximize()?;
    }
    if place.visible {
        window.show()?;
    } else {
        window.hide()?;
    }
    if place.minimised {
        window.minimize()?;
    }
    Ok(())
}

async fn open_small_window_async(app: tauri::AppHandle, label: String, target: ShowTarget, content: Option<serde_json::Value>) -> Result<(), String> {
    if request_small_window(&app, &label, target, content)? {
        finish_small_window(app, label).await?;
    }
    Ok(())
}

fn open_small_window(app: &tauri::AppHandle, label: &str, target: ShowTarget, content: Option<serde_json::Value>) {
    if let Ok(true) = request_small_window(app, label, target, content) {
        tauri::async_runtime::spawn(finish_small_window(app.clone(), label.to_string()));
    }
}

fn withdraw_small_window(app: &tauri::AppHandle, label: &str) {
    small_windows().withdraw(label);
    if let Some(window) = app.get_webview_window(label) {
        if label == "offer" {
            let _ = window.set_always_on_top(false);
        }
        let _ = put_away(&window);
    }
}

/// Signals from a small window page that its event listeners are attached; delivers any queued payload.
#[tauri::command]
fn popup_ready(label: String) -> ReadyReply {
    if !is_small_label(&label) {
        return ReadyReply { pending: false, payload: serde_json::Value::Null };
    }
    small_windows().mark_ready(&label)
}

/// Signals from a small window page that its initial DOM content has been rendered and laid out.
#[tauri::command]
fn popup_painted(label: String, app: tauri::AppHandle) {
    if !is_small_label(&label) {
        return;
    }
    if let Some(ticket) = small_windows().mark_painted(&label) {
        show_window_now(&app, &label, ticket);
    }
}

/// Shows the floating window, or puts it away.
#[tauri::command]
async fn float_toggle(app: tauri::AppHandle) -> Result<(), String> {
    match app.get_webview_window("float") {
        Some(float) if is_up(&float) => {
            withdraw_small_window(&app, "float");
            Ok(())
        }
        _ => show_float(&app).await,
    }
}

/// Places `float` in the lower-right corner of `main` (if visible and not minimised) or the primary monitor work area.
fn position_float_by_main(app: &tauri::AppHandle, float: &tauri::WebviewWindow) -> tauri::Result<()> {
    let Some(main) = app.get_webview_window("main") else { return place_float(float) };
    if main.is_minimized()? || !main.is_visible()? {
        return place_float(float);
    }
    FLOAT_PLACED.store(true, std::sync::atomic::Ordering::SeqCst);
    let (at, size, scale) = (main.outer_position()?, main.outer_size()?, main.scale_factor()?);
    let (height, px) = (f64::from(float.inner_size()?.height), |v: f64| v * scale);
    let x = f64::from(at.x) + f64::from(size.width) - px(FLOAT.0 + 16.0);
    let y = f64::from(at.y) + f64::from(size.height) - px(32.0) - height;
    float.set_position(tauri::PhysicalPosition::new(x as i32, y as i32))
}

/// Puts the floating window in the main window's lower right corner and brings it forward.
async fn show_float(app: &tauri::AppHandle) -> Result<(), String> {
    open_small_window_async(
        app.clone(),
        "float".into(),
        ShowTarget {
            center: false,
            focus: true,
            restore_focus: false,
            always_on_top: None,
            only_if_hidden: false,
            is_float: true,
        },
        None,
    )
    .await
}

/// Once it has a place, it comes back where it was left.
static FLOAT_PLACED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The lower right corner of the screen, clear of the taskbar, the first time it is needed.
fn place_float(float: &tauri::WebviewWindow) -> tauri::Result<()> {
    if FLOAT_PLACED.load(std::sync::atomic::Ordering::SeqCst) {
        return Ok(());
    }
    if let Some(at) = FLOAT_LEFT.lock().unwrap_or_else(|e| e.into_inner()).take() {
        FLOAT_PLACED.store(true, std::sync::atomic::Ordering::SeqCst);
        return float.set_position(at);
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
    if app.get_webview_window("float").is_some_and(|w| is_up(&w)) {
        return Ok(());
    }
    open_small_window(
        app,
        "float",
        ShowTarget {
            center: false,
            focus: false,
            restore_focus: true,
            always_on_top: None,
            only_if_hidden: true,
            is_float: true,
        },
        None,
    );
    Ok(())
}

#[tauri::command]
fn float_hide(app: tauri::AppHandle) -> tauri::Result<()> {
    withdraw_small_window(&app, "float");
    Ok(())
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

/// Looks for a newer Syphon soon after starting, then every 12 hours, unless that is switched off.
fn start_updates(app: &tauri::AppHandle) {
    let emitter = app.clone();
    let updates = update::Updates::new(update::FEED, update::PUBLIC_KEY, Some(update::GITHUB), std::env::temp_dir().join("Syphon-update"), move |view| {
        let _ = emitter.emit("update", view);
    });
    app.manage(updates.clone());
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(20));
        loop {
            if let Some(engine) = app.try_state::<Arc<Engine>>() {
                let (wanted, skipped) = engine.update_choices();
                if wanted {
                    tauri::async_runtime::block_on(updates.check(skipped, false));
                }
            }
            std::thread::sleep(update::EVERY);
        }
    });
}

/// Everything the windows do with updates: `state`, `check`, `download`, `cancel`, `page`, `later`, `skip`, `install`.
/// `install` refuses with `downloading` while downloads would be interrupted, unless `force`.
#[tauri::command]
async fn update_call(app: tauri::AppHandle, action: String, force: Option<bool>) -> Result<serde_json::Value, String> {
    let updates = app.try_state::<Arc<update::Updates>>().ok_or("Updates are not available.")?.inner().clone();
    let engine = app.try_state::<Arc<Engine>>().map(|e| e.inner().clone());
    match action.as_str() {
        "state" => {}
        "check" => return Ok(updates.check(engine.and_then(|e| e.update_choices().1), true).await),
        "download" => {
            let running = updates.clone();
            tauri::async_runtime::spawn(async move { running.download().await });
        }
        "cancel" => updates.cancel(),
        "page" => bridge::show_release(updates.view()["page"].as_str().ok_or("No release to show.")?)?,
        "later" => updates.later(),
        "skip" => {
            if let (Some(engine), Some(version)) = (engine, updates.view()["version"].as_str()) {
                engine.skip_release(version)?;
            }
            updates.forget();
        }
        "install" => {
            if engine.as_ref().is_some_and(|e| e.downloading()) && force != Some(true) {
                return Err("downloading".into());
            }
            let program = std::env::current_exe().map_err(|e| e.to_string())?;
            let root = program.parent().ok_or("Syphon's folder is unknown.")?;
            let open = app.get_webview_window("main").is_some_and(|w| w.is_visible().unwrap_or(false));
            updates.install(root, open)?;
            // Setup waits for Syphon to finish quitting, then installs and opens the new version.
            app.exit(0);
        }
        _ => return Err("Unknown update action.".into()),
    }
    Ok(updates.view())
}

#[tauri::command]
async fn popup_open(label: String, payload: Option<serde_json::Value>, app: tauri::AppHandle) -> Result<(), String> {
    if !POPUPS.contains(&label.as_str()) {
        return Err("No such window.".into());
    }
    let was_open = app.get_webview_window(&label).is_some_and(|w| is_up(&w));
    let focus = !was_open || label != "offer";
    open_small_window_async(
        app,
        label,
        ShowTarget {
            center: true,
            focus,
            restore_focus: false,
            always_on_top: None,
            only_if_hidden: false,
            is_float: false,
        },
        Some(payload.unwrap_or(serde_json::Value::Null)),
    )
    .await
}

#[tauri::command]
fn popup_hide(label: String, app: tauri::AppHandle) -> tauri::Result<()> {
    if POPUPS.contains(&label.as_str()) {
        withdraw_small_window(&app, &label);
    }
    Ok(())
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
    withdraw_small_window(&app, "done");
    Ok(())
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

static CLOSE_ASKED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static CLOSE_HEARD: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The page has the question about closing.
#[tauri::command]
fn close_heard() {
    use std::sync::atomic::Ordering::SeqCst;
    CLOSE_HEARD.store(CLOSE_ASKED.load(SeqCst), SeqCst);
}

/// Has the page ask about closing. If it does not take the question, because it is still loading or
/// has stopped working, downloads carry on in the notification area, and without any Syphon quits.
fn ask_page(app: &tauri::AppHandle, question: &str) {
    use std::sync::atomic::Ordering::SeqCst;
    let turn = CLOSE_ASKED.fetch_add(1, SeqCst) + 1;
    // It may have been closed from the taskbar while minimised.
    bring_forward(app);
    let _ = app.emit("engine", serde_json::json!({ "event": question }).to_string());
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(4));
        if CLOSE_HEARD.load(SeqCst) >= turn {
            return;
        }
        if app.try_state::<Arc<Engine>>().is_some_and(|engine| engine.downloading()) {
            let _ = hide_main(app);
        } else {
            app.exit(0);
        }
    });
}

/// "Keep in tray" on the question asked when closing.
#[tauri::command]
fn hide_main(app: tauri::AppHandle) -> tauri::Result<()> {
    app.get_webview_window("main").map_or(Ok(()), |window| window.hide())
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
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    let _ = show_float(&app).await;
                });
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
        None => {
            WANTED.store(true, std::sync::atomic::Ordering::SeqCst);
            if LOST.swap(false, std::sync::atomic::Ordering::SeqCst) {
                crashes().asked();
                let app = app.clone();
                std::thread::spawn(move || {
                    replace_windows(&app, true);
                });
            }
        }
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
    let Some(view) = view else {
        withdraw_small_window(app, "offer");
        return;
    };
    let was_open = app.get_webview_window("offer").is_some_and(|w| is_up(&w));
    open_small_window(
        app,
        "offer",
        ShowTarget {
            center: true,
            // Over the browser it was asked from when first opening, without re-stealing focus on metadata updates.
            focus: !was_open,
            restore_focus: false,
            always_on_top: Some(true),
            only_if_hidden: false,
            is_float: false,
        },
        Some(view),
    );
}

/// Shows a popup window the app decided to open (`pick`, `duplicate`), its content first. `again` shows one that is already up.
fn show_prompt(app: &tauri::AppHandle, label: &str, content: serde_json::Value, again: bool) {
    if !again && app.get_webview_window(label).is_some_and(|w| is_up(&w)) {
        return;
    }
    open_small_window(
        app,
        label,
        ShowTarget {
            center: true,
            focus: true,
            restore_focus: false,
            always_on_top: None,
            only_if_hidden: !again,
            is_float: false,
        },
        Some(content),
    );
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
    tauri::async_runtime::spawn(async move {
        if which == 0 {
            if let Some(add) = app.get_webview_window("add") {
                if is_up(&add) {
                    let focus_win = add.clone();
                    let _ = add.run_on_main_thread(move || {
                        let _ = focus_win.set_focus();
                    });
                    return;
                }
            }
            let link = system::copied_link().map(serde_json::Value::String);
            let _ = popup_open("add".into(), link, app).await;
        } else if let Some(float) = app.get_webview_window("float") {
            if is_up(&float) {
                let _ = float_hide(app);
            } else {
                let _ = show_float(&app).await;
            }
        } else {
            let _ = show_float(&app).await;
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
                    withdraw_small_window(&handle, "float");
                }
                None => {}
            }
            if announcing {
                if !handle.get_webview_window("done").is_some_and(|done| is_up(&done)) {
                    open_small_window(
                        &handle,
                        "done",
                        ShowTarget {
                            center: true,
                            focus: true,
                            restore_focus: false,
                            always_on_top: None,
                            only_if_hidden: true,
                            is_float: false,
                        },
                        None,
                    );
                }
            }
            // A refused link asks for a new one where the person is, not in the main window.
            if engine.renewal_waiting() {
                if let Some(renew) = handle.get_webview_window("renew").filter(|w| is_up(w)) {
                    let show_renew = renew.clone();
                    let _ = renew.run_on_main_thread(move || {
                        let _ = bring_up(&show_renew);
                        let _ = show_renew.set_focus();
                    });
                } else {
                    open_small_window(
                        &handle,
                        "renew",
                        ShowTarget {
                            center: true,
                            focus: true,
                            restore_focus: false,
                            always_on_top: None,
                            only_if_hidden: false,
                            is_float: false,
                        },
                        None,
                    );
                }
            }
            // What the browser sent that needs choosing, and repeats of what is already here.
            if let Some(url) = engine.sheet_waiting() {
                show_prompt(&handle, "pick", serde_json::Value::String(url), true);
            }
            let found = engine.duplicate_current();
            if !found.is_null() {
                show_prompt(&handle, "duplicate", found, false);
            } else if small_windows().is_pending("duplicate") {
                withdraw_small_window(&handle, "duplicate");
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
        .invoke_handler(tauri::generate_handler![engine_send, engine_call, float_toggle, float_hide, float_compact, float_pin, show_main, hide_main, minimise, done_hide, drag_file, quit, close_heard, popup_open, popup_hide, popup_fit, popup_ready, popup_painted, hotkeys_pause, update_call])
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
            watch_window(&window);
            // Only `main` is built at startup; `float`, `done`, and `POPUPS` are built lazily on first open.
            if !demo {
                start_tray(app.handle())?;
                #[cfg(windows)]
                listen_for_setup(app.handle());
                start_updates(app.handle());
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
            // Closing keeps downloads going in the notification area or quits, as chosen; until then it asks.
            // Quitting asks before interrupting any.
            if let tauri::RunEvent::WindowEvent { label, event: tauri::WindowEvent::CloseRequested { api, .. }, .. } = &event {
                if let (true, Some(engine)) = (label == "main", app.try_state::<Arc<Engine>>()) {
                    let choice = engine.on_close();
                    if choice == "tray" {
                        api.prevent_close();
                        if let Some(window) = app.get_webview_window("main") {
                            let _ = window.hide();
                        }
                    } else if choice == "ask" {
                        api.prevent_close();
                        ask_page(app, "close-choice");
                    } else if engine.downloading() {
                        api.prevent_close();
                        ask_page(app, "closing");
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
                if label == "main" && !WINDOWLESS.load(std::sync::atomic::Ordering::SeqCst) {
                    app.exit(0);
                }
            }
            // No window left, but only because all of them are being replaced. Quitting itself has a code.
            if let tauri::RunEvent::ExitRequested { code: None, api, .. } = &event {
                if WINDOWLESS.load(std::sync::atomic::Ordering::SeqCst) {
                    api.prevent_exit();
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

    /// Windows 11 draws its own border, corners and shadow around a window that can be minimised but
    /// not resized, which shows outside Syphon's rounded shape.
    #[test]
    fn no_small_window_gets_a_frame_from_windows() {
        let config: serde_json::Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let windows = config["app"]["windows"].as_array().unwrap();
        assert_eq!(windows.len(), 10);
        for window in windows {
            let label = window["label"].as_str().unwrap();
            for (key, wanted) in [("decorations", false), ("transparent", true), ("shadow", false)] {
                assert_eq!(window[key], wanted, "{label}: {key}");
            }
            if label != "main" {
                for key in ["resizable", "maximizable", "minimizable"] {
                    assert_eq!(window[key], false, "{label}: {key}");
                }
            }
        }
    }

    #[test]
    fn replaced_windows_come_back_with_what_they_showed() {
        let windows = SmallWindows::default();
        for label in ["offer", "pick", "add"] {
            windows.request_open(label, test_target(true), Some(serde_json::json!(label)));
            windows.finish_build(label, true);
            windows.mark_ready(label);
            windows.mark_painted(label);
        }
        // Newer content for one that is already up, and one still waiting for its first paint.
        windows.request_open("offer", test_target(false), Some(serde_json::json!("newer")));
        windows.request_open("duplicate", test_target(true), Some(serde_json::json!("repeat")));
        // Asked forward again without anything new to show.
        windows.request_open("pick", test_target(true), None);

        windows.hold(&["offer".into(), "pick".into()]);
        // Asked for and taken back while there are no windows.
        let held = windows.request_open("review", test_target(true), Some(serde_json::json!("group")));
        assert!(matches!(held, OpenPlan::Wait { schedule_timeout: false, .. }));
        windows.request_open("renew", test_target(true), None);
        windows.withdraw("renew");

        let mut back = windows.release();
        back.sort_by(|a, b| a.0.cmp(&b.0));
        let shown: Vec<_> = back.iter().map(|(label, _, content)| (label.as_str(), content.clone().unwrap())).collect();
        assert_eq!(shown, [("duplicate", serde_json::json!("repeat")), ("offer", serde_json::json!("newer")), ("pick", serde_json::json!("pick")), ("review", serde_json::json!("group"))]);
        // Closed ones stay closed, and every one is built again when next wanted.
        assert!(!windows.is_pending("duplicate"));
        for label in ["add", "offer"] {
            assert!(matches!(windows.request_open(label, test_target(true), None), OpenPlan::Build { .. }), "{label}");
        }
    }

    fn test_target(focus: bool) -> ShowTarget {
        ShowTarget {
            center: true,
            focus,
            restore_focus: !focus,
            always_on_top: None,
            only_if_hidden: false,
            is_float: false,
        }
    }

    #[test]
    fn small_window_is_built_once_across_concurrent_requests() {
        let windows = SmallWindows::default();
        assert_eq!(
            windows.request_open("add", test_target(true), Some(serde_json::json!("https://a"))),
            OpenPlan::Build { gen: 1 }
        );
        // Second concurrent open for the same label must not build again.
        assert_eq!(
            windows.request_open("add", test_target(true), Some(serde_json::json!("https://b"))),
            OpenPlan::Wait { gen: 1, schedule_timeout: false }
        );
        // Another label still builds independently.
        assert_eq!(
            windows.request_open("float", test_target(false), None),
            OpenPlan::Build { gen: 1 }
        );
    }

    #[test]
    fn queued_content_keeps_newest_value_until_page_is_ready() {
        let windows = SmallWindows::default();
        assert!(matches!(
            windows.request_open("add", test_target(true), Some(serde_json::json!("https://first"))),
            OpenPlan::Build { .. }
        ));
        assert!(matches!(
            windows.request_open("add", test_target(true), Some(serde_json::json!("https://second"))),
            OpenPlan::Wait { .. }
        ));
        let gen = windows.finish_build("add", true).expect("show should still be pending");
        assert!(matches!(
            windows.request_open("add", test_target(true), Some(serde_json::json!("https://third"))),
            OpenPlan::Wait { .. }
        ));
        assert_eq!(
            windows.mark_ready("add"),
            ReadyReply { pending: true, payload: serde_json::json!("https://third") }
        );
        // If another update arrives between popup_ready and first paint, deliver immediately while waiting for paint.
        assert_eq!(
            windows.request_open("add", test_target(true), Some(serde_json::json!("https://between"))),
            OpenPlan::EmitAndWait { gen, schedule_timeout: false, emit_content: serde_json::json!("https://between") }
        );
        assert_eq!(windows.mark_painted("add"), Some(ShowTicket { gen, target: test_target(true) }));
        // Once painted, subsequent opens deliver and show right away.
        assert_eq!(
            windows.request_open("add", test_target(true), Some(serde_json::json!("https://fourth"))),
            OpenPlan::ShowReady {
                emit_content: Some(serde_json::json!("https://fourth")),
                ticket: ShowTicket { gen: gen + 1, target: test_target(true) },
            }
        );
    }

    #[test]
    fn asking_again_and_again_does_not_put_off_the_fallback() {
        let windows = SmallWindows::default();
        windows.request_open("done", test_target(true), None);
        let gen = windows.finish_build("done", true).expect("show pending");
        // The engine's loop asks every 400 ms while the page has still said nothing.
        for _ in 0..7 {
            assert_eq!(windows.request_open("done", test_target(true), None), OpenPlan::Wait { gen, schedule_timeout: false });
        }
        assert!(windows.take_timeout_show("done", gen).is_some());
    }

    #[test]
    fn a_window_withdrawn_just_before_it_is_shown_stays_away() {
        let windows = SmallWindows::default();
        windows.request_open("offer", test_target(true), None);
        windows.finish_build("offer", true);
        let ticket = windows.mark_painted("offer").expect("show pending");
        assert!(windows.is_current("offer", ticket.gen));
        windows.withdraw("offer");
        assert!(!windows.is_current("offer", ticket.gen));
        // Asked for again before its page finished loading, it needs a fallback of its own.
        let again = SmallWindows::default();
        again.request_open("offer", test_target(true), None);
        again.finish_build("offer", true);
        again.withdraw("offer");
        assert!(matches!(again.request_open("offer", test_target(true), None), OpenPlan::Wait { schedule_timeout: true, .. }));
    }

    #[test]
    fn withdrawn_offer_never_appears_during_build_or_after_timeout() {
        let during_build = SmallWindows::default();
        let OpenPlan::Build { gen: g1 } = during_build.request_open("offer", test_target(true), Some(serde_json::json!({"offer": 1}))) else {
            panic!("expected Build");
        };
        during_build.withdraw("offer");
        assert_eq!(during_build.finish_build("offer", true), None);
        assert_eq!(during_build.mark_painted("offer"), None);
        assert_eq!(during_build.take_timeout_show("offer", g1), None);

        // Withdrawn after build while page is still loading: neither paint nor 3s fallback shows it.
        let while_loading = SmallWindows::default();
        let OpenPlan::Build { .. } = while_loading.request_open("offer", test_target(true), Some(serde_json::json!({"offer": 2}))) else {
            panic!("expected Build");
        };
        let g2 = while_loading.finish_build("offer", true).expect("show pending");
        while_loading.withdraw("offer");
        assert_eq!(while_loading.mark_ready("offer"), ReadyReply { pending: false, payload: serde_json::Value::Null });
        assert_eq!(while_loading.mark_painted("offer"), None);
        assert_eq!(while_loading.take_timeout_show("offer", g2), None);
    }
}
