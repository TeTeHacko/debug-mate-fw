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
    // The commit (the settings' About row): DM_FW_COMMIT, else git; empty when neither knows.
    println!("cargo:rerun-if-env-changed=DM_FW_COMMIT");
    let commit = std::env::var("DM_FW_COMMIT")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| git(&["rev-parse", "--short=7", "HEAD"]))
        .unwrap_or_default();
    println!("cargo:rustc-env=DM_FW_COMMIT={commit}");
    // The hardware layer's version, from the lock file (the About row).
    println!("cargo:rerun-if-changed=../../Cargo.lock");
    let hal = std::fs::read_to_string("../../Cargo.lock")
        .ok()
        .and_then(|lock| {
            let key = "\nname = \"esp-hal\"\nversion = \"";
            let at = lock.find(key)? + key.len();
            let v = &lock[at..];
            Some(format!("esp-hal {}", &v[..v.find('"')?]))
        })
        .unwrap_or_else(|| "esp-hal".to_owned());
    println!("cargo:rustc-env=DM_FW_HAL={hal}");
    println!("cargo:rerun-if-changed=../../.git/HEAD");
    println!("cargo:rerun-if-changed=../../.git/index");
}

fn git_describe() -> Option<String> {
    git(&["describe", "--tags", "--dirty", "--always"])
}

fn git(args: &[&str]) -> Option<String> {
    Command::new("git")
        .args(args)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}
