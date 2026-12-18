//! What the floating window shows: ports `Floating/FloatingTransferList.cs`.

use chrono::{DateTime, Utc};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use syphon_coordinator::{State, Task};
use uuid::Uuid;

/// Samples of speed kept for each row: the last thirty seconds.
const HISTORY: usize = 60;
const GLOW_MS: i64 = 8000;
const LEAVE_MS: i64 = 600;

pub fn size(bytes: u64) -> String {
    let (b, mb) = (bytes as f64, 1024.0 * 1024.0);
    if b >= mb * 1024.0 {
        format!("{:.2} GB", b / (mb * 1024.0))
    } else if b >= mb {
        format!("{:.0} MB", b / mb)
    } else {
        format!("{:.0} KB", b / 1024.0)
    }
}

pub fn speed(bytes_per_second: f64) -> String {
    let mb = 1024.0 * 1024.0;
    if bytes_per_second >= mb || bytes_per_second < 1.0 {
        format!("{:.1} MB/s", bytes_per_second / mb)
    } else {
        format!("{:.0} KB/s", bytes_per_second / 1024.0)
    }
}

#[derive(Serialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Active,
    Queued,
    Paused,
    Retrying,
    Failed,
    Done,
}

impl Kind {
    pub fn of(state: State) -> Kind {
        match state {
            State::Queued => Kind::Queued,
            State::Paused | State::Cancelled => Kind::Paused,
            State::RetryWaiting => Kind::Retrying,
            State::Failed => Kind::Failed,
            State::Completed => Kind::Done,
            _ => Kind::Active,
        }
    }
}

#[derive(Serialize, Clone, Copy)]
#[serde(rename_all = "camelCase")]
enum Action {
    None,
    RetryNow,
    Retry,
    Restart,
    /// Opens the popup that gets a new link.
    Renew,
}

