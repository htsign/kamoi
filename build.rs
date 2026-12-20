// Puts the icon and the manifest into the executable.
fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=assets/app.manifest");
    println!("cargo:rerun-if-changed=build.rs");
    // (the target counts, not the machine this script runs on)
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        // (id 1: what the notification area icon is loaded by, see src/win/tray.rs)
        res.set_icon_with_id("assets/icon.ico", "1");
        res.set_manifest_file("assets/app.manifest");
        res.compile().expect("the icon and the manifest could not be put into the executable");
    }
}
