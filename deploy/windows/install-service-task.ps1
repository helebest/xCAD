[CmdletBinding()]
param(
    [string]$TaskName = 'xCADServer',
    [switch]$Uninstall
)

$ErrorActionPreference = 'Stop'

$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$AppDir = Split-Path -Parent $ScriptDir
$StartScript = Join-Path $ScriptDir 'start.ps1'

if ($Uninstall) {
    if (Get-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue) {
        Stop-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue
        Unregister-ScheduledTask -TaskName $TaskName -Confirm:$false
        Write-Host "[xcad] Unregistered Windows Scheduled Task '$TaskName'."
    } else {
        Write-Host "[xcad] Scheduled Task '$TaskName' does not exist."
    }
    exit 0
}

if (-not (Test-Path $StartScript)) {
    throw "Missing start script: $StartScript"
}

$action = New-ScheduledTaskAction `
    -Execute 'powershell.exe' `
    -Argument "-NoProfile -ExecutionPolicy Bypass -File `"$StartScript`" -Foreground" `
    -WorkingDirectory $AppDir
$trigger = New-ScheduledTaskTrigger -AtStartup
$principal = New-ScheduledTaskPrincipal -UserId 'SYSTEM' -LogonType ServiceAccount -RunLevel Highest
$settings = New-ScheduledTaskSettingsSet `
    -AllowStartIfOnBatteries `
    -DontStopIfGoingOnBatteries `
    -RestartCount 3 `
    -RestartInterval (New-TimeSpan -Minutes 1) `
    -ExecutionTimeLimit ([TimeSpan]::Zero)

Register-ScheduledTask `
    -TaskName $TaskName `
    -Action $action `
    -Trigger $trigger `
    -Principal $principal `
    -Settings $settings `
    -Description 'xCAD Enterprise 2D/3D CAD Viewing & Collaborative Review Server' `
    -Force | Out-Null

Start-ScheduledTask -TaskName $TaskName
Write-Host "[xcad] Registered and started Windows Scheduled Task '$TaskName' (AtStartup)."
Write-Host "[xcad] To uninstall: .\scripts\install-service-task.ps1 -Uninstall"
