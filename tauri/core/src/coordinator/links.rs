//! A fresh link for a half-done download whose old one expired (`ReplaceLinkAsync`). Progress is
//! kept when the new link reports the same ETag and size, and a few saved blocks, spread from the
//! first to the last, are found there byte for byte. Reading all of it again would cost as much as
//! downloading it again.

use super::{blocking, engine_options, recover_marked, Coordinator, CLOSING, GONE};
use crate::{delete_partials, State};
use reqwest::{header, Response, StatusCode, Url};
use sha2::{Digest, Sha256};
use syphon_engine::{request_range, Block, Options, RequestContext};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const NOT_PAUSED: &str = "Pause an unfinished ordinary file download before updating its link.";
const UNCHECKED: &str = "The link could not be checked. Your existing link and progress were kept.";
const CANCELLED: &str = "Link check cancelled. Your existing link and progress were kept.";
const DIFFERENT: &str = "The new link points to different file data. Saved progress was kept; choose another link or restart fresh.";
pub const LINK_NOT_SAME: &str = "The new link does not identify the same resumable file. Saved progress was kept; choose another link or restart fresh.";
/// The new link works, but saved progress cannot be carried over to it.
pub const LINK_CANNOT_RESUME: &str = "This site cannot resume the download. Saved progress was kept; restart it from the beginning, or choose another link.";
pub const LINK_DIFFERENT: &str = DIFFERENT;
/// How many saved blocks are read back from a new link.
const SAMPLES: usize = 4;

/// What a saved range's answer must say about itself (`ValidateRenewal`).
fn validate(response: &Response, etag: &str, total: u64, from: u64, to: u64, effective: &Url) -> Result<(), String> {
    let text = |name| response.headers().get(name).and_then(|v| v.to_str().ok());
    let same = response.status() == StatusCode::PARTIAL_CONTENT
        && text(header::ETAG) == Some(etag)
        && !etag.starts_with("W/")
        && text(header::CONTENT_RANGE) == Some(&format!("bytes {from}-{to}/{total}"))
        && response.content_length() == Some(to - from + 1)
        && response.url() == effective
        && text(header::CONTENT_ENCODING).is_none_or(|e| e.eq_ignore_ascii_case("identity"));
    same.then_some(()).ok_or_else(|| LINK_NOT_SAME.into())
}

/// Reads a range's body against the block hashes saved for it, to its exact end.
async fn compare(mut response: Response, blocks: &[Block], length: u64, options: &Options) -> Result<(), String> {
    let (mut covered, mut hasher, mut filled) = (0u64, Sha256::new(), 0u64);
    let mut next = blocks.iter();
    let mut block = next.next();
    loop {
        let chunk = tokio::time::timeout(options.body_idle_timeout, response.chunk()).await.map_err(|_| UNCHECKED)?.map_err(|_| UNCHECKED)?;
        let Some(chunk) = chunk else { break };
        let mut rest = &chunk[..];
        while !rest.is_empty() {
            let Some(saved) = block else {
                return Err(if covered == length { "The new link returned an oversized range." } else { "The saved range manifest is incomplete." }.into());
            };
            if saved.offset != covered || saved.length == 0 || saved.length > 2 * 1024 * 1024 {
                return Err("The saved range manifest is invalid.".into());
            }
            let mut count = rest.len().min((u64::from(saved.length) - filled) as usize);
            if let Some((limiter, id)) = &options.limiter {
                count = limiter.take(*id, count).await;
            }
            hasher.update(&rest[..count]);
            rest = &rest[count..];
            filled += count as u64;
            if filled == u64::from(saved.length) {
                if hex::encode(std::mem::take(&mut hasher).finalize()) != saved.sha256 {
                    return Err(DIFFERENT.into());
                }
                covered += filled;
                filled = 0;
                block = next.next();
            }
        }
    }
    if block.is_some() {
        return Err(UNCHECKED.into());
    }
    (covered == length).then_some(()).ok_or_else(|| "The saved range manifest is incomplete.".into())
}

