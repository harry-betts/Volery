#!/usr/bin/env bash
# One-time setup for the desktop apps' auto-updater. Run it yourself:
#
#   scripts/setup-app-updates.sh
#
# It makes the two signing keys, keeps them in ~/.config/volery-app-update-keys,
# adds them to the GitHub repository's Actions secrets (needs `gh`, signed in),
# and writes the public halves to desktop/update-keys.json for you to commit.
set -euo pipefail
cd "$(dirname "$0")/.."
repo=harry-betts/Volery
dir=${VOLERY_APP_KEYS_DIR:-$HOME/.config/volery-app-update-keys}

for c in gh npx cargo; do
  command -v "$c" >/dev/null || { echo "error: $c is needed" >&2; exit 1; }
done
gh auth status >/dev/null 2>&1 || { echo "error: sign in to GitHub first: gh auth login" >&2; exit 1; }

umask 077
mkdir -p "$dir"
# Existing keys are reused: apps already installed only accept updates signed with them.
[ -f "$dir/minisign.key" ] || npx -y @tauri-apps/cli@2 signer generate --ci -w "$dir/minisign.key" >/dev/null
cargo build -q --release --locked -p voleryd --bin volery-release
signer=${CARGO_TARGET_DIR:-target}/release/volery-release
[ -f "$dir/volery.key" ] || "$signer" keygen "$dir/volery.key" > "$dir/volery.pub" 2>/dev/null

gh secret set TAURI_SIGNING_PRIVATE_KEY -R "$repo" < "$dir/minisign.key"
gh secret set VOLERY_APP_UPDATE_KEY -R "$repo" < "$dir/volery.key"

printf '{\n  "minisign": "%s",\n  "volery": "%s"\n}\n' "$(tr -d '\n' < "$dir/minisign.key.pub")" "$(tr -d '\n' < "$dir/volery.pub")" > desktop/update-keys.json
chmod 644 desktop/update-keys.json

echo "Done."
echo "  1. Back up $dir somewhere safe. Without these keys, installed apps can't be sent updates."
echo "  2. Commit desktop/update-keys.json. Apps built from then on update themselves."
