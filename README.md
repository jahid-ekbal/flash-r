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

- **Three-Binary Ultra-Light Architecture**: `flash-r-engine.exe` (**0.23–0.60 MB** TaskMgr Private WS) contains zero D3D11, zero Media Foundation, zero networking, and zero TUI code. Only when a video is visibly unoccluded does it spawn the ephemeral **`flash-r-video.exe`** helper—terminating it cleanly after 2 seconds of pause/occlusion so GPU driver DLLs return to **0 bytes**.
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

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/architecture-dark.svg">
    <img src="assets/architecture-light.svg" alt="Flash-R architecture: flash-r CLI/TUI/autostart triggers the 0.3 MB engine daemon, smart-gate pause/sleep routes to static wallpaper, single-frame animated loop, or ephemeral NV12 D3D11 video helper, rendering to the Progman/WorkerW desktop pane" width="824">
  </picture>
</p>

> `flash-r` (`CLI` · `TUI` · `HKCU\...\Run` autostart) communicates over Named Pipe `\\.\pipe\FlashR_IPC` with `flash-r-engine.exe` (**0.23–0.60 MB**). `smart-gate` checks occlusion, battery, and lock/RDP state before routing to `IDesktopWallpaper` (static), single-frame streaming (`GIF`/`WebP`/`APNG`), or the ephemeral `flash-r-video.exe` (`NV12` `ID3D11VideoProcessorBlt`) helper—terminating the helper after 2 seconds of pause/sleep.

---

## Quality & RAM Profiles (`flash-r profiles` / `flash-r profile <name>`)

Every profile displays its expected Task Manager **Active RAM** and **Idle RAM** right beside the name in both the CLI and interactive TUI (**Settings → Quality & RAM Profile**). Switching profiles encodes atomically to `<stem>.opt.tmp.mp4`, replaces a single `<stem>.opt.mp4` verified by `<stem>.opt.meta.json`, and **never deletes your original source file**.

| Profile | Resolution / FPS | Mode / Bitrate | Measured Active RAM *(TaskMgr)* | Idle / Paused |
| :--- | :--- | :--- | :--- | :--- |
| **`static`** | Native PNG poster | `IDesktopWallpaper` (no video helper) | **`0.23 MB`** *(0% GPU)* | **`0.20–0.45 MB`** |
| **`360p25`** | `640×360` @ `25 FPS` | `0.8 Mbps` H.264 Main | **`6.46–7.23 MB`** | **`0.20–0.45 MB`** |
| **`480p25`** | `854×480` @ `25 FPS` | `1.5 Mbps` H.264 Main | **`5.94 MB`** | **`0.20–0.45 MB`** |
| **`720p30`** | `1280×720` @ `30 FPS` | `3.5 Mbps` H.264 Main | **`7.12–7.16 MB`** | **`0.20–0.45 MB`** |
| **`1080p30`** *(Default)* | `1920×1080` @ `30 FPS` | `10 Mbps` High *(orig if ≤12 Mbps)* | **`7.17–8.29 MB`** | **`0.20–0.45 MB`** |
| **`1080p60`** | `1920×1080` @ `60 FPS` | `14 Mbps` High *(orig if ≤16 Mbps)* | **`7.05–7.79 MB`** | **`0.20–0.45 MB`** |
| **`2k30`** | `2560×1440` @ `30 FPS` | `16 Mbps` High *(orig if ≤18 Mbps)* | **`7.15–7.73 MB`** | **`0.20–0.45 MB`** |
| **`4k30`** | `3840×2160` @ `30 FPS` | `26 Mbps` High *(orig if ≤28 Mbps)* | **`8.32–8.54 MB`** *(~305 MB Commit)* | **`0.20–0.45 MB`** |
| **`original`** | Untouched source | Zero re-encoding | **`7.03 MB`** *(1080p)* / **`24.19 MB`** *(4K)* | **`0.20–0.45 MB`** |

---

## Benchmarks

Benchmarks are measured reproducibly with [`scripts/bench.ps1`](scripts/bench.ps1) reporting **Task Manager Private Working Set** (`WorkingSetPrivate`, plus Total WS and Commit for full transparency).

### Test Machine Specs

| Component | Spec |
| :--- | :--- |
| **OS** | Windows 11 Build `26300` (`26H2`, `UBR 10253`) *(registry `ProductName`: `Windows 10 Pro`)* |
| **CPU** | 20 logical cores |
| **RAM** | 15 GB |
| **GPU** | Intel(R) UHD Graphics 770 (integrated, `128 MB` dedicated / shared system RAM) |
| **Hardware Codecs** | `H.264: true` · `HEVC: true` · `VP9: true` · `AV1: true` |
| **Display** | `1920×1080` @ `96 DPI` |

