[CmdletBinding()]
param(
    [switch]$Purge
)

$ErrorActionPreference = "Stop"
$Root = Join-Path $env:LOCALAPPDATA "ZedSettingsSync"
$Bin = Join-Path $Root "bin"
$StateRoot = if ($env:ZED_SETTINGS_SYNC_STATE_DIR) {
    $env:ZED_SETTINGS_SYNC_STATE_DIR
} else {
    Join-Path $env:LOCALAPPDATA "zed-settings-sync"
}
$ZedDataDir = if ($env:ZED_DATA_DIR) {
    $env:ZED_DATA_DIR
} else {
    Join-Path $env:LOCALAPPDATA "Zed"
}
$ExtensionDir = if ($env:ZED_SETTINGS_SYNC_EXTENSION_DIR) {
    $env:ZED_SETTINGS_SYNC_EXTENSION_DIR
} else {
    Join-Path $ZedDataDir "extensions\installed\settings-sync"
}
$Names = @("zed-settings-sync-lsp.exe", "zed-settings-sync-window.exe")

foreach ($name in $Names) {
    $path = Join-Path $Bin $name
    if (Test-Path -LiteralPath $path) {
        Remove-Item -LiteralPath $path -Force
        Write-Host "removed $path"
    }
}

if (Test-Path -LiteralPath $ExtensionDir) {
    Remove-Item -LiteralPath $ExtensionDir -Recurse -Force
    Write-Host "removed Zed extension from $ExtensionDir"
}
Remove-Item -LiteralPath (Join-Path $StateRoot "install-backups") -Recurse -Force -ErrorAction SilentlyContinue
Write-Host "Restart Zed to refresh its extension index."

$UserPath = [Environment]::GetEnvironmentVariable("Path", "User")
if ($UserPath) {
    $Entries = @($UserPath -split ";" | Where-Object {
        $_ -and ($_.TrimEnd('\') -ne $Bin.TrimEnd('\'))
    })
    [Environment]::SetEnvironmentVariable("Path", ($Entries -join ";"), "User")
}

if ($Purge) {
    if (Test-Path -LiteralPath $StateRoot) {
        Remove-Item -LiteralPath $StateRoot -Recurse -Force
        Write-Host "removed synchronization state: $StateRoot"
    }
    if (Test-Path -LiteralPath $Root) {
        Remove-Item -LiteralPath $Root -Recurse -Force
    }
}

Write-Host ""
Write-Host "Credentials stored in Windows Credential Manager were not removed."
Write-Host "Your Zed settings.json was not modified."
