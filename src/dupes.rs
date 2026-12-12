//! Duplicate finder: group by size, then by a quick hash of the start, then by full content hash.
//! Never deletes the last remaining copy of a file.

use crate::engine::{self, Ctx};
use rayon::prelude::*;
use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[derive(Clone, Debug)]
pub struct Group {
    pub size: u64,
    pub files: Vec<PathBuf>,
    /// Which files are marked for deletion (parallel to `files`).
    pub mark: Vec<bool>,
}

const MIN_SIZE: u64 = 4096;
/// Folders that tools regenerate; their "duplicates" are not the user's files.
const GENERATED: &[&str] = &["node_modules", ".git", "target", ".cxx", ".gradle", "__pycache__", ".venv", "venv", ".next", "build", ".cache", "dist"];

fn generated(p: &Path) -> bool {
    p.components().any(|c| c.as_os_str().to_str().is_some_and(|s| GENERATED.iter().any(|g| s.eq_ignore_ascii_case(g))))
}

fn hash(path: &Path, limit: Option<usize>) -> Option<[u8; 32]> {
    let mut f = File::open(path).ok()?;
    let mut h = blake3::Hasher::new();
    let mut buf = vec![0u8; 1 << 16];
    let mut left = limit.unwrap_or(usize::MAX);
    while left > 0 {
        let take = buf.len().min(left);
        let n = f.read(&mut buf[..take]).ok()?;
        if n == 0 { break }
        h.update(&buf[..n]);
        left -= n;
    }
    Some(*h.finalize().as_bytes())
}

/// Folders worth scanning for duplicates: the user's own files, never system or app data.
pub fn default_roots() -> Vec<PathBuf> {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
    home.into_iter().flat_map(|h| ["Documents", "Downloads", "Pictures", "Videos", "Music", "Desktop"].map(|d| h.join(d))).filter(|p| p.is_dir()).collect()
}

pub fn find(ctx: &Ctx, roots: &[PathBuf]) -> Vec<Group> {
    let by_size: Mutex<HashMap<u64, Vec<PathBuf>>> = Mutex::new(HashMap::new());
    for r in roots {
        engine::walk(ctx, r, true, &|_, batch| {
            let mut m = by_size.lock().unwrap();
            for (p, len) in batch { if len >= MIN_SIZE && !generated(&p) { m.entry(len).or_default().push(p) } }
        });
    }
    let candidates: Vec<(u64, Vec<PathBuf>)> = by_size.into_inner().unwrap().into_iter().filter(|(_, v)| v.len() > 1).collect();
    let mut groups: Vec<Group> = candidates
        .into_par_iter()
        .flat_map(|(size, files)| {
            let mut quick: HashMap<[u8; 32], Vec<PathBuf>> = HashMap::new();
            for p in files { if let Some(h) = hash(&p, Some(1 << 16)) { quick.entry(h).or_default().push(p) } }
            let mut out = Vec::new();
            for (_, same) in quick.into_iter().filter(|(_, v)| v.len() > 1) {
                let mut full: HashMap<[u8; 32], Vec<PathBuf>> = HashMap::new();
                for p in same { if let Some(h) = hash(&p, None) { full.entry(h).or_default().push(p) } }
                for (_, mut dup) in full.into_iter().filter(|(_, v)| v.len() > 1) {
                    dup.sort();
                    let mark = vec![false; dup.len()];
                    out.push(Group { size, files: dup, mark });
                }
            }
            out
        })
        .collect();
    groups.sort_by_key(|g| std::cmp::Reverse(g.size * (g.files.len() as u64 - 1)));
    groups
}

/// Rule-based "keep" choice: prefer a permanent location, a short name, and the oldest file.
pub fn heuristic_keep(files: &[PathBuf]) -> usize {
    (0..files.len()).min_by_key(|&i| (penalty(&files[i]), files[i].as_os_str().len())).unwrap_or(0)
}

/// How much a path looks like a throwaway copy.
fn penalty(p: &Path) -> i64 {
    let s = p.to_string_lossy().to_lowercase();
    let mut n = 0;
    if s.contains("downloads") || s.contains("temp") { n += 100 }
    if s.contains("copy") || s.contains("(1)") || s.contains("(2)") { n += 50 }
    n
}

pub fn select_all(groups: &mut [Group]) {
    for g in groups { g.mark = (0..g.files.len()).map(|i| i != 0).collect() }
}

pub fn select_none(groups: &mut [Group]) { for g in groups { g.mark = vec![false; g.files.len()] } }

