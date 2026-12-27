param(
    [int]$Seconds = 5,
    [string]$Label = "profile"
)

$ErrorActionPreference = 'Stop'
Write-Host "=== Flash-R TaskMgr Benchmark [$Label] (${Seconds}s) ==="
foreach ($name in @("flash-r-engine", "flash-r-video")) {
    $proc = Get-Process -Name $name -ErrorAction SilentlyContinue | Select-Object -First 1
    if (-not $proc) {
        Write-Host "  $name : not running (0 MB / 0%)"
        continue
    }
    $privWs = @()
    $totWs = @()
    $privC = @()
    $ioR = @()
    $cpu0 = $proc.TotalProcessorTime.TotalMilliseconds
    $t0 = Get-Date
    for ($i = 0; $i -lt $Seconds; $i++) {
        Start-Sleep -Seconds 1
        $proc.Refresh()
        if ($proc.HasExited) { break }
        $cim = Get-CimInstance Win32_PerfFormattedData_PerfProc_Process -Filter "IDProcess=$($proc.Id)" -ErrorAction SilentlyContinue
        if ($cim) {
            $privWs += [math]::Round($cim.WorkingSetPrivate / 1MB, 2)
            $ioR += [math]::Round($cim.IOReadBytesPersec / 1MB, 2)
        }
        $totWs += [math]::Round($proc.WorkingSet64 / 1MB, 2)
        $privC += [math]::Round($proc.PrivateMemorySize64 / 1MB, 2)
    }
    $elapsedMs = ((Get-Date) - $t0).TotalMilliseconds
    $cpu1 = if (-not $proc.HasExited) { $proc.TotalProcessorTime.TotalMilliseconds } else { $cpu0 }
    $cpuPct = if ($elapsedMs -gt 0) {
        [math]::Round((($cpu1 - $cpu0) / $elapsedMs / [Environment]::ProcessorCount) * 100, 2)
    } else { 0 }

    $avgPws = if ($privWs.Count) { [math]::Round(($privWs | Measure-Object -Average).Average, 2) } else { 0 }
    $avgTws = if ($totWs.Count) { [math]::Round(($totWs | Measure-Object -Average).Average, 2) } else { 0 }
    $avgPc  = if ($privC.Count) { [math]::Round(($privC | Measure-Object -Average).Average, 2) } else { 0 }
    $avgIo  = if ($ioR.Count) { [math]::Round(($ioR | Measure-Object -Average).Average, 2) } else { 0 }

    Write-Host "  $name (PID $($proc.Id)) -> TaskMgr Private WS: $avgPws MB | Total WS: $avgTws MB | Commit: $avgPc MB | Disk: $avgIo MB/s | CPU: $cpuPct % | Threads: $($proc.Threads.Count)"
    $gpu = (Get-Counter "\GPU Engine(*pid_$($proc.Id)_*)\Utilization Percentage" -ErrorAction SilentlyContinue).CounterSamples | Where-Object { $_.CookedValue -gt 0.01 }
    if ($gpu) {
        foreach ($g in $gpu) {
            $eng = ($g.InstanceName -replace '.*engtype_','')
            Write-Host "    GPU [$eng]: $([math]::Round($g.CookedValue, 2)) %"
        }
    } else {
        Write-Host "    GPU: 0 %"
    }
}
