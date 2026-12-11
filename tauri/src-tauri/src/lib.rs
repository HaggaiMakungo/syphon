mod bridge;
mod settings;
mod sheets;

use bridge::{Engine, Offers};
use std::sync::Arc;
use std::time::Duration;
use tauri::{Emitter, Manager};

/// One message from the page; the reply goes back as an `engine` event.
#[tauri::command]
async fn engine_send(line: String, app: tauri::AppHandle) -> Result<(), String> {
    let engine = app.try_state::<Arc<Engine>>().ok_or("The download engine is not running.")?.inner().clone();
    app.emit("engine", engine.handle(&line).await).map_err(|e| e.to_string())
}

/// Set when the browser wanted the window before it existed, so it does not start minimised.
static WANTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Shows the window and gives it the keyboard.
fn bring_forward(app: &tauri::AppHandle) {
    match app.get_webview_window("main") {
        Some(window) => {
            let _ = window.unminimize();
            let _ = window.show();
            let _ = window.set_focus();
        }
        None => WANTED.store(true, std::sync::atomic::Ordering::SeqCst),
    }
}

/// The pipe the native host sends browser downloads to, kept open until the app exits.
#[cfg(windows)]
struct Handoff(std::sync::Mutex<Option<syphon_coordinator::PipeServer>>);

#[cfg(windows)]
fn start_handoff(app: &tauri::AppHandle, engine: &Engine) -> Result<(), String> {
    let name = match std::env::var("SYPHON_BROWSER_PIPE") {
        Ok(name) if !name.trim().is_empty() => name.trim().to_string(),
        _ => syphon_coordinator::default_pipe_name().map_err(|e| e.to_string())?,
    };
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

/// Opens the coordinator and keeps the page's list current.
fn start_engine(app: &tauri::AppHandle) -> tauri::Result<()> {
    let data = match std::env::var_os("SYPHON_SPIKE_DATA") {
        Some(dir) => dir.into(),
        None => app.path().local_data_dir()?.join("SyphonSpike"),
    };
    let downloads = match std::env::var_os("SYPHON_SPIKE_DOWNLOADS") {
        Some(dir) => dir.into(),
        None => app.path().download_dir()?.join("Syphon Spike"),
    };
    // If this fails, adding a download reports why.
    let _ = std::fs::create_dir_all(&downloads);
    let (page, window) = (app.clone(), app.clone());
    let offers = Offers::new(move |line| { let _ = page.emit("engine", line); }, move || bring_forward(&window));
    let mut engine = tauri::async_runtime::block_on(Engine::open(&data.join("store"), downloads, Arc::new(offers)));
    if let Err(reason) = start_handoff(app, &engine) {
        engine.notice = Some(format!("Browser handoff is off: {reason}"));
    }
    // Owned by the window, so it stays on top of it until answered.
    let owner = app.clone();
    engine.pick_folder = Some(Box::new(move |start| {
        let mut dialog = rfd::AsyncFileDialog::new().set_title("Choose default download folder").set_directory(start);
        if let Some(window) = owner.get_webview_window("main") {
            dialog = dialog.set_parent(&window);
        }
        let picked = dialog.pick_folder();
        Box::pin(async move { picked.await.map(|folder| folder.path().to_path_buf()) })
    }));
    let engine = Arc::new(engine);
    app.manage(engine.clone());
    let handle = app.clone();
    std::thread::spawn(move || {
        let mut last = serde_json::Value::Null;
        loop {
            let rows = engine.rows();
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
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![engine_send])
        .setup(|app| {
            // Demo mode (screenshots, CI): mock data and no engine. The window is built here, not from
            // config, so the flag can be injected before the page script runs.
            let demo = std::env::var_os("SYPHON_DEMO").is_some();
            let config = app.config().app.windows[0].clone();
            let mut builder = tauri::WebviewWindowBuilder::from_config(app.handle(), &config)?;
            // Before the window, so no message arrives early.
            if !demo {
                start_engine(app.handle())?;
            }
            if demo {
                builder = builder.initialization_script("window.__SYPHON_DEMO = true;");
            }
            let window = builder.build()?;
            // How the native host starts the app: out of the way until something needs an answer.
            if std::env::args().any(|a| a == "--background") && !WANTED.load(std::sync::atomic::Ordering::SeqCst) {
                let _ = window.minimize();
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
}
