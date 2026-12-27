<p align="center">
  <img src="assets/flash-r-logo.png" alt="Flash-R Logo" width="180">
</p>

<h1 align="center">Flash-R</h1>

<p align="center">
  <strong>Ultra-light, native Windows 10 &amp; 11 live wallpaper engine and CLI/TUI manager built in Rust.</strong><br>
  Zero Electron. Zero Chromium. Zero WebView overhead. Zero <code>tokio</code> bloat.
</p>

<p align="center">
  <a href="https://github.com/jahid-ekbal/flash-r/releases"><img src="https://img.shields.io/github/v/release/jahid-ekbal/flash-r?color=FFB300&style=flat-square&label=release" alt="Release"></a>
  <img src="https://img.shields.io/badge/platform-Windows%2010%20%7C%2011-222?style=flat-square" alt="Platform">
  <img src="https://img.shields.io/badge/language-Rust-FFB300?style=flat-square" alt="Rust">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-Apache--2.0-4ADE80?style=flat-square" alt="License"></a>
  <a href="https://github.com/jahid-ekbal/flash-r/stargazers"><img src="https://img.shields.io/github/stars/jahid-ekbal/flash-r?style=flat-square&color=FFD54F" alt="Stars"></a>
  <a href="https://github.com/jahid-ekbal/flash-r/releases"><img src="https://img.shields.io/github/downloads/jahid-ekbal/flash-r/total?style=flat-square&color=4ADE80" alt="Downloads"></a>
  <a href="https://github.com/jahid-ekbal/flash-r/issues"><img src="https://img.shields.io/github/issues/jahid-ekbal/flash-r?style=flat-square&color=FB923C" alt="Issues"></a>
  <img src="https://komarev.com/ghpvc/?username=jahid-ekbal-flash-r&style=flat-square&color=FFB300&label=views" alt="Repo Views">
</p>

---

## Highlights

- **Three-Binary Ultra-Light Architecture**: `flash-r-engine.exe` (**0.27–0.41 MB** TaskMgr Private WS) contains zero D3D11, zero Media Foundation, zero networking, and zero TUI code. Only when a video is visibly unoccluded does it spawn the ephemeral **`flash-r-video.exe`** (**266 KB**) helper—terminating it cleanly after 2 seconds of pause/occlusion so 100% of GPU driver DLLs return to **0 bytes**.
- **Static Images, Animated Images & Hardware Video**:
  - Static images (`PNG`, `JPG`, `WebP`, `BMP`) handed off natively via `IDesktopWallpaper` / `SPI_SETDESKWALLPAPER` (~0 MB extra RAM, 0% CPU, 0% GPU).
  - Animated images (`GIF`, `APNG`, Animated `WebP`) decoded **one frame at a time** (never caching full frame stacks in RAM).
  - Hardware-decoded video (`MP4`/`H.264`/`HEVC`/`AV1`, `WebM`/`VP9`, `MOV`, `MKV`, `M4V`, `AVI`, `WMV`) with waitable flip-model swapchain (`DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT`).
- **Windows 10 & Windows 11 24H2+ Native Desktop Integration**: Supports both classic sibling `WorkerW` and raised-desktop child `WorkerW` inside `Progman`, auto-recovers on `explorer.exe` restart (`TaskbarCreated`), and restores desktop icon `SysListView32` styles on exit.
- **Per-Monitor Smart Auto-Pause & Deep Sleep**: Independent `HMONITOR` occlusion, battery pause, lock-screen/RDP pause (`WTS_SESSION_LOCK` / `SHQueryUserNotificationState`), single-shot working-set trim, and exact playback timestamp (`pts`) resume.
- **Multi-Monitor Layouts & Aspect-Ratio Scaling**: `span`, `per-monitor`, and `clone` modes with `cover`, `contain`, `stretch`, and `center` scaling.
- **Electric Amber TUI & Scriptable CLI**: Keyboard-driven terminal UI (`↑↓`/`WS`, `Enter`/`Space`, `Esc`/`Q`, case-insensitive hotkeys, UTF-8 search, TrueColor half-block image & live video previews) plus full `clap` CLI subcommands, `--json`, and shell completions.
- **Online Providers & Local Library**: MoeWalls, Pexels API, Steam Workshop (local `431960` playable media + public preview MP4 + `project.json` folder import; no `.pkg` or DRM bypass), and custom JSON catalogs.
- **Hardened Release Builds**: Native x64 machine code (not .NET/Java IL), `lto = "fat"`, `strip = "symbols"`, `panic = "abort"`, no shipped `.pdb`, `DYNAMICBASE`/`NXCOMPAT`/`HIGHENTROPYVA`, dynamic source-path remapping, and SHA-256 verified updates.

---

## Architecture

```mermaid
flowchart TD
    CLI["flash-r.exe (CLI · TUI · Providers · Transcoder · Updater)"]
    Autostart["Windows Login (HKCU\\...\\Run -> FlashR)"]
    Engine["flash-r-engine.exe (Minimal Background Daemon)"]
    Static["IDesktopWallpaper / SPI_SETDESKWALLPAPER"]
    Anim["Single-Frame Streaming GIF / WebP / APNG"]
    Video["flash-r-video.exe (Ephemeral IMFSourceReader + NV12 VideoProcessorBlt)"]
    Desktop["Progman / WorkerW (Win10 & Win11 24H2+)"]

    CLI -->|"Named Pipe \\\\.\\pipe\\FlashR_IPC"| Engine
    Autostart --> Engine
    Engine --> Static
    Engine --> Anim
    Engine --> Video
    Static --> Desktop
    Anim --> Desktop
    Video --> Desktop
```

---

## Benchmarks

