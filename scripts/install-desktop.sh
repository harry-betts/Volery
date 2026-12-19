#!/usr/bin/env sh
# Builds the Volery desktop app from this checkout and installs it for the
# current user (Linux): the binary in ~/.local/bin, plus a launcher entry.
#   scripts/install-desktop.sh              build and install, or update
#   scripts/install-desktop.sh --release    install the latest release's AppImage instead:
#                                           that copy updates itself from Settings → Version
#                                           (a copy built here can't; run this again to update it)
#   scripts/install-desktop.sh --uninstall  remove it (your keys and settings stay)
# Needs Rust, Node, wasm-bindgen and WebKitGTK 4.1 with its headers
# (Arch: webkit2gtk-4.1; Debian/Ubuntu: libwebkit2gtk-4.1-dev; Fedora: webkit2gtk4.1-devel).
set -eu
cd "$(dirname "$0")/.."
# Tools from `cargo install` (wasm-bindgen, cargo-zigbuild), even if this shell's PATH lacks them.
cargo_bin=${CARGO_HOME:-$HOME/.cargo}/bin
case ":$PATH:" in *":$cargo_bin:"*) ;; *) [ -d "$cargo_bin" ] && PATH="$cargo_bin:$PATH" ;; esac

[ "$(uname -s)" = Linux ] || { echo "error: this installs on Linux; on macOS and Windows use the app from the GitHub release" >&2; exit 1; }
data=${XDG_DATA_HOME:-$HOME/.local/share}
bin=$HOME/.local/bin/volery-desktop
# Named after the app's window class, so docks match the window to its icon.
entry=$data/applications/volery-desktop.desktop
icon=$data/icons/hicolor/512x512/apps/volery-desktop.png

app=$HOME/Applications/Volery.AppImage

write_entry() {
  mkdir -p "$(dirname "$entry")" "$(dirname "$icon")"
  install -m 644 ui/public/icon-512.png "$icon"
  cat > "$entry" <<DESKTOP
[Desktop Entry]
Type=Application
Name=Volery
Comment=Your AI agents, on your own devices
Exec="$1"
Icon=volery-desktop
Terminal=false
Categories=Development;
StartupWMClass=volery-desktop
DESKTOP
  command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$data/applications" || true
}

if [ "${1:-}" = --release ]; then
  [ "$(uname -m)" = x86_64 ] || { echo "error: the release AppImage is for x86_64; build from this checkout instead (no option)" >&2; exit 1; }
  # Over HTTPS from the project's GitHub release. Updates after this one are checked
  # against Volery's release keys (including a post-quantum signature) before installing.
  tag=$(curl -fsSL -o /dev/null -w '%{url_effective}' https://github.com/harry-betts/Volery/releases/latest | sed 's#.*/tag/##')
  v=${tag#v}
  mkdir -p "$(dirname "$app")"
  echo "Downloading Volery $v…"
  curl -fL --progress-bar -o "$app.new" "https://github.com/harry-betts/Volery/releases/download/$tag/Volery_${v}_amd64.AppImage"
  chmod 755 "$app.new"
  mv -f "$app.new" "$app"
  write_entry "$app"
  echo "Installed Volery $v at $app. It updates itself from Settings → Version."
  exit 0
fi

if [ "${1:-}" = --uninstall ]; then
  rm -f "$bin" "$app" "$entry" "$icon"
  echo "Removed the Volery desktop app."
  exit 0
fi

[ -d ui/node_modules ] || npm --prefix ui ci
npm --prefix ui run -s wasm
npm --prefix ui run -s build
target=${CARGO_TARGET_DIR:-$PWD/desktop/target}
CARGO_TARGET_DIR=$target cargo build --release --locked --manifest-path desktop/Cargo.toml

mkdir -p "$(dirname "$bin")"
# Replaced by rename, so updating works while the app is open.
install -m 755 "$target/release/volery-desktop" "$bin.new"
mv -f "$bin.new" "$bin"
write_entry "$bin"
echo "Installed. Open Volery from your apps, or run: $bin"
