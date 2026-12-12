fn build_version_code() -> u16 {
    let manifest = std::fs::read_to_string("Cargo.toml").expect("reading Cargo.toml");
    let mut in_still_metadata = false;
    for line in manifest.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_still_metadata = line == "[package.metadata.still]";
            continue;
        }
        if in_still_metadata && line.starts_with("build-version-code") {
            return line
                .split_once('=')
                .expect("build-version-code value")
                .1
                .trim()
                .parse()
                .expect("build-version-code must be a 16-bit integer");
        }
    }
    panic!("[package.metadata.still] build-version-code is required");
}

fn main() {
    println!("cargo:rerun-if-changed=Cargo.toml");
    let build_code = build_version_code();
    println!("cargo:rustc-env=STILL_BUILD_VERSION_CODE={build_code}");

    // Windows: embed the app icon and version info into Still.exe.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let version = std::env::var("CARGO_PKG_VERSION").expect("Cargo package version");
        let mut parts = version
            .split('.')
            .map(|n| n.parse::<u16>().expect("numeric package version"));
        let major = parts.next().expect("major version");
        let minor = parts.next().expect("minor version");
        let patch = parts.next().expect("patch version");
        let packed_version = (u64::from(major) << 48)
            | (u64::from(minor) << 32)
            | (u64::from(patch) << 16)
            | u64::from(build_code);
        let display_version = format!("{version}.{build_code}");
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/Still.ico")
            .set("FileDescription", "Still - System Care")
            .set("ProductName", "Still")
            .set("FileVersion", &display_version)
            .set("ProductVersion", &display_version)
            .set_version_info(winresource::VersionInfo::FILEVERSION, packed_version)
            .set_version_info(winresource::VersionInfo::PRODUCTVERSION, packed_version);
        res.compile().expect("embedding Windows icon");
    }
    println!("cargo:rerun-if-changed=assets/Still.ico");
}
