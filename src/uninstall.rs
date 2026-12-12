//! App uninstaller in the Revo style: run the app's own uninstaller, then find what it left behind,
//! back that up, and only then delete it on the supported desktop platforms.

#![cfg_attr(not(windows), allow(dead_code, unused_imports))]
use crate::engine::{self, Ctx};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct AppEntry {
    pub name: String,
    pub publisher: String,
    pub version: String,
    pub uninstall: String,
    pub location: String,
    /// Registry path of the Uninstall key (under HKLM or HKCU), used to detect leftovers.
    pub key: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind { Dir, Reg }

#[derive(Clone, Debug)]
pub struct Leftover {
    pub kind: Kind,
    /// Folder path, or `HKCU\...` / `HKLM\...` registry key.
    pub path: String,
    pub bytes: u64,
    pub selected: bool,
}

#[derive(Clone, Debug)]
pub struct BackupInfo {
    pub dir: PathBuf,
    pub app: String,
    pub created: String,
    pub entries: usize,
}

const MAX_BACKUP: u64 = 2 << 30; // 2 GiB per uninstall; above that nothing is deleted
const GENERIC: &[&str] = &[
    "microsoft", "windows", "google", "common", "shared", "programs", "packages", "data", "temp", "cache",
    "update", "updates", "setup", "apps", "app", "tools", "system", "drivers", "software", "files", "local",
    "roaming", "intel", "nvidia", "amd", "adobe", "mozilla", "apple", "oracle", "java", "python", "node",
];

fn alnum(s: &str) -> String { s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect() }

/// "Foo Bar (x64) 1.2.3" -> "Foo Bar"
fn clean_name(name: &str) -> String {
    let base = name.split('(').next().unwrap_or(name);
    let mut words: Vec<&str> = base.split_whitespace().collect();
    while words.last().is_some_and(|w| w.chars().next().is_some_and(|c| c.is_ascii_digit() || c == 'v')) && words.len() > 1 {
        words.pop();
    }
    words.join(" ")
}

fn usable(n: &str) -> bool { n.len() >= 4 && !GENERIC.contains(&n) }

pub fn backups_root() -> PathBuf { engine::log_root().with_file_name("Backups") }

/// Copies individual files into a new backup folder (restorable from the Backups list).
pub fn backup_files(label: &str, paths: &[String]) -> Result<(), String> {
    let dir = backups_root().join(format!("{}-{label}", crate::sys::stamp()));
    std::fs::create_dir_all(&dir).map_err(|e| format!("Couldn't create the backup folder ({e})."))?;
    let mut entries = Vec::new();
    for (i, p) in paths.iter().enumerate() {
        let stored = format!("file{i}");
        std::fs::copy(p, dir.join(&stored)).map_err(|e| format!("Couldn't back up {p} ({e}); nothing was deleted."))?;
        entries.push(serde_json::json!({"kind": "file", "original": p, "stored": stored}));
    }
    let manifest = serde_json::json!({"app": label, "created": crate::sys::stamp(), "entries": entries});
    std::fs::write(dir.join("manifest.json"), manifest.to_string()).map_err(|e| format!("Couldn't write the backup manifest ({e})."))
}

#[cfg(not(windows))]
pub use unix::*;

#[cfg(not(windows))]
mod unix {
    use super::*;
    use std::collections::HashSet;
    use std::fs;

    fn output(program: &str, args: &[&str]) -> Option<String> {
        let out = engine::command(program).args(args).output().ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    }

    fn valid_id(id: &str) -> bool { !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || ".+-_:@".contains(c)) }

    #[cfg(target_os = "macos")]
    pub fn list_apps() -> Vec<AppEntry> {
        let mut apps = Vec::new();
        let roots = [PathBuf::from("/Applications"), crate::storage::home().join("Applications")];
        let mut seen = HashSet::new();
        for root in roots {
            let Ok(entries) = fs::read_dir(root) else { continue };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().is_none_or(|e| e != "app") || !entry.file_type().is_ok_and(|t| t.is_dir()) { continue; }
                let name = path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                if name.is_empty() || engine::is_protected_app(&name) { continue; }
                let plist = path.join("Contents/Info.plist").to_string_lossy().into_owned();
                let Some(id) = output("/usr/bin/plutil", &["-extract", "CFBundleIdentifier", "raw", "-o", "-", &plist]) else { continue };
                let id = id.trim().to_string();
                if !valid_id(&id) || !seen.insert(id.clone()) { continue; }
                let version = output("/usr/bin/plutil", &["-extract", "CFBundleShortVersionString", "raw", "-o", "-", &plist]).unwrap_or_default().trim().to_string();
                apps.push(AppEntry { name, publisher: String::new(), version, uninstall: "macOS application bundle".into(), location: path.to_string_lossy().into_owned(), key: format!("mac:{id}") });
            }
        }
        apps.sort_by_key(|a| a.name.to_lowercase());
        apps
    }

    #[cfg(target_os = "linux")]
    pub fn list_apps() -> Vec<AppEntry> {
        let mut apps = Vec::new();
        let mut seen = HashSet::new();
        if let Some(text) = output("flatpak", &["list", "--app", "--columns=application,name,version"]) {
            for line in text.lines() {
                let cols: Vec<&str> = line.split('\t').map(str::trim).collect();
                if cols.len() < 2 || !valid_id(cols[0]) || engine::is_protected_app(&format!("{} {}", cols[1], cols[0])) || !seen.insert(format!("flatpak:{}", cols[0])) { continue; }
                apps.push(AppEntry { name: cols[1].to_string(), publisher: "Flatpak".into(), version: cols.get(2).copied().unwrap_or_default().into(), uninstall: "Flatpak application".into(), location: String::new(), key: format!("flatpak:{}", cols[0]) });
            }
        }
        if let Some(text) = output("snap", &["list"]) {
            for line in text.lines().skip(1) {
                let cols: Vec<&str> = line.split_whitespace().collect();
                if cols.len() < 2 { continue; }
                let name = cols[0];
                if !valid_id(name) || linux_core_package(name) || engine::is_protected_app(name) || !seen.insert(format!("snap:{name}")) { continue; }
                apps.push(AppEntry { name: name.replace('-', " "), publisher: cols.get(3).copied().unwrap_or("Snap").into(), version: cols[1].into(), uninstall: "Snap package".into(), location: String::new(), key: format!("snap:{name}") });
            }
        }
        let manual: HashSet<String> = output("apt-mark", &["showmanual"]).into_iter().flat_map(|s| s.lines().map(|l| l.split(':').next().unwrap_or(l).trim().to_string()).collect::<Vec<_>>()).collect();
        if !manual.is_empty() {
            if let Some(text) = output("dpkg-query", &["-W", "-f=${binary:Package}\\t${Version}\\t${Maintainer}\\n"]) {
                for line in text.lines() {
                    let cols: Vec<&str> = line.split('\t').collect();
                    if cols.len() < 3 { continue; }
                    let package = cols[0].split(':').next().unwrap_or(cols[0]);
                    if !manual.contains(package) || !valid_id(package) || linux_core_package(package) || engine::is_protected_app(&format!("{package} {}", cols[2])) || !seen.insert(format!("apt:{package}")) { continue; }
                    apps.push(AppEntry { name: package.replace('-', " "), publisher: cols[2].trim().into(), version: cols[1].into(), uninstall: "APT package".into(), location: String::new(), key: format!("apt:{package}") });
                }
            }
        }
        if let Some(text) = output("pacman", &["-Qe"]) {
            for line in text.lines() {
                let mut cols = line.split_whitespace();
                let (Some(package), Some(version)) = (cols.next(), cols.next()) else { continue };
                if !valid_id(package) || linux_core_package(package) || engine::is_protected_app(package) || !seen.insert(format!("pacman:{package}")) { continue; }
                apps.push(AppEntry { name: package.replace('-', " "), publisher: "Pacman".into(), version: version.into(), uninstall: "Pacman package".into(), location: String::new(), key: format!("pacman:{package}") });
            }
        }
        let dnf_manual: HashSet<String> = output("dnf", &["--cacheonly", "repoquery", "--userinstalled", "--qf", "%{name}"])
            .into_iter().flat_map(|s| s.lines().map(|line| line.trim().to_string()).collect::<Vec<_>>()).collect();
        if !dnf_manual.is_empty() {
            if let Some(text) = output("rpm", &["-qa", "--qf", "%{NAME}\t%{VERSION}\t%{VENDOR}\n"]) {
                for line in text.lines() {
                    let cols: Vec<&str> = line.split('\t').collect();
                    if cols.len() < 3 { continue; }
                    let package = cols[0];
                    if !dnf_manual.contains(package) || !valid_id(package) || linux_core_package(package) || engine::is_protected_app(&format!("{package} {}", cols[2])) || !seen.insert(format!("dnf:{package}")) { continue; }
                    apps.push(AppEntry { name: package.replace('-', " "), publisher: cols[2].trim().into(), version: cols[1].into(), uninstall: "DNF package".into(), location: String::new(), key: format!("dnf:{package}") });
                }
            }
        }
        apps.sort_by_key(|a| a.name.to_lowercase());
        apps
    }

    #[cfg(target_os = "linux")]
    fn linux_core_package(name: &str) -> bool {
        let n = name.to_ascii_lowercase();
        ["lib", "linux-", "kernel", "glibc", "systemd", "ubuntu-", "fedora-", "gnome-", "gir1.2-", "python3-", "gstreamer", "mesa", "xserver", "pulseaudio", "wireplumber", "bluez", "network-manager", "networkmanager", "accountsservice", "udev", "dbus", "alsa", "firmware", "grub", "initramfs", "apt", "dpkg", "dnf", "rpm", "snapd", "flatpak", "sudo", "polkit", "openssh", "ca-certificates", "coreutils", "bash", "selinux-policy"]
            .iter().any(|prefix| n.starts_with(prefix)) || ["core", "bare", "gtk-common-themes"].contains(&n.as_str())
    }

    pub fn run_uninstaller(app: &AppEntry) -> Result<(), String> {
        let (manager, package) = app.key.split_once(':').ok_or_else(|| "The app entry is invalid.".to_string())?;
        if !valid_id(package) { return Err("The package identifier failed its safety check.".into()); }
        #[cfg(target_os = "macos")]
        if manager == "mac" {
            let path = PathBuf::from(&app.location);
            let home_apps = crate::storage::home().join("Applications");
            if path.extension().is_none_or(|e| e != "app") || !(engine::is_within(&path, Path::new("/Applications")) || engine::is_within(&path, &home_apps)) || !engine::is_safe_path(&Ctx::new(false), &path) {
                return Err("The application bundle failed its safety check.".into());
            }
            return fs::remove_dir_all(&path).map_err(|e| format!("Couldn't remove {}: {e}", path.display()));
        }
        #[cfg(target_os = "linux")]
        {
            let (program, args, privileged): (&str, Vec<String>, bool) = match manager {
                "flatpak" => ("flatpak", vec!["uninstall".into(), "--assumeyes".into(), package.into()], false),
                "snap" => ("snap", vec!["remove".into(), package.into()], true),
                "apt" if manual_package(package) => ("apt-get", vec!["remove".into(), "--assume-yes".into(), package.into()], true),
                "pacman" => ("pacman", vec!["-R".into(), "--noconfirm".into(), package.into()], true),
                "dnf" => ("dnf", vec!["remove".into(), "--assumeyes".into(), package.into()], true),
                _ => return Err("This package manager isn't supported.".into()),
            };
            let mut cmd = if privileged {
                let mut command = engine::command("pkexec");
                command.arg(program);
                command
            } else { engine::command(program) };
            let output = cmd.args(&args).output().map_err(|e| format!("Couldn't start {manager}: {e}"))?;
            return if output.status.success() { Ok(()) } else {
                let detail = String::from_utf8_lossy(&output.stderr).trim().to_string();
                Err(if detail.is_empty() { format!("{manager} exited with code {:?}.", output.status.code()) } else { detail })
            };
        }
        #[allow(unreachable_code)]
        Err("This app entry doesn't match the current platform.".into())
    }

    #[cfg(target_os = "linux")]
    fn manual_package(package: &str) -> bool {
        output("apt-mark", &["showmanual"]).is_some_and(|list| list.lines().any(|line| line.split(':').next().unwrap_or(line).trim() == package))
    }

    pub fn find_leftovers(ctx: &Ctx, app: &AppEntry) -> Vec<Leftover> {
        let Some((manager, package)) = app.key.split_once(':') else { return Vec::new() };
        let mut candidates: Vec<(PathBuf, bool)> = Vec::new();
        let h = crate::storage::home();
        let slug = clean_name(&app.name).to_lowercase().replace([' ', '-'], "");
        if slug.len() < 4 { return Vec::new(); }
        #[cfg(target_os = "macos")]
        if manager == "mac" {
            let library = h.join("Library");
            candidates.extend([
                (library.join("Application Support").join(package), false),
                (library.join("Caches").join(package), true),
                (library.join("Containers").join(package), false),
                (library.join("Saved Application State").join(format!("{package}.savedState")), false),
            ]);
        }
        #[cfg(target_os = "linux")]
        {
            candidates.extend([
                (h.join(".config").join(&slug), false),
                (h.join(".cache").join(&slug), true),
                (h.join(".local/share").join(&slug), false),
                (h.join(".local/state").join(&slug), false),
            ]);
            match manager {
                "flatpak" => candidates.push((h.join(".var/app").join(package), false)),
                "snap" => candidates.push((h.join("snap").join(package), false)),
                _ => {}
            }
        }
        let mut out = Vec::new();
        for (path, cache) in candidates {
            let Ok(meta) = fs::symlink_metadata(&path) else { continue };
            if !meta.is_dir() || meta.file_type().is_symlink() || !engine::is_safe_path(ctx, &path) { continue; }
            let total = std::sync::atomic::AtomicU64::new(0);
            engine::walk(ctx, &path, true, &|_, batch| { total.fetch_add(batch.iter().map(|x| x.1).sum(), std::sync::atomic::Ordering::Relaxed); });
            out.push(Leftover { kind: Kind::Dir, path: path.to_string_lossy().into_owned(), bytes: total.into_inner(), selected: cache });
        }
        out
    }

    fn copy_tree(src: &Path, dst: &Path, total: &mut u64) -> Result<(), String> {
        fs::create_dir_all(dst).map_err(|e| e.to_string())?;
        for entry in fs::read_dir(src).map_err(|e| e.to_string())?.flatten() {
            let source = entry.path();
            let metadata = fs::symlink_metadata(&source).map_err(|e| e.to_string())?;
            if metadata.file_type().is_symlink() { continue; }
            let target = dst.join(entry.file_name());
            if metadata.is_dir() { copy_tree(&source, &target, total)?; }
            else if metadata.is_file() {
                *total = total.saturating_add(metadata.len());
                if *total > MAX_BACKUP { return Err("Backup would exceed 2 GB; nothing was deleted.".into()); }
                fs::copy(&source, &target).map_err(|e| format!("{}: {e}", source.display()))?;
            }
        }
        Ok(())
    }

    pub fn delete_with_backup(ctx: &Ctx, app: &str, items: &[Leftover], backup: bool) -> Result<String, String> {
        let safe: String = app.chars().map(|c| if c.is_alphanumeric() { c } else { '_' }).take(40).collect();
        let dir = backups_root().join(format!("{}-{safe}", crate::sys::stamp()));
        let mut entries = Vec::new();
        let mut total = 0u64;
        if backup { fs::create_dir_all(&dir).map_err(|e| format!("Couldn't create the backup folder: {e}"))?; }
        for (i, item) in items.iter().enumerate() {
            let path = Path::new(&item.path);
            if item.kind != Kind::Dir || !engine::is_safe_path(ctx, path) { return Err(format!("Refusing unsafe leftover path {}", item.path)); }
            if backup {
                let stored = format!("files{i}");
                copy_tree(path, &dir.join(&stored), &mut total)?;
                entries.push(serde_json::json!({"kind":"dir","original":item.path,"stored":stored}));
            }
        }
        if backup {
            let manifest = serde_json::json!({"app":app,"created":crate::sys::stamp(),"entries":entries});
            fs::write(dir.join("manifest.json"), manifest.to_string()).map_err(|e| format!("Couldn't write the backup manifest: {e}"))?;
        }
        let mut gone = 0;
        let mut failed = Vec::new();
        for item in items {
            let path = Path::new(&item.path);
            match fs::symlink_metadata(path) {
                Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() && engine::is_safe_path(ctx, path) => match fs::remove_dir_all(path) {
                    Ok(()) => gone += 1,
                    Err(e) => failed.push(format!("{}: {e}", path.display())),
                },
                _ => failed.push(format!("{} changed or failed the safety check", path.display())),
            }
        }
        Ok(format!("Removed {gone} leftover item{}{}.{}", if gone == 1 { "" } else { "s" }, if failed.is_empty() { String::new() } else { format!(" ({} failed: {})", failed.len(), failed[0]) }, if backup { " Backup saved for restore." } else { "" }))
    }

    pub fn list_backups() -> Vec<BackupInfo> {
        let mut backups: Vec<BackupInfo> = fs::read_dir(backups_root()).into_iter().flatten().flatten().filter_map(|entry| {
            let manifest: serde_json::Value = serde_json::from_slice(&fs::read(entry.path().join("manifest.json")).ok()?).ok()?;
            Some(BackupInfo { dir: entry.path(), app: manifest["app"].as_str()?.to_string(), created: manifest["created"].as_str()?.to_string(), entries: manifest["entries"].as_array()?.len() })
        }).collect();
        backups.sort_by(|a, b| b.created.cmp(&a.created));
        backups
    }

    pub fn restore(dir: &Path) -> Result<String, String> {
        let ctx = Ctx::new(false);
        let home = crate::storage::home().canonicalize().map_err(|e| format!("Couldn't resolve the home folder: {e}"))?;
        let backup_root = backups_root().canonicalize().map_err(|e| format!("Couldn't resolve the backup folder: {e}"))?;
        let backup_dir = dir.canonicalize().map_err(|e| format!("Couldn't resolve the selected backup: {e}"))?;
        if !engine::is_within(&backup_dir, &backup_root) || !engine::is_safe_path(&ctx, &backup_dir) { return Err("Backup folder failed its safety check.".into()); }
        let manifest_path = backup_dir.join("manifest.json");
        let manifest_meta = fs::symlink_metadata(&manifest_path).map_err(|e| format!("Couldn't read the backup manifest: {e}"))?;
        if !manifest_meta.is_file() || manifest_meta.file_type().is_symlink() || !engine::is_safe_path(&ctx, &manifest_path) { return Err("Backup manifest failed its safety check.".into()); }
        let manifest: serde_json::Value = serde_json::from_slice(&fs::read(manifest_path).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        let mut restored = 0;
        let mut failed = 0;
        for entry in manifest["entries"].as_array().into_iter().flatten() {
            let (Some(original), Some(stored)) = (entry["original"].as_str(), entry["stored"].as_str()) else { failed += 1; continue };
            let target = Path::new(original);
            let backup = backup_dir.join(stored);
            let Some(parent) = target.parent() else { failed += 1; continue };
            let mut stored_components = Path::new(stored).components();
            let one_stored_name = matches!(stored_components.next(), Some(std::path::Component::Normal(_))) && stored_components.next().is_none();
            let Some(real_parent) = parent.canonicalize().ok() else { failed += 1; continue };
            if !one_stored_name || !target.is_absolute() || target.components().any(|c| matches!(c, std::path::Component::ParentDir)) || !engine::is_within(&real_parent, &home) || !engine::is_safe_path(&ctx, &real_parent) || fs::symlink_metadata(target).is_ok() || !engine::is_safe_path(&ctx, &backup) { failed += 1; continue; }
            let good = if entry["kind"] == "file" {
                fs::symlink_metadata(&backup).is_ok_and(|m| m.is_file() && !m.file_type().is_symlink()) && fs::copy(&backup, target).is_ok()
            } else if entry["kind"] == "dir" && backup.is_dir() {
                let mut copied = 0;
                copy_tree(&backup, target, &mut copied).is_ok()
            } else { false };
            if good { restored += 1 } else { failed += 1 }
        }
        Ok(format!("Restored {restored} item{}{}.", if restored == 1 { "" } else { "s" }, if failed == 0 { String::new() } else { format!("; {failed} failed") }))
    }
}

