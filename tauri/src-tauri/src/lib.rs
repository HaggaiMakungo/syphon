use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{ChildStdin, Command, Stdio};
use std::sync::Mutex;
use tauri::{Emitter, Manager, State};

/// Write end of the .NET engine sidecar (newline-delimited JSON in, same out).
struct Sidecar(Mutex<Option<ChildStdin>>);

#[tauri::command]
fn sidecar_send(line: String, state: State<Sidecar>) -> Result<(), String> {
    let mut guard = state.0.lock().map_err(|e| e.to_string())?;
    let stdin = guard.as_mut().ok_or("The download engine is not running.")?;
    writeln!(stdin, "{}", line.replace(['\r', '\n'], " ")).map_err(|e| e.to_string())?;
    stdin.flush().map_err(|e| e.to_string())
}

/// Spike lookup: SYPHON_SIDECAR, else walk up from the exe to a repo's artifacts/sidecar.
fn find_sidecar() -> Option<PathBuf> {
    if let Ok(path) = std::env::var("SYPHON_SIDECAR") {
        return Some(PathBuf::from(path));
    }
    let mut dir = std::env::current_exe().ok()?;
    while dir.pop() {
        let candidate = dir.join("artifacts").join("sidecar").join("Syphon.Sidecar.exe");
        if candidate.exists() {
            return Some(candidate);
        }
    }
    None
}

fn start_sidecar(app: &tauri::AppHandle) -> Option<ChildStdin> {
    let exe = find_sidecar()?;
    let mut command = Command::new(&exe);
    command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    // The repo pins .NET 10 in .tools; a shipped build would bundle its own runtime.
    let mut root = exe.clone();
    while root.pop() {
        let tools = root.join(".tools").join("dotnet");
        if tools.exists() {
            command.env("DOTNET_ROOT", tools);
            break;
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = command.spawn().ok()?;
    let stdin = child.stdin.take()?;
    let stdout = child.stdout.take()?;
    let handle = app.clone();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            let _ = handle.emit("sidecar", line);
        }
        let _ = child.wait();
    });
    Some(stdin)
}

pub fn run() {
    tauri::Builder::default()
        .manage(Sidecar(Mutex::new(None)))
        .invoke_handler(tauri::generate_handler![sidecar_send])
        .setup(|app| {
            // Demo mode (screenshots, CI): mock data and no engine. The window is built here, not from
            // config, so the flag can be injected before the page script runs.
            let demo = std::env::var_os("SYPHON_DEMO").is_some();
            let config = app.config().app.windows[0].clone();
            let mut builder = tauri::WebviewWindowBuilder::from_config(app.handle(), &config)?;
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
            if !demo {
                let stdin = start_sidecar(app.handle());
                *app.state::<Sidecar>().0.lock().unwrap() = stdin;
            }
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running Syphon");
}