#[derive(Serialize)]
struct Problem {
    icon: &'static str,
    title: &'static str,
    text: String,
    line: String,
    action: Action,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Row {
    id: Uuid,
    name: String,
    kind: Kind,
    fraction: f64,
    state: String,
    headline: String,
    meta: String,
    problem: Option<Problem>,
    history: Vec<f64>,
    just_done: bool,
    leaving: bool,
    restart_required: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Summary {
    speed: String,
    active: usize,
    queued: usize,
    attention: usize,
    all_done: bool,
    finished_count: usize,
    finished_size: String,
}

#[derive(Serialize)]
struct Finished {
    id: Uuid,
    name: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    rows: Vec<Row>,
    summary: Summary,
    newly_finished: Vec<Finished>,
}

/// Turns the coordinator's tasks into rows. Remembers only what is local to the window.
pub struct List {
    since: DateTime<Utc>,
    hidden: HashSet<Uuid>,
    finished_seen: HashMap<Uuid, DateTime<Utc>>,
    tally: HashMap<Uuid, u64>,
    histories: HashMap<Uuid, Vec<f64>>,
    was_all_done: bool,
}

impl List {
    pub fn new(since: DateTime<Utc>) -> List {
        List { since, hidden: HashSet::new(), finished_seen: HashMap::new(), tally: HashMap::new(), histories: HashMap::new(), was_all_done: false }
    }

    /// Takes a row off this window only; the download itself is untouched.
    pub fn hide(&mut self, id: Uuid) {
        self.hidden.insert(id);
    }

    pub fn restore(&mut self, id: Uuid) {
        self.hidden.remove(&id);
    }

    pub fn update(&mut self, tasks: &[Task], now: DateTime<Utc>) -> Snapshot {
        let unfinished = tasks.iter().filter(|t| !matches!(t.state, State::Completed | State::Cancelled) && !self.hidden.contains(&t.id)).count();
        // A new batch after "all done" starts a new tally.
        if self.was_all_done && unfinished > 0 {
            self.tally.clear();
        }

        let (mut rows, mut newly_finished) = (Vec::new(), Vec::new());
        let mut total_speed = 0.0;
        for task in tasks {
            if task.state == State::Cancelled {
                continue;
            }
            let (mut is_new, mut age) = (false, 0);
            if task.state == State::Completed {
                if !time(&task.finished_at).is_some_and(|finished| finished >= self.since) {
                    continue;
                }
                is_new = !self.finished_seen.contains_key(&task.id);
                let seen = *self.finished_seen.entry(task.id).or_insert(now);
                if is_new {
                    self.tally.insert(task.id, task.total.unwrap_or(task.received));
                }
                age = (now - seen).num_milliseconds();
                if age >= GLOW_MS + LEAVE_MS {
                    continue;
                }
            } else {
                self.finished_seen.remove(&task.id);
            }
            if self.hidden.contains(&task.id) {
                continue;
            }

            let kind = Kind::of(task.state);
            let history = self.histories.entry(task.id).or_default();
            let sample = if kind == Kind::Active { task.bytes_per_second.max(0.0) } else { 0.0 };
            history.push(sample);
            if history.len() > HISTORY {
                history.remove(0);
            }
            total_speed += sample;

            let mut row = describe(task, now);
            row.history = history.clone();
            row.just_done = kind == Kind::Done && age < GLOW_MS;
            row.leaving = kind == Kind::Done && age >= GLOW_MS;
            if is_new {
                newly_finished.push(Finished { id: row.id, name: row.name.clone() });
            }
            rows.push(row);
        }

        let all_done = !self.tally.is_empty() && unfinished == 0;
        self.was_all_done = all_done;
        let count = |wanted: Kind| rows.iter().filter(|r| r.kind == wanted).count();
        let summary = Summary {
            speed: speed(total_speed),
            active: count(Kind::Active),
            queued: count(Kind::Queued),
            attention: rows.iter().filter(|r| r.problem.is_some()).count(),
            all_done,
            finished_count: self.tally.len(),
            finished_size: size(self.tally.values().sum()),
        };
        Snapshot { rows, summary, newly_finished }
    }
}

fn time(saved: &Option<String>) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(saved.as_deref()?).ok().map(|t| t.with_timezone(&Utc))
}

fn describe(task: &Task, now: DateTime<Utc>) -> Row {
    let kind = Kind::of(task.state);
    let total = task.total.or(task.estimated_total).unwrap_or(0);
    let fraction = match kind {
        Kind::Done => 1.0,
        _ if total > 0 => (task.received as f64 / total as f64).clamp(0.0, 1.0),
        _ => 0.0,
    };
    let percent = format!("{}%", (fraction * 100.0).floor() as u32);
    let approximate = if task.total.is_none() && total > 0 { "~" } else { "" };
    let progress = if total > 0 {
        format!("{} of {approximate}{} \u{b7} {percent}", size(task.received), size(total))
    } else {
        format!("{} downloaded", size(task.received))
    };
    let problem = match kind {
        Kind::Retrying => Some(waiting(task, now)),
        Kind::Failed => Some(failure(task)),
        _ => None,
    };
    let state = match kind {
        Kind::Done => "Done".into(),
        Kind::Queued => "Queued".into(),
        Kind::Retrying => "Retrying".into(),
        Kind::Failed => "Failed".into(),
        _ if total > 0 => percent,
        _ => "\u{2026}".into(),
    };
    let headline = match &problem {
        Some(problem) => problem.title.to_string(),
        None => match task.state {
            State::Downloading => speed(task.bytes_per_second),
            State::Starting => "Connecting\u{2026}".into(),
            State::Pausing => "Pausing\u{2026}".into(),
            State::Assembling => "Assembling\u{2026}".into(),
            State::Publishing => "Saving\u{2026}".into(),
            State::Completed => "Completed".into(),
            State::Queued => "Queued".into(),
            _ => "Paused".into(),
        },
    };
    let meta = match (&problem, kind) {
        (Some(problem), _) => problem.line.clone(),
        (None, Kind::Done) => format!("Finished \u{b7} {}", size(task.total.unwrap_or(task.received))),
        // The engine's own message explains a scheduled wait better than "free slot" would.
        (None, Kind::Queued) if task.message.starts_with("Waiting for the scheduled") => task.message.clone(),
        (None, Kind::Queued) if total > 0 => format!("{approximate}{} \u{b7} waiting for a free slot", size(total)),
        (None, Kind::Queued) => "Waiting for a free slot".into(),
        _ => progress,
    };
    let name = task.destination.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    Row { id: task.id, name, kind, fraction, state, headline, meta, problem, history: Vec::new(), just_done: false, leaving: false, restart_required: task.restart_required }
}

fn kept(task: &Task) -> &'static str {
    if task.received > 0 && !task.restart_required { " Your downloaded parts are kept." } else { "" }
}

