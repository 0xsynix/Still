//! Smart recommendations from a small local model (Qwen 2.5 0.5B) served by Ollama.
//! Everything stays on the machine. If Ollama or the model is missing, callers fall back to
//! built-in rules, so no feature depends on the model being there.

use std::time::Duration;

pub const MODEL: &str = "qwen2.5:0.5b";
const HOST: &str = "http://127.0.0.1:11434";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Model { pub name: String, pub bytes: u64 }

#[derive(Clone, Debug, Default)]
pub struct ModelDeleteReport { pub removed: Vec<String>, pub failed: Vec<(String, String)> }

fn agent(secs: u64) -> ureq::Agent {
    ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(secs))).build().into()
}

/// True when Ollama is running and has the model.
pub fn ready() -> bool {
    agent(3)
        .get(&format!("{HOST}/api/tags"))
        .call()
        .ok()
        .and_then(|mut r| r.body_mut().read_to_string().ok())
        .is_some_and(|b| b.contains("qwen2.5:0.5b"))
}

/// Lists models already stored by the local Ollama server, largest first.
pub fn list_models() -> Result<Vec<Model>, String> {
    let mut response = agent(5).get(&format!("{HOST}/api/tags")).call()
        .map_err(|e| format!("Couldn't reach local Ollama: {e}"))?;
    let body = response.body_mut().read_to_string().map_err(|e| format!("Couldn't read Ollama's model list: {e}"))?;
    let value: serde_json::Value = serde_json::from_str(&body).map_err(|e| format!("Ollama returned an invalid model list: {e}"))?;
    let rows = value["models"].as_array().ok_or_else(|| "Ollama's model list is missing its models array.".to_string())?;
    let mut models: Vec<Model> = rows.iter().filter_map(|row| {
        let name = row["name"].as_str().or_else(|| row["model"].as_str())?;
        if name.trim().is_empty() { return None; }
        Some(Model { name: name.to_string(), bytes: row["size"].as_u64().unwrap_or(0) })
    }).collect();
    models.sort_by_key(|model| std::cmp::Reverse(model.bytes));
    Ok(models)
}

/// Removes only names present in a fresh Ollama listing. The caller must obtain user
/// confirmation before invoking this destructive operation.
pub fn delete_models(names: &[String]) -> Result<ModelDeleteReport, String> {
    if names.is_empty() { return Err("Choose at least one model to remove.".into()); }
    let available = list_models()?;
    let mut report = ModelDeleteReport::default();
    for name in names {
        if !available.iter().any(|model| model.name == *name) {
            report.failed.push((name.clone(), "The model is no longer installed.".into()));
            continue;
        }
        let body = serde_json::json!({ "model": name }).to_string();
        match agent(20).delete(&format!("{HOST}/api/delete")).header("Content-Type", "application/json").force_send_body().send(body) {
            Ok(_) => report.removed.push(name.clone()),
            Err(e) => report.failed.push((name.clone(), e.to_string())),
        }
    }
    Ok(report)
}

fn ollama_exe() -> Option<std::path::PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA").map(|l| std::path::PathBuf::from(l).join("Programs").join("Ollama").join("ollama.exe")).filter(|p| p.exists());
    local.or_else(|| ["/usr/local/bin/ollama", "/opt/homebrew/bin/ollama", "/usr/bin/ollama", "/Applications/Ollama.app/Contents/Resources/ollama"].iter().map(std::path::PathBuf::from).find(|p| p.exists()))
        .or_else(|| std::process::Command::new("ollama").arg("--version").output().ok().filter(|o| o.status.success()).map(|_| "ollama".into()))
}

fn run(cmd: &str, args: &[&str]) -> bool {
    std::process::Command::new(cmd).args(args).stdin(std::process::Stdio::null()).status().is_ok_and(|s| s.success())
}

/// Installs Ollama without prompts: WinGet (or the official installer) on Windows, Homebrew on macOS,
/// the official script on Linux (needs permission to install system-wide).
fn install_ollama() -> Result<(), String> {
    let ok = if cfg!(windows) {
        run("winget", &["install", "-e", "--id", "Ollama.Ollama", "--silent", "--accept-package-agreements", "--accept-source-agreements"]) || {
            let exe = std::env::temp_dir().join("OllamaSetup.exe");
            let got = agent(900).get("https://ollama.com/download/OllamaSetup.exe").call().ok().and_then(|mut r| {
                let mut f = std::fs::File::create(&exe).ok()?;
                std::io::copy(&mut r.body_mut().as_reader(), &mut f).ok()
            }).is_some();
            got && run(&exe.to_string_lossy(), &["/VERYSILENT", "/NORESTART"])
        }
    } else if cfg!(target_os = "macos") {
        run("brew", &["install", "ollama"])
    } else {
        run("sh", &["-c", "curl -fsSL https://ollama.com/install.sh | sh"])
    };
    if ok && ollama_exe().is_some() { Ok(()) } else { Err("Couldn't install Ollama automatically. Install it from ollama.com, then press Set Up again.".into()) }
}

