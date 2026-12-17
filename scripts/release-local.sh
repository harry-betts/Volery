#!/usr/bin/env sh
# Puts a release on your own server and devices from this machine, without
# waiting for GitHub to build it: the web app, the server, and a voleryd for
# your Linux devices, signed with your own release key.
#
#   scripts/release-local.sh            release the version in Cargo.toml
#   scripts/release-local.sh --bump     raise the patch version first (0.1.15 -> 0.1.16)
#   scripts/release-local.sh --build    build and sign only (into dist-local/), don't deploy
#
# Settings (environment):
#   VOLERY_RELEASE_KEY   your release key file (from `volery-release keygen`); default
#                        ~/.config/volery-release/release.key. Devices only install
#                        releases signed with it: keep a copy somewhere safe.
#   VOLERY_DEPLOY_HOST   where the server runs, for ssh (default: pi). `local`
#                        uses Docker on this machine (for testing).
#   VOLERY_DEVICE_ARCHES Linux CPU types to build voleryd for (default: "x86_64 aarch64").
#
# What happens on the server host: the built files go to ~/volery-local, an
# image is built from them there (no compiling, so it's quick), and the
# server restarts on it with your compose files plus volery-local.override.yml
# (next to them), which pins that image and publishes your release key. To go
# back to the published image, run your usual `docker compose up -d` without it.
#
# Devices install it once they trust your key: in the web app, open each
# device's Device settings -> Updates and choose "Use my signed releases"
# (check that the fingerprint is the one this script prints). From then on they
# only install releases you signed, never GitHub's, so release them with this.
#
# Needs: cargo-zigbuild and zig (`cargo install cargo-zigbuild`, then zig, or
# `uv tool install ziglang` and CARGO_ZIGBUILD_ZIG_PATH=~/.local/bin/python-zig),
# the musl targets (`rustup target add x86_64-unknown-linux-musl aarch64-unknown-linux-musl`),
# wasm-bindgen and npm (as for the web app), and ssh + rsync for a remote host.
set -eu
cd "$(dirname "$0")/.."
# Tools from `cargo install` (wasm-bindgen, cargo-zigbuild), even if this shell's PATH lacks them.
cargo_bin=${CARGO_HOME:-$HOME/.cargo}/bin
case ":$PATH:" in *":$cargo_bin:"*) ;; *) [ -d "$cargo_bin" ] && PATH="$cargo_bin:$PATH" ;; esac

HOST=${VOLERY_DEPLOY_HOST:-pi}
ARCHES=${VOLERY_DEVICE_ARCHES:-x86_64 aarch64}
OUT=dist-local
MARK="# Written by Volery's scripts/release-local.sh."

die() { echo "error: $*" >&2; exit 1; }
say() { printf '\n==> %s\n' "$*"; }
sha() { if command -v sha256sum >/dev/null 2>&1; then sha256sum "$@"; else shasum -a 256 "$@"; fi; }
version() { sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1; }
# Runs a shell command where the server is.
remote() { if [ "$HOST" = local ]; then sh -c "$1"; else ssh "$HOST" "$1"; fi; }

deploy=true
bump=false
for arg in "$@"; do
  case "$arg" in
    --bump) bump=true ;;
    --build) deploy=false ;;
    *) die "unknown option $arg (see the top of $0)" ;;
  esac
done
if $bump; then
  old=$(version)
  new=$(echo "$old" | awk -F. '{ printf "%d.%d.%d", $1, $2, $3 + 1 }')
  say "Version $old -> $new"
  sed -i.bak "s/^version = \"$old\"/version = \"$new\"/" Cargo.toml desktop/Cargo.toml ios/Cargo.toml
  sed -i.bak "s/\"version\": \"$old\"/\"version\": \"$new\"/" ui/package.json
  rm -f Cargo.toml.bak desktop/Cargo.toml.bak ios/Cargo.toml.bak ui/package.json.bak
  cargo update -w -q
  (cd desktop && cargo update -w -q)
  (cd ios && cargo update -w -q)
  npm --prefix ui install --package-lock-only -q >/dev/null
  echo "Remember to commit the version change."
fi

# zig from `uv tool install ziglang`, if there's no zig on the PATH.
if ! command -v zig >/dev/null 2>&1 && [ -z "${CARGO_ZIGBUILD_ZIG_PATH:-}" ] && [ -x "$HOME/.local/bin/python-zig" ]; then
  export CARGO_ZIGBUILD_ZIG_PATH="$HOME/.local/bin/python-zig"
fi

KEY=${VOLERY_RELEASE_KEY:-$HOME/.config/volery-release/release.key}
if [ ! -f "$KEY" ]; then
  echo "error: there's no release key at $KEY." >&2
  echo "Make one (once), then run this again:" >&2
  echo "  cargo build --release -p voleryd --bin volery-release" >&2
  echo "  mkdir -p \"$(dirname "$KEY")\" && target/release/volery-release keygen \"$KEY\"" >&2
  echo "Or set VOLERY_RELEASE_KEY to where yours is." >&2
  exit 1
fi
V=$(version)

# Where the server runs decides its CPU type.
if $deploy; then
  say "Asking $HOST which CPU it has"
  case "$(remote 'uname -m')" in
    x86_64 | amd64) SERVER_ARCH=x86_64 ;;
    aarch64 | arm64) SERVER_ARCH=aarch64 ;;
    *) die "the server host's CPU isn't x86_64 or aarch64" ;;
  esac
else
  SERVER_ARCH=$(uname -m | sed 's/arm64/aarch64/')
fi