#[cfg(windows)]
pub use win::*;

#[cfg(windows)]
mod win {
    use super::*;
    use std::fs;
    use std::os::windows::process::CommandExt;
    use winreg::enums::*;
    use winreg::RegKey;

    const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";
    const WOW_UNINSTALL: &str = r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall";

    pub fn list_apps() -> Vec<AppEntry> {
        let mut out: Vec<AppEntry> = Vec::new();
        for (hive, label) in [(HKEY_LOCAL_MACHINE, "HKLM"), (HKEY_CURRENT_USER, "HKCU")] {
            for base in [UNINSTALL, WOW_UNINSTALL] {
                let Ok(root) = RegKey::predef(hive).open_subkey_with_flags(base, KEY_READ) else { continue };
                for sub in root.enum_keys().flatten() {
                    let Ok(k) = root.open_subkey_with_flags(&sub, KEY_READ) else { continue };
                    let name: String = k.get_value("DisplayName").unwrap_or_default();
                    let uninstall: String = k.get_value("UninstallString").unwrap_or_default();
                    let publisher: String = k.get_value("Publisher").unwrap_or_default();
                    let hidden = k.get_value::<u32, _>("SystemComponent").unwrap_or(0) == 1
                        || k.get_value::<String, _>("ParentKeyName").is_ok()
                        || k.get_value::<u32, _>("NoRemove").unwrap_or(0) == 1;
                    if name.trim().is_empty() || uninstall.trim().is_empty() || hidden { continue; }
                    if engine::is_protected_app(&format!("{name} {publisher}")) { continue; }
                    if out.iter().any(|a| a.name == name) { continue; }
                    out.push(AppEntry {
                        name,
                        publisher,
                        version: k.get_value("DisplayVersion").unwrap_or_default(),
                        uninstall,
                        location: k.get_value::<String, _>("InstallLocation").unwrap_or_default().trim_matches('"').to_string(),
                        key: format!(r"{label}\{base}\{sub}"),
                    });
                }
            }
        }
        out.sort_by_key(|a| a.name.to_lowercase());
        out
    }

