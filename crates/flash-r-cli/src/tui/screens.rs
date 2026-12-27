use crate::doctor::run_doctor;
use crate::net::http::HttpClient;
use crate::net::updater::{UpdateInfo, apply_update, check_for_update};
use crate::providers::{
    MOEWALLS_CATEGORIES, ProviderKind, list_from_provider, resolve_provider_item,
};
use crate::transcode::{
    find_original_source, optimize_video, resolve_media_for_profile,
    resolve_media_for_profile_checked,
};
use crate::tui::dialogs::{
    confirm, draw_progress, open_media_dialog, prompt_text, save_media_dialog, show_message,
};
use crate::tui::menu::{MenuItem, MenuOutcome, run_menu};
use crate::tui::preview::preview_entry;
use crate::tui::terminal::TerminalGuard;
use crate::tui::theme::Theme;
use flash_r_common::autostart;
use flash_r_common::config::{Config, LayoutMode, QualityProfile};
use flash_r_common::hardware::{auto_tune, detect_hardware};
use flash_r_common::ipc::{
    IpcRequest, is_engine_running, reload_or_start, send_request, stop_engine,
};
use flash_r_common::library::{LibraryFile, WallpaperEntry, delete_entry, import_path};
use flash_r_common::media_types::MediaKind;
use flash_r_common::monitors::enumerate_monitors;
use flash_r_common::paths::{AppPaths, sanitize_slug};
use flash_r_common::APP_VERSION;
use std::path::Path;

pub struct App {
    paths: AppPaths,
    cfg: Config,
    theme: Theme,
    pending_update: Option<UpdateInfo>,
    provider: ProviderKind,
    cat_idx: usize,
    search: String,
}

impl App {
    pub fn new(paths: AppPaths) -> Self {
        let cfg = Config::load(&paths);
        Self {
            paths,
            cfg,
            theme: Theme::detect(),
            pending_update: None,
            provider: ProviderKind::MoeWalls,
            cat_idx: 0,
            search: String::new(),
        }
    }

    pub fn run(&mut self) {
        let term = TerminalGuard::enter("Flash-R — Live Wallpaper Engine");

        if self.cfg.first_run {
            let hw = detect_hardware();
            auto_tune(&mut self.cfg, &hw);
            self.first_run_tour(&term, &hw.tier_label);
            self.cfg.first_run = false;
            let _ = self.cfg.save(&self.paths);
        }

        if self.cfg.check_for_updates_on_launch
            && let Ok(info) = check_for_update(&self.cfg.update_repo)
            && info.update_available
            && info.latest_version != self.cfg.skip_update_version
        {
            self.pending_update = Some(info);
        }

        loop {
            let running = is_engine_running();
            let mut items = Vec::new();
            let has_upd = self.pending_update.is_some();
            if let Some(ref u) = self.pending_update {
                items.push(MenuItem::new(
                    format!("★ Update Available (v{})", u.latest_version),
                    "SHA-256 verified",
                ));
            }
            let status_hint = if running {
                match self.cfg.mode {
                    LayoutMode::PerMonitor => "● playing (per-monitor)".to_string(),
                    LayoutMode::Clone => "● playing (clone)".to_string(),
                    LayoutMode::Span => {
                        if self.cfg.current_wallpaper_id.is_empty() {
                            "● running".to_string()
                        } else {
                            format!("● {}", self.cfg.current_wallpaper_id)
                        }
                    }
                }
            } else {
                "○ stopped".to_string()
            };
            items.extend([
                MenuItem::new("Engine Status & Active Wallpaper", status_hint),
                MenuItem::new("Browse Online Wallpapers", "MoeWalls · Pexels · Steam · Catalog"),
                MenuItem::new("My Local Library", "images · GIF/WebP/APNG · videos"),
                MenuItem::new("Setup Multiple Monitors", self.cfg.mode.as_str()),
                MenuItem::new("Settings", "performance · scaling · autostart · updates"),
                MenuItem::new("Help & About", format!("v{APP_VERSION} · Apache-2.0")),
                MenuItem::new("Quit", "Esc / Q"),
            ]);

            let subs = vec![format!(
                "Profile: {} [{}]  ·  Mode: {}  ·  Scaling: {}  ·  Pause: {}",
                self.cfg.profile.id(),
                self.cfg.profile.ram_range_label(),
                self.cfg.mode.as_str(),
                self.cfg.scaling.as_str(),
                self.cfg.auto_pause_mode.label()
            )];

            match run_menu(
                &term,
                self.theme,
                "Main Menu",
                &subs,
                &items,
                "↑↓/WS move   ⏎/Space select   Esc/Q quit",
                "",
                0,
            ) {
                MenuOutcome::Cancel => break,
                MenuOutcome::Selected(idx) => {
                    let logical = if has_upd {
                        if idx == 0 {
                            self.show_update_dialog(&term);
                            continue;
                        }
                        idx - 1
                    } else {
                        idx
                    };
                    match logical {
                        0 => self.screen_status(&term),
                        1 => self.screen_browse(&term),
                        2 => self.screen_library(&term),
                        3 => self.screen_monitors(&term),
                        4 => self.screen_settings(&term),
                        5 => self.screen_help(&term),
                        _ => break,
                    }
                }
                _ => {}
            }
        }
    }

