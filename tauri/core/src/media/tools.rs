//! Finding and running FFmpeg, FFprobe, yt-dlp and Node.js: `MediaToolResolver`,
//! `MediaProcessJob`, `MediaToolException` and `MediaTools.RunAsync`.

use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use syphon_engine::{DownloadError, Failure};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio_util::sync::CancellationToken;

const OUTPUT_LIMIT: usize = 2 * 1024 * 1024;
const LINE_LIMIT: u64 = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    Ffmpeg,
    Ffprobe,
    YtDlp,
    Node,
}

impl fmt::Display for Tool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Tool::Ffmpeg => "ffmpeg",
            Tool::Ffprobe => "ffprobe",
            Tool::YtDlp => "yt-dlp",
            Tool::Node => "node",
        })
    }
}

/// Where tools are looked for, in the order the C# development build uses.
#[derive(Debug, Clone)]
pub struct Lookup {
    pub directory: Option<PathBuf>,
    /// The app's own folder; every ancestor's `.tools\media` is searched too.
    pub base: PathBuf,
    /// The usual install folders.
    pub fixed: Vec<PathBuf>,
    pub path: Vec<PathBuf>,
}

impl Lookup {
    pub fn from_environment() -> Self {
        Self {
            directory: std::env::var_os("SYPHON_MEDIA_DIRECTORY").map(PathBuf::from),
            base: std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_path_buf)).unwrap_or_default(),
            fixed: if cfg!(windows) { vec![PathBuf::from(r"C:\ffmpeg\bin"), PathBuf::from(r"C:\Program Files\nodejs")] } else { Vec::new() },
            path: std::env::var_os("PATH").map(|path| std::env::split_paths(&path).collect()).unwrap_or_default(),
        }
    }

    pub fn find(&self, tool: Tool) -> Result<PathBuf, String> {
        let file = format!("{tool}{}", std::env::consts::EXE_SUFFIX);
        let bundled = self.base.join("tools");
        let local = self.base.ancestors().map(|parent| parent.join(".tools").join("media"));
        self.directory
            .iter()
            .chain(std::iter::once(&bundled))
            .chain(std::iter::once(&self.base))
            .chain(&self.fixed)
            .cloned()
            .chain(local)
            .chain(self.path.iter().cloned())
            .map(|folder| PathBuf::from(folder.to_string_lossy().trim_matches('"')))
            .filter(|folder| !folder.as_os_str().is_empty())
            .map(|folder| folder.join(&file))
            .find(|candidate| candidate.is_file())
            .and_then(|found| std::path::absolute(found).ok())
            .ok_or_else(|| match tool {
                Tool::YtDlp => "Video page support needs yt-dlp. Run install-youtube.ps1 in the Syphon folder.".into(),
                Tool::Node => "YouTube support needs Node.js 22 or later. Install it or place node.exe on PATH.".into(),
                _ => format!("{tool} is required for media processing. Install FFmpeg and FFprobe, or set SYPHON_MEDIA_DIRECTORY to their folder."),
            })
    }
}

/// A tool that did not finish its job. Holds only fixed text, never the tool's own words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaError {
    pub tool: Tool,
    pub exit_code: Option<i32>,
    pub category: String,
    pub message: String,
}

impl MediaError {
    fn new(tool: Tool, category: &str, message: impl Into<String>) -> Self {
        Self { tool, exit_code: None, category: category.into(), message: message.into() }
    }

    pub fn transient(&self) -> bool {
        matches!(self.category.as_str(), "network" | "server")
    }

    /// Whether the tool ran and the site refused it for a reason that a sign-in can cause.
    pub(crate) fn may_be_the_sign_in(&self) -> bool {
        self.exit_code.is_some() && matches!(self.category.as_str(), "unclassified" | "unsupported-page" | "format-unavailable" | "unavailable" | "account-required" | "http-401" | "http-403" | "http-404")
    }

    pub fn diagnostic(&self) -> Option<String> {
        self.exit_code.map(|code| format!("Tool: {} · Exit code: {code} · Category: {}", self.tool, self.category))
    }

    pub fn into_download_error(self) -> DownloadError {
        let failure = if self.category == "cancelled" { Failure::Cancelled } else { Failure::MediaTool };
        let (transient, diagnostic) = (self.transient(), self.diagnostic());
        DownloadError { transient, diagnostic, code: Some(self.category), ..DownloadError::new(failure, self.message) }
    }
}

impl fmt::Display for MediaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for MediaError {}

/// `MediaErrorClassifier`: watches passing output and keeps only which known failure it showed.
#[derive(Default)]
pub struct Classifier {
    tail: String,
    found: Option<(&'static str, &'static str, u8)>,
}

