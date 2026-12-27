use crate::DEFAULT_UPDATE_REPO;
use crate::media_types::ScalingMode;
use crate::paths::{AppPaths, atomic_write};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum LayoutMode {
    #[default]
    Span,
    PerMonitor,
    Clone,
}

impl LayoutMode {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "span" => Some(Self::Span),
            "per-monitor" | "permonitor" | "monitor" => Some(Self::PerMonitor),
            "clone" | "mirror" => Some(Self::Clone),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Span => "span",
            Self::PerMonitor => "per-monitor",
            Self::Clone => "clone",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum AutoPauseMode {
    #[default]
    MaximizedFullscreen,
    FullscreenOnly,
    ForegroundFocused,
    Never,
}

impl AutoPauseMode {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "maximized-fullscreen" | "max-fs" | "default" => Some(Self::MaximizedFullscreen),
            "fullscreen-only" | "fullscreen" | "fs" => Some(Self::FullscreenOnly),
            "foreground-focused" | "focused" | "any" => Some(Self::ForegroundFocused),
            "never" | "off" => Some(Self::Never),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::MaximizedFullscreen => "maximized-fullscreen",
            Self::FullscreenOnly => "fullscreen-only",
            Self::ForegroundFocused => "foreground-focused",
            Self::Never => "never",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::MaximizedFullscreen => "Maximized + Fullscreen",
            Self::FullscreenOnly => "Fullscreen only",
            Self::ForegroundFocused => "When any app focused",
            Self::Never => "Never (always play)",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::MaximizedFullscreen => Self::FullscreenOnly,
            Self::FullscreenOnly => Self::ForegroundFocused,
            Self::ForegroundFocused => Self::Never,
            Self::Never => Self::MaximizedFullscreen,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum QualityPreset {
    #[default]
    Auto,
    High,
    Medium,
    Low,
}

impl QualityPreset {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::High => "high",
            Self::Medium => "medium",
            Self::Low => "low",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Auto => Self::High,
            Self::High => Self::Medium,
            Self::Medium => Self::Low,
            Self::Low => Self::Auto,
        }
    }

