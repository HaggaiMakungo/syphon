use tokio_util::sync::CancellationToken;
use std::path::{Path, PathBuf};
use syphon_coordinator::media::*;
use syphon_engine::testserver::{start, Behavior, Server};
use reqwest::Url;

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join("syphon-core-tests").join(format!("streams-{name}-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn tool(tool: Tool) -> PathBuf {
    Lookup::from_environment().find(tool).unwrap()
}

fn ffmpeg(args: &[&str]) {
    let done = std::process::Command::new(tool(Tool::Ffmpeg)).args(["-v", "error", "-y"]).args(args).output().unwrap();
    assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
}

/// Four seconds of test picture and tone, as an MP4 and as an HLS stream with a master playlist.
fn clip(dir: &Path) {
    let mp4 = dir.join("clip.mp4");
    ffmpeg(&["-f", "lavfi", "-i", "testsrc=size=320x240:rate=25", "-f", "lavfi", "-i", "sine=frequency=440", "-t", "4",
        "-c:v", "mpeg4", "-c:a", "aac", mp4.to_str().unwrap()]);
    ffmpeg(&["-i", mp4.to_str().unwrap(), "-c", "copy", "-bsf:v", "dump_extra", "-f", "hls", "-hls_time", "1", "-hls_playlist_type", "vod", dir.join("media.m3u8").to_str().unwrap()]);
    std::fs::write(dir.join("master.m3u8"), "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=500000,RESOLUTION=320x240\nmedia.m3u8\n").unwrap();
}

async fn serve(dir: &Path) -> Server {
    start(Behavior::folder(dir.to_path_buf()), 0).await
}

fn at(server: &Server, name: &str) -> Url {
    Url::parse(&format!("http://{}/{name}", server.addr)).unwrap()
}

#[test]
fn heights_fall_into_the_usual_tiers() {
    assert_eq!([display_tier(1088), display_tier(1920), display_tier(100), display_tier(600)], [1080, 2160, 144, 480]);
    assert_eq!(estimate_bytes(Some(10.0), 800_001.0), Some(1_000_002));
    assert_eq!(estimate_bytes(None, 800_000.0), None);
    assert_eq!(estimate_audio_bytes("mp3", Some(10.0), false), Some(240_000));
    assert_eq!(estimate_audio_bytes("wav", Some(10.0), false), Some(1_920_000));
    assert_eq!(estimate_audio_bytes("wav", Some(10.0), true), None);
    assert_eq!(estimate_audio_bytes("flac", Some(10.0), false), None);
    assert!(is_manifest_url(&Url::parse("https://a.example/v/INDEX.M3U8?x=1").unwrap()));
    assert!(!is_manifest_url(&Url::parse("https://a.example/v.mp4?x=.mpd").unwrap()));
    assert!(is_caption_format("vtt") && !is_caption_format("mp3"));
}

#[test]
fn an_hls_master_advertises_its_qualities() {
    let info = parse_manifest_metadata(concat!(
        "#EXTM3U\n",
        "#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"a\",NAME=\"Main\",URI=\"a.m3u8\"\n",
        "#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"s\",NAME=\"English\",URI=\"s.m3u8\"\n",
        "#EXT-X-STREAM-INF:BANDWIDTH=5000000,RESOLUTION=1920x1080\nhigh.m3u8\n",
        "#EXT-X-STREAM-INF:RESOLUTION=1920x1080,BANDWIDTH=4000000\nhigh2.m3u8\n",
        "#EXT-X-STREAM-INF:AVERAGE-BANDWIDTH=2000000,RESOLUTION=1280x720\nlow.m3u8\n",
    )).unwrap().unwrap();
    let seen: Vec<_> = info.qualities.iter().map(|q| (q.quality_height, q.bitrate, q.resolve_at_download)).collect();
    assert_eq!(seen, [(Some(1080), Some(5_000_000), true), (Some(720), Some(2_000_000), true)]);
    assert!(info.has_audio);
    assert_eq!(info.captions.unwrap(), [MediaCaption { label: "English".into(), note: "Streaming subtitle track — separate saving is not available yet".into() }]);
    assert_eq!(info.message, "Qualities advertised by the player. Availability is checked when downloading.");
    assert!(parse_manifest_metadata("#EXTM3U\n#EXTINF:4,\na.ts\n#EXT-X-ENDLIST\n").unwrap().is_none());
}

#[test]
fn protected_and_live_manifests_are_refused() {
    let protected = "#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"k\"\n";
    assert_eq!(parse_manifest_metadata(protected).unwrap_err(), "Encrypted or protected HLS is not supported.");
    assert_eq!(parse_manifest_metadata("<MPD><Period><ContentProtection/></Period></MPD>").unwrap_err(), "DRM/protected DASH is not supported.");
    assert_eq!(parse_manifest_metadata("<MPD type=\"dynamic\"/>").unwrap_err(), "Live DASH recording is not supported.");
    assert!(parse_manifest_metadata("<!DOCTYPE MPD [<!ENTITY x SYSTEM \"file:///c:/x\">]><MPD/>").is_err());
    assert!(parse_manifest_metadata("<MPD><Period>").is_err());
    let dash = parse_manifest_metadata(concat!(
        "<?xml version=\"1.0\"?><MPD xmlns=\"urn:mpeg:dash:schema:mpd:2011\" mediaPresentationDuration=\"PT1H2M3.5S\"><Period>",
        "<AdaptationSet mimeType=\"video/mp4\"><Representation width=\"1280\" height=\"720\" bandwidth=\"900\" codecs=\"avc1\"/></AdaptationSet>",
        "<AdaptationSet contentType=\"audio\"><Representation bandwidth=\"100\"/></AdaptationSet>",
        "<AdaptationSet contentType=\"text\" lang=\"fr\"><Representation/></AdaptationSet>",
        "</Period></MPD>",
    )).unwrap().unwrap();
    assert_eq!((dash.duration, dash.has_audio, dash.qualities[0].codec.as_str()), (Some(3723.5), true, "avc1"));
    assert_eq!(dash.captions.unwrap()[0].label, "fr");
}

#[tokio::test]
async fn manifests_are_checked_before_anything_is_fetched() {
    let dir = temp("manifests");
    let put = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
    put("master.m3u8", "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1\nvod.m3u8\n#EXT-X-MEDIA:TYPE=AUDIO,URI=\"audio.m3u8\"\n");
    put("vod.m3u8", "#EXTM3U\n#EXTINF:2.5,\na.ts\n#EXTINF:1.5,\nb.ts\n#EXT-X-ENDLIST\n");
    put("audio.m3u8", "#EXTM3U\n#EXTINF:4,\na.ts\n#EXT-X-ENDLIST\n");
    put("live.m3u8", "#EXTM3U\n#EXTINF:2,\na.ts\n");
    put("key.m3u8", "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1\nlocked.m3u8\n");
    put("locked.m3u8", "#EXTM3U\n#EXT-X-KEY:METHOD=SAMPLE-AES\n#EXT-X-ENDLIST\n");
    for depth in 0..6 {
        put(&format!("deep{depth}.m3u8"), &format!("#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1\ndeep{}.m3u8\n", depth + 1));
    }
    put("big.m3u8", &format!("#EXTM3U\n{}", "#".repeat(3 * 1024 * 1024)));
    put("odd.mpd", "<other/>");
    let server = serve(&dir).await;
    assert_eq!(manifest_duration(&at(&server, "master.m3u8"), &CancellationToken::new()).await.unwrap(), Some(4.0));
    assert!(server.heads.lock().unwrap().iter().all(|head| !head.contains(".ts")), "a segment was fetched");
    let refused = |name: &'static str| {
        let url = at(&server, name);
        async move { manifest_duration(&url, &CancellationToken::new()).await.unwrap_err().message }
    };
    assert_eq!(refused("live.m3u8").await, "Live HLS recording is not supported. Choose an on-demand stream.");
    assert_eq!(refused("key.m3u8").await, "Encrypted or protected HLS is not supported. No keys or licenses are extracted.");
    assert_eq!(refused("deep0.m3u8").await, "This stream has too many nested playlists.");
    assert_eq!(refused("big.m3u8").await, "Stream manifest is too large.");
    assert_eq!(refused("odd.mpd").await, "Invalid stream manifest.");
    assert_eq!(refused("gone.m3u8").await, "The media server returned HTTP 404. Get a fresh link or try again later.");
    // A file that is not a manifest is left to FFprobe.
    put("plain.mp4", "not a playlist");
    assert_eq!(manifest_duration(&at(&server, "plain.mp4"), &CancellationToken::new()).await.unwrap(), None);
}

