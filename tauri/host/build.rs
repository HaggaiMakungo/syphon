fn main() {
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        static_vcruntime::metabuild();
        let mut res = tauri_winres::WindowsResource::new();
        res.set("ProductName", "Syphon")
            .set("FileDescription", "Syphon browser connection")
            .set("CompanyName", "Syphon contributors");
        res.compile().expect("failed to compile Windows resource");
    }
}
