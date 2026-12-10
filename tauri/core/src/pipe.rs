//! The named pipe the native host connects to, ported from `BrowserPipeServer`.
//! One request and one reply per connection, at most four at once, this user only.

use crate::Receiver;
use std::ffi::c_void;
use std::io;
use std::sync::Arc;
use std::time::Duration;
use syphon_host::transport::current_user_sid;
use syphon_host::{read_frame, write_frame, BrowserRequest, MAXIMUM_FRAME_BYTES};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use tokio::sync::Semaphore;
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::{timeout, timeout_at, Instant};
use tokio_util::sync::CancellationToken;
use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;

const CLIENTS: usize = 4;
const REQUEST_LIMIT: Duration = Duration::from_secs(15);
/// How long a person has to answer the options sheet.
const OPTIONS_LIMIT: Duration = Duration::from_secs(600);
/// How long to wait for the client to take its reply and hang up.
const LINGER: Duration = Duration::from_secs(5);

/// The C# app's pipe name with a suffix, so both apps can run side by side until the switch-over.
pub fn default_pipe_name() -> io::Result<String> {
    Ok(format!("{}.Rust", syphon_host::transport::default_pipe_name()?))
}

/// Owner and sole access: the current user. The native host checks the owner before it writes.
struct OwnerOnly(*mut c_void);

// An immutable block of memory, read by Windows when each instance is created.
unsafe impl Send for OwnerOnly {}
unsafe impl Sync for OwnerOnly {}

impl OwnerOnly {
    fn new() -> io::Result<Self> {
        let sid = current_user_sid()?;
        let text: Vec<u16> = format!("O:{sid}D:P(A;;GA;;;{sid})").encode_utf16().chain(Some(0)).collect();
        let mut descriptor = std::ptr::null_mut();
        // SAFETY: `text` is terminated, and `descriptor` receives an allocation freed on drop.
        if unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(text.as_ptr(), SDDL_REVISION_1, &mut descriptor, std::ptr::null_mut()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(descriptor))
    }

    /// A new instance of the pipe; `first` fails if anyone already has the name.
    fn instance(&self, path: &str, first: bool) -> io::Result<NamedPipeServer> {
        let mut attributes = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: self.0, bInheritHandle: 0 };
        // SAFETY: both structures outlive the call, which copies the descriptor.
        unsafe {
            ServerOptions::new()
                .first_pipe_instance(first)
                .reject_remote_clients(true)
                .max_instances(CLIENTS)
                .create_with_security_attributes_raw(path, (&raw mut attributes).cast())
        }
    }
}

impl Drop for OwnerOnly {
    fn drop(&mut self) {
        // SAFETY: allocated by the conversion in `new`.
        unsafe { LocalFree(self.0) };
    }
}

pub struct PipeServer {
    stopping: CancellationToken,
    listening: JoinHandle<()>,
}

impl PipeServer {
    /// Stops listening and drops any open connection.
    pub async fn close(self) {
        self.stopping.cancel();
        let _ = self.listening.await;
    }
}

/// Starts answering on `name`; an error means another program has it.
pub fn serve(name: &str, receiver: Arc<Receiver>) -> io::Result<PipeServer> {
    serve_within(name, receiver, REQUEST_LIMIT)
}

/// `serve` with a shorter wait, for tests.
#[doc(hidden)]
pub fn serve_within(name: &str, receiver: Arc<Receiver>, limit: Duration) -> io::Result<PipeServer> {
    let path = format!(r"\\.\pipe\{name}");
    let security = OwnerOnly::new()?;
    let first = security.instance(&path, true)?;
    let stopping = CancellationToken::new();
    let listening = tokio::spawn(listen(path, security, first, receiver, limit, stopping.clone()));
    Ok(PipeServer { stopping, listening })
}

async fn listen(path: String, security: OwnerOnly, first: NamedPipeServer, receiver: Arc<Receiver>, limit: Duration, stopping: CancellationToken) {
    let slots = Arc::new(Semaphore::new(CLIENTS));
    let mut clients = JoinSet::new();
    let mut ready = Some(first);
    loop {
        while clients.try_join_next().is_some() {}
        let slot = tokio::select! {
            _ = stopping.cancelled() => break,
            slot = slots.clone().acquire_owned() => slot,
        };
        let Ok(slot) = slot else { break };
        let pipe = match ready.take().map_or_else(|| security.instance(&path, false), Ok) {
            Ok(pipe) => pipe,
            Err(_) => {
                tokio::time::sleep(Duration::from_millis(25)).await;
                continue;
            }
        };
        let connected = tokio::select! {
            _ = stopping.cancelled() => break,
            connected = pipe.connect() => connected,
        };
        if connected.is_err() {
            continue;
        }
        let (receiver, stopping) = (receiver.clone(), stopping.clone());
        // Its own task, so a failure in one request cannot stop the listener.
        clients.spawn(async move {
            let _slot = slot;
            tokio::select! {
                _ = stopping.cancelled() => {}
                _ = answer(pipe, &receiver, limit) => {}
            }
        });
    }
    while clients.join_next().await.is_some() {}
}

/// One frame in, one frame out. Anything else, or taking too long, just closes the connection.
async fn answer(mut pipe: NamedPipeServer, receiver: &Receiver, limit: Duration) -> Option<()> {
    let started = Instant::now();
    let mut deadline = started + limit;
    let request: BrowserRequest = timeout_at(deadline, read(&mut pipe)).await.ok()??;
    if request.show_options {
        deadline = started + OPTIONS_LIMIT;
    }
    let reply = timeout_at(deadline, receiver.handle(request)).await.ok()?;
    let mut frame = Vec::new();
    write_frame(&mut frame, &reply).ok()?;
    timeout_at(deadline, pipe.write_all(&frame)).await.ok()?.ok()?;
    // Closing at once could cut off a write still on its way.
    let _ = timeout(LINGER, pipe.read(&mut [0u8; 1])).await;
    Some(())
}

async fn read(pipe: &mut NamedPipeServer) -> Option<BrowserRequest> {
    let mut frame = vec![0u8; 4];
    pipe.read_exact(&mut frame).await.ok()?;
    let length = u32::from_le_bytes(frame[..4].try_into().ok()?) as usize;
    if length == 0 || length > MAXIMUM_FRAME_BYTES {
        return None;
    }
    frame.resize(4 + length, 0);
    pipe.read_exact(&mut frame[4..]).await.ok()?;
    read_frame(&mut frame.as_slice()).ok()
}
