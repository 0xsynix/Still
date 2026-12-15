//! Startup items: list sign-in entries and disable/restore them without deleting their data.

#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    pub command: String,
    pub enabled: bool,
    /// What Still recognizes this as, e.g. "Chat app".
    pub kind: &'static str,
    /// Recognized as something that usually doesn't need to start with Windows.
    pub optional: bool,
    // Where it lives, needed to toggle it.
    #[cfg_attr(not(windows), allow(dead_code))]
    hive: &'static str,
    #[cfg_attr(not(windows), allow(dead_code))]
    approved: &'static str,
    #[cfg_attr(windows, allow(dead_code))]
    file_toggle: Option<(std::path::PathBuf, std::path::PathBuf)>,
}

/// (name fragment, kind, optional at startup)
const KNOWN: &[(&str, &str, bool)] = &[
    ("discord", "Chat app", true), ("spotify", "Music player", true), ("steam", "Game launcher", true),
    ("epicgames", "Game launcher", true), ("battle.net", "Game launcher", true), ("ubisoft", "Game launcher", true),
    ("teams", "Chat app", true), ("skype", "Chat app", true), ("zoom", "Meeting app", true), ("slack", "Chat app", true),
    ("telegram", "Chat app", true), ("whatsapp", "Chat app", true), ("adobe", "Adobe helper", true), ("creative cloud", "Adobe helper", true),
    ("acrobat", "Adobe helper", true), ("dropbox", "Cloud sync", true), ("googledrivesync", "Cloud sync", false), ("onedrive", "Cloud sync", false),
    ("update", "Updater", true), ("updater", "Updater", true), ("helper", "Helper", true), ("brave", "Browser helper", true),
    ("chrome", "Browser helper", true), ("msedge", "Browser helper", true), ("microsoftedge", "Browser helper", true), ("microsoft edge", "Browser helper", true), ("firefox", "Browser helper", true), ("java", "Java updater", true),
    ("nvidia", "Graphics driver tool", false), ("realtek", "Audio driver", false), ("security", "Security software", false),
    ("defender", "Security software", false), ("antivirus", "Security software", false), ("logitech", "Peripheral software", false),
    ("razer", "Peripheral software", true), ("corsair", "Peripheral software", true), ("itunes", "Media helper", true), ("ollama", "AI tool", true),
];

fn recognize(name: &str, command: &str) -> (&'static str, bool) {
    let hay = format!("{name} {command}").to_lowercase();
    let mut hits = KNOWN.iter().filter(|(k, _, _)| hay.contains(k));
    // An essential match (driver, security, sync) wins over generic words such as "update" or
    // "helper", so "NVIDIA Updater" is never offered as something to switch off.
    let first = hits.next();
    first.into_iter().chain(hits).find(|(_, _, optional)| !optional).or(first)
        .map(|(_, kind, opt)| (*kind, *opt)).unwrap_or(("Unrecognized", false))
}