fn waiting(task: &Task, now: DateTime<Utc>) -> Problem {
    let seconds = time(&task.retry_at).map_or(0, |at| ((at - now).num_milliseconds() as f64 / 1000.0).ceil().max(0.0) as u64);
    let busy = task.diagnostic.as_deref().is_some_and(|d| d == "HTTP 429" || d.starts_with("HTTP 5"));
    let (title, cause) = if busy { ("Server busy", "The server is busy.") } else { ("Connection lost", "The server stopped responding.") };
    Problem {
        icon: "net",
        title,
        text: format!("{cause} Syphon will try again in {seconds} s.{}", kept(task)),
        line: format!("{title} \u{b7} retrying in {seconds} s"),
        action: Action::RetryNow,
    }
}

/// A stopped file that only a new link can carry on.
pub(crate) fn link_expired(task: &Task) -> bool {
    task.media_format.is_none() && task.state == State::Failed && failure(task).icon == "expired"
}

/// The site answered with a web page where the file should have been.
pub(crate) fn sent_page(task: &Task) -> bool {
    task.diagnostic.as_deref() == Some("Browser returned a page instead of a file")
}

/// `NeedsFreshBrowserLink`: a browser download whose link the site no longer honours.
fn needs_fresh_link(task: &Task) -> bool {
    !task.restart_required
        && (task.requires_browser_context || task.browser_request_id.is_some())
        && matches!(task.diagnostic.as_deref(), Some("HTTP 401" | "HTTP 403" | "HTTP 404" | "HTTP 410" | "Browser returned a page instead of a file"))
}

/// `DownloadRecovery.Describe`: what happened, what to do, and what can help.
fn recovery(code: &str, restart_required: bool) -> (&'static str, &'static str, Action) {
    let retry = if restart_required { Action::Restart } else { Action::Retry };
    match code {
        "http-401" | "http-403" | "account-required" | "bot-check" => ("The source needs permission or the saved link has expired.", "Open the original page, sign in if needed, then send a fresh link with Syphon This. Enable browser sign-in in the extension when the site requires it.", Action::None),
        "http-404" | "http-410" | "unavailable" => ("This item is no longer available at the saved link.", "Check the original page. If the item is still available, send a new link with Syphon This.", Action::None),
        "http-429" => ("The site is limiting download requests.", "Wait before retrying. Reduce simultaneous downloads if the site keeps limiting requests.", Action::Retry),
        "network" | "server" => ("The connection was interrupted or the server is unavailable.", "Check your internet connection, then retry. Saved parts will be reused when the source supports it.", retry),
        "disk-full" => ("The destination disk is full.", "Free space on the destination drive, then retry. Keep the saved partial files in place.", retry),
        "file-permission" => ("Syphon cannot write to the destination folder.", "Check that the drive is connected and the folder allows writing. Close apps using the file, then retry.", Action::Retry),
        "tls" => ("The site's secure connection could not be verified.", "Check your system clock and whether the site opens securely in your browser, then retry.", Action::Retry),
        "format-unavailable" => ("The selected quality is no longer available.", "Open the original video page and refresh Syphon This. Choose one of the available qualities and send it again.", Action::None),
        "protected-media" => ("This item uses protected playback.", "Syphon cannot download DRM-protected media. Use the site's supported playback or offline options.", Action::None),
        "unsupported-page" | "extractor-runtime" => ("Syphon could not resolve this page to a downloadable video.", "Check for a Syphon update, then try an individual video page with Syphon This.", Action::None),
        "integrity" => ("The downloaded data did not pass verification.", "Restart this item to fetch a fresh copy. A file that failed verification has not been published.", Action::Restart),
        _ if restart_required => ("This download needs a fresh start.", "Its saved parts cannot safely be reused. Restart this item; completed playlist items will stay unchanged.", Action::Restart),
        _ => ("Syphon could not finish this download.", "Check your connection, the original page and the destination folder, then retry.", Action::Retry),
    }
}

