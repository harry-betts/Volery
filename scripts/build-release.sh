#!/usr/bin/env sh
# Builds everything a self-hosted server needs into dist/:
#   dist/volery-server            the server binary
#   dist/ui/                      the web app (served by the server)
#   dist/downloads/install.sh     device installer (Linux, macOS)
#   dist/downloads/install.ps1    device installer (Windows)
#   dist/downloads/voleryd-<os>-<arch>   daemon for devices (voleryd-windows-<arch>.exe on Windows)
#   dist/downloads/SHA256SUMS     checksums the installers check downloads against
#
# Device binaries (voleryd) must run on every device, so on Linux they should
# not need a newer C library (glibc) than the oldest device has:
#   - With cargo-zigbuild installed (`cargo install cargo-zigbuild` plus zig),
#     voleryd for this machine's architecture is built against glibc 2.28
#     (Debian 10, Ubuntu 18.10, RHEL 8 and newer) automatically.
#   - Otherwise it's built against this machine's glibc, and the script says
#     which glibc devices then need. The Docker image (deploy/Dockerfile) builds
#     a static musl voleryd that runs on any Linux.
# Other device platforms: set TARGETS, for example
#   TARGETS="x86_64-unknown-linux-gnu.2.28 aarch64-unknown-linux-gnu.2.28"   (cargo-zigbuild)
#   TARGETS="x86_64-unknown-linux-musl"   (static; needs the musl target and musl-gcc)
#   TARGETS="aarch64-apple-darwin x86_64-apple-darwin"   (on a Mac)
#   TARGETS="x86_64-pc-windows-msvc"   (on Windows, from Git Bash)
# A target with a glibc suffix (.2.28) is built with cargo-zigbuild; others
# with plain cargo, which needs the target and its linker installed.
# Signing: set VOLERY_RELEASE_KEY=/path/to/offline/release.key to write
# dist/downloads/SHA256SUMS.sig (see `volery-release`, DESIGN.md §5.6).
set -eu
cd "$(dirname "$0")/.."
OUT=dist
rm -rf "$OUT" && mkdir -p "$OUT/downloads"

# sha256sum on Linux, shasum on macOS.
sha() { if command -v sha256sum >/dev/null 2>&1; then sha256sum "$@"; else shasum -a 256 "$@"; fi; }
have_zigbuild() { cargo zigbuild --help >/dev/null 2>&1; }

# Newest glibc symbol version a binary needs ("" if it needs none or we can't tell).
glibc_needed() {
  if command -v objdump >/dev/null 2>&1; then
    objdump -T "$1" 2>/dev/null | grep -o 'GLIBC_[0-9][0-9.]*' | sed 's/GLIBC_//' | sort -t. -k1,1n -k2,2n -k3,3n -u | tail -n 1
  elif command -v readelf >/dev/null 2>&1; then
    readelf -V "$1" 2>/dev/null | grep -o 'GLIBC_[0-9][0-9.]*' | sed 's/GLIBC_//' | sort -t. -k1,1n -k2,2n -k3,3n -u | tail -n 1
  fi
}

# Download name for a Rust target (install.sh asks for voleryd-<os>-<arch>,
# install.ps1 for voleryd-windows-<arch>.exe).
name_for() {
  case "$1" in
    x86_64-pc-windows-*) echo voleryd-windows-x86_64.exe ;;
    aarch64-pc-windows-*) echo voleryd-windows-aarch64.exe ;;
    x86_64-*linux*) echo voleryd-linux-x86_64 ;;
    aarch64-*linux*) echo voleryd-linux-aarch64 ;;
    x86_64-apple-*) echo voleryd-darwin-x86_64 ;;
    aarch64-apple-*) echo voleryd-darwin-aarch64 ;;
    *) echo "voleryd-$1" ;;
  esac
}

cargo build --release --locked -p volery-server
cp target/release/volery-server "$OUT/"

os=$(uname -s | tr '[:upper:]' '[:lower:]')
arch=$(uname -m)
case "$arch" in arm64) arch=aarch64 ;; amd64) arch=x86_64 ;; esac
# Git Bash, MSYS2 or Cygwin on Windows.
case "$os" in mingw*|msys*|cygwin*) os=windows ;; esac

# This machine's platform first, then TARGETS (a TARGETS entry for the same
# platform replaces it).
if [ "$os" = linux ] && have_zigbuild; then
  targets="$arch-unknown-linux-gnu.2.28 ${TARGETS:-}"
else
  cargo build --release --locked -p voleryd
  if [ "$os" = windows ]; then
    cp target/release/voleryd.exe "$OUT/downloads/voleryd-windows-$arch.exe"
  else
    cp target/release/voleryd "$OUT/downloads/voleryd-$os-$arch"
  fi
  targets="${TARGETS:-}"
fi
for t in $targets; do
  case "$t" in
    *-gnu.2.*)
      have_zigbuild || { echo "error: $t needs cargo-zigbuild (cargo install cargo-zigbuild, and install zig)" >&2; exit 1; }
      cargo zigbuild --release --locked -p voleryd --target "$t"
      dir=${t%%.2.*}
      ;;
    *)
      cargo build --release --locked -p voleryd --target "$t"
      dir=$t
      ;;
  esac
  case "$t" in *-windows-*) exe=voleryd.exe ;; *) exe=voleryd ;; esac
  cp "target/$dir/release/$exe" "$OUT/downloads/$(name_for "$t")"
done

# Say what the Linux device binaries need, so nobody finds out on a device.
for f in "$OUT"/downloads/voleryd-linux-*; do
  [ -e "$f" ] || continue
  g=$(glibc_needed "$f")
  if [ -n "$g" ]; then
    echo "note: $(basename "$f") needs glibc $g or newer on devices" >&2
  fi
done

cp deploy/install.sh deploy/install.ps1 "$OUT/downloads/"
( cd "$OUT/downloads" && sha voleryd-* install.sh install.ps1 > SHA256SUMS )
if [ -n "${VOLERY_RELEASE_KEY:-}" ]; then
  cargo run -q --release --locked -p voleryd --bin volery-release -- sign "$VOLERY_RELEASE_KEY" "$OUT/downloads/SHA256SUMS"
else
  echo "note: VOLERY_RELEASE_KEY not set; SHA256SUMS is unsigned" >&2
fi

npm --prefix ui ci --silent
npm --prefix ui run -s wasm
npm --prefix ui run -s build
cp -r ui/dist "$OUT/ui"
( cd "$OUT/ui" && find . -type f | LC_ALL=C sort | while IFS= read -r f; do sha "$f"; done > ../ui.SHA256SUMS )
echo "Built into $OUT/. Run: VOLERY_UI_DIR=$OUT/ui VOLERY_DOWNLOADS_DIR=$OUT/downloads $OUT/volery-server"
