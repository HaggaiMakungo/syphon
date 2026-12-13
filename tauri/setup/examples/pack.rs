//! Makes the finished setup program: `pack [--files-json <path>] <setup program> <stock installer> <version> <out> <installed path>=<source>...`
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
    let mut files_json = None;
    let mut positional = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--files-json" {
            files_json = Some(args.next().expect("--files-json needs a file path"));
        } else {
            positional.push(arg);
        }
    }
    let [program, installer, version, out, sources @ ..] = positional.as_slice() else {
        panic!("pack [--files-json <path>] <setup> <installer> <version> <out> <path>=<source>...")
    };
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
    if let Some(json_path) = files_json {
        if let Some(parent) = Path::new(&json_path).parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).expect("a folder for the installed files list");
        }
        let mut json = serde_json::to_vec_pretty(&packed.manifest.files).expect("installed files list as JSON");
        json.push(b'\n');
        std::fs::write(&json_path, json).expect("writing the installed files list");
    }
    println!("{} files, {} MB installed", manifest.files.len(), manifest.size() / 1_048_576);
}
