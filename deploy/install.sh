#!/bin/sh
# Volery device installer for Linux and macOS (Windows: deploy/install.ps1,
# run from PowerShell; the web app's Add device shows its command).
#
# Project: https://github.com/harry-betts/Volery
#
# Install (the web app's Add device shows this command with your code):
#   curl -fsSL https://raw.githubusercontent.com/harry-betts/Volery/main/deploy/install.sh | VOLERY_SERVER=https://YOUR-SERVER sh -s -- <join-code>
#
# Upgrade a device that's already joined (the device keeps its keys and
# account; a device that pinned a release key only installs a signed release,
# through `voleryd update`; the existing service decides where voleryd and the
# device state live):
#   curl -fsSL https://raw.githubusercontent.com/harry-betts/Volery/main/deploy/install.sh | VOLERY_SERVER=https://YOUR-SERVER sh -s -- --upgrade
#
# Your server also serves this script at https://YOUR-SERVER/download/install.sh.
#
# Downloads voleryd from your own Volery server (so it matches the server's
# version), or, when the server has no build for this platform, the release of
# the same version from GitHub. Then asks to join your account (approve it in
# the browser after comparing the safety code), and installs a per-user service
# so it starts at login and survives reboots.
#
# Options (environment):
#   VOLERY_SERVER   server base URL (on an upgrade, defaults to the joined server)
#   VOLERY_PREFIX   install directory for the binary   (default: ~/.local/bin)
#   VOLERY_HOME     where the device keeps its keys and state
#                   (default: $XDG_CONFIG_HOME/volery, i.e. ~/.config/volery);
#                   the service is set up to use the same directory
#   VOLERY_NO_SERVICE=1   don't install the systemd/launchd service
#   VOLERY_ALLOW_UNVERIFIED=1   install even if there are no checksums to
#                   check the download against
#   VOLERY_RELEASES base URL of release downloads, used when the server has no
#                   voleryd for this platform
#                   (default: https://github.com/harry-betts/Volery/releases/download)
set -eu

say() { printf '%s\n' "$*" >&2; }
die() { say "error: $*"; exit 1; }

CODE=""
UPGRADE=0
for a in "$@"; do
  case "$a" in
    --upgrade) UPGRADE=1 ;;
    -*) die "unknown option: $a" ;;
    *) CODE="$a" ;;
  esac
done

OS=$(uname -s | tr '[:upper:]' '[:lower:]')
ARCH=$(uname -m)
case "$ARCH" in
  x86_64|amd64) ARCH=x86_64 ;;
  aarch64|arm64) ARCH=aarch64 ;;
  *) die "unsupported CPU architecture: $ARCH (x86_64 and aarch64 are supported)" ;;
esac
case "$OS" in
  linux|darwin) ;;
  *) die "unsupported OS: $OS (Linux and macOS are supported)" ;;
esac

UNIT="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user/voleryd.service"
PLIST="$HOME/Library/LaunchAgents/dev.volery.voleryd.plist"

# Where an installed service runs voleryd from, and its VOLERY_HOME (empty if
# there's no service or it doesn't say).
SVC_BIN=""
SVC_HOME=""
if [ "$OS" = linux ] && [ -f "$UNIT" ]; then
  SVC_BIN=$(sed -n 's/^ExecStart="\{0,1\}\([^"]*\)"\{0,1\} run[[:space:]]*$/\1/p' "$UNIT" | head -n 1)
  SVC_HOME=$(sed -n 's/^Environment="\{0,1\}VOLERY_HOME=\([^"]*\)"\{0,1\}[[:space:]]*$/\1/p' "$UNIT" | head -n 1)
elif [ "$OS" = darwin ] && [ -f "$PLIST" ]; then
  unxml() { sed -e 's/&lt;/</g' -e 's/&gt;/>/g' -e 's/&amp;/\&/g'; }
  SVC_BIN=$(sed -n 's/.*<key>ProgramArguments<\/key><array><string>\([^<]*\)<\/string>.*/\1/p' "$PLIST" | head -n 1 | unxml)
  SVC_HOME=$(sed -n 's/.*<key>VOLERY_HOME<\/key><string>\([^<]*\)<\/string>.*/\1/p' "$PLIST" | head -n 1 | unxml)
