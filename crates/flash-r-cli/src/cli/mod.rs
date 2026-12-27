use crate::doctor::run_doctor;
use crate::net::http::HttpClient;
use crate::net::updater::{apply_update, check_for_update};
use crate::providers::{ProviderKind, list_from_provider, resolve_provider_item};
use crate::transcode::{
    find_original_source, optimize_video, resolve_media_for_profile,
    resolve_media_for_profile_checked,
};
use clap::{CommandFactory, Parser, Subcommand, ValueEnum};
use clap_complete::{Shell, generate};
use flash_r_common::autostart;
use flash_r_common::config::{Config, LayoutMode, QualityProfile};
use flash_r_common::hardware::detect_hardware;
use flash_r_common::ipc::{
    IpcRequest, is_engine_running, reload_or_start, send_request, spawn_engine, stop_engine,
};
use flash_r_common::library::{LibraryFile, delete_entry, import_path};
use flash_r_common::media_types::{MediaKind, ScalingMode};
use flash_r_common::monitors::enumerate_monitors;
use flash_r_common::paths::{AppPaths, sanitize_slug};
use serde::Serialize;
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(
    name = "flash-r",
    version,
    about = "Flash-R — Ultra-light native Windows live wallpaper engine"
)]
pub struct Cli {
    /// Force portable data layout (<exeDir>\)
    #[arg(long, global = true)]
    pub portable: bool,

    /// Emit machine-readable JSON output
    #[arg(long, global = true)]
    pub json: bool,

    /// Compatibility flag: launch headless background renderer engine
    #[arg(long, hide = true)]
    pub render: bool,

    /// Compatibility flag: autostart entry point (launches background engine)
    #[arg(long, hide = true)]
    pub startup: bool,

    /// Compatibility flag: optimize current configured wallpaper
    #[arg(long, hide = true)]
    pub optimize: bool,

    #[command(subcommand)]
    pub command: Option<Commands>,
}

#[derive(Subcommand, Debug)]
pub enum Commands {
    /// Apply a local wallpaper path or library ID
    #[command(visible_alias = "apply")]
    Set {
        target: String,
        #[arg(long)]
        monitor: Option<String>,
        #[arg(long)]
        mode: Option<String>,
        #[arg(long)]
        scaling: Option<String>,
    },
    /// Start background wallpaper engine
    Start,
    /// Stop background wallpaper engine
    Stop,
    /// Restart / reload background wallpaper engine
    Restart,
    /// Pause active playback
    Pause {
        #[arg(long)]
        monitor: Option<String>,
    },
    /// Resume paused playback
    Resume {
        #[arg(long)]
        monitor: Option<String>,
    },
    /// Toggle pause/resume
    Toggle {
        #[arg(long)]
        monitor: Option<String>,
    },
    /// Mute audio
    Mute,
    /// Unmute audio
    Unmute,
    /// Set volume (0..100)
    Volume { value: u32 },
    /// Set playback speed (0.25..4.0)
    Speed { value: f64 },
    /// Show running engine status and live RAM metrics
    Status,
    /// List connected monitors and assignments
    Monitors,
    /// List local library wallpapers
    List {
        #[arg(long)]
        kind: Option<String>,
    },
    /// Import a media file or project.json folder
    Import { path: PathBuf },
    /// Export a library wallpaper copy
    Export { id: String, dest: PathBuf },
    /// Delete a local library wallpaper
    Delete {
        id: String,
        #[arg(short, long)]
        yes: bool,
    },
    /// Optimize a video to .opt.mp4 via Media Foundation
    Optimize {
        target: String,
        #[arg(long, default_value_t = 1080)]
        height: u32,
    },
    /// Browse wallpapers from an online provider
    Browse {
        #[arg(default_value = "moewalls")]
        source: String,
        #[arg(long, default_value = "")]
        category: String,
        #[arg(long, default_value_t = 12)]
        limit: usize,
    },
    /// Search wallpapers from an online provider
    Search {
        source: String,
        query: String,
        #[arg(long, default_value_t = 12)]
        limit: usize,
    },
    /// Download and register an item by query/ID from a provider
    Download {
        source: String,
        query: String,
    },
    /// Manage configuration values
    Config {
        #[command(subcommand)]
        action: ConfigAction,
    },
    /// Manage Windows login autostart
    Autostart {
        #[arg(value_enum)]
        action: AutostartAction,
    },
    /// List all 9 quality profiles with expected Active/Idle RAM brackets
    Profiles,
    /// Switch active quality profile (re-generates .opt.mp4 or poster from original)
    Profile { name: String },
    /// Show detected hardware, GPU VRAM, and codec support
    Hardware,
    /// Check or apply SHA-256 verified updates
    Update {
        #[arg(value_enum)]
        action: UpdateAction,
    },
    /// Diagnose desktop layer, codecs, IPC, and memory
    Doctor,
    /// Generate shell completion script
    Completions { shell: Shell },
}