    fn first_run_tour(&self, term: &TerminalGuard, tier: &str) {
        let beats = [
            "Welcome to Flash-R — an ultra-light native Windows live wallpaper engine built in Rust.",
            &format!("Hardware auto-tune detected a '{tier}' PC and picked balanced quality defaults."),
            "Supported media: Static images (zero-RAM OS handoff), streaming GIF/WebP/APNG, and hardware-decoded video.",
            "Smart per-monitor auto-pause saves battery, GPU, and RAM — deep-sleep preserves exact playback position.",
            "Use ↑/↓ or W/S to navigate, Enter or Space to select, and Esc or Q to go back.",
        ];
        for (i, msg) in beats.iter().enumerate() {
            show_message(
                term,
                self.theme,
                &format!("Quick Tour ({}/{})", i + 1, beats.len()),
                &[(*msg).to_string()],
            );
        }
    }

    fn screen_status(&mut self, term: &TerminalGuard) {
        loop {
            let status = if is_engine_running() {
                send_request(&IpcRequest::Status).ok().and_then(|r| r.status)
            } else {
                None
            };
            let subs = if let Some(ref st) = status {
                vec![format!(
                    "PID {}  ·  Private: {:.2} MB  ·  Working Set: {:.2} MB  ·  Paused: {}  ·  Battery: {}",
                    st.pid,
                    st.private_bytes as f64 / (1024.0 * 1024.0),
                    st.working_set_bytes as f64 / (1024.0 * 1024.0),
                    st.manual_paused,
                    st.on_battery
                )]
            } else {
                vec!["Engine is currently stopped.".to_string()]
            };

            let items = vec![
                MenuItem::new(
                    if status.is_some() {
                        "Stop Engine"
                    } else {
                        "Start Engine"
                    },
                    "",
                ),
                MenuItem::new("Pause / Resume Toggle", ""),
                MenuItem::new("Restart / Reload Config", ""),
                MenuItem::new(
                    "Default Audio",
                    if self.cfg.mute_by_default { "muted" } else { "on" },
                ),
                MenuItem::new("Run Diagnostics (Doctor)", ""),
                MenuItem::new("Back", ""),
            ];

            match run_menu(
                term,
                self.theme,
                "Engine Status & Active Wallpaper",
                &subs,
                &items,
                "↑↓/WS move   ⏎/Space select   Esc/Q back",
                "",
                0,
            ) {
                MenuOutcome::Selected(0) => {
                    if status.is_some() {
                        stop_engine();
                    } else if let Err(e) = reload_or_start(&self.paths) {
                        show_message(term, self.theme, "Start Error", &[e]);
                    }
                }
                MenuOutcome::Selected(1) => {
                    let _ = send_request(&IpcRequest::Toggle { monitor: None });
                }
                MenuOutcome::Selected(2) => {
                    let _ = reload_or_start(&self.paths);
                }
                MenuOutcome::Selected(3) => {
                    self.cfg.mute_by_default = !self.cfg.mute_by_default;
                    let _ = self.cfg.save(&self.paths);
                    let _ = send_request(&IpcRequest::SetMute {
                        muted: self.cfg.mute_by_default,
                    });
                }
                MenuOutcome::Selected(4) => {
                    let rep = run_doctor(&self.paths);
                    let mut lines = vec![
                        format!("GPU: {} ({})", rep.gpu_name, rep.hardware_tier),
                        format!(
                            "Codecs: H264={} HEVC={} VP9={} AV1={}",
                            rep.codecs.h264, rep.codecs.hevc, rep.codecs.vp9, rep.codecs.av1
                        ),
                        format!("Monitors: {} · Autostart: {} · Progman: {}", rep.monitor_count, rep.autostart_enabled, rep.progman_present),
                    ];
                    lines.extend(rep.warnings);
                    show_message(term, self.theme, "Diagnostics Report", &lines);
                }
                _ => break,
            }
        }
    }

