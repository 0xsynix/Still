use image::{imageops::FilterType, DynamicImage, ImageFormat};
use std::{
    env,
    error::Error,
    fs,
    fs::File,
    io::{Cursor, Read, Write},
    path::{Path, PathBuf},
    process::{Command, ExitCode},
};
use zip::{write::SimpleFileOptions, CompressionMethod, ZipWriter};

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("release packager: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .ok_or("release packager must live under tools/release_packager")?
        .to_path_buf();
    let args: Vec<String> = env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("release") if args.len() == 4 => {
            validate_tag(&root)?;
            let target = &args[1];
            let asset = &args[2];
            let run_tests = args[3].parse::<bool>()?;
            if target.contains("linux") {
                install_linux_dependencies()?;
            }
            if run_tests {
                run_cargo("test", target, &root)?;
            }
            run_cargo("build", target, &root)?;
            package(&root, target, asset)
        }
        Some("validate-tag") => validate_tag(&root),
        _ => Err(
            "usage: still-release-packager release <target> <asset> <run-tests> | validate-tag"
                .into(),
        ),
    }
}

fn install_linux_dependencies() -> Result<(), Box<dyn Error>> {
    run_program("sudo", &["apt-get", "update"])?;
    run_program(
        "sudo",
        &[
            "apt-get",
            "install",
            "-y",
            "pkg-config",
            "libxkbcommon-dev",
            "libwayland-dev",
            "libx11-dev",
            "libvulkan-dev",
        ],
    )
}

fn run_program(program: &str, args: &[&str]) -> Result<(), Box<dyn Error>> {
    let status = Command::new(program).args(args).status()?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{program} {:?} failed ({status})", args).into())
    }
}

fn run_cargo(command: &str, target: &str, root: &Path) -> Result<(), Box<dyn Error>> {
    let status = Command::new("cargo")
        .arg(command)
        .arg("--release")
        .arg("--target")
        .arg(target)
        .current_dir(root)
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("cargo {command} failed for {target} ({status})").into())
    }
}

fn release_metadata(root: &Path) -> Result<(String, u16), Box<dyn Error>> {
    let manifest = fs::read_to_string(root.join("Cargo.toml"))?;
    let mut in_package = false;
    let mut in_still_metadata = false;
    let mut version = None;
    let mut build_code = None;
    for line in manifest.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_package = line == "[package]";
            in_still_metadata = line == "[package.metadata.still]";
            continue;
        }
        if in_package && line.starts_with("version") {
            version = Some(
                line.split_once('=')
                    .ok_or("invalid package version")?
                    .1
                    .trim()
                    .trim_matches('"')
                    .to_owned(),
            );
        }
        if in_still_metadata && line.starts_with("build-version-code") {
            build_code = Some(
                line.split_once('=')
                    .ok_or("invalid build version code")?
                    .1
                    .trim()
                    .parse::<u16>()?,
            );
        }
    }
    Ok((
        version.ok_or("Cargo.toml is missing package version")?,
        build_code.ok_or("Cargo.toml is missing build-version-code")?,
    ))
}

fn validate_tag(root: &Path) -> Result<(), Box<dyn Error>> {
    let tag = env::var("GITHUB_REF_NAME").unwrap_or_default();
    if !tag.starts_with('v') {
        return Ok(());
    }
    let (version, _) = release_metadata(root)?;
    if tag == format!("v{version}") {
        Ok(())
    } else {
        Err(format!("release tag {tag} does not match Cargo.toml version {version}").into())
    }
}

fn package(root: &Path, target: &str, asset: &str) -> Result<(), Box<dyn Error>> {
    let release_dir = root.join("target").join(target).join("release");
    let binary_name = if target.contains("windows") {
        "Still.exe"
    } else {
        "Still"
    };
    let binary = release_dir.join(binary_name);
    let dist = root.join("dist");
    fs::create_dir_all(&dist)?;
    let updater_asset = dist.join(asset);
    fs::copy(&binary, &updater_asset)?;
    set_executable(&updater_asset)?;

    if target.contains("linux") {
        fs::copy(root.join("assets/Still.png"), dist.join("Still.png"))?;
    } else if target.contains("apple-darwin") {
        package_macos_app(root, &binary, &dist, asset)?;
    }
    Ok(())
}

