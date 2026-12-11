param(
    [switch]$SkipBuild,
    [string]$NsisPath,
    [string]$BuildSuffix = ""
)

$ErrorActionPreference = "Stop"
$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$versionLine = Get-Content (Join-Path $repoRoot "crates/olooper-slint/Cargo.toml") |
    Where-Object { $_ -match '^version\s*=\s*"([^"]+)"' } |
    Select-Object -First 1
if (-not $versionLine -or $versionLine -notmatch '^version\s*=\s*"([^"]+)"') {
    throw "Could not read the app version from crates/olooper-slint/Cargo.toml."
}
$version = $Matches[1]

$appManifest = Join-Path $repoRoot "crates/olooper-slint/Cargo.toml"
$helperManifest = Join-Path $repoRoot "crates/olooper-tablist-wry/Cargo.toml"
$appDir = Join-Path $repoRoot "crates/olooper-slint/target/release"
$helperExe = Join-Path $repoRoot "crates/olooper-tablist-wry/target/release/olooper-tablist-wry.exe"
$icon = Join-Path $repoRoot "crates/olooper-slint/assets/icon.ico"
$stage = Join-Path $repoRoot "dist/windows/oLooper-R-$version$BuildSuffix"
$outputDir = Join-Path $repoRoot "dist/installers"
$output = Join-Path $outputDir "oLooper-R-$version-windows-x64-setup$BuildSuffix.exe"
$nsisScript = Join-Path $repoRoot "installer/windows/oLooper-R.nsi"

if (-not $SkipBuild) {
    cargo build --release --locked --manifest-path $appManifest
    if ($LASTEXITCODE -ne 0) { throw "The oLooper-R application build failed." }

    cargo build --release --locked --manifest-path $helperManifest
    if ($LASTEXITCODE -ne 0) { throw "The Tablist helper build failed." }
}

$appExe = Join-Path $appDir "olooper-slint.exe"
if (-not (Test-Path $appExe)) { throw "Missing application executable: $appExe" }
if (-not (Test-Path $helperExe)) { throw "Missing Tablist helper executable: $helperExe" }
if (-not (Test-Path $icon)) { throw "Missing application icon: $icon" }

$makensisExe = $NsisPath
if (-not $makensisExe) {
    $makensis = Get-Command makensis.exe -ErrorAction SilentlyContinue
    if (-not $makensis) { $makensis = Get-Command makensis -ErrorAction SilentlyContinue }
    if ($makensis) { $makensisExe = $makensis.Source }
}
if (-not $makensisExe -or -not (Test-Path $makensisExe)) {
    throw "NSIS is required. Install it (for example with 'winget install --id NSIS.NSIS') or pass -NsisPath."
}

if (Test-Path $output) {
    throw "Refusing to overwrite the existing installer: $output"
}

New-Item -ItemType Directory -Force -Path $stage, $outputDir | Out-Null
$stagedFiles = @(
    "oLooper-R.exe",
    "oLooper-Tablist.exe",
    "app.ico",
    "LICENSE",
    "SLINT-LICENSE.md",
    "INSTALL.txt"
)
foreach ($file in $stagedFiles) {
    $stagedPath = Join-Path $stage $file
    if (Test-Path $stagedPath) {
        throw "Refusing to overwrite an existing staged file: $stagedPath"
    }
}
Copy-Item -Path $appExe -Destination (Join-Path $stage "oLooper-R.exe")
Copy-Item -Path $helperExe -Destination (Join-Path $stage "oLooper-Tablist.exe")
Copy-Item -Path $icon -Destination (Join-Path $stage "app.ico")
Copy-Item -Path (Join-Path $repoRoot "LICENSE") -Destination (Join-Path $stage "LICENSE")
Copy-Item -Path (Join-Path $repoRoot "installer/windows/SLINT-LICENSE.md") -Destination (Join-Path $stage "SLINT-LICENSE.md")

$installNotes = @"
oLooper-R $version (Windows x64)

This is an experimental, unsigned build. Windows GUI behavior, audio routing,
and MIDI have not been validated on physical Windows hardware.

Tablist requires the Microsoft Edge WebView2 Runtime. Recent Windows versions
usually include it; install the Evergreen Runtime from Microsoft if Tablist
does not open. Slint is used under its royalty-free desktop application license;
see the project documentation for licensing details.

The installer places the application in your per-user Programs folder and
adds Start Menu and desktop shortcuts. Uninstalling removes the installed application
files only; it does not remove libraries or audio files stored elsewhere.
"@
$installNotes | Set-Content -Path (Join-Path $stage "INSTALL.txt") -Encoding UTF8

& $makensisExe `
    "/DAPP_VERSION=$version" `
    "/DAPP_STAGE=$stage" `
    "/DAPP_ICON=$icon" `
    "/DOUTPUT_FILE=$output" `
    $nsisScript
if ($LASTEXITCODE -ne 0) { throw "NSIS failed to create the installer." }

Write-Output "Installer created: $output"
