param([Parameter(Mandatory = $true)][string]$NsisPath)
$ErrorActionPreference = "Stop"
$root = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$id = [guid]::NewGuid().ToString("N")
$testRoot = Join-Path (Join-Path $env:LOCALAPPDATA "Temp\opencode") ("olooper-installer-test-" + $id)
$stage = Join-Path $testRoot "stage"
$desktop = Join-Path $testRoot "desktop"
$programs = Join-Path $testRoot "programs"
$install = Join-Path $testRoot "installed"
$setup = Join-Path $testRoot "setup.exe"
$testKey = "Software\oLooper-R-Test-$id"
$regPath = "HKCU:\$testKey"
New-Item -ItemType Directory -Path $stage, $desktop, $programs | Out-Null
try {
    foreach ($name in @("oLooper-R.exe", "oLooper-Tablist.exe", "LICENSE", "SLINT-LICENSE.md", "INSTALL.txt")) {
        Set-Content -Path (Join-Path $stage $name) -Value "test payload"
    }
    $icon = Join-Path $root "crates/olooper-slint/assets/icon.ico"
    Copy-Item $icon (Join-Path $stage "app.ico")
    $original = [System.IO.File]::ReadAllText((Join-Path $root "installer/windows/oLooper-R.nsi"))
    $source = $original.Replace('Software\Microsoft\Windows\CurrentVersion\Uninstall\oLooper-R', $testKey)
    $source = $source.Replace('$SMPROGRAMS', $programs).Replace('$DESKTOP', $desktop)
    $testScript = Join-Path $testRoot "installer.nsi"
    [System.IO.File]::WriteAllText($testScript, $source, [System.Text.UTF8Encoding]::new($false))
    Copy-Item (Join-Path $root "installer/windows/welcome.bmp") $testRoot
    & $NsisPath "/DAPP_VERSION=0.9.1" "/DAPP_STAGE=$stage" "/DAPP_ICON=$icon" "/DOUTPUT_FILE=$setup" $testScript
    if ($LASTEXITCODE -ne 0) { throw "Could not compile the test installer." }

    $shortcut = Join-Path $desktop "oLooper-R.lnk"
    $process = Start-Process -FilePath $setup -ArgumentList @("/S", "/D=$install") -PassThru -Wait
    if ($process.ExitCode -ne 0) { throw "Installer failed: $($process.ExitCode)" }
    foreach ($name in @("oLooper-R.exe", "oLooper-Tablist.exe", "LICENSE", "SLINT-LICENSE.md", "Uninstall.exe")) {
        if (-not (Test-Path (Join-Path $install $name))) { throw "Missing installed file: $name" }
    }
    if (-not (Test-Path $shortcut)) { throw "Desktop shortcut was not created." }
    $link = (New-Object -ComObject WScript.Shell).CreateShortcut($shortcut)
    if ($link.TargetPath -ne (Join-Path $install "oLooper-R.exe")) { throw "Incorrect shortcut target." }
    Set-Content (Join-Path $install "user-data.txt") "preserve"
    $process = Start-Process -FilePath (Join-Path $install "Uninstall.exe") -ArgumentList "/S" -PassThru -Wait
    if ($process.ExitCode -ne 0) { throw "Uninstaller failed: $($process.ExitCode)" }
    if (-not (Test-Path (Join-Path $install "user-data.txt"))) { throw "User data was removed." }
    if (Test-Path $shortcut) { throw "Created shortcut was not removed." }

    Set-Content $shortcut "existing user file"
    $process = Start-Process -FilePath $setup -ArgumentList @("/S", "/D=$install") -PassThru -Wait
    if ($process.ExitCode -ne 0) { throw "Reinstall failed: $($process.ExitCode)" }
    if ((Get-Content $shortcut -Raw).Trim() -ne "existing user file") { throw "Existing desktop file was overwritten." }
    $process = Start-Process -FilePath (Join-Path $install "Uninstall.exe") -ArgumentList "/S" -PassThru -Wait
    if ($process.ExitCode -ne 0) { throw "Second uninstall failed: $($process.ExitCode)" }
    if ((Get-Content $shortcut -Raw).Trim() -ne "existing user file") { throw "Existing desktop file was removed." }
    Write-Output "Isolated install, uninstall, shortcut and user-data preservation passed."
} finally {
    if (Test-Path $regPath) { Remove-Item -LiteralPath $regPath -Recurse -Force }
    if (Test-Path $testRoot) { Remove-Item -LiteralPath $testRoot -Recurse -Force }
}
