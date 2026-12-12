//! System optimization: reversible per-user Windows settings for privacy, performance and productivity.
//! Every change records the previous value so "Restore Previous Settings" can put it back exactly.
#![cfg_attr(not(windows), allow(dead_code, unused_imports))]

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab { Privacy, Performance, Productivity }

impl Tab {
    pub const ALL: [Tab; 3] = [Tab::Privacy, Tab::Performance, Tab::Productivity];
    pub fn title(self) -> &'static str { match self { Tab::Privacy => "Privacy", Tab::Performance => "Performance", Tab::Productivity => "Productivity" } }
}

pub struct Tweak {
    pub id: &'static str,
    pub title: &'static str,
    pub desc: &'static str,
    pub tab: Tab,
    /// Recommended for most people: used when the local model is unavailable.
    pub suggested: bool,
    /// (registry key under HKCU, value name, value that applies the tweak)
    pub writes: &'static [(&'static str, &'static str, u32)],
}

const CDM: &str = r"Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager";
const ADV: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced";

pub const TWEAKS: &[Tweak] = &[
    Tweak { id: "adid", title: "Turn off the advertising ID", desc: "Stops apps from using a tracking ID to personalize ads.", tab: Tab::Privacy, suggested: true,
        writes: &[(r"Software\Microsoft\Windows\CurrentVersion\AdvertisingInfo", "Enabled", 0)] },
    Tweak { id: "tailored", title: "Turn off tailored experiences", desc: "Stops Windows from using diagnostic data to tailor tips and ads.", tab: Tab::Privacy, suggested: true,
        writes: &[(r"Software\Microsoft\Windows\CurrentVersion\Privacy", "TailoredExperiencesWithDiagnosticDataEnabled", 0)] },
    Tweak { id: "suggestions", title: "Hide suggested content and app promotions", desc: "Removes promoted apps and tips from Start and Settings.", tab: Tab::Privacy, suggested: true,
        writes: &[(CDM, "SystemPaneSuggestionsEnabled", 0), (CDM, "SubscribedContent-338388Enabled", 0), (CDM, "SubscribedContent-338389Enabled", 0), (CDM, "SubscribedContent-353694Enabled", 0), (CDM, "SubscribedContent-353696Enabled", 0), (CDM, "SilentInstalledAppsEnabled", 0)] },
    Tweak { id: "lockscreen", title: "Hide lock screen tips and ads", desc: "Removes fun facts, tips and promotions from the lock screen.", tab: Tab::Privacy, suggested: true,
        writes: &[(CDM, "RotatingLockScreenOverlayEnabled", 0), (CDM, "SubscribedContent-338387Enabled", 0)] },
    Tweak { id: "bing", title: "Keep web results out of Start search", desc: "Start search only looks at your PC, not Bing.", tab: Tab::Privacy, suggested: true,
        writes: &[(r"Software\Policies\Microsoft\Windows\Explorer", "DisableSearchBoxSuggestions", 1)] },
    Tweak { id: "feedback", title: "Stop feedback prompts", desc: "Windows will no longer ask you to rate your experience.", tab: Tab::Privacy, suggested: false,
        writes: &[(r"Software\Microsoft\Siuf\Rules", "NumberOfSIUFInPeriod", 0)] },
    Tweak { id: "typing", title: "Stop typing and handwriting collection", desc: "Windows stops learning from what you type and write.", tab: Tab::Privacy, suggested: true,
        writes: &[(r"Software\Microsoft\InputPersonalization", "RestrictImplicitTextCollection", 1), (r"Software\Microsoft\InputPersonalization", "RestrictImplicitInkCollection", 1)] },
    Tweak { id: "recent", title: "Hide recent and frequent files in Explorer", desc: "File Explorer no longer lists what you opened lately.", tab: Tab::Privacy, suggested: false,
        writes: &[(r"Software\Microsoft\Windows\CurrentVersion\Explorer", "ShowRecent", 0), (r"Software\Microsoft\Windows\CurrentVersion\Explorer", "ShowFrequent", 0)] },
    Tweak { id: "bgapps", title: "Stop apps running in the background", desc: "Saves memory, battery and network by pausing idle apps.", tab: Tab::Performance, suggested: true,
        writes: &[(r"Software\Microsoft\Windows\CurrentVersion\BackgroundAccessApplications", "GlobalUserDisabled", 1)] },
    Tweak { id: "gamedvr", title: "Turn off background game recording", desc: "Game Bar stops recording in the background, which frees CPU and GPU.", tab: Tab::Performance, suggested: true,
        writes: &[(r"System\GameConfigStore", "GameDVR_Enabled", 0), (r"Software\Microsoft\Windows\CurrentVersion\GameDVR", "AppCaptureEnabled", 0)] },
    Tweak { id: "transparency", title: "Turn off transparency effects", desc: "Slightly faster windows and menus, especially on older graphics.", tab: Tab::Performance, suggested: false,
        writes: &[(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize", "EnableTransparency", 0)] },
    Tweak { id: "startdelay", title: "Remove the startup app delay", desc: "Startup apps launch right after sign-in instead of waiting.", tab: Tab::Performance, suggested: false,
        writes: &[(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Serialize", "StartupDelayInMSec", 0)] },
    Tweak { id: "storagesense", title: "Turn on Storage Sense", desc: "Windows clears temporary files on its own when space runs low.", tab: Tab::Performance, suggested: true,
        writes: &[(r"Software\Microsoft\Windows\CurrentVersion\StorageSense\Parameters\StoragePolicy", "01", 1)] },
    Tweak { id: "ext", title: "Show file extensions", desc: "See real file types and avoid disguised files.", tab: Tab::Productivity, suggested: true,
        writes: &[(ADV, "HideFileExt", 0)] },
    Tweak { id: "hidden", title: "Show hidden files", desc: "Display ordinary hidden items in File Explorer.", tab: Tab::Productivity, suggested: false,
        writes: &[(ADV, "Hidden", 1)] },
    Tweak { id: "thispc", title: "Open File Explorer to This PC", desc: "Start new windows with your drives instead of Home.", tab: Tab::Productivity, suggested: false,
        writes: &[(ADV, "LaunchTo", 1)] },
    Tweak { id: "checkboxes", title: "Show item check boxes", desc: "Select several files at once with visible check boxes.", tab: Tab::Productivity, suggested: false,
        writes: &[(ADV, "AutoCheckSelect", 1)] },
];

/// Picks which not-yet-applied tweaks of `tab` to recommend: the local model if available, else the built-in list.
pub fn recommend(tab: Tab, applied: &dyn Fn(&Tweak) -> bool) -> Vec<&'static str> {
    let open: Vec<&Tweak> = TWEAKS.iter().filter(|t| t.tab == tab && !applied(t)).collect();
    let items: Vec<(String, String)> = open.iter().map(|t| (t.id.to_string(), format!("{}: {}", t.title, t.desc))).collect();
    let goal = match tab {
        Tab::Privacy => "Which settings most reduce tracking, ads and data collection on a Windows PC without breaking anything?",
        Tab::Performance => "Which settings most improve speed and free resources on a Windows PC without breaking anything?",
        Tab::Productivity => "Which settings make everyday file work safer and easier on a Windows PC?",
    };
    match crate::ai::pick(goal, &items) {
        Some(ids) => open.iter().filter(|t| ids.iter().any(|i| i == t.id)).map(|t| t.id).collect(),
        None => open.iter().filter(|t| t.suggested).map(|t| t.id).collect(),
    }
}

#[cfg(not(windows))]
pub fn is_applied(_: &Tweak) -> bool { false }
#[cfg(not(windows))]
pub fn apply(_: &[&Tweak]) -> Result<String, String> { Err("Windows only".into()) }
#[cfg(not(windows))]
pub fn undo(_: &Tweak) -> Result<(), String> { Err("Windows only".into()) }
#[cfg(not(windows))]
pub fn restore_previous() -> Result<String, String> { Err("Windows only".into()) }

#[cfg(windows)]
pub use win::*;

#[cfg(windows)]
mod win {
    use super::*;
    use std::path::PathBuf;
    use winreg::enums::*;
    use winreg::RegKey;

    fn store() -> PathBuf { crate::engine::log_root().with_file_name("tweaks-backup.json") }

    fn read(key: &str, name: &str) -> Option<u32> {
        RegKey::predef(HKEY_CURRENT_USER).open_subkey(key).ok()?.get_value::<u32, _>(name).ok()
    }

    pub fn is_applied(t: &Tweak) -> bool { t.writes.iter().all(|(k, n, v)| read(k, n) == Some(*v)) }

    /// Applies tweaks, saving each value's previous state first (first save wins, so restore returns to the original).
    pub fn apply(list: &[&Tweak]) -> Result<String, String> {
        let mut saved: serde_json::Value = std::fs::read(store()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_else(|| serde_json::json!({}));
        let mut n = 0;
        for t in list {
            for (k, name, v) in t.writes {
                let id = format!("{k}|{name}");
                if saved.get(&id).is_none() { saved[&id] = serde_json::json!(read(k, name)); }
                let (key, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(k).map_err(|e| format!("{}: {e}", t.title))?;
                key.set_value(*name, v).map_err(|e| format!("{}: {e}", t.title))?;
            }
            n += 1;
        }
        let _ = std::fs::create_dir_all(store().parent().unwrap());
        std::fs::write(store(), saved.to_string()).map_err(|e| format!("Couldn't save the restore point ({e}). Changes were applied."))?;
        Ok(format!("Applied {n} setting{}. Some apply after you sign out and back in.", if n == 1 { "" } else { "s" }))
    }

    fn put_back(id: &str, prev: &serde_json::Value) -> bool {
        let Some((k, name)) = id.split_once('|') else { return false };
        let Ok((key, _)) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(k) else { return false };
        match prev.as_u64() { Some(v) => key.set_value(name, &(v as u32)).is_ok(), None => key.delete_value(name).is_ok() || read(k, name).is_none() }
    }

    pub fn undo(t: &Tweak) -> Result<(), String> {
        let saved: serde_json::Value = std::fs::read(store()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        for (k, name, _) in t.writes {
            let id = format!("{k}|{name}");
            // With no saved original, the Windows default is "not applied": remove our value.
            let prev = saved.get(&id).cloned().unwrap_or(serde_json::Value::Null);
            if !put_back(&id, &prev) { return Err(format!("Couldn't undo {}", t.title)) }
        }
        Ok(())
    }

    pub fn restore_previous() -> Result<String, String> {
        let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(store()).map_err(|_| "Nothing to restore yet.".to_string())?).map_err(|e| e.to_string())?;
        let map = saved.as_object().ok_or("Nothing to restore yet.")?;
        let ok = map.iter().filter(|(id, prev)| put_back(id, prev)).count();
        let _ = std::fs::remove_file(store());
        Ok(format!("Restored {ok} setting{} to what they were before Still changed them.", if ok == 1 { "" } else { "s" }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ids_are_unique_and_each_tab_has_suggestions() {
        let mut ids: Vec<_> = TWEAKS.iter().map(|t| t.id).collect();
        ids.sort(); ids.dedup();
        assert_eq!(ids.len(), TWEAKS.len());
        for tab in Tab::ALL { assert!(TWEAKS.iter().any(|t| t.tab == tab && t.suggested)); }
    }
}