/// The saved blocks to read back, each with its place in the file: the first, the last and two
/// between them. The manifest must account for every saved byte.
fn samples(spans: &[(u64, u64, &[Block])]) -> Result<Vec<(u64, Block)>, String> {
    const INVALID: &str = "The saved range manifest is invalid.";
    let mut all = Vec::new();
    for (start, length, blocks) in spans {
        let mut covered = 0u64;
        for block in *blocks {
            if block.offset != covered || block.length == 0 || block.length > 2 * 1024 * 1024 {
                return Err(INVALID.into());
            }
            all.push((start + covered, Block { offset: 0, ..block.clone() }));
            covered += u64::from(block.length);
        }
        if covered != *length {
            return Err("The saved range manifest is incomplete.".into());
        }
    }
    if all.len() <= SAMPLES {
        return Ok(all);
    }
    Ok((0..SAMPLES).map(|i| all[i * (all.len() - 1) / (SAMPLES - 1)].clone()).collect())
}

/// Frees the task for other actions however the check ends.
struct Checking(Coordinator, Uuid);

impl Drop for Checking {
    fn drop(&mut self) {
        self.0.shared.lock().checking.remove(&self.1);
    }
}

impl Coordinator {
    /// Takes `link` as the download's address, keeping saved progress only if it is the same file.
    /// Nothing is changed unless it succeeds.
    pub async fn replace_link(&self, id: Uuid, link: &str, cancel: CancellationToken) -> Result<(), String> {
        self.renew_link(id, link, None, cancel).await
    }

    /// `replace_link`, with the sign-in the browser sent along with the new link.
    pub async fn renew_link(&self, id: Uuid, link: &str, sent: Option<RequestContext>, cancel: CancellationToken) -> Result<(), String> {
        let url = syphon_engine::validate_url(link.trim()).map_err(|_| "Paste a fresh HTTP or HTTPS file link.")?;
        if url.as_str().len() > 8192 || crate::media::is_youtube_video(&url) {
            return Err("Use a fresh direct file link.".into());
        }
        let (saved, context, mut options, marking, stop, _checking) = {
            let mut inner = self.shared.lock();
            if inner.closing {
                return Err(CLOSING.into());
            }
            let task = inner.tasks.get(&id).ok_or(GONE)?.clone();
            if task.media_format.is_some() || task.state == State::Completed || inner.workers.contains_key(&id) || inner.removing.contains(&id) {
                return Err(NOT_PAUSED.into());
            }
            if task.restart_required {
                return Err(LINK_CANNOT_RESUME.into());
            }
            if !inner.checking.insert(id) {
                return Err("This download's new link is already being checked.".into());
            }
            let options = engine_options(inner.effective(), &task, self.shared.limiter.clone());
            // A sign-in is only ever sent where it came from.
            let context = sent.map(std::sync::Arc::new).or_else(|| inner.contexts.get(&id).cloned()).filter(|c| Url::parse(&c.url).is_ok_and(|from| from.origin() == url.origin()));
            let marking = inner.options.mark_of_the_web_enabled;
            (task, context, options, marking, self.shared.stopping.child_token(), Checking(self.clone(), id))
        };
        options.context = context.clone();

        let checked = async {
            let (before, token) = (saved.clone(), stop.clone());
            let verified = blocking(move || recover_marked(before, marking, &token)).await.map_err(|e| e.message)?.ok_or(CANCELLED)?;
            if verified.restart_required {
                return Err(LINK_CANNOT_RESUME.to_string());
            }
            let has_data = verified.committed > 0;
            let identity = verified.etag.clone().zip(verified.total).filter(|_| has_data);
            if has_data && identity.is_none() {
                return Err(LINK_CANNOT_RESUME.into());
            }
            let ask = |range, etag| request_range(url.as_str(), range, etag, &options, &stop);
            let (probe, slot) = ask(has_data.then_some((0, 0)), identity.as_ref().map(|(tag, _)| tag.as_str())).await.map_err(|_| UNCHECKED)?;
            let effective = probe.url().clone();
            if let Some((etag, total)) = &identity {
                // The whole of the same file, unasked for, means the site ignores ranges.
                if probe.status() == StatusCode::OK && probe.content_length() == Some(*total) && probe.headers().get(header::ETAG).and_then(|v| v.to_str().ok()) == Some(etag.as_str()) {
                    return Err(LINK_CANNOT_RESUME.into());
                }
                validate(&probe, etag, *total, 0, 0, &effective)?;
                if probe.bytes().await.map_err(|_| UNCHECKED)?.len() != 1 {
                    return Err(UNCHECKED.into());
                }
                // The probe's place at the server is free again before the ranges are read.
                drop(slot);
                let spans: Vec<(u64, u64, &[Block])> = if verified.segments.is_empty() {
                    vec![(0, verified.committed, &verified.blocks)]
                } else {
                    verified.segments.iter().filter(|s| s.committed > 0).map(|s| (s.start, s.committed, s.blocks.as_slice())).collect()
                };
                for (start, block) in samples(&spans)? {
                    let end = start + u64::from(block.length) - 1;
                    let (response, _slot) = ask(Some((start, end)), Some(etag.as_str())).await.map_err(|_| UNCHECKED)?;
                    validate(&response, etag, *total, start, end, &effective)?;
                    compare(response, std::slice::from_ref(&block), u64::from(block.length), &options).await?;
                }
            } else if probe.status() != StatusCode::OK {
                return Err("The new link could not be opened. Check that it is a direct download link and that you are signed in.".into());
            }
            Ok((verified, has_data, effective))
        };
        let (verified, has_data, effective) = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(CANCELLED.into()),
            _ = stop.cancelled() => return Err(CANCELLED.into()),
            checked = checked => checked?,
        };