#[tokio::test]
async fn an_unreachable_manifest_may_be_tried_again() {
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let error = manifest_duration(&Url::parse(&format!("http://127.0.0.1:{port}/a.m3u8")).unwrap(), &CancellationToken::new()).await.unwrap_err();
    assert!(error.transient(), "{error:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn ffprobe_finds_the_streams_of_a_file_and_a_stream() {
    let dir = temp("probe");
    clip(&dir);
    let server = serve(&dir).await;
    let lookup = Lookup::from_environment();
    for (name, bounded) in [("clip.mp4", false), ("media.m3u8", true)] {
        let info = inspect_stream(&lookup, &at(&server, name), bounded, false).await.unwrap();
        assert_eq!((info.qualities.len(), info.has_audio), (1, true), "{name}");
        assert_eq!((info.qualities[0].width, info.qualities[0].height, info.qualities[0].codec.as_str()), (320, 240, "mpeg4"));
        assert!(info.qualities[0].audio_stream.is_some());
        assert!((info.duration.unwrap() - 4.0).abs() < 0.3, "{:?}", info.duration);
        assert_eq!(info.message, "Detected streams. Login sessions and protected playback are not transferred.");
    }
    let advertised = inspect_stream(&lookup, &at(&server, "master.m3u8"), false, true).await.unwrap();
    assert!(advertised.qualities[0].resolve_at_download);
    std::fs::write(dir.join("noise.mp4"), b"not media").unwrap();
    assert!(inspect_stream(&lookup, &at(&server, "noise.mp4"), false, true).await.is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_arguments_convert_a_served_stream() {
    let dir = temp("convert");
    clip(&dir);
    let server = serve(&dir).await;
    for format in ["mp4", "mp3", "m4a", "opus", "wav", "flac"] {
        let part = dir.join(format!("out-{format}.part"));
        let choice = Conversion { format: format.into(), video_stream: None, audio_stream: None, clip: None };
        let args = convert_args(&choice, &at(&server, "master.m3u8"), &part).unwrap();
        run(&tool(Tool::Ffmpeg), Tool::Ffmpeg, &args, None, &Default::default(), std::time::Duration::from_secs(60)).await.unwrap_or_else(|e| panic!("{format}: {e}"));
        assert!(part.metadata().unwrap().len() > 1000, "{format}");
    }
}

#[test]
fn the_arguments_are_the_ones_the_c_sharp_app_uses() {
    let url = Url::parse("https://a.example/v.m3u8").unwrap();
    let of = |format: &str, video, audio| convert_args(&Conversion { format: format.into(), video_stream: video, audio_stream: audio, clip: None }, &url, Path::new("p")).unwrap().join(" ");
    let mp3 = of("mp3", None, None);
    assert!(mp3.starts_with("-nostdin -hide_banner -n -stats_period 0.5 -progress pipe:1 -v error -protocol_whitelist http,https,tcp,tls -format_whitelist mov,"), "{mp3}");
    assert!(mp3.ends_with("-tls_verify 1 -i https://a.example/v.m3u8 -map 0:a:0 -vn -sn -dn -c:a libmp3lame -b:a 192k -f mp3 p"), "{mp3}");
    assert!(of("mp4", Some(2), Some(3)).ends_with("-map 0:2 -map 0:3 -sn -dn -c copy -movflags +faststart -f mp4 p"));
    assert!(of("mp4", None, None).contains("-map 0:v:0? -map 0:a:0?"));
    assert!(of("vtt", None, None).ends_with("-map 0:s:0 -vn -an -dn -c:s webvtt -f webvtt p"));
    assert!(of("srt", None, None).contains("-format_whitelist srt,webvtt,ass"));
    for option in ["-cookies", "-headers", "-user_agent"] {
        assert!(!mp3.contains(option));
    }
    assert_eq!(convert_args(&Conversion { format: "exe".into(), video_stream: None, audio_stream: None, clip: None }, &url, Path::new("p")).unwrap_err(), "Unsupported audio format.");
}

#[test]
fn media_info_is_written_as_the_c_sharp_app_writes_it() {
    let choice = |audio_stream, width, height, codec: &str| MediaChoice { video_stream: 0, audio_stream, width, height, codec: codec.into(), bitrate: None, youtube_format: None, quality_height: None, estimated_bytes: None, resolve_at_download: false };
    let info = MediaInfo {
        qualities: vec![
            MediaChoice { bitrate: Some(4_000_000), quality_height: Some(1080), estimated_bytes: Some(2_250_000), ..choice(Some(1), 1920, 1080, "h264") },
            MediaChoice { youtube_format: Some("136".into()), quality_height: Some(720), resolve_at_download: true, ..choice(None, 1280, 720, "") },
        ],
        has_audio: true,
        duration: Some(4.5),
        message: "Detected streams.".into(),
        title: Some("Lecture <1> & é".into()),
        captions: Some(vec![MediaCaption { label: "en".into(), note: "Embedded subtitle track".into() }]),
        tags: Some([("title".to_string(), "Lecture".to_string()), ("track".to_string(), "3".to_string())].into()),
        available_video_formats: Some(vec!["136".into()]),
    };
    let expected: serde_json::Value = serde_json::from_str(include_str!("fixtures/media-info.json")).unwrap();
    assert_eq!(serde_json::to_value(&info).unwrap(), expected);
}

#[test]
fn a_clip_seeks_first_and_encodes_only_its_part() {
    let url = Url::parse("https://a.example/v.mp4").unwrap();
    let args = |clip| convert_args(&Conversion { format: "mp4".into(), video_stream: Some(0), audio_stream: Some(1), clip }, &url, Path::new("p")).unwrap().join(" ");
    let cut = args(Some(syphon_coordinator::Clip { start: 21.5, end: 51.6 }));
    assert!(cut.contains(" -ss 21.5 -t 30.100 -i https://a.example/v.mp4 -map 0:0 -map 0:1 -sn -dn -c:v libx264 -threads 6 -preset veryfast -crf 23 -pix_fmt yuv420p -c:a aac -b:a 128k "), "{cut}");
    assert!(cut.ends_with(" -movflags +faststart -f mp4 p") && !cut.contains("copy"), "{cut}");
    let whole = args(None);
    assert!(whole.contains(" -sn -dn -c copy -movflags") && !whole.contains("-ss"), "{whole}");
}

#[test]
fn a_gif_is_made_from_the_picture_alone_and_loops() {
    let url = Url::parse("https://a.example/v.mp4").unwrap();
    let args = convert_args(&Conversion { format: "gif".into(), video_stream: None, audio_stream: None, clip: None }, &url, Path::new("p")).unwrap().join(" ");
    assert!(args.contains(" -i https://a.example/v.mp4 -map 0:v:0 -an -sn -dn -vf fps='min(12,source_fps)',scale='min(480,iw)':-1:"), "{args}");
    assert!(args.contains(":max_colors=128["), "{args}");
    assert!(args.ends_with(" -loop 0 -f gif p"), "{args}");
}