fi

STATE_DIR="${VOLERY_HOME:-${XDG_CONFIG_HOME:-$HOME/.config}/volery}"
PREFIX="${VOLERY_PREFIX:-$HOME/.local/bin}"
BIN="$PREFIX/voleryd"
# An upgrade keeps the existing service, so it must replace the binary that
# service runs and keep the device state it uses, wherever the first install
# put them.
if [ -n "$SVC_HOME" ] && [ -f "$SVC_HOME/state.json" ]; then
  if [ -n "${VOLERY_HOME:-}" ] && [ "$VOLERY_HOME" != "$SVC_HOME" ]; then
    say "note: the voleryd service uses the device in $SVC_HOME, so that's the one being upgraded (VOLERY_HOME=$VOLERY_HOME is ignored)."
  fi
  STATE_DIR="$SVC_HOME"
fi
if [ -n "$SVC_BIN" ] && [ -f "$STATE_DIR/state.json" ] && [ "$SVC_BIN" != "$BIN" ]; then
  if [ -n "${VOLERY_PREFIX:-}" ]; then
    say "note: the voleryd service runs $SVC_BIN, so that's the binary being replaced (VOLERY_PREFIX=$VOLERY_PREFIX is ignored)."
  fi
  BIN="$SVC_BIN"
  PREFIX=$(dirname "$BIN")
fi

JOINED=0
[ -f "$STATE_DIR/state.json" ] && JOINED=1

RELEASE_KEY=""
if [ "$JOINED" = 1 ]; then
  if [ -n "$CODE" ]; then
    say "This machine is already a Volery device (state in $STATE_DIR); upgrading it and keeping its account."
    say "To join a different account instead, run \`voleryd leave\` first, then run this command again."
  fi
  UPGRADE=1
  # Upgrades default to the server this device already uses.
  if [ -z "${VOLERY_SERVER:-}" ]; then
    VOLERY_SERVER=$(sed -n 's/^[[:space:]]*"server":[[:space:]]*"\([^"]*\)".*/\1/p' "$STATE_DIR/state.json" | head -n 1)
  fi
  # The release key pinned when the device joined (if its server published one).
  RELEASE_KEY=$(sed -n 's/^[[:space:]]*"release_key":[[:space:]]*"\([0-9a-fA-F]*\)".*/\1/p' "$STATE_DIR/state.json" | head -n 1)
elif [ "$UPGRADE" = 1 ]; then
  die "this machine isn't a Volery device yet (no state in $STATE_DIR). Copy the install command from the web app (Devices → Add device)."
elif [ -z "$CODE" ]; then
  die "missing join code. Copy the whole command from the Volery web app (Devices → Add device)."
fi

mkdir -p "$PREFIX"
TMP=""
SUMS=""
trap 'rm -f "$TMP" "$SUMS"' EXIT
if [ "$UPGRADE" = 1 ] && [ -n "$RELEASE_KEY" ] && [ -x "$BIN" ]; then
  # This device pinned a release key when it joined: let the voleryd it
  # already trusts fetch the update, which it installs only if that key signed
  # the release checksums. Never fall back to an unsigned download here.
  say "Checking for a signed update (this device only installs releases signed with its pinned release key)"
  if ! VOLERY_HOME="$STATE_DIR" VOLERY_INSTALLER=1 "$BIN" update; then
    die "the update was refused or failed (see above), so nothing was changed. If the server's release isn't signed, its admin has to sign it (docs/self-hosting.md, \"Upgrading\")."
  fi
