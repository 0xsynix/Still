<p align="center">
  <img src="assets/Still.png" alt="Still" width="128" height="128">
</p>

<h1 align="center">Still</h1>

**Still is a free, open-source system cleaner and PC care app for Windows, macOS (Apple Silicon and Intel) and Linux.** Clean junk files and caches, find duplicate files, uninstall apps with their leftovers, manage startup items, and watch CPU, memory, disk and network live, with an optional taskbar widget.

[**Download the latest release**](https://github.com/syrrnight/Still/releases/latest)

Native Rust with an [iced](https://iced.rs) interface styled after macOS.

## Modes

| Mode | What it finds |
|---|---|
| Quick Clean | Temporary files, browser caches, graphics shader caches, app caches |
| Deep Clean | Adds developer/asset caches, Rust/Node/Python build outputs found in common project folders (review-only), crash reports, and (Windows, admin) DISM component cleanup |
| Full Purge | Adds personal folders, and on Windows: app uninstalls via WinGet, optional Store apps, old user profiles. All unchecked by default; typing `PURGE` is required |
| Privacy Cleanup | Recent-file lists and browser site data (cookies, local storage). Close browsers first |
| Scan Only | Everything, with deletion disabled |

## More tools

| Page | What it does |
|---|---|
| Duplicate Finder | Finds identical files (blake3). Manual, Select All, or Smart Recommendation (local AI); always keeps one copy; confirms before deleting |
| Large Files / Disk Space | Biggest files over 100 MB with Smart Recommendation, a folder-by-folder size browser, and saved scan comparisons |
| Monitor | Live CPU, per-core, memory, disk and GPU usage and temperatures |
| Startup Items | Lists startup entries and toggles them (Windows registry, macOS LaunchAgents, Linux autostart) |
| System Optimization / Maintenance | Reversible privacy and performance tweaks, driver and repair suggestions (Windows) |
| App Uninstaller | Windows installed apps, macOS app bundles, and Linux Flatpak/Snap plus manually installed APT/DNF/Pacman packages; confirm removal, then review likely leftovers |
| Operation History / Settings | Logs and backups; launch at login, backups, auto-update, scan exclusions, local Ollama model storage management, and integrated Windows/Linux title bars with a macOS-style controls toggle |

See [cross-platform feature map](FEATURE_PARITY.md) for supported platforms and remaining limits.

## Safety

- Cleanup scans are read-only. File deletion, app removal, leftover cleanup, and model removal all require explicit confirmation.
- Cleanup files are deleted permanently (no Recycle Bin / Trash). Empty folders stay.
- Never follows symlinks, junctions or other reparse points, and skips cloud-only (OneDrive) files.
- Skips files modified in the last 10 minutes (except in personal folders).
- Never touches drive roots, network paths, its own folder or its log folder.
- Every folder's full path is re-verified right before its files are deleted.
- Logs every run: `%LOCALAPPDATA%\StillCleanup\Logs`, `~/Library/Logs/Still`, or `~/.local/state/still/logs`.

## Updates

Still checks this repository's latest GitHub Release on start and offers **Install & Restart**
when a newer version has an asset for your platform (`Still.exe`, `Still-macos-arm64`,
`Still-macos-x64`, `Still-linux-x64`).

To publish: bump `version` and `[package.metadata.still].build-version-code` in `Cargo.toml`, update `RELEASE_NOTES.md` and `.github/release-notes-vX.Y.Z.md`, commit, then tag and push:

```
git tag v1.0.2
git push origin v1.0.2
```

The `release` workflow builds every platform, runs the tests and packages artifacts in Rust.
macOS releases include a zipped `.app` bundle and a raw binary for the updater.

## macOS first launch

The app is unsigned and not notarized. The first time, right-click **Still.app** and choose
**Open**, or run `xattr -dr com.apple.quarantine /Applications/Still.app`.

## Build

```
cargo build --release
cargo test --release
cargo test --release -- --ignored --nocapture   # scan/delete timing benchmarks
```

On Windows, Still asks for administrator rights when it opens (UAC prompt), as Revo Uninstaller
does: removing apps and their leftovers in Program Files, `HKLM` and Windows Prefetch needs them.
If the prompt is declined, Still keeps running without those features. The taskbar widget never
asks. To skip the prompt while developing, set `STILL_NO_ELEVATE=1` or pass `--no-elevate`.

`assets/render-icon.ps1` regenerates `Still.png` / `Still.ico` from the vector icon (Windows).

---

<sub>Keywords: PC cleaner, system cleaner, disk cleanup, junk file remover, duplicate file finder, app uninstaller, startup manager, system monitor, taskbar widget, CCleaner alternative, free, open source, Windows, macOS, Linux, Rust.</sub>