/// Installs Ollama if missing, starts it, and downloads the model. Blocks until done.
pub fn setup() -> Result<(), String> {
    if ready() { return Ok(()) }
    if ollama_exe().is_none() { install_ollama()? }
    let exe = ollama_exe().unwrap_or_else(|| "ollama".into());
    let alive = agent(2).get(&format!("{HOST}/api/version")).call().is_ok();
    if !alive {
        let _ = std::process::Command::new(&exe).arg("serve").spawn();
        for _ in 0..30 { std::thread::sleep(Duration::from_millis(500)); if agent(2).get(&format!("{HOST}/api/version")).call().is_ok() { break } }
    }
    let body = serde_json::json!({"model": MODEL, "stream": false}).to_string();
    agent(1800).post(&format!("{HOST}/api/pull")).header("Content-Type", "application/json").send(body)
        .map_err(|e| format!("Couldn't download the model ({e})."))?;
    if ready() { Ok(()) } else { Err("The model didn't finish downloading.".into()) }
}

fn generate(prompt: &str) -> Option<String> {
    let body = serde_json::json!({
        "model": MODEL, "prompt": prompt, "stream": false, "format": "json",
        "options": {"temperature": 0.0, "num_predict": 200}
    }).to_string();
    let mut r = agent(45).post(&format!("{HOST}/api/generate")).header("Content-Type", "application/json").send(body).ok()?;
    let v: serde_json::Value = serde_json::from_str(&r.body_mut().read_to_string().ok()?).ok()?;
    v["response"].as_str().map(str::to_string)
}

/// Asks the model which of `items` (id, description) best match `goal`.
/// Returns only ids that exist in `items`, or None if the model is unavailable or unusable.
pub fn pick(goal: &str, items: &[(String, String)]) -> Option<Vec<String>> {
    if items.is_empty() || !ready() { return None }
    let list: String = items.iter().map(|(id, d)| format!("{id}: {d}\n")).collect();
    let prompt = format!(
        "{goal}\nChoose from this list. Answer ONLY with JSON like {{\"ids\": [\"a\", \"b\"]}} using ids from the list.\n{list}"
    );
    let v: serde_json::Value = serde_json::from_str(&generate(&prompt)?).ok()?;
    let raw = v["ids"].as_array()?;
    let mut ids = Vec::with_capacity(raw.len());
    for value in raw {
        let id = value.as_str()?;
        if !items.iter().any(|(known, _)| known == id) { return None; }
        if !ids.iter().any(|known| known == id) { ids.push(id.to_string()); }
    }
    Some(ids)
}

#[cfg(test)]
mod tests {
    #[test]
    #[ignore = "needs Ollama running with qwen2.5:0.5b"]
    fn live_model_picks_valid_ids() {
        let items: Vec<(String, String)> = [("a", "Discord (Chat app)"), ("b", "Realtek audio driver"), ("c", "Spotify (Music player)")].map(|(i, d)| (i.into(), d.into())).to_vec();
        let ids = super::pick("Which startup programs are not needed at login? Never pick drivers.", &items).expect("model answered");
        println!("model picked {ids:?}");
        assert!(ids.iter().all(|i| ["a", "b", "c"].contains(&i.as_str())));
    }

    #[test]
    fn pick_is_none_without_items() { assert!(super::pick("x", &[]).is_none()); }
}

/// A short plain-language explanation of what an item does and what changing it risks.
pub fn explain(title: &str, detail: &str) -> Option<String> {
    if !ready() { return None }
    let prompt = format!("Explain in at most two short plain sentences what this does on a computer and whether it is safe to change. Answer ONLY with JSON {{\"text\": \"...\"}}.\nItem: {title}\nDetail: {detail}");
    let v: serde_json::Value = serde_json::from_str(&generate(&prompt)?).ok()?;
    v["text"].as_str().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}
