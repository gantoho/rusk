//! Embed the application icon into the Windows executable.
//!
//! The runtime window icon only covers the title bar; Explorer and the taskbar
//! read the icon from the executable's resources. `rc.exe` ships with the
//! Windows SDK used by the MSVC toolchain, so this is best-effort: when it is
//! missing the build still succeeds and the binary keeps the default icon.

use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=rusk.rc");
    println!("cargo:rerun-if-changed=../app/assets/rusk.ico");

    let target_os = std::env::var("CARGO_CFG_TARGET_OS");
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV");
    if target_os.as_deref() != Ok("windows") || target_env.as_deref() != Ok("msvc") {
        return;
    }

    let Some(rc) = find_rc() else {
        println!("cargo:warning=rc.exe not found; the executable keeps the default icon");
        return;
    };
    let Ok(out) = std::env::var("OUT_DIR") else {
        return;
    };
    let resource = PathBuf::from(out).join("rusk.res");
    let compiled = Command::new(rc)
        .arg("/nologo")
        .arg("/fo")
        .arg(&resource)
        .arg("rusk.rc")
        .status()
        .is_ok_and(|status| status.success());
    if !compiled {
        println!("cargo:warning=rusk.rc failed to compile; the executable keeps the default icon");
        return;
    }
    println!("cargo:rustc-link-arg={}", resource.display());
}

/// Locate the newest `rc.exe` in a Windows SDK installation.
fn find_rc() -> Option<PathBuf> {
    let kits = std::env::var_os("ProgramFiles(x86)")?;
    let bin = PathBuf::from(kits)
        .join("Windows Kits")
        .join("10")
        .join("bin");
    let mut versions: Vec<PathBuf> = std::fs::read_dir(bin)
        .ok()?
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|version| {
            version.join("x64").join("rc.exe").is_file()
                || version.join("x86").join("rc.exe").is_file()
        })
        .collect();
    versions.sort();
    let version = versions.pop()?;
    let arch = if version.join("x64").join("rc.exe").is_file() {
        "x64"
    } else {
        "x86"
    };
    Some(version.join(arch).join("rc.exe"))
}