impl Classifier {
    pub fn observe(&mut self, chunk: &str) {
        let text = format!("{}{chunk}", self.tail).to_lowercase();
        let skip = text.chars().count().saturating_sub(1024);
        self.tail = text.chars().skip(skip).collect();
        let has = |words: &[&str]| words.iter().any(|word| text.contains(word));
        let mut set = |category, message, rank| {
            if self.found.is_none_or(|(_, _, held)| rank >= held) {
                self.found = Some((category, message, rank));
            }
        };
        if has(&["http error 500", "http error 502", "http error 503", "http error 504", "server returned 5"]) {
            set("server", "The media server is temporarily unavailable. Resume to try again later.", 2);
        }
        if has(&["timed out", "timeout", "connection reset", "connection refused", "unable to resolve", "name resolution", "getaddrinfo failed", "connection aborted", "connection broken", "remote end closed", "network is unreachable", "incomplete read", "incompleteread", "temporary failure in name resolution"]) {
            set("network", "The media connection failed or timed out. Check your connection, then resume to try again.", 3);
        }
        if has(&["certificate verify failed", "certificate verification failed"]) {
            set("tls", "The media server certificate could not be verified. Check your system clock and the site's certificate.", 4);
        }
        for (code, category, message) in [
            (401, "http-401", "The media server returned HTTP 401 and requires permission. Check access on the original site."),
            (403, "http-403", "The media server returned HTTP 403 and refused access. Refresh the source link; if it persists, check access on the original site."),
            (404, "http-404", "The media server returned HTTP 404. This resource is no longer available at that link."),
            (410, "http-410", "The media server returned HTTP 410. This resource is no longer available at that link."),
            (429, "http-429", "The media server returned HTTP 429 (too many requests). Wait before trying again."),
        ] {
            if has(&[&format!("http error {code}"), &format!("http {code}"), &format!("server returned {code}")]) {
                set(category, message, 5);
            }
        }
        if has(&["unsupported url", "no suitable extractor", "unable to extract"]) {
            set("unsupported-page", "This page could not be resolved to a downloadable video. Use an individual video link or update the video extractor.", 6);
        }
        if has(&["requested format is not available", "no video formats found", "no formats found"]) {
            set("format-unavailable", "The requested media quality is unavailable. Open New download, refresh the video menu and choose an available quality.", 6);
        }
        if has(&["signature solving failed", "challenge solving failed", "n challenge", "no supported javascript runtime", "javascript runtime could not", "ejs challenge", "ejs scripts"]) {
            set("extractor-runtime", "The video's player challenge could not be processed. Update yt-dlp and check the JavaScript runtime in Settings.", 7);
        }
        if has(&["video unavailable", "video has been removed", "not available in your country", "copyright"]) {
            set("unavailable", "This video is unavailable or restricted at the source. Check its availability on the original site.", 8);
        }
        if has(&["sign in", "sign-in", "login required", "private video", "members-only", "premium-only", "confirm your age"]) {
            set("account-required", "The source requires sign-in, account access or browser verification. Open it in your browser, check access, then send it again with browser sign-in enabled in the Syphon extension.", 9);
        }
        if has(&["not a bot"]) {
            set("bot-check", "The source requires sign-in, account access or browser verification. Open it in your browser, check access, then send it again with browser sign-in enabled in the Syphon extension.", 10);
        }
        if has(&["drm protected", "drm-protected", "protected by drm"]) {
            set("protected-media", "This media uses protected playback, which Syphon does not support.", 11);
        }
        if has(&["permission denied", "access is denied", "read-only file system"]) {
            set("file-permission", "The media tool cannot write its output. Check the destination folder's permissions and available access.", 12);
        }
        if has(&["no space left on device", "not enough space on the disk", "disk full"]) {
            set("disk-full", "The destination disk is full. Free space before resuming the download.", 13);
        }
    }

    pub fn failure(&self, tool: Tool, exit_code: i32) -> MediaError {
        let (category, message) = match self.found {
            Some((category, message, _)) => (category, message.to_string()),
            None => ("unclassified", format!("{tool} stopped with exit code {exit_code}. No recognized error was reported. Check the source on its website and update the media tools before retrying.")),
        };
        MediaError { tool, exit_code: Some(exit_code), category: category.into(), message }
    }
}

