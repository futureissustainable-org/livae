// Embeds the exe icon and the version details (livae.rc) when building for Windows, with windres (GNU) or rc.exe (MSVC).
fn main() {
    println!("cargo:rerun-if-changed=livae.rc");
    println!("cargo:rerun-if-changed=../../assets/livae.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let version = ["MAJOR", "MINOR", "PATCH"].map(|part| format!("{part}={}", std::env::var(format!("CARGO_PKG_VERSION_{part}")).expect("cargo sets it")));
        embed_resource::compile("livae.rc", version).manifest_optional().expect("exe icon and version details");
    }
}
