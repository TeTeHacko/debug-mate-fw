//! The linker script, and the version for the banner's FW-ID (`CONSOLE_VERSION`, as the C build).
fn main() {
    let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
    println!("cargo:rustc-link-search={dir}");
    println!("cargo:rustc-link-arg-bin=xiao-console-rs=-Tlink.ld");
    println!("cargo:rerun-if-changed=link.ld");
    println!("cargo:rerun-if-env-changed=CONSOLE_VERSION");
    let v = std::env::var("CONSOLE_VERSION").unwrap_or_else(|_| "dev".into());
    println!("cargo:rustc-env=CONSOLE_VERSION={v}");
}
