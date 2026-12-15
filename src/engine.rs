//! Cleanup engine: a port of the reviewed Core.ps1 with the same targets and safety rules,
//! extended with macOS and Linux cache locations.
//! Deletes only files; never follows symlinks/junctions or touches cloud placeholders;
//! skips files written in the last 10 minutes (except personal folders); re-checks every
//! path right before deleting it.

use std::collections::HashSet;
use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf, MAIN_SEPARATOR_STR as SEP};
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, SystemTime};
use rayon::prelude::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Risk { Normal, Review, High }

/// Non-file kinds exist only on Windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub enum Kind { Files, Dism, App, Store, Profile }

#[derive(Clone, Debug)]
pub struct Target {
    pub id: String,
    pub name: String,
    pub path: String,
    pub group: String,
    pub level: u8,
    pub risk: Risk,
    pub kind: Kind,
}

#[derive(Clone, Debug)]
pub struct Item {
    pub target: Target,
    pub bytes: u64,
    pub count: u64,
    pub selected: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Report {
    pub removed: u64,
    pub bytes: u64,
    pub failed: u64,
    pub completed: u64,
    pub log: PathBuf,
}

pub struct Ctx {
    pub app_root: PathBuf,
    pub log_root: PathBuf,
    pub cutoff: SystemTime,
    #[cfg_attr(not(windows), allow(dead_code))]
    pub admin: bool,
}

impl Ctx {
    pub fn new(admin: bool) -> Self {
        Ctx {
            app_root: app_root(),
            log_root: log_root(),
            cutoff: SystemTime::now() - Duration::from_secs(600),
            admin,
        }
    }
}

/// Folder that must never be cleaned: the exe's folder, or the whole .app bundle on macOS.
fn app_root() -> PathBuf {
    let exe = std::env::current_exe().ok().and_then(|p| fs::canonicalize(p).ok()).unwrap_or_default();
    let dir = exe.parent().map(Path::to_path_buf).unwrap_or_default();
    if cfg!(target_os = "macos") {
        if let Some(bundle) = exe.ancestors().find(|a| a.extension().is_some_and(|e| e == "app")) {
            return bundle.to_path_buf();
        }
    }
    dir
}

fn env_path(key: &str) -> Option<PathBuf> {
    std::env::var_os(key).filter(|v| !v.is_empty()).map(PathBuf::from)
}

fn home() -> PathBuf {
    env_path(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).unwrap_or_default()
}

pub fn log_root() -> PathBuf {
    if cfg!(windows) {
        env_path("LOCALAPPDATA").unwrap_or_default().join("StillCleanup").join("Logs")
    } else if cfg!(target_os = "macos") {
        home().join("Library/Logs/Still")
    } else {
        env_path("XDG_STATE_HOME").unwrap_or_else(|| home().join(".local/state")).join("still/logs")
    }
}

fn norm(p: &Path) -> String {
    let s = p.to_string_lossy();
    // Windows accepts both separators; compare in one spelling so `D:/x` matches `D:\x`.
    let s = if cfg!(windows) { s.replace('/', SEP) } else { s.into_owned() };
    let s = s.trim_end_matches(SEP);
    // Windows and default macOS volumes are case-insensitive; Linux is not.
    if cfg!(target_os = "linux") { s.to_string() } else { s.to_lowercase() }
}

/// `p` is strictly inside `root`.
pub fn is_within(p: &Path, root: &Path) -> bool {
    norm(p).starts_with(&(norm(root) + SEP))
}

fn same_or_within(p: &Path, root: &Path) -> bool {
    !root.as_os_str().is_empty() && (norm(p) == norm(root) || is_within(p, root))
}

/// Symlinks, junctions, offline and cloud-only files are never entered or deleted.
#[cfg(windows)]
fn unsafe_meta(m: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const REPARSE_POINT: u32 = 0x400;
    const OFFLINE: u32 = 0x1000;
    const RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000; // OneDrive "online-only" files
    m.file_attributes() & (REPARSE_POINT | OFFLINE | RECALL_ON_DATA_ACCESS) != 0
}
#[cfg(not(windows))]
fn unsafe_meta(m: &fs::Metadata) -> bool {
    m.file_type().is_symlink()
}

/// Mirrors Is-SafePath: absolute local path, not a filesystem root, not the app or log
/// folder, and no symlink/reparse component anywhere from the path up to the root.
pub fn is_safe_path(ctx: &Ctx, p: &Path) -> bool {
    let Ok(p) = std::path::absolute(p) else { return false };
    if p.components().any(|c| matches!(c, Component::ParentDir)) { return false; }
    if cfg!(windows) && p.to_string_lossy().starts_with("\\\\") { return false; }
    if !p.components().any(|c| matches!(c, Component::Normal(_))) { return false; }
    if same_or_within(&p, &ctx.app_root) || same_or_within(&p, &ctx.log_root) { return false; }
    for a in p.ancestors() {
        if a.as_os_str().is_empty() { break; }
        match fs::symlink_metadata(a) {
            Ok(m) if !unsafe_meta(&m) => {}
            _ => return false,
        }
    }
    true
}

/// Deletable files found in one directory: (path, size).
pub type Batch = Vec<(PathBuf, u64)>;
type Visit<'a> = dyn Fn(&Path, Batch) + Sync + 'a;

/// Mirrors Get-SafeFiles, walking directories in parallel. The root's whole ancestor chain
/// is verified once; after that every entry is checked as it is listed, so a directory is
/// only entered if it and all its ancestors are real (non-link, non-cloud) directories.
/// `visit` gets each directory's eligible files as one batch.
pub fn walk(ctx: &Ctx, root: &Path, personal: bool, visit: &Visit) {
    if !is_safe_path(ctx, root) { return; }
    // Snapshot once per walk instead of locking the exclusions list for every path.
    let exclusions = EXCLUDE.read().unwrap_or_else(|e| e.into_inner()).clone();
    rayon::scope(|s| walk_dir(s, ctx, root, root.to_path_buf(), personal, visit, &exclusions));
}

static EXCLUDE: std::sync::RwLock<Vec<String>> = std::sync::RwLock::new(Vec::new());
/// User scan exclusions: a full path (and everything under it) or a bare folder/file name.
pub fn set_exclusions(v: Vec<String>) { *EXCLUDE.write().unwrap() = v; }
fn excluded(path: &Path, rules: &[String]) -> bool {
    // A path rule covers the path itself (a file or folder) and everything under it.
    rules.iter().any(|rule| if rule.contains(['\\', '/']) { same_or_within(path, Path::new(rule)) } else { path.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(rule)) })
}