        let mut inner = self.shared.lock();
        if inner.closing {
            return Err(CLOSING.into());
        }
        let now = inner.tasks.get(&id).ok_or(GONE)?;
        if now.state != saved.state {
            return Err("The download changed while checking the link. Try again when it is paused.".into());
        }
        let (priority, queue_order) = (now.priority, now.queue_order);
        // With nothing worth keeping, what is on disk belongs to the old link.
        if !has_data {
            delete_partials(&saved).map_err(|e| e.to_string())?;
        }
        let mut task = verified;
        task.url = url.to_string();
        (task.priority, task.queue_order) = (priority, queue_order);
        (task.estimated_total, task.size_estimate_source, task.media_duration_seconds) = (None, None, None);
        task.effective_url = has_data.then(|| effective.to_string());
        if !has_data {
            (task.etag, task.total) = (None, None);
            (task.segments, task.blocks) = (Vec::new(), Vec::new());
        }
        task.state = State::Paused;
        (task.finished_at, task.retry_at, task.diagnostic, task.failure_code) = (None, None, None, None);
        task.requires_browser_context = context.is_some();
        if let Some(context) = &context {
            inner.contexts.insert(id, context.clone());
        }
        task.message = if has_data { "New link checked against saved data. Resume when ready." } else { "Download link updated. Resume when ready." }.into();
        inner.set(task)?;
        if context.is_none() {
            inner.contexts.remove(&id);
        }
        drop(inner);
        self.shared.notify();
        Ok(())
    }

    /// Takes `link` without checking it and starts the file again from nothing, for a site that
    /// cannot resume. The person chooses this; saved progress is discarded.
    pub fn restart_with_link(&self, id: Uuid, link: &str, sent: Option<RequestContext>) -> Result<(), String> {
        let url = syphon_engine::validate_url(link.trim()).map_err(|_| "Paste a fresh HTTP or HTTPS file link.")?;
        {
            let mut inner = self.shared.lock();
            if inner.closing {
                return Err(CLOSING.into());
            }
            let task = inner.tasks.get(&id).ok_or(GONE)?;
            if task.media_format.is_some() || task.state == State::Completed || inner.workers.contains_key(&id) || inner.removing.contains(&id) || inner.checking.contains(&id) {
                return Err(NOT_PAUSED.into());
            }
            let context = sent.filter(|c| Url::parse(&c.url).is_ok_and(|from| from.origin() == url.origin()));
            inner.change(id, |t| {
                t.url = url.to_string();
                t.requires_browser_context = context.is_some();
            })?;
            match context {
                Some(context) => inner.contexts.insert(id, std::sync::Arc::new(context)),
                None => inner.contexts.remove(&id),
            };
        }
        self.restart(id, None)
    }
}
