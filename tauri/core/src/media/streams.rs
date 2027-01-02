//! Direct media and HLS/DASH streams: `ManifestMetadata.cs` and the non-page half of `MediaTools.cs`.

use super::{run, tags_from_json, Lookup, MediaCaption, MediaChoice, MediaError, MediaInfo, Tool};
use super::pages::CLIP_ENCODING;
use crate::Clip;
use quick_xml::events::Event;
use quick_xml::XmlVersion;
use reqwest::redirect::Policy;
use reqwest::{header, Client, Response, Url};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::time::Duration;
use syphon_engine::validate_url;
use tokio_util::sync::CancellationToken;

const MANIFEST_LIMIT: usize = 2 * 1024 * 1024;
const TOO_LARGE: &str = "Stream manifest is too large.";
const INVALID: &str = "Invalid stream manifest.";
const UNREADABLE: &str = "This media source could not be inspected.";
const TIERS: [i32; 9] = [144, 240, 360, 480, 720, 1080, 1440, 2160, 4320];

pub fn display_tier(height: i32) -> i32 {
    TIERS.into_iter().min_by_key(|tier| (i64::from(*tier) - i64::from(height)).abs()).unwrap_or(144)
}

pub fn estimate_bytes(duration: Option<f64>, bitrate: f64) -> Option<i64> {
    let bytes = duration? * bitrate / 8.0;
    (bytes.is_finite() && bytes > 0.0 && bytes < i64::MAX as f64).then(|| bytes.ceil() as i64)
}

pub fn estimate_audio_bytes(format: &str, duration: Option<f64>, uses_extractor: bool) -> Option<i64> {
    let bitrate = match format {
        "mp3" | "m4a" | "opus" => 192_000,
        "wav" if !uses_extractor => 48_000 * 2 * 16,
        _ => return None,
    };
    estimate_bytes(duration, f64::from(bitrate))
}

pub fn is_manifest_url(url: &Url) -> bool {
    let path = url.path().to_ascii_lowercase();
    path.ends_with(".m3u8") || path.ends_with(".mpd")
}

pub fn is_caption_format(format: &str) -> bool {
    matches!(format, "srt" | "vtt" | "ass")
}

fn lines(text: &str) -> Vec<&str> {
    text.split('\n').map(str::trim).collect()
}

fn is_hls(text: &str) -> bool {
    text.trim_start().starts_with("#EXTM3U")
}

fn protected_key(line: &str) -> bool {
    (line.starts_with("#EXT-X-KEY:") || line.starts_with("#EXT-X-SESSION-KEY:")) && !line.contains("METHOD=NONE")
}

/// What follows each `NAME=` attribute of an HLS line, in the order they appear.
fn attributes<'a>(line: &'a str, name: &str) -> Vec<&'a str> {
    let wanted = format!("{name}=");
    line.match_indices(&wanted)
        .filter(|(at, _)| matches!(line[..*at].chars().last(), Some(':' | ',')))
        .map(|(at, found)| &line[at + found.len()..])
        .collect()
}

fn quoted<'a>(line: &'a str, name: &str, most: usize) -> Option<&'a str> {
    attributes(line, name)
        .into_iter()
        .find_map(|rest| rest.strip_prefix('"')?.split_once('"').map(|(value, _)| value).filter(|value| value.chars().count() <= most))
}

fn digits(text: &str, most: usize) -> Option<i64> {
    ((1..=most).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit())).then(|| text.parse().ok()).flatten()
}

/// One element of a flat XML document: no recursion, no DTD, no outside resources.
struct Element {
    name: String,
    attributes: Vec<(String, String)>,
    parent: Option<usize>,
}

impl Element {
    fn get(&self, key: &str) -> Option<&str> {
        self.attributes.iter().find(|(name, _)| name == key).map(|(_, value)| value.as_str())
    }
}