fn walk_dir<'s>(s: &rayon::Scope<'s>, ctx: &'s Ctx, root: &'s Path, dir: PathBuf, personal: bool, visit: &'s Visit<'s>, exclusions: &'s [String]) {
    let Ok(entries) = fs::read_dir(&dir) else { return };
    let mut files = Vec::new();
    for entry in entries.flatten() {
        // DirEntry metadata never follows links, and on Windows comes free with the listing.
        let Ok(meta) = entry.metadata() else { continue };
        if unsafe_meta(&meta) { continue; }
        let path = entry.path();
        if same_or_within(&path, &ctx.app_root) || same_or_within(&path, &ctx.log_root) || excluded(&path, exclusions) { continue; }
        if meta.is_dir() {
            s.spawn(move |s| walk_dir(s, ctx, root, path, personal, visit, exclusions));
        } else if (personal || meta.modified().map(|m| m < ctx.cutoff).unwrap_or(false)) && is_within(&path, root) {
            files.push((path, meta.len()));
        }
    }
    if !files.is_empty() { visit(&dir, files); }
}

/// Deletes one file. On Windows, clear the read-only attribute and retry if needed.
#[cfg(windows)]
pub fn remove(path: &Path) -> std::io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            let mut perm = fs::symlink_metadata(path)?.permissions();
            if !perm.readonly() { return Err(e); }
            #[allow(clippy::permissions_set_readonly_false)]
            perm.set_readonly(false);
            fs::set_permissions(path, perm)?;
            fs::remove_file(path)
        }
        r => r,
    }
}

/// On Unix, unlink permission comes from the containing directory; changing a file's mode
/// cannot fix a denied unlink and would otherwise mutate a file that remains in place.
#[cfg(not(windows))]
pub fn remove(path: &Path) -> std::io::Result<()> { fs::remove_file(path) }

/// Names that look like system, driver or runtime software are never offered for uninstall.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn is_protected_app(name_and_publisher: &str) -> bool {
    const TERMS: &[&str] = &[
        "microsoft", "windows", "nvidia", "advanced micro devices", "intel", "realtek", "qualcomm", "broadcom",
        "driver", "firmware", "runtime", "redistributable", ".net", "chipset", "security", "antivirus", "defender",
        "bios", "update", "audio", "bluetooth", "synaptics", "elan", "vc++", "openal", "vulkan", "directx", "visual c++",
    ];
    let s = name_and_publisher.to_lowercase();
    TERMS.iter().any(|t| s.contains(t)) || s.split(|c: char| !c.is_alphanumeric()).any(|w| w == "amd")
}

/// A console-less command (no flashing window on Windows).
pub fn command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut c = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    c
}

fn ps(script: &str) -> (bool, String) {
    match command("powershell.exe").args(["-NoProfile", "-NonInteractive", "-Command", script]).output() {
        Ok(o) => (o.status.success(), String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr)),
        Err(e) => (false, e.to_string()),
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
fn json_rows(text: &str) -> Vec<serde_json::Value> {
    match serde_json::from_str::<serde_json::Value>(text.trim()) {
        Ok(serde_json::Value::Array(a)) => a,
        Ok(v @ serde_json::Value::Object(_)) => vec![v],
        _ => vec![],
    }
}

const STORE_ALLOW: &[&str] = &[
    "Microsoft.BingNews", "Microsoft.BingWeather", "Microsoft.MicrosoftSolitaireCollection", "Microsoft.Todos",
    "Microsoft.WindowsFeedbackHub", "Microsoft.GetHelp", "Microsoft.Getstarted", "Microsoft.People",
    "Microsoft.Clipchamp", "Clipchamp.Clipchamp",
];

fn valid_package(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "._-~".contains(c))
}

fn valid_sid(s: &str) -> bool {
    s.starts_with("S-1-") && s[4..].chars().all(|c| c.is_ascii_digit() || c == '-')
}

fn ps_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

fn store_allow_list() -> String {
    STORE_ALLOW.iter().map(|s| ps_quote(s)).collect::<Vec<_>>().join(",")
}

struct Adder<'a> {
    ctx: &'a Ctx,
    out: Vec<Target>,
}

impl Adder<'_> {
    fn add(&mut self, id: impl Into<String>, name: &str, path: PathBuf, group: &str, level: u8, risk: Risk) {
        if path.as_os_str().is_empty() || !path.is_dir() || !is_safe_path(self.ctx, &path) { return; }
        self.out.push(Target { id: id.into(), name: name.into(), path: path.to_string_lossy().into(), group: group.into(), level, risk, kind: Kind::Files });
    }
    fn subdirs(path: &Path) -> Vec<(String, PathBuf)> {
        fs::read_dir(path).into_iter().flatten().flatten()
            .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
            .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
            .collect()
    }
}

/// Folder targets for this machine (cheap: a few directory checks).
fn file_targets(ctx: &Ctx, level: u8) -> Vec<Target> {
    let mut a = Adder { ctx, out: Vec::new() };
    platform_targets(&mut a);
    developer_cache_targets(&mut a);
    if level >= 2 { a.out.extend(project_targets(ctx)); }
    privacy_targets(&mut a);
    for p in personal_folders() {
        a.add(format!("personal-{p}"), p, home().join(p), "Personal files (permanent)", 3, Risk::High);
    }
    if level >= PRIVACY { a.out.retain(|t| t.group == "Privacy"); } else { a.out.retain(|t| t.level <= level && t.group != "Privacy"); }
    // One folder listed under two ids would be counted twice in the scan totals.
    let mut seen = HashSet::new();
    a.out.retain(|t| seen.insert(norm(Path::new(&t.path))));
    a.out
}