    pub fn max_width(self) -> u32 {
        match self {
            Self::High => 3840,
            Self::Medium | Self::Auto => 1920,
            Self::Low => 1280,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum QualityProfile {
    Static,
    #[serde(rename = "360p25")]
    P360F25,
    #[serde(rename = "480p25")]
    P480F25,
    #[serde(rename = "720p30")]
    P720F30,
    #[default]
    #[serde(rename = "1080p30")]
    P1080F30,
    #[serde(rename = "1080p60")]
    P1080F60,
    #[serde(rename = "2k30")]
    P2kF30,
    #[serde(rename = "4k30")]
    P4kF30,
    Original,
}

impl QualityProfile {
    pub const ALL: &'static [Self] = &[
        Self::Static,
        Self::P360F25,
        Self::P480F25,
        Self::P720F30,
        Self::P1080F30,
        Self::P1080F60,
        Self::P2kF30,
        Self::P4kF30,
        Self::Original,
    ];

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().replace(['-', '_', ' '], "").as_str() {
            "static" | "poster" | "strict" => Some(Self::Static),
            "360p" | "360p25" | "320p" => Some(Self::P360F25),
            "480p" | "480p25" => Some(Self::P480F25),
            "720p" | "720p30" | "hd" => Some(Self::P720F30),
            "1080p" | "1080p30" | "fhd" | "default" => Some(Self::P1080F30),
            "1080p60" | "fhd60" => Some(Self::P1080F60),
            "2k" | "2k30" | "1440p" | "1440p30" | "qhd" => Some(Self::P2kF30),
            "4k" | "4k30" | "2160p" | "2160p30" | "uhd" => Some(Self::P4kF30),
            "original" | "orig" | "raw" | "source" => Some(Self::Original),
            _ => None,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Static => "static",
            Self::P360F25 => "360p25",
            Self::P480F25 => "480p25",
            Self::P720F30 => "720p30",
            Self::P1080F30 => "1080p30",
            Self::P1080F60 => "1080p60",
            Self::P2kF30 => "2k30",
            Self::P4kF30 => "4k30",
            Self::Original => "original",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Static => "Static Poster (native)",
            Self::P360F25 => "360p · 25 FPS (Ultra-Low)",
            Self::P480F25 => "480p · 25 FPS (Low)",
            Self::P720F30 => "720p · 30 FPS (Light)",
            Self::P1080F30 => "1080p · 30 FPS (Crisp Default)",
            Self::P1080F60 => "1080p · 60 FPS (Smooth)",
            Self::P2kF30 => "2K 1440p · 30 FPS (Sharp)",
            Self::P4kF30 => "4K 2160p · 30 FPS (Ultra)",
            Self::Original => "Original (Untouched)",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Static => "Crisp static frame via OS desktop (0% GPU, no video helper)",
            Self::P360F25 => "0.8 Mbps Main · absolute minimum video RAM & GPU",
            Self::P480F25 => "1.5 Mbps Main · battery saver for older PCs",
            Self::P720F30 => "3.5 Mbps Main · light daily motion",
            Self::P1080F30 => "10 Mbps High · keeps 1080p ≤12 Mbps untouched, zero blur",
            Self::P1080F60 => "14 Mbps High · silky 60 FPS motion",
            Self::P2kF30 => "16 Mbps High · sharp 2K / supersampled 1080p",
            Self::P4kF30 => "26 Mbps High · crisp native 4K playback",
            Self::Original => "Never re-encodes; plays source file bit-for-bit",
        }
    }

    pub fn ram_range_label(self) -> &'static str {
        match self {
            Self::Static => "Active: 0.2–0.6 MB · Idle: 0.2–0.4 MB",
            Self::P360F25 => "Active: ~6–7 MB · Idle: 0.2–0.4 MB",
            Self::P480F25 => "Active: ~5.5–7 MB · Idle: 0.2–0.4 MB",
            Self::P720F30 => "Active: ~6–8 MB · Idle: 0.2–0.4 MB",
            Self::P1080F30 => "Active: ~7–9 MB · Idle: 0.2–0.4 MB",
            Self::P1080F60 => "Active: ~7–10 MB · Idle: 0.2–0.4 MB",
            Self::P2kF30 => "Active: ~7–12 MB · Idle: 0.2–0.4 MB",
            Self::P4kF30 => "Active: ~8–15 MB · Idle: 0.2–0.4 MB",
            Self::Original => "Active: ~7–25+ MB · Idle: 0.2–0.4 MB",
        }
    }

    pub fn target_height(self) -> u32 {
        match self {
            Self::Static | Self::Original => 0,
            Self::P360F25 => 360,
            Self::P480F25 => 480,
            Self::P720F30 => 720,
            Self::P1080F30 | Self::P1080F60 => 1080,
            Self::P2kF30 => 1440,
            Self::P4kF30 => 2160,
        }
    }

    pub fn target_fps(self) -> u32 {
        match self {
            Self::P360F25 | Self::P480F25 => 25,
            Self::P1080F60 => 60,
            _ => 30,
        }
    }

    pub fn encode_bitrate(self) -> u32 {
        match self {
            Self::P360F25 => 800_000,
            Self::P480F25 => 1_500_000,
            Self::P720F30 => 3_500_000,
            Self::P1080F30 => 10_000_000,
            Self::P1080F60 => 14_000_000,
            Self::P2kF30 => 16_000_000,
            Self::P4kF30 => 26_000_000,
            Self::Static | Self::Original => 0,
        }
    }

    pub fn passthrough_max_bitrate(self) -> u64 {
        match self {
            Self::P360F25 => 1_000_000,
            Self::P480F25 => 1_800_000,
            Self::P720F30 => 4_200_000,
            Self::P1080F30 => 12_000_000,
            Self::P1080F60 => 16_000_000,
            Self::P2kF30 => 18_000_000,
            Self::P4kF30 => 28_000_000,
            Self::Original => u64::MAX,
            Self::Static => 0,
        }
    }

