# Basalt-UI

Ultra-lightweight native Rust desktop companion for [jesdga95/basalt](https://github.com/jesdga95/basalt) (`eframe` / `egui`, single static executable, zero Electron/WebView overhead).

## Features
- **Authentic Basalt Visual Language:** Matches Basalt's volcanic dark palette (`#0E1114` / `#151A1F` / `#FF7A3D` ember accent), 7-hexagon brand mark, heat-scaled live `tok/s` readouts, 60-second area sparklines for Decode & Prefill, and the hexagonal **Experts** tier map (`VRAM` / `RAM` / `SSD` + ember RAM-miss outlines).
- **Full User-Controlled Lifecycle + Auto-Attach to Existing/Orphaned Instances:** Automatically detects and attaches to any already-running or orphaned `basalt.exe` on launch (showing `Attached (PID ...)` + a live **Basalt Processes** panel to attach or kill stray background processes), or start Basalt in integrated log mode / a visible console window with zero hidden watchdogs. Switch/preload models (`/v1/load`), unload VRAM (`/v1/unload`), and cleanly stop the process tree at any time.
- **Build & Git from Source (Official or Fork):** Point to any existing Basalt folder via native folder picker, or clone any official/fork Git repository + branch, switch `origin` in 1 click, inspect branch/HEAD/behind-origin status, run `git fetch` / `git pull`, verify CUDA 13.x `nvcc`, VS 2022 Build Tools & Ninja, choose `-DBASALT_MODELS` (`qwen4exp;qwen35moe`, `all`, or custom), and stream live CMake/Ninja build output with cancel support.
- **Hugging Face Model Browser, Model Card Reader & Installer:** Search Hugging Face for `.basalt` packs with responsive fullscreen & custom-window layouts, switch between **Pack Files** and an inline/pop-out **Model Card (README.md)** viewer (with metadata pills, Markdown tables, clickable links, code copy, and `Open on HF ↗` browser links), inspect exact file sizes and LFS SHA-256 hashes, download with HTTP range resume + live speed/ETA + automatic SHA-256 verification, and install directly into `basalt_config.json`.
- **SafeTensors / GGUF / EXL3 → `.basalt` Converter:** Built-in UI over `tools/convert/convert.py` with automatic checkpoint/GGUF header inspection, Qwen4 BF16 5-step `--one-copy` NVFP4 and 8-bit MXFP8 presets, `--sections-from` base-pack reuse, quick **Unsloth Exports...** folder browsing when Unsloth Studio is installed, pack verification, drafter attachment, live command preview, and streaming or visible-console execution.
- **Local Editors & Coding Agents Integration:** Auto-detects installed editors, agents, and local AI studios (OpenCode, Zed, VS Code / Insiders, VSCodium via Open VSX OpenCode Chat / Continue, **Unsloth Studio / Desktop** via WAL-safe SQLite `studio.db` syncing, Hermes Agent, Continue, Claude Code, Codex CLI, Cursor, Windsurf), lists configured/missing/stale Basalt models, and configures/syncs them with comment-preserving JSONC/YAML/TOML patchers, atomic SQLite backups, and automatic backups under `<Basalt>\backups\editors\`.
- **Startup Prerequisite Checker:** Verifies Source Build (`Git`, `CMake 3.24+`, `Ninja`, C++ compiler, `CUDA 13.x`) and Model Conversion (`Python 3.12+`, `.venv` + `requirements.txt`, `convert.py`) tools at launch, with visible-console installers using `winget` (Windows), native package managers (Linux), and `brew` (macOS).
- **Programmatic Dynamic Settings Studio & Control Vectors:** Auto-discovers all Basalt engine, model, and server settings from `serve/config.py`, `basalt --list-flags` / `--help`, and `docs/configuration/index.md` with live validation, first-class Control Vector (`cvec`) controls, 2-way Raw JSON editing, timestamped backups, and 1-click restore.

## Managing local packs

In **Models · HF**, **IN CONFIG** means the file is registered, not that it will load. Hover over **Pack error** or click it for the reason. For example, a Mistral 5 pack missing `mistral5.attention.head_count` needs a [stock-compatible pack](https://huggingface.co/jesdga/Mistral-5-Nano-Basalt), not a change to KV or context size. The metadata check does not run inference.

**Unload** frees VRAM.

## Model-specific options

Settings → **Model Overrides** and the **Install / Edit** form show only the options the selected model takes. The list comes from the engine build's `--list-flags` and Basalt's `data/flags.toml`. Turn on **Options for other models** to see the rest. In the install form, **More options** lists every option that is not on the form, with search.

A check line under each model shows its architecture, the KV formats the engine supports, and whether the configured context fits. The UI asks the installed engine (`basalt --gpu-plan`) about each model. It reads the pack header without loading weights and takes about 2 s. Rows are marked when the engine refuses an option the model sets, or when the model does not use it. Options from the shared `[engine]` section are passed only to models that take them, so they are not reported as errors. While a server holds VRAM, the fit check sees less free memory than a cold start would.

**Uninstall** permanently deletes the selected local `.basalt` file. Stop Basalt, finish downloads/conversions and save or reload pending settings, then use **Uninstall** on the local model row. Review the file path, size and aliases before confirming.

- Matching model entries are removed from `basalt_config.json` after a config-only backup in `<Basalt>\backups\`. If deletion fails, the UI attempts to restore the original config.
- Unregistered downloads can be removed without changing the config. The last configured model, linked files and individual parts of split packs are protected.
- Caches, profiles and editor configurations are left alone. Use **Editors** to sync clients separately.

## Download (Windows x64)
Download the latest standalone `basalt-ui-v1.3.0-windows-x64.zip` (or `basalt-ui.exe`) from [GitHub Releases](https://github.com/shsorot/Basalt-UI/releases).

> **Platform roadmap:** Windows x64 is supported in `v1.3.0`. Windows ARM64, Linux, and macOS builds are planned for upcoming releases.

## Build from Source (Windows x64)
```powershell
cargo build --release
.\target\release\basalt-ui.exe
```
