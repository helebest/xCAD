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
        if (-not ($k -match '^[A-Za-z_][A-Za-z0-9_]*$')) { continue }
        $v = $line.Substring($idx + 1).Trim()
        if (($v.StartsWith('"') -and $v.EndsWith('"') -and $v.Length -ge 2) -or ($v.StartsWith("'") -and $v.EndsWith("'") -and $v.Length -ge 2)) {
            $v = $v.Substring(1, $v.Length - 2)
        } else {
            if ($v -match '^(.*?)\s+#.*$') {
                $v = $Matches[1].TrimEnd()
            } elseif ($v -match '^\s*#') {
                $v = ''
            }
        }
        if ([string]::IsNullOrEmpty([Environment]::GetEnvironmentVariable($k, 'Process'))) {
            [Environment]::SetEnvironmentVariable($k, $v, 'Process')
        }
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

$prevEap = $ErrorActionPreference
$ErrorActionPreference = 'Continue'
try {
    $ver = (& $BinPath --version 2>$null)
    Write-Host "[xcad] Version: $ver"
    & $BinPath --healthcheck 2>$null | Out-Null
    $hcCode = $LASTEXITCODE
} finally {
    $ErrorActionPreference = $prevEap
}

if ($hcCode -eq 0) {
    $addr = if ($env:XCAD_ADDR) { $env:XCAD_ADDR } else { '0.0.0.0:8090' }
    Write-Host "[xcad] Health:  OK ($addr/healthz)"
    exit 0
} else {
    Write-Host "[xcad] Health:  UNHEALTHY"
    exit 1
}