fn elements(text: &str) -> Option<Vec<Element>> {
    let mut reader = quick_xml::Reader::from_str(text);
    let (mut all, mut open) = (Vec::<Element>::new(), Vec::<usize>::new());
    loop {
        let (start, empty) = match reader.read_event().ok()? {
            Event::Start(start) => (start, false),
            Event::Empty(start) => (start, true),
            Event::End(_) => {
                open.pop()?;
                continue;
            }
            Event::DocType(_) => return None,
            Event::Eof => return (open.is_empty() && !all.is_empty()).then_some(all),
            _ => continue,
        };
        // A second root is not a document.
        if open.is_empty() && !all.is_empty() {
            return None;
        }
        let attributes = start
            .attributes()
            .map(|a| a.ok().and_then(|a| Some((a.key.as_ref().to_string(), a.normalized_value(XmlVersion::Implicit1_0).ok()?.into_owned()))))
            .collect::<Option<Vec<_>>>()?;
        all.push(Element { name: start.local_name().as_ref().to_string(), attributes, parent: open.last().copied() });
        if !empty {
            open.push(all.len() - 1);
        }
    }
}

/// An `xs:duration` such as `PT1H2M3.5S`, in seconds.
fn xml_duration(value: &str) -> Option<f64> {
    let rest = value.strip_prefix('P')?;
    let (date, time) = match rest.split_once('T') {
        Some((date, time)) if !time.is_empty() => (date, time),
        Some(_) => return None,
        None => (rest, ""),
    };
    let (mut total, mut parts) = (0.0, 0);
    for (mut text, units) in [(date, [('Y', 31_536_000.0), ('M', 2_592_000.0), ('D', 86_400.0)]), (time, [('H', 3600.0), ('M', 60.0), ('S', 1.0)])] {
        for (unit, seconds) in units {
            let Some((number, after)) = text.split_once(unit) else { continue };
            if !number.bytes().all(|b| b.is_ascii_digit() || (b == b'.' && unit == 'S')) {
                return None;
            }
            total += number.parse::<f64>().ok()? * seconds;
            parts += 1;
            text = after;
        }
        if !text.is_empty() {
            return None;
        }
    }
    (parts > 0).then_some(total)
}

