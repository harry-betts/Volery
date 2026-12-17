#!/bin/sh
# Tests deploy/install.sh's upgrade paths against a local HTTP server with
# stand-in voleryd binaries (no systemd, no real device). Needs python3.
#   scripts/test-install.sh
set -eu

ROOT=$(cd "$(dirname "$0")/.." && pwd)
INST="$ROOT/deploy/install.sh"
W=$(mktemp -d)
SRV_PID=""
cleanup() { [ -z "$SRV_PID" ] || kill "$SRV_PID" 2>/dev/null || true; rm -rf "$W"; }
trap cleanup EXIT

case "$(uname -m)" in x86_64|amd64) ARCH=x86_64 ;; *) ARCH=aarch64 ;; esac
OS=$(uname -s | tr '[:upper:]' '[:lower:]')
NAME="voleryd-$OS-$ARCH"
DL="$W/srv/download"
H="$W/home"
mkdir -p "$DL" "$H/cfg/systemd/user" "$H/opt/bin" "$H/dev"

sums() { (cd "$DL" && if command -v sha256sum >/dev/null 2>&1; then sha256sum "$NAME"; else shasum -a 256 "$NAME"; fi > SHA256SUMS); }
release() { printf '#!/bin/sh\n%s\n' "$1" > "$DL/$NAME"; chmod 755 "$DL/$NAME"; sums; }

PORT=$((20000 + $$ % 20000))
python3 -m http.server "$PORT" --bind 127.0.0.1 --directory "$W/srv" >/dev/null 2>&1 &
SRV_PID=$!
n=0
until curl -fs "http://127.0.0.1:$PORT/" >/dev/null 2>&1; do
  n=$((n + 1)); [ "$n" -lt 50 ] || { echo "test server didn't start" >&2; exit 1; }
  sleep 0.1
done

FAIL=0
check() { if eval "$2"; then echo "ok   $1"; else echo "FAIL $1" >&2; FAIL=1; fi; }
run() { HOME="$H" XDG_CONFIG_HOME="$H/cfg" VOLERY_NO_SERVICE=1 sh "$INST" "$@" > "$W/out" 2>&1; }
state() { printf '{\n  "server": "http://127.0.0.1:%s",\n  "release_key": %s\n}\n' "$PORT" "$1" > "$H/dev/state.json"; }
old() { printf '#!/bin/sh\n%s\n' "$1" > "$H/opt/bin/voleryd"; chmod 755 "$H/opt/bin/voleryd"; }

# The device was installed with a custom prefix and home; only its service says where.
if [ "$OS" = darwin ]; then
  mkdir -p "$H/Library/LaunchAgents"
  printf '<plist version="1.0"><dict>\n  <key>ProgramArguments</key><array><string>%s</string><string>run</string></array>\n  <key>EnvironmentVariables</key><dict>\n    <key>VOLERY_HOME</key><string>%s</string>\n  </dict>\n</dict></plist>\n' \
    "$H/opt/bin/voleryd" "$H/dev" > "$H/Library/LaunchAgents/dev.volery.voleryd.plist"
else
  printf '[Service]\nExecStart="%s" run\nEnvironment="VOLERY_HOME=%s"\n' "$H/opt/bin/voleryd" "$H/dev" > "$H/cfg/systemd/user/voleryd.service"
fi

# 1. No pinned key: downloads, checks the hash, replaces the service's binary (not ~/.local/bin).
state null; old 'echo old'; release 'echo new'
run --upgrade && st=0 || st=$?
check "unpinned upgrade succeeds" '[ "$st" = 0 ]'
check "unpinned upgrade warns that only the hash is checked" 'grep -q "no pinned release key" "$W/out"'
check "upgrade replaces the binary the service runs" '[ "$("$H/opt/bin/voleryd")" = new ]'
check "upgrade doesn't install into the default prefix" '! [ -e "$H/.local/bin/voleryd" ]'
check "no temp files left next to the binary" '[ "$(ls -A "$H/opt/bin")" = voleryd ]'

# 2. Pinned key: the installed voleryd does the (signed) update; a refusal changes nothing.
state '"abcd01"'; old 'echo "$* home=$VOLERY_HOME" > "$(dirname "$0")/called"; exit 1'
release 'echo trojan'
run abc-join-code && st=0 || st=$?
check "pinned upgrade fails when voleryd update refuses" '[ "$st" != 0 ]'
check "pinned upgrade runs voleryd update with the device's home" '[ "$(cat "$H/opt/bin/called")" = "update home=$H/dev" ]'
check "pinned upgrade never installs the unsigned download" 'grep -q "exit 1" "$H/opt/bin/voleryd"'
rm -f "$H/opt/bin/called"
old 'exit 0'
run --upgrade && st=0 || st=$?
check "pinned upgrade succeeds when voleryd update does" '[ "$st" = 0 ] && grep -q "exit 0" "$H/opt/bin/voleryd"'