/// Closing the job (the app exiting or crashing included) ends the tool and everything it started.
#[cfg(windows)]
mod job {
    use std::os::windows::io::{FromRawHandle, OwnedHandle, AsRawHandle};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };

    pub fn attach(child: &tokio::process::Child) -> std::io::Result<OwnedHandle> {
        let process = child.raw_handle().ok_or_else(|| std::io::Error::other("the process has already exited"))?;
        // SAFETY: the handle returned by CreateJobObjectW is owned here, and the information
        // passed matches its declared class and size.
        unsafe {
            let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if handle.is_null() {
                return Err(std::io::Error::last_os_error());
            }
            let job = OwnedHandle::from_raw_handle(handle);
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            if SetInformationJobObject(job.as_raw_handle(), JobObjectExtendedLimitInformation, std::ptr::from_ref(&limits).cast(), size_of_val(&limits) as u32) == 0
                || AssignProcessToJobObject(job.as_raw_handle(), process) == 0
            {
                return Err(std::io::Error::last_os_error());
            }
            Ok(job)
        }
    }
}

async fn classify(mut errors: impl AsyncRead + Unpin, classifier: &mut Classifier) -> std::io::Result<()> {
    let mut buffer = [0; 4096];
    loop {
        let count = errors.read(&mut buffer).await?;
        if count == 0 {
            return Ok(());
        }
        classifier.observe(&String::from_utf8_lossy(&buffer[..count]));
    }
}

/// All of the output, or `None` once it passes the limit.
async fn collect(mut output: impl AsyncRead + Unpin) -> std::io::Result<Option<String>> {
    let (mut all, mut buffer) = (Vec::new(), [0; 4096]);
    loop {
        let count = output.read(&mut buffer).await?;
        if count == 0 {
            return Ok(Some(String::from_utf8_lossy(&all).into_owned()));
        }
        if all.len() + count > OUTPUT_LIMIT {
            return Ok(None);
        }
        all.extend_from_slice(&buffer[..count]);
    }
}

async fn each_line(output: impl AsyncRead + Unpin, lines: &mut (dyn FnMut(&str) + Send)) -> std::io::Result<Option<String>> {
    let (mut output, mut line) = (BufReader::new(output), Vec::new());
    loop {
        line.clear();
        if (&mut output).take(LINE_LIMIT).read_until(b'\n', &mut line).await? == 0 {
            return Ok(Some(String::new()));
        }
        lines(String::from_utf8_lossy(&line).trim_end_matches(['\r', '\n']));
    }
}

fn spawn(path: &Path, args: &[String]) -> std::io::Result<Child> {
    let mut command = Command::new(path);
    command.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    command.spawn()
}

/// Runs a tool without a shell. Output is returned, or handed to `lines` as it arrives; errors are
/// only classified. Cancelling, the time limit and dropping the future all end the whole process tree.
pub async fn run(
    path: &Path,
    tool: Tool,
    args: &[String],
    mut lines: Option<Box<dyn FnMut(&str) + Send>>,
    cancel: &CancellationToken,
    limit: Duration,
) -> Result<String, MediaError> {
    let start_failed = || MediaError::new(tool, "unclassified", "Media tool could not be started.");
    if cancel.is_cancelled() {
        return Err(MediaError::new(tool, "cancelled", "Cancelled."));
    }
    let mut child = spawn(path, args).map_err(|_| start_failed())?;
    #[cfg(windows)]
    let job = job::attach(&child).map_err(|_| start_failed())?;
    let (Some(output), Some(errors)) = (child.stdout.take(), child.stderr.take()) else { return Err(start_failed()) };
    let mut classifier = Classifier::default();
    let finished = {
        let output = async {
            let read = match &mut lines {
                Some(lines) => each_line(output, lines.as_mut()).await,
                None => collect(output).await,
            };
            // Too much output ends the join at once, so the tool is stopped rather than waited for.
            match read {
                Ok(Some(text)) => Ok(text),
                Ok(None) => Err(MediaError::new(tool, "unclassified", "Media inspection exceeded its response limit.")),
                Err(_) => Err(start_failed()),
            }
        };
        let errors = async { classify(errors, &mut classifier).await.map_err(|_| start_failed()) };
        let status = async { child.wait().await.map_err(|_| start_failed()) };
        tokio::select! {
            joined = async { tokio::try_join!(output, errors, status) } => joined,
            _ = cancel.cancelled() => Err(MediaError::new(tool, "cancelled", "Cancelled.")),
            _ = tokio::time::sleep(limit) => Err(MediaError::new(tool, "timeout", "Media job exceeded its 12-hour processing limit.")),
        }
    };
    match finished {
        Ok((text, (), status)) if status.success() => Ok(text),
        Ok((_, (), status)) => Err(classifier.failure(tool, status.code().unwrap_or(-1))),
        Err(error) => {
            #[cfg(windows)]
            drop(job);
            let _ = child.kill().await;
            Err(error)
        }
    }
}