/// Known regenerable tool caches. These are deliberately review-only: removing them can make
/// the next build or package install download data again, and some teams work offline.
fn developer_cache_targets(a: &mut Adder<'_>) {
    let h = home();
    let mut caches = vec![
        ("cargo-registry", "Rust Cargo registry (downloads and sources)", h.join(".cargo/registry")),
        ("cargo-git", "Rust Cargo Git dependency cache", h.join(".cargo/git/db")),
        ("gradle", "Gradle dependency and build cache", h.join(".gradle/caches")),
        ("maven", "Maven downloaded artifacts", h.join(".m2/repository")),
        ("nuget", "NuGet package cache", h.join(".nuget/packages")),
    ];
    #[cfg(windows)]
    {
        let local = env_path("LOCALAPPDATA").unwrap_or_default();
        caches.extend([
            ("npm", "npm package cache", local.join("npm-cache")),
            ("yarn", "Yarn package cache", local.join("Yarn/Cache")),
            ("pnpm", "pnpm package store", local.join("pnpm/store")),
            ("pip", "Python pip package cache", local.join("pip/Cache")),
            ("uv", "Python uv package cache", local.join("uv/cache")),
            ("ccache", "C and C++ compiler cache", h.join(".cache/ccache")),
        ]);
    }
    #[cfg(target_os = "macos")]
    caches.extend([
        ("npm", "npm package cache", h.join(".npm/_cacache")),
        ("yarn", "Yarn package cache", h.join("Library/Caches/Yarn")),
        ("pnpm", "pnpm package store", h.join("Library/pnpm/store")),
        ("pip", "Python pip package cache", h.join("Library/Caches/pip")),
        ("uv", "Python uv package cache", h.join("Library/Caches/uv")),
        ("ccache", "C and C++ compiler cache", h.join(".cache/ccache")),
    ]);
    #[cfg(target_os = "linux")]
    {
        // These tools follow XDG_CACHE_HOME when it is set.
        let cache = env_path("XDG_CACHE_HOME").unwrap_or_else(|| h.join(".cache"));
        caches.extend([
            ("npm", "npm package cache", h.join(".npm/_cacache")),
            ("yarn", "Yarn package cache", cache.join("yarn")),
            ("pnpm", "pnpm package store", h.join(".local/share/pnpm/store")),
            ("pip", "Python pip package cache", cache.join("pip")),
            ("uv", "Python uv package cache", cache.join("uv")),
            ("ccache", "C and C++ compiler cache", cache.join("ccache")),
        ]);
    }
    for (id, name, path) in caches {
        a.add(format!("deep-dev-{id}"), name, path, "Developer caches (review)", 2, Risk::Review);
    }
    #[cfg(target_os = "macos")]
    a.add("deep-xcode-derived", "Xcode DerivedData (build indexes and outputs)", h.join("Library/Developer/Xcode/DerivedData"), "Developer caches (review)", 2, Risk::Review);
}

/// Finds generated dependency/build directories in common project folders. The scan is bounded,
/// skips links and heavyweight generated trees, and returns review-only targets that are never
/// preselected by Quick Clean or Smart Select.
fn project_targets(ctx: &Ctx) -> Vec<Target> {
    let h = home();
    let roots = ["Projects", "Developer", "Documents", "Desktop", "source", "src", "workspace", "work", "dev", "repos", "github"];
    let exclusions = EXCLUDE.read().unwrap_or_else(|e| e.into_inner()).clone();
    let mut stack: Vec<(PathBuf, usize)> = roots.iter().map(|name| h.join(name)).filter(|p| is_safe_path(ctx, p)).map(|p| (p, 0)).collect();
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut visited = 0usize;
    while let Some((dir, depth)) = stack.pop() {
        if visited >= 10_000 || out.len() >= 120 { break; }
        let canonical = fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone());
        if !seen.insert(canonical) { continue; }
        visited += 1;
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if excluded(&path, &exclusions) { continue; }
            let Ok(meta) = fs::symlink_metadata(&path) else { continue };
            if unsafe_meta(&meta) || !meta.is_dir() { continue; }
            let folder = path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
            let parent = path.parent().unwrap_or(Path::new("."));
            let artifact = match folder.as_str() {
                "node_modules" if parent.join("package.json").is_file() => Some(("Node.js dependencies", "node")),
                "target" if parent.join("Cargo.toml").is_file() => Some(("Rust build output", "rust")),
                "target" if parent.join("pom.xml").is_file() => Some(("Maven build output", "maven")),
                ".venv" | "venv" if path.join("pyvenv.cfg").is_file() => Some(("Python virtual environment", "python")),
                ".next" if parent.join("package.json").is_file() => Some(("Next.js build output", "next")),
                ".build" if parent.join("Package.swift").is_file() => Some(("Swift Package build output", "swift")),
                ".godot" if parent.join("project.godot").is_file() => Some(("Godot import and shader cache", "godot")),
                ".dart_tool" if parent.join("pubspec.yaml").is_file() => Some(("Dart package cache", "dart")),
                "bin" | "obj" if fs::read_dir(parent).is_ok_and(|items| items.flatten().any(|e| e.path().extension().is_some_and(|x| x == "csproj" || x == "fsproj"))) => Some((".NET build output", "dotnet")),
                "build" if ["build.gradle", "build.gradle.kts", "CMakeLists.txt", "project.godot", "pubspec.yaml"].iter().any(|marker| parent.join(marker).is_file()) => Some(("Project build output", "build")),
                _ => None,
            };
            if let Some((label, _kind)) = artifact {
                let project = parent.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let name = format!("{label}: {project}");
                let digest = blake3::hash(path.to_string_lossy().as_bytes()).to_hex().to_string();
                let mut adder = Adder { ctx, out: Vec::new() };
                adder.add(format!("project-{digest}"), &name, path, "Project build artifacts (review)", 2, Risk::Review);
                out.extend(adder.out);
                continue;
            }
            // Do not descend into large generated folders that are not recognized projects.
            if matches!(folder.as_str(), ".git" | "node_modules" | "target" | ".venv" | "venv" | ".next" | ".build" | ".godot" | ".dart_tool" | "bin" | "obj" | "build" | "dist" | ".cache" | ".gradle" | ".cargo" | ".idea") { continue; }
            if depth < 6 { stack.push((path, depth + 1)); }
        }
    }
    out
}

/// Pseudo-level of the Privacy Cleanup mode: it lists only the "Privacy" group.
pub const PRIVACY: u8 = 4;

