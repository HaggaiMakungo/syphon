use std::path::Path;

/// The page uses the app's own fonts and ribbon; they are copied in so there is one original of each.
fn main() {
    let (from, to) = (Path::new("../src"), Path::new("ui/shared"));
    for name in ["fonts.css", "motion.css", "motion.js", "fonts/chivo-400.woff2", "fonts/chivo-700.woff2", "fonts/zalando-sans-expanded-600.woff2", "brand/ribbon.png"] {
        println!("cargo:rerun-if-changed=../src/{name}");
        let target = to.join(name);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::copy(from.join(name), target).unwrap();
    }
    tauri_build::build();

    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let out_dir = Path::new(&std::env::var_os("OUT_DIR").unwrap()).to_path_buf();
        let rc = out_dir.join("resource.rc");
        let text = std::fs::read_to_string(&rc).expect("read generated resource.rc");
        let patched = text.replace(
            "VALUE \"ProductName\", \"Syphon Setup\"",
            "VALUE \"ProductName\", \"Syphon\"",
        );
        assert!(
            patched.contains("VALUE \"ProductName\", \"Syphon\""),
            "generated resource.rc did not contain expected ProductName entry"
        );
        if patched != text {
            std::fs::write(&rc, patched).expect("write patched resource.rc");
            let rc_exe = find_rc_exe().expect("locate rc.exe to recompile patched resource.rc");
            let status = std::process::Command::new(rc_exe)
                .arg("/nologo")
                .arg("/fo")
                .arg(out_dir.join("resource.lib"))
                .arg(&rc)
                .status()
                .expect("run rc.exe");
            assert!(status.success(), "rc.exe failed with {status}");
        }
    }
}

#[cfg(windows)]
fn find_rc_exe() -> Option<std::path::PathBuf> {
    if std::process::Command::new("rc.exe").arg("/?").output().is_ok() {
        return Some(std::path::PathBuf::from("rc.exe"));
    }
    let pf86 = std::env::var_os("ProgramFiles(x86)").unwrap_or_else(|| "C:\\Program Files (x86)".into());
    let bin_root = Path::new(&pf86).join("Windows Kits\\10\\bin");
    let mut versions: Vec<_> = std::fs::read_dir(bin_root).ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.path().join("x64\\rc.exe"))
        .filter(|p| p.is_file())
        .collect();
    versions.sort();
    versions.pop()
}