    fn screen_browse(&mut self, term: &TerminalGuard) {
        let mut limit = self.cfg.library_count as usize;
        loop {
            let cat = MOEWALLS_CATEGORIES[self.cat_idx];
            let listing = list_from_provider(
                self.provider,
                &self.cfg,
                &self.paths,
                cat,
                &self.search,
                limit,
            );
            let entries = match listing {
                Ok(list) => list,
                Err(e) => {
                    show_message(term, self.theme, "Browse Notice", &[e]);
                    vec![]
                }
            };
            let mut items: Vec<MenuItem> = entries
                .iter()
                .map(|w| {
                    let hint = if w.local {
                        "local"
                    } else if !w.resolution.is_empty() {
                        &w.resolution
                    } else {
                        w.kind.label()
                    };
                    MenuItem::new(w.title.clone(), hint)
                })
                .collect();
            if !entries.is_empty() {
                items.push(MenuItem::new("▼ Load more", format!("+{}", self.cfg.library_count)));
            }
            items.push(MenuItem::new("Switch Provider", self.provider.label()));
            items.push(MenuItem::new("Back", ""));

            let cat_label = if cat.is_empty() { "latest" } else { cat };
            let subs = vec![format!(
                "Source: [{}]  ·  Category: [{}]  ·  Search: '{}'",
                self.provider.label(),
                cat_label,
                if self.search.is_empty() { "all" } else { &self.search }
            )];

            match run_menu(
                term,
                self.theme,
                "Browse Online Wallpapers",
                &subs,
                &items,
                "←→/AD category/source   P provider   / search   R refresh   Esc/Q back",
                "adpr/",
                0,
            ) {
                MenuOutcome::Cancel => break,
                MenuOutcome::Hotkey('p', _) => {
                    self.provider = self.provider.next();
                    self.search.clear();
                }
                MenuOutcome::Hotkey('a', _) => {
                    if self.provider == ProviderKind::MoeWalls {
                        self.cat_idx = (self.cat_idx + MOEWALLS_CATEGORIES.len() - 1) % MOEWALLS_CATEGORIES.len();
                    } else {
                        self.provider = self.provider.prev();
                    }
                    self.search.clear();
                }
                MenuOutcome::Hotkey('d', _) => {
                    if self.provider == ProviderKind::MoeWalls {
                        self.cat_idx = (self.cat_idx + 1) % MOEWALLS_CATEGORIES.len();
                    } else {
                        self.provider = self.provider.next();
                    }
                    self.search.clear();
                }
                MenuOutcome::Hotkey('/', _) => {
                    if let Some(q) = prompt_text(term, self.theme, "Search Wallpapers", "Type query and press Enter:", &self.search) {
                        self.search = q;
                    }
                }
                MenuOutcome::Hotkey('r', _) => {}
                MenuOutcome::Selected(idx) => {
                    if idx < entries.len() {
                        let mut chosen = entries[idx].clone();
                        if let Err(e) = resolve_provider_item(self.provider, &self.cfg, &self.paths, &mut chosen) {
                            show_message(term, self.theme, "Resolve Notice", &[e]);
                        }
                        self.screen_detail(term, &mut chosen);
                    } else if !entries.is_empty() && idx == entries.len() {
                        limit = (limit + self.cfg.library_count as usize).min(120);
                    } else if idx == items.len().saturating_sub(2) {
                        self.provider = self.provider.next();
                    } else {
                        break;
                    }
                }
                _ => {}
            }
        }
    }

