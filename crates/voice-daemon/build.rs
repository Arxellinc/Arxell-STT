fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rustc-link-arg=-fapple-link-rtlib");
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rustc-link-arg=/STACK:8388608");
        println!("cargo:rerun-if-env-changed=VULKAN_SDK");
        // Workspace feature unification may enable core Vulkan through the
        // desktop even when this package's own `vulkan` feature is off.
        if let Some(sdk) = std::env::var_os("VULKAN_SDK") {
            println!(
                "cargo:rustc-link-search=native={}",
                std::path::PathBuf::from(sdk).join("Lib").display()
            );
        }
    }
}
