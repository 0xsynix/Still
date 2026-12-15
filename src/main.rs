// No console window behind the app on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod ai;
mod dupes;
mod engine;
mod icons;
mod maintain;
mod monitor;
mod startup;
mod storage;
mod widget;
mod sys;
mod tweaks;
mod pages;
mod uninstall;
mod update;

use engine::{Item, Report, Risk};
use iced::widget::{button, center, checkbox, column, container, hover, mouse_area, opaque, progress_bar, radio, row, scrollable, space, stack, svg, text, text_input};
use iced::{font, window, Alignment, Border, Color, Element, Font, Length, Padding, Shadow, Size, Subscription, Task, Theme, Vector};
use std::collections::HashSet;

// --- Look: Apple system colours (light), 13 pt body, hairline separators -------------------
const ACCENT: Color = rgb(0x007AFF);
const RED: Color = rgb(0xFF3B30);
const WHITE: Color = Color::WHITE;

// Dark is the default; the choice is saved in Settings. Neutrals are functions so the theme can switch live.
static DARK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
fn dark() -> bool { DARK.load(std::sync::atomic::Ordering::Relaxed) }
fn set_dark(on: bool) { DARK.store(on, std::sync::atomic::Ordering::Relaxed) }
fn pick(light: u32, dark_: u32) -> Color { rgb(if dark() { dark_ } else { light }) }
fn ink() -> Color { pick(0x1D1D1F, 0xF5F5F7) }
fn secondary() -> Color { pick(0x6E6E73, 0xA1A1A6) }
fn tertiary() -> Color { pick(0x8E8E93, 0x8A8A8F) }
fn separator() -> Color { pick(0xE3E3E8, 0x3A3A3F) }
fn window_bg() -> Color { pick(0xF5F5F7, 0x1E1E20) }
fn surface() -> Color { pick(0xFFFFFF, 0x2C2C2E) }
/// Hover/press tint: darkens on light, lightens on dark.
fn overlay(a: f32) -> Color { alpha(if dark() { Color::WHITE } else { Color::BLACK }, a) }