fn failure(task: &Task) -> Problem {
    let code = task.failure_code.as_deref().unwrap_or_default();
    // Older histories stored the category in the diagnostic.
    let category = match (&task.failure_code, task.diagnostic.as_deref()) {
        (Some(code), _) => code.clone(),
        (None, Some(d)) if d.starts_with("HTTP ") => format!("http-{}", &d[5..]),
        (None, Some(d)) if d.starts_with("Network:") => "network".into(),
        (None, Some(d)) if d.starts_with("Tool:") => d.rfind("Category: ").map(|i| d[i + 10..].to_string()).unwrap_or_default(),
        _ => String::new(),
    };
    let (summary, next, mut action) = recovery(&category, task.restart_required);
    if task.restart_required {
        action = Action::Restart;
    }

    if code == "bot-check" && task.spotify_track.is_some() {
        return Problem {
            icon: "alert",
            title: "Download failed",
            text: "YouTube is limiting downloads from your connection. Wait a few hours, then try again.".into(),
            line: "YouTube is limiting downloads".into(),
            action: if task.restart_required { Action::Restart } else { Action::Retry },
        };
    }

    if matches!(code, "http-401" | "http-403" | "account-required" | "bot-check") || needs_fresh_link(task) {
        let saved = if task.received > 0 { " Your downloaded parts are still saved." } else { "" };
        if sent_page(task) {
            return Problem {
                icon: "expired",
                title: "Web page, not a file",
                text: format!("The site returned a web page instead of the file. Reopen the download page in your browser, sign in if needed, and send the file's own link to Syphon again.{saved}"),
                line: "The site sent a web page \u{b7} get the file's own link".into(),
                action: Action::Renew,
            };
        }
        return Problem {
            icon: "expired",
            title: "Link expired",
            text: format!("The saved link no longer gives Syphon access to this file. Reopen the download page in your browser, sign in if needed, and send the same direct link to Syphon again.{saved}"),
            line: if task.media_format.is_none() { "Link expired \u{b7} refresh it to carry on" } else { "Link expired \u{b7} send it again from your browser" }.into(),
            // A video's page gives a new link by itself when it is sent again.
            action: if task.media_format.is_none() { Action::Renew } else { Action::None },
        };
    }
    if matches!(code, "network" | "server") {
        return Problem {
            icon: "net",
            title: "Connection lost",
            text: format!("{summary} Check your internet connection, then retry.{}", kept(task)),
            line: "Connection lost \u{b7} retry when you're back online".into(),
            action: if matches!(action, Action::Retry) { Action::RetryNow } else { action },
        };
    }
    if code == "disk-full" {
        let drive = match task.destination.components().next() {
            Some(std::path::Component::Prefix(prefix)) => prefix.as_os_str().to_string_lossy().into_owned(),
            _ => "the drive".into(),
        };
        let missing = task.total.or(task.estimated_total).map(|total| total.saturating_sub(task.received)).filter(|m| *m > 0);
        let (text, line) = match missing {
            Some(missing) => (format!("{drive} needs {} more to finish this file.", size(missing)), format!("Disk full \u{b7} {drive} needs {} more", size(missing))),
            None => (format!("{drive} is full."), format!("Disk full \u{b7} free up space on {drive}")),
        };
        return Problem { icon: "disk", title: "Not enough space", text: format!("{text} Free up space, then retry.{}", kept(task)), line, action };
    }
    let title = match code {
        "http-404" | "http-410" | "unavailable" => "File unavailable",
        "http-429" => "Server busy",
        "file-permission" => "Can't save here",
        "tls" => "Connection not secure",
        "format-unavailable" => "Quality unavailable",
        "protected-media" => "Protected media",
        "integrity" => "Verification failed",
        _ => "Download failed",
    };
    Problem { icon: "alert", title, text: format!("{summary} {next}"), line: summary.into(), action }
}

