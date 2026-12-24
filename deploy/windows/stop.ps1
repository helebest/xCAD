$ErrorActionPreference = 'Stop'

$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$AppDir = Split-Path -Parent $ScriptDir
$BinPath = Join-Path $AppDir 'xcad-server.exe'
$PidFile = Join-Path $AppDir 'xcad-server.pid'
$TaskName = 'xCADServer'

if (-not (Test-Path $PidFile)) {
    $task = Get-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue
    if ($task -and $task.State -eq 'Running') {
        Write-Host "[xcad] Stopping Scheduled Task '$TaskName'..."
        Stop-ScheduledTask -TaskName $TaskName
        Write-Host "[xcad] Stopped Scheduled Task '$TaskName'."
        exit 0
    }
    $activeProcs = @(Get-Process -Name 'xcad-server' -ErrorAction SilentlyContinue | Where-Object {
        try { $_.Path -eq $BinPath } catch { $false }
    })
    if ($activeProcs.Count -gt 0) {
        $ids = ($activeProcs | ForEach-Object { $_.Id }) -join ', '
        Write-Error "[xcad] No PID file found, but xcad-server.exe from '$BinPath' is still running (PID: $ids). Stop it via 'Stop-ScheduledTask -TaskName $TaskName' or 'Stop-Process -Id $ids'."
        exit 1
    }
    Write-Host "[xcad] Not running (no PID file at $PidFile)."
    exit 0
}

$pidRaw = (Get-Content -Path $PidFile -ErrorAction SilentlyContinue | Select-Object -First 1)
if (-not ($pidRaw -match '^\d+$')) {
    Remove-Item -Path $PidFile -Force -ErrorAction SilentlyContinue
    Write-Host "[xcad] Removed invalid PID file."
    exit 0
}

$proc = Get-Process -Id ([int]$pidRaw) -ErrorAction SilentlyContinue
if (-not $proc) {
    Remove-Item -Path $PidFile -Force -ErrorAction SilentlyContinue
    Write-Host "[xcad] Stale PID file removed; server is not running."
    exit 0
}

if ($proc.ProcessName -ne 'xcad-server') {
    Remove-Item -Path $PidFile -Force -ErrorAction SilentlyContinue
    Write-Warning "[xcad] PID $($proc.Id) belongs to '$($proc.ProcessName)', not 'xcad-server'; refusing to stop unrelated process and removed stale PID file."
    exit 0
}

Write-Host "[xcad] Stopping xcad-server.exe (PID $($proc.Id))..."
Stop-Process -Id $proc.Id -Force
Remove-Item -Path $PidFile -Force -ErrorAction SilentlyContinue
Write-Host "[xcad] Stopped."
