fn main() {
    #[cfg(target_os = "macos")]
    {
        println!("cargo:rustc-link-lib=framework=ApplicationServices");
        println!("cargo:rustc-link-lib=framework=CoreGraphics");
        println!("cargo:rustc-link-lib=framework=CoreFoundation");
        println!("cargo:rustc-link-lib=framework=CoreBluetooth");
        println!("cargo:rustc-link-lib=framework=Foundation");
        println!("cargo:rustc-link-lib=framework=AppKit");
        println!("cargo:rerun-if-changed=src/ble_macos.m");
        println!("cargo:rerun-if-changed=src/clipboard_macos.m");

        cc::Build::new()
            .file("src/ble_macos.m")
            .flag("-fobjc-arc")
            .compile("ble_macos");

        cc::Build::new()
            .file("src/clipboard_macos.m")
            .flag("-fobjc-arc")
            .compile("clipboard_macos");
    }
    tauri_build::build()
}
