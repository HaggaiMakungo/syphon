//! Chrome/Edge native messaging host. One request in, one reply out, then exit.
//! Port of Syphon.NativeHost/Program.cs (flow) and BrowserPipeClient (transport).

mod transport;

use serde::Deserialize;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use syphon_host::*;
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HostSettings {
    desktop_path: String,
    allowed_origins: Vec<String>,
    dotnet_root: Option<String>,
    pipe_name: Option<String>,
    desktop_arguments: Option<Vec<String>>,
    pipe_server_path: Option<String>,
}

/// Why a handoff failed. Only `Invalid` carries a message meant for the extension.
enum Failure {
    Invalid(String),
    /// Connection trouble: the receiver may simply not be running yet.
    Connection(io::Error),
    Other(String),
}
impl From<io::Error> for Failure {
    fn from(e: io::Error) -> Self {
        Failure::Connection(e)
    }
}

fn run() -> (i32, Option<Uuid>) {
    let mut request_id = None;
    match handoff(&mut request_id) {
        Ok(Some(reply)) => {
            let code = if matches!(reply.status.as_str(), "accepted" | "ready" | "removed" | "not_found" | "cancelled") { 0 } else { 1 };
            let _ = write_frame(&mut io::stdout().lock(), &reply);
            (code, request_id)
        }
        Ok(None) => (0, request_id),
        Err(failure) => {
            let (message, code) = match failure {
                Failure::Invalid(m) => (m, "InvalidDataException:80131501".to_string()),
                Failure::Connection(e) => ("Syphon could not confirm this handoff. Open the desktop app, then retry the same request from the extension.".into(), format!("IOException:{:08X}", e.raw_os_error().unwrap_or(0))),
                Failure::Other(kind) => ("Syphon could not confirm this handoff. Open the desktop app, then retry the same request from the extension.".into(), kind),
            };
            let reply = BrowserReply::unavailable(request_id.unwrap_or(Uuid::nil()), &message, code);
            let _ = write_frame(&mut io::stdout().lock(), &reply);
            (1, request_id)
        }
    }
}

fn handoff(request_id: &mut Option<Uuid>) -> Result<Option<BrowserReply>, Failure> {
    let started = Instant::now();
    let exe_dir = std::env::current_exe().ok().and_then(|p| p.parent().map(PathBuf::from)).unwrap_or_default();
    let settings_text = std::fs::read_to_string(exe_dir.join("host-settings.json")).map_err(|_| Failure::Invalid("Syphon browser connection is not configured.".into()))?;
    let settings: HostSettings = serde_json::from_str(&settings_text).map_err(|_| Failure::Other("JsonException:80131500".into()))?;
    let origin = std::env::args().nth(1);
    if !origin.as_ref().is_some_and(|o| settings.allowed_origins.iter().any(|a| a == o)) {
        return Err(Failure::Invalid("This browser extension is not allowed to connect to Syphon.".into()));
    }

    // The stdin read has its own 30 second budget; a blocked read must not hang the browser.
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(read_frame::<BrowserRequest>(&mut io::stdin().lock()));
    });
    let request = match rx.recv_timeout(Duration::from_secs(30)) {
        Err(_) => return Err(Failure::Other("TimeoutException:80131505".into())),
        Ok(Err(FrameError::Eof)) => return Ok(None),
        Ok(Err(FrameError::TooLarge)) => return Err(Failure::Invalid("Syphon browser message exceeds its size limit.".into())),
        Ok(Err(FrameError::Io(e))) => return Err(Failure::Connection(e)),
        Ok(Err(FrameError::Utf8)) => return Err(Failure::Other("DecoderFallbackException:80131500".into())),
        Ok(Err(FrameError::Json(_))) => return Err(Failure::Other("JsonException:80131500".into())),
        Ok(Ok(r)) => r,
    };
    *request_id = Some(request.request_id);
    validate(&request).map_err(|e| Failure::Invalid(e.0))?;

    let inspection = request.action == "media-inspect";
    let mut overall = Duration::from_secs(30);
    if inspection {
        overall = Duration::from_secs(70);
    }
    if request.show_options {
        overall = Duration::from_secs(11 * 60);
    }
    let deadline = started + overall;
    let pipe_name = match &settings.pipe_name {
        Some(n) => n.clone(),
        None => transport::default_pipe_name()?,
    };
    let expected = settings.pipe_server_path.clone().unwrap_or_else(|| settings.desktop_path.clone());
    let secs = Duration::from_secs;
    let first_timeout = if request.show_options { secs(600) } else if inspection { secs(45) } else { secs(3) };
    let first_connect = (inspection || request.show_options || settings.pipe_server_path.is_some()).then(|| secs(3));

    let first = send(&pipe_name, &request, first_timeout, deadline, first_connect, &expected);
    let reply = match first {
        Ok(r) => r,
        Err(Failure::Connection(_)) => {
            if settings.pipe_server_path.is_some() && settings.desktop_arguments.is_none() {
                return Err(Failure::Connection(io::Error::new(io::ErrorKind::Other, "Start Syphon before sending a download.")));
            }
            if !std::path::Path::new(&settings.desktop_path).exists() {
                return Err(Failure::Connection(io::Error::new(io::ErrorKind::NotFound, "The Syphon desktop app could not be found. Reconnect the browser integration.")));
            }
            start_desktop(&settings)?;
            let timeout = if request.show_options { secs(600) } else if inspection { secs(60) } else { secs(20) };
            let connect = settings.pipe_server_path.is_some().then(|| secs(15));
            send(&pipe_name, &request, timeout, deadline, connect, &expected)?
        }
        Err(other) => return Err(other),
    };
    Ok(Some(reply))
}

