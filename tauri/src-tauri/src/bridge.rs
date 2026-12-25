//! The page's protocol (the one the C# helper spoke) on top of the coordinator.
//!   in : {"id":1,"cmd":"list|add|pause|resume|remove|retry|confirm", ...}
//!   out: {"id":1,"ok":true,"result":...} | {"id":1,"ok":false,"error":"..."}
//! and, unasked: confirm (a browser download to allow), dismiss, notice.

use crate::completion;
use crate::float;
use crate::renew::Renewals;
use crate::settings::Settings;
use crate::sheets::{members, opens_sheet, rows, Sheets};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use syphon_coordinator::{AcceptError, BrowserDownload, Choice, category, sorts_by_type, safe_filename, media::is_known_video_page, read_preview, url_filename, BoxFuture, Coordinator, Desktop, Duplicate, DuplicateOffer, Fresh, Offer, Receiver, Resolution, State, Task};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;
use url::Url;
use uuid::Uuid;

/// An offer waiting for its answer, and what its link's headers said once that is known.
type Pending = BTreeMap<u64, (Offer, oneshot::Sender<Option<Choice>>, Option<Value>)>;

/// Browser downloads waiting for the person's yes or no, and the way to the window.
pub struct Offers {
    pending: Mutex<(u64, Pending)>,
    /// Duplicate prompts waiting, numbered from the same counter as `pending`.
    duplicates: Mutex<BTreeMap<u64, (Value, oneshot::Sender<Resolution>)>>,
    /// `settings.json`, once the data directory is known.
    settings: Mutex<Option<PathBuf>>,
    /// Where downloads go when no other folder was chosen.
    downloads: Mutex<PathBuf>,
    /// The playlist or album link the browser sent, and whether its window has still to be shown.
    sheet: Mutex<(Option<String>, bool)>,
    /// Sends one message to the page.
    emit: Box<dyn Fn(String) + Send + Sync>,
    /// Brings the window forward.
    front: Box<dyn Fn() + Send + Sync>,
    /// Shows the options window for an offer, or hides it when `None`; the app's own window, so
    /// it needs neither the main window nor its page.
    show: Mutex<Option<Box<dyn Fn(Option<Value>) + Send + Sync>>>,
    /// The offer that window is on; the others wait their turn.
    shown: Mutex<Option<u64>>,
    /// The download whose expired link a popup is replacing.
    renewals: Renewals,
}

impl Offers {
    pub fn new(emit: impl Fn(String) + Send + Sync + 'static, front: impl Fn() + Send + Sync + 'static) -> Self {
        Self { pending: Mutex::default(), duplicates: Mutex::default(), settings: Mutex::default(), downloads: Mutex::default(), sheet: Mutex::default(), emit: Box::new(emit), front: Box::new(front), show: Mutex::default(), shown: Mutex::default(), renewals: Renewals::default() }
    }

    pub fn on_offer(&self, show: impl Fn(Option<Value>) + Send + Sync + 'static) {
        *self.show.lock().unwrap_or_else(|e| e.into_inner()) = Some(Box::new(show));
    }

    /// What the options window shows for one offer, with its size once that is known.
    fn view(id: u64, offer: &Offer, preview: Option<&Value>) -> Value {
        // Video and audio are sorted by what they turn out to be, so they name no folder yet.
        let sorted = (!offer.media || offer.format.is_some() && sorts_by_type(offer.format.as_deref())).then(|| category(&offer.name, offer.format.as_deref()));
        let mut view = json!({ "offer": id, "name": offer.name, "host": offer.host, "category": sorted, "media": offer.media, "quality": offer.quality, "estimatedBytes": offer.estimated_bytes });
        if let Some(preview) = preview {
            view["bytes"] = preview["bytes"].clone();
            view["details"] = preview["message"].clone();
            view["sizeText"] = json!(if preview["bytes"].is_null() { "Size unavailable" } else { "" });
        }
        view
    }

    /// Tells the window what to show, if `pick` finds that has changed. What to show is decided under the
    /// same lock it is shown under: otherwise a size found late could bring back an offer just answered.
    fn show_offer(&self, pick: impl FnOnce() -> Option<Option<Value>>) {
        let show = self.show.lock().unwrap_or_else(|e| e.into_inner());
        if let (Some(view), Some(show)) = (pick(), show.as_ref()) {
            show(view.map(|view| self.with_folder(view)));
        }
    }

    /// Adds where the file would go, so the window is complete as it appears.
    fn with_folder(&self, mut view: Value) -> Value {
        view["folder"] = json!(self.folder().to_string_lossy());
        view
    }

    /// Where new downloads go.
    fn folder(&self) -> PathBuf {
        self.saved().save_folder.unwrap_or_else(|| self.downloads.lock().unwrap_or_else(|e| e.into_inner()).clone())
    }

    /// Puts the next waiting offer in the window, or closes it when none is left.
    fn next_offer(&self) {
        self.show_offer(|| {
            let pending = self.pending();
            let mut shown = self.shown.lock().unwrap_or_else(|e| e.into_inner());
            if shown.is_some_and(|id| pending.1.contains_key(&id)) {
                return None;
            }
            let next = pending.1.iter().next().map(|(id, (offer, _, preview))| (*id, Self::view(*id, offer, preview.as_ref())));
            *shown = next.as_ref().map(|(id, _)| *id);
            Some(next.map(|(_, view)| view))
        });
    }

    /// The window shows an offer again as its size is found.
    fn refresh_offer(&self, id: u64) {
        self.show_offer(|| {
            let pending = self.pending();
            if *self.shown.lock().unwrap_or_else(|e| e.into_inner()) != Some(id) {
                return None;
            }
            pending.1.get(&id).map(|(offer, _, preview)| Some(Self::view(id, offer, preview.as_ref())))
        });
    }

    /// What the window should be showing now, for one that has only just loaded.
    fn current_offer(&self) -> Value {
        let pending = self.pending();
        let shown = *self.shown.lock().unwrap_or_else(|e| e.into_inner());
        shown.and_then(|id| pending.1.get(&id).map(|(offer, _, preview)| self.with_folder(Self::view(id, offer, preview.as_ref())))).unwrap_or(Value::Null)
    }

    fn pending(&self) -> MutexGuard<'_, (u64, Pending)> {
        self.pending.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn duplicates(&self) -> MutexGuard<'_, BTreeMap<u64, (Value, oneshot::Sender<Resolution>)>> {
        self.duplicates.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn settings(&self) -> Option<PathBuf> {
        self.settings.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// What is saved, or the defaults.
    fn saved(&self) -> Settings {
        Settings::load(&self.settings().unwrap_or_default())
    }

    /// Shows the duplicate sheet and waits for the answer; `source` is `browser` or `link`.
    async fn prompt(&self, offer: DuplicateOffer, source: &str) -> Resolution {
        let (answer, answered) = oneshot::channel();
        let id = {
            let mut pending = self.pending();
            pending.0 += 1;
            pending.0
        };
        let mut event = duplicate_event(id, &offer);
        event["source"] = source.into();
        self.duplicates().insert(id, (event.clone(), answer));
        let _sheet = Waiting(self, id);
        self.send(event);
        // The new link's size is looked up while the person reads; the sheet does not wait for it.
        let fill = async {
            let bytes = read_preview(&offer.link, CancellationToken::new()).await.ok().and_then(|p| p.bytes);
            let message = "";
            if let Some((event, _)) = self.duplicates().get_mut(&id) {
                event["bytes"] = json!(bytes);
                self.send(json!({ "event": "preview", "offer": id, "bytes": bytes, "message": message }));
            }
        };
        let mut answered = std::pin::pin!(answered);
        tokio::select! {
            answer = &mut answered => return answer.unwrap_or(Resolution::Cancel),
            _ = fill => {}
        }
        answered.await.unwrap_or(Resolution::Cancel)
    }

    /// Answers a duplicate prompt, saving the choice for the next one when asked to.
    fn resolve(&self, id: u64, choice: &str, remember: bool) -> Result<(), String> {
        let (_, waiting) = self.duplicates().remove(&id).ok_or("That request is no longer waiting.")?;
        let found = CHOICES.iter().find(|(name, _)| *name == choice);
        let saved = match (found, remember, self.settings()) {
            (Some((name, _)), true, Some(path)) => crate::settings::write(&path, "DuplicateAction", json!(name)),
            _ => Ok(()),
        };
        let _ = waiting.send(found.map_or(Resolution::Cancel, |(_, resolution)| *resolution));
        saved.map_err(|e| format!("The choice could not be remembered: {e}"))
    }

    fn send(&self, message: Value) {
        (self.emit)(message.to_string());
    }

    fn ask(&self, id: u64, offer: &Offer) {
        let mut event = Self::view(id, offer, None);
        event["event"] = json!("confirm");
        self.send(event);
    }

    fn offer_format(&self, id: u64) -> Option<String> {
        self.pending().1.get(&id).and_then(|(offer, _, _)| offer.format.clone())
    }

    /// `None` is a no; otherwise the yes, with whatever the person set in the window.
    fn answer(&self, id: u64, choice: Option<Choice>) -> Result<(), String> {
        let (_, waiting, _) = self.pending().1.remove(&id).ok_or("That request is no longer waiting.")?;
        let _ = waiting.send(choice);
        self.next_offer();
        Ok(())
    }

    /// For a page that was not listening yet when an offer was made, in a window that may not have
    /// existed to come forward.
    fn repeat(&self) {
        let waiting: Vec<(u64, Offer, Option<Value>)> = self.pending().1.iter().map(|(id, (offer, _, preview))| (*id, offer.clone(), preview.clone())).collect();
        for (id, offer, preview) in waiting {
            self.ask(id, &offer);
            if let Some(preview) = preview {
                self.send(preview);
            }
        }
    }
}

/// The sheet of `DuplicateDownloadDialog`, as the page shows it.
fn duplicate_event(id: u64, offer: &DuplicateOffer) -> Value {
    let found = &offer.duplicate;
    let task = found.task.as_ref();
    let name = found.destination.file_name().unwrap_or_default().to_string_lossy();
    let size = |bytes: u64| match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{:.0} KB", bytes as f64 / 1024.0),
        1_048_576..1_073_741_824 => format!("{:.1} MB", bytes as f64 / 1_048_576.0),
        _ => format!("{:.2} GB", bytes as f64 / 1_073_741_824.0),
    };
    let detail = match task {
        Some(t) => {
            let state = match t.state {
                State::Publishing => "Finalizing".to_string(),
                State::RetryWaiting => "Retrying".to_string(),
                state => format!("{state:?}"),
            };
            let held = match (t.total.filter(|total| *total > 0), t.received) {
                (Some(total), received) if t.state != State::Completed => format!(" \u{b7} {} of {}", size(received), size(total)),
                (Some(total), _) => format!(" \u{b7} {}", size(total)),
                (None, 0) => String::new(),
                (None, received) => format!(" \u{b7} {} saved", size(received)),
            };
            state + &held
        }
        None => match std::fs::metadata(&found.destination) {
            Ok(data) if data.is_file() => format!("Existing file on disk \u{b7} {}", size(data.len())),
            _ => "A matching download already exists.".into(),
        },
    };
    let existing = match task.map(|t| t.state) {
        Some(State::Paused | State::Failed) => Some("Resume existing download"),
        Some(_) => Some("Use existing download"),
        None => found.on_disk.then_some("Keep existing file"),
    };
    json!({
        "event": "duplicate",
        "offer": id,
        "headline": if task.is_some() { "Already in your downloads" } else { "This file already exists on disk" },
        "name": name,
        "folder": found.destination.parent().map(|p| p.to_string_lossy()),
        "detail": detail,
        "side": if task.is_some() { "In your list" } else { "On your disk" },
        // How far the one already here has got, for its bar.
        "progress": task.and_then(|t| t.total.filter(|total| *total > 0).map(|total| (t.received as f64 / total as f64).min(1.0))),
        "newName": offer.name,
        "host": offer.link.host_str(),
        "existingLabel": existing,
        "numberedLabel": format!("Save as \"{}\"", offer.numbered_name),
        "canReplace": found.can_replace,
        "replaceLabel": if found.can_replace { "Replace existing file after download verifies" } else { "Replace existing file (finish or remove active download first)" },
    })
}

/// The values of `DuplicateAction`, as the C# app saves them.
const CHOICES: [(&str, Resolution); 3] = [("existing", Resolution::UseExisting), ("numbered", Resolution::SaveNumbered), ("replace", Resolution::Replace)];

/// Takes the sheet down when the request stops waiting for it: timed out, or the app is closing.
struct Waiting<'a>(&'a Offers, u64);

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        let offered = self.0.pending().1.remove(&self.1).is_some();
        if offered | self.0.duplicates().remove(&self.1).is_some() {
            self.0.send(json!({ "event": "dismiss", "offer": self.1 }));
        }
        if offered {
            self.0.next_offer();
        }
    }
}

impl Desktop for Offers {
    fn download_folder(&self) -> Option<PathBuf> {
        self.saved().save_folder
    }

    fn activate(&self) {
        (self.front)();
    }

    fn sheet(&self, url: &str) {
        *self.sheet.lock().unwrap_or_else(|e| e.into_inner()) = (Some(url.into()), true);
    }

    fn duplicate_choice(&self) -> Option<Resolution> {
        let saved: Value = serde_json::from_str(&std::fs::read_to_string(self.settings()?).ok()?).ok()?;
        CHOICES.iter().find(|(name, _)| saved["DuplicateAction"] == *name).map(|(_, resolution)| *resolution)
    }

    fn claim(&self, fresh: Fresh) -> BoxFuture<'_, Option<Uuid>> {
        Box::pin(self.renewals.claim(fresh))
    }

    fn duplicate(&self, offer: DuplicateOffer) -> BoxFuture<'_, Resolution> {
        Box::pin(self.prompt(offer, "browser"))
    }

    fn confirm(&self, offer: Offer) -> BoxFuture<'_, bool> {
        Box::pin(async move { self.choose(offer).await.is_some() })
    }

    fn choose(&self, offer: Offer) -> BoxFuture<'_, Option<Choice>> {
        Box::pin(async move {
            let (answer, answered) = oneshot::channel();
            let id = {
                let mut pending = self.pending();
                pending.0 += 1;
                let id = pending.0;
                pending.1.insert(id, (offer.clone(), answer, None));
                id
            };
            let _sheet = Waiting(self, id);
            self.ask(id, &offer);
            self.next_offer();
            // The sheet does not wait for this, and an answer drops it.
            let fill = async {
                let found = match offer.media {
                    true => Ok((None, "Video details and final size are resolved when downloading.".to_string())),
                    false => read_preview(&offer.link, CancellationToken::new()).await.map(|p| (p.bytes, p.message)),
                };
                let Ok((bytes, message)) = found else { return };
                let preview = json!({ "event": "preview", "offer": id, "bytes": bytes, "message": message });
                let known = self.pending().1.get_mut(&id).map(|entry| entry.2 = Some(preview.clone())).is_some();
                if known {
                    self.send(preview);
                    self.refresh_offer(id);
                }
            };
            let mut answered = std::pin::pin!(answered);
            tokio::select! {
                answer = &mut answered => return answer.unwrap_or(None),
                _ = fill => {}
            }
            answered.await.unwrap_or(None)
        })
    }
}