/// `ParseManifestMetadata`: what the player advertises, without fetching anything else.
pub fn parse_manifest_metadata(text: &str) -> Result<Option<MediaInfo>, String> {
    const STREAMING: &str = "Streaming subtitle track — separate saving is not available yet";
    let choice = |width, height, codec: String, bitrate| MediaChoice {
        video_stream: 0,
        audio_stream: None,
        width,
        height,
        codec,
        bitrate,
        youtube_format: None,
        quality_height: Some(display_tier(height)),
        estimated_bytes: None,
        resolve_at_download: true,
    };
    let caption = |label: &str, note: &str| MediaCaption { label: label.chars().take(80).collect(), note: note.into() };
    let (mut choices, mut captions, mut duration, mut audio) = (Vec::new(), Vec::new(), None, false);
    if is_hls(text) {
        let lines = lines(text);
        if lines.iter().any(|l| protected_key(l)) {
            return Err("Encrypted or protected HLS is not supported.".into());
        }
        let subtitles = lines.iter().filter(|l| l.starts_with("#EXT-X-MEDIA:") && (l.contains("TYPE=SUBTITLES") || l.contains("TYPE=CLOSED-CAPTIONS")));
        for line in subtitles.take(32) {
            let label = quoted(line, "NAME", 120).filter(|v| !v.is_empty()).or_else(|| quoted(line, "LANGUAGE", 120).filter(|v| !v.is_empty())).unwrap_or("Closed captions");
            let note = if line.contains("TYPE=CLOSED-CAPTIONS") { "Embedded closed captions — separate saving is not available yet" } else { STREAMING };
            captions.push(caption(label, note));
        }
        for line in lines.iter().filter(|l| l.starts_with("#EXT-X-STREAM-INF:")).take(128) {
            let size = attributes(line, "RESOLUTION").into_iter().find_map(|rest| {
                let (width, height) = rest.split(',').next()?.split_once('x')?;
                Some((digits(width, 5)?, digits(height, 5)?))
            });
            let Some((width, height)) = size.filter(|(_, height)| *height > 0) else { continue };
            // Whichever of the two bandwidths comes first on the line.
            let rate = line.match_indices("BANDWIDTH=").find_map(|(at, found)| {
                let before = &line[..at];
                let before = before.strip_suffix("AVERAGE-").unwrap_or(before);
                if !before.ends_with([':', ',']) {
                    return None;
                }
                digits(line[at + found.len()..].split(',').next()?, 12)
            });
            choices.push(choice(width as i32, height as i32, String::new(), rate));
        }
        audio = lines.iter().any(|l| {
            let lower = l.to_ascii_lowercase();
            (l.starts_with("#EXT-X-MEDIA:") && l.contains("TYPE=AUDIO")) || (l.starts_with("#EXT-X-STREAM-INF:") && ["mp4a", "opus", "ac-3"].iter().any(|c| lower.contains(c)))
        });
    } else {
        let document = elements(text).ok_or(UNREADABLE)?;
        let root = &document[0];
        if root.name != "MPD" {
            return Ok(None);
        }
        if document.iter().any(|e| e.name == "ContentProtection") {
            return Err("DRM/protected DASH is not supported.".into());
        }
        if root.get("type") == Some("dynamic") {
            return Err("Live DASH recording is not supported.".into());
        }
        duration = root.get("mediaPresentationDuration").and_then(xml_duration);
        for representation in document.iter().filter(|e| e.name == "Representation").take(256) {
            let get = |key: &str| representation.get(key).or_else(|| representation.parent.and_then(|p| document[p].get(key)));
            let (content, mime, codecs) = (get("contentType"), get("mimeType").unwrap_or_default(), get("codecs"));
            if content == Some("text") || mime.starts_with("text/") || codecs.is_some_and(|c| c.contains("stpp") || c.contains("wvtt")) {
                captions.push(caption(get("lang").unwrap_or("Closed captions"), STREAMING));
            } else if content == Some("audio") || mime.starts_with("audio/") {
                audio = true;
            } else if let Some(height) = get("height").and_then(|v| v.parse::<i32>().ok()).filter(|h| (1..=32768).contains(h)) {
                let width = get("width").and_then(|v| v.parse().ok()).unwrap_or(0);
                let rate = get("bandwidth").filter(|v| v.bytes().all(|b| b.is_ascii_digit())).and_then(|v| v.parse::<i64>().ok()).filter(|r| *r > 0);
                choices.push(choice(width, height, codecs.unwrap_or_default().chars().take(40).collect(), rate));
            }
        }
    }
    if choices.is_empty() {
        return Ok(None);
    }
    // The best bitrate of each tier, the first one on a tie.
    let mut tiers: BTreeMap<Option<i32>, MediaChoice> = BTreeMap::new();
    for choice in choices {
        match tiers.get(&choice.quality_height) {
            Some(held) if held.bitrate >= choice.bitrate => {}
            _ => {
                tiers.insert(choice.quality_height, choice);
            }
        }
    }
    let mut seen = HashSet::new();
    captions.retain(|c| seen.insert((c.label.clone(), c.note.clone())));
    captions.truncate(16);
    Ok(Some(MediaInfo {
        qualities: tiers.into_values().rev().take(16).collect(),
        has_audio: audio,
        duration,
        message: "Qualities advertised by the player. Availability is checked when downloading.".into(),
        captions: Some(captions),
        ..MediaInfo::default()
    }))
}

