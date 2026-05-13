fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        // CoreServices.framework provides the IDX* trie-building APIs we link
        // against from `keytext_index.rs`. Always present on macOS.
        println!("cargo:rustc-link-lib=framework=CoreServices");
    }
}
