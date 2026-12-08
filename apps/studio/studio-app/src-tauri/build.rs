fn main() {
    tauri_build::build();
    // The standalone desktop build embeds the UI with custom-protocol and
    // therefore skips Tauri's dev-only embedded Info.plist.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos")
        && std::env::var_os("CARGO_FEATURE_CUSTOM_PROTOCOL").is_some()
        && std::env::var("PROFILE").as_deref() == Ok("debug")
    {
        println!("cargo:rerun-if-changed=Info.plist");
        println!(
            "cargo:rustc-link-arg-bin=studio-app=-Wl,-sectcreate,__TEXT,__info_plist,{}/Info.plist",
            env!("CARGO_MANIFEST_DIR")
        );
    }
}
