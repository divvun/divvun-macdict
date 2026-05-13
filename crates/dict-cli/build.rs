fn main() {
    // DCS* exports live in CoreServices.framework; CFString/CFURL helpers in CoreFoundation.
    // Both are macOS-only, so guard accordingly.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rustc-link-lib=framework=CoreServices");
        println!("cargo:rustc-link-lib=framework=CoreFoundation");
    }
}
