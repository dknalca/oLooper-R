param(
    [switch]$SkipBuild,
    [string]$BuildSuffix = ""
)
$ErrorActionPreference = "Stop"
$root = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$manifest = Join-Path $root "crates/olooper-slint/Cargo.toml"
$helperManifest = Join-Path $root "crates/olooper-tablist-wry/Cargo.toml"
$versionLine = Get-Content $manifest | Where-Object { $_ -match '^version\s*=\s*"([^"]+)"' } | Select-Object -First 1
if (-not $versionLine -or $versionLine -notmatch '^version\s*=\s*"([^"]+)"') { throw "Cannot find app version." }
$version = $Matches[1]
$stage = Join-Path $root "dist/windows/oLooper-R-$version-portable$BuildSuffix"
$zip = Join-Path $root "dist/installers/oLooper-R-$version-windows-x64-portable$BuildSuffix.zip"
if ((Test-Path $stage) -or (Test-Path $zip)) { throw "Refusing to overwrite an existing portable build." }
if (-not $SkipBuild) {
    cargo build --release --locked --manifest-path $manifest
    if ($LASTEXITCODE -ne 0) { throw "Application build failed." }
    cargo build --release --locked --manifest-path $helperManifest
    if ($LASTEXITCODE -ne 0) { throw "Tablist helper build failed." }
}
$app = Join-Path $root "crates/olooper-slint/target/release/olooper-slint.exe"
$helper = Join-Path $root "crates/olooper-tablist-wry/target/release/olooper-tablist-wry.exe"
if (-not (Test-Path $app) -or -not (Test-Path $helper)) { throw "Missing application or helper executable." }
New-Item -ItemType Directory -Path $stage -Force | Out-Null
New-Item -ItemType Directory -Path (Split-Path $zip) -Force | Out-Null
Copy-Item $app (Join-Path $stage "oLooper-R.exe")
Copy-Item $helper (Join-Path $stage "oLooper-Tablist.exe")
Copy-Item (Join-Path $root "LICENSE") (Join-Path $stage "LICENSE")
Copy-Item (Join-Path $root "installer/windows/SLINT-LICENSE.md") (Join-Path $stage "SLINT-LICENSE.md")
New-Item -ItemType File -Path (Join-Path $stage "olooper-portable.mode") | Out-Null
@"
oLooper-R $version - Windows x64 portable (experimental)

Extract the entire folder to a writable USB drive. Start oLooper-R.exe.
The first launch creates a new, empty Library folder beside the application.
Preferences are stored in the preferences folder beside the application.

Import SWF/EXE with audio extraction or a managed source copy. Source-backed
tracks referencing external files and linked folders do not automatically travel
with the USB. Keep all required originals accessible. Tablist needs Microsoft
Edge WebView2 Runtime on the host computer, plus an internet connection.

Close the app and safely eject the USB before moving it. If relocation reports
pending recovery, reconnect at the previous path and open/close it there first.
Audio and MIDI device selections may need changing on a different computer.
This unsigned experimental build has not been validated on multiple USB hosts.
"@ | Set-Content (Join-Path $stage "LEEME.txt") -Encoding UTF8
Compress-Archive -LiteralPath $stage -DestinationPath $zip
Write-Output "Portable ZIP created: $zip"
