param(
    [string]$EngineExe = ".\target\release\flash-r-engine.exe",
    [string]$CliExe = ".\target\release\flash-r.exe",
    [int]$Seconds = 15,
    [string]$Label = "baseline"
)

$ErrorActionPreference = 'Stop'
if (-not (Test-Path $EngineExe)) { throw "Engine binary not found: $EngineExe" }

$proc = Get-Process -Name "flash-r-engine" -ErrorAction SilentlyContinue | Select-Object -First 1
$started = $false
if (-not $proc) {
    $proc = Start-Process -FilePath (Resolve-Path $EngineExe) -ArgumentList "--render" -PassThru
    $started = $true
    Start-Sleep -Seconds 2
}

$samplesPriv = @()
$samplesWs = @()
$cpu0 = $proc.TotalProcessorTime.TotalMilliseconds
$t0 = Get-Date

for ($i = 0; $i -lt $Seconds; $i++) {
    Start-Sleep -Seconds 1
    $proc.Refresh()
    if ($proc.HasExited) { break }
    $samplesPriv += [math]::Round($proc.PrivateMemorySize64 / 1MB, 2)
    $samplesWs += [math]::Round($proc.WorkingSet64 / 1MB, 2)
}

$elapsedMs = ((Get-Date) - $t0).TotalMilliseconds
$cpu1 = if (-not $proc.HasExited) { $proc.TotalProcessorTime.TotalMilliseconds } else { $cpu0 }
$cpuPct = if ($elapsedMs -gt 0) {
    [math]::Round((($cpu1 - $cpu0) / $elapsedMs / [Environment]::ProcessorCount) * 100, 2)
} else { 0 }

$avgPriv = if ($samplesPriv.Count -gt 0) { [math]::Round(($samplesPriv | Measure-Object -Average).Average, 2) } else { 0 }
$avgWs = if ($samplesWs.Count -gt 0) { [math]::Round(($samplesWs | Measure-Object -Average).Average, 2) } else { 0 }
$peakWs = if ($samplesWs.Count -gt 0) { ($samplesWs | Measure-Object -Maximum).Maximum } else { 0 }

Write-Host "=== Flash-R Benchmark [$Label] (${Seconds}s) ==="
Write-Host "PID: $($proc.Id)"
Write-Host "Avg Private Bytes : $avgPriv MB"
Write-Host "Avg Working Set   : $avgWs MB"
Write-Host "Peak Working Set  : $peakWs MB"
Write-Host "Avg Total CPU     : $cpuPct %"

# Attempt optional GPU Engine utilization check via Windows PDH counters.
try {
    $gpuSamples = (Get-Counter "\GPU Engine(*pid_$($proc.Id)_*)\Utilization Percentage" -ErrorAction SilentlyContinue).CounterSamples
    if ($gpuSamples) {
        $gpuSum = [math]::Round(($gpuSamples | Measure-Object -Property CookedValue -Sum).Sum, 2)
        Write-Host "GPU Engine Sum    : $gpuSum %"
    } else {
        Write-Host "GPU Engine Sum    : 0 % (idle / no GPU context active)"
    }
} catch {
    Write-Host "GPU Engine Sum    : unavailable"
}

if ($started -and (Test-Path $CliExe)) {
    & $CliExe stop | Out-Null
}