elif [ -n "${VOLERY_SERVER:-}" ]; then
  if [ "$UPGRADE" = 1 ] && [ -n "$RELEASE_KEY" ]; then
    say "warning: $BIN is missing, so the release key this device pinned can't be used; the new voleryd is only checked against checksums from the same server."
  elif [ "$UPGRADE" = 1 ]; then
    say "warning: this device has no pinned release key (its server didn't publish one when it joined), so the new voleryd is only checked against checksums from the same server."
  fi
  NAME="voleryd-$OS-$ARCH"
  URL="${VOLERY_SERVER%/}/download/$NAME"
  say "Downloading voleryd for $OS/$ARCH from $URL"
  # Next to its destination: the run check below works even where /tmp is
  # mounted noexec, and the final move is an atomic rename.
  TMP=$(mktemp "$PREFIX/.voleryd.XXXXXX")
  SUMS=$(mktemp)
  if command -v curl >/dev/null 2>&1; then
    fetch() { curl -fsSL "$1" -o "$2"; }
    # 404 → no build for this platform; anything else (000, 5xx) → can't reach the server.
    status=$(curl -sSL -o "$TMP" -w '%{http_code}' "$URL" 2>/dev/null) || status=000
  elif command -v wget >/dev/null 2>&1; then
    fetch() { wget -qO "$2" "$1"; }
    if wget -qO "$TMP" "$URL"; then status=200; else status=unknown; fi
  else
    die "neither curl nor wget is installed"
  fi
  SUMS_URL="${VOLERY_SERVER%/}/download/SHA256SUMS"
  if [ "$status" = 404 ] && command -v curl >/dev/null 2>&1; then
    # No build for this platform on the server: the published release of the
    # server's own version, checked against that release's checksums.
    VER=$(curl -fsS "${VOLERY_SERVER%/}/v1/version" 2>/dev/null | tr -cd '0-9A-Za-z.+-' || true)
    [ -n "$VER" ] || die "the server at ${VOLERY_SERVER%/} has no voleryd for $OS/$ARCH and doesn't say which version it runs. Ask its admin to build one (docs/self-hosting.md, \"Devices on other platforms\")."
    BASE="${VOLERY_RELEASES:-https://github.com/harry-betts/Volery/releases/download}/v$VER"
    URL="$BASE/$NAME"
    SUMS_URL="$BASE/SHA256SUMS"
    say "The server has no voleryd for $OS/$ARCH; downloading release v$VER from $URL"
    status=$(curl -sSL -o "$TMP" -w '%{http_code}' "$URL" 2>/dev/null) || status=000
    [ "$status" = 200 ] || die "there's no voleryd for $OS/$ARCH in release v$VER either (HTTP $status). Ask the server's admin to build one (docs/self-hosting.md, \"Devices on other platforms\")."
  fi
  case "$status" in
    200) ;;
    404) die "the server at ${VOLERY_SERVER%/} has no voleryd for $OS/$ARCH. Ask its admin to build one (docs/self-hosting.md, \"Devices on other platforms\")." ;;
    000) die "couldn't reach ${VOLERY_SERVER%/}. Check the address and that this machine can reach it." ;;
    *) die "downloading $URL failed (HTTP $status)" ;;
  esac
  # Check the download against the release checksums (signed with the
  # offline release key; `volery-release verify` checks that signature).
  if fetch "$SUMS_URL" "$SUMS" 2>/dev/null; then
    want=$(awk -v f="$NAME" '$2 == f || $2 == "*" f { print $1 }' "$SUMS")
    if command -v sha256sum >/dev/null 2>&1; then got=$(sha256sum "$TMP" | cut -d' ' -f1); else got=$(shasum -a 256 "$TMP" | cut -d' ' -f1); fi
    [ -n "$want" ] || die "$NAME is not listed in the release checksums"
    [ "$want" = "$got" ] || die "checksum mismatch for $NAME: the download is corrupt or was tampered with"
    say "Checksum OK"
  elif command -v curl >/dev/null 2>&1 && [ "$(curl -sSL -o /dev/null -w '%{http_code}' "$SUMS_URL" 2>/dev/null)" != 404 ]; then
    # Not "there are none": don't suggest turning the check off because a download failed.
    die "couldn't download the release checksums from $SUMS_URL, so the download can't be checked; nothing was changed. Try again in a moment."
  elif [ "${VOLERY_ALLOW_UNVERIFIED:-}" = "1" ]; then
    say "warning: no release checksums at $SUMS_URL; installing without an integrity check (VOLERY_ALLOW_UNVERIFIED=1)"
  else
    die "there are no release checksums at $SUMS_URL, so the download can't be checked; nothing was changed. Ask the server's admin to add SHA256SUMS to its downloads, or set VOLERY_ALLOW_UNVERIFIED=1 to install anyway."
  fi
  chmod 755 "$TMP"
  # Make sure it runs here before replacing anything (e.g. a build that needs
  # a newer C library than this system has).
  if ! out=$("$TMP" help 2>&1); then
    say "$out"
    case "$out" in
      *GLIBC*) die "the downloaded voleryd needs a newer C library (glibc) than this system has. Ask the server's admin for a portable build (docs/self-hosting.md, \"Linux devices and glibc\")." ;;
      *) die "the downloaded voleryd doesn't run on this machine (see the message above); nothing was changed." ;;
    esac
  fi
  mv "$TMP" "$BIN"
  TMP=""
