param(
    [switch]$SkipBuild,
    [string]$NsisPath,
    [string]$BuildSuffix = ""
)
$ErrorActionPreference = "Stop"
$root = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$manifest = Join-Path $root "crates/olooper-slint/Cargo.toml"
$helperManifest = Join-Path $root "crates/olooper-tablist-wry/Cargo.toml"
$versionLine = Get-Content $manifest | Where-Object { $_ -match '^version\s*=\s*"([^"]+)"' } | Select-Object -First 1
if (-not $versionLine -or $versionLine -notmatch '^version\s*=\s*"([^"]+)"') { throw "Cannot find app version." }
$version = $Matches[1]
$stage = Join-Path $root "dist/windows/oLooper-R-$version-single-file$BuildSuffix"
$out = Join-Path $root "dist/installers/oLooper-R-$version-windows-x64-single-file$BuildSuffix.exe"
if ((Test-Path $stage) -or (Test-Path $out)) { throw "Refusing to overwrite an existing build." }
if (-not $NsisPath) {
    $command = Get-Command makensis.exe -ErrorAction SilentlyContinue
    if ($command) { $NsisPath = $command.Source }
}
if (-not $NsisPath -or -not (Test-Path $NsisPath)) { throw "NSIS is required; pass -NsisPath." }
if (-not $SkipBuild) {
    cargo build --release --locked --manifest-path $manifest
    if ($LASTEXITCODE -ne 0) { throw "Application build failed." }
    cargo build --release --locked --manifest-path $helperManifest
    if ($LASTEXITCODE -ne 0) { throw "Tablist helper build failed." }
}
$app = Join-Path $root "crates/olooper-slint/target/release/olooper-slint.exe"
$helper = Join-Path $root "crates/olooper-tablist-wry/target/release/olooper-tablist-wry.exe"
$icon = Join-Path $root "crates/olooper-slint/assets/icon.ico"
if (-not (Test-Path $app) -or -not (Test-Path $helper) -or -not (Test-Path $icon)) { throw "Missing application, helper or icon." }
New-Item -ItemType Directory -Path $stage -Force | Out-Null
New-Item -ItemType Directory -Path (Split-Path $out) -Force | Out-Null
Copy-Item $app (Join-Path $stage "oLooper-R.exe")
Copy-Item $helper (Join-Path $stage "oLooper-Tablist.exe")
Copy-Item (Join-Path $root "LICENSE") (Join-Path $stage "LICENSE")
Copy-Item (Join-Path $root "installer/windows/SLINT-LICENSE.md") (Join-Path $stage "SLINT-LICENSE.md")
& $NsisPath "/DAPP_STAGE=$stage" "/DAPP_ICON=$icon" "/DOUTPUT_FILE=$out" (Join-Path $root "installer/windows/single-file.nsi")
if ($LASTEXITCODE -ne 0) { throw "NSIS could not create the single-file application." }
Write-Output "Single-file application created: $out"
