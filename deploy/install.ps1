# Volery device installer for Windows (Windows PowerShell 5.1 or PowerShell 7).
# Linux and macOS use deploy/install.sh instead.
#
# Project: https://github.com/harry-betts/Volery
#
# Install (the web app's Add device shows this command with your code; paste
# it into PowerShell, not Command Prompt):
#   & ([scriptblock]::Create((irm https://raw.githubusercontent.com/harry-betts/Volery/main/deploy/install.ps1))) -Server https://YOUR-SERVER -Code <join-code>
#
# Upgrade a device that's already joined (the device keeps its keys and
# account; a device that pinned a release key only installs a signed release,
# through `voleryd update`; the existing scheduled task decides where voleryd
# and the device state live):
#   & ([scriptblock]::Create((irm https://raw.githubusercontent.com/harry-betts/Volery/main/deploy/install.ps1))) -Upgrade
# (add -Server https://YOUR-SERVER to use another server than the one the
# device joined). Or, without parameters:
#   $env:VOLERY_SERVER = "https://YOUR-SERVER"; irm https://raw.githubusercontent.com/harry-betts/Volery/main/deploy/install.ps1 | iex
#
# Your server also serves this script at https://YOUR-SERVER/download/install.ps1.
#
# Downloads voleryd from your own Volery server (so it matches the server's
# version), or, when the server has no Windows build, the release of the same
# version from GitHub. Then asks to join your account (approve it in the
# browser after comparing the safety code), and registers a scheduled task
# named "Volery" that starts voleryd when you sign in to Windows. No
# administrator rights are needed.
#
# Options (environment):
#   VOLERY_SERVER   server base URL, instead of -Server (on an upgrade,
#                   defaults to the joined server)
#   VOLERY_PREFIX   install folder for voleryd.exe
#                   (default: %LOCALAPPDATA%\Programs\Volery)
#   VOLERY_HOME     where the device keeps its keys and state
#                   (default: %APPDATA%\Volery); the task uses the same folder
#   VOLERY_NO_SERVICE=1   don't register the scheduled task or start voleryd
#   VOLERY_RELEASES base URL of release downloads, used when the server has no
#                   voleryd for Windows
#                   (default: https://github.com/harry-betts/Volery/releases/download)
#
# This file must stay plain ASCII: Windows PowerShell 5.1 misreads other
# characters in scripts fetched with irm.

param(
  [string]$Server = "",
  [string]$Code = "",
  [switch]$Upgrade
)