elif ! [ -x "$BIN" ]; then
  die "VOLERY_SERVER is not set and $BIN doesn't exist"
fi

if [ "$UPGRADE" = 0 ]; then
  # Join (prints the safety code to compare in the browser), without starting the loop.
  "$BIN" join "$CODE" --no-run
fi

# Agents run in sessiond, a child of voleryd that survives voleryd restarts so
# chats keep going. After an upgrade it still runs the previous version, so
# replace it too when it's idle (call this while voleryd is stopped, or voleryd
# would start a new one from the old binary). With chats open it's left alone:
# restarting it would interrupt them.
SESSIOND_NOTE=""
stop_idle_sessiond() {
  [ "$UPGRADE" = 1 ] || return 0
  pid=$(cat "$STATE_DIR/sessiond.pid" 2>/dev/null) || return 0
  case "$pid" in ''|*[!0-9]*) return 0 ;; esac
  [ "$pid" -gt 1 ] && kill -0 "$pid" 2>/dev/null || return 0
  ps -p "$pid" -o args= 2>/dev/null | grep -q sessiond || return 0
  if [ -s "$STATE_DIR/sessiond.json" ] && [ "$(tr -d ' \t\r\n' < "$STATE_DIR/sessiond.json")" != "[]" ]; then
    SESSIOND_NOTE="Open chats switch to the new version by themselves once no agent is replying."
    return 0
  fi
  kill "$pid" 2>/dev/null || return 0
  n=0
  while kill -0 "$pid" 2>/dev/null && [ "$n" -lt 50 ]; do sleep 0.1; n=$((n + 1)); done
}

if [ "${VOLERY_NO_SERVICE:-}" = "1" ]; then
  if [ "$UPGRADE" = 1 ]; then
    say "Installed the new voleryd. Stop the running voleryd and its sessiond, then start it again: $BIN run"
  else
    say "Installed. Start it with: $BIN run"
  fi
  exit 0
fi

# Returns non-zero when there's no user service manager to talk to (sudo -u,
# su, cron, some SSH and container sessions).
user_bus() {
  # Right after `loginctl enable-linger` the user manager may still be starting.
  n=0
  while :; do
    # Shells from `su` or `sudo -u` often lack the runtime dir even though the
    # user manager runs (lingering turns it on).
    if [ -z "${XDG_RUNTIME_DIR:-}" ] && [ -d "/run/user/$(id -u)" ]; then
      export XDG_RUNTIME_DIR="/run/user/$(id -u)"
    fi
    systemctl --user show-environment >/dev/null 2>&1 && return 0
    [ "$n" -lt 10 ] || return 1
    sleep 0.5
    n=$((n + 1))
  done
}

# Starts or restarts the user service.
systemd_user() {
  user_bus || return 1
  systemctl --user daemon-reload && systemctl --user enable voleryd.service || return 1
  if [ "$UPGRADE" = 1 ]; then
    systemctl --user stop voleryd.service
    stop_idle_sessiond "systemctl --user stop voleryd && kill \$(cat '$STATE_DIR/sessiond.pid') && systemctl --user start voleryd"
  fi
  systemctl --user restart voleryd.service
}

xml() { printf '%s' "$1" | sed -e 's/&/\&amp;/g' -e 's/</\&lt;/g' -e 's/>/\&gt;/g'; }

