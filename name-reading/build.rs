use std::env;

fn main() {
    println!("cargo:rustc-check-cfg=cfg(macos_shared_ipadic)");
    println!("cargo:rerun-if-env-changed=RUNE_MACOS_RESOURCES_DIR");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos")
        && env::var_os("RUNE_MACOS_RESOURCES_DIR").is_some_and(|v| !v.is_empty())
    {
        println!("cargo:rustc-cfg=macos_shared_ipadic");
    }
}
