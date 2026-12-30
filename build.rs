//! Gives the Windows program its icon, name and version (shown in Explorer, and required for code signing).
//! Does nothing for other systems.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=packaging/windows/carryall.ico");
    println!("cargo:rerun-if-env-changed=CARRYALL_RELEASE");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut r = winresource::WindowsResource::new();
    r.set_icon("packaging/windows/carryall.ico")
        .set("ProductName", "Carryall")
        .set("FileDescription", "Carryall")
        .set("OriginalFilename", "carryall.exe")
        .set("LegalCopyright", "Copyright (C) 2026 Jyothi Vikrama Simha Reddy Dirisinapu. GPL-3.0-or-later");
    if let Err(e) = r.compile() {
        // a computer without the resource compiler still gets a working program; a release must not go out without it
        assert!(std::env::var_os("CARRYALL_RELEASE").is_none(), "the Windows icon and version could not be added: {e}");
        println!("cargo:warning=the Windows icon and version could not be added: {e}");
    }
}
