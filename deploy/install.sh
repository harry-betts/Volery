#!/bin/sh
# Volery device installer.
#
#   curl -fsSL https://YOUR-SERVER/download/install.sh | VOLERY_SERVER=https://YOUR-SERVER sh -s -- <join-code>
#
# Downloads voleryd from your own Volery server, asks to join your account
# (approve it in the browser after comparing the safety code), then installs a
# per-user service so it starts at login and survives reboots.
#
# Options (environment):
#   VOLERY_SERVER   server base URL (required unless the binary is already installed)
#   VOLERY_PREFIX   install directory for the binary   (default: ~/.local/bin)
#   VOLERY_NO_SERVICE=1   don't install the systemd/launchd service
set -eu

say() { printf '%s\n' "$*" >&2; }
die() { say "error: $*"; exit 1; }

CODE="${1:-}"
[ -n "$CODE" ] || die "missing join code. Copy the whole command from the Volery web app (Add device)."

PREFIX="${VOLERY_PREFIX:-$HOME/.local/bin}"
OS=$(uname -s | tr '[:upper:]' '[:lower:]')
ARCH=$(uname -m)
case "$ARCH" in
  x86_64|amd64) ARCH=x86_64 ;;
  aarch64|arm64) ARCH=aarch64 ;;
  *) die "unsupported CPU architecture: $ARCH" ;;
esac
case "$OS" in
  linux|darwin) ;;
  *) die "unsupported OS: $OS (Linux and macOS are supported)" ;;
esac

mkdir -p "$PREFIX"
BIN="$PREFIX/voleryd"
if [ -n "${VOLERY_SERVER:-}" ]; then
  URL="${VOLERY_SERVER%/}/download/voleryd-$OS-$ARCH"
  say "Downloading voleryd for $OS/$ARCH from $URL"
  TMP=$(mktemp)
  SUMS=$(mktemp)
  fetch() { if command -v curl >/dev/null 2>&1; then curl -fsSL "$1" -o "$2"; else wget -qO "$2" "$1"; fi; }
  fetch "$URL" "$TMP"
  # Check the download against the release checksums (signed with the
  # offline release key; `volery-release verify` checks that signature).
  if fetch "${VOLERY_SERVER%/}/download/SHA256SUMS" "$SUMS" 2>/dev/null; then
    want=$(awk -v f="voleryd-$OS-$ARCH" '$2 == f { print $1 }' "$SUMS")
    if command -v sha256sum >/dev/null 2>&1; then got=$(sha256sum "$TMP" | cut -d' ' -f1); else got=$(shasum -a 256 "$TMP" | cut -d' ' -f1); fi
    [ -n "$want" ] || die "voleryd-$OS-$ARCH is not listed in the release checksums"
    [ "$want" = "$got" ] || die "checksum mismatch for voleryd-$OS-$ARCH: the download is corrupt or was tampered with"
    say "Checksum OK"
  else
    say "warning: no release checksums on this server; skipping the integrity check"
  fi
  rm -f "$SUMS"
  chmod 755 "$TMP"
  mv "$TMP" "$BIN"
elif ! [ -x "$BIN" ]; then
  die "VOLERY_SERVER is not set and $BIN doesn't exist"
fi

# Join (prints the safety code to compare in the browser), without starting the loop.
"$BIN" join "$CODE" --no-run

[ "${VOLERY_NO_SERVICE:-}" = "1" ] && { say "Installed. Start it with: $BIN run"; exit 0; }

if [ "$OS" = linux ] && command -v systemctl >/dev/null 2>&1; then
  UNIT_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
  mkdir -p "$UNIT_DIR"
  # Keep the PATH you have now, so agents (claude, hermes, npx, …) are found.
  cat > "$UNIT_DIR/voleryd.service" <<UNIT
[Unit]
Description=Volery device daemon
After=network-online.target

[Service]
ExecStart=$BIN run
# Only restart voleryd itself: running agents live in its sessiond child,
# which must survive daemon restarts and upgrades.
KillMode=process
Restart=always
RestartSec=5
Environment=PATH=$PATH
Environment=RUST_LOG=info

[Install]
WantedBy=default.target
UNIT
  systemctl --user daemon-reload
  systemctl --user enable --now voleryd.service
  # Keep running when you're logged out (servers, Pis).
  if command -v loginctl >/dev/null 2>&1; then loginctl enable-linger "$(id -un)" 2>/dev/null || say "note: couldn't enable lingering; voleryd stops when you log out. Run: sudo loginctl enable-linger $(id -un)"; fi
  say "voleryd is running. Logs: journalctl --user -u voleryd -f"
elif [ "$OS" = darwin ]; then
  PLIST="$HOME/Library/LaunchAgents/dev.volery.voleryd.plist"
  mkdir -p "$(dirname "$PLIST")"
  cat > "$PLIST" <<PL
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>Label</key><string>dev.volery.voleryd</string>
  <key>ProgramArguments</key><array><string>$BIN</string><string>run</string></array>
  <key>EnvironmentVariables</key><dict><key>PATH</key><string>$PATH</string></dict>
  <key>RunAtLoad</key><true/><key>KeepAlive</key><true/>
  <key>AbandonProcessGroup</key><true/>
  <key>StandardErrorPath</key><string>$HOME/Library/Logs/voleryd.log</string>
</dict></plist>
PL
  launchctl unload "$PLIST" 2>/dev/null || true
  launchctl load "$PLIST"
  say "voleryd is running. Logs: ~/Library/Logs/voleryd.log"
else
  say "No systemd found. Start it yourself: $BIN run"
fi
