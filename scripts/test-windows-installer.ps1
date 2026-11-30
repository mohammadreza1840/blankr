# Installs, starts and removes the release installer, checking each step. It changes the
# current user's installed programs, so it is meant for a build machine.
param([Parameter(Mandatory)] [string] $Setup)
$ErrorActionPreference = "Stop"

# The product is written "blankr."; its registry keys and data folder keep the spelling
# "Blankr", so that updates find them.
$folder = Join-Path $env:LOCALAPPDATA "Programs\blankr"
$uninstall = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Blankr"
$document = "HKCU:\Software\Classes\Blankr.Document"
$application = "HKCU:\Software\Classes\Applications\blankr.exe"
$shortcut = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs\blankr..lnk"
$data = Join-Path $env:APPDATA "Blankr"
if (Test-Path $folder) { throw "blankr. is already installed here; not touching it." }

$failures = [System.Collections.Generic.List[string]]::new()
function Check($condition, [string] $what) {
    if ($condition) { Write-Host "  ok    $what" } else { Write-Host "  FAIL  $what"; $failures.Add($what) }
}

function Install {
    $process = Start-Process (Resolve-Path $Setup) -ArgumentList "/S" -PassThru -Wait
    Check ($process.ExitCode -eq 0) "the installer succeeds"
}

Install
# The names as written on disk, capitals included.
$installed = @((Get-ChildItem $folder -ErrorAction SilentlyContinue).Name)
foreach ($file in "blankr.exe", "blankrPanel.exe", "Uninstall.exe", "THIRD_PARTY_NOTICES.md") {
    Check ($installed -ccontains $file) "$file is installed"
}
Check (Test-Path $shortcut) "the Start menu has blankr."
Check (Test-Path $uninstall) "it is listed under installed apps"
Check ((Get-ItemProperty $uninstall -ErrorAction SilentlyContinue).DisplayName -ceq "blankr.") "as blankr."
Check (Test-Path "$document\shell\open\command") "it is offered under Open with"
Check (Test-Path "$application\shell\open\command") "and known as an application"
$version = (Get-Item (Join-Path $folder "blankr.exe")).VersionInfo
Check ($version.ProductName -ceq "blankr.") "the program carries its name and version"
$helper = (Get-Item (Join-Path $folder "blankrPanel.exe")).VersionInfo
Check ($helper.ProductName -ceq "blankr." -and $helper.FileDescription -ceq "blankr. Tray") `
    "the tray helper is named blankr. Tray"

# Something of the user's, which removing the program must leave.
New-Item -ItemType Directory -Force $data | Out-Null
$keepsake = Join-Path $data "installer-test.txt"
Set-Content $keepsake "kept"

$editor = Start-Process (Join-Path $folder "blankr.exe") -PassThru
Start-Sleep -Seconds 5
Check (-not $editor.HasExited) "the installed editor runs"
Install   # Over a running copy, as an update does.
Check ($editor.WaitForExit(10000)) "updating closes the running copy first"

# The command installers use returns only once the programs have gone, so that their
# files can be replaced or removed.
$editor = Start-Process (Join-Path $folder "blankr.exe") -PassThru
Start-Sleep -Seconds 5
$running = @(Get-Process blankr, blankrPanel -ErrorAction SilentlyContinue)
$running | ForEach-Object { $null = $_.Handle }
$quit = Start-Process (Join-Path $folder "blankr.exe") -ArgumentList "--quit" -PassThru
$null = $quit.Handle
Check ($quit.WaitForExit(90000)) "--quit finishes"
Check ($running.Count -gt 0 -and @($running | Where-Object { -not $_.HasExited }).Count -eq 0) `
    "and returns only once everything has closed ($($running.Count) were running)"

$editor = Start-Process (Join-Path $folder "blankr.exe") -PassThru
Start-Sleep -Seconds 5   # Removed while it runs.

Start-Process (Join-Path $folder "Uninstall.exe") -ArgumentList "/S" -Wait
# The uninstaller continues from a temporary copy of itself.
$end = (Get-Date).AddSeconds(30)
while (((Test-Path $folder) -or (Test-Path $uninstall)) -and (Get-Date) -lt $end) {
    Start-Sleep -Milliseconds 500
}
Start-Sleep -Seconds 2
Check (-not (Test-Path $folder)) "uninstalling removes the programs"
Check (-not (Test-Path $shortcut)) "and the Start menu shortcut"
Check (-not (Test-Path $uninstall)) "and its entry under installed apps"
Check (-not (Test-Path $document)) "and its Open with entry"
Check (-not (Test-Path $application)) "and its application entry"
Check ((Test-Path $keepsake) -and (Get-Content $keepsake) -eq "kept") "notes, history and settings are kept"
Remove-Item $keepsake -ErrorAction SilentlyContinue

Get-Process blankr, blankrPanel -ErrorAction SilentlyContinue | Stop-Process -Force
if ($failures.Count) { Write-Host "$($failures.Count) check(s) failed."; exit 1 }
Write-Host "All checks passed."