fn client(redirects: usize) -> Result<Client, reqwest::Error> {
    // As .NET does, never follow a secure address to an insecure one.
    let policy = Policy::custom(move |attempt| {
        let downgrade = attempt.url().scheme() != "https" && attempt.previous().last().is_some_and(|from| from.scheme() == "https");
        if attempt.previous().len() > redirects || downgrade {
            attempt.stop()
        } else {
            attempt.follow()
        }
    });
    Client::builder().redirect(policy).build()
}

/// The whole body, or `None` once it passes the manifest limit.
async fn body(mut response: Response) -> Result<Option<String>, reqwest::Error> {
    let mut all = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if all.len() + chunk.len() > MANIFEST_LIMIT {
            return Ok(None);
        }
        all.extend_from_slice(&chunk);
    }
    Ok(Some(String::from_utf8_lossy(&all).into_owned()))
}

fn refused(message: impl Into<String>) -> MediaError {
    MediaError { tool: Tool::Ffprobe, exit_code: None, category: "unclassified".into(), message: message.into() }
}

fn unreachable_server(_: reqwest::Error) -> MediaError {
    MediaError { category: "network".into(), ..refused("The media connection failed or timed out. Check your connection, then resume to try again.") }
}

struct Walk {
    client: Client,
    visited: HashSet<String>,
    durations: Vec<f64>,
}

impl Walk {
    fn visit(&mut self, url: Url, depth: usize) -> Pin<Box<dyn Future<Output = Result<(), MediaError>> + Send + '_>> {
        Box::pin(async move {
            validate_url(url.as_str()).map_err(|e| refused(e.message))?;
            if !self.visited.insert(url.to_string()) {
                return Ok(());
            }
            if depth > 4 || self.visited.len() > 64 {
                return Err(refused("This stream has too many nested playlists."));
            }
            let response = self.client.get(url).send().await.map_err(unreachable_server)?;
            if !response.status().is_success() {
                let code = response.status().as_u16();
                let category = if code >= 500 { "server".into() } else { format!("http-{code}") };
                return Err(MediaError { category, ..refused(format!("The media server returned HTTP {code}. Get a fresh link or try again later.")) });
            }
            let at = response.url().clone();
            validate_url(at.as_str()).map_err(|e| refused(e.message))?;
            let mime = response.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or_default().to_ascii_lowercase();
            if !is_manifest_url(&at) && !mime.contains("mpegurl") && !mime.contains("dash+xml") {
                return Ok(());
            }
            let text = body(response).await.map_err(unreachable_server)?.ok_or_else(|| refused(TOO_LARGE))?;
            if !is_hls(&text) {
                let document = elements(&text).ok_or_else(|| refused(INVALID))?;
                let root = &document[0];
                if root.name != "MPD" {
                    return Err(refused(INVALID));
                }
                if document.iter().any(|e| e.name == "ContentProtection") {
                    return Err(refused("DRM/protected DASH is not supported. No keys or licenses are extracted."));
                }
                if root.get("type") == Some("dynamic") {
                    return Err(refused("Live DASH recording is not supported. Choose an on-demand stream."));
                }
                if let Some(value) = root.get("mediaPresentationDuration") {
                    self.durations.push(xml_duration(value).unwrap_or(f64::NAN));
                }
                return Ok(());
            }
            let lines = lines(&text);
            if lines.iter().any(|l| protected_key(l)) {
                return Err(refused("Encrypted or protected HLS is not supported. No keys or licenses are extracted."));
            }
            if !lines.iter().any(|l| l.starts_with("#EXT-X-STREAM-INF:")) {
                if !lines.contains(&"#EXT-X-ENDLIST") {
                    return Err(refused("Live HLS recording is not supported. Choose an on-demand stream."));
                }
                let seconds: Vec<Option<f64>> = lines
                    .iter()
                    .filter_map(|l| l.strip_prefix("#EXTINF:"))
                    .map(|v| v.split(',').next().and_then(|v| v.trim().parse::<f64>().ok()).filter(|s| s.is_finite() && *s > 0.0))
                    .collect();
                let total = seconds.iter().copied().sum::<Option<f64>>().filter(|_| !seconds.is_empty());
                self.durations.push(total.unwrap_or(f64::NAN));
            }
            for (i, line) in lines.iter().enumerate() {
                let child = if line.starts_with("#EXT-X-STREAM-INF:") {
                    lines[i + 1..].iter().find(|l| !l.is_empty() && !l.starts_with('#')).copied()
                } else if line.starts_with("#EXT-X-MEDIA:") {
                    quoted(line, "URI", usize::MAX).filter(|v| !v.is_empty())
                } else {
                    None
                };
                if let Some(child) = child {
                    let next = at.join(child).map_err(|_| refused(INVALID))?;
                    self.visit(next, depth + 1).await?;
                }
            }
            Ok(())
        })
    }
}