    pub fn use_high_h264(self) -> bool {
        matches!(self, Self::P1080F30 | Self::P1080F60 | Self::P2kF30 | Self::P4kF30)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    pub version: u32,
    pub mode: LayoutMode,
    pub scaling: ScalingMode,
    pub letterbox_color: String,
    pub auto_pause_mode: AutoPauseMode,
    pub pause_on_fullscreen: bool,
    pub pause_when_maximized: bool,
    pub pause_unless_desktop: bool,
    pub pause_on_battery: bool,
    pub pause_on_lock_or_rdp: bool,
    pub low_end_mode: bool,
    pub auto_optimize: bool,
    pub profile: QualityProfile,
    pub target_fps: u32,
    pub quality: QualityPreset,
    pub mute_by_default: bool,
    pub volume: f32,
    pub playback_speed: f64,
    pub occlusion_timeout_sec: u32,
    pub occlusion_poll_ms: u32,
    pub first_run: bool,
    pub check_for_updates_on_launch: bool,
    pub update_repo: String,
    pub skip_update_version: String,
    pub catalog_url: String,
    pub pexels_api_key: String,
    pub moewalls_category: String,
    pub library_count: u32,
    pub current_wallpaper_id: String,
    pub current_media_path: String,
    pub monitors: BTreeMap<String, String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            version: 1,
            mode: LayoutMode::Span,
            scaling: ScalingMode::Cover,
            letterbox_color: "#000000".to_string(),
            auto_pause_mode: AutoPauseMode::MaximizedFullscreen,
            pause_on_fullscreen: true,
            pause_when_maximized: true,
            pause_unless_desktop: false,
            pause_on_battery: true,
            pause_on_lock_or_rdp: true,
            low_end_mode: false,
            auto_optimize: true,
            profile: QualityProfile::P1080F30,
            target_fps: 30,
            quality: QualityPreset::Auto,
            mute_by_default: true,
            volume: 1.0,
            playback_speed: 1.0,
            occlusion_timeout_sec: 0,
            occlusion_poll_ms: 250,
            first_run: true,
            check_for_updates_on_launch: true,
            update_repo: DEFAULT_UPDATE_REPO.to_string(),
            skip_update_version: String::new(),
            catalog_url: String::new(),
            pexels_api_key: String::new(),
            moewalls_category: String::new(),
            library_count: 24,
            current_wallpaper_id: String::new(),
            current_media_path: String::new(),
            monitors: BTreeMap::new(),
        }
    }
}

impl Config {
    pub fn clamp(&mut self) {
        self.volume = (self.volume.clamp(0.0, 1.0) * 100.0).round() / 100.0;
        self.playback_speed = self.playback_speed.clamp(0.25, 4.0);
        self.occlusion_timeout_sec = self.occlusion_timeout_sec.min(300);
        self.occlusion_poll_ms = self.occlusion_poll_ms.clamp(50, 5000);
        self.library_count = self.library_count.clamp(6, 96);
        self.target_fps = self.target_fps.clamp(15, 60);
        if self.update_repo.trim().is_empty() {
            self.update_repo = DEFAULT_UPDATE_REPO.to_string();
        }
        self.sync_pause_flags();
    }

    pub fn set_auto_pause_mode(&mut self, mode: AutoPauseMode) {
        self.auto_pause_mode = mode;
        self.sync_pause_flags();
    }

    pub fn sync_pause_flags(&mut self) {
        match self.auto_pause_mode {
            AutoPauseMode::MaximizedFullscreen => {
                self.pause_on_fullscreen = true;
                self.pause_when_maximized = true;
                self.pause_unless_desktop = false;
            }
            AutoPauseMode::FullscreenOnly => {
                self.pause_on_fullscreen = true;
                self.pause_when_maximized = false;
                self.pause_unless_desktop = false;
            }
            AutoPauseMode::ForegroundFocused => {
                self.pause_on_fullscreen = true;
                self.pause_when_maximized = true;
                self.pause_unless_desktop = true;
            }
            AutoPauseMode::Never => {
                self.pause_on_fullscreen = false;
                self.pause_when_maximized = false;
                self.pause_unless_desktop = false;
            }
        }
    }