/// "Smart recommendation": the local model picks which copy to keep in each group
/// (heuristic fallback), and the rest are marked.
pub fn smart_select(groups: &mut [Group]) -> bool {
    // One local model request for the batch avoids serial Ollama latency per duplicate set.
    // Include the heuristic choice even for unusually large groups, while bounding prompt size.
    let mut items = Vec::new();
    for (group_index, group) in groups.iter().take(40).enumerate() {
        if group.files.is_empty() { continue; }
        let rule = heuristic_keep(&group.files);
        let mut candidates: Vec<usize> = (0..group.files.len().min(3)).collect();
        if !candidates.contains(&rule) { candidates.push(rule); }
        for file_index in candidates {
            items.push((
                format!("{group_index}:{file_index}"),
                format!("duplicate set {group_index}: {}", group.files[file_index].display()),
            ));
        }
    }
    let picks = crate::ai::pick(
        "For every duplicate set, choose exactly one copy to keep: prefer a deliberate, permanent location, and avoid Downloads, Temp, and names suggesting a copy. The id format is set:file. Return at most one id per set. The user will review all deletion marks.",
        &items,
    );
    let mut used_ai = false;
    for (group_index, g) in groups.iter_mut().enumerate() {
        if g.files.is_empty() { continue; }
        let rule = heuristic_keep(&g.files);
        let chosen = picks.as_ref().and_then(|ids| {
            let mut selected = ids.iter().filter_map(|id| {
                let (group, file) = id.split_once(':')?;
                if group.parse::<usize>().ok()? == group_index { file.parse::<usize>().ok() } else { None }
            });
            let only = selected.next()?;
            selected.next().is_none().then_some(only)
        });
        // AI is a helper, not an authority: do not accept a pick that is less suitable than
        // the built-in location heuristic. All groups still get a deterministic fallback.
        let keep = match chosen.filter(|&i| i < g.files.len() && penalty(&g.files[i]) <= penalty(&g.files[rule])) {
            Some(i) => { used_ai = true; i }
            None => rule,
        };
        g.mark = (0..g.files.len()).map(|i| i != keep).collect();
    }
    used_ai
}

/// Deletes marked files, optionally backing each up first. Always keeps at least one copy per group.
pub fn delete(ctx: &Ctx, groups: &[Group], backup: bool) -> Result<String, String> {
    let mut victims: Vec<&PathBuf> = Vec::new();
    for g in groups {
        let marked: Vec<&PathBuf> = g.files.iter().zip(&g.mark).filter(|(_, m)| **m).map(|(p, _)| p).collect();
        if marked.len() >= g.files.len() { // everything marked: spare the first so a copy survives
            victims.extend(marked.into_iter().skip(1));
        } else {
            victims.extend(marked);
        }
    }
    if victims.is_empty() { return Ok("Nothing selected.".into()) }
    let mut errors = Vec::new();
    let victims: Vec<&PathBuf> = victims.into_iter().filter(|p| {
        if engine::is_safe_path(ctx, p) { true } else { errors.push(format!("{} failed the safety check", p.display())); false }
    }).collect();
    if victims.is_empty() {
        let detail = errors.first().map(|e| format!(" First failure: {e}.")).unwrap_or_default();
        return Ok(format!("No duplicate files were deleted. {} file{} skipped.{detail}", errors.len(), if errors.len() == 1 { "" } else { "s" }));
    }
    if backup {
        let paths: Vec<String> = victims.iter().map(|p| p.to_string_lossy().into_owned()).collect();
        crate::uninstall::backup_files("Duplicates", &paths)?;
    }
    let outcomes: Vec<Result<u64, String>> = victims.par_iter().map(|p| {
        if !engine::is_safe_path(ctx, p) { return Err(format!("{} failed the safety check", p.display())); }
        let bytes = std::fs::metadata(p).map_err(|e| format!("{}: {e}", p.display()))?.len();
        engine::remove(p).map(|_| bytes).map_err(|e| format!("{}: {e}", p.display()))
    }).collect();
    let mut gone = 0u64;
    let mut freed = 0u64;
    for result in outcomes {
        match result { Ok(bytes) => { gone += 1; freed += bytes; }, Err(e) => errors.push(e) }
    }
    let skipped = errors.len();
    let detail = errors.first().map(|e| format!(" First failure: {e}.")).unwrap_or_default();
    Ok(format!("Removed {gone} duplicate file{}, freeing {}. {} file{} skipped.{detail}{}",
        if gone == 1 { "" } else { "s" }, crate::size_text(freed), skipped, if skipped == 1 { "" } else { "s" },
        if backup { " A backup was saved; restore it from Backups in the App Uninstaller." } else { "" }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn finds_exact_copies_and_keeps_one() {
        let d = engine::test_tmp("StillDupeTest");
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let data = vec![7u8; 10_000];
        std::fs::write(d.join("a.bin"), &data).unwrap();
        std::fs::write(d.join("b copy.bin"), &data).unwrap();
        let mut other = data.clone(); other[9_999] = 1; // same size, different content
        std::fs::write(d.join("c.bin"), other).unwrap();
        let mut g = find(&Ctx::new(false), &[d.clone()]);
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].files.len(), 2);
        select_all(&mut g);
        for m in g[0].mark.iter_mut() { *m = true } // even if everything is marked, one survives
        delete(&Ctx::new(false), &g, false).unwrap();
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 2); // c.bin + one survivor
        let _ = std::fs::remove_dir_all(&d);
    }
}
