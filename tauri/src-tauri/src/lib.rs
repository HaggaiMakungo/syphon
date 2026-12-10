mod bridge;

use bridge::Engine;
use std::sync::Arc;
use std::time::Duration;
use tauri::{Emitter, Manager};

/// One message from the page; the reply goes back as an `engine` event.
#[tauri::command]
async fn engine_send(line: String, app: tauri::AppHandle) -> Result<(), String> {
    let engine = app.try_state::<Arc<Engine>>().ok_or("The download engine is not running.")?.inner().clone();
    app.emit("engine", engine.handle(&line).await).map_err(|e| e.to_string())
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
    let engine = Arc::new(tauri::async_runtime::block_on(Engine::open(&data.join("store"), downloads)));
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
                if let Some(engine) = app.try_state::<Arc<Engine>>() {
                    tauri::async_runtime::block_on(engine.close());
                }
            }
        });
}