fn start_desktop(settings: &HostSettings) -> Result<(), Failure> {
    let mut command = Command::new(&settings.desktop_path);
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    if let Some(dir) = std::path::Path::new(&settings.desktop_path).parent() {
        command.current_dir(dir);
    }
    command.args(settings.desktop_arguments.iter().flatten()).arg("--background");
    if let Some(root) = &settings.dotnet_root {
        command.env("DOTNET_ROOT", root).env("DOTNET_ROOT_X64", root);
    }
    // The receiver must not inherit the browser's framed stdin/stdout or keep that port open.
    transport::make_std_handles_private();
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    command.spawn()?;
    Ok(())
}

/// Connect, verify the server, send, read the acknowledgment; retry I/O trouble until the deadline.
fn send(pipe: &str, request: &BrowserRequest, timeout: Duration, overall: Instant, connect: Option<Duration>, expected: &str) -> Result<BrowserReply, Failure> {
    let limit = (Instant::now() + timeout).min(overall);
    loop {
        match send_once(pipe, request, limit, connect, expected) {
            Ok(reply) => return Ok(reply),
            Err(Failure::Connection(e)) if e.kind() != io::ErrorKind::TimedOut && Instant::now() < limit => std::thread::sleep(Duration::from_millis(25)),
            Err(other) => return Err(other),
        }
    }
}

fn send_once(pipe: &str, request: &BrowserRequest, limit: Instant, connect: Option<Duration>, expected: &str) -> Result<BrowserReply, Failure> {
    let connect_by = connect.map_or(limit, |c| (Instant::now() + c).min(limit));
    let mut conn = transport::connect(pipe, connect_by, expected)?;
    let request = request.clone();
    let id = request.request_id;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let result = (|| -> Result<BrowserReply, Failure> {
            write_frame(&mut conn, &request)?;
            match read_frame::<BrowserReply>(&mut conn) {
                Ok(r) => Ok(r),
                Err(FrameError::Eof) => Err(Failure::Connection(io::Error::new(io::ErrorKind::UnexpectedEof, "Syphon closed the connection before acknowledging this request."))),
                Err(FrameError::Io(e)) => Err(Failure::Connection(e)),
                Err(FrameError::TooLarge) => Err(Failure::Invalid("Syphon browser message exceeds its size limit.".into())),
                Err(FrameError::Utf8) | Err(FrameError::Json(_)) => Err(Failure::Other("JsonException:80131500".into())),
            }
        })();
        let _ = tx.send(result);
    });
    let remaining = limit.saturating_duration_since(Instant::now());
    let reply = rx.recv_timeout(remaining).map_err(|_| Failure::Connection(io::Error::new(io::ErrorKind::TimedOut, "timed out")))??;
    if reply.version != 1 || reply.request_id != id {
        return Err(Failure::Invalid("Syphon returned an incompatible acknowledgment.".into()));
    }
    Ok(reply)
}

fn main() {
    let (code, _) = run();
    let _ = io::stdout().flush();
    std::process::exit(code);
}
