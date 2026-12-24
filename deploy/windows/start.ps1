# xCAD Windows Server Launcher
# Usage: .\scripts\start.ps1 [-Foreground] [-GenerateBearerSecret]
[CmdletBinding()]
param(
    [switch]$Foreground,
    [switch]$GenerateBearerSecret
)

$ErrorActionPreference = 'Stop'

$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$AppDir = Split-Path -Parent $ScriptDir
$BinPath = Join-Path $AppDir 'xcad-server.exe'
$EnvFile = Join-Path $AppDir '.env'
$EnvExample = Join-Path $AppDir 'config\.env.example'
$PidFile = Join-Path $AppDir 'xcad-server.pid'
$LogDir = Join-Path $AppDir 'logs'
$StdOutLog = Join-Path $LogDir 'xcad-server.out.log'
$StdErrLog = Join-Path $LogDir 'xcad-server.err.log'

function Get-LanIpv4Addresses {
    try {
        Get-NetIPAddress -AddressFamily IPv4 -ErrorAction Stop |
            Where-Object {
                $_.IPAddress -notmatch '^127\.' -and
                $_.IPAddress -notmatch '^169\.254\.' -and
                $_.PrefixOrigin -ne 'WellKnown'
            } |
            Select-Object -ExpandProperty IPAddress -Unique
    } catch {
        @()
    }
}

function Set-EnvKey {
    param(
        [string]$FilePath,
        [string]$Key,
        [string]$Value
    )
    $lines = Get-Content -Path $FilePath -Encoding UTF8
    $pattern = "^#?\s*$([regex]::Escape($Key))="
    $replaced = $false
    $out = New-Object System.Collections.Generic.List[string]
    foreach ($line in $lines) {
        if ($line -match $pattern) {
            if (-not $replaced) {
                $out.Add("$Key=$Value")
                $replaced = $true
            }
        } else {
            $out.Add($line)
        }
    }
    if (-not $replaced) {
        $out.Add("$Key=$Value")
    }
    Set-Content -Path $FilePath -Value $out -Encoding UTF8
}

function Import-DotEnv {
    param([string]$FilePath)
    foreach ($rawLine in Get-Content -Path $FilePath -Encoding UTF8) {
        $line = $rawLine.Trim()
        if (-not $line -or $line.StartsWith('#')) { continue }
        $idx = $line.IndexOf('=')
        if ($idx -lt 1) { continue }
        $k = $line.Substring(0, $idx).Trim()
        $v = $line.Substring($idx + 1).Trim()
        if (($v.StartsWith('"') -and $v.EndsWith('"')) -or ($v.StartsWith("'") -and $v.EndsWith("'"))) {
            $v = $v.Substring(1, $v.Length - 2)
        }
        [Environment]::SetEnvironmentVariable($k, $v, 'Process')
    }
}

if (-not (Test-Path $EnvFile)) {
    if (-not (Test-Path $EnvExample)) {
        throw "Missing configuration template: $EnvExample"
    }
    Copy-Item -Path $EnvExample -Destination $EnvFile -Force
    $port = '8090'
    $hosts = New-Object System.Collections.Generic.List[string]
    $hosts.Add('localhost')
    $hosts.Add("localhost:$port")
    $hosts.Add('127.0.0.1')
    $hosts.Add("127.0.0.1:$port")
    if ($env:COMPUTERNAME) {
        $hosts.Add($env:COMPUTERNAME)
        $hosts.Add("$($env:COMPUTERNAME):$port")
    }
    foreach ($ip in (Get-LanIpv4Addresses)) {
        $hosts.Add($ip)
        $hosts.Add("${ip}:$port")
    }
    $hostsJoined = ($hosts | Select-Object -Unique) -join ','
    Set-EnvKey -FilePath $EnvFile -Key 'XCAD_ALLOWED_HOSTS' -Value $hostsJoined
    Write-Host "[xcad] Initialized $EnvFile (XCAD_ALLOWED_HOSTS=$hostsJoined)"
}