    fn screen_library(&mut self, term: &TerminalGuard) {
        loop {
            let lib = LibraryFile::load(&self.paths);
            let list = lib.scan_combined(&self.paths);
            let mut items: Vec<MenuItem> = list
                .iter()
                .map(|w| MenuItem::new(w.title.clone(), format!("{} · {:.1} MB", w.kind.label(), w.size_mb)))
                .collect();
            items.push(MenuItem::new("＋ Import file…", ""));
            items.push(MenuItem::new("Back", ""));

            match run_menu(
                term,
                self.theme,
                "My Local Library",
                &[format!("{} items in {}", list.len(), self.paths.wallpapers_dir.display())],
                &items,
                "⏎/Space open   X delete (confirms)   Esc/Q back",
                "x",
                0,
            ) {
                MenuOutcome::Cancel => break,
                MenuOutcome::Hotkey('x', sel) if sel < list.len() => {
                    if confirm(term, self.theme, "Delete Wallpaper", &format!("Delete '{}'?", list[sel].title)) {
                        let _ = delete_entry(&self.paths, &list[sel].id);
                    }
                }
                MenuOutcome::Selected(idx) => {
                    if idx < list.len() {
                        let mut entry = list[idx].clone();
                        self.screen_detail(term, &mut entry);
                    } else if idx == list.len() {
                        if let Some(p) = open_media_dialog() {
                            match import_path(&self.paths, &p) {
                                Ok(mut imported) => self.screen_detail(term, &mut imported),
                                Err(e) => show_message(term, self.theme, "Import Error", &[e]),
                            }
                        }
                    } else {
                        break;
                    }
                }
                _ => {}
            }
        }
    }