say "Building Volery $V"
cargo build -q --release --locked -p voleryd --bin volery-release
RELEASE=target/release/volery-release
PUB=$($RELEASE public "$KEY")
FPR=$($RELEASE fingerprint "$PUB")
npm --prefix ui run wasm >/dev/null 2>&1 || die "the web app's core didn't build (run: npm --prefix ui run wasm)"
npm --prefix ui run build >/dev/null 2>&1 || die "the web app didn't build (run: npm --prefix ui run build)"
targets=""
for a in $ARCHES $SERVER_ARCH; do
  case " $targets " in *" $a "*) ;; *) targets="$targets $a" ;; esac
done
for a in $targets; do
  echo "  voleryd and server for Linux $a (static)"
  cargo zigbuild -q --release --locked -p voleryd -p volery-server --target "$a-unknown-linux-musl"
done

say "Signing with your release key ($FPR)"
rm -rf "$OUT" && mkdir -p "$OUT/prebuilt/bin" "$OUT/prebuilt/downloads"
cp "target/$SERVER_ARCH-unknown-linux-musl/release/volery-server" "$OUT/prebuilt/bin/"
cp -r ui/dist "$OUT/prebuilt/ui"
for a in $ARCHES; do
  cp "target/$a-unknown-linux-musl/release/voleryd" "$OUT/prebuilt/downloads/voleryd-linux-$a"
done
cp deploy/install.sh deploy/install.ps1 "$OUT/prebuilt/downloads/"
(cd "$OUT/prebuilt/downloads" && sha voleryd-* install.sh install.ps1 > SHA256SUMS)
$RELEASE sign "$KEY" "$OUT/prebuilt/downloads/SHA256SUMS" 2>/dev/null
$RELEASE verify "$PUB" "$OUT/prebuilt/downloads/SHA256SUMS" >/dev/null || die "the signature didn't verify"
cp deploy/Dockerfile "$OUT/"

if ! $deploy; then
  say "Built and signed in $OUT/ (not deployed)"
  exit 0
fi

# The running Volery container tells us its compose project, files and service.
say "Finding Volery on $HOST"
info=$(remote 'for c in $(docker ps -q); do i=$(docker inspect "$c" --format "{{.Config.Image}}|{{index .Config.Labels \"com.docker.compose.project.working_dir\"}}|{{index .Config.Labels \"com.docker.compose.project.config_files\"}}|{{index .Config.Labels \"com.docker.compose.project\"}}|{{index .Config.Labels \"com.docker.compose.service\"}}"); case "$i" in *volery*) echo "$i"; break ;; esac; done')
[ -n "$info" ] || die "no Volery container is running on $HOST (this script updates an existing docker compose setup)"
IMAGE=${info%%|*}
rest=${info#*|}
DIR=${rest%%|*}
rest=${rest#*|}
FILES=${rest%%|*}
rest=${rest#*|}
PROJECT=${rest%%|*}
SERVICE=${rest#*|}
[ -n "$DIR" ] && [ -n "$SERVICE" ] || die "Volery on $HOST wasn't started with docker compose"
REPO=${IMAGE%:*}
TAG="$REPO:$V-local"
OVERRIDE="$DIR/volery-local.override.yml"
# Compose with the files Volery was started with, plus the override.
COMPOSE="docker compose -p '$PROJECT'"
for f in $(echo "$FILES" | tr ',' ' '); do
  case "$f" in *volery-local.override.yml) ;; *) COMPOSE="$COMPOSE -f '$f'" ;; esac
done
COMPOSE="$COMPOSE -f '$OVERRIDE'"
if remote "test -f '$OVERRIDE' && ! grep -q 'release-local.sh' '$OVERRIDE'"; then
  die "$OVERRIDE exists and wasn't written by this script; add these to it by hand: image $TAG, environment VOLERY_RELEASE_PUBKEY"
fi
echo "  $SERVICE in $DIR"

say "Copying to $HOST"
if [ "$HOST" = local ]; then
  STAGE=$OUT
else
  STAGE='~/volery-local'
  rsync -a --delete "$OUT/" "$HOST:volery-local/"
fi

say "Building the image $TAG there"
remote "cd $STAGE && docker build -q --build-arg ASSETS=prebuilt -f Dockerfile -t '$TAG' . >/dev/null"

say "Restarting the server"
remote "cat > '$OVERRIDE' <<EOF
$MARK
# Without this file, 'docker compose up -d' goes back to the published image.
services:
  $SERVICE:
    image: $TAG
    environment:
      VOLERY_RELEASE_PUBKEY: $PUB
EOF
cd '$DIR' && $COMPOSE up -d '$SERVICE' >/dev/null 2>&1"

say "Waiting for it to report $V"
cid=""
for _ in $(seq 1 30); do
  cid=$(remote "docker ps -q --filter label=com.docker.compose.service=$SERVICE --filter label=com.docker.compose.project.working_dir='$DIR' | head -n 1")
  running=$(remote "docker inspect '$cid' --format '{{.Config.Image}} {{.State.Running}}'" 2>/dev/null || true)
  [ "$running" = "$TAG true" ] && break
  sleep 2
done
[ "$running" = "$TAG true" ] || die "the server didn't come back on $TAG; check 'docker compose logs $SERVICE' on $HOST"

cat <<EOF

Volery $V is on $HOST.
  Your release key: $FPR
  Devices that use your signed releases update within a few minutes, or at
  once with Device settings -> Updates -> Check now. To have a device use them,
  choose "Use my signed releases" there (the key must show $FPR).
EOF