/// `InspectDurationAsync`: reads every playlist, refusing protected and live streams, and returns
/// the length they agree on. No segment is fetched.
pub async fn manifest_duration(url: &Url, cancel: &CancellationToken) -> Result<Option<f64>, MediaError> {
    let mut walk = Walk { client: client(10).map_err(unreachable_server)?, visited: HashSet::new(), durations: Vec::new() };
    let walking = tokio::time::timeout(Duration::from_secs(12), walk.visit(url.clone(), 0));
    let walked = tokio::select! {
        walked = walking => walked,
        _ = cancel.cancelled() => return Err(MediaError { category: "cancelled".into(), ..refused("Download cancelled.") }),
    };
    walked.map_err(|_| MediaError {
        category: "network".into(),
        ..refused("The media server did not finish sending its stream manifest in time. Try again or get a fresh link.")
    })??;
    let first = walk.durations.first().copied();
    let agree = walk.durations.iter().all(|d| d.is_finite() && *d > 0.0 && first.is_some_and(|f| (d - f).abs() <= 1.0));
    Ok(first.filter(|_| agree))
}

/// `InputOptions`: what FFmpeg and FFprobe may reach and read.
fn input_options(url: &Url, captions_only: bool) -> Vec<String> {
    let secure = url.scheme() == "https";
    let mut options = vec![
        "-v", "error", "-protocol_whitelist", if secure { "http,https,tcp,tls" } else { "http,tcp" },
        "-format_whitelist", if captions_only { "srt,webvtt,ass" } else { "mov,matroska,webm,hls,dash,mpegts,mp3,aac,ogg,wav,flac" },
        "-rw_timeout", "10000000",
    ];
    if secure {
        options.extend(["-tls_verify", "1"]);
    }
    options.into_iter().map(String::from).collect()
}

/// The longest video made into a GIF: 15 seconds, and a little for lengths that are not exact.
pub const GIF_LIMIT: f64 = 15.5;
/// Never enlarged or sped up, with one palette for the whole GIF. Grain and extra colours make GIFs
/// much larger, so grain is cleaned from the colours. That filter would drop see-through parts, so
/// they go around it.
const GIF_FILTER: &str = "fps='min(12,source_fps)',scale='min(480,iw)':-1:flags=lanczos,format=yuva444p,split[c][k];[k]alphaextract[m];[c]hqdn3d=3:2:8:8[n];[n][m]alphamerge,split[a][b];[a]palettegen=stats_mode=diff:max_colors=128[p];[b][p]paletteuse=dither=bayer:bayer_scale=5:diff_mode=rectangle";

/// The kinds of file a GIF is made from.
const PICTURES: &str = "gif,webp_anim,webp_pipe,png_pipe,apng,jpeg_pipe,image2,bmp_pipe,mov,matroska,webm,mpegts";

/// What one media task asks FFmpeg for.
#[derive(Debug, Clone)]
pub struct Conversion {
    pub format: String,
    pub video_stream: Option<i32>,
    pub audio_stream: Option<i32>,
    /// Save only this part, cut exactly. Only for MP4.
    pub clip: Option<Clip>,
}