    /// Runs the app's own uninstaller and waits for it. The string comes from the registry entry the
    /// app registered itself; the user chose the app and sees its own wizard.
    pub fn run_uninstaller(app: &AppEntry) -> Result<(), String> {
        let mut cmd = app.uninstall.trim().to_string();
        if cmd.to_ascii_lowercase().contains("msiexec") {
            let lower = cmd.to_ascii_lowercase();
            if let Some((i, _)) = lower.match_indices("/i").find(|(i, _)| {
                let before = *i == 0 || lower[..*i].chars().next_back().is_some_and(char::is_whitespace);
                let after = lower[*i + 2..].chars().next().is_some_and(|c| c == '{' || c.is_whitespace());
                before && after
            }) {
                cmd.replace_range(i + 1..i + 2, "X");
            }
        }
        let status = std::process::Command::new("cmd.exe")
            .creation_flags(0x0800_0000)
            .raw_arg(format!("/D /S /C \"{cmd}\""))
            .status()
            .map_err(|e| format!("Couldn't start the uninstaller ({e})."))?;
        if status.success() { Ok(()) } else { Err(format!("Uninstaller exited with code {:?}.", status.code())) }
    }

    fn env_path(var: &str) -> Option<PathBuf> { std::env::var_os(var).map(PathBuf::from).filter(|p| p.is_absolute()) }

