//! The newer pages: duplicates, startup items, optimization, maintenance and the live monitor.

use crate::{alpha, card, hrule, icon, icons, link, push_button, rgb, size_text, App, Message, Page, ACCENT, RED, SEMIBOLD, ink, overlay, pick, secondary, tertiary};
use crate::{dupes, engine, maintain, monitor, startup, storage, tweaks};
use iced::widget::{button, checkbox, column, container, mouse_area, progress_bar, row, scrollable, space, text, text_input, toggler};
use iced::{Alignment, Border, Color, Element, Length, Padding, Task};
use std::time::Duration;

fn work<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static, m: fn(T) -> Message) -> Task<Message> { Task::perform(crate::blocking(f), m) }

/// Cleanup logs and backups, newest first: (label, path, size).
fn history() -> Vec<(String, std::path::PathBuf, u64)> {
    let mut v: Vec<(String, std::path::PathBuf, u64, std::time::SystemTime)> = Vec::new();
    for (kind, dir) in [("Log", engine::log_root()), ("Backup", crate::uninstall::backups_root())] {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let Ok(m) = e.metadata() else { continue };
            let size = if m.is_dir() { std::fs::read_dir(e.path()).map(|r| r.flatten().filter_map(|x| x.metadata().ok()).map(|x| x.len()).sum()).unwrap_or(0) } else { m.len() };
            v.push((format!("{kind} · {}", e.file_name().to_string_lossy()), e.path(), size, m.modified().unwrap_or(std::time::UNIX_EPOCH)));
        }
    }
    v.sort_by_key(|x| std::cmp::Reverse(x.3));
    v.into_iter().map(|(a, b, c, _)| (a, b, c)).collect()
}