/// The arguments of `ConvertAsync`.
pub fn convert_args(choice: &Conversion, url: &Url, part: &Path) -> Result<Vec<String>, String> {
    let owned = |list: &[&str]| list.iter().map(|a| a.to_string()).collect::<Vec<_>>();
    let format = choice.format.as_str();
    let mut args = owned(&["-nostdin", "-hide_banner", "-n", "-stats_period", "0.5", "-progress", "pipe:1"]);
    args.extend(input_options(url, is_caption_format(format)));
    let clip = choice.clip.filter(|_| format == "mp4");
    if let Some(clip) = clip {
        args.extend(["-ss".into(), clip.start.to_string(), "-t".into(), format!("{:.3}", clip.length())]);
    }
    args.extend(["-i".into(), url.to_string()]);
    if is_caption_format(format) {
        let codec = if format == "vtt" { "webvtt" } else { format };
        args.extend(owned(&["-map", "0:s:0", "-vn", "-an", "-dn", "-c:s", codec, "-f", codec]));
    } else if format == "gif" {
        args.extend(["-map".into(), choice.video_stream.map_or("0:v:0".into(), |v| format!("0:{v}"))]);
        args.extend(owned(&["-an", "-sn", "-dn", "-vf", GIF_FILTER, "-loop", "0", "-f", "gif"]));
    } else if format != "mp4" {
        let codec: &[&str] = match format {
            "mp3" => &["-c:a", "libmp3lame", "-b:a", "192k", "-f", "mp3"],
            "m4a" => &["-c:a", "aac", "-b:a", "192k", "-f", "ipod"],
            "opus" => &["-c:a", "opus", "-strict", "experimental", "-ac", "2", "-b:a", "192k", "-f", "opus"],
            "wav" => &["-c:a", "pcm_s16le", "-ar", "48000", "-ac", "2", "-f", "wav"],
            "flac" => &["-c:a", "flac", "-f", "flac"],
            _ => return Err("Unsupported audio format.".into()),
        };
        args.extend(["-map".into(), choice.audio_stream.map_or("0:a:0".into(), |a| format!("0:{a}"))]);
        args.extend(owned(&["-vn", "-sn", "-dn"]));
        args.extend(owned(codec));
    } else {
        args.extend(["-map".into(), choice.video_stream.map_or("0:v:0?".into(), |v| format!("0:{v}"))]);
        args.extend(["-map".into(), choice.audio_stream.map_or("0:a:0?".into(), |a| format!("0:{a}"))]);
        args.extend(owned(&["-sn", "-dn"]));
        args.extend(owned(if clip.is_some() { &CLIP_ENCODING } else { &["-c", "copy"] }));
        args.extend(owned(&["-movflags", "+faststart", "-f", "mp4"]));
    }
    args.push(part.to_string_lossy().into_owned());
    Ok(args)
}

/// The arguments that turn a file on disk into a GIF.
pub fn gif_file_args(source: &Path, part: &Path) -> Vec<String> {
    let mut args: Vec<String> = ["-nostdin", "-hide_banner", "-v", "error", "-n", "-protocol_whitelist", "file", "-format_whitelist", PICTURES, "-i"].map(String::from).into();
    args.push(source.to_string_lossy().into_owned());
    args.extend(["-map", "0:v:0", "-an", "-sn", "-dn", "-vf", GIF_FILTER, "-loop", "0", "-f", "gif"].map(String::from));
    args.push(part.to_string_lossy().into_owned());
    args
}

/// What decides whether a file can become a GIF.
#[derive(Debug, Clone, PartialEq)]
pub struct MovingPicture {
    /// How many frames were found in the first twenty seconds.
    pub frames: usize,
    pub seconds: f64,
    pub codec: String,
}

