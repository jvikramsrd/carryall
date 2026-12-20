<#
.SYNOPSIS
  Moves archives between Windows and WSL distributions and checks every file arrives intact.

.DESCRIPTION
  Windows -> Linux: a backup made here is restored in each distro and checked with sha256sum.
  Linux -> Windows: each distro makes a backup (including names Windows cannot store), which is
  restored here; checksums must match and the unstorable names must be renamed, not dropped.
  Nothing is installed anywhere. Archives are encrypted, so the password path is covered too.

.EXAMPLE
  # -WindowsExe must be a console build (cargo build --release --no-default-features): the GUI build is a Windows-subsystem
  # program, so PowerShell neither waits for it nor captures its output, and this script would check files too early.
  .\tests\linux\cross-os.ps1 -WindowsExe .\target\release\carryall.exe `
      -LinuxBinary .\target\x86_64-unknown-linux-musl\release\carryall -Distros Debian,archlinux
#>
param(
  [Parameter(Mandatory)] [string] $WindowsExe,
  [Parameter(Mandatory)] [string] $LinuxBinary,
  [Parameter(Mandatory)] [string[]] $Distros
)

$ErrorActionPreference = 'Continue'
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
$exe = (Resolve-Path $WindowsExe).Path
$lin = (Resolve-Path $LinuxBinary).Path

# Refuse a GUI-subsystem exe up front: it would make every check below run before the command finished.
$pe = [IO.File]::ReadAllBytes($exe)
$subsystem = [BitConverter]::ToUInt16($pe, [BitConverter]::ToInt32($pe, 0x3C) + 24 + 68)
if ($subsystem -ne 3) {
  Write-Host "FAIL: $exe is a GUI-subsystem build (PE subsystem $subsystem). PowerShell does not wait for it or capture its output." -ForegroundColor Red
  Write-Host "      Build the console version with: cargo build --release --no-default-features" -ForegroundColor Red
  exit 2
}
$work = Join-Path ([IO.Path]::GetTempPath()) ("pb-cross-" + [Guid]::NewGuid().ToString('N').Substring(0, 8))
New-Item -ItemType Directory -Path $work | Out-Null
$fwd = { param($p) $p -replace '\\', '/' }   # wsl.exe hands arguments to a shell, which eats backslashes
$env:CARRYALL_PASSWORD = 'cross-os-password-123'
$utf8 = New-Object System.Text.UTF8Encoding $false
$fail = 0
function Ok($m) { Write-Host "PASS: $m" -ForegroundColor Green }
function Bad($m) { Write-Host "FAIL: $m" -ForegroundColor Red; $script:fail++ }
function Wsl([string]$d, [string[]]$c) { & wsl.exe -d $d -u root -- @c }

# ---- sample data made on Windows (ASCII-only script: non-ASCII names are built from code points)
$src = Join-Path $work 'WinDocs'
New-Item -ItemType Directory -Path (Join-Path $src 'sub dir\deeper') -Force | Out-Null
[IO.File]::WriteAllText((Join-Path $src 'plain.txt'), "plain`r`nwith CRLF line endings`r`n", $utf8)
$accents = "$([char]0xFC)n$([char]0xEF)-$([char]0xE7)$([char]0xF6)d$([char]0xE9).txt"
$cjk = "$([char]0x65E5)$([char]0x672C)$([char]0x8A9E).txt"
[IO.File]::WriteAllText((Join-Path $src $accents), "accents`n", $utf8)
[IO.File]::WriteAllText((Join-Path $src $cjk), "cjk`n", $utf8)
[IO.File]::WriteAllText((Join-Path $src 'sub dir\file one.txt'), "spaces`n", $utf8)
$rnd = New-Object byte[] 700000; (New-Object Random 42).NextBytes($rnd)
[IO.File]::WriteAllBytes((Join-Path $src 'sub dir\deeper\random.bin'), $rnd)
[IO.File]::WriteAllBytes((Join-Path $src 'empty.txt'), [byte[]]@())
$sums = Get-ChildItem $src -Recurse -File | Sort-Object FullName | ForEach-Object {
  $rel = $_.FullName.Substring($src.Length + 1) -replace '\\', '/'
  "$((Get-FileHash $_.FullName -Algorithm SHA256).Hash.ToLower())  $rel"
}
[IO.File]::WriteAllText((Join-Path $work 'win.sha256'), (($sums -join "`n") + "`n"), $utf8)
$winArchive = Join-Path $work 'win.tar.zst.enc'
& $exe backup $winArchive $src | Out-Host
if ($LASTEXITCODE -eq 0 -and (Test-Path $winArchive)) { Ok "Windows made an encrypted backup ($((Get-Item $winArchive).Length) bytes)" } else { Bad 'Windows backup failed'; exit 1 }