/// Browsing traces: recent-files lists and per-profile site data. Folders only, never whole profiles.
#[allow(unused_variables, unused_assignments, unused_mut)]
fn privacy_targets(a: &mut Adder) {
    let h = home();
    let mut browsers: Vec<(&str, PathBuf)> = Vec::new();
    #[cfg(windows)]
    {
        let l = env_path("LOCALAPPDATA").unwrap_or_default();
        browsers = vec![("Chrome", l.join("Google\\Chrome\\User Data")), ("Edge", l.join("Microsoft\\Edge\\User Data")), ("Brave", l.join("BraveSoftware\\Brave-Browser\\User Data"))];
        a.add("priv-recent", "Recent files list", env_path("APPDATA").unwrap_or_default().join("Microsoft\\Windows\\Recent"), "Privacy", PRIVACY, Risk::Normal);
    }
    #[cfg(target_os = "macos")]
    {
        let s = h.join("Library/Application Support");
        browsers = vec![("Chrome", s.join("Google/Chrome")), ("Edge", s.join("Microsoft Edge")), ("Brave", s.join("BraveSoftware/Brave-Browser"))];
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let c = h.join(".config");
        browsers = vec![("Chrome", c.join("google-chrome")), ("Edge", c.join("microsoft-edge")), ("Brave", c.join("BraveSoftware/Brave-Browser")), ("Chromium", c.join("chromium"))];
        a.add("priv-thumbs", "Image thumbnails", h.join(".cache/thumbnails"), "Privacy", PRIVACY, Risk::Normal);
    }
    for (name, root) in browsers {
        for (pn, dir) in Adder::subdirs(&root) {
            let is_profile = pn == "Default" || pn.strip_prefix("Profile ").is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
            if !is_profile { continue; }
            for (sub, label) in [("Network", "Cookies and network state (signs you out)"), ("Local Storage", "Site data (signs you out)"), ("Session Storage", "Tab session data"), ("Service Worker", "Site background data"), ("IndexedDB", "Site databases")] {
                a.add(format!("priv-{name}-{pn}-{sub}"), &format!("{name} / {pn} / {label}"), dir.join(sub), "Privacy", PRIVACY, Risk::Review);
            }
        }
    }
}

/// App, Store, profile and DISM targets (Windows only). The slow lookups behind these
/// (registry, winget, PowerShell) run only for modes that can show them.
#[allow(unused_variables, unused_mut)]
fn extra_targets(ctx: &Ctx, level: u8) -> Vec<Target> {
    let mut out: Vec<Target> = Vec::new();
    #[cfg(windows)]
    if level < PRIVACY { windows_extras(ctx, level, &mut out); }
    out.retain(|t| t.level <= level);
    out
}

fn is_extra_id(id: &str) -> bool {
    id == "dism" || id.starts_with("app-uninstall-") || id.starts_with("store-") || id.starts_with("profile-")
}

fn personal_folders() -> &'static [&'static str] {
    if cfg!(windows) { &["Desktop", "Documents", "Downloads", "Pictures", "Music", "Videos", "Saved Games"] }
    else if cfg!(target_os = "macos") { &["Desktop", "Documents", "Downloads", "Pictures", "Music", "Movies"] }
    else { &["Desktop", "Documents", "Downloads", "Pictures", "Music", "Videos"] }
}

#[cfg(windows)]
fn platform_targets(a: &mut Adder) {
    let local = env_path("LOCALAPPDATA").unwrap_or_default();
    let roam = env_path("APPDATA").unwrap_or_default();
    let win = env_path("windir").unwrap_or_else(|| PathBuf::from("C:\\Windows"));
    a.add("user-temp", "User temporary files", local.join("Temp"), "Temporary files", 1, Risk::Normal);
    if a.ctx.admin { a.add("win-temp", "Windows temporary files", win.join("Temp"), "Temporary files", 1, Risk::Normal); }
    a.add("dx", "DirectX shader cache", local.join("D3DSCache"), "Graphics caches", 1, Risk::Normal);
    for p in ["NVIDIA\\DXCache", "NVIDIA\\GLCache", "NVIDIA\\ComputeCache", "AMD\\DxCache", "AMD\\GLCache", "AMD\\DxcCache", "Intel\\ShaderCache"] {
        a.add(format!("gpu-{p}"), p, local.join(p), "Graphics caches", 1, Risk::Normal);
    }
    for p in ["discord\\Cache", "discord\\Code Cache", "discord\\GPUCache", "discordcanary\\Cache", "Spotify\\Browser\\Cache", "Microsoft\\Windows\\INetCache"] {
        a.add(format!("app-{p}"), p, roam.join(p), "App caches", 1, Risk::Normal);
        if p.starts_with("Microsoft") { a.add("inet", "Internet temporary cache", local.join(p), "App caches", 1, Risk::Normal); }
    }
    for b in ["Google\\Chrome\\User Data", "Microsoft\\Edge\\User Data", "BraveSoftware\\Brave-Browser\\User Data"] {
        let browser = b.split('\\').next().unwrap_or(b);
        for (pn, dir) in Adder::subdirs(&local.join(b)) {
            let is_profile = pn == "Default" || pn.strip_prefix("Profile ").is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
            if !is_profile { continue; }
            for c in ["Cache", "Code Cache", "GPUCache"] {
                a.add(format!("{b}-{pn}-{c}"), &format!("{browser} / {pn} / {c}"), dir.join(c), "Browser caches", 1, Risk::Normal);
            }
        }
    }
    for (pn, dir) in Adder::subdirs(&local.join("Mozilla\\Firefox\\Profiles")) {
        a.add(format!("ff-{pn}"), &format!("Firefox / {pn}"), dir.join("cache2"), "Browser caches", 1, Risk::Normal);
    }
    for p in ["CrashDumps", "Microsoft\\Windows\\WER\\ReportArchive", "Microsoft\\Windows\\WER\\ReportQueue", "Microsoft\\Windows\\Explorer\\ThumbCacheToDelete",
              "Microsoft\\Windows\\DeliveryOptimization\\Cache", "NuGet\\v3-cache", "Unity\\cache", "UnrealEngine\\Common\\DerivedDataCache"] {
        a.add(format!("deep-{p}"), p, local.join(p), "Old assets and diagnostics", 2, Risk::Review);
    }
    for p in ["Unity\\Asset Store-5.x", "Unity\\Asset Store", "npm-cache"] {
        a.add(format!("asset-{p}"), p, roam.join(p), "Downloaded asset caches", 2, Risk::Review);
    }
    if a.ctx.admin {
        let pd = env_path("ProgramData").unwrap_or_else(|| PathBuf::from("C:\\ProgramData"));
        for p in ["Microsoft\\Windows\\WER\\ReportArchive", "Microsoft\\Windows\\WER\\ReportQueue", "NVIDIA Corporation\\NV_Cache"] {
            a.add(format!("system-{p}"), p, pd.join(p), "System diagnostics and caches", 2, Risk::Review);
        }
    }
}