/// What became of a pasted link that repeated a download.
enum Pasted {
    Task(Uuid),
    /// The file on disk was kept and nothing added.
    Kept,
    Dropped,
}

pub struct Engine {
    /// The reason, when the download folder could not be opened.
    coordinator: Result<Coordinator, String>,
    downloads: PathBuf,
    offers: Arc<Offers>,
    sheets: Sheets,
    /// The replacement-link check under way; only one at a time.
    link_check: Mutex<CancellationToken>,
    /// The finished file being read; starting another stops it.
    file_check: Mutex<CancellationToken>,
    /// Something the person should know, such as browser handoff being off.
    /// The floating window's list: what it has hidden, and what finished while the app ran.
    float: Mutex<float::List>,
    /// The finished downloads still to be announced.
    completion: Mutex<completion::Queue>,
    /// When the floating window comes and goes by itself.
    presence: Mutex<float::Presence>,
    pub notice: Option<String>,
    /// Asks for a folder, starting at the given one. Set once there is a window to ask from.
    pub pick_folder: Option<Box<dyn Fn(PathBuf) -> BoxFuture<'static, Option<PathBuf>> + Send + Sync>>,
    /// The shortcuts and starting with Windows, once there is an app to do them.
    pub system: Option<Box<dyn System>>,
}

/// The settings that are Windows' to keep or to grant.
pub trait System: Send + Sync {
    /// Adds `startup`, `hotkeys` and `hotkeysTaken` to what the Settings page shows.
    fn view(&self) -> Value;
    fn set(&self, name: &str, value: &Value) -> Result<(), String>;
    /// Lets go of the shortcuts while a new one is being typed, or takes them back.
    fn pause(&self, on: bool);
}

impl Engine {
    pub async fn open(store: &Path, downloads: PathBuf, offers: Arc<Offers>) -> Self {
        *offers.settings.lock().unwrap_or_else(|e| e.into_inner()) = store.parent().map(|data| data.join("settings.json"));
        *offers.downloads.lock().unwrap_or_else(|e| e.into_inner()) = downloads.clone();
        let saved = offers.saved();
        let coordinator = Coordinator::open(store, saved.options()).await.map_err(|e| e.to_string());
        if let Ok(coordinator) = &coordinator {
            let offers_for_folder = Arc::downgrade(&offers);
            let offers_to_tell = Arc::downgrade(&offers);
            let default_folder = downloads.clone();
            offers.renewals.attach(
                coordinator.clone(),
                Arc::new(move || offers_for_folder.upgrade().map_or_else(|| default_folder.clone(), |o| o.folder())),
                move |message| {
                    if let Some(offers) = offers_to_tell.upgrade() {
                        offers.send(json!({ "event": "notice", "message": message }));
                    }
                },
            );
            coordinator.prefer_single_connection(saved.single);
        }
        Self { coordinator, downloads, offers, sheets: Sheets::default(), link_check: Mutex::default(), file_check: Mutex::default(), float: Mutex::new(float::List::new(chrono::Utc::now())), completion: Mutex::default(), presence: Mutex::default(), notice: None, pick_folder: None, system: None }
    }

    /// What answers the browser's requests.
    pub fn receiver(&self) -> Receiver {
        Receiver::new(self.coordinator.clone(), self.downloads.clone(), self.offers.clone())
    }

    fn coordinator(&self) -> Result<&Coordinator, String> {
        self.coordinator.as_ref().map_err(Clone::clone)
    }

    /// Whether the popup for an expired link has something new to show.
    pub fn renewal_waiting(&self) -> bool {
        self.offers.renewals.waiting_to_show()
    }

    /// The popup was closed without saying anything, as Alt+F4 does.
    pub fn renewal_dismiss(&self) {
        self.offers.renewals.close();
    }

    /// Where new downloads go.
    fn folder(&self) -> PathBuf {
        self.offers.folder()
    }

    /// What the Settings and Help pages show.
    fn settings_view(&self) -> Value {
        let saved = self.offers.saved();
        let data = self.offers.settings().and_then(|file| file.parent().map(|dir| dir.to_string_lossy().into_owned()));
        let mut view = json!({ "folder": self.folder().to_string_lossy(), "customFolder": saved.save_folder.is_some(), "single": saved.single,
            "connections": saved.connections, "concurrent": saved.concurrent, "speed": saved.speed, "duplicate": saved.duplicate, "tray": saved.tray, "close": saved.close, "completion": saved.completion, "updates": saved.updates,
            "dataFolder": data, "notice": self.notice });
        if let (Some(Value::Object(more)), Some(all)) = (self.system.as_ref().map(|s| s.view()), view.as_object_mut()) {
            all.extend(more);
        }
        view
    }

    /// Writes one setting and puts it to work.
    fn save_setting(&self, key: &str, value: Value) -> Result<(), String> {
        let file = self.offers.settings().ok_or("Settings are not available yet.")?;
        let candidate = crate::settings::with_entry(&file, key, &value);
        let options = candidate.options();
        options.validate()?;
        let coordinator = self.coordinator()?;
        crate::settings::write(&file, key, value)?;
        coordinator.prefer_single_connection(candidate.single);
        coordinator.configure(options)
    }

    /// Whether the window goes to the notification area instead of the taskbar.
    pub fn to_tray(&self) -> bool {
        self.offers.saved().tray
    }

    /// What closing the main window does: `ask`, `tray` or `quit`.
    pub fn on_close(&self) -> String {
        self.offers.saved().close
    }

    /// Whether to look for updates by itself, and the version the person skipped.
    pub fn update_choices(&self) -> (bool, Option<String>) {
        let saved = self.offers.saved();
        (saved.updates, saved.skipped)
    }

    /// Not offered again; a later version is.
    pub fn skip_release(&self, version: &str) -> Result<(), String> {
        let file = self.offers.settings().ok_or("Settings are not available yet.")?;
        crate::settings::write(&file, "SkippedRelease", json!(version))
    }

    /// Whether quitting now would interrupt a download.
    pub fn downloading(&self) -> bool {
        use State::{Assembling, Downloading, Pausing, Publishing, Queued, RetryWaiting, Starting};
        self.coordinator().is_ok_and(|c| c.tasks().iter().any(|t| matches!(t.state, Queued | Starting | Downloading | Pausing | RetryWaiting | Assembling | Publishing)))
    }

    pub async fn pause_all(&self) {
        if let Ok(coordinator) = self.coordinator() {
            let _ = coordinator.pause_all().await;
        }
    }

    pub fn resume_all(&self) {
        if let Ok(coordinator) = self.coordinator() {
            let _ = coordinator.resume_all();
        }
    }

    fn queue(&self) -> std::sync::MutexGuard<'_, completion::Queue> {
        self.completion.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Notes what has finished; true while the completion window is wanted. Called as often as the list is read.
    pub fn completion_waiting(&self) -> bool {
        let Ok(coordinator) = self.coordinator() else { return false };
        let wanted = self.offers.saved().completion;
        self.queue().update(&coordinator.tasks(), wanted)
    }

    /// Whether the floating window should come or go now.
    pub fn float_cue(&self, announcing: bool) -> Option<float::Cue> {
        let tasks = self.coordinator().ok()?.tasks();
        self.presence.lock().unwrap_or_else(|e| e.into_inner()).update(&tasks, announcing)
    }

    /// The duplicate prompt the person should be looking at, or null.
    pub fn duplicate_current(&self) -> Value {
        self.offers.duplicates().values().next().map_or(Value::Null, |(event, _)| event.clone())
    }