/// Looks at a picture or video on disk by what it holds, not by its name.
pub async fn probe_file(lookup: &Lookup, file: &Path, cancel: &CancellationToken) -> Result<MovingPicture, MediaError> {
    let mut args: Vec<String> = ["-v", "error", "-protocol_whitelist", "file", "-format_whitelist", PICTURES, "-select_streams", "v:0", "-read_intervals", "%+20",
        "-show_entries", "format=format_name,duration:stream=codec_name:packet=duration_time", "-of", "json"].map(String::from).into();
    args.push(file.to_string_lossy().into_owned());
    let json = run(&lookup.find(Tool::Ffprobe).map_err(refused)?, Tool::Ffprobe, &args, None, cancel, Duration::from_secs(30)).await?;
    let found: Value = serde_json::from_str(&json).map_err(|_| refused("This media source could not be inspected."))?;
    let seconds = |value: &Value| value.as_str().and_then(|s| s.parse::<f64>().ok()).filter(|s| s.is_finite()).unwrap_or(0.0);
    let packets = found["packets"].as_array().map(Vec::as_slice).unwrap_or_default();
    // An animated WebP does not say how long it is.
    let played: f64 = packets.iter().map(|p| seconds(&p["duration_time"])).sum();
    // A photo can hold a second picture, such as its preview, which counts as a frame.
    let photo = found["format"]["format_name"].as_str().is_some_and(|name| name.ends_with("_pipe") || name == "image2");
    Ok(MovingPicture { frames: if photo { packets.len().min(1) } else { packets.len() }, seconds: played.max(seconds(&found["format"]["duration"])), codec: found["streams"][0]["codec_name"].as_str().unwrap_or_default().into() })
}

/// The quick answer from the manifest itself; `Ok(None)` when FFprobe has to look.
async fn advertised(url: &Url) -> Result<Option<MediaInfo>, String> {
    let fetched = tokio::time::timeout(Duration::from_secs(4), async {
        let response = client(5)?.get(url.clone()).send().await?.error_for_status()?;
        body(response).await
    });
    match fetched.await {
        Ok(Ok(Some(text))) => parse_manifest_metadata(&text),
        Ok(Ok(None)) => Err(TOO_LARGE.into()),
        _ => Ok(None),
    }
}

fn number(stream: &Value, field: &str) -> Option<i64> {
    stream.get(field)?.as_str()?.parse().ok()
}

