//! The popup for a download whose link expired: what it shows, and the new link it waits for.

use crate::float;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use syphon_coordinator::{read_preview, url_filename, AcceptError, BrowserDownload, Coordinator, Fresh, RequestContext, State, Task, LINK_CANNOT_RESUME, LINK_DIFFERENT, LINK_NOT_SAME};
use tokio_util::sync::CancellationToken;
use url::Url;
use uuid::Uuid;

/// How long the popup takes the next download before new ones behave as usual again.
const WAIT: Duration = Duration::from_secs(15 * 60);
/// The native host gives up on a captured download after twenty seconds.
const CLAIM_LIMIT: Duration = Duration::from_secs(15);

const OTHER_FILE: &str = "That was a different file, so it was added on its own.";

/// A new link that works but cannot carry the saved progress over.
#[derive(Clone)]
struct Held {
    link: Url,
    context: Option<RequestContext>,
    name: String,
    size: Option<u64>,
    request_id: Option<Uuid>,
    page: Option<String>,
}

enum Phase {
    Expired,
    Waiting,
    Checking,
    Cannot(Held),
    Unsure(Held),
}

fn abandon(phase: Phase) -> Option<Held> {
    match phase {
        Phase::Unsure(held) if held.request_id.is_some() => Some(held),
        _ => None,
    }
}

struct Renewal {
    task: Uuid,
    phase: Phase,
    since: Instant,
    note: String,
    cancel: CancellationToken,
    /// Changes whenever the person does something, so a slow check knows it is no longer wanted.
    turn: u64,
}

/// What became of a new link.
enum Outcome {
    /// It is this download's now, or is being held for the person to decide.
    Taken,
    NotMine,
}

#[derive(Default)]
pub struct Renewals {
    coordinator: Mutex<Option<Coordinator>>,
    folder: Mutex<Option<Arc<dyn Fn() -> PathBuf + Send + Sync>>>,
    /// Tells the person something went wrong.
    say: Mutex<Option<Box<dyn Fn(String) + Send + Sync>>>,
    current: Mutex<Option<Renewal>>,
    /// Downloads the person has just asked to carry on, with what they had then.
    asked: Mutex<HashMap<Uuid, u64>>,
    show: AtomicBool,
}

