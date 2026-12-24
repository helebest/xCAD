$ErrorActionPreference = 'Stop'

$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$AppDir = Split-Path -Parent $ScriptDir
$BinPath = Join-Path $AppDir 'xcad-server.exe'
$EnvFile = Join-Path $AppDir '.env'
$PidFile = Join-Path $AppDir 'xcad-server.pid'

if (Test-Path $EnvFile) {
    foreach ($rawLine in Get-Content -Path $EnvFile -Encoding UTF8) {
        $line = $rawLine.Trim()
        if (-not $line -or $line.StartsWith('#')) { continue }
        $idx = $line.IndexOf('=')
        if ($idx -lt 1) { continue }
        $k = $line.Substring(0, $idx).Trim()
        $v = $line.Substring($idx + 1).Trim()
        [Environment]::SetEnvironmentVariable($k, $v, 'Process')
    }
}

if (Test-Path $PidFile) {
    $pidRaw = (Get-Content -Path $PidFile -ErrorAction SilentlyContinue | Select-Object -First 1)
    if ($pidRaw -match '^\d+$') {
        $proc = Get-Process -Id ([int]$pidRaw) -ErrorAction SilentlyContinue
        if ($proc -and $proc.ProcessName -eq 'xcad-server') {
            Write-Host "[xcad] Process: running (PID $pidRaw)"
        } else {
            Write-Host "[xcad] Process: stopped (stale PID file)"
        }
    } else {
        Write-Host "[xcad] Process: stopped (stale PID file)"
    }
} else {
    Write-Host "[xcad] Process: no PID file (may be managed by Scheduled Task)"
}

if (-not (Test-Path $BinPath)) {
    throw "Server executable not found: $BinPath"
}

$ver = (& $BinPath --version 2>$null)
Write-Host "[xcad] Version: $ver"
& $BinPath --healthcheck 2>$null | Out-Null
if ($LASTEXITCODE -eq 0) {
    $addr = if ($env:XCAD_ADDR) { $env:XCAD_ADDR } else { '0.0.0.0:8090' }
    Write-Host "[xcad] Health:  OK ($addr/healthz)"
    exit 0
} else {
    Write-Host "[xcad] Health:  UNHEALTHY"
    exit 1
}
