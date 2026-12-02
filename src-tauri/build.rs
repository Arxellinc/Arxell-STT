fn main() {
    // The recognizer needs between 1 and 2 MiB of stack (a 1 MiB stack
    // overflows with STATUS_STACK_OVERFLOW on real Windows hardware).
    // Windows main threads reserve only 1 MiB by default, so raise the PE
    // reserve for this crate's binaries, examples and tests. Engine worker
    // threads also set an explicit stack at their spawn sites.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        // rustc invokes Apple Clang with -nodefaultlibs, omitting libclang_rt.osx.a
        // needed by @available(...) checks (__isPlatformVersionAtLeast) in ggml-metal
        // when MACOSX_DEPLOYMENT_TARGET is older than the runner SDK.
        println!("cargo:rustc-link-arg=-fapple-link-rtlib");
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rustc-link-arg=/STACK:8388608");
        // The native CMake build finds Vulkan, but the pinned Rust binding
        // emits vulkan-1 without its SDK search directory. Final binaries,
        // examples and tests must resolve the import library too.
        println!("cargo:rerun-if-env-changed=VULKAN_SDK");
        if let Some(sdk) = std::env::var_os("VULKAN_SDK") {
            let lib = std::path::PathBuf::from(sdk).join("Lib");
            assert!(
                lib.join("vulkan-1.lib").is_file(),
                "VULKAN_SDK must contain Lib/vulkan-1.lib for Windows x64 builds"
            );
            println!("cargo:rustc-link-search=native={}", lib.display());
        }
    }
    tauri_build::build()
}
