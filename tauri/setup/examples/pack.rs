//! Makes the finished setup program: `pack <setup program> <stock installer> <version> <out> <installed path>=<source>...`
//! where a source is a file or a folder. The sources are what every installed file is checked against.

use sha2::{Digest, Sha256};
use std::path::Path;
use syphon_setup::payload::{attach, Item, Manifest, Payload};

const UNMARKED: &[u8] = b"__TAURI_BUNDLE_TYPE_VAR_UNK";
const MARKED: &[u8] = b"__TAURI_BUNDLE_TYPE_VAR_NSS";

fn add(files: &mut Vec<Item>, name: &str, source: &Path) {
    if source.is_dir() {
        let mut inside: Vec<_> = std::fs::read_dir(source).expect("a readable folder").map(|e| e.unwrap()).collect();
        inside.sort_by_key(|e| e.file_name());
        for entry in inside {
            add(files, &format!("{name}/{}", entry.file_name().to_str().expect("a plain name")), &entry.path());
        }
    } else {
        let mut bytes = std::fs::read(source).unwrap_or_else(|e| panic!("{}: {e}", source.display()));
        // Tauri marks the app as installed by NSIS in the copy it packs, and leaves the built one unmarked.
        if name == "syphon.exe" {
            if let Some(at) = bytes.windows(UNMARKED.len()).position(|w| w == UNMARKED) {
                bytes[at..at + MARKED.len()].copy_from_slice(MARKED);
            }
        }
        files.push(Item { path: name.into(), size: bytes.len() as u64, sha256: hex::encode(Sha256::digest(&bytes)) });
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [program, installer, version, out, sources @ ..] = args.as_slice() else { panic!("pack <setup> <installer> <version> <out> <path>=<source>...") };
    let installer = std::fs::read(installer).expect("the installer");
    let mut files = Vec::new();
    for pair in sources {
        let (name, source) = pair.split_once('=').expect("path=source");
        add(&mut files, name, Path::new(source));
    }
    let manifest = Manifest { version: version.clone(), sha256: hex::encode(Sha256::digest(&installer)), files };
    attach(Path::new(program), &manifest, &installer, Path::new(out)).expect("writing the setup program");
    // Read back the way the setup program itself will.
    let packed = Payload::open(Path::new(out)).expect("a readable package").expect("a package");
    assert_eq!(packed.manifest, manifest);
    println!("{} files, {} MB installed", manifest.files.len(), manifest.size() / 1_048_576);
}
