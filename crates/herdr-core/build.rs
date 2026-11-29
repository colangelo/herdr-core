fn main() {
    println!("cargo:rerun-if-changed=../../distribution/macos-Info.plist");
    println!("cargo:rerun-if-changed=../../distribution/macos-identity");
    // KEY=VALUE lines; the same file is sourced by mac-bundle and mac-sign.
    let identity: Vec<(&str, &str)> = include_str!("../../distribution/macos-identity")
        .lines()
        .filter(|line| !line.starts_with('#'))
        .filter_map(|line| line.split_once('='))
        .map(|(key, value)| (key, value.trim_matches('"')))
        .collect();
    for (key, value) in &identity {
        println!("cargo:rustc-env={key}={value}");
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    let value = |key| identity.iter().find(|(k, _)| *k == key).map(|(_, v)| *v).unwrap();
    let plist = include_str!("../../distribution/macos-Info.plist")
        .replace("@VERSION@", &std::env::var("CARGO_PKG_VERSION").unwrap())
        .replace("@IDENTIFIER@", value("HC_MACOS_IDENTIFIER"))
        .replace("@NAME@", value("HC_MACOS_NAME"));
    let path = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("Info.plist");
    std::fs::write(&path, plist).unwrap();
    // Separate arguments preserve paths containing spaces.
    for arg in ["-sectcreate", "__TEXT", "__info_plist"] {
        println!("cargo:rustc-link-arg-bin=herdr-core=-Wl,{arg}");
    }
    println!("cargo:rustc-link-arg-bin=herdr-core={}", path.display());
}
