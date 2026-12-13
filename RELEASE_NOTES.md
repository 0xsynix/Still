## Still 1.0.3
- Build version code: 4.
- Make the macOS-style traffic lights and standard minimize, maximize and close controls mutually exclusive. Turning on macOS-style controls hides the standard controls; turning it off restores them.

## Still 1.0.2
- Version code: 3.
- Continues the cross-platform cleanup, storage history, Ollama model management, app removal, and reversible startup controls introduced in Still's Rust app.
- Thanks to [@0xsynix](https://github.com/0xsynix) for reporting [issue #1](https://github.com/syrrnight/Still/issues/1).

## Still 1.0.1
- Use integrated Windows and Linux title bars with standard controls; Settings can switch to macOS-style traffic lights. macOS keeps its native title bar.
- Expand review-only cleanup to developer caches and project build output across Rust, Node, Python, Swift, Maven, .NET, Godot, Dart, Gradle and CMake projects.
- Manage local Ollama model storage from Settings and compare saved disk-space scans for the same folder.
- Add app removal and reversible startup controls on macOS and Linux, with leftover review and backup restore. Windows app removal keeps the interactive WinGet flow and logs its error output.
- Smart Select uses one local Ollama request for cleanup and duplicate recommendations. Large-file and duplicate deletion run in parallel and show failure reasons; duplicate backup restore now works on macOS and Linux.
- Build version code: 2.
- Thanks to [@0xsynix](https://github.com/0xsynix) for reporting [issue #1](https://github.com/syrrnight/Still/issues/1).

## Still 1.0.0

First release of Still: a fast, careful system-care app for Windows, macOS (Apple Silicon and Intel) and Linux, built in Rust with a macOS-style interface (dark by default).

### Cleanup
- **Quick Clean, Deep Clean, Full Purge, Privacy Cleanup and Scan Only.** A parallel native scanner finds temp files, browser and graphics caches, developer caches, crash reports and browsing traces. Nothing is removed until you approve it.
- **Safe by design.** Files only, never symlinks or cloud-only files, nothing modified in the last 10 minutes, and system and app folders are never touched. Full Purge needs you to type `PURGE`.
- **Duplicate Finder.** Exact-match (blake3) duplicates with three modes: manual, Select All, and Smart Recommendation. One copy is always kept, and deletion asks for confirmation.
- **Large Files and Disk Space.** The biggest files over 100 MB with Smart Recommendation, plus a folder-by-folder size browser.
- **App Uninstaller.** Runs the app's own uninstaller, then shows leftover files and registry keys in a sheet to delete or keep. Optional backups with one-click restore.

### System
- **Monitor.** Live CPU (with per-core bars), memory, disk, network and GPU usage and temperatures.
- **Startup Items.** See and toggle what starts with your computer.
- **System Optimization and Maintenance.** Reversible privacy and performance tweaks, driver and repair suggestions, and a Suggested view (Windows).
- **Taskbar widget (Windows).** CPU, MEM and DISK % plus live network speed on the taskbar, in the style of Veil. Toggle it in Settings; right-click it to hide.

### Smart features
- Optional local AI: one click in Settings installs Ollama and the small `qwen2.5:0.5b` model (about 400 MB). Everything stays on your PC.
- Without it, every recommendation falls back to built-in rules.
- Optional Explain links on startup and maintenance items.

### Settings and updates
- Dark mode (default) or light, launch at login, backups on or off, scan exclusions, and an in-app updater that installs new releases from GitHub.

### Downloads
| Platform | File |
|---|---|
| Windows | `Still.exe` |
| macOS, Apple Silicon | `Still-macos-arm64.zip` |
| macOS, Intel | `Still-macos-x64.zip` |
| Linux x86_64 | `Still-linux-x64` |

### Known limits
- The macOS apps are ad-hoc signed, not notarized: right-click, Open the first time.
- Maintenance, optimization, the app uninstaller's registry scan and the taskbar widget are Windows-only for now.
- macOS and Linux builds pass CI tests but have had less hands-on testing than Windows.
