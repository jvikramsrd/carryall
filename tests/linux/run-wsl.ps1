<#
.SYNOPSIS
  Runs tests/linux/distro-test.sh inside WSL distributions (Windows hosts).

.DESCRIPTION
  Each distro is used as a throwaway test machine: the script installs and removes
  packages in it as root, so use distros you created for testing, not ones you live in.
  Needs a static Linux build of the CLI (see -Binary).

.EXAMPLE
  # one-time: build the static binary inside any WSL distro that has Rust
  wsl -d Debian -- sh -c "cargo build --release --no-default-features --target x86_64-unknown-linux-musl"
  # then test every installed distro except the default one you use day to day
  .\tests\linux\run-wsl.ps1 -Binary .\target\x86_64-unknown-linux-musl\release\carryall -Distros Debian,Ubuntu-24.04,archlinux
#>
param(
  [Parameter(Mandatory)] [string] $Binary,
  [Parameter(Mandatory)] [string[]] $Distros
)

# Native stderr output must not abort the run; failures are detected through exit codes.
$ErrorActionPreference = 'Continue'
# wsl.exe passes arguments through a shell, which eats backslashes, so hand it forward slashes.
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path -replace '\\', '/'
$bin = (Resolve-Path $Binary).Path -replace '\\', '/'
$failed = @()

# Plain arguments only: Windows PowerShell 5.1 mangles embedded double quotes when calling native programs.
function Invoke-Wsl([string]$Distro, [string[]]$Cmd) { & wsl.exe -d $Distro -u root -- @Cmd }

foreach ($d in $Distros) {
  Write-Host "`n=================== $d ===================" -ForegroundColor Cyan
  $binW  = (Invoke-Wsl $d @('wslpath', '-u', $bin) | Out-String).Trim()
  $repoW = (Invoke-Wsl $d @('wslpath', '-u', $repo) | Out-String).Trim()
  Invoke-Wsl $d @('sh', '-c', 'rm -rf /root/pbtest && mkdir -p /root/pbtest/x')
  Invoke-Wsl $d @('cp', $binW, '/root/pbtest/carryall')
  Invoke-Wsl $d @('cp', '-r', "$repoW/tests/fixtures", '/root/pbtest/fixtures')
  # strip CR in case git checked the script out with Windows line endings
  Invoke-Wsl $d @('sh', '-c', "tr -d '\r' < $repoW/tests/linux/distro-test.sh > /root/pbtest/distro-test.sh")
  Invoke-Wsl $d @('chmod', '+x', '/root/pbtest/carryall')
  Invoke-Wsl $d @('sh', '-c', 'cd /root/pbtest && sh ./distro-test.sh ./carryall ./fixtures /root/pbtest/x')
  if ($LASTEXITCODE -ne 0) { $failed += $d }
}

Write-Host ""
if ($failed.Count) { Write-Host "FAILED on: $($failed -join ', ')" -ForegroundColor Red; exit 1 }
Write-Host "All distributions passed." -ForegroundColor Green