if ($GenerateBearerSecret) {
    $bytes = New-Object byte[] 32
    $rng = [System.Security.Cryptography.RandomNumberGenerator]::Create()
    try {
        $rng.GetBytes($bytes)
    } finally {
        $rng.Dispose()
    }
    $secret = -join ($bytes | ForEach-Object { $_.ToString('x2') })
    Set-EnvKey -FilePath $EnvFile -Key 'XCAD_AUTH_MODE' -Value 'bearer'
    Set-EnvKey -FilePath $EnvFile -Key 'XCAD_ALLOW_INSECURE_OPEN' -Value '0'
    Set-EnvKey -FilePath $EnvFile -Key 'XCAD_AUTH_SECRET' -Value $secret
    Write-Host "[xcad] Configured bearer mode in $EnvFile with a new 256-bit XCAD_AUTH_SECRET."
    Write-Host "[xcad] Start xCAD with: .\scripts\start.ps1"
    exit 0
}

if (-not (Test-Path $BinPath)) {
    throw "Server executable not found: $BinPath"
}

Import-DotEnv -FilePath $EnvFile

if (-not $env:XCAD_ADDR) { $env:XCAD_ADDR = '0.0.0.0:8090' }
if (-not $env:XCAD_DATA_DIR) { $env:XCAD_DATA_DIR = Join-Path $AppDir 'data' }
if (-not $env:XCAD_STATIC_DIR) { $env:XCAD_STATIC_DIR = Join-Path $AppDir 'web-dist' }
if (-not $env:XCAD_ASSETS_DIR) { $env:XCAD_ASSETS_DIR = Join-Path $AppDir 'assets' }

New-Item -ItemType Directory -Force -Path $env:XCAD_DATA_DIR | Out-Null
New-Item -ItemType Directory -Force -Path $LogDir | Out-Null

if ($Foreground) {
    & $BinPath
    exit $LASTEXITCODE
}

if (Test-Path $PidFile) {
    $existingPid = (Get-Content -Path $PidFile -ErrorAction SilentlyContinue | Select-Object -First 1)
    if ($existingPid -match '^\d+$') {
        $existingProc = Get-Process -Id ([int]$existingPid) -ErrorAction SilentlyContinue
        if ($existingProc -and $existingProc.ProcessName -eq 'xcad-server') {
            Write-Host "[xcad] Already running (PID $existingPid)."
            exit 0
        }
    }
    Remove-Item -Path $PidFile -Force -ErrorAction SilentlyContinue
}

$proc = Start-Process -FilePath $BinPath `
    -WorkingDirectory $AppDir `
    -RedirectStandardOutput $StdOutLog `
    -RedirectStandardError $StdErrLog `
    -WindowStyle Hidden `
    -PassThru

Set-Content -Path $PidFile -Value $proc.Id -Encoding ASCII

$ready = $false
for ($i = 0; $i -lt 40; $i++) {
    if ($proc.HasExited) {
        Remove-Item -Path $PidFile -Force -ErrorAction SilentlyContinue
        throw "xcad-server.exe exited prematurely (code $($proc.ExitCode)). Check $StdErrLog"
    }
    & $BinPath --healthcheck 2>$null | Out-Null
    if ($LASTEXITCODE -eq 0) {
        $ready = $true
        break
    }
    Start-Sleep -Milliseconds 500
}

if (-not $ready) {
    throw "xcad-server.exe did not pass --healthcheck within 20s. Check $StdErrLog"
}

$port = ($env:XCAD_ADDR -split ':')[-1]
$ver = (& $BinPath --version 2>$null)
Write-Host "[xcad] Started successfully (PID $($proc.Id), $ver)."
Write-Host "[xcad] Local URL: http://127.0.0.1:$port"
foreach ($ip in (Get-LanIpv4Addresses)) {
    Write-Host "[xcad] LAN URL:   http://${ip}:$port"
}
Write-Host "[xcad] Logs:      $StdOutLog"
