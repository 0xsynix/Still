//! Small OS helpers: elevation, disk space, local time, opening files and URIs.

/// Whether this platform can relaunch the app elevated from the UI.
pub const CAN_ELEVATE: bool = cfg!(windows);

/// Command-line flag: don't ask for administrator rights at start (set on the elevated copy itself).
pub const NO_ELEVATE: &str = "--no-elevate";

/// Windows: like Revo Uninstaller, Still asks for administrator rights when it opens, because
/// app uninstallers, Program Files, HKLM and Windows Prefetch need them. Returns true when an
/// elevated copy has started and this one should exit. If the prompt is declined, or the copy is
/// the taskbar widget, already elevated, or opted out (`--no-elevate`, or STILL_NO_ELEVATE set
/// in the environment), Still carries on without administrator rights.
pub fn elevate_at_start() -> bool {
    if !cfg!(windows) || is_admin() || std::env::var_os("STILL_NO_ELEVATE").is_some() { return false; }
    if std::env::args().skip(1).any(|a| a == NO_ELEVATE || a == "--widget") { return false; }
    relaunch_elevated()
}

#[cfg(windows)]
mod imp {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::SYSTEMTIME;

    fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
        s.as_ref().encode_wide().chain(Some(0)).collect()
    }

    pub fn is_admin() -> bool {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
        unsafe {
            let mut token = null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 { return false; }
            let mut elev = TOKEN_ELEVATION { TokenIsElevated: 0 };
            let mut len = 0u32;
            let ok = GetTokenInformation(token, TokenElevation, &mut elev as *mut _ as *mut _, size_of::<TOKEN_ELEVATION>() as u32, &mut len);
            CloseHandle(token);
            ok != 0 && elev.TokenIsElevated != 0
        }
    }

    pub fn disk_space() -> Option<(u64, u64)> {
        use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
        let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into()) + "\\";
        let (mut avail, mut total, mut free) = (0u64, 0u64, 0u64);
        let ok = unsafe { GetDiskFreeSpaceExW(wide(&drive).as_ptr(), &mut avail, &mut total, &mut free) };
        (ok != 0).then_some((avail, total))
    }

    /// (year, month, day, hour, minute, second) local time.
    pub fn local_time() -> (u32, u32, u32, u32, u32, u32) {
        let mut t: SYSTEMTIME = unsafe { std::mem::zeroed() };
        unsafe { windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t) };
        (t.wYear.into(), t.wMonth.into(), t.wDay.into(), t.wHour.into(), t.wMinute.into(), t.wSecond.into())
    }

    fn shell_execute(verb: &str, file: &OsStr, params: Option<&str>) -> bool {
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        let params = params.map(wide);
        let params_ptr = params.as_ref().map_or(std::ptr::null(), |p| p.as_ptr());
        let r = unsafe { ShellExecuteW(null_mut(), wide(verb).as_ptr(), wide(file).as_ptr(), params_ptr, std::ptr::null(), SW_SHOWNORMAL) };
        r as isize > 32
    }

    pub fn open(target: &OsStr) -> bool {
        shell_execute("open", target, None)
    }

    /// Debug builds are console programs (release builds aren't). Started without a terminal, as
    /// the elevated copy from the UAC prompt or the widget from the Run key, Windows opens a
    /// console window just for them: detach from it, which closes it. Started from a terminal,
    /// the console is shared with it and stays, so logs still show there.
    #[cfg(debug_assertions)]
    pub fn drop_own_console() {
        use windows_sys::Win32::System::Console::{FreeConsole, GetConsoleProcessList};
        let mut ids = [0u32; 2];
        // 1 means this process is the only one attached, so the console was made for it.
        if unsafe { GetConsoleProcessList(ids.as_mut_ptr(), ids.len() as u32) } == 1 {
            unsafe { FreeConsole() };
        }
    }

    /// Starts this program again through the UAC prompt. The new copy gets `--no-elevate`, so even
    /// if it somehow isn't elevated it never asks again (no relaunch loop). False when the prompt
    /// was declined or couldn't be shown.
    pub fn relaunch_elevated() -> bool {
        std::env::current_exe().map(|exe| shell_execute("runas", exe.as_os_str(), Some(super::NO_ELEVATE))).unwrap_or(false)
    }
}

