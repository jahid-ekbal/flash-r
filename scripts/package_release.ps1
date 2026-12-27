param(
    [switch]$SkipBuild
)

$ErrorActionPreference = 'Stop'
$root = (Get-Location).Path
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE ".cargo" }

# Apply portable path remapping so release binaries never embed local usernames/paths.
$env:RUSTFLAGS = "-C link-arg=/DYNAMICBASE -C link-arg=/NXCOMPAT -C link-arg=/HIGHENTROPYVA -C link-arg=/OPT:REF -C link-arg=/OPT:ICF -C link-arg=/DEBUG:NONE --remap-path-prefix=$root=/flash-r --remap-path-prefix=$cargoHome=/cargo"

if (-not $SkipBuild) {
    cargo build --workspace --release
    if ($LASTEXITCODE -ne 0) { throw "Release build failed" }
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

$instDst = Join-Path $dist "Flash-R-Installer.exe"
Copy-Item "target\release\Flash-R-Installer.exe" $instDst

$zipHash = (Get-FileHash -Algorithm SHA256 $zipPath).Hash.ToLower()
$instHash = (Get-FileHash -Algorithm SHA256 $instDst).Hash.ToLower()

$verJson = Get-Content "version.json" -Raw | ConvertFrom-Json
$verJson.portable_zip_sha256 = $zipHash
$verJson.installer_sha256 = $instHash
$verJson | ConvertTo-Json -Depth 4 | Set-Content (Join-Path $dist "version.json") -Encoding UTF8

Get-ChildItem $dist | Select-Object Name, Length | Format-Table -AutoSize
Write-Host "SHA-256 portable zip : $zipHash"
Write-Host "SHA-256 installer    : $instHash"
