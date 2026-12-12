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
    let outcomes: Vec<Result<u64, String>> = files.par_iter().filter(|f| f.selected).map(|f| {
        if !engine::is_safe_path(ctx, &f.path) { return Err(format!("{} failed the safety check", f.path.display())); }
        let bytes = std::fs::metadata(&f.path).map_err(|e| format!("{}: {e}", f.path.display()))?.len();
        engine::remove(&f.path).map(|_| bytes).map_err(|e| format!("{}: {e}", f.path.display()))
    }).collect();
    let mut gone = 0u64;
    let mut freed = 0u64;
    let mut errors = Vec::new();
    for result in outcomes {
        match result { Ok(bytes) => { gone += 1; freed += bytes; }, Err(e) => errors.push(e) }
    }
    let skipped = errors.len();
    let detail = errors.first().map(|e| format!(" First failure: {e}.")).unwrap_or_default();
    Ok(format!("Deleted {gone} file{}, freeing {}. {} file{} skipped.{detail}",
        if gone == 1 { "" } else { "s" }, crate::size_text(freed), skipped, if skipped == 1 { "" } else { "s" }))
}

#[derive(Clone, Debug)]
pub struct Entry { pub name: String, pub path: PathBuf, pub bytes: u64, pub is_dir: bool }

#[derive(Clone, Debug)]
pub struct SpaceDelta { pub name: String, pub previous: u64, pub current: u64 }

#[derive(Clone, Debug, Default)]
pub struct SnapshotResult { pub previous_at: Option<u64>, pub deltas: Vec<SpaceDelta> }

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

/// Saves a read-only snapshot of one analyzed folder and compares it with the last saved
/// snapshot of that exact folder. Keeps a bounded history so repeated scans stay lightweight.
pub fn save_snapshot(dir: &Path, entries: &[Entry]) -> Result<SnapshotResult, String> {
    let path = engine::log_root().with_file_name("space-history.json");
    if let Some(parent) = path.parent() { std::fs::create_dir_all(parent).map_err(|e| format!("Couldn't create snapshot storage: {e}"))?; }
    let mut root = match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice::<serde_json::Value>(&bytes).map_err(|e| format!("Couldn't read saved space history: {e}"))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => serde_json::json!({"version": 1, "snapshots": []}),
        Err(e) => return Err(format!("Couldn't open saved space history: {e}")),
    };
    let snapshots = root["snapshots"].as_array_mut().ok_or_else(|| "Saved space history has an invalid format.".to_string())?;
    let dir_text = dir.to_string_lossy().into_owned();
    let previous = snapshots.iter().rev().find(|s| s["path"].as_str() == Some(&dir_text));
    let previous_at = previous.and_then(|s| s["saved_at"].as_u64());
    let mut before = std::collections::BTreeMap::<String, u64>::new();
    if let Some(previous) = previous {
        if let Some(old_entries) = previous["entries"].as_array() {
            for item in old_entries {
                if let (Some(name), Some(bytes)) = (item["name"].as_str(), item["bytes"].as_u64()) { before.insert(name.to_string(), bytes); }
            }
        }
    }
    let after: std::collections::BTreeMap<String, u64> = entries.iter().map(|e| (e.name.clone(), e.bytes)).collect();
    let names: std::collections::BTreeSet<String> = before.keys().chain(after.keys()).cloned().collect();
    let deltas = names.into_iter().filter_map(|name| {
        let old = before.get(&name).copied().unwrap_or(0);
        let new = after.get(&name).copied().unwrap_or(0);
        (old != new).then_some(SpaceDelta { name, previous: old, current: new })
    }).collect();
    let saved_at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
    snapshots.push(serde_json::json!({
        "path": dir_text,
        "saved_at": saved_at,
        "entries": entries.iter().map(|e| serde_json::json!({"name": e.name, "bytes": e.bytes, "is_dir": e.is_dir})).collect::<Vec<_>>(),
    }));
    if snapshots.len() > 50 { snapshots.drain(..snapshots.len() - 50); }
    std::fs::write(&path, serde_json::to_vec_pretty(&root).map_err(|e| format!("Couldn't encode space history: {e}"))?)
        .map_err(|e| format!("Couldn't save space snapshot: {e}"))?;
    Ok(SnapshotResult { previous_at, deltas })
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
    fn delete_removes_only_selected_files_and_reports_success() {
        let d = engine::test_tmp("StillStorageDeleteTest");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("selected.bin"), b"remove me").unwrap();
        std::fs::write(d.join("kept.bin"), b"keep me").unwrap();
        let files = [
            LargeFile { path: d.join("selected.bin"), bytes: 9, days_old: 1, selected: true },
            LargeFile { path: d.join("kept.bin"), bytes: 7, days_old: 1, selected: false },
        ];
        let result = delete(&Ctx::new(false), &files).unwrap();
        assert!(!d.join("selected.bin").exists());
        assert!(d.join("kept.bin").exists());
        assert!(result.contains("Deleted 1 file"));
        std::fs::remove_dir_all(&d).unwrap();
    }
    #[test]
    fn analyze_sums_folder_sizes() {
        let d = engine::test_tmp("StillAnalyzeTest");
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("a")).unwrap();
        std::fs::write(d.join("a").join("x"), vec![0u8; 5000]).unwrap();
        std::fs::write(d.join("b"), vec![0u8; 100]).unwrap();
        let e = analyze(&Ctx::new(false), &d);
        assert_eq!(e[0].name, "a"); assert_eq!(e[0].bytes, 5000); assert_eq!(e[1].bytes, 100);
        let _ = std::fs::remove_dir_all(&d);
    }
}
