# Checks the Windows downloads of a published release the way a visitor gets them, then
# installs, updates, starts and removes them. It changes the current user's installed
# programs, so it is meant for a build machine.
param([Parameter(Mandatory)] [string] $Tag)
$ErrorActionPreference = "Stop"

$version = $Tag.TrimStart("v")
$repository = if ($env:GITHUB_REPOSITORY) { $env:GITHUB_REPOSITORY } else { "sabiqsabry/blankr" }
$releases = "https://github.com/$repository/releases"
$work = Join-Path ([IO.Path]::GetTempPath()) "blankr-release-check"
Remove-Item $work -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $work | Out-Null
function Fetch([string] $name) {
    Invoke-WebRequest "$releases/download/$Tag/$name" -OutFile (Join-Path $work $name) `
        -MaximumRetryCount 5 -RetryIntervalSec 5
}

Fetch "SHA256SUMS.txt"
$sums = Get-Content (Join-Path $work "SHA256SUMS.txt")
foreach ($name in "blankr-Windows-x64-Setup.exe", "blankr-$version-Windows-x64-Setup.exe",
    "blankr-Windows-x64-portable.zip", "blankr-$version-Windows-x64-portable.zip") {
    Fetch $name
    $line = $sums | Where-Object { $_ -match "\s$([regex]::Escape($name))$" }
    $listed = ("$line" -split "\s+")[0]
    $actual = (Get-FileHash (Join-Path $work $name) -Algorithm SHA256).Hash
    if ($actual -ine $listed) { throw "$name does not match SHA256SUMS.txt" }
    Invoke-WebRequest "$releases/latest/download/$name" -Method Head -MaximumRetryCount 5 -RetryIntervalSec 5 |
        Out-Null
    Write-Host "  ok    $name"
}

pwsh -File (Join-Path $PSScriptRoot "test-windows-installer.ps1") -Setup (Join-Path $work "blankr-Windows-x64-Setup.exe")
if ($LASTEXITCODE) { throw "The installer check failed." }

Expand-Archive (Join-Path $work "blankr-Windows-x64-portable.zip") (Join-Path $work "portable")
$program = Join-Path $work "portable\blankr\blankr.exe"
if (-not (Test-Path (Join-Path $work "portable\blankr\blankrPanel.exe"))) { throw "The portable zip lacks the panel." }
$found = (Get-Item $program).VersionInfo.ProductVersion
if ($found -notlike "$version*") { throw "The portable program is version $found." }
$started = Start-Process $program -PassThru
Start-Sleep -Seconds 5
if ($started.HasExited) { throw "The portable program stopped by itself." }
Stop-Process -Id $started.Id -Force
Get-Process blankr, blankrPanel -ErrorAction SilentlyContinue | Stop-Process -Force
Write-Host "The published downloads work on $env:PROCESSOR_ARCHITECTURE Windows."