    fn dir_size(ctx: &Ctx, root: &Path) -> u64 {
        let total = std::sync::atomic::AtomicU64::new(0);
        engine::walk(ctx, root, true, &|_, batch| {
            total.fetch_add(batch.iter().map(|b| b.1).sum(), std::sync::atomic::Ordering::Relaxed);
        });
        total.into_inner()
    }

    fn reg_open(path: &str) -> Option<RegKey> {
        let (hive, rest) = path.split_once('\\')?;
        let h = match hive { "HKLM" => HKEY_LOCAL_MACHINE, "HKCU" => HKEY_CURRENT_USER, _ => return None };
        RegKey::predef(h).open_subkey_with_flags(rest, KEY_READ).ok()
    }

    pub fn find_leftovers(ctx: &Ctx, app: &AppEntry) -> Vec<Leftover> {
        let name = clean_name(&app.name);
        let mut names = vec![alnum(&name)];
        let loc = PathBuf::from(&app.location);
        if let Some(b) = loc.file_name().and_then(|s| s.to_str()) { names.push(alnum(b)); }
        names.retain(|n| usable(n));
        names.dedup();
        let publisher = alnum(&app.publisher);
        let mut out: Vec<Leftover> = Vec::new();
        let push_dir = |p: PathBuf, out: &mut Vec<Leftover>| {
            let s = p.to_string_lossy().into_owned();
            if p.is_dir() && engine::is_safe_path(ctx, &p) && !out.iter().any(|l| l.path.eq_ignore_ascii_case(&s)) {
                out.push(Leftover { kind: Kind::Dir, bytes: dir_size(ctx, &p), path: s, selected: true });
            }
        };

        // The recorded install folder, if it is somewhere an app plausibly lives.
        let homes: Vec<PathBuf> = ["APPDATA", "LOCALAPPDATA", "PROGRAMDATA", "ProgramFiles", "ProgramFiles(x86)"]
            .iter().filter_map(|v| env_path(v)).collect();
        let mut roots = homes.clone();
        if let Some(l) = env_path("LOCALAPPDATA") { roots.push(l.join("Programs")); }
        if !app.location.is_empty() && homes.iter().any(|h| engine::is_within(&loc, h)) && !homes.iter().any(|h| engine::is_within(h, &loc)) {
            push_dir(loc.clone(), &mut out);
        }
        // Folders named after the app, directly or under a folder named after the publisher.
        for root in &roots {
            let Ok(rd) = fs::read_dir(root) else { continue };
            for e in rd.flatten() {
                let Ok(ft) = e.file_type() else { continue };
                if !ft.is_dir() { continue }
                let n = alnum(&e.file_name().to_string_lossy());
                if names.contains(&n) {
                    push_dir(e.path(), &mut out);
                } else if usable(&publisher) && n == publisher {
                    if let Ok(inner) = fs::read_dir(e.path()) {
                        for c in inner.flatten() {
                            if c.file_type().is_ok_and(|t| t.is_dir()) && names.contains(&alnum(&c.file_name().to_string_lossy())) {
                                push_dir(c.path(), &mut out);
                            }
                        }
                    }
                }
            }
        }

        // Registry keys named after the app, plus its own Uninstall entry if it survived.
        let mut keys: Vec<String> = Vec::new();
        for n in [name.clone(), loc.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()] {
            if !usable(&alnum(&n)) { continue }
            for hive in ["HKCU", "HKLM"] {
                keys.push(format!(r"{hive}\Software\{n}"));
                if !app.publisher.trim().is_empty() && usable(&publisher) {
                    keys.push(format!(r"{hive}\Software\{}\{n}", app.publisher.trim()));
                }
            }
            keys.push(format!(r"HKLM\Software\WOW6432Node\{n}"));
        }
        keys.push(app.key.clone());
        for k in keys {
            if reg_open(&k).is_some() && !out.iter().any(|l| l.path.eq_ignore_ascii_case(&k)) {
                out.push(Leftover { kind: Kind::Reg, path: k, bytes: 0, selected: true });
            }
        }
        out
    }