    /// A link from the browser whose window has not been shown yet; each is handed out once.
    pub fn sheet_waiting(&self) -> Option<String> {
        let mut sheet = self.offers.sheet.lock().unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut sheet.1).then(|| sheet.0.clone()).flatten()
    }

    fn completion_shown(&self) -> Value {
        json!(self.coordinator().ok().and_then(|c| self.queue().current(&c.tasks())))
    }

    /// The window closed without saying which, as Alt+F4 does: the one it was showing is done with.
    pub fn completion_dismiss_shown(&self) {
        if let Some(id) = self.completion_shown()["id"].as_str().and_then(|id| Uuid::parse_str(id).ok()) {
            self.queue().dismiss(id);
        }
    }

    /// The finished file of a listed download, to hand to another program.
    pub fn completed_file(&self, task: &str) -> Result<PathBuf, String> {
        let id = Uuid::parse_str(task).map_err(|_| "That download is no longer in the list.")?;
        match target(&self.coordinator()?.tasks(), id, "file") {
            Ok(Show::Open(path)) => Ok(path),
            _ => Err("The completed file no longer exists on disk.".into()),
        }
    }

    /// The download or file a pasted link would repeat. Only plain files are asked about.
    fn repeated(&self, coordinator: &Coordinator, url: &Url, name: Option<&str>) -> Option<Duplicate> {
        if is_known_video_page(url) {
            return None;
        }
        let name = name.map_or_else(|| url_filename(url), str::to_string);
        coordinator.find_duplicate(url.as_str(), &self.folder().join(category(&name, None)).join(&name))
    }

    /// Asks what to do about a repeat, unless that was already chosen, and does it.
    async fn settle(&self, coordinator: &Coordinator, url: &Url, found: Duplicate) -> Result<Pasted, String> {
        let numbered = coordinator.next_numbered(&found.destination, true, 120)?;
        let remembered = self.offers.duplicate_choice().filter(|choice| *choice != Resolution::Replace || found.can_replace);
        let choice = match remembered {
            Some(choice) => choice,
            None => {
                let numbered_name = numbered.file_name().unwrap_or_default().to_string_lossy().into_owned();
                let name = url_filename(url);
                self.offers.prompt(DuplicateOffer { duplicate: found.clone(), numbered_name, name, link: url.clone() }, "link").await
            }
        };
        let _adding = coordinator.adding();
        // Things may have moved on while the person decided.
        let found = coordinator.find_duplicate(url.as_str(), &found.destination).unwrap_or(found);
        let id = match choice {
            Resolution::Cancel => return Ok(Pasted::Dropped),
            Resolution::UseExisting => {
                let Some(task) = found.task else { return Ok(Pasted::Kept) };
                if matches!(task.state, State::Paused | State::Failed) {
                    // A download that cannot resume keeps its own explanation.
                    let _ = coordinator.resume(task.id);
                }
                return Ok(Pasted::Task(task.id));
            }
            Resolution::SaveNumbered => coordinator.add(url.as_str(), &coordinator.next_numbered(&found.destination, true, 120)?, false)?.id,
            Resolution::Replace => {
                // Downloads beside the old file, to be swapped in once verified.
                let staged = coordinator.add(url.as_str(), &coordinator.next_numbered(&found.destination, true, 120)?, true)?.id;
                coordinator.configure_replacement(staged, &found.destination, found.task.map(|t| t.id))?;
                staged
            }
        };
        coordinator.resume(id)?;
        Ok(Pasted::Task(id))
    }

    /// `None` goes back to the usual downloads folder.
    pub fn set_folder(&self, folder: Option<PathBuf>) -> Result<(), String> {
        self.save_setting("SaveFolder", folder.map_or(Value::Null, |f| f.to_string_lossy().into()))
    }

    /// The list the page shows.
    pub fn rows(&self) -> Value {
        self.coordinator().map_or_else(|_| json!([]), |c| rows(&c.tasks()))
    }

    /// Answers one message from the page.
    pub async fn handle(&self, line: &str) -> String {
        let message: Value = match serde_json::from_str(line) {
            Ok(message) => message,
            Err(error) => return json!({ "id": null, "ok": false, "error": error.to_string() }).to_string(),
        };
        match self.act(&message).await {
            Ok(result) => json!({ "id": message["id"], "ok": true, "result": result }),
            Err(error) => json!({ "id": message["id"], "ok": false, "error": error }),
        }
        .to_string()
    }

    async fn act(&self, message: &Value) -> Result<Value, String> {
        match message["cmd"].as_str() {
            Some("confirm") => {
                let id = message["offer"].as_u64().unwrap_or_default();
                if message["accept"] != true {
                    self.offers.answer(id, None)?;
                    return Ok(Value::Null);
                }
                // Checked before the answer, so a mistake can be fixed with the window still open.
                const BAD_NAME: &str = "Choose a filename up to 120 characters without reserved names or characters such as / \\ : * ?.";
                let bad_name = |n: &str| n != safe_filename(n);
                let raw_name = message["name"].as_str().map(str::trim).filter(|n| !n.is_empty());
                if raw_name.is_some_and(bad_name) {
                    return Err(BAD_NAME.into());
                }
                let name = raw_name.map(|n| match self.offers.offer_format(id).as_deref() {
                    Some(format) => with_extension(n, format),
                    None => n.to_string(),
                });
                if name.as_deref().is_some_and(bad_name) {
                    return Err(BAD_NAME.into());
                }
                let folder = message["folder"].as_str().map(str::trim).filter(|f| !f.is_empty()).map(PathBuf::from);
                if let Some(folder) = &folder {
                    if !folder.is_absolute() {
                        return Err("Enter the full path of a folder, such as C:\\Users\\you\\Downloads.".into());
                    }
                    std::fs::create_dir_all(folder).map_err(|e| format!("The folder could not be used: {e}"))?;
                }
                let remember = message["remember"] == true && folder.is_some();
                let saved = folder.clone().filter(|_| remember).map(|f| self.set_folder(Some(f)));
                self.offers.answer(id, Some(Choice { name, folder, paused: message["paused"] == true }))?;
                return saved.transpose().map(|_| Value::Null);
            }
            Some("duplicate") => {
                let text = message["choice"].as_str().unwrap_or_default();
                self.offers.resolve(message["offer"].as_u64().unwrap_or_default(), text, message["remember"] == true)?;
                return Ok(Value::Null);
            }
            // Asked when quitting, as downloads may have started or ended since the window was closed.
            Some("downloading") => return Ok(self.downloading().into()),
            // For an options window that has only just loaded.
            Some("offer-current") => return Ok(self.offers.current_offer()),
            Some("completion") => return Ok(self.completion_shown()),
            Some("duplicate-current") => return Ok(self.duplicate_current()),
            Some("sheet-current") => return Ok(json!(self.offers.sheet.lock().unwrap_or_else(|e| e.into_inner()).0)),
            Some("completion-close") => {
                let id = message["task"].as_str().and_then(|t| Uuid::parse_str(t).ok()).ok_or("That download is no longer in the list.")?;
                self.queue().dismiss(id);
                return Ok(self.completion_shown());
            }
            // The page asks for the list once it is listening.
            Some("list") => {
                if let Some(notice) = &self.notice {
                    self.offers.send(json!({ "event": "notice", "message": notice }));
                }
                self.offers.repeat();
            }
            _ => {}
        }
        let coordinator = self.coordinator()?;
        let task = || message["task"].as_str().and_then(|t| Uuid::parse_str(t).ok()).ok_or_else(|| "That download is no longer in the list.".to_string());
        let text = |name: &str| message[name].as_str().unwrap_or_default();
        let collection = || Uuid::parse_str(text("collection")).map_err(|_| "That collection is no longer in the list.".to_string());
        // A group's row stands for all its members.
        let tasks = || task().map(|id| members(&coordinator.tasks(), id));
        Ok(match message["cmd"].as_str() {
            Some("list") => self.rows(),
            Some("add") => {
                let url = message["url"].as_str().and_then(|u| Url::parse(u.trim()).ok()).ok_or("Paste a full link.")?;
                if opens_sheet(&url) {
                    return Ok(json!({ "sheet": url.as_str() }));
                }
                let name = message["name"].as_str().map(str::trim).filter(|n| !n.is_empty());
                let paused = message["paused"] == true;
                // Nothing is added if the checksum cannot be used.
                let sha256 = message["sha256"].as_str().map(str::trim).filter(|s| !s.is_empty());
                if sha256.is_some_and(|s| s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit())) {
                    return Err("Enter a 64-character SHA-256 hex checksum.".into());
                }
                let chosen = message["folder"].as_str().map(str::trim).filter(|f| !f.is_empty()).map(PathBuf::from).filter(|f| *f != self.folder());
                let added = {
                    let _adding = coordinator.adding();
                    if let Some(found) = self.repeated(coordinator, &url, name) {
                        Err(found)
                    } else {
                        let folder = chosen.clone().unwrap_or_else(|| self.folder());
                        let manifest = syphon_coordinator::media::is_manifest_url(&url);
                        let media = syphon_coordinator::media::is_known_video_page(&url) || manifest;
                        let requested = message["format"].as_str().filter(|f| !f.is_empty());
                        let chosen_format = media.then(|| requested.or(manifest.then_some("mp4"))).flatten();
                        let id = match chosen_format {
                            // A video page or stream manifest, with the chosen format (or mp4 for manifests).
                            Some(format) => {
                                let name = name.map(|n| with_extension(n, format));
                                let request = BrowserDownload {
                                    request_id: Uuid::new_v4(),
                                    url: url.to_string(),
                                    folder,
                                    filename: name,
                                    format: Some(format.to_string()),
                                    youtube_format: message["quality"].as_str().filter(|q| !q.is_empty()).map(String::from),
                                    ..BrowserDownload::default()
                                };
                                let accepted = if paused { coordinator.accept_paused(request) } else { coordinator.accept(request) };
                                accepted.map_err(|e| match e { AcceptError::Rejected(m) | AcceptError::Unavailable(m) => m })?.task_id
                            }
                            None => coordinator.add_link_in(url.as_str(), &folder, name, chosen.is_none())?.id,
                        };
                        coordinator.set_expected_sha256(id, sha256)?;
                        coordinator.prepare(id, message["single"] == true, paused)?;
                        // A video taken with a chosen format was started when it was accepted.
                        if !paused && chosen_format.is_none() {
                            coordinator.resume(id)?;
                        }
                        Ok(id)
                    }
                };
                let id = match added {
                    Ok(id) => id,
                    Err(found) => match self.settle(coordinator, &url, found).await? {
                        Pasted::Task(id) => id,
                        Pasted::Kept => return Ok(json!({ "message": "Existing file was kept on disk." })),
                        Pasted::Dropped => return Ok(Value::Null),
                    },
                };
                coordinator.get(id).as_ref().map(row).unwrap_or_default()
            }
            Some("pause") => {
                for id in tasks()? {
                    coordinator.pause(id, false).await;
                }
                Value::Null
            }
            // A group's members are all tried; the first one that could not is what gets said.
            Some("resume") => {
                let target = task()?;
                let all = coordinator.tasks();
                let is_spotify_collection = all.iter().any(|t| t.spotify_collection.as_ref().is_some_and(|c| c.id == target));
                let ids: Vec<Uuid> = if is_spotify_collection {
                    all.iter()
                        .filter(|t| t.spotify_collection.as_ref().is_some_and(|c| c.id == target) && !matches!(t.state, State::Failed | State::Cancelled))
                        .map(|t| t.id)
                        .collect()
                } else {
                    members(&all, target)
                };
                ids.iter().for_each(|id| self.offers.renewals.asked(*id));
                let stuck: Vec<String> = ids.into_iter().filter_map(|id| coordinator.resume(id).err()).collect();
                stuck.into_iter().next().map_or(Ok(Value::Null), Err)?
            }
            Some("retry") => {
                let results: Vec<_> = tasks()?.into_iter().map(|id| coordinator.retry_failed(id)).collect();
                let retried = results.into_iter().collect::<Result<Vec<bool>, _>>()?;
                retried.contains(&true).into()
            }
            // Discards what was downloaded; the page asks first.
            Some("restart") => {
                for id in tasks()? {
                    coordinator.restart(id, None)?;
                }
                Value::Null
            }
            Some("remove") => {
                let mut stuck = None;
                for id in tasks()? {
                    stuck = stuck.or(coordinator.remove(id, message["partial"] == true).await.err());
                }
                stuck.map_or(Ok(Value::Null), Err)?
            }
            // The rows the page picked, each with all its members. All of them go, or none.
            Some("clear") => {
                let all = coordinator.tasks();
                let ids: Vec<Uuid> = message["tasks"].as_array().into_iter().flatten()
                    .filter_map(|t| t.as_str().and_then(|t| Uuid::parse_str(t).ok()))
                    .flat_map(|id| members(&all, id))
                    .collect();
                coordinator.clear_history(&ids)?.into()
            }
            // The popup for an expired link.
            Some("renew-open") => {
                self.offers.renewals.open(task()?);
                Value::Null
            }
            Some("renew") => self.offers.renewals.view(),
            Some("renew-page") => {
                if let Some(page) = self.offers.renewals.wait() {
                    show(Show::Page(page))?;
                }
                Value::Null
            }
            Some("renew-wait") => {
                self.offers.renewals.wait();
                Value::Null
            }
            Some("renew-paste") => {
                self.offers.renewals.paste(text("url")).await;
                Value::Null
            }
            Some("renew-same") => {
                self.offers.renewals.same();
                Value::Null
            }
            Some("renew-other") => {
                self.offers.renewals.other(&self.folder())?;
                Value::Null
            }
            Some("renew-restart") => {
                self.offers.renewals.restart()?;
                Value::Null
            }
            Some("renew-close") => {
                self.offers.renewals.close();
                Value::Null
            }
            Some("replace-link") => {
                let cancel = CancellationToken::new();
                *self.link_check.lock().unwrap_or_else(|e| e.into_inner()) = cancel.clone();
                coordinator.replace_link(task()?, text("url"), cancel).await?;
                Value::Null
            }
            Some("replace-link-cancel") => {
                self.link_check.lock().unwrap_or_else(|e| e.into_inner()).cancel();
                Value::Null
            }
            Some("verify") => {
                let cancel = CancellationToken::new();
                std::mem::replace(&mut *self.file_check.lock().unwrap_or_else(|e| e.into_inner()), cancel.clone()).cancel();
                let record = coordinator.get(task()?).ok_or("This download no longer exists.")?;
                let found = syphon_coordinator::verify_file(&record, message["expected"].as_str(), cancel).await?;
                serde_json::to_value(found).map_err(|e| e.to_string())?
            }
            Some("verify-cancel") => {
                self.file_check.lock().unwrap_or_else(|e| e.into_inner()).cancel();
                Value::Null
            }
            Some("collection-load") => self.sheets.load(text("url")).await?,
            Some("collection-art") => self.sheets.art(text("url")).await,
            Some("collection-queue") => {
                let keys: Vec<String> = message["keys"].as_array().into_iter().flatten().filter_map(|k| k.as_str().map(String::from)).collect();
                let say = |status: String| self.offers.send(json!({ "event": "sheet-status", "text": status }));
                self.sheets.queue(coordinator, &self.folder(), text("url"), text("format"), &keys, say).await?;
                self.offers.sheet.lock().unwrap_or_else(|e| e.into_inner()).0 = None;
                Value::Null
            }
            Some("settings") => self.settings_view(),
            Some("settings-set") if matches!(text("name"), "startup" | "hotkeyAdd" | "hotkeyFloat") => {
                self.system.as_ref().ok_or("Settings are not available yet.")?.set(text("name"), &message["value"])?;
                self.settings_view()
            }
            Some("settings-set") => {
                let (key, value) = crate::settings::entry(text("name"), &message["value"])?;
                self.save_setting(key, value)?;
                self.settings_view()
            }
            Some("settings-folder") => {
                if message["reset"] == true {
                    self.set_folder(None)?;
                } else {
                    let pick = self.pick_folder.as_ref().ok_or("The folder picker is not available.")?;
                    // Closing the picker changes nothing.
                    let Some(picked) = pick(self.folder()).await else { return Ok(Value::Null) };
                    self.set_folder(Some(picked))?;
                }
                self.settings_view()
            }
            Some("pick-folder") => {
                let pick = self.pick_folder.as_ref().ok_or("The folder picker is not available.")?;
                let start = message["folder"].as_str().map(PathBuf::from).unwrap_or_else(|| self.folder());
                json!(pick(start).await.map(|p| p.to_string_lossy().into_owned()))
            }
            // The qualities a video page offers, for the Add dialog.
            Some("inspect") => {
                let url = message["url"].as_str().and_then(|u| Url::parse(u.trim()).ok()).filter(syphon_coordinator::media::is_known_video_page).ok_or("Enter a supported video page link first.")?;
                let info = syphon_coordinator::media::inspect_page(&self.sheets.tools, &url, None, &CancellationToken::new()).await.map_err(|e| e.message)?;
                let mb = |b: i64| { let mb = b as f64 / 1048576.0; if mb >= 1024.0 { format!("{:.2} GB", mb / 1024.0) } else { format!("{:.*} MB", usize::from(mb < 10.0), mb) } };
                let qualities: Vec<Value> = info.qualities.iter().map(|q| {
                    let tier = q.quality_height.unwrap_or(q.height);
                    let codec = if q.codec.trim().is_empty() { String::new() } else { format!(" \u{b7} {}", q.codec) };
                    let size = q.estimated_bytes.map(|b| format!(" \u{b7} ~{}", mb(b))).unwrap_or_default();
                    json!({ "format": q.youtube_format, "label": format!("{tier}p{codec}{size}") })
                }).collect();
                json!({ "title": info.title, "duration": info.duration, "qualities": qualities })
            }
            Some("extension") => json!({ "folder": extension_folder() }),
            Some("extension-store") => {
                show(Show::Page(EDGE_STORE.into()))?;
                Value::Null
            }
            Some("extension-open") => {
                show(Show::Folder(extension_folder().ok_or("Extension folder not found next to Syphon.")?))?;
                Value::Null
            }
            Some("open-data-folder") => {
                let file = self.offers.settings().ok_or("Settings are not available yet.")?;
                let folder = file.parent().ok_or("Settings are not available yet.")?;
                std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
                show(Show::Folder(folder.into()))?;
                Value::Null
            }
            Some("open") => {
                show(target(&coordinator.tasks(), task()?, text("what"))?)?;
                Value::Null
            }
            Some("float") => {
                let tasks = coordinator.tasks();
                let mut float = self.float.lock().unwrap_or_else(|e| e.into_inner());
                json!(float.update(&tasks, chrono::Utc::now()))
            }
            Some("float-hide") => {
                self.float.lock().unwrap_or_else(|e| e.into_inner()).hide(task()?);
                Value::Null
            }
            Some("float-restore") => {
                self.float.lock().unwrap_or_else(|e| e.into_inner()).restore(task()?);
                Value::Null
            }
            // A floating row's main button: what it does depends on where the download is.
            Some("float-primary") => {
                let record = coordinator.get(task()?).ok_or("This download no longer exists.")?;
                if float::link_expired(&record) {
                    self.offers.renewals.open(record.id);
                    return Ok(Value::Null);
                }
                if matches!(float::Kind::of(record.state), float::Kind::Paused | float::Kind::Queued) {
                    self.offers.renewals.asked(record.id);
                }
                match float::Kind::of(record.state) {
                    float::Kind::Done => show(target(&coordinator.tasks(), record.id, "file")?)?,
                    float::Kind::Failed => {
                        coordinator.retry_failed(record.id)?;
                    }
                    float::Kind::Retrying => {
                        // A waiting download ignores resume, so it is stopped first.
                        coordinator.pause(record.id, false).await;
                        coordinator.resume(record.id)?;
                    }
                    float::Kind::Queued => {
                        coordinator.set_priority(record.id, 1)?;
                        coordinator.resume(record.id)?;
                    }
                    float::Kind::Paused if record.restart_required => coordinator.restart(record.id, None)?,
                    float::Kind::Paused => coordinator.resume(record.id)?,
                    float::Kind::Active => {
                        coordinator.pause(record.id, false).await;
                    }
                }
                Value::Null
            }
            Some("open-downloads") => {
                show(Show::Folder(self.folder()))?;
                Value::Null
            }
            Some("collection-cancel") => {
                self.offers.sheet.lock().unwrap_or_else(|e| e.into_inner()).0 = None;
                self.sheets.cancel();
                Value::Null
            }
            Some("review") => {
                let id = collection()?;
                self.sheets.reopened(id);
                self.sheets.review(coordinator, id).await
            }
            Some("review-search") => self.sheets.search(text("query"), message["durationMs"].as_i64().and_then(|ms| i32::try_from(ms).ok())).await?,
            Some("review-use") => self.sheets.use_video(coordinator, collection()?, text("item"), text("url")).await?,
            Some("review-skip") => self.sheets.skip(coordinator, collection()?, text("item")).await?,
            _ => return Err("Unknown command.".into()),
        })
    }

    /// Saves progress and releases the database.
    pub async fn close(&self) {
        self.offers.renewals.close();
        if let Ok(coordinator) = self.coordinator() {
            coordinator.close().await;
        }
    }
}

/// Something to show in the file manager.
/// Where the browser extension to load sits: bundled beside the app, else in the source tree above it.
fn find_extension(start: &Path) -> Option<PathBuf> {
    let has = |dir: &Path| dir.join("manifest.json").is_file();
    let bundled = start.join("extensions");
    if has(&bundled) {
        return Some(bundled);
    }
    start.ancestors().map(|dir| dir.join("extensions").join("syphon")).find(|dir| has(dir))
}

fn extension_folder() -> Option<PathBuf> {
    find_extension(std::env::current_exe().ok()?.parent()?)
}

#[derive(Debug, PartialEq)]
enum Show {
    /// The file, with whatever opens it.
    Open(PathBuf),
    /// The file, asking which program to use.
    With(PathBuf),
    /// The folder, with the file picked out.
    Select(PathBuf),
    Folder(PathBuf),
    /// A web page, in the person's browser.
    Page(String),
}

/// What the page asked to see for a row. Only a path of a download in the list, never one it names.
fn target(tasks: &[Task], id: Uuid, what: &str) -> Result<Show, String> {
    let ids = members(tasks, id);
    let task = tasks.iter().find(|t| ids.first() == Some(&t.id)).ok_or("That download is no longer in the list.")?;
    let file = &task.destination;
    // A group's row stands for the folder its members share.
    let group = task.id != id;
    if what == "file" || what == "with" {
        let ready = !group && task.state == State::Completed && file.is_file();
        let open = if what == "file" { Show::Open } else { Show::With };
        return ready.then(|| open(file.clone())).ok_or_else(|| "The completed file could not be found.".into());
    }
    if !group && file.is_file() {
        return Ok(Show::Select(file.clone()));
    }
    file.parent().filter(|folder| folder.is_dir()).map(|folder| Show::Folder(folder.into())).ok_or_else(|| "The download folder could not be found.".into())
}