impl App {
    /// Handles the messages of the newer pages. Returns the message back if it isn't one of theirs.
    pub fn update_pages(&mut self, message: Message) -> Result<Task<Message>, Message> {
        let idle = self.busy.is_none();
        match message {
            Message::Go(p) if idle => {
                self.page = p;
                return Ok(match p {
                    Page::Startup => work(startup::list, Message::SLoaded),
                    Page::History => work(history, Message::HLoaded),
                    Page::Disk if self.k_entries.is_empty() => { let (admin, d) = (self.admin, self.k_path.clone()); self.k_msg = "Measuring folders…".into(); self.busy = Some(crate::Busy::Scanning); work(move || (d.clone(), storage::analyze(&engine::Ctx::new(admin), &d)), |(d, e)| Message::KLoaded(d, e)) }
                    Page::Maintain if self.m_items.is_empty() => { self.m_loading = true; self.m_msg = "Looking at this PC…".into(); work(maintain::detect, |(p, i)| Message::MLoaded(p, i)) }
                    Page::Monitor => { let mut m = monitor::Monitor::new(); self.snap = m.sample(); self.mon = Some(m); Task::none() }
                    _ => Task::none(),
                });
            }
            Message::Tick => {
                if let Some(m) = self.mon.as_mut() { self.snap = m.sample(); }
            }
            // ---- duplicates ----
            Message::DScan if idle => {
                self.busy = Some(crate::Busy::Scanning);
                self.d_msg = "Looking for identical files in your Documents, Downloads, Pictures, Videos, Music and Desktop…".into();
                let admin = self.admin;
                return Ok(work(move || dupes::find(&engine::Ctx::new(admin), &dupes::default_roots()), Message::DFound));
            }
            Message::DFound(g) => {
                self.busy = None;
                self.d_scanned = true;
                let wasted: u64 = g.iter().map(|x| x.size * (x.files.len() as u64 - 1)).sum();
                self.d_msg = format!("{} sets of duplicates, {} reclaimable. Choose files manually, or let Still pick.", g.len(), size_text(wasted));
                self.d_groups = g;
            }
            Message::DMark(g, i) => { if let Some(m) = self.d_groups.get_mut(g).and_then(|x| x.mark.get_mut(i)) { *m = !*m } }
            Message::DAll => dupes::select_all(&mut self.d_groups),
            Message::DNone => dupes::select_none(&mut self.d_groups),
            Message::DSmart if idle && !self.d_groups.is_empty() => {
                self.busy = Some(crate::Busy::Scanning);
                self.d_msg = "Smart recommendation is choosing which copy of each file to keep…".into();
                let mut g = self.d_groups.clone();
                return Ok(work(move || { let ai = dupes::smart_select(&mut g); (g, ai) }, |(g, ai)| Message::DSmartDone(g, ai)));
            }
            Message::DSmartDone(g, ai) => {
                self.busy = None;
                self.d_groups = g;
                self.d_msg = if ai { "Smart recommendation done (local AI). Review the marks, then delete.".into() } else { "Smart recommendation done (built-in rules; set up the local AI model in Settings for better picks).".into() };
            }
            Message::DAsk if idle => self.sheet = Some(crate::Sheet::ConfirmDupes),
            Message::DDelete if idle => {
                self.sheet = None;
                self.busy = Some(crate::Busy::Cleaning);
                self.d_msg = "Removing duplicates…".into();
                let (g, backup, admin) = (self.d_groups.clone(), self.settings.backup, self.admin);
                return Ok(work(move || dupes::delete(&engine::Ctx::new(admin), &g, backup), Message::DDone));
            }
            Message::DDone(r) => {
                self.busy = None;
                self.d_msg = r.unwrap_or_else(|e| e);
                self.d_groups.clear();
                self.d_scanned = false;
                return Ok(work(crate::uninstall::list_backups, Message::UBackups));
            }
            Message::HLoaded(l) => self.h_logs = l,
            Message::HOpen(p) => { crate::sys::open(p); }
            // ---- large files ----
            Message::LScan if idle => {
                self.busy = Some(crate::Busy::Scanning);
                self.l_msg = "Looking for files over 100 MB in your folders…".into();
                let admin = self.admin;
                return Ok(work(move || storage::find_large(&engine::Ctx::new(admin)), Message::LFound));
            }
            Message::LFound(f) => {
                self.busy = None; self.l_scanned = true;
                self.l_msg = format!("{} large files, {} in total.", f.len(), size_text(f.iter().map(|x| x.bytes).sum()));
                self.l_files = f;
            }
            Message::LToggle(i) => { if let Some(f) = self.l_files.get_mut(i) { f.selected = !f.selected } }
            Message::LSuggest if idle && !self.l_files.is_empty() => {
                self.busy = Some(crate::Busy::Scanning);
                self.l_msg = "Smart recommendation is looking for files that are safe to remove…".into();
                let mut f = self.l_files.clone();
                return Ok(work(move || { let ai = storage::smart_select(&mut f); (f, ai) }, |(f, ai)| Message::LSuggested(f, ai)));
            }
            Message::LSuggested(f, ai) => {
                self.busy = None; self.l_files = f;
                let n = self.l_files.iter().filter(|x| x.selected).count();
                self.l_msg = format!("Marked {n} file{} that look safe to remove{}. Review before deleting.", if n == 1 { "" } else { "s" }, if ai { " (local AI plus rules)" } else { " (built-in rules)" });
            }
            Message::LAsk if idle => self.sheet = Some(crate::Sheet::ConfirmLarge),
            Message::LDelete if idle => {
                self.sheet = None;
                self.busy = Some(crate::Busy::Cleaning);
                self.l_msg = "Deleting…".into();
                let (f, admin) = (self.l_files.clone(), self.admin);
                return Ok(work(move || storage::delete(&engine::Ctx::new(admin), &f), Message::LDone));
            }
            Message::LDone(r) => { self.busy = None; self.l_msg = r.unwrap_or_else(|e| e); self.l_files.retain(|f| !f.selected || f.path.exists()); }
            Message::LShow(i) => { if let Some(p) = self.l_files.get(i).and_then(|f| f.path.parent()) { crate::sys::open(p); } }
            // ---- disk space ----
            Message::KLoad(d) if idle => {
                self.busy = Some(crate::Busy::Scanning);
                self.k_msg = "Measuring folders…".into();
                let admin = self.admin;
                return Ok(work(move || (d.clone(), storage::analyze(&engine::Ctx::new(admin), &d)), |(d, e)| Message::KLoaded(d, e)));
            }
            Message::KLoaded(d, e) => {
                self.busy = None; self.k_path = d;
                self.k_msg = format!("{} in {} items.", size_text(e.iter().map(|x| x.bytes).sum()), e.len());
                self.k_entries = e;
            }
            Message::KUp if idle => {
                let home = storage::home();
                if self.k_path != home { if let Some(parent) = self.k_path.parent().map(|p| p.to_path_buf()) { return Ok(Task::done(Message::KLoad(parent))); } }
            }
            Message::KShow(p) => { crate::sys::open(p); }
            // ---- startup ----
            Message::SLoaded(l) => { self.s_list = l; self.s_msg = format!("{} startup items.", self.s_list.len()); }
            Message::SToggle(i, on) => {
                if let Some(e) = self.s_list.get(i) {
                    match startup::set_enabled(e, on) { Ok(()) => self.s_list[i].enabled = on, Err(m) => self.s_msg = m }
                }
            }
            Message::SSmart if idle => {
                self.busy = Some(crate::Busy::Scanning);
                self.s_msg = "Smart recommendation is choosing what to turn off…".into();
                let l = self.s_list.clone();
                return Ok(work(move || startup::recommend_off(&l), Message::SSmartDone));
            }
            Message::SSmartDone(names) => {
                self.busy = None;
                let mut n = 0;
                for i in 0..self.s_list.len() {
                    if names.contains(&self.s_list[i].name) && self.s_list[i].enabled && startup::set_enabled(&self.s_list[i], false).is_ok() { self.s_list[i].enabled = false; n += 1 }
                }
                self.s_msg = format!("Turned off {n} startup item{}. Turn any back on with its switch.", if n == 1 { "" } else { "s" });
            }
            // ---- optimization ----
            Message::OTab(t) => self.o_tab = t,
            Message::OToggle(id, on) => {
                if let Some(t) = tweaks::TWEAKS.iter().find(|t| t.id == id) {
                    self.o_msg = if on { tweaks::apply(&[t]).unwrap_or_else(|e| e) } else { match tweaks::undo(t) { Ok(()) => "Setting restored.".into(), Err(e) => e } };
                }
            }
            Message::OSmart if idle => {
                self.busy = Some(crate::Busy::Scanning);
                self.o_msg = "Smart recommendation is choosing settings…".into();
                let tab = self.o_tab;
                return Ok(work(move || { let ids = tweaks::recommend(tab, &tweaks::is_applied); let list: Vec<&tweaks::Tweak> = tweaks::TWEAKS.iter().filter(|t| ids.contains(&t.id)).collect(); tweaks::apply(&list) }, Message::ODone));
            }
            Message::ORestore => { self.o_msg = tweaks::restore_previous().unwrap_or_else(|e| e); }
            Message::ODone(r) => { self.busy = None; self.o_msg = r.unwrap_or_else(|e| e); }
            // ---- maintenance ----
            Message::MTab(t) => self.m_tab = t,
            Message::MLoaded(p, items) => {
                self.m_loading = false;
                self.m_msg = format!("{} items. Suggested ones are what matter most for this PC.", items.len());
                let (pp, ii) = (p.clone(), items.clone());
                self.m_profile = p;
                self.m_items = items;
                return Ok(work(move || maintain::suggest(&pp, &ii), Message::MSuggested));
            }
            Message::MSuggested(ids) => self.m_suggested = ids,
            Message::MRun(i) if idle => {
                if let Some(item) = self.m_items.get(i).cloned() {
                    if item.admin && !self.admin { self.m_msg = format!("{} needs Administrator access. Use Open as Administrator in the sidebar.", item.title); return Ok(Task::none()) }
                    self.busy = Some(crate::Busy::Cleaning);
                    self.m_msg = format!("Running {}…", item.title);
                    return Ok(work(move || maintain::run(&item), Message::MDone));
                }
            }
            Message::MDone(r) => { self.busy = None; self.m_msg = r.unwrap_or_else(|e| e); }
            // ---- settings ----
            Message::SetWidget(on) => match crate::widget::set(on) { Ok(()) => { self.settings.widget = on; self.settings.save(); } Err(e) => self.set_msg = e },
            Message::SetDark(on) => { crate::set_dark(on); self.settings.dark = on; self.settings.save(); }
            Message::SetLogin(on) => match crate::sys::set_launch_at_login(on) { Ok(()) => self.login = on, Err(e) => self.set_msg = e },
            Message::SetExplain(on) => { self.settings.ai_explain = on; self.settings.save(); }
            Message::ExclInput(s) => self.excl_input = s,
            Message::ExclAdd => {
                let rule = self.excl_input.trim().trim_matches('"').to_string();
                if !rule.is_empty() && !self.settings.exclusions.contains(&rule) {
                    self.settings.exclusions.push(rule);
                    self.settings.save();
                    engine::set_exclusions(self.settings.exclusions.clone());
                }
                self.excl_input.clear();
            }
            Message::ExclRemove(i) => {
                if i < self.settings.exclusions.len() { self.settings.exclusions.remove(i); self.settings.save(); engine::set_exclusions(self.settings.exclusions.clone()); }
            }
            Message::OpenBackups => { let d = crate::uninstall::backups_root(); let _ = std::fs::create_dir_all(&d); crate::sys::open(d); }
            Message::OpenRepo => { crate::sys::open("https://github.com/syrrnight/Still"); }
            Message::Explain(t, d) => {
                self.busy = Some(crate::Busy::Scanning);
                return Ok(work(move || crate::ai::explain(&t, &d).unwrap_or_else(|| "Set up the local AI model in Settings to get explanations.".into()), Message::ExplainDone));
            }
            Message::ExplainDone(text) => { self.busy = None; if self.page == Page::Maintain { self.m_msg = text } else { self.s_msg = text } }
            // ---- local AI ----
            Message::AiSetup if idle => {
                self.busy = Some(crate::Busy::Updating);
                self.ai_msg = "Installing Ollama if needed and downloading the model (about 400 MB). This can take a few minutes…".into();
                return Ok(work(crate::ai::setup, Message::AiDone));
            }
            Message::AiDone(r) => { self.busy = None; self.ai_ready = r.is_ok(); self.ai_msg = match r { Ok(()) => "Local AI is ready.".into(), Err(e) => e }; }
            Message::AiChecked(b) => self.ai_ready = b,
            other => return Err(other),
        }
        Ok(Task::none())
    }