#[cfg(unix)]
mod imp {
    use std::ffi::{CString, OsStr};

    pub fn is_admin() -> bool {
        unsafe { libc::geteuid() == 0 }
    }

    pub fn disk_space() -> Option<(u64, u64)> {
        let path = CString::new(if cfg!(target_os = "macos") { "/System/Volumes/Data" } else { "/" }).ok()?;
        let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statvfs(path.as_ptr(), &mut s) } != 0 {
            return None;
        }
        let frag = s.f_frsize as u64;
        Some((s.f_bavail as u64 * frag, s.f_blocks as u64 * frag))
    }

    pub fn local_time() -> (u32, u32, u32, u32, u32, u32) {
        let now = unsafe { libc::time(std::ptr::null_mut()) };
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        unsafe { libc::localtime_r(&now, &mut tm) };
        ((tm.tm_year + 1900) as u32, (tm.tm_mon + 1) as u32, tm.tm_mday as u32, tm.tm_hour as u32, tm.tm_min as u32, tm.tm_sec as u32)
    }

    pub fn open(target: &OsStr) -> bool {
        let opener = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
        std::process::Command::new(opener).arg(target).spawn().is_ok()
    }

    pub fn relaunch_elevated() -> bool {
        false
    }
}

pub use imp::{disk_space, is_admin, relaunch_elevated};
#[cfg(all(windows, debug_assertions))]
pub use imp::drop_own_console;

/// Opens a folder, file or URI with its default handler.
pub fn open(target: impl AsRef<std::ffi::OsStr>) -> bool {
    imp::open(target.as_ref())
}

/// "HH:MM:SS" local time, for log lines.
pub fn clock() -> String {
    let (_, _, _, h, m, s) = imp::local_time();
    format!("{h:02}:{m:02}:{s:02}")
}

/// "YYYYMMDD-HHMMSS" local time, for log file names.
pub fn stamp() -> String {
    let (y, mo, d, h, m, s) = imp::local_time();
    format!("{y:04}{mo:02}{d:02}-{h:02}{m:02}{s:02}")
}

/// Whether Still starts when the user signs in.
pub fn launch_at_login() -> bool { login::get() }
pub fn set_launch_at_login(on: bool) -> Result<(), String> { login::set(on) }

#[cfg(windows)]
mod login {
    use winreg::{enums::*, RegKey};
    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    pub fn get() -> bool { RegKey::predef(HKEY_CURRENT_USER).open_subkey(RUN).and_then(|k| k.get_value::<String, _>("Still")).is_ok() }
    pub fn set(on: bool) -> Result<(), String> {
        let (k, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(RUN).map_err(|e| e.to_string())?;
        if on {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            k.set_value("Still", &format!("\"{}\"", exe.display())).map_err(|e| e.to_string())
        } else { match k.delete_value("Still") { Ok(()) => Ok(()), Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()), Err(e) => Err(e.to_string()) } }
    }
}

#[cfg(not(windows))]
mod login {
    use std::path::PathBuf;
    fn file() -> Option<PathBuf> {
        let home = PathBuf::from(std::env::var_os("HOME")?);
        Some(if cfg!(target_os = "macos") { home.join("Library/LaunchAgents/io.github.syrrnight.still.plist") } else { home.join(".config/autostart/still.desktop") })
    }
    pub fn get() -> bool { file().is_some_and(|f| f.exists()) }
    pub fn set(on: bool) -> Result<(), String> {
        let f = file().ok_or("No home folder.")?;
        if !on { return match std::fs::remove_file(&f) { Ok(()) => Ok(()), Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()), Err(e) => Err(e.to_string()) } }
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        std::fs::create_dir_all(f.parent().unwrap()).map_err(|e| e.to_string())?;
        let body = if cfg!(target_os = "macos") {
            format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\"><dict><key>Label</key><string>io.github.syrrnight.still</string><key>ProgramArguments</key><array><string>{}</string></array><key>RunAtLoad</key><true/></dict></plist>\n", exe.display())
        } else {
            format!("[Desktop Entry]\nType=Application\nName=Still\nExec=\"{}\"\nTerminal=false\nX-GNOME-Autostart-enabled=true\n", exe.display())
        };
        std::fs::write(f, body).map_err(|e| e.to_string())
    }
}