/// The extension's page in the Edge Add-ons store, opened in Edge whatever the usual browser is.
const EDGE_STORE: &str = "microsoft-edge:https://microsoftedge.microsoft.com/addons/detail/syphon-this/nfehkbmdcmpjcjmmbdcebbkjbaegflgm";

/// A release page, in the person's browser. Only the project's own release pages.
pub fn show_release(address: &str) -> Result<(), String> {
    if !address.starts_with("https://github.com/HaggaiMakungo/syphon/releases/") || address.contains(['"', ' ']) {
        return Err("Not a Syphon release page.".into());
    }
    show(Show::Page(address.into()))
}

fn show(what: Show) -> Result<(), String> {
    if let Show::Page(address) = &what {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // The address was parsed, so it holds no space or quote.
            let mut command = std::process::Command::new("rundll32.exe");
            command.raw_arg(format!("url.dll,FileProtocolHandler {address}"));
            return command.spawn().map(drop).map_err(|e| e.to_string());
        }
        #[cfg(not(windows))]
        return std::process::Command::new("xdg-open").arg(address).spawn().map(drop).map_err(|e| e.to_string());
    }
    #[cfg(windows)]
    if let Show::With(path) = &what {
        use std::os::windows::process::CommandExt;
        // Windows' own chooser; it reads the rest of the line as the path.
        let mut command = std::process::Command::new("rundll32.exe");
        command.raw_arg(format!("shell32.dll,OpenAs_RunDLL {}", path.display()));
        return command.spawn().map(drop).map_err(|e| e.to_string());
    }
    #[cfg(windows)]
    let mut command = {
        use std::os::windows::process::CommandExt;
        // Explorer reads its own command line: the path is quoted by hand, and no path holds a quote.
        let argument = match &what {
            Show::Select(path) => format!("/select,\"{}\"", path.display()),
            Show::Open(path) | Show::With(path) | Show::Folder(path) => format!("\"{}\"", path.display()),
            // Handled above.
            Show::Page(_) => return Ok(()),
        };
        let mut command = std::process::Command::new("explorer.exe");
        command.raw_arg(argument);
        command
    };
    #[cfg(not(windows))]
    let mut command = {
        let mut command = std::process::Command::new("xdg-open");
        match &what {
            Show::Select(path) => command.arg(path.parent().unwrap_or(path)),
            Show::Open(path) | Show::With(path) | Show::Folder(path) => command.arg(path),
            Show::Page(address) => command.arg(address),
        };
        command
    };
    command.spawn().map(drop).map_err(|e| e.to_string())
}

fn with_extension(name: &str, format: &str) -> String {
    if name.rsplit_once('.').is_some_and(|(_, ext)| ext.eq_ignore_ascii_case(format)) {
        name.to_string()
    } else {
        format!("{name}.{format}")
    }
}

