$ErrorActionPreference = 'Stop'

$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$AppDir = Split-Path -Parent $ScriptDir
$PidFile = Join-Path $AppDir 'xcad-server.pid'

if (-not (Test-Path $PidFile)) {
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
