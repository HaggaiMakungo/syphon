//! Video pages: `PageVideoTools.cs` and the yt-dlp half of `YoutubeTools.cs`. Playlists and
//! Spotify stay in the C# app.

use super::{estimate_bytes, is_manifest_url, run, tags_from_json, CookieFile, Lookup, MediaChoice, MediaError, MediaInfo, Tool};
use crate::Clip;
use reqwest::Url;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use syphon_engine::{validate_url, RequestContext};
use tokio_util::sync::CancellationToken;

const NOT_ONE_VIDEO: &str = "This page did not resolve to a single video. Use an individual video link.";
const PROTECTED: &str = "This video is encrypted or protected and cannot be downloaded.";
pub(crate) const PLAYLIST_1080: &str = "syphon-max-1080";
const PRINTED: &str = "%(.{id,title,artist,album,track_number,release_year,live_status,is_live,duration,availability,has_drm,formats})j";
const TIERS: [&str; 9] = ["144", "240", "360", "480", "720", "1080", "1440", "2160", "4320"];

fn host(url: &Url) -> String {
    url.host_str().unwrap_or_default().to_ascii_lowercase()
}

fn is_youtube_host(url: &Url) -> bool {
    matches!(host(url).as_str(), "youtube.com" | "www.youtube.com" | "m.youtube.com" | "music.youtube.com" | "youtu.be" | "www.youtu.be" | "www.youtube-nocookie.com" | "youtube-nocookie.com")
}

pub fn is_caption_url(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && matches!(host(url).as_str(), "youtube.com" | "www.youtube.com")
        && url.path() == "/api/timedtext"
}

pub(crate) fn is_youtube_video(url: &Url) -> bool {
    is_youtube_host(url) && !is_caption_url(url)
}

pub fn is_youtube_playlist(url: &Url) -> bool {
    url.port().is_none() && matches!(host(url).as_str(), "youtube.com" | "www.youtube.com" | "m.youtube.com" | "music.youtube.com") && url.path() == "/playlist"
}

/// A web address that could be a page with a video on it, rather than a file.
pub fn is_page_candidate(url: &Url) -> bool {
    const FILES: [&str; 33] = [
        "mp4", "webm", "mkv", "mov", "avi", "flv", "m4v", "ts", "m2ts", "mp3", "m4a", "ogg", "wav", "flac", "aac", "opus", "vtt", "srt", "ass", "pdf", "zip", "7z", "rar", "jpg", "jpeg",
        "png", "gif", "webp", "exe", "msi", "docx", "xlsx", "pptx",
    ];
    let name = url.path().rsplit('/').next().unwrap_or_default();
    let extension = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    matches!(url.scheme(), "http" | "https") && !is_caption_url(url) && !is_manifest_url(url) && !extension.is_some_and(|e| FILES.contains(&e.as_str()))
}

/// A page yt-dlp is used for without being asked.
pub fn is_known_video_page(url: &Url) -> bool {
    if is_youtube_video(url) {
        return true;
    }
    if !is_page_candidate(url) {
        return false;
    }
    let (host, path) = (host(url), url.path().to_ascii_lowercase());
    let site = |domain: &str| host == domain || host.strip_suffix(domain).is_some_and(|rest| rest.ends_with('.'));
    if site("facebook.com") {
        return ["/reel/", "/share/v/", "/share/r/"].iter().any(|start| path.starts_with(start))
            || path.contains("/videos/")
            || path == "/watch"
            || path == "/watch/"
            || path.ends_with("/video.php");
    }
    if site("ok.ru") || site("odnoklassniki.ru") {
        let id = path.strip_prefix("/video/").or_else(|| path.strip_prefix("/videoembed/")).map(|id| id.strip_suffix('/').unwrap_or(id));
        return id.is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()));
    }
    if site("fb.watch") {
        return path.len() > 1;
    }
    path.len() > 1
        && ["vimeo.com", "instagram.com", "tiktok.com", "twitter.com", "x.com", "dailymotion.com", "dai.ly", "reddit.com", "redd.it", "twitch.tv", "pinterest.com", "pin.it", "bilibili.com", "b23.tv", "rumble.com", "streamable.com"]
            .into_iter()
            .any(site)
}