    fn screen_detail(&mut self, term: &TerminalGuard, w: &mut WallpaperEntry) {
        loop {
            let ready = !w.local_path.is_empty() && Path::new(&w.local_path).exists();
            let subs = vec![
                format!("Author: {}  ·  Kind: {}  ·  Res: {}", w.author, w.kind.label(), if w.resolution.is_empty() { "unknown" } else { &w.resolution }),
                format!("Status: {}", if ready { "✓ local / ready" } else { "remote (will download)" }),
            ];
            let items = vec![
                MenuItem::new(if ready { "Apply (current layout)" } else { "Download & Apply" }, ""),
                MenuItem::new("Preview in Console", "image / live video"),
                MenuItem::new("Assign to Monitor…", ""),
                MenuItem::new("Export Copy…", ""),
                if w.kind == MediaKind::Video {
                    MenuItem::new("Optimize for this PC (.opt.mp4)", "Media Foundation")
                } else {
                    MenuItem::disabled("Optimize (video only)", "")
                },
                if ready {
                    MenuItem::new("Delete", "asks confirmation")
                } else {
                    MenuItem::disabled("Delete", "not local")
                },
                MenuItem::new("Back", ""),
            ];

            match run_menu(term, self.theme, &w.title, &subs, &items, "⏎/Space select   Esc/Q back", "", 0) {
                MenuOutcome::Selected(0) => {
                    if self.ensure_downloaded(term, w) {
                        let apply_path = self.maybe_auto_optimize(term, w);
                        self.cfg.current_wallpaper_id = w.id.clone();
                        self.cfg.current_media_path = apply_path;
                        let _ = self.cfg.save(&self.paths);
                        if let Err(e) = reload_or_start(&self.paths) {
                            show_message(term, self.theme, "Engine Error", &[e]);
                        }
                    }
                }
                MenuOutcome::Selected(1) => preview_entry(term, self.theme, w),
                MenuOutcome::Selected(2) => {
                    if self.ensure_downloaded(term, w) {
                        let apply_path = self.maybe_auto_optimize(term, w);
                        let mons = enumerate_monitors();
                        let mut mitems: Vec<MenuItem> = mons
                            .iter()
                            .map(|m| MenuItem::new(format!("Monitor {} {}", m.index, if m.primary { "(primary)" } else { "" }), format!("{}x{} @ {} DPI", m.width(), m.height(), m.dpi)))
                            .collect();
                        mitems.push(MenuItem::new("Cancel", ""));
                        if let MenuOutcome::Selected(mi) = run_menu(term, self.theme, "Assign to Monitor", &[], &mitems, "⏎ select   Esc cancel", "", 0)
                            && mi < mons.len()
                        {
                            self.cfg.monitors.insert(mons[mi].device.clone(), apply_path);
                            self.cfg.mode = LayoutMode::PerMonitor;
                            let _ = self.cfg.save(&self.paths);
                            let _ = reload_or_start(&self.paths);
                        }
                    }
                }
                MenuOutcome::Selected(3) => {
                    if self.ensure_downloaded(term, w)
                        && let Some(dest) = save_media_dialog(&format!("{}.mp4", sanitize_slug(&w.title)))
                    {
                        match std::fs::copy(&w.local_path, &dest) {
                            Ok(_) => show_message(term, self.theme, "Exported", &[dest.display().to_string()]),
                            Err(e) => show_message(term, self.theme, "Export Error", &[e.to_string()]),
                        }
                    }
                }
                MenuOutcome::Selected(4) => {
                    if self.ensure_downloaded(term, w) {
                        let th = if self.cfg.low_end_mode { 720 } else { 1080 };
                        match optimize_video(Path::new(&w.local_path), th, |pct| {
                            draw_progress(term, self.theme, "Optimizing Video", &w.title, pct);
                        }) {
                            Ok(res) => {
                                let out_str = res.output_path.to_string_lossy().to_string();
                                self.cfg.replace_media_path(&w.local_path, &out_str);
                                let _ = self.cfg.save(&self.paths);
                                let _ = reload_or_start(&self.paths);
                                show_message(
                                    term,
                                    self.theme,
                                    "Optimization Complete",
                                    &[format!(
                                        "{}x{} → {}x{} · {:.1} MB · audio kept: {}",
                                        res.in_width, res.in_height, res.out_width, res.out_height, res.size_mb, res.audio_preserved
                                    )],
                                );
                            }
                            Err(e) => show_message(term, self.theme, "Optimize Error", &[e]),
                        }
                    }
                }
                MenuOutcome::Selected(5) => {
                    if confirm(term, self.theme, "Delete Wallpaper", &format!("Permanently delete '{}'?", w.title)) {
                        let _ = delete_entry(&self.paths, &w.id);
                        if self.cfg.current_wallpaper_id == w.id {
                            self.cfg.current_wallpaper_id.clear();
                            self.cfg.current_media_path.clear();
                            let _ = self.cfg.save(&self.paths);
                            let _ = stop_engine();
                        }
                        break;
                    }
                }
                _ => break,
            }
        }
    }

    fn maybe_auto_optimize(&self, term: &TerminalGuard, w: &WallpaperEntry) -> String {
        if !w.local_path.is_empty() && w.kind == MediaKind::Video {
            return resolve_media_for_profile(
                Path::new(&w.local_path),
                self.cfg.profile,
                self.cfg.mute_by_default,
                |pct| {
                    draw_progress(
                        term,
                        self.theme,
                        &format!("Preparing {} Profile", self.cfg.profile.id()),
                        &w.title,
                        pct,
                    );
                },
            )
            .to_string_lossy()
            .to_string();
        }
        w.local_path.clone()
    }