#[cfg(target_os = "macos")]
fn platform_targets(a: &mut Adder) {
    let h = home();
    let caches = h.join("Library/Caches");
    let support = h.join("Library/Application Support");
    // $TMPDIR lives under /var, itself a symlink to /private/var: resolve it first.
    if let Ok(t) = fs::canonicalize(std::env::temp_dir()) { a.add("user-temp", "User temporary files", t, "Temporary files", 1, Risk::Normal); }
    for (id, name, rel) in [("chrome", "Chrome", "Google/Chrome"), ("edge", "Edge", "com.microsoft.edgemac"), ("brave", "Brave", "BraveSoftware/Brave-Browser"), ("arc", "Arc", "Arc")] {
        a.add(format!("browser-{id}"), &format!("{name} cache"), caches.join(rel), "Browser caches", 1, Risk::Normal);
    }
    for (pn, dir) in Adder::subdirs(&caches.join("Firefox/Profiles")) {
        a.add(format!("ff-{pn}"), &format!("Firefox / {pn}"), dir.join("cache2"), "Browser caches", 1, Risk::Normal);
    }
    for p in ["discord/Cache", "discord/Code Cache", "discord/GPUCache"] {
        a.add(format!("app-{p}"), p, support.join(p), "App caches", 1, Risk::Normal);
    }
    a.add("app-spotify", "Spotify cache", caches.join("com.spotify.client"), "App caches", 1, Risk::Normal);
    // npm, pip, Yarn and Xcode DerivedData are listed once, in developer_cache_targets.
    for (id, name, path) in [
        ("sim-caches", "Simulator caches", h.join("Library/Developer/CoreSimulator/Caches")),
        ("pods", "CocoaPods cache", caches.join("CocoaPods")),
        ("homebrew", "Homebrew downloads", caches.join("Homebrew")),
    ] {
        a.add(format!("deep-{id}"), name, path, "Developer caches", 2, Risk::Review);
    }
    a.add("deep-logs", "User logs", h.join("Library/Logs/DiagnosticReports"), "Old assets and diagnostics", 2, Risk::Review);
}

#[cfg(all(unix, not(target_os = "macos")))]
fn platform_targets(a: &mut Adder) {
    let h = home();
    let cache = env_path("XDG_CACHE_HOME").unwrap_or_else(|| h.join(".cache"));
    let config = env_path("XDG_CONFIG_HOME").unwrap_or_else(|| h.join(".config"));
    a.add("thumbs", "Thumbnails", cache.join("thumbnails"), "Temporary files", 1, Risk::Normal);
    a.add("gpu-mesa", "Mesa shader cache", cache.join("mesa_shader_cache"), "Graphics caches", 1, Risk::Normal);
    a.add("gpu-nv", "NVIDIA GL cache", h.join(".nv/GLCache"), "Graphics caches", 1, Risk::Normal);
    for (id, name, rel) in [("chrome", "Chrome", "google-chrome"), ("chromium", "Chromium", "chromium"), ("edge", "Edge", "microsoft-edge"), ("brave", "Brave", "BraveSoftware")] {
        a.add(format!("browser-{id}"), &format!("{name} cache"), cache.join(rel), "Browser caches", 1, Risk::Normal);
    }
    for (pn, dir) in Adder::subdirs(&cache.join("mozilla/firefox")) {
        a.add(format!("ff-{pn}"), &format!("Firefox / {pn}"), dir.join("cache2"), "Browser caches", 1, Risk::Normal);
    }
    for p in ["discord/Cache", "discord/Code Cache", "discord/GPUCache"] {
        a.add(format!("app-{p}"), p, config.join(p), "App caches", 1, Risk::Normal);
    }
    a.add("app-spotify", "Spotify cache", cache.join("spotify"), "App caches", 1, Risk::Normal);
    // npm, pip and Yarn are listed once, in developer_cache_targets.
}

#[cfg(windows)]
fn windows_extras(ctx: &Ctx, level: u8, out: &mut Vec<Target>) {
    if ctx.admin && level >= 2 {
        out.push(Target { id: "dism".into(), name: "Windows component cleanup".into(), path: "DISM /StartComponentCleanup".into(),
            group: "Windows maintenance".into(), level: 2, risk: Risk::Review, kind: Kind::Dism });
    }
    if level < 3 { return; }
    // One PowerShell start (~1 s) for both Store apps and profiles, overlapped with winget/registry.
    let (winget, ps_out) = rayon::join(
        || command("winget").arg("--version").output().map(|o| o.status.success()).unwrap_or(false),
        || ps(&format!(
            "$store=@(Get-AppxPackage | Where-Object {{ $_.Name -in @({}) -and -not $_.IsFramework -and -not $_.NonRemovable }} | Select-Object Name,PackageFullName); \
             $profiles=@(); if({}){{ $me=[Security.Principal.WindowsIdentity]::GetCurrent().User.Value; $profiles=@(Get-CimInstance Win32_UserProfile | Where-Object {{ -not $_.Special -and -not $_.Loaded -and $_.SID -ne $me -and $_.LocalPath }} | Select-Object SID,LocalPath) }}; \
             ConvertTo-Json -Compress -Depth 3 @{{store=$store; profiles=$profiles}}",
            store_allow_list(), if ctx.admin { "$true" } else { "$false" })),
    );
    if winget {
        use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
        let mut seen = HashSet::new();
        let roots = [
            (HKEY_LOCAL_MACHINE, "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall"),
            (HKEY_LOCAL_MACHINE, "SOFTWARE\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall"),
            (HKEY_CURRENT_USER, "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall"),
        ];
        for (hive, key) in roots {
            let Ok(k) = winreg::RegKey::predef(hive).open_subkey(key) else { continue };
            for sub in k.enum_keys().flatten() {
                let Ok(e) = k.open_subkey(&sub) else { continue };
                let name: String = e.get_value("DisplayName").unwrap_or_default();
                let publisher: String = e.get_value("Publisher").unwrap_or_default();
                let system = e.get_value::<u32, _>("SystemComponent").map(|v| v == 1).unwrap_or(false);
                if name.is_empty() || system || e.get_raw_value("ParentKeyName").is_ok() || e.get_raw_value("ReleaseType").is_ok() || seen.contains(&name) { continue; }
                if is_protected_app(&format!("{name} {publisher}")) { continue; }
                seen.insert(name.clone());
                out.push(Target { id: format!("app-uninstall-{name}"), name, path: publisher, group: "Installed apps (review individually)".into(), level: 3, risk: Risk::High, kind: Kind::App });
            }
        }
    }
    let (ok, text) = ps_out;
    let parsed: serde_json::Value = if ok { serde_json::from_str(text.trim()).unwrap_or_default() } else { Default::default() };
    for v in json_rows(&parsed["store"].to_string()) {
        let (Some(name), Some(full)) = (v["Name"].as_str(), v["PackageFullName"].as_str()) else { continue };
        if !valid_package(full) || !STORE_ALLOW.contains(&name) { continue; }
        out.push(Target { id: format!("store-{full}"), name: name.into(), path: "Current-user Microsoft Store app".into(),
            group: "Optional Store apps (review individually)".into(), level: 3, risk: Risk::High, kind: Kind::Store });
    }
    if ctx.admin {
        let users = PathBuf::from(format!("{}\\Users", std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into())));
        for v in json_rows(&parsed["profiles"].to_string()) {
            let (Some(sid), Some(lp)) = (v["SID"].as_str(), v["LocalPath"].as_str()) else { continue };
            if !valid_sid(sid) || !is_within(Path::new(lp), &users) || !is_safe_path(ctx, Path::new(lp)) { continue; }
            let leaf = Path::new(lp).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            out.push(Target { id: format!("profile-{sid}"), name: format!("Old profile: {leaf}"), path: lp.into(),
                group: "Other local profiles (permanent)".into(), level: 3, risk: Risk::High, kind: Kind::Profile });
        }
    }
}