    fn copy_tree(src: &Path, dst: &Path, total: &mut u64) -> Result<(), String> {
        fs::create_dir_all(dst).map_err(|e| e.to_string())?;
        for e in fs::read_dir(src).map_err(|e| e.to_string())?.flatten() {
            let Ok(md) = fs::symlink_metadata(e.path()) else { continue };
            if md.file_type().is_symlink() { continue } // never follow links or junctions
            let to = dst.join(e.file_name());
            if md.is_dir() {
                copy_tree(&e.path(), &to, total)?;
            } else {
                *total += md.len();
                if *total > MAX_BACKUP { return Err("Backup would exceed 2 GB; nothing was deleted.".into()) }
                fs::copy(e.path(), &to).map_err(|x| format!("{}: {x}", e.path().display()))?;
            }
        }
        Ok(())
    }

    fn reg_cmd(args: &[&str]) -> bool {
        engine::command("reg").args(args).status().is_ok_and(|s| s.success())
    }

    /// Backs up every selected item, then deletes. If any backup fails, nothing is deleted.
    pub fn delete_with_backup(ctx: &Ctx, app: &str, items: &[Leftover], backup: bool) -> Result<String, String> {
        let safe: String = app.chars().map(|c| if c.is_alphanumeric() { c } else { '_' }).take(40).collect();
        let dir = backups_root().join(format!("{}-{safe}", crate::sys::stamp()));
        let mut total = 0u64;
        let mut entries = Vec::new();
        if backup { fs::create_dir_all(&dir).map_err(|e| format!("Couldn't create the backup folder ({e})."))?; }
        for (i, it) in items.iter().enumerate() {
            if !backup {
                if it.kind == Kind::Dir && !engine::is_safe_path(ctx, Path::new(&it.path)) { return Err(format!("Refusing unsafe path {}", it.path)) }
                continue;
            }
            match it.kind {
                Kind::Dir => {
                    let p = Path::new(&it.path);
                    if !engine::is_safe_path(ctx, p) { return Err(format!("Refusing unsafe path {}", it.path)) }
                    copy_tree(p, &dir.join(format!("files{i}")), &mut total)?;
                    entries.push(serde_json::json!({"kind": "dir", "original": it.path, "stored": format!("files{i}")}));
                }
                Kind::Reg => {
                    let f = dir.join(format!("reg{i}.reg"));
                    if !reg_cmd(&["export", &it.path, &f.to_string_lossy(), "/y"]) { return Err(format!("Couldn't back up {}", it.path)) }
                    entries.push(serde_json::json!({"kind": "reg", "original": it.path, "stored": format!("reg{i}.reg")}));
                }
            }
        }
        if backup {
            let manifest = serde_json::json!({"app": app, "created": crate::sys::stamp(), "entries": entries});
            fs::write(dir.join("manifest.json"), manifest.to_string()).map_err(|e| format!("Couldn't write the backup manifest ({e})."))?;
        }

        let (mut gone, mut failed) = (0, 0);
        for it in items {
            let ok = match it.kind {
                Kind::Dir => fs::remove_dir_all(&it.path).is_ok(),
                Kind::Reg => reg_cmd(&["delete", &it.path, "/f"]),
            };
            if ok { gone += 1 } else { failed += 1 }
        }
        Ok(format!("Removed {gone} leftover item{}{}.{}", if gone == 1 { "" } else { "s" },
            if failed > 0 { format!(" ({failed} couldn't be removed, try Administrator)") } else { String::new() },
            if backup { " A backup was saved; restore it any time from Backups." } else { "" }))
    }