### All 9 Profiles — `White Dragon` (`24.77 MB` 1080p source) & Idle

| Profile / State | Active File | Switch Time | TaskMgr Private WS *(Eng + Vid)* | Total WS | Commit *(Eng + Vid)* | Disk | CPU | GPU *(Dec / Proc / 3D)* |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| **`static`** *(PNG poster)* | `1.56 MB` | `1.00 s` | **`0.23 MB`** *(helper off)* | `0.73 MB` | `2.12 MB` | **`0 MB/s`** | **`0%`** | **`0% / 0% / 0%`** |
| **Paused / Deep Sleep** *(after 2s)* | — | — | **`0.20–0.45 MB`** *(helper off)* | `0.72–0.99 MB` | `~2.1 MB` | **`0 MB/s`** | **`0%`** | **`0% / 0% / 0%`** |
| **`360p25`** | `2.06 MB` | `2.68 s` | **`6.46 MB`** *(`0.40 + 6.06`)* | `12.66 MB` | `2.14 + 109.15 MB` | `0.31 MB/s` | `0.15%` | `0.90% / 1.55% / 0%` |
| **`480p25`** | `3.85 MB` | `2.75 s` *(0.50 s cached)* | **`5.94 MB`** *(`0.30 + 5.64`)* | `12.22 MB` | `1.89 + 107.74 MB` | `0.32 MB/s` | `0.08%` | `1.06% / 0% / 0%` |
| **`720p30`** | `8.91 MB` | `2.99 s` | **`7.16 MB`** *(`0.40 + 6.76`)* | `13.82 MB` | `1.80 + 126.53 MB` | `0.62 MB/s` | `0.21%` | `1.69% / 1.85% / 0%` |
| **`1080p30`** *(Default, untouched)* | `24.77 MB` | `0.58 s` | **`7.17 MB`** *(`0.41 + 6.76`)* | `13.62 MB` | `2.04 + 164.06 MB` | **`0 MB/s`** | `0.18%` | `6.51% / 2.88% / 0%` |
| **`1080p60`** *(passthrough)* | `24.77 MB` | `0.57 s` | **`7.05 MB`** *(`0.41 + 6.64`)* | `12.88 MB` | `2.04 + 164.40 MB` | **`0 MB/s`** | `0.22%` | `6.37% / 4.54% / 0%` |
| **`2k30`** *(passthrough)* | `24.77 MB` | `0.57 s` | **`7.15 MB`** *(`0.60 + 6.55`)* | `13.51 MB` | `2.01 + 163.96 MB` | **`0 MB/s`** | `0.15%` | `6.43% / 2.98% / 0%` |
| **`original`** *(untouched)* | `24.77 MB` | `0.39 s` | **`7.03 MB`** *(`0.41 + 6.62`)* | `12.93 MB` | `1.98 + 164.45 MB` | **`0 MB/s`** | `0.20%` | `6.59% / 2.79% / 0%` |

### Native 4K Source Scaling — `Dark Night Flowers` (`64.80 MB` 3840×2160 source)

| Profile | Active File | Switch Time | TaskMgr Private WS *(Eng + Vid)* | Total WS | Commit *(Eng + Vid)* | Disk | CPU | GPU *(Dec / Proc / 3D)* |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| **`1080p30`** | `16.96 MB` | `0.55 s` *(cached)* | **`8.29 MB`** *(`0.34 + 7.95`)* | `15.30 MB` | `1.84 + 157.94 MB` | `1.24 MB/s` | `0.15%` | `2.83% / 2.48% / 0%` |
| **`1080p60`** | `23.71 MB` | `8.98 s` | **`7.79 MB`** *(`0.34 + 7.45`)* | `14.19 MB` | `1.84 + 161.08 MB` | `1.73 MB/s` | `0.37%` | `5.16% / 4.85% / 0%` |
| **`2k30`** | `27.09 MB` | `8.18 s` | **`7.73 MB`** *(`0.36 + 7.37`)* | `14.23 MB` | `1.83 + 191.79 MB` | `2.02 MB/s` | `0.13%` | `4.42% / 3.62% / 0%` |
| **`4k30`** | `44.04 MB` | `7.21 s` | **`8.32 MB`** *(`0.34 + 7.98`)* | `15.05 MB` | `1.80 + 304.85 MB` | `3.45 MB/s` | `0.12%` | `9.06% / 7.65% / 0%` |
| **`original`** *(raw 4K)* | `64.80 MB` | `0.60 s` | **`24.19 MB`** *(`0.34 + 23.85`)* | `30.44 MB` | `1.80 + 344.67 MB` | `14.85 MB/s` | `0.29%` | `21.35% / 9.34% / 0%` |
| **Before Optimization** *(legacy `MFMediaEngine`)* | `64.80 MB` | — | **`305.0 MB`** *(peak)* | — | — | `6.1 MB/s` | `0.30%` | `19.2% / 10.8% / 0%` |