#[cfg(unix)]
fn set_executable(path: &Path) -> Result<(), Box<dyn Error>> {
    use std::os::unix::fs::PermissionsExt;
    let mut permissions = fs::metadata(path)?.permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions)?;
    Ok(())
}

#[cfg(not(unix))]
fn set_executable(_path: &Path) -> Result<(), Box<dyn Error>> {
    Ok(())
}

fn package_macos_app(
    root: &Path,
    binary: &Path,
    dist: &Path,
    asset: &str,
) -> Result<(), Box<dyn Error>> {
    let app = dist.join("Still.app");
    if app.exists() {
        fs::remove_dir_all(&app)?;
    }
    let macos = app.join("Contents/MacOS");
    let resources = app.join("Contents/Resources");
    fs::create_dir_all(&macos)?;
    fs::create_dir_all(&resources)?;
    let app_binary = macos.join("Still");
    fs::copy(binary, &app_binary)?;
    set_executable(&app_binary)?;
    write_icns(
        &root.join("assets/Still.png"),
        &resources.join("Still.icns"),
    )?;

    let (version, build_code) = release_metadata(root)?;
    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleName</key><string>Still</string>
<key>CFBundleDisplayName</key><string>Still</string>
<key>CFBundleIdentifier</key><string>io.github.syrrnight.still</string>
<key>CFBundleExecutable</key><string>Still</string>
<key>CFBundleIconFile</key><string>Still.icns</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>{version}</string>
<key>CFBundleVersion</key><string>{build_code}</string>
<key>LSMinimumSystemVersion</key><string>11.0</string>
<key>NSHighResolutionCapable</key><true/>
</dict></plist>
"#
    );
    fs::write(app.join("Contents/Info.plist"), plist)?;

    let archive = dist.join(format!("{asset}.app.zip"));
    zip_directory(&app, &archive)?;
    fs::remove_dir_all(app)?;
    Ok(())
}

fn write_icns(source: &Path, destination: &Path) -> Result<(), Box<dyn Error>> {
    let original = image::open(source)?.to_rgba8();
    let mut contents = Vec::new();
    contents.extend_from_slice(b"icns");
    contents.extend_from_slice(&0_u32.to_be_bytes());
    for (size, kind) in [
        (128, *b"ic07"),
        (256, *b"ic08"),
        (512, *b"ic09"),
        (1024, *b"ic10"),
    ] {
        let resized = image::imageops::resize(&original, size, size, FilterType::Lanczos3);
        let mut cursor = Cursor::new(Vec::new());
        DynamicImage::ImageRgba8(resized).write_to(&mut cursor, ImageFormat::Png)?;
        let png = cursor.into_inner();
        contents.extend_from_slice(&kind);
        contents.extend_from_slice(&u32::try_from(png.len() + 8)?.to_be_bytes());
        contents.extend_from_slice(&png);
    }
    let total_size = u32::try_from(contents.len())?;
    contents[4..8].copy_from_slice(&total_size.to_be_bytes());
    fs::write(destination, contents)?;
    Ok(())
}

fn zip_directory(root: &Path, destination: &Path) -> Result<(), Box<dyn Error>> {
    let mut zip = ZipWriter::new(File::create(destination)?);
    add_files_to_zip(root, root, &mut zip)?;
    zip.finish()?;
    Ok(())
}

fn add_files_to_zip(
    root: &Path,
    directory: &Path,
    zip: &mut ZipWriter<File>,
) -> Result<(), Box<dyn Error>> {
    let mut entries = fs::read_dir(directory)?.collect::<Result<Vec<_>, _>>()?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        if path.is_dir() {
            add_files_to_zip(root, &path, zip)?;
        } else {
            let relative = path
                .strip_prefix(root)?
                .to_string_lossy()
                .replace('\\', "/");
            let name = format!("Still.app/{relative}");
            let mode = if path.ends_with("Contents/MacOS/Still") {
                0o755
            } else {
                0o644
            };
            let options = SimpleFileOptions::default()
                .compression_method(CompressionMethod::Deflated)
                .unix_permissions(mode);
            zip.start_file(name, options)?;
            let mut file = File::open(path)?;
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes)?;
            zip.write_all(&bytes)?;
        }
    }
    Ok(())
}
