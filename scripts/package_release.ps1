param(
    [switch]$SkipBuild,
    [switch]$SyncVersionJson
)

$ErrorActionPreference = 'Stop'
$root = (Get-Location).Path
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE ".cargo" }

# Static CRT (+crt-static) removes all VCRUNTIME140 / api-ms-win-crt dependencies so
# Flash-R runs on any fresh Windows 10/11 PC with zero external redistributables.
# Portable path remapping ensures release binaries never embed local usernames/paths.
$env:RUSTFLAGS = "-C target-feature=+crt-static -C link-arg=/DYNAMICBASE -C link-arg=/NXCOMPAT -C link-arg=/HIGHENTROPYVA -C link-arg=/OPT:REF -C link-arg=/OPT:ICF -C link-arg=/DEBUG:NONE --remap-path-prefix=$root=/flash-r --remap-path-prefix=$cargoHome=/cargo"

if (-not $SkipBuild) {
    Remove-Item Env:FLASH_R_EMBED_ZIP -ErrorAction SilentlyContinue
    cargo build --release -p flash-r-common -p flash-r-engine -p flash-r-video -p flash-r-cli
    if ($LASTEXITCODE -ne 0) { throw "Release build failed for core binaries" }
}

$dist = Join-Path $root "dist"
if (Test-Path $dist) { Remove-Item -Recurse -Force $dist }
New-Item -ItemType Directory -Force -Path $dist | Out-Null

$stage = Join-Path $dist "portable_stage"
New-Item -ItemType Directory -Force -Path $stage | Out-Null
Copy-Item "target\release\flash-r.exe" $stage
Copy-Item "target\release\flash-r-engine.exe" $stage
Copy-Item "target\release\flash-r-video.exe" $stage
Copy-Item "LICENSE" $stage
Copy-Item "README.md" $stage
New-Item -ItemType File -Force -Path (Join-Path $stage "portable.flag") | Out-Null

$zipPath = Join-Path $dist "flash-r-portable.zip"
Compress-Archive -Path "$stage\*" -DestinationPath $zipPath -CompressionLevel Optimal
Remove-Item -Recurse -Force $stage

# Build Flash-R-Installer.exe with the portable zip embedded for 100% offline standalone install.
$env:FLASH_R_EMBED_ZIP = $zipPath
try {
    if (-not $SkipBuild) {
        cargo build --release -p flash-r-installer
        if ($LASTEXITCODE -ne 0) { throw "Release build failed for standalone installer" }
    }
} finally {
    Remove-Item Env:FLASH_R_EMBED_ZIP -ErrorAction SilentlyContinue
}

$instDst = Join-Path $dist "Flash-R-Installer.exe"
Copy-Item "target\release\Flash-R-Installer.exe" $instDst

$zipHash = (Get-FileHash -Algorithm SHA256 $zipPath).Hash.ToLower()
$instHash = (Get-FileHash -Algorithm SHA256 $instDst).Hash.ToLower()

$rawVer = Get-Content "version.json" -Raw | ConvertFrom-Json
$outObj = [ordered]@{
    version = $rawVer.version
    notes_url = $rawVer.notes_url
    portable_zip_url = $rawVer.portable_zip_url
    portable_zip_sha256 = $zipHash
    installer_url = $rawVer.installer_url
    installer_sha256 = $instHash
}
$outJson = ($outObj | ConvertTo-Json -Depth 4) -replace "`r`n", "`n"
[System.IO.File]::WriteAllText((Join-Path $dist "version.json"), "$outJson`n", [System.Text.UTF8Encoding]::new($false))
if ($SyncVersionJson) {
    [System.IO.File]::WriteAllText((Join-Path $root "version.json"), "$outJson`n", [System.Text.UTF8Encoding]::new($false))
}

Get-ChildItem $dist | Select-Object Name, Length | Format-Table -AutoSize
Write-Host "SHA-256 portable zip : $zipHash"
Write-Host "SHA-256 installer    : $instHash"
