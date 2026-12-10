use serde_json::{json, Value};
use syphon_coordinator::*;

const FIXTURE: &str = include_str!("fixtures/csharp-task.json");

#[test]
fn csharp_snapshot_round_trips_without_loss() {
    let original: Value = serde_json::from_str(FIXTURE).unwrap();
    let task: Task = serde_json::from_str(FIXTURE).unwrap();
    assert_eq!(serde_json::to_value(&task).unwrap(), original);
}

#[test]
fn modelled_fields_read_the_csharp_names() {
    let task: Task = serde_json::from_str(FIXTURE).unwrap();
    assert_eq!(task.state, State::Completed);
    assert_eq!(task.committed, 20 * 1024 * 1024);
    assert_eq!(task.etag.as_deref(), Some("\"v1\""));
    assert_eq!(task.segments.len(), 4);
    assert_eq!(task.segments[0].blocks[0].offset, 0);
    assert_eq!(task.spotify_track.as_ref().unwrap().title, "Fixture");
    assert!(!task.extra.contains_key("SpotifyTrack"));
}

#[test]
fn older_snapshot_with_missing_fields_gets_the_csharp_defaults() {
    let task: Task = serde_json::from_value(json!({
        "Id": "11111111-1111-1111-1111-111111111111", "Url": "https://example.com/a",
        "Destination": "C:/Fixture/a", "PartPath": "C:/Fixture/.a.part"
    }))
    .unwrap();
    assert_eq!(task.state, State::Queued);
    assert_eq!(task.message, "Ready to download.");
    assert!(task.segments.is_empty() && task.total.is_none());
}

#[test]
fn snapshot_without_a_url_is_rejected() {
    let missing = json!({ "Id": "11111111-1111-1111-1111-111111111111", "Destination": "a", "PartPath": "b" });
    assert!(serde_json::from_value::<Task>(missing).is_err());
}

#[test]
fn state_is_a_number() {
    assert_eq!(serde_json::to_value(State::Completed).unwrap(), 8);
    assert_eq!(serde_json::from_value::<State>(json!(10)).unwrap(), State::Cancelled);
    assert!(serde_json::from_value::<State>(json!(11)).is_err());
}

#[test]
fn option_limits_match_csharp() {
    assert!(TransferOptions::default().validate().is_ok());
    let bad: [fn(&mut TransferOptions); 6] = [
        |o| o.maximum_connections_per_file = 0,
        |o| o.maximum_connections_per_file = 17,
        |o| o.maximum_concurrent_downloads = 9,
        |o| o.maximum_retries = 11,
        |o| o.segmentation_threshold = 65535,
        |o| o.schedule = Some(QueueSchedule { enabled: true, start_minute: 5, stop_minute: 5 }),
    ];
    for change in bad {
        let mut options = TransferOptions::default();
        change(&mut options);
        assert!(options.validate().is_err(), "{options:?}");
    }
}

#[test]
fn schedule_wraps_midnight() {
    let night = QueueSchedule { enabled: true, start_minute: 1320, stop_minute: 360 };
    assert!(night.is_open(0) && night.is_open(1320));
    assert!(!night.is_open(360) && !night.is_open(720));
    assert!(QueueSchedule::default().is_open(720));
}

#[test]
fn speed_limit_bounds_and_message_match_csharp() {
    let with = |rate| TransferOptions { global_bytes_per_second: rate, ..Default::default() }.validate();
    assert!(with(0).is_ok() && with(1024).is_ok() && with(1024 * 1024 * 1024).is_ok());
    let message = "Choose Unlimited (0), or a speed between 1 KB/s and 1 GB/s.";
    assert_eq!(with(1023).unwrap_err(), message);
    assert_eq!(with(1024 * 1024 * 1024 + 1).unwrap_err(), message);
}

#[test]
fn a_csharp_media_record_round_trips_and_its_inspection_id_is_not_saved() {
    let fixture = include_str!("fixtures/csharp-media-task.json");
    let original: Value = serde_json::from_str(fixture).unwrap();
    let mut task: Task = serde_json::from_str(fixture).unwrap();
    assert_eq!((task.media_format.as_deref(), task.video_stream, task.audio_stream, task.quality_height), (Some("mp4"), Some(0), Some(1), Some(720)));
    assert_eq!((task.youtube_format.as_deref(), task.estimated_total, task.size_estimate_source.as_deref()), (Some("137"), Some(1_234_567), Some("Video details")));
    assert_eq!(task.media_duration_seconds, Some(212.0));
    task.media_inspection_id = Some(uuid::Uuid::new_v4());
    assert_eq!(serde_json::to_value(&task).unwrap(), original);
}

#[test]
fn a_csharp_collection_record_round_trips() {
    let text = include_str!("fixtures/csharp-collection-task.json");
    let original: Value = serde_json::from_str(text).unwrap();
    let task: Task = serde_json::from_str(text).unwrap();
    assert!(task.approved_spotify_version);
    assert_eq!(task.spotify_collection.as_ref().unwrap().unmatched, ["Song B", "Song C"]);
    assert_eq!(task.spotify_track.as_ref().unwrap().duration_ms, 201_000);
    assert!(task.youtube_playlist.is_none());
    assert_eq!(serde_json::to_value(&task).unwrap(), original);
}

#[test]
fn spotify_links_are_recognised_like_the_csharp_app() {
    let url = |text: &str| reqwest::Url::parse(text).unwrap();
    let id = "0123456789012345678901";
    assert!(is_spotify_track(&url(&format!("https://open.spotify.com/track/{id}"))));
    assert!(is_spotify_track(&url(&format!("https://open.spotify.com/track/{id}/?si=x"))));
    for bad in [format!("http://open.spotify.com/track/{id}"), format!("https://open.spotify.com:8443/track/{id}"),
        format!("https://u@open.spotify.com/track/{id}"), format!("https://open.spotify.com/track/{}", &id[1..]), format!("https://open.spotify.com/album/{id}")] {
        assert!(!is_spotify_track(&url(&bad)), "{bad}");
    }
    assert!(is_spotify_collection(&url(&format!("https://open.spotify.com/album/{id}"))));
    assert!(is_spotify_collection(&url(&format!("https://open.spotify.com/playlist/{id}"))));
    assert!(!is_spotify_collection(&url(&format!("https://open.spotify.com/artist/{id}"))));
}
