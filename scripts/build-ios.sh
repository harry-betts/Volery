#!/usr/bin/env sh
# Builds the Volery iPhone and iPad app from this checkout (ios/). Needs a Mac
# with Xcode, Rust, Node and wasm-bindgen; installs the Tauri CLI if it's missing.
#   scripts/build-ios.sh          open the Xcode project, to run it on your iPhone
#   scripts/build-ios.sh ipa      an unsigned ios/build/Volery.ipa, to sideload
#   scripts/build-ios.sh sim      ios/build/Volery.app for the iOS Simulator
set -eu
cd "$(dirname "$0")/.."
mode=${1:-xcode}

[ "$(uname -s)" = Darwin ] || { echo "error: iOS apps can only be built on a Mac (or by the iOS workflow on GitHub)" >&2; exit 1; }
case $mode in xcode | ipa | sim) ;; *) echo "usage: scripts/build-ios.sh [xcode|ipa|sim]" >&2; exit 2 ;; esac
xcodebuild -version >/dev/null 2>&1 || { echo "error: install Xcode from the App Store and open it once" >&2; exit 1; }
cargo tauri --version >/dev/null 2>&1 || cargo install tauri-cli --version '^2' --locked

# Without Homebrew, Tauri fails trying to install CocoaPods and libimobiledevice,
# neither of which this app uses. Stand-ins satisfy its check.
if ! command -v brew >/dev/null; then
  command -v xcodegen >/dev/null || { echo "error: install XcodeGen (https://github.com/yonaskolb/XcodeGen)" >&2; exit 1; }
  stubs=$(mktemp -d)
  for t in pod idevicesyslog; do
    command -v $t >/dev/null || { printf '#!/bin/sh\nexit 0\n' > "$stubs/$t" && chmod +x "$stubs/$t"; }
  done
  PATH=$PATH:$stubs
  export PATH
fi

rustup target add aarch64-apple-ios aarch64-apple-ios-sim wasm32-unknown-unknown
[ -d ui/node_modules ] || npm --prefix ui ci
npm --prefix ui run -s wasm

cd ios
# gen/ is generated (the Xcode project); recreating it picks up config changes.
rm -rf gen/apple build
mkdir -p build
cargo tauri ios init --ci
icons=$(mktemp -d)
cargo tauri icon icons/icon-source.png --ios-color '#7aa2ff' --output "$icons"
cp "$icons"/ios/*.png gen/apple/Assets.xcassets/AppIcon.appiconset/
rm -rf "$icons"

case $mode in
  xcode)
    echo
    echo "Xcode is about to open. Choose your team under Signing & Capabilities,"
    echo "pick your iPhone at the top and press Run. Keep this command running."
    exec cargo tauri ios build --open
    ;;
  sim)
    cargo tauri ios build --debug --target aarch64-sim --ci
    app=$(find gen/apple/build -type d -name '*.app' -path '*sim*' | head -n 1)
    [ -n "$app" ] || { echo "error: the build produced no .app" >&2; exit 1; }
    cp -R "$app" build/Volery.app
    echo "Built ios/build/Volery.app"
    ;;
  ipa)
    # No Apple account involved: archive with signing off, and pack the app
    # from the archive. The sideloading tool signs it for your phone.
    # It goes in the project: Tauri doesn't pass XCODE_XCCONFIG_FILE on to xcodebuild.
    for pbx in gen/apple/*.xcodeproj/project.pbxproj; do
      sed -i '' 's/buildSettings = {/buildSettings = { CODE_SIGNING_ALLOWED = NO; CODE_SIGNING_REQUIRED = NO;/' "$pbx"
    done
    # Exporting the archive needs a signature, so that last step may fail.
    cargo tauri ios build --ci || true
    app=$(find gen/apple/build -type d -path '*.xcarchive/Products/Applications/*.app' | head -n 1)
    [ -n "$app" ] || { echo "error: the build produced no app; see the output above" >&2; exit 1; }
    mkdir -p build/Payload
    cp -R "$app" build/Payload/
    (cd build && zip -qry Volery.ipa Payload && rm -rf Payload)
    echo "Built ios/build/Volery.ipa"
    ;;
esac
