fn main() {
    // Library test binaries also link native dialogs, whose TaskDialogIndirect
    // import requires Common Controls v6 before the Rust test harness can start.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
        let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("windows-common-controls.manifest");
        println!("cargo:rerun-if-changed={}", manifest.display());
        println!("cargo:rustc-link-arg=/MANIFESTINPUT:{}", manifest.display());
        // Tauri already embeds resource 1 in application binaries. Keep that
        // manifest authoritative while library test executables receive ID 1.
        println!("cargo:rustc-link-arg-bin=runory=/MANIFEST:EMBED,ID=2");
        println!("cargo:rustc-link-arg-bin=runory-plugin=/MANIFEST:EMBED,ID=2");
        // Work around Rust #165915: tauri-plugin-stronghold pulls in
        // windows_x86_64_msvc@0.36.1 whose bundled windows.lib maps
        // WaitOnAddress / WakeByAddressSingle / WakeByAddressAll to
        // vertdll.dll (VBS enclave runtime), causing an immediate 0xC0000005
        // crash at startup on Windows 11. Linking synchronization.lib before
        // transitive dependency import libraries forces resolution to
        // api-ms-win-core-synch-l1-2-0.dll.
        if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
            println!("cargo:rustc-link-arg=synchronization.lib");
        }
        println!("cargo:rustc-link-lib=synchronization");
    }
    println!("cargo:rerun-if-env-changed=RUNORY_POLICY_VERIFYING_KEY_BASE64");
    println!("cargo:rerun-if-env-changed=RUNORY_POLICY_VERIFYING_KEYS_JSON");
    tauri_build::build()
}
