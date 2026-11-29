# Builds the Windows downloads into dist\:
#   blankr-<version>-Windows-x64-Setup.exe    the installer (both programs in one download)
#   blankr-<version>-Windows-x64-portable.zip the same two programs, no installation
# plus a copy of each under a fixed name, without the version.
#
# Needs Rust, the Visual Studio C++ build tools and NSIS (https://nsis.sourceforge.io).
$ErrorActionPreference = "Stop"

$root = Split-Path -Parent $PSScriptRoot
Set-Location $root
$target = "x86_64-pc-windows-msvc"
$version = (Select-String -Path Cargo.toml -Pattern '^version = "(.*)"').Matches[0].Groups[1].Value

$makensis = (Get-Command makensis -ErrorAction SilentlyContinue).Source
if (-not $makensis) { $makensis = Join-Path ${env:ProgramFiles(x86)} "NSIS\makensis.exe" }
if (-not (Test-Path $makensis)) { throw "NSIS is not installed (makensis.exe not found)." }

cargo build --release --locked --target $target --bins
if ($LASTEXITCODE) { throw "The build failed." }

$binaries = Join-Path $root "target\$target\release"
if ($env:CARGO_TARGET_DIR) { $binaries = Join-Path $env:CARGO_TARGET_DIR "$target\release" }
$dist = Join-Path $root "dist"
$portable = Join-Path $dist "portable\blankr"
Remove-Item (Join-Path $dist "portable") -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $portable | Out-Null
Copy-Item (Join-Path $binaries "blankr.exe") (Join-Path $portable "blankr.exe")
Copy-Item (Join-Path $binaries "blankr-panel.exe") (Join-Path $portable "blankrPanel.exe")
Copy-Item THIRD_PARTY_NOTICES.md $portable
$zip = Join-Path $dist "blankr-$version-Windows-x64-portable.zip"
Compress-Archive -Path $portable -DestinationPath $zip -Force
Remove-Item (Join-Path $dist "portable") -Recurse -Force

$setup = Join-Path $dist "blankr-$version-Windows-x64-Setup.exe"
& $makensis /V2 /INPUTCHARSET UTF8 "/DVERSION=$version" "/DBINARIES=$binaries" "/DOUTPUT=$setup" `
    (Join-Path $root "packaging\windows\installer.nsi")
if ($LASTEXITCODE) { throw "The installer could not be made." }
Copy-Item $setup (Join-Path $dist "blankr-Windows-x64-Setup.exe") -Force
Copy-Item $zip (Join-Path $dist "blankr-Windows-x64-portable.zip") -Force

Get-ChildItem $dist -File | Select-Object Name, @{ n = "MB"; e = { [math]::Round($_.Length / 1MB, 2) } }