/// FFprobe's JSON as the choices to offer.
fn probed(json: &str, manifest: Option<f64>) -> Result<MediaInfo, String> {
    let root: Value = serde_json::from_str(json).map_err(|_| UNREADABLE)?;
    let streams = root["streams"].as_array().ok_or(UNREADABLE)?;
    let index = |s: &Value| s["index"].as_i64().filter(|i| (0..=255).contains(i)).map(|i| i as i32);
    let kind = |s: &Value, wanted: &str| s["codec_type"] == wanted;
    let first_audio: Option<i32> = streams.iter().filter(|s| kind(s, "audio")).find_map(index);
    let duration = root["format"]["duration"].as_str().and_then(|d| d.parse::<f64>().ok()).filter(|d| d.is_finite()).or(manifest);
    let mut choices = Vec::new();
    for stream in streams.iter().filter(|s| kind(s, "video")).take(32) {
        let Some(video) = index(stream) else { continue };
        // A program pairs a picture with its own sound.
        let program = root["programs"].as_array().into_iter().flatten().filter_map(|p| p["streams"].as_array()).find(|members| members.iter().any(|s| index(s) == Some(video)));
        let audio = match program {
            Some(members) => members.iter().filter(|s| kind(s, "audio")).find_map(index),
            None => first_audio,
        };
        let size = |field: &str| stream[field].as_i64().and_then(|v| i32::try_from(v).ok()).unwrap_or(0);
        let bitrate = number(stream, "bit_rate");
        let audio_rate = streams.iter().find(|s| audio.is_some() && index(s) == audio).and_then(|s| number(s, "bit_rate")).filter(|r| *r > 0);
        let estimated_bytes = bitrate
            .filter(|rate| *rate > 0 && (audio.is_none() || audio_rate.is_some()))
            .and_then(|rate| estimate_bytes(duration, rate as f64 + audio_rate.unwrap_or(0) as f64));
        choices.push(MediaChoice {
            video_stream: video,
            audio_stream: audio,
            width: size("width"),
            height: size("height"),
            codec: stream["codec_name"].as_str().unwrap_or("unknown").to_string(),
            bitrate,
            youtube_format: None,
            quality_height: None,
            estimated_bytes,
            resolve_at_download: false,
        });
    }
    if choices.is_empty() && first_audio.is_none() {
        return Err("No playable audio or video streams were found.".into());
    }
    choices.sort_by(|a, b| b.height.cmp(&a.height).then(b.bitrate.cmp(&a.bitrate)));
    let captions = streams
        .iter()
        .filter(|s| kind(s, "subtitle"))
        .take(32)
        .map(|s| MediaCaption { label: s["tags"]["language"].as_str().unwrap_or("Closed captions").to_string(), note: "Embedded subtitle track — separate saving is not available yet".into() })
        .collect();
    Ok(MediaInfo {
        qualities: choices,
        has_audio: first_audio.is_some(),
        duration,
        message: "Detected streams. Login sessions and protected playback are not transferred.".into(),
        captions: Some(captions),
        tags: root["format"].get("tags").map(tags_from_json),
        ..MediaInfo::default()
    })
}

/// The manifest checks and then FFprobe, within 12 seconds. The failure keeps its category.
pub async fn probe_stream(lookup: &Lookup, url: &Url, bounded: bool, cancel: &CancellationToken) -> Result<MediaInfo, MediaError> {
    let inspect = async {
        let manifest = manifest_duration(url, cancel).await?;
        let mut args = input_options(url, false);
        if bounded {
            args.extend(["-probesize", "262144", "-analyzeduration", "1000000"].map(String::from));
        }
        args.extend(["-i", url.as_str(), "-show_streams", "-show_programs", "-show_format", "-of", "json"].map(String::from));
        let probe = lookup.find(Tool::Ffprobe).map_err(refused)?;
        let json = run(&probe, Tool::Ffprobe, &args, None, cancel, Duration::from_secs(12)).await?;
        probed(&json, manifest).map_err(refused)
    };
    tokio::time::timeout(Duration::from_secs(12), inspect).await.unwrap_or_else(|_| Err(refused("Media inspection timed out. Try a fresh direct media link.")))
}

/// `MediaTools.InspectAsync` for a media file or stream (video pages have their own).
pub async fn inspect_stream(lookup: &Lookup, url: &Url, bounded: bool, fast: bool) -> Result<MediaInfo, String> {
    validate_url(url.as_str()).map_err(|e| e.message)?;
    if fast && is_manifest_url(url) {
        if let Some(info) = advertised(url).await? {
            return Ok(info);
        }
    }
    probe_stream(lookup, url, bounded, &CancellationToken::new()).await.map_err(|e| e.message)
}

/// `EstimateFromPlayback`: the final size of a conversion, from what it has written for the part
/// of the video it has got through.
pub fn estimate_from_playback(duration: Option<f64>, bytes: u64, processed_seconds: f64) -> Option<u64> {
    let duration = duration.filter(|d| d.is_finite() && *d > 0.0)?;
    if bytes < 256 * 1024 || !processed_seconds.is_finite() || processed_seconds < 10.0 || processed_seconds >= duration {
        return None;
    }
    let estimate = bytes as f64 * (duration / processed_seconds);
    (estimate.is_finite() && estimate > bytes as f64 && estimate < i64::MAX as f64).then(|| estimate.ceil() as u64)
}