const fn rgb(hex: u32) -> Color {
    Color::from_rgb8((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}
fn alpha(c: Color, a: f32) -> Color {
    Color { a, ..c }
}

const BASE_FONT: Font = if cfg!(windows) { Font::with_name("Segoe UI") }
    else if cfg!(target_os = "macos") { Font::with_name("Helvetica Neue") }
    else { Font::DEFAULT };
const SEMIBOLD: Font = Font { weight: font::Weight::Semibold, ..BASE_FONT };

/// Windows and Linux use an in-app caption bar; macOS keeps its native title bar.
const CUSTOM_WINDOW_CHROME: bool = cfg!(any(windows, target_os = "linux"));
const NATIVE_WINDOW_CONTROLS: bool = !CUSTOM_WINDOW_CHROME;

fn main() -> iced::Result {
    // Debug builds only: close a console window Windows opened just for this copy (release
    // builds are window programs and never get one).
    #[cfg(all(windows, debug_assertions))]
    sys::drop_own_console();
    if std::env::args().any(|a| a == "--widget") {
        #[cfg(windows)]
        widget::run();
        return Ok(());
    }
    // Ask for administrator rights at start, as Revo does; the elevated copy takes over.
    if sys::elevate_at_start() { return Ok(()); }
    let mut win = window::Settings {
        size: Size::new(1080.0, 720.0),
        min_size: Some(Size::new(860.0, 600.0)),
        position: window::Position::Centered,
        decorations: NATIVE_WINDOW_CONTROLS,
        exit_on_close_request: false,
        icon: window::icon::from_file_data(include_bytes!("../assets/Still.png"), None).ok(),
        ..Default::default()
    };
    #[cfg(windows)]
    {
        win.platform_specific.undecorated_shadow = true;
        win.platform_specific.corner_preference = window::settings::platform::CornerPreference::Round;
    }
    #[cfg(target_os = "macos")]
    {
        win.platform_specific.title_hidden = true;
        win.platform_specific.titlebar_transparent = true;
        win.platform_specific.fullsize_content_view = true;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        win.platform_specific.application_id = "still".into();
    }
    iced::application(App::boot, App::update, App::view)
        .title("Still")
        .window(win)
        .default_font(BASE_FONT)
        .theme(|_: &App| if dark() { Theme::Dark } else { Theme::Light })
        .subscription(App::subscription)
        .run()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode { Quick, Deep, Full, Privacy, ScanOnly }

impl Mode {
    fn level(self) -> u8 { match self { Mode::Quick => 1, Mode::Deep => 2, Mode::Full | Mode::ScanOnly => 3, Mode::Privacy => engine::PRIVACY } }
    fn title(self) -> &'static str { match self { Mode::Quick => "Quick Clean", Mode::Deep => "Deep Clean", Mode::Full => "Full Purge", Mode::Privacy => "Privacy Cleanup", Mode::ScanOnly => "Scan Only" } }
    fn blurb(self) -> &'static str {
        match self {
            Mode::Quick => "Remove everyday temporary files, browser caches and graphics caches.",
            Mode::Deep => "Also find developer and asset caches, diagnostics and system maintenance targets.",
            Mode::Full => "Review apps, personal files and old profiles. Permanent deletion needs explicit approval.",
            Mode::Privacy => "Clear browsing traces: recent-file lists and site data such as cookies. Close your browsers first. Some sites will sign you out.",
            Mode::ScanOnly => "Inspect every cleanup category without allowing any deletion.",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Busy { Scanning, Cleaning, Updating }

#[derive(Debug, Clone)]
enum Sheet { Confirm, Report(Report), Uninstall, ConfirmUninstall, ConfirmLarge, ConfirmDupes, ConfirmAiModels }

/// User preferences, saved next to the logs.
#[derive(Debug, Clone)]
struct Settings { widget: bool, dark: bool, backup: bool, auto_update: bool, ai_explain: bool, mac_controls: bool, exclusions: Vec<String> }

impl Settings {
    fn path() -> std::path::PathBuf { engine::log_root().with_file_name("settings.json") }
    fn load() -> Self {
        let v: serde_json::Value = std::fs::read(Self::path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Settings {
            widget: v["widget"].as_bool().unwrap_or(cfg!(windows)),
            dark: v["dark"].as_bool().unwrap_or(true),
            backup: v["backup"].as_bool().unwrap_or(true),
            auto_update: v["auto_update"].as_bool().unwrap_or(true),
            ai_explain: v["ai_explain"].as_bool().unwrap_or(false),
            mac_controls: v["mac_controls"].as_bool().unwrap_or(false),
            exclusions: v["exclusions"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default(),
        }
    }
    fn save(&self) {
        let _ = std::fs::create_dir_all(Self::path().parent().unwrap_or(std::path::Path::new(".")));
        let _ = std::fs::write(Self::path(), serde_json::json!({"widget": self.widget, "dark": self.dark, "backup": self.backup, "auto_update": self.auto_update, "ai_explain": self.ai_explain, "mac_controls": self.mac_controls, "exclusions": self.exclusions}).to_string());
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Page { History, Large, Disk, Cleanup, Settings, Uninstaller, Dupes, Startup, Optimize, Maintain, Monitor }

#[derive(Debug, Clone)]
enum Updates { Off, Checking, UpToDate, Available(update::Release), Failed(String) }

#[derive(Debug, Clone)]
enum Message {
    SetMode(Mode),
    Scan,
    Scanned(Vec<Item>),
    Toggle(usize),
    Set(usize, bool),
    SelectRoutine,
    SmartSelect,
    SmartSelected(Vec<Item>, bool),
    DeselectAll,
    AskClean,
    PurgeInput(String),
    ConfirmClean,
    Cleaned(Report),
    CloseSheet,
    OpenLog,
    OpenStorage,
    Go(Page),
    Tick,
    DScan,
    DFound(Vec<dupes::Group>),
    DMark(usize, usize),
    DAll,
    DNone,
    DSmart,
    DSmartDone(Vec<dupes::Group>, bool),
    DAsk,
    DDelete,
    DDone(Result<String, String>),
    SLoaded(Vec<startup::Entry>),
    SToggle(usize, bool),
    SSmart,
    SSmartDone(Vec<String>),
    OTab(tweaks::Tab),
    OToggle(&'static str, bool),
    OSmart,
    ORestore,
    ODone(Result<String, String>),
    MTab(maintain::Tab),
    MLoaded(maintain::Profile, Vec<maintain::Item>),
    MSuggested(Vec<String>),
    MRun(usize),
    MDone(Result<String, String>),
    AiSetup,
    AiDone(Result<(), String>),
    AiChecked(bool),
    AiModelsLoad,
    AiModelsLoaded(Result<Vec<ai::Model>, String>),
    AiModelToggle(String, bool),
    AiModelsAsk,
    AiModelsDelete,
    AiModelsDeleted(Result<ai::ModelDeleteReport, String>, Result<Vec<ai::Model>, String>),
    LScan,
    LFound(Vec<storage::LargeFile>),
    LToggle(usize),
    LSuggest,
    LSuggested(Vec<storage::LargeFile>, bool),
    LAsk,
    LDelete,
    LDone(Result<String, String>),
    LShow(usize),
    KLoad(std::path::PathBuf),
    KLoaded(std::path::PathBuf, Vec<storage::Entry>),
    KUp,
    KShow(std::path::PathBuf),
    KSaveSnapshot,
    KSnapshotSaved(Result<storage::SnapshotResult, String>),
    HLoaded(Vec<(String, std::path::PathBuf, u64)>),
    HOpen(std::path::PathBuf),
    SetDark(bool),
    SetWidget(bool),
    SetLogin(bool),
    SetExplain(bool),
    ExclInput(String),
    ExclAdd,
    ExclRemove(usize),
    OpenBackups,
    OpenRepo,
    Explain(String, String),
    ExplainDone(String),
    SetBackup(bool),
    SetAutoUpdate(bool),
    SetMacControls(bool),
    OpenUninstaller,
    UApps(Vec<uninstall::AppEntry>),
    UPick(usize),
    URun,
    UConfirmRun,
    /// The uninstaller returned: its result, and whether the app still looks installed.
    URunDone(Result<(), String>, bool),
    UScan,
    UScanMode(uninstall::ScanMode),
    UScanNow,
    ULeft(Vec<uninstall::Leftover>),
    UToggle(usize),
    USelectAll(bool),
    /// Indices of the items sent for deletion, and the result.
    UDeleted(Vec<usize>, Result<uninstall::Deleted, String>),
    UNext,
    UFinish,
    /// Advances the progress animation in the uninstall window.
    UAnim,
    UDelete,
    UDone(Result<String, String>),
    UBackups(Vec<uninstall::BackupInfo>),
    URestore(usize),
    OpenLogs,
    Elevate,
    CheckUpdates,
    UpdateChecked(Result<Option<update::Release>, String>),
    InstallUpdate,
    Installed(Result<(), String>),
    Drag,
    Resize(window::Direction),
    Minimize,
    ToggleMaximize,
    Close,
    CloseRequested(window::Id),
}

struct App {
    mode: Mode,
    items: Vec<Item>,
    scanned: bool,
    busy: Option<Busy>,
    status: String,
    sheet: Option<Sheet>,
    purge: String,
    admin: bool,
    disk: Option<(u64, u64)>,
    updates: Updates,
    settings: Settings,
    page: Page,
    d_groups: Vec<dupes::Group>,
    d_scanned: bool,
    d_msg: String,
    s_list: Vec<startup::Entry>,
    s_msg: String,
    o_tab: tweaks::Tab,
    o_msg: String,
    m_tab: maintain::Tab,
    m_profile: maintain::Profile,
    m_items: Vec<maintain::Item>,
    m_suggested: Vec<String>,
    m_loading: bool,
    m_msg: String,
    mon: Option<monitor::Monitor>,
    snap: monitor::Snapshot,
    ai_ready: bool,
    ai_msg: String,
    ai_models: Vec<ai::Model>,
    ai_models_selected: HashSet<String>,
    ai_models_msg: String,
    login: bool,
    h_logs: Vec<(String, std::path::PathBuf, u64)>,
    l_files: Vec<storage::LargeFile>,
    l_scanned: bool,
    l_msg: String,
    k_path: std::path::PathBuf,
    k_entries: Vec<storage::Entry>,
    k_msg: String,
    k_delta: Vec<storage::SpaceDelta>,
    k_snapshot_msg: String,
    set_msg: String,
    excl_input: String,
    u_apps: Vec<uninstall::AppEntry>,
    u_pick: Option<usize>,
    u_name: String,
    u_left: Vec<uninstall::Leftover>,
    u_scanned: bool,
    u_backups: Vec<uninstall::BackupInfo>,
    u_msg: String,
    /// The app being uninstalled or scanned. Kept apart from `u_pick`, whose index changes
    /// when the app list reloads after the uninstall.
    u_target: Option<uninstall::AppEntry>,
    u_mode: uninstall::ScanMode,
    /// The app still looked installed when the uninstaller returned.
    u_installed: bool,
    /// What the uninstaller reported, shown above the scan modes.
    u_note: String,
    /// Which step the uninstall window shows.
    u_stage: UStage,
    /// The app's own uninstaller ran in this window (not "Scan Leftovers" alone).
    u_ran: bool,
    /// The result of the last Delete, shown on the current step.
    u_page_msg: String,
    /// Frame counter for the progress animation.
    u_anim: u32,
    /// Something was deleted on the current step (so an empty list means "none remain").
    u_deleted_here: bool,
}

/// The steps of the uninstall window, as in Revo Uninstaller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UStage { Uninstalling, ChooseMode, Scanning, Registry, Files }

impl UStage {
    /// Whether a leftover is listed on this step.
    fn shows(self, l: &uninstall::Leftover) -> bool {
        match self { UStage::Registry => l.is_registry(), UStage::Files => !l.is_registry(), _ => false }
    }
}

/// Runs blocking work on a thread and hands the result back to iced.
fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> impl std::future::Future<Output = T> {
    let (tx, rx) = iced::futures::channel::oneshot::channel();
    std::thread::spawn(move || { let _ = tx.send(f()); });
    async move { rx.await.expect("worker thread ended") }
}

fn size_text(n: u64) -> String {
    const K: f64 = 1024.0;
    let f = n as f64;
    if f >= K * K * K { format!("{:.2} GB", f / (K * K * K)) }
    else if f >= K * K { format!("{:.1} MB", f / (K * K)) }
    else if f >= K { format!("{:.1} KB", f / K) }
    else { format!("{n} B") }
}

impl App {
    fn boot() -> (Self, Task<Message>) {
        let settings = Settings::load();
        engine::set_exclusions(settings.exclusions.clone());
        set_dark(settings.dark);
        if settings.widget { let _ = widget::set(true); }
        let auto = settings.auto_update;
        let app = App {
            mode: Mode::Quick,
            items: vec![],
            scanned: false,
            busy: None,
            status: "Ready".into(),
            sheet: None,
            purge: String::new(),
            admin: sys::is_admin(),
            disk: sys::disk_space(),
            updates: if settings.auto_update { Updates::Checking } else { Updates::Off },
            settings,
            page: Page::Cleanup,
            d_groups: vec![],
            d_scanned: false,
            d_msg: String::new(),
            s_list: vec![],
            s_msg: String::new(),
            o_tab: tweaks::Tab::Privacy,
            o_msg: String::new(),
            m_tab: maintain::Tab::Suggested,
            m_profile: Default::default(),
            m_items: vec![],
            m_suggested: vec![],
            m_loading: false,
            m_msg: String::new(),
            mon: None,
            snap: Default::default(),
            ai_ready: false,
            ai_msg: String::new(),
            ai_models: vec![],
            ai_models_selected: HashSet::new(),
            ai_models_msg: "Refresh to see models stored by Ollama on this computer.".into(),
            login: sys::launch_at_login(),
            h_logs: vec![],
            l_files: vec![],
            l_scanned: false,
            l_msg: String::new(),
            k_path: storage::home(),
            k_entries: vec![],
            k_msg: String::new(),
            k_delta: vec![],
            k_snapshot_msg: String::new(),
            set_msg: String::new(),
            excl_input: String::new(),
            u_apps: vec![],
            u_pick: None,
            u_name: String::new(),
            u_left: vec![],
            u_scanned: false,
            u_backups: vec![],
            u_msg: String::new(),
            u_target: None,
            u_mode: uninstall::ScanMode::default(),
            u_installed: false,
            u_note: String::new(),
            u_stage: UStage::ChooseMode,
            u_ran: false,
            u_page_msg: String::new(),
            u_anim: 0,
            u_deleted_here: false,
        };
        let task = if auto { Task::perform(blocking(update::check), Message::UpdateChecked) } else { Task::none() };
        (app, Task::batch([task, Task::perform(blocking(ai::ready), Message::AiChecked)]))
    }

    fn subscription(&self) -> Subscription<Message> {
        // The uninstall window animates its progress bar while the uninstaller, a scan or a delete runs.
        let progress = if matches!(self.sheet, Some(Sheet::Uninstall)) && self.busy.is_some() {
            iced::time::every(std::time::Duration::from_millis(30)).map(|_| Message::UAnim)
        } else { Subscription::none() };
        Subscription::batch([window::close_requests().map(Message::CloseRequested), self.tick_subscription(), progress])
    }

    fn selected(&self) -> impl Iterator<Item = &Item> {
        self.items.iter().filter(|i| i.selected)
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        let message = match self.update_pages(message) { Ok(task) => return task, Err(m) => m };
        match message {
            Message::OpenUninstaller if self.busy.is_none() => {
                self.page = Page::Uninstaller;
                self.u_msg = "Loading installed apps…".into();
                self.u_pick = None;
                self.u_name.clear();
                self.u_left.clear();
                self.busy = Some(Busy::Scanning);
                return Task::batch([
                    Task::perform(blocking(uninstall::list_apps), Message::UApps),
                    Task::perform(blocking(uninstall::list_backups), Message::UBackups),
                ]);
            }
            Message::UApps(apps) => {
                // A reload after an uninstall can land while a leftover scan runs: only the
                // initial load owns the busy flag.
                if self.u_msg.starts_with("Loading installed apps") {
                    self.busy = None;
                    self.u_msg = format!("{} apps found. Pick one to uninstall and review its leftovers.", apps.len());
                }
                self.u_apps = apps;
            }
            Message::UBackups(b) => self.u_backups = b,
            Message::UPick(i) if self.busy.is_none() => {
                self.u_pick = Some(i);
                self.u_name = self.u_apps.get(i).map(|a| a.name.clone()).unwrap_or_default();
                self.u_left.clear();
                self.u_scanned = false;
            }
            Message::URun if self.busy.is_none() && self.u_pick.is_some() => {
                self.sheet = Some(Sheet::ConfirmUninstall);
            }
            Message::UConfirmRun if self.busy.is_none() && self.u_pick.is_some() => {
                let Some(app) = self.u_pick.and_then(|i| self.u_apps.get(i)).cloned() else { return Task::none() };
                // The uninstall window opens now and shows progress while the app's own uninstaller runs.
                self.open_uninstall_window(app.clone(), UStage::Uninstalling, true);
                self.busy = Some(Busy::Cleaning);
                self.u_msg = format!("Running the uninstaller for {}…", app.name);
                return Task::perform(blocking(move || {
                    let result = uninstall::run_uninstaller(&app);
                    (result, uninstall::still_installed(&app))
                }), |(result, installed)| Message::URunDone(result, installed));
            }
            Message::URunDone(result, installed) => {
                // Like Revo: offer the scan modes next. Some uninstallers hand off to another process
                // and return early, so the user presses Scan once the uninstaller has really finished.
                self.busy = None;
                self.u_pick = None;
                self.u_installed = installed;
                self.u_note = match &result {
                    Ok(()) => "The uninstaller has finished.".into(),
                    Err(e) => format!("The uninstaller reported a problem: {e}"),
                };
                self.u_stage = UStage::ChooseMode;
                self.u_msg = format!("{} Choose a scan mode to look for leftovers.", self.u_note);
                return Task::batch([
                    Task::perform(blocking(uninstall::list_apps), Message::UApps),
                    Task::perform(blocking(uninstall::list_backups), Message::UBackups),
                ]);
            }
            Message::UScan if self.busy.is_none() && self.u_pick.is_some() => {
                // Scan without uninstalling: the app is still installed, so the window warns first.
                let Some(app) = self.u_pick.and_then(|i| self.u_apps.get(i)).cloned() else { return Task::none() };
                self.open_uninstall_window(app, UStage::ChooseMode, false);
                self.u_installed = true;
            }
            Message::UScanMode(mode) if self.u_stage == UStage::ChooseMode => self.u_mode = mode,
            Message::UScanNow if self.busy.is_none() && self.u_stage == UStage::ChooseMode && matches!(self.sheet, Some(Sheet::Uninstall)) => {
                let Some(app) = self.u_target.clone() else { return Task::none() };
                self.u_stage = UStage::Scanning;
                self.busy = Some(Busy::Scanning);
                self.u_msg = format!("Scanning for leftovers of {} ({} mode)…", app.name, self.u_mode.title());
                let (admin, mode) = (self.admin, self.u_mode);
                return Task::perform(blocking(move || uninstall::find_leftovers(&engine::Ctx::new(admin), &app, mode)), Message::ULeft);
            }
            Message::USelectAll(on) if self.busy.is_none() => {
                let stage = self.u_stage;
                for l in self.u_left.iter_mut().filter(|l| stage.shows(l)) { l.selected = on; }
            }
            Message::UNext if self.busy.is_none() && self.u_stage == UStage::Registry => {
                self.u_stage = UStage::Files;
                self.u_page_msg.clear();
                self.u_deleted_here = false;
            }
            Message::UFinish if self.busy.is_none() => {
                self.sheet = None;
                if !self.u_page_msg.is_empty() { self.u_msg = format!("Finished with {}. {}", self.u_name, self.u_page_msg); }
                else if self.u_scanned { self.u_msg = format!("Finished with {}.", self.u_name); }
                self.u_left.clear();
                self.u_scanned = false;
                self.u_target = None;
                self.u_page_msg.clear();
                // The list reloads next, so an old index could point at a different app.
                self.u_pick = None;
                return Task::batch([
                    Task::perform(blocking(uninstall::list_apps), Message::UApps),
                    Task::perform(blocking(uninstall::list_backups), Message::UBackups),
                ]);
            }
            Message::UAnim => self.u_anim = self.u_anim.wrapping_add(1),
            Message::SetBackup(on) => { self.settings.backup = on; self.settings.save(); }
            Message::SetMacControls(on) => { self.settings.mac_controls = on; self.settings.save(); }
            Message::SetAutoUpdate(on) => {
                self.settings.auto_update = on;
                self.settings.save();
                if on && matches!(self.updates, Updates::Off) && self.busy.is_none() {
                    self.updates = Updates::Checking;
                    return Task::perform(blocking(update::check), Message::UpdateChecked);
                }
            }
            Message::ULeft(left) => {
                // Registry items first, as in Revo; straight to files and folders if there are none.
                self.busy = None;
                self.u_scanned = true;
                self.u_msg = format!("{} leftover item{} found.", left.len(), if left.len() == 1 { "" } else { "s" });
                self.u_stage = if left.iter().any(|l| l.is_registry()) { UStage::Registry } else { UStage::Files };
                self.u_page_msg.clear();
                self.u_left = left;
            }
            Message::UToggle(i) if self.busy.is_none() => {
                if let Some(l) = self.u_left.get_mut(i) { l.selected = !l.selected; }
            }
            Message::UDelete if self.busy.is_none() && matches!(self.u_stage, UStage::Registry | UStage::Files) => {
                // Deletes the checked items on this step only; the window stays open with the result.
                let stage = self.u_stage;
                let picked: Vec<usize> = self.u_left.iter().enumerate().filter(|(_, l)| l.selected && stage.shows(l)).map(|(i, _)| i).collect();
                if picked.is_empty() { return Task::none(); }
                let items: Vec<uninstall::Leftover> = picked.iter().map(|&i| self.u_left[i].clone()).collect();
                let name = self.u_name.clone();
                self.busy = Some(Busy::Cleaning);
                let backup = self.settings.backup;
                self.u_page_msg = if backup { "Backing up, then deleting…" } else { "Deleting…" }.into();
                let admin = self.admin;
                return Task::perform(
                    blocking(move || (picked, uninstall::delete_with_backup(&engine::Ctx::new(admin), &name, &items, backup))),
                    |(picked, result)| Message::UDeleted(picked, result),
                );
            }
            Message::UDeleted(picked, result) => {
                self.busy = None;
                match result {
                    Ok(done) => {
                        // Drop what was removed; anything that failed stays listed and checked.
                        let gone: HashSet<usize> = picked.iter().zip(&done.removed).filter(|(_, ok)| **ok).map(|(i, _)| *i).collect();
                        let mut index = 0;
                        self.u_left.retain(|_| { let keep = !gone.contains(&index); index += 1; keep });
                        let all_removed = done.removed.iter().all(|ok| *ok);
                        if self.u_stage == UStage::Registry && all_removed {
                            // As in Revo: once the registry items are gone, move on to files and folders.
                            self.u_stage = UStage::Files;
                            self.u_page_msg = format!("Registry items: {}", done.message);
                            self.u_deleted_here = false;
                        } else {
                            // Stay on this step so failures can be seen and retried.
                            self.u_page_msg = done.message;
                            self.u_deleted_here = true;
                        }
                    }
                    Err(e) => self.u_page_msg = e,
                }
                return Task::perform(blocking(uninstall::list_backups), Message::UBackups);
            }
            Message::UDone(r) => {
                // A restore from the Backups list.
                self.busy = None;
                self.u_msg = r.unwrap_or_else(|e| e);
                return Task::batch([
                    Task::perform(blocking(uninstall::list_apps), Message::UApps),
                    Task::perform(blocking(uninstall::list_backups), Message::UBackups),
                ]);
            }
            Message::URestore(i) if self.busy.is_none() => {
                if let Some(b) = self.u_backups.get(i) {
                    let dir = b.dir.clone();
                    self.busy = Some(Busy::Cleaning);
                    self.u_msg = "Restoring backup…".into();
                    return Task::perform(blocking(move || uninstall::restore(&dir)), |r| Message::UDone(r));
                }
            }
            Message::SetMode(m) if self.busy.is_none() => {
                self.page = Page::Cleanup;
                self.mode = m;
                self.items.clear();
                self.scanned = false;
                self.status = "Ready".into();
            }
            Message::Scan if self.busy.is_none() => {
                self.busy = Some(Busy::Scanning);
                self.items.clear();
                self.status = "Scanning… nothing is changed during a scan.".into();
                let (admin, level, only) = (self.admin, self.mode.level(), self.mode == Mode::ScanOnly);
                return Task::perform(blocking(move || engine::scan(&engine::Ctx::new(admin), level, only)), Message::Scanned);
            }
            Message::Scanned(items) => {
                self.busy = None;
                self.scanned = true;
                self.status = format!("Scan complete: {} items found. Review your selection.", items.len());
                self.items = items;
                self.disk = sys::disk_space();
            }
            Message::Toggle(i) if self.can_select() => {
                if let Some(it) = self.items.get_mut(i) { it.selected = !it.selected; }
            }
            Message::Set(i, v) if self.can_select() => {
                if let Some(it) = self.items.get_mut(i) { it.selected = v; }
            }
            Message::SelectRoutine if self.can_select() => {
                for it in &mut self.items { it.selected = it.target.risk == Risk::Normal; }
            }
            Message::SmartSelect if self.can_select() => {
                self.busy = Some(Busy::Scanning);
                self.status = "Asking the local Ollama model for a cleanup recommendation…".into();
                let mut items = self.items.clone();
                return Task::perform(blocking(move || { let ai = engine::smart_select(&mut items); (items, ai) }), |(items, ai)| Message::SmartSelected(items, ai));
            }
            Message::SmartSelected(items, ai) => {
                self.busy = None;
                self.items = items;
                let count = self.selected().count();
                self.status = if ai {
                    format!("Local Ollama recommendation marked {count} item{}; review before cleaning.", if count == 1 { "" } else { "s" })
                } else {
                    format!("Ollama unavailable; selected the built-in routine ({count} items). Review before cleaning.")
                };
            }
            Message::DeselectAll if self.can_select() => {
                for it in &mut self.items { it.selected = false; }
            }
            Message::AskClean if self.busy.is_none() && self.selected().count() > 0 => {
                self.purge.clear();
                self.sheet = Some(Sheet::Confirm);
            }
            Message::PurgeInput(s) => self.purge = s,
            Message::ConfirmClean => {
                if self.needs_purge_word() && self.purge != "PURGE" { return Task::none(); }
                self.sheet = None;
                self.busy = Some(Busy::Cleaning);
                self.status = "Cleaning selected items. An uninstaller may ask for input.".into();
                let ids: HashSet<String> = self.selected().map(|i| i.target.id.clone()).collect();
                let (admin, level) = (self.admin, self.mode.level());
                return Task::perform(blocking(move || engine::clean(&engine::Ctx::new(admin), level, &ids)), Message::Cleaned);
            }
            Message::Cleaned(r) => {
                self.busy = None;
                self.items.clear();
                self.scanned = false;
                self.status = format!("Finished: {} files removed, {} freed, {} skipped.", r.removed, size_text(r.bytes), r.failed);
                self.disk = sys::disk_space();
                self.sheet = Some(Sheet::Report(r));
            }
            Message::CloseSheet => self.sheet = None,
            Message::OpenLog => {
                if let Some(Sheet::Report(r)) = &self.sheet { sys::open(&r.log); }
            }
            Message::OpenStorage => { sys::open(storage_settings()); }
            Message::OpenLogs => {
                let dir = engine::log_root();
                let _ = std::fs::create_dir_all(&dir);
                sys::open(dir);
            }
            Message::Elevate if self.busy.is_none() => {
                if sys::relaunch_elevated() { return window::latest().and_then(window::close); }
                self.status = "Administrator access was cancelled.".into();
            }
            Message::CheckUpdates if self.busy.is_none() => {
                self.updates = Updates::Checking;
                return Task::perform(blocking(update::check), Message::UpdateChecked);
            }
            Message::UpdateChecked(r) => {
                self.updates = match r {
                    Ok(Some(rel)) => Updates::Available(rel),
                    Ok(None) => Updates::UpToDate,
                    Err(e) => Updates::Failed(e),
                };
            }
            Message::InstallUpdate if self.busy.is_none() => {
                if let Updates::Available(rel) = self.updates.clone() {
                    self.busy = Some(Busy::Updating);
                    self.status = format!("Downloading Still {}…", rel.version);
                    return Task::perform(blocking(move || update::install(&rel)), Message::Installed);
                }
            }
            Message::Installed(Ok(())) => return window::latest().and_then(window::close),
            Message::Installed(Err(e)) => {
                self.busy = None;
                self.status = e;
            }
            Message::Drag => return window::latest().and_then(window::drag),
            Message::Resize(dir) => return window::latest().and_then(move |id| window::drag_resize(id, dir)),
            Message::Minimize => return window::latest().and_then(|id| window::minimize(id, true)),
            Message::ToggleMaximize => return window::latest().and_then(window::toggle_maximize),
            Message::Close => return self.try_close(None),
            Message::CloseRequested(id) => return self.try_close(Some(id)),
            _ => {}
        }
        Task::none()
    }

    /// Opens the uninstall window for `app` at `stage`, clearing what the last run left.
    fn open_uninstall_window(&mut self, app: uninstall::AppEntry, stage: UStage, ran: bool) {
        self.u_name = app.name.clone();
        self.u_target = Some(app);
        self.u_left.clear();
        self.u_scanned = false;
        self.u_note.clear();
        self.u_page_msg.clear();
        self.u_installed = false;
        self.u_ran = ran;
        self.u_stage = stage;
        self.u_deleted_here = false;
        self.sheet = Some(Sheet::Uninstall);
    }

    fn try_close(&mut self, id: Option<window::Id>) -> Task<Message> {
        if self.busy.is_some() {
            // Closing mid-uninstall or mid-update could leave things half done.
            self.status = "Still is busy. Wait for the current operation to finish.".into();
            return Task::none();
        }
        match id {
            Some(id) => window::close(id),
            None => window::latest().and_then(window::close),
        }
    }

    fn can_select(&self) -> bool {
        self.busy.is_none() && self.mode != Mode::ScanOnly && self.sheet.is_none()
    }

    fn needs_purge_word(&self) -> bool {
        self.selected().any(|i| i.target.risk == Risk::High)
    }

    // --- View ----------------------------------------------------------------------------

    fn view(&self) -> Element<'_, Message> {
        let divider = container(space()).width(1).height(Length::Fill).style(|_| container::Style { background: Some(pick(0xD9D9DE, 0x38383C).into()), ..Default::default() });
        let content = row![self.sidebar(), divider, self.content()].height(Length::Fill);
        let root: Element<Message> = if CUSTOM_WINDOW_CHROME {
            column![self.window_bar(), content].into()
        } else {
            content.into()
        };
        let base = container(root)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|_| container::Style { background: Some(window_bg().into()), ..Default::default() });
        let mut layers = stack![base];
        if let Some(sheet) = &self.sheet {
            let card = match sheet {
                Sheet::Confirm => self.confirm_sheet(),
                Sheet::Report(r) => report_sheet(r),
                Sheet::Uninstall => self.uninstall_window(),
                Sheet::ConfirmUninstall => self.confirm_uninstall_sheet(),
                Sheet::ConfirmLarge => self.confirm_large_sheet(),
                Sheet::ConfirmDupes => self.confirm_dupes_sheet(),
                Sheet::ConfirmAiModels => self.confirm_ai_models_sheet(),
            };
            // Dim to focus: a modal sheet over a scrim, as on macOS.
            let overlay = container(center(card))
                .width(Length::Fill)
                .height(Length::Fill)
                .style(|_| container::Style { background: Some(alpha(Color::BLACK, 0.22).into()), ..Default::default() });
            layers = layers.push(opaque(overlay));
        }
        if !NATIVE_WINDOW_CONTROLS {
            layers = layers.push(resize_handles());
        }
        layers.into()
    }

    fn window_bar(&self) -> Element<'_, Message> {
        let mac_style = self.settings.mac_controls;
        let sidebar_drag: Element<Message> = if mac_style {
            row![
                container(traffic_lights()).padding(Padding::new(0.0).left(18).right(12)),
                mouse_area(space().width(Length::Fill).height(40))
                    .on_press(Message::Drag),
            ].width(Length::Fill).height(40).align_y(Alignment::Center).into()
        } else {
            mouse_area(space().width(Length::Fill).height(40)).on_press(Message::Drag).into()
        };
        let content_drag = mouse_area(space().width(Length::Fill).height(40)).on_press(Message::Drag);
        let controls: Element<Message> = if mac_style {
            space().width(0).into()
        } else {
            row![
                caption_button(icons::CAPTION_MINIMIZE, Message::Minimize, false),
                caption_button(icons::CAPTION_MAXIMIZE, Message::ToggleMaximize, false),
                caption_button(icons::CAPTION_CLOSE, Message::Close, true),
            ]
            .spacing(0)
            .into()
        };
        container(row![
            container(sidebar_drag).width(232).height(40)
                .style(|_| container::Style { background: Some(pick(0xECECF0, 0x2A2A2D).into()), ..Default::default() }),
            container(content_drag).width(Length::Fill).height(40)
                .style(|_| container::Style { background: Some(window_bg().into()), ..Default::default() }),
            controls,
        ].align_y(Alignment::Center).spacing(0))
            .width(Length::Fill).height(40)
            .into()
    }

    fn sidebar(&self) -> Element<'_, Message> {
        let idle = self.busy.is_none();
        let nav_mode = |m: Mode, icon: &'static [u8], tint: u32| {
            nav_item(m.title(), icon, rgb(tint), self.page == Page::Cleanup && self.mode == m, idle.then_some(Message::SetMode(m)))
        };
        let top: Element<Message> = if CUSTOM_WINDOW_CHROME {
            space().height(0).into()
        } else if NATIVE_WINDOW_CONTROLS {
            space().height(52).into()
        } else { space().height(0).into() };
        let mut tools = column![
            section("Cleanup"),
            nav_mode(Mode::Quick, icons::BOLT, 0x007AFF),
            nav_mode(Mode::Deep, icons::LAYERS, 0x5856D6),
            nav_mode(Mode::Full, icons::TRASH, 0xFF3B30),
            nav_mode(Mode::Privacy, icons::SHIELD, 0x30B0C7),
            nav_mode(Mode::ScanOnly, icons::SEARCH, 0x8E8E93),
            nav_item("Duplicate Finder", icons::LAYERS, rgb(0x5AC8FA), self.page == Page::Dupes, idle.then_some(Message::Go(Page::Dupes))),
            nav_item("Large Files", icons::DRIVE, rgb(0xFF2D55), self.page == Page::Large, idle.then_some(Message::Go(Page::Large))),
            nav_item("Disk Space", icons::GRID, rgb(0xAF52DE), self.page == Page::Disk, idle.then_some(Message::Go(Page::Disk))),
            section("System"),
            nav_item("Monitor", icons::CLOCK, rgb(0x34C759), self.page == Page::Monitor, idle.then_some(Message::Go(Page::Monitor))),
            nav_item("Startup Items", icons::BOLT, rgb(0xFF9500), self.page == Page::Startup, idle.then_some(Message::Go(Page::Startup))),
            section("Tools"),
            nav_item("Storage Settings", icons::DRIVE, rgb(0x34C759), false, Some(Message::OpenStorage)),
        ]
        .spacing(2);
        if cfg!(windows) {
            tools = tools.push(section("Windows"));
            tools = tools.push(nav_item("System Optimization", icons::UPDATE, rgb(0x007AFF), self.page == Page::Optimize, idle.then_some(Message::Go(Page::Optimize))));
            tools = tools.push(nav_item("System Maintenance", icons::SHIELD, rgb(0x5856D6), self.page == Page::Maintain, idle.then_some(Message::Go(Page::Maintain))));
        }
        tools = tools.push(nav_item("App Uninstaller", icons::GRID, rgb(0xFF9500), self.page == Page::Uninstaller, idle.then_some(Message::OpenUninstaller)));
        tools = tools.push(nav_item("Cleanup Logs", icons::DOC, rgb(0x636366), false, Some(Message::OpenLogs)));

        let brand = row![
            svg(svg::Handle::from_memory(include_bytes!("../assets/Still.svg").as_slice())).width(40).height(40),
            column![text("Still").size(16).font(SEMIBOLD).color(ink()), text("System Care").size(11).color(secondary())],
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        // Access and version live in Settings; the sidebar only announces a pending update.
        let footer: Element<Message> = if matches!(self.updates, Updates::Available(_)) { self.update_panel() } else { space().into() };

        container(
            column![
                top,
                container(brand).padding(Padding::new(0.0).left(8).bottom(6)),
                scrollable(tools).height(Length::Fill).direction(scrollable::Direction::Vertical(scrollable::Scrollbar::new().width(4).scroller_width(4).margin(2))),
                nav_item("Operation History", icons::CLOCK, rgb(0x636366), self.page == Page::History, idle.then_some(Message::Go(Page::History))),
                nav_item("Settings", icons::SHIELD, rgb(0x8E8E93), self.page == Page::Settings, idle.then_some(Message::Go(Page::Settings))),
                space().height(8),
                footer,
            ]
            .padding(Padding::new(0.0).left(10).right(10).bottom(14)),
        )
        .width(232)
        .height(Length::Fill)
        .style(|_| container::Style {
            background: Some(pick(0xECECF0, 0x2A2A2D).into()),
            border: Border { color: pick(0xD9D9DE, 0x38383C), width: 0.0, radius: 0.0.into() },
            ..Default::default()
        })
        .into()
    }

    fn update_panel(&self) -> Element<'_, Message> {
        let idle = self.busy.is_none();
        let version = format!("Version {} (build {})", update::CURRENT, update::BUILD_VERSION_CODE);
        let body: Element<Message> = match &self.updates {
            Updates::Off => column![
                text(format!("{version} · Automatic checks off")).size(11).color(tertiary()),
                link("Check for Updates", idle.then_some(Message::CheckUpdates)),
            ].spacing(2).into(),
            Updates::Checking => text(format!("{version} · Checking for updates…")).size(11).color(tertiary()).into(),
            Updates::UpToDate => column![
                text(format!("{version} · Up to date")).size(11).color(tertiary()),
                link("Check for Updates", idle.then_some(Message::CheckUpdates)),
            ].spacing(2).into(),
            Updates::Failed(e) => column![
                text(format!("{version} · Couldn't check for updates")).size(11).color(tertiary()),
                text(e.as_str()).size(10).color(tertiary()),
                link("Try Again", idle.then_some(Message::CheckUpdates)),
            ].spacing(2).into(),
            Updates::Available(rel) => {
                let label = if self.busy == Some(Busy::Updating) { "Installing…" } else { "Install & Restart" };
                return card(
                    column![
                        row![icon(icons::UPDATE, 13.0, ACCENT), text(format!("Still {} is available", rel.version)).size(12).font(SEMIBOLD).color(ink())].spacing(6).align_y(Alignment::Center),
                        text(if rel.notes.is_empty() { "A newer version is ready to install." } else { rel.notes.lines().next().unwrap_or_default() }).size(11).color(secondary()),
                        container(push_button(label, Some(ACCENT), idle.then_some(Message::InstallUpdate)).padding([4, 10])).padding(Padding::new(0.0).top(4)),
                    ]
                    .spacing(4)
                    .into(),
                )
                .padding([10, 12])
                .into();
            }
        };
        container(body).padding(Padding::new(0.0).left(4)).into()
    }

    fn uninstaller_view(&self) -> Element<'_, Message> {
        let idle = self.busy.is_none();
        let toolbar = mouse_area(
            container(text("App Uninstaller").size(15).font(SEMIBOLD).color(ink())).height(52).width(Length::Fill).padding(Padding::new(0.0).left(28)).align_y(Alignment::Center),
        )
        .on_press(Message::Drag);
        fn pane<'a>(c: Element<'a, Message>) -> Element<'a, Message> {
            scrollable(container(c).padding(Padding::new(0.0).right(10))).height(Length::Fill).into()
        }

        let mut apps = column![].spacing(2);
        for (i, a) in self.u_apps.iter().enumerate() {
            let picked = self.u_pick == Some(i);
            let sub = [a.publisher.as_str(), a.version.as_str()].iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join(" · ");
            apps = apps.push(
                button(column![text(&a.name).size(13).color(ink()), text(sub).size(11).color(secondary())].spacing(1).width(Length::Fill))
                    .padding([6, 10])
                    .width(Length::Fill)
                    .on_press_maybe(idle.then_some(Message::UPick(i)))
                    .style(move |_, st| button::Style {
                        background: Some(if picked { alpha(ACCENT, 0.16) } else if matches!(st, button::Status::Hovered) { overlay(0.05) } else { Color::TRANSPARENT }.into()),
                        text_color: ink(),
                        border: Border { radius: 6.0.into(), ..Default::default() },
                        ..Default::default()
                    }),
            );
        }
        let picked = self.u_pick.is_some();
        let left_col = column![
            text(if cfg!(target_os = "macos") { "Applications" } else { "Installed apps" }).size(13).font(SEMIBOLD).color(ink()),
            container(pane(apps.into())).height(Length::Fill),
            row![
                push_button("Uninstall & Scan", Some(ACCENT), (idle && picked).then_some(Message::URun)).padding([6, 14]),
                push_button("Scan Leftovers", None, (idle && picked).then_some(Message::UScan)).padding([6, 14]),
            ]
            .spacing(8),
        ]
        .spacing(8)
        .width(340);

        let mut backups = column![].spacing(2);
        for (i, b) in self.u_backups.iter().enumerate() {
            backups = backups.push(
                row![
                    text(format!("{} · {} item{}", b.app, b.entries, if b.entries == 1 { "" } else { "s" })).size(12).color(ink()).width(Length::Fill),
                    text(&b.created).size(11).color(secondary()),
                    push_button("Restore", None, idle.then_some(Message::URestore(i))).padding([3, 10]),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            );
        }
        if self.u_backups.is_empty() {
            backups = backups.push(text("No backups yet. Turn on backups in Settings to be able to roll back.").size(12).color(secondary()));
        }
        let right_col = column![
            text("Backups").size(13).font(SEMIBOLD).color(ink()),
            container(pane(backups.into())).height(Length::Fill),
        ]
        .spacing(8)
        .width(Length::Fill);

        column![
            toolbar,
            container(row![left_col, right_col].spacing(24)).height(Length::Fill).padding(Padding::new(0.0).left(28).right(28).bottom(8)),
            column![hrule(), container(text(&self.u_msg).size(12).color(secondary())).padding([12, 28]).width(Length::Fill)
                .style(|_| container::Style { background: Some(pick(0xFAFAFB, 0x252527).into()), ..Default::default() })],
        ]
        .into()
    }

    fn content(&self) -> Element<'_, Message> {
        match self.page { Page::Uninstaller => return self.uninstaller_view(), Page::Dupes => return self.dupes_view(), Page::Startup => return self.startup_view(), Page::Optimize => return self.optimize_view(), Page::Maintain => return self.maintain_view(), Page::Monitor => return self.monitor_view(), Page::Settings => return self.settings_view(), Page::Large => return self.large_view(), Page::History => return self.history_view(), Page::Disk => return self.disk_view(), Page::Cleanup => {} }
        let toolbar = mouse_area(
            container(text(self.mode.title()).size(15).font(SEMIBOLD).color(ink()))
                .height(52)
                .width(Length::Fill)
                .padding(Padding::new(0.0).left(28))
                .align_y(Alignment::Center),
        )
        .on_press(Message::Drag);

        let selected_bytes: u64 = self.selected().map(|i| i.bytes).sum();
        let (free, used, sub) = match self.disk {
            Some((free, total)) if total > 0 => {
                let used = (total - free) as f32 / total as f32;
                (size_text(free), used, format!("of {} · {:.0}% used", size_text(total), used * 100.0))
            }
            _ => ("—".into(), 0.0, String::new()),
        };
        let stats = card(
            column![
                row![
                    stat(if cfg!(windows) { "Available on Windows drive" } else { "Available on disk" }, free, ink(), Some(sub)),
                    vrule(),
                    stat("Selected size", size_text(selected_bytes), ACCENT, None),
                    vrule(),
                    stat("Selected items", self.selected().count().to_string(), ink(), None),
                ]
                .spacing(18),
                progress_bar(0.0..=1.0, used).girth(6).style(|_| progress_bar::Style {
                    background: pick(0xE5E5EA, 0x3A3A3F).into(),
                    bar: ACCENT.into(),
                    border: Border { radius: 3.0.into(), ..Default::default() },
                }),
            ]
            .spacing(12)
            .into(),
        )
        .padding([14, 18]);

        let can = self.can_select() && !self.items.is_empty();
        let mut links = row![].spacing(14);
        if self.mode != Mode::ScanOnly {
            links = links.push(link("Smart Select", can.then_some(Message::SmartSelect)));
            links = links.push(link("Select Routine", can.then_some(Message::SelectRoutine)));
            links = links.push(link("Deselect All", can.then_some(Message::DeselectAll)));
        }
        let hint = if self.scanned { format!("{} items found. Sizes exclude files Still can't read.", self.items.len()) } else { "Scan first. Nothing is removed until you approve.".into() };
        let header = row![
            column![text("Cleanup targets").size(13).font(SEMIBOLD).color(ink()), text(hint).size(11).color(secondary())].spacing(2).width(Length::Fill),
            links,
        ]
        .align_y(Alignment::End);

        let list: Element<Message> = if self.items.is_empty() { self.empty_state() } else { self.item_list() };

        let busy_dot: Element<Message> = if self.busy.is_some() { icon(icons::CLOCK, 14.0, tertiary()) } else { space().width(0).into() };
        let clean_color = if self.mode == Mode::Full { RED } else { ACCENT };
        let mut actions = row![push_button("Scan", None, self.busy.is_none().then_some(Message::Scan)).padding([6, 18])].spacing(10);
        if self.mode != Mode::ScanOnly {
            let ready = self.busy.is_none() && self.selected().count() > 0;
            actions = actions.push(push_button("Clean Selected", Some(clean_color), ready.then_some(Message::AskClean)).padding([6, 18]));
        }
        let bottom = column![
            hrule(),
            container(row![busy_dot, text(&self.status).size(12).color(secondary()).width(Length::Fill), actions].spacing(8).align_y(Alignment::Center))
                .padding([12, 28])
                .style(|_| container::Style { background: Some(pick(0xFAFAFB, 0x252527).into()), ..Default::default() }),
        ];

        column![
            toolbar,
            column![text(self.mode.blurb()).size(13).color(secondary()), stats, header].spacing(14).padding(Padding::new(0.0).left(28).right(28).bottom(8)),
            container(list).height(Length::Fill),
            bottom,
        ]
        .into()
    }

    fn empty_state(&self) -> Element<'_, Message> {
        let (title, body) = match (&self.busy, self.scanned) {
            (Some(Busy::Scanning), _) => ("Scanning…", "This scan makes no changes to your files."),
            (_, true) => ("Nothing Found", "No accessible items matched this mode. Try another mode."),
            _ => ("Ready to Scan", "See what's taking up space before making any changes."),
        };
        center(
            column![
                container(icon(icons::SEARCH, 26.0, ACCENT)).width(56).height(56).center_x(56).center_y(56).style(|_| container::Style {
                    background: Some(pick(0xE6F0FF, 0x1B2F4D).into()),
                    border: Border { radius: 14.0.into(), ..Default::default() },
                    ..Default::default()
                }),
                text(title).size(17).font(SEMIBOLD).color(ink()),
                text(body).size(13).color(secondary()),
            ]
            .spacing(8)
            .align_x(Alignment::Center),
        )
        .into()
    }

    fn item_list(&self) -> Element<'_, Message> {
        // Group rows by category, keeping scan order.
        let mut groups: Vec<(&str, Vec<usize>)> = vec![];
        for (i, it) in self.items.iter().enumerate() {
            match groups.iter_mut().find(|(g, _)| *g == it.target.group) {
                Some((_, v)) => v.push(i),
                None => groups.push((&it.target.group, vec![i])),
            }
        }
        let enabled = self.can_select();
        let mut col = column![].spacing(6);
        for (gi, (name, idx)) in groups.into_iter().enumerate() {
            col = col.push(container(text(name).size(12).font(SEMIBOLD).color(secondary())).padding(Padding::new(0.0).left(4).top(if gi == 0 { 0.0 } else { 12.0 })));
            let mut rows = column![];
            for (n, i) in idx.into_iter().enumerate() {
                if n > 0 { rows = rows.push(container(hrule()).padding(Padding::new(0.0).left(44))); }
                rows = rows.push(item_row(&self.items[i], i, enabled));
            }
            col = col.push(card(rows.into()));
        }
        scrollable(container(col).padding(Padding::new(0.0).left(28).right(28).bottom(16)))
            .height(Length::Fill)
            .direction(scrollable::Direction::Vertical(scrollable::Scrollbar::new().width(6).scroller_width(6).margin(3)))
            .style(|t, s| {
                let mut st = scrollable::default(t, s);
                st.vertical_rail.background = None;
                st.vertical_rail.border = Border::default();
                st.vertical_rail.scroller.background = overlay(0.28).into();
                st.vertical_rail.scroller.border = Border { radius: 3.0.into(), ..Default::default() };
                st
            })
            .into()
    }

    /// The uninstall window, one step at a time as in Revo Uninstaller: the app's own uninstaller,
    /// then a scanning mode, then leftover registry items, then leftover files and folders.
    fn uninstall_window(&self) -> Element<'_, Message> {
        let name = if self.u_name.is_empty() { "the app" } else { self.u_name.as_str() };
        let (window_title, heading) = match self.u_stage {
            UStage::Uninstalling | UStage::ChooseMode | UStage::Scanning if self.u_ran => (format!("Uninstalling {name}"), "Uninstall and scan".to_string()),
            UStage::Uninstalling | UStage::ChooseMode | UStage::Scanning => (format!("Scanning {name}"), "Scan for leftovers".to_string()),
            UStage::Registry => (format!("Uninstalling {name}"), "Found leftover registry items".to_string()),
            UStage::Files => (format!("Uninstalling {name}"), "Found leftover files and folders".to_string()),
        };
        let header = column![
            text(window_title).size(12).color(secondary()),
            text(heading).size(22).font(SEMIBOLD).color(ink()),
        ]
        .spacing(4);
        let header = container(header).padding([14, 16]).width(Length::Fill).style(|_| container::Style {
            background: Some(alpha(ACCENT, if dark() { 0.18 } else { 0.10 }).into()),
            border: Border { radius: 8.0.into(), ..Default::default() },
            ..Default::default()
        });

        let (body, footer): (Element<Message>, Element<Message>) = match self.u_stage {
            UStage::Uninstalling | UStage::ChooseMode | UStage::Scanning => self.uninstall_steps(name),
            UStage::Registry | UStage::Files => self.leftover_step(),
        };
        let content = column![header, container(body).height(Length::Fill), hrule(), footer].spacing(14);
        sheet_card_sized(container(content).height(Length::Fixed(540.0)).into(), 760.0)
    }

    /// Steps before the review: the uninstaller's progress, the scanning modes and the Scan button.
    fn uninstall_steps(&self, name: &str) -> (Element<'_, Message>, Element<'_, Message>) {
        let stage = self.u_stage;
        let step = |done: bool, running: bool, label: String| -> Element<'_, Message> {
            let mark: Element<Message> = if done { icon(icons::CHECK, 16.0, rgb(0x34C759)) } else if running { icon(icons::CLOCK, 16.0, ACCENT) } else { icon(icons::CLOCK, 16.0, tertiary()) };
            let mut col = column![text(label).size(13).color(if done || running { ink() } else { secondary() })].spacing(6).width(Length::Fill);
            if running { col = col.push(marquee(self.u_anim)); }
            row![mark, col].spacing(10).align_y(Alignment::Start).into()
        };
        let mut steps = column![].spacing(14);
        if self.u_ran {
            let label = if stage == UStage::Uninstalling { format!("Running {name}'s own uninstaller. Follow its window until it finishes.") } else { self.u_note.clone() };
            steps = steps.push(step(stage != UStage::Uninstalling, stage == UStage::Uninstalling, label));
        }
        let scan_label = match stage {
            UStage::Scanning => format!("Scanning for leftover files, folders and registry items ({} mode)…", self.u_mode.title()),
            _ if self.u_ran => "When the uninstaller has finished, choose a scanning mode and press Scan.".to_string(),
            _ => "Choose a scanning mode and press Scan.".to_string(),
        };
        steps = steps.push(step(false, stage == UStage::Scanning, scan_label));

        let mut body = column![steps].spacing(14);
        if self.u_installed && stage == UStage::ChooseMode {
            body = body.push(
                container(text(format!("{name} still appears to be installed. If its uninstaller window is still open, finish it first, then press Scan. Deleting the files of an app that is still installed can break it.")).size(12).color(pick(0x8A5A00, 0xFFD27F)))
                    .padding([8, 10])
                    .width(Length::Fill)
                    .style(|_| container::Style { background: Some(pick(0xFFF6E0, 0x3A3020).into()), border: Border { radius: 8.0.into(), ..Default::default() }, ..Default::default() }),
            );
        }
        // The modes stay visible throughout, but only take a choice once the uninstaller is done.
        let choosing = stage == UStage::ChooseMode;
        let mut modes = row![].spacing(18);
        for mode in uninstall::ScanMode::ALL {
            let title_color = if choosing { ink() } else { tertiary() };
            let choice = row![
                radio("", mode, Some(self.u_mode), Message::UScanMode).size(16).spacing(0),
                column![text(mode.title()).size(13).font(SEMIBOLD).color(title_color), text(mode.blurb()).size(11).color(secondary())].spacing(2).width(Length::Fill),
            ]
            .spacing(8)
            .align_y(Alignment::Start)
            .width(Length::FillPortion(1));
            modes = modes.push(mouse_area(choice).on_press(Message::UScanMode(mode)));
        }
        body = body.push(text("Scanning modes").size(12).font(SEMIBOLD).color(secondary()));
        body = body.push(card(container(modes).padding([12, 14]).into()));
        body = body.push(text("Scanning changes nothing. You review everything it finds, registry items first, then files and folders.").size(12).color(secondary()));

        let footer = container(row![
            push_button("Cancel", None, (self.busy.is_none()).then_some(Message::UFinish)),
            push_button("Scan", Some(ACCENT), (choosing && self.busy.is_none()).then_some(Message::UScanNow)),
        ].spacing(10)).align_right(Length::Fill).into();
        (body.into(), footer)
    }

    /// One review step: the registry items, or the files and folders. Delete removes the checked
    /// items on this step and keeps the window open; Next or Finish moves on.
    fn leftover_step(&self) -> (Element<'_, Message>, Element<'_, Message>) {
        let stage = self.u_stage;
        let idle = self.busy.is_none();
        let shown: Vec<(usize, &uninstall::Leftover)> = self.u_left.iter().enumerate().filter(|(_, l)| stage.shows(l)).collect();
        let n = shown.len();
        let picked = shown.iter().filter(|(_, l)| l.selected).count();

        let mut list = column![].spacing(2);
        for (i, l) in &shown {
            let i = *i;
            let tag = match l.kind {
                uninstall::Kind::Dir | uninstall::Kind::File => size_text(l.bytes),
                uninstall::Kind::Reg => "Key".into(),
                uninstall::Kind::RegValue => "Value".into(),
            };
            list = list.push(
                row![
                    checkbox(l.selected).size(16).on_toggle_maybe(idle.then_some(move |_| Message::UToggle(i))),
                    text(l.label()).size(12).color(ink()).width(Length::Fill),
                    text(tag).size(11).color(secondary()),
                ]
                .spacing(8)
                .align_y(Alignment::Center)
                .padding([3, 0]),
            );
        }
        let what = if stage == UStage::Registry { "registry items" } else { "files or folders" };
        let list: Element<Message> = if n == 0 {
            center(text(if self.u_deleted_here { format!("No leftover {what} remain.") } else { format!("No leftover {what} were found.") }).size(13).color(secondary())).into()
        } else {
            scrollable(container(list).padding(Padding::new(0.0).right(10))).height(Length::Fill).into()
        };

        let counts = if stage == UStage::Registry {
            let keys = shown.iter().filter(|(_, l)| l.kind == uninstall::Kind::Reg).count();
            format!("Keys: {keys}   Values: {}", n - keys)
        } else {
            let folders = shown.iter().filter(|(_, l)| l.kind == uninstall::Kind::Dir).count();
            let bytes: u64 = shown.iter().map(|(_, l)| l.bytes).sum();
            format!("Folders: {folders}   Files: {}   Total size: {}", n - folders, size_text(bytes))
        };
        let hint = if self.settings.backup { "Checked items are backed up first; restore them from Backups." } else { "Backups are off in Settings: deleted items can't be restored." };
        let status: Element<Message> = if !idle {
            column![text(&self.u_page_msg).size(12).color(secondary()), marquee(self.u_anim)].spacing(6).width(Length::Fill).into()
        } else if !self.u_page_msg.is_empty() {
            row![icon(icons::CHECK, 14.0, rgb(0x34C759)), text(&self.u_page_msg).size(12).color(ink())].spacing(6).align_y(Alignment::Center).width(Length::Fill).into()
        } else {
            text(hint).size(12).color(secondary()).width(Length::Fill).into()
        };

        let body = column![
            row![
                link("Select All", (idle && picked < n).then_some(Message::USelectAll(true))),
                link("Select None", (idle && picked > 0).then_some(Message::USelectAll(false))),
                text(if n > 0 { format!("{picked} of {n} selected") } else { String::new() }).size(12).color(secondary()).width(Length::Fill).align_x(iced::alignment::Horizontal::Right),
            ].spacing(14).align_y(Alignment::Center),
            card(container(list).padding([8, 12]).height(Length::Fill).into()).height(Length::Fill),
            row![status, text(counts).size(12).color(secondary())].spacing(12).align_y(Alignment::Center),
        ]
        .spacing(10);
        // Revo runs as administrator; without it, protected folders such as Windows Prefetch can't be read.
        let body = if cfg!(windows) && !self.admin && stage == UStage::Files {
            body.push(text("Still isn't running as administrator, so protected folders such as Windows Prefetch weren't checked. Use Open as Administrator in Settings before uninstalling to include them.").size(11).color(tertiary()))
        } else { body };

        let delete = push_button("Delete", Some(RED), (idle && picked > 0).then_some(Message::UDelete));
        let footer = if stage == UStage::Registry {
            row![delete, space().width(Length::Fill), push_button("Cancel", None, idle.then_some(Message::UFinish)), push_button("Next", Some(ACCENT), idle.then_some(Message::UNext))]
        } else {
            row![delete, space().width(Length::Fill), push_button("Finish", Some(ACCENT), idle.then_some(Message::UFinish))]
        };
        (body.into(), footer.spacing(10).align_y(Alignment::Center).into())
    }

    fn confirm_uninstall_sheet(&self) -> Element<'_, Message> {
        let picked = self.u_pick.and_then(|i| self.u_apps.get(i));
        let Some(app) = picked else {
            return sheet_card(column![
                text("No application selected").size(15).font(SEMIBOLD).color(ink()),
                push_button("Close", Some(ACCENT), Some(Message::CloseSheet)),
            ].spacing(8).into());
        };
        let source = match app.key.split_once(':').map(|(kind, _)| kind).unwrap_or("") {
            "mac" => "macOS application bundle",
            "flatpak" => "Flatpak package",
            "snap" => "Snap package",
            "apt" => "APT package",
            "pacman" => "Pacman package",
            "dnf" => "DNF package",
            _ => "registered app uninstaller",
        };
        sheet_card(column![
            text(format!("Uninstall {}?", app.name)).size(15).font(SEMIBOLD).color(ink()),
            text(format!("Still will use the {source}. Package removal may ask for administrator access. Review any package-manager prompt before accepting.")).size(13).color(secondary()),
            text("When the uninstaller finishes, choose a scan mode (Safe, Moderate or Advanced) to find leftover files, folders and registry items. You choose what to delete in a separate review step.").size(13).color(secondary()),
            container(row![
                push_button("Cancel", None, Some(Message::CloseSheet)),
                push_button("Uninstall", Some(RED), Some(Message::UConfirmRun)),
            ].spacing(10)).align_right(Length::Fill),
        ].spacing(9).into())
    }

    fn confirm_sheet(&self) -> Element<'_, Message> {
        let n = self.selected().count();
        let high = self.selected().filter(|i| i.target.risk == Risk::High).count();
        let mut body = column![
            text(format!("Clean {n} selected item{}?", if n == 1 { "" } else { "s" })).size(15).font(SEMIBOLD).color(ink()),
            text("Files are deleted permanently, not moved to the Trash or Recycle Bin. Close other apps first. Files that changed since the scan are checked again.").size(13).color(secondary()),
        ]
        .spacing(8);
        if high > 0 {
            body = body.push(
                container(text(format!("{high} high-risk item{} selected: apps, personal files or profiles. Back up anything important and pause cloud sync first.", if high == 1 { "" } else { "s" })).size(12).color(pick(0xB3261E, 0xFF8A80)))
                    .padding([8, 10])
                    .width(Length::Fill)
                    .style(|_| container::Style { background: Some(pick(0xFFEEED, 0x3A2220).into()), border: Border { radius: 8.0.into(), ..Default::default() }, ..Default::default() }),
            );
            body = body.push(text("Type PURGE to confirm.").size(12).color(secondary()));
            body = body.push(text_input("PURGE", &self.purge).on_input(Message::PurgeInput).on_submit(Message::ConfirmClean).padding([6, 8]).size(14));
        }
        let ok = high == 0 || self.purge == "PURGE";
        let (label, color) = if high > 0 { ("Delete Permanently", RED) } else { ("Clean", if self.mode == Mode::Full { RED } else { ACCENT }) };
        body = body.push(container(row![push_button("Cancel", None, Some(Message::CloseSheet)), push_button(label, Some(color), ok.then_some(Message::ConfirmClean))].spacing(10)).align_right(Length::Fill).padding(Padding::new(0.0).top(6)));
        sheet_card(body.into())
    }
}

