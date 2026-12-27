use crate::config::{Config, QualityPreset};
use crate::from_wide_null;
use serde::{Deserialize, Serialize};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter1, IDXGIFactory1};
use windows::Win32::Media::MediaFoundation::{
    MF_E_NOT_INITIALIZED, MFStartup, MFVideoFormat_AV1, MFVideoFormat_H264, MFVideoFormat_HEVC,
    MFVideoFormat_VP90, MFT_CATEGORY_VIDEO_DECODER, MFT_ENUM_FLAG_ALL, MFT_REGISTER_TYPE_INFO,
    MFTEnumEx, MF_VERSION, MFMediaType_Video,
};
use windows::Win32::System::Com::{CoTaskMemFree, CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::System::SystemInformation::{
    GetSystemInfo, GlobalMemoryStatusEx, MEMORYSTATUSEX, SYSTEM_INFO,
};
use windows::core::GUID;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CodecSupport {
    pub h264: bool,
    pub hevc: bool,
    pub vp9: bool,
    pub av1: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HardwareInfo {
    pub cores: u32,
    pub ram_gb: u64,
    pub gpu_name: String,
    pub vram_mb: u64,
    pub dedicated_gpu: bool,
    pub tier: u8,
    pub tier_label: String,
    pub codecs: CodecSupport,
}

pub fn detect_hardware() -> HardwareInfo {
    let cores = unsafe {
        let mut si = SYSTEM_INFO::default();
        GetSystemInfo(&mut si);
        si.dwNumberOfProcessors.max(1)
    };

    let ram_gb = unsafe {
        let mut ms = MEMORYSTATUSEX {
            dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        if GlobalMemoryStatusEx(&mut ms).is_ok() {
            ms.ullTotalPhys / (1024 * 1024 * 1024)
        } else {
            0
        }
    };

    let (gpu_name, vram_mb) = detect_primary_gpu();
    let dedicated_gpu = vram_mb >= 1024;
    let tier = if cores >= 8 && ram_gb >= 16 && vram_mb >= 3000 {
        2
    } else if cores >= 4 && ram_gb >= 8 {
        1
    } else {
        0
    };
    let tier_label = match tier {
        2 => "high-end",
        1 => "mid-range",
        _ => "low-end",
    }
    .to_string();

    let codecs = probe_video_decoders();
    HardwareInfo {
        cores,
        ram_gb,
        gpu_name,
        vram_mb,
        dedicated_gpu,
        tier,
        tier_label,
        codecs,
    }
}

fn detect_primary_gpu() -> (String, u64) {
    unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else {
            return ("Unknown GPU".to_string(), 0);
        };
        let mut best_name = "Microsoft Basic Render Driver".to_string();
        let mut best_vram: u64 = 0;
        let mut idx = 0u32;
        while let Ok(adapter) = factory.EnumAdapters1(idx) {
            idx += 1;
            let adapter: IDXGIAdapter1 = adapter;
            if let Ok(desc) = adapter.GetDesc1() {
                let name = from_wide_null(&desc.Description);
                if name.contains("Basic Render") {
                    continue;
                }
                let mb = (desc.DedicatedVideoMemory as u64) / (1024 * 1024);
                if mb >= best_vram {
                    best_vram = mb;
                    best_name = name;
                }
            }
        }
        (best_name, best_vram)
    }
}

pub fn probe_video_decoders() -> CodecSupport {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let _ = MFStartup(MF_VERSION, 0);
        CodecSupport {
            h264: has_decoder(MFVideoFormat_H264),
            hevc: has_decoder(MFVideoFormat_HEVC),
            vp9: has_decoder(MFVideoFormat_VP90),
            av1: has_decoder(MFVideoFormat_AV1),
        }
    }
}

fn has_decoder(subtype: GUID) -> bool {
    let input = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: subtype,
    };
    unsafe {
        let mut activates = std::ptr::null_mut();
        let mut count = 0u32;
        let hr = MFTEnumEx(
            MFT_CATEGORY_VIDEO_DECODER,
            MFT_ENUM_FLAG_ALL,
            Some(&input),
            None,
            &mut activates,
            &mut count,
        );
        if hr == Err(MF_E_NOT_INITIALIZED.into()) {
            return false;
        }
        let found = hr.is_ok() && count > 0;
        if !activates.is_null() {
            for i in 0..(count as usize) {
                let item = std::ptr::read(activates.add(i));
                drop(item);
            }
            CoTaskMemFree(Some(activates.cast()));
        }
        found
    }
}

/// Apply hardware-aware recommendations to `cfg`.
pub fn auto_tune(cfg: &mut Config, hw: &HardwareInfo) {
    match hw.tier {
        2 => {
            cfg.quality = QualityPreset::High;
            cfg.low_end_mode = false;
            cfg.target_fps = 60;
        }
        1 => {
            cfg.quality = QualityPreset::Medium;
            cfg.low_end_mode = !hw.dedicated_gpu;
            cfg.target_fps = if hw.dedicated_gpu { 60 } else { 30 };
        }
        _ => {
            cfg.quality = QualityPreset::Low;
            cfg.low_end_mode = true;
            cfg.target_fps = 30;
        }
    }
}
