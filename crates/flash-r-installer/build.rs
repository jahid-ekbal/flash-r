fn main() {
    println!("cargo::rustc-check-cfg=cfg(has_embedded_payload)");
    println!("cargo:rerun-if-env-changed=FLASH_R_EMBED_ZIP");
    println!("cargo:rerun-if-changed=../../resources/app.ico");
    println!("cargo:rerun-if-changed=../../resources/app.manifest");

    if let Ok(zip_path) = std::env::var("FLASH_R_EMBED_ZIP") {
        let p = std::path::Path::new(&zip_path);
        if p.is_file() {
            let abs = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
            // Strip Windows verbatim prefix `\\?\` so `include_bytes!` works consistently.
            let abs_str = abs.to_string_lossy();
            let clean = abs_str.strip_prefix("\\\\?\\").unwrap_or(&abs_str);
            println!("cargo:rustc-cfg=has_embedded_payload");
            println!("cargo:rustc-env=FLASH_R_EMBED_ZIP={clean}");
            println!("cargo:rerun-if-changed={clean}");
        } else {
            println!("cargo:warning=FLASH_R_EMBED_ZIP path does not exist: {zip_path}");
        }
    }

    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
    let ico_path = std::path::Path::new(&manifest_dir).join("../../resources/app.ico");
    let manifest_path = std::path::Path::new(&manifest_dir).join("../../resources/app.manifest");
    if ico_path.exists() {
        let mut res = winresource::WindowsResource::new();
        res.set_icon(&ico_path.to_string_lossy());
        res.set("ProductName", "Flash-R Setup");
        res.set("FileDescription", "Flash-R Standalone Offline Installer & Uninstaller");
        res.set("CompanyName", "Flash-R Contributors");
        res.set("LegalCopyright", "Copyright (C) 2026 Flash-R Contributors. Apache-2.0.");
        res.set("OriginalFilename", "Flash-R-Installer.exe");
        res.set("InternalName", "Flash-R-Installer");
        if manifest_path.exists()
            && let Ok(xml) = std::fs::read_to_string(&manifest_path)
        {
            res.set_manifest(&xml);
        }
        if let Err(e) = res.compile() {
            println!("cargo:warning=Failed to embed installer resources: {e}");
        }
    }
}