fn report_sheet(r: &Report) -> Element<'_, Message> {
    let line = |k: &'static str, v: String| row![text(k).size(13).color(secondary()).width(Length::Fill), text(v).size(13).color(ink())];
    sheet_card(
        column![
            row![icon(icons::CHECK, 18.0, rgb(0x34C759)), text("Cleanup Finished").size(15).font(SEMIBOLD).color(ink())].spacing(8).align_y(Alignment::Center),
            line("Space freed", size_text(r.bytes)),
            line("Files deleted", r.removed.to_string()),
            line("Items completed", r.completed.to_string()),
            line("Skipped or failed", r.failed.to_string()),
            text("Locked files and files in use are left alone. Scan again to see what remains.").size(12).color(tertiary()),
            container(row![push_button("Show Log", None, Some(Message::OpenLog)), push_button("Done", Some(ACCENT), Some(Message::CloseSheet))].spacing(10)).align_right(Length::Fill),
        ]
        .spacing(8)
        .into(),
    )
}

// --- Building blocks ------------------------------------------------------------------------

fn storage_settings() -> &'static str {
    if cfg!(windows) { "ms-settings:storagesense" } else if cfg!(target_os = "macos") { "x-apple.systempreferences:com.apple.settings.Storage" } else { "/" }
}