    pub fn deep_sleep_ms(&self) -> u64 {
        if self.occlusion_timeout_sec == 0 {
            2_000
        } else {
            self.occlusion_timeout_sec as u64 * 1000
        }
    }

    pub fn load(paths: &AppPaths) -> Self {
        let file = paths.config_file();
        let Ok(raw) = std::fs::read_to_string(&file) else {
            return Self::default();
        };
        let mut cfg: Self = serde_json::from_str(&raw).unwrap_or_default();
        cfg.clamp();
        cfg
    }

    pub fn save(&mut self, paths: &AppPaths) -> std::io::Result<()> {
        self.clamp();
        let json = serde_json::to_vec_pretty(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        atomic_write(&paths.config_file(), &json)
    }

    /// Point current/monitor references from `old_path` to `new_path` (e.g. after optimization).
    pub fn replace_media_path(&mut self, old_path: &str, new_path: &str) {
        if self.current_media_path.eq_ignore_ascii_case(old_path) {
            self.current_media_path = new_path.to_string();
        }
        for v in self.monitors.values_mut() {
            if v.eq_ignore_ascii_case(old_path) {
                *v = new_path.to_string();
            }
        }
    }

    /// Dynamic config get by dotted/camelCase/snake_case key name for CLI scripting.
    pub fn get_key(&self, key: &str) -> Option<String> {
        let val = serde_json::to_value(self).ok()?;
        let map = val.as_object()?;
        if let Some(v) = map.get(key) {
            return Some(value_to_string(v));
        }
        let target = normalize_key(key);
        map.iter()
            .find(|(k, _)| normalize_key(k) == target)
            .map(|(_, v)| value_to_string(v))
    }

    /// Dynamic config set by key name with type validation.
    pub fn set_key(&mut self, key: &str, value: &str) -> Result<(), String> {
        match normalize_key(key).as_str() {
            "mode" => self.mode = LayoutMode::parse(value).ok_or("Expected: span, per-monitor, or clone")?,
            "scaling" => self.scaling = ScalingMode::parse(value).ok_or("Expected: cover, contain, stretch, or center")?,
            "letterboxcolor" => self.letterbox_color = value.to_string(),
            "autopausemode" => {
                let m = AutoPauseMode::parse(value).ok_or("Expected: maximized-fullscreen, fullscreen-only, foreground-focused, or never")?;
                self.set_auto_pause_mode(m);
            }
            "pauseonbattery" => self.pause_on_battery = parse_bool(value)?,
            "pauseonlockorrdp" => self.pause_on_lock_or_rdp = parse_bool(value)?,
            "lowendmode" => self.low_end_mode = parse_bool(value)?,
            "autooptimize" => self.auto_optimize = parse_bool(value)?,
            "profile" => {
                let p = QualityProfile::parse(value)
                    .ok_or("Expected: static, 360p25, 480p25, 720p30, 1080p30, 1080p60, 2k30, 4k30, or original")?;
                self.profile = p;
                if p != QualityProfile::Static && p != QualityProfile::Original {
                    self.target_fps = p.target_fps();
                }
                self.auto_optimize = p != QualityProfile::Original;
            }
            "targetfps" => self.target_fps = value.parse::<u32>().map_err(|_| "Expected integer 15..60")?,
            "quality" => {
                self.quality = match value.trim().to_ascii_lowercase().as_str() {
                    "auto" => QualityPreset::Auto,
                    "high" => QualityPreset::High,
                    "medium" => QualityPreset::Medium,
                    "low" => QualityPreset::Low,
                    _ => return Err("Expected: auto, high, medium, or low".into()),
                };
            }
            "mutebydefault" | "mute" => self.mute_by_default = parse_bool(value)?,
            "volume" => {
                let v = value.parse::<f32>().map_err(|_| "Expected number 0..100 or 0.0..1.0")?;
                self.volume = if v > 1.0 { v / 100.0 } else { v };
            }
            "playbackspeed" | "speed" => {
                self.playback_speed = value.parse::<f64>().map_err(|_| "Expected number 0.25..4.0")?;
            }
            "occlusiontimeoutsec" | "deepsleepsec" => {
                self.occlusion_timeout_sec = value.parse::<u32>().map_err(|_| "Expected integer 0..300")?;
            }
            "occlusionpollms" => {
                self.occlusion_poll_ms = value.parse::<u32>().map_err(|_| "Expected integer 50..5000")?;
            }
            "checkforupdatesonlaunch" => self.check_for_updates_on_launch = parse_bool(value)?,
            "updaterepo" => self.update_repo = value.trim().to_string(),
            "skipupdateversion" => self.skip_update_version = value.trim().to_string(),
            "catalogurl" => self.catalog_url = value.trim().to_string(),
            "pexelsapikey" => self.pexels_api_key = value.trim().to_string(),
            "moewallscategory" => self.moewalls_category = value.trim().to_string(),
            "librarycount" => {
                self.library_count = value.parse::<u32>().map_err(|_| "Expected integer 6..96")?;
            }
            _ => return Err(format!("Unknown config key: {key}")),
        }
        self.clamp();
        Ok(())
    }
}

fn normalize_key(k: &str) -> String {
    k.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

fn parse_bool(s: &str) -> Result<bool, String> {
    match s.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "on" | "yes" => Ok(true),
        "false" | "0" | "off" | "no" => Ok(false),
        _ => Err("Expected boolean: true/false or on/off".into()),
    }
}

fn value_to_string(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_user_profile() {
        let cfg = Config::default();
        assert_eq!(cfg.auto_pause_mode, AutoPauseMode::MaximizedFullscreen);
        assert!(cfg.pause_on_battery);
        assert_eq!(cfg.scaling, ScalingMode::Cover);
        assert_eq!(cfg.profile, QualityProfile::P1080F30);
        assert_eq!(cfg.target_fps, 30);
        assert!(cfg.auto_optimize);
        assert!(cfg.mute_by_default);
        assert!(cfg.check_for_updates_on_launch);
        assert_eq!(cfg.update_repo, "jahid-ekbal/flash-r");
    }

    #[test]
    fn config_roundtrip_and_clamping() {
        let dir = std::env::temp_dir().join(format!("flash_r_cfg_test_{}", std::process::id()));
        let paths = AppPaths::from_roots(true, dir.clone(), dir.clone(), dir.clone());
        let mut cfg = Config::default();
        cfg.set_key("playback_speed", "9.9").unwrap();
        cfg.set_key("occlusion_poll_ms", "1200").unwrap();
        cfg.set_key("auto-pause-mode", "fullscreen-only").unwrap();
        cfg.save(&paths).unwrap();

        let loaded = Config::load(&paths);
        assert_eq!(loaded.playback_speed, 4.0);
        assert_eq!(loaded.occlusion_poll_ms, 1200);
        assert_eq!(loaded.auto_pause_mode, AutoPauseMode::FullscreenOnly);
        assert!(!loaded.pause_when_maximized);
        assert!(loaded.pause_on_fullscreen);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_config_falls_back_cleanly() {
        let dir = std::env::temp_dir().join(format!("flash_r_corrupt_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("config.json"), "{broken json").unwrap();
        let paths = AppPaths::from_roots(true, dir.clone(), dir.clone(), dir.clone());
        let loaded = Config::load(&paths);
        assert_eq!(loaded.target_fps, 30);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn quality_profiles_parse_and_sync_fps() {
        assert_eq!(QualityProfile::ALL.len(), 9);
        let mut cfg = Config::default();
        cfg.set_key("profile", "480p25").unwrap();
        assert_eq!(cfg.profile, QualityProfile::P480F25);
        assert_eq!(cfg.target_fps, 25);
        cfg.set_key("profile", "2k").unwrap();
        assert_eq!(cfg.profile, QualityProfile::P2kF30);
        assert_eq!(cfg.target_fps, 30);
        cfg.set_key("profile", "original").unwrap();
        assert!(!cfg.auto_optimize);
        cfg.set_key("profile", "1080p60").unwrap();
        assert_eq!(cfg.target_fps, 60);
        assert!(cfg.auto_optimize);
    }
}
