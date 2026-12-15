#!/usr/bin/env sh
# Builds everything a self-hosted server needs into dist/:
#   dist/volery-server            the server binary
#   dist/ui/                      the web app (served by the server)
#   dist/downloads/install.sh     device installer
#   dist/downloads/voleryd-<os>-<arch>   daemon for this platform
# Cross-compiling other targets: set TARGETS="x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu"
# (needs the targets and linkers installed).
# Signing: set VOLERY_RELEASE_KEY=/path/to/offline/release.key to write
# dist/downloads/SHA256SUMS.sig (see `volery-release`, DESIGN.md §5.6).
set -eu
cd "$(dirname "$0")/.."
OUT=dist
rm -rf "$OUT" && mkdir -p "$OUT/downloads"

cargo build --release -p volery-server -p voleryd
cp target/release/volery-server "$OUT/"

os=$(uname -s | tr '[:upper:]' '[:lower:]')
arch=$(uname -m); [ "$arch" = arm64 ] && arch=aarch64
cp target/release/voleryd "$OUT/downloads/voleryd-$os-$arch"
for t in ${TARGETS:-}; do
  cargo build --release -p voleryd --target "$t"
  case "$t" in
    x86_64-*linux*) n=voleryd-linux-x86_64 ;;
    aarch64-*linux*) n=voleryd-linux-aarch64 ;;
    x86_64-apple-*) n=voleryd-darwin-x86_64 ;;
    aarch64-apple-*) n=voleryd-darwin-aarch64 ;;
    *) n=voleryd-$t ;;
  esac
  cp "target/$t/release/voleryd" "$OUT/downloads/$n"
done
cp deploy/install.sh "$OUT/downloads/"
( cd "$OUT/downloads" && sha256sum voleryd-* install.sh > SHA256SUMS )
if [ -n "${VOLERY_RELEASE_KEY:-}" ]; then
  cargo run -q --release -p voleryd --bin volery-release -- sign "$VOLERY_RELEASE_KEY" "$OUT/downloads/SHA256SUMS"
else
  echo "note: VOLERY_RELEASE_KEY not set; SHA256SUMS is unsigned" >&2
fi

npm --prefix ui ci --silent
npm --prefix ui run -s wasm
npm --prefix ui run -s build
cp -r ui/dist "$OUT/ui"
( cd "$OUT/ui" && find . -type f -print0 | sort -z | xargs -0 sha256sum > ../ui.SHA256SUMS )
echo "Built into $OUT/. Run: VOLERY_UI_DIR=$OUT/ui VOLERY_DOWNLOADS_DIR=$OUT/downloads $OUT/volery-server"
