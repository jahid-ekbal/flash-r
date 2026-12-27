fn main() {
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
    let ico_path = std::path::Path::new(&manifest_dir).join("../../resources/app.ico");
    let manifest_path = std::path::Path::new(&manifest_dir).join("../../resources/app.manifest");
    if ico_path.exists() {
        let mut res = winresource::WindowsResource::new();
        res.set_icon(&ico_path.to_string_lossy());
        res.set("ProductName", "Flash-R");
        res.set("FileDescription", "Flash-R Background Wallpaper Engine");
        res.set("CompanyName", "Flash-R Contributors");
        res.set("LegalCopyright", "Copyright (C) 2026 Flash-R Contributors. Apache-2.0.");
        res.set("OriginalFilename", "flash-r-engine.exe");
        res.set("InternalName", "flash-r-engine");
        if manifest_path.exists()
            && let Ok(xml) = std::fs::read_to_string(&manifest_path)
        {
            res.set_manifest(&xml);
        }
        if let Err(e) = res.compile() {
            println!("cargo:warning=Failed to embed Windows resources: {e}");
        }
    }
    println!("cargo:rerun-if-changed=../../resources/app.ico");
    println!("cargo:rerun-if-changed=../../resources/app.manifest");
}