    pub fn list_backups() -> Vec<BackupInfo> {
        let mut v: Vec<BackupInfo> = fs::read_dir(backups_root()).into_iter().flatten().flatten().filter_map(|e| {
            let m: serde_json::Value = serde_json::from_slice(&fs::read(e.path().join("manifest.json")).ok()?).ok()?;
            Some(BackupInfo {
                dir: e.path(),
                app: m["app"].as_str()?.to_string(),
                created: m["created"].as_str()?.to_string(),
                entries: m["entries"].as_array()?.len(),
            })
        }).collect();
        v.sort_by(|a, b| b.created.cmp(&a.created));
        v
    }

    fn copy_back(src: &Path, dst: &Path) -> Result<(), String> {
        fs::create_dir_all(dst).map_err(|e| e.to_string())?;
        for e in fs::read_dir(src).map_err(|e| e.to_string())?.flatten() {
            let to = dst.join(e.file_name());
            if e.file_type().map_err(|x| x.to_string())?.is_dir() { copy_back(&e.path(), &to)? } else { fs::copy(e.path(), &to).map_err(|x| x.to_string())?; }
        }
        Ok(())
    }

    pub fn restore(dir: &Path) -> Result<String, String> {
        let m: serde_json::Value = serde_json::from_slice(&fs::read(dir.join("manifest.json")).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        let (mut ok, mut bad) = (0, 0);
        for e in m["entries"].as_array().into_iter().flatten() {
            let (orig, stored) = (e["original"].as_str().unwrap_or_default(), e["stored"].as_str().unwrap_or_default());
            if orig.is_empty() || stored.contains("..") || stored.contains(['\\', '/']) { bad += 1; continue }
            let good = if e["kind"] == "file" {
                Path::new(orig).parent().is_some_and(|p| fs::create_dir_all(p).is_ok()) && fs::copy(dir.join(stored), orig).is_ok()
            } else if e["kind"] == "dir" { copy_back(&dir.join(stored), Path::new(orig)).is_ok() } else { reg_cmd(&["import", &dir.join(stored).to_string_lossy()]) };
            if good { ok += 1 } else { bad += 1 }
        }
        Ok(format!("Restored {ok} item{}{}.", if ok == 1 { "" } else { "s" }, if bad > 0 { format!(", {bad} failed") } else { String::new() }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    #[test]
    fn backup_delete_restore_round_trip() {
        let dir = std::env::temp_dir().join("StillRoundTripApp");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("sub").join("a.txt"), "hello").unwrap();
        let key = r"HKCU\Software\StillRoundTripApp";
        assert!(engine::command("reg").args(["add", key, "/v", "x", "/d", "1", "/f"]).status().unwrap().success());
        let items = vec![
            Leftover { kind: Kind::Dir, path: dir.to_string_lossy().into(), bytes: 5, selected: true },
            Leftover { kind: Kind::Reg, path: key.into(), bytes: 0, selected: true },
        ];
        let msg = delete_with_backup(&Ctx::new(false), "StillRoundTripApp", &items, true).unwrap();
        assert!(msg.starts_with("Removed 2"), "{msg}");
        assert!(!dir.exists());
        let b = list_backups().into_iter().find(|b| b.app == "StillRoundTripApp").expect("backup listed");
        assert!(restore(&b.dir).unwrap().starts_with("Restored 2"));
        assert_eq!(std::fs::read_to_string(dir.join("sub").join("a.txt")).unwrap(), "hello");
        assert!(engine::command("reg").args(["query", key]).status().unwrap().success());
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&b.dir);
        let _ = engine::command("reg").args(["delete", key, "/f"]).status();
    }

    #[test]
    fn names_are_cleaned_and_generic_ones_rejected() {
        assert_eq!(clean_name("Foo Bar (x64) 1.2.3"), "Foo Bar");
        assert_eq!(clean_name("Foo Bar 2.0"), "Foo Bar");
        assert!(usable("foobar") && !usable("microsoft") && !usable("abc"));
        assert_eq!(alnum("Foo-Bar 2"), "foobar2");
    }
}