fn icon<'a>(data: &'static [u8], size: f32, color: Color) -> Element<'a, Message> {
    svg(svg::Handle::from_memory(data)).width(size).height(size).style(move |_, _| svg::Style { color: Some(color) }).into()
}

fn section(label: &str) -> Element<'_, Message> {
    container(text(label).size(11).font(SEMIBOLD).color(tertiary())).padding(Padding::new(0.0).left(10).top(14).bottom(4)).into()
}

fn nav_item<'a>(label: &'a str, glyph: &'static [u8], tint: Color, selected: bool, msg: Option<Message>) -> Element<'a, Message> {
    let tile = container(icon(glyph, 13.0, WHITE)).width(22).height(22).center_x(22).center_y(22).style(move |_| container::Style {
        background: Some(tint.into()),
        border: Border { radius: 6.0.into(), ..Default::default() },
        ..Default::default()
    });
    button(row![tile, text(label).size(13)].spacing(9).align_y(Alignment::Center))
        .width(Length::Fill)
        .padding([5, 8])
        .on_press_maybe(msg)
        .style(move |_, status| {
            let bg = match status {
                _ if selected => Some(pick(0xDADADF, 0x3C3C40)),
                button::Status::Pressed => Some(overlay(0.08)),
                _ => None,
            };
            button::Style {
                background: bg.map(Into::into),
                text_color: if status == button::Status::Disabled && !selected { tertiary() } else { ink() },
                border: Border { radius: 6.0.into(), ..Default::default() },
                ..Default::default()
            }
        })
        .into()
}

