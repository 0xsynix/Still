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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// A folder, deleted with everything in it.
    Dir,
    /// A single file, such as a shortcut.
    File,
    /// A whole registry key.
    Reg,
    /// One value inside a registry key that is shared with other apps.
    RegValue,
}

/// How widely to look for leftovers, as in Revo Uninstaller. Each mode includes the one before.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum ScanMode {
    /// Only places that belong to the app beyond doubt.
    Safe,
    /// Also shortcuts, temp folders and registry values that point into the app's folder.
    #[default]
    Moderate,
    /// Also a wider search of the registry and app data by name.
    Advanced,
}

impl ScanMode {
    pub const ALL: [ScanMode; 3] = [ScanMode::Safe, ScanMode::Moderate, ScanMode::Advanced];
    pub fn title(self) -> &'static str {
        match self { ScanMode::Safe => "Safe", ScanMode::Moderate => "Moderate", ScanMode::Advanced => "Advanced" }
    }
    pub fn blurb(self) -> &'static str {
        match self {
            ScanMode::Safe => "Only the app's install folder, and folders and registry keys named exactly after it.",
            ScanMode::Moderate => "Also shortcuts, temp and Start menu folders, and registry values that point into the app's folder. Recommended.",
            ScanMode::Advanced => "Also a wider search of the registry and app data by name. Finds more, so check each item before deleting.",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Leftover {
    pub kind: Kind,
    /// Folder or file path, or `HKCU\...` / `HKLM\...` registry key.
    pub path: String,
    /// For `Kind::RegValue`, the value's name inside the key `path`. Empty otherwise.
    pub value: String,
    pub bytes: u64,
    /// Nothing starts checked: the user picks what to delete, or uses Select All.
    pub selected: bool,
}

impl Leftover {
    pub fn new(kind: Kind, path: String, value: String, bytes: u64) -> Self {
        Leftover { kind, path, value, bytes, selected: false }
    }
    pub fn is_registry(&self) -> bool { matches!(self.kind, Kind::Reg | Kind::RegValue) }
    /// One line for the review list.
    pub fn label(&self) -> String {
        if self.kind == Kind::RegValue { format!("{}  →  {}", self.path, self.value) } else { self.path.clone() }
    }
}

/// Drops items already covered by another item: files and folders inside a listed folder,
/// keys inside a listed key, and values inside a listed key. Registry first, then files.
fn prune(mut items: Vec<Leftover>) -> Vec<Leftover> {
    let fold = |s: &str| s.to_lowercase();
    let dirs: Vec<String> = items.iter().filter(|l| l.kind == Kind::Dir).map(|l| fold(&l.path)).collect();
    let keys: Vec<String> = items.iter().filter(|l| l.kind == Kind::Reg).map(|l| fold(&l.path)).collect();
    // `strict`: only strictly inside a root, not the root itself (so a listed folder survives).
    let inside = |p: &str, roots: &[String], sep: char, strict: bool| {
        let p = fold(p);
        roots.iter().any(|r| (!strict && p == *r) || p.starts_with(&format!("{r}{sep}")))
    };
    let fs_sep = std::path::MAIN_SEPARATOR;
    items.retain(|l| match l.kind {
        Kind::Dir => !inside(&l.path, &dirs, fs_sep, true),
        Kind::File => !inside(&l.path, &dirs, fs_sep, true),
        Kind::Reg => !inside(&l.path, &keys, '\\', true),
        // A value is covered when its key, or a key above it, is deleted anyway.
        Kind::RegValue => !inside(&l.path, &keys, '\\', false),
    });
    let mut seen = std::collections::HashSet::new();
    items.retain(|l| seen.insert((l.kind, fold(&l.path), fold(&l.value))));
    items.sort_by_key(|l| (!l.is_registry(), fold(&l.path), fold(&l.value)));
    items
}

/// The outcome of deleting leftovers: a summary, and which items were removed (parallel to the
/// items passed in), so the review list can drop them and keep the ones that failed.
#[derive(Clone, Debug)]
pub struct Deleted {
    pub message: String,
    pub removed: Vec<bool>,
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
    "classes", "policies", "wow6432node", "clients", "users", "public", "default", "desktop", "documents",
    "downloads", "startmenu", "startup", "locallow", "appdata", "programdata", "programfiles", "config",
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

/// The program a Prefetch file is for, as `alnum` text: "LOCALSEND_APP.EXE-47D19E14" -> "localsendapp".
fn prefetch_program(stem: &str) -> String {
    let program = stem.rsplit_once('-').map(|(p, _)| p).unwrap_or(stem);
    let lower = program.to_lowercase();
    alnum(lower.strip_suffix(".exe").unwrap_or(&lower))
}

/// Shortest app name that Advanced mode also matches as a prefix.
const MIN_PREFIX: usize = 5;

/// An install folder's name counts as another name for the app only when one starts with the
/// other ("audacity" and "audacity4"), never a generic folder like "application" or "launcher".
fn resembles(app: &str, folder: &str) -> bool {
    usable(app) && usable(folder) && (folder.starts_with(app) || app.starts_with(folder))
}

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

    /// True while the app is still listed: its removal is still running, was cancelled, or failed.
    pub fn still_installed(app: &AppEntry) -> bool { list_apps().iter().any(|a| a.key == app.key) }

    /// Finds what the app left behind. Nothing is changed here; every item starts unchecked.
    #[allow(unused_variables, unused_mut)]
    pub fn find_leftovers(ctx: &Ctx, app: &AppEntry, mode: ScanMode) -> Vec<Leftover> {
        let Some((manager, package)) = app.key.split_once(':') else { return Vec::new() };
        // Folders, and single files (`true`), that may belong to the app.
        let mut candidates: Vec<(PathBuf, bool)> = Vec::new();
        let h = crate::storage::home();
        let slug = clean_name(&app.name).to_lowercase().replace([' ', '-'], "");
        if slug.len() < 4 { return Vec::new(); }
        #[cfg(target_os = "macos")]
        if manager == "mac" {
            let library = h.join("Library");
            // Safe: folders named by the app's bundle id, which no other app uses.
            candidates.extend([
                (library.join("Application Support").join(package), false),
                (library.join("Caches").join(package), false),
                (library.join("Containers").join(package), false),
                (library.join("Saved Application State").join(format!("{package}.savedState")), false),
            ]);
            if mode >= ScanMode::Moderate {
                candidates.extend([
                    (library.join("Preferences").join(format!("{package}.plist")), true),
                    (library.join("HTTPStorages").join(package), false),
                    (library.join("WebKit").join(package), false),
                    (library.join("Application Scripts").join(package), false),
                    (library.join("Logs").join(package), false),
                ]);
            }
            if mode == ScanMode::Advanced {
                // Folders named after the app itself, and its user launch agents.
                let app_name = clean_name(&app.name);
                if usable(&alnum(&app_name)) {
                    candidates.extend([
                        (library.join("Application Support").join(&app_name), false),
                        (library.join("Caches").join(&app_name), false),
                        (library.join("Logs").join(&app_name), false),
                    ]);
                }
                for entry in fs::read_dir(library.join("LaunchAgents")).into_iter().flatten().flatten() {
                    if entry.file_name().to_string_lossy().starts_with(&format!("{package}.")) { candidates.push((entry.path(), true)); }
                }
            }
        }
        #[cfg(target_os = "linux")]
        {
            let config = h.join(".config");
            let cache = h.join(".cache");
            // Safe: the sandbox data folder of Flatpak and Snap apps, named by their id.
            match manager {
                "flatpak" => candidates.push((h.join(".var/app").join(package), false)),
                "snap" => candidates.push((h.join("snap").join(package), false)),
                _ => {}
            }
            candidates.extend([(config.join(&slug), false), (cache.join(&slug), false)]);
            if mode >= ScanMode::Moderate {
                candidates.extend([
                    (h.join(".local/share").join(&slug), false),
                    (h.join(".local/state").join(&slug), false),
                ]);
                // Menu and autostart entries named after the package or the app.
                for dir in [h.join(".local/share/applications"), config.join("autostart")] {
                    for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
                        let path = entry.path();
                        if path.extension().is_none_or(|e| e != "desktop") { continue; }
                        let stem = path.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
                        if stem == package.to_lowercase() || alnum(&stem) == slug { candidates.push((path, true)); }
                    }
                }
            }
            if mode == ScanMode::Advanced && package != slug {
                // The package name as written ("foo-bar"), which apps often use for their folders.
                for base in [config.clone(), cache.clone(), h.join(".local/share")] { candidates.push((base.join(package), false)); }
            }
        }
        let mut out = Vec::new();
        for (path, is_file) in candidates {
            let Ok(meta) = fs::symlink_metadata(&path) else { continue };
            if meta.file_type().is_symlink() || !engine::is_safe_path(ctx, &path) { continue; }
            if is_file && meta.is_file() {
                out.push(Leftover::new(Kind::File, path.to_string_lossy().into_owned(), String::new(), meta.len()));
            } else if !is_file && meta.is_dir() {
                let total = std::sync::atomic::AtomicU64::new(0);
                engine::walk(ctx, &path, true, &|_, batch| { total.fetch_add(batch.iter().map(|x| x.1).sum(), std::sync::atomic::Ordering::Relaxed); });
                out.push(Leftover::new(Kind::Dir, path.to_string_lossy().into_owned(), String::new(), total.into_inner()));
            }
        }
        prune(out)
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

    pub fn delete_with_backup(ctx: &Ctx, app: &str, items: &[Leftover], backup: bool) -> Result<Deleted, String> {
        let safe: String = app.chars().map(|c| if c.is_alphanumeric() { c } else { '_' }).take(40).collect();
        let dir = backups_root().join(format!("{}-{safe}", crate::sys::stamp()));
        let mut entries = Vec::new();
        let mut total = 0u64;
        for item in items {
            if !matches!(item.kind, Kind::Dir | Kind::File) || !engine::is_safe_path(ctx, Path::new(&item.path)) { return Err(format!("Refusing unsafe leftover path {}", item.path)); }
        }
        if backup { fs::create_dir_all(&dir).map_err(|e| format!("Couldn't create the backup folder: {e}"))?; }
        for (i, item) in items.iter().enumerate() {
            if !backup { break; }
            let path = Path::new(&item.path);
            if item.kind == Kind::Dir {
                let stored = format!("files{i}");
                copy_tree(path, &dir.join(&stored), &mut total)?;
                entries.push(serde_json::json!({"kind":"dir","original":item.path,"stored":stored}));
            } else {
                let stored = format!("file{i}");
                total = total.saturating_add(fs::metadata(path).map(|m| m.len()).unwrap_or(0));
                if total > MAX_BACKUP { return Err("Backup would exceed 2 GB; nothing was deleted.".into()); }
                fs::copy(path, dir.join(&stored)).map_err(|e| format!("Couldn't back up {} ({e}); nothing was deleted.", item.path))?;
                entries.push(serde_json::json!({"kind":"file","original":item.path,"stored":stored}));
            }
        }
        if backup {
            let manifest = serde_json::json!({"app":app,"created":crate::sys::stamp(),"entries":entries});
            fs::write(dir.join("manifest.json"), manifest.to_string()).map_err(|e| format!("Couldn't write the backup manifest: {e}"))?;
        }
        let mut gone = 0;
        let mut failed = Vec::new();
        let mut removed = Vec::with_capacity(items.len());
        for item in items {
            let path = Path::new(&item.path);
            let result = match fs::symlink_metadata(path) {
                Ok(meta) if meta.file_type().is_symlink() || !engine::is_safe_path(ctx, path) => None,
                Ok(meta) if item.kind == Kind::Dir && meta.is_dir() => Some(fs::remove_dir_all(path)),
                Ok(meta) if item.kind == Kind::File && meta.is_file() => Some(engine::remove(path)),
                _ => None,
            };
            removed.push(matches!(result, Some(Ok(()))));
            match result {
                Some(Ok(())) => gone += 1,
                Some(Err(e)) => failed.push(format!("{}: {e}", path.display())),
                None => failed.push(format!("{} changed or failed the safety check", path.display())),
            }
        }
        let message = format!("Removed {gone} leftover item{}{}.{}", if gone == 1 { "" } else { "s" }, if failed.is_empty() { String::new() } else { format!(" ({} failed: {})", failed.len(), failed[0]) }, if backup { " Backup saved for restore." } else { "" });
        Ok(Deleted { message, removed })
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
                    let mut location = k.get_value::<String, _>("InstallLocation").unwrap_or_default().trim().trim_matches('"').to_string();
                    if location.is_empty() {
                        let icon: String = k.get_value("DisplayIcon").unwrap_or_default();
                        location = derived_location(&name, &[&icon, &uninstall]).unwrap_or_default();
                    }
                    out.push(AppEntry {
                        name,
                        publisher,
                        version: k.get_value("DisplayVersion").unwrap_or_default(),
                        uninstall,
                        location,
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
        // 3010 and 1641 are Windows Installer's "done, restart needed" codes.
        match status.code() {
            Some(0 | 3010 | 1641) => Ok(()),
            code => Err(format!("Uninstaller exited with code {code:?}.")),
        }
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

    /// True while the app's Uninstall entry still exists: its uninstaller is still running,
    /// was cancelled, or failed.
    pub fn still_installed(app: &AppEntry) -> bool { reg_open(&app.key).is_some() }

    /// The program path in an UninstallString or DisplayIcon value, without quotes,
    /// arguments or an icon index.
    fn exe_path(s: &str) -> Option<PathBuf> {
        let s = s.trim();
        let path = if let Some(rest) = s.strip_prefix('"') {
            rest.split('"').next()?.to_string()
        } else {
            // ASCII lowercasing keeps byte offsets, so the index is valid in `s`.
            let lower = s.to_ascii_lowercase();
            let end = lower.find(".exe").map(|i| i + 4).unwrap_or_else(|| s.find(',').unwrap_or(s.len()));
            s[..end].to_string()
        };
        let p = PathBuf::from(path.trim());
        p.is_absolute().then_some(p)
    }

    /// When an app doesn't record its InstallLocation, the folder holding its icon or uninstaller
    /// is used instead, but only if that folder is named after the app (never `System32` or
    /// `Windows\Installer`, which hold shared files).
    fn derived_location(name: &str, sources: &[&str]) -> Option<String> {
        let want = alnum(&clean_name(name));
        if !usable(&want) { return None; }
        sources.iter().filter_map(|s| exe_path(s)).find_map(|exe| {
            let dir = exe.parent()?;
            let n = alnum(&dir.file_name()?.to_string_lossy());
            (usable(&n) && (n == want || n.starts_with(&want) || want.starts_with(&n))).then(|| dir.to_string_lossy().into_owned())
        })
    }

    /// Places programs, their data and their temp files live.
    fn homes() -> Vec<PathBuf> {
        ["APPDATA", "LOCALAPPDATA", "PROGRAMDATA", "ProgramFiles", "ProgramFiles(x86)"].iter().filter_map(|v| env_path(v)).collect()
    }

    /// Start menu, desktop, SendTo and taskbar folders, where shortcuts to the app may remain.
    fn shortcut_dirs() -> Vec<PathBuf> {
        let mut out = Vec::new();
        if let Some(p) = env_path("USERPROFILE") { out.push(p.join("Desktop")); }
        if let Some(p) = env_path("PUBLIC") { out.push(p.join("Desktop")); }
        if let Some(p) = env_path("APPDATA") {
            out.push(p.join(r"Microsoft\Windows\Start Menu\Programs"));
            out.push(p.join(r"Microsoft\Windows\SendTo"));
            out.push(p.join(r"Microsoft\Internet Explorer\Quick Launch"));
            out.push(p.join(r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar"));
        }
        if let Some(p) = env_path("PROGRAMDATA") { out.push(p.join(r"Microsoft\Windows\Start Menu\Programs")); }
        out
    }

    /// Shared registry keys whose values (not the keys themselves) can belong to one app:
    /// launch caches, autostart entries and compatibility records. `by_name` marks keys whose
    /// value names are app names (autostart), not file paths.
    const VALUE_KEYS: &[(&str, bool)] = &[
        (r"HKCU\Software\Classes\Local Settings\Software\Microsoft\Windows\Shell\MuiCache", false),
        (r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run", true),
        (r"HKCU\Software\Microsoft\Windows\CurrentVersion\RunOnce", true),
        (r"HKLM\Software\Microsoft\Windows\CurrentVersion\Run", true),
        (r"HKLM\Software\Microsoft\Windows\CurrentVersion\RunOnce", true),
        (r"HKLM\Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Run", true),
        (r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run", true),
        (r"HKCU\Software\Microsoft\Windows NT\CurrentVersion\AppCompatFlags\Compatibility Assistant\Store", false),
        (r"HKCU\Software\Microsoft\Windows NT\CurrentVersion\AppCompatFlags\Layers", false),
        (r"HKLM\Software\Microsoft\Windows NT\CurrentVersion\AppCompatFlags\Layers", false),
        (r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\FeatureUsage\AppSwitched", false),
        (r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\FeatureUsage\ShowJumpView", false),
        (r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\FeatureUsage\AppBadgeUpdated", false),
        (r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\FeatureUsage\AppLaunch", false),
        // Jump list launch times, named by the program's path.
        (r"HKCU\Software\Microsoft\Windows\CurrentVersion\Search\JumplistData", false),
        // Start menu shortcut and program pairs ("…\LocalSend.lnk", "…\localsend_app.exe").
        (r"HKCU\Software\Microsoft\Windows\CurrentVersion\UFH\SHC", false),
    ];

    /// Top-level registry folders that hold many vendors' keys: never searched by name.
    const SHARED_KEYS: &[&str] = &["microsoft", "classes", "policies", "wow6432node", "clients", "registeredapplications", "khronos", "odbc"];

    /// Text of a string registry value, lowercased; empty for other types.
    fn value_text(v: &winreg::RegValue) -> String {
        if !matches!(v.vtype, REG_SZ | REG_EXPAND_SZ | REG_MULTI_SZ) { return String::new(); }
        let units: Vec<u16> = v.bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        String::from_utf16_lossy(&units).trim_end_matches('\0').to_lowercase()
    }

    /// `p` names something inside `dir` (or `dir` itself), compared case-insensitively.
    fn mentions(p: &str, dir: &str) -> bool {
        p == dir || p.contains(&format!("{dir}\\"))
    }

    /// A shortcut file that points into `dir`. Shortcuts store their target as UTF-16 and/or ANSI text.
    fn shortcut_points_into(file: &Path, dir: &str) -> bool {
        let Ok(bytes) = fs::read(file) else { return false };
        if bytes.len() > 1 << 20 { return false; }
        let units: Vec<u16> = bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        let wide = String::from_utf16_lossy(&units).to_lowercase();
        let ansi = String::from_utf8_lossy(&bytes).to_lowercase();
        // Wide text may start at an odd offset, so also check the string shifted by one byte.
        let shifted: Vec<u16> = bytes.get(1..).unwrap_or_default().chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        let wide2 = String::from_utf16_lossy(&shifted).to_lowercase();
        [wide, wide2, ansi].iter().any(|t| mentions(t, dir))
    }

    /// Collects candidates, checking each one exists and is safe to touch.
    struct Found<'a> { ctx: &'a Ctx, out: Vec<Leftover> }

    impl Found<'_> {
        fn dir(&mut self, p: PathBuf) {
            let Ok(m) = fs::symlink_metadata(&p) else { return };
            if !m.is_dir() || m.file_type().is_symlink() || !engine::is_safe_path(self.ctx, &p) { return; }
            if self.has(Kind::Dir, &p.to_string_lossy(), "") { return; }
            let bytes = dir_size(self.ctx, &p);
            self.out.push(Leftover::new(Kind::Dir, p.to_string_lossy().into_owned(), String::new(), bytes));
        }
        fn file(&mut self, p: PathBuf) {
            let Ok(m) = fs::symlink_metadata(&p) else { return };
            if !m.is_file() || !engine::is_safe_path(self.ctx, &p) || self.has(Kind::File, &p.to_string_lossy(), "") { return; }
            self.out.push(Leftover::new(Kind::File, p.to_string_lossy().into_owned(), String::new(), m.len()));
        }
        fn key(&mut self, k: String) {
            if reg_open(&k).is_some() && !self.has(Kind::Reg, &k, "") { self.out.push(Leftover::new(Kind::Reg, k, String::new(), 0)); }
        }
        fn value(&mut self, key: &str, name: String) {
            if !self.has(Kind::RegValue, key, &name) { self.out.push(Leftover::new(Kind::RegValue, key.to_string(), name, 0)); }
        }
        fn has(&self, kind: Kind, path: &str, value: &str) -> bool {
            self.out.iter().any(|l| l.kind == kind && l.path.eq_ignore_ascii_case(path) && l.value.eq_ignore_ascii_case(value))
        }
    }

    /// Finds what the app left behind. Nothing is changed here; every item starts unchecked.
    pub fn find_leftovers(ctx: &Ctx, app: &AppEntry, mode: ScanMode) -> Vec<Leftover> {
        let name = clean_name(&app.name);
        let loc = PathBuf::from(&app.location);
        let publisher = alnum(&app.publisher);
        let mut found = Found { ctx, out: Vec::new() };

        // The recorded install folder, if it is somewhere an app plausibly lives.
        let homes = homes();
        let install = {
            let inside_a_home = homes.iter().any(|h| engine::is_within(&loc, h));
            let holds_a_home = homes.iter().any(|h| engine::is_within(h, &loc));
            // `Program Files\<Publisher>` holds the publisher's other products too: only its
            // app-named subfolder (found below) is the app's own.
            let vendor_folder = usable(&publisher) && alnum(&name) != publisher
                && loc.file_name().is_some_and(|f| alnum(&f.to_string_lossy()) == publisher)
                && homes.iter().any(|h| loc.parent().is_some_and(|p| p.as_os_str().eq_ignore_ascii_case(h.as_os_str())));
            (!app.location.is_empty() && loc.is_absolute() && inside_a_home && !holds_a_home && !vendor_folder).then(|| loc.clone())
        };
        if let Some(dir) = &install { found.dir(dir.clone()); }
        let install_text = install.as_ref().map(|d| d.to_string_lossy().trim_end_matches('\\').to_lowercase());

        // Names to search for: the app's name, and its install folder's name when that folder was
        // accepted above and its name resembles the app's. Folders like `Application` (Brave) or
        // `Launcher` (Epic) would otherwise match other products' folders and keys.
        let mut names = vec![alnum(&name)];
        if let Some(b) = install.as_ref().and_then(|d| d.file_name()) {
            let folder = alnum(&b.to_string_lossy());
            if resembles(&names[0], &folder) { names.push(folder); }
        }
        // The publisher's name alone would match its other products, unless it is the app's name too.
        let app_is_publisher = alnum(&name) == publisher;
        names.retain(|n| usable(n) && (app_is_publisher || *n != publisher));
        let install_name = install.as_ref().and_then(|d| d.file_name()).map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        names.sort();
        names.dedup();
        // Advanced also accepts names that start with the app's name ("localsend_app", "bitwardenupdater"),
        // for names long enough not to be a prefix of unrelated words ("zoom" of "zoomit").
        let named = |n: &str| names.iter().any(|w| n == w || (mode == ScanMode::Advanced && w.len() >= MIN_PREFIX && n.starts_with(w.as_str())));

        // Folders named after the app, directly or under a folder named after the publisher.
        let mut roots = homes.clone();
        if let Some(l) = env_path("LOCALAPPDATA") { roots.push(l.join("Programs")); }
        if mode >= ScanMode::Moderate {
            if let Some(p) = env_path("USERPROFILE") { roots.push(p.join(r"AppData\LocalLow")); }
            if let Some(l) = env_path("LOCALAPPDATA") { roots.push(l.join("Temp")); }
            if let Some(p) = env_path("APPDATA") { roots.push(p.join(r"Microsoft\Windows\Start Menu\Programs")); }
            if let Some(p) = env_path("PROGRAMDATA") { roots.push(p.join(r"Microsoft\Windows\Start Menu\Programs")); }
        }
        for root in &roots {
            let Ok(rd) = fs::read_dir(root) else { continue };
            for e in rd.flatten() {
                let Ok(ft) = e.file_type() else { continue };
                let n = alnum(&e.file_name().to_string_lossy());
                if ft.is_dir() {
                    if named(&n) {
                        found.dir(e.path());
                    } else if usable(&publisher) && n == publisher {
                        for c in fs::read_dir(e.path()).into_iter().flatten().flatten() {
                            if c.file_type().is_ok_and(|t| t.is_dir()) && named(&alnum(&c.file_name().to_string_lossy())) { found.dir(c.path()); }
                        }
                    }
                } else if ft.is_file() && mode == ScanMode::Advanced && root.ends_with("Temp") {
                    // Loose temp files named after the app (logs, installers, lock files).
                    let stem = alnum(&e.path().file_stem().unwrap_or_default().to_string_lossy());
                    if named(&stem) { found.file(e.path()); }
                }
            }
        }

        // Windows Prefetch keeps a launch trace per program ("LOCALSEND_APP.EXE-47D19E14.pf"). The folder
        // is readable only as administrator, so this finds nothing otherwise. The files are caches that
        // Windows rebuilds, so a program named after the app is enough to match.
        if mode >= ScanMode::Moderate {
            let prefetch = env_path("windir").unwrap_or_else(|| PathBuf::from(r"C:\Windows")).join("Prefetch");
            for e in fs::read_dir(&prefetch).into_iter().flatten().flatten() {
                let path = e.path();
                if path.extension().is_none_or(|x| !x.eq_ignore_ascii_case("pf")) { continue; }
                let n = prefetch_program(&path.file_stem().unwrap_or_default().to_string_lossy());
                if names.iter().any(|w| n == *w || (w.len() >= MIN_PREFIX && n.starts_with(w.as_str()))) { found.file(path); }
            }
        }

        // Shortcuts named after the app or pointing into its install folder.
        if mode >= ScanMode::Moderate {
            for dir in shortcut_dirs() {
                let Ok(rd) = fs::read_dir(&dir) else { continue };
                let mut files: Vec<PathBuf> = Vec::new();
                for e in rd.flatten() {
                    let Ok(ft) = e.file_type() else { continue };
                    if ft.is_file() { files.push(e.path()); }
                    // Start menu folders hold shortcuts one level down too.
                    else if ft.is_dir() { files.extend(fs::read_dir(e.path()).into_iter().flatten().flatten().filter(|c| c.file_type().is_ok_and(|t| t.is_file())).map(|c| c.path())); }
                }
                for f in files {
                    let ext = f.extension().map(|x| x.to_string_lossy().to_lowercase()).unwrap_or_default();
                    if ext != "lnk" && ext != "url" { continue; }
                    let stem = alnum(&f.file_stem().unwrap_or_default().to_string_lossy());
                    if named(&stem) || install_text.as_deref().is_some_and(|d| ext == "lnk" && shortcut_points_into(&f, d)) { found.file(f); }
                }
            }
        }

        // Registry keys named after the app, plus its own Uninstall entry if it survived.
        let mut keys: Vec<String> = Vec::new();
        for n in [name.clone(), install_name] {
            if !names.contains(&alnum(&n)) { continue }
            for hive in ["HKCU", "HKLM"] {
                keys.push(format!(r"{hive}\Software\{n}"));
                if !app.publisher.trim().is_empty() && usable(&publisher) {
                    keys.push(format!(r"{hive}\Software\{}\{n}", app.publisher.trim()));
                }
            }
            keys.push(format!(r"HKLM\Software\WOW6432Node\{n}"));
        }
        keys.push(app.key.clone());
        for k in keys { found.key(k); }

        if mode >= ScanMode::Moderate {
            // "App Paths" entries that start the app's program by name.
            if let Some(dir) = &install_text {
                for hive in ["HKCU", "HKLM"] {
                    let base = format!(r"{hive}\Software\Microsoft\Windows\CurrentVersion\App Paths");
                    let Some(root) = reg_open(&base) else { continue };
                    for sub in root.enum_keys().flatten() {
                        let Ok(k) = root.open_subkey(&sub) else { continue };
                        let target = k.get_raw_value("").map(|v| value_text(&v)).unwrap_or_default();
                        if mentions(&target, dir) { found.key(format!(r"{base}\{sub}")); }
                    }
                }
                // Per-program keys Windows makes for a program in the install folder: tray icon
                // settings (one numbered key per icon, `ExecutablePath`) and privacy consent records
                // (`C:#Users#…#app.exe`, per capability: location, webcam, microphone…).
                let base = r"HKCU\Control Panel\NotifyIconSettings";
                if let Some(root) = reg_open(base) {
                    for sub in root.enum_keys().flatten() {
                        let Ok(k) = root.open_subkey(&sub) else { continue };
                        let exe = k.get_raw_value("ExecutablePath").map(|v| value_text(&v)).unwrap_or_default();
                        if mentions(&exe, dir) { found.key(format!(r"{base}\{sub}")); }
                    }
                }
                for hive in ["HKCU", "HKLM"] {
                    let base = format!(r"{hive}\Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore");
                    let Some(root) = reg_open(&base) else { continue };
                    for cap in root.enum_keys().flatten() {
                        let Ok(np) = root.open_subkey(format!(r"{cap}\NonPackaged")) else { continue };
                        for sub in np.enum_keys().flatten() {
                            if mentions(&sub.replace('#', "\\").to_lowercase(), dir) { found.key(format!(r"{base}\{cap}\NonPackaged\{sub}")); }
                        }
                    }
                }
            }
            // Values in shared keys that point into the install folder, or autostart entries named after the app.
            for (key, by_name) in VALUE_KEYS {
                let Some(k) = reg_open(key) else { continue };
                for (value, data) in k.enum_values().flatten() {
                    let lower = value.to_lowercase();
                    let points_in = install_text.as_deref().is_some_and(|d| mentions(&lower, d) || mentions(&value_text(&data), d));
                    let by_app_name = (*by_name || mode == ScanMode::Advanced) && named(&alnum(&value));
                    // Advanced: a value named by a file path whose file is named after the app, such as
                    // the app's installer in Downloads ("LocalSend-1.19.0-windows-x86-64.exe").
                    let by_file_name = !*by_name && mode == ScanMode::Advanced
                        && named(&alnum(value.rsplit(['\\', '/']).next().unwrap_or_default()));
                    if points_in || by_app_name || by_file_name { found.value(key, value); }
                }
            }
        }

        // A wider search: keys named after the app under Software, or Software\<vendor>.
        if mode == ScanMode::Advanced {
            for base in [r"HKCU\Software", r"HKLM\Software", r"HKLM\Software\WOW6432Node"] {
                let Some(root) = reg_open(base) else { continue };
                for sub in root.enum_keys().flatten() {
                    if SHARED_KEYS.contains(&sub.to_lowercase().as_str()) { continue; }
                    if named(&alnum(&sub)) { found.key(format!(r"{base}\{sub}")); continue; }
                    let Ok(vendor) = root.open_subkey(&sub) else { continue };
                    for inner in vendor.enum_keys().flatten() {
                        if named(&alnum(&inner)) { found.key(format!(r"{base}\{sub}\{inner}")); }
                    }
                }
            }
        }
        prune(found.out)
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

    /// Deletes one named value, leaving the key and its other values in place.
    fn delete_value(key: &str, value: &str) -> bool {
        let Some((hive, rest)) = key.split_once('\\') else { return false };
        let h = match hive { "HKLM" => HKEY_LOCAL_MACHINE, "HKCU" => HKEY_CURRENT_USER, _ => return false };
        !value.is_empty() && RegKey::predef(h).open_subkey_with_flags(rest, KEY_SET_VALUE).and_then(|k| k.delete_value(value)).is_ok()
    }

    /// Backs up every selected item, then deletes. If any backup fails, nothing is deleted.
    pub fn delete_with_backup(ctx: &Ctx, app: &str, items: &[Leftover], backup: bool) -> Result<Deleted, String> {
        let safe: String = app.chars().map(|c| if c.is_alphanumeric() { c } else { '_' }).take(40).collect();
        let dir = backups_root().join(format!("{}-{safe}", crate::sys::stamp()));
        let mut total = 0u64;
        let mut entries = Vec::new();
        // Every file and folder must pass the safety check before anything is backed up or deleted.
        for it in items {
            if matches!(it.kind, Kind::Dir | Kind::File) && !engine::is_safe_path(ctx, Path::new(&it.path)) { return Err(format!("Refusing unsafe path {}", it.path)) }
            if it.kind == Kind::RegValue && it.value.is_empty() { return Err(format!("Refusing to delete the default value of {}", it.path)) }
        }
        if backup { fs::create_dir_all(&dir).map_err(|e| format!("Couldn't create the backup folder ({e})."))?; }
        for (i, it) in items.iter().enumerate() {
            if !backup { continue; }
            match it.kind {
                Kind::Dir => {
                    copy_tree(Path::new(&it.path), &dir.join(format!("files{i}")), &mut total)?;
                    entries.push(serde_json::json!({"kind": "dir", "original": it.path, "stored": format!("files{i}")}));
                }
                Kind::File => {
                    total += fs::metadata(&it.path).map(|m| m.len()).unwrap_or(0);
                    if total > MAX_BACKUP { return Err("Backup would exceed 2 GB; nothing was deleted.".into()) }
                    fs::copy(&it.path, dir.join(format!("file{i}"))).map_err(|e| format!("Couldn't back up {} ({e}); nothing was deleted.", it.path))?;
                    entries.push(serde_json::json!({"kind": "file", "original": it.path, "stored": format!("file{i}")}));
                }
                // A value is backed up by exporting its key; importing it later puts the value back
                // without touching the key's other values.
                Kind::Reg | Kind::RegValue => {
                    let f = dir.join(format!("reg{i}.reg"));
                    if !reg_cmd(&["export", &it.path, &f.to_string_lossy(), "/y"]) { return Err(format!("Couldn't back up {}", it.path)) }
                    let kind = if it.kind == Kind::Reg { "reg" } else { "regvalue" };
                    entries.push(serde_json::json!({"kind": kind, "original": it.path, "value": it.value, "stored": format!("reg{i}.reg")}));
                }
            }
        }
        if backup {
            let manifest = serde_json::json!({"app": app, "created": crate::sys::stamp(), "entries": entries});
            fs::write(dir.join("manifest.json"), manifest.to_string()).map_err(|e| format!("Couldn't write the backup manifest ({e})."))?;
        }

        let (mut gone, mut failed) = (0, 0);
        let mut removed = Vec::with_capacity(items.len());
        for it in items {
            let p = Path::new(&it.path);
            // Checked again right before deleting, in case something changed during the backup.
            let ok = match it.kind {
                Kind::Dir => fs::symlink_metadata(p).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink()) && engine::is_safe_path(ctx, p) && fs::remove_dir_all(p).is_ok(),
                Kind::File => fs::symlink_metadata(p).is_ok_and(|m| m.is_file()) && engine::is_safe_path(ctx, p) && engine::remove(p).is_ok(),
                Kind::Reg => reg_cmd(&["delete", &it.path, "/f"]),
                Kind::RegValue => delete_value(&it.path, &it.value),
            };
            removed.push(ok);
            if ok { gone += 1 } else { failed += 1 }
        }
        let message = format!("Removed {gone} leftover item{}{}.{}", if gone == 1 { "" } else { "s" },
            if failed > 0 { format!(" ({failed} couldn't be removed, try Administrator)") } else { String::new() },
            if backup { " A backup was saved; restore it any time from Backups." } else { "" });
        Ok(Deleted { message, removed })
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
        // A shared key: only our value goes, the other one stays.
        let shared = r"HKCU\Software\StillRoundTripShared";
        assert!(engine::command("reg").args(["add", shared, "/v", "ours", "/d", "a", "/f"]).status().unwrap().success());
        assert!(engine::command("reg").args(["add", shared, "/v", "theirs", "/d", "b", "/f"]).status().unwrap().success());
        let lnk = std::env::temp_dir().join("StillRoundTripApp.lnk");
        std::fs::write(&lnk, "shortcut").unwrap();
        let items = vec![
            Leftover::new(Kind::Dir, dir.to_string_lossy().into(), String::new(), 5),
            Leftover::new(Kind::Reg, key.into(), String::new(), 0),
            Leftover::new(Kind::RegValue, shared.into(), "ours".into(), 0),
            Leftover::new(Kind::File, lnk.to_string_lossy().into(), String::new(), 8),
        ];
        let query = |k: &str, v: &str| engine::command("reg").args(["query", k, "/v", v]).status().unwrap().success();
        let done = delete_with_backup(&Ctx::new(false), "StillRoundTripApp", &items, true).unwrap();
        assert!(done.message.starts_with("Removed 4"), "{}", done.message);
        assert_eq!(done.removed, [true; 4]);
        assert!(!dir.exists() && !lnk.exists());
        assert!(!query(shared, "ours") && query(shared, "theirs"), "only the selected value is deleted");
        let b = list_backups().into_iter().find(|b| b.app == "StillRoundTripApp").expect("backup listed");
        assert!(restore(&b.dir).unwrap().starts_with("Restored 4"));
        assert_eq!(std::fs::read_to_string(dir.join("sub").join("a.txt")).unwrap(), "hello");
        assert_eq!(std::fs::read_to_string(&lnk).unwrap(), "shortcut");
        assert!(engine::command("reg").args(["query", key]).status().unwrap().success());
        assert!(query(shared, "ours") && query(shared, "theirs"));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_file(&lnk);
        let _ = std::fs::remove_dir_all(&b.dir);
        let _ = engine::command("reg").args(["delete", key, "/f"]).status();
        let _ = engine::command("reg").args(["delete", shared, "/f"]).status();
    }

    #[cfg(windows)]
    #[test]
    fn scan_modes_find_more_as_they_widen_and_never_check_items() {
        // A fake app: install folder under LocalAppData\Programs, a Temp folder, a SendTo shortcut
        // that points into the install folder, a MuiCache value and a vendor\app registry key.
        let local = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap());
        let appdata = std::path::PathBuf::from(std::env::var_os("APPDATA").unwrap());
        let install = local.join(r"Programs\StillScanModeApp");
        let temp = local.join(r"Temp\StillScanModeApp");
        let sendto = appdata.join(r"Microsoft\Windows\SendTo\Send with StillScanModeApp.lnk");
        std::fs::create_dir_all(&install).unwrap();
        std::fs::create_dir_all(&temp).unwrap();
        std::fs::write(install.join("app.exe"), "x").unwrap();
        // Shortcuts store their target as UTF-16.
        let target: Vec<u8> = install.join("app.exe").to_string_lossy().encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        std::fs::write(&sendto, target).unwrap();
        let mui = r"HKCU\Software\Classes\Local Settings\Software\Microsoft\Windows\Shell\MuiCache";
        let mui_value = format!(r"{}\app.exe.FriendlyAppName", install.display());
        assert!(engine::command("reg").args(["add", mui, "/v", &mui_value, "/d", "Still Scan Mode App", "/f"]).status().unwrap().success());
        let vendor_key = r"HKCU\Software\StillTestVendor\StillScanModeApp";
        assert!(engine::command("reg").args(["add", vendor_key, "/v", "x", "/d", "1", "/f"]).status().unwrap().success());

        let app = AppEntry { name: "StillScanModeApp 1.0".into(), publisher: "StillTestVendor".into(), version: "1.0".into(), uninstall: String::new(),
            location: install.to_string_lossy().into(), key: r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\StillScanModeApp".into() };
        let ctx = Ctx::new(false);
        let scan = |mode| find_leftovers(&ctx, &app, mode);
        let has = |items: &[Leftover], kind: Kind, path: &str| items.iter().any(|l| l.kind == kind && l.path.eq_ignore_ascii_case(path));
        let has_value = |items: &[Leftover]| items.iter().any(|l| l.kind == Kind::RegValue && l.value.eq_ignore_ascii_case(&mui_value));

        let safe = scan(ScanMode::Safe);
        let moderate = scan(ScanMode::Moderate);
        let advanced = scan(ScanMode::Advanced);
        let cleanup = || {
            let _ = std::fs::remove_dir_all(&install);
            let _ = std::fs::remove_dir_all(&temp);
            let _ = std::fs::remove_file(&sendto);
            let _ = engine::command("reg").args(["delete", mui, "/v", &mui_value, "/f"]).status();
            let _ = engine::command("reg").args(["delete", r"HKCU\Software\StillTestVendor", "/f"]).status();
        };
        cleanup();

        assert!(has(&safe, Kind::Dir, &install.to_string_lossy()), "safe: install folder {safe:?}");
        assert!(has(&safe, Kind::Reg, vendor_key), "safe: Software\\<publisher>\\<app> key");
        assert!(!has(&safe, Kind::Dir, &temp.to_string_lossy()) && !has(&safe, Kind::File, &sendto.to_string_lossy()) && !has_value(&safe));

        assert!(has(&moderate, Kind::Dir, &temp.to_string_lossy()), "moderate: temp folder {moderate:?}");
        assert!(has(&moderate, Kind::File, &sendto.to_string_lossy()), "moderate: shortcut pointing into the install folder");
        assert!(has_value(&moderate), "moderate: MuiCache value pointing into the install folder");

        assert!(advanced.len() >= moderate.len());
        for items in [&safe, &moderate, &advanced] {
            assert!(items.iter().all(|l| !l.selected), "nothing starts checked");
            assert!(items.iter().all(|l| !l.path.eq_ignore_ascii_case(r"HKCU\Software\StillTestVendor")), "never the whole vendor key");
        }
        // Registry items are listed before files and folders.
        let first_file = advanced.iter().position(|l| !l.is_registry()).unwrap_or(advanced.len());
        assert!(advanced[first_file..].iter().all(|l| !l.is_registry()));
    }

    /// Read-only look at what each mode finds for a real installed app, to check for false positives.
    /// Bash:       STILL_SCAN_APP="App name" cargo test print_leftovers -- --ignored --nocapture
    /// PowerShell: $env:STILL_SCAN_APP = "App name"; cargo test print_leftovers -- --ignored --nocapture
    /// For an app already uninstalled, also set STILL_SCAN_LOCATION to the folder it was installed in.
    #[test]
    #[ignore]
    fn print_leftovers() {
        let wanted = std::env::var("STILL_SCAN_APP").unwrap_or_default().to_lowercase();
        let mut apps: Vec<AppEntry> = list_apps().into_iter().filter(|a| !wanted.is_empty() && a.name.to_lowercase().contains(&wanted)).collect();
        if let (true, Ok(location)) = (apps.is_empty() && !wanted.is_empty(), std::env::var("STILL_SCAN_LOCATION")) {
            let name = std::env::var("STILL_SCAN_APP").unwrap_or_default();
            apps.push(AppEntry { name, publisher: String::new(), version: String::new(), uninstall: String::new(), location, key: String::new() });
        }
        for app in apps {
            println!("== {} | publisher {:?} | location {:?}", app.name, app.publisher, app.location);
            for mode in ScanMode::ALL {
                let found = find_leftovers(&Ctx::new(false), &app, mode);
                println!("  {} ({} items)", mode.title(), found.len());
                for l in found { println!("    {:?} {}", l.kind, l.label()); }
            }
        }
    }

    #[test]
    fn prune_drops_items_covered_by_a_listed_folder_or_key() {
        let sep = std::path::MAIN_SEPARATOR;
        let items = vec![
            Leftover::new(Kind::Dir, format!("{sep}a{sep}app"), String::new(), 1),
            Leftover::new(Kind::File, format!("{sep}a{sep}app{sep}x.lnk"), String::new(), 1),
            Leftover::new(Kind::Dir, format!("{sep}a{sep}app{sep}sub"), String::new(), 1),
            Leftover::new(Kind::Dir, format!("{sep}a{sep}application"), String::new(), 1),
            Leftover::new(Kind::Reg, r"HKCU\Software\App".into(), String::new(), 0),
            Leftover::new(Kind::Reg, r"HKCU\Software\App\Sub".into(), String::new(), 0),
            Leftover::new(Kind::RegValue, r"HKCU\Software\App".into(), "v".into(), 0),
            Leftover::new(Kind::RegValue, r"HKCU\Software\Shared".into(), "v".into(), 0),
            Leftover::new(Kind::RegValue, r"HKCU\Software\Shared".into(), "V".into(), 0),
        ];
        let kept: Vec<String> = prune(items).iter().map(Leftover::label).collect();
        assert_eq!(kept, [r"HKCU\Software\App".to_string(), r"HKCU\Software\Shared  →  v".into(), format!("{sep}a{sep}app"), format!("{sep}a{sep}application")]);
    }

    #[test]
    fn names_are_cleaned_and_generic_ones_rejected() {
        assert_eq!(clean_name("Foo Bar (x64) 1.2.3"), "Foo Bar");
        assert_eq!(clean_name("Foo Bar 2.0"), "Foo Bar");
        assert!(usable("foobar") && !usable("microsoft") && !usable("abc"));
        // Install folder names that would match other products are not used as app names.
        assert!(resembles("audacity", "audacity4") && resembles("greenshot", "greenshot"));
        assert!(!resembles("brave", "application") && !resembles("epicgameslauncher", "launcher"));
        // Prefetch names, as in Revo's LocalSend result; a dash inside the program name is kept.
        assert_eq!(prefetch_program("LOCALSEND_APP.EXE-47D19E14"), "localsendapp");
        assert_eq!(prefetch_program("BRAVE-UPDATE.EXE-1A2B3C4D"), "braveupdate");
        assert_eq!(alnum("Foo-Bar 2"), "foobar2");
    }
}
