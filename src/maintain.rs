//! System maintenance: detect the PC, check its safety, offer repairs and recommended installs.
//! Everything is a named item with a clear description; nothing runs without a click.
#![cfg_attr(not(windows), allow(dead_code, unused_imports))]

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab { Suggested, Install, Safety, Repair, Search, Network }

impl Tab {
    pub const ALL: [Tab; 6] = [Tab::Suggested, Tab::Install, Tab::Safety, Tab::Repair, Tab::Search, Tab::Network];
    pub fn title(self) -> &'static str {
        match self { Tab::Suggested => "Suggested", Tab::Install => "Install & Drivers", Tab::Safety => "OS Safety", Tab::Repair => "System Repair", Tab::Search => "Search & Interface", Tab::Network => "Network" }
    }
}

#[derive(Clone, Debug)]
pub enum Run {
    /// A PowerShell script.
    Script(&'static str),
    /// Open a Settings page or URL.
    Open(&'static str),
    /// Install a package with WinGet.
    Install(String),
}

#[derive(Clone, Debug)]
pub struct Item {
    pub id: String,
    pub title: String,
    pub desc: String,
    pub tab: Tab,
    pub run: Run,
    pub admin: bool,
    /// Needs attention right now (e.g. firewall is off), or recommended for this PC.
    pub attention: bool,
    /// For installs: already present on this PC.
    pub done: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Profile {
    pub os: String,
    pub maker: String,
    pub model: String,
    pub cpu: String,
    pub ram_gb: u64,
    pub gpus: Vec<String>,
}

impl Profile {
    pub fn summary(&self) -> String {
        format!("{} {} · {} · {} GB RAM · {} · {}", self.maker, self.model, self.cpu, self.ram_gb, self.gpus.join(", "), self.os)
    }
}

fn it(id: &str, title: &str, desc: &str, tab: Tab, run: Run, admin: bool) -> Item {
    Item { id: id.into(), title: title.into(), desc: desc.into(), tab, run, admin, attention: false, done: false }
}

#[cfg(not(windows))]
pub fn detect() -> (Profile, Vec<Item>) { (Profile::default(), Vec::new()) }
#[cfg(not(windows))]
pub fn run(_: &Item) -> Result<String, String> { Err("Windows only".into()) }

#[cfg(windows)]
pub use win::*;

#[cfg(windows)]
mod win {
    use super::*;

    fn ps(script: &str) -> Option<String> {
        let o = crate::engine::command("powershell").args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script]).output().ok()?;
        Some(String::from_utf8_lossy(&o.stdout).into_owned())
    }

    fn profile() -> Profile {
        let script = "$c=Get-CimInstance Win32_ComputerSystem; $o=Get-CimInstance Win32_OperatingSystem; $p=Get-CimInstance Win32_Processor|Select -First 1; \
            $g=@(Get-CimInstance Win32_VideoController|%{$_.Name}); \
            @{maker=$c.Manufacturer;model=$c.Model;os=$o.Caption;cpu=$p.Name;ram=[math]::Round($c.TotalPhysicalMemory/1GB);gpus=$g}|ConvertTo-Json -Compress";
        let v: serde_json::Value = ps(script).and_then(|s| serde_json::from_str(s.trim()).ok()).unwrap_or_default();
        let gpus = match &v["gpus"] { serde_json::Value::Array(a) => a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect(), serde_json::Value::String(s) => vec![s.clone()], _ => vec![] };
        Profile {
            os: v["os"].as_str().unwrap_or("Windows").trim().into(), maker: v["maker"].as_str().unwrap_or_default().trim().into(),
            model: v["model"].as_str().unwrap_or_default().trim().into(), cpu: v["cpu"].as_str().unwrap_or_default().trim().into(),
            ram_gb: v["ram"].as_u64().unwrap_or(0), gpus,
        }
    }

    /// Defender, firewall and UAC state in one call: [defender, firewall, uac] as booleans.
    fn safety() -> [bool; 3] {
        let script = "$d=try{(Get-MpComputerStatus).RealTimeProtectionEnabled}catch{$false}; \
            $f=-not ((netsh advfirewall show allprofiles state) -match 'OFF'); \
            $u=(Get-ItemProperty HKLM:\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Policies\\System).EnableLUA -eq 1; \
            \"$d $f $u\"";
        let out = ps(script).unwrap_or_default().to_lowercase();
        let v: Vec<bool> = out.split_whitespace().map(|w| w == "true").collect();
        [v.first().copied().unwrap_or(true), v.get(1).copied().unwrap_or(true), v.get(2).copied().unwrap_or(true)]
    }

    fn installed_ids() -> String { ps("winget list --accept-source-agreements 2>$null").unwrap_or_default().to_lowercase() }

    /// Detects this PC and builds the list of maintenance items, flagging what matters most here.
    pub fn detect() -> (Profile, Vec<Item>) {
        let (p, (s, inst)) = rayon::join(profile, || rayon::join(safety, installed_ids));
        let mut items = Vec::new();

        let mut a = it("defender", "Real-time virus protection", if s[0] { "Windows Defender is protecting this PC right now." } else { "Real-time protection is off. Turn it on to block malware as it appears." }, Tab::Safety,
            Run::Script("Set-MpPreference -DisableRealtimeMonitoring $false"), true);
        a.attention = !s[0]; a.done = s[0]; items.push(a);
        let mut a = it("firewall", "Windows Firewall", if s[1] { "The firewall is on for every network type." } else { "The firewall is off for at least one network type. Turn it on to block unwanted connections." }, Tab::Safety,
            Run::Script("netsh advfirewall set allprofiles state on"), true);
        a.attention = !s[1]; a.done = s[1]; items.push(a);
        let mut a = it("uac", "User Account Control", if s[2] { "UAC is on and asks before system changes." } else { "UAC is off. Turn it on in Settings so apps can't change the system silently." }, Tab::Safety,
            Run::Open("ms-settings:windowsdefender"), false);
        a.attention = !s[2]; a.done = s[2]; items.push(a);
        items.push(it("wupdate", "Check Windows Update", "Install security fixes and driver updates Microsoft offers for this PC.", Tab::Safety, Run::Open("ms-settings:windowsupdate"), false));

        items.push(it("sfc", "Repair Windows system files", "Find and repair damaged system files with the built-in System File Checker.", Tab::Repair, Run::Script("sfc /scannow"), true));
        items.push(it("dism", "Repair the Windows component store", "Fixes the image Windows uses to repair itself (takes several minutes).", Tab::Repair, Run::Script("DISM /Online /Cleanup-Image /RestoreHealth"), true));
        items.push(it("chkdsk", "Check the system drive", "Looks for file system errors without interrupting your work.", Tab::Repair, Run::Script("chkdsk C: /scan"), true));
        items.push(it("wuservices", "Restart Windows Update services", "Fixes stuck or failing updates, then checks for updates again.", Tab::Repair, Run::Script("Restart-Service wuauserv,bits -Force; UsoClient StartScan"), true));
        items.push(it("spooler", "Repair the print queue", "Clears stuck print jobs and restarts the printing service.", Tab::Repair, Run::Script("Stop-Service spooler -Force; Remove-Item \"$env:SystemRoot\\System32\\spool\\PRINTERS\\*\" -Force -ErrorAction SilentlyContinue; Start-Service spooler"), true));
        items.push(it("audio", "Restart the audio service", "Use when sound stops or devices disappear.", Tab::Repair, Run::Script("Restart-Service Audiosrv -Force"), true));
        items.push(it("store", "Reset the Microsoft Store cache", "Fixes a Store that won't open or downloads that stall.", Tab::Repair, Run::Script("Start-Process wsreset.exe -ArgumentList '-i' -Wait"), false));

        items.push(it("searchindex", "Rebuild the Windows search index", "Re-index files when Search misses things or stops responding.", Tab::Search,
            Run::Script("Stop-Service WSearch -Force; Set-ItemProperty 'HKLM:\\SOFTWARE\\Microsoft\\Windows Search' SetupCompletedSuccessfully 0; Start-Service WSearch"), true));
        items.push(it("iconcache", "Rebuild icon and thumbnail caches", "Fixes blank or wrong icons and thumbnails. File Explorer restarts briefly.", Tab::Search,
            Run::Script("Stop-Process -Name explorer -Force; Remove-Item \"$env:LOCALAPPDATA\\IconCache.db\",\"$env:LOCALAPPDATA\\Microsoft\\Windows\\Explorer\\iconcache_*.db\",\"$env:LOCALAPPDATA\\Microsoft\\Windows\\Explorer\\thumbcache_*.db\" -Force -ErrorAction SilentlyContinue; Start-Process explorer"), false));

        items.push(it("dns", "Refresh the DNS cache", "Clears outdated records that can block websites.", Tab::Network, Run::Script("ipconfig /flushdns"), false));
        items.push(it("time", "Synchronize the system time", "Fixes clock-related sign-in and certificate errors.", Tab::Network, Run::Script("Start-Service w32time; w32tm /resync"), true));
        items.push(it("winsock", "Reset network connections", "Repairs broken network stacks. Restart the PC afterwards.", Tab::Network, Run::Script("netsh winsock reset; netsh int ip reset"), true));

        // Recommended installs, chosen from the hardware that was detected.
        let gpu = p.gpus.join(" ").to_lowercase();
        let cpu = p.cpu.to_lowercase();
        let mut installs: Vec<(&str, &str, &str, bool)> = vec![
            ("7zip.7zip", "7-Zip", "Opens and creates ZIP, RAR and 7z archives.", true),
            ("Microsoft.VCRedist.2015+.x64", "Visual C++ runtime", "Many apps and games need it to start.", true),
            ("Microsoft.DotNet.DesktopRuntime.8", ".NET Desktop Runtime 8", "Required by many Windows desktop apps.", false),
        ];
        if gpu.contains("nvidia") { installs.push(("Nvidia.GeForceExperience", "NVIDIA GeForce Experience", "Keeps your NVIDIA graphics driver up to date.", true)); }
        if gpu.contains("amd") || gpu.contains("radeon") { installs.push(("AMD.AMDSoftwareAdrenalinEdition", "AMD Software: Adrenalin Edition", "Keeps your AMD graphics driver up to date.", true)); }
        if gpu.contains("intel") || cpu.contains("intel") { installs.push(("Intel.IntelDriverAndSupportAssistant", "Intel Driver & Support Assistant", "Finds the right Intel drivers for this PC.", true)); }
        for (id, title, desc, rec) in installs {
            let mut a = it(id, title, desc, Tab::Install, Run::Install(id.to_string()), false);
            a.done = inst.contains(&id.to_lowercase());
            a.attention = rec && !a.done;
            items.push(a);
        }
        items.push(it("driverupdate", "Check for driver updates", "Windows Update offers drivers certified for this PC.", Tab::Install, Run::Open("ms-settings:windowsupdate"), false));
        (p, items)
    }

    pub fn run(item: &Item) -> Result<String, String> {
        match &item.run {
            Run::Open(uri) => { crate::sys::open(uri); Ok(format!("Opened {}.", item.title)) }
            Run::Script(s) => {
                let o = crate::engine::command("powershell").args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", s]).output().map_err(|e| e.to_string())?;
                if o.status.success() { Ok(format!("{} finished.", item.title)) }
                else { Err(format!("{} didn't complete. {}", item.title, if item.admin { "It needs Administrator access: use Open as Administrator." } else { "" })) }
            }
            Run::Install(id) => {
                let id = if id.chars().all(|c| c.is_ascii_alphanumeric() || ".+-_".contains(c)) { id } else { return Err("Invalid package id.".into()) };
                let o = crate::engine::command("winget").args(["install", "--id", id, "-e", "--accept-package-agreements", "--accept-source-agreements", "--silent"]).output().map_err(|e| e.to_string())?;
                if o.status.success() { Ok(format!("Installed {}.", item.title)) } else { Err(format!("Couldn't install {}. It may need Administrator access or isn't in WinGet.", item.title)) }
            }
        }
    }
}

/// The "Suggested" tab: what matters most for this PC's performance, safety and privacy.
/// The local model ranks; without it, anything flagged as needing attention is suggested.
pub fn suggest(profile: &Profile, items: &[Item]) -> Vec<String> {
    let open: Vec<&Item> = items.iter().filter(|i| !i.done || i.attention).collect();
    let listing: Vec<(String, String)> = open.iter().map(|i| (i.id.clone(), format!("{}{}", i.title, if i.attention { " (needs attention)" } else { "" }))).collect();
    let goal = format!("This PC: {}. Which of these items matter most for its safety, performance and stability?", profile.summary());
    // Anything actually broken comes first, whatever the model says; then up to four of its picks.
    let mut ids: Vec<String> = items.iter().filter(|i| i.attention).map(|i| i.id.clone()).collect();
    for id in crate::ai::pick(&goal, &listing).unwrap_or_default().into_iter().take(4) { if !ids.contains(&id) { ids.push(id) } }
    if ids.is_empty() { ids = ["wupdate", "sfc", "dns"].map(String::from).to_vec(); }
    ids
}