# 3. A binary that can't run here: nothing replaced; glibc named only when it's the cause.
state null; old 'echo old'
release 'echo "version GLIBC_2.39 not found" >&2; exit 1'
run --upgrade && st=0 || st=$?
check "a broken download fails" '[ "$st" != 0 ] && [ "$("$H/opt/bin/voleryd")" = old ]'
check "glibc errors mention glibc" 'grep -q "newer C library" "$W/out"'
release 'echo "something else" >&2; exit 1'
run --upgrade || true
check "other errors don't blame glibc" '! grep -q "C library" "$W/out" && grep -q "nothing was changed" "$W/out"'
check "no temp files left after a failure" '[ "$(ls -A "$H/opt/bin")" = voleryd ]'

# 4. The server has no voleryd for this platform: the release of the server's
# version is used (VOLERY_RELEASES stands in for GitHub), checked against its own sums.
state null; old 'echo old'
rm -f "$DL/$NAME" "$DL/SHA256SUMS"
mkdir -p "$W/srv/v1" "$W/srv/rel/v9.9.9"
printf '9.9.9' > "$W/srv/v1/version"
printf '#!/bin/sh\necho from-release\n' > "$W/srv/rel/v9.9.9/$NAME"
(cd "$W/srv/rel/v9.9.9" && if command -v sha256sum >/dev/null 2>&1; then sha256sum "$NAME"; else shasum -a 256 "$NAME"; fi > SHA256SUMS)
VOLERY_RELEASES="http://127.0.0.1:$PORT/rel" run --upgrade && st=0 || st=$?
check "a platform the server lacks comes from the release of its version" '[ "$st" = 0 ] && [ "$("$H/opt/bin/voleryd")" = from-release ] && grep -q "release v9.9.9" "$W/out"'
printf '#!/bin/sh\necho tampered\n' > "$W/srv/rel/v9.9.9/$NAME"
old 'echo old'
VOLERY_RELEASES="http://127.0.0.1:$PORT/rel" run --upgrade && st=0 || st=$?
check "a release download that doesn't match its sums is refused" '[ "$st" != 0 ] && [ "$("$H/opt/bin/voleryd")" = old ]'
rm -rf "$W/srv/rel/v9.9.9"
VOLERY_RELEASES="http://127.0.0.1:$PORT/rel" run --upgrade && st=0 || st=$?
check "no build anywhere says so" '[ "$st" != 0 ] && grep -q "in release v9.9.9 either" "$W/out"'
release 'echo new'

# No checksums to check against: refused, unless asked for by name.
old 'echo old'; rm -f "$DL/SHA256SUMS"
run --upgrade && st=0 || st=$?
check "a server without checksums is refused" '[ "$st" != 0 ] && [ "$("$H/opt/bin/voleryd")" = old ] && grep -q "no release checksums" "$W/out"'
(export VOLERY_ALLOW_UNVERIFIED=1; run --upgrade) && st=0 || st=$?
check "VOLERY_ALLOW_UNVERIFIED=1 installs without them" '[ "$st" = 0 ] && [ "$("$H/opt/bin/voleryd")" = new ]'
release 'echo new'

# 5. Not joined: --upgrade says where to get the install command.
rm -f "$H/dev/state.json"
run --upgrade || true
check "upgrading a machine that isn't a device names the Devices page" 'grep -q "Devices → Add device" "$W/out"'

# 6. sessiond is replaced after an upgrade only when no chats are open.
sed -n '/^SESSIOND_NOTE=""/,/^}/p' "$INST" > "$W/fn.sh"
cat > "$W/sessiond.sh" <<'EOF'
. "$1/fn.sh"
UPGRADE=1; STATE_DIR="$1/st"; mkdir -p "$STATE_DIR"
bash -c 'exec -a "voleryd sessiond" sleep 30' 2>/dev/null & P=$!
sleep 0.3; echo "$P" > "$STATE_DIR/sessiond.pid"
echo '[{"sid":"a"}]' > "$STATE_DIR/sessiond.json"
stop_idle_sessiond CMD
kill -0 "$P" && [ -n "$SESSIOND_NOTE" ] && echo busy-kept
echo '[]' > "$STATE_DIR/sessiond.json"; SESSIOND_NOTE=""
stop_idle_sessiond CMD
wait "$P" 2>/dev/null; kill -0 "$P" 2>/dev/null || echo idle-stopped
EOF
# `exec -a` needs bash; skip where the process can't be named.
if command -v bash >/dev/null 2>&1; then
  out=$(bash "$W/sessiond.sh" "$W" 2>/dev/null || true)
  check "sessiond with open chats is left running, with a note" 'echo "$out" | grep -q busy-kept'
  check "idle sessiond is stopped" 'echo "$out" | grep -q idle-stopped'
fi

[ "$FAIL" = 0 ] && echo "all install.sh tests passed"
exit "$FAIL"
