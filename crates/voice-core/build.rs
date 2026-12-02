fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rustc-link-arg=-fapple-link-rtlib");
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rustc-link-arg=/STACK:8388608");
        // The pinned sys binding omits the Vulkan SDK import-library directory.
        // Emit it here too, so independent core tests and downstream binaries
        // do not rely on the desktop shell's build script.
        println!("cargo:rerun-if-env-changed=VULKAN_SDK");
        if std::env::var_os("CARGO_FEATURE_VULKAN").is_some()
            && let Some(sdk) = std::env::var_os("VULKAN_SDK")
        {
            println!(
                "cargo:rustc-link-search=native={}",
                std::path::PathBuf::from(sdk).join("Lib").display()
            );
        }
    }
}
