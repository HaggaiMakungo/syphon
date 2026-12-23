use reqwest::Url;
use std::path::PathBuf;
use syphon_coordinator::{disposition_filename, free_destination, safe_filename, suggested_filename, url_filename};

fn url(text: &str) -> Url {
    Url::parse(text).unwrap()
}

fn temp() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("syphon-core-tests/names-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn unsafe_names_are_made_safe() {
    for (given, expected) in [
        ("a<b>.txt", "a_b_.txt"),
        ("a/b\\c:d.txt", "a_b_c_d.txt"),
        ("tab\there", "tab_here"),
        ("CON", "_CON"),
        ("lpt1.log", "_lpt1.log"),
        ("com¹ .txt", "_com¹ .txt"),
        ("console.log", "console.log"),
        (" .. ", "download.bin"),
        ("report. . ", "report"),
    ] {
        assert_eq!(safe_filename(given), expected, "{given:?}");
    }
}

#[test]
fn long_names_keep_a_short_extension_and_whole_characters() {
    let name = safe_filename(&format!("{}.zip", "a".repeat(200)));
    assert_eq!(name.encode_utf16().count(), 119);
    assert!(name.ends_with(".zip"));
    // Each of these is two UTF-16 units, so the cut falls inside one.
    let name = safe_filename(&format!("{}.zip", "😀".repeat(100)));
    assert_eq!(name, format!("{}.zip", "😀".repeat(57)));
    // A long "extension" is not worth keeping.
    let name = safe_filename(&format!("{}.{}", "a".repeat(100), "b".repeat(40)));
    assert_eq!(name.len(), 119);
}

#[test]
fn a_link_names_its_last_segment() {
    assert_eq!(url_filename(&url("https://h.example/a/My%20file.pdf?x=1")), "My file.pdf");
    assert_eq!(url_filename(&url("https://h.example/a%2F..%5Cevil.exe")), "a_.._evil.exe");
    assert_eq!(url_filename(&url("https://h.example/%E2%82%AC%FF")), "€%FF");
    assert_eq!(url_filename(&url("https://h.example/")), "download.bin");
}

#[test]
fn content_disposition_gives_a_safe_leaf() {
    for (header, expected) in [
        ("attachment; filename=\"report.pdf\"", Some("report.pdf")),
        ("attachment; filename=x; filename*=UTF-8''%E2%82%AC.txt", Some("€.txt")),
        ("ATTACHMENT; FileName=plain.txt", Some("plain.txt")),
        ("attachment; filename=\"a;b.txt\"", Some("a;b.txt")),
        ("attachment; filename=\"..\\..\\evil.exe\"", Some("evil.exe")),
        ("attachment; filename=\"/etc/passwd\"", Some("passwd")),
        ("attachment; filename=\"CON\"", Some("_CON")),
        ("attachment; filename=\"..\"", None),
        ("attachment; filename=\"  \"", None),
        ("attachment; filename*=klingon''x; filename=ok.txt", Some("ok.txt")),
        ("inline", None),
        ("", None),
    ] {
        assert_eq!(disposition_filename(header).as_deref(), expected, "{header:?}");
    }
}

#[test]
fn a_page_title_keeps_the_links_extension() {
    let link = url("https://h.example/get.pdf");
    assert_eq!(suggested_filename(&link, None), "get.pdf");
    assert_eq!(suggested_filename(&link, Some("  ")), "get.pdf");
    assert_eq!(suggested_filename(&link, Some("Notes")), "Notes.pdf");
    assert_eq!(suggested_filename(&link, Some("Notes.PDF")), "Notes.pdf");
    assert_eq!(suggested_filename(&link, Some("https://h.example/a/b.pdf")), "b.pdf");
    assert_eq!(suggested_filename(&link, Some("h.example/a/c")), "c.pdf");
    assert_eq!(suggested_filename(&link, Some("AC/DC live")), "AC_DC live.pdf");
    assert_eq!(suggested_filename(&link, Some(&"t".repeat(150))), format!("{}.pdf", "t".repeat(100)));
}

#[test]
fn a_taken_name_gets_a_number() {
    let folder = temp();
    std::fs::write(folder.join("a.txt"), "kept").unwrap();
    let taken = [folder.join("A (2).TXT")];
    assert_eq!(free_destination(&folder, "a.txt", &taken).unwrap(), folder.join("a (3).txt"));
    assert_eq!(free_destination(&folder, "b.txt", &taken).unwrap(), folder.join("b.txt"));
    let all: Vec<_> = std::iter::once(folder.join("c")).chain((2..=10000).map(|n| folder.join(format!("c ({n})")))).collect();
    assert_eq!(free_destination(&folder, "c", &all[..9999]).unwrap(), folder.join("c (10000)"));
    assert_eq!(free_destination(&folder, "c", &all).unwrap_err(), "Too many files have that name. Choose a destination in Syphon.");
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn direction_marks_are_replaced_while_joiners_and_rtl_scripts_stay() {
    for mark in ['\u{061C}', '\u{200E}', '\u{200F}', '\u{202A}', '\u{202B}', '\u{202C}', '\u{202D}', '\u{202E}', '\u{2066}', '\u{2067}', '\u{2068}', '\u{2069}'] {
        assert_eq!(safe_filename(&format!("a{mark}b.txt")), "a_b.txt", "{mark:?}");
    }
    // Joiners (U+200C, U+200D), Arabic, and Hebrew names are kept as they are.
    for kept in ["👩\u{200D}💻.png", "می\u{200C}روم.txt", "ملف.pdf", "קובץ.txt"] {
        assert_eq!(safe_filename(kept), kept, "{kept:?}");
    }
    // Covered across server header, link, page title, and video title.
    let link = url("https://h.example/inv%E2%80%AEfdp.txt");
    assert_eq!(url_filename(&link), "inv_fdp.txt");
    assert_eq!(disposition_filename("attachment; filename*=UTF-8''a%E2%80%AEb.txt").as_deref(), Some("a_b.txt"));
    assert_eq!(suggested_filename(&url("https://h.example/get.pdf"), Some("page\u{202E}txt")), "page_txt.pdf");
    assert_eq!(syphon_coordinator::media_filename(&url("https://youtu.be/dQw4w9WgXcQ"), Some("mp4"), Some("clip\u{2067}exe"), None, None), "clip_exe.mp4");
}

#[test]
fn a_clip_is_named_with_its_times() {
    let named = |name: &str, start, end| syphon_coordinator::clip_filename(name, &syphon_coordinator::Clip { start, end });
    assert_eq!(named("Talk.mp4", 21.0, 51.0), "Talk (clip 0.21-0.51).mp4");
    assert_eq!(named("Talk.mp4", 21.5, 3723.0), "Talk (clip 0.21.5-1.02.03).mp4");
    let long = named(&format!("{}.mp4", "\u{1f3ac}".repeat(60)), 3723.5, 3753.5);
    assert!(long.ends_with(" (clip 1.02.03.5-1.02.33.5).mp4") && syphon_coordinator::safe_filename(&long) == long, "{long}");
}