/// Scan targets up to `level`, all folders in parallel. Nothing is modified.
pub fn scan(ctx: &Ctx, level: u8, scan_only: bool) -> Vec<Item> {
    let item = |target: Target, bytes, count| {
        let selected = target.risk == Risk::Normal && !scan_only;
        Item { target, bytes, count, selected }
    };
    // Slow app/profile discovery overlaps with the file walks.
    let (mut items, extras) = rayon::join(
        || {
            file_targets(ctx, level).into_par_iter().filter_map(|t| {
                let (bytes, count) = (AtomicU64::new(0), AtomicU64::new(0));
                walk(ctx, Path::new(&t.path), t.risk == Risk::High, &|_, files| {
                    count.fetch_add(files.len() as u64, Relaxed);
                    bytes.fetch_add(files.iter().map(|f| f.1).sum(), Relaxed);
                });
                let count = count.into_inner();
                (count > 0).then(|| item(t, bytes.into_inner(), count))
            })
            .collect::<Vec<_>>()
        },
        || extra_targets(ctx, level),
    );
    items.extend(extras.into_iter().map(|t| item(t, 0, 0)));
    items
}

/// Suggest a reviewed cleanup batch with the local model. Only ordinary file targets are sent
/// to Ollama; higher-risk apps, profiles, system operations, and all non-file actions stay out.
/// If Ollama is unavailable, the normal built-in routine is selected instead.
pub fn smart_select(items: &mut [Item]) -> bool {
    for item in items.iter_mut() { item.selected = false; }
    let candidates: Vec<(String, String)> = items.iter()
        .filter(|i| i.target.risk == Risk::Normal && i.target.kind == Kind::Files)
        .take(40)
        .map(|i| (i.target.id.clone(), format!("{}; group: {}; {} files; {}", i.target.name, i.target.group, i.count, crate::size_text(i.bytes))))
        .collect();
    let Some(ids) = crate::ai::pick(
        "Choose cleanup targets likely to safely free space, such as temporary files and caches. Choose only clearly disposable items. Never choose personal files, user documents, applications, or system components. This is only a suggestion for the user to review.",
        &candidates,
    ) else {
        for item in items.iter_mut() { item.selected = item.target.risk == Risk::Normal; }
        return false;
    };
    for item in items.iter_mut() { item.selected = ids.iter().any(|id| id == &item.target.id); }
    true
}

struct Log(Option<fs::File>);
impl Log {
    fn line(&mut self, msg: &str) {
        if let Some(f) = &mut self.0 { let _ = writeln!(f, "{} {}", crate::sys::clock(), msg.trim_end()); }
    }
}

/// Deletes the eligible files under `root` in parallel. Each directory's full ancestor chain
/// is re-verified right before its files go. Returns (removed, bytes, failed).
fn delete_files(ctx: &Ctx, root: &Path, personal: bool, line: &(dyn Fn(&str) + Sync)) -> (u64, u64, u64) {
    let (removed, bytes, failed) = (AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0));
    walk(ctx, root, personal, &|dir, files| {
        if !is_safe_path(ctx, dir) || !same_or_within(dir, root) {
            failed.fetch_add(files.len() as u64, Relaxed);
            line(&format!("SKIP {} : folder changed and is no longer safe", dir.display()));
            return;
        }
        files.par_iter().for_each(|(f, len)| {
            match fs::symlink_metadata(f) {
                Ok(meta) if !unsafe_meta(&meta) && meta.is_file() => match remove(f) {
                    Ok(()) => { removed.fetch_add(1, Relaxed); bytes.fetch_add(*len, Relaxed); }
                    Err(e) => { failed.fetch_add(1, Relaxed); line(&format!("SKIP {} : {e}", f.display())); }
                },
                Ok(_) => { failed.fetch_add(1, Relaxed); line(&format!("SKIP {} : changed and is no longer a regular file", f.display())); }
                Err(e) => { failed.fetch_add(1, Relaxed); line(&format!("SKIP {} : {e}", f.display())); }
            }
        });
    });
    (removed.into_inner(), bytes.into_inner(), failed.into_inner())
}

