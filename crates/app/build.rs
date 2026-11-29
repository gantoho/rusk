//! Embeds the Windows application manifest.
//!
//! The manifest opts the process into common controls v6, which is what makes
//! the native settings window use the modern themed controls instead of the
//! classic Windows 95 look.

use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=rusk.manifest");

    if std::env::var_os("CARGO_CFG_WINDOWS").is_none() {
        return;
    }

    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("manifest dir"))
        .join("rusk.manifest");
    println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
    println!(
        "cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}",
        manifest.display()
    );
}
