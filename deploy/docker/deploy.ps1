$ErrorActionPreference = 'Stop'

$BundleDir = Split-Path -Parent $MyInvocation.MyCommand.Path
Set-Location $BundleDir

if (-not (Get-Command docker -ErrorAction SilentlyContinue)) {
    throw 'docker CLI is not installed or not on PATH.'
}

$imagesDir = Join-Path $BundleDir 'images'
$archives = @(Get-ChildItem -Path $imagesDir -File -ErrorAction SilentlyContinue |
    Where-Object { $_.Name -like '*.tar.gz' -or $_.Name -like '*.tar' })
if ($archives.Count -eq 0) {
    throw "No Docker image archive found under $imagesDir"
}

foreach ($archive in $archives) {
    Write-Host "[xcad-docker] Loading offline image $($archive.Name)..."
    docker load -i $archive.FullName
    if ($LASTEXITCODE -ne 0) {
        throw "docker load failed for $($archive.Name)"
    }
}

$envFile = Join-Path $BundleDir '.env'
$envExample = Join-Path $BundleDir '.env.example'
if (-not (Test-Path $envFile)) {
    Copy-Item -Path $envExample -Destination $envFile -Force
    Write-Host "[xcad-docker] Initialized $envFile from .env.example."
}

Write-Host '[xcad-docker] Starting xCAD container via docker compose...'
docker compose up -d
if ($LASTEXITCODE -ne 0) {
    throw 'docker compose up -d failed.'
}

$healthy = $false
for ($i = 0; $i -lt 40; $i++) {
    $status = (docker inspect --format '{{if .State.Health}}{{.State.Health.Status}}{{else}}starting{{end}}' xcad-server 2>$null)
    if ($status -eq 'healthy') {
        $healthy = $true
        break
    }
    if ($status -eq 'unhealthy') {
        docker compose logs --tail 50
        throw 'Container xcad-server reported unhealthy.'
    }
    Start-Sleep -Seconds 1
}

if (-not $healthy) {
    docker compose logs --tail 50
    throw 'Container xcad-server did not become healthy within 40s.'
}

$port = '8090'
if (Test-Path $envFile) {
    $portLine = Get-Content -Path $envFile -Encoding UTF8 | Where-Object { $_ -match '^XCAD_PORT=' } | Select-Object -Last 1
    if ($portLine) {
        $parsedPort = ($portLine -replace '^XCAD_PORT=', '').Trim()
        if ($parsedPort) { $port = $parsedPort }
    }
}

Write-Host "[xcad-docker] Deployment succeeded! xCAD is healthy on port $port."
Write-Host "[xcad-docker] Local URL: http://127.0.0.1:$port"
