//! Windows builds: embed the app icon and version info into the .exe so
//! Explorer, the Start menu and the taskbar show it. Does nothing elsewhere.

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/icon.ico");
    res.set("ProductName", "Audiobook Multi-tool");
    res.set("FileDescription", "Audiobook Multi-tool");
    // Needs the Windows resource compiler (rc.exe from the Windows SDK, or
    // windres when cross-compiling). Without it, build anyway, just without
    // the embedded icon.
    if let Err(e) = res.compile() {
        println!("cargo:warning=Windows icon not embedded (resource compiler unavailable): {e}");
    }
}