/// `name` without the " (2)" a second copy is given, in one case.
fn plain(name: &str) -> String {
    let (stem, end) = name.rfind('.').map_or((name, ""), |dot| name.split_at(dot));
    let stem = match stem.rfind(" (") {
        Some(at) if stem.ends_with(')') && stem[at + 2..stem.len() - 1].parse::<u32>().is_ok() => &stem[..at],
        _ => stem,
    };
    format!("{stem}{end}").to_lowercase()
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn host(link: &str) -> String {
    Url::parse(link).ok().and_then(|u| u.host_str().map(String::from)).unwrap_or_default()
}

/// A page that can be opened in the browser.
fn web_page(page: &str) -> Option<String> {
    Url::parse(page).ok().filter(|u| matches!(u.scheme(), "http" | "https")).map(String::from)
}

/// The page the download came from, when a browser said.
fn page(task: &Task) -> Option<String> {
    web_page(task.extra.get("SourcePage")?.as_str()?)
}

/// Whether `name` and `link` look like the file this download was after.
fn same_name(task: &Task, name: &str, link: &Url) -> bool {
    let old = Url::parse(&task.url).ok().map(|u| url_filename(&u));
    plain(name) == plain(&file_name(&task.destination)) || old.is_some_and(|old| plain(&url_filename(link)) == plain(&old))
}

impl Renewals {
    pub fn attach(&self, coordinator: Coordinator, folder: Arc<dyn Fn() -> PathBuf + Send + Sync>, say: impl Fn(String) + Send + Sync + 'static) {
        *self.coordinator.lock().unwrap_or_else(|e| e.into_inner()) = Some(coordinator);
        *self.folder.lock().unwrap_or_else(|e| e.into_inner()) = Some(folder);
        *self.say.lock().unwrap_or_else(|e| e.into_inner()) = Some(Box::new(say));
    }

    fn coordinator(&self) -> Option<Coordinator> {
        self.coordinator.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn folder(&self) -> PathBuf {
        self.folder.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map_or_else(PathBuf::new, |get| get())
    }

    fn keep_as_other(&self, held: Held, folder: Option<&Path>) -> Result<(), String> {
        let Some(coordinator) = self.coordinator() else { return Ok(()) };
        let folder = folder.map(Path::to_path_buf).unwrap_or_else(|| self.folder());
        let download = BrowserDownload {
            request_id: held.request_id.unwrap_or_else(Uuid::new_v4),
            url: held.link.to_string(),
            folder,
            filename: Some(held.name).filter(|n| !n.is_empty()),
            context: held.context,
            source_page: held.page.as_deref().and_then(web_page),
            categorize: true,
            ..BrowserDownload::default()
        };
        coordinator.accept(download).map(drop).map_err(|e| match e {
            AcceptError::Rejected(message) | AcceptError::Unavailable(message) => message,
        })
    }

    /// Keeps a browser's file nobody decided about. The browser has already let go of it, so a
    /// failure has to be said.
    fn keep_abandoned(&self, held: Held) {
        let name = held.name.clone();
        if let Err(error) = self.keep_as_other(held, None) {
            if let Some(say) = self.say.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                say(format!("\"{name}\" from your browser could not be added: {error}"));
            }
        }
    }

    fn current(&self) -> MutexGuard<'_, Option<Renewal>> {
        self.current.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn task(&self, id: Uuid) -> Option<Task> {
        self.coordinator()?.get(id)
    }

    /// Opens the popup on this download. Another one being waited for is given up.
    pub fn open(&self, task: Uuid) {
        let abandoned = {
            let mut current = self.current();
            if current.as_ref().is_none_or(|r| r.task != task) {
                let abandoned = current.take().and_then(|old| {
                    old.cancel.cancel();
                    abandon(old.phase)
                });
                *current = Some(Renewal { task, phase: Phase::Expired, since: Instant::now(), note: String::new(), cancel: CancellationToken::new(), turn: 0 });
                abandoned
            } else {
                None
            }
        };
        self.show.store(true, Ordering::SeqCst);
        if let Some(held) = abandoned {
            self.keep_abandoned(held);
        }
    }

    /// The person pressed Resume: if the site now refuses the link, the popup is for them.
    pub fn asked(&self, task: Uuid) {
        if let Some(record) = self.task(task) {
            self.asked.lock().unwrap_or_else(|e| e.into_inner()).insert(task, record.received);
        }
    }

    /// Whether the popup should come forward, having opened the one a refused Resume asks for.
    pub fn waiting_to_show(&self) -> bool {
        let refused: Vec<Uuid> = {
            let mut asked = self.asked.lock().unwrap_or_else(|e| e.into_inner());
            let mut refused = Vec::new();
            asked.retain(|id, had| match self.task(*id) {
                Some(task) if float::link_expired(&task) => {
                    refused.push(*id);
                    false
                }
                // It is moving, or has stopped for another reason: nothing to ask about.
                Some(task) => !matches!(task.state, State::Completed | State::Paused | State::Failed | State::Cancelled) && task.received <= *had,
                None => false,
            });
            refused
        };
        if let Some(id) = refused.last() {
            self.open(*id);
        }
        self.show.swap(false, Ordering::SeqCst)
    }

    /// What the popup shows; null closes it.
    pub fn view(&self) -> Value {
        let (shown, abandoned) = {
            let mut current = self.current();
            let Some(renewal) = current.as_ref() else { return Value::Null };
            let task = self.task(renewal.task);
            let over = matches!(renewal.phase, Phase::Expired | Phase::Waiting) && renewal.since.elapsed() > WAIT;
            if let Some(task) = task.filter(|t| !over && t.state != State::Completed) {
                let (state, held) = match &renewal.phase {
                    Phase::Expired => ("expired", None),
                    Phase::Waiting => ("waiting", None),
                    Phase::Checking => ("checking", None),
                    Phase::Cannot(held) => ("cannot", Some(held)),
                    Phase::Unsure(held) => ("unsure", Some(held)),
                };
                let value = json!({
                    "state": state,
                    "task": task.id,
                    "name": file_name(&task.destination),
                    "saved": task.committed,
                    "total": task.total,
                    "page": page(&task),
                    "host": host(&task.url),
                    "webPage": float::sent_page(&task),
                    "note": renewal.note,
                    "link": held.map(|h| json!({ "name": h.name, "size": h.size, "host": h.link.host_str() })),
                });
                (Some(value), None)
            } else {
                let abandoned = current.take().and_then(|old| {
                    old.cancel.cancel();
                    abandon(old.phase)
                });
                (None, abandoned)
            }
        };
        if let Some(held) = abandoned {
            self.keep_abandoned(held);
        }
        shown.unwrap_or(Value::Null)
    }

    /// Changes the open popup, stopping any check under way.
    fn change(&self, change: impl FnOnce(&mut Renewal)) -> Option<(Uuid, u64)> {
        let mut current = self.current();
        let renewal = current.as_mut()?;
        renewal.cancel.cancel();
        renewal.cancel = CancellationToken::new();
        renewal.turn += 1;
        renewal.note.clear();
        change(renewal);
        Some((renewal.task, renewal.turn))
    }

    /// The original page to open; from then on the popup is waiting for the file.
    pub fn wait(&self) -> Option<String> {
        let mut abandoned = None;
        let task = self.change(|r| {
            let prev = std::mem::replace(&mut r.phase, Phase::Waiting);
            abandoned = abandon(prev);
            r.since = Instant::now();
        })?.0;
        if let Some(held) = abandoned {
            self.keep_abandoned(held);
        }
        page(&self.task(task)?)
    }

    pub fn close(&self) {
        let abandoned = {
            let mut current = self.current();
            current.take().and_then(|renewal| {
                renewal.cancel.cancel();
                abandon(renewal.phase)
            })
        };
        if let Some(held) = abandoned {
            self.keep_abandoned(held);
        }
    }

    /// A link typed into the popup.
    pub async fn paste(&self, link: &str) {
        let Ok(url) = Url::parse(link.trim()) else {
            self.change(|r| r.note = "Paste a fresh HTTP or HTTPS file link.".into());
            return;
        };
        let name = url_filename(&url);
        self.check(Fresh { link: url, name, context: None, request_id: None, page: None }, true).await;
    }

    /// A file the browser is sending: the download it continues, if the popup is waiting for one.
    pub async fn claim(&self, fresh: Fresh) -> Option<Uuid> {
        let task = {
            let current = self.current();
            let renewal = current.as_ref().filter(|r| matches!(r.phase, Phase::Expired | Phase::Waiting) && r.since.elapsed() <= WAIT)?;
            renewal.task
        };
        match self.check(fresh, false).await {
            Outcome::Taken => Some(task),
            Outcome::NotMine => None,
        }
    }

    /// Tries a new link on the waiting download. A pasted one was chosen for it; a captured one has
    /// to prove it belongs.
    async fn check(&self, fresh: Fresh, pasted: bool) -> Outcome {
        let was = self.current().as_ref().map(|r| matches!(r.phase, Phase::Waiting));
        let (Some(was_waiting), Some(coordinator)) = (was, self.coordinator()) else { return Outcome::NotMine };
        let mut abandoned = None;
        let Some((task, turn)) = self.change(|r| {
            let prev = std::mem::replace(&mut r.phase, Phase::Checking);
            abandoned = abandon(prev);
        }) else { return Outcome::NotMine };
        if let Some(held) = abandoned {
            self.keep_abandoned(held);
        }
        let cancel = self.current().as_ref().map(|r| r.cancel.clone()).unwrap_or_default();
        let back = move || if was_waiting { Phase::Waiting } else { Phase::Expired };
        let Some(record) = coordinator.get(task) else { return Outcome::NotMine };
        let named = same_name(&record, &fresh.name, &fresh.link);

        let checked = tokio::time::timeout(if pasted { WAIT } else { CLAIM_LIMIT }, async {
            // With nothing saved there is nothing to compare, so the file has to look right.
            if !pasted && record.committed == 0 && !named {
                return Err(LINK_NOT_SAME.to_string());
            }
            coordinator.renew_link(task, fresh.link.as_str(), fresh.context.clone(), cancel.clone()).await
        })
        .await
        .unwrap_or_else(|_| Err("The link took too long to check. Your progress was kept.".into()));
        let unfit = checked.as_ref().err().is_some_and(|e| e == LINK_CANNOT_RESUME || e == LINK_NOT_SAME);
        // The size is only asked for when the answer depends on it.
        let size = if unfit { read_preview(&fresh.link, cancel.clone()).await.ok().and_then(|p| p.bytes) } else { None };

        let mut current = self.current();
        let Some(renewal) = current.as_mut().filter(|r| r.task == task && r.turn == turn) else { return Outcome::NotMine };
        match checked {
            Ok(()) => {
                *current = None;
                drop(current);
                // A download that cannot start says why in the list.
                let _ = coordinator.resume(task);
                Outcome::Taken
            }
            Err(error) if unfit => {
                let held = Held { link: fresh.link, context: fresh.context, name: fresh.name, size, request_id: fresh.request_id, page: fresh.page };
                let sized = size.is_some() && size == record.total;
                if named || (pasted && error == LINK_CANNOT_RESUME) {
                    renewal.phase = Phase::Cannot(held);
                    Outcome::Taken
                } else if sized {
                    renewal.phase = Phase::Unsure(held);
                    Outcome::Taken
                } else {
                    renewal.phase = back();
                    renewal.note = if pasted { error } else { OTHER_FILE.into() };
                    Outcome::NotMine
                }
            }
            Err(error) => {
                renewal.phase = back();
                renewal.note = if !pasted && error == LINK_DIFFERENT { OTHER_FILE.into() } else { error };
                Outcome::NotMine
            }
        }
    }

    /// "Yes, it is the same file" about one that did not quite match.
    pub fn same(&self) {
        self.change(|r| {
            if let Phase::Unsure(held) = &r.phase {
                r.phase = Phase::Cannot(held.clone());
            }
        });
    }

    /// It is another file: it becomes a download of its own, and the popup goes on waiting.
    pub fn other(&self, folder: &Path) -> Result<(), String> {
        let mut held = None;
        self.change(|r| {
            if let Phase::Unsure(found) = &r.phase {
                held = Some(found.clone());
                (r.phase, r.since) = (Phase::Waiting, Instant::now());
            }
        });
        let Some(held) = held else { return Ok(()) };
        self.keep_as_other(held, Some(folder))
    }

    /// Start the download again with the new link. Discards what was saved; the person chose this.
    pub fn restart(&self) -> Result<(), String> {
        let current = self.current();
        let Some(Renewal { task, phase: Phase::Cannot(held), .. }) = current.as_ref() else { return Ok(()) };
        let (task, held) = (*task, held.clone());
        drop(current);
        let coordinator = self.coordinator().ok_or("The download engine is not running.")?;
        coordinator.restart_with_link(task, held.link.as_str(), held.context)?;
        self.close();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_numbered_copy_has_the_same_name() {
        assert_eq!(plain("Hymnal (2).ISO"), plain("hymnal.iso"));
        assert_ne!(plain("hymnal (draft).iso"), plain("hymnal.iso"));
        assert_ne!(plain("hymnal_v2.iso"), plain("hymnal.iso"));
    }
}
