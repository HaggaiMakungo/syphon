//! Stands in for the stock installer and uninstaller in tests: it copies or removes files and touches nothing else.
//! What it does is decided by the `stand-in.txt` beside it or in the folder `SYPHON_STAND_IN` names:
//! `fail` stops half way, `slow` takes a few seconds, `corrupt` leaves one file wrong.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

const FILES: [(&str, usize); 4] = [("tools/one.bin", 3_000_000), ("host/two.bin", 1_000_000), ("extensions/manifest.json", 20), ("syphon.exe", 2_000_000)];

fn main() {
    let line: Vec<String> = std::env::args().collect();
    let line = line.join(" ");
    let mode = std::env::var("SYPHON_STAND_IN").unwrap_or_default();
    if let Some((_, root)) = line.split_once("_?=") {
        let root = Path::new(root);
        for (file, _) in FILES {
            let _ = std::fs::remove_file(root.join(file));
        }
        for dir in ["tools", "host", "extensions"] {
            let _ = std::fs::remove_dir_all(root.join(dir));
        }
        let _ = std::fs::remove_file(root.join("uninstall.exe"));
        let _ = std::fs::remove_dir(root);
        return;
    }
    let root = PathBuf::from(line.split_once("/D=").expect("a folder").1);
    for (index, (file, size)) in FILES.into_iter().enumerate() {
        let path = root.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let fill = if mode == "corrupt" && index == 1 { 9 } else { index as u8 + 1 };
        let mut out = std::fs::File::create(&path).unwrap();
        let mut written = 0usize;
        for part in 1..=10 {
            let target = size * part / 10;
            let delta = target - written;
            if delta > 0 {
                out.write_all(&vec![fill; delta]).unwrap();
                out.flush().unwrap();
                written = target;
            }
            if mode == "slow" {
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        if mode == "fail" && index == 1 {
            std::process::exit(2);
        }
    }
    std::fs::write(root.join("host/com.syphon.downloads.json"), "{}").unwrap();
    std::fs::copy(std::env::current_exe().unwrap(), root.join("uninstall.exe")).unwrap();
}
