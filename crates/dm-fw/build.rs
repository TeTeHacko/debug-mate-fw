//! Linker scripts of esp-hal, and the firmware version for the app descriptor.
use std::process::Command;

fn main() {
    println!("cargo:rustc-link-arg=-Tlinkall.x");

    // Same source as the C build's PROJECT_VER: `git describe` — from DM_FW_VERSION when set
    // (tools/rust.sh runs git on the host), else here; without either, the crate version.
    println!("cargo:rerun-if-env-changed=DM_FW_VERSION");
    let version = std::env::var("DM_FW_VERSION")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(git_describe)
        .unwrap_or_else(|| format!("{}-rust", env!("CARGO_PKG_VERSION")));
    println!("cargo:rustc-env=DM_FW_VERSION={version}");
    println!("cargo:rerun-if-changed=../../.git/HEAD");
    println!("cargo:rerun-if-changed=../../.git/index");
}

fn git_describe() -> Option<String> {
    Command::new("git")
        .args(["describe", "--tags", "--dirty", "--always"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}
