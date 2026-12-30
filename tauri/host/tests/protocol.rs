use std::io::Read;
use syphon_host::*;

fn req(json: &str) -> BrowserRequest {
    serde_json::from_str(json).expect("request parses")
}
fn msg(json: &str) -> String {
    validate(&req(json)).unwrap_err().0
}
const ID: &str = "11111111-1111-1111-1111-111111111111";

fn framed(json: &str) -> Vec<u8> {
    let mut v = (json.len() as u32).to_le_bytes().to_vec();
    v.extend_from_slice(json.as_bytes());
    v
}

/// A reader that hands out one byte at a time, like a slow browser pipe.
struct Drip<'a>(&'a [u8]);
impl Read for Drip<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.0.is_empty() || buf.is_empty() {
            return Ok(0);
        }
        buf[0] = self.0[0];
        self.0 = &self.0[1..];
        Ok(1)
    }
}

#[test]
fn frames_round_trip_fragmented_unicode() {
    let json = format!(r#"{{"version":1,"action":"download","requestId":"{ID}","url":"https://example.com/a","title":"Ünï — 動画 🎬"}}"#);
    let r: BrowserRequest = read_frame(&mut Drip(&framed(&json))).unwrap();
    assert_eq!(r.title.as_deref(), Some("Ünï — 動画 🎬"));
}

#[test]
fn bad_frames_are_rejected() {
    let empty: &[u8] = &[];
    assert!(matches!(read_frame::<BrowserRequest>(&mut &empty[..]), Err(FrameError::Eof)));
    assert!(matches!(read_frame::<BrowserRequest>(&mut &0u32.to_le_bytes()[..]), Err(FrameError::TooLarge)));
    assert!(matches!(read_frame::<BrowserRequest>(&mut &(16385u32).to_le_bytes()[..]), Err(FrameError::TooLarge)));
    let mut truncated = framed("{\"a\":1}");
    truncated.truncate(6);
    assert!(matches!(read_frame::<BrowserRequest>(&mut &truncated[..]), Err(FrameError::Io(_))));
    let mut bad_utf8 = 2u32.to_le_bytes().to_vec();
    bad_utf8.extend_from_slice(&[0xff, 0xfe]);
    assert!(matches!(read_frame::<BrowserRequest>(&mut &bad_utf8[..]), Err(FrameError::Utf8)));
    assert!(matches!(read_frame::<BrowserRequest>(&mut &framed("{not json")[..]), Err(FrameError::Json(_))));
}

#[test]
fn replies_are_one_write_with_a_le_length() {
    let reply = BrowserReply::unavailable(Uuid::nil(), "x", "E".into());
    let mut out = Vec::new();
    write_frame(&mut out, &reply).unwrap();
    let len = u32::from_le_bytes(out[..4].try_into().unwrap()) as usize;
    assert_eq!(len, out.len() - 4);
    let back: BrowserReply = serde_json::from_slice(&out[4..]).unwrap();
    assert_eq!(back.status, "unavailable");
}
use uuid::Uuid;

#[test]
fn valid_requests_pass() {
    for json in [
        format!(r#"{{"version":1,"action":"ping","requestId":"{ID}"}}"#),
        format!(r#"{{"version":1,"action":"activate","requestId":"{ID}"}}"#),
        format!(r#"{{"version":1,"action":"download","requestId":"{ID}","url":"https://example.com/f.zip","suggestedFilename":"f.zip"}}"#),
        format!(r#"{{"version":1,"action":"download","requestId":"{ID}","url":"https://example.com/v","format":"mp4","qualityHeight":1080}}"#),
    ] {
        validate(&req(&json)).unwrap_or_else(|e| panic!("{json}: {}", e.0));
    }
}

#[test]
fn each_rule_has_its_message() {
    let cases = [
        (format!(r#"{{"version":2,"action":"ping","requestId":"{ID}"}}"#), "Unsupported Syphon browser request."),
        (format!(r#"{{"version":1,"action":"explode","requestId":"{ID}"}}"#), "Unsupported Syphon browser request."),
        (r#"{"version":1,"action":"ping","requestId":"00000000-0000-0000-0000-000000000000"}"#.to_string(), "Unsupported Syphon browser request."),
        (format!(r#"{{"version":1,"action":"download","requestId":"{ID}","url":"ftp://x/y"}}"#), "Syphon this supports HTTP and HTTPS links without embedded credentials."),
        (format!(r#"{{"version":1,"action":"download","requestId":"{ID}","url":"https://u:p@x/y"}}"#), "Syphon this supports HTTP and HTTPS links without embedded credentials."),
        (format!(r#"{{"version":1,"action":"download","requestId":"{ID}"}}"#), "Syphon this supports HTTP and HTTPS links without embedded credentials."),
        (format!(r#"{{"version":1,"action":"activate","requestId":"{ID}","url":"https://x/y"}}"#), "Activation cannot contain a download URL."),
        (format!(r#"{{"version":1,"action":"ping","requestId":"{ID}","showOptions":true}}"#), "Invalid download options."),
        (format!(r#"{{"version":1,"action":"download","requestId":"{ID}","url":"https://x/y","suggestedFilename":"a/b"}}"#), "Invalid browser filename."),
        (format!(r#"{{"version":1,"action":"download","requestId":"{ID}","url":"https://x/y","format":"exe"}}"#), "Unsupported media output or stream selection."),
        (format!(r#"{{"version":1,"action":"download","requestId":"{ID}","url":"https://x/y","videoStream":3}}"#), "Unsupported media output or stream selection."),
        (format!(r#"{{"version":1,"action":"download","requestId":"{ID}","url":"https://x/y","format":"mp4","qualityHeight":999}}"#), "Invalid advertised video quality."),
        (format!(r#"{{"version":1,"action":"download","requestId":"{ID}","url":"https://x/y","format":"mp4","youtubeFormat":"-bad"}}"#), "Unsupported video format identifier."),
        (format!(r#"{{"version":1,"action":"ping","requestId":"{ID}","sourcePage":"https://x/y"}}"#), "Invalid original download page."),
        (format!(r#"{{"version":1,"action":"download","requestId":"{ID}","url":"https://x/y","inspectionId":"{ID}"}}"#), "Invalid video inspection reference."),
    ];
    for (json, expected) in cases {
        assert_eq!(msg(&json), expected, "{json}");
    }
}

/// Browsers send these as they are, and X gives every visitor a quoted one.
#[test]
fn cookies_may_hold_quotes_commas_and_spaces() {
    let with = |value: &str| {
        let value = serde_json::to_string(value).unwrap();
        format!(
            r#"{{"version":1,"action":"media-inspect","requestId":"{ID}","url":"https://x.com/a/status/1","context":{{"url":"https://x.com/a/status/1","cookies":[{{"name":"personalization_id","value":{value},"domain":".x.com","hostOnly":false}}]}}}}"#
        )
    };
    for value in [r#""v1_VNPIYj3NYEjXWY4lhMbIcA==""#, r#"{"i_l":0,"i_ll":1}"#, r"a\054b", "two words"] {
        validate(&req(&with(value))).unwrap_or_else(|_| panic!("{value}"));
    }
    for value in ["a;b", "a\r\nHost: evil", "a\tb", "a\0b", "a\u{7f}b", "caf\u{e9}"] {
        assert_eq!(msg(&with(value)), "Invalid browser download context.", "{value:?}");
    }
}

#[test]
fn browser_context_rules() {
    let ok = format!(
        r#"{{"version":1,"action":"download","requestId":"{ID}","url":"https://files.example.com/a","context":{{"url":"https://files.example.com/a","cookies":[{{"name":"sid","value":"abc123","domain":"files.example.com"}}]}}}}"#
    );
    validate(&req(&ok)).unwrap();
    let bad = [
        // cookie for another site
        ok.replace(r#""domain":"files.example.com""#, r#""domain":"evil.com""#),
        // header injection through the cookie value
        ok.replace("abc123", "abc;evil=1"),
        // context for a different URL than the download
        ok.replace(r#""context":{"url":"https://files.example.com/a""#, r#""context":{"url":"https://files.example.com/b""#),
        // host-only cookie must match exactly
        ok.replace(r#""domain":"files.example.com""#, r#""domain":"example.com""#),
    ];
    for json in bad {
        assert_eq!(msg(&json), "Invalid browser download context.", "{json}");
    }
    // A parent-domain cookie is fine when it is not host-only.
    let parent = ok.replace(r#""domain":"files.example.com""#, r#""domain":".example.com","hostOnly":false"#);
    validate(&req(&parent)).unwrap();
}

#[test]
fn every_listed_extension_may_connect_and_no_other() {
    let allowed = vec!["chrome-extension://laaoobnmccepjhohelgolfeknepaeieb/".to_string(), "chrome-extension://abcdefghijklmnopabcdefghijklmnop/".to_string()];
    assert!(origin_allowed(&allowed, Some("chrome-extension://laaoobnmccepjhohelgolfeknepaeieb/")));
    assert!(origin_allowed(&allowed, Some("chrome-extension://abcdefghijklmnopabcdefghijklmnop/")));
    assert!(!origin_allowed(&allowed, Some("chrome-extension://pppppppppppppppppppppppppppppppp/")));
    assert!(!origin_allowed(&allowed, Some("chrome-extension://abcdefghijklmnopabcdefghijklmnop")));
    assert!(!origin_allowed(&allowed, None));
    assert!(!origin_allowed(&[], Some("chrome-extension://laaoobnmccepjhohelgolfeknepaeieb/")));
}

#[test]
fn a_clip_is_a_download_with_two_times() {
    let clip = |times: &str| format!(r#"{{"version":1,"action":"clip","requestId":"{ID}","url":"https://example.com/watch","sourcePage":"https://example.com/watch","showOptions":true,"quality":"1080p","title":"A talk","format":"mp4","youtubeFormat":"137"{times}}}"#);
    validate(&req(&clip(r#","clipStart":21,"clipEnd":51.5"#))).unwrap();
    validate(&req(&clip(r#","clipStart":1.3,"clipEnd":2.3"#))).unwrap();
    for times in ["", r#","clipStart":21"#, r#","clipStart":51,"clipEnd":21"#, r#","clipStart":-1,"clipEnd":21"#, r#","clipStart":21,"clipEnd":21.5"#] {
        assert_eq!(msg(&clip(times)), "Invalid clip times.", "{times}");
    }
    let times = r#","clipStart":21,"clipEnd":51"#;
    assert_eq!(msg(&clip(times).replace("mp4", "mp3")), "Invalid clip times.");
    assert_eq!(msg(&clip(times).replace("\"clip\"", "\"download\"")), "Invalid clip times.");
    // What the app is sent for a whole video is what it always was.
    let whole = serde_json::to_string(&req(&clip("").replace("\"clip\"", "\"download\""))).unwrap();
    assert!(!whole.contains("clip"), "{whole}");
}

#[test]
fn a_gif_can_be_downloaded_but_not_clipped() {
    let gif = |action: &str, times: &str| format!(r#"{{"version":1,"action":"{action}","requestId":"{ID}","url":"https://video.twimg.com/tweet_video/a.mp4","format":"gif"{times}}}"#);
    validate(&req(&gif("download", ""))).unwrap();
    assert_eq!(msg(&gif("clip", r#","clipStart":1,"clipEnd":3"#)), "Invalid clip times.");
}

#[test]
fn a_picture_is_a_gif_request_of_its_own() {
    let picture = |extra: &str| format!(
        r#"{{"version":1,"action":"gif","requestId":"{ID}","url":"https://files.example.com/a.webp","sourcePage":"https://files.example.com/","showOptions":true,"context":{{"url":"https://files.example.com/a.webp","cookies":[]}}{extra}}}"#
    );
    validate(&req(&picture(r#","format":"gif""#))).unwrap();
    for extra in ["", r#","format":"mp4""#, r#","format":"gif","videoStream":0"#, r#","format":"gif","audioStream":0"#, r#","format":"gif","youtubeFormat":"18""#] {
        assert_eq!(msg(&picture(extra)), "Unsupported media output or stream selection.", "{extra}");
    }
    assert_eq!(msg(&picture(r#","format":"gif","clipStart":1,"clipEnd":3"#)), "Invalid clip times.");
}