> **Note on `Private WS` vs `Commit`:** Task Manager's *Memory* column displays `WorkingSetPrivate` (`6–8.5 MB` active on 360p–4K transcoded video; `0.2–0.45 MB` paused/static). Virtual `Commit` (`108–345 MB`) reflects Windows Media Foundation and Intel GPU driver surfaces reserved during active playback; all of it is returned to **0 bytes** when `flash-r-video.exe` exits during deep sleep.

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
flash-r profiles
flash-r profile 1080p30
flash-r profile 2k30
flash-r profile static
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

- **`Flash-R-Installer.exe`** — **100% standalone offline installer** (all 3 static-CRT binaries embedded inside, zero internet or Visual C++ Redistributable required) & clean self-deleting uninstaller (`--uninstall` / `-u`)
- **`flash-r-portable.zip`** — standalone portable archive containing static-CRT `flash-r.exe`, `flash-r-engine.exe`, `flash-r-video.exe`, and `portable.flag`

> **Zero External Dependencies:** Release binaries are compiled with `+crt-static` (no `VCRUNTIME140.dll`, `MSVCP140.dll`, or `api-ms-win-crt-*.dll` needed). The installer creates shortcuts natively via COM `IShellLinkW` and stops running instances via Win32 ToolHelp32—no PowerShell or `taskkill` required.

### Prerequisites (Build from Source)

- Windows 10 or Windows 11 (x64)
- [Rust toolchain](https://rustup.rs/) (`rustc` / `cargo`, MSVC target)
- Visual Studio C++ Build Tools (x64) + Windows 10/11 SDK (`rc.exe`)
- PowerShell 7 (`pwsh`) for the release packaging & benchmark scripts

### Clone, Test, Build & Package

```powershell
# 1. Clone the repository
git clone https://github.com/jahid-ekbal/flash-r.git
cd flash-r

# 2. Run all unit tests
cargo test --workspace

# 3. Build optimized release binaries
cargo build --workspace --release

# 4. Build hardened release packages into dist\
pwsh -NoProfile -ExecutionPolicy Bypass -File scripts\package_release.ps1
```

### Install or Run Portable

```powershell
# Silent install with Windows login autostart enabled
.\dist\Flash-R-Installer.exe --yes --autostart

# Clean uninstall (add --wipe-data to remove config, cache & wallpapers)
& "$env:LOCALAPPDATA\Programs\Flash-R\uninstall.exe" --uninstall --yes --wipe-data

# Portable mode (extract zip anywhere and run)
Expand-Archive .\dist\flash-r-portable.zip -DestinationPath .\Flash-R-Portable
.\Flash-R-Portable\flash-r.exe
```

### Reproduce Benchmarks

```powershell
pwsh -NoProfile -ExecutionPolicy Bypass -File scripts\bench.ps1 -Seconds 6 -Label "1080p30"
```

---

## Repository Stats & Activity

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://github-profile-summary-cards.vercel.app/api/cards/stats?username=jahid-ekbal&theme=github_dark">
    <img src="https://github-profile-summary-cards.vercel.app/api/cards/stats?username=jahid-ekbal&theme=github" alt="GitHub Stats" height="175">
  </picture>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://github-readme-streak-stats.herokuapp.com/?user=jahid-ekbal&theme=github-dark-blue&hide_border=true">
    <img src="https://github-readme-streak-stats.herokuapp.com/?user=jahid-ekbal&theme=default&hide_border=true" alt="GitHub Streak Stats" height="175">
  </picture>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://github-profile-summary-cards.vercel.app/api/cards/profile-details?username=jahid-ekbal&theme=github_dark">
    <img src="https://github-profile-summary-cards.vercel.app/api/cards/profile-details?username=jahid-ekbal&theme=github" alt="Contribution Activity Graph" width="700">
  </picture>
</p>

<p align="center">
  <a href="https://star-history.com/#jahid-ekbal/flash-r&Date">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=jahid-ekbal/flash-r&type=Date&theme=dark">
      <img src="https://api.star-history.com/svg?repos=jahid-ekbal/flash-r&type=Date" alt="Star History Chart" width="680">
    </picture>
  </a>
</p>

---

## Content Credits & Removal Requests

All artwork and videos accessed from third-party catalogs (such as MoeWalls, Pexels, or Steam Workshop) remain the property of their respective creators and platforms. `Flash-R` is an independent client and does not host third-party media. To request removal or update any catalog reference, please open an issue at [github.com/jahid-ekbal/flash-r/issues](https://github.com/jahid-ekbal/flash-r/issues).

---

## License

Licensed under the [Apache License, Version 2.0](LICENSE). Copyright © 2026 Flash-R Contributors.
