# Basalt-UI

Ultra-lightweight native Rust desktop companion for [jesdga95/basalt](https://github.com/jesdga95/basalt) (`eframe` / `egui`, single static executable, zero Electron/WebView overhead).

## Features
- **Authentic Basalt Visual Language:** Matches Basalt's volcanic dark palette (`#0E1114` / `#151A1F` / `#FF7A3D` ember accent), 7-hexagon brand mark, heat-scaled live `tok/s` readouts, 60-second area sparklines for Decode & Prefill, and the hexagonal **Experts** tier map (`VRAM` / `RAM` / `SSD` + ember RAM-miss outlines).
- **Full User-Controlled Lifecycle + Auto-Attach to Existing/Orphaned Instances:** Automatically detects and attaches to any already-running or orphaned `basalt.exe` on launch (showing `Attached (PID ...)` + a live **Basalt Processes** panel to attach or kill stray background processes), or start Basalt in integrated log mode / a visible console window with zero hidden watchdogs. Switch/preload models (`/v1/load`), unload VRAM (`/v1/unload`), and cleanly stop the process tree at any time.
- **Build & Git from Source (Official or Fork):** Point to any existing Basalt folder via native folder picker, or clone any official/fork Git repository + branch, switch `origin` in 1 click, inspect branch/HEAD/behind-origin status, run `git fetch` / `git pull`, verify CUDA 13.x `nvcc`, VS 2022 Build Tools & Ninja, choose `-DBASALT_MODELS` (`qwen4exp;qwen35moe`, `all`, or custom), and stream live CMake/Ninja build output with cancel support.
- **Hugging Face Model Browser & Installer:** Search Hugging Face for `.basalt` packs, inspect exact file sizes and LFS SHA-256 hashes, download with HTTP range resume + live speed/ETA + automatic SHA-256 verification, and install directly into `basalt_config.json`.
- **Settings Editor & Backups:** Edit `basalt_config.json` with validation, save timestamped snapshots (optionally bundling Hermes + Zed + OpenCode configs), one-click restore, and native file export/import.

## Download (Windows x64)
Download the latest standalone `basalt-ui-v1.0.0-windows-x64.zip` (or `basalt-ui.exe`) from [GitHub Releases](https://github.com/shsorot/Basalt-UI/releases).

> **Platform roadmap:** Windows x64 is supported in `v1.0.0`. Windows ARM64 and Linux builds are planned for upcoming releases.

## Build from Source (Windows x64)
```powershell
cargo build --release
.\target\release\basalt-ui.exe
```
