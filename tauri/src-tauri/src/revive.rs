//! Brings Syphon's windows back after WebView2, which draws everything inside them, crashes.
//! The windows are see-through, so without it they stay open but cannot be seen.

use std::time::{Duration, Instant};

/// More crashes than this within `SPAN` and replacing the windows is not helping.
const MOST: usize = 3;
const SPAN: Duration = Duration::from_secs(600);

#[derive(Debug, PartialEq)]
pub enum Verdict {
    /// About windows that have been replaced since, or that are being replaced now.
    Ignore,
    Replace,
    GiveUp,
}

/// Decides what a crash calls for. Every open window reports the same crash, so each is watched
/// under the generation it was built in and only the first report of a generation counts.
#[derive(Default)]
pub struct Crashes {
    generation: u64,
    recent: Vec<Instant>,
}

impl Crashes {
    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn reported(&mut self, generation: u64, now: Instant) -> Verdict {
        if generation != self.generation {
            return Verdict::Ignore;
        }
        self.generation += 1;
        self.recent.retain(|crash| now.duration_since(*crash) < SPAN);
        if self.recent.len() >= MOST {
            return Verdict::GiveUp;
        }
        self.recent.push(now);
        Verdict::Replace
    }

    /// The person asked for the windows again, which starts the count afresh.
    pub fn asked(&mut self) {
        self.recent.clear();
    }
}

/// Calls `crashed` when the process that runs all of WebView2, or the one that draws this window, is
/// gone. WebView2 restarts its other processes by itself.
#[cfg(windows)]
pub fn watch(window: &tauri::WebviewWindow, crashed: impl Fn() + Send + Sync + 'static) -> tauri::Result<()> {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED as WHOLE, COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED as PAGE,
    };
    let crashed = std::sync::Arc::new(crashed);
    window.with_webview(move |webview| {
        let heard = crashed.clone();
        let handler = webview2_com::ProcessFailedEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()) };
            let mut kind = Default::default();
            unsafe { args.ProcessFailedKind(&mut kind)? };
            if kind == WHOLE || kind == PAGE {
                heard();
            }
            Ok(())
        }));
        let mut token = 0;
        let watching = unsafe { webview.controller().CoreWebView2().and_then(|core| core.add_ProcessFailed(&handler, &mut token)) };
        // Nothing left to listen to: it crashed before it could be watched.
        if watching.is_err() {
            crashed();
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_crash_replaces_the_windows_once_however_many_report_it() {
        let (mut crashes, now) = (Crashes::default(), Instant::now());
        let built = crashes.generation();
        assert_eq!(crashes.reported(built, now), Verdict::Replace);
        assert_eq!(crashes.reported(built, now), Verdict::Ignore);
        assert_eq!(crashes.reported(built, now + Duration::from_secs(5)), Verdict::Ignore);
        // The new windows are watched too.
        assert_ne!(crashes.generation(), built);
        assert_eq!(crashes.reported(crashes.generation(), now + Duration::from_secs(60)), Verdict::Replace);
    }

    #[test]
    fn crashing_over_and_over_gives_up_until_asked() {
        let (mut crashes, now) = (Crashes::default(), Instant::now());
        for n in 0..3 {
            assert_eq!(crashes.reported(crashes.generation(), now + Duration::from_secs(n * 30)), Verdict::Replace);
        }
        let last = crashes.generation();
        assert_eq!(crashes.reported(last, now + Duration::from_secs(90)), Verdict::GiveUp);
        // The other windows' reports of that crash do not show the message again.
        assert_eq!(crashes.reported(last, now + Duration::from_secs(90)), Verdict::Ignore);
        crashes.asked();
        assert_eq!(crashes.reported(crashes.generation(), now + Duration::from_secs(95)), Verdict::Replace);
    }

    #[test]
    fn crashes_far_apart_never_add_up() {
        let (mut crashes, now) = (Crashes::default(), Instant::now());
        for n in 0..10 {
            assert_eq!(crashes.reported(crashes.generation(), now + Duration::from_secs(n * 301)), Verdict::Replace);
        }
    }
}
