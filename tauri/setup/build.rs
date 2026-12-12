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
    tauri_build::build()
}
