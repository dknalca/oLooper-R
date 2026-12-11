param([Parameter(Mandatory = $true)][string]$NsisPath)
$ErrorActionPreference = "Stop"
$root = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$testRoot = Join-Path (Join-Path $env:LOCALAPPDATA "Temp\opencode") ("olooper-launcher-test-" + [guid]::NewGuid().ToString("N"))
$stage = Join-Path $testRoot "stage"
$launcher = Join-Path $testRoot "launcher.exe"
$report = Join-Path $testRoot "report.txt"
New-Item -ItemType Directory -Path $stage | Out-Null
try {
    $stub = @'
using System;
using System.IO;
public class LauncherTest {
    public static int Main() {
        string directory = AppDomain.CurrentDomain.BaseDirectory;
        if (Environment.GetEnvironmentVariable("OLOOPER_SINGLE_FILE") != "1" ||
            !File.Exists(Path.Combine(directory, "oLooper-Tablist.exe")) ||
            !File.Exists(Path.Combine(directory, "LICENSE")) ||
            !File.Exists(Path.Combine(directory, "SLINT-LICENSE.md"))) return 19;
        File.WriteAllText(Environment.GetEnvironmentVariable("OLOOPER_LAUNCHER_TEST_REPORT"), directory);
        return 0;
    }
}
'@
    Add-Type -TypeDefinition $stub -OutputAssembly (Join-Path $stage "oLooper-R.exe") -OutputType ConsoleApplication
    Set-Content -Path (Join-Path $stage "oLooper-Tablist.exe") -Value "test helper"
    Copy-Item (Join-Path $root "LICENSE") $stage
    Copy-Item (Join-Path $root "installer/windows/SLINT-LICENSE.md") $stage
    $icon = Join-Path $root "crates/olooper-slint/assets/icon.ico"
    & $NsisPath "/DAPP_STAGE=$stage" "/DAPP_ICON=$icon" "/DOUTPUT_FILE=$launcher" (Join-Path $root "installer/windows/single-file.nsi")
    if ($LASTEXITCODE -ne 0) { throw "Could not compile the test launcher." }
    $oldReport = $env:OLOOPER_LAUNCHER_TEST_REPORT
    $oldTemp = $env:TEMP
    $oldTmp = $env:TMP
    try {
        $env:OLOOPER_LAUNCHER_TEST_REPORT = $report
        $env:TEMP = $testRoot
        $env:TMP = $testRoot
        $process = Start-Process -FilePath $launcher -Wait -PassThru
    } finally {
        $env:OLOOPER_LAUNCHER_TEST_REPORT = $oldReport
        $env:TEMP = $oldTemp
        $env:TMP = $oldTmp
    }
    if ($process.ExitCode -ne 0) { throw "Launcher exited with $($process.ExitCode)." }
    if (-not (Test-Path $report)) { throw "Embedded application did not write the report." }
    $extractionDir = (Get-Content $report -Raw).Trim()
    foreach ($name in @("oLooper-R.exe", "oLooper-Tablist.exe", "LICENSE", "SLINT-LICENSE.md")) {
        if (Test-Path (Join-Path $extractionDir $name)) {
            throw "Temporary payload file was not removed: $name"
        }
    }
    Write-Output "Launcher extraction, environment, wait and payload cleanup passed."
} finally {
    if (Test-Path $testRoot) { Remove-Item -LiteralPath $testRoot -Recurse -Force }
}