/// macOS push button. `fill` = primary (coloured) style; None = white secondary.
fn push_button(label: &str, fill: Option<Color>, msg: Option<Message>) -> button::Button<'_, Message> {
    button(text(label).size(13).font(Font { weight: font::Weight::Medium, ..BASE_FONT }))
        .padding([6, 14])
        .on_press_maybe(msg)
        .style(move |_, status| {
            let (bg, fg, edge) = match fill {
                Some(c) => (c, WHITE, Color::TRANSPARENT),
                None => (pick(0xFFFFFF, 0x3A3A3C), ink(), pick(0xD2D2D7, 0x4A4A4E)),
            };
            let bg = match status {
                button::Status::Pressed => Color { r: bg.r * 0.88, g: bg.g * 0.88, b: bg.b * 0.88, a: 1.0 },
                button::Status::Disabled => alpha(bg, 0.45),
                _ => bg,
            };
            button::Style {
                background: Some(bg.into()),
                text_color: if status == button::Status::Disabled { alpha(fg, 0.6) } else { fg },
                border: Border { color: edge, width: if fill.is_some() { 0.0 } else { 1.0 }, radius: 7.0.into() },
                shadow: Shadow { color: alpha(Color::BLACK, 0.08), offset: Vector::new(0.0, 0.5), blur_radius: 1.5 },
                snap: true,
            }
        })
}

