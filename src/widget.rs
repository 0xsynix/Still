//! Taskbar readout (Windows): a small always-on-top window laid over the taskbar showing CPU, memory
//! and disk use plus network speed, like Veil's. (Windows 11 draws its taskbar in a layer that hides
//! child windows, so this is a popup placed on top of it.) It runs as its own process (`Still.exe --widget`) so it stays
//! on the taskbar when the main window is closed. Other systems have no taskbar to embed into.

#[cfg(windows)]
pub use imp::{run, set};
#[cfg(not(windows))]
pub fn set(_: bool) -> Result<(), String> { Err("The taskbar widget is only available on Windows.".into()) }

/// "18.6K", "8K", "1.2M": bytes per second in the compact form the readout uses.
#[cfg_attr(not(windows), allow(dead_code))]
fn rate(bytes: u64) -> String {
    let trim = |v: f64| { let s = format!("{v:.1}"); s.trim_end_matches(".0").to_string() };
    match bytes {
        0..=1023 => format!("{bytes}B"),
        1024..=1_048_575 => format!("{}K", trim(bytes as f64 / 1024.0)),
        _ => format!("{}M", trim(bytes as f64 / 1_048_576.0)),
    }
}

#[cfg(windows)]
mod imp {
    use super::rate;
    use std::ptr::{null, null_mut};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Mutex;
    use sysinfo::{Disks, Networks, System};
    use windows_sys::Win32::Foundation::*;
    use windows_sys::Win32::Graphics::Gdi::*;
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::Threading::CreateMutexW;
    use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    use winreg::{enums::*, RegKey};

    const CLASS: &str = "StillTaskbarWidget";
    const RUN_VALUE: &str = "StillWidget";
    const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    static EXIT: AtomicBool = AtomicBool::new(false);
    static STATE: Mutex<Option<State>> = Mutex::new(None);

    struct State { sys: System, nets: Networks, disks: Disks, cpu: f32, mem: f32, disk: f32, up: u64, down: u64 }

    fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain(Some(0)).collect() }
    fn color(r: u8, g: u8, b: u8) -> u32 { r as u32 | (g as u32) << 8 | (b as u32) << 16 }

    /// Turns the widget on or off: starts it (and at every sign-in) or closes it and forgets the sign-in entry.
    pub fn set(on: bool) -> Result<(), String> {
        let (key, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(RUN_KEY).map_err(|e| e.to_string())?;
        if on {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            key.set_value(RUN_VALUE, &format!("\"{}\" --widget", exe.display())).map_err(|e| e.to_string())?;
            std::process::Command::new(exe).arg("--widget").spawn().map_err(|e| e.to_string())?;
        } else {
            let _ = key.delete_value(RUN_VALUE);
            unsafe {
                let w = FindWindowW(wide(CLASS).as_ptr(), null());
                if !w.is_null() { PostMessageW(w, WM_CLOSE, 0, 0); }
            }
        }
        Ok(())
    }

    fn light_taskbar() -> bool {
        RegKey::predef(HKEY_CURRENT_USER).open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
            .and_then(|k| k.get_value::<u32, _>("SystemUsesLightTheme")).is_ok_and(|v| v == 1)
    }

    /// Windows 11 centers the taskbar icons by default, which leaves the left edge free.
    fn icons_centered() -> bool {
        let build: u32 = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion")
            .and_then(|k| k.get_value::<String, _>("CurrentBuildNumber")).ok().and_then(|s| s.parse().ok()).unwrap_or(0);
        let al: u32 = RegKey::predef(HKEY_CURRENT_USER).open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced")
            .and_then(|k| k.get_value("TaskbarAl")).unwrap_or(1);
        build >= 22000 && al != 0
    }

    fn sample(st: &mut State) {
        st.sys.refresh_cpu_usage();
        st.sys.refresh_memory();
        st.nets.refresh(true);
        st.disks.refresh(true);
        st.cpu = st.sys.global_cpu_usage();
        st.mem = if st.sys.total_memory() > 0 { st.sys.used_memory() as f32 / st.sys.total_memory() as f32 * 100.0 } else { 0.0 };
        let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
        let d = st.disks.iter().find(|d| d.mount_point().to_string_lossy().starts_with(&drive)).or_else(|| st.disks.iter().next());
        st.disk = d.map(|d| if d.total_space() > 0 { (d.total_space() - d.available_space()) as f32 / d.total_space() as f32 * 100.0 } else { 0.0 }).unwrap_or(0.0);
        st.down = st.nets.iter().map(|(_, n)| n.received()).sum();
        st.up = st.nets.iter().map(|(_, n)| n.transmitted()).sum();
    }

    unsafe fn scale_of(hwnd: HWND) -> f32 { unsafe { GetDpiForWindow(hwnd).max(96) as f32 / 96.0 } }

    /// Positions the widget on the taskbar, keeps it above it, and hides it for auto-hidden taskbars and fullscreen apps.
    unsafe fn place(hwnd: HWND) { unsafe {
        let tray = FindWindowW(wide("Shell_TrayWnd").as_ptr(), null());
        let mut tr: RECT = std::mem::zeroed();
        if tray.is_null() || GetWindowRect(tray, &mut tr) == 0 { ShowWindow(hwnd, SW_HIDE); return }
        let s = scale_of(tray);
        let th = tr.bottom - tr.top;
        if th < 20 || fullscreen_app_on(tray) { ShowWindow(hwnd, SW_HIDE); return }
        let w = (172.0 * s) as i32;
        let h = ((36.0 * s) as i32).min(th - 2).max(20);
        let y = tr.top + (th - h) / 2;
        let x = if icons_centered() { tr.left + (4.0 * s) as i32 } else {
            // Icons start at the left: sit just before the notification area instead.
            let n = FindWindowExW(tray, null_mut(), wide("TrayNotifyWnd").as_ptr(), null());
            let mut nr: RECT = std::mem::zeroed();
            if n.is_null() || GetWindowRect(n, &mut nr) == 0 { tr.right - w - (200.0 * s) as i32 } else { nr.left - w - (6.0 * s) as i32 }
        };
        SetWindowPos(hwnd, HWND_TOPMOST, x, y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        let rad = (8.0 * s) as i32 * 2;
        SetWindowRgn(hwnd, CreateRoundRectRgn(0, 0, w + 1, h + 1, rad, rad), 1);
    } }

    /// True when the foreground window covers the taskbar's whole monitor (a game or video), so the widget stays out of the way.
    unsafe fn fullscreen_app_on(tray: HWND) -> bool { unsafe {
        let fg = GetForegroundWindow();
        if fg.is_null() { return false }
        let mut cls = [0u16; 64];
        let n = GetClassNameW(fg, cls.as_mut_ptr(), 64) as usize;
        let cls = String::from_utf16_lossy(&cls[..n]);
        if ["Progman", "WorkerW", "Shell_TrayWnd", "Shell_SecondaryTrayWnd"].contains(&cls.as_str()) { return false }
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        let mon = MonitorFromWindow(tray, MONITOR_DEFAULTTONEAREST);
        let mut wr: RECT = std::mem::zeroed();
        if GetMonitorInfoW(mon, &mut mi) == 0 || GetWindowRect(fg, &mut wr) == 0 { return false }
        wr.left <= mi.rcMonitor.left && wr.top <= mi.rcMonitor.top && wr.right >= mi.rcMonitor.right && wr.bottom >= mi.rcMonitor.bottom
    } }
    unsafe fn draw(hwnd: HWND) { unsafe {
        let mut ps: PAINTSTRUCT = std::mem::zeroed();
        let dc = BeginPaint(hwnd, &mut ps);
        let mut rc: RECT = std::mem::zeroed();
        GetClientRect(hwnd, &mut rc);
        let (w, h) = (rc.right, rc.bottom);
        let mem = CreateCompatibleDC(dc);
        let bmp = CreateCompatibleBitmap(dc, w, h);
        let old_bmp = SelectObject(mem, bmp);
        let light = light_taskbar();
        let bg = if light { color(0xF3, 0xF3, 0xF3) } else { color(0x25, 0x25, 0x25) };
        let brush = CreateSolidBrush(bg);
        FillRect(mem, &rc, brush);
        DeleteObject(brush);
        let s = scale_of(hwnd);
        let font = CreateFontW(-((12.0 * s) as i32), 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, wide("Segoe UI").as_ptr());
        let old_font = SelectObject(mem, font);
        SetBkMode(mem, 1);
        let text = |x: f32, y: i32, t: &str, c: u32, right_edge: Option<f32>| {
            let u: Vec<u16> = t.encode_utf16().collect();
            let mut px = (x * s) as i32;
            if let Some(re) = right_edge {
                let mut sz = SIZE { cx: 0, cy: 0 };
                GetTextExtentPoint32W(mem, u.as_ptr(), u.len() as i32, &mut sz);
                px = (re * s) as i32 - sz.cx;
            }
            SetTextColor(mem, c);
            TextOutW(mem, px, y, u.as_ptr(), u.len() as i32);
        };
        let label = if light { color(0x33, 0x33, 0x33) } else { color(0xEC, 0xEC, 0xEC) };
        let load = |v: f32| if v < 60.0 { color(0x4C, 0xB8, 0x6A) } else if v < 85.0 { color(0xE8, 0xA3, 0x3D) } else { color(0xE5, 0x53, 0x4B) };
        let (y1, y2) = (h / 2 - (14.0 * s) as i32, h / 2 - 1);
        if let Some(st) = STATE.lock().unwrap().as_ref() {
            for (i, (name, v)) in [("CPU", st.cpu), ("MEM", st.mem), ("DISK", st.disk)].into_iter().enumerate() {
                let x = 8.0 + i as f32 * 40.0;
                text(x, y1, name, label, None);
                text(x, y2, &format!("{:.0}%", v), load(v), None);
            }
            text(126.0, y1, "\u{2191}", color(0xE5, 0x53, 0x4B), None);
            text(126.0, y2, "\u{2193}", color(0x3B, 0x82, 0xF6), None);
            text(0.0, y1, &rate(st.up), label, Some(166.0));
            text(0.0, y2, &rate(st.down), label, Some(166.0));
        }
        BitBlt(dc, 0, 0, w, h, mem, 0, 0, SRCCOPY);
        SelectObject(mem, old_font);
        DeleteObject(font);
        SelectObject(mem, old_bmp);
        DeleteObject(bmp);
        DeleteDC(mem);
        EndPaint(hwnd, &ps);
    } }

    fn hide_for_good() {
        // Remember the choice so the main app's toggle matches, then forget the sign-in entry.
        let path = crate::engine::log_root().with_file_name("settings.json");
        if let Some(mut v) = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok()) {
            v["widget"] = serde_json::Value::Bool(false);
            let _ = std::fs::write(&path, v.to_string());
        }
        if let Ok((k, _)) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(RUN_KEY) { let _ = k.delete_value(RUN_VALUE); }
    }

    unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT { unsafe {
        match msg {
            WM_TIMER => {
                if let Some(st) = STATE.lock().unwrap().as_mut() { sample(st); }
                place(hwnd);
                InvalidateRect(hwnd, null(), 0);
                0
            }
            WM_PAINT => { draw(hwnd); 0 }
            WM_ERASEBKGND => 1,
            WM_LBUTTONUP => { if let Ok(exe) = std::env::current_exe() { let _ = std::process::Command::new(exe).spawn(); } 0 }
            WM_RBUTTONUP => {
                let menu = CreatePopupMenu();
                AppendMenuW(menu, MF_STRING, 1, wide("Open Still").as_ptr());
                AppendMenuW(menu, MF_STRING, 2, wide("Hide taskbar widget").as_ptr());
                let mut p = POINT { x: 0, y: 0 };
                GetCursorPos(&mut p);
                SetForegroundWindow(hwnd);
                let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_BOTTOMALIGN, p.x, p.y, 0, hwnd, null());
                DestroyMenu(menu);
                match cmd {
                    1 => { if let Ok(exe) = std::env::current_exe() { let _ = std::process::Command::new(exe).spawn(); } }
                    2 => { hide_for_good(); EXIT.store(true, Ordering::SeqCst); DestroyWindow(hwnd); }
                    _ => {}
                }
                0
            }
            WM_CLOSE => { EXIT.store(true, Ordering::SeqCst); DestroyWindow(hwnd); 0 }
            WM_DESTROY => { PostQuitMessage(0); 0 }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    } }

    /// Runs the widget until it is closed.
    pub fn run() { unsafe {
        SetProcessDPIAware();
        let guard = CreateMutexW(null(), 0, wide("Local\\StillTaskbarWidget").as_ptr());
        if guard.is_null() || GetLastError() == ERROR_ALREADY_EXISTS { return }
        let hinst = GetModuleHandleW(null());
        let class = wide(CLASS);
        let wc = WNDCLASSW { style: 0, lpfnWndProc: Some(proc), cbClsExtra: 0, cbWndExtra: 0, hInstance: hinst, hIcon: null_mut(), hCursor: LoadCursorW(null_mut(), IDC_ARROW), hbrBackground: null_mut(), lpszMenuName: null(), lpszClassName: class.as_ptr() };
        RegisterClassW(&wc);
        let (Ok(sys), Ok(nets), Ok(disks)) = (System::new(), Networks::new_with_refreshed_list(), Disks::new_with_refreshed_list()) else { return };
        let mut st = State { sys, nets, disks, cpu: 0.0, mem: 0.0, disk: 0.0, up: 0, down: 0 };
        sample(&mut st);
        *STATE.lock().unwrap() = Some(st);
        let hwnd = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE, class.as_ptr(), wide("Still").as_ptr(), WS_POPUP, 0, 0, 10, 10, null_mut(), null_mut(), hinst, null());
        if hwnd.is_null() { return }
        place(hwnd);
        SetTimer(hwnd, 1, 1000, None);
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 { TranslateMessage(&msg); DispatchMessageW(&msg); }    } }
}

#[cfg(test)]
mod tests {
    use super::rate;
    #[test]
    fn rates_are_compact() {
        assert_eq!(rate(500), "500B");
        assert_eq!(rate(8 * 1024), "8K");
        assert_eq!(rate(19046), "18.6K");
        assert_eq!(rate(3 * 1_048_576 / 2), "1.5M");
    }
}