function Invoke-VoleryInstall {
  param([string]$Server, [string]$Code, [switch]$Upgrade)

  $ErrorActionPreference = "Stop"
  # Invoke-WebRequest's progress bar makes downloads many times slower in 5.1.
  $ProgressPreference = "SilentlyContinue"
  # Windows PowerShell 5.1 may not offer TLS 1.2 by default.
  try { [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12 } catch {}

  $TaskName = "Volery"
  $Name = "voleryd-windows-x86_64.exe"
  $Releases = if ($env:VOLERY_RELEASES) { $env:VOLERY_RELEASES } else { "https://github.com/harry-betts/Volery/releases/download" }

  function Say([string]$Msg) { Write-Host $Msg }
  function Warn([string]$Msg) { Write-Host "warning: $Msg" -ForegroundColor Yellow }
  function Fail([string]$Msg) { throw [System.InvalidOperationException]::new($Msg) }

  # Downloads $Url to $OutFile; returns the HTTP status (0: couldn't connect).
  function Get-Download([string]$Url, [string]$OutFile) {
    try {
      Invoke-WebRequest -Uri $Url -OutFile $OutFile -UseBasicParsing -MaximumRedirection 10
      return 200
    } catch {
      $r = $null
      try { $r = $_.Exception.Response } catch {}
      if ($r) { try { return [int]$r.StatusCode } catch {} }
      return 0
    }
  }

  # Runs voleryd in this console (so its messages, like the safety code, show
  # as they come) and returns its exit code (-1 if it couldn't start). Not
  # through a pipe: `run --background` leaves a process running that must not
  # hold this script's output open. WaitForExit, not Start-Process -Wait, which
  # also waits for that background process.
  function Invoke-Native([string]$Exe, [string[]]$Arguments) {
    $argLine = ($Arguments | ForEach-Object { if ($_ -match '\s' -or $_ -eq "") { '"' + $_ + '"' } else { $_ } }) -join " "
    try {
      $p = Start-Process -FilePath $Exe -ArgumentList $argLine -NoNewWindow -PassThru
      $null = $p.Handle # keeps the exit code readable after it exits
      $p.WaitForExit()
      return $p.ExitCode
    } catch {
      Write-Host $_.Exception.Message
      return -1
    }
  }

  if ($PSVersionTable.PSEdition -eq "Core" -and -not $IsWindows) {
    Fail "this installer is for Windows. On Linux and macOS use deploy/install.sh (Devices > Add device in the web app shows its command)."
  }
  $arch = $env:PROCESSOR_ARCHITEW6432
  if (-not $arch) { $arch = $env:PROCESSOR_ARCHITECTURE }
  switch ($arch) {
    "AMD64" {}
    "ARM64" { $Name = "voleryd-windows-aarch64.exe" }
    default { Fail "unsupported CPU architecture: $arch (64-bit Windows is needed)" }
  }

  # Where an existing Volery task runs voleryd from, and its state folder.
  $TaskBin = ""
  $TaskHome = ""
  $task = $null
  try { $task = Get-ScheduledTask -TaskPath "\" -TaskName $TaskName -ErrorAction SilentlyContinue | Select-Object -First 1 } catch {}
  if ($task -and $task.Actions -and $task.Actions.Count -gt 0) {
    $TaskBin = ([string]$task.Actions[0].Execute).Trim('"')
    $args0 = [string]$task.Actions[0].Arguments
    if ($args0 -match '--home\s+"([^"]+)"') { $TaskHome = $Matches[1] } elseif ($args0 -match '--home\s+(\S+)') { $TaskHome = $Matches[1] }
  }

  $StateDir = if ($env:VOLERY_HOME) { $env:VOLERY_HOME } else { Join-Path $env:APPDATA "Volery" }
  $Prefix = if ($env:VOLERY_PREFIX) { $env:VOLERY_PREFIX } else { Join-Path $env:LOCALAPPDATA "Programs\Volery" }
  # A trailing backslash would escape the closing quote in the task's arguments.
  $StateDir = $StateDir.TrimEnd("\")
  $Prefix = $Prefix.TrimEnd("\")
  $Bin = Join-Path $Prefix "voleryd.exe"
  # An upgrade keeps using the binary and device state the task points at,
  # wherever the first install put them.
  if ($TaskHome -and (Test-Path -LiteralPath (Join-Path $TaskHome "state.json"))) {
    if ($env:VOLERY_HOME -and $env:VOLERY_HOME.TrimEnd("\") -ne $TaskHome) {
      Say "note: the Volery task uses the device in $TaskHome, so that's the one being upgraded (VOLERY_HOME=$env:VOLERY_HOME is ignored)."
    }
    $StateDir = $TaskHome
  }
  if ($TaskBin -and (Test-Path -LiteralPath (Join-Path $StateDir "state.json")) -and $TaskBin -ne $Bin) {
    if ($env:VOLERY_PREFIX) {
      Say "note: the Volery task runs $TaskBin, so that's the program being replaced (VOLERY_PREFIX=$env:VOLERY_PREFIX is ignored)."
    }
    $Bin = $TaskBin
    $Prefix = Split-Path -Parent $Bin
  }
  $StateFile = Join-Path $StateDir "state.json"

  if (-not $Server) { $Server = $env:VOLERY_SERVER }
  $Joined = Test-Path -LiteralPath $StateFile
  $ReleaseKey = ""
  if ($Joined) {
    if ($Code) {
      Say "This computer is already a Volery device (state in $StateDir); upgrading it and keeping its account."
      Say "To join a different account instead, run ``voleryd leave`` first, then run this command again."
    }
    $Upgrade = $true
    $state = $null
    try { $state = Get-Content -Raw -LiteralPath $StateFile | ConvertFrom-Json } catch {}
    if ($state) {
      # Upgrades default to the server this device already uses.
      if (-not $Server -and $state.server -is [string]) { $Server = $state.server }
      # The release key pinned when the device joined (if its server published one).
      if ($state.release_key -is [string] -and $state.release_key -match '^[0-9a-fA-F]+$') { $ReleaseKey = $state.release_key }
    }
  } elseif ($Upgrade) {
    Fail "this computer isn't a Volery device yet (no state in $StateDir). Copy the install command from the web app (Devices > Add device)."
  } elseif (-not $Code) {
    Fail "missing join code. Copy the whole command from the Volery web app (Devices > Add device)."
  }
  if ($Server) { $Server = $Server.TrimEnd("/") }

  # The previous voleryd.exe is renamed aside when it's replaced (Windows
  # doesn't let a running program's file be overwritten); tidy up old ones.
  New-Item -ItemType Directory -Force -Path $Prefix | Out-Null
  Get-ChildItem -LiteralPath $Prefix -Filter "voleryd.exe*.old" -ErrorAction SilentlyContinue | Remove-Item -Force -ErrorAction SilentlyContinue

  $script:Tmp = ""
  $script:Sums = ""
  $NewBin = ""
  if ($Upgrade -and $ReleaseKey -and (Test-Path -LiteralPath $Bin)) {
    # This device pinned a release key when it joined: let the voleryd it
    # already trusts fetch the update, which it installs only if that key signed
    # the release checksums. Never fall back to an unsigned download here.
    Say "Checking for a signed update (this device only installs releases signed with its pinned release key)"
    $oldHome = $env:VOLERY_HOME
    $oldInst = $env:VOLERY_INSTALLER
    $env:VOLERY_HOME = $StateDir
    $env:VOLERY_INSTALLER = "1"
    try { $rc = Invoke-Native $Bin @("update") } finally { $env:VOLERY_HOME = $oldHome; $env:VOLERY_INSTALLER = $oldInst }
    if ($rc -ne 0) {
      Fail "the update was refused or failed (see above), so nothing was changed. If the server's release isn't signed, its admin has to sign it (docs/self-hosting.md, `"Upgrading`")."
    }
  } elseif ($Server) {
    if ($Upgrade -and $ReleaseKey) {
      Warn "$Bin is missing, so the release key this device pinned can't be used; the new voleryd is only checked against checksums from the same server."
    } elseif ($Upgrade) {
      Warn "this device has no pinned release key (its server didn't publish one when it joined), so the new voleryd is only checked against checksums from the same server."
    }
    $Url = "$Server/download/$Name"
    $SumsUrl = "$Server/download/SHA256SUMS"
    # Next to its destination, so the final move is a rename on the same drive.
    $script:Tmp = Join-Path $Prefix (".voleryd-" + [guid]::NewGuid().ToString("N").Substring(0, 8) + ".exe")
    $script:Sums = Join-Path $Prefix (".SHA256SUMS-" + [guid]::NewGuid().ToString("N").Substring(0, 8))
    Say "Downloading voleryd for Windows from $Url"
    $status = Get-Download $Url $script:Tmp
    if ($status -eq 404) {
      # No Windows build on the server: the published release of the server's
      # own version, checked against that release's checksums.
      $ver = ""
      try {
        $c = (Invoke-WebRequest -Uri "$Server/v1/version" -UseBasicParsing).Content
        if ($c -is [byte[]]) { $c = [Text.Encoding]::UTF8.GetString($c) }
        $ver = ([string]$c) -replace '[^0-9A-Za-z.+-]', ''
      } catch {}
      if (-not $ver) {
        Fail "the server at $Server has no voleryd for Windows and doesn't say which version it runs. Ask its admin to add one (docs/self-hosting.md, `"Devices on other platforms`")."
      }
      $base = "$($Releases.TrimEnd('/'))/v$ver"
      $Url = "$base/$Name"
      $SumsUrl = "$base/SHA256SUMS"
      Say "The server has no voleryd for Windows; downloading release v$ver from $Url"
      $status = Get-Download $Url $script:Tmp
      if ($status -ne 200) {
        Fail "there's no voleryd for Windows in release v$ver either (HTTP $status). Ask the server's admin to add one (docs/self-hosting.md, `"Devices on other platforms`")."
      }
    }
    switch ($status) {
      200 {}
      404 { Fail "the server at $Server has no voleryd for Windows. Ask its admin to add one (docs/self-hosting.md, `"Devices on other platforms`")." }
      0 { Fail "couldn't reach $Server. Check the address and that this computer can reach it." }
      default { Fail "downloading $Url failed (HTTP $status)" }
    }
    # Check the download against the release checksums (signed with the
    # offline release key; `volery-release verify` checks that signature).
    $sumsStatus = Get-Download $SumsUrl $script:Sums
    if ($sumsStatus -eq 200) {
      $want = ""
      foreach ($line in Get-Content -LiteralPath $script:Sums) {
        $parts = $line.Trim() -split '\s+', 2
        if ($parts.Count -eq 2 -and ($parts[1] -eq $Name -or $parts[1] -eq "*$Name")) { $want = $parts[0].ToLowerInvariant() }
      }
      if (-not $want) { Fail "$Name is not listed in the release checksums" }
      # .NET directly: Get-FileHash is missing when Windows PowerShell starts from PowerShell 7.
      $sha = [System.Security.Cryptography.SHA256]::Create()
      $stream = [System.IO.File]::OpenRead($script:Tmp)
      try { $got = ([BitConverter]::ToString($sha.ComputeHash($stream)) -replace "-", "").ToLowerInvariant() } finally { $stream.Dispose(); $sha.Dispose() }
      if ($want -ne $got) { Fail "checksum mismatch for ${Name}: the download is corrupt or was tampered with" }
      Say "Checksum OK"
    } else {
      # Not "there are none": don't suggest turning the check off because a download failed.
      if ($sumsStatus -ne 404) { Fail "couldn't download the release checksums from $SumsUrl, so the download can't be checked; nothing was changed. Try again in a moment." }
      if ($env:VOLERY_ALLOW_UNVERIFIED -ne "1") {
        Fail "there are no release checksums at $SumsUrl, so the download can't be checked; nothing was changed. Ask the server's admin to add SHA256SUMS to its downloads, or set VOLERY_ALLOW_UNVERIFIED=1 to install anyway."
      }
      Warn "no release checksums at $SumsUrl; installing without an integrity check (VOLERY_ALLOW_UNVERIFIED=1)"
    }
    # Make sure it runs here before replacing anything.
    $eap = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    $ok = $false
    $out = ""
    try {
      $out = (& $script:Tmp help 2>&1 | Out-String)
      $ok = ($LASTEXITCODE -eq 0)
    } catch {
      $out = $_.Exception.Message
    } finally {
      $ErrorActionPreference = $eap
    }
    if (-not $ok) {
      Say $out.Trim()
      Fail "the downloaded voleryd doesn't run on this computer (see the message above); nothing was changed."
    }
    $NewBin = $script:Tmp
  } elseif (-not (Test-Path -LiteralPath $Bin)) {
    Fail "no server given (use -Server https://YOUR-SERVER) and $Bin doesn't exist"
  }

  $Service = $env:VOLERY_NO_SERVICE -ne "1"

  # Agents run in sessiond, a helper started by voleryd that survives voleryd
  # restarts so chats keep going. After an upgrade it still runs the previous
  # version, so replace it too when it's idle (call this while voleryd is
  # stopped, or voleryd would start a new one from the old program). With
  # chats open it's left alone: restarting it would interrupt them.
  $script:SessiondNote = ""
  function Stop-IdleSessiond([string]$RestartHint) {
    if (-not $Upgrade) { return }
    $pidFile = Join-Path $StateDir "sessiond.pid"
    if (-not (Test-Path -LiteralPath $pidFile)) { return }
    $raw = ([string](Get-Content -Raw -LiteralPath $pidFile)).Trim()
    if ($raw -notmatch '^\d+$') { return }
    $proc = Get-Process -Id ([int]$raw) -ErrorAction SilentlyContinue
    # The pid may have been reused by another program since.
    if (-not $proc -or $proc.ProcessName -ne "voleryd") { return }
    $jsonFile = Join-Path $StateDir "sessiond.json"
    if (Test-Path -LiteralPath $jsonFile) {
      $open = ([string](Get-Content -Raw -LiteralPath $jsonFile)) -replace '\s', ''
      if ($open -and $open -ne "[]") {
        $script:SessiondNote = "Open chats switch to the new version by themselves once no agent is replying."
        return
      }
    }
    Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue
    try { Wait-Process -Id $proc.Id -Timeout 5 -ErrorAction SilentlyContinue } catch {}
  }

  $q = [char]34
  $runArgs = "run --background --home $q$StateDir$q"
  $restartHint = "& $q$Bin$q stop --home $q$StateDir$q; Stop-Process -Id (Get-Content $q$StateDir\sessiond.pid$q); & $q$Bin$q $runArgs"

  if ($Upgrade -and $Service -and (Test-Path -LiteralPath $Bin)) {
    # Stop the running voleryd so the new one takes over.
    Invoke-Native $Bin @("stop", "--home", $StateDir) | Out-Null
    Stop-IdleSessiond $restartHint
  }

  if ($NewBin) {
    if (Test-Path -LiteralPath $Bin) {
      # A running voleryd.exe (sessiond with chats open, say) can't be
      # overwritten, but it can be renamed.
      $old = "$Bin.old"
      if (Test-Path -LiteralPath $old) { $old = "$Bin." + [guid]::NewGuid().ToString("N").Substring(0, 8) + ".old" }
      Move-Item -LiteralPath $Bin -Destination $old -Force
    }
    Move-Item -LiteralPath $NewBin -Destination $Bin -Force
    $script:Tmp = ""
  }

  # Make `voleryd` work in new terminals: add its folder to your PATH.
  try {
    # Read and written as stored (unexpanded), so entries like %USERPROFILE%\bin stay as they are.
    $key = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey("Environment")
    $userPath = [string]$key.GetValue("Path", "", [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
    $entries = @($userPath -split ";" | Where-Object { $_ -ne "" })
    if (-not ($entries | Where-Object { $_.TrimEnd("\") -ieq $Prefix })) {
      $newPath = (@($entries) + $Prefix) -join ";"
      $key.SetValue("Path", $newPath, [Microsoft.Win32.RegistryValueKind]::ExpandString)
      # Tells Windows (Explorer, new terminals) that the environment changed.
      [Environment]::SetEnvironmentVariable("VOLERY_INSTALL_REFRESH", "1", "User")
      [Environment]::SetEnvironmentVariable("VOLERY_INSTALL_REFRESH", $null, "User")
      Say "Added $Prefix to your PATH (for new terminals)."
    }
    $key.Close()
    if (-not (($env:Path -split ";") | Where-Object { $_.TrimEnd("\") -ieq $Prefix })) { $env:Path = "$env:Path;$Prefix" }
  } catch {
    Warn "couldn't add $Prefix to your PATH; run voleryd as $Bin"
  }

  if (-not $Upgrade) {
    # Join (prints the safety code to compare in the browser), without starting.
    $rc = Invoke-Native $Bin @("join", $Code, "--no-run")
    if ($rc -ne 0) { Fail "joining didn't complete (see above). Get a new code in the web app (Devices > Add device) and run its command again." }
  }

  if (-not $Service) {
    if ($Upgrade) {
      Say "Installed the new voleryd. Stop the running voleryd and its sessiond, then start it again: & $q$Bin$q run"
    } else {
      Say "Installed. Start it with: & $q$Bin$q run"
    }
    return
  }

  # Start voleryd whenever you sign in to Windows, as you, without a console
  # window. No administrator rights needed. Re-registering keeps it current.
  $user = [System.Security.Principal.WindowsIdentity]::GetCurrent().Name
  $registered = $false
  try {
    $action = New-ScheduledTaskAction -Execute $Bin -Argument $runArgs -WorkingDirectory $env:USERPROFILE
    $trigger = New-ScheduledTaskTrigger -AtLogOn -User $user
    $principal = New-ScheduledTaskPrincipal -UserId $user -LogonType Interactive -RunLevel Limited
    $settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -StartWhenAvailable -ExecutionTimeLimit ([TimeSpan]::Zero) -MultipleInstances IgnoreNew
    Register-ScheduledTask -TaskName $TaskName -Description "Starts Volery's voleryd when you sign in (https://github.com/harry-betts/Volery)." -Action $action -Trigger $trigger -Principal $principal -Settings $settings -Force | Out-Null
    $registered = $true
  } catch {
    Warn "couldn't register the scheduled task that starts voleryd when you sign in ($($_.Exception.Message)). Start it yourself after signing in: & $q$Bin$q $runArgs"
  }

  # Start it now.
  $rc = Invoke-Native $Bin @("run", "--background", "--home", $StateDir)
  if ($rc -ne 0) {
    Fail "voleryd is installed but didn't start (see above). Try starting it in the foreground to see why: & $q$Bin$q run"
  }
  $when = if ($registered) { " It starts by itself when you sign in to Windows." } else { "" }
  if ($Upgrade) { Say "voleryd is upgraded and running.$when" } else { Say "voleryd is running.$when" }
  if ($StateDir -ieq (Join-Path $env:APPDATA "Volery")) {
    Say "To check on it: voleryd status. To stop it: voleryd stop."
  } else {
    Say "To stop it: & $q$Bin$q stop --home $q$StateDir$q"
  }
  if ($script:SessiondNote) { Say $script:SessiondNote }
}

$voleryFailed = $false
try {
  Invoke-VoleryInstall -Server $Server -Code $Code -Upgrade:$Upgrade
} catch {
  $voleryFailed = $true
  Write-Host "error: $($_.Exception.Message)" -ForegroundColor Red
} finally {
  foreach ($f in @($script:Tmp, $script:Sums)) { if ($f) { Remove-Item -LiteralPath $f -Force -ErrorAction SilentlyContinue } }
}
if ($voleryFailed) {
  # `exit` would close the PowerShell window when this runs from irm; only use
  # it when run as a script file.
  $global:LASTEXITCODE = 1
  if ($PSCommandPath) { exit 1 }
}