/// Clean the selected target ids. Targets are re-discovered and walked afresh; each
/// directory's full ancestor chain is re-verified right before its files are deleted,
/// and files are deleted in parallel.
pub fn clean(ctx: &Ctx, level: u8, selection: &HashSet<String>) -> Report {
    let _ = fs::create_dir_all(&ctx.log_root);
    let log_path = ctx.log_root.join(format!("cleanup-{}.log", crate::sys::stamp()));
    let log = Mutex::new(Log(fs::File::create(&log_path).ok()));
    let line = |s: &str| log.lock().unwrap_or_else(|e| e.into_inner()).line(s);
    let (removed, bytes, failed) = (AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0));
    let mut completed = 0;
    let mut targets = file_targets(ctx, level);
    if selection.iter().any(|id| is_extra_id(id)) { targets.extend(extra_targets(ctx, level)); }
    for t in targets.into_iter().filter(|t| selection.contains(&t.id)) {
        line(&format!("BEGIN {} {}", t.name, t.path));
        let result: Result<(), String> = match t.kind {
            Kind::Files => {
                let (n, b, f) = delete_files(ctx, Path::new(&t.path), t.risk == Risk::High, &line);
                removed.fetch_add(n, Relaxed);
                bytes.fetch_add(b, Relaxed);
                failed.fetch_add(f, Relaxed);
                Ok(())
            }
            Kind::Dism => {
                let dism = env_path("windir").unwrap_or_else(|| PathBuf::from("C:\\Windows")).join("System32\\dism.exe");
                match command(dism).args(["/Online", "/Cleanup-Image", "/StartComponentCleanup"]).output() {
                    Ok(o) => { line(&String::from_utf8_lossy(&o.stdout)); match o.status.code() { Some(0 | 3010) => Ok(()), c => Err(format!("DISM exit {c:?}")) } }
                    Err(e) => Err(e.to_string()),
                }
            }
            Kind::App => match command("winget").args(["uninstall", "--name", &t.name, "--exact", "--interactive"]).output() {
                Ok(o) => {
                    line(&String::from_utf8_lossy(&o.stdout));
                    line(&String::from_utf8_lossy(&o.stderr));
                    if o.status.success() { Ok(()) } else {
                        let detail = String::from_utf8_lossy(&o.stderr).trim().to_string();
                        Err(if detail.is_empty() { format!("WinGet exit {:?}", o.status.code()) } else { format!("WinGet exit {:?}: {detail}", o.status.code()) })
                    }
                }
                Err(e) => Err(e.to_string()),
            },
            Kind::Store => {
                let full = &t.id["store-".len()..];
                if !valid_package(full) { Err("Store package safety check failed".into()) } else {
                    let (ok, out) = ps(&format!(
                        "$p=Get-AppxPackage | Where-Object {{ $_.PackageFullName -eq {} -and $_.Name -in @({}) -and -not $_.IsFramework -and -not $_.NonRemovable }}; if(-not $p){{ exit 2 }}; Remove-AppxPackage -Package $p.PackageFullName -ErrorAction Stop",
                        ps_quote(full), store_allow_list()));
                    line(&out);
                    if ok { Ok(()) } else { Err("Store package removal failed or safety check failed".into()) }
                }
            }
            Kind::Profile => {
                let sid = &t.id["profile-".len()..];
                if !valid_sid(sid) || !is_safe_path(ctx, Path::new(&t.path)) { Err("Profile safety check failed".into()) } else {
                    let (ok, out) = ps(&format!(
                        "$me=[Security.Principal.WindowsIdentity]::GetCurrent().User.Value; $p=Get-CimInstance Win32_UserProfile | Where-Object {{ $_.SID -eq {} }}; if(-not $p -or $p.Loaded -or $p.Special -or $p.SID -eq $me -or $p.LocalPath -ne {}){{ exit 2 }}; Remove-CimInstance -InputObject $p -ErrorAction Stop",
                        ps_quote(sid), ps_quote(&t.path)));
                    line(&out);
                    if ok { Ok(()) } else { Err("Profile removal failed or safety check failed".into()) }
                }
            }
        };
        match result {
            Ok(()) => completed += 1,
            Err(e) => { failed.fetch_add(1, Relaxed); line(&format!("ERROR {e}")); }
        }
    }
    let r = Report { removed: removed.into_inner(), bytes: bytes.into_inner(), failed: failed.into_inner(), completed, log: log_path };
    line(&format!("Finished: {} files, {} bytes, {} errors, {} targets completed.", r.removed, r.bytes, r.failed, r.completed));
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("still-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        // Resolve symlinked temp dirs (macOS /var -> /private/var); drop Windows' \\?\ prefix.
        let d = fs::canonicalize(d).unwrap();
        PathBuf::from(d.to_string_lossy().trim_start_matches(r"\\?\"))
    }
    fn ctx() -> Ctx {
        Ctx { app_root: PathBuf::from("/does-not-exist/app"), log_root: PathBuf::from("/does-not-exist/logs"), cutoff: SystemTime::now() - Duration::from_secs(600), admin: false }
    }
    fn age(p: &Path) {
        fs::File::options().write(true).open(p).unwrap().set_modified(SystemTime::now() - Duration::from_secs(3600)).unwrap();
    }
    fn link_dir(link: &Path, target: &Path) {
        #[cfg(windows)]
        assert!(Command::new("cmd").args(["/c", "mklink", "/J"]).arg(link).arg(target).output().unwrap().status.success(), "mklink /J failed");
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, link).unwrap();
    }

    #[test]
    fn rejects_roots_unc_and_app_folder() {
        let c = ctx();
        assert!(!is_safe_path(&c, Path::new(if cfg!(windows) { "C:\\" } else { "/" })));
        if cfg!(windows) { assert!(!is_safe_path(&c, Path::new("\\\\server\\share\\x"))); }
        let d = tmp("app");
        let c2 = Ctx { app_root: d.clone(), ..ctx() };
        assert!(!is_safe_path(&c2, &d));
        assert!(!is_safe_path(&c2, &d.join("sub")));
        assert!(is_safe_path(&c, &d));
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn within_is_strict() {
        let p = |s: &str| PathBuf::from(s.replace('/', SEP));
        assert!(is_within(&p("/A/b/c.txt"), &p("/A/b")));
        assert!(!is_within(&p("/A/bc"), &p("/A/b")));
        assert!(!is_within(&p("/A/b"), &p("/A/b")));
        if cfg!(windows) { assert!(is_within(Path::new("C:\\A\\b\\c"), Path::new("c:\\a\\B"))); }
    }

    #[test]
    fn only_old_files_unless_personal_and_never_through_links() {
        let d = tmp("walk");
        let outside = tmp("outside");
        fs::write(d.join("old.tmp"), b"1234").unwrap();
        age(&d.join("old.tmp"));
        fs::write(d.join("new.tmp"), b"12").unwrap();
        fs::create_dir(d.join("sub")).unwrap();
        fs::write(d.join("sub").join("old2.tmp"), b"1").unwrap();
        age(&d.join("sub").join("old2.tmp"));
        fs::write(outside.join("keep.txt"), b"precious").unwrap();
        age(&outside.join("keep.txt"));
        link_dir(&d.join("link"), &outside); // must never be followed

        let c = ctx();
        let collect = |personal: bool| {
            let found = Mutex::new(Vec::<PathBuf>::new());
            walk(&c, &d, personal, &|_, files| found.lock().unwrap().extend(files.into_iter().map(|f| f.0)));
            let mut v = found.into_inner().unwrap();
            v.sort();
            v
        };
        let names: Vec<_> = collect(false).iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["old.tmp", "old2.tmp"]);

        let personal = collect(true);
        assert_eq!(personal.len(), 3, "personal mode includes recent files: {personal:?}");
        assert!(personal.iter().all(|p| is_within(p, &d)));

        assert!(!is_safe_path(&c, &d.join("link")));
        #[cfg(windows)]
        let _ = fs::remove_dir(d.join("link"));
        #[cfg(unix)]
        let _ = fs::remove_file(d.join("link"));
        fs::remove_dir_all(&d).unwrap();
        assert!(outside.join("keep.txt").exists());
        fs::remove_dir_all(&outside).unwrap();
    }

    #[test]
    fn removes_read_only_files() {
        let d = tmp("ro");
        let f = d.join("locked.tmp");
        fs::write(&f, b"x").unwrap();
        let mut p = fs::metadata(&f).unwrap().permissions();
        p.set_readonly(true);
        fs::set_permissions(&f, p).unwrap();
        remove(&f).unwrap();
        assert!(!f.exists());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn deletes_only_old_files_and_reports_counts() {
        let d = tmp("del");
        for i in 0..50 {
            let sub = d.join(format!("s{}", i % 5));
            fs::create_dir_all(&sub).unwrap();
            let f = sub.join(format!("{i}.tmp"));
            fs::write(&f, b"abcd").unwrap();
            if i % 10 != 0 { age(&f); } // 5 recent files must survive
        }
        let (n, b, f) = delete_files(&ctx(), &d, false, &|_| {});
        assert_eq!((n, b, f), (45, 180, 0));
        let left: usize = (0..5).map(|s| fs::read_dir(d.join(format!("s{s}"))).unwrap().count()).sum();
        assert_eq!(left, 5);
        fs::remove_dir_all(&d).unwrap();
    }

    /// Deletion timing on 20,000 dummy files: cargo test --release bench_delete -- --ignored --nocapture
    #[test]
    #[ignore]
    fn bench_delete() {
        let d = tmp("bench-del");
        for s in 0..200 {
            let sub = d.join(format!("dir{s}"));
            fs::create_dir(&sub).unwrap();
            for i in 0..100 {
                let f = sub.join(format!("{i}.tmp"));
                fs::write(&f, [0u8; 512]).unwrap();
                age(&f);
            }
        }
        let t = std::time::Instant::now();
        let (n, _, failed) = delete_files(&ctx(), &d, false, &|_| {});
        println!("delete: {n} files ({failed} failed) in {:?}", t.elapsed());
        fs::remove_dir_all(&d).unwrap();
    }

    /// Timing only, on this machine's real folders (read-only): cargo test --release -- --ignored --nocapture
    #[test]
    #[ignore]
    fn bench_scan() {
        for (name, level) in [("quick", 1), ("deep", 2), ("full", 3)] {
            let t = std::time::Instant::now();
            let items = scan(&Ctx::new(false), level, true);
            let files: u64 = items.iter().map(|i| i.count).sum();
            println!("{name}: {} items, {files} files in {:?}", items.len(), t.elapsed());
        }
    }

    #[test]
    fn exclusions_cover_exact_paths_names_and_either_separator() {
        let p = |s: &str| PathBuf::from(s.replace('/', SEP));
        let rules = vec![p("/A/keep.txt").to_string_lossy().into_owned(), p("/A/skip").to_string_lossy().into_owned(), "node_modules".to_string()];
        assert!(excluded(&p("/A/keep.txt"), &rules), "an exact file rule excludes that file");
        assert!(excluded(&p("/A/skip"), &rules));
        assert!(excluded(&p("/A/skip/x.tmp"), &rules));
        assert!(excluded(&p("/B/node_modules"), &rules));
        assert!(!excluded(&p("/A/skipped"), &rules));
        assert!(!excluded(&p("/A/keep.txt.bak"), &rules));
        if cfg!(windows) {
            assert!(excluded(Path::new("D:\\Projects\\a.tmp"), &["D:/Projects".to_string()]));
        }
    }

    #[test]
    fn exact_file_exclusion_is_skipped_by_walk() {
        let d = tmp("excl");
        fs::write(d.join("keep.tmp"), b"1").unwrap();
        fs::write(d.join("gone.tmp"), b"1").unwrap();
        age(&d.join("keep.tmp"));
        age(&d.join("gone.tmp"));
        set_exclusions(vec![d.join("keep.tmp").to_string_lossy().into_owned()]);
        let found = Mutex::new(Vec::<PathBuf>::new());
        walk(&ctx(), &d, false, &|_, files| found.lock().unwrap().extend(files.into_iter().map(|f| f.0)));
        set_exclusions(Vec::new());
        assert_eq!(found.into_inner().unwrap(), [d.join("gone.tmp")]);
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn no_folder_is_listed_twice() {
        let c = Ctx::new(false);
        for level in [1, 2, 3, PRIVACY] {
            let mut seen = HashSet::new();
            for t in file_targets(&c, level) {
                assert!(seen.insert(norm(Path::new(&t.path))), "level {level}: {} listed twice", t.path);
            }
        }
    }

    #[test]
    fn protected_app_filter() {
        assert!(is_protected_app("NVIDIA Graphics Driver NVIDIA Corporation"));
        assert!(is_protected_app("Radeon Software AMD"));
        assert!(is_protected_app("Microsoft Visual C++ 2015"));
        assert!(!is_protected_app("VLC media player VideoLAN"));
        assert!(!is_protected_app("Steam Valve Corporation")); // "amd" must be a whole word
    }

    #[test]
    fn validators_block_injection() {
        assert!(valid_package("Microsoft.BingNews_4.55.62231.0_x64__8wekyb3d8bbwe"));
        assert!(!valid_package("x'; Remove-Item C:\\ -Recurse; '"));
        assert!(valid_sid("S-1-5-21-1-2-3-1001"));
        assert!(!valid_sid("S-1-5'; whoami"));
        assert_eq!(ps_quote("a'b"), "'a''b'");
    }
}

/// A scratch folder path for tests. macOS keeps temp dirs behind a symlink (which the engine refuses), so resolve it there; on Windows canonicalizing gives a \\?\ path, so don't.
#[cfg(test)]
pub fn test_tmp(name: &str) -> PathBuf {
    let base = std::env::temp_dir();
    (if cfg!(windows) { base } else { base.canonicalize().unwrap() }).join(name)
}
