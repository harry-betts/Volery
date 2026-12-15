#!/bin/sh
# Volery device installer.
#
# Install (the web app's Add device shows this command with your code):
#   curl -fsSL https://YOUR-SERVER/download/install.sh | VOLERY_SERVER=https://YOUR-SERVER sh -s -- <join-code>
#
# Upgrade a device that's already joined (downloads the new voleryd, restarts
# the service; the device keeps its keys and account):
#   curl -fsSL https://YOUR-SERVER/download/install.sh | VOLERY_SERVER=https://YOUR-SERVER sh -s -- --upgrade
#
# Downloads voleryd from your own Volery server, asks to join your account
# (approve it in the browser after comparing the safety code), then installs a
# per-user service so it starts at login and survives reboots.
#
# Options (environment):
#   VOLERY_SERVER   server base URL (on an upgrade, defaults to the joined server)
#   VOLERY_PREFIX   install directory for the binary   (default: ~/.local/bin)
#   VOLERY_HOME     where the device keeps its keys and state
#                   (default: $XDG_CONFIG_HOME/volery, i.e. ~/.config/volery);
#                   the service is set up to use the same directory
#   VOLERY_NO_SERVICE=1   don't install the systemd/launchd service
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

STATE_DIR="${VOLERY_HOME:-${XDG_CONFIG_HOME:-$HOME/.config}/volery}"
JOINED=0
[ -f "$STATE_DIR/state.json" ] && JOINED=1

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
elif [ "$UPGRADE" = 1 ]; then
  die "this machine isn't a Volery device yet (no state in $STATE_DIR). Copy the install command from the web app (Fleet → Add device)."
elif [ -z "$CODE" ]; then
  die "missing join code. Copy the whole command from the Volery web app (Fleet → Add device)."
fi

PREFIX="${VOLERY_PREFIX:-$HOME/.local/bin}"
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

mkdir -p "$PREFIX"
BIN="$PREFIX/voleryd"
TMP=""
SUMS=""
trap 'rm -f "$TMP" "$SUMS"' EXIT
if [ -n "${VOLERY_SERVER:-}" ]; then
  NAME="voleryd-$OS-$ARCH"
  URL="${VOLERY_SERVER%/}/download/$NAME"
  say "Downloading voleryd for $OS/$ARCH from $URL"
  TMP=$(mktemp)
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
  case "$status" in
    200) ;;
    404) die "the server at ${VOLERY_SERVER%/} has no voleryd for $OS/$ARCH. Ask its admin to build one (docs/self-hosting.md, \"Devices on other platforms\")." ;;
    000) die "couldn't reach ${VOLERY_SERVER%/}. Check the address and that this machine can reach it." ;;
    *) die "downloading $URL failed (HTTP $status)" ;;
  esac
  # Check the download against the release checksums (signed with the
  # offline release key; `volery-release verify` checks that signature).
  if fetch "${VOLERY_SERVER%/}/download/SHA256SUMS" "$SUMS" 2>/dev/null; then
    want=$(awk -v f="$NAME" '$2 == f || $2 == "*" f { print $1 }' "$SUMS")
    if command -v sha256sum >/dev/null 2>&1; then got=$(sha256sum "$TMP" | cut -d' ' -f1); else got=$(shasum -a 256 "$TMP" | cut -d' ' -f1); fi
    [ -n "$want" ] || die "$NAME is not listed in the release checksums"
    [ "$want" = "$got" ] || die "checksum mismatch for $NAME: the download is corrupt or was tampered with"
    say "Checksum OK"
  else
    say "warning: no release checksums on this server; skipping the integrity check"
  fi
  chmod 755 "$TMP"
  # Make sure it runs here before replacing anything (e.g. a build that needs
  # a newer C library than this system has).
  if ! out=$("$TMP" status 2>&1); then
    say "$out"
    die "the downloaded voleryd doesn't run on this machine. If the message above mentions GLIBC, ask the server's admin for a portable build (docs/self-hosting.md)."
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

if [ "${VOLERY_NO_SERVICE:-}" = "1" ]; then
  if [ "$UPGRADE" = 1 ]; then say "Installed the new voleryd. Restart it to use it: $BIN run"; else say "Installed. Start it with: $BIN run"; fi
  exit 0
fi

# Starts or restarts the user service. Returns non-zero when there's no user
# service manager to talk to (sudo -u, su, cron, some SSH and container sessions).
systemd_user() {
  if ! systemctl --user show-environment >/dev/null 2>&1; then
    # Shells from `su` or `sudo -u` often lack the runtime dir even though the
    # user manager runs (lingering turns it on).
    if [ -z "${XDG_RUNTIME_DIR:-}" ] && [ -d "/run/user/$(id -u)" ]; then
      export XDG_RUNTIME_DIR="/run/user/$(id -u)"
    fi
    systemctl --user show-environment >/dev/null 2>&1 || return 1
  fi
  systemctl --user daemon-reload && systemctl --user enable voleryd.service && systemctl --user restart voleryd.service
}

xml() { printf '%s' "$1" | sed -e 's/&/\&amp;/g' -e 's/</\&lt;/g' -e 's/>/\&gt;/g'; }

if [ "$OS" = linux ] && command -v systemctl >/dev/null 2>&1; then
  UNIT_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
  UNIT="$UNIT_DIR/voleryd.service"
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
  PLIST="$HOME/Library/LaunchAgents/dev.volery.voleryd.plist"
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
  launchctl load "$PLIST"
  say "voleryd is running. Logs: ~/Library/Logs/voleryd.log"
else
  if [ "$UPGRADE" = 1 ]; then say "No systemd found. Restart voleryd yourself: $BIN run"; else say "No systemd found. Start it yourself: $BIN run"; fi
fi
