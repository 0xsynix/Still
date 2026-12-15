//! In-app updater backed by GitHub Releases.
//! A release qualifies when its tag (e.g. `v1.2.0`) is newer than this build and it has the
//! asset for this platform (see `ASSET`). The binary is downloaded over HTTPS, size- and
//! header-checked, swapped in place with `self-replace`, and the app restarts.

use std::io::Write;

pub const REPO: &str = "syrrnight/Still";
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
pub const BUILD_VERSION_CODE: &str = env!("STILL_BUILD_VERSION_CODE");
/// Release asset for this platform; the CI workflow uploads one per target.
pub const ASSET: &str = if cfg!(windows) { "Still.exe" }
    else if cfg!(all(target_os = "macos", target_arch = "aarch64")) { "Still-macos-arm64" }
    else if cfg!(target_os = "macos") { "Still-macos-x64" }
    else if cfg!(target_arch = "aarch64") { "Still-linux-arm64" }
    else { "Still-linux-x64" };
const MAX_SIZE: u64 = 200 * 1024 * 1024;

/// File header of a native executable for this OS (PE, Mach-O 64, ELF).
fn looks_native(bytes: &[u8]) -> bool {
    if cfg!(windows) { bytes.starts_with(b"MZ") }
    else if cfg!(target_os = "macos") { bytes.starts_with(&[0xCF, 0xFA, 0xED, 0xFE]) }
    else { bytes.starts_with(b"\x7FELF") }
}

#[derive(Clone, Debug)]
pub struct Release {
    pub version: String,
    pub notes: String,
    url: String,
    size: u64,
}

fn agent() -> String {
    format!("Still-Updater/{CURRENT}")
}

/// Newest release, if it is newer than this build. `Ok(None)` means up to date.
pub fn check() -> Result<Option<Release>, String> {
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let mut resp = match ureq::get(&url).header("User-Agent", agent()).header("Accept", "application/vnd.github+json").call() {
        Ok(r) => r,
        Err(ureq::Error::StatusCode(404)) => return Ok(None), // no releases published yet
        Err(e) => return Err(format!("Couldn't reach GitHub ({e}).")),
    };
    let body = resp.body_mut().read_to_string().map_err(|e| e.to_string())?;
    parse_latest(&body, CURRENT)
}

fn parse_latest(json: &str, current: &str) -> Result<Option<Release>, String> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| format!("Unexpected reply from GitHub ({e})."))?;
    let tag = v["tag_name"].as_str().unwrap_or_default();
    let (Ok(latest), Ok(cur)) = (semver::Version::parse(tag.trim_start_matches('v')), semver::Version::parse(current)) else {
        return Err(format!("Release tag \"{tag}\" isn't a version number."));
    };
    if latest <= cur { return Ok(None); }
    let asset = v["assets"].as_array().into_iter().flatten().find(|a| a["name"].as_str() == Some(ASSET))
        .ok_or_else(|| format!("Release {tag} has no {ASSET} attached."))?;
    Ok(Some(Release {
        version: latest.to_string(),
        notes: v["body"].as_str().unwrap_or_default().trim().to_string(),
        url: asset["browser_download_url"].as_str().unwrap_or_default().to_string(),
        size: asset["size"].as_u64().unwrap_or(0),
    }))
}

/// Writes the downloaded program to a temp file that did not exist before. `create_new` fails
/// rather than open an existing file or follow a link planted at that name, which matters in
/// the shared `/tmp` on Linux and macOS. The file is created executable by its owner only.
fn write_new_temp(version: &str, bytes: &[u8]) -> Result<std::path::PathBuf, String> {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
    let mut last_error = String::new();
    for attempt in 0..8u32 {
        let tmp = std::env::temp_dir().join(format!("Still-{version}-{}-{nanos}-{attempt}-{ASSET}", std::process::id()));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o700);
        }
        match options.open(&tmp) {
            Ok(mut f) => {
                if let Err(e) = f.write_all(&bytes).and_then(|()| f.sync_all()) {
                    drop(f);
                    let _ = std::fs::remove_file(&tmp);
                    return Err(format!("Couldn't save the download ({e})."));
                }
                return Ok(tmp);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => last_error = e.to_string(),
            Err(e) => return Err(format!("Couldn't save the download ({e}).")),
        }
    }
    Err(format!("Couldn't save the download ({last_error})."))
}

/// Downloads the release, replaces the running exe, and starts the new one.
/// On success the caller should exit immediately.
pub fn install(r: &Release) -> Result<(), String> {
    if !r.url.starts_with("https://github.com/") && !r.url.starts_with("https://objects.githubusercontent.com/") {
        return Err("Refusing to download from an unexpected address.".into());
    }
    let resp = ureq::get(&r.url).header("User-Agent", agent()).call().map_err(|e| format!("Download failed ({e})."))?;
    let bytes = resp.into_body().into_with_config().limit(MAX_SIZE).read_to_vec().map_err(|e| format!("Download failed ({e})."))?;
    if (r.size != 0 && bytes.len() as u64 != r.size) || !looks_native(&bytes) {
        return Err("The download was incomplete or isn't a program for this computer.".into());
    }
    let tmp = write_new_temp(&r.version, &bytes)?;
    let swapped = self_replace::self_replace(&tmp).map_err(|e| format!("Couldn't replace Still.exe ({e})."));
    let _ = std::fs::remove_file(&tmp);
    swapped?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    std::process::Command::new(exe).spawn().map_err(|e| format!("Updated, but couldn't restart ({e}). Open Still again."))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn rel() -> String {
        format!(r#"{{"tag_name":"v1.2.0","body":"Faster scans","assets":[{{"name":"Other.zip","size":1}},{{"name":"{ASSET}","size":1234,"browser_download_url":"https://github.com/syrrnight/Still/releases/download/v1.2.0/{ASSET}"}}]}}"#)
    }

    #[test]
    fn newer_release_is_offered() {
        let r = parse_latest(&rel(), "1.0.0").unwrap().unwrap();
        assert_eq!(r.version, "1.2.0");
        assert_eq!(r.size, 1234);
        assert_eq!(r.notes, "Faster scans");
    }

    #[test]
    fn same_or_older_is_up_to_date() {
        assert!(parse_latest(&rel(), "1.2.0").unwrap().is_none());
        assert!(parse_latest(&rel(), "2.0.0").unwrap().is_none());
    }

    #[test]
    fn temp_download_is_always_a_new_file() {
        let a = write_new_temp("0.0.0-test", b"one").unwrap();
        let b = write_new_temp("0.0.0-test", b"two").unwrap();
        assert_ne!(a, b);
        assert_eq!(std::fs::read(&a).unwrap(), b"one");
        assert_eq!(std::fs::read(&b).unwrap(), b"two");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&a).unwrap().permissions().mode() & 0o777, 0o700);
        }
        let _ = std::fs::remove_file(a);
        let _ = std::fs::remove_file(b);
    }

    #[test]
    fn missing_asset_or_bad_tag_is_an_error() {
        assert!(parse_latest(r#"{"tag_name":"v9.0.0","assets":[]}"#, "1.0.0").is_err());
        assert!(parse_latest(r#"{"tag_name":"nightly","assets":[]}"#, "1.0.0").is_err());
    }
}