Benchmarks are measured reproducibly with [`scripts/bench.ps1`](scripts/bench.ps1) separating **Private Bytes** (Rust heap/private allocations) from **Total Working Set** (which also includes OS and GPU driver DLLs mapped by Windows Media Foundation).

Measured on **Windows 11 Build 26300 (26H2)** · 20 logical cores · 15 GB RAM · Intel(R) UHD Graphics 770 (integrated) using [`scripts/bench.ps1`](scripts/bench.ps1) (reporting **Task Manager Private Working Set**):

| Mode | TaskMgr Private WS | Total WS | Commit | Disk | CPU | GPU (Decode / Proc / 3D) |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **Paused / Maximized / Fullscreen (`flash-r-engine`)** | **0.20 MB** | **0.78 MB** | **1.73 MB** | **0 MB/s** | **0%** | **0% / 0% / 0%** (`flash-r-video` exited!) |
| **Active `1080p30` `White Dragon` (`3.56 MB` opt.)** | **0.40 + 6.42 MB** *(**6.82 MB total!**)* | **2.17 + 11.61 MB** | 1.83 + 126.3 MB | **0.28 MB/s** | **0.11%** | **1.66% / 1.83% / 0%** |
| **Before Trim/TUI Auto-Opt: Raw `White Dragon` (`24.77 MB`)** | 0.6 + 73.0 MB *(77.5 MB w/ TUI)* | — | — | 1.4 MB/s | 0.2% | — |
| **Before Split: Raw 4K `Dark Night Flowers` (`64.8 MB`)** | **305.0 MB** *(peak)* | — | — | **6.1 MB/s** | 0.3% | **19.2% / 10.8% / 0%** (steady) |
| **Animated GIF (streaming)** | **~2.0 MB** | 12.47 MB | — | 0 MB/s | **0.02%** | **0% / 0% / 0%** |

> *Architecture Win:* Splitting video into the ephemeral `flash-r-video.exe` helper (direct `IMFSourceReader` + NV12 `ID3D11VideoProcessorBlt`, **no `MFMediaEngine.dll`**), auto-optimizing across **both CLI and TUI** (`24.77 MB → 3.56 MB` / `64.8 MB → 5.08 MB`), and threshold-based cold-page trimming dropped active full-`1080p30` Task Manager RAM from **`305.0 MB → 6.82 MB` (44.7× lower!)** and paused/app-open RAM to **`0.20 MB`**.

---

## Quick Start

### Launch Interactive TUI

```powershell
flash-r
```

### Keybindings

| Key | Action |
| :--- | :--- |
| `↑` / `↓` or `W` / `S` | Move selection |
| `Enter` / `Space` | Select / apply / toggle |
| `Esc` / `Q` | Back / cancel / quit |
| `←` / `→` or `A` / `D` | Switch category or provider |
| `P` | Switch provider (MoeWalls / Pexels / Steam / Catalog) |
| `/` | Search |
| `R` | Refresh |
| `X` | Delete (with confirmation) |

### CLI Examples

```powershell
flash-r set "C:\wallpapers\scene.mp4" --mode span --scaling cover
flash-r set "C:\wallpapers\bg.png" --monitor "\\.\DISPLAY1"
flash-r pause
flash-r resume
flash-r mute
flash-r volume 40
flash-r speed 1.0
flash-r status --json
flash-r monitors --json
flash-r list --kind video
flash-r import "C:\downloads\my-wallpaper-folder"
flash-r optimize "C:\wallpapers\4k.mp4" --height 1080
flash-r browse moewalls --category anime --limit 12
flash-r search pexels "night city" --limit 10
flash-r autostart on
flash-r hardware --json
flash-r doctor
flash-r update check
flash-r completions powershell > flash-r.ps1
```

---

## Hybrid Storage Layout

- **Portable mode** (`portable.flag` beside `flash-r.exe` or `--portable`): stores `config.json`, `library.json`, `wallpapers\`, `cache\`, and `logs\` next to the executable.
- **Installed mode**: config & library in `%APPDATA%\Flash-R\`; wallpapers, cache & rotating logs in `%LOCALAPPDATA%\Flash-R\`.

---

## Installation & Building from Source

### Release Packages

- **`Flash-R-Installer.exe`** — interactive terminal installer & clean self-deleting uninstaller (`--uninstall` / `-u`)
- **`flash-r-portable.zip`** — standalone portable archive containing `flash-r.exe`, `flash-r-engine.exe`, and `portable.flag`

### Build & Package

```powershell
cargo test --workspace
pwsh -NoProfile -ExecutionPolicy Bypass -File scripts\package_release.ps1
```

---

## Repository Stats & Activity

<p align="center">
  <img src="https://github-readme-stats.vercel.app/api?username=jahid-ekbal&show_icons=true&theme=tokyonight&hide_border=true" alt="GitHub Stats" height="165">
</p>

<p align="center">
  <a href="https://star-history.com/#jahid-ekbal/flash-r&Date">
    <img src="https://api.star-history.com/svg?repos=jahid-ekbal/flash-r&type=Date" alt="Star History Chart" width="680">
  </a>
</p>

<p align="center">
  <img src="https://github-readme-activity-graph.vercel.app/graph?username=jahid-ekbal&theme=tokyo-night&hide_border=true" alt="Contribution Activity Graph" width="680">
</p>

---

## Content Credits & Removal Requests

All artwork and videos accessed from third-party catalogs (such as MoeWalls, Pexels, or Steam Workshop) remain the property of their respective creators and platforms. `Flash-R` is an independent client and does not host third-party media. To request removal or update any catalog reference, please open an issue at [github.com/jahid-ekbal/flash-r/issues](https://github.com/jahid-ekbal/flash-r/issues).

---

## License

Licensed under the [Apache License, Version 2.0](LICENSE). Copyright © 2026 Flash-R Contributors.