    pub fn tick_subscription(&self) -> iced::Subscription<Message> {
        if self.page == Page::Monitor { iced::time::every(Duration::from_secs(1)).map(|_| Message::Tick) } else { iced::Subscription::none() }
    }

    // ---------- views ----------

    fn shell<'a>(&'a self, title: impl Into<String>, actions: Element<'a, Message>, body: Element<'a, Message>, status: &'a str) -> Element<'a, Message> {
        let toolbar = mouse_area(
            container(row![text(title.into()).size(15).font(SEMIBOLD).color(ink()).width(Length::Fill), actions].align_y(Alignment::Center).spacing(8))
                .height(52).width(Length::Fill).padding(Padding::new(0.0).left(28).right(28)).align_y(Alignment::Center),
        ).on_press(Message::Drag);
        column![
            toolbar,
            container(body).height(Length::Fill).padding(Padding::new(0.0).left(28).right(28).bottom(8)),
            column![hrule(), container(text(status).size(12).color(secondary())).padding([12, 28]).width(Length::Fill).style(|_| container::Style { background: Some(pick(0xFAFAFB, 0x252527).into()), ..Default::default() })],
        ].into()
    }

    fn pill<'a>(label: &str, color: Color) -> Element<'a, Message> {
        container(text(label.to_string()).size(10).color(color)).padding([1, 6]).style(move |_| container::Style { background: Some(alpha(color, 0.12).into()), border: Border { radius: 8.0.into(), ..Default::default() }, ..Default::default() }).into()
    }

