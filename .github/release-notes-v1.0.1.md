Still 1.0.1 (build 2) extends review-first cleanup with cross-platform developer caches and project build artifacts, adds saved disk-space comparisons and Ollama model storage management, and exposes app uninstall and reversible startup controls on macOS and Linux. Windows app removal now uses WinGet's interactive mode consistently and records its error output. Backup restore now supports duplicate files on macOS and Linux.

Still implements these features directly in its native Rust code.

Thanks to [@0xsynix](https://github.com/0xsynix) for reporting [issue #1](https://github.com/syrrnight/Still/issues/1).