pub fn youtube_video_id(url: &Url) -> Result<String, String> {
    validate_url(url.as_str()).map_err(|e| e.message)?;
    if !is_youtube_host(url) || url.port().is_some() {
        return Err("Choose a YouTube video link.".into());
    }
    let parts: Vec<&str> = url.path().trim_matches('/').split('/').collect();
    let id = match parts.as_slice() {
        [id] if matches!(host(url).as_str(), "youtu.be" | "www.youtu.be") => Some(id.to_string()),
        ["shorts" | "embed" | "live", id] => Some(id.to_string()),
        _ if url.path() == "/watch" => {
            let ids: HashSet<String> = url.query_pairs().filter(|(key, value)| key == "v" && !value.is_empty()).map(|(_, value)| value.into_owned()).collect();
            ids.iter().next().filter(|_| ids.len() == 1).cloned()
        }
        _ => None,
    };
    id.filter(|id| id.len() == 11 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'))
        .ok_or_else(|| "Choose an individual YouTube video, Shorts or embed link. Playlists and channels are not supported.".into())
}

pub fn canonical_url(url: &Url) -> Result<Url, String> {
    validate_url(url.as_str()).map_err(|e| e.message)?;
    if !is_youtube_video(url) {
        return Ok(url.clone());
    }
    let id = youtube_video_id(url)?;
    Url::parse(&format!("https://www.youtube.com/watch?v={id}")).map_err(|e| e.to_string())
}

/// The name a page download has until its title is known.
pub fn placeholder_stem(url: &Url) -> String {
    if let Some(id) = is_youtube_video(url).then(|| youtube_video_id(url).ok()).flatten() {
        return format!("youtube-{id}");
    }
    let host = host(url);
    let prefix = if host.ends_with("facebook.com") || host == "fb.watch" { "facebook-" } else { "video-" };
    format!("{prefix}{}", &hex::encode(Sha256::digest(url.as_str().as_bytes()))[..12])
}

pub(crate) fn valid_format(id: &str) -> bool {
    id.len() <= 64 && id.starts_with(|c: char| c.is_ascii_alphanumeric()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

/// The platform's label wins over the pixel height: cropped uploads have odd heights.
fn quality_height(note: &str, height: i32) -> i32 {
    let labelled = note.match_indices(['p', 'P']).find_map(|(at, _)| {
        let start = note[..at].trim_end_matches(|c: char| c.is_ascii_digit()).len();
        TIERS.contains(&&note[start..at]).then(|| note[start..at].parse().ok()).flatten()
    });
    labelled.unwrap_or_else(|| super::display_tier(height))
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

fn whole(value: &Value, key: &str) -> i32 {
    value[key].as_i64().and_then(|n| i32::try_from(n).ok()).unwrap_or(0)
}

fn size(format: &Value, duration: Option<f64>) -> Option<i64> {
    ["filesize", "filesize_approx"]
        .into_iter()
        .find_map(|key| format[key].as_i64().filter(|size| *size > 0))
        .or_else(|| format["tbr"].as_f64().and_then(|kbps| estimate_bytes(duration, kbps * 1000.0)))
}

fn drm(format: &Value) -> bool {
    format["has_drm"] == true
}

fn picture(format: &Value) -> bool {
    matches!(text(format, "ext"), "mhtml" | "jpg" | "jpeg" | "png" | "webp")
}

/// `ParseInfo`: yt-dlp's description of one video as the choices to offer.
pub fn parse_info(json: &str, youtube: bool) -> Result<MediaInfo, String> {
    let root: Value = serde_json::from_str(json).ok().filter(Value::is_object).ok_or(NOT_ONE_VIDEO)?;
    let site = if youtube { "YouTube" } else { "Video page" };
    if drm(&root) {
        return Err(PROTECTED.into());
    }
    let duration = root["duration"].as_f64().filter(|d| d.is_finite() && *d > 0.0);
    if root["is_live"] == true || matches!(text(&root, "live_status"), "is_live" | "is_upcoming" | "post_live") {
        return Err(format!("{site} live/upcoming videos are not supported. Choose an available on-demand video."));
    }
    if matches!(text(&root, "availability"), "private" | "premium_only" | "subscriber_only" | "needs_auth") {
        return Err("This video requires an account or subscription. Syphon does not import video login sessions.".into());
    }
    let formats = root["formats"].as_array().ok_or_else(|| format!("{site} returned no downloadable formats. Choose an individual video link."))?;

    // The sound yt-dlp would add to a silent picture, for the size estimate.
    let mut sounds: Vec<&Value> = formats
        .iter()
        .filter(|f| !drm(f) && valid_format(text(f, "format_id")) && text(f, "vcodec") == "none" && !matches!(text(f, "acodec"), "" | "none"))
        .collect();
    sounds.sort_by_key(|f| std::cmp::Reverse((text(f, "ext") == "m4a", size(f, duration).unwrap_or(0))));
    let sound_size = sounds.first().and_then(|f| size(f, duration));

    let (mut choices, mut audio) = (Vec::<MediaChoice>::new(), false);
    for format in formats.iter().filter(|f| !drm(f)) {
        let id = text(format, "format_id");
        if !valid_format(id) {
            continue;
        }
        let acodec = text(format, "acodec");
        audio |= !acodec.is_empty() && acodec != "none";
        let (codec, height) = (text(format, "vcodec"), whole(format, "height"));
        if matches!(codec, "" | "none" | "images") || picture(format) || height <= 0 {
            continue;
        }
        let bitrate = format["tbr"].as_f64().filter(|r| *r > 0.0 && *r < 1_000_000.0).map(|r| (r * 1000.0) as i64);
        let mut estimated_bytes = size(format, duration);
        if matches!(acodec, "" | "none") {
            estimated_bytes = estimated_bytes.zip(sound_size).and_then(|(video, sound)| video.checked_add(sound));
        }
        let width = whole(format, "width");
        // A portrait video on another site is named by its narrow side.
        let shown = if !youtube && width > 0 && width < height { width } else { height };
        choices.push(MediaChoice {
            video_stream: 0,
            audio_stream: None,
            width,
            height,
            codec: codec.chars().take(40).collect(),
            bitrate,
            youtube_format: Some(id.to_string()),
            quality_height: Some(quality_height(text(format, "format_note"), shown)),
            estimated_bytes,
            resolve_at_download: false,
        });
    }
    let mut seen = HashSet::new();
    let available: Vec<String> = choices.iter().filter_map(|c| c.youtube_format.clone()).filter(|id| seen.insert(id.clone())).collect();

    // One choice for each quality and codec: the best bitrate, the first on a tie.
    let mut grouped: Vec<MediaChoice> = Vec::new();
    for choice in choices {
        match grouped.iter_mut().find(|held| held.quality_height == choice.quality_height && held.codec == choice.codec) {
            Some(held) if held.bitrate >= choice.bitrate => {}
            Some(held) => *held = choice,
            None => grouped.push(choice),
        }
    }
    grouped.sort_by(|a, b| b.quality_height.cmp(&a.quality_height).then(b.bitrate.cmp(&a.bitrate)));
    grouped.truncate(32);

    if grouped.is_empty() && !youtube {
        let eligible = formats.iter().find(|f| !drm(f) && !matches!(text(f, "vcodec"), "none" | "images") && !picture(f));
        if let Some(format) = eligible.filter(|f| f.is_object()) {
            let id = text(format, "format_id");
            grouped.push(MediaChoice {
                video_stream: 0,
                audio_stream: None,
                width: 0,
                height: 0,
                codec: "unknown".into(),
                bitrate: None,
                youtube_format: valid_format(id).then(|| id.to_string()),
                quality_height: None,
                estimated_bytes: None,
                resolve_at_download: false,
            });
        }
    }
    if grouped.is_empty() {
        return Err(if formats.iter().any(drm) {
            PROTECTED.into()
        } else {
            format!("No unprotected {}video formats were available.", if youtube { "YouTube " } else { "" })
        });
    }
    Ok(MediaInfo {
        qualities: grouped,
        has_audio: audio,
        duration,
        message: format!("{site} qualities detected. Choose a quality or extract audio."),
        title: Some(text(&root, "title").chars().take(512).collect()),
        captions: None,
        tags: Some(tags_from_json(&root)),
        available_video_formats: Some(available),
    })
}

/// `CommonArguments`, with the extractor limited to YouTube for a YouTube link.
pub(crate) fn common_arguments(url: &Url, node: &Path) -> Vec<String> {
    let mut args: Vec<String> = ["--ignore-config", "--no-config-locations", "--no-plugin-dirs", "--no-remote-components", "--no-js-runtimes", "--js-runtimes"].map(String::from).to_vec();
    args.push(format!("node:{}", node.to_string_lossy()));
    args.extend(["--no-cache-dir", "--no-playlist"].map(String::from));
    if is_youtube_video(url) {
        args.extend(["--use-extractors", "youtube"].map(String::from));
    }
    args.extend(["--socket-timeout", "10", "--retries", "3", "--extractor-retries", "3", "--fragment-retries", "3", "--no-warnings", "--color", "never"].map(String::from));
    args
}

fn context_arguments(context: Option<&RequestContext>, cookies: Option<&Path>) -> Vec<String> {
    let mut args = Vec::new();
    let Some(context) = context else { return args };
    if let Some(cookies) = cookies {
        args.extend(["--cookies".to_string(), cookies.to_string_lossy().into_owned()]);
    }
    if let Some(agent) = context.user_agent.as_deref().filter(|a| !a.trim().is_empty()) {
        args.extend(["--user-agent".to_string(), agent.to_string()]);
    }
    // Only the origin: the extractor may send this to a CDN, which must not see page tokens.
    if let Some(referrer) = context.referrer.as_deref().and_then(|r| Url::parse(r).ok()) {
        args.extend(["--referer".to_string(), format!("{}/", referrer.origin().ascii_serialization())]);
    }
    args
}

type Cached = (Instant, PathBuf, Url, MediaInfo);
static CACHE: Mutex<Vec<Cached>> = Mutex::new(Vec::new());

/// `InspectAsync` and `InspectWithContextAsync`. Without a sign-in an answer is kept for a minute.
pub async fn inspect_page(lookup: &Lookup, url: &Url, context: Option<&RequestContext>, cancel: &CancellationToken) -> Result<MediaInfo, MediaError> {
    let refused = |message: String| MediaError { tool: Tool::YtDlp, exit_code: None, category: "unclassified".into(), message };
    let url = canonical_url(url).map_err(refused)?;
    let ytdlp = lookup.find(Tool::YtDlp).map_err(refused)?;
    if context.is_none() {
        let cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((.., info)) = cache.iter().find(|(at, tool, page, _)| *tool == ytdlp && *page == url && at.elapsed() < Duration::from_secs(60)) {
            return Ok(info.clone());
        }
    }
    let node = lookup.find(Tool::Node).map_err(refused)?;
    let jar = context.map(CookieFile::new).transpose().map_err(|_| refused("The browser sign-in could not be prepared.".into()))?;
    let mut args = common_arguments(&url, &node);
    args.extend(context_arguments(context, jar.as_ref().map(CookieFile::path)));
    args.extend(["--skip-download", "--print", PRINTED, "--", url.as_str()].map(String::from));
    let json = run(&ytdlp, Tool::YtDlp, &args, None, cancel, Duration::from_secs(35)).await.map_err(|error| match error.category.as_str() {
        "timeout" => MediaError { message: "Video inspection timed out. Try again later or update the video extractor.".into(), ..error },
        _ => error,
    })?;
    let info = parse_info(json.trim(), is_youtube_video(&url)).map_err(refused)?;
    if context.is_none() {
        let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        cache.retain(|(at, tool, page, _)| at.elapsed() < Duration::from_secs(60) && (*tool != ytdlp || *page != url));
        if cache.len() >= 64 {
            cache.clear();
        }
        cache.push((Instant::now(), ytdlp, url, info.clone()));
    }
    Ok(info)
}

/// `inspect_page` with a sign-in, or without it when that is what the site refuses: an account can
/// stop a public video from being found. Also says whether the sign-in was used.
pub async fn inspect_signed(lookup: &Lookup, url: &Url, context: Option<&RequestContext>, cancel: &CancellationToken) -> Result<(MediaInfo, bool), MediaError> {
    match inspect_page(lookup, url, context, cancel).await {
        Err(error) if context.is_some() && error.may_be_the_sign_in() => match inspect_page(lookup, url, None, cancel).await {
            Ok(info) => Ok((info, false)),
            Err(_) => Err(error),
        },
        found => found.map(|info| (info, context.is_some())),
    }
}

/// The bundled FFmpeg has no AV1 decoder, and a clip has to be decoded to be cut exactly.
pub(crate) fn cannot_decode(codec: &str) -> bool {
    let codec = codec.to_ascii_lowercase();
    codec.starts_with("av01") || codec.starts_with("av1")
}

/// `format_selector` for a clip: only what can be decoded. `?` keeps formats of unknown codec.
fn clip_selector(selected: Option<&str>) -> Result<String, String> {
    const ANY: &str = "bestvideo[vcodec!^=av01]+bestaudio[ext=m4a]/bestvideo[vcodec!^=av01]+bestaudio/best[vcodec!^=?av01]";
    match selected {
        None => Ok(ANY.into()),
        Some(PLAYLIST_1080) => Ok(ANY.replace("[vcodec", "[height<=1080][vcodec")),
        Some(id) if valid_format(id) => Ok(format!("{id}[acodec=none][vcodec!^=?av01]+bestaudio[ext=m4a]/{id}[acodec=none][vcodec!^=?av01]+bestaudio/{id}[vcodec!^=?av01]")),
        Some(_) => Err("Invalid YouTube format.".into()),
    }
}

pub fn format_selector(selected: Option<&str>, output: &str) -> Result<String, String> {
    if output == "gif" {
        return Ok("bestvideo[vcodec!^=av01]/best[vcodec!^=?av01]".into());
    }
    if output != "mp4" {
        return Ok("bestaudio/best".into());
    }
    match selected {
        Some(PLAYLIST_1080) => Ok("bestvideo[height<=1080][ext=mp4]+bestaudio[ext=m4a]/best[height<=1080][ext=mp4]/bestvideo[height<=1080]+bestaudio/best[height<=1080]".into()),
        None => Ok("bestvideo[ext=mp4]+bestaudio[ext=m4a]/best[ext=mp4]/bestvideo+bestaudio/best".into()),
        Some(id) if valid_format(id) => Ok(format!("{id}[acodec=none]+bestaudio[ext=m4a]/{id}[acodec=none]+bestaudio/{id}")),
        Some(_) => Err("Invalid YouTube format.".into()),
    }
}

/// How a clip is encoded: quick, playable everywhere, and about as large as its part of the source.
/// At CRF 18 clips came out up to twice that size and looked no better; slower presets need more memory.
/// Six threads: one per core holds so many frames that a 1440p clip needs over a gigabyte.
pub(crate) const CLIP_ENCODING: [&str; 14] = ["-c:v", "libx264", "-threads", "6", "-preset", "veryfast", "-crf", "23", "-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "128k"];

/// What one page download asks yt-dlp for.
#[derive(Clone, Copy)]
pub struct PageDownload<'a> {
    /// The canonical page address.
    pub url: &'a Url,
    pub format: &'a str,
    pub quality: Option<&'a str>,
    pub part: &'a Path,
    pub node: &'a Path,
    pub ffmpeg: &'a Path,
    pub context: Option<&'a RequestContext>,
    pub cookies: Option<&'a Path>,
    /// Whether an MP3 takes the video's thumbnail as its cover.
    pub cover: bool,
    /// Optional inclusive duration bounds `(min, max)` added to `--match-filters`.
    pub duration_range: Option<(f64, f64)>,
    /// Optional `--sleep-interval` and `--max-sleep-interval` seconds.
    pub sleep_interval: Option<(u32, u32)>,
    /// Save only this part, cut exactly.
    pub clip: Option<Clip>,
}

/// Where yt-dlp leaves the finished file.
pub fn download_output(part: &Path, format: &str) -> PathBuf {
    let mut name = part.as_os_str().to_os_string();
    name.push(format!(".yt.{}", if format == "gif" { "mp4" } else { format }));
    PathBuf::from(name)
}

/// The arguments of `DownloadAsync`.
pub fn download_args(page: &PageDownload) -> Result<Vec<String>, String> {
    let format = page.format;
    let mut args = common_arguments(page.url, page.node);
    args.extend(context_arguments(page.context, page.cookies));
    let template = format!("{}.yt.", page.part.to_string_lossy()).replace('%', "%%") + "%(ext)s";
    let ffmpeg_folder = page.ffmpeg.parent().unwrap_or(page.ffmpeg).to_string_lossy().into_owned();
    let selector = if page.clip.is_some() { clip_selector(page.quality)? } else { format_selector(page.quality, format)? };
    let base_filter = "!is_live & live_status!=?is_live & live_status!=?is_upcoming & live_status!=?post_live";
    let match_filters = match page.duration_range {
        Some((min, max)) => format!("{base_filter} & duration>={min} & duration<={max}"),
        None => base_filter.to_string(),
    };
    args.extend(
        [
            "--no-overwrites", "--continue", "--part", "--concurrent-fragments", "4", "--no-keep-fragments", "--abort-on-unavailable-fragments", "--progress", "--newline",
            "--progress-template", "download:total_size=%(progress.downloaded_bytes)s\ntrack=%(info.vcodec)s|%(info.acodec)s",
            "--progress-template", "postprocess:phase=finishing",
            "--ffmpeg-location", &ffmpeg_folder, "--format", &selector, "--output", &template,
            "--match-filters", &match_filters,
        ]
        .map(String::from),
    );
    if let Some((min, max)) = page.sleep_interval {
        args.extend(["--sleep-interval".to_string(), min.to_string(), "--max-sleep-interval".to_string(), max.to_string()]);
    }
    if let Some(clip) = page.clip {
        // H.264 at the same size cuts fastest. FFmpeg fetches a section itself, so its own progress is asked for.
        args.extend(["--format-sort", "res,vcodec:h264", "--download-sections"].map(String::from));
        args.push(format!("*{}-{}", clip.start, clip.end));
        args.extend(["--force-keyframes-at-cuts", "--downloader-args"].map(String::from));
        args.push(format!("ffmpeg_o:{} -progress pipe:1 -nostats", CLIP_ENCODING.join(" ")));
    }
    if format == "gif" {
        // yt-dlp cannot make a GIF, so a video about as large as one is fetched to make it from.
        args.extend(["--format-sort", "res:480,vcodec:h264"].map(String::from));
    }
    if matches!(format, "mp4" | "gif") {
        args.extend(["--merge-output-format", "mp4", "--remux-video", "mp4"].map(String::from));
    } else {
        args.extend(["--extract-audio", "--audio-format", format].map(String::from));
        if matches!(format, "mp3" | "m4a" | "opus") {
            args.extend(["--audio-quality", "192K"].map(String::from));
        }
        if format == "opus" {
            args.extend(["--postprocessor-args", "ExtractAudio+ffmpeg_o:-c:a opus -strict experimental -ac 2"].map(String::from));
        }
        if format == "mp3" && page.cover {
            args.extend(["--embed-thumbnail", "--convert-thumbnails", "jpg"].map(String::from));
        }
    }
    args.extend(["--".to_string(), page.url.to_string()]);
    Ok(args)
}

/// Removes this task's yt-dlp scratch files, and nothing else.
pub fn cleanup_partials(part: &Path) -> std::io::Result<()> {
    let (Some(folder), Some(name)) = (part.parent(), part.file_name()) else { return Ok(()) };
    let prefix = format!("{}.yt.", name.to_string_lossy()).to_lowercase();
    let entries = match std::fs::read_dir(folder) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        entries => entries?,
    };
    for entry in entries {
        let entry = entry?;
        if entry.file_type()?.is_file() && entry.file_name().to_string_lossy().to_lowercase().starts_with(&prefix) {
            std::fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}