/// What the floating window should do by itself.
#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Cue {
    Show,
    Hide,
}

/// Looks, at 400 ms apart, that a finished batch waits before the window goes: long enough to see it
/// is done when no completion window says so, and next to none once that window has been closed.
const LINGER: u32 = 10;

/// Brings the window up when a download starts and takes it away once all of them are done with.
#[derive(Default)]
pub struct Presence {
    running: HashSet<Uuid>,
    /// Downloads that ran and are not finished yet: paused and failed ones keep the window.
    held: HashSet<Uuid>,
    /// Looks since nothing was left, while a window that came up for work is still to be put away.
    idle: Option<u32>,
}

impl Presence {
    /// `announcing` is whether the completion window still has something to say.
    pub fn update(&mut self, tasks: &[Task], announcing: bool) -> Option<Cue> {
        use State::{Assembling, Downloading, Pausing, Publishing, Queued, RetryWaiting, Starting};
        let running: HashSet<Uuid> = tasks.iter().filter(|t| matches!(t.state, Queued | Starting | Downloading | Pausing | RetryWaiting | Assembling | Publishing)).map(|t| t.id).collect();
        // Only one that starts brings it back after it was closed; the next try of a retry does not.
        let started = running.iter().any(|id| !self.running.contains(id));
        self.held.extend(running.iter());
        self.held.retain(|id| tasks.iter().any(|t| t.id == *id && !matches!(t.state, State::Completed | State::Cancelled)));
        self.running = running;
        if started {
            self.idle = Some(0);
            return Some(Cue::Show);
        }
        let waited = self.idle.as_mut()?;
        if !self.held.is_empty() {
            *waited = 0;
        } else if announcing {
            *waited = LINGER;
        } else if *waited >= LINGER {
            self.idle = None;
            return Some(Cue::Hide);
        } else {
            *waited += 1;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{DateTime, Duration, Utc};
    use serde_json::{json, Value};
    use syphon_coordinator::{State, Task};
    use uuid::Uuid;

    const KB: u64 = 1024;
    const MB: u64 = 1024 * 1024;
    const GB: u64 = 1024 * MB;

    fn start() -> DateTime<Utc> {
        "2026-12-09T12:00:00Z".parse().unwrap()
    }

    fn after(ms: i64) -> DateTime<Utc> {
        start() + Duration::milliseconds(ms)
    }

    fn task(name: &str, state: State, received: u64, total: u64) -> Task {
        let mut task: Task = serde_json::from_value(json!({ "Id": Uuid::new_v4(), "Url": "https://example.test/f", "Destination": format!("D:\\Downloads\\{name}"), "PartPath": ".x.part" })).unwrap();
        (task.state, task.received, task.committed, task.total) = (state, received, received, (total > 0).then_some(total));
        task
    }

    fn once(tasks: &[Task]) -> Value {
        serde_json::to_value(List::new(start()).update(tasks, start())).unwrap()
    }

    fn view(list: &mut List, tasks: &[Task], at: i64) -> Value {
        serde_json::to_value(list.update(tasks, after(at))).unwrap()
    }

    fn row(task: &Task) -> Value {
        once(std::slice::from_ref(task))["rows"][0].clone()
    }

    fn count(view: &Value) -> usize {
        view["rows"].as_array().unwrap().len()
    }

    fn done(name: &str, size: u64, finished: i64) -> Task {
        let mut task = task(name, State::Completed, size, size);
        task.finished_at = Some(after(finished).to_rfc3339());
        task
    }

    fn failed(name: &str, code: &str, received: u64, total: u64) -> Task {
        let mut task = task(name, State::Failed, received, total);
        task.failure_code = Some(code.into());
        task
    }

    #[test]
    fn a_downloading_row_shows_percent_speed_and_sizes() {
        let mut running = task("a.iso", State::Downloading, 3 * GB, 4 * GB);
        running.bytes_per_second = 8.5 * MB as f64;
        let row = row(&running);
        assert_eq!((&row["name"], &row["kind"], &row["state"]), (&json!("a.iso"), &json!("active"), &json!("75%")));
        assert_eq!((&row["headline"], &row["meta"], &row["fraction"]), (&json!("8.5 MB/s"), &json!("3.00 GB of 4.00 GB \u{b7} 75%"), &json!(0.75)));
    }

    #[test]
    fn queued_and_paused_rows_say_so() {
        let queued = row(&task("q.mkv", State::Queued, 0, 2 * GB));
        assert_eq!((&queued["kind"], &queued["state"], &queued["meta"]), (&json!("queued"), &json!("Queued"), &json!("2.00 GB \u{b7} waiting for a free slot")));
        let paused = row(&task("p.zip", State::Paused, GB, 4 * GB));
        assert_eq!((&paused["kind"], &paused["headline"], &paused["state"]), (&json!("paused"), &json!("Paused"), &json!("25%")));
    }

    #[test]
    fn earlier_finishes_and_cancelled_downloads_are_not_listed() {
        let view = once(&[done("old.zip", MB, -3_600_000), task("gone.zip", State::Cancelled, 0, 0)]);
        assert_eq!((count(&view), &view["summary"]["finishedCount"]), (0, &json!(0)));
    }

    #[test]
    fn a_finished_download_glows_leaves_then_drops_off() {
        let mut list = List::new(start());
        let running = task("a.iso", State::Downloading, MB, 2 * MB);
        view(&mut list, std::slice::from_ref(&running), 0);
        let mut finished = running.clone();
        (finished.state, finished.received, finished.finished_at) = (State::Completed, 2 * MB, Some(after(1000).to_rfc3339()));
        let tasks = [finished];

        let first = view(&mut list, &tasks, 1000);
        assert_eq!((&first["rows"][0]["kind"], &first["rows"][0]["justDone"], &first["newlyFinished"][0]["name"]), (&json!("done"), &json!(true), &json!("a.iso")));
        let later = view(&mut list, &tasks, 8500);
        assert_eq!((later["newlyFinished"].as_array().unwrap().len(), &later["rows"][0]["justDone"]), (0, &json!(true)));
        assert_eq!(view(&mut list, &tasks, 9200)["rows"][0]["leaving"], true);
        assert_eq!(count(&view(&mut list, &tasks, 9700)), 0);
    }

    #[test]
    fn all_done_keeps_a_tally_until_new_work_arrives() {
        let mut list = List::new(start());
        let finished = done("a.iso", 2 * GB, 1000);
        assert_eq!(view(&mut list, std::slice::from_ref(&finished), 1000)["summary"]["allDone"], true);
        let gone = view(&mut list, std::slice::from_ref(&finished), 20_000);
        assert_eq!((count(&gone), &gone["summary"]["finishedCount"], &gone["summary"]["finishedSize"]), (0, &json!(1), &json!("2.00 GB")));
        let again = view(&mut list, &[finished, task("b.iso", State::Downloading, 0, MB)], 30_000);
        assert_eq!((&again["summary"]["allDone"], &again["summary"]["finishedCount"]), (&json!(false), &json!(0)));
    }

    #[test]
    fn a_hidden_row_stays_gone_stays_counted_and_can_come_back() {
        let mut list = List::new(start());
        let tasks = [done("a.iso", MB, 0), task("b.iso", State::Paused, 0, MB)];
        view(&mut list, &tasks, 0);
        list.hide(tasks[0].id);
        list.hide(tasks[1].id);
        view(&mut list, &tasks, 1000);
        let hidden = view(&mut list, &tasks, 2000);
        assert_eq!((count(&hidden), &hidden["summary"]["finishedCount"], &hidden["summary"]["allDone"]), (0, &json!(1), &json!(true)));
        list.restore(tasks[1].id);
        assert_eq!(count(&view(&mut list, &tasks, 3000)), 1);
    }

    #[test]
    fn a_retry_wait_counts_down_and_offers_retry_now() {
        let mut lost = task("a.iso", State::RetryWaiting, MB, 2 * MB);
        (lost.retry_at, lost.diagnostic) = (Some(after(11_400).to_rfc3339()), Some("Network: ConnectionError".into()));
        let row_ = row(&lost);
        let problem = &row_["problem"];
        assert_eq!((&row_["kind"], &problem["title"], &problem["action"]), (&json!("retrying"), &json!("Connection lost"), &json!("retryNow")));
        assert_eq!(problem["line"], "Connection lost \u{b7} retrying in 12 s");
        assert!(problem["text"].as_str().unwrap().contains("downloaded parts are kept"));

        let mut busy = task("b.iso", State::RetryWaiting, 0, 0);
        (busy.retry_at, busy.diagnostic) = (Some(after(5000).to_rfc3339()), Some("HTTP 429".into()));
        let problem = row(&busy)["problem"].clone();
        assert_eq!(problem["title"], "Server busy");
        assert!(!problem["text"].as_str().unwrap().contains("downloaded parts are kept"));
    }

    #[test]
    fn a_refused_link_is_expired_and_offers_no_retry() {
        let problem = row(&failed("a.zip", "http-403", MB, 2 * MB))["problem"].clone();
        assert_eq!((&problem["title"], &problem["icon"], &problem["action"]), (&json!("Link expired"), &json!("expired"), &json!("renew")));
        assert_eq!(problem["line"], "Link expired \u{b7} refresh it to carry on");

        let mut browser = failed("b.zip", "http-404", 0, 0);
        (browser.diagnostic, browser.browser_request_id) = (Some("HTTP 404".into()), Some(Uuid::new_v4()));
        assert_eq!(row(&browser)["problem"]["title"], "Link expired");
        let mut plain = failed("c.zip", "http-404", 0, 0);
        plain.diagnostic = Some("HTTP 404".into());
        assert_eq!(row(&plain)["problem"]["title"], "File unavailable");
    }

    #[test]
    fn a_web_page_instead_of_the_file_is_not_called_an_expired_link() {
        let mut page = failed("setup.exe", "account-required", 0, 0);
        page.diagnostic = Some("Browser returned a page instead of a file".into());
        let problem = row(&page)["problem"].clone();
        assert_eq!((&problem["title"], &problem["action"]), (&json!("Web page, not a file"), &json!("renew")));
        assert_eq!(problem["line"], "The site sent a web page \u{b7} get the file's own link");
        assert!(problem["text"].as_str().unwrap().starts_with("The site returned a web page instead of the file."), "{problem}");
        // The popup that takes a new link still opens for it.
        assert!(link_expired(&page));
    }

    #[test]
    fn bot_check_on_non_spotify_matches_account_required() {
        let mut acct = failed("video.mp4", "account-required", 0, 0);
        acct.media_format = Some("mp4".into());
        let mut bot = failed("video.mp4", "bot-check", 0, 0);
        bot.media_format = Some("mp4".into());
        assert_eq!(row(&bot)["problem"], row(&acct)["problem"]);
        assert_eq!(row(&bot)["problem"]["title"], "Link expired");
    }

    #[test]
    fn single_spotify_track_bot_check_shows_limit_message_not_sign_in() {
        let mut bot = failed("The Band - Solo.mp3", "bot-check", 0, 0);
        bot.media_format = Some("mp3".into());
        bot.spotify_track = Some(serde_json::from_value(json!({
            "Title": "Solo",
            "Artist": "The Band",
            "DurationMs": 10000,
            "Artwork": ""
        })).unwrap());
        let problem = row(&bot)["problem"].clone();
        assert_eq!(problem["text"], "YouTube is limiting downloads from your connection. Wait a few hours, then try again.");
        assert_eq!(problem["action"], "retry");
        assert!(!problem["text"].as_str().unwrap().to_lowercase().contains("sign in"));
        assert!(!link_expired(&bot));
    }

    #[test]
    fn a_full_disk_says_how_much_is_missing() {
        let problem = row(&failed("a.mkv", "disk-full", GB, 3 * GB))["problem"].clone();
        assert_eq!((&problem["title"], &problem["line"], &problem["action"]), (&json!("Not enough space"), &json!("Disk full \u{b7} D: needs 2.00 GB more"), &json!("retry")));
        assert_eq!(row(&failed("b.mkv", "disk-full", 0, 0))["problem"]["line"], "Disk full \u{b7} free up space on D:");
    }

    #[test]
    fn other_failures_offer_what_can_help() {
        assert_eq!(row(&failed("a.mp4", "protected-media", 0, 0))["problem"]["action"], "none");
        let broken = row(&failed("b.mp4", "integrity", 0, 0))["problem"].clone();
        assert_eq!((&broken["title"], &broken["action"]), (&json!("Verification failed"), &json!("restart")));
        let network = row(&failed("c.mp4", "network", 0, 0))["problem"].clone();
        assert_eq!((&network["title"], &network["action"]), (&json!("Connection lost"), &json!("retryNow")));
    }

    #[test]
    fn the_summary_counts_and_the_history_keeps_sixty_samples() {
        let mut first = task("a", State::Downloading, 0, MB);
        first.bytes_per_second = 2.0 * MB as f64;
        let mut second = task("b", State::Starting, 0, 0);
        second.bytes_per_second = MB as f64;
        let view = once(&[first.clone(), second, task("c", State::Queued, 0, 0), failed("d", "network", 0, 0), task("e", State::Paused, 0, 0)]);
        let summary = &view["summary"];
        assert_eq!((&summary["active"], &summary["queued"], &summary["attention"], &summary["speed"]), (&json!(2), &json!(1), &json!(1), &json!("3.0 MB/s")));

        let mut list = List::new(start());
        let mut last = Value::Null;
        for i in 1..=70 {
            first.bytes_per_second = f64::from(i);
            last = self::view(&mut list, std::slice::from_ref(&first), i64::from(i) * 500);
        }
        let history = last["rows"][0]["history"].as_array().unwrap();
        assert_eq!((history.len(), &history[0], &history[59]), (60, &json!(11.0), &json!(70.0)));
    }

    #[test]
    fn the_window_comes_for_a_start_and_leaves_when_all_are_done_with() {
        let mut presence = Presence::default();
        let mut a = task("a.iso", State::Paused, 0, MB);
        let looks = |presence: &mut Presence, tasks: &[Task], announcing: bool| (0..=LINGER).filter_map(|_| presence.update(tasks, announcing)).collect::<Vec<_>>();
        // Paused since last time: nothing has started.
        assert_eq!(looks(&mut presence, std::slice::from_ref(&a), false), []);

        a.state = State::Downloading;
        assert_eq!(presence.update(std::slice::from_ref(&a), false), Some(Cue::Show));
        // Waiting to retry, paused and failed downloads keep it, and do not bring it back once closed.
        for state in [State::RetryWaiting, State::Downloading, State::Paused, State::Failed] {
            a.state = state;
            assert_eq!(looks(&mut presence, std::slice::from_ref(&a), false), [], "{state:?}");
        }
        a.state = State::Queued;
        assert_eq!(presence.update(std::slice::from_ref(&a), false), Some(Cue::Show));

        // It stays while the completion window is up, then goes at the next look.
        a.state = State::Completed;
        assert_eq!(looks(&mut presence, std::slice::from_ref(&a), true), []);
        assert_eq!(presence.update(std::slice::from_ref(&a), false), Some(Cue::Hide));
        assert_eq!(looks(&mut presence, std::slice::from_ref(&a), false), []);

        // Without that window it lingers first. A removed download is done with too.
        a.state = State::Downloading;
        presence.update(std::slice::from_ref(&a), false);
        let gone: Vec<Option<Cue>> = (0..=LINGER).map(|_| presence.update(&[], false)).collect();
        assert_eq!((gone.iter().position(|cue| *cue == Some(Cue::Hide)), gone.len()), (Some(LINGER as usize), LINGER as usize + 1));
    }

    #[test]
    fn sizes_and_speeds_use_readable_units() {
        assert_eq!([size(840 * MB), size((1.2 * GB as f64) as u64), size(12 * KB)], ["840 MB", "1.20 GB", "12 KB"]);
        assert_eq!([speed(340.0 * KB as f64), speed(0.0)], ["340 KB/s", "0.0 MB/s"]);
    }
}