    fn tabs<'a>(labels: Vec<(String, bool, Message)>) -> Element<'a, Message> {
        let mut r = row![].spacing(6);
        for (label, on, msg) in labels {
            r = r.push(button(text(label).size(12).color(if on { Color::WHITE } else { ink() })).padding([4, 12]).on_press(msg).style(move |_, st| button::Style {
                background: Some(if on { ACCENT } else if matches!(st, button::Status::Hovered) { overlay(0.08) } else { overlay(0.04) }.into()),
                text_color: ink(), border: Border { radius: 12.0.into(), ..Default::default() }, ..Default::default() }));
        }
        r.into()
    }

    fn plain_card<'a>(rows: Vec<Element<'a, Message>>) -> Element<'a, Message> {
        let mut c = column![];
        let n = rows.len();
        for (i, r) in rows.into_iter().enumerate() {
            c = c.push(container(r).padding([9, 16]).width(Length::Fill));
            if i + 1 < n { c = c.push(container(hrule()).padding(Padding::new(0.0).left(16))); }
        }
        card(c.into()).padding(0).into()
    }

    fn list_card<'a>(rows: Vec<Element<'a, Message>>) -> Element<'a, Message> {
        scrollable(container(Self::plain_card(rows)).padding(Padding::new(0.0).right(10))).height(Length::Fill).into()
    }

    fn item_row<'a>(title: String, desc: String, tags: Vec<Element<'a, Message>>, trailing: Element<'a, Message>) -> Element<'a, Message> {
        let mut head = row![text(title).size(13).color(ink())].spacing(6).align_y(Alignment::Center);
        for t in tags { head = head.push(t) }
        row![column![head, text(desc).size(11).color(secondary())].spacing(2).width(Length::Fill), trailing].spacing(12).align_y(Alignment::Center).into()
    }

    pub fn dupes_view(&self) -> Element<'_, Message> {
        let idle = self.busy.is_none();
        let marked = self.d_groups.iter().flat_map(|g| g.mark.iter()).filter(|m| **m).count();
        let actions = row![
            push_button("Scan", None, idle.then_some(Message::DScan)).padding([5, 14]),
            push_button("Deselect All", None, (idle && marked > 0).then_some(Message::DNone)).padding([5, 14]),
            push_button("Select All Duplicates", None, (idle && !self.d_groups.is_empty()).then_some(Message::DAll)).padding([5, 14]),
            push_button("Smart Recommendation", Some(rgb(0x5856D6)), (idle && !self.d_groups.is_empty()).then_some(Message::DSmart)).padding([5, 14]),
            push_button("Delete Selected", Some(RED), (idle && marked > 0).then_some(Message::DAsk)).padding([5, 14]),
        ].spacing(8);
        let mut rows: Vec<Element<Message>> = Vec::new();
        for (gi, g) in self.d_groups.iter().enumerate().take(300) {
            rows.push(text(format!("{} identical copies · {} each", g.files.len(), size_text(g.size))).size(12).font(SEMIBOLD).color(ink()).into());
            for (fi, f) in g.files.iter().enumerate() {
                rows.push(row![checkbox(g.mark[fi]).size(16).on_toggle(move |_| Message::DMark(gi, fi)), text(f.to_string_lossy().into_owned()).size(12).color(secondary()).width(Length::Fill)].spacing(8).align_y(Alignment::Center).into());
            }
        }
        let body: Element<Message> = if rows.is_empty() {
            container(text(if self.d_scanned { "No duplicates found." } else { "Scan to find identical files. Nothing is deleted until you choose." }).size(13).color(tertiary())).center(Length::Fill).into()
        } else { Self::list_card(rows) };
        let acts: Element<Message> = actions.into();
        let status = if self.d_msg.is_empty() { "Manual: tick files yourself. Select All keeps one copy per set. Smart Recommendation lets the local AI choose." } else { self.d_msg.as_str() };
        self.shell("Duplicate Finder", acts, body, status)
    }

    pub fn history_view(&self) -> Element<'_, Message> {
        let rows: Vec<Element<Message>> = self.h_logs.iter().map(|(label, path, size)| {
            Self::item_row(label.clone(), path.to_string_lossy().into_owned(), vec![], row![text(size_text(*size)).size(12).color(secondary()), link("Open", Some(Message::HOpen(path.clone())))].spacing(12).align_y(Alignment::Center).into())
        }).collect();
        let body: Element<Message> = if rows.is_empty() { container(text("Nothing has been cleaned yet.").size(13).color(tertiary())).center(Length::Fill).into() } else { Self::list_card(rows) };
        self.shell("Operation History", space().into(), body, "Every cleanup writes a log, and every deletion with backups on keeps a copy.")
    }

    pub fn large_view(&self) -> Element<'_, Message> {
        let idle = self.busy.is_none();
        let marked = self.l_files.iter().filter(|f| f.selected).count();
        let acts = row![
            push_button("Scan", None, idle.then_some(Message::LScan)).padding([5, 14]),
            push_button("Smart Recommendation", Some(rgb(0x5856D6)), (idle && !self.l_files.is_empty()).then_some(Message::LSuggest)).padding([5, 14]),
            push_button("Delete Selected", Some(RED), (idle && marked > 0).then_some(Message::LAsk)).padding([5, 14]),
        ].spacing(8);
        let rows: Vec<Element<Message>> = self.l_files.iter().enumerate().map(|(i, f)| {
            row![
                checkbox(f.selected).size(16).on_toggle(move |_| Message::LToggle(i)),
                column![text(f.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()).size(13).color(ink()), text(f.path.to_string_lossy().into_owned()).size(11).color(secondary())].spacing(1).width(Length::Fill),
                text(format!("{} d", f.days_old)).size(11).color(tertiary()),
                text(size_text(f.bytes)).size(12).color(ink()),
                link("Show", Some(Message::LShow(i))),
            ].spacing(10).align_y(Alignment::Center).into()
        }).collect();
        let body: Element<Message> = if rows.is_empty() { container(text(if self.l_scanned { "No files over 100 MB." } else { "Scan to find the biggest files in your folders." }).size(13).color(tertiary())).center(Length::Fill).into() } else { Self::list_card(rows) };
        let status = if self.l_msg.is_empty() { "Files are deleted permanently. Nothing is removed until you confirm." } else { self.l_msg.as_str() };
        self.shell("Large Files", acts.into(), body, status)
    }

    pub fn confirm_dupes_sheet(&self) -> Element<'_, Message> {
        let marked: Vec<u64> = self.d_groups.iter().flat_map(|g| g.mark.iter().map(move |m| if *m { g.size } else { 0 })).filter(|s| *s > 0).collect();
        let n = marked.len();
        crate::sheet_card(column![
            text(format!("Delete {n} duplicate file{} ({})?", if n == 1 { "" } else { "s" }, size_text(marked.iter().sum()))).size(15).font(SEMIBOLD).color(ink()),
            text(if self.settings.backup { "One copy of each file is always kept. The deleted copies are backed up first, so you can restore them from Backups." } else { "One copy of each file is always kept, but backups are off: deleted copies are gone for good." }).size(13).color(secondary()),
            container(row![push_button("Cancel", None, Some(Message::CloseSheet)), push_button("Delete", Some(RED), Some(Message::DDelete))].spacing(10)).align_right(Length::Fill),
        ].spacing(8).into())
    }

    pub fn confirm_large_sheet(&self) -> Element<'_, Message> {
        let n = self.l_files.iter().filter(|f| f.selected).count();
        let size: u64 = self.l_files.iter().filter(|f| f.selected).map(|f| f.bytes).sum();
        crate::sheet_card(column![
            text(format!("Delete {n} file{} ({})?", if n == 1 { "" } else { "s" }, size_text(size))).size(15).font(SEMIBOLD).color(ink()),
            text("These files are deleted permanently, not moved to the Recycle Bin. Large files are not backed up.").size(13).color(secondary()),
            container(row![push_button("Cancel", None, Some(Message::CloseSheet)), push_button("Delete Permanently", Some(RED), Some(Message::LDelete))].spacing(10)).align_right(Length::Fill),
        ].spacing(8).into())
    }

    pub fn disk_view(&self) -> Element<'_, Message> {
        let idle = self.busy.is_none();
        let home = storage::home();
        let acts = push_button("Up", None, (idle && self.k_path != home).then_some(Message::KUp)).padding([5, 14]);
        let max = self.k_entries.first().map(|e| e.bytes).unwrap_or(1).max(1) as f32;
        let rows: Vec<Element<Message>> = self.k_entries.iter().map(|e| {
            let name = if e.is_dir { format!("{}  ›", e.name) } else { e.name.clone() };
            let open: Element<Message> = if e.is_dir { link("Open", idle.then(|| Message::KLoad(e.path.clone()))) } else { link("Show", Some(Message::KShow(e.path.parent().map(|p| p.to_path_buf()).unwrap_or_default()))) };
            row![
                column![text(name).size(13).color(ink()), progress_bar(0.0..=1.0, e.bytes as f32 / max).girth(4).style(|_| progress_bar::Style { background: pick(0xE5E5EA, 0x3A3A3F).into(), bar: ACCENT.into(), border: Border { radius: 2.0.into(), ..Default::default() } })].spacing(4).width(Length::Fill),
                text(size_text(e.bytes)).size(12).color(ink()),
                open,
            ].spacing(12).align_y(Alignment::Center).into()
        }).collect();
        let body: Element<Message> = if rows.is_empty() { container(text("Nothing here.").size(13).color(tertiary())).center(Length::Fill).into() } else { Self::list_card(rows) };
        let title = format!("Disk Space  ·  {}", self.k_path.display());
        self.shell(title, acts.into(), body, if self.k_msg.is_empty() { "Pick a folder to see what is using the space." } else { self.k_msg.as_str() })
    }

    pub fn startup_view(&self) -> Element<'_, Message> {
        let idle = self.busy.is_none();
        let acts = push_button("Smart Recommendation", Some(rgb(0x5856D6)), (idle && !self.s_list.is_empty()).then_some(Message::SSmart)).padding([5, 14]);
        let rows: Vec<Element<Message>> = self.s_list.iter().enumerate().map(|(i, e)| {
            let mut tags = vec![Self::pill(e.kind, secondary())];
            if e.optional && e.enabled { tags.push(Self::pill("Usually safe to turn off", rgb(0xFF9500))); }
            let sw: Element<Message> = toggler(e.enabled).on_toggle(move |on| Message::SToggle(i, on)).into();
            Self::item_row(e.name.clone(), e.command.chars().take(110).collect(), tags, self.with_explain(sw, &e.name, &format!("{} startup item: {}", e.kind, e.command)))
        }).collect();
        let body = if rows.is_empty() { container(text("No startup items found.").size(13).color(tertiary())).center(Length::Fill).into() } else { Self::list_card(rows) };
        let status = if self.s_msg.is_empty() { "Switches only stop an app from starting with Windows. Nothing is uninstalled." } else { self.s_msg.as_str() };
        self.shell("Startup Items", acts.into(), body, status)
    }

    pub fn optimize_view(&self) -> Element<'_, Message> {
        let idle = self.busy.is_none();
        let acts = row![
            push_button("Restore Previous Settings", None, idle.then_some(Message::ORestore)).padding([5, 14]),
            push_button("Smart Recommendation", Some(rgb(0x5856D6)), idle.then_some(Message::OSmart)).padding([5, 14]),
        ].spacing(8);
        let tabs = Self::tabs(tweaks::Tab::ALL.iter().map(|t| (t.title().to_string(), *t == self.o_tab, Message::OTab(*t))).collect());
        let rows: Vec<Element<Message>> = tweaks::TWEAKS.iter().filter(|t| t.tab == self.o_tab).map(|t| {
            let id = t.id;
            let tags = if t.suggested { vec![Self::pill("Recommended", rgb(0x34C759))] } else { vec![] };
            Self::item_row(t.title.to_string(), t.desc.to_string(), tags, toggler(tweaks::is_applied(t)).on_toggle(move |on| Message::OToggle(id, on)).into())
        }).collect();
        let status = if self.o_msg.is_empty() { "Each switch is reversible, and Restore Previous Settings returns everything to how it was." } else { self.o_msg.as_str() };
        self.shell("System Optimization", acts.into(), column![tabs, space().height(10), Self::list_card(rows)].into(), status)
    }

    pub fn maintain_view(&self) -> Element<'_, Message> {
        let idle = self.busy.is_none();
        let tabs = Self::tabs(maintain::Tab::ALL.iter().map(|t| (t.title().to_string(), *t == self.m_tab, Message::MTab(*t))).collect());
        let mut rows: Vec<Element<Message>> = Vec::new();
        for (i, it) in self.m_items.iter().enumerate() {
            let show = if self.m_tab == maintain::Tab::Suggested { self.m_suggested.contains(&it.id) } else { it.tab == self.m_tab };
            if !show { continue }
            let mut tags = vec![];
            if it.attention { tags.push(Self::pill(if it.tab == maintain::Tab::Install { "Recommended for this PC" } else { "Needs attention" }, rgb(0xFF9500))); }
            else if it.done { tags.push(Self::pill(if it.tab == maintain::Tab::Install { "Installed" } else { "OK" }, rgb(0x34C759))); }
            let label = match it.run { maintain::Run::Install(_) => "Install", maintain::Run::Open(_) => "Open", maintain::Run::Script(_) if it.tab == maintain::Tab::Safety => "Fix", _ => "Run" };
            let can = idle && !(it.done && it.tab != maintain::Tab::Repair && it.tab != maintain::Tab::Search && it.tab != maintain::Tab::Network);
            let act: Element<Message> = push_button(label, Some(ACCENT), can.then_some(Message::MRun(i))).padding([4, 14]).into();
            let trailing = self.with_explain(act, &it.title, &it.desc);
            rows.push(Self::item_row(it.title.clone(), it.desc.clone(), tags, trailing));
        }
        let profile: Element<Message> = if self.m_profile.os.is_empty() { text("").into() } else {
            container(text(self.m_profile.summary()).size(12).color(secondary())).padding(Padding::new(0.0).bottom(8)).into()
        };
        let body: Element<Message> = if self.m_loading { container(text("Looking at this PC…").size(13).color(tertiary())).center(Length::Fill).into() }
            else if rows.is_empty() { container(text("Nothing here right now.").size(13).color(tertiary())).center(Length::Fill).into() }
            else { Self::list_card(rows) };
        self.shell("System Maintenance", space().into(), column![profile, tabs, space().height(10), body].into(), &self.m_msg)
    }

    pub fn monitor_view(&self) -> Element<'_, Message> {
        let s = &self.snap;
        let bar = |v: f32| -> Element<Message> {
            let hot = v > 85.0;
            progress_bar(0.0..=100.0, v).girth(6).style(move |_| progress_bar::Style { background: pick(0xE5E5EA, 0x3A3A3F).into(), bar: if hot { RED } else { ACCENT }.into(), border: Border { radius: 3.0.into(), ..Default::default() } }).into()
        };
        let block = |title: String, big: String, sub: String, v: f32| -> Element<Message> {
            card(column![
                row![text(title).size(12).color(secondary()).width(Length::Fill), text(sub).size(11).color(tertiary())],
                text(big).size(24).font(SEMIBOLD).color(ink()),
                bar(v),
            ].spacing(6).into()).padding([12, 16]).width(Length::Fill).into()
        };
        let mem_pct = if s.mem_total > 0 { s.mem_used as f32 / s.mem_total as f32 * 100.0 } else { 0.0 };
        let mut top = row![
            block("Processor".into(), format!("{:.0}%", s.cpu), s.cpu_name.split_whitespace().take_while(|w| !w.contains("-Core") && *w != "Processor").collect::<Vec<_>>().join(" ").chars().take(26).collect(), s.cpu),
            block("Memory".into(), format!("{:.0}%", mem_pct), format!("{} of {}", size_text(s.mem_used), size_text(s.mem_total)), mem_pct),
        ].spacing(12);
        if let Some(g) = &s.gpu {
            let mp = if g.mem_total > 0 { g.mem_used as f32 / g.mem_total as f32 * 100.0 } else { 0.0 };
            top = top.push(block("Graphics".into(), format!("{:.0}%", g.util), format!("{:.0}°C · {} of {} VRAM", g.temp, size_text(g.mem_used), size_text(g.mem_total)), g.util.max(mp * 0.0)));
        }
        let mut temps = column![text("Temperatures").size(13).font(SEMIBOLD).color(ink())].spacing(4);
        let mut any = false;
        if let Some(g) = &s.gpu { temps = temps.push(row![text(g.name.clone()).size(12).color(secondary()).width(Length::Fill), text(format!("{:.0}°C", g.temp)).size(12).color(ink())]); any = true; }
        for (l, t) in &s.temps { temps = temps.push(row![text(l.clone()).size(12).color(secondary()).width(Length::Fill), text(format!("{t:.0}°C")).size(12).color(ink())]); any = true; }
        if !any { temps = temps.push(text("No temperature sensor is readable. Windows only exposes CPU temperature to Administrator on supported hardware; NVIDIA GPUs report it automatically.").size(12).color(tertiary())); }
        let mut disks = column![text("Drives").size(13).font(SEMIBOLD).color(ink())].spacing(8);
        for (m, used, total) in &s.disks {
            let p = *used as f32 / *total as f32 * 100.0;
            disks = disks.push(column![row![text(m.clone()).size(12).color(secondary()).width(Length::Fill), text(format!("{} of {}", size_text(*used), size_text(*total))).size(11).color(tertiary())], bar(p)].spacing(4));
        }
        let net = card(column![
            text("Network").size(13).font(SEMIBOLD).color(ink()),
            row![text("Download").size(12).color(secondary()).width(Length::Fill), text(format!("{}/s", size_text(s.net_down))).size(12).color(ink())],
            row![text("Upload").size(12).color(secondary()).width(Length::Fill), text(format!("{}/s", size_text(s.net_up))).size(12).color(ink())],
            row![text("Up for").size(12).color(secondary()).width(Length::Fill), text(format!("{}h {}m", s.uptime / 3600, s.uptime % 3600 / 60)).size(12).color(ink())],
        ].spacing(4).into()).padding([12, 16]).width(Length::Fill);
        let mut cores = row![].spacing(3).align_y(Alignment::End);
        for c in &s.cores {
            let h = 4.0 + 40.0 * (c / 100.0).clamp(0.0, 1.0);
            cores = cores.push(container(space().width(8).height(h)).style(move |_| container::Style { background: Some(if *c > 85.0 { RED } else { ACCENT }.into()), border: Border { radius: 2.0.into(), ..Default::default() }, ..Default::default() }));
        }
        let cores_card = card(column![text(format!("Cores ({})", s.cores.len())).size(13).font(SEMIBOLD).color(ink()), cores].spacing(8).into()).padding([12, 16]).width(Length::Fill);
        let body = scrollable(column![top, cores_card, row![card(temps.into()).padding([12, 16]).width(Length::Fill), net].spacing(12), card(disks.into()).padding([12, 16]).width(Length::Fill)].spacing(12).padding(Padding::new(0.0).right(10))).height(Length::Fill);
        self.shell("Monitor", space().into(), body.into(), "Updates every second while this page is open.")
    }

    fn with_explain<'a>(&self, control: Element<'a, Message>, title: &str, detail: &str) -> Element<'a, Message> {
        if self.settings.ai_explain { row![link("Explain", (self.busy.is_none()).then(|| Message::Explain(title.to_string(), detail.to_string()))), control].spacing(12).align_y(Alignment::Center).into() } else { control }
    }

    fn group<'a>(name: &'static str, rows: Vec<Element<'a, Message>>) -> Element<'a, Message> {
        column![text(name).size(12).font(SEMIBOLD).color(secondary()), Self::plain_card(rows)].spacing(6).into()
    }

    fn sw<'a>(on: bool, f: fn(bool) -> Message) -> Element<'a, Message> { toggler(on).on_toggle(f).into() }

    pub fn settings_view(&self) -> Element<'_, Message> {
        let idle = self.busy.is_none();
        let st = &self.settings;
        let group = Self::group;
        let sw = Self::sw;
        let mut general_rows = vec![
            Self::item_row("Dark mode".into(), "Use the dark appearance. Turn off for light.".into(), vec![], sw(st.dark, Message::SetDark)),
            Self::item_row("Launch at login".into(), "Start Still automatically when you sign in.".into(), vec![], sw(self.login, Message::SetLogin)),
            Self::item_row("Back up before deleting".into(), "Save leftovers and duplicates first so you can roll back from Backups.".into(), vec![], sw(st.backup, Message::SetBackup)),
            Self::item_row("Check for updates automatically".into(), "Look for a new version of Still each time it opens.".into(), vec![], sw(st.auto_update, Message::SetAutoUpdate)),
        ];
        if cfg!(windows) {
            general_rows.push(Self::item_row("Taskbar widget".into(), "Show CPU, memory, disk and network speed on the taskbar. Right-click it to hide.".into(), vec![], sw(st.widget, Message::SetWidget)));
        }
        if crate::CUSTOM_WINDOW_CHROME {
            general_rows.push(Self::item_row("macOS-style window controls".into(), "Use traffic-light controls in Still's integrated title bar.".into(), vec![], sw(st.mac_controls, Message::SetMacControls)));
        }
        let general = group("General", general_rows);
        let smart = group("Smart features", vec![
            self.ai_settings_row(),
            Self::item_row("AI explanations".into(), "Show an Explain link on items that tells you what they do and the impact of changing them.".into(), vec![], sw(st.ai_explain, Message::SetExplain)),
        ]);
        let mut scan_rows: Vec<Element<Message>> = vec![row![
            text_input("Folder path or name to skip, e.g. D:\\Projects or node_modules", &self.excl_input).on_input(Message::ExclInput).on_submit(Message::ExclAdd).padding([5, 8]).size(13),
            push_button("Add", Some(ACCENT), (!self.excl_input.trim().is_empty()).then_some(Message::ExclAdd)).padding([4, 14]),
        ].spacing(8).align_y(Alignment::Center).into()];
        for (i, r) in st.exclusions.iter().enumerate() {
            scan_rows.push(row![text(r.clone()).size(12).color(ink()).width(Length::Fill), link("Remove", Some(Message::ExclRemove(i)))].align_y(Alignment::Center).into());
        }
        let scanning = group("Scan exclusions", scan_rows);
        let support = group("Support", vec![
            Self::item_row("Cleanup logs".into(), "Every run is logged here for troubleshooting.".into(), vec![], push_button("Open Folder", None, Some(Message::OpenLogs)).padding([4, 12]).into()),
            Self::item_row("Backups".into(), "Where rollback copies are kept.".into(), vec![], push_button("Open Folder", None, Some(Message::OpenBackups)).padding([4, 12]).into()),
        ]);
        use crate::Updates;
        let ver = format!("Version {}", crate::update::CURRENT);
        let (status, action): (String, Element<Message>) = match &self.updates {
            Updates::Off => (format!("{ver} · Automatic checks off"), push_button("Check for Updates", None, idle.then_some(Message::CheckUpdates)).padding([4, 12]).into()),
            Updates::Checking => (format!("{ver} · Checking for updates…"), push_button("Checking…", None, None).padding([4, 12]).into()),
            Updates::UpToDate => (format!("{ver} · Up to date"), push_button("Check for Updates", None, idle.then_some(Message::CheckUpdates)).padding([4, 12]).into()),
            Updates::Failed(e) => (format!("{ver} · Couldn't check: {e}"), push_button("Try Again", None, idle.then_some(Message::CheckUpdates)).padding([4, 12]).into()),
            Updates::Available(rel) => (format!("{ver} · Version {} is available", rel.version), push_button(if self.busy == Some(crate::Busy::Updating) { "Installing…" } else { "Install & Restart" }, Some(ACCENT), idle.then_some(Message::InstallUpdate)).padding([4, 12]).into()),
        };
        let admin_row = Self::item_row(
            if self.admin { "Administrator access" } else { "Standard access" }.into(),
            "System files and essential components are never touched.".into(), vec![],
            if !self.admin && crate::sys::CAN_ELEVATE { push_button("Open as Administrator…", None, idle.then_some(Message::Elevate)).padding([4, 12]).into() } else { space().into() },
        );
        let about = group("About", vec![
            Self::item_row("Still".into(), status, vec![], action),
            Self::item_row("Source and releases".into(), "github.com/syrrnight/Still".into(), vec![], push_button("Open", None, Some(Message::OpenRepo)).padding([4, 12]).into()),
        ]);
        let body = scrollable(column![general, group("Access", vec![admin_row]), smart, scanning, support, about].spacing(18).padding(Padding::new(0.0).right(10).bottom(12))).height(Length::Fill);
        self.shell("Settings", space().into(), body.into(), if self.set_msg.is_empty() { "Changes save automatically." } else { self.set_msg.as_str() })
    }

    pub fn ai_settings_row(&self) -> Element<'_, Message> {
        let idle = self.busy.is_none();
        let status = if self.ai_ready { "Ready. Qwen 2.5 (0.5B) runs locally; each recommendation uses one batch request.".to_string() } else if self.ai_msg.is_empty() { "Not set up. One click installs Ollama and a small (~400 MB) model; until then built-in rules are used.".to_string() } else { self.ai_msg.clone() };
        row![
            column![text("Smart recommendations (local AI)").size(13).color(ink()), text(status).size(11).color(secondary())].spacing(2).width(Length::Fill),
            if self.ai_ready { Element::from(icon(icons::CHECK, 16.0, rgb(0x34C759))) } else { push_button("Set Up", Some(ACCENT), idle.then_some(Message::AiSetup)).padding([4, 12]).into() },
        ].spacing(12).align_y(Alignment::Center).into()
    }
}

#[allow(dead_code)]
fn unused(_: &dyn Fn()) { let _ = link; }
