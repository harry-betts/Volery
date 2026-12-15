# Tests deploy/install.ps1's download paths against a local web server, with
# a real voleryd.exe (Windows CI; needs Python for the web server):
#   pwsh scripts/test-install.ps1 -Voleryd target\debug\voleryd.exe
# The machine is set up as an already-joined device, so the installer
# upgrades it (no join code or approval needed). No scheduled task is made.
param([Parameter(Mandatory = $true)][string]$Voleryd)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$installer = Join-Path $root "deploy\install.ps1"
$work = Join-Path ([IO.Path]::GetTempPath()) ("volery-install-test-" + [guid]::NewGuid().ToString("N").Substring(0, 8))
$srv = Join-Path $work "srv"
$dl = Join-Path $srv "download"
$home_ = Join-Path $work "home"
$prefix = Join-Path $work "bin"
New-Item -ItemType Directory -Force -Path $dl, $home_, $prefix | Out-Null

$arch = if (($env:PROCESSOR_ARCHITEW6432, $env:PROCESSOR_ARCHITECTURE) -contains "ARM64") { "aarch64" } else { "x86_64" }
$name = "voleryd-windows-$arch.exe"
$port = Get-Random -Minimum 20000 -Maximum 40000
$server = "http://127.0.0.1:$port"
$web = Start-Process python -ArgumentList @("-m", "http.server", "$port", "--bind", "127.0.0.1", "--directory", $srv) -PassThru -WindowStyle Hidden
$failed = $false

function Sums([string]$dir) {
  $lines = Get-ChildItem -LiteralPath $dir -File | Where-Object { $_.Name -ne "SHA256SUMS" } | ForEach-Object { "{0}  {1}" -f (Get-FileHash -Algorithm SHA256 -LiteralPath $_.FullName).Hash.ToLowerInvariant(), $_.Name }
  Set-Content -LiteralPath (Join-Path $dir "SHA256SUMS") -Value $lines -Encoding ascii
}
function Check([string]$what, [bool]$ok) {
  if ($ok) { Write-Host "ok   $what" } else { Write-Host "FAIL $what"; $script:failed = $true }
}
function Install {
  $env:VOLERY_HOME = $home_
  $env:VOLERY_PREFIX = $prefix
  $env:VOLERY_NO_SERVICE = "1"
  $out = & pwsh -NoProfile -File $installer -Upgrade 2>&1 | Out-String
  return @{ Code = $LASTEXITCODE; Out = $out }
}

try {
  for ($i = 0; $i -lt 50; $i++) {
    try { Invoke-WebRequest -Uri "$server/" -UseBasicParsing | Out-Null; break } catch { Start-Sleep -Milliseconds 200 }
  }
  # An already-joined device of this server, without a pinned release key.
  Set-Content -LiteralPath (Join-Path $home_ "state.json") -Value "{`"server`": `"$server`", `"account`": `"00`", `"release_key`": null}" -Encoding ascii
  $bin = Join-Path $prefix "voleryd.exe"

  # 1. Download from the server, checksum, install.
  Copy-Item -LiteralPath $Voleryd -Destination (Join-Path $dl $name)
  Sums $dl
  $r = Install
  Check "an upgrade from the server succeeds" ($r.Code -eq 0)
  Check "it says only the checksums are checked" ($r.Out -match "no pinned release key")
  Check "voleryd.exe is installed and runs" ((Test-Path -LiteralPath $bin) -and ((& $bin help 2>&1 | Out-String) -match "voleryd"))

  # 2. A download that doesn't match the checksums is refused; nothing changes.
  $before = (Get-FileHash -LiteralPath $bin).Hash
  Add-Content -LiteralPath (Join-Path $dl $name) -Value "tampered" -Encoding ascii
  $r = Install
  Check "a tampered download is refused" ($r.Code -ne 0 -and $r.Out -match "checksum")
  Check "the installed voleryd is unchanged" ((Get-FileHash -LiteralPath $bin).Hash -eq $before)

  # 3. The server has no Windows build: the release of its version is used.
  Remove-Item -LiteralPath (Join-Path $dl $name), (Join-Path $dl "SHA256SUMS")
  New-Item -ItemType Directory -Force -Path (Join-Path $srv "v1"), (Join-Path $srv "rel\v9.9.9") | Out-Null
  Set-Content -LiteralPath (Join-Path $srv "v1\version") -Value "9.9.9" -NoNewline -Encoding ascii
  Copy-Item -LiteralPath $Voleryd -Destination (Join-Path $srv "rel\v9.9.9\$name")
  Sums (Join-Path $srv "rel\v9.9.9")
  $env:VOLERY_RELEASES = "$server/rel"
  $r = Install
  Check "without a server build, the matching release is used" ($r.Code -eq 0 -and $r.Out -match "v9\.9\.9")

  # 4. No build anywhere: a clear error.
  Remove-Item -Recurse -LiteralPath (Join-Path $srv "rel\v9.9.9")
  $r = Install
  Check "no build anywhere says so" ($r.Code -ne 0 -and $r.Out -match "9\.9\.9")
} finally {
  Stop-Process -Id $web.Id -Force -ErrorAction SilentlyContinue
  Remove-Item -Recurse -Force -LiteralPath $work -ErrorAction SilentlyContinue
}

if ($failed) { Write-Host "some install.ps1 tests failed"; exit 1 }
Write-Host "all install.ps1 tests passed"
