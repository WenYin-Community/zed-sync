[CmdletBinding()]
param()

$ErrorActionPreference = "Stop"
$Root = Join-Path $env:LOCALAPPDATA "ZedSettingsSync"
$Bin = Join-Path $Root "bin"
$StateRoot = if ($env:ZED_SETTINGS_SYNC_STATE_DIR) {
    $env:ZED_SETTINGS_SYNC_STATE_DIR
} else {
    Join-Path $env:LOCALAPPDATA "zed-settings-sync"
}
$BackupRoot = Join-Path $StateRoot "install-backups"
$Names = @("zed-settings-sync-lsp.exe", "zed-settings-sync-window.exe")

foreach ($name in $Names) {
    $source = Join-Path $PSScriptRoot $name
    if (-not (Test-Path -LiteralPath $source -PathType Leaf)) {
        throw "$name is missing next to this installer"
    }
}

New-Item -ItemType Directory -Force -Path $Bin | Out-Null
$Stamp = Get-Date -Format "yyyyMMddTHHmmss"
$BackupDir = Join-Path $BackupRoot $Stamp
foreach ($name in $Names) {
    $destination = Join-Path $Bin $name
    if (Test-Path -LiteralPath $destination) {
        New-Item -ItemType Directory -Force -Path $BackupDir | Out-Null
        Copy-Item -LiteralPath $destination -Destination (Join-Path $BackupDir $name) -Force
    }
}

foreach ($name in $Names) {
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot $name) -Destination (Join-Path $Bin $name) -Force
    Write-Host "installed $(Join-Path $Bin $name)"
}

if (Test-Path -LiteralPath $BackupDir) {
    Write-Host "previous binaries backed up to $BackupDir"
}

$UserPath = [Environment]::GetEnvironmentVariable("Path", "User")
$Entries = @($UserPath -split ";" | Where-Object { $_ -and ($_.TrimEnd('\') -ne $Bin.TrimEnd('\')) })
if (-not ($Entries | Where-Object { $_ -ieq $Bin })) {
    $Entries += $Bin
    [Environment]::SetEnvironmentVariable("Path", ($Entries -join ";"), "User")
    Write-Host "added $Bin to the user PATH"
}
$env:Path = "$Bin;$env:Path"

Write-Host ""
Write-Host "Start the native settings window with:"
Write-Host "  zed-settings-sync-window.exe"