#[derive(Subcommand, Debug)]
pub enum ConfigAction {
    Get { key: Option<String> },
    Set { key: String, value: String },
    Reset,
}

#[derive(ValueEnum, Clone, Debug)]
pub enum AutostartAction {
    On,
    Off,
    Status,
}

#[derive(ValueEnum, Clone, Debug)]
pub enum UpdateAction {
    Check,
    Apply,
}

fn emit<T: Serialize>(json_mode: bool, value: &T, human: &str) {
    if json_mode {
        println!("{}", serde_json::to_string_pretty(value).unwrap_or_else(|_| "{}".into()));
    } else {
        println!("{human}");
    }
}

pub fn dispatch(cli: Cli, paths: &AppPaths) -> Result<(), String> {
    if cli.render || cli.startup {
        return spawn_engine(paths);
    }
    if cli.optimize {
        let cfg = Config::load(paths);
        if cfg.current_media_path.is_empty() {
            return Err("No active wallpaper configured to optimize.".to_string());
        }
        return run_optimize_cmd(paths, &cfg.current_media_path, 1080, cli.json);
    }

    let Some(cmd) = cli.command else {
        return Ok(());
    };

    match cmd {
        Commands::Set { target, monitor, mode, scaling } => {
            let mut cfg = Config::load(paths);
            let mut media_path = resolve_target_path(paths, &target)?;
            if matches!(flash_r_common::media_types::classify_media_file(std::path::Path::new(&media_path)), Some(MediaKind::Video)) {
                media_path = resolve_media_for_profile(
                    std::path::Path::new(&media_path),
                    cfg.profile,
                    cfg.mute_by_default,
                    |_| {},
                )
                .to_string_lossy()
                .to_string();
            }
            if let Some(m) = mode {
                cfg.mode = LayoutMode::parse(&m).ok_or("Invalid mode (span|per-monitor|clone)")?;
            }
            if let Some(s) = scaling {
                cfg.scaling = ScalingMode::parse(&s).ok_or("Invalid scaling (cover|contain|stretch|center)")?;
            }
            if let Some(mon_id) = monitor {
                cfg.monitors.insert(mon_id, media_path.clone());
                cfg.mode = LayoutMode::PerMonitor;
            } else {
                cfg.current_media_path = media_path.clone();
                cfg.current_wallpaper_id = sanitize_slug(
                    std::path::Path::new(&media_path)
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("wallpaper"),
                );
            }
            cfg.save(paths).map_err(|e| e.to_string())?;
            reload_or_start(paths)?;
            emit(cli.json, &serde_json::json!({"ok": true, "path": media_path}), &format!("Applied: {media_path}"));
        }
        Commands::Start => {
            spawn_engine(paths)?;
            emit(cli.json, &serde_json::json!({"ok": true, "running": is_engine_running()}), "Engine started.");
        }
        Commands::Stop => {
            let stopped = stop_engine();
            emit(cli.json, &serde_json::json!({"ok": stopped}), if stopped { "Engine stopped." } else { "Engine stop timed out." });
        }
        Commands::Restart => {
            reload_or_start(paths)?;
            emit(cli.json, &serde_json::json!({"ok": true}), "Engine reloaded.");
        }
        Commands::Pause { monitor } => {
            let resp = send_request(&IpcRequest::Pause { monitor })?;
            emit(cli.json, &resp, &resp.message);
        }
        Commands::Resume { monitor } => {
            let resp = send_request(&IpcRequest::Resume { monitor })?;
            emit(cli.json, &resp, &resp.message);
        }
        Commands::Toggle { monitor } => {
            let resp = send_request(&IpcRequest::Toggle { monitor })?;
            emit(cli.json, &resp, &resp.message);
        }
        Commands::Mute => {
            let mut cfg = Config::load(paths);
            cfg.mute_by_default = true;
            cfg.save(paths).map_err(|e| e.to_string())?;
            let msg = if is_engine_running() {
                send_request(&IpcRequest::SetMute { muted: true })?.message
            } else {
                "muted (saved)".to_string()
            };
            emit(cli.json, &serde_json::json!({"ok": true, "muted": true}), &msg);
        }
        Commands::Unmute => {
            let mut cfg = Config::load(paths);
            cfg.mute_by_default = false;
            cfg.save(paths).map_err(|e| e.to_string())?;
            let msg = if is_engine_running() {
                send_request(&IpcRequest::SetMute { muted: false })?.message
            } else {
                "unmuted (saved)".to_string()
            };
            emit(cli.json, &serde_json::json!({"ok": true, "muted": false}), &msg);
        }
        Commands::Volume { value } => {
            let vol = (value.min(100) as f32) / 100.0;
            let mut cfg = Config::load(paths);
            cfg.volume = vol;
            cfg.save(paths).map_err(|e| e.to_string())?;
            if is_engine_running() {
                let _ = send_request(&IpcRequest::SetVolume { volume: vol });
            }
            emit(cli.json, &serde_json::json!({"ok": true, "volume": value.min(100)}), &format!("Volume set to {}%", value.min(100)));
        }
        Commands::Speed { value } => {
            let clamped = value.clamp(0.25, 4.0);
            let mut cfg = Config::load(paths);
            cfg.playback_speed = clamped;
            cfg.save(paths).map_err(|e| e.to_string())?;
            if is_engine_running() {
                let _ = send_request(&IpcRequest::SetSpeed { speed: clamped });
            }
            emit(cli.json, &serde_json::json!({"ok": true, "speed": clamped}), &format!("Speed set to {clamped:.2}x"));
        }
        Commands::Status => {
            if is_engine_running() {
                let resp = send_request(&IpcRequest::Status)?;
                let human = if let Some(ref st) = resp.status {
                    format!(
                        "Running (PID {}) · Helpers: {:?} · Mode: {} · Scaling: {} · Daemon Priv: {:.2} MB · WS: {:.2} MB · Monitors: {}",
                        st.pid,
                        st.helper_pids,
                        st.mode,
                        st.scaling,
                        st.private_bytes as f64 / (1024.0 * 1024.0),
                        st.working_set_bytes as f64 / (1024.0 * 1024.0),
                        st.monitors.len()
                    )
                } else {
                    "Running".to_string()
                };
                emit(cli.json, &resp, &human);
            } else {
                emit(cli.json, &serde_json::json!({"ok": true, "running": false}), "Engine is stopped.");
            }
        }
        Commands::Monitors => {
            let cfg = Config::load(paths);
            let mons = enumerate_monitors();
            let mut text = String::new();
            for m in &mons {
                let assigned = cfg.monitors.get(&m.device).map(String::as_str).unwrap_or("-");
                text.push_str(&format!(
                    "#{} {} {}x{} @ {} DPI{} -> {}\n",
                    m.index, m.device, m.width(), m.height(), m.dpi, if m.primary { " (primary)" } else { "" }, assigned
                ));
            }
            emit(cli.json, &mons, text.trim_end());
        }
        Commands::List { kind } => {
            let lib = LibraryFile::load(paths);
            let mut items = lib.scan_combined(paths);
            if let Some(k) = kind {
                let kl = k.to_ascii_lowercase();
                items.retain(|e| e.kind.label() == kl);
            }
            let text = if items.is_empty() {
                "Library is empty.".to_string()
            } else {
                items
                    .iter()
                    .map(|w| format!("{} [{}] {} ({:.1} MB)", w.id, w.kind.label(), w.title, w.size_mb))
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            emit(cli.json, &items, &text);
        }
        Commands::Import { path } => {
            let entry = import_path(paths, &path)?;
            emit(cli.json, &entry, &format!("Imported '{}' as {}", entry.title, entry.id));
        }
        Commands::Export { id, dest } => {
            let p = resolve_target_path(paths, &id)?;
            std::fs::copy(&p, &dest).map_err(|e| e.to_string())?;
            emit(cli.json, &serde_json::json!({"ok": true, "dest": dest}), &format!("Exported to {}", dest.display()));
        }
        Commands::Delete { id, yes } => {
            if !yes && !cli.json {
                return Err("Refusing to delete without --yes.".to_string());
            }
            delete_entry(paths, &id)?;
            emit(cli.json, &serde_json::json!({"ok": true, "deleted": id}), &format!("Deleted {id}"));
        }
        Commands::Optimize { target, height } => {
            let p = resolve_target_path(paths, &target)?;
            run_optimize_cmd(paths, &p, height, cli.json)?;
        }
        Commands::Browse { source, category, limit } => {
            let kind = ProviderKind::parse(&source).ok_or("Unknown source (moewalls|pexels|steam|catalog)")?;
            let cfg = Config::load(paths);
            let list = list_from_provider(kind, &cfg, paths, &category, "", limit)?;
            let text = list
                .iter()
                .map(|w| format!("{} [{}] {} ({})", w.id, w.source, w.title, w.kind.label()))
                .collect::<Vec<_>>()
                .join("\n");
            emit(cli.json, &list, &text);
        }
        Commands::Search { source, query, limit } => {
            let kind = ProviderKind::parse(&source).ok_or("Unknown source (moewalls|pexels|steam|catalog)")?;
            let cfg = Config::load(paths);
            let list = list_from_provider(kind, &cfg, paths, "", &query, limit)?;
            let text = list
                .iter()
                .map(|w| format!("{} [{}] {}", w.id, w.source, w.title))
                .collect::<Vec<_>>()
                .join("\n");
            emit(cli.json, &list, &text);
        }
        Commands::Download { source, query } => {
            let kind = ProviderKind::parse(&source).ok_or("Unknown source (moewalls|pexels|steam|catalog)")?;
            let cfg = Config::load(paths);
            let mut chosen = find_download_candidate(kind, &cfg, paths, &query)?;
            resolve_provider_item(kind, &cfg, paths, &mut chosen)?;
            if chosen.local && !chosen.local_path.is_empty() {
                emit(cli.json, &chosen, &format!("Already local: {}", chosen.local_path));
            } else {
                let default_ext = match chosen.kind {
                    MediaKind::Image => "png",
                    MediaKind::Animated => "gif",
                    MediaKind::Video => "mp4",
                };
                let ext = crate::net::http::infer_media_ext(&chosen.download_url, default_ext);
                let headers = crate::net::http::provider_headers(&chosen.download_url);
                let dest = paths.wallpapers_dir.join(format!("{}.{}", sanitize_slug(&chosen.id), ext));
                let client = HttpClient::new()?;
                let bytes = client.download_file_with_headers(&chosen.download_url, &dest, &headers, |_, _| {})?;
                chosen.local = true;
                chosen.local_path = dest.to_string_lossy().to_string();
                chosen.size_mb = bytes as f64 / (1024.0 * 1024.0);
                let mut lib = LibraryFile::load(paths);
                lib.upsert(chosen.clone());
                lib.save(paths).map_err(|e| e.to_string())?;
                if chosen.kind == MediaKind::Video {
                    let _ = resolve_media_for_profile(
                        std::path::Path::new(&chosen.local_path),
                        cfg.profile,
                        cfg.mute_by_default,
                        |_| {},
                    );
                }
                emit(cli.json, &chosen, &format!("Downloaded '{}' ({:.1} MB)", chosen.title, chosen.size_mb));
            }
        }
        Commands::Config { action } => match action {
            ConfigAction::Get { key } => {
                let cfg = Config::load(paths);
                if let Some(k) = key {
                    let v = cfg.get_key(&k).ok_or_else(|| format!("Unknown key: {k}"))?;
                    emit(cli.json, &serde_json::json!({k: v}), &v);
                } else {
                    println!("{}", serde_json::to_string_pretty(&cfg).unwrap_or_default());
                }
            }
            ConfigAction::Set { key, value } => {
                let mut cfg = Config::load(paths);
                cfg.set_key(&key, &value)?;
                cfg.save(paths).map_err(|e| e.to_string())?;
                if is_engine_running() {
                    let k = key.to_ascii_lowercase().replace(['-', '_'], "");
                    let _ = match k.as_str() {
                        "autopausemode" => send_request(&IpcRequest::SetAutoPause { mode: cfg.auto_pause_mode }),
                        "mutebydefault" | "mute" => send_request(&IpcRequest::SetMute { muted: cfg.mute_by_default }),
                        "volume" => send_request(&IpcRequest::SetVolume { volume: cfg.volume }),
                        "playbackspeed" | "speed" => send_request(&IpcRequest::SetSpeed { speed: cfg.playback_speed }),
                        _ => send_request(&IpcRequest::Reload),
                    };
                }
                emit(cli.json, &serde_json::json!({"ok": true, "key": key, "value": value}), &format!("{key} = {value}"));
            }
            ConfigAction::Reset => {
                let mut cfg = Config::default();
                cfg.save(paths).map_err(|e| e.to_string())?;
                emit(cli.json, &serde_json::json!({"ok": true}), "Configuration reset to defaults.");
            }
        },
        Commands::Autostart { action } => match action {
            AutostartAction::On => {
                autostart::set_enabled(true, paths)?;
                emit(cli.json, &serde_json::json!({"ok": true, "enabled": true}), "Autostart enabled.");
            }
            AutostartAction::Off => {
                autostart::set_enabled(false, paths)?;
                emit(cli.json, &serde_json::json!({"ok": true, "enabled": false}), "Autostart disabled.");
            }
            AutostartAction::Status => {
                let en = autostart::is_enabled();
                let cmd = autostart::get_autostart_command().unwrap_or_default();
                emit(cli.json, &serde_json::json!({"enabled": en, "command": cmd}), &format!("Autostart: {} {}", if en { "enabled" } else { "disabled" }, cmd));
            }
        },
        Commands::Profiles => {
            let cfg = Config::load(paths);
            let list: Vec<serde_json::Value> = QualityProfile::ALL
                .iter()
                .map(|p| {
                    serde_json::json!({
                        "id": p.id(),
                        "label": p.label(),
                        "description": p.description(),
                        "ram_range": p.ram_range_label(),
                        "target_height": p.target_height(),
                        "target_fps": p.target_fps(),
                        "encode_bitrate_mbps": (p.encode_bitrate() as f64) / 1_000_000.0,
                        "active": *p == cfg.profile,
                    })
                })
                .collect();
            let text = QualityProfile::ALL
                .iter()
                .map(|p| {
                    let mark = if *p == cfg.profile { "❯" } else { " " };
                    format!("{mark} {:<9} {}  [{}]  — {}", p.id(), p.label(), p.ram_range_label(), p.description())
                })
                .collect::<Vec<_>>()
                .join("\n");
            emit(cli.json, &list, &text);
        }
        Commands::Profile { name } => {
            let prof = QualityProfile::parse(&name).ok_or_else(|| {
                "Unknown profile. Run `flash-r profiles` to see all 9 options.".to_string()
            })?;
            let mut cfg = Config::load(paths);
            cfg.profile = prof;
            if prof != QualityProfile::Static && prof != QualityProfile::Original {
                cfg.target_fps = prof.target_fps();
            }
            cfg.auto_optimize = prof != QualityProfile::Original;
            let was_running = is_engine_running();
            let mut updated_media = cfg.current_media_path.clone();
            if !cfg.current_media_path.is_empty() {
                let orig = find_original_source(std::path::Path::new(&cfg.current_media_path));
                if orig.exists()
                    && matches!(flash_r_common::media_types::classify_media_file(&orig), Some(MediaKind::Video))
                {
                    updated_media = resolve_media_for_profile_checked(&orig, prof, cfg.mute_by_default, |_| {})?
                        .to_string_lossy()
                        .to_string();
                    cfg.current_media_path = updated_media.clone();
                }
            }
            cfg.save(paths).map_err(|e| e.to_string())?;
            if was_running {
                let _ = reload_or_start(paths);
            }
            emit(
                cli.json,
                &serde_json::json!({
                    "ok": true,
                    "profile": prof.id(),
                    "ram_range": prof.ram_range_label(),
                    "media_path": updated_media,
                }),
                &format!("Profile set to {} [{}] -> {}", prof.id(), prof.ram_range_label(), updated_media),
            );
        }
        Commands::Hardware => {
            let hw = detect_hardware();
            let text = format!(
                "Tier: {} · Cores: {} · RAM: {} GB · GPU: {} ({} MB VRAM) · H264={} HEVC={} VP9={} AV1={}",
                hw.tier_label, hw.cores, hw.ram_gb, hw.gpu_name, hw.vram_mb, hw.codecs.h264, hw.codecs.hevc, hw.codecs.vp9, hw.codecs.av1
            );
            emit(cli.json, &hw, &text);
        }
        Commands::Update { action } => {
            let cfg = Config::load(paths);
            let info = check_for_update(&cfg.update_repo)?;
            match action {
                UpdateAction::Check => {
                    let msg = if info.update_available {
                        format!("Update available: v{} -> v{}", info.current_version, info.latest_version)
                    } else {
                        format!("Up to date (v{})", info.current_version)
                    };
                    emit(cli.json, &info, &msg);
                }
                UpdateAction::Apply => {
                    if !info.update_available {
                        emit(cli.json, &info, "Already up to date.");
                    } else {
                        apply_update(paths, &info, |_, _| {})?;
                        emit(cli.json, &serde_json::json!({"ok": true, "version": info.latest_version}), "Update installed cleanly.");
                    }
                }
            }
        }
        Commands::Doctor => {
            let rep = run_doctor(paths);
            let mut text = format!(
                "Portable: {} · Engine binary: {} · Running: {} · IPC: {} · Progman: {} · Autostart: {} · Monitors: {} · GPU: {} ({}) · Private: {:.2} MB · WS: {:.2} MB",
                rep.portable, rep.engine_binary_exists, rep.engine_running, rep.ipc_ok, rep.progman_present, rep.autostart_enabled, rep.monitor_count, rep.gpu_name, rep.hardware_tier, rep.private_mb, rep.working_set_mb
            );
            for w in &rep.warnings {
                text.push_str(&format!("\n  [!] {w}"));
            }
            emit(cli.json, &rep, &text);
        }
        Commands::Completions { shell } => {
            let mut cmd = Cli::command();
            generate(shell, &mut cmd, "flash-r", &mut std::io::stdout());
        }
    }
    Ok(())
}

fn find_download_candidate(
    kind: ProviderKind,
    cfg: &Config,
    paths: &AppPaths,
    query: &str,
) -> Result<flash_r_common::library::WallpaperEntry, String> {
    let q = query.trim();
    // Handle direct Steam Workshop ID (`sw-12345`) or URL.
    if kind == ProviderKind::Steam {
        if let Some(digits) = q.strip_prefix("sw-").filter(|d| !d.is_empty() && d.chars().all(|c| c.is_ascii_digit())) {
            return Ok(flash_r_common::library::WallpaperEntry {
                id: format!("sw-{digits}"),
                title: format!("Workshop #{digits}"),
                author: "Steam Workshop".to_string(),
                kind: MediaKind::Video,
                source: "steam".to_string(),
                local: false,
                local_path: String::new(),
                preview_url: String::new(),
                preview_video_url: String::new(),
                download_url: format!("https://steamcommunity.com/sharedfiles/filedetails/?id={digits}"),
                resolution: String::new(),
                size_mb: 0.0,
                tags: vec!["steam".to_string()],
            });
        }
    }
    // Handle direct MoeWalls ID (`mw-slug`) or full URL by searching cleaned slug tokens first.
    let search_terms = if kind == ProviderKind::MoeWalls && q.starts_with("mw-") {
        q.trim_start_matches("mw-").replace('-', " ")
    } else if q.starts_with("http://") || q.starts_with("https://") {
        return Ok(flash_r_common::library::WallpaperEntry {
            id: sanitize_slug(q.rsplit('/').next().unwrap_or("wallpaper")),
            title: sanitize_slug(q.rsplit('/').next().unwrap_or("wallpaper")),
            author: kind.label().to_string(),
            kind: MediaKind::Video,
            source: kind.label().to_ascii_lowercase(),
            local: false,
            local_path: String::new(),
            preview_url: String::new(),
            preview_video_url: String::new(),
            download_url: q.to_string(),
            resolution: String::new(),
            size_mb: 0.0,
            tags: Vec::new(),
        });
    } else {
        q.to_string()
    };

    let mut list = list_from_provider(kind, cfg, paths, "", &search_terms, 24)?;
    let ql = q.to_ascii_lowercase();
    let stl = search_terms.to_ascii_lowercase();
    if let Some(found) = list
        .drain(..)
        .find(|w| w.id.eq_ignore_ascii_case(q) || w.title.to_ascii_lowercase().contains(&ql) || w.title.to_ascii_lowercase().contains(&stl))
    {
        return Ok(found);
    }
    Err(format!("No match found for '{query}' in {}", kind.label()))
}

fn resolve_target_path(paths: &AppPaths, target: &str) -> Result<String, String> {
    let p = std::path::Path::new(target);
    if p.exists() {
        let abs = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        let s = abs.to_string_lossy().to_string();
        return Ok(s.strip_prefix("\\\\?\\").unwrap_or(&s).to_string());
    }
    let lib = LibraryFile::load(paths).scan_combined(paths);
    if let Some(found) = lib.into_iter().find(|e| e.id.eq_ignore_ascii_case(target)) {
        return Ok(found.local_path);
    }
    Err(format!("Wallpaper path or ID not found: {target}"))
}

fn run_optimize_cmd(paths: &AppPaths, input: &str, height: u32, json: bool) -> Result<(), String> {
    let res = optimize_video(std::path::Path::new(input), height, |_| {})?;
    let mut cfg = Config::load(paths);
    let out_s = res.output_path.to_string_lossy().to_string();
    cfg.replace_media_path(input, &out_s);
    cfg.save(paths).map_err(|e| e.to_string())?;
    let _ = reload_or_start(paths);
    emit(
        json,
        &serde_json::json!({
            "ok": true,
            "output": out_s,
            "in": [res.in_width, res.in_height],
            "out": [res.out_width, res.out_height],
            "size_mb": res.size_mb,
            "audio_preserved": res.audio_preserved
        }),
        &format!(
            "Optimized {}x{} -> {}x{} ({:.1} MB, audio_kept={}): {}",
            res.in_width, res.in_height, res.out_width, res.out_height, res.size_mb, res.audio_preserved, out_s
        ),
    );
    let _ = MediaKind::Video;
    Ok(())
}