    fn screen_profiles(&mut self, term: &TerminalGuard) {
        let items: Vec<MenuItem> = QualityProfile::ALL
            .iter()
            .map(|p| {
                let mark = if *p == self.cfg.profile { "✓ " } else { "" };
                MenuItem::new(
                    format!("{mark}{}", p.label()),
                    format!("[{}]  {}", p.ram_range_label(), p.description()),
                )
            })
            .chain(std::iter::once(MenuItem::new("Back", "")))
            .collect();
        let initial = QualityProfile::ALL.iter().position(|p| *p == self.cfg.profile).unwrap_or(4);
        if let MenuOutcome::Selected(idx) = run_menu(
            term,
            self.theme,
            "Quality & RAM Profiles",
            &["Select resolution/FPS balance. Original source files are never deleted.".to_string()],
            &items,
            "↑↓/WS move   ⏎/Space apply profile   Esc/Q back",
            "",
            initial,
        ) && idx < QualityProfile::ALL.len()
        {
            let prof = QualityProfile::ALL[idx];
            self.cfg.profile = prof;
            if prof != QualityProfile::Static && prof != QualityProfile::Original {
                self.cfg.target_fps = prof.target_fps();
            }
            self.cfg.auto_optimize = prof != QualityProfile::Original;
            if !self.cfg.current_media_path.is_empty() {
                let orig = find_original_source(Path::new(&self.cfg.current_media_path));
                if orig.exists()
                    && matches!(flash_r_common::media_types::classify_media_file(&orig), Some(MediaKind::Video))
                {
                    match resolve_media_for_profile_checked(&orig, prof, self.cfg.mute_by_default, |pct| {
                        draw_progress(term, self.theme, &format!("Switching to {}", prof.id()), &orig.to_string_lossy(), pct);
                    }) {
                        Ok(updated) => {
                            self.cfg.current_media_path = updated.to_string_lossy().to_string();
                        }
                        Err(e) => {
                            show_message(term, self.theme, "Profile Switch Failed", &[e]);
                        }
                    }
                }
            }
            let _ = self.cfg.save(&self.paths);
            let _ = reload_or_start(&self.paths);
        }
    }

    fn ensure_downloaded(&self, term: &TerminalGuard, w: &mut WallpaperEntry) -> bool {
        if !w.local_path.is_empty() && Path::new(&w.local_path).exists() {
            return true;
        }
        if w.download_url.is_empty() {
            show_message(term, self.theme, "Download Error", &["No download URL available.".into()]);
            return false;
        }
        let default_ext = match w.kind {
            MediaKind::Image => "png",
            MediaKind::Animated => "gif",
            MediaKind::Video => "mp4",
        };
        let ext = crate::net::http::infer_media_ext(&w.download_url, default_ext);
        let headers = crate::net::http::provider_headers(&w.download_url);
        let dest = self.paths.wallpapers_dir.join(format!("{}.{}", sanitize_slug(&w.id), ext));
        let Ok(client) = HttpClient::new() else {
            return false;
        };
        match client.download_file_with_headers(&w.download_url, &dest, &headers, |got, total| {
            let pct = if total > 0 { ((got * 100) / total).min(100) as u8 } else { 50 };
            draw_progress(term, self.theme, "Downloading Wallpaper", &format!("{:.1} MB", got as f64 / (1024.0 * 1024.0)), pct);
        }) {
            Ok(bytes) => {
                w.local = true;
                w.local_path = dest.to_string_lossy().to_string();
                w.size_mb = bytes as f64 / (1024.0 * 1024.0);
                let mut lib = LibraryFile::load(&self.paths);
                lib.upsert(w.clone());
                let _ = lib.save(&self.paths);
                true
            }
            Err(e) => {
                show_message(term, self.theme, "Download Failed", &[e]);
                false
            }
        }
    }