fn link(label: &str, msg: Option<Message>) -> Element<'_, Message> {
    button(text(label).size(13)).padding(0).on_press_maybe(msg).style(|_, status| button::Style {
        text_color: match status {
            button::Status::Pressed => alpha(ACCENT, 0.5),
            button::Status::Disabled => alpha(ACCENT, 0.35),
            _ => ACCENT,
        },
        ..Default::default()
    })
    .into()
}

fn card(content: Element<'_, Message>) -> container::Container<'_, Message> {
    container(content).width(Length::Fill).style(|_| container::Style {
        background: Some(surface().into()),
        border: Border { color: separator(), width: 1.0, radius: 10.0.into() },
        ..Default::default()
    })
}

/// An indeterminate progress bar: a segment that slides back and forth while work runs.
fn marquee<'a>(phase: u32) -> Element<'a, Message> {
    let t = (phase % 120) as u16;
    let pos = if t < 60 { t } else { 120 - t }; // 0..=60
    let segment = container(space()).width(Length::FillPortion(30)).height(Length::Fill).style(|_| container::Style {
        background: Some(ACCENT.into()),
        border: Border { radius: 3.0.into(), ..Default::default() },
        ..Default::default()
    });
    container(row![space().width(Length::FillPortion(pos + 1)), segment, space().width(Length::FillPortion(61 - pos))])
        .width(Length::Fill)
        .height(6)
        .style(|_| container::Style { background: Some(pick(0xE5E5EA, 0x3A3A3F).into()), border: Border { radius: 3.0.into(), ..Default::default() }, ..Default::default() })
        .into()
}

fn sheet_card(content: Element<'_, Message>) -> Element<'_, Message> {
    sheet_card_sized(content, 420.0)
}

/// A wider sheet, for lists of long paths and registry keys.
fn sheet_card_sized(content: Element<'_, Message>, width: f32) -> Element<'_, Message> {
    container(content).width(width).max_width(width).padding(22).style(|_| container::Style {
        background: Some(surface().into()),
        border: Border { color: overlay(0.08), width: 1.0, radius: 12.0.into() },
        shadow: Shadow { color: alpha(Color::BLACK, 0.25), offset: Vector::new(0.0, 12.0), blur_radius: 40.0 },
        ..Default::default()
    })
    .into()
}

fn stat(label: &str, value: String, color: Color, sub: Option<String>) -> Element<'_, Message> {
    let mut c = column![text(label).size(11).color(secondary()), text(value).size(24).font(SEMIBOLD).color(color)].spacing(2).width(Length::Fill);
    if let Some(s) = sub { c = c.push(text(s).size(11).color(tertiary())); }
    c.into()
}

fn vrule<'a>() -> Element<'a, Message> {
    container(space()).width(1).height(44).style(|_| container::Style { background: Some(separator().into()), ..Default::default() }).into()
}

fn hrule<'a>() -> Element<'a, Message> {
    container(space()).height(1).width(Length::Fill).style(|_| container::Style { background: Some(separator().into()), ..Default::default() }).into()
}

fn item_row(it: &Item, i: usize, enabled: bool) -> Element<'_, Message> {
    let mut cb = checkbox(it.selected).size(16).style(|_, status| {
        let (on, disabled) = match status {
            checkbox::Status::Active { is_checked } | checkbox::Status::Hovered { is_checked } => (is_checked, false),
            checkbox::Status::Disabled { is_checked } => (is_checked, true),
        };
        let a = if disabled { 0.45 } else { 1.0 };
        checkbox::Style {
            background: alpha(if on { ACCENT } else { surface() }, a).into(),
            icon_color: WHITE,
            border: Border { color: alpha(if on { ACCENT } else { pick(0xC7C7CC, 0x5A5A5E) }, a), width: 1.0, radius: 4.0.into() },
            text_color: None,
        }
    });
    if enabled { cb = cb.on_toggle(move |v| Message::Set(i, v)); }

    let mut name = row![text(&it.target.name).size(13).color(ink())].spacing(8).align_y(Alignment::Center);
    if it.target.risk != Risk::Normal {
        let high = it.target.risk == Risk::High;
        name = name.push(
            container(text(if high { "High risk" } else { "Review" }).size(10.5).font(SEMIBOLD).color(if high { pick(0xD70015, 0xFF6961) } else { pick(0xB25000, 0xFFB454) }))
                .padding([1, 6])
                .style(move |_| container::Style {
                    background: Some(if high { pick(0xFFE5E3, 0x472624) } else { pick(0xFFF1DC, 0x403019) }.into()),
                    border: Border { radius: 4.0.into(), ..Default::default() },
                    ..Default::default()
                }),
        );
    }
    let size: Element<Message> = if it.target.kind == engine::Kind::Files {
        column![text(size_text(it.bytes)).size(13).color(secondary()), text(format!("{} file{}", it.count, if it.count == 1 { "" } else { "s" })).size(11).color(tertiary())]
            .align_x(Alignment::End)
            .into()
    } else {
        text("—").size(13).color(secondary()).into()
    };
    let line = row![
        container(cb).width(20),
        column![name, text(&it.target.path).size(11).color(tertiary()).wrapping(text::Wrapping::None)].spacing(2).width(Length::Fill).clip(true),
        size,
    ]
    .spacing(12)
    .padding([9, 14])
    .align_y(Alignment::Center);
    // Clicking anywhere on the row toggles it, like a macOS list.
    let area = mouse_area(line);
    if enabled { area.on_press(Message::Toggle(i)).into() } else { area.into() }
}

/// Invisible edge and corner grips: a borderless window has no native resize border.
fn resize_handles<'a>() -> Element<'a, Message> {
    use iced::mouse::Interaction as I;
    use window::Direction as D;
    const EDGE: f32 = 5.0;
    let grip = |dir: D, cursor: I, w: Length, h: Length| -> Element<'a, Message> {
        mouse_area(space().width(w).height(h)).on_press(Message::Resize(dir)).interaction(cursor).into()
    };
    let fixed = Length::Fixed(EDGE);
    column![
        row![grip(D::NorthWest, I::ResizingDiagonallyDown, fixed, fixed), grip(D::North, I::ResizingVertically, Length::Fill, fixed), grip(D::NorthEast, I::ResizingDiagonallyUp, fixed, fixed)],
        row![grip(D::West, I::ResizingHorizontally, fixed, Length::Fill), space().width(Length::Fill), grip(D::East, I::ResizingHorizontally, fixed, Length::Fill)].height(Length::Fill),
        row![grip(D::SouthWest, I::ResizingDiagonallyUp, fixed, fixed), grip(D::South, I::ResizingVertically, Length::Fill, fixed), grip(D::SouthEast, I::ResizingDiagonallyDown, fixed, fixed)],
    ]
    .into()
}

