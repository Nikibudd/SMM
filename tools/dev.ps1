# Builds a dev SMM and copies it to target\smm-dev.exe (#58). Used by the
# Taskfile (task dev / build / test / cli / reset-dev).
#
# A dev build (every build not made by the release workflow) keeps its data
# in %LOCALAPPDATA%\SMM-dev, starting as a copy of the installed SMM's library
# and profiles, and never updates itself: developing never changes the
# installed SMM. Running smm-dev.exe doesn't lock target\release\smm.exe, so
# the next build works while it's open.
#
# Usage: powershell -File tools\dev.ps1 [-Test] [-Run]
#        powershell -File tools\dev.ps1 -TestOnly
#        powershell -File tools\dev.ps1 -Cli <smm arguments>   (after a build)
#        powershell -File tools\dev.ps1 -Reset
param(
    [switch]$Test,
    [switch]$TestOnly,
    [switch]$Run,
    [switch]$Reset,
    [switch]$Cli,
    [Parameter(ValueFromRemainingArguments = $true)][string[]]$Rest
)
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot)
$dev = 'target\smm-dev.exe'
$data = Join-Path $env:LOCALAPPDATA 'SMM-dev'

if ($Reset) {
    if (-not (Test-Path $data)) { "Nothing to delete: $data doesn't exist"; return }
    if (Get-Process smm-dev -ErrorAction SilentlyContinue) { throw 'smm-dev is running: close it first' }
    # cache is a junction to the installed SMM's cache: remove the link only
    if (Test-Path "$data\cache") { cmd /c rmdir "$data\cache" }
    cmd /c rmdir /s /q "$data"
    if (Test-Path $data) { throw "Couldn't delete $data" }
    "Deleted $data. The next dev start copies the installed SMM's library and profiles again."
    return
}

if ($Cli) {
    if (-not (Test-Path $dev)) { throw "No $dev yet: run task build" }
    # The exe is a GUI program: run it this way to see its output.
    $out = Join-Path $env:TEMP 'smm-dev-cli.txt'
    $a = @($Rest | Where-Object { $_ -ne '' })
    $p = if ($a.Count) {
        Start-Process $dev -ArgumentList $a -Wait -PassThru -NoNewWindow -RedirectStandardOutput $out -RedirectStandardError "$out.err"
    } else {
        Start-Process $dev -ArgumentList 'status' -Wait -PassThru -NoNewWindow -RedirectStandardOutput $out -RedirectStandardError "$out.err"
    }
    Get-Content $out, "$out.err" -ErrorAction SilentlyContinue
    exit $p.ExitCode
}

$mingw = Join-Path $env:USERPROFILE 'scoop\apps\mingw\current\bin'
if (Test-Path $mingw) { $env:PATH = "$mingw;$env:PATH" }
Remove-Item Env:SMM_RELEASE -ErrorAction SilentlyContinue
$toolchain = '+stable-x86_64-pc-windows-gnu'
# cargo writes progress to stderr, which 'Stop' would treat as an error
function Cargo-Do { $ErrorActionPreference = 'Continue'; & cargo $toolchain @args 2>&1 | ForEach-Object { "$_" }; if ($LASTEXITCODE) { throw "cargo $($args[0]) failed" } }
if ($Test -or $TestOnly) { Cargo-Do test --release }
if ($TestOnly) { return }
Cargo-Do build --release
if (Get-Process smm-dev -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq (Resolve-Path $dev -ErrorAction SilentlyContinue).Path }) {
    if ($Run) { "smm-dev is already running: close it to start the new build"; return }
    throw "$dev is running: close it, then run this again"
}
Copy-Item target\release\smm.exe $dev -Force
"Built $dev (data: $data)"
if ($Run) { Start-Process (Resolve-Path $dev) }
