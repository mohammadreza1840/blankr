# What a person's first recording meets on Windows, with the real microphone path:
# no microphone, access switched off, and recording. It changes a privacy setting, so it
# refuses to run anywhere but on a GitHub build machine.
#
#   scripts/test-windows-microphone.ps1 -Expect none|refused|recording -Output <folder>
param(
    [Parameter(Mandatory)][ValidateSet("none", "refused", "recording")][string] $Expect,
    [Parameter(Mandatory)][string] $Output,
    [string] $RecorderTool = "target/debug/examples/record.exe"
)
$ErrorActionPreference = "Stop"
if ($env:GITHUB_ACTIONS -ne "true") { Write-Error "this changes privacy settings: build machines only"; exit 2 }
New-Item -ItemType Directory -Force $Output | Out-Null
$folder = Join-Path $env:RUNNER_TEMP "microphone-$Expect"
$log = Join-Path $Output "$Expect.txt"
Get-PnpDevice -Class AudioEndpoint -ErrorAction SilentlyContinue |
    Format-Table -AutoSize Status, FriendlyName | Out-String | Set-Content (Join-Path $Output "devices-$Expect.txt")

# Where Windows keeps "Let desktop apps access your microphone".
$consent = "Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone"
$keys = foreach ($hive in "HKCU:", "HKLM:") { "$hive\$consent"; "$hive\$consent\NonPackaged" }
function Allow([string] $value) {
    foreach ($key in $keys) {
        New-Item -Path $key -Force | Out-Null
        Set-ItemProperty -Path $key -Name Value -Value $value
    }
}

$env:BLANKR_TEST_MICROPHONE = "real"
if ($Expect -eq "refused") { Allow "Deny" } elseif ($Expect -eq "recording") { Allow "Allow" }
$started = Get-Date
& $RecorderTool $folder audio 2>&1 | Tee-Object -FilePath $log
$code = $LASTEXITCODE
if ($Expect -eq "refused") { Allow "Allow" }
$seconds = [math]::Round(((Get-Date) - $started).TotalSeconds, 1)
Write-Host "exit code $code after $seconds s"
Add-Content $log "exit code $code after $seconds s"
$wanted = @{ none = 4; refused = 3; recording = 0 }[$Expect]
if ($code -ne $wanted) { Write-Error "expected exit code $wanted for '$Expect', got $code"; exit 1 }
if ($Expect -eq "none" -and -not (Select-String -Path $log -SimpleMatch "No microphone was found." -Quiet)) {
    Write-Error "the missing microphone isn't explained"
    exit 1
}
$left = @(Get-ChildItem (Join-Path $folder "Recordings in progress") -ErrorAction SilentlyContinue)
if ($left.Count -ne 0) { Write-Error "something was left behind: $($left.Name)"; exit 1 }
if ($Expect -eq "recording") { Copy-Item (Join-Path $folder "Desktop\*.m4a") $Output }
Write-Host "As expected for '$Expect'."
# Not the recorder's exit code, which is meant to be other than 0 above.
exit 0