fn caption_button<'a>(glyph: &'static [u8], message: Message, is_close: bool) -> Element<'a, Message> {
    // The glyph fills the whole button, so it is centred in the hover box and its own hover
    // state matches the button's (white on the red close background).
    let glyph = svg(svg::Handle::from_memory(glyph)).width(46).height(40).style(move |_, status| svg::Style {
        color: Some(if is_close && status == svg::Status::Hovered { Color::WHITE } else { ink() }),
    });
    button(glyph)
        .width(46).height(40).padding(0).on_press(message)
        .style(move |_, status| {
            let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
            button::Style {
                background: Some(if is_close && hovered { rgb(0xC42B1C) } else if hovered { overlay(0.10) } else { Color::TRANSPARENT }.into()),
                border: Border { radius: 0.0.into(), ..Default::default() },
                ..Default::default()
            }
        })
        .into()
}

fn traffic_lights<'a>() -> Element<'a, Message> {
    let light = |fill: u32, glyph: Option<&'static [u8]>, msg: Message| {
        let inner: Element<Message> = match glyph {
            Some(g) => center(icon(g, 8.0, alpha(Color::BLACK, 0.55))).into(),
            None => space().into(),
        };
        button(inner).width(12).height(12).padding(0).on_press(msg).style(move |_, status| button::Style {
            background: Some(if status == button::Status::Pressed { Color { a: 1.0, ..alpha(rgb(fill), 0.75) } } else { rgb(fill) }.into()),
            border: Border { color: alpha(Color::BLACK, 0.12), width: 0.5, radius: 6.0.into() },
            ..Default::default()
        })
    };
    let lights = |glyphs: bool| -> Element<'a, Message> {
        row![
            light(0xFF5F57, glyphs.then_some(icons::X), Message::Close),
            light(0xFEBC2E, glyphs.then_some(icons::MINUS), Message::Minimize),
            light(0x28C840, glyphs.then_some(icons::PLUS), Message::ToggleMaximize),
        ]
        .spacing(8)
        .into()
    };
    // Glyphs appear when the group is hovered, as on macOS.
    hover(lights(false), lights(true))
}