pub(crate) fn row(task: &Task) -> Value {
    json!({
        "id": task.id,
        "name": task.destination.file_name().map(|n| n.to_string_lossy()),
        "url": task.url,
        "state": format!("{:?}", task.state),
        "received": task.received,
        "total": task.total,
        "estimatedTotal": task.estimated_total,
        "bytesPerSecond": task.bytes_per_second,
        // Only an unfinished ordinary file can be given a new link.
        "refreshable": task.media_format.is_none() && task.state != State::Completed,
        "message": task.message,
        // Trying this one again starts from nothing.
        "restartRequired": task.restart_required,
        "failure": task.failure_code,
        "destination": task.destination,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sheets::candidate_rows;
    use syphon_engine::testserver::{start, Behavior};
    use serde_json::{json, Value};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use syphon_coordinator::{Album, AlbumTrack, Candidate, Coordinator, SpotifyCollection, State, TransferOptions, YoutubePlaylistDownload};

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("syphon-app-{name}-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(dir.join("downloads")).unwrap();
        dir
    }

    async fn engine(dir: &Path) -> Engine {
        Engine::open(&dir.join("store"), dir.join("downloads"), page().0).await
    }

    /// What the page would receive.
    type Seen = Arc<Mutex<Vec<Value>>>;

    fn page() -> (Arc<Offers>, Seen) {
        let (offers, seen, _) = window();
        (offers, seen)
    }

    /// Also counts the times the window is brought forward.
    fn window() -> (Arc<Offers>, Seen, Arc<AtomicUsize>) {
        let (seen, fronts) = (Seen::default(), Arc::new(AtomicUsize::new(0)));
        let (log, count) = (seen.clone(), fronts.clone());
        let offers = Offers::new(move |line| log.lock().unwrap().push(serde_json::from_str(&line).unwrap()), move || {
            count.fetch_add(1, Ordering::SeqCst);
        });
        (Arc::new(offers), seen, fronts)
    }

    /// A plain download whose server never answers, so no preview arrives during a test.
    fn offer() -> Offer {
        static SILENT: std::sync::LazyLock<std::net::TcpListener> = std::sync::LazyLock::new(|| std::net::TcpListener::bind("127.0.0.1:0").unwrap());
        let link = Url::parse(&format!("http://{}/b.zip", SILENT.local_addr().unwrap())).unwrap();
        Offer { name: "<b>.zip".into(), host: "example.com".into(), link, media: false, format: None, quality: None, estimated_bytes: None }
    }

    /// A confirm sheet that has been asked for and not yet answered.
    async fn asked(offers: &Arc<Offers>, seen: &Seen) -> (tokio::task::JoinHandle<bool>, u64) {
        let before = seen.lock().unwrap().len();
        let waiting = {
            let offers = offers.clone();
            tokio::spawn(async move { offers.confirm(offer()).await })
        };
        while seen.lock().unwrap().len() == before {
            tokio::task::yield_now().await;
        }
        let id = seen.lock().unwrap()[before]["offer"].as_u64().unwrap();
        (waiting, id)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_options_window_answers_with_a_name_a_folder_and_whether_to_start() {
        let (offers, seen) = page();
        let dir = temp("options");
        let e = Engine::open(&dir.join("store"), dir.join("downloads"), offers.clone()).await;
        let before = seen.lock().unwrap().len();
        let waiting = { let offers = offers.clone(); tokio::spawn(async move { offers.choose(offer()).await }) };
        while seen.lock().unwrap().len() == before { tokio::task::yield_now().await; }
        let id = seen.lock().unwrap()[before]["offer"].as_u64().unwrap();
        let mine = dir.join("mine");
        let ask = |extra: Value| { let mut m = json!({ "id": 1, "cmd": "confirm", "offer": id, "accept": true }); m.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone()); m.to_string() };
        // A mistake is reported and the offer keeps waiting, so the window can fix it.
        for wrong in [json!({ "name": "a/b.zip" }), json!({ "folder": "relative\\path" })] {
            let reply = send(&e, &ask(wrong)).await;
            assert_eq!(reply["ok"], false, "{reply}");
        }
        let reply = send(&e, &ask(json!({ "name": " mine.zip ", "folder": mine.to_string_lossy(), "paused": true, "remember": true }))).await;
        assert_eq!(reply["ok"], true, "{reply}");
        assert_eq!(waiting.await.unwrap(), Some(Choice { name: Some("mine.zip".into()), folder: Some(mine.clone()), paused: true }));
        assert!(mine.is_dir());
        // "Remember this folder" makes it the default.
        assert_eq!(e.offers.saved().save_folder, Some(mine));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn confirm_appends_missing_video_extension_and_keeps_window_open_if_then_invalid() {
        let (offers, seen) = page();
        let dir = temp("video-offer-ext");
        let e = Engine::open(&dir.join("store"), dir.join("downloads"), offers.clone()).await;
        let video = Offer { media: true, format: Some("mp4".into()), name: "clip.mp4".into(), ..offer() };
        let ask_offer = |item: Offer| {
            let offers = offers.clone();
            let seen = seen.clone();
            async move {
                let before = seen.lock().unwrap().len();
                let waiting = tokio::spawn(async move { offers.choose(item).await });
                while seen.lock().unwrap().len() == before {
                    tokio::task::yield_now().await;
                }
                let id = seen.lock().unwrap()[before]["offer"].as_u64().unwrap();
                (waiting, id)
            }
        };

        let (waiting, id) = ask_offer(video).await;
        // 118 chars passes without .mp4, but exceeds 120 once .mp4 is added -> refused while keeping offer open.
        let too_long = "a".repeat(118);
        let refused = send(&e, &json!({ "id": 1, "cmd": "confirm", "offer": id, "accept": true, "name": too_long }).to_string()).await;
        assert_eq!(refused["ok"], false, "{refused}");
        assert!(!send(&e, r#"{"id":2,"cmd":"offer-current"}"#).await["result"].is_null());

        // `clip.v2` gets `.mp4` appended.
        let accepted = send(&e, &json!({ "id": 3, "cmd": "confirm", "offer": id, "accept": true, "name": "clip.v2" }).to_string()).await;
        assert_eq!(accepted["ok"], true, "{accepted}");
        assert_eq!(waiting.await.unwrap().unwrap().name.as_deref(), Some("clip.v2.mp4"));

        // Existing matching extension (case-insensitive) is kept without doubling.
        let audio = Offer { media: true, format: Some("mp3".into()), name: "song.mp3".into(), ..offer() };
        let (waiting2, id2) = ask_offer(audio).await;
        let accepted2 = send(&e, &json!({ "id": 4, "cmd": "confirm", "offer": id2, "accept": true, "name": "track.MP3" }).to_string()).await;
        assert_eq!(accepted2["ok"], true, "{accepted2}");
        assert_eq!(waiting2.await.unwrap().unwrap().name.as_deref(), Some("track.MP3"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_answer_to_an_offer_arrives_once() {
        let (offers, seen) = page();
        let e = Engine::open(&temp("confirm").join("store"), temp("confirm-files"), offers.clone()).await;
        for accept in [true, false] {
            let (waiting, id) = asked(&offers, &seen).await;
            assert_eq!(seen.lock().unwrap().last().unwrap(), &json!({"event":"confirm","offer":id,"name":"<b>.zip","host":"example.com","category":"Compressed","media":false,"quality":null,"estimatedBytes":null}));
            let answer = json!({"id":1,"cmd":"confirm","offer":id,"accept":accept}).to_string();
            assert_eq!(send(&e, &answer).await, json!({"id":1,"ok":true,"result":null}));
            assert_eq!(waiting.await.unwrap(), accept);
            assert_eq!(send(&e, &answer).await["ok"], false);
        }
        assert_eq!(send(&e, r#"{"cmd":"confirm","offer":99,"accept":true}"#).await["ok"], false);
        // An answered offer is not dismissed as well.
        assert!(seen.lock().unwrap().iter().all(|m| m["event"] == "confirm"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_page_that_loads_late_is_told_what_is_waiting() {
        let (offers, seen) = page();
        let mut e = Engine::open(&temp("late").join("store"), temp("late-files"), offers.clone()).await;
        e.notice = Some("Browser handoff is off: no.".into());
        let (_waiting, id) = asked(&offers, &seen).await;
        seen.lock().unwrap().clear();
        send(&e, r#"{"cmd":"list"}"#).await;
        assert_eq!(*seen.lock().unwrap(), [json!({"event":"notice","message":"Browser handoff is off: no."}), json!({"event":"confirm","offer":id,"name":"<b>.zip","host":"example.com","category":"Compressed","media":false,"quality":null,"estimatedBytes":null})]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_video_offer_names_no_folder_because_its_type_is_not_known_yet() {
        let (offers, seen) = page();
        let mut video = offer();
        video.media = true;
        let waiting = { let offers = offers.clone(); tokio::spawn(async move { offers.confirm(video).await }) };
        while seen.lock().unwrap().is_empty() { tokio::task::yield_now().await; }
        assert_eq!(seen.lock().unwrap()[0]["category"], json!(null));
        waiting.abort();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_gif_offer_names_the_folder_it_is_sorted_into() {
        let (offers, seen) = page();
        let mut gif = offer();
        (gif.media, gif.format, gif.name) = (true, Some("gif".into()), "Silly doods.gif".into());
        let waiting = { let offers = offers.clone(); tokio::spawn(async move { offers.confirm(gif).await }) };
        while seen.lock().unwrap().is_empty() { tokio::task::yield_now().await; }
        let folder = seen.lock().unwrap()[0]["category"].clone();
        assert_eq!(folder, json!("Images"));
        waiting.abort();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_browser_offer_never_brings_the_main_window_forward() {
        let (offers, seen, fronts) = window();
        let e = Engine::open(&temp("cold").join("store"), temp("cold-files"), offers.clone()).await;
        let (_waiting, _) = asked(&offers, &seen).await;
        send(&e, r#"{"cmd":"list"}"#).await;
        assert_eq!(fronts.load(Ordering::SeqCst), 0);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_options_window_takes_one_offer_at_a_time_and_closes_when_none_is_left() {
        let (offers, seen) = page();
        let shown: Arc<Mutex<Vec<Option<u64>>>> = Arc::default();
        let log = shown.clone();
        offers.on_offer(move |view| log.lock().unwrap().push(view.map(|v| v["offer"].as_u64().unwrap())));
        let e = Engine::open(&temp("queue").join("store"), temp("queue-files"), offers.clone()).await;
        let (first, a) = asked(&offers, &seen).await;
        // The page hears of an offer just before the window does.
        while shown.lock().unwrap().is_empty() { tokio::task::yield_now().await; }
        let (second, b) = asked(&offers, &seen).await;
        // The second waits; the window stays on the first.
        assert_eq!(*shown.lock().unwrap(), [Some(a)]);
        assert_eq!(send(&e, &format!(r#"{{"cmd":"offer-current"}}"#)).await["result"]["offer"], a);
        // It arrives with its folder, so the window has nothing left to wait for.
        assert_eq!(send(&e, r#"{"cmd":"offer-current"}"#).await["result"]["folder"], json!(e.folder().to_string_lossy()));
        assert!(e.folder().ends_with("queue-files") || e.folder().to_string_lossy().contains("queue-files"));
        send(&e, &json!({"cmd":"confirm","offer":a,"accept":false}).to_string()).await;
        assert_eq!(*shown.lock().unwrap(), [Some(a), Some(b)]);
        send(&e, &json!({"cmd":"confirm","offer":b,"accept":true}).to_string()).await;
        assert_eq!(*shown.lock().unwrap(), [Some(a), Some(b), None]);
        assert_eq!((first.await.unwrap(), second.await.unwrap()), (false, true));
        assert_eq!(send(&e, r#"{"cmd":"offer-current"}"#).await["result"], Value::Null);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_list_with_nothing_waiting_leaves_the_window_alone() {
        let (offers, _, fronts) = window();
        let e = Engine::open(&temp("idle").join("store"), temp("idle-files"), offers).await;
        send(&e, r#"{"cmd":"list"}"#).await;
        assert_eq!(fronts.load(Ordering::SeqCst), 0);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_request_that_gives_up_closes_its_sheet() {
        let (offers, seen) = page();
        let (waiting, id) = asked(&offers, &seen).await;
        waiting.abort();
        let _ = waiting.await;
        assert_eq!(seen.lock().unwrap().last().unwrap(), &json!({"event":"dismiss","offer":id}));
        let e = Engine::open(&temp("gone").join("store"), temp("gone-files"), offers).await;
        assert_eq!(send(&e, &json!({"cmd":"confirm","offer":id,"accept":true}).to_string()).await["ok"], false);
    }

    async fn send(engine: &Engine, line: &str) -> Value {
        serde_json::from_str(&engine.handle(line).await).unwrap()
    }

    async fn set(e: &Engine, name: &str, value: Value) -> Value {
        send(e, &json!({ "id": 1, "cmd": "settings-set", "name": name, "value": value }).to_string()).await
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_finished_download_is_offered_to_its_window_unless_switched_off() {
        let server = start(Behavior::new(4096), 0).await;
        let dir = temp("completion");
        let e = engine(&dir).await;
        assert_eq!(send(&e, r#"{"id":1,"cmd":"settings"}"#).await["result"]["completion"], true);
        assert!(!e.completion_waiting());
        let added = send(&e, &json!({"id":2,"cmd":"add","url":server.url()}).to_string()).await;
        let task = added["result"]["id"].as_str().unwrap().to_string();
        e.coordinator().unwrap().wait_idle(Uuid::parse_str(&task).unwrap()).await;
        assert!(e.completion_waiting());
        let shown = send(&e, r#"{"id":3,"cmd":"completion"}"#).await["result"].clone();
        assert_eq!(shown["id"], json!(task));
        assert_eq!(e.completed_file(&task).unwrap(), PathBuf::from(shown["path"].as_str().unwrap()));
        let closed = send(&e, &json!({"id":4,"cmd":"completion-close","task":task}).to_string()).await;
        assert_eq!(closed, json!({"id":4,"ok":true,"result":null}));
        assert!(!e.completion_waiting());
        assert_eq!(set(&e, "completion", json!(false)).await["result"]["completion"], false);

        std::fs::remove_file(e.completed_file(&task).unwrap()).unwrap();
        assert_eq!(e.completed_file(&task).unwrap_err(), "The completed file no longer exists on disk.");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_refused_link_is_replaced_by_the_next_file_that_matches() {
        let mut refused = Behavior::new(4 * 1024 * 1024);
        refused.status = Some(403);
        let old = start(refused, 0).await;
        let new = start(Behavior::new(4 * 1024 * 1024), 0).await;
        let e = engine(&temp("renew")).await;
        let added = send(&e, &json!({ "id": 1, "cmd": "add", "url": old.url(), "paused": true }).to_string()).await;
        let task = added["result"]["id"].as_str().unwrap().to_string();
        let id = Uuid::parse_str(&task).unwrap();
        assert!(!e.renewal_waiting());

        // Resume is refused, so the popup comes forward.
        send(&e, &json!({ "id": 2, "cmd": "float-primary", "task": task }).to_string()).await;
        e.coordinator().unwrap().wait_idle(id).await;
        assert!(e.renewal_waiting());
        assert!(!e.renewal_waiting());
        let shown = send(&e, r#"{"id":3,"cmd":"renew"}"#).await["result"].clone();
        assert_eq!((&shown["state"], &shown["task"], &shown["page"]), (&json!("expired"), &json!(task), &Value::Null));
        send(&e, r#"{"id":4,"cmd":"renew-wait"}"#).await;
        assert_eq!(send(&e, r#"{"id":5,"cmd":"renew"}"#).await["result"]["state"], "waiting");

        // Some other file is left to be a download of its own.
        let other = Url::parse(&new.url()).unwrap().join("holiday.zip").unwrap();
        let fresh = Fresh { link: other, name: "holiday.zip".into(), context: None, request_id: None, page: None };
        assert_eq!(e.offers.claim(fresh).await, None);
        assert_eq!(send(&e, r#"{"id":6,"cmd":"renew"}"#).await["result"]["state"], "waiting");

        let link = Url::parse(&new.url()).unwrap();
        let fresh = Fresh { name: url_filename(&link), link, context: None, request_id: None, page: None };
        assert_eq!(e.offers.claim(fresh).await, Some(id));
        e.coordinator().unwrap().wait_idle(id).await;
        let done = e.coordinator().unwrap().get(id).unwrap();
        assert_eq!((done.state, done.url), (State::Completed, new.url()), "{}", done.message);
        assert_eq!(send(&e, r#"{"id":7,"cmd":"renew"}"#).await["result"], Value::Null);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn leaving_unsure_renewal_keeps_browser_file_under_its_request_id_without_duplicating() {
        use syphon_coordinator::BrowserRequest;
        let dir = temp("renew-keep");
        let mut same_size = Behavior::new(4 * 1024 * 1024);
        same_size.etag = Some("\"v2\"".into());
        let new = start(same_size, 0).await;
        let mut slow_head = Behavior::new(4 * 1024 * 1024);
        slow_head.status = Some(403);
        let other_srv = start(slow_head, 0).await;

        let make_task = |store: &syphon_coordinator::Store, name: &str| {
            let mut task: Task = serde_json::from_value(json!({
                "Id": Uuid::new_v4(),
                "Url": other_srv.url(),
                "Destination": dir.join("downloads").join(name),
                "PartPath": dir.join("downloads").join(format!(".{name}.part")),
                "Total": 4 * 1024 * 1024,
            })).unwrap();
            task.state = State::Failed;
            store.save(&task).unwrap();
            task.id
        };
        let (expired_a, expired_b) = {
            let store = syphon_coordinator::Store::open(&dir.join("store")).unwrap();
            (make_task(&store, "old-a.bin"), make_task(&store, "old-b.bin"))
        };

        let e = Arc::new(Engine::open(&dir.join("store"), dir.join("downloads"), page().0).await);
        let receiver = e.receiver();
        let req = |action: &str, id: Uuid, url: Option<String>| BrowserRequest {
            version: 1,
            action: action.into(),
            request_id: id,
            url,
            format: None,
            video_stream: None,
            audio_stream: None,
            youtube_format: None,
            title: None,
            show_options: false,
            quality: None,
            estimated_bytes: None,
            context: None,
            quality_height: None,
            inspection_id: None,
            suggested_filename: None,
            source_page: None,
            clip_start: None,
            clip_end: None,
        };
        let send_unsure = |target: Uuid, req_id: Uuid, file: &str| {
            let receiver = &receiver;
            let engine = &e;
            let url = format!("http://{}/{file}", new.addr);
            async move {
                send(engine, &json!({ "id": 1, "cmd": "renew-open", "task": target }).to_string()).await;
                let reply = receiver.handle(req("download", req_id, Some(url))).await;
                assert_eq!(reply.status, "accepted");
                assert_eq!(send(engine, r#"{"id":2,"cmd":"renew"}"#).await["result"]["state"], "unsure");
            }
        };

        // 1. Closing twice quickly from Unsure adds exactly one download and status finds it.
        let id1 = Uuid::new_v4();
        send_unsure(expired_a, id1, "other-1.bin").await;
        let (r1, r2) = tokio::join!(
            send(&e, r#"{"id":3,"cmd":"renew-close"}"#),
            send(&e, r#"{"id":4,"cmd":"renew-close"}"#),
        );
        assert_eq!((&r1["ok"], &r2["ok"]), (&json!(true), &json!(true)));
        assert_eq!(e.coordinator().unwrap().tasks().iter().filter(|t| t.url.contains("other-1.bin")).count(), 1);
        let st1 = receiver.handle(req("status", id1, None)).await;
        assert_eq!(st1.status, "accepted");
        let kept1 = e.coordinator().unwrap().get(st1.task_id.unwrap()).unwrap();
        assert!(kept1.url.contains("other-1.bin"), "{kept1:?}");

        // 2. "Try another link" (renew-wait) keeps the held file as its own download.
        let id2 = Uuid::new_v4();
        send_unsure(expired_a, id2, "other-2.bin").await;
        send(&e, r#"{"id":5,"cmd":"renew-wait"}"#).await;
        assert_eq!(receiver.handle(req("status", id2, None)).await.status, "accepted");
        assert_eq!(e.coordinator().unwrap().tasks().iter().filter(|t| t.url.contains("other-2.bin")).count(), 1);

        // 3. Opening another expired download keeps the held file as its own download.
        let id3 = Uuid::new_v4();
        send_unsure(expired_a, id3, "other-3.bin").await;
        send(&e, &json!({ "id": 6, "cmd": "renew-open", "task": expired_b }).to_string()).await;
        assert_eq!(receiver.handle(req("status", id3, None)).await.status, "accepted");
        assert_eq!(e.coordinator().unwrap().tasks().iter().filter(|t| t.url.contains("other-3.bin")).count(), 1);

        // 4. "Yes, it's the same" then "Keep for later" adds nothing new.
        let id4 = Uuid::new_v4();
        send_unsure(expired_a, id4, "same-4.bin").await;
        send(&e, r#"{"id":7,"cmd":"renew-same"}"#).await;
        send(&e, r#"{"id":8,"cmd":"renew-close"}"#).await;
        assert_eq!(e.coordinator().unwrap().tasks().iter().filter(|t| t.url.contains("same-4.bin")).count(), 0);

        // 5. A pasted link that lands in Unsure is forgotten on close.
        let mut old_v1 = Behavior::new(4 * 1024 * 1024);
        old_v1.etag = Some("\"v1\"".into());
        old_v1.chunk_delay = Some(std::time::Duration::from_millis(20));
        let v1_srv = start(old_v1, 0).await;
        let pasted_task = e.coordinator().unwrap().add_link(&v1_srv.url(), &dir.join("downloads"), Some("old-c.bin")).unwrap().id;
        e.coordinator().unwrap().resume(pasted_task).unwrap();
        while e.coordinator().unwrap().get(pasted_task).unwrap().committed == 0 {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        e.coordinator().unwrap().pause(pasted_task, false).await;
        send(&e, &json!({ "id": 9, "cmd": "renew-open", "task": pasted_task }).to_string()).await;
        send(&e, &json!({ "id": 10, "cmd": "renew-paste", "url": format!("http://{}/pasted-5.bin", new.addr) }).to_string()).await;
        assert_eq!(send(&e, r#"{"id":11,"cmd":"renew"}"#).await["result"]["state"], "unsure");
        send(&e, r#"{"id":12,"cmd":"renew-close"}"#).await;
        assert_eq!(e.coordinator().unwrap().tasks().iter().filter(|t| t.url.contains("pasted-5.bin")).count(), 0);

        // 6. Closing while check is running produces at most one download.
        let silent_server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let id6 = Uuid::new_v4();
        send(&e, &json!({ "id": 13, "cmd": "renew-open", "task": expired_a }).to_string()).await;
        let claim_url = format!("http://{}/racing-6.bin", silent_server.local_addr().unwrap());
        let in_flight = tokio::spawn({
            let receiver = e.receiver();
            let req = req("download", id6, Some(claim_url));
            async move { receiver.handle(req).await }
        });
        for _ in 0..100 {
            if send(&e, r#"{"id":14,"cmd":"renew"}"#).await["result"]["state"] == "checking" {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        send(&e, r#"{"id":15,"cmd":"renew-close"}"#).await;
        let raced = in_flight.await.unwrap();
        assert_eq!(raced.status, "accepted");
        assert_eq!(e.coordinator().unwrap().tasks().iter().filter(|t| t.url.contains("racing-6.bin")).count(), 1);
        assert_eq!(receiver.handle(req("status", id6, None)).await.status, "accepted");

        // 7. Quitting Syphon normally while Unsure is open keeps the browser file on disk.
        let id7 = Uuid::new_v4();
        send_unsure(expired_a, id7, "quit-7.bin").await;
        e.close().await;
        let reopened = Engine::open(&dir.join("store"), dir.join("downloads"), page().0).await;
        assert_eq!(reopened.coordinator().unwrap().tasks().iter().filter(|t| t.url.contains("quit-7.bin")).count(), 1);
        assert_eq!(reopened.receiver().handle(req("status", id7, None)).await.status, "accepted");
        reopened.close().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_browser_file_held_by_the_renewal_keeps_its_page_and_says_when_it_cannot_be_kept() {
        let dir = temp("renew-page");
        let new = start(Behavior::new(4 * 1024 * 1024), 0).await;
        let mut gone = Behavior::new(4 * 1024 * 1024);
        gone.status = Some(403);
        let gone = start(gone, 0).await;
        let expired = {
            let store = syphon_coordinator::Store::open(&dir.join("store")).unwrap();
            let mut task: Task = serde_json::from_value(json!({
                "Id": Uuid::new_v4(), "Url": gone.url(), "Destination": dir.join("downloads").join("old.bin"),
                "PartPath": dir.join("downloads").join(".old.bin.part"), "Total": 4 * 1024 * 1024,
            })).unwrap();
            task.state = State::Failed;
            store.save(&task).unwrap();
            task.id
        };
        let (offers, seen) = page();
        let e = Engine::open(&dir.join("store"), dir.join("downloads"), offers).await;
        let receiver = e.receiver();
        let hold = |file: &str| {
            let request: syphon_coordinator::BrowserRequest = serde_json::from_value(json!({
                "version": 1, "action": "download", "requestId": Uuid::new_v4(),
                "url": format!("http://{}/{file}", new.addr), "sourcePage": "https://example.com/files",
            })).unwrap();
            let (e, receiver) = (&e, &receiver);
            async move {
                send(e, &json!({ "id": 1, "cmd": "renew-open", "task": expired }).to_string()).await;
                assert_eq!(receiver.handle(request).await.status, "accepted");
                assert_eq!(send(e, r#"{"id":2,"cmd":"renew"}"#).await["result"]["state"], "unsure");
            }
        };
        let notices = || seen.lock().unwrap().iter().filter(|m| m["event"] == "notice").map(|m| m["message"].as_str().unwrap().to_string()).collect::<Vec<_>>();

        hold("kept.bin").await;
        send(&e, r#"{"id":3,"cmd":"renew-close"}"#).await;
        let kept = e.coordinator().unwrap().tasks().into_iter().find(|t| t.url.ends_with("/kept.bin")).unwrap();
        assert_eq!(kept.extra.get("SourcePage"), Some(&json!("https://example.com/files")));
        assert!(notices().is_empty());

        // A download folder that cannot be used.
        std::fs::write(dir.join("a-file"), b"x").unwrap();
        e.set_folder(Some(dir.join("a-file"))).unwrap();
        hold("lost.bin").await;
        send(&e, r#"{"id":4,"cmd":"renew-close"}"#).await;
        assert!(!e.coordinator().unwrap().tasks().iter().any(|t| t.url.ends_with("/lost.bin")));
        let said = notices();
        assert!(said.len() == 1 && said[0].starts_with("\"lost.bin\" from your browser could not be added: "), "{said:?}");
        e.close().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn removing_deletes_the_unfinished_data_only_when_asked_to() {
        let mut behavior = Behavior::new(4 * 1024 * 1024);
        behavior.chunk_delay = Some(std::time::Duration::from_millis(20));
        let server = start(behavior, 0).await;
        for partial in [false, true] {
            let dir = temp("partial");
            let e = engine(&dir).await;
            let added = send(&e, &json!({"id":1,"cmd":"add","url":server.url()}).to_string()).await;
            let task = added["result"]["id"].clone();
            assert_eq!(e.rows()[0]["restartRequired"], false);
            let part = e.coordinator().unwrap().get(Uuid::parse_str(task.as_str().unwrap()).unwrap()).unwrap().part_path;
            while std::fs::read_dir(part.parent().unwrap()).unwrap().next().is_none() {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            send(&e, &json!({"id":2,"cmd":"pause","task":task}).to_string()).await;
            let removed = send(&e, &json!({"id":3,"cmd":"remove","task":task,"partial":partial}).to_string()).await;
            assert_eq!(removed["ok"], true, "{removed}");
            let left = std::fs::read_dir(part.parent().unwrap()).unwrap().count();
            assert_eq!(left == 0, partial, "{left} files left");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_paused_download_that_cannot_resume_can_be_restarted() {
        let server = start(Behavior::new(8192), 0).await;
        let dir = temp("restart");
        let id = {
            let saved = syphon_coordinator::Store::open(&dir.join("store")).unwrap();
            let mut task: Task = serde_json::from_value(json!({ "Id": Uuid::new_v4(), "Url": server.url(), "Destination": dir.join("downloads").join("a.bin"), "PartPath": dir.join("downloads").join(".a.part") })).unwrap();
            task.state = State::Paused;
            task.restart_required = true;
            saved.save(&task).unwrap();
            task.id
        };
        let e = engine(&dir).await;
        assert_eq!(send(&e, &json!({"id":1,"cmd":"resume","task":id}).to_string()).await["ok"], false);
        let restarted = send(&e, &json!({"id":2,"cmd":"restart","task":id}).to_string()).await;
        assert_eq!(restarted["ok"], true, "{restarted}");
        e.coordinator().unwrap().wait_idle(id).await;
        assert_eq!(e.coordinator().unwrap().get(id).unwrap().state, State::Completed);
    }

    #[test]
    fn the_extension_folder_is_found_beside_the_app_or_in_the_source_tree() {
        let ids: Value = serde_json::from_str(include_str!("../../../extensions/store-ids.json")).unwrap();
        assert!(EDGE_STORE.ends_with(&format!("/{}", ids["edge"].as_str().unwrap())));
        let dir = temp("extension");
        assert_eq!(find_extension(&dir), None);
        let source = dir.join("extensions").join("syphon");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::write(source.join("manifest.json"), "{}").unwrap();
        let deep = dir.join("target").join("debug");
        std::fs::create_dir_all(&deep).unwrap();
        assert_eq!(find_extension(&deep), Some(source));
        let bundled = deep.join("extensions");
        std::fs::create_dir_all(&bundled).unwrap();
        std::fs::write(bundled.join("manifest.json"), "{}").unwrap();
        assert_eq!(find_extension(&deep), Some(bundled));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_add_dialog_chooses_folder_name_checksum_and_whether_to_start() {
        let dir = temp("options");
        let e = engine(&dir).await;
        let elsewhere = dir.join("elsewhere");
        let sha = "AB".repeat(32);
        let sent = json!({ "id": 1, "cmd": "add", "url": "http://127.0.0.1:9/a.bin", "folder": elsewhere, "name": "mine.bin", "paused": true, "single": true, "sha256": sha });
        let reply = send(&e, &sent.to_string()).await;
        assert_eq!(reply["ok"], true, "{reply}");
        let task = e.coordinator().unwrap().tasks().remove(0);
        assert_eq!(task.destination, elsewhere.join("mine.bin"));
        assert_eq!((task.state, task.single_connection, task.expected_sha256.as_deref()), (State::Paused, true, Some(sha.to_lowercase().as_str())));
        // A wrong checksum adds nothing.
        let bad = send(&e, &json!({ "id": 2, "cmd": "add", "url": "http://127.0.0.1:9/b.bin", "sha256": "12" }).to_string()).await;
        assert_eq!((bad["ok"].clone(), bad["error"].as_str()), (json!(false), Some("Enter a 64-character SHA-256 hex checksum.")));
        assert_eq!(e.coordinator().unwrap().tasks().len(), 1);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_add_dialog_treats_manifest_links_as_mp4_unless_another_format_is_chosen() {
        let dir = temp("manifest-add");
        let e = engine(&dir).await;
        let hls = send(&e, &json!({ "id": 1, "cmd": "add", "url": "http://127.0.0.1:9/live/stream.m3u8", "paused": true }).to_string()).await;
        assert_eq!(hls["ok"], true, "{hls}");
        let dash = send(&e, &json!({ "id": 2, "cmd": "add", "url": "http://127.0.0.1:9/dash/clip.mpd", "format": "m4a", "paused": true }).to_string()).await;
        assert_eq!(dash["ok"], true, "{dash}");
        let tasks = e.coordinator().unwrap().tasks();
        let hls_task = tasks.iter().find(|t| t.url.ends_with(".m3u8")).unwrap();
        let dash_task = tasks.iter().find(|t| t.url.ends_with(".mpd")).unwrap();
        assert_eq!((hls_task.media_format.as_deref(), hls_task.destination.file_name().and_then(|n| n.to_str())), (Some("mp4"), Some("stream.mp4")));
        assert_eq!((dash_task.media_format.as_deref(), dash_task.destination.file_name().and_then(|n| n.to_str())), (Some("m4a"), Some("clip.m4a")));
        e.close().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_add_dialog_can_pick_a_folder_and_says_when_a_video_cannot_be_inspected() {
        let dir = temp("pick");
        let mut e = engine(&dir).await;
        let chosen = dir.join("picked");
        let reply = chosen.clone();
        e.pick_folder = Some(Box::new(move |_| { let reply = reply.clone(); Box::pin(async move { Some(reply) }) }));
        let picked = send(&e, r#"{"id":1,"cmd":"pick-folder"}"#).await;
        assert_eq!(picked["result"], json!(chosen.to_string_lossy()));
        e.sheets.tools = syphon_coordinator::media::Lookup { directory: None, base: dir.join("none"), fixed: Vec::new(), path: Vec::new() };
        let none = send(&e, r#"{"id":2,"cmd":"inspect","url":"https://www.youtube.com/watch?v=abcdefghijk"}"#).await;
        assert_eq!(none["ok"], false);
        assert!(none["error"].as_str().unwrap().contains("yt-dlp"), "{none}");
        let plain = send(&e, r#"{"id":3,"cmd":"inspect","url":"http://127.0.0.1:9/a.bin"}"#).await;
        assert_eq!(plain["error"], "Enter a supported video page link first.");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn closing_has_to_ask_only_while_something_is_downloading() {
        let mut behavior = Behavior::new(4 * 1024 * 1024);
        behavior.chunk_delay = Some(std::time::Duration::from_millis(50));
        let server = start(behavior, 0).await;
        let e = engine(&temp("closing")).await;
        assert!(!e.downloading());
        assert_eq!(send(&e, r#"{"id":9,"cmd":"downloading"}"#).await["result"], false);
        let added = send(&e, &json!({"id":1,"cmd":"add","url":server.url()}).to_string()).await;
        assert!(e.downloading());
        assert_eq!(send(&e, r#"{"id":9,"cmd":"downloading"}"#).await["result"], true);
        send(&e, &json!({"id":2,"cmd":"pause","task":added["result"]["id"]}).to_string()).await;
        assert!(!e.downloading(), "a paused download is already safe");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn minimise_to_tray_is_off_until_chosen_and_is_remembered() {
        let dir = temp("tray");
        let e = engine(&dir).await;
        assert_eq!(send(&e, r#"{"id":1,"cmd":"settings"}"#).await["result"]["tray"], false);
        assert!(!e.to_tray());
        // Closing asks until told otherwise; before it had a choice of its own it followed the tray setting.
        assert_eq!(e.on_close(), "ask");
        assert_eq!(set(&e, "tray", json!(true)).await["result"]["tray"], true);
        assert_eq!(e.on_close(), "tray");
        assert_eq!(set(&e, "close", json!("quit")).await["result"]["close"], "quit");
        assert_eq!(e.on_close(), "quit");
        assert_eq!(set(&e, "close", json!("nonsense")).await["result"]["close"], "ask");
        assert_eq!(e.on_close(), "ask");
        assert!(e.to_tray());
        e.close().await;
        drop(e);
        assert!(engine(&dir).await.to_tray());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn settings_are_saved_applied_and_still_there_next_time() {
        let dir = temp("settings");
        let e = engine(&dir).await;
        let first = send(&e, r#"{"id":1,"cmd":"settings"}"#).await["result"].clone();
        assert_eq!(
            (&first["connections"], &first["concurrent"], &first["speed"], &first["single"], &first["duplicate"], &first["customFolder"]),
            (&json!(4), &json!(2), &json!(0), &json!(false), &json!(""), &json!(false))
        );
        assert_eq!(first["folder"], json!(dir.join("downloads").to_string_lossy()));
        set(&e, "connections", json!(8)).await;
        set(&e, "concurrent", json!(6)).await;
        set(&e, "speed", json!("100")).await;
        set(&e, "single", json!(true)).await;
        set(&e, "duplicate", json!("replace")).await;
        let options = e.coordinator().unwrap().options();
        assert_eq!((options.maximum_connections_per_file, options.maximum_connections_per_origin, options.maximum_concurrent_downloads, options.global_bytes_per_second), (8, 8, 6, 102_400));
        let refused = set(&e, "speed", json!("-1")).await;
        assert_eq!(refused["error"], "Enter a non-negative whole number in KB/s (0 for unlimited).");
        e.close().await;

        let e = engine(&dir).await;
        let again = send(&e, r#"{"id":1,"cmd":"settings"}"#).await["result"].clone();
        assert_eq!(
            (&again["connections"], &again["concurrent"], &again["speed"], &again["single"], &again["duplicate"]),
            (&json!(8), &json!(6), &json!(100), &json!(true), &json!("replace"))
        );
        assert_eq!(e.coordinator().unwrap().options().maximum_concurrent_downloads, 6);
        let link = send(&e, r#"{"id":1,"cmd":"add","url":"http://127.0.0.1:9/one.bin"}"#).await;
        assert_eq!(link["ok"], true, "{link}");
        assert!(e.coordinator().unwrap().tasks()[0].single_connection);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn oversized_speed_limit_is_refused_without_writing_and_clamped_on_load() {
        let dir = temp("speed-limit");
        let e = engine(&dir).await;
        set(&e, "speed", json!("500")).await;
        let refused = set(&e, "speed", json!("2000000")).await;
        assert_eq!(refused["ok"], false);
        assert_eq!(refused["error"], "Choose Unlimited (0), or a speed between 1 KB/s and 1 GB/s.");
        // Nothing invalid reaches disk; previous setting stays intact.
        let disk: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("settings.json")).unwrap()).unwrap();
        assert_eq!(disk["GlobalSpeedLimitKiB"], 500);
        // Seed one task so we also verify history loads when recovering from an oversized settings.json.
        let added = send(&e, r#"{"id":1,"cmd":"add","url":"http://127.0.0.1:9/one.bin"}"#).await;
        assert_eq!(added["ok"], true);
        e.close().await;

        std::fs::write(dir.join("settings.json"), r#"{"GlobalSpeedLimitKiB":2000000}"#).unwrap();
        let reopened = engine(&dir).await;
        let rows = send(&reopened, r#"{"id":1,"cmd":"list"}"#).await;
        assert_eq!(rows["ok"], true, "{rows}");
        assert_eq!(rows["result"].as_array().unwrap().len(), 1);
        let view = send(&reopened, r#"{"id":2,"cmd":"settings"}"#).await["result"].clone();
        assert_eq!(view["speed"], 1_048_576);
        let max_ok = set(&reopened, "speed", json!("1048576")).await;
        assert_eq!(max_ok["ok"], true);
        reopened.close().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_chosen_folder_takes_new_downloads_until_it_is_reset() {
        let dir = temp("folder");
        let e = engine(&dir).await;
        let chosen = dir.join("elsewhere");
        std::fs::create_dir_all(&chosen).unwrap();
        e.set_folder(Some(chosen.clone())).unwrap();
        let view = send(&e, r#"{"id":1,"cmd":"settings"}"#).await["result"].clone();
        assert_eq!((&view["folder"], &view["customFolder"]), (&json!(chosen.to_string_lossy()), &json!(true)));
        send(&e, r#"{"id":1,"cmd":"add","url":"http://127.0.0.1:9/one.bin"}"#).await;
        assert!(e.coordinator().unwrap().tasks()[0].destination.starts_with(&chosen));
        assert_eq!(syphon_coordinator::Desktop::download_folder(&*e.offers), Some(chosen));
        let view = send(&e, r#"{"id":1,"cmd":"settings-folder","reset":true}"#).await["result"].clone();
        assert_eq!((&view["folder"], &view["customFolder"]), (&json!(dir.join("downloads").to_string_lossy()), &json!(false)));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn saving_one_setting_keeps_the_others() {
        let dir = temp("keep");
        std::fs::write(dir.join("settings.json"), r#"{"ShowCompletionDialogs":false,"DuplicateAction":"existing"}"#).unwrap();
        let e = engine(&dir).await;
        set(&e, "connections", json!(2)).await;
        let saved: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("settings.json")).unwrap()).unwrap();
        assert_eq!(saved, json!({ "ShowCompletionDialogs": false, "DuplicateAction": "existing", "MaximumConnectionsPerFile": 2 }));
    }

    #[test]
    fn what_a_row_opens_is_only_ever_its_own_file_or_folder() {
        let dir = temp("open");
        let folder = dir.join("downloads");
        let group = SpotifyCollection { id: Uuid::new_v4(), name: "Mix".into(), track_count: 1, unmatched: vec![], source_url: None, positions: Default::default() };
        let task = |name: &str, state, grouped: bool| {
            let mut task = member(&group, name, state);
            task.destination = folder.join(name);
            if !grouped {
                task.spotify_collection = None;
            }
            task
        };
        let done = task("done.mp3", State::Completed, false);
        let running = task("running.mp3", State::Downloading, false);
        let gone = task("gone.mp3", State::Completed, false);
        let song = task("song.mp3", State::Completed, true);
        std::fs::write(&done.destination, b"x").unwrap();
        let tasks = [done, running, gone, song];
        let ask = |id, what| target(&tasks, id, what);

        assert_eq!(ask(tasks[0].id, "file"), Ok(Show::Open(folder.join("done.mp3"))));
        assert_eq!(ask(tasks[0].id, "folder"), Ok(Show::Select(folder.join("done.mp3"))));
        // Not finished, or no longer there: nothing opens, but its folder can still be seen.
        assert_eq!(ask(tasks[1].id, "file"), Err("The completed file could not be found.".to_string()));
        assert_eq!(ask(tasks[2].id, "file"), Err("The completed file could not be found.".to_string()));
        assert_eq!(ask(tasks[1].id, "folder"), Ok(Show::Folder(folder.clone())));
        assert_eq!(ask(group.id, "folder"), Ok(Show::Folder(folder.clone())));
        assert_eq!(ask(Uuid::new_v4(), "folder"), Err("That download is no longer in the list.".to_string()));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn replies_match_the_sidecar_protocol() {
        let dir = temp("protocol");
        let e = engine(&dir).await;
        assert_eq!(send(&e, r#"{"id":1,"cmd":"list"}"#).await, json!({"id":1,"ok":true,"result":[]}));
        assert_eq!(send(&e, r#"{"id":2,"cmd":"nonsense"}"#).await, json!({"id":2,"ok":false,"error":"Unknown command."}));
        assert_eq!(send(&e, r#"{"id":3,"cmd":"add","url":"not a link"}"#).await, json!({"id":3,"ok":false,"error":"Paste a full link."}));
        assert_eq!(send(&e, "{").await["ok"], false);
        // The page's own messages carry no id.
        assert_eq!(send(&e, r#"{"cmd":"list"}"#).await["id"], Value::Null);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_floating_window_lists_resumes_and_hides_rows() {
        let server = start(Behavior::new(1024 * 1024), 0).await;
        let dir = temp("float");
        let e = engine(&dir).await;
        let added = send(&e, &json!({"id":1,"cmd":"add","url":server.url()}).to_string()).await;
        let task = added["result"]["id"].as_str().unwrap().to_string();
        let id = Uuid::parse_str(&task).unwrap();
        let act = |cmd: &str| json!({"id":2,"cmd":cmd,"task":task}).to_string();
        send(&e, &act("pause")).await;
        let shown = send(&e, r#"{"id":3,"cmd":"float"}"#).await;
        assert_eq!(shown["result"]["rows"][0]["kind"], "paused");

        // A paused row's main button resumes it.
        assert_eq!(send(&e, &act("float-primary")).await["ok"], true);
        e.coordinator().unwrap().wait_idle(id).await;
        let shown = send(&e, r#"{"id":4,"cmd":"float"}"#).await;
        assert_eq!((&shown["result"]["rows"][0]["kind"], &shown["result"]["newlyFinished"][0]["id"]), (&json!("done"), &json!(task)));

        send(&e, &act("float-hide")).await;
        assert_eq!(send(&e, r#"{"id":5,"cmd":"float"}"#).await["result"]["rows"], json!([]));
        send(&e, &act("float-restore")).await;
        assert_eq!(send(&e, r#"{"id":6,"cmd":"float"}"#).await["result"]["rows"][0]["kind"], "done");
        // Nothing here removed it from the list itself.
        assert_eq!(e.rows().as_array().unwrap().len(), 1);
    }

    #[test]
    fn a_media_row_without_a_total_carries_the_estimate() {
        let task: Task = serde_json::from_value(json!({
            "Id": Uuid::new_v4(), "Url": "http://127.0.0.1:9/talk.mp4", "Destination": "talk.mp3", "PartPath": ".talk.part",
            "State": 2, "Received": 500, "MediaFormat": "mp3", "EstimatedTotal": 2000
        }))
        .unwrap();
        let row = row(&task);
        assert_eq!((&row["total"], &row["estimatedTotal"]), (&Value::Null, &json!(2000)));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_download_is_added_listed_paused_resumed_and_removed() {
        let dir = temp("flow");
        let e = engine(&dir).await;
        let mut behavior = syphon_engine::testserver::Behavior::new(4 * 1024 * 1024);
        behavior.chunk_delay = Some(std::time::Duration::from_millis(20));
        let server = syphon_engine::testserver::start(behavior, 0).await;

        let added = send(&e, &json!({"id":1,"cmd":"add","url":server.url()}).to_string()).await;
        assert_eq!(added["ok"], true, "{added}");
        let mut keys: Vec<&String> = added["result"].as_object().unwrap().keys().collect();
        keys.sort();
        assert_eq!(keys, ["bytesPerSecond", "destination", "estimatedTotal", "failure", "id", "message", "name", "received", "refreshable", "restartRequired", "state", "total", "url"]);
        assert_eq!(added["result"]["name"], "file.bin");
        let task = added["result"]["id"].as_str().unwrap().to_string();

        let act = |cmd: &str| json!({"id":2,"cmd":cmd,"task":task}).to_string();
        assert_eq!(send(&e, &act("pause")).await, json!({"id":2,"ok":true,"result":null}));
        assert_eq!(e.rows()[0]["state"], "Paused");
        assert_eq!(send(&e, &act("retry")).await["result"], false);
        assert_eq!(send(&e, &act("resume")).await["ok"], true);
        let id = Uuid::parse_str(&task).unwrap();
        e.coordinator().unwrap().wait_idle(id).await;
        assert_eq!(e.coordinator().unwrap().get(id).unwrap().state, State::Completed);
        assert_eq!(e.rows()[0]["state"], "Completed");
        assert_eq!(e.rows()[0]["total"], 4 * 1024 * 1024);

        // The same link again does not touch the finished file.
        set(&e, "duplicate", json!("numbered")).await;
        let again = send(&e, &json!({"cmd":"add","url":server.url()}).to_string()).await;
        assert_eq!(again["result"]["name"], "file (2).bin");

        assert_eq!(send(&e, &act("remove")).await["ok"], true);
        assert_eq!(e.rows().as_array().unwrap().len(), 1);
        assert!(dir.join("downloads").join("Misc").join("file.bin").exists());
        e.close().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_folder_held_by_another_syphon_is_reported_to_the_page() {
        let dir = temp("held");
        let held = Coordinator::open(&dir.join("store"), TransferOptions::default()).await.unwrap();
        let e = engine(&dir).await;
        let reply = send(&e, r#"{"cmd":"list"}"#).await;
        assert_eq!(reply["ok"], false);
        assert!(!reply["error"].as_str().unwrap().is_empty());
        held.close().await;
    }

    fn member(group: &SpotifyCollection, name: &str, state: State) -> Task {
        let mut task: Task = serde_json::from_value(json!({ "Id": Uuid::new_v4(), "Url": "https://www.youtube.com/watch?v=abcdefghijk", "Destination": format!("C:\\music\\Mix\\{name}.mp3"), "PartPath": ".x.part" })).unwrap();
        (task.state, task.spotify_collection) = (state, Some(group.clone()));
        task
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn matching_that_cannot_run_says_why() {
        let dir = temp("no-tools");
        let mut e = engine(&dir).await;
        e.sheets.tools = syphon_coordinator::media::Lookup { directory: None, base: dir.join("none"), fixed: Vec::new(), path: Vec::new() };
        let link = "https://open.spotify.com/album/2222222222222222222222";
        let track = AlbumTrack { title: "Song".into(), url: "https://open.spotify.com/track/1111111111111111111111".into(), artist: "Artist".into(), duration_ms: 200_000, track_number: None, disc_number: None, explicit: None };
        e.sheets.remember(link, Album { title: "Road".into(), tracks: vec![track.clone()], artwork: Some("https://example.com/a.jpg".into()), kind: "album".into(), artist: None, release_date: None });
        let reply = send(&e, &json!({ "id": 1, "cmd": "collection-queue", "url": link, "format": "mp3", "keys": [track.url] }).to_string()).await;
        assert_eq!(reply["ok"], false);
        assert!(reply["error"].as_str().unwrap().contains("yt-dlp"), "{reply}");
        assert_eq!(e.rows(), json!([]));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_paused_file_takes_a_new_link() {
        let e = engine(&temp("link")).await;
        let server = start(Behavior::new(1024), 0).await;
        let c = e.coordinator().unwrap();
        let id = c.add("http://127.0.0.1:9/old.bin", &temp("link-file").join("a.bin"), true).unwrap().id;
        assert_eq!(e.rows()[0]["refreshable"], true);
        let line = |url: &str| json!({ "id": 1, "cmd": "replace-link", "task": id, "url": url }).to_string();
        let reply = send(&e, &line("nonsense")).await;
        assert_eq!(reply, json!({ "id": 1, "ok": false, "error": "Paste a fresh HTTP or HTTPS file link." }));
        let reply = send(&e, &line(&server.url())).await;
        assert_eq!(reply, json!({ "id": 1, "ok": true, "result": null }));
        assert_eq!(c.get(id).unwrap().url, server.url());
        assert_eq!(send(&e, r#"{"cmd":"replace-link-cancel"}"#).await["ok"], true);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_finished_file_can_be_checked_without_changing_its_record() {
        let e = engine(&temp("verify")).await;
        let server = start(Behavior::new(2048), 0).await;
        let c = e.coordinator().unwrap();
        let id = c.add(&server.url(), &temp("verify-file").join("a.bin"), false).unwrap().id;
        c.resume(id).unwrap();
        c.wait_idle(id).await;
        let before = serde_json::to_value(c.get(id).unwrap()).unwrap();
        let line = |expected: &str| json!({ "id": 1, "cmd": "verify", "task": id, "expected": expected }).to_string();
        let reply = send(&e, &line("")).await;
        let sha = syphon_engine::testserver::expected_sha256(2048);
        assert_eq!(reply["result"], json!({ "sha256": sha, "length": 2048, "matchesRecorded": true, "matchesExpected": null }));
        assert_eq!(send(&e, &line("abc")).await["ok"], false);
        assert_eq!(send(&e, r#"{"cmd":"verify-cancel"}"#).await["ok"], true);
        assert_eq!(serde_json::to_value(c.get(id).unwrap()).unwrap(), before);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_offer_is_filled_in_with_what_the_headers_say() {
        let server = start(Behavior::new(5000), 0).await;
        let (offers, seen) = page();
        let offered = Offer { name: "file.bin".into(), host: "127.0.0.1".into(), link: Url::parse(&server.url()).unwrap(), media: false, format: None, quality: None, estimated_bytes: None };
        let asking = offers.clone();
        let waiting = tokio::spawn(async move { asking.confirm(offered).await });
        for _ in 0..500 {
            if seen.lock().unwrap().len() >= 2 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        let said = seen.lock().unwrap().clone();
        let id = said[0]["offer"].as_u64().unwrap();
        let preview = json!({ "event": "preview", "offer": id, "bytes": 5000, "message": "Server preview; actual filename, size and resume support are checked when downloading." });
        assert_eq!(said[1], preview);
        // A page that connects late is told both again.
        offers.repeat();
        assert_eq!(seen.lock().unwrap()[3], preview);
        offers.answer(id, Some(Choice::default())).unwrap();
        assert!(waiting.await.unwrap());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_link_from_the_browser_waits_for_its_window() {
        let (offers, seen, fronts) = window();
        let engine = Engine::open(&temp("early-sheet"), temp("early-sheet-files"), offers.clone()).await;
        let link = "https://open.spotify.com/album/4aawyAB9vmqN3uQ7FjRGTy";
        offers.sheet(link);
        // Nothing goes to the main window, which stays where it is.
        assert_eq!((seen.lock().unwrap().len(), fronts.load(Ordering::SeqCst)), (0, 0));
        assert_eq!(engine.sheet_waiting().as_deref(), Some(link));
        // Shown once; the window can still ask what it was opened for until that is dealt with.
        assert_eq!(engine.sheet_waiting(), None);
        assert_eq!(send(&engine, r#"{"id":1,"cmd":"sheet-current"}"#).await["result"], json!(link));
        send(&engine, r#"{"id":2,"cmd":"collection-cancel"}"#).await;
        assert_eq!(send(&engine, r#"{"id":3,"cmd":"sheet-current"}"#).await["result"], Value::Null);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_duplicate_is_asked_about_and_the_choice_remembered() {
        let dir = temp("duplicate");
        let (offers, seen) = page();
        let _engine = Engine::open(&dir.join("store"), temp("duplicate-files"), offers.clone()).await;
        let found = syphon_coordinator::Duplicate { destination: dir.join("a<b>.bin"), task: None, on_disk: true, can_replace: false };
        std::fs::write(dir.join("a<b>.bin"), vec![0; 2 * 1024 * 1024]).ok();
        let offer = DuplicateOffer { duplicate: found, numbered_name: "a (2).bin".into(), name: "a.bin".into(), link: Url::parse("http://127.0.0.1:9/a.bin").unwrap() };
        assert_eq!(offers.duplicate_choice(), None);

        let asking = offers.clone();
        let waiting = tokio::spawn(async move { asking.duplicate(offer).await });
        while seen.lock().unwrap().is_empty() {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        let said = seen.lock().unwrap()[0].clone();
        let id = said["offer"].as_u64().unwrap();
        assert_eq!(said["event"], "duplicate");
        assert_eq!(said["headline"], "This file already exists on disk");
        assert_eq!(said["existingLabel"], "Keep existing file");
        assert_eq!(said["numberedLabel"], "Save as \"a (2).bin\"");
        assert_eq!((&said["canReplace"], &said["replaceLabel"]), (&json!(false), &json!("Replace existing file (finish or remove active download first)")));
        // Its window can ask for it, and the main one is not told again.
        assert_eq!(send(&_engine, r#"{"cmd":"duplicate-current"}"#).await["result"], said);

        let answer = json!({ "id": 1, "cmd": "duplicate", "offer": id, "choice": "numbered", "remember": true }).to_string();
        assert_eq!(send(&_engine, &answer).await["ok"], true);
        assert_eq!(waiting.await.unwrap(), Resolution::SaveNumbered);
        assert_eq!(offers.duplicate_choice(), Some(Resolution::SaveNumbered));
        assert_eq!(std::fs::read_to_string(dir.join("settings.json")).unwrap(), r#"{"DuplicateAction":"numbered"}"#);
        assert_eq!(send(&_engine, &answer).await["ok"], false);
        assert_eq!(send(&_engine, r#"{"cmd":"duplicate-current"}"#).await["result"], Value::Null);
    }

    /// Pastes `url` again and answers the prompt it raises.
    async fn pasted_again(e: &Arc<Engine>, seen: &Seen, url: &str, choice: &str) -> Value {
        seen.lock().unwrap().clear();
        let (engine, line) = (e.clone(), json!({"id":9,"cmd":"add","url":url}).to_string());
        let adding = tokio::spawn(async move { send(&engine, &line).await });
        let prompt = loop {
            let found = seen.lock().unwrap().iter().find(|event| event["event"] == "duplicate").cloned();
            match found {
                Some(prompt) => break prompt,
                None => tokio::time::sleep(std::time::Duration::from_millis(5)).await,
            }
            assert!(!adding.is_finished(), "added without asking");
        };
        assert_eq!(prompt["source"], "link");
        // The two sides of the dialog: what is already here, and the link, whose size follows.
        assert_eq!((&prompt["newName"], &prompt["host"]), (&json!("file.bin"), &json!("127.0.0.1")));
        let size = loop {
            let found = seen.lock().unwrap().iter().find(|event| event["event"] == "preview").cloned();
            match found {
                Some(preview) => break preview,
                None => tokio::time::sleep(std::time::Duration::from_millis(5)).await,
            }
        };
        assert_eq!((&size["offer"], &size["bytes"]), (&prompt["offer"], &json!(8192)));
        let answer = json!({"id":10,"cmd":"duplicate","offer":prompt["offer"],"choice":choice,"remember":false}).to_string();
        assert_eq!(send(e, &answer).await["ok"], true);
        adding.await.unwrap()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_same_link_added_twice_at_once_is_one_download() {
        let server = start(Behavior::new(8192), 0).await;
        for round in 0..20 {
            let dir = temp("twice");
            let e = engine(&dir).await;
            set(&e, "duplicate", json!("existing")).await;
            let e = Arc::new(e);
            let add = || {
                let (e, line) = (e.clone(), json!({ "id": 1, "cmd": "add", "url": server.url(), "paused": round % 2 == 0 }).to_string());
                tokio::spawn(async move { send(&e, &line).await["result"]["id"].clone() })
            };
            let (one, two) = (add(), add());
            assert_eq!(one.await.unwrap(), two.await.unwrap());
            assert_eq!(e.rows().as_array().unwrap().len(), 1);
            e.close().await;
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_pasted_link_that_repeats_a_download_asks_first() {
        let server = start(Behavior::new(8192), 0).await;
        let url = server.url();
        let dir = temp("pasted");
        let (offers, seen) = page();
        let e = Arc::new(Engine::open(&dir.join("store"), dir.join("downloads"), offers).await);
        let first = send(&e, &json!({"id":1,"cmd":"add","url":url}).to_string()).await["result"]["id"].clone();
        let id = Uuid::parse_str(first.as_str().unwrap()).unwrap();
        e.coordinator().unwrap().wait_idle(id).await;
        let original = e.coordinator().unwrap().get(id).unwrap().destination;

        assert_eq!(pasted_again(&e, &seen, &url, "cancel").await["result"], Value::Null);
        assert_eq!(pasted_again(&e, &seen, &url, "existing").await["result"]["id"], first);
        assert_eq!(e.rows().as_array().unwrap().len(), 1);

        let numbered = pasted_again(&e, &seen, &url, "numbered").await["result"].clone();
        assert_ne!(numbered["destination"], json!(original));
        e.coordinator().unwrap().wait_idle(Uuid::parse_str(numbered["id"].as_str().unwrap()).unwrap()).await;
        assert_eq!(e.rows().as_array().unwrap().len(), 2);

        // Replacing leaves one file under the old name and drops the old row.
        let replacing = pasted_again(&e, &seen, &url, "replace").await["result"]["id"].clone();
        let replacing = Uuid::parse_str(replacing.as_str().unwrap()).unwrap();
        e.coordinator().unwrap().wait_idle(replacing).await;
        assert_eq!(e.coordinator().unwrap().get(replacing).unwrap().destination, original);
        let replaced = e.coordinator().unwrap().get(replacing).unwrap();
        assert_eq!(replaced.message, "Download complete. Replaced the previous file.");
        assert_eq!(std::fs::metadata(&original).unwrap().len(), 8192);
        let old = e.coordinator().unwrap().get(id).unwrap();
        assert_eq!(old.message, "Replaced by a fresh download. Previous bytes retained.");
        assert!(old.destination != original && old.destination.is_file());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_file_already_on_disk_can_be_kept_and_a_remembered_choice_is_not_asked_again() {
        let server = start(Behavior::new(8192), 0).await;
        let dir = temp("kept");
        let (offers, seen) = page();
        let e = Arc::new(Engine::open(&dir.join("store"), dir.join("downloads"), offers).await);
        let name = syphon_coordinator::url_filename(&Url::parse(&server.url()).unwrap());
        let file = dir.join("downloads").join(syphon_coordinator::category(&name, None)).join(&name);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "mine").unwrap();
        let kept = pasted_again(&e, &seen, &server.url(), "existing").await;
        assert_eq!(kept["result"], json!({ "message": "Existing file was kept on disk." }));
        assert_eq!(e.rows(), json!([]));

        set(&e, "duplicate", json!("existing")).await;
        let again = send(&e, &json!({"id":1,"cmd":"add","url":server.url()}).to_string()).await;
        assert_eq!(again["result"], json!({ "message": "Existing file was kept on disk." }));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "mine");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_collection_link_opens_a_sheet_and_adds_nothing() {
        let e = engine(&temp("sheet")).await;
        for link in ["https://open.spotify.com/album/2222222222222222222222", "https://open.spotify.com/track/1111111111111111111111", "https://www.youtube.com/playlist?list=PL1234567890"] {
            let reply = send(&e, &json!({ "id": 1, "cmd": "add", "url": link }).to_string()).await;
            assert_eq!(reply, json!({ "id": 1, "ok": true, "result": { "sheet": link } }));
        }
        assert_eq!(e.rows(), json!([]));
        assert_eq!(send(&e, r#"{"cmd":"collection-cancel"}"#).await["ok"], true);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn one_stuck_member_does_not_stop_the_rest_of_its_group() {
        let dir = temp("stuck-member");
        let server = start(Behavior::new(10_000), 0).await;
        let group = SpotifyCollection { id: Uuid::new_v4(), name: "Road".into(), track_count: 2, unmatched: Vec::new(), source_url: None, positions: None };
        for command in ["resume", "retry"] {
            let store = dir.join(command);
            let ids = {
                let saved = syphon_coordinator::Store::open(&store).unwrap();
                ["a", "b"].map(|name| {
                    let state = if command == "resume" { State::Paused } else { State::Failed };
                    let mut task = member(&group, name, state);
                    task.url = server.url();
                    task.destination = dir.join("downloads").join(format!("{command}-{name}.bin"));
                    task.part_path = dir.join("downloads").join(format!(".{command}-{name}.part"));
                    // The first needs the browser's sign-in again, which only the browser can give.
                    task.requires_browser_context = name == "a";
                    saved.save(&task).unwrap();
                    task.id
                })
            };
            let (offers, _) = page();
            let engine = Engine::open(&store, dir.join("downloads"), offers).await;
            let reply = send(&engine, &json!({ "id": 1, "cmd": command, "task": group.id }).to_string()).await;
            assert_eq!(reply["ok"], false, "{command}: {reply}");
            let coordinator = engine.coordinator().unwrap();
            coordinator.wait_idle(ids[1]).await;
            assert_eq!(coordinator.get(ids[1]).unwrap().state, State::Completed, "{command}: {:?}", coordinator.get(ids[1]));
            engine.close().await;
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn pausing_a_group_leaves_failed_members_failed_while_pausing_running_ones() {
        let dir = temp("pause-group");
        let mut slow = Behavior::new(4 * 1024 * 1024);
        slow.chunk_delay = Some(std::time::Duration::from_millis(25));
        let server = start(slow, 0).await;
        let group = SpotifyCollection { id: Uuid::new_v4(), name: "Mix".into(), track_count: 2, unmatched: Vec::new(), source_url: None, positions: None };
        let (running_id, failed_id) = {
            let saved = syphon_coordinator::Store::open(&dir.join("store")).unwrap();
            let mut running = member(&group, "running", State::Paused);
            running.media_format = None;
            running.url = server.url();
            running.destination = dir.join("downloads").join("running.bin");
            running.part_path = dir.join("downloads").join(".running.part");
            let mut failed = member(&group, "failed", State::Failed);
            failed.message = "Original failure reason.".into();
            saved.save(&running).unwrap();
            saved.save(&failed).unwrap();
            (running.id, failed.id)
        };
        let e = engine(&dir).await;
        e.coordinator().unwrap().resume(running_id).unwrap();
        while e.coordinator().unwrap().get(running_id).unwrap().state != State::Downloading {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        let reply = send(&e, &json!({ "id": 1, "cmd": "pause", "task": group.id }).to_string()).await;
        assert_eq!(reply["ok"], true);
        let coordinator = e.coordinator().unwrap();
        assert_eq!(coordinator.get(running_id).unwrap().state, State::Paused);
        let kept = coordinator.get(failed_id).unwrap();
        assert_eq!((kept.state, kept.message.as_str()), (State::Failed, "Original failure reason."));
        e.close().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn clearing_forgets_whole_rows_or_nothing() {
        let dir = temp("clear");
        let group = SpotifyCollection { id: Uuid::new_v4(), name: "Road".into(), track_count: 2, unmatched: Vec::new(), source_url: None, positions: None };
        let file = dir.join("downloads").join("kept.mp3");
        std::fs::write(&file, b"kept").unwrap();
        let (single, paused) = {
            let saved = syphon_coordinator::Store::open(&dir.join("store")).unwrap();
            for name in ["a", "b"] {
                saved.save(&member(&group, name, State::Completed)).unwrap();
            }
            let mut task = member(&group, "one", State::Completed);
            (task.spotify_collection, task.destination) = (None, file.clone());
            let mut held = member(&group, "held", State::Paused);
            held.spotify_collection = None;
            saved.save(&task).unwrap();
            saved.save(&held).unwrap();
            (task.id, held.id)
        };
        let e = engine(&dir).await;
        let clear = |ids: &[Uuid]| json!({ "id": 1, "cmd": "clear", "tasks": ids }).to_string();

        assert_eq!(send(&e, &clear(&[single, paused])).await["ok"], false);
        assert_eq!(e.rows().as_array().unwrap().len(), 3);

        assert_eq!(send(&e, &clear(&[group.id, single])).await["result"], 3);
        let rows = e.rows();
        assert_eq!(rows.as_array().unwrap().len(), 1);
        assert_eq!(rows[0]["id"], json!(paused));
        assert!(file.exists());
        e.close().await;
    }

    #[test]
    fn a_collections_tracks_share_one_row() {
        let group = SpotifyCollection { id: Uuid::new_v4(), name: "<img src=x>".into(), track_count: 4, unmatched: vec!["Song D".into()], source_url: None, positions: None };
        let tasks = [member(&group, "a", State::Completed), member(&group, "b", State::Failed), member(&group, "c", State::Paused)];
        let rows = rows(&tasks);
        assert_eq!(rows.as_array().unwrap().len(), 1);
        let row = &rows[0];
        assert_eq!(row["group"], json!({ "kind": "collection", "id": group.id, "title": "<img src=x>", "saved": 1, "expected": 4, "review": 2 }));
        assert_eq!((&row["id"], &row["name"], &row["state"]), (&json!(group.id), &json!("<img src=x>"), &json!("Failed")));
        assert_eq!((&row["message"], &row["action"]), (&json!("1 of 4 tracks saved \u{b7} 2 need review"), &json!("Review (2)")));
        assert_eq!(row["members"].as_array().unwrap().len(), 3);
        assert_eq!(row["members"][1]["state"], "Failed");
    }

    #[test]
    fn a_blocked_collection_row_offers_try_again_ahead_of_review() {
        let group = SpotifyCollection {
            id: Uuid::new_v4(),
            name: "Trip Hop".into(),
            track_count: 6,
            unmatched: vec!["Song E".into(), "Song F".into()],
            source_url: Some("https://open.spotify.com/playlist/x".into()),
            positions: None,
        };
        let mut blocked = member(&group, "c", State::Paused);
        blocked.failure_code = Some("bot-check".into());
        let tasks = [
            member(&group, "a", State::Completed),
            member(&group, "b", State::Failed),
            blocked.clone(),
            member(&group, "d", State::Paused),
        ];
        let row = &rows(&tasks)[0];
        assert_eq!((&row["state"], &row["action"]), (&json!("Paused"), &json!("Try again")));
        assert_eq!(row["message"], json!("1 of 6 tracks saved \u{b7} YouTube is limiting downloads \u{b7} 3 need review"));

        let running = [
            member(&group, "a", State::Completed),
            blocked,
            member(&group, "d", State::Queued),
        ];
        let row = &rows(&running)[0];
        assert_eq!((&row["state"], &row["action"]), (&json!("Downloading"), &json!("Pause")));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn resume_on_spotify_collection_leaves_failed_and_cancelled_members_alone() {
        let dir = temp("resume-spotify");
        let server = start(Behavior::new(10_000), 0).await;
        let group = SpotifyCollection { id: Uuid::new_v4(), name: "Mix".into(), track_count: 3, unmatched: Vec::new(), source_url: None, positions: None };
        let (paused_id, failed_id, cancelled_id) = {
            let saved = syphon_coordinator::Store::open(&dir.join("store")).unwrap();
            let mut paused = member(&group, "paused", State::Paused);
            paused.failure_code = Some("bot-check".into());
            let mut failed = member(&group, "failed", State::Failed);
            failed.message = "Duration changed.".into();
            let mut cancelled = member(&group, "cancelled", State::Cancelled);
            cancelled.message = "Cancelled.".into();
            for task in [&mut paused, &mut failed, &mut cancelled] {
                task.url = server.url();
                task.destination = dir.join("downloads").join(task.destination.file_name().unwrap());
                task.part_path = task.destination.with_extension("part");
            }
            saved.save(&paused).unwrap();
            saved.save(&failed).unwrap();
            saved.save(&cancelled).unwrap();
            (paused.id, failed.id, cancelled.id)
        };
        let e = engine(&dir).await;
        let reply = send(&e, &json!({ "id": 1, "cmd": "resume", "task": group.id }).to_string()).await;
        assert_eq!(reply["ok"], true, "{reply}");
        let c = e.coordinator().unwrap();
        let failed = c.get(failed_id).unwrap();
        let cancelled = c.get(cancelled_id).unwrap();
        assert_eq!((failed.state, failed.message.as_str()), (State::Failed, "Duration changed."));
        assert_eq!((cancelled.state, cancelled.message.as_str()), (State::Cancelled, "Cancelled."));
        c.wait_idle(paused_id).await;
        let paused = c.get(paused_id).unwrap();
        assert_eq!((paused.state, paused.failure_code.as_deref()), (State::Completed, None), "{paused:?}");
        e.close().await;
    }

    #[test]
    fn a_finished_playlist_offers_its_folder_and_a_running_one_a_pause() {
        let playlist = YoutubePlaylistDownload { id: Uuid::new_v4(), title: "Talks".into(), video_count: 2 };
        let mut tasks: Vec<Task> = (0..2).map(|i| {
            let mut task = member(&SpotifyCollection { id: Uuid::nil(), name: String::new(), track_count: 0, unmatched: Vec::new(), source_url: None, positions: None }, &i.to_string(), State::Completed);
            (task.spotify_collection, task.youtube_playlist) = (None, Some(playlist.clone()));
            task
        }).collect();
        let row = &rows(&tasks)[0];
        assert_eq!((&row["state"], &row["action"], &row["message"]), (&json!("Completed"), &json!("Open folder"), &json!("2 of 2 videos saved")));
        assert_eq!(row["destination"], json!("C:\\music\\Mix"));

        (tasks[0].state, tasks[0].bytes_per_second, tasks[1].state) = (State::Downloading, 2.5 * 1024.0 * 1024.0, State::Failed);
        let row = &rows(&tasks)[0];
        assert_eq!((&row["state"], &row["action"], &row["message"]), (&json!("Downloading"), &json!("Pause"), &json!("0 of 2 videos saved \u{b7} 2.5 MB/s \u{b7} 1 failed")));
    }

    #[test]
    fn review_candidates_say_how_far_off_they_are() {
        let found: Vec<Candidate> = [Some(213.0), Some(201.0), Some(188.0), Some(3900.0), None]
            .into_iter()
            .map(|duration_seconds| Candidate { title: "t".into(), channel: "c".into(), url: Url::parse("https://youtu.be/abcdefghijk").unwrap(), duration_seconds })
            .collect();
        let rows = candidate_rows(Some(200_000), &found);
        let seen: Vec<_> = rows.as_array().unwrap().iter().map(|r| (r["delta"].as_str().unwrap(), r["tone"].as_str().unwrap(), r["detail"].as_str().unwrap(), r["best"] == true)).collect();
        assert_eq!(seen, [
            ("+13s", "mid", "c \u{b7} 3:33 \u{b7} +13s longer", false),
            ("+1s", "good", "c \u{b7} 3:21 \u{b7} +1s", true),
            ("-12s", "mid", "c \u{b7} 3:08 \u{b7} 12s shorter", false),
            ("+3700s", "bad", "c \u{b7} 1:05:00 \u{b7} +3700s longer", false),
            ("", "", "c \u{b7} unknown duration", false),
        ]);
        // How close each length is, for the meter: full when exact, never empty.
        let close: Vec<_> = rows.as_array().unwrap().iter().map(|r| r["closeness"].clone()).collect();
        assert_eq!(close, [json!(90), json!(99), json!(90), json!(8), Value::Null]);
        assert_eq!(candidate_rows(None, &found)[1]["detail"], "c \u{b7} 3:21");
    }
}
