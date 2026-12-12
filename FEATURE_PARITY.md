# Cross-platform feature map

This file records Still's implemented storage and system features and the limits that remain.

## Available in Still

| Capability | Still implementation |
|---|---|
| Deep cleanup | Platform cleanup rules plus review-only developer caches and project artifacts. Project discovery is bounded and recognizes Rust, Node, Python, Next.js, Swift, Maven, .NET, Godot, Dart, Gradle and CMake outputs. |
| Large files and duplicates | Large-file review and exact-content duplicate detection, with explicit confirmation and optional backups. |
| Space analysis and change history | Folder drill-down with proportional size bars; users can save bounded snapshots and compare direct children with the previous scan of that same folder. |
| Privacy cleanup | Recent items and selected Chromium browser site data; browser databases and cookies are marked for review. |
| App uninstall and leftovers | Windows registry uninstallers, macOS app bundles, and Linux Flatpak, Snap, APT, DNF and Pacman entries. Uninstall and leftover removal each have review steps; user-data paths start unchecked. |
| Startup management | Windows registry/startup-folder toggles, macOS user LaunchAgents, and Linux user `.desktop` autostart files. macOS/Linux toggles move entries to a reversible per-user disabled folder. |
| Local AI | Ollama model inventory/removal and Still's existing local recommendations and explanations. Model deletion is confirmed and uses Ollama's local API. |
| Monitoring | Live CPU, memory, disk and network readings, plus hardware sensors when exposed by the OS and driver. |
| Operation history | Cleanup log files and rollback backups are listed in Still's existing history page. |

## Platform and feature limits

- System optimization and repair remain Windows-only. They are hidden on macOS/Linux instead of showing nonfunctional controls.
- Linux app inventory currently supports Flatpak, Snap, APT, DNF and Pacman. Other package managers are not listed.
- macOS uninstall can remove an app bundle only when the current user has permission to do so. Still reports permission errors; it does not silently request administrator access.
- Linux startup management covers user `.desktop` autostart files. It does not change system services or `systemd --user` units.
- Space history compares folder totals at one level, not a treemap/sunburst visualization.
- Operation history is a file-backed cleanup log/backup list, not a structured ledger of every startup, uninstall, optimization or maintenance change.
- Privacy cleanup coverage is limited to the browser profiles and paths Still knows; it does not clear the clipboard or every browser's full history.
- Local model management currently covers Ollama. LM Studio, Hugging Face and ComfyUI inventories are not included.
- A Windows context-menu manager is not implemented in Still.
- Temperature, GPU, battery and disk-health readings depend on what each OS and hardware driver exposes.
