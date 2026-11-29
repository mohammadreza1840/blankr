# Installs, starts and removes the release installer, checking each step. It changes the
# current user's installed programs, so it is meant for a build machine.
param([Parameter(Mandatory)] [string] $Setup)
$ErrorActionPreference = "Stop"

$folder = Join-Path $env:LOCALAPPDATA "Programs\Blankr"
$uninstall = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Blankr"
if (Test-Path $folder) { throw "Blankr. is already installed here; not touching it." }

$failures = [System.Collections.Generic.List[string]]::new()
function Check($condition, [string] $what) {
    if ($condition) { Write-Host "  ok    $what" } else { Write-Host "  FAIL  $what"; $failures.Add($what) }
}

function Install {
    $process = Start-Process (Resolve-Path $Setup) -ArgumentList "/S" -PassThru -Wait
    Check ($process.ExitCode -eq 0) "the installer succeeds"
}

Install
foreach ($file in "Blankr.exe", "BlankrPanel.exe", "Uninstall.exe", "THIRD_PARTY_NOTICES.md") {
    Check (Test-Path (Join-Path $folder $file)) "$file is installed"
}
Check (Test-Path $uninstall) "it is listed under installed apps"
Check (Test-Path "HKCU:\Software\Classes\Blankr.Document\shell\open\command") "it is offered under Open with"
$version = (Get-Item (Join-Path $folder "Blankr.exe")).VersionInfo
Check ($version.ProductName -eq "Blankr.") "the program carries its name and version"

$editor = Start-Process (Join-Path $folder "Blankr.exe") -PassThru
Start-Sleep -Seconds 5
Check (-not $editor.HasExited) "the installed editor runs"
Install   # Over a running copy, as an update does.
Check ($editor.WaitForExit(10000)) "updating closes the running copy first"

Start-Process (Join-Path $folder "Uninstall.exe") -ArgumentList "/S" -Wait
# The uninstaller continues from a temporary copy of itself.
$end = (Get-Date).AddSeconds(30)
while ((Test-Path $folder) -and (Get-Date) -lt $end) { Start-Sleep -Milliseconds 500 }
Check (-not (Test-Path $folder)) "uninstalling removes the programs"
Check (-not (Test-Path $uninstall)) "and its entry under installed apps"
Check (-not (Test-Path "HKCU:\Software\Classes\Blankr.Document")) "and its Open with entry"

Get-Process Blankr, BlankrPanel -ErrorAction SilentlyContinue | Stop-Process -Force
if ($failures.Count) { Write-Host "$($failures.Count) check(s) failed."; exit 1 }
Write-Host "All checks passed."