    fn screen_monitors(&mut self, term: &TerminalGuard) {
        loop {
            let mons = enumerate_monitors();
            let mut items: Vec<MenuItem> = mons
                .iter()
                .map(|m| {
                    let assigned = self
                        .cfg
                        .monitors
                        .get(&m.device)
                        .map(|p| Path::new(p).file_name().and_then(|n| n.to_str()).unwrap_or(p).to_string())
                        .unwrap_or_else(|| "- not set -".to_string());
                    MenuItem::new(
                        format!("Monitor {} {}", m.index, if m.primary { "(primary)" } else { "" }),
                        format!("{}x{} · {}", m.width(), m.height(), assigned),
                    )
                })
                .collect();
            items.push(MenuItem::new("Layout Mode", self.cfg.mode.as_str()));
            items.push(MenuItem::new("Scaling Mode", self.cfg.scaling.as_str()));
            items.push(MenuItem::new("Back", ""));

            match run_menu(term, self.theme, "Multi-Monitor Setup", &[], &items, "⏎/Space edit   Esc/Q back", "", 0) {
                MenuOutcome::Selected(idx) if idx == mons.len() => {
                    self.cfg.mode = match self.cfg.mode {
                        LayoutMode::Span => LayoutMode::PerMonitor,
                        LayoutMode::PerMonitor => LayoutMode::Clone,
                        LayoutMode::Clone => LayoutMode::Span,
                    };
                    let _ = self.cfg.save(&self.paths);
                    let _ = reload_or_start(&self.paths);
                }
                MenuOutcome::Selected(idx) if idx == mons.len() + 1 => {
                    self.cfg.scaling = self.cfg.scaling.next();
                    let _ = self.cfg.save(&self.paths);
                    let _ = reload_or_start(&self.paths);
                }
                MenuOutcome::Selected(idx) if idx < mons.len() => {
                    let lib = LibraryFile::load(&self.paths).scan_combined(&self.paths);
                    let mut pitems: Vec<MenuItem> = lib.iter().map(|w| MenuItem::new(w.title.clone(), w.kind.label())).collect();
                    pitems.push(MenuItem::new("Cancel", ""));
                    if let MenuOutcome::Selected(pi) = run_menu(term, self.theme, &format!("Pick Wallpaper for Monitor {}", mons[idx].index), &[], &pitems, "⏎ assign   Esc cancel", "", 0)
                        && pi < lib.len()
                    {
                        self.cfg.monitors.insert(mons[idx].device.clone(), lib[pi].local_path.clone());
                        self.cfg.mode = LayoutMode::PerMonitor;
                        let _ = self.cfg.save(&self.paths);
                        let _ = reload_or_start(&self.paths);
                    }
                }
                _ => break,
            }
        }
    }

    fn screen_settings(&mut self, term: &TerminalGuard) {
        loop {
            let auto_on = autostart::is_enabled();
            let items = vec![
                MenuItem::new("Quality & RAM Profile", format!("{} [{}]", self.cfg.profile.id(), self.cfg.profile.ram_range_label())),
                MenuItem::new("Performance & Auto-Pause", self.cfg.auto_pause_mode.label()),
                MenuItem::new("Scaling Mode", self.cfg.scaling.as_str()),
                MenuItem::new("Target FPS", format!("{} FPS", self.cfg.target_fps)),
                MenuItem::new("Autostart on Login", if auto_on { "enabled" } else { "disabled" }),
                MenuItem::new("Default Mute", if self.cfg.mute_by_default { "on" } else { "off" }),
                MenuItem::new("Pexels API Key", if self.cfg.pexels_api_key.is_empty() { "not set" } else { "connected" }),
                MenuItem::new("Custom Catalog URL", if self.cfg.catalog_url.is_empty() { "sample" } else { &self.cfg.catalog_url }),
                MenuItem::new("Check for Updates", if self.cfg.check_for_updates_on_launch { "auto: on" } else { "auto: off" }),
                MenuItem::new("Open Logs Folder", self.paths.logs_dir.display().to_string()),
                MenuItem::new("Back", ""),
            ];

            match run_menu(term, self.theme, "Settings", &[], &items, "⏎/Space toggle/edit   Esc/Q back", "", 0) {
                MenuOutcome::Selected(0) => self.screen_profiles(term),
                MenuOutcome::Selected(1) => {
                    let next = self.cfg.auto_pause_mode.next();
                    self.cfg.set_auto_pause_mode(next);
                    let _ = self.cfg.save(&self.paths);
                    let _ = send_request(&IpcRequest::SetAutoPause { mode: next });
                }
                MenuOutcome::Selected(2) => {
                    self.cfg.scaling = self.cfg.scaling.next();
                    let _ = self.cfg.save(&self.paths);
                    let _ = reload_or_start(&self.paths);
                }
                MenuOutcome::Selected(3) => {
                    self.cfg.target_fps = if self.cfg.target_fps == 60 { 30 } else { 60 };
                    let _ = self.cfg.save(&self.paths);
                    let _ = reload_or_start(&self.paths);
                }
                MenuOutcome::Selected(4) => {
                    let _ = autostart::set_enabled(!auto_on, &self.paths);
                }
                MenuOutcome::Selected(5) => {
                    self.cfg.mute_by_default = !self.cfg.mute_by_default;
                    let _ = self.cfg.save(&self.paths);
                    let _ = send_request(&IpcRequest::SetMute { muted: self.cfg.mute_by_default });
                }
                MenuOutcome::Selected(6) => {
                    if let Some(k) = prompt_text(term, self.theme, "Pexels API Key", "Paste your Pexels API key:", &self.cfg.pexels_api_key) {
                        self.cfg.pexels_api_key = k.trim().to_string();
                        let _ = self.cfg.save(&self.paths);
                    }
                }
                MenuOutcome::Selected(7) => {
                    if let Some(u) = prompt_text(term, self.theme, "Custom JSON Catalog URL", "Leave blank to use sample catalog:", &self.cfg.catalog_url) {
                        self.cfg.catalog_url = u.trim().to_string();
                        let _ = self.cfg.save(&self.paths);
                    }
                }
                MenuOutcome::Selected(8) => match check_for_update(&self.cfg.update_repo) {
                    Ok(info) if info.update_available => {
                        self.pending_update = Some(info);
                        self.show_update_dialog(term);
                    }
                    Ok(info) => show_message(term, self.theme, "Up to Date", &[format!("Flash-R v{} is the latest version.", info.current_version)]),
                    Err(e) => show_message(term, self.theme, "Update Check Failed", &[e]),
                },
                MenuOutcome::Selected(9) => {
                    let _ = std::process::Command::new("explorer.exe").arg(&self.paths.logs_dir).spawn();
                }
                _ => break,
            }
        }
    }

