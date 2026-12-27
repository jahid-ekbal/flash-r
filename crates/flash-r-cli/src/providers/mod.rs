pub mod catalog;
pub mod moewalls;
pub mod pexels;
pub mod steam;

use flash_r_common::config::Config;
use flash_r_common::library::WallpaperEntry;
use flash_r_common::paths::AppPaths;

pub const MOEWALLS_CATEGORIES: &[&str] = &[
    "",
    "anime",
    "games",
    "landscape",
    "fantasy",
    "sci-fi",
    "abstract",
    "animal",
    "vehicle",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderKind {
    MoeWalls,
    Pexels,
    Steam,
    Catalog,
}

impl ProviderKind {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "moewalls" | "mw" => Some(Self::MoeWalls),
            "pexels" | "px" => Some(Self::Pexels),
            "steam" | "workshop" | "sw" => Some(Self::Steam),
            "catalog" | "json" => Some(Self::Catalog),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::MoeWalls => "MoeWalls",
            Self::Pexels => "Pexels",
            Self::Steam => "Steam Workshop",
            Self::Catalog => "Custom Catalog",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::MoeWalls => Self::Pexels,
            Self::Pexels => Self::Steam,
            Self::Steam => Self::Catalog,
            Self::Catalog => Self::MoeWalls,
        }
    }

    pub fn prev(self) -> Self {
        match self {
            Self::MoeWalls => Self::Catalog,
            Self::Catalog => Self::Steam,
            Self::Steam => Self::Pexels,
            Self::Pexels => Self::MoeWalls,
        }
    }
}

pub fn list_from_provider(
    kind: ProviderKind,
    cfg: &Config,
    paths: &AppPaths,
    category: &str,
    query: &str,
    limit: usize,
) -> Result<Vec<WallpaperEntry>, String> {
    match kind {
        ProviderKind::MoeWalls => moewalls::fetch_listing(paths, category, query, limit),
        ProviderKind::Pexels => pexels::fetch_listing(cfg, paths, query, limit),
        ProviderKind::Steam => steam::fetch_listing(paths, query, limit),
        ProviderKind::Catalog => catalog::fetch_listing(cfg, paths, query, limit),
    }
}

pub fn resolve_provider_item(
    kind: ProviderKind,
    cfg: &Config,
    paths: &AppPaths,
    entry: &mut WallpaperEntry,
) -> Result<(), String> {
    match kind {
        ProviderKind::MoeWalls => moewalls::resolve(cfg, paths, entry),
        ProviderKind::Steam => steam::resolve(paths, entry),
        ProviderKind::Pexels | ProviderKind::Catalog => Ok(()),
    }
}