/// "Smart recommendation": names of enabled items to turn off. The local model decides when
/// available; otherwise the recognizer's table does.
pub fn recommend_off(list: &[Entry]) -> Vec<String> {
    let enabled: Vec<&Entry> = list.iter().filter(|e| e.enabled).collect();
    let items: Vec<(String, String)> = enabled.iter().map(|e| (e.name.clone(), format!("{} ({})", e.kind, e.command.chars().take(80).collect::<String>()))).collect();
    let by_rules = || enabled.iter().filter(|e| e.optional).map(|e| e.name.clone()).collect::<Vec<_>>();
    match crate::ai::pick("Which of these startup programs slow down sign-in and are not needed at login? Pick chat apps, game launchers, updaters and helpers. Never pick drivers, security software or cloud sync.", &items) {
        // The model is small; never let it switch off something the recognizer knows is essential.
        Some(ids) => ids.into_iter().filter(|id| enabled.iter().find(|e| &e.name == id).is_some_and(|e| e.optional || e.kind == "Unrecognized")).collect(),
        None => by_rules(),
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub fn list() -> Vec<Entry> { Vec::new() }
#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub fn set_enabled(_: &Entry, _: bool) -> Result<(), String> { Err("Unsupported platform".into()) }

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub use unix::*;

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod unix {
    use super::*;
    use std::path::{Path, PathBuf};

    const DISABLED: &str = ".still-disabled";

    fn startup_command(path: &Path) -> Option<String> {
        #[cfg(target_os = "linux")]
        {
            let contents = std::fs::read_to_string(path).ok()?;
            let mut in_entry = false;
            let mut name = None;
            let mut command = None;
            for line in contents.lines() {
                let line = line.trim();
                if line.starts_with('[') { in_entry = line == "[Desktop Entry]"; continue; }
                if !in_entry { continue; }
                if let Some(v) = line.strip_prefix("Name=") { name = Some(v.to_string()); }
                if let Some(v) = line.strip_prefix("Exec=") { command = Some(v.to_string()); }
                if line == "Hidden=true" { return None; }
            }
            Some(format!("{}{}", name.map(|n| format!("{n} · ")).unwrap_or_default(), command?))
        }
        #[cfg(target_os = "macos")]
        {
            let output = crate::engine::command("/usr/bin/plutil").args(["-convert", "json", "-o", "-", path.to_str()?]).output().ok()?;
            if !output.status.success() { return None; }
            let plist: serde_json::Value = serde_json::from_slice(&output.stdout).ok()?;
            let label = plist["Label"].as_str().unwrap_or_default();
            let program = plist["Program"].as_str().or_else(|| plist["ProgramArguments"][0].as_str()).unwrap_or_default();
            if label.is_empty() || program.is_empty() { return None; }
            Some(format!("{label} · {program}"))
        }
    }

    fn entries(root: PathBuf, extension: &str) -> Vec<Entry> {
        let disabled = root.join(DISABLED);
        let mut out = Vec::new();
        for (folder, enabled) in [(&root, true), (&disabled, false)] {
            let Ok(items) = std::fs::read_dir(folder) else { continue };
            for item in items.flatten() {
                if item.path().extension().is_none_or(|e| e != extension) || !item.file_type().is_ok_and(|t| t.is_file()) { continue; }
                let name = item.file_name().to_string_lossy().into_owned();
                let Some(command) = startup_command(&item.path()) else { continue };
                let (kind, optional) = recognize(&name, &command);
                out.push(Entry {
                    name: name.clone(), command, enabled, kind, optional,
                    hive: "FILE", approved: "",
                    file_toggle: Some((root.join(&name), disabled.join(name))),
                });
            }
        }
        out
    }

    pub fn list() -> Vec<Entry> {
        let root = crate::storage::home().join(if cfg!(target_os = "macos") { "Library/LaunchAgents" } else { ".config/autostart" });
        let extension = if cfg!(target_os = "macos") { "plist" } else { "desktop" };
        let mut out = entries(root, extension);
        out.sort_by_key(|entry| entry.name.to_lowercase());
        out
    }

    pub fn set_enabled(entry: &Entry, on: bool) -> Result<(), String> {
        let Some((active, disabled)) = &entry.file_toggle else { return Err("This startup entry cannot be changed.".into()) };
        let (from, to) = if on { (disabled, active) } else { (active, disabled) };
        let ctx = crate::engine::Ctx::new(false);
        if !crate::engine::is_safe_path(&ctx, from) { return Err("The startup file failed its safety check.".into()); }
        let metadata = std::fs::symlink_metadata(from).map_err(|e| format!("Couldn't read {}: {e}", from.display()))?;
        if !metadata.is_file() || metadata.file_type().is_symlink() { return Err("The startup file is no longer a regular file.".into()); }
        if !on {
            if let Some(parent) = to.parent() { std::fs::create_dir_all(parent).map_err(|e| format!("Couldn't create the disabled-items folder: {e}"))?; }
        }
        if !crate::engine::is_safe_path(&ctx, to) { return Err("The destination failed its safety check.".into()); }
        if std::fs::symlink_metadata(to).is_ok() { return Err("A startup file with that name already exists.".into()); }
        std::fs::rename(from, to).map_err(|e| format!("Couldn't change {}: {e}", entry.name))
    }
}

#[cfg(windows)]
pub use win::*;

#[cfg(windows)]
mod win {
    use super::*;
    use winreg::enums::*;
    use winreg::{RegKey, RegValue};

    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const RUN32: &str = r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Run";
    const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved";

    fn hive(label: &str) -> RegKey { RegKey::predef(if label == "HKLM" { HKEY_LOCAL_MACHINE } else { HKEY_CURRENT_USER }) }

    fn is_enabled(label: &str, approved: &str, name: &str) -> bool {
        hive(label).open_subkey(format!(r"{APPROVED}\{approved}")).ok()
            .and_then(|k| k.get_raw_value(name).ok())
            .map(|v| v.bytes.first().copied().unwrap_or(2) % 2 == 0)
            .unwrap_or(true)
    }

    pub fn list() -> Vec<Entry> {
        let mut out = Vec::new();
        for label in ["HKCU", "HKLM"] {
            for (sub, approved) in [(RUN, "Run"), (RUN32, "Run32")] {
                let Ok(k) = hive(label).open_subkey(sub) else { continue };
                for (name, v) in k.enum_values().flatten() {
                    let command = v.to_string().trim_end_matches('\0').to_string();
                    let (kind, optional) = recognize(&name, &command);
                    out.push(Entry { enabled: is_enabled(label, approved, &name), name, command, kind, optional, hive: label, approved, file_toggle: None });
                }
            }
        }
        for (label, base) in [("HKCU", "APPDATA"), ("HKLM", "PROGRAMDATA")] {
            let Some(b) = std::env::var_os(base) else { continue };
            let dir = std::path::PathBuf::from(b).join(r"Microsoft\Windows\Start Menu\Programs\Startup");
            for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let fname = e.file_name().to_string_lossy().into_owned();
                if fname.eq_ignore_ascii_case("desktop.ini") { continue }
                let (kind, optional) = recognize(&fname, "");
                out.push(Entry { enabled: is_enabled(label, "StartupFolder", &fname), name: fname, command: e.path().to_string_lossy().into_owned(), kind, optional, hive: label, approved: "StartupFolder", file_toggle: None });
            }
        }
        out.sort_by_key(|e| e.name.to_lowercase());
        out
    }

    pub fn set_enabled(e: &Entry, on: bool) -> Result<(), String> {
        let (key, _) = hive(e.hive).create_subkey(format!(r"{APPROVED}\{}", e.approved)).map_err(|x| format!("Couldn't open the startup switch ({x}). Try Open as Administrator."))?;
        let mut bytes = vec![0u8; 12];
        bytes[0] = if on { 2 } else { 3 };
        key.set_raw_value(&e.name, &RegValue { vtype: REG_BINARY, bytes: bytes.into() }).map_err(|x| format!("Couldn't change {} ({x}). Try Open as Administrator.", e.name))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn recognizes_known_apps() {
        assert_eq!(super::recognize("Discord", "").0, "Chat app");
        assert!(super::recognize("Spotify", "").1);
        assert!(!super::recognize("SecurityHealth", "").1);
        assert_eq!(super::recognize("Mystery", "x.exe").0, "Unrecognized");
    }

    #[test]
    fn essential_matches_beat_generic_words() {
        assert_eq!(super::recognize("NVIDIA Updater", ""), ("Graphics driver tool", false));
        assert_eq!(super::recognize("Antivirus Helper", ""), ("Security software", false));
        assert_eq!(super::recognize("Logitech Update", ""), ("Peripheral software", false));
        assert_eq!(super::recognize("SomeApp Updater", ""), ("Updater", true));
        assert_eq!(super::recognize("MicrosoftEdgeAutoLaunch_ABC", "msedge.exe --no-startup-window"), ("Browser helper", true));
        assert_eq!(super::recognize("KnowledgeBase", "kb.exe").0, "Unrecognized");
    }
}
