//! Storage views: the biggest files in the user's folders, and a folder-by-folder size breakdown.

use crate::engine::{self, Ctx};
use rayon::prelude::*;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

pub const MIN_LARGE: u64 = 100 << 20; // 100 MB

pub fn home() -> PathBuf {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from).unwrap_or_default()
}

#[derive(Clone, Debug)]
pub struct LargeFile { pub path: PathBuf, pub bytes: u64, pub days_old: u64, pub selected: bool }

/// The 300 biggest files (100 MB and up) under the user's folder, biggest first.
pub fn find_large(ctx: &Ctx) -> Vec<LargeFile> {
    let found: Mutex<Vec<(PathBuf, u64)>> = Mutex::new(Vec::new());
    engine::walk(ctx, &home(), true, &|_, batch| {
        let big: Vec<_> = batch.into_iter().filter(|(_, n)| *n >= MIN_LARGE).collect();
        if !big.is_empty() { found.lock().unwrap().extend(big) }
    });
    let mut v = found.into_inner().unwrap();
    v.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    v.truncate(300);
    let now = SystemTime::now();
    v.into_iter().map(|(path, bytes)| {
        let days_old = std::fs::metadata(&path).and_then(|m| m.modified()).ok().and_then(|t| now.duration_since(t).ok()).map(|d| d.as_secs() / 86_400).unwrap_or(0);
        LargeFile { path, bytes, days_old, selected: false }
    }).collect()
}

/// Files that should never be offered as "probably safe": documents, projects, databases, app files.
fn protected(p: &Path) -> bool {
    let s = p.to_string_lossy().to_lowercase();
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    ["docx", "xlsx", "pptx", "pdf", "psd", "ai", "kdbx", "sqlite", "db", "blend", "dll", "sys"].contains(&ext.as_str())
        || s.contains("program files") || s.contains("\\appdata\\local\\programs") || s.contains("\\windowsapps") || s.contains(".ollama")
}

/// Rule-based guess: installers, disc images and archives, especially in Downloads or untouched for a year.
pub fn rule_suggested(f: &LargeFile) -> bool {
    let ext = f.path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    let junk_type = ["iso", "msi", "exe", "zip", "7z", "rar", "img", "dmg", "pkg", "tmp", "log", "bak", "old", "part", "crdownload"].contains(&ext.as_str());
    let s = f.path.to_string_lossy().to_lowercase();
    !protected(&f.path) && junk_type && (s.contains("downloads") || s.contains("temp") || f.days_old > 365)
}

/// "Smart recommendation": marks files that look safe to remove. The local model weighs in on the
/// biggest 40; its picks are vetoed if they look like documents or app files. Returns true if AI was used.
pub fn smart_select(files: &mut [LargeFile]) -> bool {
    for f in files.iter_mut() { f.selected = rule_suggested(f) }
    let items: Vec<(String, String)> = files.iter().enumerate().take(40).filter(|(_, f)| !protected(&f.path))
        .map(|(i, f)| (i.to_string(), format!("{} ({}, {} days old)", f.path.display(), crate::size_text(f.bytes), f.days_old))).collect();
    let Some(ids) = crate::ai::pick("Which of these large files are most likely safe to delete: old installers, disk images, archives, leftover downloads or temp files? Never pick documents, projects, game or app files.", &items) else { return false };
    for id in ids { if let Ok(i) = id.parse::<usize>() { if let Some(f) = files.get_mut(i) { f.selected = true } } }
    true
}

pub fn delete(ctx: &Ctx, files: &[LargeFile]) -> Result<String, String> {
    let (mut gone, mut freed) = (0, 0u64);
    for f in files.iter().filter(|f| f.selected) {
        if !engine::is_safe_path(ctx, &f.path) { continue }
        if std::fs::remove_file(&f.path).is_ok() { gone += 1; freed += f.bytes }
    }
    Ok(format!("Deleted {gone} file{}, freeing {}.", if gone == 1 { "" } else { "s" }, crate::size_text(freed)))
}

#[derive(Clone, Debug)]
pub struct Entry { pub name: String, pub path: PathBuf, pub bytes: u64, pub is_dir: bool }

/// Sizes of everything directly inside `dir`, biggest first. Links and unsafe locations are skipped.
pub fn analyze(ctx: &Ctx, dir: &Path) -> Vec<Entry> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let kids: Vec<(PathBuf, std::fs::Metadata)> = rd.flatten().filter_map(|e| e.metadata().ok().map(|m| (e.path(), m))).collect();
    let mut out: Vec<Entry> = kids.into_par_iter().filter_map(|(path, m)| {
        let name = path.file_name()?.to_string_lossy().into_owned();
        if m.is_dir() {
            if !engine::is_safe_path(ctx, &path) { return None }
            let total = std::sync::atomic::AtomicU64::new(0);
            engine::walk(ctx, &path, true, &|_, b| { total.fetch_add(b.iter().map(|x| x.1).sum(), std::sync::atomic::Ordering::Relaxed); });
            Some(Entry { name, path, bytes: total.into_inner(), is_dir: true })
        } else if m.is_file() {
            Some(Entry { name, path, bytes: m.len(), is_dir: false })
        } else { None }
    }).collect();
    out.sort_by_key(|e| std::cmp::Reverse(e.bytes));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rules_suggest_installers_but_never_documents() {
        let f = |p: &str, days| LargeFile { path: p.into(), bytes: 1 << 30, days_old: days, selected: false };
        assert!(rule_suggested(&f(r"C:\Users\a\Downloads\setup.exe", 3)));
        assert!(rule_suggested(&f(r"C:\Users\a\Videos\old.iso", 500)));
        assert!(!rule_suggested(&f(r"C:\Users\a\Downloads\thesis.pdf", 900)));
        assert!(!rule_suggested(&f(r"C:\Program Files\App\setup.exe", 900)));
    }
    #[test]
    fn analyze_sums_folder_sizes() {
        let d = std::env::temp_dir().join("StillAnalyzeTest");
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("a")).unwrap();
        std::fs::write(d.join("a").join("x"), vec![0u8; 5000]).unwrap();
        std::fs::write(d.join("b"), vec![0u8; 100]).unwrap();
        let e = analyze(&Ctx::new(false), &d);
        assert_eq!(e[0].name, "a"); assert_eq!(e[0].bytes, 5000); assert_eq!(e[1].bytes, 100);
        let _ = std::fs::remove_dir_all(&d);
    }
}
