// Shared by the build scripts of both programs.

/// Puts the icon, version details and manifest into a Windows program.
fn embed(description: &str, file_name: &str) {
    for input in ["resources.rs", "app.manifest"] {
        println!("cargo::rerun-if-changed=../../packaging/windows/{input}");
    }
    println!("cargo::rerun-if-changed=../../assets/windows/Blankr.ico");
    // Windows programs are only ever built on Windows, where the resource compiler is.
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set_icon_with_id("../../assets/windows/Blankr.ico", "1")
            .set_manifest_file("../../packaging/windows/app.manifest")
            .set("ProductName", "Blankr.")
            .set("FileDescription", description)
            .set("OriginalFilename", file_name)
            .set("LegalCopyright", "\u{a9} 2026 novusian. All rights reserved.")
            .compile()
            .expect("the Windows resources compile");
    }
    #[cfg(not(windows))]
    let _ = (description, file_name);
}
