//! Sets the `free_unix` cfg for the crate.

use std::env;

fn main() {
    // `free_unix`: Linux and the BSDs, the systems with X11 and Wayland. That is unix without
    // Apple's systems and Android. Cargo.toml selects the X11 and Wayland dependencies with the
    // same condition, written out, as it cannot use a name set here.
    println!("cargo::rustc-check-cfg=cfg(free_unix)");
    let unix = env::var_os("CARGO_CFG_UNIX").is_some();
    let os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if unix && !matches!(os.as_str(), "macos" | "ios" | "android") {
        println!("cargo::rustc-cfg=free_unix");
    }
    println!("cargo::rerun-if-changed=build.rs");
}
