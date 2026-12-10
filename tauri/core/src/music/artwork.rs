//! The cover and tags of a finished Spotify track: `EmbedArtworkAsync` in `MusicMatching.cs`.

use super::{Spotify, SpotifyTrack};
use crate::media::{clean_tag, run, Lookup, Tool};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

const LIMIT: Duration = Duration::from_secs(30);
const LATE: &str = "Adding Spotify artwork timed out. Resume to try again.";
const NO_ARTWORK: &str = "Spotify artwork could not be downloaded. Resume to try again.";

fn beside(part: &Path, suffix: &str) -> PathBuf {
    let mut name = part.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

/// Rewrites `part` with the track's tags and, for MP3, M4A and FLAC, its cover.
pub async fn embed(lookup: &Lookup, spotify: &Spotify, part: &Path, format: &str, track: &SpotifyTrack, cancel: &CancellationToken) -> Result<(), String> {
    let cover = beside(part, ".spotify.jpg");
    let tagged = beside(part, &format!(".spotify.{format}"));
    let stop = cancel.child_token();
    let work = write(lookup, spotify, part, format, track, &cover, &tagged, &stop);
    tokio::pin!(work);
    let done = tokio::select! {
        done = &mut work => done,
        _ = tokio::time::sleep(LIMIT) => {
            stop.cancel();
            let _ = work.await;
            Err(LATE.into())
        }
    };
    for scratch in [&cover, &tagged] {
        let _ = std::fs::remove_file(scratch);
    }
    done
}

#[allow(clippy::too_many_arguments)]
async fn write(lookup: &Lookup, spotify: &Spotify, part: &Path, format: &str, track: &SpotifyTrack, cover: &Path, tagged: &Path, cancel: &CancellationToken) -> Result<(), String> {
    // This task owns the scratch names, including leftovers after a crash.
    let _ = std::fs::remove_file(tagged);
    let name = |path: &Path| path.to_string_lossy().into_owned();
    let mut args: Vec<String> = ["-nostdin", "-v", "error", "-n", "-i"].map(String::from).to_vec();
    args.push(name(part));
    let pictured = matches!(format, "mp3" | "m4a" | "flac");
    if pictured {
        let picture = spotify.read_artwork(&track.artwork, cancel).await.map_err(|_| NO_ARTWORK)?;
        std::fs::write(cover, picture).map_err(|e| e.to_string())?;
        args.extend(["-f", "image2", "-pattern_type", "none", "-i"].map(String::from));
        args.push(name(cover));
    }
    args.extend(["-map", "0:a:0"].map(String::from));
    if pictured {
        args.extend(["-map", "1:v:0"].map(String::from));
    }
    args.extend(["-map_metadata", "-1", "-c", "copy"].map(String::from));
    if pictured {
        args.extend(["-disposition:v:0", "attached_pic", "-metadata:s:v:0", "comment=Cover (front)"].map(String::from));
    }
    if format == "mp3" {
        args.extend(["-id3v2_version", "3"].map(String::from));
    }
    let duration = track.duration_ms.to_string();
    let explicit = track.explicit.map(|e| if e { "1" } else { "0" });
    for (key, value) in [
        ("title", Some(track.title.as_str())),
        ("artist", Some(&track.artist)),
        ("album", track.album.as_deref()),
        ("album_artist", track.album_artist.as_deref()),
        ("date", track.release_date.as_deref()),
        ("spotify_release_date", track.release_date.as_deref()),
        ("track", track.track_number.as_deref()),
        ("disc", track.disc_number.as_deref()),
        ("spotify_url", track.spotify_url.as_deref()),
        ("spotify_duration_ms", Some(&duration)),
        ("explicit", explicit),
    ] {
        let text = clean_tag(value.unwrap_or_default());
        if !text.is_empty() {
            args.extend(["-metadata".to_string(), format!("{key}={text}")]);
        }
    }
    args.push(name(tagged));
    let program = lookup.find(Tool::Ffmpeg)?;
    run(&program, Tool::Ffmpeg, &args, None, cancel, LIMIT).await.map_err(|e| e.message)?;
    std::fs::rename(tagged, part).map_err(|e| e.to_string())
}