if [ "$OS" = linux ] && command -v systemctl >/dev/null 2>&1; then
  UNIT_DIR=$(dirname "$UNIT")
  # An upgrade keeps the existing unit: it has the PATH from the first install,
  # which this shell (perhaps a plain SSH session) may not.
  if [ "$UPGRADE" = 0 ] || ! [ -f "$UNIT" ]; then
    mkdir -p "$UNIT_DIR"
    # Keep the PATH you have now, so agents (claude, codex, npx, …) are found.
    cat > "$UNIT" <<UNIT
[Unit]
Description=Volery device daemon
After=network-online.target

[Service]
ExecStart="$BIN" run
# Only restart voleryd itself: running agents live in its sessiond child,
# which must survive daemon restarts and upgrades.
KillMode=process
Restart=always
RestartSec=5
Environment="PATH=$PATH"
Environment="VOLERY_HOME=$STATE_DIR"
Environment=RUST_LOG=info

[Install]
WantedBy=default.target
UNIT
  fi
  # Keep running when you're logged out (servers, Pis). First, so a user
  # manager exists for the steps below even on a fresh headless machine.
  if command -v loginctl >/dev/null 2>&1; then
    loginctl enable-linger "$(id -un)" 2>/dev/null || say "note: couldn't enable lingering; voleryd stops when you log out. Run: sudo loginctl enable-linger $(id -un)"
  fi
  if systemd_user; then
    if [ "$UPGRADE" = 1 ]; then say "voleryd is upgraded and running. Logs: journalctl --user -u voleryd -f"; else say "voleryd is running. Logs: journalctl --user -u voleryd -f"; fi
    [ -z "$SESSIOND_NOTE" ] || say "$SESSIOND_NOTE"
  else
    say ""
    say "voleryd is installed, but this shell can't reach your systemd user session"
    say "(common under sudo -u, su or cron). Start the service from a login session as $(id -un):"
    say ""
    say "    sudo loginctl enable-linger $(id -un)"
    say "    export XDG_RUNTIME_DIR=/run/user/$(id -u)"
    say "    systemctl --user daemon-reload && systemctl --user enable voleryd && systemctl --user restart voleryd"
    say ""
    say "The service file is $UNIT. Or run it in the foreground: $BIN run"
  fi
elif [ "$OS" = darwin ]; then
  if [ "$UPGRADE" = 0 ] || ! [ -f "$PLIST" ]; then
    mkdir -p "$(dirname "$PLIST")"
    cat > "$PLIST" <<PL
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>Label</key><string>dev.volery.voleryd</string>
  <key>ProgramArguments</key><array><string>$(xml "$BIN")</string><string>run</string></array>
  <key>EnvironmentVariables</key><dict>
    <key>PATH</key><string>$(xml "$PATH")</string>
    <key>VOLERY_HOME</key><string>$(xml "$STATE_DIR")</string>
  </dict>
  <key>RunAtLoad</key><true/><key>KeepAlive</key><true/>
  <key>AbandonProcessGroup</key><true/>
  <key>StandardErrorPath</key><string>$(xml "$HOME")/Library/Logs/voleryd.log</string>
</dict></plist>
PL
  fi
  # Reloading restarts it with the new binary.
  launchctl unload "$PLIST" 2>/dev/null || true
  stop_idle_sessiond "launchctl unload '$PLIST' && kill \$(cat '$STATE_DIR/sessiond.pid') && launchctl load '$PLIST'"
  launchctl load "$PLIST"
  if [ "$UPGRADE" = 1 ]; then say "voleryd is upgraded and running. Logs: ~/Library/Logs/voleryd.log"; else say "voleryd is running. Logs: ~/Library/Logs/voleryd.log"; fi
  [ -z "$SESSIOND_NOTE" ] || say "$SESSIOND_NOTE"
else
  if [ "$UPGRADE" = 1 ]; then say "No systemd found. Stop the running voleryd and its sessiond, then start it again: $BIN run"; else say "No systemd found. Start it yourself: $BIN run"; fi
fi