    fn show_update_dialog(&mut self, term: &TerminalGuard) {
        let Some(info) = self.pending_update.clone() else {
            return;
        };
        let items = vec![
            MenuItem::new("Update & Restart Now", format!("v{} → v{}", info.current_version, info.latest_version)),
            MenuItem::new("Skip This Version", ""),
            MenuItem::new("Remind Me Later", ""),
        ];
        match run_menu(term, self.theme, "Update Available", &[info.changelog.lines().next().unwrap_or("").to_string()], &items, "⏎ select   Esc later", "", 0) {
            MenuOutcome::Selected(0) => {
                match apply_update(&self.paths, &info, |got, total| {
                    let pct = if total > 0 { ((got * 100) / total).min(100) as u8 } else { 50 };
                    draw_progress(term, self.theme, "Updating Flash-R", "Verifying SHA-256 & swapping binaries…", pct);
                }) {
                    Ok(()) => {
                        show_message(term, self.theme, "Updated!", &["Flash-R has been updated. Restart the CLI and engine.".into()]);
                        self.pending_update = None;
                    }
                    Err(e) => show_message(term, self.theme, "Update Failed", &[e]),
                }
            }
            MenuOutcome::Selected(1) => {
                self.cfg.skip_update_version = info.latest_version;
                let _ = self.cfg.save(&self.paths);
                self.pending_update = None;
            }
            _ => {}
        }
    }

    fn screen_help(&self, term: &TerminalGuard) {
        show_message(
            term,
            self.theme,
            "About Flash-R",
            &[
                format!("Flash-R v{} — Ultra-light live wallpaper engine for Windows 10/11", APP_VERSION),
                "Built in Rust · Zero Electron · Zero WebView · Native Win32/D3D11/MF".to_string(),
                "License: Apache License 2.0 · Copyright (C) 2026 Flash-R Contributors".to_string(),
                "Repository: https://github.com/jahid-ekbal/flash-r".to_string(),
                "CLI: run `flash-r --help` for full scriptable commands and `--json` mode.".to_string(),
            ],
        );
    }
}