foreach ($d in $Distros) {
  Write-Host "`n=== $d ===" -ForegroundColor Cyan
  $w = & $fwd $work
  $wslWork = (Wsl $d @('wslpath', '-u', $w) | Out-String).Trim()
  $wslBin = (Wsl $d @('wslpath', '-u', (& $fwd $lin)) | Out-String).Trim()
  $wslMk = (Wsl $d @('wslpath', '-u', (& $fwd (Join-Path $repo 'tests\linux\make-linux-data.sh'))) | Out-String).Trim()
  $t = "/tmp/pb-cross-$d"

  # Windows -> Linux
  Wsl $d @('sh', '-c', "rm -rf $t && mkdir -p $t")
  # environment variables do not cross into WSL, so pass the password explicitly
  Wsl $d @('sh', '-c', "CARRYALL_PASSWORD=$($env:CARRYALL_PASSWORD) $wslBin restore $wslWork/win.tar.zst.enc $t/restored") | Out-Host
  if ($LASTEXITCODE -eq 0) { Ok 'restored the Windows backup on Linux' } else { Bad 'restore of the Windows backup failed' }
  Wsl $d @('sh', '-c', "cd $t/restored/WinDocs && sha256sum -c $wslWork/win.sha256") | Out-Host
  if ($LASTEXITCODE -eq 0) { Ok 'every Windows file arrived byte-for-byte (accents, CJK, spaces, CRLF, empty, binary)' } else { Bad 'checksum mismatch after Windows -> Linux' }

  # Linux -> Windows
  Wsl $d @('sh', $wslMk, "$t/LinDocs")
  $arc = Join-Path $work "lin-$d.tar.zst.enc"
  $wslArc = "$wslWork/lin-$d.tar.zst.enc"
  Wsl $d @('sh', '-c', "CARRYALL_PASSWORD=$($env:CARRYALL_PASSWORD) $wslBin backup $wslArc $t/LinDocs") | Out-Host
  if ($LASTEXITCODE -ne 0 -or -not (Test-Path $arc)) { Bad "$d could not make a backup"; continue }
  Wsl $d @('cp', "$t/LinDocs.sha256", "$wslWork/lin-$d.sha256")
  Wsl $d @('rm', '-rf', $t)

  & $exe verify $arc | Out-Host
  if ($LASTEXITCODE -eq 0) { Ok 'Windows verified the Linux backup' } else { Bad 'Windows could not verify the Linux backup' }
  $dest = Join-Path $work "restored-$d"
  $msg = & $exe restore $arc $dest
  $msg | Out-Host
  if ($LASTEXITCODE -ne 0) { Bad 'Windows restore failed'; continue }
  $root = Join-Path $dest 'LinDocs'
  $bad = 0
  foreach ($line in [IO.File]::ReadAllLines((Join-Path $work "lin-$d.sha256"), $utf8)) {
    if (-not $line) { continue }
    $hash, $rel = $line -split '  ', 2
    $f = Join-Path $root ($rel -replace '/', '\')
    if (-not (Test-Path -LiteralPath $f)) { $bad++; Write-Host "  missing: $rel" }
    elseif ((Get-FileHash -LiteralPath $f -Algorithm SHA256).Hash.ToLower() -ne $hash) { $bad++; Write-Host "  differs: $rel" }
  }
  if ($bad -eq 0) { Ok 'every Linux file arrived byte-for-byte' } else { Bad "$bad Linux file(s) missing or different on Windows" }
  $count = (Get-ChildItem $root -Recurse -File).Count
  # 6 storable files + 2 whose names Windows cannot store ("report: final?.txt", "CON.txt"); the symlink is not archived
  if ($count -eq 8) { Ok 'names Windows cannot store were renamed, not dropped (8 files)' } else { Bad "expected 8 files on Windows, found $count" }
  if ("$msg" -match 'renamed') { Ok 'the result message says names were renamed' } else { Bad 'result message does not mention renamed files' }
}

Remove-Item Env:\CARRYALL_PASSWORD -ErrorAction SilentlyContinue
Write-Host ""
if ($fail) { Write-Host "$fail check(s) failed. Files kept in $work" -ForegroundColor Red; exit 1 }
Remove-Item $work -Recurse -Force
Write-Host 'All cross-OS checks passed.' -ForegroundColor Green
