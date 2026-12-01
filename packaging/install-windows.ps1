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
    $source = Join-Path $PSScriptRoot $name
    if (-not (Test-Path -LiteralPath $source -PathType Leaf)) {
        throw "$name is missing next to this installer"
    }
}
foreach ($name in @("extension.wasm", "extension.toml")) {
    $source = Join-Path $PSScriptRoot $name
    if (-not (Test-Path -LiteralPath $source -PathType Leaf)) {
        throw "$name is missing next to this installer"
    }
}

New-Item -ItemType Directory -Force -Path $Bin | Out-Null
foreach ($name in $Names) {
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot $name) -Destination (Join-Path $Bin $name) -Force
    Write-Host "installed $(Join-Path $Bin $name)"
}

if (Test-Path -LiteralPath $ExtensionDir) {
    Remove-Item -LiteralPath $ExtensionDir -Recurse -Force
}
New-Item -ItemType Directory -Force -Path $ExtensionDir | Out-Null
foreach ($name in @("extension.wasm", "extension.toml")) {
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot $name) -Destination (Join-Path $ExtensionDir $name) -Force
}
Write-Host "installed Zed extension to $ExtensionDir"
Remove-Item -LiteralPath (Join-Path $StateRoot "install-backups") -Recurse -Force -ErrorAction SilentlyContinue

$UserPath = [Environment]::GetEnvironmentVariable("Path", "User")
$Entries = @($UserPath -split ";" | Where-Object { $_ -and ($_.TrimEnd('\') -ne $Bin.TrimEnd('\')) })
if (-not ($Entries | Where-Object { $_ -ieq $Bin })) {
    $Entries += $Bin
    [Environment]::SetEnvironmentVariable("Path", ($Entries -join ";"), "User")
    Write-Host "added $Bin to the user PATH"
}
$env:Path = "$Bin;$env:Path"

Write-Host ""
Write-Host "Restart Zed to load the prebuilt extension."
Write-Host "Start the native settings window with:"
Write-Host "  zed-settings-sync-window.exe"
